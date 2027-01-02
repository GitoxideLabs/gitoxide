//! Filesystem monitoring for Git repositories and their worktrees, interpreted using repository layout and ignore rules.
//!
//! A [`RepositoryMonitor`] watches Git metadata and worktree files
//! for changes. The operating system reports filesystem events such as file creation, modification
//! and removal. The monitor groups these events into *notifications*, each identifying a part of
//! the repository that may have changed.
//!
//! For example, replacing `.git/index` can produce several filesystem events. The monitor reports
//! that the index may have changed, allowing an application to refresh its cached index. The
//! notification describes neither the individual edits nor the Git operation that made them.
//! Set [`Options::worktree_batch_interval`](crate::notify::Options::worktree_batch_interval) to
//! reduce how often bursts of worktree edits are published.
//!
//! ## Monitor lifecycle
//!
//! [`Repository::monitor()`] creates a monitor for the repository. The monitor retains paths and
//! watches, but not the repository itself.
//!
//! The first call to [`service()`](crate::notify::RepositoryMonitor::service) discovers the paths
//! to watch and registers them. A [shared pool](crate::notify::Options::watch_pool) can defer
//! installation until all monitors have submitted their paths. Subsequent calls collect pending
//! events, verify coverage and update the set of watches as needed. The `opener`
//! callback supplies a freshly opened repository when an update requires one.
//! [`next_timeout()`](crate::notify::RepositoryMonitor::next_timeout) determines how long an event
//! loop can wait before the next call to `service()`.
//!
//! Each call to `service()` returns an [`Outcome`]:
//!
//! - [`primary`](crate::notify::Outcome::primary) reports when the primary Git directory disappears,
//!   returns, or changes location. It describes a transition, not the current state.
//! - [`changes`](crate::notify::Outcome::changes) identifies Git data that may need refreshing.
//! - [`additional_invalidations`](crate::notify::Outcome::additional_invalidations) identifies application
//!   dependencies that may have changed, even when there are no Git changes.
//! - [`errors`](crate::notify::Outcome::errors) lists failures encountered during the same call.
//!   A failure does not discard changes.
//! - [`coverage`](crate::notify::Outcome::coverage) describes the state of the watches. It can change
//!   even when there are no changes or errors to report. After a failure, only
//!   [`Healthy`](crate::notify::CoverageStatus::Healthy) confirms that all enabled watches have been
//!   installed and verified.
//!
//! ## Recovery
//!
//! **Keep servicing the monitor**, including during quiet periods and after errors. Use
//! [`next_timeout()`](crate::notify::RepositoryMonitor::next_timeout) to wake for scheduled work
//! even if no more filesystem events arrive. The monitor retries failed registrations, verifies
//! replacement watches and reports broader invalidations when events were lost. Process changes
//! even when the same outcome contains errors. There is no need to wait for healthy coverage first.
//!
//! Use [`coverage`](crate::notify::Outcome::coverage) to display watch health, not to drive repairs.
//! In particular, do not call [`rescan()`](crate::notify::RepositoryMonitor::rescan) in response to
//! [`Recovering`](crate::notify::CoverageStatus::Recovering): it bypasses the cooldown that limits
//! full scans during repeated event loss. Reserve it for a user request or independent evidence
//! that the cache is stale. Healthy watches do not imply that the application has refreshed its data.
//!
//! **Keep the checkout path, not just its resolved Git directory.** For a working tree, reopen the
//! checkout root in `opener` so that a new `.git` file can point to a different Git directory.
//! For a bare repository, reopen the Git directory itself. While
//! [`is_primary_missing()`](crate::notify::RepositoryMonitor::is_primary_missing) is true, skip work
//! that requires the primary repository, but continue servicing the monitor so it can find it again.
//! On restoration or relocation, use the current [`layout()`](crate::notify::RepositoryMonitor::layout)
//! and replace caches tied to the old checkout identity.
//!
//! ## Watched paths
//!
//! By default, [`WorktreeCoverage::ExcludeIgnoredFiles`]
//! skips fully ignored directories that contain no tracked files and filters out events for ignored,
//! untracked files. A notification for a directory or the entire worktree still requires a check
//! of the full reported scope against the current repository state. When the backend can update
//! coverage in place, the monitor installs new watches before reporting the affected paths and
//! verifies newly covered branches on a subsequent service pass. Replacement or loss can still
//! broaden the invalidation to the entire checkout.
//!
//! [`Options::additional_paths`](crate::notify::Options::additional_paths) extends monitoring to
//! application files. Give each [dependency](crate::notify::InvalidationPath) a caller-chosen
//! [ID](crate::notify::InvalidationId) and use [`Changes::default()`](crate::notify::Changes) to
//! receive its ID without requesting a Git refresh.
//!
//! In repositories that use reftable, the monitor reports possible reference changes without reading
//! reference values. When evaluating ignore rules, the monitor shares `gix`'s limitations with
//! branch-dependent configuration in reftable repositories.
//!
//! ## Multiple worktrees
//!
//! By default, [`Repository::monitor()`] watches only the worktree in which the repository was opened.
//! This can be Git's main worktree or any linked worktree. This API calls it the monitor's
//! *primary worktree* and reports its changes in [`Outcome::changes`](crate::notify::Outcome::changes).
//!
//! [`Options::all_worktrees`](crate::notify::Options::all_worktrees) extends monitoring to other
//! worktrees while retaining a single set of watches for shared Git metadata.
//!
//! Two filters control the scope of monitoring. Both identify worktrees by their Git directories,
//! not by their checkout roots:
//!
//! - [`worktree_filter`](crate::notify::Options::worktree_filter) selects additional worktrees to
//!   monitor. It never excludes the primary worktree. When the primary worktree is a linked worktree,
//!   [`Repository::common_dir()`] identifies the main worktree.
//! - [`checkout_filter`](crate::notify::Options::checkout_filter) selects which of the monitored
//!   worktrees, including the primary one, receive watches for checked-out files. It does not affect
//!   monitoring of Git metadata or the discovery of added and removed worktrees.
//!
//! For example, with `all_worktrees` enabled and `worktree_filter` set to `None`, the monitor tracks
//! metadata for every worktree. A `checkout_filter` containing only the active worktree's Git directory
//! limits file watches to that checkout. [`update_checkout_filter()`](crate::notify::RepositoryMonitor::update_checkout_filter)
//! switches file watches without reporting worktree additions or removals.
//! [`update_subscriptions()`](crate::notify::RepositoryMonitor::update_subscriptions) changes the set
//! of additional worktrees and application paths without restarting the monitor.
//!
//! [`Layout::worktree_id()`](crate::notify::Layout::worktree_id) and
//! [`WorktreeChanges::worktree_id()`](crate::notify::WorktreeChanges::worktree_id) identify a linked
//! registration across checkout moves. Use [`worktree_by_id()`](crate::notify::RepositoryMonitor::worktree_by_id)
//! to find its current monitored layout. The main repository has no ID, even when it is not the primary.
//!
//! [`layout()`](crate::notify::RepositoryMonitor::layout) describes the primary worktree. After the
//! first `service()` call, [`other_worktrees()`](crate::notify::RepositoryMonitor::other_worktrees)
//! lists the other discovered worktrees, including temporarily inaccessible ones.
//! [`Outcome::other_worktrees`](crate::notify::Outcome::other_worktrees) reports their file and
//! metadata changes as well as worktree additions, moves and removals.
//!
//! ## Raw filesystem events and shared watches
//!
//! [`plumbing::Watcher`](gix_notify::Watcher) provides the underlying filesystem events
//! without interpreting Git layouts, ignore rules or repository dependencies. The caller registers
//! paths with [`replace()`](crate::notify::plumbing::Watcher::replace) before reading the initial state
//! and manages subsequent watch updates, bounded event batches, delivery fences and recovery from event loss.
//!
//! [`Options::watch_pool`](crate::notify::Options::watch_pool) allows repository monitors and raw
//! event consumers to share physical watches. Each consumer retains its own paths and bounded event queue.
//!
//! ## Optional features
//!
//! `async-notify` adds Tokio support. `status-monitor` allows applications to cache status per worktree.
#![cfg_attr(
    feature = "async-notify",
    doc = "

### Tokio integration

Monitor construction remains synchronous. Use [crate::notify::RepositoryMonitor::into_async()] to keep a monitor
and its application state together. [crate::notify::AsyncRepositoryMonitor::with_blocking()] runs registration, discovery
and outcome processing on a Tokio blocking worker. Between calls, [crate::notify::RepositoryMonitor::ready_async()]
waits for events or deadlines without polling. Cancellation and idle drop release resources on the
blocking pool. [crate::notify::AsyncRepositoryMonitor::shutdown()] waits for cleanup.

The blocking APIs remain available. The raw [`plumbing::asynchronous::Watcher`](gix_notify::asynchronous::Watcher)
does not require Tokio."
)]
#![cfg_attr(
    feature = "status-monitor",
    doc = "

### Per-worktree status

[`open_worktree()`](crate::notify::RepositoryMonitor::open_worktree) opens a worktree's repository
with the monitor's settings, given the Git directory from a layout or notification.
[`worktree_status()`](crate::notify::RepositoryMonitor::worktree_status) creates a handle that caches
status for that worktree. Its first [`refresh()`](crate::status::WorktreeStatusHandle::refresh)
scans the entire checkout. Individual entries can still report errors.

Subsequent `service()` calls mark affected parts of the snapshot for recomputation. The next
`refresh()` updates the snapshot. Dropping a clean worktree's handle after the initial refresh
releases the cache but leaves its submodule watches active. The monitor continues to report
submodule changes at their paths in the parent worktree.

A missing or relocated primary Git directory permanently closes its old status handles.
See the [status event loop](crate::status::monitor#event-loop) for reacquiring handles and
scheduling refresh retries separately from watch repairs."
)]

use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use classify::{MetadataScope, classify_dependencies, classify_metadata, classify_metadata_scoped};
use gix_error::{ErrorExt, ResultExt, message};
use gix_hashtable::hash_table::HashTable;
/// Native notification events, budgets, fences and watcher primitives.
pub use gix_notify as plumbing;
use plumbing::{Event, EventKind, PathKind};

use crate::{
    Error, Repository, Result,
    bstr::{BStr, BString},
};

#[cfg(feature = "async-notify")]
mod asynchronous;
#[cfg(feature = "async-notify")]
pub use asynchronous::AsyncRepositoryMonitor;
#[cfg(all(feature = "async-notify", feature = "status-monitor"))]
pub(crate) use asynchronous::WorkerOwned;
mod classify;
mod excludes;
#[cfg(feature = "status-monitor")]
pub(crate) use excludes::PathCache;
mod external_files;
mod inventory;
mod recovery;
pub use recovery::CoverageStatus;
#[cfg(feature = "status-monitor")]
pub(crate) mod status;
mod subscriptions;
#[cfg(test)]
mod tests;
mod worktrees;

/// The repository data affected by a filesystem dependency.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum DependencyKind {
    /// A configuration file, including an active include or a missing optional root.
    Configuration,
    /// An ignore file, including global excludes when ignore-aware coverage needs them.
    Ignore,
    /// An attributes file, including a configured or global source.
    Attributes,
}

/// A resolved filesystem dependency, including files that do not exist yet.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct Dependency {
    /// The dependency's filesystem path.
    pub path: PathBuf,
    /// What must be refreshed when the file changes.
    pub kind: DependencyKind,
}

impl InvalidationPath {
    /// Watch `dependency` under `id` and invalidate the Git data described by its kind.
    pub fn from_dependency(id: InvalidationId, dependency: Dependency) -> Self {
        let mut changes = Changes::default();
        match dependency.kind {
            DependencyKind::Configuration => changes.configuration = true,
            DependencyKind::Ignore => changes.ignores = true,
            DependencyKind::Attributes => changes.attributes = true,
        }
        Self {
            id,
            path: dependency.path,
            changes,
        }
    }
}

/// Detached paths in native filesystem spelling describing one repository and its optional worktree.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Layout {
    /// The linked worktree registration name in native spelling, before resolving watch paths.
    /// See [`Self::worktree_id()`] for the Git representation.
    pub registration: Option<std::ffi::OsString>,
    /// The current worktree's administrative directory.
    pub git_dir: PathBuf,
    /// The directory shared by linked worktrees.
    pub common_dir: PathBuf,
    /// The working directory, absent for bare repositories.
    pub worktree: Option<PathBuf>,
    /// The selected index, watched when it is within the repository or worktree.
    /// Its absolute path is only resolved through symlinks when the selected monitoring needs it.
    pub index: PathBuf,
    /// Configuration, ignore and attribute dependencies used by the monitor.
    ///
    /// Includes `HEAD` for branch-conditioned configuration, configured pattern files even when missing,
    /// and the selected fallbacks for absent optional candidates. Ignore-aware worktree coverage
    /// also observes external ignore files. Configuration dependencies include external sources.
    /// Attribute dependencies stay within repository roots.
    pub dependencies: Vec<Dependency>,
}

