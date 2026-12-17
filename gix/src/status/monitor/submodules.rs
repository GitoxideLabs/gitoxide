use std::path::PathBuf;

use super::*;
use crate::config::{cache::util::ApplyLeniency, tree::Diff};

pub(super) struct Child {
    pub mount: BString,
    pub top_level: BString,
    pub monitor: RepositoryMonitor,
    pub open_options: crate::open::Options,
    pub worktree: bool,
}

impl Child {
    pub fn service(&mut self, now: Instant) -> crate::notify::Outcome {
        let git_dir = self.monitor.layout().git_dir.clone();
        let worktree = self.monitor.layout().worktree.clone();
        let options = self.open_options.clone_with_trust();
        self.monitor.service(now, || {
            let mut repo = crate::open_opts(&git_dir, options.clone_with_trust())?;
            if repo.workdir().is_none() {
                repo.set_workdir(worktree.clone())?;
            }
            Ok(repo)
        })
    }
}

#[derive(Default)]
pub(super) struct Discovery {
    pub children: BTreeMap<PathBuf, PreparedChild>,
    pub aliased: bool,
    pub paths: Vec<BString>,
}

pub(super) struct PreparedChild {
    pub child: Child,
    pub repository: Repository,
}

pub(super) fn discover(
    repo: &Repository,
    mode: Submodule,
    options: &crate::notify::Options,
    should_interrupt: &dyn Fn() -> bool,
) -> Result<Discovery> {
    let mut out = Discovery::default();
    let mut ancestors = HashSet::new();
    visit(
        repo,
        &BString::default(),
        None,
        mode,
        options,
        should_interrupt,
        &mut ancestors,
        &mut out,
    )?;
    Ok(out)
}

#[expect(
    clippy::too_many_arguments,
    reason = "recursive discovery passes borrowed options and accumulated detached results"
)]
fn visit(
    repo: &Repository,
    mount: &BString,
    top_level: Option<&BString>,
    mode: Submodule,
    options: &crate::notify::Options,
    should_interrupt: &dyn Fn() -> bool,
    ancestors: &mut HashSet<PathBuf>,
    out: &mut Discovery,
) -> Result {
    check_interrupted(should_interrupt)?;
    let git_dir = crate::notify::absolute_path(repo.git_dir(), repo.current_dir(), false)?;
    if ancestors.len() >= 64 || !ancestors.insert(git_dir.clone()) {
        return Err(
            message("submodule repository cycle or excessive nesting while discovering status monitors").raise(),
        );
    }
    if let Some(modules) = repo
        .submodules()
        .or_raise(|| message("could not discover submodules for cached status"))?
    {
        for module in modules {
            check_interrupted(should_interrupt)?;
            if module
                .index_id()
                .or_raise(|| message("could not read indexed submodule"))?
                .is_none()
            {
                continue;
            }
            let path = module
                .path()
                .or_raise(|| message("could not read monitored submodule path"))?;
            let child_mount = join(mount, &path);
            out.paths.push(child_mount.clone());
            let ignore = match mode {
                Submodule::Given { ignore, .. } => ignore,
                Submodule::AsConfigured { .. } => {
                    let global = repo
                        .config
                        .resolved
                        .string_filter(Diff::IGNORE_SUBMODULES, repo.filter_config_section())
                        .map(|value| Diff::IGNORE_SUBMODULES.try_into_ignore(value))
                        .transpose()
                        .with_leniency(repo.config.lenient_config)
                        .or_raise(|| message("could not read global submodule ignore mode"))?;
                    match global {
                        Some(ignore) => ignore,
                        None => module
                            .ignore()
                            .or_raise(|| message("could not read submodule ignore mode"))?
                            .unwrap_or_default(),
                    }
                }
            };
            if ignore == crate::submodule::config::Ignore::All {
                continue;
            }
            let state = module
                .state()
                .or_raise(|| message("could not inspect initialized submodule"))?;
            if !state.worktree_checkout || !state.repository_exists {
                continue;
            }
            let Some(child_repo) = module
                .open()
                .or_raise(|| message("could not open monitored submodule"))?
            else {
                continue;
            };
            let worktree = ignore != crate::submodule::config::Ignore::Dirty;
            let mut monitor_options = crate::notify::Options {
                watch_pool: options.watch_pool.clone(),
                thread_pool: options.thread_pool.clone(),
                all_worktrees: false,
                worktree_filter: None,
                checkout_filter: None,
                additional_paths: Vec::new(),
                ..*options
            };
            monitor_options.worktree_coverage = worktree.then(|| options.worktree_coverage.unwrap_or_default());
            let child_top = top_level.unwrap_or(&path);
            let monitor = child_repo.monitor(monitor_options)?;
            let key = crate::notify::absolute_path(child_repo.git_dir(), child_repo.current_dir(), false)?;
            if ancestors.contains(&key) {
                return Err(message("submodule repository cycle while discovering status monitors").raise());
            }
            if let Some(existing) = out.children.get_mut(&key) {
                if existing.child.monitor.layout().worktree != monitor.layout().worktree {
                    return Err(
                        message("one submodule administrative directory maps to multiple physical worktrees").raise(),
                    );
                }
                out.aliased = true;
                let needs_descendants = worktree && !existing.child.worktree;
                if needs_descendants {
                    existing.child.worktree = true;
                    existing.child.monitor = monitor;
                    visit(
                        &child_repo,
                        &child_mount,
                        Some(child_top),
                        Submodule::default(),
                        options,
                        should_interrupt,
                        ancestors,
                        out,
                    )?;
                }
                continue;
            }
            if worktree {
                visit(
                    &child_repo,
                    &child_mount,
                    Some(child_top),
                    Submodule::default(),
                    options,
                    should_interrupt,
                    ancestors,
                    out,
                )?;
            }
            out.children.insert(
                key,
                PreparedChild {
                    child: Child {
                        mount: child_mount,
                        top_level: child_top.clone(),
                        monitor,
                        open_options: child_repo.open_options().clone_with_trust(),
                        worktree,
                    },
                    repository: child_repo,
                },
            );
        }
    }
    ancestors.remove(&git_dir);
    Ok(())
}

