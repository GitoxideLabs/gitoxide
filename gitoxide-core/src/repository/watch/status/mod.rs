use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use gix::{
    Repository, Result,
    bstr::ByteSlice,
    error::ResultExt,
    notify::{
        Changes, CoverageStatus, Layout, Outcome, PrimaryChange, RepositoryMonitor, WorktreeChange, WorktreeCoverage,
        plumbing::{RegistrationBatch, WatchPool},
    },
    status::{UntrackedFiles, WorktreeStatusHandle, monitor},
};

mod display;
use display::{Interactive, Log, References};

use crate::repository::status::{
    AheadBehind, Highlights,
    view::{Frame, TerminalSize, View},
    write_snapshot,
};

/// Options for watching status.
#[derive(Clone, Copy)]
pub struct StatusOptions {
    /// Override the status I/O worker count for each repository.
    pub thread_limit: Option<usize>,
    pub worktrees: Option<std::num::NonZeroUsize>,
    pub poll_interval: Duration,
    pub retry_interval: Duration,

    /// Print the status log with terminal colors.
    pub color: bool,
    /// How repository monitors share filesystem watches.
    pub pool: PoolMode,
    /// Enable live snapshots. The callback returns the terminal's (columns, rows) to use its alternate
    /// screen, or `None` to stream full snapshots.
    pub terminal_size: Option<fn() -> Option<TerminalSize>>,
    /// How to show untracked paths. Use `UntrackedFiles::Files` to list each file.
    pub untracked_files: UntrackedFiles,
}

/// Pooling policy for filesystem watches in the status log.
#[derive(Clone, Copy, Default)]
pub enum PoolMode {
    /// Use independent filesystem watchers.
    None,
    /// Share watches within each repository, including its linked checkouts.
    #[default]
    PerRepository,
    /// Share one pool across all repositories, including discovered nested repositories.
    Shared,
}

