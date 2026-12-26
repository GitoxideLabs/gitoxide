use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    time::Instant,
};

use gix_error::{ErrorExt, ResultExt, message};

use super::{
    Changes, Event, EventKind, InvalidationId, Layout, Options, RepositoryMonitor, Scope, Statistics, WorktreeChange,
    WorktreeChanges, absolute_path, same_path, strip_prefix,
};
use crate::{Error, Repository, Result, bstr::BStr};

impl Layout {
    /// The Git registration ID, as returned by [`crate::Worktree::id()`], or `None` for the main
    /// repository (including a bare one). A linked worktree keeps its ID when its checkout moves,
    /// but Git can reuse the ID after removal. The ID is local to one repository.
    /// Returns an error if the registration name cannot be represented as Git bytes.
    pub fn worktree_id(&self) -> Result<Option<&BStr>> {
        self.registration.as_deref().map(gix_path::os_str_into_bstr).transpose()
    }

    pub(super) fn worktree_change(&self, kind: WorktreeChange) -> Option<WorktreeChanges> {
        Some(WorktreeChanges {
            registration: self.registration.clone(),
            git_dir: self.git_dir.clone(),
            worktree: self.worktree.clone()?,
            kind,
        })
    }
}

impl WorktreeChanges {
    /// The [`Layout::worktree_id()`] at the time of the change, even for [`WorktreeChange::Removed`].
    /// `None` identifies the main checkout when monitoring started in a linked worktree.
    /// Returns an error if the registration name cannot be represented as Git bytes.
    pub fn worktree_id(&self) -> Result<Option<&BStr>> {
        self.registration.as_deref().map(gix_path::os_str_into_bstr).transpose()
    }
}

/// Look up monitored worktrees and inspect nested repositories.
impl RepositoryMonitor {
    /// Layouts of additional checkouts discovered by the most recent successful maintenance.
    ///
    /// Empty until the first service call and when [`Options::all_worktrees`] is disabled.
    /// Temporarily inaccessible checkouts remain listed while their coverage is retried.
    pub fn other_worktrees(&self) -> impl Iterator<Item = &Layout> {
        self.other_worktrees.values().map(|other| &other.layout)
    }

    /// Find a monitored layout by its [`Layout::worktree_id()`] without accessing the filesystem.
    /// `None` selects the main repository, not necessarily the [primary](Self::layout) checkout.
    /// A linked ID is compared exactly and must be representable in native spelling.
    ///
    /// Searches the primary and [`Self::other_worktrees()`]. An absent result can mean that a
    /// registration is filtered out or not yet discovered. A match does not guarantee availability.
    /// Use [`Repository::worktrees()`] to enumerate linked registrations independently of monitoring.
    pub fn worktree_by_id(&self, id: Option<&BStr>) -> Result<Option<&Layout>> {
        let name = id
            .map(|id| gix_path::from_byte_slice(id).map(Path::as_os_str))
            .transpose()?;
        Ok(std::iter::once(self.layout())
            .chain(self.other_worktrees())
            .find(|layout| layout.registration.as_deref() == name))
    }

    /// Absolute checkout roots at which ignore-aware discovery stopped for a nested repository.
    ///
    /// Includes initialized submodules and untracked repositories in all covered worktrees.
    /// Updated during [`Self::service()`]. A discovered `.git` entry need not still exist or be usable.
    pub fn nested_repositories(&self) -> impl Iterator<Item = &Path> {
        std::iter::once(self)
            .chain(self.other_worktrees.values())
            .filter_map(|checkout| checkout.directory_inventory.as_ref())
            .flat_map(|inventory| {
                inventory
                    .disk_repositories
                    .iter()
                    .filter(|path| inventory.watches.contains_key(*path))
                    .map(PathBuf::as_path)
            })
    }
}

// Determine which metadata and checkout watches the current subscriptions require.
impl RepositoryMonitor {
    pub(super) fn all_worktrees_enabled(&self) -> bool {
        self.options.all_worktrees
    }

    pub(super) fn metadata_is_shared(&self) -> bool {
        self.shared_metadata || self.all_worktrees_enabled()
    }

