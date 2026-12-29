//! Owned [status snapshots](crate::status::monitor::Snapshot) maintained by repository and submodule notifications.
//!
//! Subscribe with [`RepositoryMonitor::worktree_status()`](crate::notify::RepositoryMonitor::worktree_status).
//!
//! A [`RepositoryMonitor`] watches for changes to a repository
//! and its worktrees. [`worktree_status()`](crate::notify::RepositoryMonitor::worktree_status)
//! creates a [`WorktreeStatusHandle`] that caches Git status for one of those worktrees.
//!
//! ## Notifications and status snapshots
//!
//! The first call to [`refresh()`](crate::status::WorktreeStatusHandle::refresh) computes a
//! [`Snapshot`] of staged changes, unstaged changes and, by default,
//! untracked files. Subsequent calls can reuse the previous snapshot and recompute only the parts
//! that may have changed.
//!
//! [`RepositoryMonitor::service()`](crate::notify::RepositoryMonitor::service) delivers filesystem
//! notifications to the affected handles without recomputing status. For example, editing a tracked
//! file can make [`needs_refresh()`](crate::status::WorktreeStatusHandle::needs_refresh) return `true`
//! even if the file is restored before the next refresh. In that case the new snapshot can still be
//! [clean](crate::status::monitor::Snapshot::is_clean).
//!
//! Each successful refresh provides both the [current snapshot](crate::status::monitor::Refresh::snapshot)
//! and the [changes since the previous snapshot](crate::status::monitor::Refresh::changes).
//! A failure to check one worktree entry appears alongside readable items in the snapshot.
//! Use [`Snapshot::is_complete()`](crate::status::monitor::Snapshot::is_complete) if every entry must
//! be readable, or inspect [`Snapshot::entry_errors()`](crate::status::monitor::Snapshot::entry_errors)
//! separately from the item changes.
//!
//! ## Example: retaining status for modified worktrees
//!
//! The example computes status once for every discovered worktree and keeps a handle only for
//! worktrees with changes. The `open` callback opens a fresh repository on each call.
//!
//! ```no_run
//! # fn example(mut open: impl FnMut() -> gix::Result<gix::Repository>) -> gix::Result<()> {
//! use std::time::Instant;
//!
//! let mut monitor = open()?.monitor(gix::notify::Options {
//!     all_worktrees: true,
//!     ..Default::default()
//! })?;
//! let outcome = monitor.service(Instant::now(), &mut open);
//! if let Some(error) = outcome.errors.into_iter().next() {
//!     return Err(error);
//! }
//!
//! let mut dirty = Vec::new();
//! let worktrees = std::iter::once(monitor.layout()).chain(monitor.other_worktrees());
//! for layout in worktrees {
//!     let checkout = monitor.open_worktree(&layout.git_dir)?;
//!     let mut status = monitor.worktree_status(&checkout, Default::default())?;
//!     let refresh = status.refresh(&checkout, || false)?;
//!     if !refresh.snapshot().is_clean() {
//!         dirty.push(status);
//!     }
//! }
//! # Ok(()) }
//! ```
//!
//! Dropping a handle releases its cache. The monitor continues to watch the worktree and any
//! submodules discovered during the refresh. A change inside a submodule is reported at its path
//! in the parent worktree. The application can then create a new handle for that worktree.
//! [`open_worktree()`](crate::notify::RepositoryMonitor::open_worktree) accepts a Git directory from
//! either a worktree layout or [`Outcome::other_worktrees`](crate::notify::Outcome::other_worktrees).
//!
//! ## Event loop
//!
//! [`service_with_status()`](crate::notify::RepositoryMonitor::service_with_status) processes notifications
//! for the repository and the supplied handles (`dirty.iter_mut()` above). It does not compute status.
//! The application decides when it needs an up-to-date snapshot. For example, an editor can display
//! the snapshot in a panel listing changed files. While this **status view** is hidden, the editor
//! can defer status computation without interrupting filesystem monitoring.
//!
//! There are two independent reasons to wake up, even when the filesystem is quiet:
//!
//! * **Watch repair** is part of notification service. As long as the application services the monitor,
//!   it [repairs watches automatically](crate::notify#recovery) and queues invalidations.
//! * **Snapshot retry** is application work. If collection fails, the handle retains the previous
//!   snapshot and schedules a retry. Call [`refresh()`](crate::status::WorktreeStatusHandle::refresh)
//!   when [`refresh_due()`](crate::status::WorktreeStatusHandle::refresh_due) becomes true and the
//!   snapshot is needed. An error in an individual entry does not schedule a retry.
//!
//! ### Always-visible status
//!
//! This blocking loop watches one checkout. A closed handle cannot be reused, even if the Git
//! directory returns at its original path. The next handle starts with a full scan. An application
//! retaining a separate copy of the displayed rows should discard it when the handle closes.
//!
//! ```no_run
//! # fn watch(checkout: &std::path::Path, mut stop: impl FnMut() -> bool) -> gix::Result<()> {
//! use std::time::Instant;
//! use gix::status::WorktreeStatusHandle;
//!
//! let open = || gix::open(checkout);
//! let mut project = open()?.monitor(Default::default())?;
//! let mut status: Option<WorktreeStatusHandle> = None;
//! let mut retry_open_at = None;
//! while !stop() {
//!     let outcome = project.service_with_status(Instant::now(), open, status.iter_mut());
//!     for error in outcome.errors {
//!         eprintln!("watch: {error}"); // Changes were still delivered to the handle.
//!     }
//!     if status.as_ref().is_some_and(|handle| handle.is_closed()) {
//!         status = None;
//!     }
//!     if outcome.primary.is_some() {
//!         retry_open_at = None; // A rediscovered checkout need not wait for an old open failure.
//!     }
//!
//!     let now = Instant::now();
//!     if !project.is_primary_missing()
//!         && retry_open_at.is_none_or(|at| at <= now)
//!         && status.as_ref().is_none_or(|handle| handle.refresh_due(now))
//!     {
//!         retry_open_at = None;
//!         let result = open().and_then(|repo| {
//!             let handle = match &mut status {
//!                 Some(handle) => handle,
//!                 None => status.insert(project.worktree_status(&repo, Default::default())?),
//!             };
//!             handle.refresh(&repo, || false)
//!         });
//!         match result {
//!             Ok(refresh) => {
//!                 for row in refresh.snapshot().iter() {
//!                     match row {
//!                         Ok(item) => println!("{}", item.location()),
//!                         Err(error) => eprintln!("entry: {error}"),
//!                     }
//!                 }
//!             }
//!             Err(error) => {
//!                 eprintln!("status: {error}");
//!                 // Opening or selecting the checkout can fail before refresh() schedules a
//!                 // new retry. An expired deadline from a previous attempt cannot help here.
//!                 let failure = status.as_ref().and_then(WorktreeStatusHandle::refresh_failure);
//!                 if failure.is_none_or(|failure| failure.retry_at <= now) {
//!                     retry_open_at = Some(Instant::now() + project.options().retry_interval);
//!                 }
//!             }
//!         }
//!     }
//!
//!     let now = Instant::now();
//!     let service = project.next_timeout_with_status(now, status.iter());
//!     let refresh = retry_open_at.map(|at| at.saturating_duration_since(now))
//!         .or_else(|| status.as_ref()?.next_timeout(now));
//!     if let Some(wait) = service.into_iter().chain(refresh).min() {
//!         std::thread::sleep(wait);
//!     }
//! }
//! # Ok(()) }
//! ```
//!
//! ### On-demand status
//!
//! [Subscriptions] manages checkout opening, status handles and
//! one-shot retry deadlines for on-demand consumers. For manually managed handles, use the following strategy.
//!
//! While the status view is hidden, the event loop can omit the refresh timeout. It waits until
//! the application requests status or [`next_timeout_with_status()`](crate::notify::RepositoryMonitor::next_timeout_with_status)
//! expires, whichever comes first.
//!
//! When the view opens, the application checks [`refresh_due()`](crate::status::WorktreeStatusHandle::refresh_due)
//! immediately. While the view remains visible, the loop includes the handle's
//! [`next_timeout()`](crate::status::WorktreeStatusHandle::next_timeout) as in the example above.
//! This allows a failed scan to be retried without waiting for another file edit.
//!
//! With worktree monitoring disabled, the handle suspends automatic refresh wakeups. Explicit
//! `refresh()` calls are still possible.
#![cfg_attr(
    feature = "async-notify",
    doc = "
