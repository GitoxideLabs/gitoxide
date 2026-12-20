use std::collections::{BTreeSet, HashMap};

use bstr::{BStr, BString};
use gix_error::Result;
use gix_fs::symlink::Junctions;

use crate::{EntryRef, entry};

/// A type returned by the [`Delegate::emit()`] as passed to [`walk()`](function::walk()).
///
/// Use [`std::ops::ControlFlow::Continue`] to continue the traversal as normal.
/// Use [`std::ops::ControlFlow::Break`] to exit the traversal.
pub type Action = std::ops::ControlFlow<()>;

/// Ready-made delegate implementations.
pub mod delegate {
    use crate::{Entry, EntryRef, entry, walk, walk::Action};

    type Entries = Vec<(Entry, Option<entry::Status>)>;

    /// A [`Delegate`](walk::Delegate) implementation that collects all `entries` along with their directory status, if present.
    ///
    /// Note that this allocates for each entry.
    #[derive(Default)]
    pub struct Collect {
        /// All collected entries, in any order.
        pub unorded_entries: Entries,
    }

    impl Collect {
        /// Return the list of entries that were emitted, sorted ascending by their repository-relative tree path.
        pub fn into_entries_by_path(mut self) -> Entries {
            self.unorded_entries.sort_by(|a, b| a.0.rela_path.cmp(&b.0.rela_path));
            self.unorded_entries
        }
    }

    impl walk::Delegate for Collect {
        fn should_interrupt(&self) -> bool {
            false
        }

        fn can_recurse(&mut self, _entry: EntryRef<'_>, default: bool) -> bool {
            default
        }

        fn can_omit_ignored_directories(&self) -> bool {
            true
        }

        fn can_omit_tracked_directories(&self) -> bool {
            true
        }

        fn emit(&mut self, entry: EntryRef<'_>, dir_status: Option<entry::Status>) -> Action {
            self.unorded_entries.push((entry.to_owned(), dir_status));
            std::ops::ControlFlow::Continue(())
        }
    }
}

/// An operation on a discovered filesystem path that can fail locally during a walk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Operation<'a> {
    /// Open a directory or obtain its next entry.
    ReadDirectory {
        /// The repository-relative Git path of the directory being read.
        relative_path: &'a BStr,
    },
    /// Determine an entry's type, ignore status or pathspec match.
    ClassifyEntry {
        /// The repository-relative Git path of the entry, or `None` if determining its type failed before the path was built.
        relative_path: Option<&'a BStr>,
    },
    /// Convert a native filename to lossless Git path bytes. The entry has no usable Git path.
    EncodeName,
}

impl<'a> Operation<'a> {
    /// Return the affected entry or directory's repository-relative Git path, if available.
    pub fn relative_path(self) -> Option<&'a BStr> {
        match self {
            Self::ReadDirectory { relative_path } => Some(relative_path),
            Self::ClassifyEntry { relative_path } => relative_path,
            Self::EncodeName => None,
        }
    }

    /// Describe the attempted operation for diagnostics.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReadDirectory { .. } => "read the directory",
            Self::ClassifyEntry { .. } => "classify worktree entry",
            Self::EncodeName => "encode worktree name as a Git path",
        }
    }
}

/// A way for the caller to control the traversal based on provided data.
pub trait Delegate {
    /// Return `true` to stop with a cancellation error, even when the walk is not emitting entries.
    /// Return `false` if the delegate does not need to cancel the walk.
    fn should_interrupt(&self) -> bool;

    /// Handle a failure at the native on-disk `path`. Returning `Ok(())` skips the affected entry
    /// or listing, counts it in [`Outcome::read_dir_errors`], and prevents ancestor collapse.
    /// Use [`Operation::relative_path`] to obtain the repository-relative Git path, if available.
    /// By default, directory reads are skipped and classification or encoding failures propagate.
    /// For [`Operation::EncodeName`], `path` retains the original OS spelling. A lossy rendering
    /// can name a different file and must not be used to stage, match, or remove this entry.
    /// A deletion walk propagates the error without calling this method.
    fn visit_error(
        &mut self,
        _path: &std::path::Path,
        operation: Operation<'_>,
        error: gix_error::Error,
    ) -> Result<()> {
        match operation {
            Operation::ReadDirectory { .. } => Ok(()),
            Operation::ClassifyEntry { .. } | Operation::EncodeName => Err(error),
        }
    }

