//! One completion-port worker owns all directory reads and serializes watch replacement.
//! Windows directory streams have no shared delivery fence, even when they share a completion port.
use std::{
    collections::BTreeMap,
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::{Path, PathBuf},
    sync::mpsc::{self, SyncSender},
    thread::JoinHandle,
    time::{Duration, Instant},
};

use gix_error::{Error, ErrorExt, Result, ResultExt, message};
use gix_parallel::OwnShared;
use windows_sys::Win32::{
    Foundation::{ERROR_NOTIFY_ENUM_DIR, INVALID_HANDLE_VALUE, WAIT_TIMEOUT},
    System::IO::{CreateIoCompletionPort, GetQueuedCompletionStatus, PostQueuedCompletionStatus},
};

use crate::{Event, EventKind, Fence, Loss, PathKind, SynchronizeError, Watch, queue};

mod decode;
mod native;

const MAX_READY_COMPLETIONS: usize = 1024;

enum Change {
    Replace,
    Update,
    Roots,
    Extend,
}

struct Command {
    watches: Vec<Watch>,
    change: Change,
    reply: SyncSender<Result<bool>>,
}

pub(crate) struct Backend {
    port: OwnShared<OwnedHandle>,
    commands: Option<SyncSender<Command>>,
    worker: Option<JoinHandle<()>>,
}

impl Backend {
    pub(crate) fn new(watches: &[Watch], sender: queue::Sender, options: crate::Options) -> Result<Self> {
        // SAFETY: INVALID_HANDLE_VALUE creates a new port without associating a file.
        let port = unsafe { CreateIoCompletionPort(INVALID_HANDLE_VALUE, std::ptr::null_mut(), 0, 1) };
        if port.is_null() {
            return Err(io::Error::last_os_error().and_raise(message("could not create Windows notification port")));
        }
        // SAFETY: The successful call transfers ownership of this unique handle.
        let port = OwnShared::new(unsafe { OwnedHandle::from_raw_handle(port) });
        let (commands, receive) = mpsc::sync_channel::<Command>(1);
        let (ready, initialized) = mpsc::sync_channel(1);
        let watches = watches.to_vec();
        let worker_port = port.clone();
        let worker = std::thread::Builder::new()
            .name("gix-notify-windows".into())
            .spawn(move || {
                let mut streams = Streams {
                    port: worker_port,
                    reads: BTreeMap::new(),
                    directories: BTreeMap::new(),
                    canonical: false,
                    next_key: 0,
                };
                if let Err(error) = streams.replace(&watches) {
                    let _ = ready.send(Err(error));
                    return;
                }
                let _ = ready.send(Ok(()));
                let mut checked = Instant::now();
                loop {
                    match receive.try_recv() {
                        Ok(command) => {
                            let result = match command.change {
                                Change::Replace => streams.replace(&command.watches).map(|()| true),
                                Change::Update => Ok(streams.update(&command.watches, &sender, false)),
                                Change::Roots => Ok(streams.update(&command.watches, &sender, true)),
                                Change::Extend => Ok(streams.extend(&command.watches, &sender)),
                            };
                            let _ = command.reply.send(result);
                        }
                        Err(mpsc::TryRecvError::Disconnected) => break,
                        Err(mpsc::TryRecvError::Empty) => {}
                    }
                    // poll() caps the wait even when periodic checks are disabled or far away.
                    let timeout = options
                        .root_check_interval
                        .map_or(Duration::MAX, |interval| interval.saturating_sub(checked.elapsed()));
                    if let Err(error) = streams.poll(timeout, &sender, options) {
                        streams.fail(&sender, error);
                    } else if options
                        .root_check_interval
                        .is_some_and(|interval| checked.elapsed() >= interval)
                    {
                        checked = Instant::now();
                        streams.verify(&sender);
                    }
                }
            })
            .or_raise(|| message("could not start the Windows filesystem notification worker"))?;
        let out = Self {
            port,
            commands: Some(commands),
            worker: Some(worker),
        };
        initialized
            .recv()
            .or_raise(|| message("Windows filesystem notifications stopped during initialization").conflict())??;
        Ok(out)
    }

    pub(crate) fn replace(&mut self, watches: &[Watch]) -> Result {
        self.configure(watches, Change::Replace).map(|_| ())
    }

