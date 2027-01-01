use std::{
    borrow::Cow,
    ffi::OsStr,
    io,
    path::{Path, PathBuf},
};

use bstr::{BStr, BString, ByteSlice};
use gix_error::{ErrorExt, Result, bail, cancelled, message, validation};

use crate::{
    Entry, EntryRef, entry,
    entry::{PathspecMatch, Status},
    walk,
    walk::{
        Action, CachedEntryKind, Delegate,
        EmissionMode::CollapseDirectory,
        ForDeletionMode, IgnoredForDeletion, Operation, Options, Outcome, classify,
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
    ctx: &mut classify::Context<'_, '_>,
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
    /// A break means an opaque repository contains a path outside the deletion scope.
    CheckDeletion { pathspec: bool, ignored: bool },
}

fn visit(
    mut mode: Mode<'_>,
    current: &mut PathBuf,
    current_bstr: &mut BString,
    ctx: &mut classify::Context<'_, '_>,
    opts: Options<'_>,
    delegate: &mut dyn Delegate,
    out: &mut Outcome,
) -> Result<(Action, bool)> {
    if delegate.should_interrupt() {
        bail!(cancelled("Interrupted"));
    }
    let may_collapse = matches!(&mode, Mode::Entries { mark, .. } if mark.may_collapse);
    let mut cached = ctx
        .walk
        .cached_listing
        .filter(|listing| {
            listing.includes_ignored()
                || (delegate.can_omit_ignored_directories()
                    && opts.emit_ignored.is_none()
                    && opts.ignored_directories == walk::IgnoredDirectories::Opaque
                    && !opts.emit_pruned
                    && !opts.emit_empty_directories
                    && !opts.emit_collapsed
                    && opts.for_deletion.is_none()
                    && ctx.walk.pathspec.patterns().len() == 0
                    && ctx.walk.excludes.is_some())
        })
        .and_then(|listing| {
            listing.directory(current_bstr.as_bstr(), current).filter(|dir| {
                if (!opts.allow_untyped_untracked
                    || opts.symlinks_to_directories_are_ignored_like_directories
                    || opts.for_deletion.is_some())
                    && dir
                        .entries
                        .iter()
                        .any(|(_, kind)| *kind == CachedEntryKind::FileOrSymlink)
                {
                    return false;
                }
                if dir.omitted_tracked {
                    return !listing.includes_ignored()
                        && !opts.emit_tracked
                        && !opts.recurse_repositories
                        && delegate.can_omit_tracked_directories();
                }
                let entries = &dir.entries;
                listing.includes_ignored()
                    || (!entries.is_empty()
                        && (!may_collapse
                            || opts.emit_untracked != CollapseDirectory
                            || entries.iter().all(|(_, kind)| !kind.is_dir())
                            || (!opts.ignore_case
                                && entries.iter().any(|(name, kind)| {
                                    !kind.is_dir()
                                        && !name.eq_ignore_ascii_case(b".git")
                                        && ctx
                                            .walk
                                            .index
                                            .entry_by_path(&gix_path::join_bstr_unix_pathsep(
                                                current_bstr.as_bstr(),
                                                name.as_bstr(),
                                            ))
                                            .is_some_and(|entry| !entry.mode.is_sparse())
                                }))))
            })
        });
    let omitted_tracked = cached.as_ref().is_some_and(|dir| dir.omitted_tracked);
    if cached.is_some() {
        out.cached_dir_listings += 1;
    } else {
        if let Mode::Entries { info, .. } = mode {
            delegate.will_read_directory(EntryRef::from_outcome(Cow::Borrowed(current_bstr.as_bstr()), info));
        }
        out.read_dir_calls += 1;
        if opts.for_deletion.is_none()
            && let Some(dir) = ctx
                .walk
                .cached_listing
                .and_then(|cache| cache.filesystem_directory(current_bstr.as_bstr(), current))
            && !dir.omitted_tracked
            && dir.entries.iter().all(|(_, kind)| kind.known().is_some())
        {
            cached = Some(Cow::Borrowed(dir));
        }
    }
    let disk = if cached.is_some() {
        None
    } else {
        let Some(entries) = read_dir_result(
            gix_fs::read_dir(current, false),
            current,
            current_bstr.as_bstr(),
            opts.for_deletion,
            out,
            delegate,
        )?
        else {
            return Ok((std::ops::ControlFlow::Continue(()), true));
        };
        Some(entries)
    };
    let entries = cached
        .iter()
        .flat_map(|dir| &dir.entries)
        .map(|entry| Ok(DirectoryEntry::Cached(entry)))
        .chain(disk.into_iter().flatten().map(|entry| entry.map(DirectoryEntry::Disk)));

    let index_entries = if opts.ignore_case || current_bstr.is_empty() {
        ctx.walk.index.entries()
    } else {
        current_bstr.push(b'/');
        let entries = ctx
            .walk
            .index
            .prefixed_entries(current_bstr.as_bstr())
            .unwrap_or_default();
        current_bstr.pop();
        entries
    };
    let mut num_entries = usize::from(omitted_tracked);
    let mut prevent_collapse = omitted_tracked;
    let checking_content = matches!(mode, Mode::CheckForContent);
    let covers_immediate_files = matches!(&mode, Mode::Entries { info, .. } if info.covers_immediate_files);
    for entry in entries {
        if delegate.should_interrupt() {
            bail!(cancelled("Interrupted"));
        }
        let Some(entry) = read_dir_result(entry, current, current_bstr.as_bstr(), opts.for_deletion, out, delegate)?
        else {
            // Preserve earlier entries without treating the unreadable directory as empty or collapsible.
            let action = match &mut mode {
                Mode::Entries { mark, state, .. } => mark.emit_all_held(state, opts, out, delegate)?,
                _ => std::ops::ControlFlow::Continue(()),
            };
            return Ok((action, true));
        };
        // Important to count right away, otherwise the directory could be seen as empty even though it's not.
        // That is, this should be independent of the kind.
        num_entries += 1;

        let file_name = entry.file_name()?;
        let file_kind = || match &entry {
            DirectoryEntry::Cached((_, kind)) => Ok(*kind),
            DirectoryEntry::Disk(entry) => entry
                .file_type()
                .map(|kind| classify::disk_kind(kind, opts.junctions, || entry.path()).into()),
        };
        let disk_kind = if !matches!(mode, Mode::Entries { .. }) {
            match file_kind() {
                Ok(kind) => kind.known(),
                Err(err) => {
                    handle_error(
                        &current.join(&file_name),
                        Operation::ClassifyEntry { relative_path: None },
                        err.raise(),
                        opts.for_deletion,
                        out,
                        delegate,
                    )?;
                    prevent_collapse = true;
                    continue;
                }
            }
        } else {
            None
        };
        // The disk path keeps the spelling read from the resolved parent.
        let repo_name = Cow::Borrowed(file_name.as_ref());
        let repo_name = if opts.precompose_unicode {
            gix_utils::str::precompose_os_string(repo_name)
        } else {
            repo_name
        };
        let repo_name = match gix_path::try_os_str_into_bstr(repo_name) {
            Ok(name) => name,
            Err(err) => {
                handle_error(
                    &current.join(&file_name),
                    Operation::EncodeName,
                    err,
                    opts.for_deletion,
                    out,
                    delegate,
                )?;
                prevent_collapse = true;
                continue;
            }
        };
        let prev_len = current_bstr.len();
        if prev_len != 0 {
            current_bstr.push(b'/');
        }
        current_bstr.extend_from_slice(repo_name.as_ref());
        #[cfg(all(unix, not(target_os = "cygwin")))]
        let parent_path_len = current.as_os_str().len();
        current.push(file_name);

        if let Mode::CheckDeletion { pathspec, ignored } = mode {
            let check = Mode::CheckDeletion { pathspec, ignored };
            let protected = disk_kind == Some(entry::Kind::Untrackable)
                || ignored
                    && ctx
                        .walk
                        .excluded_kind(
                            current_bstr.as_bstr(),
                            current,
                            disk_kind.map(Into::into),
                            opts.symlinks_to_directories_are_ignored_like_directories,
                        )?
                        .is_some_and(|kind| !opts.ignored_for_deletion.contains(kind))
                || pathspec
                    && ctx
                        .walk
                        .match_pathspec(current_bstr.as_bstr(), disk_kind.map(Into::into), false)?
                        .matched
                        .is_none_or(|m| m.is_excluded())
                || disk_kind == Some(entry::Kind::Directory)
                    && visit(check, current, current_bstr, ctx, opts, delegate, out)?
                        .0
                        .is_break();
            current_bstr.truncate(prev_len);
            current.pop();
            if protected {
                return Ok((std::ops::ControlFlow::Break(()), false));
            }
            continue;
        }

        let mut info = match classify::path(
            current,
            current_bstr,
            if prev_len == 0 { 0 } else { prev_len + 1 },
            disk_kind,
            || file_kind().map(Some),
            covers_immediate_files,
            opts,
            index_entries,
            ctx,
        ) {
            Ok(info) => info,
            Err(err) if !err.is_cancelled() => {
                handle_error(
                    current,
                    Operation::ClassifyEntry {
                        relative_path: Some(current_bstr.as_bstr()),
                    },
                    err,
                    opts.for_deletion,
                    out,
                    delegate,
                )?;
                current_bstr.truncate(prev_len);
                current.pop();
                prevent_collapse = true;
                continue;
            }
            Err(err) => return Err(err),
        };

        let descend = match &mut mode {
            Mode::Entries { state, .. } => {
                let recurse = can_recurse(current_bstr.as_bstr(), None, &mut info, opts, false, delegate);
                recurse.then(|| Mode::Entries {
                    info,
                    mark: state.mark(!info.is_current_dir),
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
            if let Some(info) = inspect_opaque_directory(current, current_bstr, info, opts, ctx, out, delegate)? {
                // A directory offered for deletion would also remove paths skipped during traversal.
                prevent_collapse |= opts.for_deletion.is_some()
                    && info.status.is_pruned()
                    && info.property != Some(entry::Property::TrackedExcluded);
                prevent_collapse |= (opts.preserve_pathspec_exclusions || opts.for_deletion.is_some())
                    && info.pathspec_match == Some(PathspecMatch::Excluded);
                let hidden_tracked = info.status == Status::Tracked && !opts.emit_tracked;
                prevent_collapse |= hidden_tracked;
                if !hidden_tracked
                    && state.held_for_directory_collapse(current_bstr.as_bstr(), info, covers_immediate_files, &opts)
                {
                    std::ops::ControlFlow::Continue(())
                } else {
                    emit_entry(Cow::Borrowed(current_bstr.as_bstr()), info, None, opts, out, delegate)?
                }
            } else {
                prevent_collapse = true;
                std::ops::ControlFlow::Continue(())
            }
        } else if !info.status.is_pruned() && info.pathspec_match.is_some_and(|m| m != PathspecMatch::Excluded) {
            std::ops::ControlFlow::Break(())
        } else {
            std::ops::ControlFlow::Continue(())
        };
        current_bstr.truncate(prev_len);
        #[cfg(all(unix, not(target_os = "cygwin")))]
        {
            // Restore the known parent bytes without parsing the appended component again.
            let mut path = gix_path::into_bstr(std::mem::take(current))?.into_owned();
            path.truncate(parent_path_len);
            *current = gix_path::from_bstring(path)?;
        }
        #[cfg(not(all(unix, not(target_os = "cygwin"))))]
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
            current_bstr.as_bstr(),
            info,
            opts,
            out,
            delegate,
        )?
    } else {
        std::ops::ControlFlow::Continue(())
    };
    Ok((action, prevent_collapse))
}

/// Check a directory skipped by the main walk before emitting it or using it as a collapse candidate.
pub(super) fn inspect_opaque_directory(
    path: &mut PathBuf,
    relative_path: &mut BString,
    mut info: classify::Outcome,
    opts: Options<'_>,
    ctx: &mut classify::Context<'_, '_>,
    out: &mut Outcome,
    delegate: &mut dyn Delegate,
) -> Result<Option<classify::Outcome>> {
    if opts.for_deletion.is_none()
        && opts.preserve_pathspec_exclusions
        && matches!(info.status, Status::Ignored(_))
        && info.disk_kind.is_some_and(|kind| kind.is_dir())
        && info.pathspec_match != Some(PathspecMatch::Excluded)
        && ctx.walk.pathspec.could_exclude_in_directory(relative_path.as_bstr())
    {
        // A skipped ignored subtree can still contain excluded paths.
        return Ok(None);
    }
    if info.pathspec_match.is_none_or(|m| m == PathspecMatch::Excluded) {
        return Ok(Some(info));
    }
    if opts.for_deletion.is_some()
        && info.disk_kind.is_some_and(|kind| kind.is_dir())
        && matches!(info.status, Status::Ignored(_) | Status::Untracked)
        && opts.contains_protected_path(&ctx.relative_path_for_protection(path, relative_path.as_bstr(), opts)?)
    {
        info.status = Status::Pruned;
        return Ok(Some(info));
    }
    if opts.for_deletion.is_some()
        && info.disk_kind == Some(entry::Kind::Repository)
        && match info.status {
            Status::Untracked => true,
            Status::Ignored(kind) => opts.ignored_for_deletion.contains(kind),
            _ => false,
        }
    {
        let pathspec = !ctx.walk.pathspec.covers_directory(relative_path.as_bstr());
        let ignored = ctx.walk.excludes.is_some() && opts.ignored_for_deletion != IgnoredForDeletion::All;
        let (action, _) = visit(
            Mode::CheckDeletion { pathspec, ignored },
            path,
            relative_path,
            ctx,
            opts,
            delegate,
            out,
        )?;
        if action.is_break() {
            info.status = Status::Pruned;
        }
    } else if info.ignored_directory == classify::IgnoredDirectoryAction::CheckForContent {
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
    relative_path: &BStr,
    for_deletion: Option<ForDeletionMode>,
    out: &mut Outcome,
    delegate: &mut dyn Delegate,
) -> Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(err) => {
            handle_error(
                directory,
                Operation::ReadDirectory { relative_path },
                err.raise(),
                for_deletion,
                out,
                delegate,
            )?;
            Ok(None)
        }
    }
}

fn handle_error(
    path: &Path,
    operation: Operation<'_>,
    error: gix_error::Error,
    for_deletion: Option<ForDeletionMode>,
    out: &mut Outcome,
    delegate: &mut dyn Delegate,
) -> Result<()> {
    let error = error.and_raise(message!("Failed to {}", operation.as_str()).with("path", path));
    if for_deletion.is_some() {
        return Err(error);
    }
    gix_trace::warn!(?path, ?error, "Worktree entry could not be inspected");
    delegate.visit_error(path, operation, error)?;
    out.read_dir_errors += 1;
    Ok(())
}

enum DirectoryEntry<'a> {
    Cached(&'a (BString, CachedEntryKind)),
    Disk(gix_fs::read_dir::DirEntry),
}

impl DirectoryEntry<'_> {
    fn file_name(&self) -> Result<Cow<'_, OsStr>> {
        match self {
            Self::Cached((name, _)) => {
                let path = gix_path::from_byte_slice(name)?;
                if matches!(name.as_slice(), b"" | b"." | b"..")
                    || name.find_byteset(b"/\0").is_some()
                    || ((!cfg!(unix) || cfg!(target_os = "cygwin")) && path.file_name() != Some(path.as_os_str()))
                {
                    bail!(validation(format!(
                        "Cached directory entry '{name}' is not a single file name"
                    )));
                }
                Ok(Cow::Borrowed(path.as_os_str()))
            }
            Self::Disk(entry) => Ok(entry.file_name()),
        }
    }
}