    /// Called for each observed `entry` *inside* a directory, or the directory itself if the traversal is configured
    /// to simplify the result (i.e. if every file in a directory is ignored, emit the containing directory instead
    /// of each file), or if the root of the traversal passes through a directory that can't be traversed.
    ///
    /// It will also be called if the `root` in [`walk()`](crate::walk()) itself is matching a particular status,
    /// even if it is a file.
    ///
    /// Note that tracked entries will only be emitted if [`Options::emit_tracked`] is `true`.
    /// Further, not all pruned entries will be observable as they might be pruned so early that the kind of
    /// item isn't yet known. Pruned entries are also only emitted if [`Options::emit_pruned`] is `true`.
    ///
    /// When [`Options::emit_collapsed`] emits this entry as a member of a collapsed directory,
    /// `collapsed_directory_status` is that directory's status. Otherwise it is `None`.
    fn emit(&mut self, entry: EntryRef<'_>, collapsed_directory_status: Option<entry::Status>) -> Action;

    /// Return `true` to allow partial [`CachedListing`] data to omit ignored or pruned directories.
    ///
    /// Their [`can_recurse`](Self::can_recurse) callbacks may be skipped. Only opt in when these
    /// directories would neither be traversed nor observed by this delegate. Complete listings do
    /// not require this permission, and incompatible walk options still disable partial listings.
    fn can_omit_ignored_directories(&self) -> bool {
        false
    }

    /// Permit skipping callbacks for tracked-only subtrees when tracked entries are hidden.
    fn can_omit_tracked_directories(&self) -> bool {
        false
    }

    /// Observe a directory before reading its entries from the filesystem, including
    /// a [prefetched listing](DirectoryCache::filesystem_directory). Reused
    /// [listings](DirectoryCache::directory) and abbreviated content checks skip this method.
    fn will_read_directory(&mut self, _entry: EntryRef<'_>) {}

    /// Return whether to descend into a physical directory. `default` is the walker's decision
    /// based on the entry and walk options. `entry` carries its actual pathspec match.
    ///
    /// In deletion walks, a delegate can veto descent. A veto prunes the directory and prevents
    /// ancestor collapse. This also applies to ancestors of the traversal root.
    /// For other walks, a delegate can also request descent within the ignored-directory policy.
    /// A directory skipped in the main walk remains eligible for emission. Content checks only
    /// call this at the directory being checked. Partial listings can omit callbacks where
    /// [`can_omit_ignored_directories`](Self::can_omit_ignored_directories) or
    /// [`can_omit_tracked_directories`](Self::can_omit_tracked_directories) permits it.
    fn can_recurse(&mut self, entry: EntryRef<'_>, default: bool) -> bool;
}

/// The way entries are emitted using the [Delegate].
///
/// The choice here controls if entries are emitted immediately, or have to be held back.
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Hash, Ord, PartialOrd)]
pub enum EmissionMode {
    /// Emit each entry as it matches exactly, without doing any kind of simplification.
    ///
    /// Emissions in this mode are happening as they occur, without any buffering or ordering.
    #[default]
    Matching,
    /// Emit only a containing directory if all of its entries are of the same type.
    /// The pathspec must also select the slash-terminated directory path. For deletion, a directory-only
    /// glob without attribute requirements can collapse a directory over its immediate files, subject to exclusions.
    /// Check each subdirectory independently. Individually emitted paths still need their own matches.
    /// Tracked directories remain collapse boundaries even when their tracked entries are missing from disk.
    /// In deletion walks, paths pruned by the pathspec also prevent collapse.
    ///
    /// Note that doing so is more expensive as it requires us to keep track of all entries in the directory structure
    /// until it's clear what to finally emit.
    ///
    /// Use [`Options::emit_empty_directories`] to control whether empty untracked directories are emitted.
    CollapseDirectory,
}

/// How an ordinary walk inspects ignored directories. Deletion walks use [`ForDeletionMode`] instead.
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Hash, Ord, PartialOrd)]
pub enum IgnoredDirectories {
    /// Treat ignored directories as leaves. A pathspec can select the directory itself for
    /// emission without authorizing a walk of its contents.
    ///
    /// Directories with indexed children are classified as tracked before ignore rules apply.
    #[default]
    Opaque,
    /// Look inside ignored directories to answer an explicit pathspec or preserve exclusions.
    Inspect {
        /// Check otherwise skipped directories for contents. This lets collapsed status
        /// omit entirely empty trees. The check stops when it finds a file or repository.
        /// With this disabled, skipped directories are assumed to have contents.
        check_empty: bool,
    },
}

