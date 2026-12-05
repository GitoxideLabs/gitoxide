use gix_error::{Result, validation};
use std::{
    borrow::Cow,
    path::{Path, PathBuf},
};

use bstr::{BStr, BString, ByteSlice};
use gix_error::{OptionExt, ResultExt, bail, cancelled};

use crate::{
    EntryRef, entry,
    walk::{Action, Context, Delegate, ForDeletionMode, Options, Outcome, classify, readdir},
};

/// A function to perform a git-style, unsorted, directory walk.
///
/// * `worktree_root` - the top-most root of the worktree, which must be a prefix to `root`.
///     - If [`Options::precompose_unicode`] is enabled, this path must be precomposed.
///     - The starting point of the traversal (traversal root) is calculated from by doing `worktree_root + pathspec.common_prefix()`.
///     - A skipped traversal root or its ignored ancestor is considered for emission as a single entry.
///     - If [`Options::precompose_unicode`] is enabled, all involved paths must be precomposed.
///     - Must be contained in `worktree_root`.
/// * `ctx` - everything needed to classify the paths seen during the traversal.
/// * `delegate` - an implementation of [`Delegate`] to control details of the traversal and receive its results.
///
/// Returns `(outcome, traversal_root)`, with the `traversal_root` actually being used for the traversal,
/// useful to transform the paths returned for the user. It's always within the `worktree_root`, or the same,
/// but is hard to guess due to additional logic affecting it.
///
/// Directory-open and iteration errors abort walks configured with [`Options::for_deletion`].
/// Other walks skip the unreadable directory, retaining entries already seen and counting failures in
/// [`Outcome::read_dir_errors`]. Path and error details are available through tracing.
/// An unreadable directory and its ancestors won't be collapsed, even if no entries could be read.
///
/// ### Performance Notes
///
/// Parallel traversal is abandoned as it's not worth managing a thread-pool over this, also given that
/// traversal is rare in typical Git usage.
///
/// Thus the decision was made to start out with something akin to the Git implementation, get all tests and
/// baseline comparison to pass, and see if an iterator with just `filter_entry` would be capable of dealing with
/// it. Note that `filter_entry` is the only just-in-time traversal control that `walkdir` offers, even though
/// one could consider switching to `jwalk` and just use its single-threaded implementation if a unified interface
/// is necessary to make this work - `jwalk` has a more powerful API for this to work.
///
/// If that was the case, we are talking about 0.5s for single-threaded traversal (without doing any extra work)
/// or 0.25s for optimal multi-threaded performance, all in the WebKit directory with 388k items to traverse.
/// Thus, the speedup could easily be 2x or more and thus worth investigating in due time.
pub fn walk(
    worktree_root: &Path,
    mut ctx: Context<'_>,
    options: Options<'_>,
    delegate: &mut dyn Delegate,
) -> Result<(Outcome, PathBuf)> {
    let root = match ctx.explicit_traversal_root {
        Some(root) => root.to_owned(),
        None => match ctx.pathspec.longest_common_directory()?.and_then(|candidate| {
            let candidate = worktree_root.join(candidate);
            candidate.is_dir().then_some(candidate)
        }) {
            Some(root) => root,
            None => worktree_root.join(ctx.pathspec.prefix_directory()?),
        },
    };
    let _span = gix_trace::coarse!("walk", root = ?root, worktree_root = ?worktree_root, options = ?options);
    let (mut current, worktree_root_relative) = assure_no_symlink_in_root(worktree_root, &root)?;
    let mut out = Outcome::default();
    let mut buf = BString::default();
    let (root_info, worktree_root_is_repository) = classify::root(
        worktree_root,
        &mut buf,
        worktree_root_relative.as_ref(),
        options,
        &mut ctx,
    )?;

    let can_recurse = can_recurse(
        buf.as_bstr(),
        if root == worktree_root && root_info.disk_kind == Some(entry::Kind::Symlink) && current.is_dir() {
            classify::Outcome {
                disk_kind: Some(entry::Kind::Directory),
                ..root_info
            }
        } else {
            root_info
        },
        options.for_deletion,
        worktree_root_is_repository,
        delegate,
    );
    if !can_recurse {
        if buf.is_empty() && !root_info.disk_kind.is_some_and(|kind| kind.is_dir()) {
            bail!(
                "Worktree root at \"{}\" is not a directory".validation(),
                root.display()
            );
        }
        let mut entry_path = worktree_root.join(gix_path::from_bstr(buf.as_bstr())?);
        if options.precompose_unicode {
            buf = gix_path::into_bstr(gix_utils::str::precompose_path(gix_path::from_bstr(buf)?))?.into_owned();
        }
        if delegate.should_interrupt() {
            bail!(cancelled("Interrupted"));
        }
        if let Some(root_info) = readdir::inspect_skipped_ignored_directory(
            &mut entry_path,
            &mut buf,
            root_info,
            options,
            &mut ctx,
            &mut out,
            delegate,
        )? {
            let _ = emit_entry(
                Cow::Borrowed(buf.as_bstr()),
                root_info,
                None,
                options,
                &mut out,
                delegate,
            )?;
        }
        if delegate.should_interrupt() {
            bail!(cancelled("Interrupted"));
        }
        return Ok((out, root.to_owned()));
    }

    let mut state = readdir::State::new(worktree_root, ctx.current_dir, options.for_deletion.is_some());
    let may_collapse = root != worktree_root && state.may_collapse(&current);
    let (action, _) = readdir::recursive(
        may_collapse,
        &mut current,
        &mut buf,
        root_info,
        &mut ctx,
        options,
        delegate,
        &mut out,
        &mut state,
    )?;
    if action.is_continue() {
        state.emit_remaining(may_collapse, options, &mut out, delegate)?;
    }
    if delegate.should_interrupt() {
        bail!(cancelled("Interrupted"));
    }
    gix_trace::debug!(statistics = ?out);
    Ok((out, root.to_owned()))
}

