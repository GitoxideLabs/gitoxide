use std::{
    borrow::Cow,
    fs::FileType,
    io,
    path::{Path, PathBuf},
};

use bstr::{BStr, BString, ByteSlice};
use gix_error::{Result, ResultExt, message};
use gix_fs::symlink::Junctions;
use gix_pathspec::search::DirectoryMatch;

use crate::{
    Entry, EntryRef, entry,
    entry::PathspecMatch,
    walk::{self, CachedEntryKind, Delegate, ForDeletionMode, IgnoredDirectories, Options, function::can_recurse},
};

pub(super) struct Context<'a> {
    pub walk: walk::Context<'a>,
    pub resolved_worktree_root: Option<PathBuf>,
    pub protected_git_dir: Option<PathBuf>,
    pub protected_current_dir: Option<PathBuf>,
}

impl Context<'_> {
    pub(super) fn relative_path_for_protection<'a>(
        &self,
        path: &'a Path,
        relative: &'a BStr,
        options: Options<'_>,
    ) -> Result<Cow<'a, BStr>> {
        if options.protected_paths.is_some()
            && let Some(root) = self.resolved_worktree_root.as_ref()
            && let Ok(path) = path.strip_prefix(root)
        {
            // Unlike the repository-relative path, the resolved path still has its on-disk spelling.
            let path = if options.precompose_unicode {
                gix_utils::str::precompose_path(path.into())
            } else {
                path.into()
            };
            return gix_path::into_bstr(path).map(gix_path::to_unix_separators_on_windows);
        }
        Ok(Cow::Borrowed(relative))
    }
}

pub(super) fn disk_kind<P: AsRef<Path>>(
    file_type: FileType,
    junctions: Junctions,
    path: impl FnOnce() -> P,
) -> entry::Kind {
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileTypeExt;

        if matches!(junctions, Junctions::Allow)
            && file_type.is_symlink_dir()
            && gix_fs::symlink::is_directory_junction(path().as_ref())
        {
            return entry::Kind::Directory;
        }
    }
    #[cfg(not(windows))]
    let _ = (junctions, path);
    file_type.into()
}

impl walk::Context<'_> {
    pub(super) fn match_pathspec(
        &mut self,
        path: &BStr,
        kind: Option<CachedEntryKind>,
        parent_covers_immediate_files: bool,
    ) -> Result<DirectoryMatch<'_>> {
        if kind == Some(entry::Kind::Directory.into()) {
            return self.pathspec.match_directory(path, self.pathspec_attributes);
        }
        let matched = if parent_covers_immediate_files
            && matches!(
                kind,
                Some(CachedEntryKind::Known(entry::Kind::File | entry::Kind::Symlink) | CachedEntryKind::FileOrSymlink)
            ) {
            self.pathspec.match_file_for_collapse(path, self.pathspec_attributes)?
        } else {
            self.pathspec.pattern_matching_relative_path(
                path,
                kind.map(CachedEntryKind::is_dir),
                self.pathspec_attributes,
            )?
        };
        Ok(DirectoryMatch {
            matched,
            ..Default::default()
        })
    }

    pub(super) fn excluded_kind(
        &mut self,
        rela_path: &BStr,
        path: &Path,
        kind: Option<CachedEntryKind>,
        symlinks_to_directories_are_ignored_like_directories: bool,
    ) -> Result<Option<gix_ignore::Kind>> {
        let Some(stack) = self.excludes.as_mut().filter(|_| !rela_path.is_empty()) else {
            return Ok(None);
        };
        let is_dir =
            if symlinks_to_directories_are_ignored_like_directories && kind == Some(entry::Kind::Symlink.into()) {
                path.metadata().ok().map(|md| md.is_dir())
            } else {
                kind.map(CachedEntryKind::is_dir)
            };
        stack
            .at_entry(rela_path, is_dir.map(is_dir_to_mode), self.objects)
            .map(|platform| platform.excluded_kind())
            .or_raise(|| message("Failed to update the excludes stack to see if a path is excluded"))
    }
}