/// How a deletion walk searches for nested repositories in ignored directories.
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Hash, Ord, PartialOrd)]
pub enum ForDeletionMode {
    /// Use the [`IgnoredForDeletion`] scope to decide which ignored directories to search for nested repositories.
    ///
    /// The walker can descend into ignored directories of the kinds selected by
    /// [`Options::ignored_for_deletion`]. When precious entries are selected, it also looks inside
    /// expendable directories because they can contain precious descendants. Pathspec exclusions still restrict descent.
    ///
    /// Unless [`Options::recurse_repositories`] is enabled, the walker checks for both bare and non-bare
    /// repositories before descending. A nested repository prevents its enclosing directories from collapsing into
    /// a single deletion candidate: for example, a repository at `cache/project/` prevents collapse of `cache/`.
    ///
    /// Ignored directories outside the deletion scope are otherwise normally left unexpanded. A non-excluded
    /// pathspec match can still trigger a repository check on the directory itself, but does not by itself trigger
    /// a search of its contents. The explicit search modes broaden the search without changing the deletion scope.
    #[default]
    IgnoredDirectoriesCanHideNestedRepositories,
    /// Instead of skipping over ignored directories entirely, we will dive in and find ignored non-bare repositories
    /// so these are emitted separately and prevent collapsing. Directories selected for deletion are also checked for
    /// bare repositories.
    FindNonBareRepositoriesInIgnoredDirectories,
    /// This is a more expensive form of the above variant as it finds all repositories, bare or non-bare.
    FindRepositoriesInIgnoredDirectories,
    /// Treat selected ignored directories as opaque when the pathspec covers their entire subtree.
    ///
    /// The caller must allow removal of everything inside these directories, including nested repositories,
    /// precious paths and special files. Tracked paths and registered worktrees remain protected, as do the
    /// active Git directory, the current directory, and caller-supplied protected paths.
    /// Contents skipped by this mode are unavailable for individual or collapsed-member emission.
    OpaqueIgnoredDirectories,
}

/// Which kinds of ignored entries the caller intends to delete.
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Hash, Ord, PartialOrd)]
pub enum IgnoredForDeletion {
    /// Neither kind is selected for deletion.
    #[default]
    None,
    /// Include only expendable ignored entries.
    Expendable,
    /// Include only precious ignored entries.
    Precious,
    /// Include both kinds of ignored entries.
    All,
}

impl IgnoredForDeletion {
    fn contains(self, kind: gix_ignore::Kind) -> bool {
        matches!(
            (self, kind),
            (Self::All, _)
                | (Self::Expendable, gix_ignore::Kind::Expendable)
                | (Self::Precious, gix_ignore::Kind::Precious)
        )
    }
}