/// Which worktree paths receive notification coverage.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum WorktreeCoverage {
    /// Skip fully ignored directories without tracked paths, stop at nested repositories, and
    /// suppress events for ignored, untracked files.
    ///
    /// Tracked files, directory content changes, and events whose file type cannot be resolved remain visible.
    /// A watched directory's own metadata changes need no refresh when child events are reported separately.
    /// Each covered checkout retains tracked names, Git's exclude stack, and index-backed ignore blobs
    /// so ordinary file events can be filtered without opening a repository.
    ///
    /// Without native recursive watches, directories without permission to search them are left out until
    /// their permissions change.
    #[default]
    ExcludeIgnoredFiles,
    /// Recursively observe the entire worktree, including ignored paths and nested repositories.
    ///
    /// No index or ignore evaluation is needed to select directories. Classified worktree scopes
    /// exclude administrative paths. Creating, removing, or renaming a nested `.git` entry invalidates
    /// its containing repository; [`plumbing::Watcher`] does not filter administrative paths.
    /// Use this when the consumer will filter invalidations using its own current repository state.
    All,
}

/// An application-defined key for one or more [watched paths](InvalidationPath).
///
/// Reuse a key for paths that invalidate the same cache. No value is reserved.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct InvalidationId(pub u64);

/// An application filesystem dependency and the caches to invalidate when it changes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InvalidationPath {
    /// Report this key in [`Outcome::additional_invalidations`], independently of [`Self::changes`].
    pub id: InvalidationId,
    /// A file or directory in native filesystem spelling, including paths outside the repository.
    ///
    /// Nonempty absolute or relative paths are accepted without prior normalization or
    /// [`std::fs::canonicalize()`]. At construction, relative paths are based on
    /// [`Repository::current_dir()`], not necessarily the worktree root. Resolution makes
    /// paths absolute, resolves symlinks and normalizes `.` and `..`, preserving missing
    /// components. Windows paths use native verbatim spelling, and Unicode precomposition
    /// follows the repository's filesystem options.
    /// Missing paths are observed through their nearest existing parent; existing directories
    /// and their descendants receive recursive coverage. Parent watches also detect atomic
    /// replacement. Ancestor events can conservatively invalidate this path.
    pub path: PathBuf,
    /// Invalidations merged into [`Outcome::changes`], using the selected checkout's relative paths.
    ///
    /// Use `Changes::default()` to report only the ID. This does not suppress ordinary Git
    /// classification of the same event. Disabling [`Options::metadata`] suppresses Git metadata
    /// flags, not IDs. Scopes apply to the primary checkout, not other linked worktrees.
    pub changes: Changes,
}

/// Scheduling and subscription options.
/// Durations must fit the platform's monotonic clock range; [`Repository::monitor()`] rejects overflow.
#[derive(Clone, Debug)]
pub struct Options {
    /// Share physical watches with other repository monitors and raw event consumers.
    ///
    /// The pool's backend policy and queue limits apply to shared registrations across this monitor,
    /// linked checkouts and submodules. Independent roots can change without invalidating
    /// this monitor's baseline. If another subscriber disrupts coverage, the next service
    /// pass requests a fresh baseline without starting a loss cooldown.
    ///
    /// To start several monitors together, use [`plumbing::WatchPool::defer_registrations()`]
    /// and give each monitor a [`plumbing::RegistrationBatch::pool()`] handle. Call
    /// [`RepositoryMonitor::service()`] once per monitor to discover and submit its watches.
    /// Keep those outcomes, but call [`plumbing::RegistrationBatch::finish()`] before reading
    /// the initial repository state. Changes before installation may not generate events.
    /// Dropping the batch also installs watches for live monitors. Continue servicing the
    /// monitors to verify discovery and handle any registration failures.
    pub watch_pool: Option<plumbing::WatchPool>,
    /// Publish repository metadata invalidations, including the index when worktree coverage is enabled.
    ///
    /// Defaults to `true`. If disabled, only worktree scopes and application IDs are published,
    /// even after errors or coverage loss. Ignore-aware worktree coverage still watches configuration (including
    /// `HEAD` for branch-conditioned includes), ignore, index and layout dependencies internally,
    /// without enumerating refs or linked worktrees.
    pub metadata: bool,

    /// Also observe the main and other linked worktrees, sharing one metadata subscription set.
    ///
    /// Defaults to `false` and requires `metadata = true`. Metadata-only mode retains each
    /// checkout's private metadata and membership even with [`Self::worktree_coverage`] disabled.
    /// Each checkout uses its own index and ignore rules. Additional checkout changes are returned
    /// in [`Outcome::other_worktrees`]; the selected checkout retains [`Outcome::changes`].
    pub all_worktrees: bool,

    /// Select which additional worktrees to subscribe to when [`Self::all_worktrees`] is `true`.
    ///
    /// `None` subscribes to every additional worktree. `Some(paths)` subscribes only to worktrees
    /// with matching Git directories; an empty list subscribes to none. For another linked worktree,
    /// pass its private Git directory (for example, `/projects/repo/.git/worktrees/feature`), not its
    /// checkout root. Paths are resolved like [`InvalidationPath::path`].
    ///
    /// When creating a monitor from a linked-worktree repository, pass that repository's
    /// [`Repository::common_dir()`] as the only filter entry to subscribe to the main worktree
    /// but no other additional worktrees. The linked worktree remains the primary; the main worktree
    /// appears in [`Outcome::other_worktrees`]. A bare main repository has no checkout to include.
    ///
    /// Excluded worktrees are not opened or monitored separately. The primary, shared metadata,
    /// and worktree membership are not filtered. In particular, the common directory is still
    /// watched for shared metadata when the main worktree is excluded. Use [`Self::checkout_filter`]
    /// to limit only checkout watches.
    ///
    /// Use [`RepositoryMonitor::update_subscriptions()`] to change the selection; registrations
    /// whose Git directories move must be selected anew.
    pub worktree_filter: Option<Vec<PathBuf>>,

    /// Select which subscribed worktrees get native checkout watches when [`Self::worktree_coverage`] is enabled.
    ///
    /// `None` covers every subscribed checkout. `Some(paths)` covers only subscribed checkouts
    /// with matching Git directories; an empty list covers none. The main worktree uses the common
    /// Git directory as its key, just as for [`Self::worktree_filter`]. Paths are resolved like
    /// [`InvalidationPath::path`].
    ///
    /// Unlike [`Self::worktree_filter`], this also filters checkout coverage for the repository used
    /// to create the monitor. It cannot include a worktree excluded by [`Self::worktree_filter`]
    /// and does not change subscriptions, private metadata, or membership observation.
    ///
    /// Use [`RepositoryMonitor::update_checkout_filter()`] to change coverage without reporting
    /// worktree additions or removals.
    pub checkout_filter: Option<Vec<PathBuf>>,

    /// Additional application dependencies, empty by default.
    ///
    /// On Windows, the native backend may report all watched siblings when a removed or renamed
    /// name such as `other.txt` could be an 8.3 alias and Windows doesn't identify its spelling.
    /// This trades occasional extra invalidations for not missing a change to the long name.
    /// SQLite names such as `database.sqlite` and `database.sqlite-wal` cannot be 8.3 aliases:
    /// creating or removing the WAL by that name does not invalidate the database itself.
    ///
    /// Paths need not be normalized or canonicalized by the caller; see [`InvalidationPath::path`].
    /// For example, on Unix:
    ///
    /// - With [`Repository::current_dir()`] equal to `/projects/repo` and `config` an ordinary
    ///   directory (not a symlink), `PathBuf::from("./config/../extra/settings.toml")` resolves to
    ///   `/projects/repo/extra/settings.toml`, even if `extra/settings.toml` does not exist.
    /// - If `/projects/shared` is a symlink to `/shared`, an absolute path supplied as
    ///   `PathBuf::from("/projects/shared/settings.toml")` resolves to `/shared/settings.toml`.
    pub additional_paths: Vec<InvalidationPath>,
    /// Observe the worktree when one exists, and its index if `metadata` is enabled.
    ///
    /// Defaults to `Some(WorktreeCoverage::ExcludeIgnoredFiles)`. `None` disables checkout coverage;
    /// if `metadata` is also disabled, servicing only observes `additional_paths`, without opening a repository.
    pub worktree_coverage: Option<WorktreeCoverage>,
    /// Maximum number of distinct paths in a pending [`Scope::Paths`], per checkout. Defaults to 4096.
    ///
    /// Exceeding this or [`Self::max_scope_bytes`] widens the scope to [`Scope::All`] instead of
    /// dropping paths. Set either limit to zero to request full worktree invalidations for file changes.
    /// This count also bounds the directories queued for incremental watch maintenance.
    pub max_scopes: usize,
    /// Maximum total length of the distinct Git paths in a pending [`Scope::Paths`], in bytes.
    /// Defaults to 4 MiB. Like [`Self::max_scopes`], this also applies to pending status refreshes.
    pub max_scope_bytes: usize,
    /// Maximum idle wait for blocking callers of [`RepositoryMonitor::next_timeout()`].
    ///
    /// Defaults to 250 ms and must be positive. Earlier deadlines take precedence.
    /// This also applies to submodule watches. It does not schedule status refreshes
    /// or periodic wakeups for asynchronous callers.
    pub poll_interval: Duration,
    /// Wait this long after a metadata or application event before publishing its invalidation.
    pub metadata_debounce: Duration,
    /// Publish a continuous metadata burst within this duration of its first observed event.
    pub max_latency: Duration,
    /// Batch notifications for ordinary worktree changes separately for each checkout.
    /// Defaults to zero, which disables batching.
    ///
    /// Batching applies to file creations, edits, renames, and deletions. The first change after
    /// a quiet period is published immediately. Further changes are merged and published at the
    /// end of the interval. Publishing that batch starts the next interval.
    ///
    /// What matters is **which paths changed**, not the kind of filesystem operation. For example,
    /// a write to `src/main.rs` can wait for the next batch, but a write to `.gitignore` can make
    /// previously ignored files visible to Git without any of those files changing.
    ///
    /// For this reason, worktree events that invalidate the index, ignore rules, or attributes
    /// bypass batching. All paths in the same event are published together, including both sides
    /// of a rename involving a rule file. Unrelated edits still wait for the batch deadline.
    ///
    /// Initial and recovery invalidations bypass batching to establish or restore the baseline
    /// for incremental changes. A full worktree invalidation covers all pending paths.
    pub worktree_batch_interval: Duration,
    /// Retry failed discovery, watch registration and status refreshes after this interval.
    ///
    /// Also limits full scans after recoverable event loss, independently for the metadata
    /// stream and each checkout stream. The first loss triggers immediate recovery. Further
    /// losses within the interval share one recovery at its end, even under continuous loss.
    /// Until then, [`CoverageStatus::Recovering`] reports the deadline and the full scan
    /// replaces incremental events from that stream. [`RepositoryMonitor::rescan()`] bypasses
    /// the cooldown. Defaults to five seconds and must be positive.
    pub retry_interval: Duration,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            watch_pool: None,
            metadata: true,
            all_worktrees: false,
            worktree_filter: None,
            checkout_filter: None,
            additional_paths: Vec::new(),
            worktree_coverage: Some(WorktreeCoverage::default()),
            max_scopes: 4096,
            max_scope_bytes: 4 * 1024 * 1024,
            poll_interval: Duration::from_millis(250),
            metadata_debounce: Duration::from_millis(100),
            max_latency: Duration::from_millis(250),
            worktree_batch_interval: Duration::ZERO,
            retry_interval: Duration::from_secs(5),
        }
    }
}

/// A literal, byte-preserving repository-relative path to invalidate, with advisory change hints.
///
/// The filesystem remains authoritative. Hints do not describe an operation journal, and rename
/// endpoints are not paired. Coalescing preserves each hint only when all observations agree;
/// otherwise that hint becomes `Any` and stays unknown for the remainder of the batch.
/// An [unknown operation](plumbing::EventKind::Any) on a known path still invalidates that path and its descendants.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PathChange {
    /// The affected repository-relative path. Its descendants may need reconciliation as well.
    pub path: BString,
    /// The watcher's hint about what happened at this path.
    ///
    /// `Any` also represents mixed observations or an invalidation widened to an ancestor directory;
    /// it does not itself indicate native coverage loss.
    pub kind: plumbing::EventKind,
    /// An object-type hint, which must not be used to infer whether the path still exists.
    ///
    /// For creates, modifications and renames without a native type, the monitor can report
    /// a file when it observes a non-directory at the exact path during classification.
    /// Widened ancestor-directory scopes use `Directory` rather than the triggering child's hint.
    pub path_kind: plumbing::PathKind,
}

/// Literal, byte-preserving repository-relative paths to invalidate.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Scope {
    /// Paths and their descendants may have changed, with coalesced advisory hints.
    ///
    /// Monitor outcomes contain unique paths sorted by their bytes, not by event order.
    /// With `core.precomposeUnicode` enabled, a native worktree event contributes both the
    /// reported spelling and its precomposed spelling if different, like Git's macOS monitor.
    /// A precomposed event does not generate a decomposed spelling.
    Paths(Vec<PathChange>),
    /// All worktree paths may have changed.
    All,
}

