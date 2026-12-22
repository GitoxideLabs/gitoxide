use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use gix_error::{Result, bail, validation};
use gix_parallel::{Mutable, OwnShared, WeakShared, lock};

use super::{Changes, CoverageStatus, Layout, Outcome, RepositoryMonitor, Scope, WorktreeChange, same_path};
use crate::{
    Repository,
    status::{WorktreeStatusHandle, monitor},
};

#[cfg_attr(test, derive(Default))]
pub(super) struct Subscriptions {
    open_options: crate::open::Options,
    namespace: Option<gix_ref::Namespace>,
    handles: Mutable<Vec<WeakShared<Subscription>>>,
    retained: OwnShared<Mutable<BTreeMap<PathBuf, Retained>>>,
}

impl Subscriptions {
    pub(super) fn new(repo: &Repository) -> Self {
        Self {
            open_options: repo.open_options().clone_with_trust(),
            namespace: repo.namespace().cloned(),
            handles: Default::default(),
            retained: Default::default(),
        }
    }
}

impl Drop for Subscriptions {
    fn drop(&mut self) {
        for handle in self.handles.get_mut().iter().filter_map(WeakShared::upgrade) {
            handle.close();
        }
    }
}

pub(crate) struct Subscription {
    retained: WeakShared<Mutable<BTreeMap<PathBuf, Retained>>>,
    open_options: crate::open::Options,
    pub(crate) namespace: Option<gix_ref::Namespace>,
    pub(crate) layout: OwnShared<Layout>,
    pub(crate) tracked_paths: super::PathCache,
    // Closing takes the inbox permanently, including any undelivered changes.
    pending: Mutable<Option<Pending>>,
    #[cfg(feature = "async-notify")]
    pub(crate) wake: OwnShared<tokio::sync::Notify>,
}

struct Retained {
    subscription: OwnShared<Subscription>,
    watches: monitor::submodules::Watches,
    options: monitor::Options,
    rediscovery: Rediscovery,
}

#[derive(Clone, Copy)]
enum Rediscovery {
    Current,
    Scheduled(Instant),
    Recovering(Instant),
}

impl Rediscovery {
    fn deadline(self) -> Option<Instant> {
        match self {
            Self::Current => None,
            Self::Scheduled(at) | Self::Recovering(at) => Some(at),
        }
    }
}

struct Pending {
    changes: Changes,
    coverage: CoverageStatus,
    coverage_changed: bool,
    covered: bool,
}

/// One observation of an open subscription, without retaining the lock or copying paths.
pub(crate) struct State {
    pub(crate) coverage: CoverageStatus,
    pub(crate) covered: bool,
    pub(crate) coverage_changed: bool,
    pub(crate) has_changes: bool,
}

impl Pending {
    fn state(&self) -> State {
        State {
            coverage: self.coverage,
            covered: self.covered,
            coverage_changed: self.coverage_changed,
            has_changes: !self.changes.is_empty(),
        }
    }
}

impl Subscription {
    fn close(&self) {
        lock(&self.pending).take();
        self.wake();
    }

    fn publish(&self, mut changes: Changes, coverage: CoverageStatus, covered: bool, options: &super::Options) {
        let mut guard = lock(&self.pending);
        let Some(pending) = guard.as_mut() else { return };
        changes.layout |= pending.covered != covered;
        pending.covered = covered;
        if !changes.is_empty() || pending.coverage != coverage {
            pending.changes.merge_with_options(changes, options);
            pending.coverage_changed |= pending.coverage != coverage;
            pending.coverage = coverage;
            drop(guard);
            self.wake();
        }
    }

    pub(crate) fn state(&self) -> Option<State> {
        lock(&self.pending).as_ref().map(Pending::state)
    }

    pub(crate) fn take_changes(&self) -> Option<(Changes, State)> {
        let mut guard = lock(&self.pending);
        let pending = guard.as_mut()?;
        let state = pending.state();
        pending.coverage_changed = false;
        Some((std::mem::take(&mut pending.changes), state))
    }

    /// Serialize the baseline swap in `commit` with subscription closure without consuming newer invalidations.
    pub(crate) fn while_open<T>(&self, commit: impl FnOnce() -> T) -> Result<T> {
        let guard = lock(&self.pending);
        if guard.is_none() {
            bail!(validation("the worktree status subscription is closed"));
        }
        Ok(commit())
    }

    fn wake(&self) {
        #[cfg(feature = "async-notify")]
        self.wake.notify_waiters();
    }