/// Classify the requested starting path up to the first entry that cannot be traversed.
/// Return its disk path, leaving `buf` with the corresponding repository-relative path.
pub fn root(
    worktree_root: &Path,
    buf: &mut BString,
    worktree_relative_root: &Path,
    options: Options<'_>,
    ctx: &mut Context<'_>,
    delegate: &mut dyn Delegate,
) -> Result<(Outcome, bool, PathBuf)> {
    buf.clear();
    let mut last_length = None;
    let kind_at = |path: &Path| {
        path.symlink_metadata()
            .ok()
            .map(|metadata| disk_kind(metadata.file_type(), options.junctions, || path))
    };
    // These initial values kick in if worktree_relative_root.is_empty();
    let file_kind = kind_at(worktree_root);
    let mut path_buf = ctx
        .resolved_worktree_root
        .clone()
        .unwrap_or_else(|| worktree_root.to_owned());
    let mut out = path(
        &mut path_buf,
        buf,
        0,
        file_kind,
        || Ok(None),
        false,
        options,
        ctx.walk.index.entries(),
        ctx,
    )?;
    if options.for_deletion.is_some() && out.status.is_pruned() {
        return Ok((out, false, path_buf));
    }
    let worktree_root_is_repository = out
        .disk_kind
        .is_some_and(|kind| matches!(kind, entry::Kind::Repository));

    for component in worktree_relative_root.components() {
        if options.for_deletion.is_some()
            && !can_recurse(
                buf.as_bstr(),
                buf.is_empty().then_some(worktree_root),
                &mut out,
                options,
                worktree_root_is_repository && buf.is_empty(),
                delegate,
            )
        {
            break;
        }
        if last_length.is_some() {
            buf.push(b'/');
        }
        path_buf.push(component);
        buf.extend_from_slice(
            gix_path::os_str_into_bstr(component.as_os_str())
                .or_raise(|| message("Could not encode traversal root component").with("path", path_buf.as_path()))?,
        );
        let file_kind = kind_at(&path_buf);
        if options.for_deletion.is_some() && file_kind == Some(entry::Kind::Directory) {
            // Caller-supplied components can use alternate spellings. Directory entries
            // discovered during recursion already have their on-disk names.
            path_buf = path_buf
                .canonicalize()
                .or_raise(|| message("Could not resolve the directory").with("path", path_buf.as_path()))?;
        }

        out = path(
            &mut path_buf,
            buf,
            last_length.map(|l| l + 1 /* slash */).unwrap_or_default(),
            file_kind,
            || Ok(None),
            out.covers_immediate_files,
            options,
            ctx.walk.index.entries(),
            ctx,
        )?;
        if !out.can_recurse(worktree_root_is_repository && options.for_deletion.is_none()) {
            break;
        }
        last_length = Some(buf.len());
    }
    Ok((out, worktree_root_is_repository, path_buf))
}
/// The product of [`path()`] calls.
#[derive(Debug, Copy, Clone)]
pub struct Outcome {
    /// The computed status of an entry. It can be seen as aggregate of things we know about an entry.
    pub status: entry::Status,
    /// An additional property.
    pub property: Option<entry::Property>,
    /// What the entry is on disk, or `None` if we aborted the classification early or an IO-error occurred
    /// when querying the disk.
    ///
    /// Note that the index is used to avoid disk access provided its entries are marked uptodate
    /// (possibly by a prior call to update the status).
    pub disk_kind: Option<entry::Kind>,
    /// What the entry looks like in the index, or `None` if we aborted early.
    pub index_kind: Option<entry::Kind>,
    /// If a pathspec matched, this is how it matched. Maybe `None` if computation didn't see the need to evaluate it.
    pub pathspec_match: Option<PathspecMatch>,
    /// A directory-only operand allows this directory to summarize its immediate files during cleanup.
    pub(super) covers_immediate_files: bool,
    pub(super) is_current_dir: bool,
    pub(super) ignored_directory: IgnoredDirectoryAction,
}

#[derive(Default, Debug, Copy, Clone, PartialEq, Eq)]
pub(super) enum IgnoredDirectoryAction {
    #[default]
    Opaque,
    CheckForContent,
    Recurse,
}

