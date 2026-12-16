use gix_error::{ErrorExt, Result, ResultExt, message};
use gix_parallel::{Mutable, OwnShared, lock};
use notify::EventKind as Kind;

use crate::{Event, EventKind, Loss, PathKind, Watch, queue};

/// Tests can select a watcher independently of `RecommendedWatcher`.
pub(crate) struct Backend<W = notify::RecommendedWatcher> {
    watcher: W,
    watches: Vec<Watch>,
    registration: OwnShared<Mutable<Registration>>,
}

#[derive(Default)]
struct Registration {
    id: u64,
    active: bool,
    error: Option<notify::Error>,
}

struct Receiver {
    sender: queue::Sender,
    registration: OwnShared<Mutable<Registration>>,
    freebsd_inotify: bool,
}

impl<W: notify::Watcher> Backend<W> {
    pub(crate) fn synchronize_at(
        &mut self,
        _: &std::path::Path,
        _: std::time::Instant,
        _: u64,
    ) -> std::result::Result<crate::Fence, crate::SynchronizeError> {
        Err(crate::SynchronizeError::Unsupported)
    }

    pub(crate) fn new(watches: &[Watch], sender: queue::Sender, _options: crate::Options) -> Result<Self> {
        let registration = OwnShared::new(Mutable::new(Registration::default()));
        let sender = Receiver {
            sender,
            registration: registration.clone(),
            freebsd_inotify: cfg!(target_os = "freebsd") && W::kind() == notify::WatcherKind::Inotify,
        };
        let watcher = W::new(move |event| receive(&sender, event), notify::Config::default())
            .or_raise(|| message("could not create filesystem notification backend"))?;
        let mut out = Self {
            watcher,
            watches: Vec::new(),
            registration,
        };
        out.replace(watches)?;
        Ok(out)
    }

    pub(crate) fn replace(&mut self, watches: &[Watch]) -> Result {
        // Resolve aliases so native registrations and emitted paths use the same spelling.
        let mut paths = std::collections::BTreeMap::new();
        for watch in watches {
            let path = watch
                .path
                .canonicalize()
                .or_raise(|| message!("could not resolve watched path {}", watch.path.display()))?;
            paths
                .entry(path)
                .and_modify(|recursive| *recursive |= watch.recursive)
                .or_insert(watch.recursive);
        }
        let watches: Vec<_> = paths
            .iter()
            .filter(|(path, _)| !path.ancestors().skip(1).any(|parent| paths.get(parent) == Some(&true)))
            .map(|(path, recursive)| Watch {
                path: path.clone(),
                recursive: *recursive,
            })
            .collect();
        for watch in &self.watches {
            if watches.binary_search(watch).is_err() {
                match self.watcher.unwatch(&watch.path) {
                    Err(error) if matches!(error.kind, notify::ErrorKind::WatchNotFound) => {}
                    result => result.or_raise(|| message!("could not stop watching {}", watch.path.display()))?,
                }
            }
        }
        for watch in &watches {
            if self.watches.binary_search(watch).is_ok() {
                continue;
            }
            self.register(watch)
                .or_raise(|| message!("could not watch {}", watch.path.display()))?;
        }
        self.watches = watches;
        Ok(())
    }

    fn register(&mut self, watch: &Watch) -> notify::Result<()> {
        let mode = if watch.recursive {
            notify::RecursiveMode::Recursive
        } else {
            notify::RecursiveMode::NonRecursive
        };
        let id = {
            let mut registration = lock(&self.registration);
            registration.id = registration.id.wrapping_add(1);
            registration.active = true;
            registration.id
        };
        let result = self
            .watcher
            .watch_with(&watch.path, notify::WatchPathConfig::new(mode).with_user_data(id));
        let reported = {
            let mut registration = lock(&self.registration);
            registration.active = false;
            registration.error.take()
        };
        result.and(reported.map_or(Ok(()), Err))
    }
}

fn receive(receiver: &Receiver, event: notify::Result<notify::Event>) {
    // A recursive walk can report its errors through the handler before watch_with() returns.
    // The watch ID keeps errors from existing watches on the normal notification path.
    if let Err(error) = event {
        let mut registration = lock(&receiver.registration);
        if registration.active && error.user_data() == Some(registration.id) {
            registration.error.get_or_insert(error);
            return;
        }
        drop(registration);
        publish_event(&receiver.sender, Err(error), receiver.freebsd_inotify);
    } else {
        publish_event(&receiver.sender, event, receiver.freebsd_inotify);
    }
}

fn publish_event(sender: &queue::Sender, event: notify::Result<notify::Event>, freebsd_inotify: bool) {
    match event {
        Ok(event) => {
            // Loss flags are meaningful even on events whose paths or access kind we ignore.
            // Both BSD backends can publish topology changes before installing descendant
            // watches. Removals and renames can also end coverage of a directly watched root.
            let repair = cfg!(any(
                target_os = "freebsd",
                target_os = "openbsd",
                target_os = "netbsd",
                target_os = "dragonfly"
            )) && matches!(
                event.kind,
                Kind::Create(_) | Kind::Remove(_) | Kind::Modify(notify::event::ModifyKind::Name(_))
            ) && !(freebsd_inotify && is_regular_file_create(&event));
            let loss = (event.need_rescan() || repair).then_some(Loss::Rescan);
            let error = repair.then(|| {
                gix_error::conflict("filesystem notification topology changed; re-register compatibility watches")
                    .raise()
            });
            if let Some(event) = translate(event) {
                if event.paths.is_empty() {
                    sender.publish(Vec::new(), Some(loss.unwrap_or(Loss::Rescan)), error);
                } else {
                    sender.publish(vec![event], loss, error);
                }
            } else if loss.is_some() {
                sender.publish(Vec::new(), loss, error);
            }
        }
        Err(error) => sender.publish(
            Vec::new(),
            Some(Loss::BackendError),
            Some(error.and_raise(message("filesystem notification backend failed").conflict())),
        ),
    }
}

fn is_regular_file_create(event: &notify::Event) -> bool {
    // inotify does not install watches for newly created regular files. It also reports
    // symlinks as file creates, but a recursive registration can follow them to directories.
    !event.need_rescan()
        && matches!(event.kind, Kind::Create(notify::event::CreateKind::File))
        && matches!(event.paths.as_slice(), [path] if path.is_absolute()
            && path.symlink_metadata().is_ok_and(|metadata| metadata.is_file()))
}

fn translate(event: notify::Event) -> Option<Event> {
    use notify::event::{AccessKind, AccessMode, CreateKind, ModifyKind, RemoveKind};

    let (kind, path_kind) = match event.kind {
        Kind::Access(AccessKind::Close(AccessMode::Write)) => (EventKind::Modify, PathKind::Any),
        Kind::Access(_) => return None,
        Kind::Create(kind) => (
            EventKind::Create,
            match kind {
                CreateKind::File => PathKind::File,
                CreateKind::Folder => PathKind::Directory,
                _ => PathKind::Any,
            },
        ),
        Kind::Remove(kind) => (
            EventKind::Remove,
            match kind {
                RemoveKind::File => PathKind::File,
                RemoveKind::Folder => PathKind::Directory,
                _ => PathKind::Any,
            },
        ),
        Kind::Modify(ModifyKind::Name(_)) => (EventKind::Rename, PathKind::Any),
        Kind::Modify(_) => (EventKind::Modify, PathKind::Any),
        _ => (EventKind::Any, PathKind::Any),
    };
    Some(Event {
        paths: event.paths,
        kind,
        path_kind,
    })
}

#[cfg(test)]
mod tests;
