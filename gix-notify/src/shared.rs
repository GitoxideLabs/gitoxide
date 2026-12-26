use std::{
    collections::BTreeMap,
    fmt,
    path::{Path, PathBuf},
};

use gix_error::{ErrorExt, Result, ResultExt, message};
use gix_parallel::{Mutable, OwnShared, lock};

use crate::{Budget, EventKind, Loss, Options, PathKind, Watch, Watcher, WatcherBackend, queue};

type Queue = OwnShared<Mutable<queue::State>>;
type Pending = BTreeMap<usize, (Queue, BTreeMap<PathBuf, bool>)>;
type Subscribers = OwnShared<Mutable<BTreeMap<usize, Subscriber>>>;

/// A physical watch set shared by independent filesystem notification consumers.
///
/// Subscribe with [`Self::watcher()`] and give each subscriber its own watch set. The pool
/// installs the union, coalescing duplicate roots and paths already covered by a recursive
/// root. Each subscriber has its own bounded event queue and receives raw events relevant
/// to its paths. Replacing physical coverage can report [`Loss::PoolChanged`] to other subscribers.
/// Successful incremental subtree updates preserve every subscriber's queue.
#[derive(Clone)]
pub struct WatchPool {
    options: Options,
    directories: Registrations,
    files: Registrations,
}

#[derive(Clone)]
struct Registrations {
    physical: OwnShared<Mutable<Physical>>,
    subscribers: Subscribers,
    files_only: bool,
    batch: Option<OwnShared<Mutable<BatchState>>>,
}

enum BatchState {
    Collecting(Pending),
    /// Once the batch closes, all handles register immediately.
    Closed,
}

impl BatchState {
    fn close(&mut self) -> Pending {
        match std::mem::replace(self, Self::Closed) {
            Self::Collecting(pending) => pending,
            Self::Closed => Pending::new(),
        }
    }
}

struct Physical {
    watcher: Watcher,
    removal_batches: usize,
    pending_removals: bool,
}

/// Registrations collected through [`Self::pool()`] until [`Self::finish()`] or drop.
///
/// Dropping the batch installs pending watches for surviving subscribers. Dropping a
/// watcher first removes its pending registration. Use [`Self::finish()`] to receive
/// installation errors directly instead of relying on subscriber diagnostics.
#[must_use]
pub struct RegistrationBatch(WatchPool);

impl RegistrationBatch {
    /// Return a handle that collects registrations for this batch.
    /// The handle, its clones and their watchers register immediately once the batch closes.
    pub fn pool(&self) -> WatchPool {
        self.0.clone()
    }

    /// Install the pending directory and file watches, once per backend, before reading any baselines.
    ///
    /// Both backends are attempted even if one fails. Failed registrations queue
    /// [`Loss::BackendError`] and a diagnostic on affected subscriptions, including when
    /// the backend could still install the remaining watches and this method returns `Ok(())`.
    pub fn finish(self) -> Result {
        self.flush()
    }

    fn flush(&self) -> Result {
        self.0.directories.flush().and(self.0.files.flush())
    }
}

impl Drop for RegistrationBatch {
    fn drop(&mut self) {
        let _ = self.flush();
    }
}

struct RemovalBatch<'a>(&'a WatchPool);

impl Drop for RemovalBatch<'_> {
    fn drop(&mut self) {
        for registrations in self.0.registrations() {
            let mut physical = lock(&registrations.physical);
            physical.removal_batches -= 1;
            if physical.removal_batches == 0 && physical.pending_removals {
                registrations.refresh(&mut physical);
            }
        }
    }
}

impl fmt::Debug for WatchPool {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("WatchPool")
            .field("options", &self.options)
            .finish_non_exhaustive()
    }
}

impl Default for WatchPool {
    fn default() -> Self {
        Self::with_options(Options::default())
    }
}

impl WatchPool {
    /// Create a pool with the supplied backend policy and per-subscriber queue limits.
    pub fn new(options: Options) -> Result<Self> {
        options.validate()?;
        Ok(Self::with_options(options))
    }

    fn with_options(options: Options) -> Self {
        Self {
            options,
            directories: Registrations::new(options, WatcherBackend::Directory(None)),
            files: Registrations::new(options, WatcherBackend::Files(Default::default())),
        }
    }

    /// Create a subscriber with an empty watch set. Dropping it releases its registrations.
    ///
    /// Use absolute paths. The pool resolves them at registration to route events using physical
    /// paths. Synchronization fences are unsupported for a subscriber. Wake callbacks may
    /// inspect readiness but must not change watch registrations.
    pub fn watcher(&self) -> Watcher {
        self.directories.subscribe(self.options)
    }

