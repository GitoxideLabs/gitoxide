use std::{collections::BTreeSet, path::PathBuf};

use gix_error::{ErrorExt, Result, ResultExt, message};
use gix_parallel::{Mutable, OwnShared, lock};
use notify::EventKind as Kind;

use crate::{Event, EventKind, Loss, PathKind, Watch, queue};

type WatchedRoots = Mutable<BTreeSet<PathBuf>>;

/// Tests can select a watcher independently of `RecommendedWatcher`.
pub(crate) struct Backend<W = notify::RecommendedWatcher> {
    watcher: W,
    watches: Vec<Watch>,
    registration: OwnShared<Mutable<Registration>>,
    roots: Option<OwnShared<WatchedRoots>>,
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
    roots: Option<OwnShared<WatchedRoots>>,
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
        let roots = (cfg!(target_os = "ios") && W::kind() == notify::WatcherKind::Kqueue)
            .then(|| OwnShared::new(Mutable::new(BTreeSet::new())));
        let sender = Receiver {
            sender,
            registration: registration.clone(),
            roots: roots.clone(),
        };
        let watcher = W::new(move |event| receive(&sender, event), notify::Config::default())
            .or_raise(|| message("could not create filesystem notification backend"))?;
        let mut out = Self {
            watcher,
            watches: Vec::new(),
            registration,
            roots,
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
        if let Some(roots) = &self.roots {
            // Publish the canonical roots before native calls can deliver events for them.
            *lock(roots) = watches.iter().map(|watch| watch.path.clone()).collect();
        }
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
        publish_event(&receiver.sender, Err(error), receiver.roots.as_deref());
    } else {
        publish_event(&receiver.sender, event, receiver.roots.as_deref());
    }
}

fn publish_event(sender: &queue::Sender, event: notify::Result<notify::Event>, roots: Option<&WatchedRoots>) {
    match event {
        Ok(event) => {
            // Loss flags are meaningful even on events whose paths or access kind we ignore.
            let repair = cfg!(any(
                target_os = "freebsd",
                target_os = "openbsd",
                target_os = "netbsd",
                target_os = "dragonfly"
            )) && matches!(
                event.kind,
                Kind::Create(_) | Kind::Remove(_) | Kind::Modify(notify::event::ModifyKind::Name(_))
            );
            // On iOS, kqueue can drop a root's native watch on removal or rename.
            let lost_root = matches!(
                event.kind,
                Kind::Remove(_) | Kind::Modify(notify::event::ModifyKind::Name(_))
            ) && roots.is_some_and(|roots| {
                let roots = lock(roots);
                event.paths.iter().any(|path| roots.contains(path))
            });
            let repair = repair || lost_root;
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
