//! Bounded filesystem notifications for long-running applications.
//!
//! Notifications identify paths to reconcile with the filesystem, rather than operations to replay.
//! They may be duplicated, coalesced, or refer to paths which no longer exist. No Git knowledge,
//! ignore matching, or repository dependencies are required.
//!
//! # Typical workflow
//!
//! 1. Create a [`Watcher`] with [`Watcher::new()`], using [`Options`] to bound the number and
//!    estimated memory size of events retained while the application is busy.
//! 2. Describe the desired coverage with [`Watch`] values: absolute file or directory paths and
//!    whether to watch descendants recursively. Install them with [`Watcher::replace()`] **before**
//!    scanning those paths to establish a baseline. The initial [`Loss::WatchSetChanged`] signals
//!    that this baseline is needed. Keep processing notifications received while scanning.
//! 3. Connect [`Watcher::set_waker()`] to the application's event loop, or poll periodically.
//!    The callback may run on a backend thread and must return promptly. Call [`Watcher::drain()`]
//!    with a [`Budget`] to obtain a [`Batch`]. Unlike the queue limits in `Options`, this budget
//!    limits the events and estimated bytes returned by one drain. Draining consumes the returned
//!    events, loss notification, and diagnostics; do not discard the batch.
//! 4. Inspect [`Batch::loss`] and [`Batch::error`]. A [`Loss`] means incremental observations are
//!    insufficient: scan every watched path again, retrying registration first if coverage failed.
//!    Changing the desired watches with `replace()` also requires a new baseline. Otherwise,
//!    reconcile the paths in each [`Event`] with the current filesystem. Its [`EventKind`] hints at
//!    what changed, and its [`PathKind`] hints at whether a path names a file or directory; neither
//!    is authoritative. Invalidate every supplied rename path. For watched directories, use
//!    [`Event::scope`] to decide whether to revisit descendants. Keep draining while
//!    [`Batch::more`] indicates queued work, allowing other
//!    event-loop work between batches as needed.
//!
//! For a small set of individual names that can be missing or atomically replaced, use
//! [`Watcher::new_for_files()`] or [`WatchPool::watcher_for_files()`].
//!
//! # Sharing watch coverage
//!
//! When several consumers watch overlapping paths, create one [`WatchPool`] and give each consumer
//! a [`Watcher`] from [`WatchPool::watcher()`] instead of [`Watcher::new()`]. Each subscriber follows
//! the workflow above with its own watch set and bounded queue. The pool registers the combined
//! coverage and filters and copies events into the relevant queues. Sharing saves backend work,
//! not the work each subscriber does to reconcile its paths:
//!
//! - **macOS (FSEvents):** share one dispatch queue, control worker, and set of root
//!   identity checks. A pool uses one stream per outermost directory so unrelated roots
//!   can be added or removed without interrupting delivery. FSEvents already covers
//!   subtrees without a registration for each directory. Adding or removing subscriptions
//!   beneath retained directory roots updates the stream's filter in place, even when the
//!   parent subscribes only to direct children.
//! - **Linux (inotify):** share one instance and avoid walking and registering overlapping directory
//!   trees twice. This saves entries against the per-user inotify watch limit. Incremental
//!   updates retain watches still needed by another subscriber, including narrower registrations
//!   previously covered by a recursive subscription.
//! - **Windows (`ReadDirectoryChangesW`):** share one completion port and worker. Avoid duplicate
//!   directory handles and 64 KiB read buffers, even when subscribers watch different files in the
//!   same directory.
//! - **`notify` with kqueue:** avoid duplicate per-path registrations and open file descriptors for
//!   overlapping subtrees.
//! - **Polling:** share the periodic tree walk and metadata snapshot for paths already covered by
//!   another subscriber's recursive watch.
//!
//! On Linux, macOS and Windows, new directory subscribers beneath retained native roots can
//! extend coverage without rebuilding the union. Existing subscribers keep their queued events
//! and generation. Each new subscriber still needs a baseline after registration.
//!
//! On these platforms and with polling, adding or removing independent directory roots
//! preserves existing baselines only when coverage remains continuous, including events
//! still in flight. For example, on macOS a file and a sibling directory can share their
//! parent's stream. If removing the file watch moves the directory to a new stream, the
//! directory subscriber receives [`Loss::PoolChanged`] and must scan again.
//!
//! For a known set of initial subscriptions, [`WatchPool::watchers()`] installs them together.
//! When separate consumers register their own paths, use [`WatchPool::defer_registrations()`]
//! and call [`RegistrationBatch::finish()`] before any consumer starts its baseline scan.
//! Dropping the batch also installs pending watches for subscribers that are still alive.
//!
//! A change in effective coverage can cause [`Loss::PoolChanged`] even if a subscriber's own watch set
//! did not change, and loss in the underlying watcher can affect every subscriber. Prefer standalone
//! watchers when coverage changes need to be isolated or when you need a delivery fence on a
//! supported platform.
//!
//! # Knowing when delivery has caught up
//!
//! An empty batch does not prove that nothing changed: native notifications may still be in transit.
//! When a catch-up boundary is needed, call [`Watcher::synchronize_at()`] with a deadline and a safe,
//! caller-owned, writable administrative or temporary directory covered by the watcher. It creates
//! and deletes a temporary marker there. On supported platforms and filesystems, the returned
//! [`Fence`] identifies the delivery boundary for preceding covered writes. Drain and process batches
//! through [`Fence::sequence`] in the same [`Fence::generation`]; intervening loss requires a full scan.
//! A [`SynchronizeError`] means delivery was not certified, for example because synchronization is
//! unsupported, timed out, or lost coverage. Do not treat it as evidence that the cache is current.
//! Applications can offer an explicit full refresh for recovery when users notice stale state that
//! native notifications did not report.
//!
//! # Platform behavior
//!
//! macOS uses an owned FSEvents backend, Linux uses an owned inotify backend, and Windows uses an
//! owned `ReadDirectoryChangesW` backend; other platforms use `notify`. macOS and Linux support
//! marker-based delivery fences on the filesystems described by [`Watcher::synchronize_at()`];
//! other backends return [`SynchronizeError::Unsupported`].
//! [`BackendMode::Auto`] selects polling for known polling-only roots,
//! including Linux NFS, SMB, 9P and most FUSE mounts. Use [`Options::backend`] to override it.
//! Polling can miss edits and replacements whose modification time stays the same or moves backward,
//! as with timestamp-preserving copies.
//!
//! BSD kqueue topology changes require re-registration and a fresh baseline, as descendant
//! watch installation and unpaired rename notifications cannot certify complete incremental coverage.
//! On iOS, kqueue removal or rename of a registered root also requires re-registration
//! and a fresh baseline.
//! [`Watcher::supports_native_recursive_watches()`] reports whether recursive coverage is provided
//! by the operating system. Callers already enumerating directories can use this to avoid a second
//! traversal for emulated recursive watches.
//!
//! macOS checks the identities of its reduced native roots periodically while the control worker
//! is available, including while idle, and around delivery fences. [`Options::root_check_interval`]
//! configures or disables the periodic checks, defaulting to once per second. These checks do not
//! scan directory contents or retain ancestor-directory descriptors. A missing or replaced root stops
//! its stream and reports [`Loss::BackendError`]; retry [`Watcher::replace()`] even if the desired paths
//! are unchanged.
//! A transient rename and restoration between checks can go undetected. Root checks do not replace
//! application-level refreshes for silent notification blind spots.
//! A coalesced FSEvents subtree only invalidates coverage when it can intersect a logical watch.
//! Stream-wide drops and ambiguous loss still require a new baseline.
//!
//! Linux installs one watch per directory without following descendant symlinks. When a watched
//! parent reports a directory move or removal, reconcile the reported subtree, including both
//! reported rename endpoints. Moving a watched directory without an earlier watch on its
//! parent requires re-registration. Recursive registrations discover incoming descendants automatically.
//! For explicit shallow registrations use [`Watcher::try_add_subtrees()`] and [`Watcher::try_remove_subtree()`]
//! to maintain the inventory. Missing nested directories remain observable through a continuous chain
//! of watched parents. Losing a root, an ambiguous descriptor or native queue overflow requires
//! re-registration and a new baseline. Like inotify itself, notifications and fences cannot cover memory-mapped writes
//! or changes made through unobserved hard links or directly to an overlay's underlying layers.
//!
//! Windows retains a 64 KiB read buffer per native directory registration, in addition to the
//! bounded application queue. File watches share their parent's registration and filter sibling
//! events. Shallow and outer directory reads remember immediate child directory names so that
//! removal can invalidate just that subtree. Identity checks run before delivery and periodically
//! while idle using [`Options::root_check_interval`]. A retained parent read can observe a missing
//! child and rearm it on return. Losing an outer root still requires re-registration.
//!
//! On Windows, the native backend requests `ReadDirectoryNotifyFullInformation` to distinguish
//! long names from DOS aliases, falling back to `ReadDirectoryChangesW` per unsupported handle.
//! Legacy records and some rename records do not identify the spelling. The backend expands live
//! aliases, but a replacement cannot establish a departed entry's name. Unresolved components that
//! could be 8.3 aliases widen the event to a parent [`EventScope::Subtree`] unless a previously
//! observed directory name disambiguates them. This can invalidate unrelated siblings when an
//! ordinary name like `other.txt` disappears, but avoids missing a change to an alias's long name.
//! SQLite names like `database.sqlite` and `database.sqlite-wal` cannot fit 8.3, so notifications
//! using those spellings stay distinct even without name flags.
//!
//! # Async integration (`async` feature)
//!
//! `asynchronous::Watcher` uses the same native backends and queue with a control owner that
//! keeps registration, native waits, and teardown off executor threads. Starting an operation
//! is synchronous; its `Operation` can be awaited or waited for on a blocking thread. Readiness
//! futures do not drain the queue, and draining remains synchronous. This feature is runtime
//! independent and does not depend on Tokio. Blocking [`Watcher`] remains available. Use
//! `WatchPool::watcher_async()` to create an async subscriber to a shared pool.
//!
//! The control owner finishes active filesystem calls even after a reply is abandoned. Unobserved
//! registration errors remain queued. Async watcher drop requests cleanup without
//! joining; await its `shutdown()` operation to observe safe native resource release.
#![deny(missing_docs)]
#![deny(unsafe_op_in_unsafe_fn)]