    /// Collect registrations from independent consumers for one physical update.
    ///
    /// Give each consumer a [`RegistrationBatch::pool()`] handle and let it discover and
    /// submit its paths. The original pool and existing subscriptions stay live. Paths are
    /// validated on submission, but success does not mean that coverage is in place.
    ///
    /// Call [`RegistrationBatch::finish()`] or drop the batch before consumers read their
    /// initial state. Changes during discovery may not generate events, so recheck any
    /// watch sets derived from that state after installation.
    pub fn defer_registrations(&self) -> RegistrationBatch {
        let mut pool = self.clone();
        for registrations in [&mut pool.directories, &mut pool.files] {
            registrations.batch = Some(OwnShared::new(Mutable::new(BatchState::Collecting(Pending::new()))));
        }
        RegistrationBatch(pool)
    }

    /// Batch the physical removal of subscriptions, for example while dropping many watcher owners.
    ///
    /// Dropped watchers stop receiving events immediately. The pool updates physical coverage
    /// when the last guard is dropped, or earlier if a registration replaces the watch set.
    /// This applies to all clones and threads sharing this pool. Keep the guard short-lived.
    #[must_use]
    pub fn defer_removals(&self) -> impl Drop + '_ {
        for registrations in self.registrations() {
            lock(&registrations.physical).removal_batches += 1;
        }
        RemovalBatch(self)
    }

    fn registrations(&self) -> impl Iterator<Item = &Registrations> {
        [&self.directories, &self.files].into_iter()
    }

    /// Create one subscriber per watch set, in input order, installing their union in one update.
    ///
    /// Each nonempty set starts with [`Loss::WatchSetChanged`] on installation. A handle from
    /// [`RegistrationBatch::pool()`] defers installation until [`RegistrationBatch::finish()`] or drop.
    /// Existing subscribers can receive [`Loss::PoolChanged`] if physical coverage changes.
    /// Paths follow the rules of [`Self::watcher()`].
    pub fn watchers(&self, sets: impl IntoIterator<Item = impl IntoIterator<Item = Watch>>) -> Result<Vec<Watcher>> {
        let paths = sets
            .into_iter()
            .map(|set| self.directories.paths(set))
            .collect::<Result<Vec<_>>>()?;
        let watchers: Vec<_> = paths.iter().map(|_| self.watcher()).collect();
        self.directories
            .replace(watchers.iter().map(|watcher| &watcher.state).zip(paths))?;
        Ok(watchers)
    }

    /// Subscribe to individual file names as with [`Watcher::new_for_files()`], including
    /// symlinks and absent files. These subscribers share coverage independently of
    /// directory subscriptions. Changing the set of distinct names can invalidate other file subscribers.
    pub fn watcher_for_files(&self) -> Watcher {
        self.files.subscribe(self.options)
    }

    /// Create an asynchronous [file subscriber](Self::watcher_for_files).
    #[cfg(feature = "async")]
    pub fn watcher_for_files_async(&self) -> Result<crate::asynchronous::Watcher> {
        crate::asynchronous::Watcher::from_watcher(self.watcher_for_files())
    }

    /// Create a subscriber whose registrations and release run off the executor thread.
    #[cfg(feature = "async")]
    pub fn watcher_async(&self) -> Result<crate::asynchronous::Watcher> {
        crate::asynchronous::Watcher::from_watcher(self.watcher())
    }
}

impl Registrations {
    fn new(options: Options, backend: WatcherBackend) -> Self {
        let files_only = matches!(backend, WatcherBackend::Files(_));
        let state = OwnShared::new(Mutable::new(queue::State::new(options)));
        let subscribers = Subscribers::default();
        let mut watcher = Watcher::with_state(options, state.clone());
        watcher.backend = backend;
        let source = OwnShared::downgrade(&state);
        let routes = OwnShared::downgrade(&subscribers);
        watcher.set_waker(move || {
            if let (Some(source), Some(routes)) = (source.upgrade(), routes.upgrade()) {
                distribute(&source, &routes, files_only);
            }
        });
        Self {
            physical: OwnShared::new(Mutable::new(Physical {
                watcher,
                removal_batches: 0,
                pending_removals: false,
            })),
            subscribers,
            files_only,
            batch: None,
        }
    }

    fn subscribe(&self, options: Options) -> Watcher {
        let state = OwnShared::new(Mutable::new(queue::State::new(options)));
        let mut watcher = Watcher::with_state(options, state.clone());
        watcher.subscription = Some(Subscription {
            pool: self.clone(),
            state,
        });
        watcher
    }

