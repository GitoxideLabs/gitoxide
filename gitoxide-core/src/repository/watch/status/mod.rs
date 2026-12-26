use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use gix::{
    Repository, Result,
    error::ResultExt,
    notify::{
        Changes, CoverageStatus, Layout, PrimaryChange, RepositoryMonitor, WorktreeChange, WorktreeCoverage,
        plumbing::WatchPool,
    },
    status::{WorktreeStatusHandle, monitor},
};

mod display;
use display::{Log, References};

/// Options for the status log.
#[derive(Clone, Copy)]
pub struct StatusOptions {
    /// Override the status I/O worker count for each repository.
    pub thread_limit: Option<usize>,
    pub worktrees: Option<std::num::NonZeroUsize>,
    pub poll_interval: Duration,
    pub retry_interval: Duration,

    /// Print the status log with terminal colors.
    pub color: bool,

    /// Use independent filesystem watchers.
    pub no_pool: bool,
}

/// Stream status transitions from every checkout of the selected repositories, including newly
/// discovered nested repositories. `open` rediscovers the primary `repo` on reload.
/// Additional paths are opened directly using the primary repository's options without inheriting its trust.
/// Each repository shares its status I/O workers across its checkouts. Monitors share one
/// filesystem watch pool by default. When discovery exceeds the polling interval, recheck
/// the live repositories before opening more nested repositories.
pub fn status(
    repo: Repository,
    mut open: impl FnMut() -> Result<Repository>,
    additional_repos: &[PathBuf],
    settings: StatusOptions,
    mut out: impl Write,
    mut err: impl Write,
    mut should_interrupt: impl FnMut() -> bool,
) -> Result<()> {
    if should_interrupt() {
        return Ok(());
    }
    let pool = (!settings.no_pool).then(WatchPool::default);
    let mut roots = vec![Root::new(&repo, None, settings, pool.as_ref())?];
    drop(repo);
    let directory = checkout_path(roots[0].project.monitor.layout());
    let base = directory.parent().unwrap_or(directory).to_owned();
    for path in additional_repos {
        if should_interrupt() {
            return Ok(());
        }
        let repo = gix::open_opts(path, roots[0].options.clone_without_trust())?;
        roots.push(Root::new(&repo, Some(path), settings, pool.as_ref())?);
    }
    for root in &roots {
        writeln!(
            out,
            "Watching {} and linked checkouts · Ctrl-C to stop",
            display::path(checkout_path(root.project.monitor.layout()))
        )
        .or_error()?;
    }
    let multiple = roots.len() > 1;
    let mut nested = BTreeMap::<PathBuf, (usize, Project)>::new();
    let mut retries = BTreeMap::<PathBuf, Instant>::new();
    let mut log = Log {
        base: &base,
        repository: None,
        start: Instant::now(),
        out: &mut out,
        err: &mut err,
        color: settings.color,
    };
    loop {
        // Drop both maps within the batch even on interruption or an output error.
        let removals = pool.as_ref().map(WatchPool::defer_removals);
        let mut previous = nested;
        if should_interrupt() {
            break;
        }
        let started = Instant::now();
        let mut attempted_discovery = false;
        // Rebuild reachability from the cached inventories. A linked checkout can itself
        // be inside a watched checkout, even forming a cycle between two projects.
        let mut pending = BTreeMap::new();
        let mut covered = BTreeSet::new();
        let mut deadline = started + settings.poll_interval;
        for (index, root) in roots.iter_mut().enumerate() {
            if index != 0 && should_interrupt() {
                return Ok(());
            }
            let reopen = || match root.path {
                Some(path) => gix::open_opts(path, root.options.clone_without_trust()),
                None => open(),
            };
            deadline = deadline.min(root.project.service(reopen, settings, index != 0, &mut log)?);
            root.project.discover(index, &mut pending, &mut covered);
        }
        let mut next = BTreeMap::new();
        while let Some((directory, index)) = pending.pop_first() {
            if gix::interrupt::is_triggered() {
                return Ok(());
            }
            if !covered.insert(directory.clone()) || retries.get(&directory).is_some_and(|at| *at > Instant::now()) {
                continue;
            }
            let open = || gix::open_opts(&directory, roots[index].options.clone_without_trust());
            let mut project = match previous.remove(&directory) {
                Some((source, project)) if source == index => project,
                // A changed ignore file can retire the entire backlog. Always allow one
                // attempt per pass and keep servicing already open projects.
                _ if attempted_discovery && started.elapsed() >= settings.poll_interval => {
                    deadline = started;
                    continue;
                }
                _ => {
                    attempted_discovery = true;
                    match open().and_then(|repo| Project::new(&repo, settings, pool.as_ref())) {
                        Ok(project) => project,
                        Err(error) => {
                            log.in_repository(multiple.then_some(directory.as_path()))
                                .error(&directory, &error)?;
                            retries.insert(directory, Instant::now() + settings.retry_interval);
                            continue;
                        }
                    }
                }
            };
            deadline = deadline.min(project.service(open, settings, multiple, &mut log)?);
            project.discover(index, &mut pending, &mut covered);
            next.insert(directory, (index, project));
        }
        for directory in previous.keys() {
            log.in_repository(multiple.then_some(directory.as_path())).event(
                directory,
                "repository no longer watched",
                &[],
            )?;
        }
        drop(previous);
        if let Some(&at) = retries.values().min() {
            deadline = deadline.min(at);
        }
        retries.retain(|_, at| *at > Instant::now());
        log.out.flush().or_error()?;
        log.err.flush().or_error()?;
        drop(removals);
        nested = next;
        super::sleep(deadline.saturating_duration_since(Instant::now()));
    }
    Ok(())
}