On Tokio, see [`ready_with_status_async()`](crate::notify::RepositoryMonitor::ready_with_status_async)
for an example that switches between these strategies without polling."
)]

use std::{
    collections::{BTreeMap, HashSet},
    num::NonZeroUsize,
    ops::Bound,
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, Instant},
};

use gix_error::{ErrorExt, Exn, Result, ResultExt, bail, message};
use gix_parallel::OwnShared;

use crate::{
    Repository,
    bstr::{BStr, BString, ByteSlice},
    notify::{
        Changes, CoverageStatus, Layout, RepositoryMonitor, Scope,
        status::{State, Subscription},
    },
    status::{Item, Submodule, UntrackedFiles, collect::Recorder},
};

#[cfg(feature = "async-notify")]
mod asynchronous;
mod delta;
pub use delta::{Change, ItemKey, Origin};
pub(super) mod handle;
use handle::WorktreeStatusHandle;
mod index;
mod rewrites;
pub(crate) mod submodules;
/// Select a checkout and how to refresh its status with [`Subscriptions`].
pub mod subscriptions;
#[cfg(test)]
mod tests;
use submodules::Work;

/// Compute status on demand for any checkout watched by one [`RepositoryMonitor`].
///
/// For example, an editor can watch every worktree but compute status only for tabs the user
/// opens. Keep one collection for the lifetime of the project. Each [request](Self::refresh)
/// opens the checkout and reuses its [`WorktreeStatusHandle`] or creates one on first use.
/// Use separate collections for views that need independent status options and baselines.
///
/// [`RepositoryMonitor::update_subscriptions()`] selects which additional worktrees to watch.
/// It doesn't request status for them. Conversely, [dropping a baseline](Self::remove) doesn't
/// stop the monitor from watching that checkout.
///
/// # Example: switching between worktree tabs
///
/// The application starts in a linked worktree. It keeps servicing notifications even while
/// a tab is hidden, but only requests a snapshot when it needs to display one.
///
/// ```no_run
/// # fn example(linked: &std::path::Path) -> gix::Result<()> {
/// use std::time::Instant;
/// use gix::status::monitor::{Subscriptions, subscriptions::{CheckoutId, RefreshMode}};
///
/// let open = || gix::open(linked);
/// let mut monitor = open()?.monitor(gix::notify::Options {
///     all_worktrees: true,
///     ..Default::default()
/// })?;
/// let mut statuses = Subscriptions::default();
/// let options = |_: &gix::Repository| Ok(Default::default());
///
/// // Discover the other worktrees without computing status for any of them.
/// // Report watch errors but keep servicing the monitor: it automatically retries
/// // failed registrations on subsequent service calls, even without new edits.
/// for error in statuses.service(&mut monitor, Instant::now(), open).errors {
///     eprintln!("watch: {error}");
/// }
///
/// // The user opens the main worktree, then switches to the linked one.
/// let main = CheckoutId::Other(None);
/// let first = statuses.refresh(&monitor, &main, RefreshMode::Pending, options, || false)?;
/// let primary = CheckoutId::Primary;
/// let active = statuses.refresh(&monitor, &primary, RefreshMode::Pending, options, || false)?;
/// println!("Linked worktree clean: {}", active.snapshot().is_clean());
///
/// // On a notification or service timeout, record changes without refreshing either tab.
/// for error in statuses.service(&mut monitor, Instant::now(), open).errors {
///     eprintln!("watch: {error}");
/// }
///
/// // Back on the main tab, check whether the delta applies to the displayed snapshot.
/// let current = statuses.refresh(&monitor, &main, RefreshMode::Pending, options, || false)?;
/// if current.previous_id() == Some(first.snapshot().id()) {
///     println!("Changed items: {}", current.changes().count());
/// } else {
///     println!("Rebuild the view from snapshot {:?}", current.snapshot().id());
/// }
///
/// // The user closes the main tab rather than just switching away.
/// statuses.remove(&main);
/// # Ok(()) }
/// ```
///
/// See [`take_due_retries()`](Self::take_due_retries) for rescheduling failed requests.
#[derive(Default)]
pub struct Subscriptions {
    handles: BTreeMap<subscriptions::CheckoutId, WorktreeStatusHandle>,
    // Opening and option resolution may fail before a handle exists. A wakeup is consumed
    // independently of the handle's backoff, so a hidden view doesn't stay ready forever.
    retries: BTreeMap<subscriptions::CheckoutId, std::time::Instant>,
}

/// Control status collection and submodule monitoring for one worktree.
/// Use [`WorktreeStatusHandle::set_options()`] to change these at runtime.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Options {
    /// How untracked paths are represented.
    pub untracked_files: UntrackedFiles,
    /// Which submodule changes contribute to status.
    pub submodules: Submodule,
    /// How staged rename/copy detection is configured. Defaults to repository configuration.
    pub tree_index_track_renames: crate::status::tree_index::TrackRenames,
    /// Optional worktree rename/copy detection, recomputed over retained status candidates.
    /// Scoped refreshes also cover retained candidates reconsidered for pairing. Without copies,
    /// this requires both a deletion and a destination and excludes unrelated tracked modifications.
    pub worktree_rewrites: Option<gix_diff::Rewrites>,
    /// Limit the number of threads used for tracked worktree status.
    ///
    /// `None` or `Some(0)` uses all available parallelism.
    pub thread_limit: Option<usize>,
    /// Maximum number of due submodule monitors serviced per pass. Defaults to 8.
    ///
    /// Each pass resumes after the last monitor serviced so busy submodules cannot starve others.
    /// Zero is treated as one so a due monitor always makes progress.
    pub submodules_per_service: usize,
    /// Maximum number of errors reported by submodule monitors per pass. Defaults to 8.
    ///
    /// The last slot is reserved for a summary of omitted errors. Zero suppresses these diagnostics
    /// entirely. This limit never suppresses changes reported by submodules.
    pub max_submodule_errors: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            untracked_files: UntrackedFiles::default(),
            submodules: Submodule::default(),
            submodules_per_service: 8,
            max_submodule_errors: 8,
            tree_index_track_renames: Default::default(),
            worktree_rewrites: None,
            thread_limit: None,
        }
    }
}

/// The latest failed status refresh. Independent of filesystem watch coverage.
#[derive(Clone, Debug)]
pub struct RefreshFailure {
    /// Consecutive failed attempts, excluding interruptions.
    pub attempts: usize,
    /// When the next refresh attempt is due, based on [`crate::notify::Options::retry_interval`].
    pub retry_at: Instant,
    /// The error chain for display. The original error is returned by [`WorktreeStatusHandle::refresh()`].
    pub message: String,
}

/// A successful refresh, including the exact snapshot published by this call.
/// Retains the previous snapshot for lazy comparisons. Clone [`Self::snapshot()`] alone
/// when passing the result to a consumer that doesn't need item changes.
#[derive(Clone, Debug)]
pub struct Refresh {
    snapshot: Snapshot,
    previous: Option<Snapshot>,
    coverage: RefreshCoverage,
}

impl Refresh {
    /// The published snapshot, still available after the subscription closes.
    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    /// The identity of the snapshot that [`Self::changes()`] and [`Self::coverage()`] advance from.
    ///
    /// `None` on the first successful refresh. On a cache hit this equals the current
    /// [snapshot ID](Snapshot::id). If it differs from the ID a consumer last applied,
    /// that consumer missed a refresh or switched handles and should rebuild from [`Self::snapshot()`].
    pub fn previous_id(&self) -> Option<SnapshotId> {
        self.previous.as_ref().map(Snapshot::id)
    }

