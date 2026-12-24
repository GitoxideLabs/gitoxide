use std::time::Instant;

use gix_error::{ErrorExt, bail, message};

use super::{Options, Refresh, Subscriptions, WorktreeStatusHandle};
use crate::{
    Repository, Result,
    bstr::BString,
    notify::{Changes, Outcome, RepositoryMonitor},
};

/// A checkout within one repository monitor. Registration IDs survive a checkout move.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum CheckoutId {
    /// The checkout that started the monitor, which need not be the main worktree.
    Primary,
    /// Another checkout by [registration ID](crate::notify::Layout::worktree_id).
    /// `None` selects the main worktree when monitoring started in a linked checkout.
    Other(Option<BString>),
}

/// Which invalidations to apply in addition to the monitor's published notifications.
#[derive(Clone, Debug, Default)]
pub enum RefreshMode {
    /// Consume pending changes, respecting the handle's retry delay after a failed scan.
    #[default]
    Pending,
    /// Report known writes and attempt a refresh immediately, even during retry backoff.
    Scoped(Changes),
    /// Recompute the entire snapshot immediately without rebuilding native watches.
    Full,
}

impl Subscriptions {
    /// Pass these handles to [`RepositoryMonitor::next_timeout_with_status()`] so the wait
    /// includes submodule notifications for cached checkouts. Also wait for [`Self::next_retry()`]
    /// if the application retries failed status requests.
    pub fn handles(&self) -> impl Iterator<Item = &WorktreeStatusHandle> {
        self.handles.values()
    }

    /// [Service notifications](RepositoryMonitor::service_with_status) from `monitor` at `now`
    /// for all cached checkouts without computing status. Supply an `opener` that reopens the
    /// primary repository when needed.
    ///
    /// Call this even when no view is visible so the next request can account for edits made
    /// while hidden. Closed handles are retired; a later request for a moved or rediscovered
    /// checkout acquires a fresh baseline.
    pub fn service(
        &mut self,
        monitor: &mut RepositoryMonitor,
        now: Instant,
        opener: impl FnMut() -> Result<Repository>,
    ) -> Outcome {
        let outcome = monitor.service_with_status(now, opener, self.handles.values_mut());
        if outcome.primary.is_some() {
            self.retries.clear();
        }
        self.handles.retain(|id, handle| {
            let keep = monitor.owns_status(handle);
            if !keep {
                self.retries.remove(id);
            }
            keep
        });
        outcome
    }

    /// Drop the baseline for `checkout` and cancel its retry without changing notification coverage.
    /// Use this when closing a view. Keep the baseline if the view is only temporarily hidden.
    pub fn remove(&mut self, checkout: &CheckoutId) {
        self.handles.remove(checkout);
        self.retries.remove(checkout);
    }

    /// Schedule a timer for this earliest outstanding retry, if any, and update it after requests
    /// or notification service. This includes scan retries from handles as well as failures opening
    /// a checkout or resolving options before a handle exists. No file edit is needed to retry.
    pub fn next_retry(&self) -> Option<Instant> {
        self.retries.values().copied().min()
    }

