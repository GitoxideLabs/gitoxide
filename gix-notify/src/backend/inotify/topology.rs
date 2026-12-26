//! Change registrations on the reader thread so old events never acquire a new path.
use super::*;
use crate::{Watcher, WatcherBackend};
use gix_parallel::lock;

impl Watcher {
    pub(crate) fn covered_recursively(&self, path: &Path) -> bool {
        path.ancestors().skip(1).any(|parent| {
            self.desired
                .binary_search_by(|watch| watch.path.as_path().cmp(parent))
                .is_ok_and(|idx| self.desired[idx].recursive)
        })
    }

    pub(crate) fn try_replace_subtree(&mut self, path: &Path, paths: &BTreeMap<PathBuf, bool>) -> bool {
        let WatcherBackend::Directory(Some(backend)) = &self.backend else {
            return false;
        };
        if !self.polled.is_empty() || lock(&self.state).needs_restart {
            return false;
        }
        let additions: Vec<_> = Self::reduced_watches(paths).collect();
        if !backend.update(Some(path), &additions) {
            return false;
        }
        self.desired.retain(|watch| !watch.path.starts_with(path));
        self.extend_desired(additions);
        true
    }
}

impl Stream {
    pub(super) fn update_roots(&mut self, watches: Vec<Watch>) -> Result {
        let roots: BTreeMap<_, _> = watches.into_iter().map(|w| (w.path, w.recursive)).collect();
        let mounts = mounts::snapshot(&roots)?;
        self.verify_mounts()?;
        for (path, &recursive) in &roots {
            if !self.roots.contains_key(path) {
                if !path.canonicalize().is_ok_and(|physical| physical == *path) {
                    return Err(conflict("expected canonical inotify roots").raise());
                }
                self.add_tree(path, recursive)?;
            }
        }
        // Only independent trees change. Retained descriptors keep their queued events.
        let previous = std::mem::replace(&mut self.roots, roots);
        for path in previous.keys() {
            if !self.roots.contains_key(path) {
                self.retire_below(path)?;
            }
        }
        self.logical.clone_from(&self.roots);
        self.mounts = mounts;
        self.verify()
    }

    fn retire(&mut self, path: &Path) -> Result {
        let descriptor = self.paths.remove(path).expect("retiring an installed watch");
        self.directories.remove(&descriptor);
        match self.native.watches().remove(descriptor) {
            Ok(()) => Ok(()),
            // Automatic removal (e.g. DELETE_SELF) also queues IN_IGNORED.
            Err(err) if err.kind() == io::ErrorKind::InvalidInput => Ok(()),
            Err(err) => Err(err.and_raise(message!("could not retire inotify watch for {}", path.display()))),
        }
    }

    fn retire_below(&mut self, path: &Path) -> Result {
        while let Some((child, _)) = self.paths.range(path.to_owned()..).next()
            && child.starts_with(path)
        {
            self.retire(&child.clone())?;
        }
        Ok(())
    }

    pub(super) fn update(&mut self, remove: Option<&Path>, additions: &[Watch]) -> bool {
        // With canonical directory registrations the logical and physical roots are
        // identical. Stage the new set in one map, retaining the other for rollback.
        if self.failed || !self.canonical {
            return false;
        }
        if let Some(path) = remove
            && (!self.roots.contains_key(path)
                || !self.retained_ancestor(path) && !additions.iter().any(|watch| watch.path == path))
        {
            return false;
        }
        if additions
            .iter()
            .any(|watch| !self.retained_ancestor(&watch.path) && !self.roots.contains_key(&watch.path))
        {
            return false;
        }

        if let Err(error) = self.verify_mounts() {
            self.coverage_lost(error);
            return false;
        }
        let mut added = Vec::new();
        apply(&mut self.roots, remove, additions);
        if self.verify_mounts().is_err()
            || additions.iter().any(|watch| {
                let covered = self.recursive(&watch.path) || self.logical.get(&watch.path) == Some(&true);
                // A recursive subscriber may already cover this name. Never silently
                // promote a missing descriptor to a complete recursive registration.
                if covered || remove.is_some() {
                    let absent = remove.is_some()
                        && self.logical.contains_key(&watch.path)
                        && self.observes_absence(&watch.path);
                    return !(absent || self.matches_identity(&watch.path));
                }
                self.install_tree(&watch.path, watch.recursive, Some(&mut added), false)
                    .is_err()
            })
        {
            self.roots.clone_from(&self.logical);
            for path in added {
                if let Err(error) = self.retire(&path) {
                    self.coverage_lost(error);
                    break;
                }
            }
            return false;
        }
        apply(&mut self.logical, remove, additions);
        if let Some(path) = remove {
            let obsolete: Vec<_> = self
                .paths
                .range(path.to_owned()..)
                .take_while(|(child, _)| child.starts_with(path))
                .filter(|(child, _)| !self.roots.contains_key(*child) && !self.recursive(child))
                .map(|(child, _)| child.clone())
                .collect();
            for child in obsolete {
                if let Err(error) = self.retire(&child) {
                    self.coverage_lost(error);
                    return false;
                }
            }
        }
        true
    }