pub(super) fn join(parent: &BString, child: &BString) -> BString {
    if parent.is_empty() {
        return child.clone();
    }
    let mut out = parent.clone();
    out.push(b'/');
    out.extend_from_slice(child);
    out
}

/// A live [`WorktreeStatusHandle`] can check the baseline before reconciling. A retained watch has no baseline.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum Work {
    #[default]
    Current,
    CheckRules,
    Reconcile,
}

/// Native subscriptions and gitlink mappings, independent of the status baseline.
#[derive(Default)]
pub(crate) struct Watches {
    pub(super) children: BTreeMap<PathBuf, Child>,
    pub(super) cursor: Option<PathBuf>,
    pub(super) paths: Vec<BString>,
    aliased: bool,
    rules_from_head: bool,
}

impl Watches {
    pub(crate) fn has_children(&self) -> bool {
        !self.children.is_empty()
    }

    pub(crate) fn has_gitlinks(&self) -> bool {
        !self.paths.is_empty() || self.has_children()
    }

    pub(crate) fn work_for(&self, changes: &Changes) -> Work {
        if changes.configuration
            || changes.attributes
            || changes.layout
            || scope_touches_modules(changes.worktree.as_ref(), &self.paths)
        {
            Work::Reconcile
        } else if changes.index || changes.references && self.rules_from_head {
            Work::CheckRules
        } else {
            Work::Current
        }
    }

    pub(crate) fn rescan(&mut self) {
        for child in self.children.values_mut() {
            child.monitor.rescan();
        }
    }

    pub(crate) fn coverage(&self, root: CoverageStatus) -> CoverageStatus {
        self.children.values().fold(root, |coverage, child| {
            coverage.combine(child.monitor.coverage_status())
        })
    }

    pub(crate) fn deadline(&self, now: Instant) -> Option<Instant> {
        self.children
            .values()
            .filter_map(|child| child.monitor.notification_deadline(now))
            .min()
    }