struct Root<'a> {
    path: Option<&'a Path>,
    project: Project,
    options: gix::open::Options,
}

impl<'a> Root<'a> {
    fn new(
        repo: &Repository,
        path: Option<&'a Path>,
        settings: StatusOptions,
        pool: Option<&WatchPool>,
    ) -> Result<Self> {
        Ok(Self {
            path,
            project: Project::new(repo, settings, pool)?,
            options: repo.open_options().clone_without_trust(),
        })
    }
}

fn checkout_path(layout: &Layout) -> &Path {
    layout.worktree.as_deref().unwrap_or(&layout.git_dir)
}

struct Project {
    monitor: RepositoryMonitor,
    checkouts: BTreeMap<PathBuf, Checkout>,
    recovering: bool,
}

impl Project {
    fn new(repo: &Repository, settings: StatusOptions, watch_pool: Option<&WatchPool>) -> Result<Self> {
        Ok(Self {
            monitor: repo.monitor(gix::notify::Options {
                watch_pool: watch_pool.cloned(),
                thread_pool: Some(repo.status_thread_pool(settings.thread_limit, Some(Duration::from_secs(5)))?),
                worktree_limit: settings.worktrees,
                all_worktrees: true,
                poll_interval: settings.poll_interval,
                retry_interval: settings.retry_interval,
                worktree_coverage: Some(WorktreeCoverage::ExcludeIgnoredFiles),
                ..Default::default()
            })?,
            checkouts: BTreeMap::new(),
            recovering: false,
        })
    }

    fn discover(&self, root: usize, pending: &mut BTreeMap<PathBuf, usize>, covered: &mut BTreeSet<PathBuf>) {
        covered.extend(
            std::iter::once(self.monitor.layout())
                .chain(self.monitor.other_worktrees())
                .filter_map(|layout| layout.worktree.clone()),
        );
        for path in self.monitor.nested_repositories() {
            pending.entry(path.to_owned()).or_insert(root);
        }
    }