    pub(crate) fn retain_watches(
        subscription: &OwnShared<Self>,
        watches: &mut monitor::submodules::Watches,
        options: monitor::Options,
        rediscover: Option<Instant>,
    ) {
        if !watches.has_gitlinks() {
            return;
        }
        if let Some(retained) = subscription.retained.upgrade() {
            let mut retained = lock(&retained);
            let pending = lock(&subscription.pending);
            if pending.as_ref().is_some_and(|pending| pending.covered) {
                retained.insert(
                    subscription.layout.git_dir.clone(),
                    Retained {
                        subscription: subscription.clone(),
                        watches: std::mem::take(watches),
                        options,
                        rediscovery: rediscover.map_or(Rediscovery::Current, Rediscovery::Scheduled),
                    },
                );
                subscription.wake();
            }
        }
    }
}

/// Open monitored worktrees and subscribe to their status.
impl RepositoryMonitor {
    /// Open the checkout identified by `git_dir` from [`Outcome::other_worktrees`],
    /// [`Self::other_worktrees()`] or [`Self::layout()`], using this project's opening policy and namespace.
    /// An unknown or removed registration, or an inaccessible linked checkout, returns an error.
    pub fn open_worktree(&self, git_dir: &Path) -> Result<Repository> {
        let Some(checkout) = self.monitored_worktree(git_dir) else {
            bail!(validation(format!(
                "unknown monitored Git directory {}",
                git_dir.display()
            )));
        };
        let layout = &checkout.layout;
        let primary = self
            .layout
            .reopen(&self.status.open_options, self.status.namespace.as_ref())?;
        if same_path(git_dir, &self.layout.git_dir, self.ignore_case) {
            return Ok(primary);
        }
        let mut repo = if same_path(&layout.git_dir, &self.layout.common_dir, self.ignore_case) {
            primary.main_repo()?
        } else {
            crate::worktree::Proxy::new(&primary, &layout.git_dir).into_repo()?
        };
        repo.refs.namespace.clone_from(&self.status.namespace);
        Ok(repo)
    }
    /// Subscribe to status invalidations for `repo` and start with an empty status cache.
    ///
    /// After a successful [`refresh()`](WorktreeStatusHandle::refresh), the handle's
    /// [`snapshot()`](WorktreeStatusHandle::snapshot) can contain:
    ///
    /// * Staged changes between the `HEAD` tree and the index.
    /// * Unstaged changes between the index and tracked files in the working tree.
    /// * Untracked paths, collapsed into directories where possible by default. Ignored paths are not listed.
    /// * Submodule changes at their gitlink paths, such as a different checked-out commit or local
    ///   modifications, depending on the [submodule policy](monitor::Options::submodules).
    /// * [Errors for individual worktree entries](monitor::Snapshot::entry_errors) alongside readable changes.
    ///
    /// Each handle owns one worktree's status baseline. Any number can coexist,
    /// including handles with different `options` or reference namespaces for the same checkout.
    /// Call [`Self::service()`] to deliver repository notifications to every live handle. Pass the
    /// handles to [`Self::service_with_status()`] to include nested submodule notifications in
    /// the project outcome. Dropping a handle releases its cache. For a checkout with gitlinks
    /// the project continues servicing the last released handle's submodule watches until
    /// another handle takes them over or the checkout leaves coverage.
    ///
    /// If the checkout disappears or moves, its handle [closes](WorktreeStatusHandle::is_closed)
    /// permanently. Once the checkout is available again, reopen it and call this method again.
    /// For the primary checkout, see [`Self::is_primary_missing()`] and [`Outcome::primary`].
    ///
    /// [Metadata](super::Options::metadata) must be enabled. Additional checkouts must be included
    /// in [all-worktree monitoring](super::Options::all_worktrees). Use
    /// [checkout coverage](super::Options::worktree_coverage) to receive changes to files in the working tree.
    pub fn worktree_status(&self, repo: &Repository, options: monitor::Options) -> Result<WorktreeStatusHandle> {
        if !self.options.metadata {
            bail!(validation(
                "status monitoring requires repository metadata notifications"
            ));
        }
        let layout = Layout::for_options(repo, &self.options)?;
        if !same_path(&layout.common_dir, &self.layout.common_dir, self.ignore_case) {
            bail!(validation("status worktree must share the monitor's common directory"));
        }
        let primary = same_path(&layout.git_dir, &self.layout.git_dir, self.ignore_case);
        if primary && self.primary_missing {
            bail!(validation("the monitored Git directory is missing"));
        }
        if !(primary || self.all_worktrees_enabled() && self.includes_worktree(&layout.git_dir)) {
            bail!(validation(
                "status worktree must be included in all-worktree monitoring"
            ));
        }
        let checkout = self.monitored_worktree(&layout.git_dir);
        if checkout.is_some_and(|known| !known.layout.same_target(&layout)) {
            bail!(validation(
                "status repository must use the monitored checkout and index"
            ));
        }
        let covered = layout.worktree.is_some() && self.covers_worktree(&layout.git_dir);
        let subscription = OwnShared::new(Subscription {
            retained: OwnShared::downgrade(&self.status.retained),
            open_options: repo.open_options().clone_with_trust(),
            namespace: repo.namespace().cloned(),
            layout: OwnShared::new(layout),
            tracked_paths: checkout
                .map(|checkout| checkout.tracked_paths.clone())
                .unwrap_or_default(),
            pending: Mutable::new(Some(Pending {
                changes: Changes::default(),
                coverage: self.root_coverage_status(),
                coverage_changed: false,
                covered,
            })),
            #[cfg(feature = "async-notify")]
            wake: self.wake.clone(),
        });
        let retained = lock(&self.status.retained).remove(&subscription.layout.git_dir);
        let mut handles = lock(&self.status.handles);
        handles.retain(|handle| handle.strong_count() != 0);
        handles.push(OwnShared::downgrade(&subscription));
        let mut handle = WorktreeStatusHandle::new(options, self.options(), subscription);
        if covered
            && let Some(retained) = retained
            && retained.subscription.state().is_some()
            && retained.subscription.layout.same_target(handle.layout())
        {
            handle.watches = retained.watches;
        }
        Ok(handle)
    }
}

