use super::{Baseline, HeadTreeIndex, Options, OwnShared, PendingRefresh, RefreshFailure, Subscription, submodules};

/// An owned status cache and subscription for one checkout and reference namespace.
/// Create it with [`RepositoryMonitor::worktree_status()`](crate::notify::RepositoryMonitor::worktree_status).
/// The handle can share compact index paths with the checkout's notification filter when
/// their sorted paths match exactly. It retains HEAD as compact paths, object IDs and modes,
/// sharing matching data with the index baseline. Only staged comparisons need to expand HEAD.
/// Dropping the handle releases its cached status and index comparisons. The project continues
/// observing the checkout and its discovered submodules.
///
/// Use this handle directly to supply your own repository on each refresh. To open checkouts
/// on demand and manage handle lifetimes and retries across checkouts, use
/// [`Subscriptions`](super::Subscriptions) instead.
///
/// Call [`refresh()`](Self::refresh) for the first snapshot.
/// Use [`RepositoryMonitor::service()`](crate::notify::RepositoryMonitor::service) to
/// deliver subsequent invalidations directly to this handle. Use [`service()`](Self::service) to drain
/// nested submodule notifications and [`refresh_due()`](Self::refresh_due) to honor retry backoff.
#[cfg_attr(
    feature = "async-notify",
    doc = " [`ready_async()`](Self::ready_async) awaits this checkout's invalidations and service deadlines."
)]
///
/// The handle retains detached status data. Failed or interrupted refreshes
/// preserve the last successful snapshot and pending work.
/// A new HEAD tree can refresh gitlink status and watches when submodule rules come from HEAD.
///
/// A missing or relocated Git directory [closes](Self::is_closed) the old handle permanently.
/// After rediscovery, acquire a new handle and refresh it rather than retrying the old one.
/// See the [event loop](crate::status::monitor#event-loop) for recovery and retry scheduling.
pub struct WorktreeStatusHandle {
    pub(crate) subscription: OwnShared<Subscription>,
    pub(super) notifications: crate::notify::Options,
    pub(super) options: Options,
    pub(super) baseline: Option<Baseline>,
    pub(super) pending: PendingRefresh,
    pub(super) head_tree_index: Option<HeadTreeIndex>,
    pub(crate) watches: submodules::Watches,
    pub(super) failure: Option<RefreshFailure>,
}