impl Outcome {
    pub(super) fn can_recurse(self, worktree_root_is_repository: bool) -> bool {
        let is_dir_on_disk = self
            .disk_kind
            .is_some_and(|kind| kind.is_recursable_dir() || worktree_root_is_repository && kind.is_dir());
        is_dir_on_disk
            && match self.status {
                entry::Status::Pruned => false,
                // Tracked directories cannot be deletion candidates. Check their children
                // independently, since an exclusion can match just the directory name.
                entry::Status::Tracked => true,
                entry::Status::Untracked => self.pathspec_match != Some(PathspecMatch::Excluded),
                entry::Status::Ignored(_) => self.ignored_directory == IgnoredDirectoryAction::Recurse,
            }
    }

    fn with_status(mut self, status: entry::Status) -> Self {
        self.status = status;
        self
    }

    fn with_kind(mut self, disk_kind: Option<entry::Kind>, index_kind: Option<entry::Kind>) -> Self {
        self.disk_kind = disk_kind;
        self.index_kind = index_kind;
        self
    }
}

impl From<&Entry> for Outcome {
    fn from(e: &Entry) -> Self {
        Outcome {
            status: e.status,
            property: e.property,
            disk_kind: e.disk_kind,
            index_kind: e.index_kind,
            pathspec_match: e.pathspec_match,
            covers_immediate_files: false,
            is_current_dir: false,
            ignored_directory: Default::default(),
        }
    }
}

impl<'a> EntryRef<'a> {
    pub(super) fn from_outcome(rela_path: Cow<'a, BStr>, info: crate::walk::classify::Outcome) -> Self {
        EntryRef {
            rela_path,
            property: info.property,
            status: info.status,
            disk_kind: info.disk_kind,
            index_kind: info.index_kind,
            pathspec_match: info.pathspec_match,
        }
    }
}

