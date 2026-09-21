use std::{future::Future, time::Instant};

use super::WorktreeStatusHandle;
use crate::{
    Result,
    error::{ResultExt, message},
    notify::{Outcome, WorkerOwned},
};

/// Process and release the status handle on Tokio blocking workers.
impl WorktreeStatusHandle {
    /// Process this monitor on a Tokio blocking worker and return it with the owned result.
    ///
    /// Use this for demand-driven [`refresh()`](Self::refresh) or to [`service()`](Self::service) submodules.
    /// Returning a `Result` from `process` retains the monitor on a recoverable processing failure.
    /// Cancellation or a panic leaves native work and teardown on workers; an unclaimed result is
    /// also dropped there. Requires Tokio context and `async-notify`.
    pub fn process_async<T: Send + 'static>(
        mut self,
        process: impl FnOnce(&mut Self) -> T + Send + 'static,
    ) -> impl Future<Output = Result<(Self, T)>> {
        let runtime = tokio::runtime::Handle::current();
        let task = tokio::task::spawn_blocking(move || {
            let processed = process(&mut self);
            WorkerOwned::new((self, processed), runtime)
        });
        async move {
            Ok(task
                .await
                .or_raise(|| message("processing monitored status"))?
                .into_inner())
        }
    }

    /// Service this checkout and its submodule notifications on a Tokio blocking worker and return the complete outcome.
    ///
    /// The snapshot remains unchanged until [`refresh()`](Self::refresh) runs.
    /// [`service_async_with()`](Self::service_async_with) allows a refresh on the same worker.
    pub fn service_async(self, now: Instant) -> impl Future<Output = Result<(Self, Outcome)>> {
        self.service_async_with(now, |_, outcome| outcome)
    }

    /// Service and process the full outcome on one Tokio blocking worker.
    ///
    /// The `process` callback receives the outcome, which can contain both [changes](Outcome::changes)
    /// and [errors](Outcome::errors). Its return value replaces the outcome in the reply. If `process`
    /// refreshes status, [`coverage_status()`](Self::coverage_status) reflects any resulting changes
    /// to the watches. Cancellation follows [`process_async()`](Self::process_async).
    pub fn service_async_with<T: Send + 'static>(
        self,
        now: Instant,
        process: impl FnOnce(&mut Self, Outcome) -> T + Send + 'static,
    ) -> impl Future<Output = Result<(Self, T)>> {
        self.process_async(move |monitor| {
            let outcome = monitor.service(now);
            process(monitor, outcome)
        })
    }

    /// Release the status cache and return its submodule watches to the project on a Tokio blocking worker.
    /// Cancelling this operation still leaves native teardown owned by the worker.
    pub fn shutdown_async(self) -> impl Future<Output = Result<()>> {
        let task = tokio::task::spawn_blocking(move || drop(self));
        async move { task.await.or_raise(|| message("shutting down monitored status")) }
    }
}

/// Wait for notifications with or without pending snapshot refreshes.
impl WorktreeStatusHandle {
    /// Wait until this handle has notifications to process or a status refresh is due.
    ///
    /// The wait ends when the repository monitor delivers changes for this worktree, a submodule
    /// watch needs attention, or the handle closes. With worktree monitoring enabled, it also ends
    /// when a refresh is due, including when the delay after a failed refresh expires.
    ///
    /// This method only waits. [`service_async()`](Self::service_async) processes notifications,
    /// and [`refresh()`](Self::refresh) updates the cached snapshot. Waiting again without doing
    /// the pending work can return immediately. Cancelling the wait leaves that work pending.
    ///
    /// This handle does not collect native events for the repository itself. If one task drives both,
    /// [wait for repository service as well](crate::notify::RepositoryMonitor::ready_with_status_async).
    pub async fn ready_async(&self) {
        self.wait(true).await;
    }

    /// Like [`ready_async()`](Self::ready_async), but a pending status refresh alone does not end the wait.
    ///
    /// For example, while a status view is hidden, the application can continue processing
    /// notifications without repeatedly waking to refresh a snapshot it does not need.
    pub async fn ready_service_async(&self) {
        self.wait(false).await;
    }

    async fn wait(&self, include_refresh: bool) {
        loop {
            let notified = self.subscription.wake.notified();
            let now = Instant::now();
            let Some(state) = self.subscription.state() else { return };
            let deadline = self.deadline(now, &state, include_refresh);
            if deadline.is_some_and(|deadline| deadline <= now) {
                return;
            }
            match deadline {
                Some(deadline) => tokio::select! {
                    _ = notified => {},
                    _ = tokio::time::sleep_until(deadline.into()) => return,
                },
                None => notified.await,
            }
        }
    }
}
