use std::{
    borrow::Cow,
    io,
    path::{Path, PathBuf},
};

use bstr::{BStr, BString, ByteSlice};
use gix_error::{ErrorExt, Result, bail, cancelled, message};

use crate::{
    Entry, EntryRef, entry,
    entry::{PathspecMatch, Status},
    walk,
    walk::{
        Action, CollapsedEntriesEmissionMode, Context, Delegate,
        EmissionMode::CollapseDirectory,
        ForDeletionMode, Options, Outcome, classify,
        function::{can_recurse, emit_entry},
    },
};

/// Recursively walk `current`, returning `(action, prevent_collapse)` on success.
///
/// `action` indicates whether traversal should continue or stop. `prevent_collapse` is `true` if
/// this directory or a descendant prevents collapsing this directory and its ancestors into single
/// directory entries. Callers must propagate this flag to their parents.
///
/// ### Deviation
///
/// Like Git, ordinary walks skip directory-read errors, but deletion walks abort on every such error.
#[expect(clippy::too_many_arguments)]
pub(super) fn recursive(
    may_collapse: bool,
    current: &mut PathBuf,
    current_bstr: &mut BString,
    current_info: classify::Outcome,
    ctx: &mut Context<'_>,
    opts: Options<'_>,
    delegate: &mut dyn Delegate,
    out: &mut Outcome,
    state: &mut State,
) -> Result<(Action, bool)> {
    visit(
        Mode::Entries {
            info: current_info,
            mark: state.mark(may_collapse),
            state,
        },
        current,
        current_bstr,
        ctx,
        opts,
        delegate,
        out,
    )
}

enum Mode<'a> {
    Entries {
        info: classify::Outcome,
        mark: Mark,
        state: &'a mut State,
    },
    /// A break means a matching entry was found. The return flag means a directory read failed.
    CheckForContent,
}

fn visit(
    mut mode: Mode<'_>,
    current: &mut PathBuf,
    current_bstr: &mut BString,
    ctx: &mut Context<'_>,
    opts: Options<'_>,
    delegate: &mut dyn Delegate,
    out: &mut Outcome,
) -> Result<(Action, bool)> {
    if delegate.should_interrupt() {
        bail!(cancelled("Interrupted"));
    }
    out.read_dir_calls += 1;
    let Some(entries) = read_dir_result(
        gix_fs::read_dir(current, opts.precompose_unicode),
        current,
        opts.for_deletion,
        out,
    )?
    else {
        return Ok((std::ops::ControlFlow::Continue(()), true));
    };

    let mut num_entries = 0;
    let mut prevent_collapse = false;
    let checking_content = matches!(mode, Mode::CheckForContent);
    for entry in entries {
        if delegate.should_interrupt() {
            bail!(cancelled("Interrupted"));
        }
        let Some(entry) = read_dir_result(entry, current, opts.for_deletion, out)? else {
            // Preserve earlier entries without treating the unreadable directory as empty or collapsible.
            let action = match &mut mode {
                Mode::Entries { mark, state, .. } => mark.emit_all_held(state, opts, out, delegate)?,
                Mode::CheckForContent => std::ops::ControlFlow::Continue(()),
            };
            return Ok((action, true));
        };
        // Important to count right away, otherwise the directory could be seen as empty even though it's not.
        // That is, this should be independent of the kind.
        num_entries += 1;

        let disk_kind = if checking_content {
            let Some(kind) = read_dir_result(entry.file_type(), current, opts.for_deletion, out)? else {
                return Ok((std::ops::ControlFlow::Continue(()), true));
            };
            Some(kind.into())
        } else {
            None
        };
        let prev_len = current_bstr.len();
        if prev_len != 0 {
            current_bstr.push(b'/');
        }
        let file_name = entry.file_name();
        current_bstr.extend_from_slice(gix_path::try_os_str_into_bstr(Cow::Borrowed(file_name.as_ref()))?.as_ref());
        current.push(file_name);

        let mut info = classify::path(
            current,
            current_bstr,
            if prev_len == 0 { 0 } else { prev_len + 1 },
            disk_kind,
            || entry.file_type().ok().map(Into::into),
            opts,
            ctx,
        )?;

        let descend = match &mut mode {
            Mode::Entries { state, .. }
                if can_recurse(current_bstr.as_bstr(), info, opts.for_deletion, false, delegate) =>
            {
                Some(Mode::Entries {
                    info,
                    mark: state.mark(state.may_collapse(current)),
                    state,
                })
            }
            Mode::CheckForContent if info.disk_kind == Some(entry::Kind::Directory) && !info.status.is_pruned() => {
                Some(Mode::CheckForContent)
            }
            _ => None,
        };
        let action = if let Some(descend) = descend {
            let (action, subdir_prevent_collapse) = visit(descend, current, current_bstr, ctx, opts, delegate, out)?;
            prevent_collapse |= subdir_prevent_collapse;
            action
        } else if let Mode::Entries { state, .. } = &mut mode {
            if opts.for_deletion == Some(ForDeletionMode::IgnoredDirectoriesCanHideNestedRepositories)
                && info.disk_kind == Some(entry::Kind::Directory)
                && matches!(info.status, Status::Ignored(_))
            {
                info.disk_kind = classify::maybe_upgrade_to_repository(
                    info.disk_kind,
                    true,
                    false,
                    current,
                    ctx.current_dir,
                    ctx.git_dir_realpath,
                );
            }
            match inspect_skipped_ignored_directory(current, current_bstr, info, opts, ctx, out, delegate)? {
                Some(info) if !state.held_for_directory_collapse(current_bstr.as_bstr(), info, &opts) => {
                    emit_entry(Cow::Borrowed(current_bstr.as_bstr()), info, None, opts, out, delegate)?
                }
                Some(_) => std::ops::ControlFlow::Continue(()),
                None => {
                    prevent_collapse = true;
                    std::ops::ControlFlow::Continue(())
                }
            }
        } else if !info.status.is_pruned() && info.pathspec_match.is_some_and(|m| m != PathspecMatch::Excluded) {
            std::ops::ControlFlow::Break(())
        } else {
            std::ops::ControlFlow::Continue(())
        };
        current_bstr.truncate(prev_len);
        current.pop();
        if action.is_break() || (checking_content && prevent_collapse) {
            return Ok((action, prevent_collapse));
        }
    }

    let action = if let Mode::Entries { info, mark, state } = mode {
        mark.reduce_held_entries(
            num_entries,
            state,
            &mut prevent_collapse,
            current,
            current_bstr.as_bstr(),
            info,
            opts,
            out,
            ctx,
            delegate,
        )?
    } else {
        std::ops::ControlFlow::Continue(())
    };
    Ok((action, prevent_collapse))
}