/// Figure out what to do with `rela_path`, provided as worktree-relative path, with `disk_file_type` if it is known already
/// as it helps to match pathspecs correctly, which can be different for directories.
/// `path` is a disk-accessible variant of `rela_path` which is within the `worktree_root`, and will be modified temporarily but remain unchanged.
/// During deletion walks, directory paths extend a resolved parent path with the on-disk name.
///
/// Note that `rela_path` is used as buffer for convenience, but will be left as is when this function returns.
/// `filename_start_idx` is the index at which the filename begins, i.e. `a/b` has `2` as index.
/// It may resemble a directory on the way to a leaf (like a file)
///
/// Returns `(status, file_kind, pathspec_matches_how)` to identify the `status` on disk, along with a classification `file_kind`,
/// and if `file_kind` is not a directory, the way the pathspec matched with `pathspec_matches_how`.
///
/// Note that non-files are pruned by default.
#[expect(clippy::too_many_arguments)]
pub fn path(
    path: &mut PathBuf,
    rela_path: &mut BString,
    filename_start_idx: usize,
    disk_kind: Option<entry::Kind>,
    on_demand_disk_kind: impl FnOnce() -> io::Result<Option<CachedEntryKind>>,
    parent_covers_immediate_files: bool,
    options: Options<'_>,
    index_entries: &[gix_index::Entry],
    ctx: &mut Context<'_>,
) -> Result<Outcome> {
    let (is_protected_path, contains_protected_path) = if options.for_deletion.is_some() {
        let relative = ctx.relative_path_for_protection(path, rela_path.as_bstr(), options)?;
        (
            options.is_protected_path(&relative),
            disk_kind.is_none_or(|kind| kind.is_dir()) && options.contains_protected_path(&relative),
        )
    } else {
        (false, false)
    };
    let Context {
        walk: ctx,
        protected_git_dir,
        protected_current_dir,
        ..
    } = ctx;
    let Options {
        ignore_case,
        recurse_repositories,
        for_deletion,
        classify_untracked_bare_repositories,
        symlinks_to_directories_are_ignored_like_directories,
        ..
    } = options;
    let disk_kind_or_read = || {
        if disk_kind.is_some() {
            return Ok(disk_kind.map(Into::into));
        }
        on_demand_disk_kind().or_raise(|| message!("Could not determine the type of {path:?}"))
    };
    let mut out = Outcome {
        status: entry::Status::Pruned,
        property: None,
        disk_kind,
        index_kind: None,
        pathspec_match: None,
        covers_immediate_files: false,
        is_current_dir: false,
        ignored_directory: Default::default(),
    };
    if is_protected_path {
        let kind = disk_kind_or_read()?;
        out.pathspec_match = ctx
            .match_pathspec(rela_path.as_bstr(), kind, parent_covers_immediate_files)?
            .matched
            .map(Into::into);
        return Ok(out.with_kind(kind.and_then(CachedEntryKind::known), None));
    }
    if is_eq(rela_path[filename_start_idx..].as_bstr(), ".git", ignore_case) {
        out.pathspec_match = ctx
            .pathspec
            .pattern_matching_relative_path(
                rela_path.as_bstr(),
                disk_kind.map(|ft| ft.is_dir()),
                ctx.pathspec_attributes,
            )?
            .map(Into::into);
        if for_deletion.is_some()
            && let Some(excluded) = ctx
                .excluded_kind(rela_path.as_bstr(), path, disk_kind.map(Into::into), false)?
                .filter(|_| filename_start_idx > 0)
        {
            out.disk_kind = disk_kind_or_read()?.and_then(CachedEntryKind::known);
            if matches!(out.disk_kind, Some(entry::Kind::File | entry::Kind::Symlink)) {
                out.status = entry::Status::Ignored(excluded);
            }
        }
        out.property = entry::Property::DotGit.into();
        return Ok(out);
    }
    let pathspec_could_match = parent_covers_immediate_files
        || ctx
            .pathspec
            .can_match_relative_path(rela_path.as_bstr(), disk_kind.map(|ft| ft.is_dir()));
    if !pathspec_could_match {
        return Ok(out.with_status(entry::Status::Pruned));
    }

    let (uptodate_index_kind, mut index_kind, property) = resolve_file_type_with_index(
        rela_path,
        ctx.index,
        index_entries,
        ctx.ignore_case_index_lookup.filter(|_| ignore_case),
    );
    // The directory entry's type determines whether a deletion walk can descend.
    let observed = match uptodate_index_kind.filter(|kind| for_deletion.is_none() || !kind.is_dir()) {
        Some(kind) => Some(kind.into()),
        None => disk_kind_or_read()?,
    };
    let is_directory = observed.map(CachedEntryKind::is_dir);
    let mut kind = observed.and_then(CachedEntryKind::known);
    let (contains_git_dir, contains_current_dir) = if (protected_git_dir.is_some() || protected_current_dir.is_some())
        && (kind.is_some_and(|kind| kind.is_dir()) || rela_path.is_empty())
    {
        let real_path = path.as_path();
        if protected_git_dir
            .as_ref()
            .is_some_and(|git_dir| real_path.starts_with(git_dir))
        {
            return Ok(out.with_kind(kind, index_kind));
        }
        out.is_current_dir = protected_current_dir.as_deref() == Some(real_path);
        (
            protected_git_dir
                .as_ref()
                .is_some_and(|git_dir| git_dir.starts_with(real_path)),
            protected_current_dir
                .as_ref()
                .is_some_and(|cwd| cwd.starts_with(real_path)),
        )
    } else {
        (false, false)
    };
    if kind == Some(entry::Kind::Directory) && index_kind.is_some_and(|kind| !kind.is_dir()) {
        // A conflict can index both a file and its children; keep the directory tracked.
        let has_indexed_children = if let Some(lookup) = ctx.ignore_case_index_lookup.filter(|_| ignore_case) {
            ctx.index
                .path_is_directory_icase(rela_path.as_bstr(), ignore_case, lookup)
        } else {
            rela_path.push(b'/');
            let has_children = ctx.index.prefixed_entries_range(rela_path.as_bstr()).is_some();
            rela_path.pop();
            has_children
        };
        if has_indexed_children {
            index_kind = Some(entry::Kind::Directory);
        }
    }

    let kind_for_pathspec = if kind == Some(entry::Kind::Directory) && index_kind == Some(entry::Kind::Repository) {
        Some(entry::Kind::Repository.into())
    } else {
        observed
    };
    let DirectoryMatch {
        matched,
        matched_directory_glob,
    } = ctx.match_pathspec(rela_path.as_bstr(), kind_for_pathspec, parent_covers_immediate_files)?;
    out.pathspec_match = matched.map(Into::into);
    if for_deletion.is_some() && kind == Some(entry::Kind::Untrackable) {
        return Ok(out.with_kind(kind, index_kind));
    }

    if options.is_linked_worktree(rela_path.as_bstr()) {
        return Ok(out
            .with_kind(Some(entry::Kind::Repository), None)
            .with_status(entry::Status::Tracked));
    }

    let maybe_status = if property.is_none() {
        (index_kind == Some(entry::Kind::Repository) || index_kind.map(|k| k.is_dir()) == is_directory)
            .then_some(entry::Status::Tracked)
    } else {
        out.property = property;
        Some(entry::Status::Pruned)
    };

    if let Some(status) = maybe_status {
        if kind == Some(entry::Kind::Directory) && index_kind == Some(entry::Kind::Repository) && !recurse_repositories
        {
            // A gitlink remains a repository boundary even when its checkout is missing.
            kind = Some(entry::Kind::Repository);
        }
        return Ok(out.with_status(status).with_kind(kind, index_kind));
    }

    out.covers_immediate_files = for_deletion.is_some() && matched_directory_glob;

    let excluded = ctx.excluded_kind(
        rela_path.as_bstr(),
        path,
        observed,
        symlinks_to_directories_are_ignored_like_directories,
    )?;
    let mut maybe_upgrade_to_repository = |current_kind, find_harder: bool| {
        maybe_upgrade_to_repository(
            current_kind,
            find_harder,
            recurse_repositories,
            path,
            ctx.current_dir,
            ctx.git_dir_realpath,
        )
    };
    let status = if let Some(excluded) = excluded {
        if kind == Some(entry::Kind::Directory) {
            if let Some(mode) = for_deletion {
                if mode == ForDeletionMode::OpaqueIgnoredDirectories
                    && options.ignored_for_deletion.contains(excluded)
                    && !contains_git_dir
                    && !contains_current_dir
                    && !contains_protected_path
                    && ctx.pathspec.covers_directory(rela_path.as_bstr())
                {
                    return Ok(out
                        .with_status(entry::Status::Ignored(excluded))
                        .with_kind(kind, index_kind));
                }
                // Descendants of an expendable directory can still be precious.
                let inspect_for_deletion = options.ignored_for_deletion.contains(excluded)
                    || options.ignored_for_deletion.contains(gix_ignore::Kind::Precious);
                let find_repositories = matches!(
                    mode,
                    ForDeletionMode::FindNonBareRepositoriesInIgnoredDirectories
                        | ForDeletionMode::FindRepositoriesInIgnoredDirectories
                );
                let find_bare = inspect_for_deletion
                    || mode == ForDeletionMode::FindRepositoriesInIgnoredDirectories
                    || !find_repositories && out.pathspec_match.is_some_and(|m| m != PathspecMatch::Excluded);
                if find_bare || find_repositories {
                    kind = maybe_upgrade_to_repository(kind, find_bare);
                }
                if kind == Some(entry::Kind::Directory)
                    && out.pathspec_match != Some(PathspecMatch::Excluded)
                    && (inspect_for_deletion || find_repositories || contains_protected_path)
                {
                    out.ignored_directory = IgnoredDirectoryAction::Recurse;
                }
            } else if let IgnoredDirectories::Inspect { check_empty } = options.ignored_directories
                && out.pathspec_match != Some(PathspecMatch::Excluded)
            {
                // A pathspec chooses what to look for once the walk permits inspection.
                let recurse = out.pathspec_match != Some(PathspecMatch::Always)
                    || options.preserve_pathspec_exclusions
                        && ctx.pathspec.could_exclude_in_directory(rela_path.as_bstr());
                if recurse || check_empty {
                    kind = maybe_upgrade_to_repository(kind, false);
                    if kind == Some(entry::Kind::Directory) {
                        out.ignored_directory = if recurse {
                            IgnoredDirectoryAction::Recurse
                        } else {
                            IgnoredDirectoryAction::CheckForContent
                        };
                    }
                }
            }
        }
        entry::Status::Ignored(excluded)
    } else if kind.is_some_and(|ft| ft.is_dir()) {
        kind = maybe_upgrade_to_repository(kind, classify_untracked_bare_repositories || for_deletion.is_some());
        entry::Status::Untracked
    } else if out.pathspec_match.is_none() && !parent_covers_immediate_files {
        entry::Status::Pruned
    } else {
        entry::Status::Untracked
    };
    if for_deletion.is_some()
        && kind == Some(entry::Kind::Repository)
        && !rela_path.is_empty()
        && out.pathspec_match != Some(PathspecMatch::Excluded)
        && (out.pathspec_match.is_none() || contains_current_dir)
    {
        // Cleanup can remove an opaque repository as a single entry.
        return Ok(out.with_kind(kind, index_kind));
    }
    let mut out = out.with_status(status).with_kind(kind, index_kind);
    if contains_git_dir && !rela_path.is_empty() && !out.can_recurse(false) {
        // An opaque directory would also remove the Git directory it contains.
        out.status = entry::Status::Pruned;
    }
    Ok(out)
}