/// Process repository and status notifications together and inspect their combined coverage.
impl RepositoryMonitor {
    /// Service the repository monitor and any number of worktree status `handles` in one call.
    ///
    /// Calls [`Self::service()`] with `now` and `opener`, then passes its outcome and `handles`
    /// to [`Self::service_status_handles()`] and returns the combined outcome.
    pub fn service_with_status<'a>(
        &mut self,
        now: Instant,
        opener: impl FnMut() -> Result<Repository>,
        handles: impl IntoIterator<Item = &'a mut WorktreeStatusHandle>,
    ) -> Outcome {
        let mut outcome = self.service(now, opener);
        self.service_status_handles(now, &mut outcome, handles);
        outcome
    }

    /// Process pending notifications for the worktree status `handles` and extend the `outcome`
    /// returned by [`Self::service()`] without servicing the repository again.
    ///
    /// Both this method and [`Self::service_with_status()`] accept any number of handles.
    /// `service_with_status()` starts a new service pass and returns a combined outcome. This method
    /// continues an existing pass, so the application can select `handles` based on the worktree
    /// changes already reported in [`Outcome::other_worktrees`].
    ///
    /// `service()` already reports checkout changes in `outcome` and queues them for each affected
    /// handle. Each handle due at `now` uses those changes to mark what needs recomputing on its
    /// next [`refresh()`](WorktreeStatusHandle::refresh). This call does not recompute status.
    ///
    /// A handle may also watch submodules in its checkout. Changes from those watches are added
    /// to `outcome` at the submodule's path in the checkout, alongside any errors and statistics.
    /// Closed handles and handles from another monitor are skipped. All other `handles` contribute
    /// to [`Outcome::coverage`], even if they have no pending notifications.
    ///
    /// [`Self::next_timeout_with_status()`] gives the maximum wait before the next service pass.
    /// For a separate outcome for a single checkout, [`WorktreeStatusHandle::service()`] processes
    /// that handle's notifications without servicing the repository monitor.
    #[cfg_attr(
        feature = "async-notify",
        doc = "Use [super::AsyncRepositoryMonitor::with_blocking()] to service the monitor and handles on the same worker."
    )]
    pub fn service_status_handles<'a>(
        &self,
        now: Instant,
        outcome: &mut Outcome,
        handles: impl IntoIterator<Item = &'a mut WorktreeStatusHandle>,
    ) {
        for handle in handles {
            if !self.owns_status(handle) {
                continue;
            }
            let coverage = if handle.next_service_timeout(now) == Some(Duration::ZERO) {
                let local = handle.service_inner(now, false);
                outcome.errors.extend(local.errors);
                outcome.statistics.merge(local.statistics);
                if !local.changes.is_empty() {
                    outcome.merge_checkout(self, handle.layout(), local.changes);
                }
                local.coverage
            } else {
                handle.coverage_status()
            };
            outcome.coverage = outcome.coverage.combine(coverage);
        }
    }

    /// Return the current coverage of this monitor and the supplied `handles` without servicing them.
    ///
    /// [`Outcome::coverage`] records coverage at the end of a service call. A subsequent
    /// [`refresh()`](WorktreeStatusHandle::refresh) can add or remove submodule watches without
    /// updating that outcome. This method reflects those changes before the next service call.
    pub fn coverage_with_status<'a>(
        &self,
        handles: impl IntoIterator<Item = &'a WorktreeStatusHandle>,
    ) -> CoverageStatus {
        handles
            .into_iter()
            .filter(|handle| self.owns_status(handle))
            .fold(self.coverage_status(), |coverage, handle| {
                coverage.combine(handle.coverage_status())
            })
    }
}