    fn retained_ancestor(&self, path: &Path) -> bool {
        path.ancestors()
            .skip(1)
            .filter(|parent| self.roots.contains_key(*parent))
            .last()
            .is_some_and(|root| self.matches_identity(root))
    }

    fn matches_identity(&self, path: &Path) -> bool {
        self.paths
            .get(path)
            .is_some_and(|wd| identity(path).is_ok_and(|id| id == self.directories[wd].identity))
    }

    /// An absent nested name remains observable through a chain of requested parents.
    pub(super) fn observes_absence(&self, root: &Path) -> bool {
        for path in root.ancestors() {
            if self.paths.contains_key(path) || !self.roots.contains_key(path) {
                break;
            }
            if path
                .parent()
                .is_some_and(|parent| self.paths.contains_key(parent) && self.roots.contains_key(parent))
            {
                return match std::fs::symlink_metadata(path) {
                    Ok(metadata) => !metadata.is_dir(),
                    Err(err) => err.kind() == io::ErrorKind::NotFound,
                };
            }
        }
        false
    }

    pub(super) fn observe_directory(&mut self, path: &Path, mask: EventMask) -> Result {
        // Linux queues the parent events before MOVE_SELF. A watch installed
        // in response to MOVED_TO can receive the trailing event for that move.
        // Descriptor IDs increase, so an older parent watch covers the move.
        let move_without_prior_parent = mask.contains(EventMask::MOVE_SELF)
            && path
                .parent()
                .and_then(|parent| self.paths.get(parent))
                .zip(self.paths.get(path))
                .is_none_or(|(parent, child)| parent >= child);
        if mask.intersects(EventMask::UNMOUNT | EventMask::IGNORED) || move_without_prior_parent {
            return Err(message!("inotify directory coverage changed at {}", path.display()).conflict_error());
        }
        let incoming = mask.intersects(EventMask::CREATE | EventMask::MOVED_TO);
        let outgoing = mask.intersects(EventMask::MOVED_FROM | EventMask::DELETE | EventMask::DELETE_SELF);
        if !incoming && !outgoing {
            return Ok(());
        }
        let roots: Vec<_> = self
            .roots
            .range(path.to_owned()..)
            .take_while(|(root, _)| root.starts_with(path))
            .map(|(root, &recursive)| (root.clone(), recursive))
            .collect();
        // MOVED_TO can overwrite a watched directory. Retire the old prefix before
        // following the destination, even when the endpoints arrive in separate reads.
        if (outgoing || mask.contains(EventMask::MOVED_TO)) && (self.paths.contains_key(path) || !roots.is_empty()) {
            let parent_watched = path.parent().is_some_and(|parent| self.paths.contains_key(parent));
            // Every explicit root below the removed name must have a watched parent.
            // Otherwise an intermediate directory could reappear without notification.
            let connected = roots.iter().all(|(root, _)| {
                self.logical.contains_key(root)
                    && (root == path || root.parent().is_some_and(|parent| self.roots.contains_key(parent)))
            });
            if !parent_watched || !self.accepts(path) || !connected {
                return Err(message!(
                    "inotify lost a directory without continuous parent coverage: {}",
                    path.display()
                )
                .conflict_error());
            }
            self.retire_below(path)?;
        }
        if incoming {
            if self.recursive(path) {
                self.restore(path, true)?;
            } else {
                // Explicit shallow watches are a caller-supplied inventory. Restore only
                // requested names, without enumerating ignored descendants.
                for (root, recursive) in roots {
                    if root.parent().is_some_and(|parent| self.paths.contains_key(parent)) {
                        self.restore(&root, recursive)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn restore(&mut self, path: &Path, recursive: bool) -> Result {
        match std::fs::symlink_metadata(path) {
            Ok(metadata) if metadata.is_dir() => self.install_tree(path, recursive, None, true),
            // A later parent notification covers a vanished or replaced name.
            Ok(_) => Ok(()),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err.and_raise(message!("could not inspect inotify directory {}", path.display()))),
        }
    }
}

/// Apply a reduced set of additions or replace a single subtree by the registrations
/// still required by other subscribers.
fn apply(roots: &mut BTreeMap<PathBuf, bool>, remove: Option<&Path>, additions: &[Watch]) {
    let trim = |roots: &mut BTreeMap<PathBuf, bool>, path: &Path| {
        while let Some((child, _)) = roots.range(path.to_owned()..).next()
            && child.starts_with(path)
        {
            roots.remove(&child.clone());
        }
    };
    if let Some(path) = remove {
        trim(roots, path);
    }
    for Watch { path, recursive } in additions {
        if path.ancestors().skip(1).any(|parent| roots.get(parent) == Some(&true)) {
            continue;
        }
        if *recursive {
            trim(roots, path);
        }
        *roots.entry(path.clone()).or_default() |= recursive;
    }
}