use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use gix_error::{ClassificationMarker, Error, ErrorExt, Result, ResultExt, message, validation};
use gix_parallel::{Mutable, OwnShared, lock};

mod backend;
mod queue;
mod shared;
#[cfg(test)]
mod tests;

pub use shared::{RegistrationBatch, WatchPool};

#[cfg(feature = "async")]
pub mod asynchronous;

/// Select how filesystem changes are observed.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum BackendMode {
    /// Prefer native notifications. Poll known polling-only roots and any recursive
    /// watch that covers one of those roots.
    #[default]
    Auto,
    /// Require the platform's native watcher.
    Native,
    /// Poll all registered paths.
    Poll,
}

impl BackendMode {
    /// Whether this policy selects polling for a watch at `path`.
    /// Automatic selection uses the nearest existing ancestor when the path is absent.
    pub fn requires_polling(self, path: &Path) -> bool {
        self.requires_polling_with(path, backend::polling::requires_polling)
    }

    fn requires_polling_with(self, path: &Path, probe: impl FnOnce(&Path) -> bool) -> bool {
        match self {
            Self::Auto => probe(path),
            Self::Native => false,
            Self::Poll => true,
        }
    }
}

/// Notification queue limits and native coverage checks.
#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// Backend selection, automatic by default.
    pub backend: BackendMode,
    /// Interval between scans in [`BackendMode::Poll`] or when [`BackendMode::Auto`] selects polling.
    /// Must be nonzero. Defaults to two seconds.
    pub poll_interval: Duration,
    /// Maximum number of queued events. Must be nonzero.
    pub max_events: usize,
    /// Maximum estimated bytes owned by queued events and their paths. Must be nonzero.
    ///
    /// This excludes the native backend's buffers, an event currently being received, and the
    /// single retained error diagnostic. Crossing either limit drops pending events and latches loss.
    pub max_bytes: usize,
    /// Interval between periodic checks of file names and of native directory roots on macOS and Windows.
    ///
    /// Defaults to one second. `Some` must contain a nonzero duration; `None` disables periodic
    /// checks. Other backends ignore this setting. Checks during registration, event delivery,
    /// or synchronization remain active where supported.
    ///
    /// Disabling periodic checks can leave moved or replaced roots undetected while idle.
    /// Applications must then verify coverage themselves or, where supported, synchronize before
    /// relying on it. These checks never replace application-level refreshes of directory contents.
    pub root_check_interval: Option<Duration>,
}

