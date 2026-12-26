//! Preview or remove untracked and ignored worktree entries via [`Repository::clean()`].

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use gix_dir::{
    Entry, EntryRef,
    entry::{Kind, PathspecMatch, Property, Status},
    walk::{self, EmissionMode, ForDeletionMode, IgnoredForDeletion},
};
use gix_error::{ResultExt, bail, cancelled, message, unsupported, validation};

use crate::{
    Error, Pathspec, Repository, Result,
    bstr::{BStr, BString, ByteSlice},
};

#[derive(Default, Clone, Copy)]
struct Options {
    ignored: bool,
    precious: bool,
    directories: bool,
    repositories: bool,
    whole_ignored_directories: bool,
    pathspec_matches_result: bool,
    protect_indexed_paths: bool,
}

/// Configure a worktree cleanup. By default, select only untracked files and symlinks in tracked directories.
pub struct Platform<'repo> {
    repo: &'repo Repository,
    options: Options,
    literal_paths: bool,
    should_interrupt: &'repo dyn Fn() -> bool,
}

/// The result of previewing or performing a worktree cleanup, in worktree-relative path order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    items: Vec<Item>,
    statistics: Statistics,
    has_pathspec_filter: bool,
    executed: bool,
}

/// Counters and traversal information from the walk that selected entries for cleanup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Statistics {
    /// The root the walk chose for the supplied pathspecs.
    pub traversal_root: PathBuf,
    /// Counts of directory reads and entries seen or returned by the walker.
    pub dirwalk: walk::Outcome,
    /// Reads and lookups of ignore files during the walk.
    pub ignore: gix_worktree::stack::state::ignore::Statistics,
}

/// A worktree entry together with the decision made about its removal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// The entry, with a byte-oriented path relative to the worktree root.
    pub entry: Entry,
    /// The reason this entry is kept, or `None` if selected for removal.
    pub skip: Option<Skip>,
}

/// Why an entry is kept (and cleaning is skipped).
///
/// The directory walk omits entries it classifies as tracked. This includes linked worktree
/// checkouts registered with this repository that the walk encounters inside the worktree being cleaned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Skip {
    /// The pathspec excludes this entry or does not match it.
    Pathspec,
    /// The directory walk protected this entry even though it matched the pathspec. For example:
    ///
    /// - The worktree's own `.git` entry is never a removal candidate.
    /// - With `nested/` and `:(exclude)nested/keep`, the nested repository matches, but removing
    ///   it would also remove the excluded `nested/keep` file.
    Pruned,
    /// The removal options still needed for this entry based on what the walk observed.
    MissingOptions {
        /// The kind of ignored entry the caller needs to include, if any.
        ignored: Option<gix_ignore::Kind>,
        /// Whether directory removal needs to be enabled.
        directories: bool,
        /// Whether repository removal needs to be enabled.
        repositories: bool,
    },
    /// The entry's type on disk is unavailable.
    UnknownKind,
    /// The entry is a special file such as a FIFO.
    Untrackable,
    /// The entry is the empty current working directory captured when the repository was opened.
    CurrentDirectory,
}

impl Repository {
    /// Set up cleanup of this repository's worktree.
    ///
    /// See [`Platform::dry_run()`] for the selection rules and [`Platform::execute()`] to remove
    /// matching entries. Both reject sparse indexes.
    ///
    /// ```no_run
    /// # fn example(repo: &gix::Repository) -> gix::Result<()> {
    /// let preview = repo.clean().ignored(true).dry_run(["build/*.tmp"])?;
    /// for entry in preview.entries() {
    ///     println!("{}", entry.rela_path);
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn clean(&self) -> Platform<'_> {
        Platform {
            repo: self,
            options: Options::default(),
            literal_paths: false,
            should_interrupt: &|| false,
        }
    }
}

/// Builders
impl<'repo> Platform<'repo> {
    #[cfg(feature = "worktree-mutation")]
    pub(crate) fn literal_paths(mut self) -> Self {
        self.literal_paths = true;
        self
    }