/// Options for use in [`walk()`](function::walk()) function.
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Hash, Ord, PartialOrd)]
pub struct Options<'a> {
    /// If `true`, the filesystem will store paths as decomposed unicode, i.e. `ä` becomes `"a\u{308}"`, which means that
    /// we have to turn these forms back from decomposed to precomposed unicode before storing it in the index or generally
    /// using it. This also applies to input received from the command-line, so callers may have to be aware of this and
    /// perform conversions accordingly.
    /// If `false`, no conversions will be performed.
    pub precompose_unicode: bool,
    /// If true, the filesystem ignores the case of input, which makes `A` the same file as `a`.
    /// This is also called case-folding.
    /// Note that [pathspecs](Context::pathspec) must also be using the same defaults, which makes them match case-insensitive
    /// automatically.
    pub ignore_case: bool,
    /// If `true`, we will stop figuring out if any directory that is a candidate for recursion is also a nested repository,
    /// which saves time but leads to recurse into it. If `false`, nested repositories will not be traversed.
    pub recurse_repositories: bool,
    /// How to handle Windows directory junctions. Defaults to [`Junctions::Reject`].
    /// With [`Junctions::Allow`], entries reached through a junction retain paths relative to the worktree root,
    /// even if the target lives outside it.
    ///
    /// This setting also applies to [`Self::for_deletion`] walks. With [`Junctions::Allow`], callers must
    /// verify that the emitted paths resolve to intended targets before deleting them.
    pub junctions: Junctions,
    /// Also emit pruned entries and paths without a positive pathspec match for diagnostics.
    pub emit_pruned: bool,
    /// Emit observed ignored entries according to the given mode, or omit them when `None`.
    /// Use [`Self::ignored_directories`] to opt into reading their contents.
    pub emit_ignored: Option<EmissionMode>,
    /// Control inspection of ignored directories in ordinary walks, independently of emission.
    pub ignored_directories: IgnoredDirectories,
    /// Set this when using entries as deletion candidates. In checked modes, directory summaries preserve
    /// unselected paths, repository boundaries, special files and ignored contents that the caller will keep.
    /// Pass absolute worktree, Git directory, current directory and traversal root paths to [`crate::walk()`].
    /// Set [`Self::ignored_for_deletion`] when removing ignored entries.
    /// Supply [`Self::worktree_relative_worktree_dirs`] to protect other checkouts of the same repository
    /// nested within the worktree, including those inside opaque repositories.
    /// Supply [`Self::protected_paths`] for other files or directories that must survive deletion.
    ///
    /// Directory-open and iteration errors abort deletion walks, including errors caused by disappearing paths.
    /// Other walks skip the unreadable directory, report the failure through tracing and
    /// [`Outcome::read_dir_errors`], and prevent its ancestors from collapsing.
    pub for_deletion: Option<ForDeletionMode>,
    /// Keep paths excluded by the pathspec out of collapsed directory summaries.
    /// In ordinary walks, inspect ignored directories with possible exclusions when
    /// [`Self::ignored_directories`] allows it. Otherwise omit those directories and prevent ancestor collapse.
    /// Deletion walks always preserve exclusions.
    ///
    /// # Example
    ///
    /// Suppose `keepme/` contains two untracked files, `remove` and `save`, and
    /// [`Self::emit_untracked`] is [`EmissionMode::CollapseDirectory`]. With pathspecs `keepme`
    /// and `:(exclude)keepme/save`, an ordinary walk may summarize the result as `keepme/`.
    /// Enabling this option makes it report `keepme/remove` instead. A deletion walk offers
    /// `keepme/remove` even with this option disabled, since removing `keepme/` would also
    /// remove the excluded file.
    pub preserve_pathspec_exclusions: bool,
    /// Inspect ignored directories of the selected kinds before offering them for deletion, and
    /// allow entries of those kinds to be combined with untracked entries into a directory candidate.
    /// A repository offered for deletion as a single entry must also honor this scope for its contents.
    /// This scope applies even with [`Self::emit_ignored`] disabled, since an emitted parent directory
    /// can include ignored entries.
    ///
    /// # Examples
    ///
    /// Suppose `build/` contains only the files listed in each column: `new` is untracked,
    /// `cache` is ignored and expendable, and `saved` is ignored and precious. If all paths
    /// are selected and [`Self::emit_untracked`] is [`EmissionMode::CollapseDirectory`],
    /// can the walker return `build/` as one untracked candidate?
    ///
    /// | Setting | `new` only | `new` + `cache` | `new` + `saved` | All three |
    /// | --- | --- | --- | --- | --- |
    /// | [`IgnoredForDeletion::None`] | Yes | No | No | No |
    /// | [`IgnoredForDeletion::Expendable`] | Yes | Yes | No | No |
    /// | [`IgnoredForDeletion::Precious`] | Yes | No | Yes | No |
    /// | [`IgnoredForDeletion::All`] | Yes | Yes | Yes | Yes |
    ///
    /// This setting does not filter individually emitted entries. The caller still decides
    /// which of those entries to delete.
    pub ignored_for_deletion: IgnoredForDeletion,
    /// Find bare repositories in untracked directories during ordinary walks. Deletion walks do this automatically.
    pub classify_untracked_bare_repositories: bool,
    /// If `true`, we will also emit entries for tracked items. Otherwise these will remain 'hidden', even if a pathspec directly
    /// refers to it.
    pub emit_tracked: bool,
    /// Controls the way untracked files are emitted. By default, this is happening immediately and without any simplification.
    pub emit_untracked: EmissionMode,
    /// Permit cached untracked files and symlinks to be emitted with an unknown exact
    /// [disk kind](crate::EntryRef::disk_kind). Deletion and symlink-sensitive walks still obtain their types.
    pub allow_untyped_untracked: bool,
    /// If `true`, also emit directories marked [`EmptyDirectory`](entry::Property::EmptyDirectory).
    /// In non-deletion walks, this includes collapsed untracked directories whose only untracked
    /// contents are empty directories. Those trees can also contain ignored files or directories.
    /// To identify empty ignored trees without enumerating them for emission, use
    /// [`IgnoredDirectories::Inspect`] with `check_empty` enabled.
    /// Ignored repositories count as single entries when [`Self::recurse_repositories`] is `false`.
    pub emit_empty_directories: bool,
    /// Emit members of collapsed directories alongside their summaries, subject to the other
    /// emission options. Defaults to `false`. The [`Delegate::emit()`] callback receives the
    /// summary's status so callers can filter members by status if needed.
    ///
    /// When [`Self::emit_empty_directories`] is `false` and suppresses an empty untracked directory
    /// summary, ignored entries requested via [`Self::emit_ignored`] are emitted as standalone
    /// entries with `collapsed_directory_status` set to `None`.
    pub emit_collapsed: bool,
    /// This is a `libgit2` compatibility flag, and if enabled, symlinks that point to directories will be considered a directory
    /// when checking for exclusion.
    ///
    /// This is relevant if `src2` points to `src`, and is excluded with `src2/`. If `false`, `src2` will not be excluded,
    /// if `true` it will be excluded as the symlink is considered a directory.
    ///
    /// In other words, for Git compatibility this flag should be `false`, the default, for `git2` compatibility it should be `true`.
    pub symlinks_to_directories_are_ignored_like_directories: bool,
    /// The caller-supplied paths of registered checkouts within the worktree being walked.
    ///
    /// They will automatically be detected as 'tracked', but without providing index information (as there is no actual index entry).
    /// Use resolved relative paths with the unicode composition configured by [`Self::precompose_unicode`].
    pub worktree_relative_worktree_dirs: Option<&'a BTreeSet<BString>>,
    /// Existing worktree-relative paths to prune in deletion walks. Their ancestors cannot be
    /// emitted as opaque or collapsed deletion candidates.
    /// Use resolved slash-separated paths without a trailing slash, with the composition set by [`Self::precompose_unicode`].
    pub protected_paths: Option<&'a BTreeSet<BString>>,
}

