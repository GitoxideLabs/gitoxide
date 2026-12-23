pub use gix_status as plumbing;

mod fsmonitor;
mod sparse;

use crate::{Repository, Result, config, config::cache::util::ApplyLeniencyDefault};

#[cfg(feature = "parallel")]
type Interrupt<'repo> = std::sync::Arc<dyn Fn() -> bool + Send + Sync + 'static>;
#[cfg(not(feature = "parallel"))]
type Interrupt<'repo> = Box<dyn Fn() -> bool + Sync + 'repo>;

/// A structure to hold options configuring the status request, which can then be turned into an iterator.
pub struct Platform<'repo, Progress>
where
    Progress: gix_utils::progress::Progress + 'static,
{
    repo: &'repo Repository,
    progress: Progress,
    index: Option<crate::worktree::IndexPersistedOrInMemory>,
    head_tree: Option<Option<gix_hash::ObjectId>>,
    submodules: Submodule,
    index_worktree_options: index_worktree::Options,
    skip_dirwalk: bool,
    tree_index_renames: tree_index::TrackRenames,
    skip_tree_index_if_unchanged: bool,
    should_interrupt: Option<Interrupt<'repo>>,
}

/// How to obtain a submodule's status.
#[derive(Copy, Clone, Debug, Ord, PartialOrd, Eq, PartialEq, Hash)]
pub enum Submodule {
    /// Use an eligible `diff.ignoreSubmodules` setting or fall back to the submodule's own
    /// [`ignore` value](crate::Submodule::ignore) to determine which submodules participate
    /// in the status query and to what extent.
    AsConfigured {
        /// If `true`, default `false`, the computation will stop once the first in a ladder operations
        /// ordered from cheap to expensive shows that the submodule is dirty.
        /// Thus, submodules that are clean will still impose the complete set of computation, as configured.
        check_dirty: bool,
    },
    /// Instead of the configuration, use the given ['ignore' value](crate::submodule::config::Ignore).
    /// This makes it possible to fine-tune the amount of work invested in this status, while allowing
    /// to turn off all submodule status information.
    Given {
        /// The portion of the submodule status to ignore.
        ignore: crate::submodule::config::Ignore,
        /// If `true`, default `false`, the computation will stop once the first in a ladder operations
        /// ordered from cheap to expensive shows that the submodule is dirty.
        /// Thus, submodules that are clean will still impose the complete set of computation, as given.
        check_dirty: bool,
    },
}

/// How untracked files should be handled.
#[derive(Default, Copy, Clone, Debug, Ord, PartialOrd, Eq, PartialEq, Hash)]
pub enum UntrackedFiles {
    /// Do not show any untracked files.
    ///
    /// This can mean no directory walk is performed.
    None,
    /// If possible, collapse files into their parent folders to reduce the amount of
    /// emitted untracked files.
    #[default]
    Collapsed,
    /// Show each individual untracked file or directory (if empty directories are emitted) that the dirwalk encountered .
    Files,
}

impl Default for Submodule {
    fn default() -> Self {
        Submodule::AsConfigured { check_dirty: false }
    }
}

/// Status
impl Repository {
    /// Prepare a pool to share across status calls. Its workers start when work is submitted,
    /// after loading the index for a standalone status call. An explicit `threads` overrides trusted
    /// `gitoxide.core.ioThreads`. Zero selects all logical cores. By default use four on
    /// macOS and all logical cores elsewhere. Even in larger pools, macOS shares four
    /// slots for tracked-file metadata lookups across worktrees and submodules.
    /// Directory walks and content comparisons can use the full pool.
    ///
    /// Set `idle_timeout` to let idle workers exit and restart on demand, or use
    /// `None` to keep them until the last pool handle is dropped.
    pub fn status_thread_pool(
        &self,
        threads: Option<usize>,
        idle_timeout: Option<std::time::Duration>,
    ) -> Result<gix_parallel::ThreadPool> {
        use crate::config::cache::util::ApplyLeniency;
        use gix_error::{ResultExt, message};
        let key = &config::tree::gitoxide::Core::IO_THREADS;
        let threads = match threads {
            Some(n) => n,
            None => key
                .try_into_usize(self.config.resolved.integer_filter(key, self.filter_config_section()))
                .with_leniency(self.config.lenient_config)?
                .unwrap_or(if cfg!(target_os = "macos") { 4 } else { 0 }),
        };
        gix_parallel::ThreadPool::new(threads, idle_timeout).or_raise(|| message("Could not prepare status workers"))
    }

