use std::{future::Future, time::Instant};

use super::{RepositoryMonitor, plumbing::WatchPool};
use crate::{
    Result,
    error::{ResultExt, message},
};

pub(crate) struct WorkerOwned<T: Send + 'static> {
    value: Option<T>,
    runtime: tokio::runtime::Handle,
}

impl<T: Send + 'static> WorkerOwned<T> {
    pub(crate) fn new(value: T, runtime: tokio::runtime::Handle) -> Self {
        Self {
            value: Some(value),
            runtime,
        }
    }

    pub(crate) fn into_inner(mut self) -> T {
        self.value
            .take()
            .expect("the worker-owned value can only be claimed once")
    }

    fn release(&mut self) -> Option<tokio::task::JoinHandle<()>> {
        self.value
            .take()
            .map(|value| self.runtime.spawn_blocking(move || drop(value)))
    }
}

impl<T: Send + 'static> Drop for WorkerOwned<T> {
    fn drop(&mut self) {
        // Both an idle owner and a completed, unclaimed reply can be dropped on the executor.
        self.release();
    }
}

/// A repository monitor and its application state, owned together between Tokio blocking calls.
///
/// With a synchronous [`RepositoryMonitor`], the caller can keep status handles or caches in local
/// variables and borrow them while processing notifications. A Tokio blocking task can outlive the
/// future awaiting it, so it cannot borrow those locals. [`Self::with_blocking()`] moves `S` and the
/// monitor to the worker together and returns them together, so the caller need not move the state
/// in and out of each callback. Use `()` if the worker needs no application state.
///
/// Use [`RepositoryMonitor::into_async()`] to create one. Dropping it, even while idle, schedules
/// teardown on the blocking pool. To wait for teardown, call [`Self::shutdown()`] instead.
/// Keep the runtime alive until teardown completes.
pub struct AsyncRepositoryMonitor<S: Send + 'static> {
    inner: WorkerOwned<MonitorState<S>>,
}

// Keep the large monitor out of the calling future. This guard also batches removals when
// the callback unwinds on the worker, before a reply can be constructed.
struct MonitorState<S> {
    pair: Option<Box<(RepositoryMonitor, S)>>,
}

impl<S> Drop for MonitorState<S> {
    fn drop(&mut self) {
        if let Some(pair) = self.pair.take() {
            let pool = pair.0.options().watch_pool.clone();
            let _removals = pool.as_ref().map(WatchPool::defer_removals);
            drop(pair);
        }
    }
}

impl RepositoryMonitor {
    /// Own this monitor and `state` together on the current Tokio runtime.
    ///
    /// `state` can hold worktree status handles, application caches, or simply `()`.
    /// It need not be `Sync`. This does not start servicing the monitor.
    ///
    /// # Panics
    ///
    /// Panics outside a Tokio runtime.
    pub fn into_async<S: Send + 'static>(self, state: S) -> AsyncRepositoryMonitor<S> {
        AsyncRepositoryMonitor {
            inner: WorkerOwned::new(
                MonitorState {
                    pair: Some(Box::new((self, state))),
                },
                tokio::runtime::Handle::current(),
            ),
        }
    }
}

