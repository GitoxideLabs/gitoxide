use gix_error::{ErrorExt, Result, ResultExt, message};
use notify::Watcher as _;

use crate::{Watch, queue};

#[cfg(test)]
use {
    super::polling::translate,
    crate::{EventKind, Loss},
    notify::EventKind as Kind,
};

pub(crate) struct Backend {
    watcher: notify::RecommendedWatcher,
    watches: Vec<Watch>,
}

impl Backend {
    pub(crate) fn synchronize_at(
        &mut self,
        _: &std::path::Path,
        _: std::time::Instant,
        _: u64,
    ) -> std::result::Result<crate::Fence, crate::SynchronizeError> {
        Err(crate::SynchronizeError::Unsupported)
    }

    pub(crate) fn new(watches: &[Watch], sender: queue::Sender, options: crate::Options) -> Result<Self> {
        if options.backend == crate::BackendMode::Native
            && notify::RecommendedWatcher::kind() == notify::WatcherKind::PollWatcher
        {
            return Err(gix_error::unsupported("this platform has no native filesystem watcher").raise());
        }
        let watcher = notify::recommended_watcher(move |event| receive(&sender, event))
            .or_raise(|| message("could not create filesystem notification backend"))?;
        let mut out = Self {
            watcher,
            watches: Vec::new(),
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
            self.watcher
                .watch(
                    &watch.path,
                    if watch.recursive {
                        notify::RecursiveMode::Recursive
                    } else {
                        notify::RecursiveMode::NonRecursive
                    },
                )
                .or_raise(|| message!("could not watch {}", watch.path.display()))?;
        }
        self.watches = watches;
        Ok(())
    }
}

fn receive(sender: &queue::Sender, event: notify::Result<notify::Event>) {
    super::polling::receive(
        sender,
        event,
        cfg!(any(
            target_os = "freebsd",
            target_os = "openbsd",
            target_os = "netbsd",
            target_os = "dragonfly"
        )),
    );
}

#[cfg(test)]
mod tests;
