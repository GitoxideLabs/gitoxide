use std::sync::mpsc;

use crate::error::message;

use crate::{
    Error, Repository, Result,
    bstr::{BStr, BString},
    config,
    config::cache::util::ApplyLeniencyDefault,
};
use gix_status::index_as_worktree::traits::{CompareBlobs, SubmoduleStatus};

/// Options for use with [Repository::index_worktree_status()].
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// The way all output should be sorted.
    ///
    /// If `None`, and depending on the `rewrites` field, output will be immediate but the output order
    /// isn't determined, and may differ between two runs. `rewrites` also depend on the order of entries that
    /// are presented to it, hence for deterministic results, sorting needs to be enabled.
    ///
    /// If `Some(_)`, all entries are collected beforehand, so they can be sorted before outputting any of them
    /// to the user.
    ///
    /// If immediate output of entries in any order is desired, this should be `None`,
    /// along with `rewrites` being `None` as well.
    pub sorting: Option<gix_status::index_as_worktree_with_renames::Sorting>,
    /// Options for the walk that reports untracked and, if requested, ignored entries.
    ///
    /// If `None`, only tracked-file modification checks are performed. Use [`Repository::dirwalk_options()`]
    /// to obtain defaults for this repository.
    ///
    /// Setting [`for_deletion`](crate::dirwalk::Options::for_deletion) changes how status walks the worktree
    /// and reports entries, but does not remove anything. For example, with directory collapsing enabled,
    /// ordinary status can report `sample/` for an untracked `sample/remove` alongside an ignored `sample/cache/`.
    /// In deletion mode, status reports `sample/remove` instead if `sample/cache/` is to be kept. Deletion mode
    /// also aborts the walk on directory read errors instead of skipping unreadable directories.
    ///
    /// For cleanup, use [`Repository::clean()`] rather than treating status output as a list of paths to remove.
    pub dirwalk_options: Option<crate::dirwalk::Options>,
    /// If set, track rewrites from index entries to intent-to-add files and optionally untracked files.
    /// When rewrite tracking is enabled, there will be a delay for some entries as they partake in the rename-analysis.
    pub rewrites: Option<gix_diff::Rewrites>,
    /// Exclude untracked paths from rewrite tracking, as Git status does.
    pub rewrites_tracked_only: bool,
    /// Shared status workers. Use `None` for inline execution.
    pub thread_pool: Option<gix_parallel::ThreadPool>,
}

