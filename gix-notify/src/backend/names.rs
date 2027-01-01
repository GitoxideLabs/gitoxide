//! File subscriptions report the requested name even when its binding changes.
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::mpsc,
    thread::JoinHandle,
    time::{Duration, SystemTime},
};

use gix_error::{ErrorExt, Result, ResultExt, message};

use crate::{Budget, Event, EventKind, Loss, Options, PathKind, Watch, Watcher, queue};

#[derive(Default)]
pub(crate) struct Backends {
    #[cfg(target_os = "macos")]
    native: Option<super::files::Backend>,
    #[cfg(not(target_os = "macos"))]
    native: Option<Observer>,
    polling: Option<Observer>,
}

impl Backends {
    pub(crate) fn install(
        &mut self,
        native: &[Watch],
        polled: &[Watch],
        sender: impl Fn() -> queue::Sender,
        options: Options,
    ) -> Result {
        if !native.is_empty() {
            #[cfg(target_os = "macos")]
            {
                self.native = Some(super::files::Backend::new(native, sender(), options)?);
            }
            #[cfg(not(target_os = "macos"))]
            {
                let parents = Watcher::new(Options {
                    backend: crate::BackendMode::Native,
                    ..options
                })?;
                self.native = Some(Observer::new(
                    native,
                    sender(),
                    Some(parents),
                    options.root_check_interval,
                )?);
            }
        }
        if !polled.is_empty() {
            self.polling = Some(Observer::new(polled, sender(), None, Some(options.poll_interval))?);
        }
        Ok(())
    }
}

struct Observer {
    wake: mpsc::SyncSender<bool>,
    worker: Option<JoinHandle<()>>,
}