/// Check the contents of an opaque ignored directory before using it as a collapse candidate.
pub(super) fn inspect_skipped_ignored_directory(
    path: &mut PathBuf,
    relative_path: &mut BString,
    mut info: classify::Outcome,
    opts: Options<'_>,
    ctx: &mut Context<'_>,
    out: &mut Outcome,
    delegate: &mut dyn Delegate,
) -> Result<Option<classify::Outcome>> {
    if opts.hide_empty_ignored_directories()
        && !opts.skip_ignored_directory_checks
        && info.disk_kind == Some(entry::Kind::Directory)
        && matches!(info.status, Status::Ignored(_))
        && info.pathspec_match.is_some_and(|m| m != PathspecMatch::Excluded)
    {
        let (action, read_failed) = visit(Mode::CheckForContent, path, relative_path, ctx, opts, delegate, out)?;
        if read_failed {
            return Ok(None);
        }
        if action.is_continue() {
            info.property = Some(entry::Property::EmptyDirectory);
        }
    }
    Ok(Some(info))
}

fn read_dir_result<T>(
    result: io::Result<T>,
    directory: &Path,
    for_deletion: Option<ForDeletionMode>,
    out: &mut Outcome,
) -> Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(err) => {
            if for_deletion.is_some() {
                return Err(err.and_raise(message!("Failed to read the directory at \"{}\"", directory.display())));
            }
            gix_trace::warn!(?directory, ?err, "Skipping unreadable directory");
            out.read_dir_errors += 1;
            Ok(None)
        }
    }
}

pub(super) struct State {
    /// The entries to hold back until it's clear what to do with them.
    on_hold: Vec<HeldEntry>,
    /// The path the user is currently in, as seen from the workdir root.
    worktree_relative_current_dir: Option<PathBuf>,
}