/// Parts of a checkout that may have changed and need to be read again.
///
/// The monitor reports changes in [`Outcome::changes`]. Applications can also construct `Changes`
/// to report their own writes to a status handle or specify what an [additional path](InvalidationPath::changes) invalidates.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Changes {
    /// References or `HEAD` may have changed.
    pub references: bool,
    /// The current worktree index may have changed (only with metadata and worktree enabled).
    pub index: bool,
    /// Configuration must be reloaded.
    pub configuration: bool,
    /// Ignore rules must be reloaded.
    /// Worktree scopes identify the affected subtrees when that information is available.
    pub ignores: bool,
    /// Attribute rules must be reloaded.
    /// Worktree scopes identify the affected subtrees when that information is available.
    pub attributes: bool,
    /// Operation state, such as a paused rebase, may have changed.
    pub operations: bool,
    /// Repository or linked-worktree membership/layout may have changed.
    pub layout: bool,
    /// Worktree paths to refresh, or `None` if no worktree invalidation is needed.
    pub worktree: Option<Scope>,
}

/// These constructors describe writes made by the application. Constructing a value alone does not
/// notify the monitor or refresh any caches.
#[cfg_attr(
    feature = "status-monitor",
    doc = "

After an application writes to a checkout, it can pass the changes to
[`WorktreeStatusHandle::invalidate_changes()`](crate::status::WorktreeStatusHandle::invalidate_changes)
so the next [`refresh()`](crate::status::WorktreeStatusHandle::refresh) accounts for the write
without waiting for filesystem notifications. For example, after staging a file:

```no_run
# fn example(status: &mut gix::status::WorktreeStatusHandle, repo: &gix::Repository) -> gix::Result<()> {
use gix::notify::Changes;

status.invalidate_changes(&Changes::index());
let update = status.refresh(repo, || false)?;
# Ok(()) }
```"
)]
impl Changes {
    /// Describe an index-only change, such as staging or unstaging a file.
    ///
    /// Passing `&Changes::index()` to a status handle's `invalidate_changes()` method makes the next
    /// refresh check the index. If the application also wrote worktree files, [`Self::merge()`] can
    /// combine this value with [`Self::worktree_paths()`] or [`Self::all_worktree()`].
    pub fn index() -> Self {
        Self {
            index: true,
            ..Self::default()
        }
    }

    /// Describe a change to worktree files when the affected paths are unknown.
    ///
    /// For example, after running a formatter that does not list the files it rewrote, an application
    /// can pass `&Changes::all_worktree()` to a status handle's `invalidate_changes()` method. The next
    /// refresh checks the entire worktree without this change invalidating the index or other Git metadata.
    /// If the formatter lists the affected paths, [`Self::worktree_paths()`] allows a narrower refresh.
    pub fn all_worktree() -> Self {
        Self {
            worktree: Some(Scope::All),
            ..Self::default()
        }
    }

    /// Invalidate the literal, repository-relative `paths` and their descendants after application writes.
    ///
    /// An empty iterator invalidates nothing. The empty path denotes the checkout root.
    /// Include rule changes even on case-insensitive filesystems. Status expands rule files
    /// to their affected directories. As in [`Self::merge()`], the default scope limits apply.
    pub fn worktree_paths(paths: impl IntoIterator<Item = impl Into<BString>>) -> Self {
        let options = Options::default();
        let mut changes = Self::default();
        for path in paths {
            let path = path.into();
            let name = path.rsplit(|byte| *byte == b'/').next().unwrap_or_default();
            let modules = name.eq_ignore_ascii_case(b".gitmodules");
            changes.ignores |= name.eq_ignore_ascii_case(b".gitignore");
            changes.attributes |= modules || name.eq_ignore_ascii_case(b".gitattributes");
            if path.is_empty() || modules {
                changes.worktree = Some(Scope::All);
            } else {
                options.insert_worktree_path(
                    &mut changes.worktree,
                    PathChange {
                        path,
                        kind: EventKind::Any,
                        path_kind: PathKind::Any,
                    },
                );
            }
        }
        changes
    }
}

/// Inspect and combine invalidations for one checkout.
impl Changes {
    /// Return whether no Git data was invalidated for this checkout. Use [`Outcome::has_invalidations()`]
    /// to include application dependencies and other checkouts.
    pub fn is_empty(&self) -> bool {
        !self.references
            && !self.index
            && !self.configuration
            && !self.ignores
            && !self.attributes
            && !self.operations
            && !self.layout
            && self.worktree.is_none()
    }

    /// Merge invalidations from `other` for the same checkout, coalescing path hints
    /// and widening to [`Scope::All`] if the default [`Options::max_scopes`] or
    /// [`Options::max_scope_bytes`] is exceeded. Monitors use their configured limits instead.
    /// An unscoped ignore or attribute change still affects the whole checkout when
    /// merged with unrelated path invalidations in either order.
    pub fn merge(&mut self, other: Self) {
        self.merge_with_options(other, &Options::default());
    }

    pub(crate) fn merge_with_options(&mut self, other: Self, options: &Options) {
        let unscoped = |changes: &Self| changes.worktree.is_none() && (changes.ignores || changes.attributes);
        if unscoped(self) && other.worktree.is_some() || unscoped(&other) && self.worktree.is_some() {
            self.worktree = Some(Scope::All);
        }
        self.references |= other.references;
        self.index |= other.index;
        self.configuration |= other.configuration;
        self.ignores |= other.ignores;
        self.attributes |= other.attributes;
        self.operations |= other.operations;
        self.layout |= other.layout;
        options.merge_scopes(&mut self.worktree, other.worktree);
    }
}

// Apply the same per-checkout budgets to notifications and pending status refreshes.
impl Options {
    pub(crate) fn merge_scopes(&self, scope: &mut Option<Scope>, other: Option<Scope>) {
        match other {
            None => {}
            Some(Scope::All) => *scope = Some(Scope::All),
            Some(Scope::Paths(paths)) => {
                for path in paths {
                    self.insert_worktree_path(scope, path);
                }
            }
        }
    }

    pub(crate) fn insert_worktree_path(&self, scope: &mut Option<Scope>, change: PathChange) {
        let Scope::Paths(paths) = scope.get_or_insert_with(|| Scope::Paths(Vec::new())) else {
            return;
        };
        if let Some(previous) = paths.iter_mut().find(|previous| previous.path == change.path) {
            if previous.kind != change.kind {
                previous.kind = EventKind::Any;
            }
            if previous.path_kind != change.path_kind {
                previous.path_kind = PathKind::Any;
            }
            return;
        }
        if paths.len() >= self.max_scopes
            || paths
                .iter()
                .map(|p| p.path.len())
                .sum::<usize>()
                .saturating_add(change.path.len())
                > self.max_scope_bytes
        {
            *scope = Some(Scope::All);
        } else {
            paths.push(change);
        }
    }
}

// Invalidate an entire watch domain when individual changes are unknown.
impl Changes {
    fn metadata_all() -> Self {
        Self {
            references: true,
            configuration: true,
            ignores: true,
            attributes: true,
            operations: true,
            layout: true,
            ..Self::default()
        }
    }

    fn worktree_all() -> Self {
        Self {
            index: true,
            worktree: Some(Scope::All),
            ..Self::default()
        }
    }
}

/// Event and registration counts accumulated until invalidations or failures are published.
#[derive(Clone, Debug, Default)]
pub struct Statistics {
    /// Number of native events received.
    pub received: usize,
    /// Number of native coverage losses observed.
    pub rescans: usize,
    /// Directory registrations added.
    pub added: usize,
    /// Directory registrations removed, including discarded failed coverage.
    pub removed: usize,
}

impl Statistics {
    /// Accumulate native event and registration counts from `other`.
    pub fn merge(&mut self, other: Self) {
        self.received = self.received.saturating_add(other.received);
        self.rescans = self.rescans.saturating_add(other.rescans);
        self.added = self.added.saturating_add(other.added);
        self.removed = self.removed.saturating_add(other.removed);
    }
}

/// Changes in an additional checkout, identified independently of worktree-relative paths.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorktreeChanges {
    /// The registration name from [`Layout::registration`], retained even after removal.
    pub registration: Option<std::ffi::OsString>,
    /// The private Git directory identifying the checkout registration.
    pub git_dir: PathBuf,
    /// The checkout directory these changes refer to, in absolute native spelling.
    pub worktree: PathBuf,
    /// An observed registration transition or private metadata/checkout invalidation.
    pub kind: WorktreeChange,
}

/// What changed in a discovered additional checkout.
///
/// Lifecycle events compare successfully resolved registrations, not Git commands. Initial discovery
/// and re-enabling coverage both report `Added`; an add and remove between observations may be missed.
/// An inaccessible checkout is retained and retried, not reported as removed. Establish a complete
/// baseline after `Added` or `Moved`; only `Changed` carries incremental invalidation hints.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WorktreeChange {
    /// This registration was discovered, including during the initial inventory.
    Added,
    /// The same private Git directory now resolves to a different checkout directory.
    Moved {
        /// The previously observed checkout directory in absolute native spelling.
        previous_worktree: PathBuf,
    },
    /// The registration disappeared. The checkout is no longer monitored.
    Removed,
    /// Private metadata and checkout invalidations; shared references are reported by the parent.
    /// A common reftable stack also contains main-private refs, so it can invalidate both.
    Changed(Changes),
}

/// A transition reported once in [`Outcome::primary`] for the checkout that started the monitor.
/// For the current state, see [`RepositoryMonitor::is_primary_missing()`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PrimaryChange {
    /// The Git directory disappeared. Keep servicing the monitor to discover its return.
    Missing,
    /// The Git directory is accessible again at the same path. Its contents may have changed.
    Restored,
    /// The checkout now resolves to a different Git directory, given by [`RepositoryMonitor::layout()`].
    /// This can follow [`Missing`](Self::Missing) or occur directly, without an observed absence.
    Relocated {
        /// The Git directory previously used by the primary checkout.
        previous_git_dir: PathBuf,
    },
}

/// Invalidations and failures from a service call. Failures never discard simultaneous changes.
#[derive(Default)]
pub struct Outcome {
    /// A change to the primary checkout's Git directory observed **during this service call**.
    /// `None` means no transition, not that the directory is available. Check
    /// [`RepositoryMonitor::is_primary_missing()`] before doing work that requires it.
    ///
    /// On [`PrimaryChange::Missing`], stop using the old baseline. On [`PrimaryChange::Restored`]
    /// or [`PrimaryChange::Relocated`], read [`RepositoryMonitor::layout()`] again and rebuild
    /// path-dependent state. Handle these transitions even if [`Self::errors`] is nonempty.
    #[cfg_attr(
        feature = "status-monitor",
        doc = "
Missing and relocated Git directories permanently close the old primary status handles.
After rediscovery, use [`RepositoryMonitor::worktree_status()`] with the reopened repository
and [`refresh()`](crate::status::WorktreeStatusHandle::refresh) the new handle for a fresh baseline."
    )]
    pub primary: Option<PrimaryChange>,
    /// Git data to refresh. Can be empty even when [`Self::additional_invalidations`] is not.
    pub changes: Changes,
    /// IDs of [application dependencies](Options::additional_paths) to refresh, sorted and deduplicated.
    ///
    /// Matching events share the metadata debounce and maximum latency with [`Self::changes`].
    /// Startup, a rescan, or recovery from metadata coverage loss invalidates every subscribed ID
    /// without waiting for debounce.
    /// Changing the dependencies invalidates both old and new IDs, including removed ones.
    pub additional_invalidations: Vec<InvalidationId>,
    /// Changes in other checkouts when [`Options::all_worktrees`] is enabled.
    ///
    /// Paths within each entry are relative to that entry's `worktree`, not the selected checkout.
    /// Shared configuration can invalidate several checkouts, but is subscribed to only once.
    pub other_worktrees: Vec<WorktreeChanges>,
    /// Discovery, exclude lookup, or native watcher failures, retained with their error chains.
    pub errors: Vec<Error>,
    /// The state of the watches at the end of this call, including those of any status handles serviced together.
    ///
    /// After a watch failure, [`CoverageStatus::Healthy`] confirms that monitoring has recovered.
    /// An empty [`errors`](Self::errors) list alone does not: a retry or verification may still be pending.
    pub coverage: CoverageStatus,
    /// Native-event and registration counts.
    pub statistics: Statistics,
}

impl Outcome {
    /// Return whether any checkout changed or any Git data or application dependency was invalidated.
    /// Check [`Self::errors`] and [`Self::coverage`] separately, even when this returns `false`.
    pub fn has_invalidations(&self) -> bool {
        self.primary.is_some()
            || !self.changes.is_empty()
            || !self.additional_invalidations.is_empty()
            || !self.other_worktrees.is_empty()
    }
}

#[derive(Default)]
struct Pending {
    changes: Changes,
    additional: BTreeSet<InvalidationId>,
    first: Option<Instant>,
    deadline: Option<Instant>,
}

impl Pending {
    fn invalidate_all(&mut self, now: Instant, options: &Options) {
        let mut changes = Changes::metadata_all();
        for path in &options.additional_paths {
            self.additional.insert(path.id);
            changes.merge_with_options(path.changes.clone(), options);
        }
        self.add(changes, now, options, true);
    }