    pub(crate) fn update_roots(&self, watches: &[Watch]) -> bool {
        self.configure(watches, Change::Roots).unwrap_or(false)
    }

    pub(crate) fn update_filter(&self, watches: &[Watch]) -> bool {
        self.configure(watches, Change::Update).unwrap_or(false)
    }

    pub(crate) fn extend(&self, additions: &[Watch]) -> bool {
        self.configure(additions, Change::Extend).unwrap_or(false)
    }

    fn configure(&self, watches: &[Watch], change: Change) -> Result<bool> {
        let (reply, receive) = mpsc::sync_channel(1);
        self.commands
            .as_ref()
            .ok_or_else(|| message("Windows filesystem notification worker has stopped").conflict_error())?
            .send(Command {
                watches: watches.to_vec(),
                change,
                reply,
            })
            .or_raise(|| message("Windows filesystem notifications stopped before replacing watches").conflict())?;
        // Once sent, always await the result. Even if the wake fails, poll has a bounded wait.
        let _ = self.wake();
        receive
            .recv()
            .or_raise(|| message("Windows filesystem notifications stopped while replacing watches").conflict())?
    }

    pub(crate) fn synchronize_at(
        &mut self,
        _: &Path,
        _: Instant,
        _: u64,
    ) -> std::result::Result<Fence, SynchronizeError> {
        Err(SynchronizeError::Unsupported)
    }