struct HeldEntry {
    entry: Entry,
    /// True when the walk knows this subtree has no non-directory entries matching the pathspec.
    ///
    /// Setting [`entry::Property::EmptyDirectory`] would hide a collapsed ignored directory
    /// when empty directories are filtered. A collapsed untracked directory can carry that
    /// property even when its subtree contains ignored files.
    ///
    /// This flag carries known emptiness through collapse. With `d/empty/` beside an ignored
    /// `d/cache/` containing only an empty `leaf/`, the parent can see that the collapsed
    /// `cache/` contributes no files and suppress an ignored summary for `d/`.
    subtree_is_empty: bool,
}

impl State {
    fn hold(&mut self, rela_path: &BStr, info: classify::Outcome, subtree_is_empty: bool) {
        self.on_hold.push(HeldEntry {
            entry: EntryRef::from_outcome(Cow::Borrowed(rela_path), info).into_owned(),
            subtree_is_empty,
        });
    }

    /// Hold the entry with the given `status` if it's a candidate for collapsing the containing directory.
    fn held_for_directory_collapse(&mut self, rela_path: &BStr, info: classify::Outcome, opts: &Options<'_>) -> bool {
        if opts.should_hold(info.status) {
            self.hold(rela_path, info, info.property == Some(entry::Property::EmptyDirectory));
            true
        } else {
            false
        }
    }

    /// Keep track of state we need to later resolve the state.
    /// Top-level directories are special, as they don't fold.
    fn mark(&self, may_collapse: bool) -> Mark {
        Mark {
            start_index: self.on_hold.len(),
            may_collapse,
        }
    }

    pub(super) fn new(worktree_root: &Path, current_dir: &Path, is_delete_mode: bool) -> Self {
        let worktree_relative_current_dir = if is_delete_mode {
            gix_path::realpath_opts(worktree_root, current_dir, gix_path::realpath::MAX_SYMLINKS)
                .ok()
                .and_then(|real_worktree_root| current_dir.strip_prefix(real_worktree_root).ok().map(ToOwned::to_owned))
                .map(|relative_cwd| worktree_root.join(relative_cwd))
        } else {
            None
        };
        Self {
            on_hold: Vec::new(),
            worktree_relative_current_dir,
        }
    }

    /// Returns `true` if the worktree-relative `directory_to_traverse` is not the current working directory.
    /// This is only the case when
    pub(super) fn may_collapse(&self, directory_to_traverse: &Path) -> bool {
        self.worktree_relative_current_dir
            .as_ref()
            .is_none_or(|cwd| cwd != directory_to_traverse)
    }

    pub(super) fn emit_remaining(
        &mut self,
        may_collapse: bool,
        opts: Options<'_>,
        out: &mut walk::Outcome,
        delegate: &mut dyn walk::Delegate,
    ) -> Result<()> {
        let _ = Mark {
            start_index: 0,
            may_collapse,
        }
        .emit_all_held(self, opts, out, delegate)?;
        debug_assert!(self.on_hold.is_empty(), "BUG: after emission, on hold must be empty");
        Ok(())
    }
}

struct Mark {
    start_index: usize,
    may_collapse: bool,
}

impl Mark {
    #[expect(clippy::too_many_arguments)]
    fn reduce_held_entries(
        mut self,
        num_entries: usize,
        state: &mut State,
        prevent_collapse: &mut bool,
        dir_path: &Path,
        dir_rela_path: &BStr,
        dir_info: classify::Outcome,
        opts: Options<'_>,
        out: &mut walk::Outcome,
        ctx: &mut Context<'_>,
        delegate: &mut dyn walk::Delegate,
    ) -> Result<Action> {
        if num_entries == 0 {
            let empty_info = classify::Outcome {
                property: {
                    assert_ne!(
                        dir_info.disk_kind,
                        Some(entry::Kind::Repository),
                        "BUG: it shouldn't be possible to classify an empty dir as repository"
                    );
                    if !state.may_collapse(dir_path) {
                        *prevent_collapse = true;
                        entry::Property::EmptyDirectoryAndCWD.into()
                    } else if dir_info.property.is_none() {
                        entry::Property::EmptyDirectory.into()
                    } else {
                        dir_info.property
                    }
                },
                pathspec_match: ctx
                    .pathspec
                    .pattern_matching_relative_path(dir_rela_path, Some(true), ctx.pathspec_attributes)
                    .map(|m| m.kind.into()),
                ..dir_info
            };
            if opts.should_hold(empty_info.status) {
                state.hold(dir_rela_path, empty_info, true);
                Ok(std::ops::ControlFlow::Continue(()))
            } else {
                emit_entry(Cow::Borrowed(dir_rela_path), empty_info, None, opts, out, delegate)
            }
        } else if *prevent_collapse {
            self.emit_all_held(state, opts, out, delegate)
        } else if let Some(action) = self.try_collapse(dir_rela_path, dir_info, state, out, opts, ctx, delegate)? {
            Ok(action)
        } else {
            *prevent_collapse = true;
            self.emit_all_held(state, opts, out, delegate)
        }
    }