    fn add(&mut self, changes: Changes, now: Instant, options: &Options, immediate: bool) {
        self.changes.merge_with_options(changes, options);
        let first = *self.first.get_or_insert(now);
        let deadline = if immediate {
            now
        } else {
            (now + options.metadata_debounce).min(first + options.max_latency)
        };
        self.deadline = Some(
            self.deadline
                .filter(|old| *old <= now)
                .map_or(deadline, |old| old.min(deadline)),
        );
    }

    fn take_due(&mut self, now: Instant) -> Self {
        if self.deadline.is_some_and(|deadline| deadline <= now) {
            return std::mem::take(self);
        }
        Self::default()
    }
}

/// Pending invalidations for one checkout. Only ordinary edits start a publication window.
#[derive(Default)]
struct PendingWorktree {
    immediate: Changes,
    batch: Changes,
    batch_until: Option<Instant>,
}

impl PendingWorktree {
    fn add(&mut self, changes: Changes, options: &Options) {
        let pending =
            if options.worktree_batch_interval.is_zero() || changes.index || changes.ignores || changes.attributes {
                &mut self.immediate
            } else {
                &mut self.batch
            };
        pending.merge_with_options(changes, options);
    }

    fn invalidate_all(&mut self) {
        self.immediate.merge(Changes::worktree_all());
    }

    fn batch_deadline(&self, now: Instant) -> Option<Instant> {
        (!self.batch.is_empty()).then(|| self.batch_until.unwrap_or(now))
    }

    fn deadline(&self, now: Instant) -> Option<Instant> {
        if self.immediate.is_empty() {
            self.batch_deadline(now)
        } else {
            Some(now)
        }
    }

    // A full invalidation covers queued edits but does not end the current window.
    fn discard_batch(&mut self) {
        self.batch = Changes::default();
    }

    fn merge_due(&mut self, changes: &mut Changes, now: Instant, options: &Options) {
        changes.merge_with_options(std::mem::take(&mut self.immediate), options);
        let due = self.batch_deadline(now).is_some_and(|deadline| deadline <= now);
        if due {
            self.batch_until = now.checked_add(options.worktree_batch_interval);
        }
        if changes.worktree == Some(Scope::All) {
            self.discard_batch();
        } else if due {
            let batch = std::mem::take(&mut self.batch);
            if changes.worktree.is_none() && !(changes.ignores || changes.attributes) {
                // The accumulated scope already respects the configured limits.
                changes.worktree = batch.worktree;
            } else {
                changes.merge_with_options(batch, options);
            }
        }
    }
}

#[derive(Default)]
struct Domain {
    watcher: Option<gix_notify::Watcher>,
    registered: BTreeMap<PathBuf, bool>,
    rebuild: bool,
    recovery: recovery::LossRecovery,
}

impl Domain {
    fn watches(paths: &BTreeMap<PathBuf, bool>) -> impl Iterator<Item = plumbing::Watch> {
        paths.iter().map(|(path, &recursive)| plumbing::Watch {
            path: path.clone(),
            recursive,
        })
    }

    fn is_registered(&self, path: &Path, ignore_case: bool) -> bool {
        self.registered.contains_key(path)
            || ignore_case && self.registered.keys().any(|directory| same_path(path, directory, true))
    }

    // A shallow watch covers the directory itself and its children, not grandchildren.
    // Recursive coverage alone doesn't establish that an untyped write is a directory event.
    fn entry_only_directory(&self, path: &Path, event: &Event, ignore_case: bool) -> bool {
        if event.scope != plumbing::EventScope::Entry || event.kind != EventKind::Modify {
            return false;
        }
        match event.path_kind {
            PathKind::File => false,
            PathKind::Any => self.is_registered(path, ignore_case),
            PathKind::Directory => {
                path.ancestors().any(|root| {
                    self.registered
                        .get(root)
                        .is_some_and(|recursive| *recursive || root == path)
                }) || ignore_case
                    && self.registered.iter().any(|(root, recursive)| {
                        strip_prefix(path, root, true)
                            .is_some_and(|relative| *recursive || relative.as_os_str().is_empty())
                    })
            }
        }
    }

    fn retire_directory(&mut self, path: &Path) {
        if !self.rebuild
            && self
                .watcher
                .as_mut()
                .is_some_and(|watcher| watcher.try_remove_subtree(path))
        {
            self.registered.retain(|watch, _| !watch.starts_with(path));
            return;
        }
        self.rebuild = true;
    }

    fn replace(
        &mut self,
        desired: BTreeMap<PathBuf, bool>,
        pool: Option<&plumbing::WatchPool>,
        statistics: &mut Statistics,
    ) -> Result<bool> {
        if self.rebuild {
            self.watcher = None;
        }
        let changed = self.watcher.is_none() || desired != self.registered;
        if !changed {
            return Ok(false);
        }
        let watcher = match self.watcher.as_mut() {
            Some(watcher) => watcher,
            None => self.watcher.insert(match pool {
                Some(pool) => pool.watcher(),
                None => gix_notify::Watcher::new(gix_notify::Options::default())?,
            }),
        };
        if let Err(err) = watcher.replace(Self::watches(&desired)) {
            // Discard queued backend shutdown so polling cannot invalidate coverage again during backoff.
            self.watcher = None;
            self.rebuild = true;
            return Err(err);
        }
        statistics.added += desired
            .iter()
            .filter(|(path, mode)| self.registered.get(*path) != Some(*mode))
            .count();
        statistics.removed += self
            .registered
            .iter()
            .filter(|(path, mode)| desired.get(*path) != Some(*mode))
            .count();
        self.registered = desired;
        self.rebuild = false;
        Ok(true)
    }
}

/// A detached repository monitor with one metadata stream and independent checkout streams.
///
/// Change subscribed worktrees and application dependencies with [`update_subscriptions()`](Self::update_subscriptions),
/// and native checkout coverage with [`update_checkout_filter()`](Self::update_checkout_filter).
/// Other options and the choice of repository are fixed at construction. Dropping the monitor before
/// creating a replacement with [`Repository::monitor()`] avoids a temporary peak in watch, thread and
/// memory usage, but discards pending notifications and leaves no fallback if construction fails.
/// The replacement establishes a fresh baseline on its first [`service()`](Self::service) call.
///
/// When [`Options::all_worktrees`] is enabled and a [`plumbing::WatchPool`] is configured, the monitor
/// installs the initial metadata and checkout watches together before reporting the first changes.
/// The next [`service()`](Self::service) call verifies the watches. All worktrees share one metadata
/// stream, but each checkout has its own ignore rules and recovers independently from lost file events.
/// With [`WorktreeCoverage::All`], recursive watches can overlap Git metadata or nested checkouts.
///
/// Directory subscriptions cover the selected checkouts and their private and shared Git directories, without
/// additional parent subscriptions to detect replacement of an entire root directory. Metadata monitoring
/// also watches external Git configuration by file name, including active includes and missing optional sources.
/// Reopen the repository after a configuration invalidation to read the current values. Ignore-aware worktree
/// coverage also observes external configuration and ignore dependencies. Both use their configured names
/// so periodic checks can detect retargeted parent symlinks. External attribute files can be supplied in
/// [`Options::additional_paths`].
///
/// When the filesystem reports lost events, [`service()`](Self::service) repairs the affected watches
/// and reports which cached data needs refreshing. The monitor reinstalls watches on replaced roots
/// even if their paths are unchanged. [`rescan()`](Self::rescan) requests a full refresh manually.
/// With metadata enabled, linked-worktree removal by Git is observed through the shared
/// administrative directories. Without it, only dependencies needed by ignore-aware coverage are
/// watched; [`WorktreeCoverage::All`] needs only the recursive worktree root.
pub struct RepositoryMonitor {
    #[cfg(feature = "status-monitor")]
    status: status::Subscriptions,
    #[cfg(feature = "async-notify")]
    wake: gix_parallel::OwnShared<tokio::sync::Notify>,
    layout: Layout,
    current_dir: PathBuf,
    options: Options,
    metadata: Domain,
    worktree: Domain,
    external_files: external_files::Watcher,
    directories: HashTable<PathBuf>,
    nested_repositories: HashSet<PathBuf>,
    index_fingerprint: Option<gix_hash::ObjectId>,
    directory_inventory: Option<inventory::Directories>,
    tracked_paths: excludes::PathCache,
    changed_directories: HashSet<PathBuf>,
    pending_metadata: Pending,
    pending_worktree: PendingWorktree,
    pending_statistics: Statistics,
    metadata_dirty: bool,
    inventory_dirty: bool,
    inventory_verify: bool,
    index_dirty: bool,
    maintenance: Option<Instant>,

    backlog: bool,
    started: bool,
    precompose_unicode: bool,
    ignore_case: bool,
    shared_metadata: bool,
    other_worktrees: BTreeMap<PathBuf, RepositoryMonitor>,
    retired_worktrees: Vec<WorktreeChanges>,
    worktree_transition: Option<WorktreeChange>,
    maintenance_failed: bool,
    /// The next failure is a directory that vanished between discovery and registration.
    directory_vanished: bool,
    primary_missing: bool,
    undiscovered_worktrees: BTreeMap<PathBuf, Instant>,
}

impl Repository {
    /// List configuration, ignore and attribute sources selected with this repository's permissions.
    ///
    /// Includes external paths and missing candidates before [`Layout::dependencies`] selects
    /// sources for the monitor's coverage. This does not start watches. To observe sources beyond
    /// that coverage, assign IDs with [`InvalidationPath::from_dependency()`] and pass them in
    /// [`Options::additional_paths`]. Recompute from a freshly opened repository after configuration
    /// or branch changes and use [`RepositoryMonitor::update_subscriptions()`].
    pub fn notification_dependencies(&self) -> Result<Vec<Dependency>> {
        self.collect_notification_dependencies(true)
    }

    /// Observe this repository using `options` for coverage and scheduling, without keeping its object
    /// database or configuration caches alive.
    ///
    /// Change subscriptions with [`RepositoryMonitor::update_subscriptions()`] and native checkout
    /// selection with [`RepositoryMonitor::update_checkout_filter()`]. To change other options, drop the existing monitor before constructing its replacement to avoid resource
    /// usage peaks. See [`RepositoryMonitor`] for the replacement lifecycle.
    /// For raw native events with caller-owned watch registration and recovery, use [`plumbing::Watcher`].
    pub fn monitor(&self, mut options: Options) -> Result<RepositoryMonitor> {
        if options.all_worktrees && !options.metadata {
            return Err(gix_error::validation("all-worktree monitoring requires metadata monitoring").raise());
        }
        if options.poll_interval.is_zero() {
            return Err(gix_error::validation("monitor poll interval must be positive").raise());
        }
        if options.retry_interval.is_zero() {
            return Err(message("monitor retry interval must be positive").raise());
        }
        let now = Instant::now();
        for (name, duration) in [
            ("poll interval", options.poll_interval),
            ("metadata debounce", options.metadata_debounce),
            ("maximum latency", options.max_latency),
            ("worktree batch interval", options.worktree_batch_interval),
            ("retry interval", options.retry_interval),
        ] {
            if now.checked_add(duration).is_none() {
                return Err(message!("monitor {name} exceeds the supported clock range")
                    .validation()
                    .raise());
            }
        }
        let filesystem = self
            .config
            .fs_capabilities(None)
            .or_raise(|| message("could not read filesystem options"))?;
        for path in options
            .worktree_filter
            .iter_mut()
            .chain(options.checkout_filter.iter_mut())
            .flatten()
        {
            *path = absolute_path(path, self.current_dir(), filesystem.precompose_unicode)?;
        }
        for path in &mut options.additional_paths {
            path.path = absolute_path(&path.path, self.current_dir(), filesystem.precompose_unicode)?;
        }
        let layout = Layout::for_options(self, &options)?;
        Ok(RepositoryMonitor {
            #[cfg(feature = "status-monitor")]
            status: status::Subscriptions::new(self),
            #[cfg(feature = "async-notify")]
            wake: gix_parallel::OwnShared::new(tokio::sync::Notify::new()),
            layout,
            current_dir: self.current_dir().to_owned(),
            options,
            metadata: Domain::default(),
            worktree: Domain::default(),
            external_files: external_files::Watcher::default(),
            directories: HashTable::new(),
            nested_repositories: HashSet::new(),
            index_fingerprint: None,
            directory_inventory: None,
            tracked_paths: Default::default(),
            changed_directories: HashSet::new(),
            pending_metadata: Pending::default(),
            pending_worktree: PendingWorktree::default(),
            pending_statistics: Statistics::default(),
            metadata_dirty: true,
            inventory_dirty: true,
            inventory_verify: false,
            index_dirty: true,
            maintenance: Some(Instant::now()),

            backlog: false,
            started: false,
            precompose_unicode: filesystem.precompose_unicode,
            ignore_case: filesystem.ignore_case,
            shared_metadata: false,
            other_worktrees: BTreeMap::new(),
            retired_worktrees: Vec::new(),
            worktree_transition: None,
            maintenance_failed: false,
            directory_vanished: false,
            primary_missing: false,
            undiscovered_worktrees: BTreeMap::new(),
        })
    }
}