pub fn maybe_upgrade_to_repository(
    current_kind: Option<entry::Kind>,
    find_harder: bool,
    recurse_repositories: bool,
    path: &mut PathBuf,
    current_dir: &Path,
    git_dir_realpath: &Path,
) -> Option<entry::Kind> {
    if recurse_repositories {
        return current_kind;
    }
    if find_harder {
        let mut is_nested_repo = gix_discover::is_git(path).is_ok();
        if is_nested_repo {
            let git_dir_is_our_own = gix_path::realpath_opts(path, current_dir, gix_path::realpath::MAX_SYMLINKS)
                .ok()
                .is_some_and(|realpath_candidate| realpath_candidate == git_dir_realpath);
            is_nested_repo = !git_dir_is_our_own;
        }
        if is_nested_repo {
            return Some(entry::Kind::Repository);
        }
    }
    path.push(gix_discover::DOT_GIT_DIR);
    let mut is_nested_nonbare_repo = gix_discover::is_git(path).is_ok();
    if is_nested_nonbare_repo {
        let git_dir_is_our_own = gix_path::realpath_opts(path, current_dir, gix_path::realpath::MAX_SYMLINKS)
            .ok()
            .is_some_and(|realpath_candidate| realpath_candidate == git_dir_realpath);
        is_nested_nonbare_repo = !git_dir_is_our_own;
    }
    path.pop();

    if is_nested_nonbare_repo {
        Some(entry::Kind::Repository)
    } else {
        current_kind
    }
}