    fn emit_all_held(
        &mut self,
        state: &mut State,
        opts: Options<'_>,
        out: &mut walk::Outcome,
        delegate: &mut dyn walk::Delegate,
    ) -> Result<Action> {
        for HeldEntry { entry, .. } in state.on_hold.drain(self.start_index..) {
            let info = classify::Outcome::from(&entry);
            let action = emit_entry(Cow::Owned(entry.rela_path), info, None, opts, out, delegate)?;
            if action.is_break() {
                return Ok(action);
            }
        }
        Ok(std::ops::ControlFlow::Continue(()))
    }

    /// Collapse the held entries or leave them on hold for the parent's decision.
    /// On `None`, the caller emits the entries and prevents ancestor collapse.
    #[expect(clippy::too_many_arguments)]
    fn try_collapse(
        &mut self,
        dir_rela_path: &BStr,
        dir_info: classify::Outcome,
        state: &mut State,
        out: &mut walk::Outcome,
        opts: Options<'_>,
        ctx: &mut Context<'_>,
        delegate: &mut dyn walk::Delegate,
    ) -> Result<Option<Action>> {
        if !self.may_collapse || dir_info.status == Status::Tracked {
            return Ok(None);
        }
        // Deletion walks treat exclusion-only pathspecs differently, which is a separate issue and not touched here.
        //
        // Note that an exclusion which matches a directory is not inherited by that directory's contents, so a
        // pathspec like `:(exclude,glob)*` under-reports: entries below an excluded directory still count as
        // selected here. Fixing that belongs in pathspec matching, which has to let a directory exclusion reach
        // the subtree, and not in the walk.
        let only_excludes = opts.for_deletion.is_none() && classify::pathspec_is_only_excludes(ctx);
        let (mut expendable, mut precious, mut untracked, mut empty_untracked, mut entries, mut matching_entries) =
            (0, 0, 0, 0, 0, 0);
        let mut all_empty = true;
        let hide_empty_ignored = opts.hide_empty_ignored_directories();
        for held in &state.on_hold[self.start_index..] {
            let entry = &held.entry;
            if only_excludes && entry.pathspec_match == Some(PathspecMatch::Excluded) {
                // Excluded entries aren't selected at all, and thus can't keep the directory from collapsing.
                continue;
            }
            entries += 1;
            // Collapsed status can count an ignored repository as a single entry.
            if entry.disk_kind == Some(entry::Kind::Repository)
                && !(hide_empty_ignored && matches!(entry.status, Status::Ignored(_)))
            {
                return Ok(None);
            }
            if entry
                .pathspec_match
                .is_some_and(|m| matches!(m, PathspecMatch::Verbatim | PathspecMatch::Excluded))
            {
                return Ok(None);
            }
            matching_entries += usize::from(entry.pathspec_match.is_some_and(|m| !m.should_ignore()));
            all_empty &= held.subtree_is_empty;
            match entry.status {
                Status::Pruned => {
                    unreachable!("BUG: pruned aren't ever held, check `should_hold()`")
                }
                Status::Tracked => { /* causes the folder not to be collapsed */ }
                Status::Ignored(gix_ignore::Kind::Expendable) => expendable += 1,
                Status::Ignored(gix_ignore::Kind::Precious) => precious += 1,
                Status::Untracked => {
                    untracked += 1;
                    empty_untracked += usize::from(entry.property == Some(entry::Property::EmptyDirectory));
                }
            }
        }

        if matching_entries != 0 && matching_entries != entries {
            return Ok(None);
        }

        if opts.emit_ignored.is_none()
            && opts.for_deletion.is_none()
            && untracked == 0
            && expendable + precious == entries
        {
            // A directory whose entries are all ignored has nothing to report when ignored entries aren't
            // emitted at all, so it must not stop an ancestor from collapsing. Otherwise a parent with
            // untracked entries is emitted entry-by-entry where Git shows the collapsed directory.
            // Deletion walks are excluded as they must not lose track of precious files.
            let action = self.emit_all_held(state, opts, out, delegate)?;
            return Ok(Some(action));
        }

        let collapse_untracked = opts.emit_untracked == CollapseDirectory
            && untracked != 0
            && untracked + expendable + precious == entries
            && (opts.for_deletion.is_none()
                || (precious == 0 && expendable == 0)
                || (precious == 0 && opts.emit_ignored.is_some()));
        // Status treats a tree of empty directories and ignored files as having no untracked files.
        let empty_untracked_collapse =
            collapse_untracked && opts.for_deletion.is_none() && empty_untracked == untracked;
        let hide_empty_untracked = empty_untracked_collapse && !opts.emit_empty_directories;
        // Only promote the summary to ignored if some ignored content might remain.
        let entries_for_ignored_collapse = if hide_empty_untracked && !all_empty {
            entries - untracked
        } else {
            entries
        };
        let dir_status = match opts.emit_ignored {
            Some(CollapseDirectory) if expendable != 0 && expendable == entries_for_ignored_collapse => {
                Status::Ignored(gix_ignore::Kind::Expendable)
            }
            Some(CollapseDirectory) if precious != 0 && precious == entries_for_ignored_collapse => {
                Status::Ignored(gix_ignore::Kind::Precious)
            }
            _ if collapse_untracked => Status::Untracked,
            _ => return Ok(None),
        };

        // Git only collapses a directory that the pathspec covers as a whole, and descends into one that merely
        // contains matching entries to list them instead. Ignored directories are collapsed by their ignore
        // status, which is a separate decision that this doesn't touch.
        if dir_status == Status::Untracked && !pathspec_covers_directory(ctx, dir_rela_path) {
            return Ok(None);
        }

        if !only_excludes && !ctx.pathspec.directory_matches_prefix(dir_rela_path, false) {
            return Ok(None);
        }

        // Pathspecs affect the collapse of the next level, hence find the highest-value one.
        let dir_pathspec_match = state.on_hold[self.start_index..]
            .iter()
            .filter_map(|held| held.entry.pathspec_match)
            .max()
            .or_else(|| {
                // Only take directory matches as value if they are above the 'guessed' ones.
                // Otherwise we end up with seemingly matched entries in the parent directory which
                // affects proper folding.
                filter_dir_pathspec(dir_info.pathspec_match)
            });

        // An exclusion-only pathspec selects everything it doesn't exclude, so a collapsed directory is part of
        // the result unless it is excluded itself, and must not be dropped for having no positive match.
        let dir_pathspec_match = if only_excludes {
            match ctx
                .pathspec
                .pattern_matching_relative_path(dir_rela_path, Some(true), ctx.pathspec_attributes)
            {
                Some(m) if m.is_excluded() => Some(PathspecMatch::Excluded),
                _ => Some(PathspecMatch::Always),
            }
        } else {
            dir_pathspec_match
        };

        let collapse_as_empty =
            (dir_status == Status::Untracked && empty_untracked_collapse) || (all_empty && hide_empty_ignored);
        let property = dir_info
            .property
            .or(collapse_as_empty.then_some(entry::Property::EmptyDirectory));
        let preserve_ignored =
            hide_empty_untracked && property == Some(entry::Property::EmptyDirectory) && opts.emit_ignored.is_some();
        let mixed_ignored = expendable != 0 && precious != 0;
        if preserve_ignored && !all_empty && mixed_ignored && opts.emit_ignored == Some(CollapseDirectory) {
            // Ancestors need both ignore kinds to decide whether they can emit an ignored summary.
            return Ok(Some(std::ops::ControlFlow::Continue(())));
        }

        let mut removed_without_emitting = 0;
        let mut action = std::ops::ControlFlow::Continue(());
        for held in state.on_hold.drain(self.start_index..) {
            let entry = held.entry;
            let preserve_entry = preserve_ignored && matches!(entry.status, Status::Ignored(_));
            if action.is_break() || (preserve_entry && held.subtree_is_empty) {
                removed_without_emitting += 1;
                continue;
            }
            let collapsed_directory_status = if preserve_entry {
                None
            } else if opts
                .emit_collapsed
                .is_some_and(|mode| mode == CollapsedEntriesEmissionMode::All || entry.status != dir_status)
            {
                Some(dir_status)
            } else {
                removed_without_emitting += 1;
                continue;
            };
            let info = classify::Outcome::from(&entry);
            action = emit_entry(
                Cow::Owned(entry.rela_path),
                info,
                collapsed_directory_status,
                opts,
                out,
                delegate,
            )?;
        }
        out.seen_entries += removed_without_emitting as u32;

        state.hold(
            dir_rela_path,
            classify::Outcome {
                status: dir_status,
                property,
                pathspec_match: dir_pathspec_match,
                ..dir_info
            },
            all_empty,
        );
        Ok(Some(action))
    }
}