/// Wait for notification service across the repository and its status handles.
impl RepositoryMonitor {
    /// Maximum wait from `now` until this monitor or any of `handles` needs notification service.
    ///
    /// This includes watch repairs but excludes snapshot refreshes and their retries. For each
    /// visible checkout, also take the minimum with [`WorktreeStatusHandle::next_timeout()`].
    /// See the [event loop](crate::status::monitor#event-loop) for an example.
    pub fn next_timeout_with_status<'a>(
        &self,
        now: Instant,
        handles: impl IntoIterator<Item = &'a WorktreeStatusHandle>,
    ) -> Option<Duration> {
        self.next_timeout(now)
            .into_iter()
            .chain(self.status_timeout(now, handles))
            .min()
    }

    /// Wait until the repository or one of `handles` needs notification service.
    ///
    /// This waits for filesystem events and service deadlines, including watch repairs. It does
    /// **not** wait for snapshot refreshes. For example, if a scan fails because the index is
    /// temporarily unreadable, the handle schedules a retry. If no events arrive and no watch
    /// maintenance is due, this future can stay pending indefinitely, even after the retry is due.
    ///
    /// For an always-visible checkout, also wait on [`WorktreeStatusHandle::ready_async()`].
    /// For an on-demand view, include that wait only while the snapshot is wanted. Otherwise
    /// an unrefreshed handle could keep waking a hidden view. For one open handle with worktree
    /// monitoring enabled, the wait between service passes can look like this:
    ///
    /// ```no_run
    /// # async fn wait(project: &gix::notify::RepositoryMonitor, status: &gix::status::WorktreeStatusHandle,
    /// #     visible: bool, view_changed: impl std::future::Future<Output = ()>) {
    /// tokio::select! {
    ///     _ = project.ready_with_status_async([status]) => {},
    ///     _ = status.ready_async(), if visible => {},
    ///     _ = view_changed => {}, // e.g. the user opens or closes the status view
    /// }
    /// # }
    /// ```
    ///
    /// Neither wait consumes events. After waking, service notifications, replace closed handles,
    /// then check [`WorktreeStatusHandle::refresh_due()`] for visible views before waiting again.
    /// See the [event loop](crate::status::monitor#event-loop) for the corresponding blocking loop.
    #[cfg(feature = "async-notify")]
    pub async fn ready_with_status_async<'a>(&self, handles: impl IntoIterator<Item = &'a WorktreeStatusHandle>) {
        let handles: Vec<_> = handles.into_iter().filter(|handle| self.owns_status(handle)).collect();
        self.ready_with_deadline(|now| handles.iter().filter_map(|handle| handle.service_deadline(now)).min())
            .await;
    }

    fn status_timeout<'a>(
        &self,
        now: Instant,
        handles: impl IntoIterator<Item = &'a WorktreeStatusHandle>,
    ) -> Option<Duration> {
        handles
            .into_iter()
            .filter(|handle| self.owns_status(handle))
            .filter_map(|handle| handle.next_service_timeout(now))
            .min()
    }

    pub(crate) fn owns_status(&self, handle: &WorktreeStatusHandle) -> bool {
        WeakShared::ptr_eq(
            &handle.subscription.retained,
            &OwnShared::downgrade(&self.status.retained),
        ) && !handle.is_closed()
    }
}

// Keep submodule watches active after their last status handle is dropped.
impl RepositoryMonitor {
    pub(super) fn retained_deadline(&self, now: Instant) -> Option<Instant> {
        lock(&self.status.retained)
            .values()
            .filter_map(|entry| {
                if entry
                    .subscription
                    .state()
                    .is_none_or(|state| !state.covered || state.coverage_changed || state.has_changes)
                {
                    Some(now)
                } else {
                    entry
                        .rediscovery
                        .deadline()
                        .into_iter()
                        .chain(entry.watches.deadline(now))
                        .min()
                }
            })
            .min()
    }

    pub(super) fn rescan_retained(&self, now: Instant) {
        for entry in lock(&self.status.retained).values_mut() {
            entry.watches.rescan();
            entry.rediscovery = match entry.rediscovery {
                Rediscovery::Recovering(_) => Rediscovery::Recovering(now),
                _ => Rediscovery::Scheduled(now),
            };
        }
    }

    pub(super) fn retained_coverage(&self, root: CoverageStatus) -> CoverageStatus {
        lock(&self.status.retained).values().fold(root, |coverage, entry| {
            let discovery = match entry.rediscovery {
                Rediscovery::Recovering(at) => CoverageStatus::Recovering { retry_at: Some(at) },
                Rediscovery::Scheduled(_) => CoverageStatus::Updating,
                Rediscovery::Current => CoverageStatus::Inactive,
            };
            entry.watches.coverage(coverage.combine(discovery))
        })
    }