impl Options {
    fn validate(&self) -> Result {
        if self.poll_interval.is_zero() {
            return Err(validation("filesystem polling interval must be nonzero").raise());
        }
        if self.max_events == 0 || self.max_bytes == 0 {
            return Err(validation("filesystem notification queue limits must be nonzero").raise());
        }
        if self.root_check_interval.is_some_and(|interval| interval.is_zero()) {
            return Err(
                validation("filesystem root check interval must be nonzero, or None to disable checks").raise(),
            );
        }
        Ok(())
    }
}

impl Default for Options {
    fn default() -> Self {
        Self {
            backend: BackendMode::Auto,
            poll_interval: Duration::from_secs(2),
            max_events: 4096,
            max_bytes: 4 * 1024 * 1024,
            root_check_interval: Some(Duration::from_secs(1)),
        }
    }
}

/// A path to observe. Use [`Watcher::new_for_files()`] for names that may be absent.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct Watch {
    /// Absolute path to observe. Events use the platform's absolute path spelling.
    pub path: PathBuf,
    /// Whether descendants of a watched directory are observed recursively.
    ///
    /// See [`Watcher::supports_native_recursive_watches()`] for whether this requires the backend
    /// to enumerate descendants and maintain additional watches.
    pub recursive: bool,
}

fn physical_watch_path(path: &Path) -> Result<PathBuf> {
    gix_path::canonicalize(path)
        .map(Into::into)
        .or_raise(|| message!("could not resolve watched path {}", path.display()))
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
fn is_physical(path: &Path) -> bool {
    gix_path::canonicalize(path).is_ok_and(|physical| physical.as_ref() == path)
}

/// A hint about a path change; the current filesystem remains authoritative.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EventKind {
    /// A change whose nature is unknown.
    Any,
    /// An object was created.
    Create,
    /// Data or metadata may have changed.
    Modify,
    /// An object was removed.
    Remove,
    /// An object was renamed. All supplied paths must be invalidated, even without a matching pair.
    Rename,
}

/// A hint about the affected object. Never use it to decide whether a removed path still exists.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PathKind {
    /// The backend did not identify the object reliably; it may be a directory.
    /// Windows can report this even for ordinary file writes.
    Any,
    /// A file or other non-directory entry, such as a symlink on Linux.
    File,
    /// A directory, whose descendants may need reconciliation as well.
    Directory,
}