/// Note that we only check symlinks on the way from `worktree_root` to `root`,
/// so `worktree_root` may go through a symlink.
/// Returns `(worktree_root, normalized_worktree_relative_root)`.
fn assure_no_symlink_in_root<'root>(worktree_root: &Path, root: &'root Path) -> Result<(PathBuf, Cow<'root, Path>)> {
    let mut current = worktree_root.to_owned();
    let worktree_relative = root
        .strip_prefix(worktree_root)
        .expect("BUG: root was created from worktree_root + prefix");
    let worktree_relative = gix_path::normalize(worktree_relative.into(), Path::new("")).ok_or_raise(|| {
        validation(format!(
            "Traversal root '{}' contains relative path components and could not be normalized",
            root.display()
        ))
    })?;

    for (idx, component) in worktree_relative.components().enumerate() {
        current.push(component);
        let meta = current
            .symlink_metadata()
            .or_raise(|| gix_error::message!("Could not obtain symlink metadata on \"{}\"", current.display()))?;
        if meta.is_symlink() {
            bail!(validation(format!(
                "A symlink was found at component {idx} of traversal root '{}' as seen from worktree root '{}'",
                root.display(),
                worktree_root.display()
            )));
        }
    }
    Ok((current, worktree_relative))
}

pub(super) fn can_recurse(
    rela_path: &BStr,
    info: classify::Outcome,
    for_deletion: Option<ForDeletionMode>,
    worktree_root_is_repository: bool,
    delegate: &mut dyn Delegate,
) -> bool {
    let is_dir = info.disk_kind.is_some_and(|k| k.is_dir());
    if !is_dir {
        return false;
    }
    delegate.can_recurse(
        EntryRef {
            pathspec_match: info.pathspec_match_for_recursion(),
            ..EntryRef::from_outcome(Cow::Borrowed(rela_path), info)
        },
        for_deletion,
        worktree_root_is_repository,
    )
}

/// Possibly emit an entry to `for_each` in case the provided information makes that possible.
pub(super) fn emit_entry(
    rela_path: Cow<'_, BStr>,
    info: classify::Outcome,
    dir_status: Option<entry::Status>,
    Options {
        emit_pruned,
        emit_tracked,
        emit_ignored,
        emit_empty_directories,
        ..
    }: Options<'_>,
    out: &mut Outcome,
    delegate: &mut dyn Delegate,
) -> Result<Action> {
    out.seen_entries += 1;

    if (!emit_empty_directories && info.property == Some(entry::Property::EmptyDirectory)
        || !emit_tracked && info.status == entry::Status::Tracked)
        || emit_ignored.is_none() && matches!(info.status, entry::Status::Ignored(_))
        || !emit_pruned
            && (info.status.is_pruned() || info.pathspec_match.is_none_or(|m| m == entry::PathspecMatch::Excluded))
    {
        return Ok(std::ops::ControlFlow::Continue(()));
    }

    if delegate.should_interrupt() {
        bail!(cancelled("Interrupted"));
    }
    out.returned_entries += 1;
    Ok(delegate.emit(EntryRef::from_outcome(rela_path, info), dir_status))
}