    #[cfg(feature = "worktree-mutation")]
    pub(crate) fn protect_indexed_paths(mut self) -> Self {
        self.options.protect_indexed_paths = true;
        self
    }

    /// Include expendable ignored entries when enabled.
    pub fn ignored(mut self, enable: bool) -> Self {
        self.options.ignored = enable;
        self
    }

    /// Include precious ignored entries when enabled.
    ///
    /// Set [`gitoxide.parsePrecious`][crate::config::tree::Gitoxide::PARSE_PRECIOUS] to `true` to
    /// recognize `$`-prefixed ignore rules. For example, `$notes.txt` in `.gitignore` marks
    /// `notes.txt` as precious, so [`Self::ignored()`] alone won't include it. The setting defaults
    /// to `false`, in which case `$notes.txt` is an ordinary ignore rule for the literal name
    /// `$notes.txt`.
    pub fn precious(mut self, enable: bool) -> Self {
        self.options.precious = enable;
        self
    }

    /// Include untracked directories when enabled. Pathspec operands imply this unless [`Self::pathspec_matches_result()`] is enabled.
    pub fn directories(mut self, enable: bool) -> Self {
        self.options.directories = enable;
        self
    }

    /// Include nested repositories whose contents are all eligible for removal when enabled.
    pub fn repositories(mut self, enable: bool) -> Self {
        self.options.repositories = enable;
        self
    }

    /// Treat a selected ignored directory as a unit when directory and repository removal are enabled
    /// and the pathspec covers its entire subtree. Skip inspecting its contents, which can include
    /// nested repositories, precious paths, and special files. Registered worktrees, tracked paths,
    /// the active Git directory and the current directory still prevent removal of enclosing directories.
    pub fn whole_ignored_directories(mut self, enable: bool) -> Self {
        self.options.whole_ignored_directories = enable;
        self
    }

    /// Match positive pathspecs against the directory walk's results when enabled.
    ///
    /// By default, positive pathspecs guide the walk and affect which directories can be collapsed
    /// into a single removal candidate. With this option, they filter the entries the walk emits
    /// instead. For example, with `directories(true)`, `:(glob)selected*` can match `selected/`
    /// as a whole without having to match each file inside it.
    ///
    /// Exclusions still apply during the walk. An exclusion such as `:(exclude)selected/sub/keep`
    /// protects that file and prevents `selected/` from being removed as a whole. In this mode,
    /// supplying pathspecs does not imply directory removal; enable it with [`Self::directories()`].
    pub fn pathspec_matches_result(mut self, enable: bool) -> Self {
        self.options.pathspec_matches_result = enable;
        self
    }

    /// Poll `check` during the walk and between removals. When it returns `true`, return a cancellation error.
    pub fn should_interrupt(mut self, check: &'repo dyn Fn() -> bool) -> Self {
        self.should_interrupt = check;
        self
    }
}