/// Return `true` if `dir_rela_path` is covered as a whole by the pathspec, a precondition for collapsing it
/// into a single entry.
///
/// Git descends into a directory that the pathspec only partially matches and lists the entries that do match,
/// so a directory that merely *contains* matching entries must not be collapsed. A pathspec consisting only of
/// exclusions doesn't restrict the directory at all, but selects everything it doesn't exclude.
fn pathspec_covers_directory(ctx: &mut Context<'_>, dir_rela_path: &BStr) -> bool {
    if ctx.pathspec.patterns().len() == 0 || classify::pathspec_is_only_excludes(ctx) {
        return true;
    }

    if ctx
        .pathspec
        .pattern_matching_relative_path(dir_rela_path, Some(true), ctx.pathspec_attributes)
        .is_some_and(|m| !m.is_excluded())
    {
        return true;
    }

    // A directory is also covered when the pathspec matches it only in its form with a trailing slash,
    // like `d/*` matching `d/`.
    let mut as_directory = BString::from(dir_rela_path.as_bytes());
    as_directory.push(b'/');
    ctx.pathspec
        .pattern_matching_relative_path(as_directory.as_bstr(), Some(true), ctx.pathspec_attributes)
        .is_some_and(|m| !m.is_excluded())
}

fn filter_dir_pathspec(current: Option<PathspecMatch>) -> Option<PathspecMatch> {
    current.filter(|m| {
        matches!(
            m,
            PathspecMatch::Always | PathspecMatch::WildcardMatch | PathspecMatch::Verbatim
        )
    })
}