impl Repository {
    /// Obtain the status between the index and the worktree, involving modification checks
    /// for all tracked files along with information about untracked (and posisbly ignored) files (if configured).
    ///
    /// * `index`
    ///     - The index to use for modification checks, and to know which files are tacked when applying the dirwalk.
    /// * `patterns`
    ///     - Optional patterns to use to limit the paths to look at. If empty, all paths are considered.
    /// * `delegate`
    ///     - Receives status data and can stop the operation by returning [`std::ops::ControlFlow::Break`].
    /// * `compare`
    ///     - The implementations for fine-grained control over what happens if a hash must be recalculated.
    /// * `submodule`
    ///      - Control what kind of information to retrieve when a submodule is encountered while traversing the index.
    /// * `progress`
    ///     - A progress indication for index modification checks.
    /// * `should_interrupt`
    ///     - A predicate that requests cancellation when it returns `true`.
    /// * `options`
    ///     - Additional configuration for all parts of the operation.
    ///
    /// ### Deviation
    ///
    /// When an optional clean filter cannot be applied, `git status` compares without it and can
    /// report a file as modified even if the filtered contents would match the index. A required
    /// clean-filter failure aborts `git status` instead.
    ///
    /// Failures while checking a path, including clean filtering and rewrite similarity scoring,
    /// go to [`VisitEntry::visit_entry_error()`](gix_status::index_as_worktree_with_renames::VisitEntry::visit_entry_error).
    /// The [`status`](Repository::status()) iterator yields an error for the affected path and continues.
    ///
    /// ### Note
    ///
    /// This is a lower-level method, prefer the [`status`](Repository::status()) method for greater ease of use.
    /// Configured filesystem monitor hooks are queried for every call. To persist their refreshed checkpoint
    /// and avoid repeated work, use the status iterator and its [`write_changes()`](crate::status::Outcome::write_changes).
    #[expect(clippy::too_many_arguments)]
    pub fn index_worktree_status<'index, T, U>(
        &self,
        index: &'index gix_index::State,
        patterns: impl IntoIterator<Item = impl AsRef<BStr>>,
        delegate: &mut impl gix_status::index_as_worktree_with_renames::VisitEntry<
            'index,
            ContentChange = T,
            SubmoduleStatus = U,
        >,
        compare: impl CompareBlobs<Output = T> + Send + Clone,
        submodule: impl SubmoduleStatus<Output = U> + Send + Clone,
        progress: &mut dyn gix_utils::progress::Progress,
        should_interrupt: impl Fn() -> bool + Sync,
        options: Options,
    ) -> Result<gix_status::index_as_worktree_with_renames::Outcome>
    where
        T: Send + Clone,
        U: Send + Clone,
    {
        self.index_worktree_status_inner(
            index,
            patterns,
            delegate,
            compare,
            submodule,
            progress,
            should_interrupt,
            options,
            false,
        )
        .map(|(out, _)| out)
    }

    #[expect(clippy::too_many_arguments)]
    pub(in crate::status) fn index_worktree_status_inner<'index, T, U>(
        &self,
        index: &'index gix_index::State,
        patterns: impl IntoIterator<Item = impl AsRef<BStr>>,
        delegate: &mut impl gix_status::index_as_worktree_with_renames::VisitEntry<
            'index,
            ContentChange = T,
            SubmoduleStatus = U,
        >,
        compare: impl CompareBlobs<Output = T> + Send + Clone,
        submodule: impl SubmoduleStatus<Output = U> + Send + Clone,
        progress: &mut dyn gix_utils::progress::Progress,
        should_interrupt: impl Fn() -> bool + Sync,
        options: Options,
        collect_untracked_cache: bool,
    ) -> Result<(
        gix_status::index_as_worktree_with_renames::Outcome,
        Option<super::fsmonitor::Refresh>,
    )>
    where
        T: Send + Clone,
        U: Send + Clone,
    {
        let _span = gix_trace::coarse!("gix::index_worktree_status");
        let mut options = options;
        if options.rewrites_tracked_only && options.rewrites.is_some() {
            if index
                .entries()
                .iter()
                .any(|entry| entry.flags.contains(gix_index::entry::Flags::INTENT_TO_ADD))
            {
                options
                    .sorting
                    .get_or_insert(gix_status::index_as_worktree_with_renames::Sorting::ByPathCaseSensitive);
            } else {
                options.rewrites = None;
            }
        }
        let workdir = self
            .workdir()
            .ok_or_else(|| Error::from_error(message("A working tree is required to perform a directory walk")))?;
        let pathspec = self.index_worktree_status_pathspec(patterns, index, options.dirwalk_options.as_ref())?;

        let cwd = self.current_dir();
        let git_dir_realpath = self.realpath_options().resolve(self.git_dir())?;
        let fs_caps = self.config.fs_capabilities(None)?;
        let fscache = config::tree::Core::FS_CACHE
            .enrich_error(self.config.resolved.boolean(config::tree::Core::FS_CACHE))
            .with_lenient_default(self.config.lenient_config)?
            // Git for Windows enables this at installation. On macOS keep it opt-in,
            // as collecting directory stats delays a walk if ignore rules changed.
            .unwrap_or(cfg!(windows));
        let accelerate_lookup = fs_caps
            .ignore_case
            .then(|| index.prepare_icase_backing(gix_index::accelerate::Mode::Lazy));
        let walk_mode = if pathspec.search.patterns().len() == 0 {
            gix_index::accelerate::Mode::Eager
        } else {
            gix_index::accelerate::Mode::Lazy
        };
        let mut fsmonitor = super::fsmonitor::refresh(
            self,
            index,
            accelerate_lookup.as_ref(),
            fs_caps.precompose_unicode,
            progress,
        )?;
        if collect_untracked_cache && let Some(monitor) = &mut fsmonitor {
            // Rebuild invalidated listings during the walk that establishes the new checkpoint.
            monitor.prepare_untracked_writeback();
        }
        let has_pathspec = pathspec.search.patterns().len() != 0;
        #[cfg(feature = "parallel")]
        let reuse_tracked_directory_stats = cfg!(any(windows, target_os = "macos"))
            && fscache
            && fsmonitor.is_none()
            && (cfg!(target_os = "macos") || accelerate_lookup.is_some())
            && super::fsmonitor::untracked::can_reuse_tracked_directory_stats(index, &options, has_pathspec)
            && self.config.resolved.boolean_filter(
                config::tree::gitoxide::Core::DISABLE_UNTRACKED_CACHE,
                self.filter_config_section(),
            )? != Some(true);
        #[cfg(not(feature = "parallel"))]
        let reuse_tracked_directory_stats = false;
        let cached_listing = if reuse_tracked_directory_stats {
            None
        } else {
            super::fsmonitor::Refresh::cached_listing(
                fsmonitor.as_mut(),
                self,
                index,
                accelerate_lookup.as_ref(),
                &options,
                has_pathspec,
                fscache,
                None,
            )?
        };
        #[cfg(feature = "parallel")]
        let mut prepare_cached_listing = reuse_tracked_directory_stats.then(|| {
            let repo = self.clone();
            let lookup = accelerate_lookup.as_ref();
            let options = &options;
            move |stats: &gix_status::DirectoryStats| {
                super::fsmonitor::Refresh::cached_listing(
                    None,
                    &repo,
                    index,
                    lookup,
                    options,
                    has_pathspec,
                    fscache,
                    Some(stats),
                )
            }
        });
        let previous = (cached_listing.is_some() || reuse_tracked_directory_stats)
            .then_some(fsmonitor.as_ref())
            .filter(|refresh| refresh.is_none_or(|refresh| refresh.status().is_none()))
            .and_then(|refresh| super::fsmonitor::Refresh::cache_for_listing(refresh, index));
        let mut untracked = if collect_untracked_cache && (cached_listing.is_none() || previous.is_some()) {
            super::fsmonitor::untracked::Builder::new(
                self,
                index,
                &options,
                has_pathspec,
                cached_listing.is_none(),
                previous,
            )
        } else {
            None
        };
        let attrs_and_excludes = self.attributes(
            index,
            crate::worktree::stack::state::attributes::Source::WorktreeThenIdMapping,
            crate::worktree::stack::state::ignore::Source::WorktreeThenIdMappingIfNotSkipped,
            None,
        )?;
        let mut resource_cache = crate::diff::resource_cache(
            self,
            gix_diff::blob::pipeline::Mode::ToGit,
            attrs_and_excludes.inner,
            gix_diff::blob::pipeline::WorktreeRoots {
                old_root: None,
                new_root: Some(workdir.to_owned()),
            },
        )?;
        resource_cache
            .filter
            .worktree_filter
            .set_fail_on_clean_filter_error(true);

        let out = gix_status::index_as_worktree_with_renames::index_as_worktree_with_dirwalk_preparation(
            index,
            workdir,
            delegate,
            compare,
            submodule,
            self.objects.clone().into_arc().expect("arc conversion always works"),
            progress,
            gix_status::index_as_worktree_with_renames::Context {
                fsmonitor: fsmonitor.as_ref().and_then(super::fsmonitor::Refresh::status),
                pathspec: pathspec.search,
                resource_cache,
                dirwalk: gix_status::index_as_worktree_with_renames::DirwalkContext {
                    git_dir_realpath: git_dir_realpath.as_path(),
                    current_dir: cwd,
                    ignore_case_index_lookup: accelerate_lookup.as_ref().map(|lookup| (lookup, walk_mode)),
                    cached_listing: cached_listing.as_deref(),
                    observer: untracked.as_mut().map(|builder| builder as &mut _),
                },
            },
            should_interrupt,
            gix_status::index_as_worktree_with_renames::Options {
                sorting: options.sorting,
                tracked_file_modifications: gix_status::index_as_worktree::Options {
                    fs: fs_caps,
                    thread_pool: options.thread_pool.clone(),
                    stat: self.stat_options()?,
                    fscache,
                },
                fscache,
                dirwalk: options.dirwalk_options.map(Into::into),
                rewrites: options.rewrites,
                rewrites_tracked_only: options.rewrites_tracked_only,
            },
            #[cfg(feature = "parallel")]
            prepare_cached_listing.as_mut().map(|prepare| prepare as &mut _),
            #[cfg(not(feature = "parallel"))]
            None,
        )?;
        if let Some(walk) = &out.dirwalk {
            gix_trace::debug!(
                read_dir_calls = walk.read_dir_calls,
                cached_dir_listings = walk.cached_dir_listings,
                "status directory walk finished"
            );
            if let Some(cache) = untracked.and_then(|builder| builder.finish(walk, index)) {
                super::fsmonitor::Refresh::set_untracked(&mut fsmonitor, cache);
            }
        }
        Ok((out, fsmonitor))
    }

    pub(super) fn index_worktree_status_pathspec(
        &self,
        patterns: impl IntoIterator<Item = impl AsRef<BStr>>,
        index: &gix_index::State,
        options: Option<&crate::dirwalk::Options>,
    ) -> Result<crate::Pathspec<'_>> {
        self.pathspec(
            patterns,
            index,
            crate::worktree::stack::state::attributes::Source::WorktreeThenIdMapping,
            crate::pathspec::Options {
                empty_patterns_match_prefix: options.is_some_and(|opts| opts.empty_patterns_match_prefix),
                inherit_ignore_case: true,
            },
        )
    }
}