    pub(super) fn service_retained(&mut self, now: Instant, outcome: &mut Outcome) {
        // Reopening can invoke user callbacks. Other workers must be free to return their watches.
        let mut retained = std::mem::take(&mut *lock(&self.status.retained));
        if retained.is_empty() {
            return;
        }
        retained.retain(|_, entry| {
            let Some((changes, state)) = entry.subscription.take_changes() else {
                return false;
            };
            if !state.covered {
                return false;
            }
            let (mut local, topology_changed) = entry.watches.service(now, &entry.options);
            if matches!(entry.rediscovery, Rediscovery::Current)
                && (topology_changed || entry.watches.work_for(&changes) != monitor::submodules::Work::Current)
            {
                entry.rediscovery = Rediscovery::Scheduled(now);
            }
            if entry.rediscovery.deadline().is_some_and(|deadline| deadline <= now) {
                let subscription = &entry.subscription;
                match subscription
                    .layout
                    .reopen(&subscription.open_options, subscription.namespace.as_ref())
                    .and_then(|repo| {
                        entry
                            .watches
                            .reconcile(&repo, entry.options.submodules, &self.options, subscription, &|| false)
                    }) {
                    Ok(()) => {
                        if matches!(entry.rediscovery, Rediscovery::Recovering(_)) {
                            local.changes.worktree = Some(Scope::All);
                        }
                        entry.rediscovery = Rediscovery::Current;
                    }
                    Err(err) => {
                        local.changes.worktree = Some(Scope::All);
                        local.errors.push(err);
                        entry.rediscovery = Rediscovery::Recovering(now + self.options.retry_interval);
                    }
                }
            }
            if !local.changes.is_empty() {
                outcome.merge_checkout(self, &entry.subscription.layout, local.changes);
            }
            outcome.errors.extend(local.errors);
            outcome.statistics.merge(local.statistics);
            entry.watches.has_gitlinks() || entry.rediscovery.deadline().is_some()
        });
        if !self.options.worktree_batch_interval.is_zero() {
            let handles = lock(&self.status.handles);
            let ignore_case = self.ignore_case;
            // Status subscribers received the earlier outcome, and retained watches may still need to reconcile.
            let needs_batch = |git_dir: &Path, batch: &Changes| {
                !batch.is_empty()
                    && (retained
                        .get(git_dir)
                        .is_some_and(|entry| entry.watches.work_for(batch) != monitor::submodules::Work::Current)
                        || handles.iter().filter_map(WeakShared::upgrade).any(|handle| {
                            same_path(&handle.layout.git_dir, git_dir, ignore_case)
                                && retained
                                    .get(&handle.layout.git_dir)
                                    .is_none_or(|entry| !OwnShared::ptr_eq(&entry.subscription, &handle))
                                && handle.state().is_some()
                        }))
            };
            if outcome.changes.worktree == Some(Scope::All)
                && !needs_batch(&self.layout.git_dir, &self.pending_worktree.batch)
            {
                self.pending_worktree.discard_batch();
            }
            for entry in &outcome.other_worktrees {
                if matches!(&entry.kind, WorktreeChange::Changed(changes) if changes.worktree == Some(Scope::All))
                    && let Some(checkout) = self.other_worktrees.get_mut(&entry.git_dir)
                    && !needs_batch(&entry.git_dir, &checkout.pending_worktree.batch)
                {
                    checkout.pending_worktree.discard_batch();
                }
            }
        }
        let mut returned = lock(&self.status.retained);
        retained.append(&mut returned);
        *returned = retained;
    }
}

// Route project invalidations to subscriptions that still match a monitored checkout.
impl RepositoryMonitor {
    fn monitored_worktree(&self, git_dir: &Path) -> Option<&Self> {
        if same_path(git_dir, &self.layout.git_dir, self.ignore_case) {
            Some(self)
        } else {
            self.other_worktrees.get(git_dir)
        }
    }

    pub(super) fn publish_status(&self, out: &Outcome) {
        let retired_primary = match &out.primary {
            Some(super::PrimaryChange::Missing) => Some(&self.layout.git_dir),
            Some(super::PrimaryChange::Relocated { previous_git_dir }) => Some(previous_git_dir),
            _ => None,
        };
        lock(&self.status.handles).retain(|weak| {
            let Some(handle) = weak.upgrade() else { return false };
            let git_dir = &handle.layout.git_dir;
            let mut closed = retired_primary.is_some_and(|old| same_path(old, git_dir, self.ignore_case));
            let primary = same_path(git_dir, &self.layout.git_dir, self.ignore_case);
            let mut changes = status_changes(if primary {
                out.changes.clone()
            } else {
                // Shared metadata can affect every checkout. The primary's index and paths are private.
                Changes {
                    index: false,
                    worktree: None,
                    ..out.changes
                }
            });
            if !primary {
                closed |= !self.all_worktrees_enabled() || !self.includes_worktree(git_dir);
                for other in out
                    .other_worktrees
                    .iter()
                    .filter(|other| same_path(&other.git_dir, git_dir, self.ignore_case))
                {
                    match &other.kind {
                        WorktreeChange::Changed(other) => {
                            changes.merge_with_options(status_changes(other.clone()), &self.options);
                        }
                        WorktreeChange::Added => changes.layout = true,
                        WorktreeChange::Moved { .. } | WorktreeChange::Removed => closed = true,
                    }
                }
            }
            if closed
                || self
                    .monitored_worktree(git_dir)
                    .is_some_and(|known| !known.layout.same_target(&handle.layout))
            {
                handle.close();
                return false;
            }
            let covered = handle.layout.worktree.is_some() && self.covers_worktree(git_dir);
            handle.publish(changes, out.coverage, covered, &self.options);
            true
        });
    }
}