    pub(crate) fn service(&mut self, now: Instant, options: &Options) -> (crate::notify::Outcome, bool) {
        let mut outcome = crate::notify::Outcome::default();
        let mut topology_changed = false;
        let mut omitted_errors = 0usize;
        let after = self.cursor.as_ref().map_or(Bound::Unbounded, Bound::Excluded);
        let keys: Vec<_> = self
            .children
            .range::<PathBuf, _>((after, Bound::Unbounded))
            .chain(
                self.children
                    .iter()
                    .take_while(|(key, _)| self.cursor.as_ref().is_some_and(|cursor| *key <= cursor)),
            )
            .filter(|(_, child)| {
                child
                    .monitor
                    .notification_deadline(now)
                    .is_some_and(|deadline| deadline <= now)
            })
            .take(options.submodules_per_service.max(1))
            .map(|(key, _)| key.clone())
            .collect();
        for key in keys {
            let child = self
                .children
                .get_mut(&key)
                .expect("selected child keys exist during service");
            let local = child.service(now);
            if !local.changes.is_empty() || !local.errors.is_empty() {
                if self.aliased {
                    outcome.changes.worktree = Some(Scope::All);
                } else {
                    child
                        .monitor
                        .options()
                        .insert_worktree_path(&mut outcome.changes.worktree, path_change(child.top_level.clone()));
                }
            }
            topology_changed |= local.changes.index
                || local.changes.configuration
                || local.changes.attributes
                || local.changes.layout
                || scope_touches_modules_at(local.changes.worktree.as_ref(), &child.mount, &self.paths);
            for error in local.errors {
                if outcome.errors.len() < options.max_submodule_errors.saturating_sub(1) {
                    outcome.errors.push(error);
                } else {
                    omitted_errors = omitted_errors.saturating_add(1);
                }
            }
            outcome.statistics.merge(local.statistics);
            self.cursor = Some(key);
        }
        if omitted_errors != 0 && options.max_submodule_errors != 0 {
            outcome
                .errors
                .push(message!("{omitted_errors} additional submodule monitoring errors were omitted").raise());
        }
        if let Some(Scope::Paths(paths)) = &mut outcome.changes.worktree {
            paths.sort_by(|a, b| a.path.cmp(&b.path));
        }
        (outcome, topology_changed)
    }

    pub(crate) fn reconcile(
        &mut self,
        repo: &Repository,
        mode: Submodule,
        options: &crate::notify::Options,
        _subscription: &Subscription,
        should_interrupt: &dyn Fn() -> bool,
    ) -> Result {
        let discovered = discover(repo, mode, options, should_interrupt)?;
        let rules_from_head = !discovered.paths.is_empty() && repo.modules_depend_on_head()?;
        let mut children = BTreeMap::new();
        let mut reuse = BTreeMap::new();
        let mut first_error = None;
        for (key, prepared) in discovered.children {
            check_interrupted(should_interrupt)?;
            let child = prepared.child;
            let monitor = if let Some(old) = self.children.get_mut(&key)
                && old.monitor.layout() == child.monitor.layout()
                && old.worktree == child.worktree
            {
                reuse.insert(key, (child.mount, child.top_level, child.open_options));
                &mut old.monitor
            } else {
                let monitor = &mut children.entry(key).or_insert(child).monitor;
                #[cfg(feature = "async-notify")]
                monitor.set_async_wake(_subscription.wake.clone());
                monitor
            };
            if let Err(error) = monitor.prepare(&prepared.repository, Instant::now()) {
                first_error.get_or_insert(error);
            }
        }
        if let Some(error) = first_error {
            return Err(error);
        }
        check_interrupted(should_interrupt)?;
        // Keep queued events on reused monitors, but publish all mount mappings together.
        self.children.retain(|key, child| {
            let Some((mount, top_level, open_options)) = reuse.remove(key) else {
                return false;
            };
            child.mount = mount;
            child.top_level = top_level;
            child.open_options = open_options;
            true
        });
        self.children.append(&mut children);
        self.paths = discovered.paths;
        self.rules_from_head = rules_from_head;
        self.aliased = discovered.aliased;
        self.cursor = None;
        Ok(())
    }
}
