//! One control thread owns the FSEvents streams. A serial dispatch queue publishes complete
//! native callbacks and acknowledges observed markers.
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::{CStr, CString, OsStr, c_void},
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Component, Path, PathBuf},
    ptr::NonNull,
    sync::mpsc::{self, SyncSender},
    thread::JoinHandle,
    time::Instant,
};

use dispatch2::{DispatchQueue, DispatchRetained};
use gix_error::{ErrorExt, Result, ResultExt, conflict, message, validation};
use gix_parallel::{Mutable, MutableOnDemand, OwnShared, WeakShared, get_mut, get_ref, lock};
use objc2_core_foundation::{
    CFIndex, CFMutableArray, CFRetained, CFString, CFURL, CFURLPathStyle, kCFTypeArrayCallBacks,
};
use objc2_core_services as fs;
use std::io::Write;

use crate::{Event, EventKind, Fence, Loss, PathKind, SynchronizeError, Watch, queue};

mod mounts;

// SDK event flags through ItemCloned occupy bits 0 through 22. Treat future bits as loss.
const KNOWN_FLAGS: u32 = 0x007f_ffff;

enum Command {
    Replace(Vec<Watch>, SyncSender<Result<WeakShared<Context>>>),
    Roots(Vec<Watch>, SyncSender<bool>),
    Synchronize {
        directory: PathBuf,
        generation: u64,
        deadline: Instant,
        reply: SyncSender<std::result::Result<Fence, SynchronizeError>>,
    },
}

pub(crate) struct Backend {
    commands: Option<SyncSender<Command>>,
    worker: Option<JoinHandle<()>>,
    context: WeakShared<Context>,
}