impl Drop for Observer {
    fn drop(&mut self) {
        let _ = self.wake.send(false);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Observer {
    fn new(
        watches: &[Watch],
        sender: queue::Sender,
        mut parents: Option<Watcher>,
        interval: Option<Duration>,
    ) -> Result<Self> {
        let mut files = watches
            .iter()
            .map(|watch| Ok((watch.path.clone(), State::read(&watch.path)?)))
            .collect::<Result<Vec<_>>>()?;
        let (wake, receive) = mpsc::sync_channel(1);
        if let Some(parents) = &mut parents {
            let notify = wake.clone();
            parents.set_waker(move || {
                let _ = notify.try_send(true);
            });
            retry_binding(|| bind(parents, &files))?;
        }
        let worker = std::thread::Builder::new()
            .name("gix-notify files".into())
            .spawn(move || {
                if let Err(error) = observe(&mut files, parents, interval, receive, &sender) {
                    sender.publish(Vec::new(), Some(Loss::BackendError), Some(error));
                }
            })
            .or_raise(|| message("could not start file observer"))?;
        Ok(Self {
            wake,
            worker: Some(worker),
        })
    }
}

fn observe(
    files: &mut [(PathBuf, State)],
    mut parents: Option<Watcher>,
    interval: Option<Duration>,
    receive: mpsc::Receiver<bool>,
    sender: &queue::Sender,
) -> Result {
    while match interval {
        Some(timeout) => matches!(
            receive.recv_timeout(timeout),
            Ok(true) | Err(mpsc::RecvTimeoutError::Timeout)
        ),
        None => receive.recv() == Ok(true),
    } {
        let batch = parents.as_mut().map(|watcher| {
            watcher.drain(Budget {
                max_events: usize::MAX,
                max_bytes: usize::MAX,
            })
        });
        // After losing parent coverage, rebind and invalidate every subscribed name.
        let rescan = batch
            .as_ref()
            .is_some_and(|batch| batch.loss.is_some_and(|loss| loss != Loss::WatchSetChanged));
        let mut changes = Vec::new();
        for (path, state) in &mut *files {
            let next = State::read(path)?;
            let direct = batch.as_ref().is_some_and(|batch| {
                batch
                    .events
                    .iter()
                    .flat_map(|event| &event.paths)
                    .any(|changed| changed == path || Some(changed) == next.link.as_ref())
            });
            if rescan || *state != next || direct {
                changes.push(Event {
                    paths: vec![path.clone()],
                    kind: EventKind::Modify,
                    path_kind: PathKind::File,
                    scope: crate::EventScope::Entry,
                });
            }
            *state = next;
        }
        if let Some(parents) = &mut parents {
            retry_binding(|| bind(parents, files))?;
        }
        if !changes.is_empty() {
            sender.publish(changes, None, None);
        }
    }
    Ok(())
}

pub(super) fn retry_binding<T>(mut bind: impl FnMut() -> Result<T>) -> Result<T> {
    // Bound retries so a constantly changing path still reports lost coverage.
    for _ in 0..2 {
        let result = bind();
        if !result
            .as_ref()
            .is_err_and(|error| error.is_conflict() || error.is_not_found())
        {
            return result;
        }
    }
    bind()
}

// Registration itself wakes the observer, closing the gap between reading a name and binding its parent.
fn bind(parents: &mut Watcher, files: &[(PathBuf, State)]) -> Result {
    let mut roots = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for (path, state) in files {
        for name in std::iter::once(path).chain(state.link.iter()) {
            let parent = name
                .ancestors()
                .skip(1)
                .find(|path| seen.contains(*path) || path.is_dir())
                .ok_or_else(|| message!("no existing parent for {}", name.display()).raise())?;
            if !seen.insert(parent) {
                continue;
            }
            roots.push(Watch {
                path: gix_path::canonicalize(parent)
                    .or_raise(|| message!("could not resolve {}", parent.display()))?
                    .into(),
                recursive: false,
            });
        }
    }
    parents.replace(roots)
}

#[derive(PartialEq)]
pub(super) struct State {
    pub(super) link: Option<PathBuf>,
    pub(super) entry: Option<Stamp>,
    pub(super) target: Option<Stamp>,
}

impl State {
    fn read(path: &Path) -> Result<Self> {
        retry_binding(|| Self::snapshot(path))
    }

    pub(super) fn snapshot(path: &Path) -> Result<Self> {
        let entry = stamp(path, fs::symlink_metadata)?;
        let (link, target) = if entry.as_ref().is_some_and(|entry| entry.kind.is_symlink()) {
            let link = fs::read_link(path).map_err(|error| {
                let context = message!("could not read link {}", path.display());
                if matches!(error.kind(), io::ErrorKind::InvalidInput | io::ErrorKind::NotADirectory) {
                    error.and_raise(context.conflict())
                } else {
                    error.and_raise(context)
                }
            })?;
            (Some(path.with_file_name(link)), stamp(path, fs::metadata)?)
        } else {
            (None, None)
        };
        Ok(Self { link, entry, target })
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Stamp {
    pub(super) kind: fs::FileType,
    modified: Option<SystemTime>,
    len: u64,
    #[cfg(unix)]
    pub(super) identity: (u64, u64),
    #[cfg(unix)]
    changed: (i64, i64),
    #[cfg(windows)]
    created: Option<SystemTime>,
}

pub(super) fn stamp<'a>(
    path: &'a Path,
    read: impl FnOnce(&'a Path) -> io::Result<fs::Metadata>,
) -> Result<Option<Stamp>> {
    #[cfg(unix)]
    use std::os::unix::fs::MetadataExt;
    match read(path) {
        Ok(meta) => Ok(Some(Stamp {
            kind: meta.file_type(),
            modified: meta.modified().ok(),
            len: meta.len(),
            #[cfg(unix)]
            identity: (meta.dev(), meta.ino()),
            #[cfg(unix)]
            changed: (meta.ctime(), meta.ctime_nsec()),
            #[cfg(windows)]
            created: meta.created().ok(),
        })),
        Err(error) if matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) => Ok(None),
        Err(error) => Err(error.and_raise(message!("could not inspect {}", path.display()))),
    }
}