#[derive(Default)]
pub(super) struct State {
    /// The entries to hold back until it's clear what to do with them.
    on_hold: Vec<HeldEntry>,
}

struct HeldEntry {
    entry: Entry,
    /// The entry is selected in its own right or as an immediate file of the directory being summarized.
    selected: bool,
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
    fn hold(&mut self, rela_path: &BStr, info: classify::Outcome, selected: bool, subtree_is_empty: bool) {
        self.on_hold.push(HeldEntry {
            entry: EntryRef::from_outcome(Cow::Borrowed(rela_path), info).into_owned(),
            selected,
            subtree_is_empty,
        });
    }

    /// Hold the entry with the given `status` if it's a candidate for collapsing the containing directory.
    fn held_for_directory_collapse(
        &mut self,
        rela_path: &BStr,
        info: classify::Outcome,
        covers_immediate_files: bool,
        opts: &Options<'_>,
    ) -> bool {
        let selected = match info.pathspec_match {
            Some(PathspecMatch::Excluded) => false,
            Some(_) => true,
            None => covers_immediate_files && matches!(info.disk_kind, Some(entry::Kind::File | entry::Kind::Symlink)),
        };
        if opts.should_hold(info.status) && (opts.for_deletion.is_some() || info.status == Status::Tracked || selected)
        {
            self.hold(
                rela_path,
                info,
                selected,
                info.property == Some(entry::Property::EmptyDirectory),
            );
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
        dir_rela_path: &BStr,
        dir_info: classify::Outcome,
        opts: Options<'_>,
        out: &mut walk::Outcome,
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
                    if dir_info.is_current_dir {
                        *prevent_collapse = true;
                        entry::Property::EmptyDirectoryAndCWD.into()
                    } else if dir_info.property.is_none() {
                        entry::Property::EmptyDirectory.into()
                    } else {
                        dir_info.property
                    }
                },
                ..dir_info
            };
            if state.held_for_directory_collapse(dir_rela_path, empty_info, false, &opts) {
                Ok(std::ops::ControlFlow::Continue(()))
            } else {
                emit_entry(Cow::Borrowed(dir_rela_path), empty_info, None, opts, out, delegate)
            }
        } else if *prevent_collapse {
            self.emit_all_held(state, opts, out, delegate)
        } else if state.on_hold.len() == self.start_index
            && dir_info.status != Status::Tracked
            && opts.for_deletion.is_none()
        {
            // A subtree without reported entries doesn't affect its parent's status summary.
            Ok(std::ops::ControlFlow::Continue(()))
        } else if let Some(action) = self.try_collapse(dir_rela_path, dir_info, state, out, opts, delegate)? {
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
    fn try_collapse(
        &self,
        dir_rela_path: &BStr,
        dir_info: classify::Outcome,
        state: &mut State,
        out: &mut walk::Outcome,
        opts: Options<'_>,
        delegate: &mut dyn walk::Delegate,
    ) -> Result<Option<Action>> {
        if !self.may_collapse || dir_info.status == Status::Tracked {
            return Ok(None);
        }
        let (mut expendable, mut precious, mut untracked, mut empty_untracked, mut entries) = (0, 0, 0, 0, 0);
        let mut all_empty = true;
        let hide_empty_ignored = opts.hide_empty_ignored_directories();
        for held in &state.on_hold[self.start_index..] {
            let entry = &held.entry;
            entries += 1;
            // Collapsed status can count an ignored repository as a single entry.
            if entry.disk_kind == Some(entry::Kind::Repository)
                && !(hide_empty_ignored && matches!(entry.status, Status::Ignored(_)))
            {
                return Ok(None);
            }
            if !held.selected {
                return Ok(None);
            }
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

        let ignored_can_collapse_for_deletion = (expendable == 0
            || opts.ignored_for_deletion.contains(gix_ignore::Kind::Expendable))
            && (precious == 0 || opts.ignored_for_deletion.contains(gix_ignore::Kind::Precious));
        let collapse_untracked = opts.emit_untracked == CollapseDirectory
            && untracked != 0
            && untracked + expendable + precious == entries
            && (opts.for_deletion.is_none() || ignored_can_collapse_for_deletion);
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
            Some(CollapseDirectory)
                if precious != 0
                    && (precious == entries_for_ignored_collapse
                        || opts.for_deletion.is_some()
                            && expendable + precious == entries
                            && ignored_can_collapse_for_deletion) =>
            {
                Status::Ignored(gix_ignore::Kind::Precious)
            }
            _ if collapse_untracked => Status::Untracked,
            _ => return Ok(None),
        };

        match dir_info.pathspec_match {
            Some(PathspecMatch::Excluded) => return Ok(None),
            Some(_) => {}
            // A selected ancestor may still summarize these entries.
            None => return Ok(Some(std::ops::ControlFlow::Continue(()))),
        }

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
            } else if opts.emit_collapsed {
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
                ..dir_info
            },
            true,
            all_empty,
        );
        Ok(Some(action))
    }
}