fn status_changes(mut changes: Changes) -> Changes {
    changes.operations = false;
    // A later path in the queue must not narrow an unscoped rule change.
    if changes.worktree.is_none() && (changes.ignores || changes.attributes) {
        changes.worktree = Some(Scope::All);
    }
    changes
}

impl Outcome {
    fn merge_checkout(&mut self, project: &RepositoryMonitor, layout: &Layout, changes: Changes) {
        let matches = |git_dir: &Path| same_path(git_dir, &layout.git_dir, project.ignore_case);
        let target = if matches(&project.layout.git_dir) {
            &mut self.changes
        } else if let Some(other) = self.other_worktrees.iter_mut().find(|other| matches(&other.git_dir)) {
            let WorktreeChange::Changed(existing) = &mut other.kind else {
                return;
            };
            existing
        } else {
            self.other_worktrees
                .extend(layout.worktree_change(WorktreeChange::Changed(changes)));
            return;
        };
        target.merge_with_options(changes, &project.options);
        if let Some(Scope::Paths(paths)) = &mut target.worktree {
            paths.sort_by(|a, b| a.path.cmp(&b.path));
        }
    }
}

/// Keep the checkout selected during discovery. A gitfile can point to a `.git` directory
/// whose parent is a different checkout, even when reopening it infers a worktree.
pub(crate) fn reopen_worktree(
    git_dir: &Path,
    worktree: Option<&Path>,
    options: &crate::open::Options,
) -> Result<Repository> {
    let mut repo = crate::open_opts(git_dir, options.clone_with_trust().open_path_as_is(true))?;
    if repo.workdir() != worktree {
        repo.set_workdir(worktree.map(Path::to_owned))?;
    }
    Ok(repo)
}

impl Layout {
    fn reopen(&self, options: &crate::open::Options, namespace: Option<&gix_ref::Namespace>) -> Result<Repository> {
        let mut repo = reopen_worktree(&self.git_dir, self.worktree.as_deref(), options)?;
        repo.refs.namespace = namespace.cloned();
        Ok(repo)
    }

    /// Compare the layout's selected paths with `repo` without resolving unrelated watch dependencies.
    pub(crate) fn matches_repository(&self, repo: &Repository) -> Result<bool> {
        let filesystem = repo.config.fs_capabilities(None)?;
        let absolute = |path: &Path| super::absolute_path(path, repo.current_dir(), filesystem.precompose_unicode);
        Ok(self.git_dir == absolute(repo.git_dir())?
            && self.common_dir == absolute(repo.common_dir())?
            && self.worktree == repo.workdir().map(absolute).transpose()?
            && self.index == absolute(&repo.index_path())?)
    }

    pub(crate) fn same_target(&self, other: &Self) -> bool {
        self.git_dir == other.git_dir
            && self.common_dir == other.common_dir
            && self.worktree == other.worktree
            && self.index == other.index
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        bstr::ByteSlice,
        notify::{PathChange, plumbing},
    };
    use std::time::Instant;

    fn open(path: &Path) -> Result<Repository> {
        crate::open_opts(path, crate::open::Options::isolated())
    }

    fn paths(path: &str) -> Option<Scope> {
        Some(Scope::Paths(vec![PathChange {
            path: path.into(),
            kind: plumbing::EventKind::Any,
            path_kind: plumbing::PathKind::Any,
        }]))
    }