/// An implementation of a trait to use with [`Repository::index_worktree_status()`] to compute the submodule status
/// using [Submodule::status()](crate::Submodule::status()).
pub struct BuiltinSubmoduleStatus {
    mode: crate::status::Submodule,
    index_updates: Option<mpsc::Sender<super::IndexUpdate>>,
    #[cfg(feature = "parallel")]
    repo: crate::ThreadSafeRepository,
    #[cfg(not(feature = "parallel"))]
    git_dir: std::path::PathBuf,
    #[cfg(not(feature = "parallel"))]
    work_tree: Option<std::path::PathBuf>,
    #[cfg(not(feature = "parallel"))]
    index_path: std::path::PathBuf,
    #[cfg(not(feature = "parallel"))]
    index_for_status: bool,
    #[cfg(not(feature = "parallel"))]
    namespace: Option<gix_ref::Namespace>,
    #[cfg(not(feature = "parallel"))]
    open_options: crate::open::Options,
    submodule_paths: Vec<BString>,
}

impl Clone for BuiltinSubmoduleStatus {
    fn clone(&self) -> Self {
        Self {
            mode: self.mode,
            index_updates: self.index_updates.clone(),
            #[cfg(feature = "parallel")]
            repo: self.repo.clone(),
            #[cfg(not(feature = "parallel"))]
            git_dir: self.git_dir.clone(),
            #[cfg(not(feature = "parallel"))]
            work_tree: self.work_tree.clone(),
            #[cfg(not(feature = "parallel"))]
            index_path: self.index_path.clone(),
            #[cfg(not(feature = "parallel"))]
            index_for_status: self.index_for_status,
            #[cfg(not(feature = "parallel"))]
            namespace: self.namespace.clone(),
            #[cfg(not(feature = "parallel"))]
            open_options: self.open_options.clone_with_trust(),
            submodule_paths: self.submodule_paths.clone(),
        }
    }
}

