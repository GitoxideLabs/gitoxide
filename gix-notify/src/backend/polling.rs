use std::{path::Path, time::Duration};

use gix_error::{ErrorExt, Result, ResultExt, message};
use notify::{EventKind as Kind, RecursiveMode, Watcher as _};

use crate::{Event, EventKind, Loss, PathKind, Watch, queue};

pub(crate) struct Backend {
    watcher: notify::PollWatcher,
    watches: Vec<Watch>,
}

impl Backend {
    pub(crate) fn new(sender: queue::Sender, interval: Duration) -> Result<Self> {
        // shortcut: Backward mtimes can go undetected, upgrade to `notify` 9 when the MSRV reaches 1.91.
        let watcher = notify::PollWatcher::new(
            move |event| receive(&sender, event, false),
            notify::Config::default()
                .with_poll_interval(interval)
                .with_follow_symlinks(false),
        )
        .or_raise(|| message("could not create polling filesystem watcher"))?;
        Ok(Self {
            watcher,
            watches: Vec::new(),
        })
    }

    pub(crate) fn replace(&mut self, watches: &[Watch]) -> Result {
        for watch in &self.watches {
            if watches.binary_search(watch).is_err() {
                match self.watcher.unwatch(&watch.path) {
                    Err(error) if matches!(error.kind, notify::ErrorKind::WatchNotFound) => {}
                    result => result.or_raise(|| message!("could not stop polling {}", watch.path.display()))?,
                }
            }
        }
        for watch in watches {
            if self.watches.binary_search(watch).is_ok() {
                continue;
            }
            // `notify` reports scan errors through the callback even when `watch()` returns Ok.
            std::fs::metadata(&watch.path).or_raise(|| message!("could not poll {}", watch.path.display()))?;
            let mode = if watch.recursive {
                RecursiveMode::Recursive
            } else {
                RecursiveMode::NonRecursive
            };
            self.watcher
                .watch(&watch.path, mode)
                .or_raise(|| message!("could not poll {}", watch.path.display()))?;
        }
        self.watches = watches.to_vec();
        Ok(())
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn requires_polling(path: &Path) -> bool {
    let Some((existing, filesystem)) = path
        .ancestors()
        .find_map(|path| rustix::fs::statfs(path).ok().map(|stat| (path, stat.f_type as u32)))
    else {
        return false;
    };
    match filesystem {
        0x0102_1997 | 0x0000_6969 | 0xff53_4d42 | 0x0000_517b | 0xfe53_424d => true, // 9P, NFS, CIFS, SMB, SMB2
        0x6573_5546 => !super::inotify::mounts::is_virtiofs(existing),
        _ => false,
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn requires_polling(path: &Path) -> bool {
    path.ancestors()
        .find_map(|path| rustix::fs::statfs(path).ok())
        .is_some_and(|stat| stat.f_flags & libc::MNT_LOCAL as u32 == 0)
}

#[cfg(windows)]
pub(crate) fn requires_polling(path: &Path) -> bool {
    use std::{
        os::windows::ffi::OsStrExt,
        path::{Component, Prefix},
    };
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return false;
    };
    if matches!(prefix.kind(), Prefix::UNC(_, _) | Prefix::VerbatimUNC(_, _)) {
        return true;
    }
    let root: Vec<_> = prefix.as_os_str().encode_wide().chain([b'\\' as u16, 0]).collect();
    const DRIVE_REMOTE: u32 = 4;
    // SAFETY: root is a NUL-terminated UTF-16 string and lives through the call.
    unsafe { windows_sys::Win32::Storage::FileSystem::GetDriveTypeW(root.as_ptr()) == DRIVE_REMOTE }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
pub(crate) fn requires_polling(_path: &Path) -> bool {
    notify::RecommendedWatcher::kind() == notify::WatcherKind::PollWatcher
}

pub(super) fn receive(sender: &queue::Sender, event: notify::Result<notify::Event>, repair_topology: bool) {
    match event {
        Ok(event) => {
            // Loss flags are meaningful even on events whose paths or access kind we ignore.
            // kqueue publishes creates before installing descendant watches and cannot pair renames.
            let repair = repair_topology
                && matches!(
                    event.kind,
                    Kind::Create(_) | Kind::Remove(_) | Kind::Modify(notify::event::ModifyKind::Name(_))
                );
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

pub(super) fn translate(event: notify::Event) -> Option<Event> {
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