    #[test]
    fn retained_full_invalidation_consumes_only_batches_that_need_no_follow_up() -> gix_error::TestResult {
        let fixture = gix_testtools::scripted_fixture_read_only("make_status_monitor_submodules.sh")?;
        let repo = open(&fixture.join("root"))?;
        let interval = Duration::from_millis(60);
        for (keep_handle, path, preserve_batch) in [
            (false, "unrelated", false),
            (true, "unrelated", true),
            (false, "outer", true),
        ] {
            let mut project = repo.monitor(super::super::Options {
                worktree_batch_interval: interval,
                ..Default::default()
            })?;
            let _active_handle = keep_handle
                .then(|| -> Result<_> {
                    let mut handle = project.worktree_status(&repo, Default::default())?;
                    handle.refresh(&repo, || false)?;
                    Ok(handle)
                })
                .transpose()?;
            let mut handle = project.worktree_status(&repo, Default::default())?;
            handle.refresh(&repo, || false)?;
            drop(handle);

            let now = Instant::now();
            lock(&project.status.retained)
                .get_mut(&project.layout.git_dir)
                .expect("the dropped handle returned its submodule watches")
                .rediscovery = Rediscovery::Recovering(now);
            let deadline = now + interval;
            let edit = Changes::worktree_paths([path]);
            project.pending_worktree.add(edit.clone(), &project.options);
            assert_eq!(project.take_changes(now), edit, "the first edit opens the window");
            project.pending_worktree.add(edit.clone(), &project.options);
            let mut outcome = Outcome::default();
            project.service_retained(now, &mut outcome);
            assert!(
                outcome.errors.is_empty(),
                "submodule rediscovery succeeds: {:?}",
                outcome.errors
            );
            assert_eq!(
                outcome.changes.worktree,
                Some(Scope::All),
                "recovery covers the whole checkout"
            );
            assert_eq!(
                project.pending_worktree.batch_until,
                Some(deadline),
                "the original window stays in place"
            );
            assert_eq!(
                project.take_changes(deadline),
                if preserve_batch { edit } else { Changes::default() },
                "a live handle or retained submodule discovery can still need the trailing batch"
            );
        }
        Ok(())
    }

    #[test]
    fn returned_watches_keep_unchecked_submodule_rules_after_service() -> gix_error::TestResult {
        for from_head in [false, true] {
            let fixture = gix_testtools::scripted_fixture_writable("make_status_monitor_submodules.sh")?;
            let root = fixture.path().join("root");
            let original = open(&root)?.head_id()?.to_string();
            gix_testtools::git(&root, "config --file .gitmodules submodule.outer.ignore all")?;
            gix_testtools::git(&root, "commit -qm ignore -- .gitmodules")?;
            std::fs::remove_file(root.join(".gitmodules"))?;
            if from_head {
                gix_testtools::git(&root, "update-index --force-remove -- .gitmodules")?;
            }
            let repo = open(&root)?;
            let mut project = repo.monitor(Default::default())?;
            let mut handle = project.worktree_status(&repo, Default::default())?;
            handle.refresh(&repo, || false)?;
            assert!(
                !handle.watches.has_children(),
                "the original rules ignore the submodule"
            );
            if from_head {
                gix_testtools::git(&root, &format!("update-ref HEAD {original}"))?;
            } else {
                gix_testtools::git(&root, &format!("reset -q {original} -- .gitmodules"))?;
            }
            project.publish_status(&Outcome {
                changes: Changes {
                    references: from_head,
                    index: !from_head,
                    ..Default::default()
                },
                ..Default::default()
            });
            let now = Instant::now();
            handle.service(now);
            drop(handle);
            let mut out = Outcome::default();
            project.service_retained(Instant::now(), &mut out);
            assert!(out.errors.is_empty(), "rediscovery succeeds: {:?}", out.errors);
            assert!(
                lock(&project.status.retained)[&project.layout.git_dir]
                    .watches
                    .has_children(),
                "draining notifications before drop still installs watches for the changed rules (HEAD={from_head})"
            );
        }
        Ok(())
    }

    #[test]
    fn returned_watches_keep_the_checkouts_opening_policy_until_coverage_ends() -> gix_error::TestResult {
        let fixture = gix_testtools::scripted_fixture_read_only("make_status_monitor_submodules.sh")?;
        let root = fixture.join("root");
        let repo = open(&root)?;
        let mut project = repo.monitor(Default::default())?;
        let ignored = crate::open_opts(
            &root,
            crate::open::Options::isolated().config_overrides(["diff.ignoreSubmodules=all"]),
        )?;
        let mut handle = project.worktree_status(&ignored, Default::default())?;
        handle.refresh(&ignored, || false)?;
        project.publish_status(&Outcome {
            changes: Changes {
                configuration: true,
                ..Default::default()
            },
            ..Default::default()
        });
        drop(handle);
        let now = Instant::now();
        assert_eq!(
            project.retained_deadline(now),
            Some(now),
            "queued configuration survives handoff"
        );
        let mut out = Outcome::default();
        project.service_retained(now, &mut out);
        assert!(out.errors.is_empty(), "rediscovery succeeds: {:?}", out.errors);
        assert!(
            !lock(&project.status.retained)[&project.layout.git_dir]
                .watches
                .has_children(),
            "rediscovery honors the caller's configuration override"
        );
        let mut handle = project.worktree_status(&repo, Default::default())?;
        assert!(
            lock(&project.status.retained).is_empty(),
            "the handle takes over the watches"
        );
        handle.refresh(&repo, || false)?;
        handle.set_options(monitor::Options {
            submodules_per_service: 1,
            ..*handle.options()
        });
        drop(handle);
        let now = Instant::now();
        project.service_retained(now, &mut out);
        assert_eq!(
            project.retained_deadline(now),
            Some(now),
            "the dropped handle's one-child budget leaves the second submodule due"
        );
        project.update_checkout_filter(Some(Vec::new()))?;
        project.service(Instant::now(), || open(&root));
        assert!(
            lock(&project.status.retained).is_empty(),
            "uncovered checkouts release their watches"
        );
        Ok(())
    }