    fn wake(&self) -> io::Result<()> {
        // SAFETY: The shared port is alive. Key zero and a null OVERLAPPED identify control wakeups.
        if unsafe { PostQueuedCompletionStatus(self.port.as_raw_handle(), 0, 0, std::ptr::null()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        self.commands = None;
        // A failed wake still leaves the bounded completion wait to notice the disconnected channel.
        let _ = self.wake();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[derive(Default)]
struct Scope {
    directory: bool,
    recursive: bool,
    files: Vec<PathBuf>,
}

impl Scope {
    fn directory(recursive: bool) -> Self {
        Self {
            directory: true,
            recursive,
            files: Vec::new(),
        }
    }
}

fn directory_event(path: PathBuf, kind: EventKind) -> Event {
    Event {
        paths: vec![path],
        kind,
        path_kind: PathKind::Directory,
        scope: crate::EventScope::Subtree,
    }
}

struct Directory {
    recursive: bool,
    // A vanished nested directory remains covered by its parent's name notifications.
    key: Option<usize>,
}

struct Streams {
    port: OwnShared<OwnedHandle>,
    // Includes retired reads until their (possibly cancelled) completions arrive.
    reads: BTreeMap<usize, native::Read>,
    directories: BTreeMap<PathBuf, Directory>,
    canonical: bool,
    next_key: usize,
}

enum Completion {
    Wake,
    Events(Vec<Event>),
    Rescan,
}

fn collect_ready(
    timeout: Duration,
    options: crate::Options,
    mut receive: impl FnMut(Duration) -> Result<Option<Completion>>,
) -> Result<(Vec<Event>, Option<Loss>)> {
    let mut completion = receive(timeout)?;
    let mut events = Vec::new();
    let mut bytes = 0usize;
    for _ in 0..MAX_READY_COMPLETIONS {
        match completion {
            None => return Ok((events, None)),
            Some(Completion::Wake) => {}
            Some(Completion::Rescan) => return Ok((Vec::new(), Some(Loss::Rescan))),
            Some(Completion::Events(next)) => {
                bytes = next
                    .iter()
                    .fold(bytes, |sum, event| sum.saturating_add(queue::event_bytes(event)));
                if next.len() > options.max_events.saturating_sub(events.len()) || bytes > options.max_bytes {
                    return Ok((Vec::new(), Some(Loss::Overflow)));
                }
                events.extend(next);
            }
        }
        // A marker from one directory must not be published ahead of older changes still
        // buffered on another handle. Include the immediately ready completions from reads
        // rearmed while draining, as Git's Windows listener does for its worktree watch.
        completion = receive(Duration::ZERO)?;
    }
    if completion.is_none() {
        Ok((events, None))
    } else {
        // Bound sustained activity by the number of completions. Slow decoding or a
        // descheduled worker can take longer even when only a few completions are ready.
        Ok((Vec::new(), Some(Loss::Rescan)))
    }
}

impl Streams {
    fn replace(&mut self, watches: &[Watch]) -> Result {
        // The outer watcher invalidates coverage first. Cancellation waits for every outstanding
        // completion packet before freeing its buffers, including on partial registration failure.
        self.clear()
            .or_raise(|| message("could not cancel Windows filesystem notifications"))?;
        let result = self.install(watches);
        if result.is_err() {
            self.clear()
                .or_raise(|| message("could not cancel partially installed Windows filesystem notifications"))?;
        }
        result
    }

    fn install(&mut self, watches: &[Watch]) -> Result {
        let mut directories = BTreeMap::<PathBuf, Scope>::new();
        self.canonical = true;
        for watch in watches {
            let path = crate::physical_watch_path(&watch.path)?;
            let metadata =
                std::fs::metadata(&path).or_raise(|| message!("could not inspect watched path {}", path.display()))?;
            self.canonical &= metadata.is_dir() && path == watch.path;
            if metadata.is_dir() {
                let scope = directories.entry(path).or_default();
                scope.directory = true;
                scope.recursive |= watch.recursive;
            } else {
                let parent = path
                    .parent()
                    .ok_or_else(|| message("a watched file has no parent directory").validation_error())?;
                directories.entry(parent.to_owned()).or_default().files.push(path);
            }
        }
        for (path, scope) in directories {
            let recursive = scope.recursive;
            let key = self.arm(&path, scope)?;
            self.directories.insert(
                path,
                Directory {
                    recursive,
                    key: Some(key),
                },
            );
        }
        Ok(())
    }

    fn arm(&mut self, path: &Path, scope: Scope) -> Result<usize> {
        self.next_key = self
            .next_key
            .checked_add(1)
            .ok_or_else(|| message("Windows filesystem notification keys exhausted").raise())?;
        let remember_children = !scope.recursive
            || !path
                .ancestors()
                .skip(1)
                .any(|parent| self.directories.contains_key(parent));
        let read = native::Read::new(&self.port, self.next_key, path, scope)
            .or_raise(|| message!("could not watch {}", path.display()))?;
        // Own the allocation before submitting any I/O, so even unwinding drains completion.
        let read = self.reads.entry(self.next_key).or_insert(read);
        if let Err(err) = read.start().and_then(|()| {
            if remember_children {
                read.remember_children();
            }
            read.check_root()
        }) {
            self.retire(self.next_key);
            return Err(err.and_raise(message!("could not start watching {}", path.display())));
        }
        Ok(self.next_key)
    }

    fn retire(&mut self, key: usize) {
        let read = &self.reads[&key];
        if read.is_pending() {
            // Cancellation is advisory. Keep the buffers alive and ignore this unique key
            // on completion, including when natural completion won the race.
            let _ = read.cancel();
        } else {
            self.reads.remove(&key);
        }
    }

    // Additions are reduced among themselves. Only a new recursive read can
    // displace existing reads, and their paths form one contiguous range.
    fn extend(&mut self, additions: &[Watch], sender: &queue::Sender) -> bool {
        if !self.canonical || self.directories.is_empty() {
            return false;
        }
        let mut added = Vec::new();
        let mut removed = Vec::new();
        for watch in additions {
            let path = &watch.path;
            // A shallow read being upgraded is not a retained ancestor.
            let Some((root, directory)) = path
                .ancestors()
                .filter_map(|p| self.directories.get_key_value(p))
                .find(|(p, dir)| *p != path || dir.recursive || !watch.recursive)
            else {
                return false;
            };
            // Even a subsumed addition needs a live covering read for its baseline.
            if !matches!(self.current(root, directory), Ok(true)) {
                self.verify(sender);
                return false;
            }
            if directory.recursive || root == path {
                continue;
            }
            if watch.recursive {
                for (child, read) in self
                    .directories
                    .range(path.clone()..)
                    .take_while(|(p, _)| p.starts_with(path))
                {
                    if !matches!(self.current(child, read), Ok(true)) {
                        self.verify(sender);
                        return false;
                    }
                    removed.push(child.clone());
                }
            }
            added.push(watch);
        }
        let invalidated = removed
            .iter()
            .map(|path| directory_event(path.clone(), EventKind::Modify))
            .collect();
        self.apply(added, removed, invalidated, sender)
    }

    fn update(&mut self, watches: &[Watch], sender: &queue::Sender, independent: bool) -> bool {
        if !self.canonical || self.directories.is_empty() {
            return false;
        }
        let requested: BTreeMap<_, _> = watches
            .iter()
            .map(|watch| (watch.path.as_path(), watch.recursive))
            .collect();
        let mut removed = Vec::new();
        let mut invalidated = Vec::new();
        for (path, directory) in &self.directories {
            let retained = requested.get(path.as_path());
            if retained == Some(&directory.recursive) {
                if independent && directory.key.is_some_and(|key| self.reads[&key].check_root().is_err()) {
                    return false;
                }
                // An absent watch relies on its parent, even if a subscriber releases
                // the only explicit registration for that parent.
                if directory.key.is_none() && !path.parent().is_some_and(|parent| requested.contains_key(parent)) {
                    return false;
                }
                continue;
            }
            if independent {
                removed.push(path.clone());
                continue;
            }
            // Only change nested registrations. A retained ancestor must still name
            // the original object, even when periodic root checks are disabled.
            let Some(key) = path
                .ancestors()
                .skip(1)
                .filter(|parent| requested.contains_key(parent))
                .find_map(|parent| self.directories.get(parent)?.key)
            else {
                return false;
            };
            if self.reads[&key].check_root().is_err() {
                self.verify(sender);
                return false;
            }
            if retained.is_some()
                || path
                    .ancestors()
                    .skip(1)
                    .any(|parent| requested.get(parent) == Some(&true))
            {
                invalidated.push(directory_event(path.clone(), EventKind::Modify));
            }
            removed.push(path.clone());
        }
        let mut added = Vec::new();
        for watch in watches {
            let path = &watch.path;
            if self
                .directories
                .get(path)
                .is_some_and(|dir| dir.recursive == watch.recursive)
            {
                continue;
            }
            if independent {
                added.push(watch);
                continue;
            }
            let Some(parent) = path.ancestors().skip(1).find_map(|p| self.directories.get(p)) else {
                return false;
            };
            let Some(key) = parent.key else { return false };
            if self.reads[&key].check_root().is_err() {
                self.verify(sender);
                return false;
            }
            if parent.recursive {
                invalidated.push(directory_event(path.clone(), EventKind::Modify));
            }
            added.push(watch);
        }

        self.apply(added, removed, invalidated, sender)
    }

    fn apply(
        &mut self,
        added: Vec<&Watch>,
        removed: Vec<PathBuf>,
        invalidated: Vec<Event>,
        sender: &queue::Sender,
    ) -> bool {
        if added
            .iter()
            .any(|watch| !watch.path.is_dir() || !crate::is_physical(&watch.path))
        {
            return false;
        }
        // Arm every addition before committing any removal. A failed attempt cancels
        // only speculative reads and leaves the original registrations and queue intact.
        let mut armed = Vec::new();
        for watch in added {
            let Ok(key) = self.arm(&watch.path, Scope::directory(watch.recursive)) else {
                for (_, key) in armed {
                    self.retire(key);
                }
                return false;
            };
            armed.push((watch, key));
        }
        for path in removed {
            if let Some(key) = self.directories.remove(&path).and_then(|directory| directory.key) {
                self.retire(key);
            }
        }
        for (watch, key) in armed {
            self.directories.insert(
                watch.path.clone(),
                Directory {
                    recursive: watch.recursive,
                    key: Some(key),
                },
            );
        }
        // A subscription formerly covered by a different recursive handle can have
        // changes buffered there. Reconcile its scope under the newly armed read.
        if !invalidated.is_empty() {
            sender.publish(invalidated, None, None);
        }
        true
    }

    fn clear(&mut self) -> io::Result<()> {
        self.directories.clear();
        let mut pending = self.reads.values().filter(|read| read.is_pending()).count();
        let mut cancellation_error = None;
        for read in self.reads.values() {
            if let Err(error) = read.cancel() {
                cancellation_error = Some(error);
            }
        }
        while pending != 0 {
            let (mut bytes, mut key, mut overlapped) = (0, 0, std::ptr::null_mut());
            // SAFETY: All outstanding allocations remain alive. Windows may update an OVERLAPPED
            // status block when its packet is removed, so cancelling or waiting on an event alone
            // is insufficient. Even failed/cancelled I/O supplies its completion packet here.
            let success = unsafe {
                GetQueuedCompletionStatus(self.port.as_raw_handle(), &mut bytes, &mut key, &mut overlapped, 1000)
            } != 0;
            if !overlapped.is_null() {
                if let Some(read) = self.reads.get_mut(&key).filter(|read| read.is_pending()) {
                    read.complete();
                    pending -= 1;
                }
            } else if !success {
                let error = io::Error::last_os_error();
                if error.raw_os_error() != Some(WAIT_TIMEOUT as i32) {
                    // An unusable port cannot normally occur while we own its handle. Should it
                    // happen, retain the kernel's target allocations rather than risk use-after-free.
                    std::mem::forget(std::mem::take(&mut self.reads));
                    return Err(error);
                }
            }
        }
        self.reads.clear();
        cancellation_error.map_or(Ok(()), Err)
    }

    fn fail(&mut self, sender: &queue::Sender, error: Error) {
        let _ = self.clear();
        sender.publish(
            Vec::new(),
            Some(Loss::BackendError),
            Some(error.and_raise(message("Windows filesystem notification coverage was lost").conflict())),
        );
    }

    fn verify(&mut self, sender: &queue::Sender) {
        match self.check_roots() {
            Ok(events) => {
                if !events.is_empty() {
                    sender.publish(events, None, None);
                }
            }
            Err(error) => self.fail(sender, error),
        }
    }

    fn check_roots(&mut self) -> Result<Vec<Event>> {
        let mut changed = Vec::new();
        for (path, directory) in &self.directories {
            if !self.current(path, directory)? {
                changed.push(path.clone());
            }
        }
        let mut events = Vec::new();
        for path in changed {
            if let Some(event) = self.reconcile(&path)? {
                events.push(event);
            }
        }
        Ok(events)
    }

    // ReadDirectoryChangesW follows the open object, not its old name. Only a
    // registered parent can bridge a missing child and notify us of its return.
    fn current(&self, path: &Path, directory: &Directory) -> Result<bool> {
        let Some(key) = directory.key else { return Ok(false) };
        match self.reads[&key].check_root() {
            Ok(()) => Ok(true),
            Err(err)
                if self.canonical
                    && err.kind() == io::ErrorKind::NotFound
                    && path
                        .parent()
                        .is_some_and(|parent| self.directories.contains_key(parent)) =>
            {
                Ok(false)
            }
            Err(err) => Err(err.and_raise(message!("lost watched directory {}", path.display()))),
        }
    }

    fn reconcile(&mut self, path: &Path) -> Result<Option<Event>> {
        let Some(directory) = self.directories.get(path) else {
            return Ok(None);
        };
        if self.current(path, directory)? {
            return Ok(None);
        }
        let recursive = directory.recursive;
        let old = directory.key;
        if let Some(key) = old {
            self.retire(key);
        }
        // A whole chain of shallow watches can disappear together. Require unbroken
        // name coverage all the way up to an armed ancestor.
        for parent in path.ancestors().skip(1) {
            let directory = self
                .directories
                .get(parent)
                .ok_or_else(|| message!("lost parent coverage for {}", path.display()).conflict_error())?;
            if self.current(parent, directory)? {
                break;
            }
        }
        let key = match path.symlink_metadata() {
            Err(err) if err.kind() == io::ErrorKind::NotFound => None,
            Err(err) => return Err(err.and_raise(message!("cannot inspect watched directory {}", path.display()))),
            Ok(metadata) if metadata.is_dir() && crate::is_physical(path) => {
                Some(self.arm(path, Scope::directory(recursive))?)
            }
            Ok(_) => {
                return Err(
                    message!("watched path {} is no longer a canonical directory", path.display()).conflict_error(),
                );
            }
        };
        self.directories.get_mut(path).expect("registered directory").key = key;
        Ok((old.is_some() || key.is_some()).then(|| directory_event(path.to_owned(), EventKind::Any)))
    }

    fn poll(&mut self, timeout: Duration, sender: &queue::Sender, options: crate::Options) -> Result {
        let (mut events, loss) = collect_ready(timeout, options, |timeout| self.receive(timeout))?;
        if loss.is_some() {
            // A dropped parent notification may have hidden a replacement.
            self.check_roots()?;
        } else if self.canonical {
            let mut repairs = Vec::new();
            let topology = |event: &&Event| event.scope == crate::EventScope::Subtree;
            let mut paths = events.iter().filter(topology).flat_map(|event| &event.paths).peekable();
            if paths.peek().is_some() {
                // Check missing registrations even if the name returned with different
                // casing or an ancestor was restored along with an entire subtree.
                let missing: Vec<_> = self
                    .directories
                    .iter()
                    .filter(|(_, dir)| dir.key.is_none())
                    .map(|(path, _)| path.clone())
                    .collect();
                for path in paths.chain(&missing) {
                    repairs.extend(self.reconcile(path)?);
                }
                events.extend(repairs);
            }
        }
        if !events.is_empty() || loss.is_some() {
            sender.publish(events, loss, None);
        }
        Ok(())
    }

    fn receive(&mut self, timeout: Duration) -> Result<Option<Completion>> {
        let (mut bytes, mut key, mut overlapped) = (0, 0, std::ptr::null_mut());
        // SAFETY: The port and every outstanding read allocation are live; output pointers are
        // valid for this call. Control wakeups have a null OVERLAPPED and never refer to a read.
        let success = unsafe {
            GetQueuedCompletionStatus(
                self.port.as_raw_handle(),
                &mut bytes,
                &mut key,
                &mut overlapped,
                timeout.as_millis().min(1000) as u32,
            )
        } != 0;
        let error = (!success).then(io::Error::last_os_error);
        if overlapped.is_null() {
            return match error {
                Some(error) if error.raw_os_error() != Some(WAIT_TIMEOUT as i32) => {
                    Err(error.and_raise(message("could not receive Windows filesystem notifications")))
                }
                Some(_) => Ok(None),
                None => Ok(Some(Completion::Wake)),
            };
        }
        let Some(read) = self.reads.get_mut(&key) else {
            return Ok(Some(Completion::Wake));
        };
        read.complete();
        if self.directories.get(&read.path).and_then(|directory| directory.key) != Some(key) {
            self.reads.remove(&key);
            return Ok(Some(Completion::Wake));
        }
        if let Some(error) = error {
            // A provider can reject the information class asynchronously. As with an
            // overflow, rearm before publishing and require a new baseline for the gap.
            if !read.fallback(&error) && error.raw_os_error() != Some(ERROR_NOTIFY_ENUM_DIR as i32) {
                let path = read.path.clone();
                if let Some(event) = self.reconcile(&path)? {
                    return Ok(Some(Completion::Events(vec![event])));
                }
                return Err(error.and_raise(message!("filesystem notifications failed for {}", path.display())));
            }
            bytes = 0;
        }
        let events = read.events(bytes);
        if events.is_err() {
            // An overflow can hide a rename or removal, invalidating cached long names.
            read.remember_children();
        }
        // Re-arm before publishing (and before invoking the user's waker). Windows retains changes
        // between reads in the handle's fixed native buffer and reports overflow explicitly.
        if let Err(err) = read.start().and_then(|()| read.check_root()) {
            let path = read.path.clone();
            if let Some(event) = self.reconcile(&path)? {
                return Ok(Some(Completion::Events(vec![event])));
            }
            return Err(err.and_raise(message!(
                "could not rearm filesystem notifications for {}",
                path.display()
            )));
        }
        Ok(Some(match events {
            Ok(events) => Completion::Events(events),
            Err(_) => Completion::Rescan,
        }))
    }
}

impl Drop for Streams {
    fn drop(&mut self) {
        let _ = self.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(path: &str) -> Event {
        Event {
            paths: vec![PathBuf::from(path)],
            kind: crate::EventKind::Create,
            path_kind: crate::PathKind::File,
            scope: crate::EventScope::Subtree,
        }
    }

    #[test]
    fn ready_burst_limits_and_native_loss_never_publish_partial_changes() -> gix_error::TestResult {
        let events = vec![change("cookie"), change("buffered-worktree-change")];
        let options = crate::Options {
            max_events: events.len(),
            max_bytes: events.iter().map(queue::event_bytes).sum(),
            ..Default::default()
        };
        for (options, expected_loss) in [
            (options, None),
            (
                crate::Options {
                    max_events: options.max_events - 1,
                    ..options
                },
                Some(Loss::Overflow),
            ),
            (
                crate::Options {
                    max_bytes: options.max_bytes - 1,
                    ..options
                },
                Some(Loss::Overflow),
            ),
        ] {
            let mut completions = events.iter().cloned();
            let (published, loss) = collect_ready(Duration::ZERO, options, |timeout| {
                assert_eq!(timeout, Duration::ZERO, "draining ready completions never blocks");
                Ok(completions.next().map(|event| Completion::Events(vec![event])))
            })?;
            assert_eq!(loss, expected_loss, "only exceeding a configured limit loses coverage");
            assert_eq!(
                published,
                if loss.is_none() { events.clone() } else { Vec::new() },
                "a partial burst must not expose its cookie"
            );
        }

        let mut completions = [Completion::Events(vec![events[0].clone()]), Completion::Rescan].into_iter();
        let (published, loss) = collect_ready(Duration::ZERO, options, |_| Ok(completions.next()))?;
        assert_eq!(
            loss,
            Some(Loss::Rescan),
            "later native loss invalidates the whole burst"
        );
        assert!(
            published.is_empty(),
            "a cookie before native loss cannot certify delivery"
        );

        let mut received = 0;
        let (published, loss) = collect_ready(Duration::ZERO, options, |_| {
            received += 1;
            Ok(Some(Completion::Wake))
        })?;
        assert_eq!(
            loss,
            Some(Loss::Rescan),
            "continuous completions cannot certify an idle boundary"
        );
        assert!(published.is_empty(), "a bounded drain cannot publish a partial burst");
        assert!(
            received <= MAX_READY_COMPLETIONS + 1,
            "control wakeups also obey the completion bound"
        );
        Ok(())
    }

    #[test]
    fn a_slow_completion_does_not_lose_a_finite_burst() -> gix_error::TestResult {
        let events = [change("worktree-change"), change("cookie")];
        let mut completions = events.iter().cloned().enumerate();
        let (published, loss) = collect_ready(Duration::ZERO, crate::Options::default(), |timeout| {
            assert_eq!(timeout, Duration::ZERO, "draining ready completions never blocks");
            Ok(completions.next().map(|(index, event)| {
                if index == 1 {
                    // Simulate a preempted worker or a slow filesystem lookup during decoding.
                    std::thread::sleep(Duration::from_millis(25));
                }
                Completion::Events(vec![event])
            }))
        })?;
        assert_eq!(loss, None, "processing latency does not imply lost notifications");
        assert_eq!(published, events, "the entire native burst is published in order");
        Ok(())
    }

    pub(super) fn streams() -> gix_error::TestResult<Streams> {
        // SAFETY: INVALID_HANDLE_VALUE creates a new, unassociated completion port.
        let port = unsafe { CreateIoCompletionPort(INVALID_HANDLE_VALUE, std::ptr::null_mut(), 0, 1) };
        if port.is_null() {
            return Err(io::Error::last_os_error().into());
        }
        // SAFETY: The successful call transfers ownership of this unique handle.
        let port = OwnShared::new(unsafe { OwnedHandle::from_raw_handle(port) });
        Ok(Streams {
            port,
            reads: BTreeMap::new(),
            directories: BTreeMap::new(),
            canonical: false,
            next_key: 0,
        })
    }

    #[test]
    fn ready_completions_include_changes_buffered_before_a_cookie() -> gix_error::TestResult {
        let directory = tempfile::tempdir()?;
        let worktree = directory.path().join("worktree");
        let cookies = directory.path().join("cookies");
        std::fs::create_dir(&worktree)?;
        std::fs::create_dir(&cookies)?;
        let mut streams = streams()?;
        streams.install(&[
            Watch {
                path: worktree.clone(),
                recursive: true,
            },
            Watch {
                path: cookies.clone(),
                recursive: true,
            },
        ])?;
        let options = crate::Options::default();
        let state = OwnShared::new(gix_parallel::Mutable::new(queue::State::new(options)));
        let sender = queue::Sender::new(state.clone(), 0);

        // The first change completes the worktree read. The next remains in that handle's
        // native buffer until rearming, behind the independently completed cookie read.
        let first = worktree.join("first");
        let second = worktree.join("second");
        let cookie = cookies.join("cookie");
        std::fs::write(&first, b"first")?;
        std::fs::write(&second, b"second")?;
        std::fs::write(&cookie, b"")?;
        streams.poll(Duration::from_secs(1), &sender, options)?;
        let batch = gix_parallel::lock(&state).drain(crate::Budget {
            max_events: usize::MAX,
            max_bytes: usize::MAX,
        });
        assert_eq!(batch.loss, None, "the native buffers retain all fixture events");
        for expected in [first, second, cookie] {
            let expected = expected.canonicalize()?;
            assert!(
                batch.events.iter().any(|event| event.paths.contains(&expected)),
                "a publication containing a cookie must include all already buffered worktree changes: {expected:?}"
            );
        }
        Ok(())
    }

    pub(super) fn backend() -> Result<Backend> {
        let options = crate::Options::default();
        let state = OwnShared::new(gix_parallel::Mutable::new(queue::State::new(options)));
        Backend::new(&[], queue::Sender::new(state, 0), options)
    }

    #[test]
    fn stopped_workers_require_new_registration_and_preserve_channel_causes() -> gix_error::TestResult {
        let mut backend = backend()?;
        backend.commands = None;
        backend.wake()?;
        backend
            .worker
            .take()
            .expect("the worker was started")
            .join()
            .expect("the worker shuts down cleanly");
        let error = backend
            .replace(&[])
            .expect_err("a stopped worker cannot replace watches");
        assert!(error.is_conflict(), "registration requires a live worker");
        assert!(
            !error.is_retryable(),
            "retrying the stopped worker does not restore coverage"
        );

        let (commands, receive) = mpsc::sync_channel(1);
        drop(receive);
        backend.commands = Some(commands);
        let error = backend
            .replace(&[])
            .expect_err("a disconnected worker cannot accept commands");
        assert!(
            error.is_conflict(),
            "a disconnected command channel requires a new worker"
        );
        assert!(
            error.downcast_any_ref::<mpsc::SendError<Command>>().is_some(),
            "the original channel error is retained"
        );

        let (commands, receive) = mpsc::sync_channel::<Command>(1);
        backend.commands = Some(commands);
        backend.worker = Some(std::thread::spawn(move || {
            drop(receive.recv().expect("the replacement command is sent"));
        }));
        let error = backend.replace(&[]).expect_err("the worker stopped before replying");
        assert!(
            error.is_conflict(),
            "an unacknowledged registration cannot certify coverage"
        );
        assert!(
            error.downcast_any_ref::<mpsc::RecvError>().is_some(),
            "the original reply channel error is retained"
        );
        Ok(())
    }

    #[test]
    fn native_errors_distinguish_replaced_roots_malformed_counts_and_overflow() -> gix_error::TestResult {
        let directory = tempfile::tempdir()?;
        let root = directory.path().join("watched");
        std::fs::create_dir(&root)?;
        let backend = backend()?;
        let mut read = native::Read::new(&backend.port, 1, &root, Scope::default())?;

        let overflow = read
            .events(0)
            .expect_err("zero bytes signal native buffer loss")
            .raise();
        assert!(
            !overflow.is_corrupted(),
            "ordinary native overflow does not imply malformed data"
        );
        assert!(
            !overflow.is_conflict(),
            "overflow retains coverage and only needs a rescan"
        );
        assert!(
            !overflow.is_resource_exhausted(),
            "notification loss is not an allocation failure or configured allocation limit"
        );
        assert_eq!(
            overflow
                .downcast_any_ref::<io::Error>()
                .expect("the native overflow error is retained")
                .kind(),
            io::ErrorKind::InvalidData,
            "the overflow error kind is unchanged"
        );

        let malformed = read
            .events(u32::MAX)
            .expect_err("a completion cannot exceed its buffer")
            .raise();
        assert!(
            malformed.is_corrupted(),
            "an impossible byte count is malformed native data"
        );
        assert_eq!(
            malformed
                .downcast_any_ref::<io::Error>()
                .expect("the native malformed-buffer error is retained")
                .kind(),
            io::ErrorKind::InvalidData,
            "the malformed-buffer error kind is unchanged"
        );

        std::fs::rename(&root, directory.path().join("old-root"))?;
        std::fs::create_dir(&root)?;
        let replaced = read.check_root().expect_err("the directory has a new identity").raise();
        assert!(replaced.is_conflict(), "the new directory requires re-registration");
        assert!(
            replaced.is_not_found(),
            "the original missing-identity kind remains visible"
        );
        assert!(
            !replaced.is_retryable(),
            "rechecking the old handle cannot restore coverage"
        );
        assert_eq!(
            replaced
                .downcast_any_ref::<io::Error>()
                .expect("the native identity error is retained")
                .kind(),
            io::ErrorKind::NotFound,
            "the identity error kind is unchanged"
        );
        Ok(())
    }
}