impl Backend {
    pub(crate) fn new(watches: &[Watch], sender: queue::Sender, options: crate::Options, pooled: bool) -> Result<Self> {
        let (commands, receive) = mpsc::sync_channel(1);
        let (ready, initialized) = mpsc::sync_channel(1);
        let watches = watches.to_vec();
        let worker = std::thread::Builder::new()
            .name("gix-notify FSEvents".into())
            .spawn(move || {
                let sender = OwnShared::new(sender);
                let mut stream = Some(match Stream::new(&watches, sender.clone(), pooled) {
                    Ok(stream) => {
                        let _ = ready.send(Ok(OwnShared::downgrade(&stream.context)));
                        stream
                    }
                    Err(error) => {
                        let _ = ready.send(Err(error));
                        return;
                    }
                });
                let mut checked = Instant::now();
                loop {
                    // WatchRoot retains ancestor descriptors; instead inspect only native roots.
                    // Check elapsed time even when commands keep the worker busy.
                    if options
                        .root_check_interval
                        .is_some_and(|interval| checked.elapsed() >= interval)
                    {
                        let _ = check_roots(&mut stream, &sender);
                        checked = Instant::now();
                    }
                    let command = match options.root_check_interval {
                        Some(interval) => receive.recv_timeout(interval.saturating_sub(checked.elapsed())),
                        None => receive.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected),
                    };
                    match command {
                        Ok(Command::Roots(watches, reply)) => {
                            let updated = stream
                                .as_mut()
                                .is_some_and(|current| current.update_roots(&watches).is_ok());
                            let _ = reply.send(updated);
                        }
                        Ok(Command::Replace(watches, reply)) => {
                            // Outer Watcher already invalidated coverage. Fully tear down the old
                            // stream before reusing callback state for the new registration.
                            drop(stream.take());
                            match Stream::new(&watches, sender.clone(), pooled) {
                                Ok(replacement) => {
                                    let _ = reply.send(Ok(OwnShared::downgrade(&replacement.context)));
                                    stream = Some(replacement);
                                }
                                Err(error) => {
                                    let _ = reply.send(Err(error));
                                    return;
                                }
                            }
                        }
                        Ok(Command::Synchronize {
                            directory,
                            generation,
                            deadline,
                            reply,
                        }) => {
                            if Instant::now() >= deadline {
                                let _ = reply.send(Err(SynchronizeError::TimedOut));
                                continue;
                            }
                            let result = check_roots(&mut stream, &sender).and_then(|()| {
                                let result = stream
                                    .as_ref()
                                    .ok_or(SynchronizeError::CoverageLost)?
                                    .synchronize_at(&directory, generation, deadline);
                                check_roots(&mut stream, &sender)?;
                                result
                            });
                            let _ = reply.send(result);
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                }
            })
            .or_raise(|| message("could not start the FSEvents control worker"))?;
        let mut out = Self {
            commands: Some(commands),
            worker: Some(worker),
            context: WeakShared::new(),
        };
        out.context = initialized
            .recv()
            .or_raise(|| conflict("FSEvents stopped during initialization"))??;
        Ok(out)
    }

    pub(crate) fn replace(&mut self, watches: &[Watch]) -> Result {
        let (reply, receive) = mpsc::sync_channel(1);
        let Some(commands) = self.commands.as_ref() else {
            return Err(conflict("FSEvents control worker has stopped").raise());
        };
        commands
            .send(Command::Replace(watches.to_vec(), reply))
            .or_raise(|| conflict("FSEvents stopped before replacing its roots"))?;
        self.context = receive
            .recv()
            .or_raise(|| conflict("FSEvents stopped while replacing its roots"))??;
        Ok(())
    }

    pub(crate) fn update_roots(&self, watches: &[Watch]) -> bool {
        let (reply, receive) = mpsc::sync_channel(1);
        self.commands
            .as_ref()
            .is_some_and(|commands| commands.send(Command::Roots(watches.to_vec(), reply)).is_ok())
            && receive.recv() == Ok(true)
    }

    /// Grow a canonical directory filter without changing the stream's roots.
    pub(crate) fn extend_filter(&self, current: &mut Vec<Watch>, additions: &[Watch]) -> bool {
        let Some(context) = self.context.upgrade() else {
            return false;
        };
        let covered = {
            let roots = get_ref(&context.roots);
            additions
                .iter()
                .all(|watch| roots.iter().any(|root| watch.path.starts_with(&root.path)))
        };
        if !context.canonical || !covered || context.verify_roots().is_err() {
            return false;
        }
        let mut watches = get_mut(&context.watches);
        if !get_ref(&context.roots)
            .iter()
            .all(|root| watches.contains_key(&root.path))
        {
            return false;
        }
        for watch in additions {
            let pos = current.partition_point(|old| old.path < watch.path);
            // In a reduced, path-sorted set only the preceding watch can cover this path.
            if pos > 0 && current[pos - 1].recursive && watch.path.starts_with(&current[pos - 1].path) {
                continue;
            }
            if watch.recursive {
                let end = pos + current[pos..].partition_point(|old| old.path.starts_with(&watch.path));
                for old in current.splice(pos..end, [watch.clone()]) {
                    watches.remove(&old.path);
                }
            } else if current.get(pos).is_none_or(|old| old.path != watch.path) {
                current.insert(pos, watch.clone());
            } else {
                continue;
            }
            watches.insert(watch.path.clone(), watch.recursive);
        }
        true
    }

    /// The caller supplies canonical paths and reconciles newly covered contents.
    pub(crate) fn update_filter(&self, requested: &[Watch]) -> bool {
        let Some(context) = self.context.upgrade() else {
            return false;
        };
        // Both lists are sorted by path. Each retained root must precede all its descendants.
        let mut watches = requested.iter().peekable();
        for root in get_ref(&context.roots).iter() {
            if watches.next().is_none_or(|watch| watch.path != root.path) {
                return false;
            }
            while watches.next_if(|watch| watch.path.starts_with(&root.path)).is_some() {}
        }
        if !context.canonical || watches.next().is_some() || context.verify_roots().is_err() {
            return false;
        }
        let logical = requested
            .iter()
            .map(|watch| (watch.path.clone(), watch.recursive))
            .collect();
        *get_mut(&context.watches) = logical;
        true
    }

    pub(crate) fn remove_subtree(&self, path: &Path) -> bool {
        let Some(context) = self.context.upgrade() else {
            return false;
        };
        let mut watches = get_mut(&context.watches);
        if !context.canonical
            || !watches.contains_key(path)
            || !path.ancestors().skip(1).any(|parent| watches.contains_key(parent))
        {
            return false;
        }
        watches.retain(|watch, _| !watch.starts_with(path));
        true
    }

    pub(crate) fn synchronize_at(
        &mut self,
        directory: &Path,
        deadline: Instant,
        generation: u64,
    ) -> std::result::Result<Fence, SynchronizeError> {
        if Instant::now() >= deadline {
            return Err(SynchronizeError::TimedOut);
        }
        let (reply, receive) = mpsc::sync_channel(1);
        let commands = self.commands.as_ref().ok_or(SynchronizeError::Stopped)?;
        commands
            .try_send(Command::Synchronize {
                directory: directory.to_owned(),
                generation,
                deadline,
                reply,
            })
            .map_err(|error| match error {
                mpsc::TrySendError::Full(_) => SynchronizeError::Busy,
                mpsc::TrySendError::Disconnected(_) => SynchronizeError::Stopped,
            })?;
        wait_for_fence(&receive, deadline)
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        // Closing the command channel stops the worker and tears down the stream.
        self.commands = None;
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn wait_for_fence(
    receive: &mpsc::Receiver<std::result::Result<Fence, SynchronizeError>>,
    deadline: Instant,
) -> std::result::Result<Fence, SynchronizeError> {
    let fence = receive
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .map_err(|error| match error {
            mpsc::RecvTimeoutError::Timeout => SynchronizeError::TimedOut,
            mpsc::RecvTimeoutError::Disconnected => SynchronizeError::Stopped,
        })??;
    if Instant::now() >= deadline {
        return Err(SynchronizeError::TimedOut);
    }
    Ok(fence)
}

fn check_roots(stream: &mut Option<Stream>, sender: &queue::Sender) -> std::result::Result<(), SynchronizeError> {
    let current = stream.as_ref().ok_or(SynchronizeError::CoverageLost)?;
    if let Err(error) = current.context.verify_roots() {
        // Drain callbacks before reporting loss, and retain the worker's sender until replacement.
        *stream = None;
        sender.publish(Vec::new(), Some(Loss::BackendError), Some(error));
        return Err(SynchronizeError::CoverageLost);
    }
    Ok(())
}

struct PendingFence {
    path: PathBuf,
    generation: u64,
    reply: SyncSender<std::result::Result<Fence, SynchronizeError>>,
}

struct Context {
    roots: MutableOnDemand<Vec<Root>>,
    // Aliases can share a logical watch. Only one-to-one registrations can be edited
    // in place, and all such edits preserve canonical paths.
    canonical: bool,
    pending: Mutable<Option<PendingFence>>,
    sender: OwnShared<queue::Sender>,
    watches: MutableOnDemand<BTreeMap<PathBuf, bool>>,
}

fn accepts(watches: &BTreeMap<PathBuf, bool>, path: &Path) -> bool {
    watches.contains_key(path)
        || path.parent().is_some_and(|parent| watches.contains_key(parent))
        || path
            .ancestors()
            .skip(2)
            .any(|parent| watches.get(parent) == Some(&true))
}

fn subtree_intersects(watches: &BTreeMap<PathBuf, bool>, path: &Path) -> bool {
    if !path.is_absolute() || path.components().any(|part| part == Component::ParentDir) {
        return true;
    }
    watches.iter().any(|(watch, recursive)| {
        let mut parts = path.components();
        for part in watch.components() {
            let Some(actual) = parts.next() else {
                return true;
            };
            let expected = part.as_os_str().as_bytes();
            let actual = actual.as_os_str().as_bytes();
            // Native paths may use case or Unicode aliases. Require a provable mismatch.
            if expected.is_ascii() && actual.is_ascii() && !expected.eq_ignore_ascii_case(actual) {
                return false;
            }
        }
        *recursive || parts.nth(1).is_none()
    })
}

#[derive(Clone)]
struct Root {
    path: PathBuf,
    identity: (u64, u64),
}

struct Stream {
    sources: BTreeMap<PathBuf, Source>,
    callback_queue: DispatchRetained<DispatchQueue>,
    context: OwnShared<Context>,
    local: bool,
}

struct Source {
    stream: fs::FSEventStreamRef,
    callback_queue: DispatchRetained<DispatchQueue>,
    started: bool,
    _paths: CFRetained<CFMutableArray>,
}

impl Stream {
    fn new(watches: &[Watch], sender: OwnShared<queue::Sender>, pooled: bool) -> Result<Self> {
        let mut logical = BTreeMap::new();
        let mut directories = BTreeSet::new();
        let mut local = true;
        for watch in watches {
            let path = watch
                .path
                .canonicalize()
                .or_raise(|| message!("could not resolve watched path {}", watch.path.display()))?;
            let metadata =
                std::fs::metadata(&path).or_raise(|| message!("could not inspect watched path {}", path.display()))?;
            local &= is_local(&path)?;
            let directory = if metadata.is_dir() {
                path.clone()
            } else {
                path.parent()
                    .ok_or_else(|| validation("a watched file has no parent directory").raise())?
                    .to_owned()
            };
            logical
                .entry(path)
                .and_modify(|recursive| *recursive |= watch.recursive)
                .or_insert(watch.recursive);
            directories.insert(directory);
        }
        let directories: Vec<_> = directories
            .iter()
            .filter(|path| !path.ancestors().skip(1).any(|parent| directories.contains(parent)))
            .cloned()
            .collect();
        let mut roots = Vec::new();
        for path in directories {
            roots.push(Root {
                identity: identity(&path)?,
                path,
            });
        }
        let context = OwnShared::new(Context {
            roots: MutableOnDemand::new(roots),
            canonical: logical
                .iter()
                .eq(watches.iter().map(|watch| (&watch.path, &watch.recursive))),
            pending: Mutable::new(None),
            sender,
            watches: MutableOnDemand::new(logical),
        });
        let callback_queue = DispatchQueue::new("org.gitoxide.notify", None);
        let mut sources = BTreeMap::new();
        {
            // A standalone fence must span all roots on a single stream. Pooled watchers
            // have no fences and can keep independent streams alive across root changes.
            let roots = get_ref(&context.roots);
            for group in roots.chunks(if pooled { 1 } else { usize::MAX }) {
                sources.insert(
                    group[0].path.clone(),
                    Source::new(group, &context, callback_queue.clone())?,
                );
            }
        }
        Ok(Self {
            sources,
            callback_queue,
            context,
            local,
        })
    }

    fn update_roots(&mut self, watches: &[Watch]) -> Result {
        if !self.context.canonical {
            return Err(conflict("cannot update aliased roots in place").raise());
        }
        let logical: BTreeMap<_, _> = watches.iter().map(|w| (w.path.clone(), w.recursive)).collect();
        let previous = get_ref(&self.context.roots);
        let mut roots = Vec::new();
        let mut additions = BTreeMap::new();
        for path in logical.keys() {
            if path.ancestors().skip(1).any(|parent| logical.contains_key(parent)) {
                continue;
            }
            if let Ok(index) = previous.binary_search_by(|root| root.path.cmp(path)) {
                roots.push(previous[index].clone());
                continue;
            }
            // A file watch can make its parent the native root for a sibling directory.
            // Moving that directory to a new stream could strand events on the old one.
            if get_ref(&self.context.watches).contains_key(path) {
                return Err(conflict("cannot move a retained watch to another FSEvents stream in place").raise());
            }
            if !path.canonicalize().is_ok_and(|physical| physical == *path) {
                return Err(conflict("expected canonical directory roots").raise());
            }
            let root = Root {
                identity: identity(path)?,
                path: path.clone(),
            };
            let source = Source::new(std::slice::from_ref(&root), &self.context, self.callback_queue.clone())?;
            additions.insert(path.clone(), source);
            roots.push(root);
        }
        drop(previous);
        // Keep the original identities of retained roots. A replacement at the same path
        // must still trigger recovery, even during an unrelated subscription change.
        Root::verify(&roots)?;
        self.sources.retain(|path, _| logical.contains_key(path));
        *get_mut(&self.context.watches) = logical;
        *get_mut(&self.context.roots) = roots;
        self.sources.append(&mut additions);
        Ok(())
    }
}

impl Source {
    fn new(
        roots: &[Root],
        context: &OwnShared<Context>,
        callback_queue: DispatchRetained<DispatchQueue>,
    ) -> Result<Self> {
        let paths = unsafe {
            // SAFETY: callbacks describe ordinary retained CF objects; no borrowed data escapes.
            CFMutableArray::new(None, 0, &kCFTypeArrayCallBacks)
        }
        .ok_or_else(|| message("could not create the Core Foundation watch path array").raise())?;
        for root in roots {
            let string = path_string(&root.path)?;
            unsafe {
                // SAFETY: paths is a mutable CFArray and string is a live CFString. The array retains it.
                CFMutableArray::append_value(Some(&paths), CFRetained::as_ptr(&string).as_ptr().cast());
            }
        }
        let mut native_context = fs::FSEventStreamContext {
            version: 0,
            info: OwnShared::as_ptr(context).cast_mut().cast(),
            retain: Some(retain_context),
            release: Some(release_context),
            copyDescription: None,
        };
        let stream = unsafe {
            // SAFETY: paths and context remain alive; context retain/release manage its native ownership.
            fs::FSEventStreamCreate(
                None,
                Some(callback),
                &mut native_context,
                &paths,
                fs::kFSEventStreamEventIdSinceNow,
                0.01,
                fs::kFSEventStreamCreateFlagFileEvents | fs::kFSEventStreamCreateFlagNoDefer,
            )
        };
        if stream.is_null() {
            return Err(message("could not create an FSEvents stream").raise());
        }
        unsafe {
            // SAFETY: the queue is serial, active, retained for the entire scheduled stream lifetime.
            fs::FSEventStreamSetDispatchQueue(stream, Some(&callback_queue));
        }
        let mut out = Self {
            stream,
            callback_queue,
            started: false,
            _paths: paths,
        };
        out.started = unsafe {
            // SAFETY: the stream has been scheduled, and control operations stay on this worker.
            fs::FSEventStreamStart(out.stream)
        };
        if !out.started {
            return Err(message("the FSEvents service refused to start the stream").raise());
        }
        Ok(out)
    }
}

impl Stream {
    fn synchronize_at(
        &self,
        directory: &Path,
        generation: u64,
        deadline: Instant,
    ) -> std::result::Result<Fence, SynchronizeError> {
        if !self.local
            || mounts::has_nonlocal_coverage(&get_ref(&self.context.watches))
                .map_err(|error| self.marker_error(error))?
        {
            return Err(SynchronizeError::Unsupported);
        }
        self.context.sender.fence(generation)?;
        let directory = directory.canonicalize().map_err(|error| self.marker_error(error))?;
        if !get_ref(&self.context.roots)
            .iter()
            .any(|root| directory.starts_with(&root.path))
        {
            return Err(SynchronizeError::Unsupported);
        }
        if !is_local(&directory).map_err(|error| {
            self.context.sender.publish(Vec::new(), Some(Loss::Rescan), Some(error));
            SynchronizeError::CoverageLost
        })? {
            return Err(SynchronizeError::Unsupported);
        }
        let anchor_identity = identity(&directory).map_err(|error| {
            self.context.sender.publish(Vec::new(), Some(Loss::Rescan), Some(error));
            SynchronizeError::CoverageLost
        })?;
        if Instant::now() >= deadline {
            return Err(SynchronizeError::TimedOut);
        }
        let mut cookie = tempfile::Builder::new()
            .prefix(".gix-notify-sync-")
            .tempfile_in(&directory)
            .map_err(|error| self.marker_error(error))?;
        let (reply, receive) = mpsc::sync_channel(1);
        *lock(&self.context.pending) = Some(PendingFence {
            path: cookie.path().to_owned(),
            generation,
            reply,
        });
        // Creation already follows the caller's filesystem writes. Writing after installing the
        // pending marker also guarantees another event if creation was delivered exceptionally fast.
        if let Err(error) = cookie.write_all(b"fence") {
            lock(&self.context.pending).take();
            return Err(self.marker_error(error));
        }
        // Close the file handle but keep its name present until observation (or timeout), so
        // native create/remove coalescing cannot erase the marker before it is delivered.
        let _cookie = cookie.into_temp_path();
        // Let FSEvents deliver the marker on its normal schedule, as Git does.
        let result = wait_for_fence(&receive, deadline);
        lock(&self.context.pending).take();
        let fence = result?;
        if identity(&directory).ok() != Some(anchor_identity) {
            self.context.sender.publish(Vec::new(), Some(Loss::Rescan), None);
            return Err(SynchronizeError::CoverageLost);
        }
        self.context.sender.fence(generation)?;
        Ok(fence)
    }

    fn marker_error(&self, error: std::io::Error) -> SynchronizeError {
        self.context.sender.publish(
            Vec::new(),
            Some(Loss::BackendError),
            Some(error.and_raise(message("could not create a filesystem synchronization marker"))),
        );
        SynchronizeError::CoverageLost
    }
}

impl Context {
    fn verify_roots(&self) -> Result {
        Root::verify(&get_ref(&self.roots))
    }
}

impl Root {
    fn verify(roots: &[Self]) -> Result {
        for root in roots {
            match identity(&root.path) {
                Ok(identity) if identity == root.identity => {}
                result => {
                    let error = match result {
                        Err(error) => error,
                        Ok(_) => {
                            message!("watched directory identity changed: {}", root.path.display()).conflict_error()
                        }
                    };
                    return Err(error);
                }
            }
        }
        Ok(())
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        unsafe {
            // SAFETY: only the control worker can tear down this live, scheduled stream.
            if self.started {
                fs::FSEventStreamStop(self.stream);
            }
            fs::FSEventStreamInvalidate(self.stream);
        }
        self.callback_queue.exec_sync(|| {});
        unsafe {
            // SAFETY: no callback is active; invalidation removed future callback scheduling.
            fs::FSEventStreamRelease(self.stream);
        }
    }
}

fn path_string(path: &Path) -> Result<CFRetained<CFString>> {
    let bytes = path.as_os_str().as_bytes();
    let length = CFIndex::try_from(bytes.len()).or_raise(|| validation("FSEvents root path is too long"))?;
    let url = unsafe {
        // SAFETY: the slice is valid for length bytes; Core Foundation copies its filesystem representation.
        CFURL::from_file_system_representation(None, bytes.as_ptr(), length, true)
    }
    .ok_or_else(|| message("could not create a Core Foundation URL for the watch path").raise())?;
    url.file_system_path(CFURLPathStyle::CFURLPOSIXPathStyle)
        .ok_or_else(|| message("could not convert the Core Foundation URL to a watch path").raise())
}

fn identity(path: &Path) -> Result<(u64, u64)> {
    // Roots are canonicalized at registration; following a replacement symlink could hide a move.
    let metadata = std::fs::symlink_metadata(path)
        .or_raise(|| message!("could not verify watched directory {}", path.display()))?;
    if !metadata.is_dir() {
        return Err(message!("watched directory is no longer a directory: {}", path.display()).conflict_error());
    }
    Ok((metadata.dev(), metadata.ino()))
}

fn is_local(path: &Path) -> Result<bool> {
    let bytes = path.as_os_str().as_bytes();
    if bytes.contains(&0) {
        // Retain the concrete NulError without converting valid paths to CString.
        CString::new(bytes).or_raise(|| validation("filesystem path contains a NUL byte"))?;
    }
    let stat = rustix::fs::statfs(path)
        .map_err(std::io::Error::from)
        .or_raise(|| message("could not inspect watched filesystem"))?;
    Ok(stat.f_flags & libc::MNT_LOCAL as u32 != 0)
}

extern "C-unwind" fn retain_context(info: *const c_void) -> *const c_void {
    unsafe {
        // SAFETY: info originates from a live Arc<Context>; FSEvents pairs each retain with a release.
        OwnShared::<Context>::increment_strong_count(info.cast());
    }
    info
}

extern "C-unwind" fn release_context(info: *const c_void) {
    unsafe {
        // SAFETY: releases the matching strong reference retained for FSEvents.
        OwnShared::<Context>::decrement_strong_count(info.cast());
    }
}

unsafe extern "C-unwind" fn callback(
    _stream: fs::ConstFSEventStreamRef,
    info: *mut c_void,
    count: usize,
    paths: NonNull<c_void>,
    flags: NonNull<fs::FSEventStreamEventFlags>,
    _ids: NonNull<fs::FSEventStreamEventId>,
) {
    let context = unsafe {
        // SAFETY: the stream retains Context throughout each callback, including teardown draining.
        &*info.cast::<Context>()
    };
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut events = Vec::new();
        let mut loss = None;
        let marker_path = lock(&context.pending).as_ref().map(|pending| pending.path.clone());
        let mut marker_seen = false;
        let watches = get_ref(&context.watches);
        for index in 0..count {
            let (path, flags) = unsafe {
                // SAFETY: FSEvents provides count C-string pointers and flags valid until callback return.
                let path = *paths.cast::<*const std::ffi::c_char>().as_ptr().add(index);
                (CStr::from_ptr(path).to_bytes(), *flags.as_ptr().add(index))
            };
            let path = Path::new(OsStr::from_bytes(path));
            let stream_loss = flags
                & (!KNOWN_FLAGS
                    | fs::kFSEventStreamEventFlagUserDropped
                    | fs::kFSEventStreamEventFlagKernelDropped
                    | fs::kFSEventStreamEventFlagRootChanged
                    | fs::kFSEventStreamEventFlagEventIdsWrapped
                    | fs::kFSEventStreamEventFlagMount
                    | fs::kFSEventStreamEventFlagUnmount)
                != 0;
            if stream_loss
                || loss.is_none()
                    && flags & fs::kFSEventStreamEventFlagMustScanSubDirs != 0
                    && (flags & fs::kFSEventStreamEventFlagHistoryDone != 0 || subtree_intersects(&watches, path))
            {
                loss = Some(Loss::Rescan);
            }
            if flags & fs::kFSEventStreamEventFlagHistoryDone != 0 {
                continue;
            }
            if marker_path.as_deref() == Some(path) {
                marker_seen = true;
                continue;
            }
            if accepts(&watches, path) {
                let (kind, path_kind) = translate(flags);
                events.push(Event {
                    paths: vec![path.to_owned()],
                    kind,
                    path_kind,
                });
            }
        }
        drop(watches);
        if !events.is_empty() || loss.is_some() {
            context.sender.publish(events, loss, None);
        }
        // Publish the ENTIRE native callback, including paths after the marker, before completing
        // it. A timed-out marker cannot satisfy a newer request even if its callback arrives late.
        let mut pending = lock(&context.pending);
        if let Some(fence) = pending.as_ref() {
            let result = context.sender.fence(fence.generation);
            if (result.is_err() || (marker_seen && marker_path.as_ref() == Some(&fence.path)))
                && let Some(fence) = pending.take()
            {
                let _ = fence.reply.send(result);
            }
        }
    }));
    if result.is_err() {
        context.sender.publish(
            Vec::new(),
            Some(Loss::BackendError),
            Some(message("FSEvents callback failed").raise()),
        );
    }
}

fn translate(flags: u32) -> (EventKind, PathKind) {
    let path_kind = match flags & (fs::kFSEventStreamEventFlagItemIsDir | fs::kFSEventStreamEventFlagItemIsFile) {
        fs::kFSEventStreamEventFlagItemIsDir => PathKind::Directory,
        fs::kFSEventStreamEventFlagItemIsFile => PathKind::File,
        _ => PathKind::Any,
    };
    let kind = if flags & fs::kFSEventStreamEventFlagItemRenamed != 0 {
        EventKind::Rename
    } else if flags & fs::kFSEventStreamEventFlagItemRemoved != 0 {
        EventKind::Remove
    } else if flags & fs::kFSEventStreamEventFlagItemCreated != 0 {
        EventKind::Create
    } else if flags
        & (fs::kFSEventStreamEventFlagItemModified
            | fs::kFSEventStreamEventFlagItemInodeMetaMod
            | fs::kFSEventStreamEventFlagItemFinderInfoMod
            | fs::kFSEventStreamEventFlagItemChangeOwner
            | fs::kFSEventStreamEventFlagItemXattrMod)
        != 0
    {
        EventKind::Modify
    } else {
        EventKind::Any
    };
    (kind, path_kind)
}

#[cfg(test)]
mod tests;