impl Options<'_> {
    pub(super) fn is_linked_worktree(&self, path: &BStr) -> bool {
        self.worktree_relative_worktree_dirs
            .is_some_and(|worktrees| self.path_set_contains(worktrees, path))
    }

    pub(super) fn is_protected_path(&self, path: &BStr) -> bool {
        self.protected_paths
            .is_some_and(|paths| self.path_set_contains(paths, path))
    }

    fn path_set_contains(&self, paths: &std::collections::BTreeSet<BString>, path: &BStr) -> bool {
        if self.ignore_case {
            paths.iter().any(|p| p.eq_ignore_ascii_case(path))
        } else {
            paths.contains(path)
        }
    }

    pub(super) fn contains_protected_path(&self, directory: &BStr) -> bool {
        [self.worktree_relative_worktree_dirs, self.protected_paths]
            .into_iter()
            .flatten()
            .flatten()
            .any(|path| {
                path.get(directory.len()) == Some(&b'/')
                    && if self.ignore_case {
                        path[..directory.len()].eq_ignore_ascii_case(directory)
                    } else {
                        path.starts_with(directory)
                    }
            })
    }

    fn hide_empty_ignored_directories(&self) -> bool {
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
    fn cached_names_match_native_path_components() -> gix_error::TestResult {
        for name in [
            b"".as_slice(),
            b".",
            b"..",
            b"...",
            b"file",
            b"file.",
            b"file ",
            b"nested/file",
            b"/absolute",
            b"trailing/",
            b"nul\0",
            b"nested\\file",
            b"C:file",
            b"C:\\file",
            b"\\\\server\\file",
            b"\xff",
        ] {
            let expected = gix_path::from_byte_slice(name)
                .is_ok_and(|path| !name.contains(&0) && path.file_name() == Some(path.as_os_str()));
            let cached = (BString::from(name), entry::Kind::File.into());
            assert_eq!(
                DirectoryEntry::Cached(&cached).file_name().is_ok(),
                expected,
                "cached name {name:?} must retain native path validation"
            );
        }
        Ok(())
    }

    #[test]
    fn directory_read_failures_follow_deletion_policy() -> gix_testtools::TestResult {
        for for_deletion in [None, Some(ForDeletionMode::default())] {
            let mut out = Outcome::default();
            let mut delegate = walk::delegate::Collect::default();
            assert_eq!(
                read_dir_result(
                    Ok(42),
                    Path::new("directory"),
                    "directory".into(),
                    for_deletion,
                    &mut out,
                    &mut delegate
                )?,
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
                    "directory".into(),
                    for_deletion,
                    &mut out,
                    &mut delegate,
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