    /// Whether checkout coverage is enabled for the subscribed administrative directory `git_dir`.
    #[cfg(feature = "status-monitor")]
    pub(crate) fn covers_worktree(&self, git_dir: &Path) -> bool {
        self.options.worktree_coverage.is_some()
            && (same_path(git_dir, &self.layout.git_dir, self.ignore_case)
                || self.all_worktrees_enabled() && self.includes_worktree(git_dir))
            && self
                .options
                .checkout_filter
                .as_ref()
                .is_none_or(|paths| paths.iter().any(|path| same_path(path, git_dir, self.ignore_case)))
    }

    pub(super) fn includes_worktree(&self, git_dir: &Path) -> bool {
        self.options
            .worktree_filter
            .as_ref()
            .is_none_or(|paths| paths.iter().any(|path| same_path(path, git_dir, self.ignore_case)))
    }
}

// Collect index and worktree invalidations for one checkout.
impl RepositoryMonitor {
    pub(super) fn take_changes(&mut self, now: Instant) -> Changes {
        let (changes, ids) = self.take_invalidations(now);
        debug_assert!(ids.is_empty(), "only the primary watches application dependencies");
        changes
    }

    pub(super) fn take_invalidations(&mut self, now: Instant) -> (Changes, Vec<InvalidationId>) {
        let pending = self.pending_metadata.take_due(now);
        let mut changes = pending.changes;
        self.pending_worktree.merge_due(&mut changes, now, &self.options);
        if !self.options.metadata {
            changes = Changes {
                worktree: changes.worktree,
                ..Changes::default()
            };
        }
        if let Some(Scope::Paths(paths)) = &mut changes.worktree {
            paths.sort_by(|a, b| a.path.cmp(&b.path));
        }
        (changes, pending.additional.into_iter().collect())
    }

    pub(super) fn is_index_path(&self, path: &Path, may_rename: bool) -> bool {
        if same_path(path, &self.layout.index, self.ignore_case) {
            return true;
        }
        if !may_rename {
            return false;
        }
        let mut index_lock = self.layout.index.as_os_str().to_owned();
        index_lock.push(".lock");
        same_path(path, Path::new(&index_lock), self.ignore_case)
    }

    pub(super) fn observe_index(&mut self, event: &Event, now: Instant) {
        if !self.worktree_enabled() {
            return;
        }
        for path in &event.paths {
            let path = if self.precompose_unicode {
                gix_utils::str::precompose_path(path.as_path().into())
            } else {
                path.as_path().into()
            };
            if self.is_index_path(&path, matches!(event.kind, EventKind::Rename | EventKind::Any)) {
                self.pending_worktree.add(Changes::index(), &self.options);
                self.index_dirty = true;
                self.maintenance = Some(now);
                break;
            }
        }
    }
}