/// How to reconcile a change when the affected path is itself a watched directory.
///
/// Without coverage of its children, either scope may be the only evidence that an entry changed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EventScope {
    /// Reconcile the named entry itself. Changes to its watched children are reported separately.
    Entry,
    /// Reconcile the named entry and its descendants. A child event may be missing, for example
    /// when polling detects only a directory timestamp change or a native name couldn't be resolved.
    Subtree,
}

/// One related group of paths to reconcile.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Event {
    /// Absolute paths affected by this event, including both rename endpoints when available.
    pub paths: Vec<PathBuf>,
    /// What may have happened at the paths.
    pub kind: EventKind,
    /// The affected object type, when known.
    pub path_kind: PathKind,
    /// Whether a watched directory's children need reconciliation, independent of its type hint.
    pub scope: EventScope,
}

/// Why incremental observations are insufficient.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Loss {
    /// The desired watch set changed, or coverage is being re-established.
    WatchSetChanged,
    /// The pool replaced physical coverage while this subscriber's watch set stayed the same.
    /// Scan the watched paths again to cover the transition, even if the backend is healthy.
    PoolChanged,
    /// The backend requires a fresh scan of the watched paths.
    Rescan,
    /// The bounded event queue overflowed.
    Overflow,
    /// The backend reported an error; retry registration to recover coverage.
    BackendError,
    /// The backend stopped delivering events; retry registration to recover coverage.
    BackendStopped,
}

/// Limits for one nonblocking [`Watcher::drain()`] call.
#[derive(Clone, Copy, Debug)]
pub struct Budget {
    /// Maximum events to return. Zero permits polling only loss and diagnostics.
    pub max_events: usize,
    /// Stop before exceeding this many estimated bytes, after returning at least one event.
    ///
    /// A single larger event is returned to guarantee progress. Its size is bounded by [`Options`].
    pub max_bytes: usize,
}

impl Default for Budget {
    fn default() -> Self {
        Self {
            max_events: 256,
            max_bytes: 256 * 1024,
        }
    }
}

/// Notifications currently ready for the application.
#[derive(Debug)]
#[must_use = "process the batch to avoid silently losing notifications, coverage loss, or diagnostics"]
pub struct Batch {
    /// Paths to reconcile. No filesystem reads are performed by `drain()`.
    pub events: Vec<Event>,
    /// If present, perform a complete baseline scan. This cannot be hidden by queue overflow.
    pub loss: Option<Loss>,
    /// The most recent diagnostic and its cause, if any.
    pub error: Option<Error>,
    /// Changes whenever coverage is lost, including watch replacement and queue overflow.
    pub generation: u64,
    /// The publication sequence through which events have been drained or explicitly invalidated.
    pub sequence: u64,
    /// Whether further queued events remain after this drain.
    pub more: bool,
}

/// A native delivery boundary. Consume notifications through `sequence` in this generation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Fence {
    /// Coverage generation certified by the fence.
    pub generation: u64,
    /// Last publication preceding the fence.
    pub sequence: u64,
}

/// Why notification delivery could not be synchronized.
///
/// Classifications distinguish unsupported capabilities, retryable timeouts or busy workers,
/// and coverage conflicts requiring reconciliation or re-registration.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum SynchronizeError {
    /// This backend provides no delivery barrier. Scanning is required for a complete answer.
    Unsupported,
    /// The deadline elapsed before native delivery was certified. Retrying requires a fresh deadline.
    TimedOut,
    /// Coverage changed or failed while synchronizing.
    CoverageLost,
    /// The native control worker stopped unexpectedly.
    Stopped,
    /// An earlier native request is still pending after its caller timed out.
    Busy,
}

impl std::fmt::Display for SynchronizeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unsupported => f.write_str("the filesystem backend does not support synchronization"),
            Self::TimedOut => f.write_str("filesystem synchronization timed out"),
            Self::CoverageLost => f.write_str("filesystem coverage changed while synchronizing"),
            Self::Stopped => f.write_str("the filesystem backend stopped"),
            Self::Busy => f.write_str("a filesystem synchronization request is still pending"),
        }
    }
}

impl std::error::Error for SynchronizeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(match self {
            Self::Unsupported => const { &ClassificationMarker::UNSUPPORTED },
            Self::TimedOut | Self::Busy => const { &ClassificationMarker::RETRYABLE },
            Self::CoverageLost | Self::Stopped => const { &ClassificationMarker::CONFLICT },
        })
    }
}

enum WatcherBackend {
    Directory(Option<backend::Backend>),
    Files(backend::names::Backends),
}

/// A bounded stream of filesystem invalidations, with replaceable desired coverage.
pub struct Watcher {
    state: OwnShared<Mutable<queue::State>>,
    options: Options,
    desired: Vec<Watch>,
    /// When set, the pool manages registrations and routes events into this subscriber's queue.
    /// The subscriber does not start its own backends.
    subscription: Option<shared::Subscription>,
    backend: WatcherBackend,
    /// Not a `WatcherBackend` variant: `BackendMode::Auto` can poll one root while the native
    /// directory backend watches disjoint roots. Both publish into the same queue.
    poll_backend: Option<backend::polling::Backend>,
    /// The reduced watch set assigned to polling. `desired` holds the native watch set.
    polled: Vec<Watch>,
}