/// Lifecycle
impl Platform<'_> {
    /// Report which worktree entries matching `patterns` would be removed.
    ///
    /// Pathspecs use the [repository prefix][Repository::prefix()], falling back to the worktree
    /// root when there is no prefix.
    ///
    /// A subsequent [`Self::execute()`] call selects entries from the state at the time of that call.
    pub fn dry_run(&self, patterns: impl IntoIterator<Item = impl AsRef<BStr>>) -> Result<Outcome> {
        self.scan(patterns, None).map(|(_, outcome)| outcome)
    }

    /// Select and permanently remove worktree entries matching `patterns`.
    ///
    /// Uses the same pathspec and repository path rules as [`Self::dry_run()`].
    /// If the worktree or Git directory path is relative, call [`Repository::make_paths_absolute()`]
    /// before running cleanup from a directory other than the one where the repository was opened.
    ///
    /// Keep the worktree, index, and ignore rules stable from the start of the walk through deletion.
    /// Removals made before an I/O error or cancellation remain in effect.
    pub fn execute(&self, patterns: impl IntoIterator<Item = impl AsRef<BStr>>) -> Result<Outcome> {
        self.execute_with(patterns, |_| Ok(()))
    }

    /// Like [`Self::execute()`], calling `visit` for each item in path order, just before any removal.
    ///
    /// This includes skipped items. A callback error stops execution. The stability requirement of
    /// [`Self::execute()`] also applies during the callback.
    pub fn execute_with(
        &self,
        patterns: impl IntoIterator<Item = impl AsRef<BStr>>,
        visit: impl FnMut(&Item) -> Result<()>,
    ) -> Result<Outcome> {
        let (workdir, mut outcome) = self.scan(patterns, None)?;
        self.remove_items(&workdir, &outcome, visit)?;
        outcome.executed = true;
        Ok(outcome)
    }

    pub(crate) fn remove_items(
        &self,
        workdir: &Path,
        outcome: &Outcome,
        mut visit: impl FnMut(&Item) -> Result<()>,
    ) -> Result<()> {
        self.check_interrupt()?;
        for item in &outcome.items {
            self.check_interrupt()?;
            visit(item)?;
            if item.skip.is_none() {
                self.check_interrupt()?;
                remove(workdir, &item.entry)?;
            }
        }
        Ok(())
    }

    fn check_interrupt(&self) -> Result<()> {
        if (self.should_interrupt)() {
            bail!(cancelled("Worktree cleanup interrupted"));
        }
        Ok(())
    }

    pub(crate) fn scan(
        &self,
        patterns: impl IntoIterator<Item = impl AsRef<BStr>>,
        index: Option<&gix_index::State>,
    ) -> Result<(PathBuf, Outcome)> {
        self.check_interrupt()?;
        let repo = self.repo;
        let Some(workdir) = repo.workdir() else {
            bail!(unsupported("Need a worktree to clean, this is a bare repository"));
        };
        // Relative repository paths are used by the walk and linked-worktree discovery.
        if (workdir.is_relative() || repo.git_dir().is_relative())
            && current_dir()? != repo.current_dir().canonicalize().or_error()?
        {
            bail!(validation(
                "Cleanup with relative repository paths requires the repository's original working directory"
            ));
        }
        let workdir = workdir
            .canonicalize()
            .or_raise(|| message!("Could not resolve the worktree at {workdir:?}"))?;
        let persisted;
        let index = match index {
            // Discard supplies the locked index after checking its literal paths for sparse directory overlaps.
            Some(index) => index,
            None => {
                persisted = repo.index_or_empty()?;
                if persisted.is_sparse() {
                    bail!(unsupported("Cannot clean a worktree with a sparse index"));
                }
                &persisted
            }
        };
        let Options {
            ignored,
            precious,
            directories,
            repositories,
            whole_ignored_directories,
            pathspec_matches_result,
            protect_indexed_paths,
        } = self.options;
        let patterns: Vec<_> = patterns.into_iter().collect();
        let directories = directories || !pathspec_matches_result && !patterns.is_empty();
        let has_pathspec_filter = patterns.iter().any(|pattern| {
            let pattern = pattern.as_ref();
            !pattern.is_empty() && (self.literal_paths || pattern != ":")
        });
        let mut collect = Collect {
            inner: Default::default(),
            skip_untracked_directories: !directories && !has_pathspec_filter,
            protect_indexed_paths,
            skipped_directories: Default::default(),
            should_interrupt: self.should_interrupt,
            result_pathspec: None,
            error: None,
        };
        // Don't let a directory we'll skip hide files matched by a result pathspec.
        let emission = if directories || !has_pathspec_filter {
            EmissionMode::CollapseDirectory
        } else {
            EmissionMode::Matching
        };
        let walk = repo
            .dirwalk_options()?
            .emit_pruned(true)
            .for_deletion(Some(if whole_ignored_directories && directories && repositories {
                ForDeletionMode::OpaqueIgnoredDirectories
            } else {
                ForDeletionMode::default()
            }))
            .ignored_for_deletion(match (ignored, precious) {
                (true, true) => IgnoredForDeletion::All,
                (true, false) => IgnoredForDeletion::Expendable,
                (false, true) => IgnoredForDeletion::Precious,
                (false, false) => IgnoredForDeletion::None,
            })
            .emit_untracked(emission)
            .emit_ignored(Some(emission))
            .empty_patterns_match_prefix(true)
            .emit_empty_directories(true);
        let mut outcome = if self.literal_paths {
            use crate::pathspec::{MagicSignature, Pattern, Search};

            let patterns = patterns.iter().map(|path| {
                let path: &[u8] = path.as_ref().as_ref();
                let (path, signature) = match path.strip_suffix(b"/") {
                    Some(path) => (path, MagicSignature::TOP | MagicSignature::MUST_BE_DIR),
                    None => (path, MagicSignature::TOP),
                };
                Pattern::from_literal(path, signature)
            });
            let search = Search::from_specs(patterns, None, &workdir)?;
            repo.dirwalk_with_search(index, search, walk, &mut collect)?
        } else if pathspec_matches_result {
            let pathspec = repo.pathspec(
                &patterns,
                index,
                crate::worktree::stack::state::attributes::Source::WorktreeThenIdMapping,
                crate::pathspec::Options {
                    empty_patterns_match_prefix: true,
                    inherit_ignore_case: true,
                },
            )?;
            let search = pathspec
                .search()
                .exclusions_for_result_traversal(repo.prefix()?, &workdir)?;
            collect.result_pathspec = Some(pathspec);
            let outcome = repo.dirwalk_with_search(index, search, walk, &mut collect);
            if let Some(err) = collect.error.take() {
                return Err(err);
            }
            outcome?
        } else {
            repo.dirwalk(index, &patterns, walk, &mut collect)?
        };
        let statistics = Statistics {
            traversal_root: outcome.traversal_root,
            dirwalk: outcome.dirwalk,
            ignore: outcome.excludes.take_statistics().ignore,
        };

        let Collect {
            inner,
            mut skipped_directories,
            ..
        } = collect;
        let items = inner
            .into_entries_by_path()
            .into_iter()
            .map(|(entry, _)| {
                let status = skipped_directories.remove(&entry.rela_path).unwrap_or(entry.status);
                Item {
                    skip: skip_reason(&entry, status, directories, self.options),
                    entry,
                }
            })
            .collect();
        Ok((
            workdir,
            Outcome {
                items,
                statistics,
                has_pathspec_filter,
                executed: false,
            },
        ))
    }
}