// Reconcile additional checkouts with Git's registrations and the worktree filter.
impl RepositoryMonitor {
    pub(super) fn maintain_other_worktrees(
        &mut self,
        repo: &Repository,
        now: Instant,
        statistics: &mut Statistics,
        errors: &mut Vec<Error>,
    ) -> Result<()> {
        // List before reconciling: a failed enumeration must not look like every checkout disappeared.
        let linked = repo
            .worktrees()
            .or_raise(|| message("could not enumerate worktrees for monitoring"))?;
        let mut seen = HashSet::new();
        let mut pending = Vec::new();
        let main_git_dir = absolute_path(repo.common_dir(), repo.current_dir(), self.precompose_unicode)?;
        if !same_path(&main_git_dir, &self.layout.git_dir, self.ignore_case) && self.includes_worktree(&main_git_dir) {
            seen.insert(main_git_dir.clone());
            if self.other_needs_maintenance(&main_git_dir, now) {
                pending.push((main_git_dir, repo.main_repo()));
            }
        }
        for proxy in linked {
            let git_dir = absolute_path(proxy.git_dir(), repo.current_dir(), self.precompose_unicode)?;
            if same_path(&git_dir, &self.layout.git_dir, self.ignore_case) || !self.includes_worktree(&git_dir) {
                continue;
            }
            seen.insert(git_dir.clone());
            if self.other_needs_maintenance(&git_dir, now) {
                // Do not let the permissive opener silently suppress an unreadable registration.
                let other = proxy
                    .base()
                    .and_then(|_| proxy.into_repo_with_possibly_inaccessible_worktree());
                pending.push((git_dir, other));
            }
        }
        let mut jobs = Vec::new();
        for (git_dir, repo) in pending {
            match self.prepare_other(&git_dir, repo) {
                Ok(Some(repo)) => {
                    let other = self.other_worktrees.remove(&git_dir).expect("prepared checkout");
                    jobs.push((git_dir, repo, other, Statistics::default(), Vec::new(), Ok(())));
                }
                Ok(None) => {
                    self.undiscovered_worktrees.remove(&git_dir);
                }
                Err(err) => self.other_failed(git_dir, now, err, errors),
            }
        }
        let maintain = |(_, repo, other, stats, errs, result): &mut (_, Repository, RepositoryMonitor, _, _, _)| {
            *result = other.maintain(repo, now, stats, errs);
        };
        if let Some(pool) = &self.options.thread_pool {
            pool.for_each(
                &mut jobs,
                self.options.worktree_limit.map_or(pool.size(), Into::into),
                maintain,
            );
        } else {
            jobs.iter_mut().for_each(maintain);
        }
        for (git_dir, _, other, stats, errs, result) in jobs {
            self.other_worktrees.insert(git_dir.clone(), other);
            statistics.merge(stats);
            errors.extend(errs);
            match result {
                Ok(()) => {
                    self.undiscovered_worktrees.remove(&git_dir);
                }
                Err(err) => self.other_failed(git_dir, now, err, errors),
            }
        }
        let missing: Vec<_> = self
            .other_worktrees
            .keys()
            .filter(|key| !seen.contains(*key))
            .cloned()
            .collect();
        self.undiscovered_worktrees.retain(|git_dir, _| seen.contains(git_dir));
        for git_dir in missing {
            let exists = git_dir.try_exists();
            if !matches!(exists, Ok(false)) && !self.other_needs_maintenance(&git_dir, now) {
                continue;
            }
            match exists {
                Ok(false) => {
                    if let Some(other) = self.other_worktrees.remove(&git_dir) {
                        statistics.removed += other.worktree.registered.len();
                        #[cfg(target_os = "macos")]
                        {
                            statistics.removed += other.external_ignores.registered_len();
                        }
                        self.retired_worktrees
                            .extend(other.layout.worktree_change(WorktreeChange::Removed));
                    }
                }
                Ok(true) => errors.push(
                    message!(
                        "worktree registration in {} is incomplete; retaining its coverage",
                        git_dir.display()
                    )
                    .raise(),
                ),
                Err(error) => errors.push(error.and_raise(message!(
                    "could not inspect worktree registration in {}",
                    git_dir.display()
                ))),
            }
            if let Some(other) = self.other_worktrees.get_mut(&git_dir) {
                other.degrade_metadata(now);
            }
        }
        // Child-private inventories are installed by the parent, including when only a child changed.
        self.metadata_dirty = true;
        Ok(())
    }

    pub(super) fn retire_unselected_worktrees(&mut self, statistics: &mut Statistics) {
        let excluded: Vec<_> = self
            .other_worktrees
            .keys()
            .filter(|git_dir| !self.includes_worktree(git_dir))
            .cloned()
            .collect();
        for git_dir in excluded {
            if let Some(other) = self.other_worktrees.remove(&git_dir) {
                statistics.removed += other.worktree.registered.len();
                #[cfg(target_os = "macos")]
                {
                    statistics.removed += other.external_ignores.registered_len();
                }
                self.retired_worktrees
                    .extend(other.layout.worktree_change(WorktreeChange::Removed));
            }
        }
        let filter = self.options.worktree_filter.as_ref();
        self.undiscovered_worktrees.retain(|git_dir, _| {
            filter.is_none_or(|paths| paths.iter().any(|path| same_path(path, git_dir, self.ignore_case)))
        });
    }