impl Options<'_> {
    pub(super) fn hide_empty_ignored_directories(&self) -> bool {
        self.emit_ignored == Some(CollapseDirectory) && !self.emit_empty_directories && self.for_deletion.is_none()
    }

    fn should_hold(&self, status: entry::Status) -> bool {
        if status.is_pruned() {
            return false;
        }
        self.emit_ignored == Some(CollapseDirectory) || self.emit_untracked == CollapseDirectory
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directory_read_failures_follow_deletion_policy() -> gix_testtools::TestResult {
        for for_deletion in [None, Some(ForDeletionMode::default())] {
            let mut out = Outcome::default();
            assert_eq!(
                read_dir_result(Ok(42), Path::new("directory"), for_deletion, &mut out)?,
                Some(42),
                "successful reads retain their value in either mode"
            );
            assert_eq!(out.read_dir_errors, 0, "successful reads do not count as errors");
            for kind in [
                io::ErrorKind::NotFound,
                io::ErrorKind::NotADirectory,
                io::ErrorKind::PermissionDenied,
                io::ErrorKind::Interrupted,
                io::ErrorKind::Other,
            ] {
                let mut out = Outcome::default();
                let result = read_dir_result::<()>(
                    Err(io::Error::from(kind)),
                    Path::new("directory"),
                    for_deletion,
                    &mut out,
                );
                if for_deletion.is_some() {
                    let err = result.expect_err("deletion must reject every directory-read failure");
                    assert_eq!(
                        err.downcast_any_ref::<io::Error>().map(io::Error::kind),
                        Some(kind),
                        "the original I/O error stays available for callers"
                    );
                } else {
                    assert_eq!(result?, None, "ordinary walks skip failed reads");
                    assert_eq!(out.read_dir_errors, 1, "each failed read marks the listing incomplete");
                }
            }
        }
        Ok(())
    }
}