    fn union(subscribers: &BTreeMap<usize, Subscriber>, excluding: Option<(usize, &Path)>) -> BTreeMap<PathBuf, bool> {
        let mut union = BTreeMap::<PathBuf, bool>::new();
        for (&key, subscriber) in subscribers {
            for (path, &recursive) in &subscriber.paths {
                if excluding.is_some_and(|(owner, root)| owner == key && path.starts_with(root)) {
                    continue;
                }
                *union.entry(path.clone()).or_default() |= recursive;
            }
        }
        union
    }

    fn refresh(&self, physical: &mut Physical) {
        physical.pending_removals = false;
        if let Err(error) = self.replace_union(&mut physical.watcher) {
            let queues: Vec<_> = lock(&self.subscribers)
                .values()
                .map(|subscriber| subscriber.state.clone())
                .collect();
            for queue in queues {
                report_loss(&queue, &error);
            }
        }
    }

    fn replace_union(&self, watcher: &mut Watcher) -> Result {
        let union = Self::union(&lock(&self.subscribers), None);
        let mut replace = |paths: &_| watcher.replace_paths(paths, crate::backend::polling::requires_polling, true);
        replace(&union).or_else(|error| {
            if self.files_only {
                // Missing names are valid file registrations.
                return Err(error);
            }
            // A stale root from another subscriber must not prevent unrelated roots from recovering.
            let surviving: BTreeMap<_, _> = union
                .iter()
                .filter(|(path, _)| {
                    !matches!(
                        std::fs::metadata(path),
                        Err(error) if matches!(
                            error.kind(),
                            std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                        )
                    )
                })
                .map(|(path, &recursive)| (path.clone(), recursive))
                .collect();
            if surviving.len() == union.len() {
                return Err(error);
            }
            replace(&surviving)?;
            let queues: Vec<_> = lock(&self.subscribers)
                .values()
                .filter(|subscriber| subscriber.paths.keys().any(|path| !surviving.contains_key(path)))
                .map(|subscriber| subscriber.state.clone())
                .collect();
            for queue in queues {
                report_loss(&queue, &error);
            }
            Ok(())
        })
    }
}

struct Subscriber {
    paths: BTreeMap<PathBuf, bool>,
    state: Queue,
    replacing: bool,
}

impl Subscriber {
    fn matches(&self, path: &Path, may_affect_descendants: bool) -> bool {
        path.ancestors().enumerate().any(|(depth, ancestor)| {
            self.paths
                .get(ancestor)
                .is_some_and(|&recursive| recursive || depth <= 1)
        }) || may_affect_descendants
            && self
                .paths
                .range(path.to_owned()..)
                .next()
                .is_some_and(|(root, _)| root.starts_with(path))
    }
}

pub(crate) struct Subscription {
    pool: Registrations,
    state: Queue,
}