    /// Obtain a platform for configuring iterators for traversing git repository status information.
    ///
    /// Like `git status`, loading the default index for status decodes it without verifying its trailing checksum.
    /// `index.skipHash` controls whether a checksum is written when status refreshes the index.
    ///
    /// Trusted `core.fsmonitor` hook commands accelerate tracked-file checks using protocol 1 or 2.
    /// Setting it to `true` queries Git's built-in daemon and starts it on demand when supported.
    /// Setting `core.fsmonitor=false` bypasses queries and saved validity information. Unlike Git,
    /// an unrelated index write retains the token and marks every entry for rechecking.
    /// Set `gitoxide.fsmonitor.allowExternalCommands=false` to limit status to running daemons.
    /// Compatible whole-worktree walks reuse Git's existing untracked cache after validating worktree identity
    /// and ignore rules. Without a usable filesystem monitor checkpoint, status checks directory metadata.
    /// Status can resolve the types of a few untracked files directly while reusing their cached directory.
    /// On macOS, `core.fsCache=true` lets parallel builds reuse verified parent directory
    /// metadata from tracked checks for unmonitored caches. Workers can also read stale
    /// directories in parallel for the walk. A cache miss can delay the walk.
    /// On Windows, this check ignores directory lengths to match Git for Windows.
    /// With literal filenames on Windows, status can reuse ASCII listings by checking directories
    /// that contain non-ASCII tracked filenames separately.
    /// Precious-file parsing permits reuse when the ignore patterns have the same meaning as in Git.
    /// `core.untrackedCache=false` removes the cache on writeback. `GIT_DISABLE_UNTRACKED_CACHE` bypasses reuse.
    /// Compatible full scans repopulate an existing untracked cache, including when an unusable
    /// monitor response requires a fresh checkpoint. Set `core.untrackedCache=true` to create one.
    /// Other walk modes read directories normally.
    /// Like Git, an existing cache assumes `core.ignoreCase` has not changed since it was populated.
    /// After changing that setting, remove the cache with `git update-index --no-untracked-cache` before warming it again.
    /// Call [`Outcome::write_changes()`] after consuming the iterator to save the refreshed monitor
    /// checkpoint, entry validity, and invalidated directory listings when a write is warranted.
    /// Full submodule scans add their index updates to the same outcome.
    /// Optional writes honor `gitoxide.core.optionalLocks` (overridden by `GIT_OPTIONAL_LOCKS` at open)
    /// and skip the refresh if the index is locked or has changed since the scan.
    /// Token-only updates retain the old checkpoint on disk; `gitoxide.fsmonitor.forceUpdateThreshold`
    /// bounds the number of repeated events before requesting a write, as in Git (default: 100 paths).
    /// Daemon retry, timeout, and response-size limits are configured through
    /// [`gitoxide.fsmonitor`](crate::config::tree::gitoxide::FsMonitor).
    /// Client-only builds look for the endpoint in the Git directory. Builds with `fsmonitor-server`
    /// also resolve alternate socket locations for remote Git directories.
    ///
    /// By default, this is set to the fastest and most immediate way of obtaining a status,
    /// which is most similar to
    ///
    /// `git status --ignored=no`
    ///
    /// which implies that submodule information is provided by default.
    ///
    /// `status.showUntrackedFiles` controls the initial untracked-file mode, which defaults to collapsed.
    /// Use [`Platform::untracked_files`] to override it and [`Platform::dirwalk_options`] to customize the walk.
    ///
    /// Pass `progress` to receive progress information on file modifications on this repository.
    /// Use [`progress::Discard`](crate::progress::Discard) to discard all progress information.
    ///
    /// Pass a clone of the same [`Self::status_thread_pool()`] to share workers across
    /// checkouts, the tracked scan, directory walk, staged comparison and submodules.
    /// With `None` the scans run on the calling thread. Index decoding uses
    /// `index.threads` independently of the pool.
    ///
    /// ### Deviation
    /// On Unix and Windows, an unset `core.fsmonitor` lets status query an already-running daemon in
    /// a fully trusted repository when its socket or named pipe is owned by the current user. If the
    /// query fails, status checks tracked files directly. `core.fsmonitor=true` enables native on-demand startup.
    pub fn status<P>(&self, progress: P, thread_pool: Option<gix_parallel::ThreadPool>) -> Result<Platform<'_, P>>
    where
        P: gix_utils::progress::Progress + 'static,
    {
        let platform = Platform {
            repo: self,
            progress,
            index: None,
            submodules: Submodule::default(),
            should_interrupt: None,
            head_tree: Some(None),
            skip_tree_index_if_unchanged: false,
            tree_index_renames: Default::default(),
            skip_dirwalk: false,
            index_worktree_options: index_worktree::Options {
                thread_pool,
                dirwalk_options: Some(self.dirwalk_options()?),
                ..Default::default()
            },
        };

        let untracked = self
            .config
            .resolved
            .string_implicit(config::tree::Status::SHOW_UNTRACKED_FILES)
            .flatten()
            .map(|value| {
                config::tree::Status::SHOW_UNTRACKED_FILES
                    .try_into_show_untracked_files(value)
                    .with_lenient_default(self.config.lenient_config)
            })
            .transpose()?
            .unwrap_or_default();

        Ok(platform.untracked_files(untracked))
    }

