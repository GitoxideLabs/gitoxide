use gix_error::{Error, Result};
use std::{borrow::Cow, cell::RefCell, cmp::Ordering};

use bstr::BStr;
use gix_error::{ErrorExt, bail, message, validation};
use gix_filter::attributes::glob::pattern::Case;

use super::{Action, ChangeRef, RewriteOptions, Source, source};
use crate::rewrites;

/// Compare a sorted `lhs` source (typically a [`gix_index::State`]) with the `rhs` index, sending changes to `cb(change) -> Action` for consumption,
/// which would turn `lhs` into `rhs` if applied.
/// Use `pathspec` to reduce the set of entries to look at, and `pathspec_attributes` may be used by pathspecs that perform
/// attribute lookups.
///
/// If `cb` indicated that the operation should be cancelled, no error is triggered as this isn't supposed to
/// occur through user-interaction - this diff is typically too fast.
///
/// Note that rewrites will be emitted at the end, so no ordering can be assumed. They will only be tracked if
/// `rewrite_options` is `Some`. Note that the set of entries participating in rename tracking is affected by `pathspec`.
///
/// Return the outcome of the rewrite tracker if it was enabled.
///
/// Note that only `rhs` may contain unmerged entries, as `rhs` is expected to be the index read from `.git/index`.
/// Unmerged entries are skipped entirely.
/// Intent-to-add entries in `rhs` are treated as absent, so matching entries in `lhs` are deleted.
///
/// Conceptually, `rhs` is *ours*, and `lhs` is *theirs*.
/// The entries in `lhs` and `rhs` are both expected to be sorted like index entries are typically sorted.
///
/// Note that sparse indices aren't supported, they must be "unsparsed" before.
pub fn diff<'rhs, 'lhs: 'rhs, Find>(
    lhs: &'lhs dyn Source,
    rhs: &'rhs gix_index::State,
    mut cb: impl FnMut(ChangeRef<'lhs, 'rhs>) -> Result<Action>,
    rewrite_options: Option<RewriteOptions<'_, Find>>,
    pathspec: &mut gix_pathspec::Search,
    pathspec_attributes: &mut dyn FnMut(&BStr, Case, bool, &mut gix_attributes::search::Outcome) -> Result<()>,
) -> Result<Option<rewrites::Outcome>>
where
    Find: gix_object::FindObjectOrHeader,
{
    if rhs.is_sparse() {
        bail!(validation("Cannot diff indices that contain sparse entries"));
    }
    let prefix = pathspec.common_prefix().to_owned();
    let rhs_range = rhs
        .prefixed_entries_range(pathspec.common_prefix())
        .unwrap_or_else(|| 0..rhs.entries().len());

    let pattern_matches = RefCell::new(|relative_path: &BStr, mode: gix_index::entry::Mode| {
        pathspec
            .pattern_matching_relative_path(relative_path, Some(mode.is_submodule()), pathspec_attributes)
            .map(|matched| matched.is_some_and(|m| !m.is_excluded()))
    });
    let mut rhs_iter = rhs.entries()[rhs_range.clone()]
        .iter()
        .enumerate()
        .filter(|(_, entry)| !entry.flags.contains(gix_index::entry::Flags::INTENT_TO_ADD))
        .map(|(idx, e)| (idx + rhs_range.start, e.path(rhs), e))
        .filter_map(|item| {
            pattern_matches.borrow_mut()(item.1, item.2.mode)
                .map(|matched| matched.then_some(item))
                .transpose()
        });

    let mut resource_cache_storage = None;
    let mut tracker = rewrite_options.map(
        |RewriteOptions {
             resource_cache,
             rewrites,
             find,
         }| {
            resource_cache_storage = Some((resource_cache, find));
            rewrites::Tracker::<ChangeRef<'lhs, 'rhs>>::new(rewrites)
        },
    );

    let mut pending = None;
    let action = lhs.visit(prefix.as_ref(), &mut |entry| {
        let path = entry.path.as_ref();
        if !pattern_matches.borrow_mut()(path, entry.mode)? {
            return Ok(std::ops::ControlFlow::Continue(()));
        }
        loop {
            let right = match pending.take() {
                Some(right) => right,
                None => {
                    let Some(right) = rhs_iter.next().transpose()? else {
                        return emit_deletion(entry, &mut cb, tracker.as_mut());
                    };
                    right
                }
            };
            let (rhs_idx, rhs_path, rhs_entry) = right;
            match path.cmp(rhs_path) {
                Ordering::Greater => {
                    if emit_addition(right, &mut cb, tracker.as_mut())?.is_break() {
                        return Ok(std::ops::ControlFlow::Break(()));
                    }
                }
                Ordering::Less => {
                    pending = Some(right);
                    return emit_deletion(entry, &mut cb, tracker.as_mut());
                }
                Ordering::Equal => {
                    if rhs_entry.stage() == gix_index::entry::Stage::Unconflicted
                        && (entry.id != rhs_entry.id || entry.mode != rhs_entry.mode)
                    {
                        let change = ChangeRef::Modification {
                            location: Cow::Borrowed(rhs_path),
                            previous_index: entry.index,
                            previous_entry_mode: entry.mode,
                            previous_id: Cow::Borrowed(entry.id),
                            index: rhs_idx,
                            entry_mode: rhs_entry.mode,
                            id: Cow::Borrowed(rhs_entry.id.as_ref()),
                        };
                        let change = match tracker.as_mut() {
                            None => Some(change),
                            Some(tracker) => tracker.try_push_change(change, rhs_path),
                        };
                        if let Some(change) = change {
                            return cb(change).map_err(callback_error);
                        }
                    }
                    return Ok(std::ops::ControlFlow::Continue(()));
                }
            }
        }
    })?;
    if action.is_break() {
        return Ok(None);
    }
    for right in pending.into_iter().map(Ok).chain(rhs_iter) {
        if emit_addition(right?, &mut cb, tracker.as_mut())?.is_break() {
            return Ok(None);
        }
    }

    if let Some((mut tracker, (resource_cache, find))) = tracker.zip(resource_cache_storage) {
        let mut cb_err = None;
        let out = tracker.emit(
            |dst, src| {
                let change = if let Some(src) = src {
                    let (lhs_path, lhs_index, lhs_mode, lhs_id) = src
                        .change
                        .lhs_fields()
                        .expect("rewrite sources are deletions or modifications with an entry in lhs");
                    let (rhs_path, rhs_index, rhs_mode, rhs_id) = dst
                        .change
                        .rhs_fields()
                        .expect("rewrite destinations are additions with an entry in rhs");
                    ChangeRef::Rewrite {
                        source_location: Cow::Owned(lhs_path.into()),
                        source_index: lhs_index,
                        source_entry_mode: lhs_mode,
                        source_id: Cow::Owned(lhs_id.into()),
                        location: Cow::Owned(rhs_path.into()),
                        index: rhs_index,
                        entry_mode: rhs_mode,
                        id: Cow::Owned(rhs_id.into()),
                        similarity: src.similarity,
                        copy: match src.kind {
                            rewrites::tracker::visit::SourceKind::Rename => false,
                            rewrites::tracker::visit::SourceKind::Copy => true,
                        },
                    }
                } else {
                    dst.change
                };
                match cb(change) {
                    Ok(std::ops::ControlFlow::Continue(())) => std::ops::ControlFlow::Continue(()),
                    Ok(std::ops::ControlFlow::Break(())) => std::ops::ControlFlow::Break(()),
                    Err(err) => {
                        cb_err = Some(callback_error(err));
                        std::ops::ControlFlow::Break(())
                    }
                }
            },
            resource_cache,
            find,
            |push| {
                lhs.visit("".into(), &mut |entry| {
                    push(
                        ChangeRef::Modification {
                            location: entry.path.retain(),
                            previous_index: entry.index,
                            previous_entry_mode: entry.mode,
                            previous_id: Cow::Borrowed(entry.id),
                            index: entry.index,
                            entry_mode: entry.mode,
                            id: Cow::Borrowed(entry.id),
                        },
                        entry.path.as_ref(),
                    );
                    Ok(std::ops::ControlFlow::Continue(()))
                })
                .map(|_| ())
            },
            Default::default(),
            None,
            |_, _, err| Err(err),
        )?;

        if let Some(err) = cb_err {
            Err(err)
        } else {
            Ok(Some(out))
        }
    } else {
        Ok(None)
    }
}