impl Subscription {
    fn key(&self) -> usize {
        OwnShared::as_ptr(&self.state) as usize
    }

    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    pub(crate) fn try_add_subtrees(&mut self, additions: &[Watch]) -> bool {
        let watcher = &mut lock(&self.pool.physical).watcher;
        // The watcher lock serializes registration changes. Leave routing unlocked while the
        // native worker finishes any pending publication. The new baseline follows this call.
        let subscribers = lock(&self.pool.subscribers);
        if !subscribers.contains_key(&self.key()) {
            return false;
        }
        #[cfg(any(target_os = "linux", windows))]
        drop(subscribers);
        if !watcher.try_expand_filter(additions) {
            return false;
        }
        #[cfg(any(target_os = "linux", windows))]
        let subscribers = lock(&self.pool.subscribers);
        let mut subscribers = subscribers;
        let subscriber = subscribers.get_mut(&self.key()).expect("registration is locked");
        Watcher::extend_paths(&mut subscriber.paths, additions.iter());
        true
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn try_remove_subtree(&mut self, path: &Path) -> bool {
        let watcher = &mut lock(&self.pool.physical).watcher;
        let key = self.key();
        let subscribers = lock(&self.pool.subscribers);
        if !subscribers
            .get(&key)
            .is_some_and(|subscriber| subscriber.paths.contains_key(path))
            || lock(&watcher.state).needs_restart
        {
            return false;
        }
        // Only registrations beneath this prefix can be exposed by its removal.
        let retained = (!watcher.covered_recursively(path)).then(|| {
            let mut retained = BTreeMap::new();
            for (_, other) in subscribers.iter().filter(|(owner, _)| **owner != key) {
                for (child, &recursive) in other
                    .paths
                    .range(path.to_owned()..)
                    .take_while(|(child, _)| child.starts_with(path))
                {
                    *retained.entry(child.clone()).or_default() |= recursive;
                }
            }
            retained
        });
        drop(subscribers);
        if let Some(retained) = retained
            && !watcher.try_replace_subtree(path, &retained)
        {
            return false;
        }
        let mut subscribers = lock(&self.pool.subscribers);
        let subscriber = subscribers.get_mut(&key).expect("registration is locked");
        subscriber.paths.retain(|watch, _| !watch.starts_with(path));
        true
    }

    #[cfg(any(target_os = "macos", windows))]
    pub(crate) fn try_remove_subtree(&mut self, path: &Path) -> bool {
        let watcher = &mut lock(&self.pool.physical).watcher;
        let subscribers = lock(&self.pool.subscribers);
        let key = self.key();
        // A recursive ancestor already subsumes every watch being removed. Otherwise the
        // remaining union may need to expose narrower watches from other subscribers.
        let covered = watcher
            .desired
            .iter()
            .any(|watch| watch.recursive && path != watch.path && path.starts_with(&watch.path));
        let Some(subscriber) = subscribers.get(&key) else {
            return false;
        };
        if !subscriber.paths.contains_key(path) || lock(&watcher.state).needs_restart {
            return false;
        }
        let remaining = (!covered).then(|| Registrations::union(&subscribers, Some((key, path))));
        #[cfg(windows)]
        drop(subscribers);
        if let Some(remaining) = remaining
            && !watcher.try_update_native(Watcher::reduced_watches(&remaining).collect())
        {
            return false;
        }
        #[cfg(windows)]
        let subscribers = lock(&self.pool.subscribers);
        let mut subscribers = subscribers;
        subscribers
            .get_mut(&key)
            .expect("registration is locked")
            .paths
            .retain(|watch, _| !watch.starts_with(path));
        true
    }

    pub(crate) fn replace(&mut self, watches: impl IntoIterator<Item = Watch>) -> Result {
        self.pool.replace([(&self.state, self.pool.paths(watches)?)])?;
        if lock(&self.state).is_ready() {
            queue::wake(&self.state);
        }
        Ok(())
    }
}

impl Registrations {
    fn paths(&self, watches: impl IntoIterator<Item = Watch>) -> Result<BTreeMap<PathBuf, bool>> {
        let mut paths = BTreeMap::<PathBuf, bool>::new();
        for Watch { path, recursive } in watches {
            if !path.is_absolute() {
                return Err(message!("watched path must be absolute: {}", path.display()).validation_error());
            }
            if self.files_only {
                if recursive {
                    return Err(gix_error::validation("file path watches must be non-recursive").raise());
                }
                paths.insert(path, false);
                continue;
            }
            let physical = path
                .canonicalize()
                .or_raise(|| message!("could not resolve watched path {}", path.display()))?;
            paths
                .entry(physical)
                .and_modify(|existing| *existing |= recursive)
                .or_insert(recursive);
        }

        Ok(paths)
    }