impl Outcome {
    /// Iterate over the entries removed by execution or selected for removal in a dry run.
    pub fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.items
            .iter()
            .filter(|item| item.skip.is_none())
            .map(|item| &item.entry)
    }

    /// Inspect removal candidates and skipped entries reported by the walk, in path order.
    pub fn items(&self) -> &[Item] {
        &self.items
    }

    /// Return statistics from the walk that selected entries for cleanup.
    pub fn statistics(&self) -> &Statistics {
        &self.statistics
    }

    /// Return whether the caller supplied a pathspec filter beyond empty or nil patterns.
    pub fn has_pathspec_filter(&self) -> bool {
        self.has_pathspec_filter
    }

    /// Return `false` for an outcome from [`Platform::dry_run()`] and `true` for one from
    /// [`Platform::execute()`] or [`Platform::execute_with()`], even if nothing was removed.
    pub fn executed(&self) -> bool {
        self.executed
    }
}

fn skip_reason(entry: &Entry, status: Status, directories: bool, options: Options) -> Option<Skip> {
    if entry
        .pathspec_match
        .is_none_or(|matched| matched == PathspecMatch::Excluded)
    {
        return Some(Skip::Pathspec);
    }
    if entry.rela_path.is_empty()
        || matches!(status, Status::Pruned | Status::Tracked)
        || options.protect_indexed_paths && entry.index_kind.is_some()
    {
        return Some(Skip::Pruned);
    }
    let Some(kind) = entry.disk_kind else {
        return Some(Skip::UnknownKind);
    };
    if kind == Kind::Untrackable {
        return Some(Skip::Untrackable);
    }
    let ignored = match status {
        Status::Ignored(kind @ gix_ignore::Kind::Expendable) if !options.ignored => Some(kind),
        Status::Ignored(kind @ gix_ignore::Kind::Precious) if !options.precious => Some(kind),
        _ => None,
    };
    let directories = kind == Kind::Directory && !directories;
    let repositories = kind == Kind::Repository && !options.repositories;
    if directories || repositories || ignored.is_some() {
        return Some(Skip::MissingOptions {
            ignored,
            directories,
            repositories,
        });
    }
    (entry.property == Some(Property::EmptyDirectoryAndCWD)).then_some(Skip::CurrentDirectory)
}