/// A [`BuiltinSubmoduleStatus`] adapter that borrows its cancellation predicate and finishes nested status before returning.
#[cfg(feature = "status-monitor")]
#[derive(Clone)]
pub(crate) struct SynchronousSubmoduleStatus<'a> {
    inner: BuiltinSubmoduleStatus,
    should_interrupt: &'a (dyn Fn() -> bool + Sync),
}

///
mod submodule_status {
    use std::{ops::ControlFlow, sync::mpsc};

    use crate::{Result, config::cache::util::ApplyLeniency};
    use crate::{
        bstr,
        bstr::BStr,
        config,
        status::{IndexUpdate, Submodule, index_worktree::BuiltinSubmoduleStatus},
        submodule::config::Ignore,
    };

    impl BuiltinSubmoduleStatus {
        pub(in crate::status) fn collect_index_updates(&mut self) -> Option<mpsc::Receiver<IndexUpdate>> {
            if matches!(
                self.mode,
                Submodule::AsConfigured { check_dirty: true }
                    | Submodule::Given { check_dirty: true, .. }
                    | Submodule::Given {
                        ignore: Ignore::All | Ignore::Dirty,
                        ..
                    }
            ) {
                return None;
            }
            let (send, receive) = mpsc::channel();
            self.index_updates = Some(send);
            Some(receive)
        }

        #[cfg(feature = "status-monitor")]
        pub(crate) fn synchronous(
            self,
            should_interrupt: &(dyn Fn() -> bool + Sync),
        ) -> super::SynchronousSubmoduleStatus<'_> {
            super::SynchronousSubmoduleStatus {
                inner: self,
                should_interrupt,
            }
        }