    fn service(
        &mut self,
        opener: impl FnMut() -> Result<Repository>,
        settings: StatusOptions,
        identify_repository: bool,
        log: &mut Log<'_>,
    ) -> Result<Instant> {
        let outcome = self.monitor.service_with_status(
            Instant::now(),
            opener,
            self.checkouts
                .values_mut()
                .filter_map(|checkout| checkout.handle.as_mut()),
        );
        let selected = self.monitor.layout();
        let root = checkout_path(selected);
        let mut log = log.in_repository(identify_repository.then_some(root));
        if self.checkouts.is_empty() {
            log.event(root, &format!("repository  {}", log.label(&selected.common_dir)), &[])?;
        }
        if let Some(change) = outcome.primary {
            let event = match change {
                PrimaryChange::Missing => "Git directory missing".into(),
                PrimaryChange::Restored => "Git directory restored".into(),
                PrimaryChange::Relocated { previous_git_dir } => {
                    self.checkouts.remove(&previous_git_dir);
                    format!(
                        "Git directory moved  {} -> {}",
                        log.label(&previous_git_dir),
                        log.label(&selected.git_dir)
                    )
                }
            };
            log.event(root, &event, &[])?;
        }
        for error in outcome.errors {
            log.error(root, &error)?;
        }
        match outcome.coverage {
            CoverageStatus::Recovering { .. } if !self.recovering => {
                self.recovering = true;
                log.event(root, "watch coverage interrupted · rescanning", &[])?;
            }
            CoverageStatus::Healthy if self.recovering => {
                self.recovering = false;
                log.event(root, "watch coverage restored", &[])?;
            }
            _ => {}
        }
        let mut changes = BTreeMap::from([(selected.git_dir.as_path(), &outcome.changes)]);
        for other in &outcome.other_worktrees {
            let event = match &other.kind {
                WorktreeChange::Changed(update) => {
                    changes.insert(other.git_dir.as_path(), update);
                    continue;
                }
                WorktreeChange::Added => format!("worktree added  {}", log.label(&other.git_dir)),
                WorktreeChange::Removed => "worktree removed".into(),
                WorktreeChange::Moved { previous_worktree } => {
                    format!("worktree moved from {}", log.label(previous_worktree))
                }
            };
            self.checkouts.remove(&other.git_dir);
            log.event(&other.worktree, &event, &[])?;
        }
        let empty = Changes::default();
        let now = Instant::now();
        let mut jobs = Vec::new();
        for layout in std::iter::once(selected).chain(self.monitor.other_worktrees()) {
            if self.monitor.is_primary_missing() || gix::interrupt::is_triggered() {
                break;
            }
            let checkout = self.checkouts.entry(layout.git_dir.clone()).or_default();
            let directory = checkout_path(layout);
            let hints = changes.get(layout.git_dir.as_path()).copied().unwrap_or(&empty);
            if let Some(handle) = &checkout.handle
                && handle.is_closed()
            {
                let old = handle.layout();
                for (name, before, after) in [
                    ("index", &old.index, &layout.index),
                    ("common directory", &old.common_dir, &layout.common_dir),
                ] {
                    if before != after {
                        log.event(
                            directory,
                            &format!("{name}  {} -> {}", log.label(before), log.label(after)),
                            &[],
                        )?;
                    }
                }
                *checkout = Checkout::default();
            }
            if !checkout.due(hints, now) {
                continue;
            }
            jobs.push((layout, hints, std::mem::take(checkout), Vec::new(), Ok(())));
        }
        let pool = self
            .monitor
            .options()
            .thread_pool
            .as_ref()
            .expect("watch status creates a status I/O pool for every project");
        pool.for_each(
            &mut jobs,
            settings.worktrees.map_or(pool.size(), Into::into),
            |(layout, hints, checkout, lines, result)| {
                if !gix::interrupt::is_triggered() {
                    *result = checkout.refresh(&self.monitor, layout, hints, lines);
                }
            },
        );
        // Publish in discovery order regardless of which checkout finished first.
        for (layout, _, mut checkout, lines, result) in jobs {
            let directory = checkout_path(layout);
            match result {
                Ok(()) => checkout.retry = None,
                Err(error) if !gix::interrupt::is_triggered() => {
                    // Reopening a checkout or reading HEAD can fail before status gets a chance to run.
                    if checkout.retry.is_none() {
                        log.error(directory, &error)?;
                    }
                    checkout.retry = Some(Instant::now() + settings.retry_interval);
                }
                Err(_) => break,
            }
            if !lines.is_empty() {
                log.event(directory, &checkout.head, &lines)?;
            }
            self.checkouts.insert(layout.git_dir.clone(), checkout);
        }
        let now = Instant::now();
        let poll_interval = self.monitor.options().poll_interval;
        let wait = self
            .monitor
            .next_timeout_with_status(
                now,
                self.checkouts.values().filter_map(|checkout| checkout.handle.as_ref()),
            )
            .into_iter()
            .chain(
                self.checkouts
                    .values()
                    .filter_map(Checkout::retry_at)
                    .map(|at| at.saturating_duration_since(now)),
            )
            .fold(poll_interval, Duration::min);
        Ok(now + wait)
    }
}