    fn replace<'a>(&self, updates: impl IntoIterator<Item = (&'a Queue, BTreeMap<PathBuf, bool>)>) -> Result {
        if let Some(batch) = &self.batch
            && let BatchState::Collecting(registrations) = &mut *lock(batch)
        {
            for (state, paths) in updates {
                let key = OwnShared::as_ptr(state) as usize;
                if paths.is_empty() {
                    registrations.remove(&key);
                } else {
                    registrations.insert(key, (state.clone(), paths));
                }
            }
            return Ok(());
        }
        self.install(updates)
    }

    fn flush(&self) -> Result {
        // Serialize installation with concurrent replace and drop on these handles.
        let mut batch = lock(self.batch.as_ref().expect("only registration batches flush"));
        let registrations = batch.close();
        if registrations.is_empty() {
            return Ok(());
        }
        let (states, paths): (Vec<_>, Vec<_>) = registrations.into_values().unzip();
        let result = self.install(states.iter().zip(paths));
        drop(batch);
        for state in states {
            match &result {
                Ok(()) => queue::wake(&state),
                Err(error) => report_loss(&state, error),
            }
        }
        result
    }

    fn install<'a>(&self, updates: impl IntoIterator<Item = (&'a Queue, BTreeMap<PathBuf, bool>)>) -> Result {
        let mut physical = lock(&self.physical);
        let mut previous = Vec::new();
        {
            let mut subscribers = lock(&self.subscribers);
            for (state, paths) in updates {
                let key = OwnShared::as_ptr(state) as usize;
                if subscribers
                    .get(&key)
                    .map_or(paths.is_empty(), |existing| existing.paths == paths)
                {
                    continue;
                }
                lock(state).invalidate(Loss::WatchSetChanged);
                let old = subscribers.insert(
                    key,
                    Subscriber {
                        paths,
                        state: state.clone(),
                        replacing: true,
                    },
                );
                previous.push((key, old));
            }
            // New subscribers only grow coverage. Check just their paths against the
            // retained native roots. Workers may publish events while adding watches.
            #[cfg(any(target_os = "linux", target_os = "macos", windows))]
            if matches!(physical.watcher.backend, WatcherBackend::Directory(Some(_)))
                && physical.watcher.polled.is_empty()
                && !physical.pending_removals
                && !previous.is_empty()
                && previous.iter().all(|(_, old)| old.is_none())
            {
                let additions: Vec<_> = previous
                    .iter()
                    .flat_map(|(key, _)| &subscribers[key].paths)
                    .map(|(path, &recursive)| Watch {
                        path: path.clone(),
                        recursive,
                    })
                    .collect();
                drop(subscribers);
                if physical.watcher.try_add_subtrees(&additions) {
                    let mut subscribers = lock(&self.subscribers);
                    for (key, _) in previous {
                        subscribers.get_mut(&key).expect("registration is locked").replacing = false;
                    }
                    return Ok(());
                }
            }
        }
        let replacement = self.replace_union(&mut physical.watcher);
        if replacement.is_ok() {
            physical.pending_removals = false;
        }
        if !previous.is_empty() {
            {
                let mut subscribers = lock(&self.subscribers);
                for (key, old) in previous {
                    if replacement.is_ok() {
                        // Physical replacement wakes the router synchronously before returning.
                        subscribers.get_mut(&key).expect("registration is locked").replacing = false;
                    } else if let Some(old) = old {
                        subscribers.insert(key, old);
                    } else {
                        subscribers.remove(&key);
                    }
                }
            }
            if replacement.is_err() {
                self.refresh(&mut physical);
            }
        }
        replacement
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        if let Some(batch) = &self.pool.batch
            && let BatchState::Collecting(registrations) = &mut *lock(batch)
        {
            registrations.remove(&self.key());
            return;
        }
        let mut physical = lock(&self.pool.physical);
        if lock(&self.pool.subscribers).remove(&self.key()).is_some() {
            if physical.removal_batches == 0 {
                self.pool.refresh(&mut physical);
            } else {
                physical.pending_removals = true;
            }
        }
    }
}

fn report_loss(queue: &Queue, error: &crate::Error) {
    {
        let mut state = lock(queue);
        state.invalidate(Loss::BackendError);
        state.error = Some(message!("shared filesystem watcher failed: {error:#}").conflict_error());
    }
    queue::wake(queue);
}

fn distribute(source: &Queue, subscribers: &Subscribers, files_only: bool) {
    let queues = {
        let subscribers = lock(subscribers);
        let batch = lock(source).drain(Budget {
            max_events: usize::MAX,
            max_bytes: usize::MAX,
        });
        let mut queues = Vec::new();
        for subscriber in subscribers.values().filter(|subscriber| !subscriber.paths.is_empty()) {
            let events: Vec<_> = batch
                .events
                .iter()
                .filter(|event| {
                    if files_only {
                        return event.paths.iter().any(|path| subscriber.paths.contains_key(path));
                    }
                    // Windows may widen an unresolved name to a parent modification.
                    let may_affect_descendants = cfg!(windows) && event.path_kind == PathKind::Directory
                        || event.path_kind != PathKind::File
                            && matches!(
                                event.kind,
                                EventKind::Create | EventKind::Remove | EventKind::Rename | EventKind::Any
                            );
                    event
                        .paths
                        .iter()
                        .any(|path| subscriber.matches(path, may_affect_descendants))
                })
                .cloned()
                .collect();
            if events.is_empty() && batch.loss.is_none() && batch.error.is_none() {
                continue;
            }
            let mut state = lock(&subscriber.state);
            if let Some(loss) = batch.loss {
                state.invalidate(match loss {
                    Loss::WatchSetChanged if !subscriber.replacing => Loss::PoolChanged,
                    loss => loss,
                });
            }
            if let Some(error) = &batch.error {
                state.error = Some(message!("shared filesystem watcher failed: {error:#}").conflict_error());
            }
            state.publish(events);
            queues.push(subscriber.state.clone());
        }
        queues
    };
    for queue in queues {
        queue::wake(&queue);
    }
}