    /// What this refresh recomputed, including any widening of the worktree scope.
    ///
    /// Use this to invalidate or revalidate caller-owned caches even when [`Self::changes()`] is
    /// empty. For example, editing an already-modified file can make a cached diff or preview
    /// stale without changing its status item. Check each cached repository-relative path with
    /// [`RefreshCoverage::covers_worktree_path()`], and revalidate caches derived from the
    /// HEAD-to-index comparison when [`RefreshCoverage::staged()`] is `true`.
    /// Coverage identifies what was rechecked, not what actually changed.
    pub fn coverage(&self) -> &RefreshCoverage {
        &self.coverage
    }

    /// Whether the first snapshot was published (even if empty) or any status item changed.
    /// Compares items up to the first difference. Content edits may leave items unchanged.
    pub fn changed(&self) -> bool {
        self.previous.is_none() || self.changes().next().is_some()
    }

    /// Compare the two snapshots lazily in [`ItemKey`] order. The first refresh reports
    /// a [`Change::Addition`] for every readable item. Each traversal performs a fresh comparison.
    /// An item that becomes unreadable is removed, and one that becomes readable again is added.
    /// Inspect [`Snapshot::entry_errors()`] for the failures themselves.
    pub fn changes(&self) -> impl Iterator<Item = Change<'_>> {
        let (before, after): (&[SnapshotEntry], &[SnapshotEntry]) = match self.previous.as_ref() {
            Some(before) if OwnShared::ptr_eq(&before.0, &self.snapshot.0) => (&[], &[]),
            Some(before) => (before, &self.snapshot),
            None => (&[], &self.snapshot),
        };
        delta::changes(before, after)
    }
}

/// Status domains recomputed by one refresh, including conservative scope expansion.
#[derive(Clone, Debug, Default)]
pub struct RefreshCoverage {
    staged: bool,
    unstaged: Option<Scope>,
    ignore_case: bool,
}

impl RefreshCoverage {
    /// Whether the comparison between HEAD and the index was recomputed.
    pub fn staged(&self) -> bool {
        self.staged
    }

    /// The effective scope of worktree collection, if any.
    pub fn unstaged(&self) -> Option<&Scope> {
        self.unstaged.as_ref()
    }

    /// Whether both staged status and the entire worktree were recomputed.
    pub fn is_full(&self) -> bool {
        self.staged && matches!(self.unstaged, Some(Scope::All))
    }

    /// Whether content-derived caches for the repository-relative `path` need refreshing.
    /// Uses the same directory boundaries and case handling as snapshot collection.
    pub fn covers_worktree_path(&self, path: &BStr) -> bool {
        scope_contains(self.unstaged(), path, self.ignore_case)
    }
}

/// Opaque, process-local identity of one published status [snapshot](Snapshot).
///
/// IDs are unique across handles, even for the same checkout. Compare them for equality only;
/// they are neither content hashes nor persistent repository identifiers.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct SnapshotId(NonZeroUsize);

impl SnapshotId {
    fn next() -> Result<Self> {
        static NEXT: AtomicUsize = AtomicUsize::new(1);
        // Only uniqueness matters. Publication itself is guarded by the subscription.
        NEXT.try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
            .ok()
            .and_then(NonZeroUsize::new)
            .map(Self)
            .ok_or_else(|| message("status snapshot IDs exhausted").raise())
    }
}

/// The results of one successful status refresh, identified by checkout and baseline HEAD.
///
/// Each `Ok` holds a [status item](Item), ordered by [`ItemKey`]. Each `Err` holds a shared
/// [`Exn`] with a [`gix_status::EntryError`] describing the failed path and operation.
/// Use [`Self::entry_errors()`] to inspect the failures and their causes, or
/// `snapshot.iter().flatten()` to visit only readable items.
///
/// Clones share immutable data and can cross threads with the `parallel` feature. A snapshot
/// remains usable after a later refresh or after its status handle and repository are dropped.
#[derive(Clone, Debug)]
pub struct Snapshot(OwnShared<SnapshotData>);

type SnapshotEntry = std::result::Result<Item, OwnShared<Exn<gix_status::EntryError>>>;

#[derive(Debug)]
struct SnapshotData {
    // Sorted items, followed by scan errors and then rewrite errors.
    items: Vec<SnapshotEntry>,
    scan_errors: usize,
    layout: OwnShared<Layout>,
    namespace: Option<gix_ref::Namespace>,
    head: SnapshotHead,
}

#[derive(Clone, Debug)]
struct SnapshotHead {
    id: SnapshotId,
    reference: Head,
}

/// Inspect the collected changes and any entry errors.
impl Snapshot {
    /// Each failed entry and its full error chain, including the underlying cause.
    ///
    /// Entry errors do not schedule retries. Unrelated refreshes share the original exception
    /// until its path is checked again. A scan error without a Git path widens the next scoped
    /// worktree refresh to a full scan. Rewrite errors are recomputed during rewrite detection.
    pub fn entry_errors(&self) -> impl ExactSizeIterator<Item = &Exn<gix_status::EntryError>> {
        self.shared_errors().map(AsRef::as_ref)
    }

    fn shared_errors(&self) -> impl ExactSizeIterator<Item = &OwnShared<Exn<gix_status::EntryError>>> {
        let start = self.partition_point(SnapshotEntry::is_ok);
        self[start..]
            .iter()
            .map(|result| result.as_ref().expect_err("entry errors follow all readable items"))
    }

    /// Whether collection succeeded for all entries.
    pub fn is_complete(&self) -> bool {
        self.last().is_none_or(SnapshotEntry::is_ok)
    }

    /// Whether this snapshot [is complete](Self::is_complete) and contains no changes under the selected status options.
    pub fn is_clean(&self) -> bool {
        self.is_empty()
    }
}

/// Identify the snapshot, its checkout and the `HEAD` used to collect it.
impl Snapshot {
    /// The identity of this publication. Clones and no-op refreshes keep the same ID.
    ///
    /// Rechecking status advances the ID even if [`Refresh::changes()`] is empty, for example
    /// after editing an already modified file. Failed or interrupted refreshes publish no new ID.
    pub fn id(&self) -> SnapshotId {
        self.0.head.id
    }

    /// Check whether `repo` still refers to the same checkout and `HEAD` as this snapshot.
    ///
    /// An application displaying cached status alongside the current branch name can use this check
    /// to avoid showing changes from a different checkout or branch. For example, after a branch
    /// switch this method returns `false` even if both branches point to the same commit. Comparing
    /// [`head_id()`](Self::head_id) alone would miss that switch.
    ///
    /// The check reads the filesystem to compare checkout paths, the index location and `HEAD`
    /// (including its symbolic name). The reference namespace must also match. A `true` result does
    /// not imply that status is up to date: the index contents, configuration or worktree files
    /// may have changed since the snapshot was taken.
    pub fn matches_repository(&self, repo: &Repository) -> Result<bool> {
        Ok(self.0.namespace.as_ref() == repo.namespace()
            && self.0.layout.matches_repository(repo)?
            && self.0.head.reference == Head::read(repo)?)
    }

    /// The absolute private Git directory identifying the checkout.
    pub fn git_dir(&self) -> &std::path::Path {
        &self.0.layout.git_dir
    }

    /// The commit used for this snapshot, or `None` for an unborn HEAD.
    pub fn head_id(&self) -> Option<gix_hash::ObjectId> {
        self.0.head.reference.commit_id()
    }
}

impl std::ops::Deref for Snapshot {
    type Target = [SnapshotEntry];