impl Layout {
    #[cfg(test)]
    fn from_repository(repo: &Repository) -> Result<Self> {
        Self::for_options(repo, &Options::default())
    }

    pub(crate) fn for_options(repo: &Repository, options: &Options) -> Result<Self> {
        Self::with_external_files(repo, options).map(|(layout, _)| layout)
    }

    fn with_external_files(repo: &Repository, options: &Options) -> Result<(Self, external_files::Paths)> {
        let filesystem = repo
            .config
            .fs_capabilities(None)
            .or_raise(|| message("could not read filesystem options"))?;
        let absolute = |path: &Path| repository_path(path, filesystem.precompose_unicode);
        let git_dir = absolute(repo.git_dir())?;
        let coverage = options.worktree_coverage.filter(|_| {
            options.checkout_filter.as_ref().is_none_or(|paths| {
                paths
                    .iter()
                    .any(|path| same_path(path, &git_dir, filesystem.ignore_case))
            })
        });
        let ignore_aware = coverage == Some(WorktreeCoverage::ExcludeIgnoredFiles);
        let dependencies = options.metadata || ignore_aware;
        let index = if dependencies {
            absolute(&repo.index_path())?
        } else {
            // Unfiltered coverage must also work with an inaccessible or cyclic index path.
            repo.index_path()
        };
        let mut layout = Self {
            registration: crate::worktree::id(repo.git_dir(), repo.common_dir.is_some()).map(ToOwned::to_owned),
            common_dir: match repo.common_dir.as_deref() {
                Some(path) => absolute(path)?,
                None => git_dir.clone(),
            },
            git_dir,
            worktree: repo.workdir().map(absolute).transpose()?,
            index,
            dependencies: Vec::new(),
        };
        let mut files = external_files::Paths::new();
        if !dependencies {
            return Ok((layout, files));
        }
        for Dependency { path, kind } in repo.collect_notification_dependencies(options.metadata)? {
            let external = kind == DependencyKind::Configuration
                || ignore_aware && layout.worktree.is_some() && kind == DependencyKind::Ignore;
            let mut entry = None;
            if let (Some(parent), Some(name)) = (path.parent(), path.file_name()) {
                let parent = if parent.as_os_str().is_empty() {
                    repo.current_dir()
                } else {
                    parent
                };
                let resolved = absolute_path(parent, repo.current_dir(), filesystem.precompose_unicode)?.join(name);
                if layout.contains(&resolved) {
                    // Directory watches need both the link itself and its target.
                    layout.dependencies.push(Dependency { path: resolved, kind });
                } else if external {
                    // A file watch follows the target itself, even if it is missing.
                    entry = Some(resolved);
                }
            }
            let resolved = match entry {
                Some(entry) => entry,
                None => absolute_path(&path, repo.current_dir(), filesystem.precompose_unicode)?,
            };
            if !layout.contains(&resolved) {
                if !external {
                    continue;
                }
                // Use the physical path for containment, but keep symlinks in the watched name's ancestors.
                let name = repo.current_dir().join(path);
                // A Windows drive-relative name can remain relative after joining.
                let name = if name.is_absolute() { name } else { resolved.clone() };
                let changes = files.entry(name).or_default();
                changes.configuration |= kind == DependencyKind::Configuration;
                changes.ignores |= kind == DependencyKind::Ignore;
            }
            layout.dependencies.push(Dependency { path: resolved, kind });
        }
        layout.dependencies.sort();
        layout.dependencies.dedup();
        Ok((layout, files))
    }

    fn contains(&self, path: &Path) -> bool {
        path.starts_with(&self.git_dir)
            || path.starts_with(&self.common_dir)
            || self.worktree.as_ref().is_some_and(|root| path.starts_with(root))
    }
}

/// Resolve `path` into an absolute path suitable for comparison with native notification paths.
///
/// This performs filesystem I/O, resolves symbolic links, and normalizes `.` and `..` components,
/// but preserves missing components so dependencies can be monitored before they exist.
/// `current_dir` must be absolute with symlinks resolved: the base for relative paths is not
/// traversed by `gix_path::realpath()`. Windows drive-relative paths on another drive use that
/// drive's current directory supplied by the operating system instead.
///
/// Canonicalize the nearest existing ancestor to obtain native spelling, then
/// append the unresolved suffix. If `precompose` is `true`, convert a valid-Unicode result to its
/// precomposed form; otherwise retain the spelling produced by resolution.
///
/// # Examples
///
/// These transformations assume the stated filesystem layout:
///
/// - With an absolute, physical `current_dir` of `/repo`, `missing/config` becomes
///   `/repo/missing/config`, even if `missing` does not exist.
/// - On macOS, if `/var` is a symlink to `/private/var`, `/var/tmp/repo` becomes
///   `/private/var/tmp/repo`, matching the physical spelling used by native events.
/// - On Windows, if `C:\repo` is an existing directory with that native spelling,
///   `C:\repo\missing\config` becomes `\\?\C:\repo\missing\config`, even if the suffix is missing.
/// - A valid-Unicode resolved path ending in `"a\u{308}"` (a decomposed `ä`) ends in `"ä"`
///   when `precompose` is `true`; with `false`, its decomposed spelling remains unchanged.
///
/// Errors include an empty input, a relative `current_dir`, or excessive symlink traversal.
/// Windows native-path resolution also propagates errors other than missing-path
/// errors and fails if no ancestor can be canonicalized. Success does not guarantee existence or
/// provide race-free filesystem containment.
fn absolute_path(path: &Path, current_dir: &Path, precompose: bool) -> Result<PathBuf> {
    resolve_path(path, Some(current_dir), precompose)
}

pub(crate) fn repository_path(path: &Path, precompose: bool) -> Result<PathBuf> {
    resolve_path(path, None, precompose)
}

fn resolve_path(path: &Path, current_dir: Option<&Path>, precompose: bool) -> Result<PathBuf> {
    // Keep the filesystem spelling until canonicalization. `Repository::realpath()` may precompose too early.
    // realpath also preserves missing suffixes for dependencies that can appear later.
    let path = gix_path::realpath::Options::default()
        .resolve_relative(path, current_dir)
        .or_raise(|| message("could not resolve repository monitor path"))?;
    let mut ancestor = path.as_path();
    let physical = loop {
        match gix_path::canonicalize(ancestor) {
            Ok(physical) => {
                let suffix = path
                    .strip_prefix(ancestor)
                    .expect("ancestor belongs to the resolved path");
                break if suffix.as_os_str().is_empty() {
                    physical.into()
                } else {
                    physical.join(suffix)
                };
            }
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) && let Some(parent) = ancestor.parent() =>
            {
                ancestor = parent;
            }
            Err(error) => return Err(error.and_raise(message("could not canonicalize repository monitor path"))),
        }
    };
    let path = std::borrow::Cow::Owned(physical);
    Ok(if precompose {
        gix_utils::str::precompose_path(path).into_owned()
    } else {
        path.into_owned()
    })
}

fn strip_prefix<'a>(path: &'a Path, prefix: &Path, ignore_case: bool) -> Option<&'a Path> {
    if !ignore_case {
        return path.strip_prefix(prefix).ok();
    }
    let mut components = path.components();
    for expected in prefix.components() {
        if !components
            .next()?
            .as_os_str()
            .as_encoded_bytes()
            .eq_ignore_ascii_case(expected.as_os_str().as_encoded_bytes())
        {
            return None;
        }
    }
    Some(components.as_path())
}

pub(crate) fn same_path(a: &Path, b: &Path, ignore_case: bool) -> bool {
    strip_prefix(a, b, ignore_case).is_some_and(|relative| relative.as_os_str().is_empty())
}

/// Inspect the primary checkout, cached exclude rules and monitoring options.
impl RepositoryMonitor {
    /// The selected repository's last resolved layout, not a guarantee of active native coverage.
    ///
    /// Additional layouts are discovered during service and available through [`other_worktrees()`](Self::other_worktrees).
    pub fn layout(&self) -> &Layout {
        &self.layout
    }

    /// Whether the monitor last observed the primary Git directory to be missing.
    ///
    /// This stays `true` after [`PrimaryChange::Missing`] until [`PrimaryChange::Restored`] or
    /// [`PrimaryChange::Relocated`], even on calls where [`Outcome::primary`] is `None`.
    /// Keep calling [`Self::service()`] so the monitor can rediscover the repository.
    /// This does not access the filesystem. `false` does not guarantee that opening the repository
    /// will succeed: other errors, such as permission failures, do not establish that it is missing.
    pub fn is_primary_missing(&self) -> bool {
        self.primary_missing
    }

    /// Check the cached Git exclude rules for a worktree-relative Git `path`.
    ///
    /// For `git_dir`, pass the [`Layout::git_dir`] from [`Self::layout()`] or [`Self::other_worktrees()`].
    /// The result describes the rule match even if `path` is tracked. For directory-only patterns,
    /// `is_directory` must indicate whether `path` is a directory. The stack may read per-directory
    /// rules on demand.
    ///
    /// Returns `None` when the checkout has no current exclude cache. This cache is available
    /// after servicing a checkout with [`WorktreeCoverage::ExcludeIgnoredFiles`] and does not
    /// require an active status handle.
    pub fn is_excluded(&mut self, git_dir: &Path, path: &BStr, is_directory: bool) -> Result<Option<bool>> {
        if self.metadata.recovery.deadline().is_some() {
            return Ok(None);
        }
        let checkout = if same_path(git_dir, &self.layout.git_dir, self.ignore_case) {
            self
        } else if let Some(checkout) = self.other_worktrees.get_mut(git_dir) {
            checkout
        } else {
            return Ok(None);
        };
        if checkout.worktree.recovery.deadline().is_some()
            || checkout.inventory_dirty
            || checkout.index_dirty
            || checkout.maintenance_failed
        {
            return Ok(None);
        }
        checkout
            .directory_inventory
            .as_mut()
            .and_then(|directories| directories.files.as_mut())
            .map(|files| files.is_excluded(path, is_directory))
            .transpose()
    }

    /// Borrow the monitor's current options, including resolved paths and any subscription updates.
    ///
    /// To change one subscription with [`update_subscriptions()`](Self::update_subscriptions),
    /// clone only the field you want to keep and pass it back unchanged. Change checkout coverage
    /// separately with [`update_checkout_filter()`](Self::update_checkout_filter), or clone the
    /// options to create a replacement with a different scheduling or coverage policy.
    pub fn options(&self) -> &Options {
        &self.options
    }

    fn worktree_enabled(&self) -> bool {
        self.options.worktree_coverage.is_some()
            && self.layout.worktree.is_some()
            && self.options.checkout_filter.as_ref().is_none_or(|paths| {
                paths
                    .iter()
                    .any(|path| same_path(path, &self.layout.git_dir, self.ignore_case))
            })
    }

    fn ignore_aware(&self) -> bool {
        self.options.worktree_coverage == Some(WorktreeCoverage::ExcludeIgnoredFiles)
    }

    fn active(&self) -> bool {
        self.options.metadata || self.worktree_enabled() || !self.options.additional_paths.is_empty()
    }

    fn metadata_enabled(&self) -> bool {
        self.options.metadata
            || self.worktree_enabled() && self.ignore_aware()
            || !self.options.additional_paths.is_empty()
    }
}

// Drain native event batches and route them to the affected checkouts.
impl RepositoryMonitor {
    fn poll(&mut self, now: Instant, out: &mut Outcome) {
        if !self.active() {
            return;
        }
        self.backlog = false;
        let mut external = self.external_files.poll(now, &self.options, out, &mut self.backlog);
        let worktree_enabled = self.worktree_enabled();
        external.ignores &= worktree_enabled;
        if !external.is_empty() {
            self.metadata_dirty |= external.configuration;
            self.index_dirty |= external.configuration;
            self.inventory_dirty = true;
            self.maintenance = Some(now);
            if worktree_enabled {
                external.worktree = Some(Scope::All);
                external.index = external.configuration;
            }
            self.pending_metadata.add(external, now, &self.options, false);
        }
        for worktree in [false, true] {
            let domain = if worktree {
                &mut self.worktree
            } else {
                &mut self.metadata
            };
            let Some(watcher) = domain.watcher.as_mut() else {
                continue;
            };
            let batch = watcher.drain(gix_notify::Budget {
                max_events: 256,
                max_bytes: 1024 * 1024,
            });
            self.process_batch(worktree, batch, now, out);
        }
    }