impl Watcher {
    /// Whether the selected backend provides recursive directory coverage without enumerating
    /// descendants to install individual watches.
    ///
    /// Returns `true` on macOS (FSEvents) and Windows (`ReadDirectoryChangesW`), and `false` on
    /// other platforms. Recursive [`Watch`] values are supported in either case. When this returns
    /// `false`, callers already walking directories can supply a non-recursive watch for each one,
    /// and maintain that set as directories are created, moved, or removed.
    pub const fn supports_native_recursive_watches() -> bool {
        cfg!(any(target_os = "macos", windows))
    }

    /// Create an empty watcher. Native resources are acquired by [`replace()`](Self::replace).
    /// Zero queue limits or a zero root-check interval return a [validation error](Error::is_validation).
    pub fn new(options: Options) -> Result<Self> {
        options.validate()?;
        Ok(Self::with_state(
            options,
            OwnShared::new(Mutable::new(queue::State::new(options))),
        ))
    }

    fn with_state(options: Options, state: OwnShared<Mutable<queue::State>>) -> Self {
        Self {
            state,
            options,
            desired: Vec::new(),
            subscription: None,
            backend: WatcherBackend::Directory(None),
            poll_backend: None,
            polled: Vec::new(),
        }
    }

    /// Observe a small number of file names, including absent paths and symlinks.
    /// Use non-recursive watches. Changes to a file or its target are reported under the
    /// requested name, even after atomic replacement.
    ///
    /// Native watches use vnode notifications on macOS and watch the nearest existing parent
    /// elsewhere. Periodic checks ([`Options::root_check_interval`]) help detect moved ancestors
    /// and retargeted links. Polling checks only the requested names at [`Options::poll_interval`].
    /// [`Self::synchronize_at()`] returns [`SynchronizeError::Unsupported`] for this watcher.
    pub fn new_for_files(options: Options) -> Result<Self> {
        let mut watcher = Self::new(options)?;
        watcher.backend = WatcherBackend::Files(Default::default());
        Ok(watcher)
    }

    /// Try to add canonical directory watches while preserving existing coverage, generation and queue.
    ///
    /// On success, scan the added subtrees **after** this call to establish their baseline. No
    /// [`Loss::WatchSetChanged`] is queued. Existing events and loss reports still need processing.
    /// Returns `false` without changing coverage if ordinary [replacement](Self::replace) is needed.
    /// Supported beneath retained native roots on Linux, macOS and Windows, including for [`WatchPool`] subscribers.
    #[must_use]
    pub fn try_add_subtrees(&mut self, additions: &[Watch]) -> bool {
        #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
        {
            let _ = additions;
            false
        }
        #[cfg(any(target_os = "linux", target_os = "macos", windows))]
        {
            if additions.iter().any(|watch| {
                !watch.path.is_dir() || !is_physical(&watch.path) || self.options.backend.requires_polling(&watch.path)
            }) {
                return false;
            }
            match self.subscription.as_mut() {
                Some(subscription) => subscription.try_add_subtrees(additions),
                None => self.try_expand_filter(additions),
            }
        }
    }

    #[cfg(target_os = "macos")]
    fn try_expand_filter(&mut self, additions: &[Watch]) -> bool {
        let WatcherBackend::Directory(Some(backend)) = &self.backend else {
            return false;
        };
        let state = lock(&self.state);
        !state.needs_restart && self.polled.is_empty() && backend.extend_filter(&mut self.desired, additions)
    }

    #[cfg(any(target_os = "linux", windows))]
    fn try_expand_filter(&mut self, additions: &[Watch]) -> bool {
        let WatcherBackend::Directory(Some(backend)) = &self.backend else {
            return false;
        };
        if !self.polled.is_empty() || lock(&self.state).needs_restart {
            return false;
        }
        let mut paths = std::collections::BTreeMap::new();
        Self::extend_paths(&mut paths, additions.iter());
        let additions: Vec<_> = Self::reduced_watches(&paths).collect();
        if !backend.extend(&additions) {
            return false;
        }
        self.extend_desired(additions);
        true
    }

    #[cfg(any(target_os = "linux", windows))]
    fn extend_desired(&mut self, additions: Vec<Watch>) {
        for watch in additions {
            let pos = self.desired.partition_point(|old| old.path < watch.path);
            // In a reduced, path-sorted set only the preceding watch can cover this path.
            if pos > 0 && self.desired[pos - 1].recursive && watch.path.starts_with(&self.desired[pos - 1].path) {
                continue;
            }
            if watch.recursive {
                let end = pos + self.desired[pos..].partition_point(|old| old.path.starts_with(&watch.path));
                self.desired.splice(pos..end, [watch]);
            } else if self.desired.get(pos).is_none_or(|old| old.path != watch.path) {
                self.desired.insert(pos, watch);
            }
        }
    }