    fn deref(&self) -> &Self::Target {
        &self.0.items
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum Head {
    Unborn(gix_ref::FullName),
    Symbolic(gix_ref::FullName, gix_hash::ObjectId),
    Detached(gix_hash::ObjectId),
}

impl Head {
    fn read(repo: &Repository) -> Result<Self> {
        let mut head = repo
            .head()
            .or_raise(|| message("could not read HEAD for cached status"))?;
        if let crate::head::Kind::Unborn(name) = head.kind {
            return Ok(Self::Unborn(name));
        }
        // Peeling can update the reference, so capture the original symbolic name first.
        let reference = head.referent_name().map(ToOwned::to_owned);
        let commit_id = head
            .try_peel_to_id()
            .or_raise(|| message("could not resolve HEAD for cached status"))?
            .expect("only an unborn HEAD lacks a target")
            .detach();
        Ok(match reference {
            Some(name) => Self::Symbolic(name, commit_id),
            None => Self::Detached(commit_id),
        })
    }

    fn commit_id(&self) -> Option<gix_hash::ObjectId> {
        match self {
            Self::Unborn(_) => None,
            Self::Symbolic(_, id) | Self::Detached(id) => Some(*id),
        }
    }

    fn tree_id(&self, repo: &Repository) -> Result<gix_hash::ObjectId> {
        match self.commit_id() {
            Some(commit_id) => Ok(repo
                .find_commit(commit_id)
                .or_raise(|| message("could not read captured HEAD commit for cached status"))?
                .tree_id()
                .or_raise(|| message("could not read captured HEAD tree for cached status"))?
                .into()),
            None => Ok(gix_hash::ObjectId::empty_tree(repo.object_hash())),
        }
    }
}

struct Baseline {
    snapshot: Snapshot,
    unrewritten: Option<Vec<Item>>,
    index: OwnShared<IndexBaseline>,
}

struct IndexBaseline {
    snapshot: index::Snapshot,
    checksum: Option<gix_hash::ObjectId>,
    timestamp: (i64, u32),
}

#[derive(Default)]
struct PendingRefresh {
    head: bool,
    index: bool,
    staged: bool,
    unstaged: Option<Scope>,
    submodules: Work,
}

impl PendingRefresh {
    fn full() -> Self {
        Self {
            head: true,
            index: true,
            staged: true,
            unstaged: Some(Scope::All),
            submodules: Work::Reconcile,
        }
    }

    fn merge(&mut self, changes: &Changes, watches: &submodules::Watches, notifications: &crate::notify::Options) {
        self.head |= changes.references;
        self.index |= changes.index || changes.configuration || changes.layout;
        if changes.configuration || changes.layout {
            self.staged = true;
            self.unstaged = Some(Scope::All);
        } else {
            self.staged |= changes.attributes;
            let mut scope = changes.worktree.clone();
            if changes.ignores || changes.attributes {
                match &mut scope {
                    Some(Scope::Paths(paths))
                        if paths.iter().any(|change| is_submodule_file(change.path.as_bstr())) =>
                    {
                        scope = Some(Scope::All);
                    }
                    Some(Scope::Paths(paths)) => {
                        for change in paths {
                            if is_rule_file(change.path.as_bstr()) {
                                change.path = parent_scope(change.path.as_bstr());
                            }
                        }
                    }
                    None => scope = Some(Scope::All),
                    Some(Scope::All) => {}
                }
            }
            notifications.merge_scopes(&mut self.unstaged, scope);
        }
        if let Some(Scope::Paths(paths)) = &changes.worktree
            && paths.iter().any(|path| {
                watches
                    .paths
                    .iter()
                    .any(|module| unicode_path_alias(path.path.as_bstr(), module.as_bstr()))
            })
        {
            // A native Unicode alias cannot select the gitlink's literal index spelling.
            self.unstaged = Some(Scope::All);
        }
        self.submodules = self.submodules.max(watches.work_for(changes));
    }

    fn is_empty(&self) -> bool {
        !self.head && !self.index && !self.staged && self.unstaged.is_none() && self.submodules == Work::Current
    }
}

struct HeadTreeIndex {
    tree_id: gix_hash::ObjectId,
    protect: gix_validate::path::component::Options,
    index: index::Tree,
}

impl Drop for WorktreeStatusHandle {
    fn drop(&mut self) {
        Subscription::retain_watches(
            &self.subscription,
            &mut self.watches,
            self.options,
            (self.pending.submodules != Work::Current)
                .then(|| self.failure.as_ref().map_or_else(Instant::now, |f| f.retry_at)),
        );
    }
}

impl WorktreeStatusHandle {
    pub(crate) fn new(
        options: Options,
        notifications: &crate::notify::Options,
        subscription: OwnShared<Subscription>,
    ) -> Self {
        Self {
            subscription,
            notifications: crate::notify::Options {
                watch_pool: notifications.watch_pool.clone(),
                all_worktrees: false,
                worktree_filter: None,
                checkout_filter: None,
                additional_paths: Vec::new(),
                ..*notifications
            },
            options,
            baseline: None,
            pending: PendingRefresh::full(),
            head_tree_index: None,
            watches: submodules::Watches::default(),
            failure: None,
        }
    }
}

/// Inspect the worktree subscription and the state of its filesystem watches.
impl WorktreeStatusHandle {
    /// The checkout and index this handle was created for.
    pub fn layout(&self) -> &Layout {
        &self.subscription.layout
    }

    /// Whether the repository monitor was dropped or stopped monitoring this checkout at this location.
    /// Closure is permanent, even if the Git directory returns at the same path. Once the checkout
    /// is available again, call [`RepositoryMonitor::worktree_status()`] with the reopened repository
    /// and [`refresh()`](Self::refresh) the new handle to establish a baseline.
    pub fn is_closed(&self) -> bool {
        self.subscription.state().is_none()
    }

    /// The current state of the repository and submodule watches, or [`CoverageStatus::Inactive`]
    /// if this handle is closed. A [`refresh()`](Self::refresh) can change the set of submodule
    /// watches, so this may differ from the last [`Outcome::coverage`](crate::notify::Outcome::coverage).
    pub fn coverage_status(&self) -> CoverageStatus {
        let Some(state) = self.subscription.state() else {
            return CoverageStatus::Inactive;
        };
        if !state.covered {
            return state.coverage;
        }
        let coverage = if self.pending.submodules != Work::Current {
            state.coverage.combine(CoverageStatus::Updating)
        } else {
            state.coverage
        };
        self.watches.coverage(coverage)
    }
}

/// Inspect and adjust status collection for this worktree.
impl WorktreeStatusHandle {
    /// The options used to collect this worktree's status.
    pub fn options(&self) -> &Options {
        &self.options
    }

    /// Replace the status options without replacing the subscription or discarding the last snapshot.
    ///
    /// Changing staged rename detection requests a new staged comparison. Changes to untracked files,
    /// worktree rewrites or submodule policy request a full worktree scan. A submodule policy change
    /// also reconciles submodule watches on the next [`refresh()`](Self::refresh).
    ///
    /// These changes preserve pending work and clear any retry delay. Changing only [`Options::thread_limit`],
    /// [`Options::submodules_per_service`] or [`Options::max_submodule_errors`] leaves the cache and
    /// pending retries unchanged. The submodule limits take effect on the next service pass and stay
    /// in effect while the repository monitor retains this handle's watches after it is dropped.
    pub fn set_options(&mut self, options: Options) {
        let previous = std::mem::replace(&mut self.options, options);
        let staged = previous.tree_index_track_renames != options.tree_index_track_renames;
        let submodules = previous.submodules != options.submodules;
        // Enabling copy detection can require stat-only sources discarded by the previous scan.
        let unstaged = submodules
            || previous.untracked_files != options.untracked_files
            || previous.worktree_rewrites != options.worktree_rewrites;

        if staged || unstaged {
            self.failure = None;
        }
        self.pending.staged |= staged;
        if unstaged {
            self.pending.unstaged = Some(Scope::All);
        }
        if submodules {
            self.pending.submodules = Work::Reconcile;
        }
    }
}

/// Mark all or part of the cached status for recomputation.
impl WorktreeStatusHandle {
    /// Invalidate this snapshot and rebuild its submodule watches. Use [`RepositoryMonitor::rescan()`]
    /// to also rebuild the project's shared watches.
    pub fn rescan(&mut self) {
        self.watches.rescan();
        self.invalidate();
    }

    /// Mark the complete snapshot and submodule inventory for the next [`refresh()`](Self::refresh).
    ///
    /// This requests a full refresh when the scope of a change is unknown, for example after an
    /// external Git operation. For known changes, [`invalidate_changes()`](Self::invalidate_changes)
    /// limits the work. Neither method rebuilds the repository monitor's watches; that requires
    /// [`RepositoryMonitor::rescan()`].
    ///
    /// The last successful [`snapshot()`](Self::snapshot) remains available until a refresh succeeds.
    pub fn invalidate(&mut self) {
        self.head_tree_index = None;
        self.failure = None;
        self.pending = PendingRefresh::full();
    }

    /// Mark the supplied `changes` for the next [`refresh()`](Self::refresh).
    ///
    /// An application can report its own writes before [`RepositoryMonitor::service()`] delivers
    /// the corresponding notifications, or forward changes from sources the monitor does not watch.
    /// For example, after staging a file, passing [`Changes::index()`] makes the next refresh check
    /// the index even if its filesystem notification has not arrived yet.
    ///
    /// The handle may expand the scope of `changes`. For example, native Unicode aliases of
    /// configured submodule paths require a full worktree refresh. [`invalidate()`](Self::invalidate)
    /// requests a full refresh when the scope is unknown.
    pub fn invalidate_changes(&mut self, changes: &Changes) {
        if changes.configuration || changes.layout {
            self.head_tree_index = None;
        }
        self.pending.merge(changes, &self.watches, &self.notifications);
    }
}

/// Process notifications and determine how long the event loop can wait.
impl WorktreeStatusHandle {
    /// Process notifications for this worktree and mark what the next [`refresh()`](Self::refresh)
    /// needs to recompute. The cached snapshot itself remains unchanged.
    ///
    /// [`RepositoryMonitor::service()`] collects filesystem events and queues notifications for
    /// each affected worktree. This method processes those queued for this handle. It also checks
    /// up to [`Options::submodules_per_service`] of the worktree's submodule watches due at `now`.
    ///
    /// The returned [`Outcome::changes`](crate::notify::Outcome::changes) describe this worktree only.
    /// Paths are relative to its root. For example, an edit inside a submodule at `vendor/lib` is
    /// reported at `vendor/lib`, not at the edited file's path inside the submodule.
    ///
    /// This method suits applications that process each worktree independently. For example, a
    /// shared event loop can call [`RepositoryMonitor::service()`] once and let each worktree view
    /// call `service()` on its own handle when ready. The event loop handles repository errors;
    /// each view receives a separate outcome for its worktree.
    ///
    /// When one event loop manages all the handles and needs a single combined outcome,
    /// [`RepositoryMonitor::service_with_status()`] services the monitor and the supplied handles
    /// together, instead of requiring separate calls.
    pub fn service(&mut self, now: Instant) -> crate::notify::Outcome {
        self.service_inner(now, true)
    }

    pub(crate) fn service_inner(&mut self, now: Instant, include_project_changes: bool) -> crate::notify::Outcome {
        let Some((changes, state)) = self.subscription.take_changes() else {
            self.watches = Default::default();
            return Default::default();
        };
        self.invalidate_changes(&changes);
        if !state.covered {
            self.watches = Default::default();
        }
        let (mut outcome, topology_changed) = self.watches.service(now, &self.options);

        if topology_changed {
            self.pending.submodules = Work::Reconcile;
        }
        self.notifications
            .merge_scopes(&mut self.pending.unstaged, outcome.changes.worktree.clone());
        if include_project_changes {
            outcome.changes.merge_with_options(changes, &self.notifications);
            if let Some(Scope::Paths(paths)) = &mut outcome.changes.worktree {
                paths.sort_by(|a, b| a.path.cmp(&b.path));
            }
        }
        outcome.coverage = self.coverage_status();
        outcome
    }

    /// How long to wait from `now` until the next [`service()`](Self::service) or, if enabled, [`refresh()`](Self::refresh)
    /// is due across the root and its submodules.
    ///
    /// Disabling worktree monitoring suspends status deadlines while preserving metadata service.
    pub fn next_timeout(&self, now: Instant) -> Option<Duration> {
        self.timeout(now, true)
    }

    /// How long to wait from `now` before the next [`service()`](Self::service) call, independent of pending status collection.
    ///
    /// This allows an application to defer status collection, for example while a status view is
    /// hidden, without delaying metadata or submodule notifications.
    pub fn next_service_timeout(&self, now: Instant) -> Option<Duration> {
        self.timeout(now, false)
    }

    fn timeout(&self, now: Instant, include_refresh: bool) -> Option<Duration> {
        let state = self.subscription.state()?;
        self.deadline(now, &state, include_refresh)
            .map(|deadline| deadline.saturating_duration_since(now))
            .into_iter()
            .chain(self.watches.has_children().then_some(self.notifications.poll_interval))
            .min()
    }

    #[cfg(feature = "async-notify")]
    pub(crate) fn service_deadline(&self, now: Instant) -> Option<Instant> {
        self.deadline(now, &self.subscription.state()?, false)
    }

    fn deadline(&self, now: Instant, state: &State, include_refresh: bool) -> Option<Instant> {
        if state.coverage_changed || state.has_changes {
            return Some(now);
        }
        let refresh = if include_refresh && state.covered {
            self.refresh_deadline(now, state)
        } else {
            None
        };
        self.watches.deadline(now).into_iter().chain(refresh).min()
    }
}

/// Inspect and refresh the cached snapshot, including retries after a failed refresh.
impl WorktreeStatusHandle {
    /// The most recent successful snapshot, while this subscription is open, including during a retry.
    /// Clone it to retain the shared items, checkout identity and diagnostics across refreshes.
    /// Directory entries describe the complete snapshot, so their pathspec match is always
    /// [`PathspecMatch::Always`](crate::dir::entry::PathspecMatch::Always).
    pub fn snapshot(&self) -> Option<&Snapshot> {
        self.baseline
            .as_ref()
            .filter(|_| !self.is_closed())
            .map(|base| &base.snapshot)
    }

    /// Whether the snapshot needs a refresh. To check for worktree changes, inspect the
    /// entries in the successful [`snapshot()`](Self::snapshot).
    pub fn needs_refresh(&self) -> bool {
        self.subscription
            .state()
            .is_some_and(|state| state.has_changes || !self.pending.is_empty())
    }

    /// The last refresh failure, cleared on success, [`invalidate()`](Self::invalidate) or a change
    /// to [options](Self::set_options) that affects status results.
    pub fn refresh_failure(&self) -> Option<&RefreshFailure> {
        self.failure.as_ref()
    }

    /// Whether this handle needs a refresh and any retry delay has elapsed as of `now`.
    ///
    /// Each failed attempt schedules another after [`crate::notify::Options::retry_interval`],
    /// even without new notifications. The application calls [`refresh()`](Self::refresh) to
    /// perform the retry and may do so earlier. A notification-service wait alone does not include
    /// this deadline. See the [event loop](crate::status::monitor#event-loop) for both wait strategies.
    pub fn refresh_due(&self, now: Instant) -> bool {
        self.subscription
            .state()
            .is_some_and(|state| self.refresh_deadline(now, &state).is_some_and(|at| at <= now))
    }

    fn refresh_deadline(&self, now: Instant, state: &State) -> Option<Instant> {
        if !state.has_changes && self.pending.is_empty() {
            return None;
        }
        Some(self.failure.as_ref().map_or(now, |failure| failure.retry_at))
    }

    /// Recompute pending status synchronously, borrowing repository resources only for this call.
    ///
    /// [`Refresh::coverage()`] reports what was recomputed even when the status items compare equal:
    /// a modified file can change contents again without changing its status classification.
    /// To cancel, keep returning `true` from `should_interrupt` until the refresh stops.
    /// Errors checking individual worktree entries are published in the [`Snapshot`] alongside
    /// readable items. If the refresh itself fails or is interrupted, the previous snapshot is
    /// preserved and the covered paths remain dirty for a later attempt.
    ///
    /// While the subscription remains open, [`refresh_failure()`](Self::refresh_failure) reports
    /// the failure and when a retry is due. A successful refresh clears it. Errors validating
    /// `repo` leave the previous failure and retry deadline unchanged.
    ///
    /// Supply a freshly opened repository via `repo`, or reload its configuration after configuration
    /// notifications. The repository must match [`layout()`](Self::layout) and the original
    /// reference namespace, including on a cached no-op. This consumes pending project invalidations.
    /// Collection and index comparison use one shared index snapshot for this call.
    ///
    /// If the subscription closes before publication, the refresh fails without scheduling a retry.
    /// The returned `Refresh` owns the published snapshot even if the subscription closes
    /// immediately afterwards. A cached refresh preserves the original HEAD and has no coverage.
    pub fn refresh(&mut self, repo: &Repository, should_interrupt: impl Fn() -> bool + Sync) -> Result<Refresh> {
        // Validate before changing retry state: a foreign request must not postpone the selected
        // checkout's pending status, even when the previous snapshot is currently clean.
        self.validate_refresh_target(repo)?;
        let Some((changes, _)) = self.subscription.take_changes() else {
            bail!(gix_error::validation("the worktree status subscription is closed"));
        };
        self.invalidate_changes(&changes);
        let result = self.refresh_inner(repo, &should_interrupt);
        if result.is_err() && self.is_closed() {
            return result;
        }
        self.failure = result.as_ref().err().map(|error| {
            let mut attempts = self.failure.as_ref().map_or(0, |failure| failure.attempts);
            if !should_interrupt() && !error.is_cancelled() {
                attempts = attempts.saturating_add(1);
            }
            RefreshFailure {
                attempts,
                retry_at: Instant::now() + self.notifications.retry_interval,
                message: format!("{error:#}"),
            }
        });
        result
    }
}

// Validate the checkout, compute the affected scopes and publish a new baseline.
impl WorktreeStatusHandle {
    fn validate_refresh_target(&self, repo: &Repository) -> Result {
        if self.subscription.namespace.as_ref() != repo.namespace() || !self.layout().matches_repository(repo)? {
            return Err(
                message("status refresh repository does not match the selected worktree")
                    .validation()
                    .raise(),
            );
        }
        Ok(())
    }

    fn refresh_inner(&mut self, repo: &Repository, should_interrupt: &(dyn Fn() -> bool + Sync)) -> Result<Refresh> {
        check_interrupted(should_interrupt)?;
        if self.pending.is_empty()
            && let Some(base) = &self.baseline
        {
            return self.subscription.while_open(|| Refresh {
                snapshot: base.snapshot.clone(),
                previous: Some(base.snapshot.clone()),
                coverage: RefreshCoverage::default(),
            });
        }
        let index = repo
            .index_or_empty()
            .or_raise(|| message("could not read index for cached status"))?;
        let checksum = index.checksum();
        let timestamp = (index.timestamp().unix_seconds(), index.timestamp().nanoseconds());
        let mut staged = self.pending.staged;
        let mut pending = self.pending.unstaged.clone();
        let mut submodules_dirty = self.pending.submodules == Work::Reconcile;
        let previous = self.baseline.as_ref();
        let next_index = if let Some(base) = previous
            && !self.pending.index
            && checksum.is_some()
            && base.index.checksum == checksum
            && base.index.timestamp == timestamp
        {
            base.index.clone()
        } else {
            let stat_options = repo.stat_options()?;
            if let Some(base) = previous {
                let mut rules = Vec::new();
                base.index
                    .snapshot
                    .changes(&index, stat_options, should_interrupt, |path, change| {
                        use gix_index::entry::Mode;
                        use index::Change;
                        let boundary = |mode| matches!(mode, Mode::COMMIT | Mode::DIR);
                        let touches_boundary = match change {
                            Change::Addition(mode) | Change::Deletion(mode) => boundary(mode),
                            Change::Modification { previous, current } => boundary(previous) || boundary(current),
                            Change::Stat => false,
                        };
                        let staged_change = change != Change::Stat;
                        staged |= staged_change;
                        if staged_change && (touches_boundary || is_submodule_file(path)) {
                            pending = Some(Scope::All);
                            submodules_dirty = true;
                        } else {
                            if staged_change && is_rule_file(path) {
                                rules.push(path.to_owned());
                            }
                            let mut path = path.to_owned();
                            if self.options.untracked_files == UntrackedFiles::Collapsed
                                && matches!(change, Change::Addition(_) | Change::Deletion(_))
                                && let Some(slash) = path.find_byte(b'/')
                            {
                                path.truncate(slash);
                            }
                            self.notifications.insert_worktree_path(&mut pending, path_change(path));
                        }
                    })?;
                for path in rules {
                    check_interrupted(should_interrupt)?;
                    if let Some(root) = repo.workdir() {
                        use std::io::ErrorKind;

                        let file = root.join(gix_path::from_bstr(path.as_bstr())?);
                        let attributes = file
                            .file_name()
                            .is_some_and(|name| name.eq_ignore_ascii_case(".gitattributes"));
                        // Windows can skip either rule on permission denial. Attributes do so everywhere,
                        // even when metadata is available but reading the file is denied.
                        let from_index = cfg!(windows)
                            || match std::fs::symlink_metadata(&file) {
                                Ok(metadata) if !metadata.is_file() => true,
                                Ok(_) if attributes => gix_attributes::search::Attributes::from_file(
                                    &file,
                                    Some(root),
                                    false,
                                    &mut Vec::new(),
                                )
                                .or_raise(|| message!("could not read status rule file {}", file.display()))?
                                .is_none(),
                                Ok(_) => false,
                                Err(error) if attributes && error.kind() == ErrorKind::PermissionDenied => true,
                                Err(error)
                                    if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) =>
                                {
                                    true
                                }
                                Err(error) => {
                                    return Err(error
                                        .and_raise(message!("could not inspect status rule file {}", file.display())));
                                }
                            };
                        if from_index {
                            self.notifications
                                .insert_worktree_path(&mut pending, path_change(parent_scope(path.as_bstr())));
                        }
                    }
                }
            } else {
                staged = true;
                pending = Some(Scope::All);
            }
            let mut snapshot =
                index::Snapshot::new(&index, stat_options, should_interrupt, &self.subscription.tracked_paths)?;
            if let Some(head) = &self.head_tree_index {
                snapshot.tree.share_entries_with(&head.index);
            }
            OwnShared::new(IndexBaseline {
                snapshot,
                checksum,
                timestamp,
            })
        };
        let index_changed = previous.is_none_or(|base| !OwnShared::ptr_eq(&base.index, &next_index));
        let head = match previous {
            Some(base) if !self.pending.head && !staged => base.snapshot.0.head.reference.clone(),
            _ => {
                let head = Head::read(repo)?;
                staged |= previous.is_none_or(|base| base.snapshot.0.head.reference != head);
                head
            }
        };
        let head_tree_id = staged.then(|| head.tree_id(repo)).transpose()?;
        if let (Some(tree_id), Some(previous)) = (head_tree_id, &self.head_tree_index)
            && previous.tree_id != tree_id
            && index.entries().iter().any(|entry| entry.mode.is_submodule())
            && repo.modules_depend_on_head()?
        {
            // Leave the widened scope pending if reconciliation or collection fails.
            self.pending.unstaged = Some(Scope::All);
            pending.clone_from(&self.pending.unstaged);
            self.pending.submodules = Work::Reconcile;
            submodules_dirty = true;
        }
        let mut unstaged = if repo.workdir().is_some() {
            self.effective_scope(repo, &index, pending)?
        } else {
            None
        };
        if submodules_dirty {
            self.reconcile_submodules(repo, should_interrupt)?;
        }
        let mut next_tree_index = None;
        let tree_index = if let Some(tree_id) = head_tree_id.filter(|_| repo.workdir().is_some()) {
            let protect = repo.config.protect_options()?;
            if self.head_tree_index.as_ref().is_none_or(|cached| {
                cached.tree_id != tree_id
                    || cached.protect.protect_windows != protect.protect_windows
                    || cached.protect.protect_hfs != protect.protect_hfs
                    || cached.protect.protect_ntfs != protect.protect_ntfs
            }) {
                let expanded = repo.index_from_tree(&tree_id)?.into();
                let mut compact = index::Tree::new(&expanded, should_interrupt, None)?;
                compact.share_entries_with(&next_index.snapshot.tree);
                next_tree_index = Some(HeadTreeIndex {
                    tree_id,
                    protect,
                    index: compact,
                });
            }
            next_tree_index
                .as_ref()
                .or(self.head_tree_index.as_ref())
                .map(|head| head.index.source(should_interrupt))
        } else {
            None
        };
        let mut entry_errors = Vec::new();
        let mut collect = |patterns, staged, unstaged| {
            let mut status = repo
                .status(gix_utils::progress::Discard)
                .or_raise(|| message("could not prepare cached status"))?;
            if let Some(tree_id) = head_tree_id {
                status = status.head_tree(tree_id);
            }
            status
                .index(index.clone().into())
                .untracked_files(self.options.untracked_files)
                .tree_index_track_renames(self.options.tree_index_track_renames)
                .index_worktree_submodules(self.options.submodules)
                .index_worktree_rewrites(None)
                .index_worktree_options_mut(|options| {
                    options.thread_limit = self.options.thread_limit;
                    options.sorting = Some(gix_status::index_as_worktree_with_renames::Sorting::ByPathCaseSensitive);
                })
                .collect_internal(
                    patterns,
                    staged,
                    unstaged,
                    should_interrupt,
                    tree_index.as_ref().map(|source| source as &dyn gix_diff::index::Source),
                    Recorder {
                        entry_errors: Some(&mut entry_errors),
                        retain_needs_update: self
                            .options
                            .worktree_rewrites
                            .is_some_and(|options| options.copies.is_some()),
                        ..Default::default()
                    },
                )
        };
        let replacement = match &unstaged {
            Some(Scope::All) => collect(Vec::new(), staged, true)?,
            Some(Scope::Paths(scopes)) => {
                let mut replacement = if staged {
                    collect(Vec::new(), true, false)?
                } else {
                    Vec::new()
                };
                let patterns = scopes
                    .iter()
                    .map(|scope| {
                        gix_pathspec::Pattern::from_literal(scope.path.as_slice(), gix_pathspec::MagicSignature::TOP)
                            .to_bstring()
                    })
                    .collect();
                replacement.extend(collect(patterns, false, true)?);
                replacement
            }
            None if staged => collect(Vec::new(), true, false)?,
            None => Vec::new(),
        };
        check_interrupted(should_interrupt)?;
        let ignore_case = repo
            .config
            .fs_capabilities(None)
            .or_raise(|| message("could not read status filesystem options"))?
            .ignore_case;
        let mut next = replacement;
        if let Some(base) = &self.baseline {
            // Only scan failures survive outside the refreshed scope. Rewrite detection runs globally.
            if !matches!(unstaged, Some(Scope::All)) {
                for error in base.snapshot.shared_errors().take(base.snapshot.0.scan_errors) {
                    if !error
                        .relative_path
                        .as_ref()
                        .is_some_and(|path| scope_contains(unstaged.as_ref(), path.as_bstr(), ignore_case))
                    {
                        entry_errors.push(error.clone());
                    }
                }
            }
            let retain = |item: &&Item| match item {
                Item::TreeIndex(_) => !staged,
                Item::IndexWorktree(_) => !scope_contains(unstaged.as_ref(), item.location(), ignore_case),
            };
            if let Some(raw) = &base.unrewritten {
                next.extend(raw.iter().filter(retain).cloned());
            } else {
                next.extend(base.snapshot.iter().flatten().filter(retain).cloned());
            }
        }
        let scan_errors = entry_errors.len();
        for item in &mut next {
            check_interrupted(should_interrupt)?;
            refresh_item_metadata(item, &index)?;
        }
        let rewrite_options = self
            .options
            .worktree_rewrites
            .filter(|options| repo.workdir().is_some() && rewrites::needed(&next, *options));
        let unrewritten_snapshot = if let Some(options) = rewrite_options {
            let rewritten = rewrites::apply(
                repo,
                &index,
                &next,
                options,
                should_interrupt,
                |path| {
                    if !matches!(unstaged, Some(Scope::All)) {
                        self.notifications
                            .insert_worktree_path(&mut unstaged, path_change(path.to_owned()));
                    }
                },
                Recorder {
                    entry_errors: Some(&mut entry_errors),
                    ..Default::default()
                },
            )?;
            Some(std::mem::replace(&mut next, rewritten))
        } else {
            None
        };
        next.sort_by(|a, b| ItemKey::from(a).cmp(&ItemKey::from(b)));
        check_interrupted(should_interrupt)?;
        let snapshot = if let Some(base) = &self.baseline
            && !staged
            && unstaged.is_none()
            && next.iter().eq(base.snapshot.iter().flatten())
        {
            // Verifying an invalidation can leave both domains untouched. Still compare items:
            // an index rewrite can update their embedded metadata without requiring a scan.
            base.snapshot.clone()
        } else {
            let mut items: Vec<_> = next.into_iter().map(Ok).collect();
            items.extend(entry_errors.into_iter().map(Err));
            Snapshot(OwnShared::new(SnapshotData {
                items,
                scan_errors,
                layout: self.subscription.layout.clone(),
                namespace: self.subscription.namespace.clone(),
                head: SnapshotHead {
                    id: SnapshotId::next()?,
                    reference: head,
                },
            }))
        };
        if (next_tree_index.is_some() || index_changed)
            && let Some(head) = next_tree_index.as_mut().or(self.head_tree_index.as_mut())
            && head.index.paths == next_index.snapshot.tree.paths
        {
            // Keep the baseline's allocation as the notification filter can also own it.
            head.index.paths.clone_from(&next_index.snapshot.tree.paths);
        }
        let baseline = Baseline {
            snapshot: snapshot.clone(),
            unrewritten: unrewritten_snapshot,
            index: next_index,
        };
        let previous = self.subscription.while_open(|| self.baseline.replace(baseline))?;
        if next_tree_index.is_some() {
            self.head_tree_index = next_tree_index;
        }
        self.pending = PendingRefresh::default();
        Ok(Refresh {
            snapshot,
            previous: previous.map(|base| base.snapshot),
            coverage: RefreshCoverage {
                staged,
                unstaged,
                ignore_case,
            },
        })
    }

    fn effective_scope(
        &self,
        repo: &Repository,
        index: &gix_index::State,
        pending: Option<Scope>,
    ) -> Result<Option<Scope>> {
        let Some(Scope::Paths(scopes)) = &pending else {
            return Ok(pending);
        };
        if self.baseline.as_ref().is_some_and(|base| {
            base.snapshot
                .entry_errors()
                .take(base.snapshot.0.scan_errors)
                .any(|err| err.relative_path.is_none())
        }) {
            return Ok(Some(Scope::All));
        }
        // macOS Unicode aliases need not match the index's byte spelling; avoid retaining another path map.
        if cfg!(target_os = "macos") && scopes.iter().any(|change| !change.path.is_ascii()) {
            return Ok(Some(Scope::All));
        }
        let defaults = repo
            .pathspec_defaults()
            .or_raise(|| message("could not read incremental status pathspec defaults"))?;
        if defaults.literal || defaults.signature.contains(gix_pathspec::MagicSignature::ICASE) {
            return Ok(Some(Scope::All));
        }
        let ignore_case = repo
            .config
            .fs_capabilities(None)
            .or_raise(|| message("could not read status filesystem options"))?
            .ignore_case;
        let mut expanded = Vec::new();
        for change in scopes {
            let scope = &change.path;
            let path = gix_path::from_bstr(scope.as_bstr())?;
            if !scope.is_ascii()
                && index
                    .entries()
                    .iter()
                    .any(|entry| unicode_path_alias(scope.as_bstr(), entry.path(index)))
            {
                // Native paths may use a different Unicode normalization from literal index
                // paths. A literal pathspec and retained-row removal would otherwise miss them.
                return Ok(Some(Scope::All));
            }
            if path.as_os_str().is_empty()
                || path
                    .components()
                    .any(|part| !matches!(part, std::path::Component::Normal(_)))
            {
                return Ok(Some(Scope::All));
            }
            let mut scope = scope.clone();
            // An untracked descendant can change whether any ancestor collapses in the snapshot.
            if self.options.untracked_files == UntrackedFiles::Collapsed
                && index.entry_by_path(scope.as_bstr()).is_none()
                && let Some(slash) = scope.find_byte(b'/')
            {
                scope.truncate(slash);
            }
            if !expanded
                .iter()
                .any(|parent: &BString| path_in_scope(&scope, parent, ignore_case))
            {
                expanded.retain(|child| !path_in_scope(child, &scope, ignore_case));
                expanded.push(scope);
            }
        }
        expanded.sort();
        Ok(if expanded.is_empty() {
            None
        } else {
            Some(Scope::Paths(expanded.into_iter().map(path_change).collect()))
        })
    }

    fn reconcile_submodules(&mut self, repo: &Repository, should_interrupt: &dyn Fn() -> bool) -> Result {
        if !self.subscription.state().is_some_and(|state| state.covered) || repo.workdir().is_none() {
            self.watches = Default::default();
            return Ok(());
        }
        self.watches.reconcile(
            repo,
            self.options.submodules,
            &self.notifications,
            &self.subscription,
            should_interrupt,
        )
    }
}

fn is_rule_file(path: &BStr) -> bool {
    let name = path.rsplit(|byte| *byte == b'/').next().unwrap_or_default();
    name.eq_ignore_ascii_case(b".gitignore") || name.eq_ignore_ascii_case(b".gitattributes")
}

fn is_submodule_file(path: &BStr) -> bool {
    path.rsplit(|byte| *byte == b'/')
        .next()
        .is_some_and(|name| name.eq_ignore_ascii_case(b".gitmodules"))
}

fn parent_scope(path: &BStr) -> BString {
    path[..path.rfind_byte(b'/').unwrap_or(0)].into()
}

fn refresh_item_metadata(item: &mut Item, index: &gix_index::State) -> Result {
    use crate::status::index_worktree::{Item as WorktreeItem, RewriteSource};

    let (entry, position, path, status) = match item {
        Item::IndexWorktree(WorktreeItem::Modification {
            entry,
            entry_index,
            rela_path,
            status,
        }) => (entry, entry_index, rela_path, status),
        Item::IndexWorktree(WorktreeItem::DirectoryContents { entry, .. }) => {
            entry.pathspec_match = Some(gix_dir::entry::PathspecMatch::Always);
            return Ok(());
        }
        Item::IndexWorktree(WorktreeItem::Rewrite {
            source, dirwalk_entry, ..
        }) => {
            dirwalk_entry.pathspec_match = Some(gix_dir::entry::PathspecMatch::Always);
            match source {
                RewriteSource::RewriteFromIndex {
                    source_entry,
                    source_entry_index,
                    source_rela_path,
                    source_status,
                    ..
                } => (source_entry, source_entry_index, source_rela_path, source_status),
                RewriteSource::CopyFromDirectoryEntry {
                    source_dirwalk_entry, ..
                } => {
                    source_dirwalk_entry.pathspec_match = Some(gix_dir::entry::PathspecMatch::Always);
                    return Ok(());
                }
            }
        }
        _ => return Ok(()),
    };
    *position = index
        .entry_index_by_path_and_stage(path.as_bstr(), entry.stage())
        .ok_or_else(|| message!("cached status entry {path:?} is absent from the refreshed index").raise())?;
    entry.clone_from(&index.entries()[*position]);
    if let gix_status::index_as_worktree::EntryStatus::Conflict { entries, .. } = status {
        for cached in entries.iter_mut().flatten() {
            let current = index
                .entry_by_path_and_stage(path.as_bstr(), cached.flags.stage())
                .ok_or_else(|| {
                    message!("cached conflict stage at {path:?} is absent from the refreshed index").raise()
                })?;
            *cached = current.into();
        }
    }
    Ok(())
}

fn check_interrupted(should_interrupt: &dyn Fn() -> bool) -> Result {
    if should_interrupt() {
        Err(message("status refresh was interrupted").raise())
    } else {
        Ok(())
    }
}

fn path_in_scope(path: &[u8], scope: &[u8], ignore_case: bool) -> bool {
    let Some(prefix) = path.get(..scope.len()) else {
        return false;
    };
    (if ignore_case {
        prefix.eq_ignore_ascii_case(scope)
    } else {
        prefix == scope
    }) && (path.len() == scope.len() || path.get(scope.len()) == Some(&b'/') || scope.last() == Some(&b'/'))
}

fn scope_contains(scope: Option<&Scope>, path: &BStr, ignore_case: bool) -> bool {
    match scope {
        None => false,
        Some(Scope::All) => true,
        Some(Scope::Paths(scopes)) => scopes
            .iter()
            .any(|scope| path_in_scope(path.as_bytes(), &scope.path, ignore_case)),
    }
}

fn scope_touches_modules(scope: Option<&Scope>, modules: &[BString]) -> bool {
    match scope {
        None => false,
        Some(Scope::All) => true,
        Some(Scope::Paths(paths)) => paths.iter().any(|path| {
            modules.iter().any(|module| {
                path_in_scope(&path.path, module, true)
                    || path_in_scope(module, &path.path, true)
                    || unicode_path_alias(path.path.as_bstr(), module.as_bstr())
            })
        }),
    }
}

fn scope_touches_modules_at(scope: Option<&Scope>, mount: &BString, modules: &[BString]) -> bool {
    match scope {
        None => false,
        Some(Scope::All) => true,
        Some(Scope::Paths(paths)) => paths.iter().any(|path| {
            let full = submodules::join(mount, &path.path);
            modules
                .iter()
                .filter(|module| module.len() > mount.len())
                .any(|module| {
                    path_in_scope(&full, module, true)
                        || path_in_scope(module, &full, true)
                        || unicode_path_alias(full.as_bstr(), module.as_bstr())
                })
        }),
    }
}

fn unicode_path_alias(path: &BStr, module: &BStr) -> bool {
    if path.is_ascii() && module.is_ascii() || path_in_scope(path, module, true) || path_in_scope(module, path, true) {
        return false;
    }
    let path = gix_utils::str::precompose_bstr(path.as_bstr().into());
    let module = gix_utils::str::precompose_bstr(module.as_bstr().into());
    path_in_scope(path.as_ref(), module.as_ref(), true) || path_in_scope(module.as_ref(), path.as_ref(), true)
}

fn path_change(path: BString) -> crate::notify::PathChange {
    crate::notify::PathChange {
        path,
        kind: crate::notify::plumbing::EventKind::Any,
        path_kind: crate::notify::plumbing::PathKind::Any,
    }
}