    fn process_batch(&mut self, worktree: bool, batch: plumbing::Batch, now: Instant, out: &mut Outcome) {
        use plumbing::Loss;
        self.backlog |= batch.more;
        out.statistics.received += batch.events.len();
        if batch.loss.is_some() {
            out.statistics.rescans += 1;
        }
        let domain = if worktree {
            &mut self.worktree
        } else {
            &mut self.metadata
        };
        if let Some(error) = batch.error {
            domain.watcher = None;
            domain.rebuild = true;
            out.statistics.removed += domain.registered.len();
            domain.registered.clear();
            out.errors.push(error.and_raise(message!(
                "filesystem monitoring failed for {}",
                self.layout.git_dir.display()
            )));
            self.coverage_lost(worktree, now);
            self.maintenance = Some(now + self.options.retry_interval);
            return;
        }
        if matches!(batch.loss, Some(Loss::BackendError | Loss::BackendStopped)) {
            domain.rebuild = true;
            self.coverage_lost(worktree, now);
            return;
        }
        // Another subscriber replaced shared coverage. Cover the gap immediately, without
        // counting planned registration changes as repeated backend loss.
        if batch.loss == Some(Loss::PoolChanged) {
            self.coverage_lost(worktree, now);
            return;
        }
        // WatchSetChanged already published an invalidation during registration. A lost
        // batch, including any root events delivered with it, is covered by the full scan.
        if matches!(batch.loss, Some(Loss::Rescan | Loss::Overflow))
            || domain.recovery.deadline().is_some()
            || batch.events.iter().any(|event| event.paths.is_empty())
        {
            // A shared metadata loss can already have queued this checkout's full scan
            // earlier in the same pass. Join it instead of scheduling a second recovery.
            let immediate = domain.rebuild || worktree && self.pending_worktree.immediate == Changes::worktree_all();
            if domain.recovery.request(now, self.options.retry_interval, immediate) {
                self.coverage_lost(worktree, now);
            } else if worktree {
                self.pending_worktree.discard_batch();
            }
            return;
        }
        let worktree_watches = self.worktree.registered.len();
        for event in batch.events {
            out.errors.extend(self.observe(&event, worktree, now));
            if !worktree && self.all_worktrees_enabled() {
                self.observe_index(&event, now);
                for other in self.other_worktrees.values_mut() {
                    out.errors.extend(other.observe(&event, false, now));
                    other.observe_index(&event, now);
                }
            }
        }
        out.statistics.removed += worktree_watches - self.worktree.registered.len();
    }
}

/// Request a rescan, process notifications and determine how long the event loop can wait.
impl RepositoryMonitor {
    /// Force a full refresh at the next [`service()`](Self::service) call.
    ///
    /// Rebuild native watches, rediscover subscriptions, and invalidate every enabled domain,
    /// including all monitored worktrees, even without reported events. Use this for an explicit
    /// user refresh or when other information indicates stale state. Do not call it in response to
    /// [`CoverageStatus::Recovering`]: normal service handles recovery, and this bypasses its cooldown.
    pub fn rescan(&mut self) {
        for other in self.other_worktrees.values_mut() {
            other.rescan();
        }
        self.metadata.rebuild = true;
        self.worktree.rebuild = true;
        let now = Instant::now();
        #[cfg(feature = "status-monitor")]
        self.rescan_retained(now);
        self.external_files.rescan(now, &mut self.pending_statistics);
        self.coverage_lost(false, now);
        self.maintenance = Some(now);
    }

    /// Process bounded native batches, maintain watches when due, and publish invalidations.
    ///
    /// `now` is supplied explicitly mainly so tests can exercise scheduling without sleeping. In
    /// normal use, pass a fresh [`Instant::now()`] on each call. It provides the monotonic time for
    /// this service pass. It determines which maintenance, retry and publication deadlines are due
    /// and anchors new deadlines for events observed during the pass. It is not a native event
    /// timestamp or a limit on the call's running time.
    ///
    /// `opener` must return a freshly opened repository using the caller's intended open options.
    /// It is called at most once per service call. To follow the same checkout when its `.git`
    /// file is retargeted, reopen the checkout root (for example, `|| gix::open(&checkout)`), not
    /// the Git directory resolved at startup. For a bare repository, reopen its Git directory.
    /// All-worktree mode accepts a different Git directory for the same primary checkout, but
    /// switching to a different primary checkout requires a new monitor. See [`Outcome::primary`].
    /// Other repository handles are derived only during maintenance and are never retained.
    /// Worktree-only [`WorktreeCoverage::All`] does not call it. With metadata disabled, only
    /// worktree scopes and application IDs are published. Both domains disabled is a no-op
    /// unless additional paths are configured.
    pub fn service(&mut self, now: Instant, mut opener: impl FnMut() -> Result<Repository>) -> Outcome {
        let mut out = Outcome::default();
        if !self.metadata_enabled() {
            out.statistics.removed += self.metadata.registered.len();
            self.metadata = Domain::default();
            self.metadata_dirty = false;
        }
        if !self.active() {
            self.maintenance = None;
            self.maintenance_failed = false;
        }
        self.retire_unselected_worktrees(&mut out.statistics);
        self.poll(now, &mut out);
        for other in self.other_worktrees.values_mut() {
            other.poll(now, &mut out);
            if other.maintenance.is_some_and(|deadline| deadline <= now) {
                if self.maintenance_failed && other.directory_inventory.is_none() {
                    // This checkout's failed attempt can be what cost the child its coverage. Maintaining
                    // the child would repeat it, so both wait for the retry.
                    other.maintenance = self.maintenance;
                } else {
                    self.maintenance = Some(now);
                }
            }
        }
        if self.maintenance.is_some_and(|deadline| deadline <= now) {
            self.maintenance = None;
            let result = if !(self.options.metadata || self.worktree_enabled() && self.ignore_aware()) {
                self.maintain_all(now, &mut out.statistics)
                    .map(|_| self.maintenance_recovered(now))
            } else {
                match opener() {
                    Ok(repo) => self.maintain_primary(&repo, now, &mut out),
                    Err(error) => {
                        if !self.primary_missing
                            && error.is_not_found()
                            && match std::fs::metadata(&self.layout.git_dir) {
                                Ok(metadata) => !metadata.is_dir(),
                                Err(error) => matches!(
                                    error.kind(),
                                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                                ),
                            }
                        {
                            self.primary_missing = true;
                            out.primary = Some(PrimaryChange::Missing);
                        }
                        Err(error.and_raise(message("could not reopen repository for filesystem monitoring")))
                    }
                }
            };
            if !self.started && self.all_worktrees_enabled() {
                self.install_initial_watches(&mut out);
            }
            self.started = true;
            if let Err(err) = result {
                out.errors.push(err);
                // Coordinator failure can leave child verification overdue; retain bounded retries.
                let retry = self.maintenance_failed(now);
                for other in self.other_worktrees.values_mut() {
                    if other.maintenance.is_some_and(|deadline| deadline <= now) {
                        other.maintenance = Some(retry);
                    }
                }
                for deadline in self.undiscovered_worktrees.values_mut() {
                    if *deadline <= now {
                        *deadline = retry;
                    }
                }
            }
        }
        (out.changes, out.additional_invalidations) = self.take_invalidations(now);
        out.other_worktrees.append(&mut self.retired_worktrees);
        for other in self.other_worktrees.values_mut() {
            other.started = true;
            let changes = other.take_changes(now);
            let kind = other
                .worktree_transition
                .take()
                .or_else(|| (!changes.is_empty()).then_some(WorktreeChange::Changed(changes)));
            if let Some(change) = kind.and_then(|kind| other.layout.worktree_change(kind)) {
                out.other_worktrees.push(change);
            }
        }
        if let Some(deadline) = self.undiscovered_worktrees.values().copied().min() {
            self.maintenance = Some(self.maintenance.map_or(deadline, |current| current.min(deadline)));
        }
        out.coverage = self.root_coverage_status();
        #[cfg(feature = "status-monitor")]
        {
            self.publish_status(&out);
            self.service_retained(now, &mut out);
            out.coverage = self.retained_coverage(out.coverage);
        }
        self.pending_statistics.merge(std::mem::take(&mut out.statistics));
        if out.has_invalidations() || !out.errors.is_empty() {
            out.statistics = std::mem::take(&mut self.pending_statistics);
        }
        #[cfg(feature = "async-notify")]
        self.install_async_wakers();
        out
    }

    /// Return the earliest notification deadline, or `now` when native events are already queued.
    /// Unlike [`Self::next_timeout()`], this does not include the blocking caller's polling ceiling.
    #[cfg(any(feature = "async-notify", feature = "status-monitor"))]
    pub(crate) fn notification_deadline(&self, now: Instant) -> Option<Instant> {
        if self.backlog
            || [
                &self.metadata.watcher,
                &self.worktree.watcher,
                &self.external_files.native,
            ]
            .into_iter()
            .flatten()
            .any(gix_notify::Watcher::is_ready)
        {
            return Some(now);
        }
        let deadlines = [
            self.maintenance,
            self.pending_metadata.deadline,
            self.pending_worktree.deadline(now),
            self.loss_deadline(),
            self.external_files.retry,
        ]
        .into_iter()
        .flatten()
        .chain(
            self.other_worktrees
                .values()
                .filter_map(|other| other.notification_deadline(now)),
        );
        #[cfg(feature = "status-monitor")]
        let deadlines = deadlines.chain(self.retained_deadline(now));
        deadlines.min()
    }

    /// Return the maximum time to wait from `now` before the next service call, including [`Options::poll_interval`].
    ///
    /// Explicit `now` mainly supports testing. In normal use, pass a fresh [`Instant::now()`] when
    /// deciding how long to wait, typically after calling [`service()`](Self::service). `now` is
    /// subtracted from pending maintenance and publication deadlines; overdue deadlines
    /// or queued native backlog yield `Some(Duration::ZERO)`.
    /// Removing the last application path still schedules delivery of its ID. Once inactive with
    /// no outstanding delivery, return `None`. This does not service the monitor.
    pub fn next_timeout(&self, now: Instant) -> Option<Duration> {
        if !self.active() && self.pending_metadata.additional.is_empty() {
            return None;
        }
        if self.backlog {
            return Some(Duration::ZERO);
        }
        #[cfg(feature = "status-monitor")]
        let retained = self.retained_deadline(now);
        let polling =
            self.metadata.watcher.is_some() || self.worktree.watcher.is_some() || self.external_files.native.is_some();
        [
            #[cfg(feature = "status-monitor")]
            retained,
            self.maintenance,
            self.pending_metadata.deadline,
            self.pending_worktree.deadline(now),
            self.loss_deadline(),
            self.external_files.retry,
        ]
        .into_iter()
        .flatten()
        .map(|deadline| deadline.saturating_duration_since(now))
        .chain(polling.then_some(self.options.poll_interval))
        .chain(
            self.other_worktrees
                .values()
                .filter_map(|other| other.next_timeout(now)),
        )
        .min()
    }
}

// Invalidate cached state and schedule recovery after watch or maintenance failures.
impl RepositoryMonitor {
    /// Return the deadline of the next attempt.
    fn maintenance_failed(&mut self, now: Instant) -> Instant {
        if !self.maintenance_failed {
            self.pending_metadata.invalidate_all(now, &self.options);
            if self.worktree_enabled() {
                self.pending_worktree.invalidate_all();
            }
            self.maintenance_failed = true;
        }
        // The next discovery won't find a vanished directory, so this isn't a lasting failure.
        let delay = if std::mem::take(&mut self.directory_vanished) {
            self.options.poll_interval.min(self.options.retry_interval)
        } else {
            self.options.retry_interval
        };
        *self.maintenance.insert(now + delay)
    }

    fn maintenance_recovered(&mut self, now: Instant) {
        if std::mem::take(&mut self.maintenance_failed) {
            self.pending_metadata.invalidate_all(now, &self.options);
            if self.worktree_enabled() {
                self.pending_worktree.invalidate_all();
            }
        }
    }

    fn coverage_lost(&mut self, worktree: bool, now: Instant) {
        self.worktree.recovery.covered(now, self.options.retry_interval);
        self.directory_inventory = None;
        if worktree {
            self.pending_worktree.invalidate_all();
            self.inventory_dirty = true;
            self.index_dirty = true;
        } else {
            self.metadata.recovery.covered(now, self.options.retry_interval);
            for other in self.other_worktrees.values_mut() {
                other.coverage_lost(false, now);
            }
            self.pending_metadata.invalidate_all(now, &self.options);
            self.metadata_dirty = true;
            self.inventory_dirty = true;
            self.index_dirty = true;
            if self.worktree_enabled() {
                self.pending_worktree.invalidate_all();
            }
        }
        // A failed registration rebuilds the shared pool, which interrupts every subscriber. Keep
        // the retry deadline of those that failed, or their attempts would trigger each other.
        if !self.maintenance_failed {
            self.maintenance = Some(now);
        }
    }
}

// Reconcile the project layout and install the initial shared watches.
impl RepositoryMonitor {
    fn maintain_primary(&mut self, repo: &Repository, now: Instant, out: &mut Outcome) -> Result {
        let (layout, files) = Layout::with_external_files(repo, &self.options)?;
        let relocated = !same_path(&layout.git_dir, &self.layout.git_dir, self.ignore_case);
        if relocated && self.all_worktrees_enabled() {
            if !self
                .layout
                .worktree
                .as_ref()
                .zip(layout.worktree.as_ref())
                .is_some_and(|(old, new)| same_path(old, new, self.ignore_case))
            {
                return Err(gix_error::validation("all-worktree monitoring requires the same primary checkout; drop this monitor and create a new instance to switch").raise());
            }
            // Child registrations are keyed by their Git directories, which may move with the primary.
            for (_, other) in std::mem::take(&mut self.other_worktrees) {
                out.statistics.removed += other.worktree.registered.len();
                out.statistics.removed += other.external_files.registered_len();
                self.retired_worktrees
                    .extend(other.layout.worktree_change(WorktreeChange::Removed));
            }
            self.undiscovered_worktrees.clear();
        }
        if relocated {
            out.primary = Some(PrimaryChange::Relocated {
                previous_git_dir: self.layout.git_dir.clone(),
            });
        } else if self.primary_missing {
            out.primary = Some(PrimaryChange::Restored);
        }
        self.primary_missing = false;
        self.update_layout(layout, now);
        if self.all_worktrees_enabled() {
            self.maintain_other_worktrees(repo, now, &mut out.statistics, &mut out.errors)?;
        }
        self.maintain_coverage(repo, files, now, &mut out.statistics, &mut out.errors)
    }