/// Show status from every checkout of the selected repositories, including newly
/// discovered nested repositories. `open` rediscovers the primary `repo` on reload.
/// Paths in `additional_repos` are opened directly using the primary repository's options without inheriting its trust.
/// Each repository shares its status I/O workers across its checkouts.
/// Use `settings` to configure watch pooling and refresh scheduling. When discovery exceeds the polling interval,
/// recheck the live repositories before opening more nested repositories.
/// Write events to `out` and diagnostics to `err`, use `settings` for terminal styling, and stop when
/// `should_interrupt` returns true.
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
    let mut registrations =
        matches!(settings.pool, PoolMode::Shared).then(|| WatchPool::default().defer_registrations());
    let shared_pool = registrations.as_ref().map(RegistrationBatch::pool);
    let pool_for_project = || match settings.pool {
        PoolMode::None => None,
        PoolMode::PerRepository => Some(WatchPool::default()),
        PoolMode::Shared => shared_pool.clone(),
    };
    let mut roots = vec![Root::new(&repo, None, settings, pool_for_project())?];
    drop(repo);
    let directory = checkout_path(roots[0].project.monitor.layout());
    let base = directory.parent().unwrap_or(directory).to_owned();
    for path in additional_repos {
        if should_interrupt() {
            return Ok(());
        }
        let repo = gix::open_opts(path, roots[0].options.clone_without_trust())?;
        roots.push(Root::new(&repo, Some(path), settings, pool_for_project())?);
    }
    if settings.terminal_size.is_none() {
        for root in &roots {
            writeln!(
                out,
                "Watching {} and linked checkouts · Ctrl-C to stop",
                display::path(checkout_path(root.project.monitor.layout()))
            )
            .or_error()?;
        }
    }
    let multiple = roots.len() > 1;
    let mut nested = BTreeMap::<PathBuf, (usize, Project)>::new();
    let mut retries = BTreeMap::<PathBuf, Instant>::new();
    let mut interactive = settings.terminal_size.map(Interactive::new);
    let mut view = View::new(out);
    let mut log = Log {
        base: &base,
        repository: None,
        start: Instant::now(),
        view: &mut view,
        err: &mut err,
        color: settings.color,
        interactive: interactive.as_mut(),
    };
    'watch: loop {
        // Drop both maps within the batch even on interruption or an output error.
        let removals = shared_pool.as_ref().map(WatchPool::defer_removals);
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
        // The first service pass discovers each root's watches. Delay status snapshots until
        // the shared watches are installed, as changes during discovery may not produce events.
        let mut initial = Vec::new();
        if let Some(batch) = registrations.take() {
            for root in &mut roots {
                initial.push(root.poll(&mut open));
                if should_interrupt() {
                    // Release pending subscriptions before the batch installs them on drop.
                    drop(roots);
                    break 'watch;
                }
            }
            if let Err(error) = batch.finish() {
                log.in_repository(None).error(&base, &error)?;
            }
        }
        let mut initial = initial.into_iter();
        for (index, root) in roots.iter_mut().enumerate() {
            if index != 0 && should_interrupt() {
                break 'watch;
            }
            let outcome = initial.next().unwrap_or_else(|| root.poll(&mut open));
            deadline = deadline.min(root.project.refresh(outcome, settings, index != 0, &mut log)?);
            root.project.discover(index, &mut pending, &mut covered);
        }
        let mut next = BTreeMap::new();
        // Carry failures forward only while discovery still reaches the directory.
        let mut previous_retries = std::mem::take(&mut retries);
        let retry_count = previous_retries.len();
        while let Some((directory, index)) = pending.pop_first() {
            if gix::interrupt::is_triggered() {
                break 'watch;
            }
            if !covered.insert(directory.clone()) {
                continue;
            }
            let retry = previous_retries.remove(&directory);
            if let Some(at) = retry
                && at > Instant::now()
            {
                retries.insert(directory, at);
                continue;
            }
            let open = || gix::open_opts(&directory, roots[index].options.clone_without_trust());
            let mut project = match previous.remove(&directory) {
                Some((source, project)) if source == index => project,
                // A changed ignore file can retire the entire backlog. Always allow one
                // attempt per pass and keep servicing already open projects.
                _ if attempted_discovery && started.elapsed() >= settings.poll_interval => {
                    if let Some(at) = retry {
                        retries.insert(directory, at);
                    }
                    deadline = started;
                    continue;
                }
                _ => {
                    attempted_discovery = true;
                    match open().and_then(|repo| Project::new(&repo, settings, pool_for_project())) {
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
            let outcome = project.poll(open);
            deadline = deadline.min(project.refresh(outcome, settings, multiple, &mut log)?);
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
        if let Some(interactive) = &mut log.interactive {
            log.err.flush().or_error()?;
            interactive.redraw |= retries.len() != retry_count;
            let mut body = None;
            if std::mem::take(&mut interactive.redraw) {
                let projects = roots
                    .iter()
                    .map(|root| &root.project)
                    .chain(next.values().map(|(_, p)| p));
                body = Some(snapshot(projects, &retries, &base, settings.color)?);
            }
            log.view.update(body, (interactive.terminal_size)()).or_error()?;
        } else {
            log.view.out.flush().or_error()?;
            log.err.flush().or_error()?;
        }
        drop(removals);
        nested = next;
        super::sleep(deadline.saturating_duration_since(Instant::now()));
    }
    log.view.finish().or_error()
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
        pool: Option<WatchPool>,
    ) -> Result<Self> {
        Ok(Self {
            path,
            project: Project::new(repo, settings, pool)?,
            options: repo.open_options().clone_without_trust(),
        })
    }

    fn poll(&mut self, open: &mut impl FnMut() -> Result<Repository>) -> Outcome {
        self.project.poll(|| match self.path {
            Some(path) => gix::open_opts(path, self.options.clone_without_trust()),
            None => open(),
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

#[derive(Default)]
struct Totals<'a> {
    repositories: BTreeSet<&'a Path>,
    worktrees: BTreeSet<&'a Path>,
    dirty: usize,
}

fn snapshot<'a>(
    projects: impl Iterator<Item = &'a Project>,
    retries: &BTreeMap<PathBuf, Instant>,
    base: &Path,
    color: bool,
) -> Result<Frame> {
    let mut frame = Frame::default();
    for directory in retries.keys() {
        frame.heading(format!(
            "! Repository discovery failed, retrying · {}",
            display::path(directory.strip_prefix(base).unwrap_or(directory))
        ));
    }
    // Explicit paths may resolve to different checkouts later. Deduplicate only the display.
    let mut totals = Totals::default();
    for project in projects {
        project.write_snapshot(&mut frame, base, color, &mut totals)?;
    }
    let worktrees = totals.worktrees.len();
    let repositories = totals.repositories.len();
    if frame.is_empty() {
        frame.heading(if worktrees == 0 {
            "No worktrees to check"
        } else {
            "Working trees clean"
        });
    }
    frame.summary = Some(format!(
        "{} dirty · {worktrees} {} · {repositories} {}",
        totals.dirty,
        if worktrees == 1 { "worktree" } else { "worktrees" },
        if repositories == 1 {
            "repository"
        } else {
            "repositories"
        }
    ));
    Ok(frame)
}

impl Project {
    fn write_snapshot<'a>(&'a self, out: &mut Frame, base: &Path, color: bool, totals: &mut Totals<'a>) -> Result<()> {
        let selected = self.monitor.layout();
        let label = |path: &Path| display::path(path.strip_prefix(base).unwrap_or(path));
        if self.monitor.is_primary_missing() {
            out.heading(format!("! Git directory missing · {}", label(checkout_path(selected))));
            return Ok(());
        }
        totals.repositories.insert(&selected.common_dir);
        if self.recovering {
            out.heading(format!(
                "! Watch coverage interrupted, rescanning · {}",
                label(checkout_path(selected))
            ));
        }
        for layout in std::iter::once(selected).chain(self.monitor.other_worktrees()) {
            let Some(worktree) = &layout.worktree else { continue };
            if !totals.worktrees.insert(&layout.git_dir) {
                continue;
            }
            let checkout = self.checkouts.get(&layout.git_dir);
            let head = checkout.map_or("", |checkout| checkout.head.as_str());
            let handle = checkout.and_then(|checkout| checkout.handle.as_ref());
            let retrying = checkout.is_some_and(|checkout| checkout.retry.is_some());
            let failure = handle.and_then(WorktreeStatusHandle::refresh_failure);
            let snapshot = handle.and_then(WorktreeStatusHandle::snapshot);
            let state = match snapshot {
                _ if retrying || failure.is_some() => "status unavailable · ",
                Some(snapshot) if snapshot.is_clean() => continue,
                Some(snapshot) => {
                    if snapshot.iter().any(std::result::Result::is_ok) {
                        totals.dirty += 1;
                    }
                    if snapshot.is_complete() {
                        ""
                    } else {
                        "status incomplete · "
                    }
                }
                None => "waiting for status · ",
            };
            let tracking = checkout.map_or("", |checkout| checkout.tracking.as_str());
            out.heading(format!("## {state}{}  {head}{tracking}", label(worktree)));
            if let Some(operation) = checkout.and_then(|checkout| checkout.operation.as_ref()) {
                out.detail(format!("  Operation: {operation:?}"), None);
            }
            if retrying {
                out.detail("  Status unavailable, retrying…", None);
            } else if let Some(failure) = failure {
                out.detail(
                    format!(
                        "  Status unavailable, retrying… {}",
                        display::quote(failure.message.as_bytes().as_bstr())
                    ),
                    None,
                );
            } else if let Some((checkout, snapshot)) = checkout.zip(snapshot) {
                write_snapshot(out, Path::new(""), snapshot, &checkout.highlights, color)?;
            }
        }
        Ok(())
    }

    fn new(repo: &Repository, settings: StatusOptions, watch_pool: Option<WatchPool>) -> Result<Self> {
        Ok(Self {
            monitor: repo.monitor(gix::notify::Options {
                watch_pool,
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

    fn poll(&mut self, opener: impl FnMut() -> Result<Repository>) -> Outcome {
        self.monitor.service_with_status(
            Instant::now(),
            opener,
            self.checkouts
                .values_mut()
                .filter_map(|checkout| checkout.handle.as_mut()),
        )
    }

    fn refresh(
        &mut self,
        outcome: Outcome,
        settings: StatusOptions,
        identify_repository: bool,
        log: &mut Log<'_, impl Write>,
    ) -> Result<Instant> {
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
            // Shared references are reported on the primary, not on each linked checkout.
            if log.interactive.is_some() && layout.worktree.is_some() {
                checkout.tracking_stale |= outcome.changes.references
                    || outcome.changes.configuration
                    || hints.references
                    || hints.configuration
                    || hints.layout;
            }
            checkout.highlights.note(hints);
            if !checkout.due(hints, now) {
                continue;
            }
            jobs.push((layout, hints, std::mem::take(checkout), Vec::new(), false, Ok(())));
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
            |(layout, hints, checkout, lines, redraw, result)| {
                if !gix::interrupt::is_triggered() {
                    *result = checkout.refresh(&self.monitor, layout, hints, settings, lines, redraw);
                }
            },
        );
        // Publish in discovery order regardless of which checkout finished first.
        for (layout, _, mut checkout, lines, mut redraw, result) in jobs {
            let directory = checkout_path(layout);
            match result {
                Ok(()) => {
                    redraw |= checkout.retry.take().is_some();
                }
                Err(error) if !gix::interrupt::is_triggered() => {
                    // Reopening a checkout or reading HEAD can fail before status gets a chance to run.
                    if checkout.retry.is_none() {
                        log.error(directory, &error)?;
                    }
                    checkout.retry = Some(Instant::now() + settings.retry_interval);
                }
                Err(_) => break,
            }
            if let Some(interactive) = &mut log.interactive {
                interactive.redraw |= redraw;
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
    tracking: String,
    tracking_stale: bool,
    ahead_behind: AheadBehind,
    refs: Option<References>,
    operation: Option<gix::state::InProgress>,
    retry: Option<Instant>,

    entry_errors: BTreeSet<String>,
    highlights: Highlights,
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

        self.head.is_empty()
            || !hints.is_empty()
            || self.tracking_due()
            || self.handle.as_ref().is_some_and(|handle| handle.refresh_due(now))
    }

    // Defer history walks for hidden clean checkouts until they become visible.
    fn tracking_due(&self) -> bool {
        self.tracking_stale
            && self
                .handle
                .as_ref()
                .and_then(WorktreeStatusHandle::snapshot)
                .is_some_and(|snapshot| !snapshot.is_clean())
    }

    fn refresh(
        &mut self,
        monitor: &RepositoryMonitor,
        layout: &Layout,
        hints: &Changes,
        settings: StatusOptions,
        lines: &mut Vec<String>,
        redraw: &mut bool,
    ) -> Result<()> {
        let repo = monitor.open_worktree(&layout.git_dir)?;
        let initial = self.head.is_empty();
        let interactive = settings.terminal_size.is_some();
        if self.handle.is_none() && layout.worktree.is_some() {
            self.handle = Some(monitor.worktree_status(
                &repo,
                monitor::Options {
                    untracked_files: settings.untracked_files,
                    ..Default::default()
                },
            )?);
        }
        let head = display::head(&repo)?;
        if self.head != head {
            if !self.head.is_empty() {
                lines.push(format!("HEAD  {} -> {head}", self.head));
                if let Some(handle) = &mut self.handle {
                    // HEAD can change before its debounced notification reaches the status handle.
                    handle.invalidate_changes(&Changes {
                        references: true,
                        ..Default::default()
                    });
                }
            }
            self.head = head;
            self.tracking_stale = interactive && layout.worktree.is_some();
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
        let refs_result = if !interactive && (self.refs.is_none() || hints.references || self.retry.is_some()) {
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
            let was_complete = handle.snapshot().is_some_and(monitor::Snapshot::is_complete);
            match handle.refresh(&repo, gix::interrupt::is_triggered) {
                Ok(refresh) => {
                    if retrying {
                        lines.push("status available again".into());
                    }
                    let changed = self.highlights.refresh(&refresh, &repo);
                    if interactive {
                        *redraw |= changed || !was_complete || !refresh.snapshot().is_complete();
                    } else {
                        display::status(
                            &refresh,
                            repo.workdir(),
                            &mut self.entry_errors,
                            lines,
                            changed.then_some(&self.highlights),
                            settings.color,
                        );
                    }
                }
                Err(error) => {
                    let Some(failure) = handle.refresh_failure() else {
                        return Err(error);
                    };
                    if gix::interrupt::is_triggered() {
                        return Err(error);
                    }
                    if !retrying || interactive {
                        lines.push(format!("status unavailable · retrying · {}", failure.message));
                    }
                }
            }
        }
        if interactive && self.tracking_due() {
            let tracking = match self.ahead_behind.resolve(&repo, |ahead, behind| {
                display::ahead_behind(ahead, behind, settings.color)
            }) {
                Ok(Some((_, upstream))) => format!(" · {upstream}"),
                Ok(None) => String::new(),
                Err(_) => " · [ahead/behind unavailable]".into(),
            };
            *redraw |= self.tracking != tracking;
            self.tracking = tracking;
            self.tracking_stale = false;
        }
        refs_result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn interactive_settings() -> StatusOptions {
        StatusOptions {
            thread_limit: Some(2),
            worktrees: None,
            poll_interval: Duration::from_millis(250),
            retry_interval: Duration::from_secs(5),
            color: false,
            pool: PoolMode::None,
            terminal_size: Some(|| None),
            untracked_files: UntrackedFiles::Files,
        }
    }

    #[test]
    fn interactive_refresh_counts_each_checkout_once_without_collecting_refs() -> gix::error::TestResult {
        let root = gix_testtools::scripted_fixture_read_only("index-entries-json.sh")?;
        let open = || gix::open_opts(&root, gix::open::Options::isolated());
        let settings = interactive_settings();
        let mut project = Project::new(&open()?, settings, None)?;
        let outcome = project.poll(open);
        project.refresh(
            outcome,
            settings,
            false,
            &mut Log {
                base: &root,
                repository: None,
                start: Instant::now(),
                view: &mut View::new(Vec::new()),
                err: &mut Vec::new(),
                color: false,
                interactive: Some(&mut Interactive::new(|| None)),
            },
        )?;
        let checkout = &project.checkouts[&project.monitor.layout().git_dir];
        assert!(
            checkout.refs.is_none() && !checkout.head.is_empty(),
            "HEAD is independent of ref enumeration"
        );
        let frame = snapshot([&project, &project].into_iter(), &BTreeMap::new(), &root, false)?;
        assert_eq!(frame.summary.as_deref(), Some("1 dirty · 1 worktree · 1 repository"));
        assert_eq!(
            frame.to_string().matches("## ").count(),
            1,
            "overlapping roots share one heading"
        );
        Ok(())
    }

    #[test]
    fn compact_tracking_colors_each_direction_separately() {
        assert_eq!(display::ahead_behind(82, 7, false), "⇡82⇣7");
        assert_eq!(display::ahead_behind(82, 0, false), "⇡82");
        assert_eq!(display::ahead_behind(0, 7, false), "⇣7");
        assert_eq!(display::ahead_behind(0, 0, true), "", "no stray color escapes");
        assert_eq!(
            display::ahead_behind(82, 7, true),
            "\x1b[33m⇡82\x1b[0m\x1b[31m⇣7\x1b[0m"
        );
    }

    #[test]
    fn linked_tracking_follows_shared_refs_but_not_file_notifications() -> gix::error::TestResult {
        let fixture = gix_testtools::scripted_fixture_writable_with_args(
            "watch-status.sh",
            None::<String>,
            gix_testtools::Creation::Execute,
        )?;
        let root = fixture.path().join("primary");
        let open = || gix::open_opts(&root, gix::open::Options::isolated());
        let settings = interactive_settings();
        let mut project = Project::new(&open()?, settings, None)?;
        let initial = project.poll(open);
        let linked = project
            .monitor
            .other_worktrees()
            .next()
            .expect("fixture has a linked checkout");
        let file_event = gix::notify::WorktreeChanges {
            registration: linked.registration.clone(),
            git_dir: linked.git_dir.clone(),
            worktree: fixture.path().join("linked"),
            kind: WorktreeChange::Changed(Changes::worktree_paths(["dir/primary.txt"])),
        };
        let mut refresh = |outcome| -> Result<_> {
            let mut interactive = Interactive::new(|| None);
            project.refresh(
                outcome,
                settings,
                false,
                &mut Log {
                    base: &root,
                    repository: None,
                    start: Instant::now(),
                    view: &mut View::new(Vec::new()),
                    err: &mut Vec::new(),
                    color: false,
                    interactive: Some(&mut interactive),
                },
            )?;
            Ok((
                interactive.redraw,
                snapshot([&project].into_iter(), &BTreeMap::new(), &root, false)?.to_string(),
            ))
        };
        let (_, initial) = refresh(initial)?;
        assert!(initial.contains("origin/main ⇡1⇣1"), "{initial}");
        gix_testtools::git(&root, "update-ref refs/remotes/origin/main topic")?;
        let (_, after_edit) = refresh(Outcome {
            other_worktrees: vec![file_event],
            ..Default::default()
        })?;
        assert_eq!(after_edit, initial, "file events do not look up the upstream");
        let shared_refs = || Outcome {
            changes: Changes {
                references: true,
                ..Default::default()
            },
            ..Default::default()
        };
        let (redraw, updated) = refresh(shared_refs())?;
        assert!(redraw && updated.contains("origin/main\n"), "{updated}");
        gix_testtools::git(&root, "update-ref -d refs/remotes/origin/main")?;
        let (redraw, gone) = refresh(shared_refs())?;
        assert!(redraw && gone.contains("origin/main [gone]"), "{gone}");
        Ok(())
    }

    #[test]
    fn pending_discovery_prevents_an_all_clear() -> gix::error::TestResult {
        let base = Path::new("root");
        let mut retries = BTreeMap::from([(base.join("nested"), Instant::now())]);
        let render = |retries: &BTreeMap<PathBuf, Instant>| {
            snapshot(std::iter::empty(), retries, base, false).map(|frame| frame.to_string())
        };
        assert_eq!(render(&retries)?, "! Repository discovery failed, retrying · nested\n");
        retries.clear();
        assert_eq!(
            render(&retries)?,
            "No worktrees to check\n",
            "the warning disappears with the retry"
        );
        Ok(())
    }

    #[test]
    fn snapshots_show_coverage_recovery_and_status_failure() -> gix::error::TestResult {
        let (root, ()) = gix_testtools::scripted_fixture_read_only_with_post("index-entries-json.sh", 1, |fixture| {
            if let gix_testtools::FixtureState::Uninitialized(path) = fixture {
                std::fs::write(path.join(".git/index"), "invalid")?;
            }
            Ok(())
        })?;
        let repo = gix::open_opts(&root, gix::open::Options::isolated())?;
        let mut project = Project::new(&repo, interactive_settings(), None)?;
        project.recovering = true;
        let mut handle = project.monitor.worktree_status(&repo, Default::default())?;
        let git_dir = project.monitor.layout().git_dir.clone();
        assert!(
            handle.refresh(&repo, || false).is_err(),
            "a corrupt index prevents refresh"
        );
        project.checkouts.entry(git_dir).or_default().handle = Some(handle);

        let frame = snapshot([&project].into_iter(), &BTreeMap::new(), &root, false)?;
        assert_eq!(
            frame.summary.as_deref(),
            Some("0 dirty · 1 worktree · 1 repository"),
            "a failed refresh is not a known modification"
        );
        let snapshot = frame.to_string();
        assert!(
            snapshot.starts_with("! Watch coverage interrupted"),
            "the recovery warning stays visible when the repository path is clipped"
        );
        assert!(
            snapshot.contains("Status unavailable, retrying… ") && snapshot.contains("could not read index"),
            "the snapshot reports the refresh failure and its cause: {snapshot}"
        );
        assert!(
            snapshot.lines().any(|line| line.starts_with("## status unavailable ")),
            "the checkout state comes before the label so it survives clipping"
        );
        Ok(())
    }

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
                        pool: PoolMode::None,
                        terminal_size: None,
                        untracked_files: UntrackedFiles::Files,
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