        /// Create a new instance from a `repo` and a `mode` to control how the submodule status will be obtained.
        pub fn new(repo: crate::ThreadSafeRepository, mode: Submodule) -> Result<Self> {
            let local_repo = repo.to_thread_local();
            let submodule_paths = match local_repo.submodules() {
                Ok(Some(sm)) => {
                    let mut v: Vec<_> = sm.filter_map(|sm| sm.try_path().transpose()).collect::<Result<_>>()?;
                    v.sort();
                    v
                }
                Ok(None) => Vec::new(),
                Err(err) => return Err(err),
            };
            Ok(Self {
                mode,
                index_updates: None,
                #[cfg(feature = "parallel")]
                repo,
                #[cfg(not(feature = "parallel"))]
                git_dir: local_repo.git_dir().to_owned(),
                #[cfg(not(feature = "parallel"))]
                work_tree: local_repo.work_tree.clone(),
                #[cfg(not(feature = "parallel"))]
                index_path: local_repo.index_path.clone(),
                #[cfg(not(feature = "parallel"))]
                index_for_status: local_repo.index.for_status,
                #[cfg(not(feature = "parallel"))]
                namespace: local_repo.namespace().cloned(),
                #[cfg(not(feature = "parallel"))]
                open_options: local_repo.open_options().clone_with_trust(),
                submodule_paths,
            })
        }
    }

    impl gix_status::index_as_worktree::traits::SubmoduleStatus for BuiltinSubmoduleStatus {
        type Output = crate::submodule::Status;

        fn status(
            &mut self,
            entry: &gix_index::Entry,
            rela_path: &BStr,
            thread_pool: Option<&gix_parallel::ThreadPool>,
        ) -> Result<Option<Self::Output>> {
            self.status_inner(
                entry,
                rela_path,
                thread_pool,
                #[cfg(feature = "status-monitor")]
                None,
            )
        }
    }

    #[cfg(feature = "status-monitor")]
    impl gix_status::index_as_worktree::traits::SubmoduleStatus for super::SynchronousSubmoduleStatus<'_> {
        type Output = crate::submodule::Status;

        fn status(
            &mut self,
            entry: &gix_index::Entry,
            rela_path: &BStr,
            thread_pool: Option<&gix_parallel::ThreadPool>,
        ) -> Result<Option<Self::Output>> {
            self.inner
                .status_inner(entry, rela_path, thread_pool, Some(self.should_interrupt))
        }
    }

    impl BuiltinSubmoduleStatus {
        fn status_inner(
            &mut self,
            entry: &gix_index::Entry,
            rela_path: &BStr,
            thread_pool: Option<&gix_parallel::ThreadPool>,
            #[cfg(feature = "status-monitor")] should_interrupt: Option<&(dyn Fn() -> bool + Sync)>,
        ) -> Result<Option<crate::submodule::Status>> {
            use bstr::ByteSlice;
            if matches!(
                self.mode,
                Submodule::Given {
                    ignore: crate::submodule::config::Ignore::All,
                    ..
                }
            ) {
                return Ok(None);
            }
            #[cfg(feature = "parallel")]
            let repo = self.repo.to_thread_local();
            #[cfg(not(feature = "parallel"))]
            let Ok(mut repo) = crate::open_opts(
                &self.git_dir,
                self.open_options.clone_with_trust().open_path_as_is(true),
            ) else {
                return Ok(None);
            };
            #[cfg(not(feature = "parallel"))]
            {
                // Preserve the captured worktree/index without requiring its checkout directory to still exist.
                repo.work_tree.clone_from(&self.work_tree);
                repo.index_path.clone_from(&self.index_path);
                repo.index.for_status = self.index_for_status;
                repo.refs.namespace.clone_from(&self.namespace);
            }
            let sm = if self
                .submodule_paths
                .binary_search_by(|path| path.as_bstr().cmp(rela_path))
                .is_ok()
            {
                let mut found = None;
                if let Some(submodules) = repo.submodules()? {
                    for sm in submodules {
                        if sm.try_path()?.is_some_and(|path| path == rela_path) {
                            found = Some(sm);
                            break;
                        }
                    }
                }
                found
            } else {
                None
            };
            let (ignore, check_dirty) = match self.mode {
                Submodule::AsConfigured { check_dirty } => {
                    // An eligible diff.ignoreSubmodules setting overrides the submodule's own ignore setting.
                    let global_ignore = repo
                        .config
                        .resolved
                        .string_filter(config::tree::Diff::IGNORE_SUBMODULES, repo.filter_config_section())
                        .map(|value| config::tree::Diff::IGNORE_SUBMODULES.try_into_ignore(value))
                        .transpose()
                        .with_leniency(repo.config.lenient_config)?;
                    if let Some(ignore) = global_ignore {
                        (ignore, check_dirty)
                    } else {
                        // If no global ignore is set, use the submodule's ignore setting.
                        let ignore = sm
                            .as_ref()
                            .map(crate::Submodule::ignore)
                            .transpose()?
                            .flatten()
                            .unwrap_or_default();
                        (ignore, check_dirty)
                    }
                }
                Submodule::Given { ignore, check_dirty } => (ignore, check_dirty),
            };
            let status = match sm {
                Some(sm) => sm.status_opts_inner(
                    ignore,
                    check_dirty,
                    &mut |platform| platform.index_worktree_options_mut(|opts| opts.thread_pool = thread_pool.cloned()),
                    self.index_updates.as_ref(),
                    #[cfg(feature = "status-monitor")]
                    should_interrupt,
                )?,
                None => {
                    if ignore == crate::submodule::config::Ignore::All {
                        return Ok(None);
                    }
                    let Some(worktree_gitdir) = crate::submodule::worktree_gitdir(&repo, rela_path)? else {
                        return Ok(None);
                    };
                    let Some(git_dir) = crate::submodule::git_dir_from_worktree_gitdir(&worktree_gitdir, true)? else {
                        return Ok(None);
                    };
                    let sm_repo = match crate::submodule::open(&repo, &git_dir, rela_path)? {
                        ControlFlow::Break(git_dir) => return Err(crate::open::related_repository_skipped(&git_dir)),
                        ControlFlow::Continue(None) => return Ok(None),
                        ControlFlow::Continue(Some(repo)) => repo,
                    };
                    crate::submodule::Status {
                        state: crate::submodule::State {
                            repository_exists: true,
                            is_old_form: worktree_gitdir.is_dir(),
                            worktree_checkout: true,
                            superproject_configuration: false,
                        },
                        index_id: Some(entry.id),
                        ..Default::default()
                    }
                    .with_worktree_status(
                        &sm_repo,
                        ignore,
                        check_dirty,
                        &mut |platform| {
                            platform.index_worktree_options_mut(|opts| opts.thread_pool = thread_pool.cloned())
                        },
                        self.index_updates.as_ref(),
                        #[cfg(feature = "status-monitor")]
                        should_interrupt,
                    )?
                }
            };
            Ok(status.is_dirty().and_then(|dirty| dirty.then_some(status)))
        }
    }
}