    fn install_initial_watches(&mut self, out: &mut Outcome) {
        let Some(pool) = &self.options.watch_pool else {
            return;
        };
        // Even if one checkout failed discovery, install coverage for the remaining checkouts.
        let domains = [&mut self.metadata, &mut self.worktree]
            .into_iter()
            .chain(self.other_worktrees.values_mut().map(|other| &mut other.worktree))
            .filter(|domain| !domain.registered.is_empty())
            .collect::<Vec<_>>();
        match pool.watchers(domains.iter().map(|domain| Domain::watches(&domain.registered))) {
            Ok(watchers) => {
                for (domain, watcher) in domains.into_iter().zip(watchers) {
                    out.statistics.added += domain.registered.len();
                    domain.watcher = Some(watcher);
                    domain.rebuild = false;
                }
            }
            Err(_) => {
                // A path may have vanished during discovery. Isolate failures by registering separately.
                for domain in domains {
                    let watches = std::mem::take(&mut domain.registered);
                    if let Err(err) = domain.replace(watches, Some(pool), &mut out.statistics) {
                        out.errors.push(err);
                    }
                }
            }
        }
    }
}

// Maintain the watch inventory for one checkout.
impl RepositoryMonitor {
    fn maintain(
        &mut self,
        repo: &Repository,
        now: Instant,
        statistics: &mut Statistics,
        errors: &mut Vec<Error>,
    ) -> Result {
        let (layout, files) = Layout::with_external_files(repo, &self.options)?;
        self.update_layout(layout, now);
        self.maintain_coverage(repo, files, now, statistics, errors)
    }

    fn update_layout(&mut self, layout: Layout, now: Instant) {
        if self.layout != layout {
            self.metadata_dirty = true;
            self.inventory_dirty = true;
            self.index_dirty = true;
            if self.layout.git_dir != layout.git_dir
                || self.layout.common_dir != layout.common_dir
                || self.layout.worktree != layout.worktree
                || self.layout.index != layout.index
            {
                self.metadata.rebuild = true;
                self.worktree.rebuild = true;
                self.pending_worktree = PendingWorktree::default();
                self.directory_inventory = None;
            }
            self.layout = layout;
            self.pending_metadata.invalidate_all(now, &self.options);
            if self.worktree_enabled() {
                self.pending_worktree.invalidate_all();
            }
        }
    }

    fn maintain_coverage(
        &mut self,
        repo: &Repository,
        files: external_files::Paths,
        now: Instant,
        statistics: &mut Statistics,
        errors: &mut Vec<Error>,
    ) -> Result {
        let filesystem = repo
            .config
            .fs_capabilities(None)
            .or_raise(|| message("could not read filesystem options"))?;
        self.precompose_unicode = filesystem.precompose_unicode;
        self.ignore_case = filesystem.ignore_case;
        let mut verify = self
            .external_files
            .configure(files, now, &self.options, statistics, errors);
        let mut verify_additions = false;
        if (self.options.metadata || self.worktree_enabled() && self.ignore_aware())
            && (self.metadata_dirty
                || !self.shared_metadata && self.metadata.watcher.is_none()
                || self.metadata.rebuild)
        {
            let mut watches = if self.shared_metadata {
                inventory::private_metadata_watches(&self.layout)
            } else if self.options.metadata {
                inventory::metadata_watches(
                    &self.layout,
                    self.options
                        .worktree_filter
                        .as_deref()
                        .filter(|_| self.all_worktrees_enabled()),
                    self.ignore_case,
                )?
            } else {
                inventory::dependency_watches(&self.layout)
            };
            inventory::merge_watches(
                &mut watches,
                inventory::additional_watches(&self.options.additional_paths)?,
            );
            if self.metadata_is_shared() && self.worktree_enabled() {
                inventory::watch_parent(&self.layout, &mut watches, &self.layout.index);
            }
            if self.shared_metadata {
                // The parent installs this inventory once in its union metadata domain.
                self.metadata.registered = watches;
                self.metadata_dirty = false;
                self.metadata.rebuild = false;
            } else {
                for other in self.other_worktrees.values() {
                    inventory::merge_watches(&mut watches, other.metadata.registered.clone());
                }
                let changed = self.replace_watches(false, watches, now, statistics)?;
                self.metadata_dirty = false;
                if changed {
                    self.pending_metadata.invalidate_all(now, &self.options);
                    if self.worktree_enabled() {
                        self.pending_worktree.invalidate_all();
                    }
                    for other in self.other_worktrees.values_mut() {
                        // Newly added checkouts already have a baseline and a verification or retry pending.
                        if other.started || other.maintenance.is_none() {
                            other.coverage_lost(false, now);
                        }
                    }
                    verify = true;
                }
            }
        }
        if self.worktree_enabled() && !self.ignore_aware() {
            verify |= self.maintain_all(now, statistics)?;
        } else if self.worktree_enabled()
            && (self.inventory_dirty
                || self.inventory_verify
                || self.index_dirty
                || !self.changed_directories.is_empty()
                || self.worktree.watcher.is_none()
                || self.worktree.rebuild)
        {
            let index = repo
                .index_or_empty()
                .or_raise(|| message("could not load index for filesystem monitoring"))?;
            let inventory_index = inventory::Index::new(&index, self.ignore_case);
            let previous_files = self.directory_inventory.as_mut().and_then(|dirs| dirs.files.take());
            let fingerprint = self
                .directory_inventory
                .as_ref()
                .filter(|_| self.index_dirty)
                .map(|inventory| inventory.index_fingerprint(&inventory_index))
                .transpose()?;
            let changed_index = fingerprint.is_some() && fingerprint != self.index_fingerprint;
            if self.inventory_dirty
                || self.inventory_verify
                || changed_index
                || !self.changed_directories.is_empty()
                || self.worktree.watcher.is_none()
                || self.worktree.rebuild
            {
                let native_recursive = plumbing::Watcher::supports_native_recursive_watches();
                let mut directories = match self.directory_inventory.take() {
                    // Shallow registrations cannot cover children created before installation.
                    Some(_) if self.inventory_verify && !native_recursive => {
                        inventory::worktree_directories(repo, &inventory_index)?
                    }
                    Some(mut directories) if !native_recursive && !changed_index && self.can_refresh_shallow() => {
                        directories.repositories = std::mem::take(&mut self.nested_repositories);
                        directories.refresh_shallow(repo, &inventory_index, &self.changed_directories)?;
                        directories
                    }
                    Some(mut directories) => {
                        if self.inventory_dirty || changed_index {
                            self.changed_directories
                                .extend(directories.recheck(repo, &inventory_index)?);
                        }
                        if self.changed_directories.is_empty() && !self.inventory_verify {
                            directories
                        } else {
                            inventory::worktree_directories_reusing(
                                repo,
                                &inventory_index,
                                Some(&directories),
                                &self.changed_directories,
                            )?
                        }
                    }
                    _ => inventory::worktree_directories(repo, &inventory_index)?,
                };
                let mut watches = directories.watches_for_backend(native_recursive);
                if !self.metadata_is_shared() {
                    inventory::watch_parent(&self.layout, &mut watches, &self.layout.index);
                }
                if !self.inventory_dirty && !changed_index && self.try_add_worktree_watches(&watches) {
                    statistics.added += watches.len() - self.worktree.registered.len();
                    self.worktree.registered = watches;
                    // Only new shallow watches have a discovery-to-installation gap.
                    // Revisit the affected branches on the next pass, keeping other
                    // directory inventories and their live watches intact.
                    verify_additions = !native_recursive && !self.changed_directories.is_empty();
                    verify |= !verify_additions;
                } else if self.replace_watches(true, watches, now, statistics)? {
                    self.pending_worktree.invalidate_all();
                    verify = true;
                }
                self.directories = inventory::directory_lookup(directories.paths.keys().cloned());
                self.nested_repositories = std::mem::take(&mut directories.repositories);
                self.index_fingerprint = Some(directories.index_fingerprint(&inventory_index)?);
                self.directory_inventory = Some(directories);
            }
            if let (Some(root), Some(directories)) = (&self.layout.worktree, &mut self.directory_inventory) {
                let files = excludes::FileFilter::new(repo, root, &index, self.ignore_case, &self.tracked_paths)?;
                if changed_index
                    || !self.options.metadata
                        && previous_files.is_some_and(|previous| !files.same_tracked_paths(&previous))
                {
                    self.pending_worktree.invalidate_all();
                }
                directories.files = Some(Box::new(files));
            }
            self.index_dirty = false;
            self.inventory_dirty = false;
            self.inventory_verify = false;
            if verify_additions && !verify {
                self.maintenance = Some(now);
            } else {
                self.changed_directories.clear();
            }
        }
        self.maintenance_recovered(now);
        if verify {
            // Installation can race discovery. Verify on the next call, never loop under churn.
            self.metadata_dirty = true;
            self.inventory_verify = true;
            self.maintenance = Some(now);
        }
        Ok(())
    }

    fn can_refresh_shallow(&self) -> bool {
        // A scoped merge needs unambiguous directory names and a registered parent
        // for each outermost change. Rule and index changes need a broader recheck.
        !self.inventory_dirty
            && !self.ignore_case
            && !self.precompose_unicode
            && !self.changed_directories.is_empty()
            && self.changed_directories.iter().all(|path| {
                path.parent().is_some_and(|parent| {
                    self.worktree.registered.contains_key(parent) && !self.nested_repositories.contains(parent)
                }) || path
                    .ancestors()
                    .skip(1)
                    .any(|parent| self.changed_directories.contains(parent))
            })
    }

    fn try_add_worktree_watches(&mut self, watches: &BTreeMap<PathBuf, bool>) -> bool {
        let domain = &mut self.worktree;
        if domain.rebuild
            || watches.len() <= domain.registered.len()
            || self.pending_worktree.immediate.worktree == Some(Scope::All)
        {
            return false;
        }
        let (Some(root), Some(watcher)) = (&self.layout.worktree, &mut domain.watcher) else {
            return false;
        };
        let scopes = [
            &self.pending_worktree.immediate.worktree,
            &self.pending_worktree.batch.worktree,
        ];
        let batch_covers_all = self.pending_worktree.batch.worktree == Some(Scope::All);
        // A pending invalidation must cover each new subtree's baseline. Its ancestors are
        // directories by construction, even when the backend supplied no type hint.
        let directories: HashSet<_> = scopes
            .into_iter()
            .flat_map(|scope| match scope {
                Some(Scope::Paths(paths)) => paths.as_slice(),
                _ => &[],
            })
            .filter(|change| change.path_kind != PathKind::File)
            .filter_map(|change| gix_path::from_byte_slice(&change.path).ok())
            .collect();
        if !batch_covers_all && directories.is_empty() {
            return false;
        }
        let mut additions = Vec::new();
        for (path, &recursive) in watches {
            if let Some(previous) = domain.registered.get(path) {
                if *previous != recursive {
                    return false;
                }
                continue;
            }
            if !path
                .strip_prefix(root)
                .is_ok_and(|relative| batch_covers_all || relative.ancestors().any(|dir| directories.contains(dir)))
            {
                return false;
            }
            additions.push(plumbing::Watch {
                path: path.clone(),
                recursive,
            });
        }
        // A simultaneous removal or mode change still needs ordinary replacement.
        domain.registered.len() + additions.len() == watches.len() && watcher.try_add_subtrees(&additions)
    }

    fn replace_watches(
        &mut self,
        worktree: bool,
        watches: BTreeMap<PathBuf, bool>,
        now: Instant,
        statistics: &mut Statistics,
    ) -> Result<bool> {
        let batch = !self.started && self.metadata_is_shared() && self.options.watch_pool.is_some();
        let domain = if worktree {
            &mut self.worktree
        } else {
            &mut self.metadata
        };
        if batch {
            // The primary installs the union after all checkout inventories are available.
            domain.registered = watches;
            return Ok(true);
        }
        domain
            .replace(watches, self.options.watch_pool.as_ref(), statistics)
            .inspect_err(|err| {
                // Registration failure loses native coverage even during an existing maintenance failure.
                self.coverage_lost(worktree, now);
                self.directory_vanished = err.is_not_found();
            })
    }