fn current_dir() -> Result<PathBuf> {
    std::env::current_dir()
        .and_then(|cwd| cwd.canonicalize())
        .or_raise(|| message("Could not resolve the current working directory for cleanup"))
}

fn remove(workdir: &Path, entry: &Entry) -> Result<()> {
    let kind = entry
        .disk_kind
        .expect("only entries with a known kind can be scheduled");
    let relative = crate::path::from_bstr(entry.rela_path.as_bstr())?;
    let parent = relative.parent().expect("a scheduled path is relative and nonempty");
    gix_fs::symlink::validate_relative_path(workdir, parent)?;
    let path = workdir.join(relative);
    let actual = path
        .symlink_metadata()
        .or_raise(|| message!("Could not inspect cleanup candidate at {path:?}"))?
        .file_type();
    let expected = if kind == Kind::Repository {
        Kind::Directory
    } else {
        kind
    };
    if Kind::from(actual) != expected {
        bail!(validation(format!(
            "Cleanup candidate at \"{}\" changed type before removal",
            path.display()
        )));
    }
    let removed = if kind.is_dir() {
        let physical = path
            .canonicalize()
            .or_raise(|| message!("Could not resolve {path:?}"))?;
        if current_dir()?.starts_with(physical) {
            bail!(validation(format!(
                "Cannot remove \"{}\" as it contains the current working directory",
                path.display()
            )));
        }
        fs::remove_dir_all(&path)
    } else {
        #[cfg(windows)]
        if std::os::windows::fs::FileTypeExt::is_symlink_dir(&actual) {
            return fs::remove_dir(&path).or_raise(|| message!("Could not remove {path:?} during cleanup"));
        }
        fs::remove_file(&path)
    };
    removed.or_raise(|| message!("Could not remove {path:?} during cleanup"))
}

struct Collect<'a> {
    inner: walk::delegate::Collect,
    skip_untracked_directories: bool,
    protect_indexed_paths: bool,
    skipped_directories: BTreeMap<BString, Status>,
    should_interrupt: &'a dyn Fn() -> bool,
    result_pathspec: Option<Pathspec<'a>>,
    error: Option<Error>,
}

impl walk::Delegate for Collect<'_> {
    fn can_recurse(&mut self, entry: EntryRef<'_>, default: bool) -> bool {
        if self.protect_indexed_paths && entry.index_kind.is_some_and(|kind| !kind.is_dir()) {
            return false;
        }
        // Without directory removal or a pathspec, Git cleans only in tracked directories and the worktree root.
        if default && self.skip_untracked_directories && !entry.rela_path.is_empty() && entry.status != Status::Tracked
        {
            if entry.disk_kind == Some(Kind::Directory) {
                // The walk marks entries vetoed by the delegate as pruned.
                self.skipped_directories
                    .insert(entry.rela_path.into_owned(), entry.status);
            }
            return false;
        }
        default
    }

    fn should_interrupt(&self) -> bool {
        (self.should_interrupt)()
    }

    fn emit(&mut self, mut entry: EntryRef<'_>, collapsed_directory_status: Option<Status>) -> walk::Action {
        if let Some(pathspec) = &mut self.result_pathspec
            && !entry.status.is_pruned()
            && entry.pathspec_match.is_some_and(|m| m != PathspecMatch::Excluded)
        {
            match pathspec
                .pattern_matching_relative_path(entry.rela_path.as_ref(), entry.disk_kind.map(|kind| kind.is_dir()))
            {
                Ok(matched) => entry.pathspec_match = matched.map(Into::into),
                Err(err) => {
                    self.error = Some(err);
                    return std::ops::ControlFlow::Break(());
                }
            }
        }
        self.inner.emit(entry, collapsed_directory_status)
    }
}