/// An iterator for changes between the index and the worktree.
///
/// Note that depending on the underlying configuration, there might be a significant delay until the first
/// item is received due to the buffering necessary to perform rename tracking and/or sorting.
///
/// ### Submodules
///
/// Note that submodules can be set to 'inactive', which will not exclude them from the status operation, similar to
/// how `git status` includes them.
///
/// ### Index Changes
///
/// Changes to the index are collected and it's possible to write the index back using [Outcome::write_changes()](crate::status::Outcome).
/// Note that these changes are not observable, they will always be kept.
///
/// See [`crate::status::Iter`] for how cancellation is reported.
pub struct Iter {
    inner: crate::status::Iter,
}

/// The item produced by the iterator
#[derive(Clone, PartialEq, Debug)]
pub enum Item {
    /// A tracked file was modified, and index-specific information is passed.
    Modification {
        /// The entry with modifications.
        entry: gix_index::Entry,
        /// The index of the `entry` for lookup in [`gix_index::State::entries()`] - useful to look at neighbors.
        entry_index: usize,
        /// The repository-relative path of the entry.
        rela_path: BString,
        /// The computed status of the entry.
        status: gix_status::index_as_worktree::EntryStatus<(), crate::submodule::Status>,
    },
    /// An entry returned by the directory walk, without any relation to the index.
    ///
    /// This can happen if ignored files are returned as well, or if rename-tracking is disabled.
    DirectoryContents {
        /// The entry found during the disk traversal.
        entry: gix_dir::Entry,
        /// The status of the directory that `entry` was collapsed into when
        /// [`crate::dirwalk::Options::emit_collapsed()`] is enabled, or `None` if `entry` wasn't collapsed.
        collapsed_directory_status: Option<gix_dir::entry::Status>,
    },
    /// The rewrite tracking discovered a match between a deleted and added file, and considers them equal enough,
    /// depending on the tracker settings.
    ///
    /// Note that the source of the rewrite is always the index as it detects the absence of entries, something that
    /// can't be done during a directory walk.
    Rewrite {
        /// The source of the rewrite operation.
        source: RewriteSource,
        /// The untracked entry found during the disk traversal, the destination of the rewrite.
        ///
        /// Note that its [`rela_path`](gix_dir::EntryRef::rela_path) is the destination of the rewrite, and the current
        /// location of the entry.
        dirwalk_entry: gix_dir::Entry,
        /// The status of the directory that `dirwalk_entry` was collapsed into when
        /// [`crate::dirwalk::Options::emit_collapsed()`] is enabled, or `None` if `dirwalk_entry` wasn't collapsed.
        dirwalk_entry_collapsed_directory_status: Option<gix_dir::entry::Status>,
        /// The object id as it would appear if the entry was written to the object database, specifically hashed in order to determine equality.
        /// Note that it doesn't (necessarily) exist in the object database, and is `None` if hashing was not performed or the file could not be read.
        /// Unavailable IDs do not establish identity.
        dirwalk_entry_id: Option<gix_hash::ObjectId>,
        /// The content similarity used to match entries with different object IDs.
        /// It's `None` for an identity match. A score of 100% does not imply identical contents.
        similarity: Option<gix_diff::rewrites::Similarity>,
        /// If true, this rewrite is created by copy, and 'source.id' is pointing to its source.
        /// Otherwise, it's a rename, and 'source.id' points to a deleted object,
        /// as renames are tracked as deletions and additions of the same or similar content.
        copy: bool,
    },
}