#[derive(Default)]
struct Checkout {
    handle: Option<WorktreeStatusHandle>,
    head: String,
    refs: Option<References>,
    operation: Option<gix::state::InProgress>,
    retry: Option<Instant>,

    entry_errors: BTreeSet<String>,
}

impl Checkout {
    fn retry_at(&self) -> Option<Instant> {
        self.retry
            .or_else(|| self.handle.as_ref()?.refresh_failure().map(|failure| failure.retry_at))
    }

    fn due(&self, hints: &Changes, now: Instant) -> bool {
        if let Some(retry) = self.retry {
            return now >= retry;
        }

        self.head.is_empty() || !hints.is_empty() || self.handle.as_ref().is_some_and(|handle| handle.refresh_due(now))
    }

    fn refresh(
        &mut self,
        monitor: &RepositoryMonitor,
        layout: &Layout,
        hints: &Changes,
        lines: &mut Vec<String>,
    ) -> Result<()> {
        let repo = monitor.open_worktree(&layout.git_dir)?;
        let initial = self.head.is_empty();
        if self.handle.is_none() && layout.worktree.is_some() {
            self.handle = Some(monitor.worktree_status(
                &repo,
                monitor::Options {
                    untracked_files: gix::status::UntrackedFiles::Files,
                    ..Default::default()
                },
            )?);
        }
        let head = display::head(&repo)?;
        if self.head != head {
            if !self.head.is_empty() {
                lines.push(format!("HEAD  {} -> {head}", self.head));
            }
            self.head = head;
        }
        if initial && layout.worktree.is_none() {
            lines.push("bare repository · metadata only".into());
        } else if !initial {
            display::metadata(hints, lines);
        }
        if initial || hints.operations || self.retry.is_some() {
            let state = repo.state();
            if state != self.operation {
                lines.push(
                    state
                        .as_ref()
                        .map_or_else(|| "operation finished".into(), |state| format!("operation  {state:?}")),
                );
                self.operation = state;
            }
        }
        // Keep ref changes visible even when status collection fails, and vice versa.
        let refs_result = if self.refs.is_none() || hints.references || self.retry.is_some() {
            display::references(&repo, layout.git_dir == monitor.layout().git_dir).map(|refs| {
                if let Some(previous) = self.refs.take() {
                    display::ref_changes(previous, &refs, lines);
                }
                self.refs = Some(refs);
            })
        } else {
            Ok(())
        };
        if let Some(handle) = &mut self.handle
            && handle.refresh_due(Instant::now())
        {
            let retrying = handle.refresh_failure().is_some();
            match handle.refresh(&repo, gix::interrupt::is_triggered) {
                Ok(refresh) => {
                    if retrying {
                        lines.push("status available again".into());
                    }
                    display::status(&refresh, repo.workdir(), &mut self.entry_errors, lines);
                }
                Err(error) => {
                    let Some(failure) = handle.refresh_failure() else {
                        return Err(error);
                    };
                    if gix::interrupt::is_triggered() {
                        return Err(error);
                    }
                    if !retrying {
                        lines.push(format!("status unavailable · retrying · {}", failure.message));
                    }
                }
            }
        }
        refs_result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_project_sizes_its_own_status_io_pool() -> gix::error::TestResult {
        let fixture = gix_testtools::scripted_fixture_read_only("watch-status-pools.sh")?;
        for (name, configured_threads) in [("one", 2), ("two", 3)] {
            let repo = gix::open_opts(fixture.join(name), gix::open::Options::isolated())?;
            for (thread_limit, expected) in [(None, configured_threads), (Some(1), 1)] {
                let project = Project::new(
                    &repo,
                    StatusOptions {
                        thread_limit,
                        worktrees: None,
                        poll_interval: Duration::from_secs(1),
                        retry_interval: Duration::from_secs(1),
                        color: false,
                        no_pool: true,
                    },
                    None,
                )?;
                let pool = project.monitor.options().thread_pool.as_ref().expect("status I/O pool");
                assert_eq!(
                    pool.size(),
                    expected,
                    "{name} uses its own configured size unless the command sets a thread limit"
                );
            }
        }
        Ok(())
    }
}