    fn maintain_all(&mut self, now: Instant, statistics: &mut Statistics) -> Result<bool> {
        if !self.options.metadata && !self.options.additional_paths.is_empty() {
            let watches = inventory::additional_watches(&self.options.additional_paths)?;
            let changed = self.replace_watches(false, watches, now, statistics)?;
            self.metadata_dirty = false;
            if changed {
                self.pending_metadata.invalidate_all(now, &self.options);
                self.maintenance = Some(now);
            }
        }
        if !self.worktree_enabled() {
            return Ok(false);
        }
        let Some(root) = self.layout.worktree.clone() else {
            return Ok(false);
        };
        let watch = inventory::recursive_root_watch(&root)?;
        let mut watches = BTreeMap::from([(watch.path.clone(), watch.recursive)]);
        if self.options.metadata && !self.metadata_is_shared() {
            inventory::watch_parent(&self.layout, &mut watches, &self.layout.index);
        }
        let changed = self.replace_watches(true, watches, now, statistics)?;
        self.directories = inventory::directory_lookup([root]);
        self.nested_repositories.clear();
        self.index_fingerprint = None;
        self.directory_inventory = None;
        self.changed_directories.clear();
        self.inventory_dirty = false;
        self.inventory_verify = false;
        self.index_dirty = false;
        if changed {
            self.pending_worktree.invalidate_all();
            // Verify registration without opening a repository or enumerating its inventory.
            self.maintenance = Some(now);
        }
        Ok(changed)
    }
}

// Translate a native event into pending invalidations for this checkout.
impl RepositoryMonitor {
    fn observe(&mut self, event: &Event, worktree: bool, now: Instant) -> Option<Error> {
        // An unknown operation can replace a watched directory or commit a lock file.
        let may_rename = matches!(event.kind, EventKind::Rename | EventKind::Any);
        let may_remove = may_rename || event.kind == EventKind::Remove;
        let mut filter_error = None;
        let mut changes = Changes::default();
        let mut matched_additional = false;
        for original in &event.paths {
            let path = if self.precompose_unicode {
                gix_utils::str::precompose_path(original.as_path().into())
            } else {
                original.as_path().into()
            };
            let native = matches!(path, std::borrow::Cow::Owned(_)).then_some(original);
            let path = path.as_ref();
            if worktree {
                // Shared metadata handles standalone index events. A paired event also needs
                // the index flag here so its worktree endpoint bypasses batching with it.
                if (!self.metadata_is_shared() || event.paths.len() > 1)
                    && (self.options.metadata || self.ignore_aware())
                    && self.is_index_path(path, may_rename)
                {
                    changes.index = true;
                    self.index_dirty = true;
                    self.maintenance = Some(now);
                    continue;
                }
                let Some(root) = self.layout.worktree.as_deref() else {
                    continue;
                };
                if strip_prefix(path, root, self.ignore_case).is_none()
                    || strip_prefix(path, &self.layout.git_dir, self.ignore_case).is_some()
                    || strip_prefix(root, &self.layout.common_dir, self.ignore_case).is_none()
                        && strip_prefix(path, &self.layout.common_dir, self.ignore_case).is_some()
                    || strip_prefix(path, &root.join(".git"), self.ignore_case).is_some()
                    || !self.ignore_aware()
                        && strip_prefix(path, root, self.ignore_case).is_some_and(|relative| {
                            let mut components = relative.components();
                            components.any(|component| {
                                same_path(Path::new(component.as_os_str()), Path::new(".git"), self.ignore_case)
                            }) && (!components.as_path().as_os_str().is_empty() || event.kind == EventKind::Modify)
                        })
                {
                    continue;
                }
                let known_directory = self
                    .directories
                    .find(inventory::path_hash(path), |directory| {
                        same_path(path, directory, self.ignore_case)
                    })
                    .is_some();
                // A later stat can see a replacement. Only trust the native directory hint or
                // an existing directory watch before discarding a redundant parent notification.
                if (known_directory || event.path_kind == PathKind::Directory)
                    && self.worktree.entry_only_directory(path, event, self.ignore_case)
                {
                    continue;
                }
                let registered_directory = known_directory && self.worktree.is_registered(path, self.ignore_case);
                let directory = if event.path_kind == PathKind::Directory || known_directory {
                    Some(true)
                } else {
                    std::fs::symlink_metadata(path).ok().map(|m| m.is_dir())
                };
                let is_directory = directory == Some(true);
                if is_directory && (self.ignore_aware() || registered_directory) {
                    if !self.ignore_aware() {
                        self.inventory_dirty = true;
                    } else if self.changed_directories.len() >= self.options.max_scopes {
                        self.inventory_dirty = true;
                        self.directory_inventory = None;
                        self.changed_directories.clear();
                    } else {
                        self.changed_directories.insert(path.to_owned());
                    }
                    if self.inventory_dirty || !self.changed_directories.is_empty() {
                        self.maintenance = Some(now);
                    }
                    if registered_directory && may_remove {
                        self.worktree.retire_directory(path);
                    }
                }
                let name = path.file_name().map(std::ffi::OsStr::as_encoded_bytes);
                let name = name.map(|name| {
                    if self.ignore_case {
                        std::borrow::Cow::Owned(name.to_ascii_lowercase())
                    } else {
                        std::borrow::Cow::Borrowed(name)
                    }
                });
                let name = name.as_deref();
                let scope = if !self.ignore_aware() {
                    if self.options.metadata {
                        match name {
                            Some(b".gitignore") => changes.ignores = true,
                            Some(b".gitattributes" | b".gitmodules") => changes.attributes = true,
                            _ => {}
                        }
                    }
                    if name == Some(b".git".as_slice()) {
                        path.parent().unwrap_or(root)
                    } else {
                        path
                    }
                } else if let Some(repository) = self
                    .nested_repositories
                    .iter()
                    .find(|repository| strip_prefix(path, repository, self.ignore_case).is_some())
                {
                    if name == Some(b".git".as_slice()) {
                        self.inventory_dirty = true;
                        self.changed_directories.insert(repository.clone());
                        self.maintenance = Some(now);
                    }
                    repository.as_path()
                } else {
                    match name {
                        Some(b".git") => {
                            self.inventory_dirty = true;
                            self.changed_directories
                                .insert(path.parent().unwrap_or(root).to_owned());
                            self.maintenance = Some(now);
                            path.parent().unwrap_or(root)
                        }
                        Some(b".gitignore") => {
                            changes.ignores = true;
                            self.inventory_dirty = true;
                            self.maintenance = Some(now);
                            path.parent().unwrap_or(root)
                        }
                        Some(b".gitattributes") => {
                            changes.attributes = true;
                            path.parent().unwrap_or(root)
                        }
                        Some(b".gitmodules") => {
                            changes.attributes = true;
                            changes.worktree = Some(Scope::All);
                            continue;
                        }
                        _ => path,
                    }
                };
                let (kind, path_kind) = if !same_path(scope, path, self.ignore_case) {
                    (EventKind::Any, PathKind::Directory)
                } else if event.path_kind == PathKind::Any
                    && directory == Some(false)
                    && matches!(event.kind, EventKind::Create | EventKind::Modify | EventKind::Rename)
                {
                    // Windows reports ordinary saves without a type. Reuse the directory check
                    // above before coalescing, so conflicting hints still become unknown.
                    (event.kind, PathKind::File)
                } else {
                    (event.kind, event.path_kind)
                };
                match strip_prefix(scope, root, self.ignore_case) {
                    Some(relative)
                        if !relative.as_os_str().is_empty()
                            && relative
                                .components()
                                .all(|c| matches!(c, std::path::Component::Normal(_))) =>
                    {
                        match gix_path::into_bstr(relative) {
                            Ok(bytes) => {
                                let path = gix_path::to_unix_separators_on_windows(bytes).into_owned();
                                if !is_directory
                                    && (path_kind == PathKind::File
                                        || path_kind == PathKind::Any && directory == Some(false))
                                    && !self.inventory_dirty
                                    && !self.index_dirty
                                    && !self.maintenance_failed
                                    && let Some(files) =
                                        self.directory_inventory.as_mut().and_then(|dirs| dirs.files.as_mut())
                                {
                                    match files.is_ignored(path.as_ref()) {
                                        Ok(true) => continue,
                                        Ok(false) => {}
                                        Err(err) => {
                                            self.inventory_dirty = true;
                                            filter_error = Some(err);
                                        }
                                    }
                                }
                                if let Some(native) = native {
                                    // Like Git's Darwin listener, keep the original spelling too. Composition
                                    // preserves component counts even if the root changed or we scoped to a parent.
                                    let native: PathBuf = native
                                        .components()
                                        .skip(root.components().count())
                                        .take(relative.components().count())
                                        .collect();
                                    let Ok(bytes) = gix_path::into_bstr(native) else {
                                        changes.worktree = Some(Scope::All);
                                        continue;
                                    };
                                    let path = gix_path::to_unix_separators_on_windows(bytes).into_owned();
                                    self.options.insert_worktree_path(
                                        &mut changes.worktree,
                                        PathChange { path, kind, path_kind },
                                    );
                                }
                                self.options
                                    .insert_worktree_path(&mut changes.worktree, PathChange { path, kind, path_kind });
                            }
                            Err(_) => changes.worktree = Some(Scope::All),
                        }
                    }
                    _ => changes.worktree = Some(Scope::All),
                }
            } else {
                let mut additional = Changes::default();
                // An unwatched ancestor's modification can be the only evidence of a moved directory.
                let only_itself = self.metadata.entry_only_directory(path, event, self.ignore_case);
                for dependency in &self.options.additional_paths {
                    if strip_prefix(path, &dependency.path, self.ignore_case).is_some()
                        || !only_itself && strip_prefix(&dependency.path, path, self.ignore_case).is_some()
                    {
                        matched_additional = true;
                        self.pending_metadata.additional.insert(dependency.id);
                        additional.merge_with_options(dependency.changes.clone(), &self.options);
                        if strip_prefix(&dependency.path, path, self.ignore_case).is_some()
                            && (event.path_kind != PathKind::File
                                || !same_path(path, &dependency.path, self.ignore_case))
                        {
                            self.metadata_dirty = true;
                            self.maintenance = Some(now);
                        }
                    }
                }
                if path
                    .file_name()
                    .is_some_and(|name| name.as_encoded_bytes().ends_with(b".lock"))
                    && !may_rename
                    && !self
                        .layout
                        .dependencies
                        .iter()
                        .any(|dependency| same_path(path, &dependency.path, self.ignore_case))
                    && additional.is_empty()
                {
                    continue;
                }
                if may_remove
                    && self
                        .metadata
                        .registered
                        .keys()
                        .any(|registered| strip_prefix(registered, path, self.ignore_case).is_some())
                {
                    self.metadata.rebuild = true;
                    self.metadata_dirty = true;
                    self.maintenance = Some(now);
                }
                // Git depends on directory contents, not their timestamps. Explicit application
                // subscriptions above can still name the directory itself.
                let (mut classified, refresh) = if only_itself {
                    (Changes::default(), false)
                } else if self.shared_metadata {
                    classify_metadata_scoped(path, &self.layout, self.ignore_case, MetadataScope::Other)
                } else if self.all_worktrees_enabled() {
                    classify_metadata_scoped(path, &self.layout, self.ignore_case, MetadataScope::Primary)
                } else if self.options.metadata {
                    classify_metadata(path, &self.layout, self.ignore_case)
                } else if self.worktree_enabled() && self.ignore_aware() {
                    classify_dependencies(path, &self.layout, self.ignore_case)
                } else {
                    (Changes::default(), false)
                };
                let refresh = refresh
                    || additional.configuration
                    || additional.ignores
                    || additional.attributes
                    || additional.layout;
                classified.merge_with_options(additional, &self.options);
                if refresh || self.all_worktrees_enabled() && classified.layout {
                    self.metadata_dirty = true;
                    if classified.configuration || classified.ignores || classified.attributes || classified.layout {
                        self.inventory_dirty = true;
                        self.index_dirty = true;
                    }
                    self.maintenance = Some(now);
                }
                changes.merge_with_options(classified, &self.options);
            }
        }
        if worktree {
            self.pending_worktree.add(changes, &self.options);
        } else if matched_additional || !changes.is_empty() {
            if self.worktree_enabled() && (changes.configuration || changes.ignores || changes.attributes) {
                changes.worktree = Some(Scope::All);
                changes.index = true;
            }
            self.pending_metadata.add(changes, now, &self.options, false);
        }
        if filter_error.is_some() {
            self.maintenance_failed(now);
        }
        filter_error
    }
}

#[cfg(feature = "status-monitor")]
impl RepositoryMonitor {
    /// Install watches for the submodule `repo` before collecting its superproject's status baseline.
    pub(crate) fn prepare(&mut self, repo: &Repository, now: Instant) -> Result {
        let mut statistics = Statistics::default();
        let mut errors = Vec::new();
        self.maintenance = None;
        if let Err(error) = self.maintain(repo, now, &mut statistics, &mut errors) {
            errors.push(error);
        }
        self.pending_statistics.merge(statistics);
        #[cfg(feature = "async-notify")]
        self.install_async_wakers();
        if errors.is_empty() {
            return Ok(());
        }
        self.maintenance_failed(now);
        Err(errors.remove(0))
    }
}