/// Provide directory listings on demand. The walk uses the filesystem on a miss.
///
/// Implementations must uphold the validity and name requirements of [`CachedListing`].
pub trait DirectoryCache {
    /// Return the immediate entries of a worktree-relative directory, or `None` to read it from disk.
    /// `path` uses repository spelling and is empty for the root. `disk_path` uses the
    /// spelling of the directory being visited. Borrow entries or validate them on demand.
    fn directory(&self, path: &BStr, disk_path: &std::path::Path) -> Option<std::borrow::Cow<'_, CachedDirectory>>;

    /// Supply a complete filesystem read from this traversal when [Self::directory()] couldn't be used.
    /// Called after [Delegate::will_read_directory()] for ordinary reads so observers can record
    /// the same information as for a live read. Include every name in its on-disk spelling
    /// with its exact file type, including ignored and tracked entries. Return `None`
    /// on errors or if the directory has changed since enumeration. Deletion walks bypass this method.
    fn filesystem_directory(&self, _path: &BStr, _disk_path: &std::path::Path) -> Option<&CachedDirectory> {
        None
    }

    /// Whether all listings include ignored and pruned entries. See [`CachedListing::includes_ignored`].
    fn includes_ignored(&self) -> bool {
        false
    }
}

impl DirectoryCache for CachedListing {
    fn directory(&self, path: &BStr, _disk_path: &std::path::Path) -> Option<std::borrow::Cow<'_, CachedDirectory>> {
        self.directories.get(path).map(std::borrow::Cow::Borrowed)
    }

    fn includes_ignored(&self) -> bool {
        self.includes_ignored
    }
}