    #[test]
    fn selected_status_routes_only_its_checkout_scopes_and_releases_removed_targets() -> gix_error::TestResult {
        let fixture = gix_testtools::scripted_fixture_read_only("make_notify_worktrees.sh")?;
        let main = open(&fixture.join("main"))?;
        let selected = open(&fixture.join("linked-a"))?;
        let foreign = open(&fixture.join("linked-b"))?;
        let project = main.monitor(super::super::Options {
            all_worktrees: true,
            ..Default::default()
        })?;
        let mut monitor = project.worktree_status(&selected, Default::default())?;
        let sibling = project.worktree_status(&foreign, Default::default())?;
        monitor.refresh(&selected, || false)?;
        let make_other = |repo: &Repository, kind| {
            Layout::from_repository(repo)
                .expect("the fixture has a valid layout")
                .worktree_change(kind)
                .expect("linked fixtures have checkouts")
        };
        let changed_path = |repo, path| {
            make_other(
                repo,
                WorktreeChange::Changed(Changes {
                    worktree: paths(path),
                    ..Default::default()
                }),
            )
        };
        project.publish_status(&Outcome {
            changes: Changes {
                worktree: paths("old-primary-path"),
                index: true,
                ..Default::default()
            },
            other_worktrees: vec![changed_path(&foreign, "foreign-path")],
            ..Default::default()
        });
        assert!(
            !monitor.needs_refresh(),
            "coordinator and foreign relative paths cannot be relabeled for selected status"
        );
        for path in ["selected-path", "another-path"] {
            project.publish_status(&Outcome {
                other_worktrees: vec![changed_path(&selected, path)],
                ..Default::default()
            });
        }
        let Some(Scope::Paths(delivered)) = monitor.service(Instant::now()).changes.worktree else {
            panic!("matching paths retain their checkout-relative scope");
        };
        assert_eq!(
            delivered.iter().map(|event| event.path.as_bstr()).collect::<Vec<_>>(),
            ["another-path", "selected-path"],
            "only matching checkout paths are delivered, sorted across project outcomes"
        );
        let mut primary = project.worktree_status(&main, Default::default())?;
        project.publish_status(&Outcome {
            changes: Changes {
                ignores: true,
                ..Default::default()
            },
            other_worktrees: vec![changed_path(&selected, "selected-path")],
            ..Default::default()
        });
        project.publish_status(&Outcome {
            changes: Changes {
                worktree: paths("primary-path"),
                ..Default::default()
            },
            ..Default::default()
        });
        for handle in [&mut primary, &mut monitor] {
            assert_eq!(
                handle.service(Instant::now()).changes.worktree,
                Some(Scope::All),
                "checkout paths in the same or a later outcome preserve a shared rule change's full scope"
            );
        }
        project.publish_status(&Outcome {
            other_worktrees: vec![changed_path(&selected, "queued")],
            ..Default::default()
        });
        let now = Instant::now();
        let foreign_project = main.monitor(Default::default())?;
        let mut current = Outcome::default();
        foreign_project.service_status_handles(now, &mut current, [&mut monitor]);
        assert_eq!(
            monitor.next_service_timeout(now),
            Some(Duration::ZERO),
            "another project cannot drain this inbox"
        );
        project.service_status_handles(now, &mut current, [&mut monitor]);
        assert!(
            current.changes.is_empty() && current.other_worktrees.is_empty(),
            "an earlier project outcome is not republished"
        );
        assert!(
            monitor.needs_refresh(),
            "the checkout still owes its consumer a snapshot"
        );
        monitor.refresh(&selected, || false)?;
        project.publish_status(&crate::notify::Outcome {
            other_worktrees: vec![make_other(&selected, WorktreeChange::Removed)],
            ..Default::default()
        });
        assert!(
            monitor.is_closed() && monitor.snapshot().is_none(),
            "removing the selected checkout releases status state"
        );
        assert_eq!(
            monitor.next_timeout(Instant::now()),
            monitor.next_service_timeout(Instant::now()),
            "a removed target has no pending status deadline"
        );
        assert_eq!(
            project.layout().git_dir,
            main.git_dir().canonicalize()?,
            "target lifecycle leaves the project coordinator intact"
        );
        assert!(
            !sibling.is_closed(),
            "retiring one checkout leaves its sibling subscribed"
        );
        let weak = lock(&project.status.handles)[0].clone();
        drop(sibling);
        assert!(
            weak.upgrade().is_none(),
            "the project retains no status state after the handle is dropped"
        );
        Ok(())
    }
}