    fn other_needs_maintenance(&self, git_dir: &Path, now: Instant) -> bool {
        self.other_worktrees.get(git_dir).map_or_else(
            || {
                self.undiscovered_worktrees
                    .get(git_dir)
                    .is_none_or(|deadline| *deadline <= now)
            },
            |other| other.maintenance.is_some_and(|deadline| deadline <= now),
        )
    }

    fn degrade_metadata(&mut self, now: Instant) {
        self.maintenance_failed(now);
        self.metadata_dirty = true;
        self.inventory_dirty = true;
        self.index_dirty = true;
        // A vanished checkout must not poison the shared union with its old registration paths.
        self.metadata.registered = super::inventory::private_metadata_watches(&self.layout);
        if self.worktree_enabled() {
            super::inventory::watch_parent(&self.layout, &mut self.metadata.registered, &self.layout.index);
        }
        self.maintenance = Some(now + self.options.retry_interval);
    }

    fn prepare_other(&mut self, git_dir: &Path, repo: Result<Repository>) -> Result<Option<Repository>> {
        let repo = repo?;
        if repo.workdir().is_none() {
            if self.other_worktrees.contains_key(git_dir)
                || !same_path(git_dir, &self.layout.common_dir, self.ignore_case)
            {
                return Err(message!("could not resolve the checkout for {}", git_dir.display()).raise());
            }
            return Ok(None);
        }
        let other = match self.other_worktrees.entry(git_dir.to_owned()) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                let mut other = repo.monitor(Options {
                    all_worktrees: false,
                    worktree_filter: None,
                    additional_paths: Vec::new(),
                    ..self.options.clone()
                })?;
                other.started = self.started;
                other.shared_metadata = true;
                other.worktree_transition = Some(WorktreeChange::Added);
                entry.insert(other)
            }
            std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
        };
        let layout = Layout::for_options(&repo, &other.options)?;
        if other.layout.worktree != layout.worktree {
            if let Some(previous_worktree) = other.layout.worktree.clone() {
                other.worktree_transition = Some(WorktreeChange::Moved { previous_worktree });
            }
            // Do not relabel pending old-root paths as paths in the new checkout.
            other.pending_metadata = super::Pending::default();
            other.pending_worktree = super::PendingWorktree::default();
        }
        other.maintenance = None;
        Ok(Some(repo))
    }

    fn other_failed(&mut self, git_dir: PathBuf, now: Instant, error: Error, errors: &mut Vec<Error>) {
        errors.push(error.and_raise(message!(
            "could not maintain worktree monitoring for {}",
            git_dir.display()
        )));
        if let Some(other) = self.other_worktrees.get_mut(&git_dir) {
            other.degrade_metadata(now);
        } else {
            self.undiscovered_worktrees
                .insert(git_dir, now + self.options.retry_interval);
        }
    }
}

pub(super) fn is_private_metadata(path: &Path, git_dir: &Path, ignore_case: bool) -> bool {
    let Some(relative) = strip_prefix(path, git_dir, ignore_case) else {
        return false;
    };
    if relative.as_os_str().is_empty() {
        return true;
    }
    let Some(first) = relative.components().next() else {
        return false;
    };
    let first = Path::new(first.as_os_str());
    [
        "HEAD",
        "index",
        "index.lock",
        "config.worktree",
        "commondir",
        "gitdir",
        "ORIG_HEAD",
        "FETCH_HEAD",
        "MERGE_HEAD",
        "REBASE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "AUTO_MERGE",
        "MERGE_MSG",
        "MERGE_MODE",
        "SQUASH_MSG",
        "BISECT_LOG",
        "BISECT_START",
        "rebase-apply",
        "rebase-merge",
        "sequencer",
    ]
    .iter()
    .any(|name| same_path(first, Path::new(name), ignore_case))
        || ["refs/bisect", "refs/rewritten", "refs/worktree"]
            .iter()
            .any(|prefix| strip_prefix(relative, Path::new(prefix), ignore_case).is_some())
}