/// Note that `rela_path` is used as buffer for convenience, but will be left as is when this function returns.
/// Also note `maybe_file_type` will be `None` for entries that aren't up-to-date and files, for directories at least one entry must be uptodate.
/// Returns `(maybe_file_type, Option<index_file_type>, flags)`, with the last option being a flag set only for sparse directories in the index.
/// `index_file_type` is the type of `rela_path` as available in the index.
///
/// ### Shortcoming
///
/// In case-insensitive mode, if there is an entry `d` and a `D/a` both in the index, we will always find the file `d` first, and always consider
/// the entry as not uptodate, while classifying it as file (the first one we found). As quite a huge exception, this isn't properly represented
/// in the data model, and we emit a trace to make it more obvious when it happens, in case this leads to less expected results.
fn resolve_file_type_with_index(
    rela_path: &mut BString,
    index: &gix_index::State,
    index_entries: &[gix_index::Entry],
    ignore_case: Option<&gix_index::AccelerateLookup<'_>>,
) -> (Option<entry::Kind>, Option<entry::Kind>, Option<entry::Property>) {
    // The worktree root has no index entry, so classifying it needs no path lookup.
    if rela_path.is_empty() {
        return (None, None, None);
    }
    // TODO: either get this to work for icase as well, or remove the need for it. Logic is different in both branches.
    let mut special_property = None;

    fn entry_to_kinds(entry: &gix_index::Entry) -> (Option<entry::Kind>, Option<entry::Kind>) {
        let kind = if entry.mode.is_submodule() {
            entry::Kind::Repository.into()
        } else if entry.mode.contains(gix_index::entry::Mode::FILE) {
            entry::Kind::File.into()
        } else if entry.mode.contains(gix_index::entry::Mode::SYMLINK) {
            entry::Kind::Symlink.into()
        } else {
            None
        };
        (
            kind.filter(|_| {
                entry
                    .flags
                    .intersects(gix_index::entry::Flags::UPTODATE | gix_index::entry::Flags::ASSUME_VALID)
            }),
            kind,
        )
    }

    fn icase_directory_to_kinds(dir: Option<&gix_index::Entry>) -> (Option<entry::Kind>, Option<entry::Kind>) {
        let index_kind = dir.map(|_| entry::Kind::Directory);
        let uptodate_kind = dir
            .filter(|entry| {
                entry
                    .flags
                    .intersects(gix_index::entry::Flags::UPTODATE | gix_index::entry::Flags::ASSUME_VALID)
            })
            .map(|_| entry::Kind::Directory);
        (uptodate_kind, index_kind)
    }

    // TODO(perf): multi-threaded hash-table so it's always used, even for case-sensitive lookups, just like Git does it.
    let (uptodate_kind, index_kind) = if let Some(accelerate) = ignore_case {
        match index.entry_by_path_icase(rela_path.as_bstr(), true, accelerate) {
            None => icase_directory_to_kinds(index.entry_closest_to_directory_or_directory_icase(
                rela_path.as_bstr(),
                true,
                accelerate,
            )),
            Some(entry) => {
                if entry.mode.is_submodule() || entry.mode.is_sparse() {
                    entry_to_kinds(entry)
                } else {
                    let icase_dir =
                        index.entry_closest_to_directory_or_directory_icase(rela_path.as_bstr(), true, accelerate);
                    let directory_matches_exactly = icase_dir.is_some_and(|dir| {
                        let path = dir.path(index);
                        let slash_idx = path.rfind_byte(b'/').expect("dir");
                        path[..slash_idx].as_bstr() == rela_path
                    });
                    if directory_matches_exactly {
                        icase_directory_to_kinds(icase_dir)
                    } else {
                        entry_to_kinds(entry)
                    }
                }
            }
        }
    } else {
        let start = index_entries.partition_point(|entry| entry.path(index) < rela_path.as_bstr());
        let candidates = &index_entries[start..];
        let end = candidates
            .iter()
            .take_while(|entry| entry.path(index) == rela_path)
            .count();
        // Prefer our side's type, but conflicts without ours are tracked as well.
        match &candidates[..end] {
            [] => {
                rela_path.push(b'/');
                let res = index.prefixed_entries_range(rela_path.as_bstr());
                rela_path.pop();

                let mut one_index_signalling_with_cone = None;
                let mut all_excluded_from_worktree_non_cone = false;
                let is_tracked = res.is_some();
                let kind = res
                    .filter(|range| {
                        if range.len() == 1 {
                            one_index_signalling_with_cone = range.start.into();
                        }
                        let entries = &index.entries()[range.clone()];
                        let any_up_to_date = entries
                            .iter()
                            .any(|e| e.flags.contains(gix_index::entry::Flags::UPTODATE));
                        if !any_up_to_date && one_index_signalling_with_cone.is_none() {
                            all_excluded_from_worktree_non_cone = entries
                                .iter()
                                .all(|e| e.flags.contains(gix_index::entry::Flags::SKIP_WORKTREE));
                        }
                        any_up_to_date
                    })
                    .map(|_| entry::Kind::Directory);

                if all_excluded_from_worktree_non_cone
                    || one_index_signalling_with_cone
                        .filter(|_| kind.is_none())
                        .is_some_and(|idx| index.entries()[idx].mode.is_sparse())
                {
                    special_property = Some(entry::Property::TrackedExcluded);
                }
                (kind, is_tracked.then_some(entry::Kind::Directory))
            }
            entries => {
                let entry = entries
                    .iter()
                    .find(|entry| entry.stage() == gix_index::entry::Stage::Ours)
                    .unwrap_or_else(|| &entries[entries.len() - 1]);
                entry_to_kinds(entry)
            }
        }
    };
    (uptodate_kind, index_kind, special_property)
}

fn is_eq(lhs: &BStr, rhs: impl AsRef<BStr>, ignore_case: bool) -> bool {
    if ignore_case {
        lhs.eq_ignore_ascii_case(rhs.as_ref().as_ref())
    } else {
        lhs == rhs.as_ref()
    }
}

fn is_dir_to_mode(is_dir: bool) -> gix_index::entry::Mode {
    if is_dir {
        gix_index::entry::Mode::DIR
    } else {
        gix_index::entry::Mode::FILE
    }
}