/// Directory listings whose names and known file types are unchanged.
///
/// Include every immediate tracked and untracked entry, except those covered by
/// [`CachedDirectory::omitted_tracked`]. Names must be single
/// path components and use the Unicode composition selected by [`Options::precompose_unicode`].
/// The caller is responsible for invalidating listings after filesystem, index, or ignore-rule changes,
/// including configuration changes that alter which ignored entries may be omitted.
#[derive(Debug, Default, Clone)]
pub struct CachedListing {
    /// Maps worktree-relative directory paths (empty for the root, `/` separated) to their entries.
    pub directories: HashMap<BString, CachedDirectory>,
    /// Whether the listings also include ignored and otherwise pruned entries, making them complete.
    ///
    /// If `false`, ignored and pruned entries may be omitted. Such listings require the delegate's
    /// [`can_omit_ignored_directories`](Delegate::can_omit_ignored_directories) permission and are only used with an
    /// excludes stack, without pathspecs, and with options that cannot expose or depend on omissions:
    /// no ignored, pruned, empty-directory, or collapsed-child output, and no deletion mode.
    /// Empty partial listings without known tracked contents are read from disk so omitted names cannot make a repository appear empty.
    /// When collapsing untracked directories, partial listings containing subdirectories are also read
    /// from disk, unless the worktree root or a tracked file prevents collapsing. This preserves the distinction
    /// between empty descendants and descendants accompanied by omitted ignored files.
    pub includes_ignored: bool,
}

/// The reusable entries of one directory.
#[derive(Debug, Default, Clone)]
pub struct CachedDirectory {
    /// Immediate entries the walk must classify.
    pub entries: Vec<(BString, CachedEntryKind)>,
    /// At least one tracked file is known to exist beneath this directory, preventing collapse.
    /// A partial listing may then omit tracked files and entire tracked-only subtrees.
    /// Only set this when their existence and the absence of reportable entries have been verified.
    /// Walks that need tracked entries or directory callbacks read these directories from disk.
    pub omitted_tracked: bool,
}

impl From<Vec<(BString, entry::Kind)>> for CachedDirectory {
    fn from(entries: Vec<(BString, entry::Kind)>) -> Self {
        Self {
            entries: entries.into_iter().map(|(name, kind)| (name, kind.into())).collect(),
            omitted_tracked: false,
        }
    }
}

/// Type information available for a cached directory entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum CachedEntryKind {
    /// The exact type is known.
    Known(entry::Kind),
    /// An untracked regular file or symlink, including a symlink pointing to a directory.
    FileOrSymlink,
}

impl From<entry::Kind> for CachedEntryKind {
    fn from(kind: entry::Kind) -> Self {
        Self::Known(kind)
    }
}

impl CachedEntryKind {
    fn is_dir(self) -> bool {
        matches!(self, Self::Known(kind) if kind.is_dir())
    }

    fn known(self) -> Option<entry::Kind> {
        match self {
            Self::Known(kind) => Some(kind),
            Self::FileOrSymlink => None,
        }
    }
}