    /// Consume each retry due at `now` once, without computing status. Unvisited entries remain scheduled.
    ///
    /// When the [retry timer](Self::next_retry) fires, send visible checkouts back through the
    /// application's normal status request handler. Consume hidden checkouts' wakeups too so they
    /// don't keep the timer ready. Request their status when they become visible again.
    ///
    /// ```
    /// use std::time::Instant;
    /// use gix::status::monitor::{Subscriptions, subscriptions::CheckoutId};
    ///
    /// fn on_retry_timer(
    ///     statuses: &mut Subscriptions,
    ///     is_visible: impl Fn(&CheckoutId) -> bool,
    ///     mut request_status: impl FnMut(CheckoutId),
    /// ) -> Option<Instant> {
    ///     for checkout in statuses.take_due_retries(Instant::now()) {
    ///         if is_visible(&checkout) {
    ///             request_status(checkout);
    ///         }
    ///     }
    ///     statuses.next_retry()
    /// }
    /// ```
    pub fn take_due_retries(&mut self, now: Instant) -> impl Iterator<Item = CheckoutId> + '_ {
        self.retries.extract_if(.., move |_, at| *at <= now).map(|(id, _)| id)
    }

    /// Schedule a retry for `checkout` at `until` without opening it. The `mode` determines
    /// which changes to record against the cached baseline.
    ///
    /// For example, during an editor's “Save All”, pass [`RefreshMode::Scoped`] after each file
    /// is written and set `until` to 100 ms after that write. Each call replaces the deadline
    /// but keeps earlier changes, so the editor can [retry](Self::take_due_retries) once after
    /// the burst instead of recomputing status after every file. The deadline doesn't prevent
    /// an explicit [`refresh()`](Self::refresh) before then.
    pub fn defer(&mut self, checkout: &CheckoutId, mode: RefreshMode, until: Instant) {
        self.invalidate(checkout, mode);
        self.retries.insert(checkout.clone(), until);
    }

    fn invalidate(&mut self, checkout: &CheckoutId, mode: RefreshMode) {
        if let Some(handle) = self.handles.get_mut(checkout) {
            match mode {
                RefreshMode::Pending => {}
                RefreshMode::Scoped(changes) => handle.invalidate_changes(&changes),
                RefreshMode::Full => handle.invalidate(),
            }
        }
    }

    /// Request a snapshot for `checkout` from `monitor`, creating its handle on first use.
    /// Set `mode` to [`RefreshMode::Pending`] when showing a view or [`RefreshMode::Full`] when
    /// the user requests a complete rescan. Return `true` from `should_interrupt` to cancel
    /// status collection.
    ///
    /// A successful request cancels any outstanding retry. Entry errors in a successful snapshot
    /// do not trigger retries.
    ///
    /// [`RepositoryMonitor::open_worktree()`] uses the opening policy and reference namespace
    /// of the repository that created the monitor. The `options` callback configures status
    /// collection after opening. To supply your own repository, use [`WorktreeStatusHandle::refresh()`].
    ///
    /// Only published notifications are visible. During a [batching window](crate::notify::Options::worktree_batch_interval),
    /// pass [known writes](RefreshMode::Scoped) to observe them without waiting for publication.
    /// Explicit writes stay pending even if reopening fails.
    ///
    /// ```no_run
    /// # use gix::status::monitor::{Subscriptions, subscriptions::{CheckoutId, RefreshMode}};
    /// # fn after_save(statuses: &mut Subscriptions, monitor: &gix::notify::RepositoryMonitor) -> gix::Result<()> {
    /// let writes = gix::notify::Changes::worktree_paths(["src/main.rs"]);
    /// let refresh = statuses.refresh(
    ///     monitor,
    ///     &CheckoutId::Primary,
    ///     RefreshMode::Scoped(writes),
    ///     |_| Ok(Default::default()),
    ///     || false,
    /// )?;
    /// # Ok(()) }
    /// ```
    pub fn refresh(
        &mut self,
        monitor: &RepositoryMonitor,
        checkout: &CheckoutId,
        mode: RefreshMode,
        options: impl FnOnce(&Repository) -> Result<Options>,
        should_interrupt: impl Fn() -> bool + Sync,
    ) -> Result<Refresh> {
        if self
            .handles
            .get(checkout)
            .is_some_and(|handle| !monitor.owns_status(handle))
        {
            self.remove(checkout);
        }
        if monitor.is_primary_missing() {
            self.remove(checkout);
            bail!(message("the primary Git directory is missing"));
        }
        if matches!(mode, RefreshMode::Pending)
            && let Some(failure) = self
                .handles
                .get(checkout)
                .and_then(WorktreeStatusHandle::refresh_failure)
            && failure.retry_at > Instant::now()
        {
            bail!(message!("{}", failure.message));
        }
        self.invalidate(checkout, mode);
        let result = (|| {
            let layout = match checkout {
                CheckoutId::Primary => monitor.layout(),
                CheckoutId::Other(id) => monitor
                    .worktree_by_id(id.as_ref().map(AsRef::as_ref))?
                    .filter(|layout| layout.git_dir != monitor.layout().git_dir)
                    .ok_or_else(|| message!("no additional monitored checkout with registration {id:?}").raise())?,
            };
            let repo = monitor.open_worktree(&layout.git_dir)?;
            let options = options(&repo)?;
            let handle = if let Some(handle) = self.handles.get_mut(checkout) {
                handle.set_options(options);
                handle
            } else {
                self.handles
                    .entry(checkout.clone())
                    .or_insert(monitor.worktree_status(&repo, options)?)
            };
            handle.refresh(&repo, should_interrupt)
        })();
        if result.is_err() {
            let now = Instant::now();
            let at = self
                .handles
                .get(checkout)
                .and_then(WorktreeStatusHandle::refresh_failure)
                .map(|failure| failure.retry_at)
                .filter(|at| *at > now)
                .unwrap_or_else(|| now + monitor.options().retry_interval);
            self.retries.insert(checkout.clone(), at);
        } else {
            self.retries.remove(checkout);
        }
        result
    }
}