    #[cfg(any(target_os = "macos", windows))]
    fn try_update_native(&mut self, desired: Vec<Watch>) -> bool {
        let WatcherBackend::Directory(Some(backend)) = &self.backend else {
            return false;
        };
        // Windows commands wait for the publisher, which also takes the queue lock.
        let state = lock(&self.state);
        if state.needs_restart || !self.polled.is_empty() {
            return false;
        }
        #[cfg(windows)]
        drop(state);
        if !backend.update_filter(&desired) {
            return false;
        }
        self.desired = desired;
        true
    }

    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    fn extend_paths<'a>(
        paths: &mut std::collections::BTreeMap<PathBuf, bool>,
        watches: impl Iterator<Item = &'a Watch>,
    ) {
        for watch in watches {
            *paths.entry(watch.path.clone()).or_default() |= watch.recursive;
        }
    }

    /// Try to remove the watch at `path` and its descendants while preserving other coverage, generation and queue.
    ///
    /// Returns `false` without changing coverage if the path is unknown or ordinary [replacement](Self::replace)
    /// is needed. Supported beneath retained native roots on Linux, macOS and Windows, including shallow parents.
    /// Other [`WatchPool`] subscribers keep their coverage. Events already in flight for removed paths may still arrive.
    #[must_use]
    pub fn try_remove_subtree(&mut self, path: &Path) -> bool {
        #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
        {
            let _ = path;
            false
        }
        #[cfg(any(target_os = "linux", target_os = "macos", windows))]
        {
            if let Some(subscription) = self.subscription.as_mut() {
                return subscription.try_remove_subtree(path);
            }
            #[cfg(windows)]
            {
                if !self.desired.iter().any(|watch| watch.path == path) {
                    return false;
                }
                self.try_update_native(
                    self.desired
                        .iter()
                        .filter(|watch| !watch.path.starts_with(path))
                        .cloned()
                        .collect(),
                )
            }
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            {
                #[cfg(target_os = "linux")]
                if !self.polled.is_empty() {
                    return false;
                }
                if lock(&self.state).needs_restart {
                    return false;
                }
                let WatcherBackend::Directory(Some(backend)) = &self.backend else {
                    return false;
                };
                if !backend.remove_subtree(path) {
                    return false;
                }
                self.desired.retain(|watch| !watch.path.starts_with(path));
                true
            }
        }
    }

    /// Set a lightweight callback to wake an application's event loop when notifications arrive.
    ///
    /// It may run on a native backend thread and must return promptly. It is called without the
    /// queue lock, and may be called spuriously. Panics disable it and become a queued diagnostic.
    pub fn set_waker(&mut self, wake: impl Fn() + Send + Sync + 'static) {
        lock(&self.state).waker = Some(OwnShared::new(wake));
        queue::wake(&self.state);
    }

    /// Replace the desired watch set, reporting any registration failure with its cause.
    ///
    /// Repeating a healthy set is a no-op; repeating a failed set retries it. Coverage loss
    /// reported by a retained backend during replacement still requires a retry. Duplicates are
    /// combined, preferring recursive coverage; descendants of recursive roots are redundant.
    /// A change invalidates the previous generation
    /// before any native registration changes. Success requires a new baseline scan; it does not
    /// promise gap-free replacement. Failed registration leaves no partial set installed.
    /// Relative paths return a [validation error](Error::is_validation) without changing coverage.
    ///
    /// For a watcher created through [`RegistrationBatch::pool()`], success during collection
    /// only confirms validation. The last submitted set replaces any earlier pending set for
    /// this watcher. Finish or drop the batch before scanning.
    pub fn replace(&mut self, watches: impl IntoIterator<Item = Watch>) -> Result {
        if let Some(subscription) = self.subscription.as_mut() {
            return subscription.replace(watches);
        }
        self.replace_with_probe(watches, backend::polling::requires_polling)
    }

    fn replace_with_probe(
        &mut self,
        watches: impl IntoIterator<Item = Watch>,
        needs_polling: impl Fn(&Path) -> bool,
    ) -> Result {
        let paths = Self::validated_paths(watches, matches!(self.backend, WatcherBackend::Files(_)))?;
        self.replace_paths(&paths, needs_polling, false)
    }

    fn validated_paths(
        watches: impl IntoIterator<Item = Watch>,
        files_only: bool,
    ) -> Result<std::collections::BTreeMap<PathBuf, bool>> {
        let mut paths = std::collections::BTreeMap::new();
        for watch in watches {
            if !watch.path.is_absolute() {
                return Err(message!("watched path must be absolute: {}", watch.path.display()).validation_error());
            }
            if files_only && watch.recursive {
                return Err(validation("file path watches must be non-recursive").raise());
            }
            paths
                .entry(watch.path)
                .and_modify(|recursive| *recursive |= watch.recursive)
                .or_insert(watch.recursive);
        }
        Ok(paths)
    }

    fn reduced_watches(paths: &std::collections::BTreeMap<PathBuf, bool>) -> impl Iterator<Item = Watch> {
        paths
            .iter()
            .filter(|(path, _)| !path.ancestors().skip(1).any(|parent| paths.get(parent) == Some(&true)))
            .map(|(path, recursive)| Watch {
                path: path.clone(),
                recursive: *recursive,
            })
    }

    // Only change whole, independent trees. A change of depth or a newly exposed descendant
    // can transfer responsibility for a retained subscriber between different native watches.
    fn independent_roots(old: &[Watch], new: &[Watch]) -> bool {
        fn compatible(watches: &[Watch], other: &[Watch]) -> bool {
            watches.iter().all(|watch| {
                let path = &watch.path;
                match other.binary_search_by(|w| w.path.cmp(path)) {
                    Ok(i) => other[i].recursive == watch.recursive,
                    Err(i) => {
                        !other.get(i).is_some_and(|next| next.path.starts_with(path))
                            && !path
                                .ancestors()
                                .skip(1)
                                .any(|ancestor| other[..i].binary_search_by(|w| w.path.as_path().cmp(ancestor)).is_ok())
                    }
                }
            })
        }
        !old.is_empty() && !new.is_empty() && compatible(old, new) && compatible(new, old)
    }

    fn replace_paths(
        &mut self,
        paths: &std::collections::BTreeMap<PathBuf, bool>,
        needs_polling: impl Fn(&Path) -> bool,
        pooled: bool,
    ) -> Result {
        let backend_mode = self.options.backend;
        // Recursive roots subsume their children. Select polling for the whole root
        // if it covers a requested path that requires polling.
        let polling_roots: std::collections::BTreeSet<_> = paths
            .keys()
            .filter(|path| backend_mode.requires_polling_with(path, &needs_polling))
            .map(|path| {
                path.ancestors()
                    .skip(1)
                    .filter(|ancestor| paths.get(*ancestor) == Some(&true))
                    .last()
                    .unwrap_or(path)
            })
            .collect();
        let (polled, desired): (Vec<_>, Vec<_>) =
            Self::reduced_watches(paths).partition(|watch| polling_roots.contains(watch.path.as_path()));
        if pooled && matches!(self.backend, WatcherBackend::Directory(_)) && !lock(&self.state).needs_restart {
            // The worker may publish while updating roots. Never wait with the queue locked.
            if desired == self.desired
                && polled != self.polled
                && let Some(backend) = &mut self.poll_backend
                && Self::independent_roots(&self.polled, &polled)
            {
                // PollWatcher already retains the snapshots of unchanged paths.
                if backend.replace(&polled).is_ok() {
                    self.polled = polled;
                    return Ok(());
                }
                // A failed diff may have partially changed PollWatcher's registrations.
                lock(&self.state).needs_restart = true;
            }
            #[cfg(any(target_os = "macos", target_os = "linux", windows))]
            if polled == self.polled
                && desired != self.desired
                && let WatcherBackend::Directory(Some(backend)) = &mut self.backend
                && Self::independent_roots(&self.desired, &desired)
                && backend.update_roots(&desired)
            {
                self.desired = desired;
                return Ok(());
            }
        }
        #[cfg(windows)]
        if pooled && polled.is_empty() && desired != self.desired && self.try_update_native(desired.clone()) {
            return Ok(());
        }
        let (reuse_backend, registration) = {
            // A callback cannot request a restart between the reuse decision and this transition.
            #[cfg(not(test))]
            let mut state = lock(&self.state);
            #[cfg(test)]
            let mut state = tests::lock_for_reuse(&self.state);
            if !state.needs_restart && polled == self.polled {
                if desired == self.desired {
                    return Ok(());
                }
                #[cfg(target_os = "macos")]
                if pooled
                    && let WatcherBackend::Directory(Some(backend)) = &self.backend
                    && backend.update_filter(&desired)
                {
                    self.desired = desired;
                    return Ok(());
                }
            }
            let reuse_native = match &self.backend {
                WatcherBackend::Directory(backend) => backend.is_none() == desired.is_empty(),
                WatcherBackend::Files(_) => false,
            };
            let reuse_backend =
                reuse_native && self.poll_backend.is_none() == polled.is_empty() && !state.needs_restart;
            if !reuse_backend {
                state.registration = state.registration.wrapping_add(1);
                state.needs_restart = false;
            }
            state.invalidate(Loss::WatchSetChanged);
            (reuse_backend, state.registration)
        };
        self.desired = desired;
        self.polled = polled;
        if !reuse_backend {
            self.clear_backends();
        }
        queue::wake(&self.state);
        if !self.desired.is_empty() || !self.polled.is_empty() {
            let result = self.install(registration, pooled);
            if let Err(error) = result {
                {
                    let mut state = lock(&self.state);
                    state.needs_restart = true;
                    state.registration = state.registration.wrapping_add(1);
                }
                self.clear_backends();
                return Err(error);
            }
        }
        Ok(())
    }

    fn clear_backends(&mut self) {
        match &mut self.backend {
            WatcherBackend::Directory(backend) => *backend = None,
            WatcherBackend::Files(backend) => *backend = Default::default(),
        }
        self.poll_backend = None;
    }

    fn install(&mut self, registration: u64, _pooled: bool) -> Result {
        let sender = || queue::Sender::new(self.state.clone(), registration);
        let native = match &mut self.backend {
            WatcherBackend::Directory(native) => native,
            WatcherBackend::Files(files) => return files.install(&self.desired, &self.polled, sender, self.options),
        };
        if !self.polled.is_empty() {
            let backend = match self.poll_backend.as_mut() {
                Some(backend) => backend,
                None => self
                    .poll_backend
                    .insert(backend::polling::Backend::new(sender(), self.options.poll_interval)?),
            };
            backend.replace(&self.polled)?;
        }
        if self.desired.is_empty() {
            return Ok(());
        }
        match native {
            Some(backend) => backend.replace(&self.desired)?,
            None => {
                *native = Some(backend::Backend::new(
                    &self.desired,
                    sender(),
                    self.options,
                    #[cfg(target_os = "macos")]
                    _pooled,
                )?);
            }
        }
        Ok(())
    }

    /// Drain ready notifications without waiting, respecting the supplied work budget.
    ///
    /// Returned events, loss notifications, and diagnostics are consumed, not merely inspected.
    /// Loss and diagnostics are taken even when the event budget is zero. Discarding the batch
    /// discards this information; it does not satisfy a required baseline scan or restore coverage.
    /// Check [`Batch::more`] for events left queued by the budget.
    ///
    /// This method does not synchronize native delivery. An empty batch does not prove that the
    /// filesystem is unchanged; notifications may still be in transit. Use
    /// [`synchronize_at()`](Self::synchronize_at) when a delivery fence is required and supported.
    pub fn drain(&mut self, budget: Budget) -> Batch {
        lock(&self.state).drain(budget)
    }

    /// Inspect readiness without consuming events, loss or diagnostics.
    pub fn is_ready(&self) -> bool {
        lock(&self.state).is_ready()
    }

    /// On Linux, check that inotify's watched roots and intersecting mounts still match registration.
    ///
    /// Call this before relying on the watch set to track changes after a baseline scan. A mismatch
    /// reports coverage loss and requires registration to be retried. The deadline bounds the wait
    /// for the check. This operation leaves pending notifications available and creates no delivery
    /// fence. Watch sets that include polled paths cannot be verified this way. Use
    /// [`Self::synchronize_at()`] to certify delivery of preceding writes on native watch sets.
    #[cfg(target_os = "linux")]
    pub fn verify_coverage(&mut self, deadline: Instant) -> std::result::Result<(), SynchronizeError> {
        if !self.polled.is_empty() {
            return Err(SynchronizeError::Unsupported);
        }
        let generation = lock(&self.state).fence()?.generation;
        let WatcherBackend::Directory(Some(backend)) = &self.backend else {
            return Err(SynchronizeError::Unsupported);
        };
        backend.verify_coverage(deadline, generation)
    }

    /// Request a delivery barrier without writing a filesystem marker.
    ///
    /// Current backends cannot certify preceding filesystem writes this way, and return
    /// [`SynchronizeError::Unsupported`]. Use [`synchronize_at()`](Self::synchronize_at) with a safe
    /// administrative or temporary directory when a native marker barrier is available.
    pub fn synchronize(&mut self, _deadline: Instant) -> std::result::Result<Fence, SynchronizeError> {
        Err(SynchronizeError::Unsupported)
    }

    /// Fence preceding filesystem writes using a temporary marker in `directory` before `deadline`.
    ///
    /// The caller supplies an absolute path to an existing writable, caller-owned administrative or temporary directory
    /// covered by this same watcher's single native stream. This creates and deletes a uniquely named file there; it
    /// never adds watches or chooses a directory inside the application's data. macOS supports
    /// this on local filesystems. Linux supports known local filesystems, including ext4, XFS,
    /// Btrfs, tmpfs, and overlayfs, and rejects network, FUSE, and unknown filesystems. Linux also
    /// verifies that mounts intersecting coverage have not changed. Other backends, and watch sets
    /// that include polled paths, return [`SynchronizeError::Unsupported`].
    ///
    /// A successful fence follows publication of the complete native batch containing the marker.
    /// Drain through its sequence in the same generation; any intervening loss requires a full
    /// scan. Marker cleanup can itself produce notifications. A deadline does not cancel an active
    /// native operation, and dropping the watcher waits for its control worker to finish.
    pub fn synchronize_at(
        &mut self,
        directory: &std::path::Path,
        deadline: Instant,
    ) -> std::result::Result<Fence, SynchronizeError> {
        let generation = lock(&self.state).fence()?.generation;
        self.synchronize_at_generation(directory, deadline, generation)
    }

    fn synchronize_at_generation(
        &mut self,
        directory: &std::path::Path,
        deadline: Instant,
        generation: u64,
    ) -> std::result::Result<Fence, SynchronizeError> {
        if !self.polled.is_empty() {
            return Err(SynchronizeError::Unsupported);
        }
        match &mut self.backend {
            WatcherBackend::Directory(Some(backend)) => backend.synchronize_at(directory, deadline, generation),
            _ => Err(SynchronizeError::Unsupported),
        }
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        // Ignore late callbacks from backends whose shutdown is asynchronous.
        {
            let mut state = lock(&self.state);
            state.registration = state.registration.wrapping_add(1);
        }
        self.clear_backends();
    }
}