fn emit_deletion<'rhs, 'lhs: 'rhs>(
    entry: source::Entry<'lhs, '_>,
    mut cb: impl FnMut(ChangeRef<'lhs, 'rhs>) -> Result<Action>,
    tracker: Option<&mut rewrites::Tracker<ChangeRef<'lhs, 'rhs>>>,
) -> Result<Action> {
    let path = entry.path.as_ref();
    let change = ChangeRef::Deletion {
        location: entry.path.retain(),
        index: entry.index,
        entry_mode: entry.mode,
        id: Cow::Borrowed(entry.id),
    };

    let change = match tracker {
        None => change,
        Some(tracker) => match tracker.try_push_change(change, path) {
            Some(change) => change,
            None => return Ok(std::ops::ControlFlow::Continue(())),
        },
    };

    cb(change).map_err(callback_error)
}

fn emit_addition<'rhs, 'lhs: 'rhs>(
    (idx, path, entry): (usize, &'rhs BStr, &'rhs gix_index::Entry),
    mut cb: impl FnMut(ChangeRef<'lhs, 'rhs>) -> Result<Action>,
    tracker: Option<&mut rewrites::Tracker<ChangeRef<'lhs, 'rhs>>>,
) -> Result<Action> {
    if entry.stage() != gix_index::entry::Stage::Unconflicted {
        return Ok(std::ops::ControlFlow::Continue(()));
    }

    let change = ChangeRef::Addition {
        location: Cow::Borrowed(path),
        index: idx,
        entry_mode: entry.mode,
        id: Cow::Borrowed(entry.id.as_ref()),
    };

    let change = match tracker {
        None => change,
        Some(tracker) => match tracker.try_push_change(change, path) {
            Some(change) => change,
            None => return Ok(std::ops::ControlFlow::Continue(())),
        },
    };

    cb(change).map_err(callback_error)
}

fn callback_error(err: Error) -> Error {
    err.and_raise(message("The callback indicated failure"))
}