/// Either an index entry for renames or another directory entry in case of copies.
#[derive(Clone, PartialEq, Debug)]
pub enum RewriteSource {
    /// The source originates in the index and is detected as missing in the working tree.
    /// This can also happen for copies.
    RewriteFromIndex {
        /// The entry that is the source of the rewrite, which means it was removed on disk,
        /// equivalent to [Change::Removed](gix_status::index_as_worktree::Change::Removed).
        ///
        /// Note that the [entry-id](gix_index::Entry::id) is the content-id of the source of the rewrite.
        source_entry: gix_index::Entry,
        /// The index of the `source_entry` for lookup in [`gix_index::State::entries()`] - useful to look at neighbors.
        source_entry_index: usize,
        /// The repository-relative path of the `source_entry`.
        source_rela_path: BString,
        /// The computed status of the `source_entry`.
        source_status: gix_status::index_as_worktree::EntryStatus<(), crate::submodule::Status>,
    },
    /// This source originates in the directory tree and is always the source of copies.
    CopyFromDirectoryEntry {
        /// The source of the copy operation, which is also an entry of the directory walk.
        ///
        /// Note that its [`rela_path`](gix_dir::EntryRef::rela_path) is the source of the rewrite.
        source_dirwalk_entry: gix_dir::Entry,
        /// The status of the directory that `source_dirwalk_entry` was collapsed into when
        /// [`crate::dirwalk::Options::emit_collapsed()`] is enabled, or `None` if `source_dirwalk_entry` wasn't collapsed.
        source_dirwalk_entry_collapsed_directory_status: Option<gix_dir::entry::Status>,
        /// The object ID as it would appear in the object database, or `None` if its hash is unavailable.
        /// It's the same available ID as [`dirwalk_entry_id`](Item::Rewrite), or `similarity` is `Some(_)` to indicate that the copy
        /// was determined by similarity, not by content equality.
        source_dirwalk_entry_id: Option<gix_hash::ObjectId>,
    },
}

///
pub mod iter {
    use gix_status::index_as_worktree::{Change, EntryStatus};
    pub use gix_status::index_as_worktree_with_renames::Summary;

    use super::{Item, RewriteSource};
    use crate::{
        Result,
        bstr::{BStr, BString},
        status::{Platform, index_worktree},
    };

    /// Access
    impl RewriteSource {
        /// The repository-relative path of this source.
        pub fn rela_path(&self) -> &BStr {
            match self {
                RewriteSource::RewriteFromIndex { source_rela_path, .. } => source_rela_path.as_ref(),
                RewriteSource::CopyFromDirectoryEntry {
                    source_dirwalk_entry, ..
                } => source_dirwalk_entry.rela_path.as_ref(),
            }
        }
    }

    impl<'index> From<gix_status::index_as_worktree_with_renames::RewriteSource<'index, (), SubmoduleStatus>>
        for RewriteSource
    {
        fn from(value: gix_status::index_as_worktree_with_renames::RewriteSource<'index, (), SubmoduleStatus>) -> Self {
            match value {
                gix_status::index_as_worktree_with_renames::RewriteSource::RewriteFromIndex {
                    index_entries: _,
                    source_entry,
                    source_entry_index,
                    source_rela_path,
                    source_status,
                } => RewriteSource::RewriteFromIndex {
                    source_entry: source_entry.clone(),
                    source_entry_index,
                    source_rela_path: source_rela_path.to_owned(),
                    source_status,
                },
                gix_status::index_as_worktree_with_renames::RewriteSource::CopyFromDirectoryEntry {
                    source_dirwalk_entry,
                    source_dirwalk_entry_collapsed_directory_status,
                    source_dirwalk_entry_id,
                } => RewriteSource::CopyFromDirectoryEntry {
                    source_dirwalk_entry,
                    source_dirwalk_entry_collapsed_directory_status,
                    source_dirwalk_entry_id,
                },
            }
        }
    }