    fn for_status(&self) -> Self {
        let mut repo = self.clone();
        repo.index.for_status = true;
        repo
    }
}

mod is_dirty {
    use crate::{Repository, Result};

    impl Repository {
        /// Returns `true` if the repository is dirty.
        /// This means it's changed in one of the following ways:
        ///
        /// * the index was changed in comparison to its working tree
        /// * the working tree was changed in comparison to the index
        /// * submodules are taken in consideration, along with their `ignore` and `isActive` configuration
        ///
        /// Untracked files do not affect this flag. If no change can be established and a tracked
        /// entry could not be checked, return its error.
        // TODO(performance): this could be its very own implementation with parallelism and the special:
        //                    stop once there is a change flag, but without using the iterator for
        //                    optimal resource usage.
        pub fn is_dirty(&self) -> Result<bool> {
            let repo = self.for_status();
            {
                let head_tree_id = repo.head_tree_id_or_empty()?;
                let mut index_is_dirty = false;

                // Check the whole repository even when called from a subdirectory.
                let mut pathspec = repo
                    .pathspec(
                        None::<&str>,
                        &gix_index::State::new(repo.object_hash()),
                        gix_worktree::stack::state::attributes::Source::IdMapping,
                        Default::default(),
                    )
                    .expect("Impossible for this to fail without patterns");
                // Run this first as there is a high likelihood to find something, and it's very fast.
                repo.tree_index_status_inner(
                    &head_tree_id,
                    &*repo.index_or_empty()?,
                    Some(&mut pathspec),
                    crate::status::tree_index::TrackRenames::Disabled,
                    crate::status::tree_index::CacheTree::SkipUnchanged,
                    |_, _, _| {
                        index_is_dirty = true;
                        Ok(std::ops::ControlFlow::Break(()))
                    },
                )?;
                if index_is_dirty {
                    return Ok(true);
                }
            }
            let iter = repo
                .status(gix_utils::progress::Discard, Some(repo.status_thread_pool(None, None)?))?
                .index_worktree_rewrites(None)
                .index_worktree_submodules(crate::status::Submodule::AsConfigured { check_dirty: true })
                .index_worktree_options_mut(|opts| {
                    opts.dirwalk_options = None;
                })
                .into_index_worktree_iter(Vec::new())?;
            let mut incomplete = None;
            for item in iter {
                match item {
                    Ok(_) => return Ok(true),
                    Err(err) if err.error().is::<gix_status::EntryError>() => incomplete = Some(err),
                    Err(err) => return Err(err),
                }
            }
            incomplete.map_or(Ok(false), Err)
        }
    }
}

mod platform;

///
pub mod index_worktree;

///
pub mod tree_index;

mod iter;
pub(crate) use iter::types::IndexUpdate;
pub use iter::types::{Item, Iter, Outcome};

/// Synchronous status collection for [`Platform::into_vec()`], without background producer threads.
#[cfg(feature = "status-monitor")]
mod collect;

/// Owned [status snapshots](crate::status::monitor::Snapshot) maintained by repository and submodule notifications.
///
/// Subscribe with [`RepositoryMonitor::worktree_status()`](crate::notify::RepositoryMonitor::worktree_status).
#[cfg(feature = "status-monitor")]
pub mod monitor;
#[cfg(feature = "status-monitor")]
pub use monitor::handle::WorktreeStatusHandle;