impl<S: Send + 'static> AsyncRepositoryMonitor<S> {
    /// Borrow the monitor, for example to [wait for notifications](RepositoryMonitor::ready_async).
    pub fn monitor(&self) -> &RepositoryMonitor {
        &self.pair().0
    }

    /// Borrow the application state between blocking calls.
    pub fn state(&self) -> &S {
        &self.pair().1
    }

    /// Mutate application state without dispatching work. Use [`Self::with_blocking()`] for
    /// operations that may block, including dropping handles that own native watches.
    pub fn state_mut(&mut self) -> &mut S {
        &mut self
            .inner
            .value
            .as_mut()
            .and_then(|state| state.pair.as_deref_mut())
            .expect("the idle monitor owns its state")
            .1
    }

    fn pair(&self) -> &(RepositoryMonitor, S) {
        self.inner
            .value
            .as_ref()
            .and_then(|state| state.pair.as_deref())
            .expect("the idle monitor owns its state")
    }

    /// Run `process` on a Tokio blocking worker, returning this owner and the result.
    ///
    /// Between service calls, borrow the [monitor](Self::monitor) to wait for work with
    /// [`RepositoryMonitor::ready_async()`].
    #[cfg_attr(
        feature = "status-monitor",
        doc = "Use [`RepositoryMonitor::ready_with_status_async()`] to include status handles in the wait."
    )]
    /// Cancelling a wait leaves the monitor and queued notifications intact.
    ///
    /// In contrast, `with_blocking()` takes ownership and dispatches work immediately, without
    /// waiting for readiness. The closure can [service](RepositoryMonitor::service) the monitor,
    /// process both changes and errors, and update `state` in one dispatch. Return a `Result`
    /// from `process` to keep the monitor on recoverable errors. A panic instead returns a task error.
    /// Dropping the future does not interrupt active work. The monitor, state and any unclaimed
    /// result are released on blocking workers, not returned to the caller.
    ///
    /// ```no_run
    /// # async fn example(monitor: gix::notify::RepositoryMonitor, root: std::path::PathBuf,
    /// #     mut stop: tokio::sync::oneshot::Receiver<()>) -> gix::Result<()> {
    /// let mut owner = monitor.into_async(root);
    /// loop {
    ///     let (next, outcome) = owner.with_blocking(|monitor, root| {
    ///         monitor.service(std::time::Instant::now(), || gix::open(&*root))
    ///     }).await?;
    ///     owner = next;
    ///     if outcome.has_invalidations() {
    ///         println!("Primary: {:?} {:?}", outcome.primary, outcome.changes);
    ///         println!("Other checkouts: {:?}", outcome.other_worktrees);
    ///         println!("Application dependencies: {:?}", outcome.additional_invalidations);
    ///     }
    ///     for error in outcome.errors {
    ///         eprintln!("{error:#}"); // Keep servicing so the monitor can recover.
    ///     }
    ///     if outcome.coverage == gix::notify::CoverageStatus::Inactive {
    ///         break;
    ///     }
    ///     tokio::select! {
    ///         _ = &mut stop => break,
    ///         _ = owner.monitor().ready_async() => {},
    ///     }
    /// }
    /// owner.shutdown().await
    /// # }
    /// ```
    pub fn with_blocking<T: Send + 'static>(
        self,
        process: impl FnOnce(&mut RepositoryMonitor, &mut S) -> T + Send + 'static,
    ) -> impl Future<Output = Result<(Self, T)>> {
        let runtime = self.inner.runtime.clone();
        let mut owned = self.inner.into_inner();
        let task = runtime.spawn_blocking(move || {
            let (monitor, state) = owned
                .pair
                .as_deref_mut()
                .expect("the worker owns the monitor and state");
            let result = process(monitor, state);
            WorkerOwned::new((owned, result), tokio::runtime::Handle::current())
        });
        async move {
            let (owned, result) = task
                .await
                .or_raise(|| message("processing repository notifications"))?
                .into_inner();
            Ok((
                Self {
                    inner: WorkerOwned::new(owned, runtime),
                },
                result,
            ))
        }
    }

    /// Release the monitor and application state together on a blocking worker, batching
    /// removals from the monitor's shared watch pool. Cancelling this wait does not stop teardown.
    pub fn shutdown(mut self) -> impl Future<Output = Result<()>> {
        let task = self.inner.release().expect("the idle monitor owns its state");
        async move {
            task.await
                .or_raise(|| message("shutting down repository notifications"))
        }
    }
}

/// Wait for repository notifications without consuming them.
impl RepositoryMonitor {
    pub(super) fn install_async_wakers(&mut self) {
        for watcher in [
            &mut self.metadata.watcher,
            &mut self.worktree.watcher,
            #[cfg(target_os = "macos")]
            &mut self.external_ignores.native,
        ]
        .into_iter()
        .flatten()
        {
            let wake = self.wake.clone();
            watcher.set_waker(move || wake.notify_waiters());
        }
        for other in self.other_worktrees.values_mut() {
            other.wake = self.wake.clone();
            other.install_async_wakers();
        }
    }

    #[cfg(feature = "status-monitor")]
    pub(crate) fn set_async_wake(&mut self, wake: gix_parallel::OwnShared<tokio::sync::Notify>) {
        self.wake = wake;
    }

    /// Await native notifications or a publication/recovery deadline after servicing this monitor.
    /// This does not consume notifications, and cancellation leaves all queued data intact.
    /// Inactive monitors return immediately. No periodic event polling is performed.
    pub async fn ready_async(&self) {
        self.ready_with_deadline(|_| None).await;
    }

    pub(super) async fn ready_with_deadline(&self, extra: impl Fn(Instant) -> Option<Instant>) {
        if !self.active() {
            return;
        }
        loop {
            let notified = self.wake.notified();
            let now = Instant::now();
            match self.notification_deadline(now).into_iter().chain(extra(now)).min() {
                Some(deadline) if deadline <= now => return,
                Some(deadline) => tokio::select! {
                    _ = notified => {},
                    _ = tokio::time::sleep_until(deadline.into()) => return,
                },
                None => notified.await,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[tokio::test(flavor = "current_thread")]
    async fn abandoning_a_completed_worker_reply_drops_its_value_off_the_executor() -> gix_error::TestResult {
        struct RecordDrop(Option<tokio::sync::oneshot::Sender<std::thread::ThreadId>>);
        impl Drop for RecordDrop {
            fn drop(&mut self) {
                if let Some(record) = self.0.take() {
                    let _ = record.send(std::thread::current().id());
                }
            }
        }
        let executor = std::thread::current().id();
        let runtime = tokio::runtime::Handle::current();
        let (record, mut dropped) = tokio::sync::oneshot::channel();
        let task = tokio::task::spawn_blocking(move || WorkerOwned::new(RecordDrop(Some(record)), runtime));
        tokio::time::timeout(Duration::from_secs(2), async {
            while !task.is_finished() {
                tokio::task::yield_now().await;
            }
        })
        .await?;
        assert!(
            matches!(
                dropped.try_recv(),
                Err(tokio::sync::oneshot::error::TryRecvError::Empty)
            ),
            "the completed task retains its value until the reply is claimed or abandoned"
        );
        // Like with_blocking(), abandoning this task leaves its completed reply unclaimed.
        drop(task);
        assert_ne!(
            tokio::time::timeout(Duration::from_secs(2), dropped).await??,
            executor,
            "abandoning an unclaimed completed reply drops its contained value on a blocking worker"
        );
        Ok(())
    }
}