    impl Item {
        /// Return a simplified summary of the item as digest of its status, or `None` if this item is
        /// created from the directory walk and is *not untracked*, or if it is merely to communicate
        /// a needed update to the index entry.
        pub fn summary(&self) -> Option<Summary> {
            use gix_status::index_as_worktree_with_renames::Summary::*;
            Some(match self {
                Item::Modification { status, .. } => match status {
                    EntryStatus::Conflict { .. } => Conflict,
                    EntryStatus::Change(change) => match change {
                        Change::Removed => Removed,
                        Change::Type { .. } => TypeChange,
                        Change::Modification { .. } | Change::SubmoduleModification(_) => Modified,
                    },
                    EntryStatus::NeedsUpdate(_) => return None,
                    EntryStatus::IntentToAdd => IntentToAdd,
                },
                Item::DirectoryContents { entry, .. } => {
                    if matches!(entry.status, gix_dir::entry::Status::Untracked) {
                        Added
                    } else {
                        return None;
                    }
                }
                Item::Rewrite { copy, .. } => {
                    if *copy {
                        Copied
                    } else {
                        Renamed
                    }
                }
            })
        }

        /// The repository-relative path of the entry contained in this item.
        pub fn rela_path(&self) -> &BStr {
            match self {
                Item::Modification { rela_path, .. } => rela_path.as_ref(),
                Item::DirectoryContents { entry, .. } => entry.rela_path.as_ref(),
                Item::Rewrite { dirwalk_entry, .. } => dirwalk_entry.rela_path.as_ref(),
            }
        }
    }

    impl<'index> From<gix_status::index_as_worktree_with_renames::Entry<'index, (), SubmoduleStatus>> for Item {
        fn from(value: gix_status::index_as_worktree_with_renames::Entry<'index, (), SubmoduleStatus>) -> Self {
            match value {
                gix_status::index_as_worktree_with_renames::Entry::Modification {
                    entries: _,
                    entry,
                    entry_index,
                    rela_path,
                    status,
                } => Item::Modification {
                    entry: entry.clone(),
                    entry_index,
                    rela_path: rela_path.to_owned(),
                    status,
                },
                gix_status::index_as_worktree_with_renames::Entry::DirectoryContents {
                    entry,
                    collapsed_directory_status,
                } => Item::DirectoryContents {
                    entry,
                    collapsed_directory_status,
                },
                gix_status::index_as_worktree_with_renames::Entry::Rewrite {
                    source,
                    dirwalk_entry,
                    dirwalk_entry_collapsed_directory_status,
                    dirwalk_entry_id,
                    similarity,
                    copy,
                } => Item::Rewrite {
                    source: source.into(),
                    dirwalk_entry,
                    dirwalk_entry_collapsed_directory_status,
                    dirwalk_entry_id,
                    similarity,
                    copy,
                },
            }
        }
    }

    type SubmoduleStatus = crate::submodule::Status;

    /// Lifecycle
    impl<Progress> Platform<'_, Progress>
    where
        Progress: gix_utils::progress::Progress,
    {
        /// Turn the platform into an iterator for changes between the index and the working tree.
        ///
        /// * `patterns`
        ///     - Optional patterns to use to limit the paths to look at. If empty, all paths are considered.
        #[doc(alias = "diff_index_to_workdir", alias = "git2")]
        pub fn into_index_worktree_iter(
            mut self,
            patterns: impl IntoIterator<Item = BString>,
        ) -> Result<index_worktree::Iter> {
            // deactivate the tree-iteration
            self.head_tree = None;
            Ok(index_worktree::Iter {
                inner: self.into_iter(patterns)?,
            })
        }
    }

    impl Iterator for super::Iter {
        type Item = Result<Item>;

        fn next(&mut self) -> Option<Self::Item> {
            self.inner.next().map(|res| {
                res.map(|item| match item {
                    crate::status::Item::IndexWorktree(item) => item,
                    crate::status::Item::TreeIndex(_) => unreachable!("BUG: we deactivated this kind of traversal"),
                })
            })
        }
    }

    /// Access
    impl super::Iter {
        /// Return the scan outcome if available. See [`crate::status::Iter::outcome_mut()`] for details.
        pub fn outcome_mut(&mut self) -> Option<&mut crate::status::Outcome> {
            self.inner.out.as_mut()
        }

        /// Consume the iterator and return the scan outcome, if available as described in [`Self::outcome_mut()`].
        pub fn into_outcome(mut self) -> Option<crate::status::Outcome> {
            self.inner.out.take()
        }
    }
}