/// All information that is required to perform a dirwalk, and classify paths properly.
pub struct Context<'a> {
    /// The `git_dir` of the parent repository, after a call to [`gix_path::realpath()`].
    ///
    /// It's used to help us differentiate our own `.git` directory from nested unrelated repositories,
    /// which is needed if `core.worktree` is used to nest the `.git` directory deeper within.
    /// A deletion walk also prunes this directory when it is inside the working tree.
    pub git_dir_realpath: &'a std::path::Path,
    /// The current working directory as returned by `gix_fs::current_dir()` to assure it respects `core.precomposeUnicode`.
    /// It's used to produce the realpath of the git-dir of a repository candidate to assure it's not our own repository.
    ///
    /// It is also used to assure that when the walk is for deletion, that the current working dir will not be collapsed.
    pub current_dir: &'a std::path::Path,
    /// The index to quickly understand if a file or directory is tracked or not.
    ///
    /// ### Important
    ///
    /// The index must have been validated so that each entry that is considered up-to-date will have the [gix_index::entry::Flags::UPTODATE] flag
    /// set. Otherwise the index entry is not considered and a disk-access may occur which is costly.
    pub index: &'a gix_index::State,
    /// A utility to lookup index entries faster, and deal with ignore-case handling.
    ///
    /// Must be set if `ignore_case` is `true`, or else some entries won't be found if their case is different.
    ///
    /// ### Deviation
    ///
    /// Git uses a name-based hash (for looking up entries, not directories) even when operating
    /// in case-sensitive mode. It does, however, skip the directory hash creation (for looking
    /// up directories) unless `core.ignoreCase` is enabled.
    ///
    /// We only use the hashmap when available and when [`ignore_case`](Options::ignore_case) is enabled in the options.
    pub ignore_case_index_lookup: Option<&'a gix_index::AccelerateLookup<'a>>,
    /// A pathspec to use as filter - we only traverse into directories if it matches.
    /// Note that the `ignore_case` setting it uses should match our [Options::ignore_case].
    /// If no such filtering is desired, pass an empty `pathspec` which will match everything.
    pub pathspec: &'a mut gix_pathspec::Search,
    /// The `attributes` callback for use in [gix_pathspec::Search::pattern_matching_relative_path()], which happens when
    /// pathspecs use attributes for filtering.
    /// If `pathspec` isn't empty, this function may be called if pathspecs perform attribute lookups.
    pub pathspec_attributes: &'a mut dyn FnMut(
        &BStr,
        gix_pathspec::attributes::glob::pattern::Case,
        bool,
        &mut gix_pathspec::attributes::search::Outcome,
    ) -> Result<()>,
    /// A way to query the `.gitignore` files to see if a directory or file is ignored.
    /// Set to `None` to not perform any work on checking for ignored, which turns previously ignored files into untracked ones, a useful
    /// operation when trying to add ignored files to a repository.
    pub excludes: Option<&'a mut gix_worktree::Stack>,
    /// Access to the object database for use with `excludes` - it's possible to access `.gitignore` files in the index if configured.
    pub objects: &'a dyn gix_object::Find,
    /// If not `None`, override the traversal root that is computed and use this one instead.
    ///
    /// This can be useful if the traversal root may be a file, in which case the traversal will
    /// still be returning possibly matching root entries.
    ///
    /// Must start with the `worktree_root` passed to [`crate::walk()`] and thus be absolute for deletion walks.
    pub explicit_traversal_root: Option<&'a std::path::Path>,
    /// Directory listings known to be unchanged, used instead of reading those directories.
    pub cached_listing: Option<&'a dyn DirectoryCache>,
}

/// Additional information collected as outcome of [`walk()`](function::walk()).
#[derive(Default, Debug, Clone, Ord, PartialOrd, Eq, PartialEq)]
pub struct Outcome {
    /// Filesystem directory reads consumed by this walk, including prefetched reads.
    pub read_dir_calls: u32,
    /// The number of directory-read or entry failures skipped by [`Delegate::visit_error`].
    /// A nonzero value means the listing is incomplete; path and error details are available through tracing.
    /// Always zero for successful deletion walks.
    pub read_dir_errors: u32,
    /// The number of directories read from [`CachedListing`] instead of the filesystem.
    pub cached_dir_listings: u32,
    /// The amount of returned entries provided to the callback. This number can be lower than `seen_entries`.
    pub returned_entries: usize,
    /// The amount of entries, prior to pathspecs filtering them out or otherwise excluding them.
    pub seen_entries: u32,
}

mod classify;
pub(crate) mod function;
pub use function::DeletionRoots;
mod readdir;
