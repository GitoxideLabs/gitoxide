//! A fast, interactive commit graph for terminals.

#![forbid(unsafe_code)]

mod app;
mod change_id;
pub mod command;
mod command_menu;
mod diff_colors;
mod edit;
mod emoji;
mod enrich;
mod forge;
mod github;
mod graph_tiles;
mod history;
mod index_set;
mod interrupt;
mod kitty;
mod logging;
mod menu;
mod patch_id;
mod prefix_input;
mod ref_tree;
mod structural_diff;
#[cfg(unix)]
mod terminal_palette;
mod terminal_reply;
#[cfg(unix)]
mod terminal_wait;
#[cfg(test)]
mod test_repository;
mod ui;
mod worktrunk;

use std::{
    collections::{HashMap, VecDeque},
    ffi::OsString,
    io::{self, IsTerminal, Write},
    num::NonZeroU16,
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

type Terminal = ratatui::Terminal<kitty::Backend<std::io::Stdout>>;

use app::{
    Action, App, ChangeGroup, ChangeKind, ChangePane, Changes, ChangesMode, ComparedParent, Effect, NoticeKind,
    PathChange, SelectionRelation, SharedCommitRow, State,
};
use command_menu::{Command as MenuCommand, CommandId};
use crossterm::{
    clipboard::CopyToClipboard,
    cursor,
    event::{
        self, DisableBracketedPaste, DisableFocusChange, DisableMouseCapture, EnableBracketedPaste, EnableFocusChange,
        EnableMouseCapture, Event as TerminalEvent, KeyCode, KeyEvent, KeyEventKind, KeyModifiers,
        KeyboardEnhancementFlags, ModifierKeyCode, MouseButton, MouseEvent, MouseEventKind,
        PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
    },
    execute,
    style::{Colored, Print, ResetColor},
    terminal::{self, Clear, ClearType},
};
use gix::{
    Error, Result,
    bstr::{BStr, BString, ByteSlice},
    error::{ErrorExt, OptionExt, ResultExt, bail, message},
    prelude::TreeDiffChangeExt,
};
use history::{Authors, Decorations, Event, HistoryGraph, SelectionRef, SharedAuthors};
use menu::{Item as MenuItem, Menu};
use ratatui::{
    TerminalOptions, Viewport,
    backend::CrosstermBackend,
    buffer::{Buffer, CellDiffOption, CellWidth},
    layout::{Position, Rect},
    text::Line,
};

const EVENT_BATCH_SIZE: usize = 256;
const OBJECT_CACHE_SIZE: usize = 4 * 1024 * 1024;
const FRAME_INTERVAL: Duration = Duration::from_nanos(16_666_667);
const TODO_PROGRESS_DELAY: Duration = Duration::from_millis(300);
const HISTORY_STATUS_DELAY: Duration = Duration::from_millis(500);
const REPEAT_IDLE: Duration = Duration::from_millis(75);
const IMMEDIATE_PAGER_EXIT: Duration = Duration::from_millis(250);
const REF_EVENT_INTERVAL: Duration = Duration::from_millis(250);
const LINE_DIFF_POOL_IDLE: Duration = Duration::from_secs(10);
const THEME_QUERY_TIMEOUT: Duration = Duration::from_millis(100);
// Crossterm shares one process-wide input queue, including across built-in pagers.
static TERMINAL_REPLIES: gix::parallel::Mutable<terminal_reply::ReplyFilter> =
    gix::parallel::Mutable::new(terminal_reply::ReplyFilter::new());
const PUSH_RETRY_PROMPT: &str = "push requires force · <enter> retry with force-with-lease · Esc cancel";
const WORKTREE_STATUS_CURRENT: usize = 0;
const WORKTREE_STATUS_PARTIAL: usize = usize::MAX - 1;
const WORKTREE_STATUS_FULL: usize = usize::MAX;

struct FillRepository {
    path: PathBuf,
    bare: bool,
    retained: Option<gix::Repository>,
    retain: bool,
}

struct BackgroundWorker {
    receiver: mpsc::Receiver<Result<BackgroundCompletion>>,
    progress: Option<BackgroundProgressSource>,
    kind: BackgroundTaskKind,
    join: Option<std::thread::JoinHandle<()>>,
}

impl Drop for BackgroundWorker {
    fn drop(&mut self) {
        if let Some(worker) = self.join.take() {
            let _ = worker.join();
        }
    }
}

struct BackgroundProgressSource {
    tree: Arc<gix::progress::tree::Root>,
    label: String,
    kind: BackgroundProgressKind,
}

enum BackgroundProgressKind {
    #[cfg(feature = "blocking-network-client")]
    Fetch,
    RemoveWorktree,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum BackgroundTaskKind {
    References,
    RemoveWorktree,
    PullRequests,
}

impl BackgroundTaskKind {
    fn blocks_exit(self) -> bool {
        self == BackgroundTaskKind::RemoveWorktree
    }
}

enum BackgroundCompletion {
    Success(String),
    Attention(String),
    PushNeedsForce(PushRequest),
    PullRequests(github::Snapshot),
}

struct PushRequest {
    repository_path: PathBuf,
    remote: BString,
    branch: BString,
    hidden_tips: Vec<gix::ObjectId>,
    lease: Option<BString>,
}

enum PushOutcome {
    Pushed(String),
    NeedsForce(BString),
}

#[derive(Debug, Eq, PartialEq)]
enum PushRetryInput {
    Retry,
    Cancel,
    Ignore,
}

struct PendingConflictResolution {
    commit: gix::ObjectId,
    head: Option<ConflictHead>,
    ref_changes: Vec<edit::undo::RefChange>,
}

struct ConflictHead {
    reference: Option<gix::refs::FullName>,
    parents: Vec<gix::ObjectId>,
    pending: bool,
}

enum ExternalConflictResolution {
    Current,
    Changed,
    Advanced(gix::ObjectId),
    Complete(gix::ObjectId, Vec<edit::undo::RefChange>),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ConflictReconcileStatus {
    Inactive,
    Amend,
    Blocked,
    Advanced,
    Complete,
}

fn unseen_filesystem_redraw(current: bool, focused: bool, filesystem_frame: bool) -> bool {
    !focused && (current || filesystem_frame)
}

const WORKTREE_MONITOR_COVERAGE: gix::notify::WorktreeCoverage = gix::notify::WorktreeCoverage::ExcludeIgnoredFiles;

fn worktree_watcher_needed(repository_is_bare: bool, mode: Option<ChangesMode>) -> bool {
    !repository_is_bare && mode == Some(ChangesMode::Both)
}

struct FilesystemMonitor {
    repository: gix::notify::RepositoryMonitor,
    status: Option<gix::status::WorktreeStatusHandle>,
}

impl FilesystemMonitor {
    fn new(repo: &gix::Repository, notifications: gix::notify::Options) -> Result<Self> {
        Ok(Self {
            repository: repo.monitor(notifications)?,
            status: None,
        })
    }

    fn service(&mut self, now: Instant, open: impl FnMut() -> Result<gix::Repository>) -> gix::notify::Outcome {
        let mut outcome = self.repository.service_with_status(now, open, &mut self.status);
        if matches!(&self.status, Some(status) if status.is_closed()) {
            self.status = None;
            outcome.changes.layout = true;
        }
        outcome
    }

    fn refresh_changes(
        &mut self,
        repo: &gix::Repository,
        full: bool,
        previous: Option<&Changes>,
        pool: &mut LineDiffPool,
    ) -> Result<Changes> {
        let status = match &mut self.status {
            Some(status) => status,
            None => self
                .status
                .insert(self.repository.worktree_status(repo, Default::default())?),
        };
        if full {
            status.invalidate();
        }
        let refresh = status.refresh(repo, gix::interrupt::is_triggered)?;
        let changes = monitored_worktree_changes(repo, &refresh, previous.filter(|_| !full), pool)?;
        if refresh.snapshot().is_clean() {
            self.status = None;
        }
        Ok(changes)
    }
}

fn sync_worktree_monitor(
    monitor: &mut Option<FilesystemMonitor>,
    enabled: bool,
    repository_changed: bool,
    open: impl FnOnce() -> Result<gix::Repository>,
) -> Result {
    let Some(current) = monitor.as_ref() else {
        return Ok(());
    };
    if !repository_changed && current.repository.options().worktree_coverage.is_some() == enabled {
        return Ok(());
    }
    let mut notifications = current.repository.options().clone();
    notifications.worktree_coverage =
        enabled.then_some(notifications.worktree_coverage.unwrap_or(WORKTREE_MONITOR_COVERAGE));
    let repository = open().or_raise(|| message("could not reopen repository for filesystem monitoring"))?;
    drop(monitor.take());
    *monitor = Some(
        FilesystemMonitor::new(&repository, notifications)
            .or_raise(|| message("could not create replacement filesystem monitor"))?,
    );
    Ok(())
}

fn worktree_status_visible(app: &App, ref_tree_active: bool) -> bool {
    !ref_tree_active
        && history_is_ready_to_draw(app.state, app.rows.len())
        && app.changes_visible()
        && app.changes_mode == Some(ChangesMode::Both)
}

fn worktree_monitor_timeout(
    monitor: &FilesystemMonitor,
    visible: bool,
    retry: Option<Instant>,
    now: Instant,
) -> Option<Duration> {
    let service = monitor.repository.next_timeout_with_status(now, &monitor.status);
    if !visible {
        return service;
    }
    let refresh = retry
        .map(|deadline| deadline.saturating_duration_since(now))
        .or_else(|| monitor.status.as_ref()?.next_timeout(now));
    service.into_iter().chain(refresh).min()
}

fn take_due(deadline: &mut Option<Instant>, now: Instant) -> bool {
    if deadline.is_some_and(|deadline| now >= deadline) {
        *deadline = None;
        true
    } else {
        false
    }
}

fn emit_remote_branch_ci(
    mut writer: impl Write,
    previous: &mut Option<&'static str>,
    status: Option<forge::Status>,
) -> io::Result<()> {
    use forge::Status;
    let assignment = match status {
        Some(Status::Queued | Status::Running) => "=cGVuZGluZw==",
        Some(Status::Failed) => "=ZmFpbHVyZQ==",
        Some(Status::Conflict) => "=Y29uZmxpY3Q=",
        Some(Status::Passed) => "=c3VjY2Vzcw==",
        Some(Status::Incomplete) | None => "",
    };
    if *previous != Some(assignment) {
        // A name-only assignment unsets an iTerm2 user variable.
        write!(writer, "\x1b]1337;SetUserVar=remote-branch-ci-status{assignment}\x1b\\")?;
        writer.flush()?;
        *previous = Some(assignment);
    }
    Ok(())
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct SelectionRelationCache {
    id: gix::ObjectId,
    refs: Vec<SelectionRef>,
    relation: Option<SelectionRelation>,
}

const TREE_CHANGES_CACHE_SIZE: usize = 8;
type TreeChangesEntry = (app::TreeDiffTarget, Changes);

#[derive(Default)]
struct TreeChangesCache(VecDeque<TreeChangesEntry>);

impl TreeChangesCache {
    fn as_ref(&self) -> Option<&TreeChangesEntry> {
        self.0.front()
    }

    fn activate(&mut self, target: app::TreeDiffTarget) -> bool {
        let Some(position) = self.0.iter().position(|(cached, _)| *cached == target) else {
            return false;
        };
        if position != 0 {
            let entry = self.0.remove(position).expect("the cached position exists");
            self.0.push_front(entry);
        }
        true
    }

    fn insert(&mut self, entry: TreeChangesEntry) {
        self.0.push_front(entry);
        self.0.truncate(TREE_CHANGES_CACHE_SIZE);
    }

    fn clear(&mut self) {
        self.0.clear();
    }
}

type LineCounts = Option<(u32, u32)>;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DiffResource {
    id: gix::ObjectId,
    mode: gix::objs::tree::EntryMode,
    path: BString,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum FileChange {
    Tree(gix::object::tree::diff::ChangeDetached),
    Worktree {
        old: Option<DiffResource>,
        new: Option<DiffResource>,
    },
    Unavailable(&'static str),
}

impl FileChange {
    fn tree(change: gix::object::tree::diff::ChangeDetached) -> Self {
        use gix::object::tree::diff::ChangeDetached;
        let unavailable = matches!(change, ChangeDetached::Addition { entry_mode, .. } if entry_mode.is_commit())
            || matches!(change, ChangeDetached::Deletion { entry_mode, .. } if entry_mode.is_commit())
            || matches!(change, ChangeDetached::Modification { previous_entry_mode, entry_mode, .. } if previous_entry_mode.is_commit() || entry_mode.is_commit())
            || matches!(change, ChangeDetached::Rewrite { source_entry_mode, entry_mode, .. } if source_entry_mode.is_commit() || entry_mode.is_commit());
        if unavailable {
            FileChange::Unavailable("submodule changes don't have a file diff")
        } else {
            FileChange::Tree(change)
        }
    }
}

struct LineDiffJob {
    index: usize,
    change: FileChange,
}

enum LineDiffMessage {
    Job(LineDiffJob),
    FinishBatch,
}

enum LineDiffResult {
    Change(usize, FileChange, Result<LineCounts>),
    BatchFinished,
}

struct LineDiffPool {
    repository_path: PathBuf,
    bare: bool,
    parallelism: usize,
    active: Option<LineDiffWorkers>,
    last_used: Option<Instant>,
    staged_diff_key: Option<StagedDiffKey>,
}

#[derive(PartialEq)]
struct StagedDiffKey {
    configuration: BString,
    configuration_metadata: Vec<gix::config::file::Metadata>,
    global_attributes: Vec<(PathBuf, Option<Vec<u8>>)>,
    indexed_attributes: Vec<(BString, gix::ObjectId)>,
}

struct LineDiffWorkers {
    jobs: Vec<mpsc::Sender<LineDiffMessage>>,
    results: mpsc::Receiver<LineDiffResult>,
    workers: Vec<std::thread::JoinHandle<()>>,
}

type LineDiffState = (gix::diff::blob::Platform, Option<gix::diff::blob::Platform>);

fn worktree_diff_cache(
    repository: &gix::Repository,
    mode: gix::diff::blob::pipeline::Mode,
) -> Result<Option<gix::diff::blob::Platform>> {
    let Some(workdir) = repository.workdir() else {
        return Ok(None);
    };
    Ok(Some(repository.diff_resource_cache(
        mode,
        gix::diff::blob::pipeline::WorktreeRoots {
            old_root: None,
            new_root: Some(workdir.to_owned()),
        },
    )?))
}

fn set_worktree_resources(
    repository: &gix::Repository,
    cache: &mut gix::diff::blob::Platform,
    old: Option<&DiffResource>,
    new: Option<&DiffResource>,
) -> Result<()> {
    let fallback = old
        .or(new)
        .ok_or_raise(|| message("a file diff needs at least one resource"))?;
    let old_resource = old.unwrap_or(fallback);
    cache
        .set_resource(
            old.map(|resource| resource.id),
            old_resource.mode.kind(),
            old_resource.path.as_bstr(),
            gix::diff::blob::ResourceKind::OldOrSource,
            repository,
        )
        .or_raise(|| message("could not prepare old worktree diff resource"))?;
    let new_resource = new.unwrap_or(fallback);
    // Only a null new ID reads the worktree; staged and deleted sides use their recorded resources.
    let worktree_root = if new.is_some_and(|resource| resource.id.is_null()) {
        None
    } else {
        cache.filter.roots.new_root.take()
    };
    let result = cache.set_resource(
        new.map(|resource| resource.id),
        new_resource.mode.kind(),
        new_resource.path.as_bstr(),
        gix::diff::blob::ResourceKind::NewOrDestination,
        repository,
    );
    if let Some(root) = worktree_root {
        cache.filter.roots.new_root = Some(root);
    }
    result.or_raise(|| message("could not prepare new worktree diff resource"))?;
    Ok(())
}

fn line_counts_for_change(
    repository: &gix::Repository,
    change: &FileChange,
    tree_cache: &mut gix::diff::blob::Platform,
    worktree_cache: Option<&mut gix::diff::blob::Platform>,
) -> Result<LineCounts> {
    interrupt::check().or_error()?;
    let counts = match change {
        FileChange::Tree(change) => change.attach(repository, repository).diff(tree_cache)?.line_counts()?,
        FileChange::Worktree { old, new } => {
            let cache = worktree_cache.ok_or_raise(|| message("a working tree is required to count changed lines"))?;
            set_worktree_resources(repository, cache, old.as_ref(), new.as_ref())?;
            gix::object::blob::diff::Platform::new(cache).line_counts()?
        }
        FileChange::Unavailable(_) => None,
    };
    Ok(counts.map(|counts| (counts.insertions, counts.removals)))
}

fn line_diff_state(repository: &gix::Repository) -> Result<LineDiffState> {
    let tree_cache = without_textconv(repository.diff_resource_cache_for_tree_diff()?);
    let worktree_cache = worktree_diff_cache(repository, gix::diff::blob::pipeline::Mode::ToGit)?.map(without_textconv);
    Ok((tree_cache, worktree_cache))
}

fn without_textconv(mut cache: gix::diff::blob::Platform) -> gix::diff::blob::Platform {
    // Textconv overrides binary detection even when conversion is disabled.
    let mut drivers = cache.filter.drivers().to_vec();
    for driver in &mut drivers {
        driver.binary_to_text_command = None;
    }
    cache.filter = gix::diff::blob::Pipeline::new(
        cache.filter.roots,
        cache.filter.worktree_filter,
        drivers,
        cache.filter.options,
    );
    cache
}

impl LineDiffPool {
    fn new(repository_path: &Path, bare: bool, parallelism: usize) -> Self {
        LineDiffPool {
            repository_path: repository_path.to_owned(),
            bare,
            parallelism: parallelism.max(1),
            active: None,
            last_used: None,
            staged_diff_key: None,
        }
    }

    fn line_counts(&mut self, changes: Vec<FileChange>) -> Result<Vec<(FileChange, LineCounts)>> {
        if self.active.is_none() {
            self.active = Some(LineDiffWorkers::new(
                &self.repository_path,
                self.bare,
                self.parallelism,
            )?);
        }
        let result = self
            .active
            .as_mut()
            .expect("line diff workers were just initialized")
            .line_counts(changes);
        self.last_used = Some(Instant::now());
        result
    }

    fn invalidate(&mut self) {
        self.release_workers();
        self.staged_diff_key = None;
    }

    fn release_workers(&mut self) {
        self.active = None;
        self.last_used = None;
    }

    fn expire(&mut self, now: Instant) -> bool {
        let expired = self
            .last_used
            .is_some_and(|last_used| now.saturating_duration_since(last_used) >= LINE_DIFF_POOL_IDLE);
        if expired {
            self.release_workers();
        }
        expired
    }

    fn idle_timeout(&self, now: Instant) -> Option<Duration> {
        self.last_used
            .map(|last_used| LINE_DIFF_POOL_IDLE.saturating_sub(now.saturating_duration_since(last_used)))
    }
}

impl LineDiffWorkers {
    fn new(repository_path: &Path, bare: bool, parallelism: usize) -> Result<Self> {
        let repository = open_repository(repository_path, bare, false)
            .or_raise(|| message("could not open repository for parallel line diffs"))?;
        drop(line_diff_state(&repository)?);
        let repository = repository.into_sync();
        let (result_sender, results) = mpsc::channel();
        let mut jobs = Vec::with_capacity(parallelism);
        let workers = (0..parallelism)
            .map(|_| {
                let (job_sender, job_receiver) = mpsc::channel();
                jobs.push(job_sender);
                let result_sender = result_sender.clone();
                let repository = repository.clone();
                std::thread::spawn(gix::trace::in_thread(move || {
                    let mut repository = repository.to_thread_local();
                    repository.object_cache_size(OBJECT_CACHE_SIZE);
                    let mut state: Option<LineDiffState> = None;
                    while let Ok(message) = job_receiver.recv() {
                        match message {
                            LineDiffMessage::Job(job) => {
                                let result = (|| {
                                    if state.is_none() {
                                        state = Some(line_diff_state(&repository)?);
                                    }
                                    let (tree_cache, worktree_cache) =
                                        state.as_mut().expect("line diff state was just initialized");
                                    let result = line_counts_for_change(
                                        &repository,
                                        &job.change,
                                        tree_cache,
                                        worktree_cache.as_mut(),
                                    );
                                    tree_cache.clear_resource_cache_keep_allocation();
                                    if let Some(cache) = worktree_cache.as_mut() {
                                        cache.clear_resource_cache_keep_allocation();
                                    }
                                    result
                                })();
                                if result_sender
                                    .send(LineDiffResult::Change(job.index, job.change, result))
                                    .is_err()
                                {
                                    break;
                                }
                            }
                            LineDiffMessage::FinishBatch => {
                                state = None;
                                if result_sender.send(LineDiffResult::BatchFinished).is_err() {
                                    break;
                                }
                            }
                        }
                    }
                }))
            })
            .collect();
        Ok(LineDiffWorkers { jobs, results, workers })
    }

    fn line_counts(&mut self, changes: Vec<FileChange>) -> Result<Vec<(FileChange, LineCounts)>> {
        let len = changes.len();
        let worker_count = self.jobs.len();
        for (index, change) in changes.into_iter().enumerate() {
            self.jobs[index % worker_count]
                .send(LineDiffMessage::Job(LineDiffJob { index, change }))
                .or_raise(|| message("line diff workers stopped unexpectedly"))?;
        }
        for jobs in &self.jobs {
            jobs.send(LineDiffMessage::FinishBatch)
                .or_raise(|| message("line diff workers stopped unexpectedly"))?;
        }

        let mut out: Vec<_> = std::iter::repeat_with(|| None).take(len).collect();
        let mut first_error = None;
        let mut completed = 0;
        let mut finished = 0;
        while completed < len || finished < worker_count {
            match self
                .results
                .recv()
                .or_raise(|| message("line diff workers stopped unexpectedly"))?
            {
                LineDiffResult::Change(index, change, Ok(lines)) => {
                    *out.get_mut(index).expect("jobs preserve their original result index") = Some((change, lines));
                    completed += 1;
                }
                LineDiffResult::Change(_, _, Err(err)) => {
                    if first_error.is_none() {
                        first_error = Some(err);
                    }
                    completed += 1;
                }
                LineDiffResult::BatchFinished => finished += 1,
            }
        }
        if let Some(err) = first_error {
            return Err(err);
        }
        out.into_iter()
            .map(|entry| entry.ok_or_raise(|| message("line diff worker omitted a result")))
            .collect()
    }
}

impl Drop for LineDiffWorkers {
    fn drop(&mut self) {
        self.jobs.clear();
        for worker in self.workers.drain(..) {
            drop(worker.join());
        }
    }
}

fn sync_line_diff_pool(
    pool: &mut Option<LineDiffPool>,
    visible: bool,
    repository_path: &Path,
    bare: bool,
    parallelism: usize,
) {
    if visible && pool.is_none() {
        *pool = Some(LineDiffPool::new(repository_path, bare, parallelism));
    } else if !visible {
        *pool = None;
    }
}

enum FileDiff {
    External(gix::diff::blob::platform::prepare_diff_command::Command),
    Pager { command: Command, diff: BuiltInDiff },
    BuiltIn(BuiltInDiff),
}

enum PreparedFileDiff {
    External(gix::diff::blob::platform::prepare_diff_command::Command),
    BuiltIn(BuiltInDiff),
}

struct CommitDiff {
    external: Vec<gix::diff::blob::platform::prepare_diff_command::Command>,
    internal: FileDiff,
}

enum DiffView<'a> {
    Patch(&'a BuiltInDiff),
    Structural(structural_diff::View<'a>),
}

impl DiffView<'_> {
    fn areas(&self, area: Rect) -> [Rect; 2] {
        match self {
            Self::Patch(_) => [Rect::default(), area],
            Self::Structural(view) => view.areas(area),
        }
    }

    fn scroll_tree(&mut self, mouse: MouseEvent, area: Rect, offset: usize) -> bool {
        match self {
            Self::Patch(_) => false,
            Self::Structural(view) => view.scroll_tree(mouse, area, offset),
        }
    }

    fn sticky_header_index(&self, offset: usize) -> Option<usize> {
        match self {
            Self::Patch(diff) => ui::sticky_diff_header(&diff.file_headers, offset),
            Self::Structural(view) => view.sticky_header_index(offset),
        }
    }

    fn max_offset(&self, page: usize) -> usize {
        let max = self.end_offset(page);
        match self {
            Self::Patch(_) => max,
            Self::Structural(view) => max.max(view.last_file_header()),
        }
    }

    fn end_offset(&self, page: usize) -> usize {
        let offset = self.display_line_count().saturating_sub(page);
        offset + usize::from(page > 1 && self.sticky_header_index(offset).is_some())
    }

    fn mouse(&self, mouse: MouseEvent, area: Rect, offset: usize, horizontal_offset: usize) -> Option<(usize, usize)> {
        let pointer = Position::new(mouse.column, mouse.row);
        if mouse.kind == MouseEventKind::Down(MouseButton::Left) && mouse.modifiers.is_empty() {
            return match self {
                Self::Patch(_) => None,
                Self::Structural(view) => view
                    .tree_target(pointer, area, offset, horizontal_offset)
                    .map(|target| (target, 0)),
            };
        }
        let [_, area] = self.areas(area);
        if !area.contains(pointer) {
            return None;
        }
        let max = self.max_offset(usize::from(area.height.saturating_sub(2)).max(1));
        let horizontal_page = usize::from(area.width).max(1);
        let horizontal_max = self.max_width().saturating_sub(horizontal_page);
        match mouse_scroll_action(mouse.kind, mouse.modifiers, 1, true) {
            Some(Action::MoveUpBy(distance)) => Some((offset.saturating_sub(distance), horizontal_offset)),
            Some(Action::MoveDownBy(distance)) => Some((offset.saturating_add(distance).min(max), horizontal_offset)),
            Some(Action::ScrollLeft) => Some((offset, horizontal_offset.saturating_sub(horizontal_page))),
            Some(Action::ScrollRight) => Some((
                offset,
                horizontal_offset.saturating_add(horizontal_page).min(horizontal_max),
            )),
            _ => None,
        }
    }

    fn display_line_count(&self) -> usize {
        match self {
            Self::Patch(diff) => diff.display_line_count(),
            Self::Structural(view) => view.line_count(),
        }
    }

    fn max_width(&self) -> usize {
        match self {
            Self::Patch(diff) => diff.max_width,
            Self::Structural(view) => view.max_width(),
        }
    }

    fn draw(&self, frame: &mut ratatui::Frame<'_>, area: Rect, offset: usize, horizontal_offset: usize) {
        match self {
            Self::Patch(diff) => ui::draw_file_diff(frame, area, diff, offset, horizontal_offset),
            Self::Structural(view) => view.draw(frame, area, offset, horizontal_offset),
        }
    }

    fn key(&mut self, key: KeyEvent) -> bool {
        match self {
            Self::Patch(_) => false,
            Self::Structural(view) => view.key(key),
        }
    }
}

pub(crate) struct BuiltInDiff {
    title: BString,
    summary: Option<Vec<Line<'static>>>,
    lines: Vec<BString>,
    max_width: usize,
    file_headers: Vec<(usize, usize)>,
}

impl BuiltInDiff {
    fn new(title: BString, lines: Vec<BString>) -> Self {
        let max_width = lines
            .iter()
            .map(|line| Line::from(line.to_str_lossy()).width())
            .max()
            .unwrap_or_default();
        BuiltInDiff {
            title,
            summary: None,
            lines,
            max_width,
            file_headers: Vec::new(),
        }
    }

    fn with_summary(mut self, summary: Vec<Line<'static>>) -> Self {
        for (start, header) in &mut self.file_headers {
            *start += summary.len() + 1;
            *header += summary.len() + 1;
        }
        self.max_width = self
            .max_width
            .max(summary.iter().map(Line::width).max().unwrap_or_default());
        self.summary = Some(summary);
        self
    }

    fn display_line_count(&self) -> usize {
        self.lines.len() + self.summary.as_ref().map_or(0, |summary| summary.len() + 1)
    }

    fn write_to(&self, mut out: impl Write) -> io::Result<()> {
        if let Some(summary) = &self.summary {
            out.write_all(&self.title)?;
            out.write_all(b"\n")?;
            for line in summary {
                for span in &line.spans {
                    out.write_all(span.content.as_bytes())?;
                }
                out.write_all(b"\n")?;
            }
            out.write_all(b"\n")?;
        }
        for line in &self.lines {
            out.write_all(line)?;
            out.write_all(b"\n")?;
        }
        Ok(())
    }
}

/// Options for [`run()`].
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// Draw interactively on the normal screen instead of the alternate screen.
    pub no_alt_screen: bool,
    /// Exit after the final frame, optionally replaying read-only keyboard input first.
    pub quit_on_finish: Option<String>,
    /// Revisions whose reachable commits should initially be hidden.
    pub hide: Vec<OsString>,
    /// Initially hide inferred local default-branch history in addition to explicit exclusions.
    pub auto_hide: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum RefreshKind {
    History,
    RefTree {
        enter: bool,
    },
    WorktreePreview {
        index: usize,
        path: PathBuf,
        load_metadata: bool,
    },
}

struct HistoryRefresh {
    history: history::Refresh,
    worktree: Option<std::result::Result<worktrunk::GraphMetadata, String>>,
}

struct HistoryRefreshResult {
    bare: bool,
    kind: RefreshKind,
    graph: HistoryGraph,
    result: Result<HistoryRefresh>,
}

type WorktreeMetadata = Vec<(usize, std::result::Result<worktrunk::GraphMetadata, String>)>;

#[derive(Clone)]
struct WorktreePreview {
    path: PathBuf,
    refs: history::RefSnapshot,
    decorations: Decorations,
}

fn detect_terminal_colors() -> Option<terminal_colorsaurus::ColorPalette> {
    let mut options = terminal_colorsaurus::QueryOptions::default();
    options.timeout = THEME_QUERY_TIMEOUT;
    gix::parallel::lock(&TERMINAL_REPLIES).arm();
    match terminal_colorsaurus::color_palette(options) {
        Ok(palette) => {
            gix::parallel::lock(&TERMINAL_REPLIES).clear();
            Some(palette)
        }
        Err(err) => {
            tracing::debug!(error = %err, "terminal background detection unavailable");
            None
        }
    }
}

fn shade_terminal_background((red, green, blue): (u8, u8, u8), dark: bool) -> (u8, u8, u8) {
    let shade = |channel: u8| {
        if dark {
            channel + (u8::MAX - channel) / 16
        } else {
            channel - channel / 16
        }
    };
    (shade(red), shade(green), shade(blue))
}

/// Run the interactive commit graph for `repository`.
pub fn run(repository: gix::ThreadSafeRepository, revisions: Vec<OsString>, options: Options) -> Result<()> {
    let _log_guard = logging::init(0)?;
    run_without_logging(repository, revisions, options)
}

pub(crate) fn run_without_logging(
    repository: gix::ThreadSafeRepository,
    revisions: Vec<OsString>,
    options: Options,
) -> Result<()> {
    let UiExit::Quit(lane_time) = run_ui(repository, revisions, options, None)? else {
        unreachable!("only worktrunk can promote a selected worktree")
    };
    if let Some(lane_time) = lane_time {
        eprintln!("lane computation: {:.3}s", lane_time.as_secs_f64());
    }
    Ok(())
}

pub(crate) fn pick_worktree(
    repository: gix::ThreadSafeRepository,
    picker: &mut worktrunk::Worktrees,
    quit_on_finish: Option<String>,
) -> Result<Option<PathBuf>> {
    let repository = repository.to_thread_local();
    let (hide, unavailable) = history::available_hidden_revisions(&repository, &[], true)?;
    for (revision, err) in unavailable {
        eprintln!(
            "warning: ignoring unavailable hidden revision {}: {err}",
            revision.to_string_lossy()
        );
    }
    match run_ui(
        repository.into_sync(),
        Vec::new(),
        Options {
            quit_on_finish,
            hide,
            ..Options::default()
        },
        Some(picker),
    )? {
        UiExit::Quit(_) => Ok(None),
        UiExit::Promote(path) => Ok(Some(path)),
    }
}

enum UiExit {
    Quit(Option<Duration>),
    Promote(PathBuf),
}

enum EventLoopExit {
    Quit(Option<Duration>),
    Promote(PathBuf),
}

fn run_ui(
    repository: gix::ThreadSafeRepository,
    revisions: Vec<OsString>,
    mut options: Options,
    picker: Option<&mut worktrunk::Worktrees>,
) -> Result<UiExit> {
    let _interrupt = interrupt::install()?;
    let mut repository_path = repository.git_dir().to_owned();
    let common_dir = normalize_common_dir(repository.common_dir().to_owned())?;
    let show_hidden = options.hide.is_empty() && !options.auto_hide;
    let (hide, unavailable) =
        validate_hidden_revisions(&mut repository_path, &common_dir, &options.hide, options.auto_hide)?;
    options.hide = hide;
    for (revision, err) in unavailable {
        eprintln!(
            "warning: ignoring unavailable hidden revision {}: {err}",
            revision.to_string_lossy()
        );
    }
    tracing::info!(
        revision_count = revisions.len(),
        hidden_revision_count = options.hide.len(),
        "starting tix"
    );
    let quit_on_finish = options.quit_on_finish.is_some();
    #[cfg(unix)]
    let theme_query_started = Instant::now();
    let terminal_colors = detect_terminal_colors();
    #[cfg(not(unix))]
    let ansi_colors = None;
    #[cfg(unix)]
    let ansi_colors = if !quit_on_finish && terminal_colors.is_some() {
        terminal_palette::query(
            THEME_QUERY_TIMEOUT.saturating_sub(theme_query_started.elapsed()),
            &mut gix::parallel::lock(&TERMINAL_REPLIES),
        )
        .unwrap_or_else(|err| {
            tracing::debug!(error = %err, "terminal ANSI palette detection unavailable");
            None
        })
    } else {
        None
    };
    let graphics = !quit_on_finish && kitty::supported();
    let commit_pane_background = terminal_colors.as_ref().map(|palette| {
        shade_terminal_background(
            palette.background.scale_to_8bit(),
            palette.background.perceived_lightness() <= 0.5,
        )
    });
    let inline = quit_on_finish || options.no_alt_screen;
    if interrupt::requested() {
        return Ok(UiExit::Quit(None));
    }
    let terminal_result = (|| -> std::io::Result<Terminal> {
        let mut backend = kitty::Backend::new(std::io::stdout(), graphics);
        if let Some(palette) = &terminal_colors {
            backend.set_terminal_colors(
                palette.foreground.scale_to_8bit().into(),
                palette.background.scale_to_8bit().into(),
                ansi_colors,
            );
        }
        terminal::enable_raw_mode()?;
        if inline {
            let (_, height) = terminal::size()?;
            Terminal::with_options(
                backend,
                TerminalOptions {
                    viewport: Viewport::Inline(height),
                },
            )
        } else {
            execute!(backend, terminal::EnterAlternateScreen)?;
            Terminal::new(backend)
        }
    })();
    let mut terminal = terminal_result
        .inspect_err(|_| {
            if inline {
                let _ = terminal::disable_raw_mode();
            } else {
                let _ = ratatui::try_restore();
            }
        })
        .or_raise(|| message("could not initialize terminal"))?;
    let enhanced_keyboard = !quit_on_finish && terminal::supports_keyboard_enhancement().unwrap_or(false);
    let keyboard_setup = if quit_on_finish {
        Ok(())
    } else {
        enable_input(terminal.backend_mut(), enhanced_keyboard)
    };
    let result = keyboard_setup
        .or_raise(|| message("could not enable enhanced keyboard events"))
        .and_then(|()| {
            let hook = std::panic::take_hook();
            std::panic::set_hook(Box::new(move |info| {
                let mut backend = CrosstermBackend::new(std::io::stdout());
                let _ = kitty::cleanup_process_images(&mut backend);
                if !quit_on_finish {
                    let _ = disable_input(&mut backend, enhanced_keyboard);
                }
                let _ = execute!(backend, cursor::Show);
                if inline {
                    let _ = terminal::disable_raw_mode();
                } else {
                    let _ = ratatui::try_restore();
                }
                hook(info);
            }));
            let mut picker_focused = picker.is_some();
            match event_loop(
                &mut terminal,
                repository,
                revisions,
                options,
                show_hidden,
                enhanced_keyboard,
                commit_pane_background,
                picker,
                &mut picker_focused,
            )? {
                EventLoopExit::Quit(lane_time) => Ok(UiExit::Quit(lane_time)),
                EventLoopExit::Promote(path) => Ok(UiExit::Promote(path)),
            }
        });
    let graphics_restore = if inline {
        terminal.backend_mut().cleanup_with_fallback()
    } else {
        terminal.backend_mut().cleanup()
    };
    let keyboard_restore = if quit_on_finish {
        Ok(())
    } else {
        disable_input(terminal.backend_mut(), enhanced_keyboard)
    };
    let cursor_position_restore = if inline {
        let area = terminal.get_frame().area();
        terminal.set_cursor_position(Position::new(area.x, area.bottom().saturating_sub(1)))
    } else {
        Ok(())
    };
    let cursor_restore = terminal.backend_mut().restore_cursor();
    drop(terminal);
    let restore = if inline {
        terminal::disable_raw_mode()
    } else {
        ratatui::try_restore()
    }
    .or_raise(|| message("could not restore terminal"));
    if inline {
        let _ = writeln!(std::io::stderr());
    }
    let outcome = if interrupt::requested() {
        UiExit::Quit(None)
    } else {
        result?
    };
    graphics_restore.or_raise(|| message("could not clear graph tiles"))?;
    keyboard_restore.or_raise(|| message("could not restore keyboard events"))?;
    cursor_position_restore.or_raise(|| message("could not restore terminal cursor position"))?;
    cursor_restore.or_raise(|| message("could not restore terminal cursor"))?;
    restore?;
    Ok(outcome)
}

#[expect(clippy::type_complexity, reason = "forward the hidden-revision result unchanged")]
fn validate_hidden_revisions(
    repository_path: &mut PathBuf,
    common_dir: &Path,
    hide: &[OsString],
    auto_hide: bool,
) -> Result<(Vec<OsString>, Vec<(OsString, String)>)> {
    let (repository, _) = open_history_repository(repository_path, common_dir)?;
    history::available_hidden_revisions(&repository, hide, auto_hide || hide.is_empty())
}

fn enable_input(backend: &mut impl Write, enhanced_keyboard: bool) -> std::io::Result<()> {
    execute!(
        backend,
        EnableFocusChange,
        EnableMouseCapture,
        EnableBracketedPaste,
        Print(kitty::mouse_pointer(kitty::supported_terminal(), true))
    )?;
    if enhanced_keyboard {
        execute!(backend, PushKeyboardEnhancementFlags(keyboard_enhancement_flags()))?;
    }
    Ok(())
}

fn keyboard_enhancement_flags() -> KeyboardEnhancementFlags {
    KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
        | KeyboardEnhancementFlags::REPORT_EVENT_TYPES
        | KeyboardEnhancementFlags::REPORT_ALL_KEYS_AS_ESCAPE_CODES
}

struct HeldModifier {
    modifier: KeyModifiers,
    sides: u8,
}

impl HeldModifier {
    fn new(modifier: KeyModifiers) -> Self {
        Self { modifier, sides: 0 }
    }

    fn update(&mut self, event: &TerminalEvent, enabled: bool) -> bool {
        if !enabled || matches!(event, TerminalEvent::FocusLost | TerminalEvent::FocusGained) {
            self.sides = 0;
        } else if let TerminalEvent::Mouse(mouse) = event {
            self.sides = if mouse.modifiers.contains(self.modifier) {
                if self.sides == 0 { 4 } else { self.sides }
            } else {
                0
            };
        } else if let TerminalEvent::Key(key) = event {
            let side = match key.code {
                KeyCode::Modifier(ModifierKeyCode::LeftShift) if self.modifier == KeyModifiers::SHIFT => Some(1),
                KeyCode::Modifier(ModifierKeyCode::RightShift) if self.modifier == KeyModifiers::SHIFT => Some(2),
                KeyCode::Modifier(ModifierKeyCode::LeftAlt) if self.modifier == KeyModifiers::ALT => Some(1),
                KeyCode::Modifier(ModifierKeyCode::RightAlt) if self.modifier == KeyModifiers::ALT => Some(2),
                _ => None,
            };
            match side {
                Some(bit) => {
                    self.sides &= !4;
                    if key.kind == KeyEventKind::Release {
                        self.sides &= !bit;
                    } else {
                        self.sides |= bit;
                    }
                }
                _ if !key.modifiers.contains(self.modifier) => self.sides = 0,
                // A modified key can arrive after its modifier was pressed outside this input loop.
                _ if self.sides == 0 => self.sides = 4,
                _ => {}
            }
        }
        self.sides != 0
    }
}

fn disable_input(backend: &mut impl Write, enhanced_keyboard: bool) -> std::io::Result<()> {
    if enhanced_keyboard {
        execute!(backend, PopKeyboardEnhancementFlags)?;
    }
    execute!(
        backend,
        DisableBracketedPaste,
        DisableMouseCapture,
        DisableFocusChange,
        Print(kitty::mouse_pointer(kitty::supported_terminal(), false))
    )
}

fn is_key_press(event: &TerminalEvent) -> bool {
    matches!(event, TerminalEvent::Key(key) if key.kind != KeyEventKind::Release)
}

fn read_terminal_event() -> std::io::Result<Option<TerminalEvent>> {
    while !interrupt::requested() {
        if event::poll(REF_EVENT_INTERVAL)? {
            let event = event::read()?;
            return Ok((!gix::parallel::lock(&TERMINAL_REPLIES).consume(&event)).then_some(event));
        }
    }
    Ok(None)
}

fn prefix_input_available(app: &App, focused: bool, other_input_owner: bool) -> bool {
    focused
        && !other_input_owner
        && app.state == State::Complete
        && !app.entry_selection_active()
        && !app.topological_navigation_active()
        && !app.tree_selection_active()
        && !app.review_selection_active()
        && !app.squash_selection_active()
        && !app.review_return_selection_active()
        && !app.auto_merge_picker.is_open()
        && !app.has_rebase_conflict()
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum WorktrunkInput {
    Cancel { force: bool },
    CancelSearch,
    FocusHistory,
    Refresh,
    Remove(gix::worktree::remove::Force),
    Search(worktrunk::SearchInput),
    StartSearch,
    Select(usize),
    Promote,
    SubmitSearch,
}

fn worktrunk_search_input(key: KeyEvent, page: usize) -> Option<WorktrunkInput> {
    if key.kind == KeyEventKind::Release {
        return None;
    }
    match key.code {
        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            Some(WorktrunkInput::Cancel { force: true })
        }
        KeyCode::Char('p' | 'P') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            Some(WorktrunkInput::Search(worktrunk::SearchInput::Up(1)))
        }
        KeyCode::Char('n' | 'N') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            Some(WorktrunkInput::Search(worktrunk::SearchInput::Down(1)))
        }
        KeyCode::Esc => Some(WorktrunkInput::CancelSearch),
        KeyCode::Enter => Some(WorktrunkInput::SubmitSearch),
        KeyCode::Up => Some(WorktrunkInput::Search(worktrunk::SearchInput::Up(1))),
        KeyCode::Down => Some(WorktrunkInput::Search(worktrunk::SearchInput::Down(1))),
        KeyCode::PageUp => Some(WorktrunkInput::Search(worktrunk::SearchInput::Up(page.max(1)))),
        KeyCode::PageDown => Some(WorktrunkInput::Search(worktrunk::SearchInput::Down(page.max(1)))),
        KeyCode::Left => Some(WorktrunkInput::Search(worktrunk::SearchInput::Left)),
        KeyCode::Right => Some(WorktrunkInput::Search(worktrunk::SearchInput::Right)),
        KeyCode::Home => Some(WorktrunkInput::Search(worktrunk::SearchInput::Home)),
        KeyCode::End => Some(WorktrunkInput::Search(worktrunk::SearchInput::End)),
        KeyCode::Backspace => Some(WorktrunkInput::Search(worktrunk::SearchInput::Backspace)),
        KeyCode::Delete => Some(WorktrunkInput::Search(worktrunk::SearchInput::Delete)),
        KeyCode::Char('/') if key.kind == KeyEventKind::Repeat => None,
        KeyCode::Char(ch) if !key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => {
            Some(WorktrunkInput::Search(worktrunk::SearchInput::Insert(ch)))
        }
        _ => None,
    }
}

fn worktrunk_input(key: KeyEvent, selected: usize, len: usize, page: usize) -> Option<WorktrunkInput> {
    if key.kind == KeyEventKind::Release {
        return None;
    }
    let select = |index| Some(WorktrunkInput::Select(index));
    match key.code {
        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            Some(WorktrunkInput::Cancel { force: true })
        }
        KeyCode::Char('q' | 'Q') if !key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => {
            Some(WorktrunkInput::Cancel { force: false })
        }
        KeyCode::Esc if key.kind == KeyEventKind::Press => Some(WorktrunkInput::Cancel { force: false }),
        KeyCode::Char('/') if !key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => {
            Some(WorktrunkInput::StartSearch)
        }
        KeyCode::Tab => Some(WorktrunkInput::FocusHistory),
        KeyCode::Enter => Some(WorktrunkInput::Promote),
        KeyCode::Char('r' | 'R') if !key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => {
            Some(WorktrunkInput::Refresh)
        }
        KeyCode::Char('D')
            if key.kind == KeyEventKind::Press
                && !key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
        {
            Some(WorktrunkInput::Remove(gix::worktree::remove::Force::DiscardChanges))
        }
        KeyCode::Char('d')
            if key.kind == KeyEventKind::Press
                && !key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
        {
            Some(WorktrunkInput::Remove(if key.modifiers.contains(KeyModifiers::SHIFT) {
                gix::worktree::remove::Force::DiscardChanges
            } else {
                gix::worktree::remove::Force::Never
            }))
        }
        KeyCode::Up => select(selected.saturating_sub(1)),
        KeyCode::Char('p' | 'P') if key.modifiers.contains(KeyModifiers::CONTROL) => select(selected.saturating_sub(1)),
        KeyCode::Char('k' | 'K') if !key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => {
            select(selected.saturating_sub(1))
        }
        KeyCode::Down => select(selected.saturating_add(1).min(len.saturating_sub(1))),
        KeyCode::Char('n' | 'N') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            select(selected.saturating_add(1).min(len.saturating_sub(1)))
        }
        KeyCode::Char('j' | 'J') if !key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => {
            select(selected.saturating_add(1).min(len.saturating_sub(1)))
        }
        KeyCode::PageUp => select(selected.saturating_sub(page.max(1))),
        KeyCode::PageDown => select(selected.saturating_add(page.max(1)).min(len.saturating_sub(1))),
        KeyCode::Home => select(0),
        KeyCode::Char('g') if !key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => select(0),
        KeyCode::End => select(len.saturating_sub(1)),
        KeyCode::Char('G') if !key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => {
            select(len.saturating_sub(1))
        }
        _ => None,
    }
}

fn worktrunk_owns_input(app: &App, picker_focused: bool, terminal_focused: bool) -> bool {
    picker_focused && terminal_focused && app.worktrunk_history_root()
}

fn diagnostic_worktrunk_input(input: Option<WorktrunkInput>) -> Option<WorktrunkInput> {
    input.filter(|input| {
        matches!(
            input,
            WorktrunkInput::CancelSearch
                | WorktrunkInput::FocusHistory
                | WorktrunkInput::Refresh
                | WorktrunkInput::Search(_)
                | WorktrunkInput::StartSearch
                | WorktrunkInput::Select(_)
        )
    })
}

fn confirm_worktree_removal(
    armed: &mut Option<(PathBuf, gix::worktree::remove::Force)>,
    path: &Path,
    force: gix::worktree::remove::Force,
) -> bool {
    if armed
        .as_ref()
        .is_some_and(|(candidate, candidate_force)| candidate == path && *candidate_force == force)
    {
        *armed = None;
        true
    } else {
        *armed = Some((path.to_owned(), force));
        false
    }
}

fn disarms_worktree_removal(input: Option<&WorktrunkInput>, event: &TerminalEvent) -> bool {
    match input {
        Some(WorktrunkInput::Remove(_)) => false,
        Some(_) => true,
        None => matches!(event, TerminalEvent::Key(key) if key.kind != KeyEventKind::Release),
    }
}

fn worktrunk_refresh_blocked(
    switching_blocked: bool,
    refresh_running: bool,
    metadata_running: bool,
    lanes_running: bool,
) -> bool {
    switching_blocked || refresh_running || metadata_running || lanes_running
}

fn request_worktree_preview(selected: Option<usize>, requested: &mut Option<usize>, queue: &mut VecDeque<usize>) {
    let Some(index) = selected else { return };
    *requested = Some(index);
    queue.retain(|candidate| *candidate != index);
    queue.push_front(index);
}

fn clear_worktree_preview_request(
    index: usize,
    cached: bool,
    requested: &mut Option<usize>,
    queue: &mut VecDeque<usize>,
) {
    *requested = None;
    if cached {
        queue.retain(|candidate| *candidate != index);
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "the picker extends the existing event-loop context"
)]
fn event_loop(
    terminal: &mut Terminal,
    mut repository: gix::ThreadSafeRepository,
    revisions: Vec<OsString>,
    options: Options,
    show_hidden: bool,
    enhanced_keyboard: bool,
    commit_pane_background: Option<(u8, u8, u8)>,
    mut picker: Option<&mut worktrunk::Worktrees>,
    picker_focused: &mut bool,
) -> Result<EventLoopExit> {
    let Options {
        quit_on_finish, hide, ..
    } = options;
    let mut quit_inputs: VecDeque<_> = quit_on_finish
        .as_deref()
        .unwrap_or_default()
        .chars()
        .map(diagnostic_key)
        .collect();
    let quit_on_finish = quit_on_finish.is_some();
    let preview_mode = picker.is_some();
    let mut repository_path = repository.git_dir().to_owned();
    let common_dir = normalize_common_dir(repository.common_dir().to_owned())?;
    let (mut view_repository, recovered_at_startup) = open_history_repository(&mut repository_path, &common_dir)?;
    view_repository.object_cache_size(None);
    let mut app = App::new(1);
    let mut forge_enabled = !preview_mode && !recovered_at_startup;
    let mut forge_monitor = forge::Monitor::default();
    let export_remote_branch_ci = !preview_mode && !quit_on_finish && io::stdout().is_terminal();
    let mut emitted_remote_branch_ci = None;
    if forge_enabled {
        if let Err(err) = forge_monitor.configure(&view_repository, !quit_on_finish, &mut app.forge_ci) {
            tracing::warn!(error = %err, "could not configure forge CI sync");
            app.leave_background_notice(NoticeKind::Error, format!("forge sync: {err:#}"));
        }
        if let Some(err) = forge_monitor.authentication_error() {
            app.leave_attention(format!("forge CI: {err:#}"));
        }
    }
    app.forge_sync_available = !quit_on_finish && forge_monitor.has_target();
    let mut repository_monitor = if preview_mode {
        None
    } else {
        let mut monitor = FilesystemMonitor::new(
            &view_repository,
            gix::notify::Options {
                worktree_coverage: worktree_watcher_needed(view_repository.workdir().is_none(), app.changes_mode)
                    .then_some(WORKTREE_MONITOR_COVERAGE),
                thread_pool: Some(view_repository.status_thread_pool(None, None)?),
                ..Default::default()
            },
        )?;
        let initial = monitor.service(Instant::now(), || Ok(view_repository.clone()));
        app.update_monitor_error(&initial);
        for error in initial.errors {
            tracing::warn!(%error, "filesystem monitor startup incomplete");
        }
        Some(monitor)
    };
    app.configure_author_display(Some(&view_repository));
    let (mut repository_is_bare, mut mailmap, mut ref_snapshot, mut worktree_head_unborn) = {
        let bare = view_repository.workdir().is_none();
        let mailmap = view_repository.open_mailmap();
        let refs = history::snapshot(&view_repository, &revisions, &hide, false)?;
        let unborn = !bare && view_repository.head()?.is_unborn();
        (bare, mailmap, refs, unborn)
    };
    if recovered_at_startup {
        repository = view_repository.into_sync();
        repository_is_bare = true;
    } else {
        drop(view_repository);
    }
    let authors = gix::parallel::OwnShared::new(gix::parallel::Mutable::new(Authors::default()));
    let initial_history_is_bare = repository_is_bare;
    let (cancel_history, receiver) = start_history(
        repository,
        &revisions,
        if show_hidden { &[] } else { &hide },
        false,
        gix::parallel::OwnShared::clone(&authors),
    );

    app.graphics_enabled = terminal.backend().enabled();
    app.structural_diff_settings.colored = !Colored::ansi_color_disabled_memoized();
    app.set_enhanced_keyboard(enhanced_keyboard);
    let mut tree_selection_refs = None;
    app.set_view_tips(&ref_snapshot.view_tips);
    app.set_worktree_head_unborn(worktree_head_unborn);
    app.set_worktree_branch(current_worktree_branch(&ref_snapshot));
    app.set_active_branch(active_branch_name(&ref_snapshot));
    #[cfg(feature = "blocking-network-client")]
    app.set_fetch_remote(ref_snapshot.fetch_remote.clone());
    app.commit_pane_background = commit_pane_background;
    app.base_update_style = terminal.backend().diff_colors().base_update;
    if recovered_at_startup {
        app.leave_attention("worktree removed; using the common repository without worktree changes");
    }
    let mut pending_conflict_resolution = None;
    refresh_rebase_session(&mut app, &repository_path, repository_is_bare);
    if !preview_mode {
        restore_merge_conflict_resolution(
            &mut app,
            &repository_path,
            repository_is_bare,
            &mut pending_conflict_resolution,
        );
    }
    let mut lane_receiver: Option<mpsc::Receiver<(Vec<SharedCommitRow>, app::Graph, Duration)>> = None;
    let mut refresh_receiver: Option<mpsc::Receiver<HistoryRefreshResult>> = None;
    let mut refresh_pending = false;
    let mut ref_tree_refresh_pending = false;
    let mut pull_requests_refresh_pending = false;
    let mut return_to_history_after_refresh = None;
    let mut refresh_expand_hidden = false;
    let mut verification_receiver = None;
    let mut background_task: Option<BackgroundWorker> = None;
    let mut pending_force_push = None;
    let mut commit_message = None;
    let mut tree_changes = TreeChangesCache::default();
    let mut worktree_changes = None;
    let mut worktree_status_retry = None;
    let mut selection_relation = None;
    let mut history_graph = None;
    let line_diff_parallelism = std::thread::available_parallelism().map_or(1, Into::into);
    let mut line_diff_pool = None;
    let mut fill_repository = FillRepository {
        path: repository_path.clone(),
        bare: repository_is_bare,
        retained: None,
        retain: false,
    };
    app.set_worktree_changes_available(!repository_is_bare);
    app.configure_hidden_filter(!hide.is_empty());
    app.show_hidden = show_hidden && app.has_hidden_filter;
    sync_line_diff_pool(
        &mut line_diff_pool,
        app.changes_mode.is_some(),
        &repository_path,
        repository_is_bare,
        line_diff_parallelism,
    );
    let mut decorations = Decorations::new();
    let mut ref_tree = ref_tree::Tree::default();
    let mut command_picker = Menu::default();
    let mut menu_background = None;
    let mut command_picker_key = None;
    let mut prefix_input = prefix_input::State::default();
    let mut held_shift = HeldModifier::new(KeyModifiers::SHIFT);
    let mut held_alt = HeldModifier::new(KeyModifiers::ALT);
    let mut mouse_position = None;
    let mut filesystem_responses = logging::FilesystemResponses::default();
    let mut focused = true;
    let drawn = draw(
        terminal,
        &mut app,
        &mut command_picker,
        &mut menu_background,
        &decorations,
        &mailmap,
        &authors,
        &mut fill_repository,
        &mut commit_message,
        &mut tree_changes,
        &mut worktree_changes,
        &mut repository_monitor,
        &mut worktree_status_retry,
        &mut history_graph,
        &mut selection_relation,
        &mut line_diff_pool,
        focused,
        &mut ref_tree,
        &mut filesystem_responses,
        picker.as_deref_mut(),
        *picker_focused,
    );
    retry_after_worktree_removal(
        drawn,
        &repository_path,
        &common_dir,
        repository_is_bare,
        repository_is_bare,
    )?;
    let mut last_draw = Instant::now();
    let mut previous_changes_mode = app.changes_mode;
    let mut dirty = false;
    let mut urgent = false;
    let mut menu_dirty = false;
    let mut history_finished = false;
    let mut repeat_deadline: Option<Instant> = None;
    let mut history_status_deadline: Option<Instant> = None;
    let mut pending_terminal_event = None;
    let worktree_count = picker.as_ref().map_or(0, |picker| picker.rows().len());
    let mut worktree_previews: Vec<Option<WorktreePreview>> =
        std::iter::repeat_with(|| None).take(worktree_count).collect();
    let mut worktree_preview_queue: VecDeque<_> = (0..worktree_count).collect();
    let mut worktree_metadata_receiver: Option<mpsc::Receiver<(HistoryGraph, Result<WorktreeMetadata>)>> = None;
    let mut requested_worktree_preview = None;
    let mut active_worktree_preview = preview_mode.then_some(0);
    let mut pending_worktree_activation = None;
    let mut armed_worktree_removal = None;
    let mut pending_rebase_conflict: Option<edit::time_travel::Conflict> = None;
    let mut pending_todo_rebase_conflict: Option<edit::rebase::PlanConflict> = None;
    let mut pending_todo_operation = "rebase";
    let mut normal_quit = false;
    #[cfg(unix)]
    let mut terminal_wait = (!quit_on_finish && tokio::runtime::Handle::try_current().is_err())
        .then(terminal_wait::Wait::new)
        .transpose()?;
    #[cfg(unix)]
    let reactive_wait = terminal_wait.is_some();
    #[cfg(not(unix))]
    let reactive_wait = false;
    let result: Result<EventLoopExit> = (|| loop {
        if interrupt::requested() {
            return Ok(EventLoopExit::Quit(None));
        }
        if picker.as_deref_mut().is_some_and(worktrunk::Worktrees::drain_updates) {
            dirty = true;
            urgent |= quit_on_finish;
        }
        if let Some(pool) = line_diff_pool.as_mut() {
            pool.expire(Instant::now());
        }
        let cwd = (!repository_is_bare)
            .then(std::env::current_dir)
            .and_then(io::Result::ok);
        if let Some(mut recovered) = recover_event_loop_repository(
            &mut repository_path,
            &common_dir,
            &mut repository_is_bare,
            cwd.as_deref(),
        )? {
            recovered.object_cache_size(None);
            mailmap = recovered.open_mailmap();
            app.configure_author_display(Some(&recovered));
            fill_repository.path.clone_from(&repository_path);
            fill_repository.bare = true;
            fill_repository.retain = false;
            fill_repository.retained = None;
            app.set_worktree_changes_available(false);
            app.set_worktree_branch(None);
            app.set_active_branch(None);
            app.clear_rebase_continuation();
            #[cfg(feature = "blocking-network-client")]
            app.set_fetch_remote(recovered.remote_default_name(gix::remote::Direction::Fetch));
            filesystem_responses.cancel_pending_worktree("worktree-unavailable");
            worktree_changes = None;
            worktree_status_retry = None;
            line_diff_pool = None;
            forge_enabled = false;
            forge_monitor = forge::Monitor::default();
            app.forge_ci = forge::Snapshot::default();
            app.forge_sync_available = false;
            tracing::warn!(common_dir = %repository_path.display(), "worktree disappeared; recovered with common repository");
            sync_worktree_monitor(&mut repository_monitor, false, true, || Ok(recovered))?;
            app.leave_attention("worktree removed; using the common repository without worktree changes");
            refresh_pending = true;
            dirty = true;
            urgent = true;
        }
        let monitoring = repository_monitor.as_mut().map(|monitor| {
            monitor.service(Instant::now(), || {
                open_repository(&repository_path, repository_is_bare, false)
                    .map_err(|err| gix_error::message!("could not open repository for monitoring: {err:#}").raise())
            })
        });
        let mut monitor_changes = gix::notify::Changes::default();
        if let Some(outcome) = monitoring {
            for error in &outcome.errors {
                tracing::warn!(%error, "filesystem monitoring failed; recovery scheduled");
            }
            if app.update_monitor_error(&outcome) {
                dirty = true;
                urgent = true;
            }
            if matches!(
                outcome.coverage,
                gix::notify::CoverageStatus::Healthy | gix::notify::CoverageStatus::Inactive
            ) && app
                .worktree_changes
                .error
                .as_deref()
                .is_some_and(|message| message.starts_with("filesystem watch:"))
            {
                app.worktree_changes.error = None;
                dirty = true;
            }
            filesystem_responses.observe_monitor(&outcome.changes, &outcome.statistics);
            monitor_changes = outcome.changes;
        }
        if forge_enabled && (monitor_changes.configuration || monitor_changes.references || monitor_changes.layout) {
            match open_repository(&repository_path, repository_is_bare, false)
                .and_then(|repo| forge_monitor.configure(&repo, !quit_on_finish, &mut app.forge_ci))
            {
                Ok(changed) => {
                    dirty |= changed;
                    if changed {
                        app.clear_tree_enrichments();
                        if let Some(err) = forge_monitor.authentication_error() {
                            app.leave_attention(format!("forge CI: {err:#}"));
                        }
                    }
                }
                Err(err) => {
                    tracing::warn!(error = %err, "could not reconfigure forge CI sync");
                    app.leave_background_notice(NoticeKind::Error, format!("forge sync: {err:#}"));
                    forge_monitor = forge::Monitor::default();
                    app.forge_ci = forge::Snapshot::default();
                    dirty = true;
                }
            }
            app.forge_sync_available = !quit_on_finish && forge_monitor.has_target();
        }
        let forge_focused = focused && !matches!(pending_terminal_event, Some(TerminalEvent::FocusLost));
        let (forge_changed, forge_sync) = forge_monitor.service(&mut app.forge_ci, forge_focused);
        dirty |= forge_changed;
        if forge_changed {
            app.clear_tree_enrichments();
        }
        if app.set_forge_syncing(forge_monitor.is_syncing()) {
            dirty = true;
            urgent = true;
        }
        if let Some(result) = forge_sync {
            let (kind, notice) = match result {
                Ok(count) => (NoticeKind::Success, format!("synced forge CI for {count} trees")),
                Err(err) => (NoticeKind::Error, format!("forge sync: {err:#}")),
            };
            if ref_tree.is_active() {
                ref_tree.leave_notice(kind, notice);
            } else {
                app.leave_background_notice(kind, notice);
            }
            dirty = true;
            urgent = true;
        }
        let checkout_changed = monitor_changes.references
            || monitor_changes.index
            || monitor_changes.layout
            || monitor_changes.worktree.is_some();
        let conflict_refresh_due = checkout_changed || monitor_changes.operations;
        let status_config_changed =
            monitor_changes.configuration || monitor_changes.ignores || monitor_changes.attributes;
        if (checkout_changed || status_config_changed)
            && repository_monitor
                .as_ref()
                .is_some_and(|monitor| monitor.status.is_none())
        {
            invalidate_worktree_changes(&mut worktree_changes);
        }
        let status_now = Instant::now();
        let worktree_invalidated = worktree_watcher_needed(repository_is_bare, app.changes_mode)
            && worktree_status_visible(&app, ref_tree.is_active())
            && worktree_status_retry.is_none_or(|deadline| deadline <= status_now)
            && (repository_monitor
                .as_ref()
                .is_some_and(|monitor| match &monitor.status {
                    Some(status) => status.refresh_due(status_now),
                    None => worktree_changes
                        .as_ref()
                        .is_none_or(|(marker, _)| *marker != WORKTREE_STATUS_CURRENT),
                })
                || worktree_status_retry.is_some_and(|deadline| deadline <= status_now));
        if worktree_invalidated {
            mark_worktree_snapshot_pending(&mut worktree_changes);
            filesystem_responses.worktree_due(true);
            dirty = true;
            urgent = true;
        }
        if status_config_changed || monitor_changes.layout {
            fill_repository.retain = false;
            fill_repository.retained = None;
            invalidate_worktree_changes(&mut worktree_changes);
            if let Some(pool) = line_diff_pool.as_mut() {
                pool.invalidate();
            }
        }
        if monitor_changes.references || monitor_changes.configuration || monitor_changes.layout {
            app.clear_enrichments();
            let response_ids = filesystem_responses.references_due();
            refresh_pending = true;
            if worktree_invalidated {
                filesystem_responses.queue_frame(&response_ids, "reference-worktree-cache-invalidation");
            }
            if !preview_mode
                && pending_rebase_conflict.is_none()
                && pending_todo_rebase_conflict.is_none()
                && !app.rebase_continuation_pending()
                && restore_merge_conflict_resolution(
                    &mut app,
                    &repository_path,
                    repository_is_bare,
                    &mut pending_conflict_resolution,
                )
            {
                worktree_status_retry = None;
                invalidate_worktree_changes(&mut worktree_changes);
                dirty = true;
                urgent = true;
            }
        }
        if conflict_refresh_due
            && !preview_mode
            && pending_rebase_conflict.is_none()
            && pending_todo_rebase_conflict.is_none()
        {
            if refresh_rebase_session(&mut app, &repository_path, repository_is_bare) {
                dirty = true;
                urgent = true;
            }
            if app.rebase_continuation_pending() {
                pending_conflict_resolution = None;
            }
        }
        if conflict_refresh_due
            && matches!(
                reconcile_external_conflict_reporting(
                    &mut app,
                    &repository_path,
                    repository_is_bare,
                    &mut pending_conflict_resolution,
                ),
                ConflictReconcileStatus::Complete | ConflictReconcileStatus::Advanced
            )
        {
            invalidate_worktree_changes(&mut worktree_changes);
            refresh_pending = true;
            dirty = true;
            urgent = true;
        }
        if take_due(&mut history_status_deadline, Instant::now()) {
            app.deferred_history_state = None;
            let response_ids = filesystem_responses.active_reference_ids().to_vec();
            filesystem_responses.queue_frame(&response_ids, "delayed-history-status");
            dirty = true;
            urgent = true;
        }
        if repeat_deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            repeat_deadline = None;
            if app.changes_suppressed {
                app.changes_suppressed = false;
                dirty = true;
                urgent = true;
            } else {
                fill_repository.retain = false;
                fill_repository.retained = None;
            }
        }
        if let Some(result) = verification_receiver.as_ref().map(mpsc::Receiver::try_recv) {
            match result {
                Ok(results) => {
                    app.finish_signature_verification(results);
                    verification_receiver = None;
                    dirty = true;
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    bail!("signature verification worker stopped unexpectedly")
                }
            }
        }
        if let Some(progress) = background_task
            .as_ref()
            .and_then(|worker| worker.progress.as_ref())
            .map(background_progress_snapshot)
            && app.update_background_progress(progress.text, progress.completed, progress.total)
        {
            dirty = true;
        }
        let background_completion = background_task
            .as_ref()
            .and_then(|worker| match worker.receiver.try_recv() {
                Ok(result) => Some((worker.kind, result)),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(mpsc::TryRecvError::Disconnected) => Some((
                    worker.kind,
                    Err(message("background task stopped unexpectedly").raise()),
                )),
            });
        if let Some((kind, result)) = background_completion {
            background_task = None;
            let result = if kind == BackgroundTaskKind::PullRequests {
                ref_tree.pull_requests_loading = false;
                match result {
                    Ok(BackgroundCompletion::PullRequests(snapshot)) => {
                        let count = snapshot.pull_requests.len();
                        ref_tree.pull_requests_stale = false;
                        ref_tree.pull_requests = Some(snapshot);
                        pull_requests_refresh_pending = ref_tree.show_pull_requests;
                        Ok(BackgroundCompletion::Success(format!("loaded {count} open GitHub PRs")))
                    }
                    Err(err) => {
                        ref_tree.pull_requests_stale = true;
                        ref_tree.leave_error(format!("PR refresh: {err:#}"));
                        Err(err)
                    }
                    other => other,
                }
            } else {
                result
            };
            let (succeeded, force_push) = report_background_task(&mut app, result);
            pending_force_push = force_push;
            match kind {
                BackgroundTaskKind::References => refresh_pending |= succeeded,
                BackgroundTaskKind::PullRequests => {}
                BackgroundTaskKind::RemoveWorktree => {
                    let reinventory = recover_common_repository(&common_dir)
                        .or_raise(|| message("could not reopen the common repository after removing a worktree"))
                        .and_then(|repository| {
                            picker
                                .as_deref_mut()
                                .ok_or_raise(|| message("worktree removal requires the picker"))?
                                .reinventory_after_removal(&repository)
                        });
                    match reinventory {
                        Ok(_) => {
                            let picker = picker.as_deref_mut().expect("worktree removal has a picker");
                            worktree_previews = std::iter::repeat_with(|| None).take(picker.rows().len()).collect();
                            worktree_preview_queue = (0..picker.rows().len()).collect();
                            requested_worktree_preview = None;
                            active_worktree_preview = None;
                            pending_worktree_activation = None;
                            request_worktree_preview(
                                picker.selected_index(),
                                &mut requested_worktree_preview,
                                &mut worktree_preview_queue,
                            );
                        }
                        Err(err) => app.leave_error(format!("worktree inventory: {err:#}")),
                    }
                }
            }
            dirty = true;
            urgent = true;
        }
        if let Some(result) = lane_receiver.as_ref().map(mpsc::Receiver::try_recv) {
            match result {
                Ok((rows, graph, lane_time)) => {
                    let mut activated_worktree = None;
                    if let Some((index, previous_state)) = pending_worktree_activation.take() {
                        let picker = picker.as_deref_mut().expect("worktree activation has a picker");
                        if picker.selected_index() != Some(index) {
                            app.cancel_preview_refresh(previous_state);
                            picker.cancel_preview();
                            lane_receiver = None;
                            dirty = true;
                            urgent = true;
                            continue;
                        }
                        let preview = worktree_previews
                            .get(index)
                            .and_then(Clone::clone)
                            .ok_or_raise(|| message("completed worktree preview disappeared"))?;
                        let next_repository = open_repository(&preview.path, false, false)
                            .or_raise(|| message!("could not open worktree {}", preview.path.display()))
                            .and_then(|repository| {
                                let unborn = repository.workdir().is_some() && repository.head()?.is_unborn();
                                std::env::set_current_dir(&preview.path)
                                    .or_raise(|| message!("could not enter worktree {}", preview.path.display()))?;
                                Ok((repository, unborn))
                            });
                        let (mut next_repository, next_head_unborn) = match next_repository {
                            Ok(next) => next,
                            Err(err) => {
                                app.cancel_preview_refresh(previous_state);
                                picker.cancel_preview();
                                picker.set_graph_metadata(index, Err(format!("{err:#}")));
                                worktree_previews[index] = None;
                                requested_worktree_preview = None;
                                lane_receiver = None;
                                dirty = true;
                                urgent = true;
                                continue;
                            }
                        };
                        next_repository.object_cache_size(None);
                        let next_repository_path = next_repository.git_dir().to_owned();
                        let next_repository_is_bare = next_repository.workdir().is_none();
                        let next_mailmap = next_repository.open_mailmap();
                        app.configure_author_display(Some(&next_repository));
                        drop(next_repository);

                        repository_path = next_repository_path;
                        repository_is_bare = next_repository_is_bare;
                        mailmap = next_mailmap;
                        ref_snapshot = preview.refs;
                        decorations = preview.decorations;
                        worktree_head_unborn = next_head_unborn;
                        refresh_pending = false;
                        ref_tree_refresh_pending = false;
                        refresh_expand_hidden = false;
                        return_to_history_after_refresh = None;
                        history_status_deadline = None;
                        fill_repository.path.clone_from(&repository_path);
                        fill_repository.bare = repository_is_bare;
                        fill_repository.retain = false;
                        fill_repository.retained = None;
                        commit_message = None;
                        tree_changes.clear();
                        worktree_changes = None;
                        worktree_status_retry = None;
                        selection_relation = None;
                        app.selection_relation = None;
                        app.tree_changes.error = None;
                        app.worktree_changes.error = None;
                        app.set_worktree_conflicted(false);
                        app.set_worktree_changes_available(!repository_is_bare);
                        app.set_view_tips(&ref_snapshot.view_tips);
                        app.set_worktree_head_unborn(worktree_head_unborn);
                        app.set_worktree_branch(current_worktree_branch(&ref_snapshot));
                        app.set_active_branch(active_branch_name(&ref_snapshot));
                        #[cfg(feature = "blocking-network-client")]
                        app.set_fetch_remote(ref_snapshot.fetch_remote.clone());
                        app.set_worktree_head(
                            (!repository_is_bare).then(|| decoration_head(&decorations)).flatten(),
                            false,
                        );
                        refresh_rebase_session(&mut app, &repository_path, repository_is_bare);
                        restore_merge_conflict_resolution(
                            &mut app,
                            &repository_path,
                            repository_is_bare,
                            &mut pending_conflict_resolution,
                        );
                        app.set_review_roots(decoration_review_roots(&decorations));
                        line_diff_pool = None;
                        let history = history_graph
                            .as_mut()
                            .expect("worktree activation requires the cached history graph");
                        history.switch_view(
                            &ref_snapshot.view_tips,
                            if app.show_hidden {
                                &[]
                            } else {
                                &ref_snapshot.hidden_tips
                            },
                        );
                        app.set_known_descendants(history.commits_with_descendants());
                        app.set_known_merge_descendants(history.commits_with_merge_descendants());
                        app.set_auto_merges(history, &decorations, &ref_snapshot.pins);
                        ref_tree.rebuild(history, &ref_snapshot, &decorations);
                        active_worktree_preview = Some(index);
                        activated_worktree = Some(index);
                    }
                    let scan =
                        scan_change_ids(&repository_path, repository_is_bare, change_id_scan_needed(&app), &rows)
                            .unwrap_or_else(|err| {
                                tracing::warn!(error = %err, "change ID scan failed");
                                change_id::Scan::default()
                            });
                    app.finish_lane_computation(rows, graph, lane_time);
                    app.set_change_ids(scan.overrides, scan.duplicates);
                    if let Some(index) = activated_worktree
                        && let Some(picker) = picker.as_deref_mut()
                    {
                        picker.mark_previewed(index);
                        if requested_worktree_preview == Some(index) && picker.selected_index() == Some(index) {
                            requested_worktree_preview = None;
                        }
                    }
                    if let Some(history) = history_graph.as_ref() {
                        ref_tree.set_history_commits(history, app.rows.iter().map(|row| row.id));
                    }
                    if return_to_history_after_refresh.take().is_some() {
                        ref_tree.leave();
                        app.close_shortcut_groups();
                    }
                    update_hidden_branch_updates(&mut app, history_graph.as_ref(), &ref_snapshot);
                    let response_ids = filesystem_responses.active_reference_ids().to_vec();
                    filesystem_responses.phase(&response_ids, "lane-computation-completed");
                    filesystem_responses.queue_frame(&response_ids, "lane-computation-completed");
                    filesystem_responses.finish_after_frame(&response_ids, "completed");
                    history_status_deadline = None;
                    app.deferred_history_state = None;
                    selection_relation = None;
                    app.selection_relation = None;
                    lane_receiver = None;
                    dirty = true;
                    if quit_on_finish {
                        urgent = true;
                    }
                    if activated_worktree.is_some() {
                        // Resolve the new working directory before the next wait.
                        continue;
                    }
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    bail!("lane worker stopped unexpectedly")
                }
            }
        }
        if let Some(result) = worktree_metadata_receiver.as_ref().map(mpsc::Receiver::try_recv) {
            match result {
                Ok((mut graph, result)) => {
                    let picker = picker
                        .as_deref_mut()
                        .expect("metadata loading requires the worktree picker");
                    match result {
                        Ok(metadata) => {
                            for (index, result) in metadata {
                                picker.set_graph_metadata(index, result);
                            }
                        }
                        Err(err) => {
                            let message = format!("{err:#}");
                            for index in 0..picker.rows().len() {
                                picker.set_graph_metadata(index, Err(message.clone()));
                            }
                        }
                    }
                    graph.switch_view(
                        &ref_snapshot.view_tips,
                        if app.show_hidden {
                            &[]
                        } else {
                            &ref_snapshot.hidden_tips
                        },
                    );
                    history_graph = Some(graph);
                    worktree_metadata_receiver = None;
                    dirty = true;
                    urgent = true;
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    bail!("worktree metadata worker stopped unexpectedly")
                }
            }
        }
        if let Some(result) = refresh_receiver.as_ref().map(mpsc::Receiver::try_recv) {
            match result {
                Ok(HistoryRefreshResult {
                    bare,
                    kind,
                    mut graph,
                    result,
                }) => {
                    let HistoryRefresh {
                        history: result,
                        worktree,
                    } = match result {
                        Ok(result) => result,
                        Err(err) => {
                            if let RefreshKind::WorktreePreview { index, .. } = kind {
                                if let Some(picker) = picker.as_deref_mut() {
                                    picker.set_graph_metadata(index, Err(format!("{err:#}")));
                                }
                                if requested_worktree_preview == Some(index) {
                                    requested_worktree_preview = None;
                                }
                                graph.switch_view(
                                    &ref_snapshot.view_tips,
                                    if app.show_hidden {
                                        &[]
                                    } else {
                                        &ref_snapshot.hidden_tips
                                    },
                                );
                                history_graph = Some(graph);
                                refresh_receiver = None;
                                dirty = true;
                                urgent = true;
                                continue;
                            }
                            retry_after_worktree_removal(
                                Err::<(), _>(err),
                                &repository_path,
                                &common_dir,
                                bare,
                                repository_is_bare,
                            )?;
                            history_graph = Some(graph);
                            refresh_receiver = None;
                            history_status_deadline = None;
                            app.state = app.deferred_history_state.take().unwrap_or(State::Complete);
                            ref_tree_refresh_pending |= matches!(kind, RefreshKind::RefTree { .. });
                            refresh_pending = true;
                            continue;
                        }
                    };
                    tracing::info!(commit_count = result.commits.rows.len(), "history refresh completed");
                    if let RefreshKind::WorktreePreview { index, path, .. } = kind {
                        app.cache_commits(result.commits);
                        if let Some(result) = worktree
                            && let Some(picker) = picker.as_deref_mut()
                        {
                            picker.set_graph_metadata(index, result);
                        }
                        if let Some(slot) = worktree_previews.get_mut(index) {
                            *slot = Some(WorktreePreview {
                                path,
                                refs: result.refs,
                                decorations: result.decorations,
                            });
                        }
                        graph.switch_view(
                            &ref_snapshot.view_tips,
                            if app.show_hidden {
                                &[]
                            } else {
                                &ref_snapshot.hidden_tips
                            },
                        );
                        app.set_known_descendants(graph.commits_with_descendants());
                        app.set_known_merge_descendants(graph.commits_with_merge_descendants());
                        app.set_auto_merges(&graph, &decorations, &ref_snapshot.pins);
                        history_graph = Some(graph);
                        refresh_receiver = None;
                        dirty = true;
                        urgent = true;
                        continue;
                    }
                    if matches!(kind, RefreshKind::RefTree { .. }) {
                        graph.set_current_view(&ref_snapshot.view_tips);
                    }
                    app.set_known_descendants(graph.commits_with_descendants());
                    app.set_known_merge_descendants(graph.commits_with_merge_descendants());
                    app.set_auto_merges(&graph, &result.decorations, &result.refs.pins);
                    app.set_worktree_branch(
                        (!repository_is_bare)
                            .then(|| current_worktree_branch(&result.refs))
                            .flatten(),
                    );
                    app.set_active_branch(active_branch_name(&result.refs));
                    #[cfg(feature = "blocking-network-client")]
                    app.set_fetch_remote(result.refs.fetch_remote.clone());
                    app.set_review_roots(decoration_review_roots(&result.decorations));
                    ref_tree.rebuild(&graph, &result.refs, &result.decorations);
                    history_graph = Some(graph);
                    if let RefreshKind::RefTree { enter } = kind {
                        let hidden_tips = if app.show_hidden {
                            &[][..]
                        } else {
                            ref_snapshot.hidden_tips.as_slice()
                        };
                        if let Some(rows) =
                            app.start_refresh(result.commits, &ref_snapshot.view_tips, hidden_tips, false)
                        {
                            lane_receiver = Some(start_lane_worker(rows));
                        }
                        if enter {
                            command_picker.close();
                            ref_tree.toggle();
                            app.close_shortcut_groups();
                        }
                        refresh_receiver = None;
                        dirty = true;
                        continue;
                    }
                    let response_ids = filesystem_responses.active_reference_ids().to_vec();
                    filesystem_responses.phase(&response_ids, "history-refresh-completed");
                    filesystem_responses.queue_frame(&response_ids, "history-refresh-completed");
                    let decorated_successor = app
                        .selected
                        .and_then(|index| app.rows.get(index))
                        .and_then(|row| decoration_successor(row.id, &decorations, &result.decorations));
                    app.set_worktree_head(
                        (!repository_is_bare)
                            .then(|| decoration_head(&result.decorations))
                            .flatten(),
                        false,
                    );
                    if let Some(successor) = decorated_successor {
                        app.select_commit_after_refresh(successor);
                    }
                    if let Some(id) = return_to_history_after_refresh {
                        app.select_commit_after_refresh(id);
                    }
                    worktree_head_unborn = !repository_is_bare
                        && open_repository(&repository_path, false, false)
                            .and_then(|repo| Ok(repo.head()?.is_unborn()))
                            .unwrap_or(false);
                    app.set_worktree_head_unborn(worktree_head_unborn);
                    if preview_mode {
                        worktree_previews.iter_mut().for_each(|preview| *preview = None);
                        worktree_preview_queue = (0..worktree_previews.len()).collect();
                        if let Some(picker) = picker.as_deref_mut() {
                            picker.invalidate_graph_metadata();
                        }
                    }
                    decorations = result.decorations;
                    selection_relation = None;
                    app.selection_relation = None;
                    let hidden_tips = if app.show_hidden {
                        &[][..]
                    } else {
                        result.refs.hidden_tips.as_slice()
                    };
                    if let Some(rows) = app.start_refresh(result.commits, &result.refs.view_tips, hidden_tips, false) {
                        lane_receiver = Some(start_lane_worker(rows));
                    }
                    refresh_receiver = None;
                    dirty = true;
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    bail!("history refresh worker stopped unexpectedly")
                }
            }
        }
        if picker.as_ref().is_some_and(|picker| {
            picker
                .rows()
                .iter()
                .any(|row| row.head.is_none() && matches!(row.state, worktrunk::LoadState::Loading))
        }) && requested_worktree_preview.is_none()
            && worktree_metadata_receiver.is_none()
            && refresh_receiver.is_none()
            && lane_receiver.is_none()
            && history_graph.is_some()
            && matches!(app.state, State::Complete | State::Cancelled)
        {
            let paths = picker
                .as_ref()
                .expect("metadata loading requires the worktree picker")
                .rows()
                .iter()
                .map(|row| row.path.clone())
                .collect();
            worktree_metadata_receiver = Some(start_worktree_metadata(
                repository_path.clone(),
                repository_is_bare,
                paths,
                hide.clone(),
                history_graph
                    .take()
                    .expect("metadata loading requires the cached history graph"),
            ));
        }
        let mut next_worktree_preview = None;
        if preview_mode
            && refresh_receiver.is_none()
            && lane_receiver.is_none()
            && !background_task
                .as_ref()
                .is_some_and(|worker| worker.kind == BackgroundTaskKind::RemoveWorktree)
            && history_graph.is_some()
            && matches!(app.state, State::Complete | State::Cancelled)
        {
            let picker = picker.as_deref_mut().expect("preview mode has a worktree picker");
            if let Some(index) = requested_worktree_preview {
                if picker.selected_index() != Some(index)
                    || active_worktree_preview == Some(index) && !picker.preview_pending()
                {
                    clear_worktree_preview_request(
                        index,
                        worktree_previews.get(index).is_some_and(Option::is_some),
                        &mut requested_worktree_preview,
                        &mut worktree_preview_queue,
                    );
                } else {
                    next_worktree_preview = Some((index, true));
                }
            }
            if next_worktree_preview.is_none()
                && requested_worktree_preview.is_none()
                && !quit_on_finish
                && *picker_focused
                && !refresh_pending
                && !ref_tree_refresh_pending
                && pending_terminal_event.is_none()
                && !event::poll(Duration::ZERO).or_error()?
            {
                while let Some(index) = worktree_preview_queue.pop_front() {
                    if worktree_previews.get(index).is_some_and(Option::is_none) {
                        next_worktree_preview = Some((index, false));
                        break;
                    }
                }
            }
        }
        if let Some((index, activate)) = next_worktree_preview {
            worktree_preview_queue.retain(|candidate| *candidate != index);
            if activate && let Some(preview) = worktree_previews.get(index).and_then(Clone::clone) {
                let graph = history_graph
                    .as_ref()
                    .expect("worktree activation requires the cached history graph");
                let review_roots = decoration_review_roots(&preview.decorations);
                let review_root = decoration_head(&preview.decorations).and_then(|head| {
                    history::nearest_review_root(&review_roots, head, |ancestor, descendant| {
                        graph.is_ancestor(ancestor, descendant)
                    })
                    .ok()
                    .flatten()
                });
                let hidden_tips = if app.show_hidden {
                    &[][..]
                } else {
                    preview.refs.hidden_tips.as_slice()
                };
                let previous_state = app.state;
                let rows = app
                    .start_preview_refresh(
                        Vec::new().into(),
                        &preview.refs.view_tips,
                        hidden_tips,
                        true,
                        review_root,
                    )
                    .expect("worktree activation always projects cached history");
                lane_receiver = Some(start_lane_worker(rows));
                pending_worktree_activation = Some((index, previous_state));
                picker
                    .as_deref_mut()
                    .expect("preview mode has a worktree picker")
                    .begin_preview();
                dirty = true;
                urgent = true;
            } else if worktree_previews.get(index).is_some_and(Option::is_none) {
                let path = picker
                    .as_deref()
                    .and_then(|picker| picker.rows().get(index))
                    .map(|row| row.path.clone())
                    .ok_or_raise(|| message("worktree preview disappeared"))?;
                let load_metadata = picker
                    .as_deref()
                    .and_then(|picker| picker.rows().get(index))
                    .is_some_and(|row| row.head.is_none() && matches!(row.state, worktrunk::LoadState::Loading));
                refresh_receiver = Some(start_history_refresh(
                    path.clone(),
                    false,
                    Vec::new(),
                    hide.clone(),
                    false,
                    Default::default(),
                    gix::parallel::OwnShared::clone(&authors),
                    history_graph
                        .take()
                        .expect("worktree preview starts only with a cached history graph"),
                    RefreshKind::WorktreePreview {
                        index,
                        path,
                        load_metadata,
                    },
                ));
            }
        }
        if (ref_tree_refresh_pending || pull_requests_refresh_pending)
            && refresh_receiver.is_none()
            && lane_receiver.is_none()
            && history_graph.is_some()
            && matches!(app.state, State::Complete | State::Cancelled)
        {
            let enter = ref_tree_refresh_pending && !ref_tree.is_active();
            ref_tree_refresh_pending = false;
            pull_requests_refresh_pending = false;
            let expand = if ref_tree.show_pull_requests {
                ref_tree
                    .pull_requests
                    .as_ref()
                    .map(|snapshot| snapshot.commit_ids().collect())
                    .unwrap_or_default()
            } else {
                Default::default()
            };
            refresh_receiver = Some(start_history_refresh(
                repository_path.clone(),
                repository_is_bare,
                revisions.clone(),
                if app.show_hidden { Vec::new() } else { hide.clone() },
                true,
                expand,
                gix::parallel::OwnShared::clone(&authors),
                history_graph
                    .take()
                    .expect("ref-tree refresh starts only with a cached history graph"),
                RefreshKind::RefTree { enter },
            ));
            app.deferred_history_state = Some(app.state);
            app.state = State::Loading;
        }
        if refresh_pending
            && refresh_receiver.is_none()
            && lane_receiver.is_none()
            && history_graph.is_some()
            && matches!(app.state, State::Complete | State::Cancelled)
        {
            let refresh_started = Instant::now();
            let response_ids = filesystem_responses.begin_reference_refresh();
            let repository = match open_repository(&repository_path, repository_is_bare, true) {
                Ok(repository) => repository,
                Err(_err) if !repository_is_bare && worktree_repository_is_gone(&repository_path, &common_dir) => {
                    continue;
                }
                Err(err) => {
                    return Err(err).or_raise(|| message("could not inspect changed references"));
                }
            };
            match open_repository(&repository_path, repository_is_bare, false) {
                Ok(configured_repository) => {
                    app.configure_author_display(Some(&configured_repository));
                }
                Err(err) => {
                    tracing::warn!(error = %err, "could not refresh configured author display");
                    app.configure_author_display(None);
                }
            }
            let Some(next) = retry_after_worktree_removal(
                history::snapshot(&repository, &revisions, &hide, false),
                &repository_path,
                &common_dir,
                repository_is_bare,
                repository_is_bare,
            )?
            else {
                continue;
            };
            let hidden_changed = next.hidden != ref_snapshot.hidden;
            let worktree_tips_changed = ref_tree.is_active() && next.worktrees != ref_snapshot.worktrees;
            let tips_changed = next.view != ref_snapshot.view || hidden_changed || worktree_tips_changed;
            tracing::debug!(
                ?response_ids,
                tips_changed,
                hidden_changed,
                "compared reference snapshot"
            );
            if app.tree_selection_active() && next != ref_snapshot {
                app.cancel_tree_selection();
                tree_selection_refs = None;
                app.leave_attention("tree selection cancelled: references changed");
            }
            app.configure_hidden_filter(!next.hidden_tips.is_empty());
            ref_snapshot = next;
            app.set_worktree_branch(current_worktree_branch(&ref_snapshot));
            app.set_active_branch(active_branch_name(&ref_snapshot));
            #[cfg(feature = "blocking-network-client")]
            app.set_fetch_remote(ref_snapshot.fetch_remote.clone());
            refresh_pending = false;
            let hidden = if app.show_hidden { Vec::new() } else { hide.clone() };
            let expand = if refresh_expand_hidden || hidden_changed {
                app.hidden_ids()
            } else {
                Default::default()
            };
            refresh_receiver = Some(start_history_refresh(
                repository_path.clone(),
                repository_is_bare,
                revisions.clone(),
                hidden,
                ref_tree.is_active(),
                expand,
                gix::parallel::OwnShared::clone(&authors),
                history_graph
                    .take()
                    .expect("refresh starts only with a cached history graph"),
                RefreshKind::History,
            ));
            refresh_expand_hidden = false;
            app.deferred_history_state = Some(app.state);
            history_status_deadline = Some(refresh_started + HISTORY_STATUS_DELAY);
            app.state = State::Loading;
            filesystem_responses.phase(&response_ids, "history-refresh-started");
            tracing::info!(?response_ids, "started history refresh");
        }
        // A conflict discovered on refresh can reopen the changes panes without a key action.
        sync_line_diff_pool(
            &mut line_diff_pool,
            app.changes_mode.is_some(),
            &repository_path,
            repository_is_bare,
            line_diff_parallelism,
        );
        if previous_changes_mode != app.changes_mode {
            let enabled = worktree_watcher_needed(repository_is_bare, app.changes_mode);
            sync_worktree_monitor(&mut repository_monitor, enabled, false, || {
                open_repository(&repository_path, repository_is_bare, false)
            })?;
            if enabled {
                worktree_status_retry = None;
                invalidate_worktree_changes(&mut worktree_changes);
            } else if previous_changes_mode == Some(ChangesMode::Both) {
                filesystem_responses.cancel_pending_worktree("watcher-disabled");
            }
            previous_changes_mode = app.changes_mode;
        }
        // Menu edits leave the background's draw deadline intact so streaming updates cannot starve.
        if std::mem::take(&mut menu_dirty)
            && (dirty
                || urgent
                || !redraw_menu(
                    terminal,
                    menu_background.as_ref(),
                    &mut app,
                    &mut command_picker,
                    &decorations,
                    &ref_tree,
                )
                .or_raise(|| message("could not redraw menu"))?)
        {
            dirty = true;
            urgent = true;
        }
        if urgent {
            let drawn = draw(
                terminal,
                &mut app,
                &mut command_picker,
                &mut menu_background,
                &decorations,
                &mailmap,
                &authors,
                &mut fill_repository,
                &mut commit_message,
                &mut tree_changes,
                &mut worktree_changes,
                &mut repository_monitor,
                &mut worktree_status_retry,
                &mut history_graph,
                &mut selection_relation,
                &mut line_diff_pool,
                focused,
                &mut ref_tree,
                &mut filesystem_responses,
                picker.as_deref_mut(),
                *picker_focused,
            );
            if retry_after_worktree_removal(
                drawn,
                &repository_path,
                &common_dir,
                repository_is_bare,
                repository_is_bare,
            )?
            .is_none()
            {
                continue;
            }
            last_draw = Instant::now();
            dirty = false;
            urgent = false;
            if repeat_deadline.is_none() {
                fill_repository.retain = false;
                fill_repository.retained = None;
            }
            if quit_on_finish
                && quit_inputs.is_empty()
                && matches!(app.state, State::Complete)
                && lane_receiver.is_none()
                && refresh_receiver.is_none()
                && worktree_metadata_receiver.is_none()
                && picker.as_ref().is_none_or(|picker| !picker.is_loading())
                && background_task.is_none()
                && pending_force_push.is_none()
            {
                return Ok(EventLoopExit::Quit(app.lane_time));
            }
            continue;
        }
        let mut events = 0;
        while !history_finished && events < EVENT_BATCH_SIZE {
            let message = match receiver.try_recv() {
                Ok(message) => message,
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    bail!("history worker stopped unexpectedly")
                }
            };
            events += 1;
            dirty = true;
            let Some(message) = retry_after_worktree_removal(
                message,
                &repository_path,
                &common_dir,
                initial_history_is_bare,
                repository_is_bare,
            )?
            else {
                history_finished = true;
                lane_receiver = None;
                let graph = HistoryGraph::default();
                ref_tree.set_history_commits(&graph, []);
                history_graph = Some(graph);
                app.deferred_history_state = None;
                app.state = State::Complete;
                refresh_pending = true;
                break;
            };
            match message {
                Event::Decorations(value) => {
                    app.set_worktree_head((!repository_is_bare).then(|| decoration_head(&value)).flatten(), true);
                    app.set_review_roots(decoration_review_roots(&value));
                    decorations = value;
                }
                Event::Commits(rows) => app.extend_commits(rows),
                Event::HiddenCommits(rows) => app.extend_hidden_commits(rows),
                Event::VisibleComplete => {
                    if let Some(rows) = app.start_lane_computation() {
                        lane_receiver = Some(start_lane_worker(rows));
                    }
                }
                Event::Complete(graph) => {
                    history_finished = true;
                    app.set_known_descendants(graph.commits_with_descendants());
                    app.set_known_merge_descendants(graph.commits_with_merge_descendants());
                    app.set_auto_merges(&graph, &decorations, &ref_snapshot.pins);
                    ref_tree.rebuild(&graph, &ref_snapshot, &decorations);
                    ref_tree.set_history_commits(&graph, app.rows.iter().map(|row| row.id));
                    history_graph = Some(graph);
                    update_hidden_branch_updates(&mut app, history_graph.as_ref(), &ref_snapshot);
                    selection_relation = None;
                    app.selection_relation = None;
                }
                Event::Cancelled => {
                    history_finished = true;
                    drop(app.update(Action::Cancelled));
                }
            }
        }
        // A refresh worker can own the graph while the previous history is still displayed.
        if export_remote_branch_ci
            && (!app.show_forge_ci || history_graph.is_some() || emitted_remote_branch_ci.is_none())
        {
            let status = forge_monitor.remote_branch_ci(&app.forge_ci, |tip| {
                app.show_forge_ci
                    && history_graph
                        .as_ref()
                        .is_some_and(|graph| ref_tree.contains_history_commit(graph, tip))
            });
            emit_remote_branch_ci(terminal.backend_mut(), &mut emitted_remote_branch_ci, status)
                .or_raise(|| message("could not publish remote branch CI to the terminal"))?;
        }
        let streaming = matches!(app.state, State::Loading | State::Cancelling | State::Computing)
            || refresh_receiver.is_some()
            || worktree_metadata_receiver.is_some()
            || verification_receiver.is_some()
            || repeat_deadline.is_some();
        if should_draw(dirty, streaming, last_draw.elapsed()) {
            let drawn = draw(
                terminal,
                &mut app,
                &mut command_picker,
                &mut menu_background,
                &decorations,
                &mailmap,
                &authors,
                &mut fill_repository,
                &mut commit_message,
                &mut tree_changes,
                &mut worktree_changes,
                &mut repository_monitor,
                &mut worktree_status_retry,
                &mut history_graph,
                &mut selection_relation,
                &mut line_diff_pool,
                focused,
                &mut ref_tree,
                &mut filesystem_responses,
                picker.as_deref_mut(),
                *picker_focused,
            );
            if retry_after_worktree_removal(
                drawn,
                &repository_path,
                &common_dir,
                repository_is_bare,
                repository_is_bare,
            )?
            .is_none()
            {
                continue;
            }
            last_draw = Instant::now();
            dirty = false;
        }
        let prefix_enabled = (enhanced_keyboard || cfg!(windows))
            && prefix_input_available(
                &app,
                focused,
                command_picker.is_open()
                    || ref_tree.is_active() && ref_tree.topological_navigation_active()
                    || picker.is_some() && worktrunk_owns_input(&app, *picker_focused, focused)
                    || pending_force_push.is_some()
                    || pending_rebase_conflict.is_some()
                    || pending_todo_rebase_conflict.is_some()
                    || app.rebase_continuation_pending()
                    || pending_conflict_resolution.is_some(),
            );
        let prefix_changed = if prefix_enabled {
            // Read queued releases and shortcuts before promoting: drawing may have crossed the deadline.
            prefix_input.timeout(Instant::now()) == Some(Duration::ZERO)
                && pending_terminal_event.is_none()
                && !event::poll(Duration::ZERO).or_error()?
                && prefix_input.promote(&mut app, Instant::now())
        } else {
            prefix_input.cancel(&mut app)
        };
        if prefix_changed {
            dirty = true;
            urgent = true;
            continue;
        }
        let repeat_timeout = repeat_deadline.map(|deadline| deadline.saturating_duration_since(Instant::now()));
        let status_visible = worktree_status_visible(&app, ref_tree.is_active());
        let watcher_timeout = (!reactive_wait)
            .then(|| {
                repository_monitor.as_ref().and_then(|monitor| {
                    worktree_monitor_timeout(monitor, status_visible, worktree_status_retry, Instant::now())
                })
            })
            .flatten();
        let history_status_timeout =
            history_status_deadline.map(|deadline| deadline.saturating_duration_since(Instant::now()));
        let line_diff_timeout = line_diff_pool
            .as_ref()
            .and_then(|pool| pool.idle_timeout(Instant::now()));
        let background_task_timeout = background_task.as_ref().map(|_| REF_EVENT_INTERVAL);
        let picker_timeout = picker
            .as_ref()
            .is_some_and(|picker| picker.is_loading())
            .then_some(FRAME_INTERVAL);
        let wake_after = [
            prefix_input.timeout(Instant::now()),
            repeat_timeout,
            watcher_timeout,
            worktree_status_retry
                .filter(|_| worktree_status_visible(&app, ref_tree.is_active()))
                .map(|deadline| deadline.saturating_duration_since(Instant::now())),
            history_status_timeout,
            line_diff_timeout,
            background_task_timeout,
            forge_monitor.timeout(Instant::now(), forge_focused),
            picker_timeout,
        ]
        .into_iter()
        .flatten()
        .min();
        let (terminal_event, diagnostic_input) = match pending_terminal_event.take() {
            Some(event) => (Some(event), false),
            None => match next_diagnostic_input(
                &mut quit_inputs,
                app.state,
                lane_receiver.is_some()
                    || refresh_receiver.is_some()
                    || worktree_metadata_receiver.is_some()
                    || requested_worktree_preview.is_some(),
            ) {
                Some(key) => (Some(TerminalEvent::Key(key)), true),
                None => {
                    let timeout = poll_timeout(streaming, events, dirty, last_draw.elapsed(), wake_after);
                    #[cfg(unix)]
                    if let Some(wait) = terminal_wait.as_mut() {
                        wait.watch_cwd(cwd.as_deref().filter(|_| !repository_is_bare));
                        pending_terminal_event = wait
                            .wait(
                                repository_monitor.as_ref(),
                                status_visible && worktree_status_retry.is_none() && !streaming,
                                timeout,
                            )
                            .or_error()?;
                        continue;
                    }
                    let event = match timeout {
                        Some(timeout) if event::poll(timeout.min(REF_EVENT_INTERVAL)).or_error()? => {
                            read_terminal_event().or_error()?
                        }
                        Some(_) => None,
                        None => read_terminal_event().or_error()?,
                    };
                    (event, false)
                }
            },
        };
        let Some(terminal_event) = terminal_event else {
            continue;
        };
        match &terminal_event {
            TerminalEvent::Mouse(mouse) => mouse_position = Some(Position::new(mouse.column, mouse.row)),
            TerminalEvent::FocusLost => {
                mouse_position = None;
                focused = false;
            }
            TerminalEvent::FocusGained => {
                mouse_position = None;
                focused = true;
                forge_monitor.sync_on_focus(Instant::now());
            }
            _ => {}
        }
        let modifiers_enabled =
            (enhanced_keyboard || !matches!(terminal_event, TerminalEvent::Key(_))) && !diagnostic_input && focused;
        let preview = held_shift.update(&terminal_event, modifiers_enabled);
        let hover = held_alt.update(&terminal_event, modifiers_enabled);
        if app.topological_preview != preview {
            app.topological_preview = preview;
            dirty = true;
            urgent = true;
        }
        let hover_position = mouse_position.filter(|_| {
            focused
                && !diagnostic_input
                && !command_picker.is_open()
                && !app.auto_merge_picker.is_open()
                && !*picker_focused
        });
        let hover_changed = if ref_tree.is_active() {
            app.update_graph_hover(None, false);
            ref_tree.update_hover(hover_position, hover)
        } else {
            ref_tree.update_hover(None, false);
            app.update_graph_hover(hover_position, hover)
        };
        if hover_changed {
            dirty = true;
            urgent = true;
        }
        if enhanced_keyboard
            && matches!(
                terminal_event,
                TerminalEvent::Key(KeyEvent {
                    code: KeyCode::Modifier(
                        ModifierKeyCode::LeftShift
                            | ModifierKeyCode::RightShift
                            | ModifierKeyCode::LeftAlt
                            | ModifierKeyCode::RightAlt
                    ),
                    ..
                })
            )
        {
            continue;
        }
        let held_prefix = app.held_prefix_group();
        let prefix_outcome = if ref_tree.is_active() {
            prefix_input.handle_with(
                &terminal_event,
                &mut app,
                Instant::now(),
                prefix_enabled && !diagnostic_input,
                &[
                    command_menu::CommandGroup::Actions,
                    command_menu::CommandGroup::View,
                    command_menu::CommandGroup::Information,
                    command_menu::CommandGroup::Viewport,
                ],
                |key, app| ref_tree.action(key, app),
            )
        } else {
            prefix_input.handle(
                &terminal_event,
                &mut app,
                Instant::now(),
                prefix_enabled && !diagnostic_input,
            )
        };
        if held_prefix != app.held_prefix_group() {
            dirty = true;
            urgent = true;
        }
        let prefix_action = match prefix_outcome {
            prefix_input::Outcome::Pass => None,
            prefix_input::Outcome::Handled => {
                dirty = true;
                urgent = true;
                continue;
            }
            prefix_input::Outcome::Submit(command_id) => {
                let commands = view_commands(&app, &decorations, &ref_tree);
                let Some(command) = commands.into_iter().find(|command| command.id == command_id) else {
                    dirty = true;
                    urgent = true;
                    continue;
                };
                Some(command.action)
            }
            prefix_input::Outcome::Action(action) => Some(action),
        };
        if cancel_undo_redo_on_input(&terminal_event, &mut app) {
            dirty = true;
            urgent = true;
        }
        if pending_force_push.is_some()
            && let Some(input) = push_retry_input(&terminal_event)
        {
            match input {
                PushRetryInput::Retry => {
                    let request = pending_force_push
                        .take()
                        .expect("a force-push retry was checked before accepting it");
                    app.clear_notice();
                    app.start_background_task(format!(
                        "pushing {} to {} with force-with-lease…",
                        request.branch, request.remote
                    ));
                    background_task = Some(start_push_worker(request));
                }
                PushRetryInput::Cancel => {
                    pending_force_push = None;
                    app.clear_notice();
                }
                PushRetryInput::Ignore => continue,
            }
            dirty = true;
            urgent = true;
            continue;
        }
        if pending_rebase_conflict.is_none()
            && pending_todo_rebase_conflict.is_none()
            && matches!(&terminal_event, TerminalEvent::FocusGained)
        {
            dirty |= refresh_rebase_session(&mut app, &repository_path, repository_is_bare);
            if app.rebase_continuation_pending() {
                pending_conflict_resolution = None;
            }
        }
        if picker.is_some() && worktrunk_owns_input(&app, *picker_focused, focused) {
            let input = match &terminal_event {
                TerminalEvent::Key(key) => {
                    let picker = picker.as_ref().expect("picker presence was checked");
                    let list_rows = worktrunk::areas(terminal.get_frame().area(), picker.display_row_count())[0]
                        .height
                        .saturating_sub(2)
                        .into();
                    if picker.search_is_open() {
                        worktrunk_search_input(*key, list_rows)
                    } else {
                        worktrunk_input(
                            *key,
                            picker.selected_index().unwrap_or_default(),
                            picker.rows().len(),
                            list_rows,
                        )
                    }
                }
                TerminalEvent::Paste(text) if picker.as_ref().is_some_and(|picker| picker.search_is_open()) => {
                    Some(WorktrunkInput::Search(worktrunk::SearchInput::Paste(text.clone())))
                }
                TerminalEvent::FocusLost | TerminalEvent::FocusGained | TerminalEvent::Resize(_, _) => None,
                TerminalEvent::Mouse(_) | TerminalEvent::Paste(_) => {
                    dirty = true;
                    urgent = true;
                    continue;
                }
            };
            let input = if diagnostic_input {
                diagnostic_worktrunk_input(input)
            } else {
                input
            };
            let disarm_only = armed_worktree_removal.is_some()
                && matches!(input.as_ref(), Some(WorktrunkInput::Cancel { force: false }))
                && matches!(&terminal_event, TerminalEvent::Key(KeyEvent { code: KeyCode::Esc, .. }));
            let disarmed_removal =
                armed_worktree_removal.is_some() && disarms_worktree_removal(input.as_ref(), &terminal_event);
            if disarmed_removal {
                armed_worktree_removal = None;
                app.clear_notice();
                dirty = true;
                urgent = true;
            }
            if let Some(input) = input {
                if pending_rebase_conflict.is_none() && pending_todo_rebase_conflict.is_none() {
                    dirty |= refresh_rebase_session(&mut app, &repository_path, repository_is_bare);
                }
                let switching_blocked = background_task.is_some()
                    || pending_rebase_conflict.is_some()
                    || pending_todo_rebase_conflict.is_some()
                    || app.rebase_continuation_pending()
                    || pending_conflict_resolution.is_some()
                    || app.has_rebase_conflict();
                let picker = picker.as_deref_mut().expect("picker presence was checked");
                match input {
                    WorktrunkInput::Cancel { .. }
                        if background_task.as_ref().is_some_and(|worker| worker.kind.blocks_exit()) =>
                    {
                        app.leave_attention("worktree removal is still running; wait for it to finish");
                    }
                    WorktrunkInput::Cancel { force: false } if disarm_only => {}
                    WorktrunkInput::Cancel { force } if force || background_task.is_none() => {
                        cancel_history();
                        return Ok(EventLoopExit::Quit(None));
                    }
                    WorktrunkInput::Cancel { .. } => {
                        app.leave_attention("background task is still running; use Ctrl-C to quit");
                    }
                    WorktrunkInput::CancelSearch => {
                        if switching_blocked && picker.cancel_search_needs_rebind() {
                            app.leave_attention("finish the background task or conflict before switching worktrees");
                        } else if picker.cancel_search().is_some() {
                            request_worktree_preview(
                                picker.selected_index(),
                                &mut requested_worktree_preview,
                                &mut worktree_preview_queue,
                            );
                        }
                    }
                    WorktrunkInput::FocusHistory
                        if picker.preview_pending()
                            || refresh_receiver.is_some()
                            || worktree_metadata_receiver.is_some() =>
                    {
                        app.leave_attention("wait for the selected worktree preview to finish loading");
                    }
                    WorktrunkInput::FocusHistory => *picker_focused = false,
                    WorktrunkInput::Refresh
                        if worktrunk_refresh_blocked(
                            switching_blocked,
                            refresh_receiver.is_some(),
                            worktree_metadata_receiver.is_some(),
                            lane_receiver.is_some(),
                        ) =>
                    {
                        app.leave_attention("wait for the current task to finish before refreshing worktrees");
                    }
                    WorktrunkInput::Refresh => {
                        picker.refresh();
                        active_worktree_preview = None;
                        pending_worktree_activation = None;
                        worktree_previews.iter_mut().for_each(|preview| *preview = None);
                        worktree_preview_queue = (0..picker.rows().len()).collect();
                        request_worktree_preview(
                            picker.selected_index(),
                            &mut requested_worktree_preview,
                            &mut worktree_preview_queue,
                        );
                    }
                    WorktrunkInput::Remove(_) if switching_blocked => {
                        app.leave_attention("finish the background task or conflict before removing a worktree");
                    }
                    WorktrunkInput::Remove(_)
                        if picker.preview_pending()
                            || refresh_receiver.is_some()
                            || worktree_metadata_receiver.is_some()
                            || lane_receiver.is_some() =>
                    {
                        app.leave_attention("wait for the selected worktree preview to finish loading");
                    }
                    WorktrunkInput::Remove(force) => {
                        let row = picker
                            .selected()
                            .ok_or_raise(|| message("worktree selection disappeared"))?;
                        if let Some(message) = row.removal_blocker() {
                            app.leave_attention(message);
                        } else {
                            let path = row.path.clone();
                            let label = row.label.clone();
                            if !confirm_worktree_removal(&mut armed_worktree_removal, &path, force) {
                                app.leave_attention(match force {
                                    gix::worktree::remove::Force::Never => {
                                        format!("press d again to remove {label}")
                                    }
                                    gix::worktree::remove::Force::DiscardChanges => {
                                        format!("press D again to remove {label} and discard changes")
                                    }
                                    gix::worktree::remove::Force::OverrideLock => {
                                        unreachable!("the picker never overrides worktree locks")
                                    }
                                });
                            } else {
                                picker.suspend_workers_for_removal();
                                let common_repository = recover_common_repository(&common_dir)
                                    .or_raise(|| message("could not leave the worktree before removing it"))?;
                                mailmap = common_repository.open_mailmap();
                                app.configure_author_display(Some(&common_repository));
                                repository_path.clone_from(&common_dir);
                                repository_is_bare = true;
                                fill_repository.path.clone_from(&common_dir);
                                fill_repository.bare = true;
                                fill_repository.retain = false;
                                fill_repository.retained = None;
                                line_diff_pool = None;
                                worktree_changes = None;
                                worktree_status_retry = None;
                                app.set_worktree_changes_available(false);
                                app.set_worktree_head_unborn(false);
                                app.set_worktree_head(None, false);
                                app.set_worktree_branch(None);
                                app.set_active_branch(None);
                                #[cfg(feature = "blocking-network-client")]
                                app.set_fetch_remote(
                                    common_repository.remote_default_name(gix::remote::Direction::Fetch),
                                );
                                drop(common_repository);
                                picker.begin_preview();
                                requested_worktree_preview = None;
                                worktree_preview_queue.clear();
                                active_worktree_preview = None;
                                filesystem_responses.cancel_pending_worktree("worktree-removal");
                                app.clear_notice();
                                app.start_background_task(format!("removing {label}…"));
                                background_task =
                                    Some(start_remove_worktree_worker(common_dir.clone(), path, label, force));
                            }
                        }
                    }
                    WorktrunkInput::Search(input) => {
                        picker.edit_search(input);
                        if picker.search_selection_needs_preview() {
                            if switching_blocked {
                                app.leave_attention(
                                    "finish the background task or conflict before switching worktrees",
                                );
                            } else if picker.preview_search_selection().is_some() {
                                request_worktree_preview(
                                    picker.selected_index(),
                                    &mut requested_worktree_preview,
                                    &mut worktree_preview_queue,
                                );
                            }
                        }
                    }
                    WorktrunkInput::StartSearch => picker.open_search(),
                    WorktrunkInput::Select(index) => {
                        if picker.selected_index() != Some(index) {
                            if switching_blocked {
                                app.leave_attention(
                                    "finish the background task or conflict before switching worktrees",
                                );
                            } else {
                                picker.select(index);
                                request_worktree_preview(
                                    picker.selected_index(),
                                    &mut requested_worktree_preview,
                                    &mut worktree_preview_queue,
                                );
                            }
                        }
                    }
                    WorktrunkInput::SubmitSearch if switching_blocked => {
                        app.leave_attention("finish the background task or conflict before switching worktrees");
                    }
                    WorktrunkInput::SubmitSearch => {
                        let Some(path) = picker.submit_search() else {
                            app.leave_attention("no worktree matches the search");
                            dirty = true;
                            urgent = true;
                            continue;
                        };
                        cancel_history();
                        return Ok(EventLoopExit::Promote(path));
                    }
                    WorktrunkInput::Promote if switching_blocked => {
                        app.leave_attention("finish the background task or conflict before switching worktrees");
                    }
                    WorktrunkInput::Promote => {
                        let path = picker
                            .selected_path()
                            .ok_or_raise(|| message("worktree selection disappeared"))?
                            .to_owned();
                        cancel_history();
                        return Ok(EventLoopExit::Promote(path));
                    }
                }
                dirty = true;
                urgent = true;
                continue;
            }
            if matches!(&terminal_event, TerminalEvent::Key(_)) {
                continue;
            }
        }
        if swallow_command_menu_key_event(&terminal_event, &mut command_picker_key) {
            continue;
        }
        if picker.is_some()
            && !*picker_focused
            && app.worktrunk_history_root()
            && pending_rebase_conflict.is_none()
            && pending_todo_rebase_conflict.is_none()
            && !app.rebase_continuation_pending()
            && pending_conflict_resolution.is_none()
            && !ref_tree.is_active()
            && !command_picker.is_open()
            && matches!(
                &terminal_event,
                TerminalEvent::Key(KeyEvent {
                    code: KeyCode::Esc,
                    kind: KeyEventKind::Press,
                    ..
                })
            )
        {
            *picker_focused = true;
            dirty = true;
            urgent = true;
            continue;
        }
        if focused
            && !diagnostic_input
            && !app.entry_selection_active()
            && !app.topological_navigation_active()
            && !app.auto_merge_picker.is_open()
            && opens_command_menu(&terminal_event, command_picker.is_open(), ref_tree.is_active())
        {
            let commands = command_menu::commands(&app, &decorations, app.has_verifiable_signatures());
            command_picker.open(&command_picker_items(&commands));
            app.close_shortcut_groups();
            dirty = true;
            urgent = true;
            continue;
        }
        let mut prefix_action = if ref_tree.is_active() && command_picker.is_open() {
            let input = command_menu_input(&terminal_event, &mut command_picker, &ref_tree.commands(&app));
            if !command_picker.is_open()
                && let TerminalEvent::Key(key) = &terminal_event
            {
                command_picker_key = Some(key.code);
            }
            match input {
                CommandMenuInput::Submit(action) => Some(action),
                CommandMenuInput::Handled => {
                    menu_dirty = true;
                    continue;
                }
                CommandMenuInput::Pass => prefix_action,
            }
        } else {
            prefix_action
        };
        if ref_tree.is_active() && (!command_picker.is_open() || prefix_action.is_some()) {
            let force_quit = matches!(
                &terminal_event,
                TerminalEvent::Key(KeyEvent {
                    code: KeyCode::Char('c'),
                    modifiers,
                    ..
                }) if modifiers.contains(KeyModifiers::CONTROL)
            );
            if matches!(
                &terminal_event,
                TerminalEvent::Key(KeyEvent {
                    kind: KeyEventKind::Press | KeyEventKind::Repeat,
                    ..
                }) | TerminalEvent::Mouse(_)
            ) {
                app.dismiss_undo_position();
            }
            let tree_input = if let Some(action) = prefix_action.clone() {
                Some(ref_tree.handle_action(action, &mut app))
            } else {
                match &terminal_event {
                    TerminalEvent::Key(key) if key.kind != KeyEventKind::Release => {
                        Some(ref_tree.handle_key(*key, &mut app))
                    }
                    _ => None,
                }
            };
            match tree_input {
                Some(input) => match input {
                    ref_tree::Input::ForgeSync => prefix_action = Some(Action::ForgeSync),
                    ref_tree::Input::PullRequests { refresh } => {
                        if ref_tree.show_pull_requests && !refresh {
                            ref_tree.show_pull_requests = false;
                            if let Some(graph) = &history_graph {
                                ref_tree.rebuild(graph, &ref_snapshot, &decorations);
                            }
                        } else if background_task.is_some()
                            || refresh_receiver.is_some()
                            || !matches!(app.state, State::Complete | State::Cancelled)
                        {
                            ref_tree.leave_attention("wait for the current task before refreshing PRs");
                        } else {
                            let prepared =
                                open_repository(&repository_path, repository_is_bare, false).and_then(|repo| {
                                    let github = if refresh {
                                        ref_tree
                                            .github_repository
                                            .clone()
                                            .ok_or_raise(|| message("no GitHub repository is selected"))?
                                    } else {
                                        github::repository(&repo)?
                                    };
                                    let cache = if refresh {
                                        Ok(ref_tree.pull_requests.clone())
                                    } else {
                                        github::Snapshot::load(&repo, &github)
                                    };
                                    Ok((github, cache))
                                });
                            match prepared {
                                Ok((github, cache)) => {
                                    ref_tree.show_pull_requests = true;
                                    ref_tree.github_repository = Some(github.clone());
                                    match cache {
                                        Ok(Some(snapshot)) => ref_tree.pull_requests = Some(snapshot),
                                        Ok(None) => ref_tree.pull_requests = None,
                                        Err(err) => {
                                            ref_tree.pull_requests = None;
                                            ref_tree
                                                .leave_attention(format!("PR cache: {err:#}; fetching a fresh copy"));
                                        }
                                    }
                                    ref_tree.pull_requests_loading = true;
                                    ref_tree.pull_requests_stale = true;
                                    if let Some(graph) = &history_graph {
                                        ref_tree.rebuild(graph, &ref_snapshot, &decorations);
                                    }
                                    pull_requests_refresh_pending = ref_tree.pull_requests.is_some();
                                    app.start_background_task(format!("loading PRs from {}…", github.full_name));
                                    background_task = Some(start_pull_requests_worker(
                                        repository_path.clone(),
                                        repository_is_bare,
                                        github,
                                    ));
                                }
                                Err(err) => ref_tree.leave_error(format!("PRs: {err:#}")),
                            }
                        }
                        dirty = true;
                        urgent = true;
                        continue;
                    }
                    ref_tree::Input::OpenCommandMenu(names) => {
                        if !names.is_empty() {
                            match open_repository(&repository_path, repository_is_bare, false) {
                                Ok(repository) => ref_tree
                                    .set_remote_deletions(ref_tree::resolve_remote_deletions(&repository, names)),
                                Err(err) => ref_tree.leave_error(format!("remote actions: {err:#}")),
                            }
                        }
                        command_picker.open(&command_picker_items(&ref_tree.commands(&app)));
                        dirty = true;
                        urgent = true;
                        continue;
                    }
                    ref_tree::Input::PinReferences { .. }
                    | ref_tree::Input::ResolveRemoteReferences(_)
                    | ref_tree::Input::DeleteLocalBranches { .. }
                    | ref_tree::Input::DeleteRemoteReferences { .. }
                        if {
                            pending_rebase_conflict.is_some() || pending_todo_rebase_conflict.is_some() || {
                                dirty |= refresh_rebase_session(&mut app, &repository_path, repository_is_bare);
                                app.rebase_continuation_pending()
                            }
                        } =>
                    {
                        ref_tree.leave_attention("a rebase is paused; continue or stop it before changing references");
                        dirty = true;
                        urgent = true;
                        continue;
                    }
                    ref_tree::Input::Handled => {
                        dirty = true;
                        urgent = true;
                        continue;
                    }
                    ref_tree::Input::PinReferences { id, kinds } => {
                        let selected_prs = ref_tree.selected_pull_requests();
                        let result = open_repository(&repository_path, repository_is_bare, false)
                            .or_raise(|| message("could not open repository to pin ref-tree references"))
                            .and_then(|mut repository| {
                                let mut pins = Vec::new();
                                let mut changes = Vec::new();
                                if let Some(snapshot) = &ref_tree.pull_requests {
                                    let ssh = ref_tree.github_repository.as_ref().is_some_and(|repo| repo.ssh);
                                    for pr in &selected_prs {
                                        let (pin, edits) = github::pin(&repository, snapshot, pr, ssh)?;
                                        pins.push(pin);
                                        changes.extend(edits);
                                        repository.reload()?;
                                    }
                                }
                                let (ordinary, edits) = ref_tree::pin_references_reporting(&repository, id, &kinds)?;
                                pins.extend(ordinary);
                                changes.extend(edits);
                                Ok((pins, changes))
                            });
                        match result {
                            Ok((pins, changes)) if !pins.is_empty() => {
                                app.select_commit_after_refresh(pins[0].id);
                                return_to_history_after_refresh = Some(pins[0].id);
                                leave_recorded_success(
                                    &mut app,
                                    &repository_path,
                                    repository_is_bare,
                                    "pin references",
                                    &changes,
                                    if pins.len() == 1 {
                                        "pinned selected reference".into()
                                    } else {
                                        format!("pinned {} selected references", pins.len())
                                    },
                                );
                                refresh_pending = true;
                                refresh_expand_hidden = true;
                            }
                            Ok(_) => {
                                ref_tree.leave_attention("selected references changed before they could be pinned");
                            }
                            Err(err) => ref_tree.leave_error(format!("pin selected references: {err:#}")),
                        }
                        dirty = true;
                        urgent = true;
                        continue;
                    }
                    ref_tree::Input::ResolveRemoteReferences(names) => {
                        match open_repository(&repository_path, repository_is_bare, false) {
                            Ok(repository) => {
                                ref_tree.set_remote_deletions(ref_tree::resolve_remote_deletions(&repository, names));
                            }
                            Err(err) => ref_tree.leave_error(format!("remote edit: {err:#}")),
                        }
                        dirty = true;
                        urgent = true;
                        continue;
                    }
                    ref_tree::Input::DeleteLocalBranches { names, fallback } => {
                        let label = {
                            let names = names
                                .iter()
                                .map(|name| name.shorten().to_str_lossy().into_owned())
                                .collect::<Vec<_>>();
                            if names.len() == 1 {
                                format!("branch {}", names[0])
                            } else {
                                format!("branches {}", names.join(", "))
                            }
                        };
                        let mut deleted = false;
                        match open_repository(&repository_path, repository_is_bare, false) {
                            Ok(mut repository) => {
                                let before = names
                                    .iter()
                                    .map(|name| {
                                        edit::undo::state(&repository, name.as_ref()).map(|state| (name.clone(), state))
                                    })
                                    .collect::<Result<Vec<_>>>();
                                let result = repository.delete_local_branches(names);
                                let changed = result.is_ok()
                                    || result.as_ref().is_err_and(|err| {
                                        err.downcast_any_ref::<gix::repository::branch::delete::CleanupError>()
                                            .is_some()
                                    });
                                if changed {
                                    let recorded = before
                                        .and_then(|before| {
                                            before
                                                .into_iter()
                                                .map(|(name, before)| {
                                                    edit::undo::state(&repository, name.as_ref())
                                                        .map(|after| edit::undo::RefChange { name, before, after })
                                                })
                                                .collect::<Result<Vec<_>>>()
                                        })
                                        .map(|changes| {
                                            changes
                                                .into_iter()
                                                .filter(|change| change.before != change.after)
                                                .collect::<Vec<_>>()
                                        })
                                        .and_then(|changes| {
                                            edit::undo::record(&repository, "delete local branches", &changes)
                                                .map(|_| ())
                                        });
                                    let message = result.as_ref().map_or_else(
                                        |err| format!("delete {label}: {err}"),
                                        |_| format!("deleted {label}"),
                                    );
                                    match (result, recorded) {
                                        (Ok(_), Ok(())) => ref_tree.leave_success(message),
                                        (_, Ok(())) => ref_tree.leave_attention(message),
                                        (_, Err(err)) => {
                                            ref_tree.leave_attention(format!("{message}; undo history: {err:#}"));
                                        }
                                    }
                                    deleted = true;
                                    refresh_pending = true;
                                } else if let Err(err) = result {
                                    ref_tree.leave_error(format!("delete {label}: {err}"));
                                }
                            }
                            Err(err) => ref_tree.leave_error(format!("delete {label}: {err:#}")),
                        }
                        if deleted {
                            ref_tree.select_after_reference_deletion(fallback);
                        }
                        dirty = true;
                        urgent = true;
                        continue;
                    }
                    ref_tree::Input::DeleteRemoteReferences { groups, fallback } => {
                        prefix_input = prefix_input::State::default();
                        held_shift = HeldModifier::new(KeyModifiers::SHIFT);
                        held_alt = HeldModifier::new(KeyModifiers::ALT);
                        app.topological_preview = false;
                        mouse_position = None;
                        app.update_graph_hover(None, false);
                        ref_tree.update_hover(None, false);
                        match with_suspended_terminal(terminal, enhanced_keyboard, || {
                            Ok(push_remote_deletions(&repository_path, &groups))
                        }) {
                            Ok(outcome) => {
                                if outcome.deleted != 0 {
                                    ref_tree.select_after_reference_deletion(fallback);
                                    refresh_pending = true;
                                }
                                let deleted = format!(
                                    "deleted {} remote reference{}",
                                    outcome.deleted,
                                    if outcome.deleted == 1 { "" } else { "s" }
                                );
                                if outcome.failures.is_empty() {
                                    ref_tree.leave_success(deleted);
                                } else if outcome.deleted == 0 {
                                    ref_tree.leave_error(format!("delete on remote: {}", outcome.failures.join("; ")));
                                } else {
                                    ref_tree
                                        .leave_attention(format!("{deleted}; failed: {}", outcome.failures.join("; ")));
                                }
                            }
                            Err(err) => ref_tree.leave_error(format!("delete on remote: {err:#}")),
                        }
                        dirty = true;
                        urgent = true;
                        continue;
                    }
                    ref_tree::Input::Quit
                        if background_task.as_ref().is_some_and(|worker| worker.kind.blocks_exit()) =>
                    {
                        ref_tree.leave_attention("worktree removal is still running; wait for it to finish");
                        dirty = true;
                        urgent = true;
                        continue;
                    }
                    ref_tree::Input::Quit if background_task.is_some() && !force_quit => {
                        ref_tree.leave_attention("background task is still running; use Ctrl-C to quit");
                        dirty = true;
                        urgent = true;
                        continue;
                    }
                    ref_tree::Input::Quit => return Ok(EventLoopExit::Quit(None)),
                },
                None if matches!(&terminal_event, TerminalEvent::Mouse(_)) => {
                    if focused && let TerminalEvent::Mouse(mouse) = &terminal_event {
                        let changed = if mouse.kind == MouseEventKind::Down(MouseButton::Left) {
                            ref_tree.select_at(mouse.column, mouse.row)
                        } else {
                            ref_tree.handle_mouse(mouse.kind, mouse.modifiers, 1)
                        };
                        if changed {
                            app.close_shortcut_groups();
                            dirty = true;
                            urgent = true;
                        }
                    }
                    continue;
                }
                None if matches!(&terminal_event, TerminalEvent::Paste(_)) => {
                    ref_tree.leave_attention("commit paste is available only in history");
                    dirty = true;
                    urgent = true;
                    continue;
                }
                _ => {}
            }
        }
        if app.tree_selection_active()
            && matches!(terminal_event, TerminalEvent::Key(KeyEvent { code: KeyCode::Enter, kind, .. }) if kind != KeyEventKind::Press)
        {
            continue;
        }
        if focused
            && app.tree_selection_active()
            && matches!(
                terminal_event,
                TerminalEvent::Key(KeyEvent {
                    code: KeyCode::Esc,
                    kind: KeyEventKind::Press,
                    ..
                })
            )
        {
            command_picker.close();
            app.auto_merge_picker.close();
            app.update(Action::Cancel);
            tree_selection_refs = None;
            dirty = true;
            urgent = true;
            continue;
        }
        let deliberate_prefix_action = prefix_action.is_some();
        let command_action = if let Some(action) = prefix_action {
            Some(action)
        } else if focused && app.auto_merge_picker.is_open() && !diagnostic_input {
            let items: Vec<_> = app
                .auto_merge_options
                .iter()
                .map(|option| MenuItem::new(&option.label, option.clone()))
                .collect();
            let input = menu_input(&terminal_event, &mut app.auto_merge_picker, &items);
            if !app.auto_merge_picker.is_open()
                && let TerminalEvent::Key(key) = &terminal_event
            {
                command_picker_key = Some(key.code);
            }
            match input {
                MenuInput::Pass => None,
                MenuInput::Handled => {
                    menu_dirty = true;
                    continue;
                }
                MenuInput::Submit(selection) => Some(Action::ApplyAutoMerge(selection)),
            }
        } else if focused && command_picker.is_open() && !diagnostic_input {
            let commands = command_menu::commands(&app, &decorations, app.has_verifiable_signatures());
            let input = command_menu_input(&terminal_event, &mut command_picker, &commands);
            if !command_picker.is_open()
                && let TerminalEvent::Key(key) = &terminal_event
            {
                command_picker_key = Some(key.code);
            }
            match input {
                CommandMenuInput::Pass => None,
                CommandMenuInput::Handled => {
                    menu_dirty = true;
                    continue;
                }
                CommandMenuInput::Submit(action) => Some(action),
            }
        } else {
            None
        };
        let key_pressed = deliberate_prefix_action || is_key_press(&terminal_event);
        let (mut action, repeats_history, is_repeat, throttles_draw) = if let Some(action) = command_action {
            (Some(action), false, false, false)
        } else {
            match terminal_event {
                TerminalEvent::Key(key) => {
                    let action = if diagnostic_input {
                        diagnostic_action(key, &app)
                    } else {
                        app_action(key, &app)
                    };
                    let repeats_history =
                        retains_fill_repository(key.kind, action.as_ref(), app.changes_focus.is_some());
                    (action, repeats_history, key.kind == KeyEventKind::Repeat, false)
                }
                TerminalEvent::Mouse(_) if app.topological_navigation_active() => continue,
                TerminalEvent::Mouse(mouse) if mouse.kind == MouseEventKind::Down(MouseButton::Left) => {
                    let Some(action) = app.mouse_action(mouse.column, mouse.row) else {
                        continue;
                    };
                    (Some(action), false, false, false)
                }
                TerminalEvent::Mouse(mouse) => {
                    let kind = mouse.kind;
                    let modifiers = mouse.modifiers;
                    let mut distance = 1;
                    if matches!(kind, MouseEventKind::ScrollUp | MouseEventKind::ScrollDown) {
                        while distance < EVENT_BATCH_SIZE
                            && !interrupt::requested()
                            && event::poll(Duration::ZERO).or_error()?
                        {
                            let Some(next) = read_terminal_event().or_error()? else {
                                continue;
                            };
                            match next {
                                TerminalEvent::Mouse(next) if next.kind == kind && next.modifiers == modifiers => {
                                    distance += 1;
                                }
                                next => {
                                    pending_terminal_event = Some(next);
                                    break;
                                }
                            }
                        }
                    }
                    let Some(action) = mouse_scroll_action(kind, modifiers, distance, app.changes_focus.is_some())
                    else {
                        continue;
                    };
                    let repeats_history = app.changes_focus.is_none() && repeats_viewport(&action);
                    (Some(action), repeats_history, true, true)
                }
                TerminalEvent::Paste(_) if app.tree_selection_active() => {
                    app.leave_attention("finish or cancel tree selection before pasting");
                    dirty = true;
                    urgent = true;
                    continue;
                }
                TerminalEvent::Paste(pasted) if app.entry_selection_active() => {
                    (Some(Action::SelectEntryInput(pasted)), false, false, false)
                }
                TerminalEvent::Paste(_) if app.topological_navigation_active() => continue,
                TerminalEvent::Paste(pasted) => {
                    let action = (|| {
                        gix::error::ensure!(!repository_is_bare, message("copy-insert requires a worktree"));
                        let target = app
                            .paste_insert_target()
                            .ok_or_raise(|| message("copy-insert paste requires an editable history selection"))?;
                        let repository = open_repository(&repository_path, repository_is_bare, false)
                            .or_raise(|| message("could not open repository for pasted commit"))?;
                        let source =
                            match resolve_pasted_commit(&repository, &pasted, app.rows.iter().map(|row| row.id))? {
                                PastedCommit::Unique(source) => source,
                                PastedCommit::Ambiguous { change_id, candidates } => {
                                    app.show_ambiguous_pasted_change_id(change_id, candidates);
                                    return Ok(None);
                                }
                            };
                        Ok::<_, Error>(Some(Action::PasteInsert { source, target }))
                    })();
                    match action {
                        Ok(Some(action)) => (Some(action), false, false, false),
                        Ok(None) => {
                            dirty = true;
                            urgent = true;
                            continue;
                        }
                        Err(err) => {
                            app.leave_attention(format!("paste: {err:#}"));
                            dirty = true;
                            urgent = true;
                            continue;
                        }
                    }
                }
                TerminalEvent::FocusLost => {
                    app.changes_suppressed = false;
                    repeat_deadline = None;
                    dirty = true;
                    urgent = true;
                    continue;
                }
                TerminalEvent::FocusGained => {
                    if app.unseen_filesystem_redraw {
                        dirty = true;
                        urgent = true;
                    }
                    continue;
                }
                TerminalEvent::Resize(_, _) => {
                    dirty = true;
                    urgent = true;
                    continue;
                }
            }
        };
        if !focused {
            continue;
        }
        if diagnostic_input && action.is_none() {
            dirty = true;
            urgent = true;
            continue;
        }
        if repeats_history || throttles_draw {
            repeat_deadline = Some(Instant::now() + REPEAT_IDLE);
        }
        if repeats_history {
            fill_repository.retain = true;
        } else if !is_repeat {
            fill_repository.retain = false;
            fill_repository.retained = None;
        }
        if repeats_history && app.changes_mode.is_some() {
            app.changes_suppressed = true;
        } else if !is_repeat && app.changes_suppressed {
            app.changes_suppressed = false;
            repeat_deadline = None;
            dirty = true;
            urgent = true;
        }
        if pending_rebase_conflict.is_none()
            && pending_todo_rebase_conflict.is_none()
            && !action_allowed_during_rebase_continuation(action.as_ref(), app.changes_focus.is_some())
        {
            dirty |= refresh_rebase_session(&mut app, &repository_path, repository_is_bare);
            if app.rebase_continuation_pending() {
                pending_conflict_resolution = None;
            }
        }
        let conflict_reconcile = if action == Some(Action::ForceQuit) {
            ConflictReconcileStatus::Inactive
        } else {
            reconcile_external_conflict_reporting(
                &mut app,
                &repository_path,
                repository_is_bare,
                &mut pending_conflict_resolution,
            )
        };
        if matches!(
            conflict_reconcile,
            ConflictReconcileStatus::Complete | ConflictReconcileStatus::Advanced
        ) {
            invalidate_worktree_changes(&mut worktree_changes);
            refresh_pending = true;
            dirty = true;
            urgent = true;
        }
        if key_pressed
            && action == Some(Action::OpenDiff)
            && app.changes_focus.is_none()
            && pending_conflict_resolution.is_some()
            && conflict_reconcile == ConflictReconcileStatus::Amend
        {
            action = Some(Action::Amend);
        }
        if key_pressed
            && action == Some(Action::Cancel)
            && pending_rebase_conflict.is_none()
            && pending_todo_rebase_conflict.is_none()
            && app.has_rebase_conflict()
        {
            let recorded = pending_conflict_resolution.as_mut().map(|pending| {
                record_and_clear_pending_undo(
                    &repository_path,
                    repository_is_bare,
                    "materialize time-travel conflict",
                    &mut pending.ref_changes,
                )
            });
            pending_conflict_resolution = None;
            app.clear_rebase_conflict();
            if let Some(Err(err)) = recorded {
                app.leave_attention(format!("cancelled conflict; undo history: {err:#}"));
            }
            dirty = true;
            urgent = true;
            continue;
        }
        if key_pressed && pending_rebase_conflict.is_some() {
            if action == Some(Action::OpenDiff) && app.changes_focus.is_none() {
                let conflict = pending_rebase_conflict
                    .take()
                    .expect("a pending conflict was checked before accepting it");
                let original = conflict.original();
                match conflict.accept() {
                    Ok((mut notice, id, _, ref_changes)) => {
                        let head = match conflict_head(&repository_path, repository_is_bare, id) {
                            Ok(head) => Some(head),
                            Err(err) => {
                                notice = format!("{notice}; external-amend detection is unavailable: {err:#}");
                                None
                            }
                        };
                        pending_conflict_resolution = Some(PendingConflictResolution {
                            commit: id,
                            head,
                            ref_changes,
                        });
                        tracing::info!(commit_id = %original, rewritten_id = %id, "accepted suspended rebase conflict");
                        app.begin_conflict_resolution();
                        app.leave_attention(notice);
                        app.select_commit_after_refresh(id);
                    }
                    Err(err) => {
                        pending_conflict_resolution = None;
                        tracing::warn!(commit_id = %original, error = %err, "suspended rebase conflict checkout failed");
                        app.clear_rebase_conflict();
                        app.leave_error(format!("conflict checkout: {err:#}"));
                    }
                }
                invalidate_worktree_changes(&mut worktree_changes);
                refresh_pending = true;
                dirty = true;
                urgent = true;
                continue;
            }
            if action == Some(Action::Cancel) && app.changes_focus.is_none() {
                let conflict = pending_rebase_conflict
                    .take()
                    .expect("a pending conflict was checked before discarding it");
                tracing::info!(commit_id = %conflict.original(), "discarded suspended rebase conflict");
                let mut changes = conflict.into_ref_changes();
                let recorded = record_and_clear_pending_undo(
                    &repository_path,
                    repository_is_bare,
                    "time travel before conflict",
                    &mut changes,
                );
                app.clear_rebase_conflict();
                if let Err(err) = recorded {
                    app.leave_attention(format!("cancelled conflict; undo history: {err:#}"));
                }
                dirty = true;
                urgent = true;
                continue;
            }
        }
        if key_pressed && pending_todo_rebase_conflict.is_some() {
            if action == Some(Action::OpenDiff) && app.changes_focus.is_none() {
                let mut conflict = pending_todo_rebase_conflict
                    .take()
                    .expect("a pending todo conflict was checked before accepting it");
                let result = (|| {
                    let tips = ref_snapshot
                        .view_tips
                        .iter()
                        .filter_map(|commit_id| conflict.map(*commit_id))
                        .collect();
                    conflict.save_continuation(tips, pending_todo_operation)?;
                    edit::time_travel::materialize_plan_conflict_reporting(conflict, &revisions, false)
                })();
                match result {
                    Ok((notice, commit_id, _, _)) => {
                        refresh_rebase_session(&mut app, &repository_path, repository_is_bare);
                        app.leave_attention(format!("{notice}; continuation saved"));
                        app.select_commit_after_refresh(commit_id);
                    }
                    Err(err) => {
                        discard_todo_rebase_preview(&mut app, &ref_snapshot);
                        refresh_rebase_session(&mut app, &repository_path, repository_is_bare);
                        app.leave_error(format!("conflict checkout: {err:#}"));
                    }
                }
                invalidate_worktree_changes(&mut worktree_changes);
                refresh_pending = true;
                dirty = true;
                urgent = true;
                continue;
            }
            if action == Some(Action::Cancel) && app.changes_focus.is_none() {
                drop(pending_todo_rebase_conflict.take());
                discard_todo_rebase_preview(&mut app, &ref_snapshot);
                refresh_rebase_session(&mut app, &repository_path, repository_is_bare);
                refresh_pending = true;
                dirty = true;
                urgent = true;
                continue;
            }
        }
        if (pending_rebase_conflict.is_some() || pending_todo_rebase_conflict.is_some())
            && (!action_allowed_during_rebase_continuation(action.as_ref(), app.changes_focus.is_some())
                || matches!(
                    action,
                    Some(Action::Refresh | Action::ToggleHidden | Action::ToggleRefTree | Action::Delete)
                ))
        {
            dirty = true;
            urgent = true;
            continue;
        }
        if key_pressed
            && action == Some(Action::Cancel)
            && app.changes_focus.is_none()
            && app.rebase_continuation_pending()
        {
            let stopped = open_repository(&repository_path, repository_is_bare, false)
                .and_then(|repository| edit::rebase::session::stop(&repository));
            match stopped {
                Ok(warning) => {
                    app.clear_rebase_continuation();
                    app.leave_attention(warning.unwrap_or_else(|| {
                        "stopped rebase continuation; partial commits, index, and worktree preserved".into()
                    }));
                }
                Err(err) => app.leave_error(format!("stop rebase: {err:#}")),
            }
            dirty = true;
            urgent = true;
            continue;
        }
        if key_pressed
            && action == Some(Action::OpenDiff)
            && app.changes_focus.is_none()
            && app.rebase_continuation_pending()
        {
            let result = (|| {
                let mut repository = open_repository(&repository_path, repository_is_bare, false)
                    .or_raise(|| message("could not reopen repository to continue the rebase"))?;
                repository.object_cache_size(None);
                let session = edit::rebase::session::load(&repository)?
                    .ok_or_raise(|| message("no rebase is paused in this worktree"))?;
                session.current(&repository)?;
                stage_resolved_conflict_paths(&repository)?;
                let plan = session.parsed(&repository)?.plan;
                let mut graph = HistoryGraph::for_commits(&repository, &plan.scope)?;
                graph.bounded_history = history_graph.as_ref().and_then(|graph| graph.bounded_history.clone());
                run_rebase_plan(terminal, repository.into_sync(), &graph, plan, &revisions)
            })();
            match result {
                Ok(edit::rebase::PlanPerform::Complete(outcome)) => {
                    app.clear_rebase_conflict();
                    app.clear_rebase_continuation();
                    app.set_worktree_conflicted(false);
                    app.leave_success(outcome.notice.unwrap_or_else(|| "rebased history".into()));
                    refresh_pending = true;
                }
                Ok(edit::rebase::PlanPerform::Conflict(conflict)) => {
                    let commit_id = conflict.commit();
                    preview_todo_rebase_conflict(
                        &mut app,
                        &conflict,
                        &authors,
                        &ref_snapshot.view_tips,
                        &ref_snapshot.hidden_tips,
                    )?;
                    app.arm_rebase_conflict(commit_id);
                    app.select_commit(commit_id);
                    pending_todo_rebase_conflict = Some(conflict);
                }
                Err(err) => {
                    refresh_rebase_session(&mut app, &repository_path, repository_is_bare);
                    app.leave_error(format!("continue rebase: {err:#}"));
                }
            }
            invalidate_worktree_changes(&mut worktree_changes);
            dirty = true;
            urgent = true;
            continue;
        }
        if app.rebase_continuation_pending()
            && action != Some(Action::Amend)
            && !action_allowed_during_rebase_continuation(action.as_ref(), app.changes_focus.is_some())
        {
            dirty = true;
            urgent = true;
            continue;
        }
        if pending_conflict_resolution.is_some()
            && !(action == Some(Action::Amend) && conflict_reconcile == ConflictReconcileStatus::Amend)
            && !action_allowed_during_rebase_continuation(action.as_ref(), app.changes_focus.is_some())
        {
            if conflict_reconcile == ConflictReconcileStatus::Amend {
                app.leave_attention("resolve the checked-out conflict, then press <enter> to amend");
            }
            dirty = true;
            urgent = true;
            continue;
        }
        let Some(mut action) = action else {
            continue;
        };
        if app.tree_selection_active() && !app.tree_selection_allows(&action) {
            continue;
        }
        if matches!(
            action,
            Action::AutoMerge | Action::RemoveFromAutoMerge | Action::RemoveAutoMergeInput
        ) {
            let available = match action {
                Action::AutoMerge => app.can_auto_merge(),
                Action::RemoveFromAutoMerge => app.can_remove_from_auto_merge(),
                _ => app.can_remove_auto_merge_input(),
            };
            if !available {
                continue;
            }
            let selected_commit_id =
                app.rows[app.selected.ok_or_raise(|| message("AutoMerge requires a selection"))?].id;
            let adding = action == Action::AutoMerge;
            let from_merge = action == Action::RemoveAutoMergeInput;
            app.update(action);
            dirty = true;
            urgent = true;
            let result = open_repository(&repository_path, repository_is_bare, false).and_then(|repository| {
                if adding {
                    edit::auto_merge::additions(&repository, selected_commit_id)
                } else {
                    edit::auto_merge::removals(
                        &repository,
                        history_graph
                            .as_ref()
                            .ok_or_raise(|| message("history graph is unavailable"))?,
                        selected_commit_id,
                        from_merge,
                    )
                }
            });
            match result {
                Ok(options) => {
                    let Some(next) = app.open_auto_merge_picker(
                        options,
                        if adding {
                            " Pick a ref to merge "
                        } else if from_merge {
                            " Remove an input "
                        } else {
                            " Remove from which AutoMerge? "
                        },
                    ) else {
                        continue;
                    };
                    action = next;
                }
                Err(err) => {
                    app.leave_error(format!("AutoMerge: {err:#}"));
                    continue;
                }
            }
        }
        if action == Action::ToggleRefTree {
            app.dismiss_undo_position();
            app.close_shortcut_groups();
            if ref_tree.is_active() {
                ref_tree.leave();
            } else {
                ref_tree_refresh_pending = !ref_tree_refresh_pending;
            }
            dirty = true;
            urgent = true;
            continue;
        }
        let action = copy_selected_path_action(
            action,
            &app,
            tree_changes.as_ref().map(|(_, changes)| changes),
            worktree_changes.as_ref().map(|(_, changes)| changes),
        );
        let force_quit = action == Action::ForceQuit;
        dirty = true;
        urgent |= !throttles_draw;
        let refreshes_monitor = action == Action::Refresh;
        let refreshes_worktree = refreshes_monitor && app.changes_mode == Some(ChangesMode::Both);
        let selecting_tree = app.tree_selection_active();
        let effects = app.update(action);
        if !selecting_tree && app.tree_selection_active() {
            tree_selection_refs = Some(ref_snapshot.clone());
        } else if !app.tree_selection_active() {
            tree_selection_refs = None;
        }
        if refreshes_monitor && let Some(monitor) = repository_monitor.as_mut() {
            monitor.repository.rescan();
            if let Some(status) = &mut monitor.status {
                status.rescan();
            }
        }
        if refreshes_worktree {
            worktree_status_retry = None;
            invalidate_worktree_changes(&mut worktree_changes);
        }
        for effect in effects {
            if matches!(
                effect,
                Effect::OpenDiff(..)
                    | Effect::OpenCommitDiff(_)
                    | Effect::OpenStructuralDiff(..)
                    | Effect::OpenCommitStructuralDiff(_)
                    | Effect::OpenWorktreeDiff { .. }
            ) {
                fill_repository.retain = false;
                fill_repository.retained = None;
                if let Some(pool) = line_diff_pool.as_mut() {
                    pool.release_workers();
                }
            }
            if matches!(
                effect,
                Effect::OpenDiff(..)
                    | Effect::OpenCommitDiff(_)
                    | Effect::OpenStructuralDiff(..)
                    | Effect::OpenCommitStructuralDiff(_)
                    | Effect::OpenWorktreeDiff { .. }
                    | Effect::Reword(_)
                    | Effect::NewCommit { .. }
                    | Effect::Split(_)
                    | Effect::Rebase { .. }
                    | Effect::EditNote(_)
                    | Effect::EditGitNote(_)
            ) {
                // Nested input loops and external tools may consume releases while history is suspended.
                prefix_input = prefix_input::State::default();
                app.cancel_held_prefix();
                held_shift = HeldModifier::new(KeyModifiers::SHIFT);
                held_alt = HeldModifier::new(KeyModifiers::ALT);
                app.topological_preview = false;
                mouse_position = None;
                app.update_graph_hover(None, false);
                ref_tree.update_hover(None, false);
            }
            match effect {
                Effect::Cancel => cancel_history(),
                direction @ (Effect::Undo | Effect::Redo) => {
                    let undoing = matches!(direction, Effect::Undo);
                    fill_repository.retain = false;
                    fill_repository.retained = None;
                    let repository = open_repository(&repository_path, repository_is_bare, false)
                        .or_raise(|| message("could not open repository for undo"))?;
                    let current = edit::undo::position(&repository);
                    let planned = if undoing {
                        edit::undo::plan_undo(&repository)
                    } else {
                        edit::undo::plan_redo(&repository)
                    };
                    match planned {
                        Ok(Some(plan)) => {
                            let crossed = plan.title.clone();
                            let position = plan.position.clone();
                            match plan.apply(&repository) {
                                Ok(()) => {
                                    pending_conflict_resolution = None;
                                    app.show_undo_position(
                                        position.undo,
                                        position.undo + position.redo,
                                        position.title,
                                    );
                                    if let Ok(id) = repository.head_id() {
                                        app.select_commit_after_refresh(id.detach());
                                    }
                                    invalidate_worktree_changes(&mut worktree_changes);
                                    refresh_pending = true;
                                }
                                Err(err) => {
                                    if let Ok(position) = current {
                                        app.show_undo_position(
                                            position.undo,
                                            position.undo + position.redo,
                                            position.title,
                                        );
                                    }
                                    app.leave_error(format!(
                                        "{} {crossed}: {err:#}",
                                        if undoing { "undo" } else { "redo" }
                                    ));
                                }
                            }
                        }
                        Ok(None) => {
                            if let Ok(position) = current {
                                app.show_undo_position(position.undo, position.undo + position.redo, position.title);
                            }
                            app.leave_attention(if undoing { "nothing to undo" } else { "nothing to redo" });
                        }
                        Err(err) => app.leave_error(format!("{}: {err:#}", if undoing { "undo" } else { "redo" })),
                    }
                }
                Effect::CopyIds(text) => {
                    execute!(terminal.backend_mut(), CopyToClipboard::to_clipboard_from(text)).or_error()?;
                }
                Effect::CopyPath(path) => {
                    execute!(terminal.backend_mut(), CopyToClipboard::to_clipboard_from(path)).or_error()?;
                }
                Effect::CopyAuthor(author) => {
                    let actor = actor_bytes(author);
                    execute!(terminal.backend_mut(), CopyToClipboard::to_clipboard_from(actor)).or_error()?;
                }
                Effect::Reload(show_hidden) => {
                    app.show_hidden = show_hidden;
                    refresh_pending = true;
                    refresh_expand_hidden = true;
                }
                Effect::OpenDiff(pane, index) | Effect::OpenStructuralDiff(pane, index) => {
                    let changes = match pane {
                        ChangePane::Tree => tree_changes.as_ref().map(|(_, changes)| changes),
                        ChangePane::Worktree => worktree_changes.as_ref().map(|(_, changes)| changes),
                    };
                    let result = changes
                        .and_then(|changes| changes.diffs.get(index).zip(changes.paths.get(index)))
                        .ok_or_raise(|| message("selected path no longer has diff resources"))
                        .and_then(|(change, path)| {
                            let picker = picker.as_deref().map(|picker| (picker, *picker_focused));
                            if matches!(effect, Effect::OpenStructuralDiff(..)) {
                                let diff =
                                    structural_diff::prepare_file(&repository_path, repository_is_bare, change, path)?;
                                show_structural_diff(terminal, &diff, &mut app.structural_diff_settings, picker)
                            } else {
                                let diff = prepare_file_diff(&repository_path, repository_is_bare, change, path)?;
                                show_file_diff(terminal, diff, enhanced_keyboard, picker)
                            }
                        });
                    match result {
                        Ok(true) => app.focus_history(),
                        Err(err) => app.changes_mut(pane).error = Some(format!("{err:#}")),
                        Ok(false) => {}
                    }
                }
                Effect::OpenWorktreeDiff { structural } => {
                    let picker = picker.as_deref().map(|picker| (picker, *picker_focused));
                    let result = (|| {
                        let mut repository = open_repository(&repository_path, repository_is_bare, false)?;
                        repository.object_cache_size(OBJECT_CACHE_SIZE);
                        let changes = load_worktree_diff_changes(&repository)?;
                        if structural {
                            let diff = structural_diff::prepare_changes(&repository, &changes, "Worktree".into());
                            drop(changes);
                            drop(repository);
                            show_structural_diff(terminal, &diff, &mut app.structural_diff_settings, picker)
                        } else {
                            let diff = prepare_changes_diff(&repository, &changes, "Worktree".into())?;
                            drop(changes);
                            drop(repository);
                            show_commit_diff(terminal, diff, enhanced_keyboard, picker)
                        }
                    })();
                    match result {
                        Ok(true) => app.focus_history(),
                        Err(err) => app.worktree_changes.error = Some(format!("{err:#}")),
                        Ok(false) => {}
                    }
                }
                Effect::OpenCommitDiff(target) | Effect::OpenCommitStructuralDiff(target) => {
                    let title = match target {
                        app::TreeDiffTarget::Commit { id, .. } => app
                            .rows
                            .iter()
                            .find(|row| row.id == id)
                            .map(|row| ui::commit_diff_title(&app, row, app.title(row), &mailmap))
                            .ok_or_raise(|| message("selected commit is no longer available"))?,
                        app::TreeDiffTarget::Branch { base, tip } => {
                            format!("{}..{}", base.to_hex_with_len(7), tip.to_hex_with_len(7)).into()
                        }
                    };
                    let cached = tree_changes
                        .as_ref()
                        .filter(|(cached_target, _)| *cached_target == target)
                        .map(|(_, changes)| changes);
                    let result = if matches!(effect, Effect::OpenCommitStructuralDiff(_)) {
                        structural_diff::prepare_commit(&repository_path, repository_is_bare, target, title).and_then(
                            |diff| {
                                show_structural_diff(
                                    terminal,
                                    &diff,
                                    &mut app.structural_diff_settings,
                                    picker.as_deref().map(|picker| (picker, *picker_focused)),
                                )
                            },
                        )
                    } else {
                        prepare_commit_diff(&repository_path, repository_is_bare, target, cached, title).and_then(
                            |diff| {
                                show_commit_diff(
                                    terminal,
                                    diff,
                                    enhanced_keyboard,
                                    picker.as_deref().map(|picker| (picker, *picker_focused)),
                                )
                            },
                        )
                    };
                    match result {
                        Ok(true) => app.focus_history(),
                        Err(err) => app.leave_error(format!("diff: {err:#}")),
                        Ok(false) => {}
                    }
                }
                Effect::AutoMerge(selection) => {
                    fill_repository.retain = false;
                    fill_repository.retained = None;
                    let result = history_graph
                        .as_ref()
                        .ok_or_raise(|| message("AutoMerge requires a completed history graph"))
                        .and_then(|graph| {
                            run_with_todo_progress(terminal, |report| {
                                let repository = open_repository(&repository_path, repository_is_bare, false)?;
                                edit::auto_merge::perform(
                                    &repository,
                                    graph,
                                    selection.merge_commit_id,
                                    selection.change,
                                    edit::rebase::CheckoutOptions {
                                        revisions: &revisions,
                                        ..Default::default()
                                    },
                                    report,
                                )
                            })
                        });
                    match result {
                        Ok(edit::auto_merge::Operation {
                            result: None, notice, ..
                        }) => app.leave_attention(notice),
                        Ok(edit::auto_merge::Operation {
                            result: Some(edit::rebase::Perform::Complete(outcome)),
                            notice,
                        }) => {
                            let selected = outcome.selected;
                            leave_recorded_success(
                                &mut app,
                                &repository_path,
                                repository_is_bare,
                                "AutoMerge",
                                &outcome.ref_changes,
                                notice,
                            );
                            if let Some(selected) = selected {
                                app.select_commit_after_refresh(selected);
                            }
                            invalidate_worktree_changes(&mut worktree_changes);
                            refresh_pending = true;
                        }
                        Ok(edit::auto_merge::Operation {
                            result: Some(edit::rebase::Perform::Conflict(conflict)),
                            ..
                        }) => {
                            let conflict = edit::time_travel::Conflict::from_rebase(conflict, &revisions, false);
                            let original = conflict.original();
                            app.arm_rebase_conflict(original);
                            app.select_commit(original);
                            pending_rebase_conflict = Some(conflict);
                        }
                        Err(err) => app.leave_error(format!("AutoMerge: {err:#}")),
                    }
                }
                Effect::Reword(id) => {
                    let hidden = if app.show_hidden { &[][..] } else { hide.as_slice() };
                    let result = reword_commit(
                        terminal,
                        &repository_path,
                        repository_is_bare,
                        &revisions,
                        hidden,
                        id,
                        enhanced_keyboard,
                    );
                    match result {
                        Ok(Some(edit::reword::Perform::Complete(edit::reword::Outcome {
                            target,
                            commit: Some(new_id),
                            notice,
                            ref_changes,
                            ..
                        }))) => {
                            leave_recorded_success(
                                &mut app,
                                &repository_path,
                                repository_is_bare,
                                "reword commit",
                                &ref_changes,
                                notice.unwrap_or_else(|| {
                                    format!(
                                        "reworded {} as {}",
                                        target.to_hex_with_len(7),
                                        new_id.to_hex_with_len(7)
                                    )
                                }),
                            );
                            app.select_commit_after_refresh(new_id);
                            refresh_pending = true;
                        }
                        Ok(Some(edit::reword::Perform::Complete(edit::reword::Outcome {
                            target,
                            enrichment: Some(enrichment),
                            ref_changes,
                            ..
                        }))) => {
                            app.clear_enrichments();
                            app.set_enrichment(target, enrichment);
                            leave_recorded_success(
                                &mut app,
                                &repository_path,
                                repository_is_bare,
                                "edit commit enrichment",
                                &ref_changes,
                                "updated enrichment",
                            );
                            if target != id {
                                app.select_commit_after_refresh(target);
                                refresh_pending = true;
                            }
                        }
                        Ok(Some(edit::reword::Perform::Conflict(rebase))) => {
                            let conflict = edit::time_travel::Conflict::from_rebase(rebase, &revisions, false);
                            let original = conflict.original();
                            app.arm_rebase_conflict(original);
                            app.select_commit(original);
                            pending_rebase_conflict = Some(conflict);
                        }
                        Ok(None) => {}
                        Ok(Some(edit::reword::Perform::Complete(outcome))) => {
                            if outcome.target != id {
                                app.select_commit_after_refresh(outcome.target);
                                refresh_pending = true;
                            }
                        }
                        Err(err) => app.leave_error(format!("reword: {err:#}")),
                    }
                }
                Effect::NewCommit { parent, kind } => {
                    let result = history_graph
                        .as_ref()
                        .ok_or_raise(|| message("creating a commit requires a completed history graph"))
                        .and_then(|graph| {
                            create_commit(
                                terminal,
                                &repository_path,
                                repository_is_bare,
                                graph,
                                parent,
                                kind,
                                enhanced_keyboard,
                            )
                        });
                    match result {
                        Ok(Some(edit::rebase::Perform::Complete(outcome))) => {
                            let new_id = outcome
                                .selected
                                .ok_or_raise(|| message("creating a commit did not select it"))?;
                            leave_recorded_success(
                                &mut app,
                                &repository_path,
                                repository_is_bare,
                                match kind {
                                    edit::create::Kind::Normal => "create commit",
                                    edit::create::Kind::Empty => "create empty commit",
                                    edit::create::Kind::Below => "create commit below HEAD",
                                },
                                &outcome.ref_changes,
                                outcome
                                    .notice
                                    .unwrap_or_else(|| format!("created {}", new_id.to_hex_with_len(7))),
                            );
                            app.select_commit_after_refresh(new_id);
                            refresh_pending = true;
                        }
                        Ok(Some(edit::rebase::Perform::Conflict(rebase))) => {
                            let conflict = edit::time_travel::Conflict::from_rebase(rebase, &revisions, false);
                            let original = conflict.original();
                            app.arm_rebase_conflict(original);
                            app.select_commit(original);
                            pending_rebase_conflict = Some(conflict);
                        }
                        Ok(None) => app.leave_attention("no commit created: no input was provided"),
                        Err(err) => app.leave_error(format!("new commit: {err:#}")),
                    }
                }
                Effect::Split(id) => {
                    fill_repository.retain = false;
                    fill_repository.retained = None;
                    let result = history_graph
                        .as_ref()
                        .ok_or_raise(|| message("splitting HEAD requires a completed history graph"))
                        .and_then(|graph| {
                            split_commit(terminal, &repository_path, repository_is_bare, graph, enhanced_keyboard)
                        });
                    match result {
                        Ok(Some(outcome)) => {
                            let new_id = outcome
                                .selected
                                .ok_or_raise(|| message("splitting HEAD did not select its result"))?;
                            leave_recorded_success(
                                &mut app,
                                &repository_path,
                                repository_is_bare,
                                "split commit",
                                &outcome.ref_changes,
                                outcome.notice.unwrap_or_else(|| {
                                    format!("split {} as {}", id.to_hex_with_len(7), new_id.to_hex_with_len(7))
                                }),
                            );
                            invalidate_worktree_changes(&mut worktree_changes);
                            app.select_commit_after_refresh(new_id);
                            refresh_pending = true;
                        }
                        Ok(None) => app.leave_attention("no split performed: no input was provided"),
                        Err(err) => app.leave_error(format!("split: {err:#}")),
                    }
                }
                Effect::Amend(id) | Effect::Spill(id) => {
                    fill_repository.retain = false;
                    fill_repository.retained = None;
                    let kind = if matches!(effect, Effect::Amend(_)) {
                        edit::head::Kind::Amend
                    } else {
                        edit::head::Kind::Spill
                    };
                    let verb = if kind == edit::head::Kind::Amend {
                        "amend"
                    } else {
                        "spill"
                    };
                    let path = match (kind, app.changes_focus) {
                        (edit::head::Kind::Spill, Some(ChangePane::Tree)) => Some(
                            tree_changes
                                .as_ref()
                                .filter(|(target, _)| target.selected() == id)
                                .and_then(|(_, changes)| {
                                    changes
                                        .paths
                                        .get(app.tree_changes.selected)
                                        .cloned()
                                        .map(|path| (path, changes.parent.map(|parent| parent.id)))
                                })
                                .ok_or_raise(|| message("selected tree path is no longer available")),
                        ),
                        (edit::head::Kind::Amend, Some(ChangePane::Worktree)) => Some(
                            worktree_changes
                                .as_ref()
                                .and_then(|(_, changes)| changes.paths.get(app.worktree_changes.selected))
                                .cloned()
                                .map(|path| (path, None))
                                .ok_or_raise(|| message("selected worktree path is no longer available")),
                        ),
                        _ => None,
                    }
                    .transpose();
                    let resolving_conflict = pending_conflict_resolution.is_some() || app.rebase_continuation_pending();
                    let result = history_graph
                        .as_ref()
                        .ok_or_raise(|| message("editing HEAD requires a completed history graph"))
                        .and_then(|graph| {
                            path.and_then(|path| {
                                run_with_todo_progress(terminal, |report| {
                                    let repository = open_repository(&repository_path, repository_is_bare, false)
                                        .or_raise(|| message("could not open repository for HEAD edit"))?;
                                    if kind == edit::head::Kind::Amend && resolving_conflict {
                                        stage_resolved_conflict_paths(&repository)?;
                                    }
                                    edit::head::perform_with_changes(
                                        repository,
                                        graph,
                                        kind,
                                        path.as_ref()
                                            .map(|(path, parent)| (std::slice::from_ref(path), *parent)),
                                        if resolving_conflict {
                                            edit::rebase::PendingCheckout::FinalizeEditedHead
                                        } else {
                                            edit::rebase::PendingCheckout::Reject
                                        },
                                        report,
                                    )
                                })
                            })
                        });
                    match result {
                        Ok(Some(mut outcome)) => {
                            let new_id = outcome
                                .selected
                                .ok_or_raise(|| message("editing HEAD did not select its result"))?;
                            let mut pending = if kind == edit::head::Kind::Amend {
                                pending_conflict_resolution.take()
                            } else {
                                None
                            };
                            let mut message = outcome.notice.unwrap_or_else(|| {
                                format!("{verb}ed {} as {}", id.to_hex_with_len(7), new_id.to_hex_with_len(7))
                            });
                            let continued = if let Some(pending) = &mut pending {
                                pending.commit = new_id;
                                pending.ref_changes.append(&mut outcome.ref_changes);
                                match conflict_head(&repository_path, repository_is_bare, new_id) {
                                    Ok(head) => {
                                        let continued = head.pending;
                                        pending.head = Some(head);
                                        continued
                                    }
                                    Err(err) => {
                                        pending.head = None;
                                        message =
                                            format!("{message}; could not inspect the next replay stage: {err:#}");
                                        true
                                    }
                                }
                            } else {
                                false
                            };
                            if continued {
                                pending_conflict_resolution = pending;
                                app.begin_conflict_resolution();
                                app.leave_attention(message);
                            } else {
                                let resolved_conflict = pending.is_some();
                                let changes = pending.map_or(outcome.ref_changes, |pending| pending.ref_changes);
                                if resolved_conflict {
                                    app.set_worktree_conflicted(false);
                                }
                                leave_recorded_success(
                                    &mut app,
                                    &repository_path,
                                    repository_is_bare,
                                    if resolved_conflict {
                                        "resolve rebase conflict"
                                    } else {
                                        verb
                                    },
                                    &changes,
                                    message,
                                );
                            }
                            invalidate_worktree_changes(&mut worktree_changes);
                            app.select_commit_after_refresh(new_id);
                            refresh_pending = true;
                        }
                        Ok(None) => app.leave_attention(format!("nothing to {verb}")),
                        Err(err) => app.leave_error(format!("{verb}: {err:#}")),
                    }
                }
                Effect::Discard(selected) => {
                    fill_repository.retain = false;
                    fill_repository.retained = None;
                    let result = worktree_changes
                        .as_ref()
                        .and_then(|(_, changes)| changes.paths.get(selected))
                        .ok_or_raise(|| message("selected worktree path is no longer available"))
                        .and_then(|change| {
                            let repository = open_repository(&repository_path, repository_is_bare, false)
                                .or_raise(|| message("could not open repository for discard"))?;
                            edit::discard::perform(&repository, change)?;
                            Ok(format!("discarded changes to {}", change.path))
                        });
                    match result {
                        Ok(notice) => app.leave_success(notice),
                        Err(err) => app.leave_error(format!("discard: {err:#}")),
                    }
                    invalidate_worktree_changes(&mut worktree_changes);
                }
                Effect::Stash(id) => {
                    fill_repository.retain = false;
                    fill_repository.retained = None;
                    match edit::stash::save_manual(&repository_path, repository_is_bare, id) {
                        Ok(notice) => {
                            app.leave_success(notice);
                            app.select_commit_after_refresh(id);
                            invalidate_worktree_changes(&mut worktree_changes);
                            refresh_pending = true;
                        }
                        Err(err) => app.leave_error(format!("stash: {err:#}")),
                    }
                }
                Effect::Unstash(id) => {
                    fill_repository.retain = false;
                    fill_repository.retained = None;
                    match edit::stash::restore_manual(&repository_path, repository_is_bare, id) {
                        Ok(notice) => {
                            app.leave_success(notice);
                            app.select_commit_after_refresh(id);
                            invalidate_worktree_changes(&mut worktree_changes);
                            refresh_pending = true;
                        }
                        Err(err) => app.leave_error(format!("unstash: {err:#}")),
                    }
                }
                Effect::RemoveCommit(id, mode) => {
                    fill_repository.retain = false;
                    fill_repository.retained = None;
                    let verb = mode.verb();
                    let operation = format!("{verb} commit");
                    let cancels_review = app.rows.iter().any(|row| row.id == id && row.is_review);
                    if cancels_review {
                        app.dismiss_undo_position();
                    }
                    let result = history_graph
                        .as_ref()
                        .ok_or_raise(|| message!("{verb} requires a completed history graph"))
                        .and_then(|graph| {
                            if cancels_review {
                                clear_undo_history(&repository_path, repository_is_bare)
                                    .or_raise(|| message("could not clear undo history before cancelling review"))?;
                            }
                            remove_commit(terminal, &repository_path, repository_is_bare, graph, id, mode)
                        });
                    match result {
                        Ok(edit::delete::Perform::Complete(outcome)) => {
                            let ref_changes = outcome.ref_changes.clone();
                            let returned = outcome.review_return.as_ref().map(|name| {
                                edit::time_travel::checkout_review_return_reporting(
                                    &repository_path,
                                    repository_is_bare,
                                    name,
                                    &revisions,
                                    false,
                                )
                            });
                            match returned.transpose() {
                                Ok(Some((selected, _, mut checkout_changes))) => {
                                    let mut changes = ref_changes;
                                    changes.append(&mut checkout_changes);
                                    if cancels_review {
                                        app.leave_success("cancelled review");
                                    } else {
                                        leave_recorded_success(
                                            &mut app,
                                            &repository_path,
                                            repository_is_bare,
                                            "cancel review",
                                            &changes,
                                            "cancelled review",
                                        );
                                    }
                                    app.select_commit_after_refresh(selected);
                                }
                                Err(err) => {
                                    let message = format!("review cancelled, return checkout failed: {err:#}");
                                    if cancels_review {
                                        app.leave_attention(message);
                                    } else {
                                        leave_recorded_success(
                                            &mut app,
                                            &repository_path,
                                            repository_is_bare,
                                            &operation,
                                            &ref_changes,
                                            message,
                                        );
                                    }
                                }
                                Ok(None) => {
                                    let message = outcome
                                        .notice
                                        .unwrap_or_else(|| format!("{verb}d {}", id.to_hex_with_len(7)));
                                    if cancels_review {
                                        app.leave_success(message);
                                    } else {
                                        leave_recorded_success(
                                            &mut app,
                                            &repository_path,
                                            repository_is_bare,
                                            &operation,
                                            &ref_changes,
                                            message,
                                        );
                                    }
                                    if let Some(selected) = outcome.selected {
                                        app.select_commit(selected);
                                    }
                                }
                            }
                            invalidate_worktree_changes(&mut worktree_changes);
                            refresh_pending = true;
                        }
                        Ok(edit::delete::Perform::Conflict(conflict)) => {
                            let conflict =
                                edit::time_travel::Conflict::from_rebase(conflict.into_rebase(), &revisions, false);
                            let original = conflict.original();
                            app.arm_rebase_conflict(original);
                            app.select_commit(original);
                            pending_rebase_conflict = Some(conflict);
                        }
                        Err(err) => app.leave_error(format!("{verb}: {err:#}")),
                    }
                }
                Effect::Rebase { base, onto, commits } => {
                    fill_repository.retain = false;
                    fill_repository.retained = None;
                    let todo_commits = (|| {
                        let mut repository = open_repository(&repository_path, repository_is_bare, false)
                            .or_raise(|| message("could not open repository before formatting the rebase todo"))?;
                        repository.object_cache_size(None);
                        load_rebase_todo_commits(&repository, &mut app, &authors, &commits)
                    })();
                    let result = history_graph
                        .as_ref()
                        .ok_or_raise(|| message("rebasing requires a completed history graph"))
                        .and_then(|graph| {
                            rebase_history(
                                terminal,
                                &repository_path,
                                repository_is_bare,
                                graph,
                                base,
                                onto,
                                todo_commits?,
                                &revisions,
                                enhanced_keyboard,
                            )
                        });
                    match result {
                        Ok(Some(edit::rebase::PlanPerform::Complete(outcome))) => {
                            leave_recorded_success(
                                &mut app,
                                &repository_path,
                                repository_is_bare,
                                "rebase history",
                                &outcome.ref_changes,
                                outcome.notice.unwrap_or_else(|| "rebased history".into()),
                            );
                            app.select_commit_after_refresh(base);
                            invalidate_worktree_changes(&mut worktree_changes);
                            refresh_pending = true;
                        }
                        Ok(Some(edit::rebase::PlanPerform::Conflict(conflict))) => {
                            let id = conflict.commit();
                            preview_todo_rebase_conflict(
                                &mut app,
                                &conflict,
                                &authors,
                                &ref_snapshot.view_tips,
                                &ref_snapshot.hidden_tips,
                            )?;
                            app.arm_rebase_conflict(id);
                            app.select_commit(id);
                            pending_todo_operation = "rebase";
                            pending_todo_rebase_conflict = Some(conflict);
                        }
                        Ok(None) => app.leave_attention("no rebase performed: the todo was unchanged"),
                        Err(err) => app.leave_error(format!("rebase: {err:#}")),
                    }
                }
                Effect::Fixorb(source) => {
                    fill_repository.retain = false;
                    fill_repository.retained = None;
                    let result = run_with_todo_progress(terminal, |report| {
                        let graph = history_graph
                            .as_ref()
                            .ok_or_raise(|| message("fixorb requires a completed history graph"))?;
                        let repository = open_repository(&repository_path, repository_is_bare, false)?;
                        edit::fixorb::perform(&repository, graph, source, report)
                    });
                    match result {
                        Ok(Some(outcome)) => {
                            leave_recorded_success(
                                &mut app,
                                &repository_path,
                                repository_is_bare,
                                "fixorb",
                                &outcome.ref_changes,
                                outcome
                                    .notice
                                    .unwrap_or_else(|| format!("distributed fixes from {}", source.to_hex_with_len(7))),
                            );
                            if let Some(selected) = outcome.selected {
                                app.select_commit_after_refresh(selected);
                            }
                            invalidate_worktree_changes(&mut worktree_changes);
                            refresh_pending = true;
                        }
                        Ok(None) => app.leave_attention("no hunks matched earlier commits in this stack"),
                        Err(err) => app.leave_error(format!("fixorb: {err:#}")),
                    }
                }
                Effect::Squash { source, target } => {
                    fill_repository.retain = false;
                    fill_repository.retained = None;
                    let result = (|| {
                        let graph = history_graph
                            .as_ref()
                            .ok_or_raise(|| message("squashing requires a completed history graph"))?;
                        let mut repository = open_repository(&repository_path, repository_is_bare, false)
                            .or_raise(|| message("could not open repository to squash commits"))?;
                        repository.object_cache_size(None);
                        let plan = edit::rebase::squash_plan(&repository, graph, source, target)?;
                        run_rebase_plan(terminal, repository.into_sync(), graph, plan, &revisions)
                    })();
                    match result {
                        Ok(edit::rebase::PlanPerform::Complete(outcome)) => {
                            let combined = outcome.map(target).unwrap_or(target);
                            let message = outcome.notice.unwrap_or_else(|| {
                                format!(
                                    "squashed {} into {}",
                                    source.to_hex_with_len(7),
                                    combined.to_hex_with_len(7),
                                )
                            });
                            let changes = outcome.ref_changes;
                            leave_recorded_success(
                                &mut app,
                                &repository_path,
                                repository_is_bare,
                                "squash commits",
                                &changes,
                                message,
                            );
                            app.select_commit_after_refresh(combined);
                            invalidate_worktree_changes(&mut worktree_changes);
                            refresh_pending = true;
                        }
                        Ok(edit::rebase::PlanPerform::Conflict(conflict)) => {
                            let id = conflict.commit();
                            preview_todo_rebase_conflict(
                                &mut app,
                                &conflict,
                                &authors,
                                &ref_snapshot.view_tips,
                                &ref_snapshot.hidden_tips,
                            )?;
                            app.arm_rebase_conflict(id);
                            app.select_commit(id);
                            pending_todo_operation = "squash";
                            pending_todo_rebase_conflict = Some(conflict);
                        }
                        Err(err) => app.leave_error(format!("squash: {err:#}")),
                    }
                }
                effect @ (Effect::Transplant(_) | Effect::PasteInsert { .. }) => {
                    fill_repository.retain = false;
                    fill_repository.retained = None;
                    let transplanting = matches!(effect, Effect::Transplant(_));
                    let result = run_with_todo_progress(terminal, |report| {
                        report(edit::rebase::Progress::default());
                        let mut repository = open_repository(&repository_path, repository_is_bare, false)
                            .or_raise(|| message("could not open repository to transplant commits"))?;
                        repository.object_cache_size(None);
                        let graph;
                        let plan = match &effect {
                            Effect::Transplant(request) => {
                                let current = history::snapshot(&repository, &revisions, &hide, false)?;
                                gix::error::ensure!(
                                    tree_selection_refs.as_ref() == Some(&current),
                                    "tree selection is stale: references or HEAD changed; select the source again"
                                );
                                graph = edit::loaded_explicit_view_graph(&repository, &revisions, &hide)?;
                                let plan = edit::transplant::plan(
                                    &repository,
                                    &graph,
                                    request,
                                    graph.is_read_only(request.destination),
                                )?;
                                gix::error::ensure!(
                                    tree_selection_refs.as_ref()
                                        == Some(&history::snapshot(&repository, &revisions, &hide, false)?),
                                    "tree selection is stale: references changed while preparing the rebase"
                                );
                                plan
                            }
                            Effect::PasteInsert {
                                source,
                                target,
                                target_is_read_only,
                            } => {
                                let graph_revisions = [
                                    OsString::from("HEAD"),
                                    OsString::from(source.to_string()),
                                    OsString::from(target.to_string()),
                                ];
                                graph = edit::loaded_explicit_view_graph(&repository, &graph_revisions, &[])?;
                                edit::rebase::copy_insert_plan(
                                    &repository,
                                    &graph,
                                    *source,
                                    *target,
                                    *target_is_read_only,
                                )?
                            }
                            _ => unreachable!("only transplant and paste effects enter this arm"),
                        };
                        edit::rebase::perform_plan_with_progress(
                            &repository,
                            &graph,
                            plan,
                            edit::rebase::CheckoutOptions {
                                revisions: &revisions,
                                ..Default::default()
                            },
                            report,
                        )
                    });
                    if transplanting {
                        app.cancel_tree_selection();
                        tree_selection_refs = None;
                    }
                    match result {
                        Ok(edit::rebase::PlanPerform::Complete(outcome)) => {
                            let selected = outcome
                                .selected
                                .ok_or_raise(|| message("transplant did not select its result"))?;
                            let message = outcome.notice.unwrap_or_else(|| {
                                format!(
                                    "{} {}",
                                    if transplanting { "transplanted" } else { "copied" },
                                    selected.to_hex_with_len(7)
                                )
                            });
                            leave_recorded_success(
                                &mut app,
                                &repository_path,
                                repository_is_bare,
                                if transplanting {
                                    "transplant commits"
                                } else {
                                    "copy-insert commit"
                                },
                                &outcome.ref_changes,
                                message,
                            );
                            app.select_commit_after_refresh(selected);
                            invalidate_worktree_changes(&mut worktree_changes);
                            refresh_pending = true;
                        }
                        Ok(edit::rebase::PlanPerform::Conflict(conflict)) => {
                            let id = conflict.commit();
                            preview_todo_rebase_conflict(
                                &mut app,
                                &conflict,
                                &authors,
                                &ref_snapshot.view_tips,
                                &ref_snapshot.hidden_tips,
                            )?;
                            app.arm_rebase_conflict(id);
                            app.select_commit(id);
                            pending_todo_operation = if transplanting {
                                "transplant"
                            } else {
                                "copy-insert commit"
                            };
                            pending_todo_rebase_conflict = Some(conflict);
                        }
                        Err(err) => app.leave_error(format!("transplant: {err:#}")),
                    }
                }
                Effect::StartReview { tip, base } => {
                    fill_repository.retain = false;
                    fill_repository.retained = None;
                    let result = history_graph
                        .as_ref()
                        .ok_or_raise(|| message("review requires a completed history graph"))
                        .and_then(|graph| edit::review::start(&repository_path, repository_is_bare, graph, tip, base));
                    match result {
                        Ok(started) => {
                            app.dismiss_undo_position();
                            let commit = started.commit;
                            let (message, checkout_succeeded) = match started.checkout_error {
                                None => (
                                    format!(
                                        "started review {} at {}",
                                        started.reference.shorten(),
                                        commit.to_hex_with_len(7)
                                    ),
                                    true,
                                ),
                                Some(err) => (
                                    format!(
                                        "prepared review {} at {commit}; checkout did not complete: {err:#}; clean the index and worktree, then switch to the review commit",
                                        started.reference.shorten()
                                    ),
                                    false,
                                ),
                            };
                            match clear_undo_history(&repository_path, repository_is_bare) {
                                Ok(()) if checkout_succeeded => app.leave_success(message),
                                Ok(()) => app.leave_attention(message),
                                Err(err) => app.leave_attention(format!("{message}; undo history: {err:#}")),
                            }
                            if checkout_succeeded {
                                app.select_commit_after_refresh(commit);
                            }
                            invalidate_worktree_changes(&mut worktree_changes);
                            refresh_pending = true;
                        }
                        Err(err) => app.leave_error(format!("review: {err:#}")),
                    }
                }
                Effect::FinishReview { review: id, return_to } => {
                    fill_repository.retain = false;
                    fill_repository.retained = None;
                    let result = history_graph
                        .as_ref()
                        .ok_or_raise(|| message("finishing review requires a completed history graph"))
                        .and_then(|graph| {
                            run_with_todo_progress(terminal, |report| {
                                let mut repo = open_repository(&repository_path, repository_is_bare, false)
                                    .or_raise(|| message("could not open repository to finish review"))?;
                                repo.object_cache_size(None);
                                edit::review::finish_with_progress(
                                    repo,
                                    graph,
                                    id,
                                    return_to,
                                    edit::rebase::CheckoutOptions {
                                        revisions: &revisions,
                                        ..Default::default()
                                    },
                                    report,
                                )
                            })
                        });
                    match result {
                        Ok(edit::review::Finish::Complete(finished)) => {
                            let mut message = format!("finished review as {}", finished.commit.to_hex_with_len(7));
                            if let Some(notice) = finished.outcome.notice {
                                message = format!("{message}; {notice}");
                            }
                            leave_recorded_success(
                                &mut app,
                                &repository_path,
                                repository_is_bare,
                                "finish review",
                                &finished.outcome.ref_changes,
                                message,
                            );
                            app.select_commit_after_refresh(finished.outcome.selected.unwrap_or(finished.commit));
                            invalidate_worktree_changes(&mut worktree_changes);
                            refresh_pending = true;
                        }
                        Ok(edit::review::Finish::SelectReturn { tip }) => {
                            if !app.select_review_return(id, tip) {
                                app.leave_error(
                                    "finish review: no visible return commit descends from the reviewed tip",
                                );
                            }
                        }
                        Ok(edit::review::Finish::Conflict(rebase)) => {
                            let conflict = edit::time_travel::Conflict::from_rebase(rebase, &revisions, false);
                            let original = conflict.original();
                            app.arm_rebase_conflict(original);
                            app.select_commit(original);
                            pending_rebase_conflict = Some(conflict);
                        }
                        Err(err) => app.leave_error(format!("finish review: {err:#}")),
                    }
                }
                Effect::Attach => {
                    fill_repository.retain = false;
                    fill_repository.retained = None;
                    match edit::time_travel::attach_reporting(&repository_path, repository_is_bare, &revisions, false) {
                        Ok((notice, changes)) => {
                            leave_recorded_success(
                                &mut app,
                                &repository_path,
                                repository_is_bare,
                                "attach HEAD",
                                &changes,
                                notice,
                            );
                            refresh_pending = true;
                        }
                        Err(err) => app.leave_error(format!("attach: {err:#}")),
                    }
                }
                Effect::TimeTravel { id, stash } => {
                    fill_repository.retain = false;
                    fill_repository.retained = None;
                    let review_roots: Vec<_> = app.rows.iter().filter(|row| row.is_review).map(|row| row.id).collect();
                    app.begin_time_travel_animation();
                    let result = history_graph
                        .as_ref()
                        .ok_or_raise(|| message("time-travel requires a completed history graph"))
                        .and_then(|graph| {
                            let repository = open_fill_repository(&repository_path, repository_is_bare)
                                .or_raise(|| message("could not open repository for time-travel animation"))?;
                            run_with_rebase_selection(
                                |report| {
                                    edit::time_travel::perform_reporting_rebased(
                                        &repository_path,
                                        repository_is_bare,
                                        id,
                                        graph,
                                        &review_roots,
                                        &revisions,
                                        edit::time_travel::Options {
                                            stash,
                                            ..Default::default()
                                        },
                                        report,
                                    )
                                },
                                |id| {
                                    app.select_commit_for_time_travel(id);
                                    let area = resized_terminal_area(terminal)
                                        .or_raise(|| message("could not resize the terminal before drawing"))?;
                                    let history_area = picker
                                        .as_ref()
                                        .map_or(area, |picker| worktrunk::areas(area, picker.display_row_count())[1]);
                                    let render_rows = history_area.height.saturating_sub(1) as usize;
                                    load_visible_history_metadata(&repository, &mut app, &authors, render_rows)?;
                                    let message = commit_message.as_ref().map(|(_, message)| message.as_bstr());
                                    let tree = tree_changes.as_ref().map(|(_, changes)| changes);
                                    let worktree = worktree_changes
                                        .as_ref()
                                        .filter(|(marker, _)| *marker == WORKTREE_STATUS_CURRENT)
                                        .map(|(_, changes)| changes);
                                    {
                                        let mut frame = terminal.get_frame();
                                        let area = frame.area();
                                        let [list, history] =
                                            picker.as_ref().map_or([Rect::default(), area], |picker| {
                                                worktrunk::areas(area, picker.display_row_count())
                                            });
                                        if let Some(picker) = picker.as_deref_mut() {
                                            worktrunk::draw(&mut frame, list, picker, *picker_focused);
                                        }
                                        ui::draw_with_worktree(
                                            &mut frame,
                                            history,
                                            &mut app,
                                            &decorations,
                                            &mailmap,
                                            message,
                                            tree,
                                            worktree,
                                        );
                                        prepare_terminal_frame(&mut frame);
                                    }
                                    terminal
                                        .apply_buffer_with_cursor(None)
                                        .or_raise(|| gix::error::message("could not draw time-travel animation"))?;
                                    Ok(())
                                },
                            )
                        });
                    app.finish_time_travel_animation();
                    match result {
                        Ok(edit::time_travel::Perform::Complete {
                            notice: Some(notice),
                            selected,
                            ref_changes,
                            ..
                        }) => {
                            tracing::info!(selected = %id, %notice, "completed time-travel action");
                            leave_recorded_success(
                                &mut app,
                                &repository_path,
                                repository_is_bare,
                                "time travel",
                                &ref_changes,
                                notice,
                            );
                            app.select_commit_after_refresh(selected);
                            invalidate_worktree_changes(&mut worktree_changes);
                            refresh_pending = true;
                        }
                        Ok(edit::time_travel::Perform::Complete {
                            notice: None,
                            selected,
                            ref_changes,
                            ..
                        }) => {
                            if !ref_changes.is_empty() {
                                app.select_commit_after_refresh(selected);
                                leave_recorded_success(
                                    &mut app,
                                    &repository_path,
                                    repository_is_bare,
                                    "time travel",
                                    &ref_changes,
                                    "time-travelled",
                                );
                                invalidate_worktree_changes(&mut worktree_changes);
                                refresh_pending = true;
                            }
                        }
                        Ok(edit::time_travel::Perform::Conflict(conflict)) => {
                            let original = conflict.original();
                            app.arm_rebase_conflict(original);
                            app.select_commit(original);
                            pending_rebase_conflict = Some(conflict);
                        }
                        Err(err) => {
                            app.leave_error(format!("time-travel: {err:#}"));
                            invalidate_worktree_changes(&mut worktree_changes);
                            refresh_pending = true;
                        }
                    }
                }
                Effect::TogglePin(id) => {
                    fill_repository.retain = false;
                    fill_repository.retained = None;
                    match edit::time_travel::toggle_pin_reporting(&repository_path, repository_is_bare, id) {
                        Ok((edit::time_travel::PinToggle::Removed(count), changes)) => {
                            leave_recorded_success(
                                &mut app,
                                &repository_path,
                                repository_is_bare,
                                "unpin commit",
                                &changes,
                                format!("removed {count} pin{}", if count == 1 { "" } else { "s" }),
                            );
                            app.select_commit_after_refresh(id);
                            refresh_pending = true;
                        }
                        Ok((edit::time_travel::PinToggle::Created, changes)) => {
                            leave_recorded_success(
                                &mut app,
                                &repository_path,
                                repository_is_bare,
                                "pin commit",
                                &changes,
                                "pinned selected commit",
                            );
                            app.select_commit_after_refresh(id);
                            refresh_pending = true;
                        }
                        Err(err) => app.leave_error(format!("toggle pin: {err:#}")),
                    }
                }
                Effect::ToggleTodo(id) => {
                    fill_repository.retain = false;
                    fill_repository.retained = None;
                    let result = open_repository(&repository_path, repository_is_bare, false)
                        .or_raise(|| message("could not open repository to update the enrichment"))
                        .and_then(|repo| tracked_ref_update(&repo, enrich::REF_NAME, |repo| enrich::toggle(repo, id)));
                    match result {
                        Ok((enrichment, changes)) => {
                            let enabled = enrichment.todo;
                            app.clear_enrichments();
                            app.set_enrichment(id, enrichment);
                            leave_tracked_success(
                                &mut app,
                                &repository_path,
                                repository_is_bare,
                                "toggle todo",
                                changes,
                                if enabled {
                                    "marked commit todo"
                                } else {
                                    "cleared commit todo"
                                },
                            );
                        }
                        Err(err) => app.leave_error(format!("todo: {err:#}")),
                    }
                }
                Effect::ToggleChecksPass(id) => {
                    fill_repository.retain = false;
                    fill_repository.retained = None;
                    let result = open_repository(&repository_path, repository_is_bare, false)
                        .or_raise(|| message("could not open repository to update the tree enrichment"))
                        .and_then(|repo| {
                            tracked_ref_update(&repo, enrich::TREE_REF_NAME, |repo| {
                                enrich::toggle_checks_pass(repo, id)
                            })
                        });
                    match result {
                        Ok((enrichment, changes)) => {
                            let enabled = enrichment.checks_pass.is_some();
                            app.clear_enrichments();
                            leave_tracked_success(
                                &mut app,
                                &repository_path,
                                repository_is_bare,
                                "toggle checks-pass",
                                changes,
                                if enabled {
                                    "marked tree checks-pass"
                                } else {
                                    "cleared tree checks-pass"
                                },
                            );
                        }
                        Err(err) => app.leave_error(format!("checks-pass: {err:#}")),
                    }
                }
                Effect::ToggleRefackiewed(id) => {
                    fill_repository.retain = false;
                    fill_repository.retained = None;
                    let result = run_with_todo_progress(terminal, |report| {
                        let repository = open_repository(&repository_path, repository_is_bare, false)
                            .or_raise(|| message("could not open repository to mark the patch"))?;
                        edit::enrich::refackiewed(&repository, history_graph.as_ref(), id, None, report)
                    });
                    match result {
                        Ok(outcome) => {
                            let enabled = outcome.enrichment.refackiewed;
                            app.clear_enrichments();
                            app.set_patch_enrichment(
                                outcome.selected,
                                app::PatchEnrichmentState::Fresh { refackiewed: enabled },
                            );
                            leave_recorded_success(
                                &mut app,
                                &repository_path,
                                repository_is_bare,
                                if enabled {
                                    "mark patch refackiewed"
                                } else {
                                    "clear patch refackiewed"
                                },
                                &outcome.ref_changes,
                                outcome.notice.unwrap_or_else(|| {
                                    if enabled {
                                        "marked patch refackiewed"
                                    } else {
                                        "cleared patch refackiewed"
                                    }
                                    .into()
                                }),
                            );
                            if outcome.selected != id {
                                app.select_commit_after_refresh(outcome.selected);
                                refresh_pending = true;
                            }
                        }
                        Err(err) => app.leave_error(format!("refackiewed: {err:#}")),
                    }
                }
                Effect::EditNote(id) => {
                    fill_repository.retain = false;
                    fill_repository.retained = None;
                    match edit_note(terminal, &repository_path, repository_is_bare, id, enhanced_keyboard) {
                        Ok(Some((enrichment, changes))) => {
                            let has_note = enrichment.note.is_some();
                            app.clear_enrichments();
                            app.set_enrichment(id, enrichment);
                            leave_tracked_success(
                                &mut app,
                                &repository_path,
                                repository_is_bare,
                                "edit commit note",
                                changes,
                                if has_note { "saved note" } else { "cleared note" },
                            );
                        }
                        Ok(None) => {}
                        Err(err) => app.leave_error(format!("note: {err:#}")),
                    }
                }
                Effect::EditGitNote(id) => {
                    fill_repository.retain = false;
                    fill_repository.retained = None;
                    match edit_git_note(terminal, &repository_path, repository_is_bare, id, enhanced_keyboard) {
                        Ok(Some((saved, changes))) => {
                            app.clear_notes(id);
                            leave_tracked_success(
                                &mut app,
                                &repository_path,
                                repository_is_bare,
                                "edit Git note",
                                changes,
                                if saved { "saved Git note" } else { "cleared Git note" },
                            );
                        }
                        Ok(None) => {}
                        Err(err) => app.leave_error(format!("Git note: {err:#}")),
                    }
                }
                Effect::ForgeSync => {
                    if let Err(err) = open_repository(&repository_path, repository_is_bare, false)
                        .and_then(|repo| forge_monitor.sync_now(&repo, &mut app.forge_ci))
                    {
                        let notice = format!("forge sync: {err:#}");
                        if ref_tree.is_active() {
                            ref_tree.leave_error(notice);
                        } else {
                            app.leave_error(notice);
                        }
                    }
                }
                Effect::Push(branch) => {
                    let remote = open_repository(&repository_path, repository_is_bare, false)
                        .or_raise(|| message("could not open repository to select a push remote"))
                        .map(|repository| {
                            let remote = push_remote_name(&repository, branch.as_bstr());
                            let directory = repository.workdir().unwrap_or(repository.git_dir()).to_owned();
                            (directory, remote)
                        });
                    match remote {
                        Ok((directory, remote)) => {
                            app.start_background_task(format!("pushing {branch} to {remote}…"));
                            background_task = Some(start_push_worker(PushRequest {
                                repository_path: directory,
                                remote,
                                branch,
                                hidden_tips: if app.show_hidden {
                                    Vec::new()
                                } else {
                                    ref_snapshot.hidden_tips.clone()
                                },
                                lease: None,
                            }));
                        }
                        Err(err) => app.leave_error(format!("push: {err:#}")),
                    }
                }
                #[cfg(feature = "blocking-network-client")]
                Effect::Fetch(remote) => {
                    let label = format!("fetching {remote}…");
                    app.start_background_task(label);
                    background_task = Some(start_fetch_worker(
                        repository_path.clone(),
                        repository_is_bare,
                        remote,
                        app.rows.iter().map(|row| row.id).collect(),
                    ));
                }
                Effect::VerifySignatures(ids) => {
                    verification_receiver = Some(start_signature_verification(
                        repository_path.clone(),
                        repository_is_bare,
                        ids,
                    ));
                }
                Effect::Quit if background_task.as_ref().is_some_and(|worker| worker.kind.blocks_exit()) => {
                    app.leave_attention("worktree removal is still running; wait for it to finish");
                }
                Effect::Quit if force_quit => return Ok(EventLoopExit::Quit(None)),
                Effect::Quit => {
                    normal_quit = true;
                    return Ok(EventLoopExit::Quit(None));
                }
            }
        }
    })();
    if normal_quit || interrupt::requested() {
        if let Err(err) = recover_event_loop_repository(
            &mut repository_path,
            &common_dir,
            &mut repository_is_bare,
            std::env::current_dir().ok().as_deref(),
        ) {
            tracing::warn!(error = %err, "could not recover repository before exit bookkeeping");
        }
        if let Some(conflict) = pending_rebase_conflict.take() {
            let mut changes = conflict.into_ref_changes();
            if let Err(err) = record_and_clear_pending_undo(
                &repository_path,
                repository_is_bare,
                "time travel before conflict",
                &mut changes,
            ) {
                tracing::warn!(error = %err, "could not record suspended conflict before exit");
            }
        }
        if let Some(mut pending) = pending_conflict_resolution.take()
            && let Err(err) = record_and_clear_pending_undo(
                &repository_path,
                repository_is_bare,
                "materialize time-travel conflict",
                &mut pending.ref_changes,
            )
        {
            tracing::warn!(error = %err, "could not record materialized conflict before exit");
        }
        // Accepted pauses are already persisted; quitting only discards a transient preview.
        drop(pending_todo_rebase_conflict.take());
    }
    if interrupt::requested() {
        cancel_history();
        return Ok(EventLoopExit::Quit(None));
    }
    result
}

fn start_lane_worker(rows: app::LaneInput) -> mpsc::Receiver<(Vec<SharedCommitRow>, app::Graph, Duration)> {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(gix::trace::in_thread(move || {
        let _ = sender.send(app::compute_lanes(rows));
    }));
    receiver
}

fn start_push_worker(mut request: PushRequest) -> BackgroundWorker {
    let (sender, receiver) = mpsc::channel();
    let join = std::thread::spawn(gix::trace::in_thread(move || {
        let completion = match push_branch(
            &request.repository_path,
            request.remote.as_bstr(),
            request.branch.as_bstr(),
            &request.hidden_tips,
            request.lease.as_ref().map(|lease| lease.as_bstr()),
        ) {
            Ok(PushOutcome::Pushed(message)) => Ok(BackgroundCompletion::Success(message)),
            Ok(PushOutcome::NeedsForce(lease)) => {
                request.lease = Some(lease);
                Ok(BackgroundCompletion::PushNeedsForce(request))
            }
            Err(err) => Err(err),
        };
        let _ = sender.send(completion);
    }));
    BackgroundWorker {
        receiver,
        progress: None,
        kind: BackgroundTaskKind::References,
        join: Some(join),
    }
}

#[cfg(feature = "blocking-network-client")]
fn start_fetch_worker(
    repository_path: PathBuf,
    bare: bool,
    remote: BString,
    visible_commits: std::collections::HashSet<gix::ObjectId>,
) -> BackgroundWorker {
    let (sender, receiver) = mpsc::channel();
    let tree = gix::progress::tree::Root::new();
    let worker_tree = Arc::clone(&tree);
    let label = format!("fetching {remote}");
    std::thread::spawn(gix::trace::in_thread(move || {
        let _ = sender.send(
            fetch_remote(&repository_path, bare, remote.as_bstr(), &visible_commits, worker_tree)
                .map(BackgroundCompletion::Success),
        );
    }));
    BackgroundWorker {
        receiver,
        progress: Some(BackgroundProgressSource {
            tree,
            label,
            kind: BackgroundProgressKind::Fetch,
        }),
        kind: BackgroundTaskKind::References,
        join: None,
    }
}

fn start_pull_requests_worker(path: PathBuf, bare: bool, repository: github::Repository) -> BackgroundWorker {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(gix::trace::in_thread(move || {
        let _ = sender.send(github::refresh(&path, bare, repository).map(BackgroundCompletion::PullRequests));
    }));
    BackgroundWorker {
        receiver,
        progress: None,
        kind: BackgroundTaskKind::PullRequests,
        join: None,
    }
}

fn start_remove_worktree_worker(
    common_dir: PathBuf,
    target: PathBuf,
    label: String,
    force: gix::worktree::remove::Force,
) -> BackgroundWorker {
    let (sender, receiver) = mpsc::channel();
    let tree = gix::progress::tree::Root::new();
    let worker_tree = Arc::clone(&tree);
    let progress_label = format!("removing {label}");
    let join = std::thread::spawn(gix::trace::in_thread(move || {
        let _ = sender.send(remove_worktree(&common_dir, &target, &label, force, worker_tree));
    }));
    BackgroundWorker {
        receiver,
        progress: Some(BackgroundProgressSource {
            tree,
            label: progress_label,
            kind: BackgroundProgressKind::RemoveWorktree,
        }),
        kind: BackgroundTaskKind::RemoveWorktree,
        join: Some(join),
    }
}

fn remove_worktree(
    common_dir: &Path,
    target: &Path,
    label: &str,
    force: gix::worktree::remove::Force,
    progress: Arc<gix::progress::tree::Root>,
) -> Result<BackgroundCompletion> {
    let mut repository =
        open_repository(common_dir, true, false).or_raise(|| message("could not open the common repository"))?;
    let progress = progress.add_child("worktree removal");
    let target = repository
        .prepare_remove_worktree(target)
        .or_raise(|| message!("could not resolve worktree {label}"))?;
    let branch_cleanup = target
        .repository()
        .or_raise(|| message("could not open the worktree to inspect its branch"))
        .and_then(|worktree| worktrunk::remove::branch_cleanup_for_repository(&worktree, false));
    target
        .remove(force, progress)
        .or_raise(|| message!("could not remove worktree {label}"))?;
    let (branch, expected) = match branch_cleanup {
        Ok(Some(cleanup)) => cleanup,
        Ok(None) => {
            return Ok(BackgroundCompletion::Success(format!("removed worktree {label}")));
        }
        Err(err) => {
            return Ok(BackgroundCompletion::Attention(format!(
                "removed worktree {label}; branch cleanup was skipped: {err:#}"
            )));
        }
    };
    match worktrunk::remove::delete_branch(&mut repository, (branch, expected)) {
        worktrunk::remove::BranchCleanupOutcome::Deleted(branch) => Ok(BackgroundCompletion::Success(format!(
            "removed worktree {label} and branch {branch}"
        ))),
        worktrunk::remove::BranchCleanupOutcome::DeletedWithWarning { branch, warning } => {
            Ok(BackgroundCompletion::Attention(format!(
                "removed worktree {label} and branch {branch}; branch configuration cleanup failed: {warning}"
            )))
        }
        worktrunk::remove::BranchCleanupOutcome::Retained { branch, reason } => Ok(BackgroundCompletion::Attention(
            format!("removed worktree {label}; kept branch {branch}: {reason}"),
        )),
    }
}

#[cfg(feature = "blocking-network-client")]
fn fetch_remote(
    repository_path: &Path,
    bare: bool,
    remote_name: &BStr,
    visible_commits: &std::collections::HashSet<gix::ObjectId>,
    progress_tree: Arc<gix::progress::tree::Root>,
) -> Result<String> {
    use gix::remote::fetch::{Status, refs::update::Mode};

    let mut phase = progress_tree.add_child_with_id("setup", *b"TIXF");
    phase.init(Some(100), gix::progress::steps());
    let mut repository =
        open_repository(repository_path, bare, false).or_raise(|| message("could not open repository"))?;
    repository.object_cache_size_if_unset(OBJECT_CACHE_SIZE);
    repository
        .config_snapshot_mut()
        .set_raw_value("gitoxide.credentials.terminalPrompt", "false")
        .or_raise(|| message("could not disable terminal credential prompts"))?;
    let remote = repository
        .find_fetch_remote(Some(remote_name))
        .or_raise(|| message!("could not find fetch remote {remote_name}"))?;
    phase.set(5);
    phase.set_name("connect/auth");
    let connection = remote
        .connect(gix::remote::Direction::Fetch)
        .or_raise(|| message!("could not connect to {remote_name}"))?;
    phase.set(10);
    phase.set_name("refs/negotiation");
    let mut progress = phase.add_child("fetch");
    let fetch = connection
        .prepare_fetch(&mut progress, Default::default())
        .or_raise(|| message!("could not prepare fetch from {remote_name}"))?;
    phase.set(15);
    phase.set_name("remote enumeration");
    let outcome = fetch
        .receive(&mut progress, &gix::interrupt::is_triggered)
        .or_raise(|| message!("could not fetch from {remote_name}"))?;
    phase.set(95);
    phase.set_name("finalizing refs");
    if !visible_commits.is_empty() {
        let (Status::Change { update_refs, .. } | Status::NoPackReceived { update_refs, .. }) = outcome.status;
        for update in &update_refs.updates {
            if !matches!(update.mode, Mode::New | Mode::FastForward | Mode::Forced) {
                continue;
            }
            let Some(edit) = update.edit_index.and_then(|index| update_refs.edits.get(index)) else {
                continue;
            };
            let mut reference = repository.find_reference(edit.name.as_ref())?;
            let commit_id = reference.peel_to_id()?;
            if commit_id.object()?.kind != gix::objs::Kind::Commit {
                continue;
            }
            for ancestor in repository.rev_walk([commit_id]).all()? {
                let ancestor = ancestor.or_raise(|| message("could not traverse fetched history for pinning"))?;
                if visible_commits.contains(&ancestor.id) {
                    edit::time_travel::create_or_reuse_pin(
                        &repository,
                        gix::refs::Target::Symbolic(edit.name.clone()),
                        commit_id.detach(),
                        "tix fetch",
                    )?;
                    break;
                }
            }
        }
    }
    Ok(format!("fetched {remote_name}"))
}

fn push_branch(
    repository_path: &Path,
    remote: &BStr,
    branch: &BStr,
    hidden_tips: &[gix::ObjectId],
    force_lease: Option<&BStr>,
) -> Result<PushOutcome> {
    let (mut refspec, cached_lease, destination) = {
        let repository = open_repository(repository_path, false, false)?;
        let branch_name = gix::refs::Category::LocalBranch.to_full_name(branch).or_error()?;
        let upstream = (repository
            .branch_remote_name(branch, gix::remote::Direction::Fetch)
            .is_some_and(|name| name.as_bstr() == remote))
        .then(|| repository.branch_remote_ref_name(branch_name.as_ref(), gix::remote::Direction::Fetch))
        .flatten()
        .transpose()?;
        if let Some(upstream) = upstream {
            gix::error::ensure!(
                !upstream.as_bstr().starts_with(b"refs/pull/"),
                "this PR branch is read-only; pushing to GitHub's PR refs is not supported"
            );
            let mut refspec = branch_name.as_bstr().to_owned();
            refspec.push(b':');
            refspec.extend_from_slice(upstream.as_bstr());
            let lease = if force_lease.is_none() {
                repository
                    .config_snapshot()
                    .string_by("branch", Some(branch), "tixPullRequest")
                    .filter(|name| name.starts_with(b"refs/tix/github/"))
                    .map(|name| {
                        let mut reference = repository.find_reference(name.as_bstr())?;
                        Ok::<_, Error>(push_lease(upstream.as_bstr(), Some(reference.peel_to_id()?.detach())))
                    })
                    .transpose()?
            } else {
                None
            };
            (refspec, lease, upstream.as_bstr().to_owned())
        } else {
            (branch.to_owned(), None, branch_name.as_bstr().to_owned())
        }
    };
    let retry_lease = || -> Result<BString> {
        if let Some(lease) = cached_lease.as_ref() {
            return Ok(lease.clone());
        }
        let repository = open_repository(repository_path, false, false)?;
        let push_remote = repository.find_fetch_remote(Some(remote))?;
        if push_remote.name().is_none() {
            let url = push_remote
                .url(gix::remote::Direction::Push)
                .ok_or_raise(|| message("the push remote has no URL"))?
                .to_bstring();
            observe_push_lease(repository_path, url.as_bstr(), destination.as_bstr())
        } else {
            Ok("--force-with-lease".into())
        }
    };
    let mut validated_lease = None;
    let _source_locks = if hidden_tips.is_empty() {
        Vec::new()
    } else {
        let mut repository = open_repository(repository_path, false, false)
            .or_raise(|| message("could not open repository to validate push"))?;
        // Native Git resolves local push sources outside the server-side ref namespace.
        repository.clear_namespace();
        repository.objects.ignore_replacements = true;
        repository.object_cache_size_if_unset(OBJECT_CACHE_SIZE);
        let mut name = gix::refs::Category::LocalBranch.to_full_name(branch).or_error()?;
        let mut locks = Vec::new();
        let commit_id = loop {
            // Lock each symbolic link before reading it, then its referent, so Git
            // must push the same commit whose ancestry is validated below.
            let (directory, relative) = match name.category_and_short_name() {
                Some((gix::refs::Category::MainRef | gix::refs::Category::MainPseudoRef, short)) => {
                    (repository.common_dir(), short)
                }
                Some((gix::refs::Category::LinkedRef { .. }, short))
                    if !<&gix::refs::FullNameRef>::try_from(short)
                        .or_error()?
                        .category()
                        .is_some_and(|category| category.is_worktree_private()) =>
                {
                    (repository.common_dir(), short)
                }
                Some((category, _))
                    if category.is_worktree_private()
                        && !matches!(category, gix::refs::Category::LinkedPseudoRef { .. }) =>
                {
                    (repository.git_dir(), name.as_bstr())
                }
                _ => (repository.common_dir(), name.as_bstr()),
            };
            locks.push(
                gix::lock::Marker::acquire_to_hold_resource(
                    directory.join(gix::path::from_bstr(relative)?),
                    gix::lock::acquire::Fail::Immediately,
                    Some(directory.to_owned()),
                    Default::default(),
                )
                .or_raise(|| message!("cannot push {branch}: could not lock {name}"))?,
            );
            let mut reference = repository.find_reference(name.as_bstr())?;
            match reference.target() {
                gix::refs::TargetRef::Symbolic(target) => name = target.to_owned(),
                gix::refs::TargetRef::Object(_) => break reference.peel_to_id()?,
            }
        };
        if let Some(pending_commit_id) = pending_push_commit(&repository, commit_id.detach(), hidden_tips, None)? {
            let lease_for_retry = force_lease.is_none().then(retry_lease);
            let preview = run_git_push(repository_path, remote, refspec.as_bstr(), force_lease, true)?;
            if let Some(lease) = lease_for_retry
                && retryable_push_rejection(false, &preview.stdout)
            {
                return Ok(PushOutcome::NeedsForce(lease?));
            }
            let (mapping, destination, remote_commit_id) = preview
                .status
                .success()
                .then(|| preview_push_update(&preview.stdout, branch, commit_id.detach()))
                .flatten()
                .ok_or_raise(|| unfinished_push(branch, pending_commit_id))?;
            if let Some(pending_commit_id) =
                pending_push_commit(&repository, commit_id.detach(), hidden_tips, Some(remote_commit_id))?
            {
                bail!(unfinished_push(branch, pending_commit_id));
            }
            // Bind the exclusion to the same ref and tip that Git used in the dry run.
            refspec = mapping.into();
            validated_lease = Some(push_lease(destination, Some(remote_commit_id)));
        }
        locks
    };
    let active_lease = validated_lease.as_ref().map(|lease| lease.as_bstr()).or(force_lease);
    let lease_for_retry = active_lease.is_none().then(retry_lease).transpose()?;
    let output = run_git_push(repository_path, remote, refspec.as_bstr(), active_lease, false)?;
    if !output.status.success() {
        if let Some(lease) = lease_for_retry
            && retryable_push_rejection(false, &output.stdout)
        {
            return Ok(PushOutcome::NeedsForce(lease));
        }
        let stdout = output.stdout.trim();
        let stderr = output.stderr.trim();
        let detail = if stdout.is_empty() {
            stderr.to_str_lossy().into_owned()
        } else if stderr.is_empty() {
            stdout.to_str_lossy().into_owned()
        } else {
            format!("{}\n{}", stdout.to_str_lossy(), stderr.to_str_lossy())
        };
        if detail.is_empty() {
            bail!("git push {remote} {branch} failed with {}", output.status);
        }
        bail!("git push {remote} {branch} failed with {}: {}", output.status, detail);
    }
    Ok(PushOutcome::Pushed(format!("pushed {branch} to {remote}")))
}

fn pending_push_commit(
    repository: &gix::Repository,
    commit_id: gix::ObjectId,
    hidden_tips: &[gix::ObjectId],
    remote_commit_id: Option<gix::ObjectId>,
) -> Result<Option<gix::ObjectId>> {
    for info in repository
        .rev_walk([commit_id])
        .with_hidden(hidden_tips.iter().copied().chain(remote_commit_id))
        .all()?
    {
        let info = info.or_raise(|| message("could not traverse the branch being pushed"))?;
        let commit = info.object()?.decode()?.into_owned()?;
        if !edit::auto_merge::is_auto_merge(&commit) && edit::rebase::is_pending(&commit) {
            return Ok(Some(info.id));
        }
    }
    Ok(None)
}

fn unfinished_push(branch: &BStr, pending_commit_id: gix::ObjectId) -> gix::error::Message {
    message!(
        "cannot push {branch}: commit {} is not finalized; finish its rebase or conflict resolution before pushing",
        pending_commit_id.to_hex_with_len(7)
    )
}

fn run_git_push(
    repository_path: &Path,
    remote: &BStr,
    refspec: &BStr,
    lease: Option<&BStr>,
    dry_run: bool,
) -> Result<std::process::Output> {
    let mut command = git_command(repository_path);
    if dry_run {
        command.args(["-c", "core.abbrev=no"]);
    }
    command.args(["push", "--porcelain"]);
    if dry_run {
        command.args(["--dry-run", "--no-verify", "--recurse-submodules=no"]);
    }
    if let Some(lease) = lease {
        command.arg(gix::path::from_bstr(lease)?.as_ref());
    }
    command
        .arg("--")
        .arg(gix::path::from_bstr(remote)?.as_ref())
        .arg(gix::path::from_bstr(refspec)?.as_ref())
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .output()
        .or_raise(|| message("could not launch git push"))
}

fn preview_push_update<'a>(
    output: &'a [u8],
    branch: &BStr,
    commit_id: gix::ObjectId,
) -> Option<(&'a BStr, &'a BStr, gix::ObjectId)> {
    // shortcut: require one destination update, validate each update if multi-ref pushes need this exemption.
    let mut updates = output.lines().filter(|line| line.get(1) == Some(&b'\t'));
    let update = updates.next()?;
    if updates.next().is_some() {
        return None;
    }
    let (flag, rest) = update.split_once_str("\t")?;
    let (mapping, summary) = rest.split_once_str("\t")?;
    let (source, destination) = mapping.split_once_str(":")?;
    if source.strip_prefix(b"refs/heads/")? != branch
        || !destination.starts_with(b"refs/heads/")
        || <&gix::refs::FullNameRef>::try_from(destination.as_bstr()).is_err()
    {
        return None;
    }
    let remote_commit_id = match flag {
        b"=" => commit_id,
        b" " | b"+" => {
            let (old_id, summary) = summary.split_once_str("..")?;
            let new_id = summary.strip_prefix(b".").unwrap_or(summary);
            let new_id = new_id.split_str(" ").next()?;
            if gix::ObjectId::from_hex(new_id).ok()? != commit_id {
                return None;
            }
            gix::ObjectId::from_hex(old_id).ok()?
        }
        _ => return None,
    };
    Some((mapping.as_bstr(), destination.as_bstr(), remote_commit_id))
}

fn observe_push_lease(repository_path: &Path, remote: &BStr, destination: &BStr) -> Result<BString> {
    let output = git_command(repository_path)
        .args(["ls-remote", "--refs", "--"])
        .arg(gix::path::from_bstr(remote)?.as_ref())
        .arg(gix::path::from_bstr(destination)?.as_ref())
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .output()
        .or_raise(|| message("could not inspect the remote tip for a force-push lease"))?;
    gix::error::ensure!(
        output.status.success(),
        "could not inspect the remote tip: {}",
        output.stderr.to_str_lossy().trim()
    );
    let mut lines = output.stdout.lines();
    let commit_id = if let Some(line) = lines.next() {
        let (commit_id, name) = line
            .split_once_str("\t")
            .ok_or_raise(|| message("invalid ls-remote response"))?;
        gix::error::ensure!(
            name == destination && lines.next().is_none(),
            "ambiguous ls-remote response"
        );
        Some(gix::ObjectId::from_hex(commit_id).or_error()?)
    } else {
        None
    };
    Ok(push_lease(destination, commit_id))
}

fn push_lease(destination: &BStr, commit_id: Option<gix::ObjectId>) -> BString {
    let mut lease = BString::from("--force-with-lease=");
    lease.extend_from_slice(destination);
    lease.push(b':');
    if let Some(commit_id) = commit_id {
        lease.extend_from_slice(commit_id.to_hex().to_string().as_bytes());
    }
    lease
}

fn retryable_push_rejection(force_with_lease: bool, stdout: &[u8]) -> bool {
    !force_with_lease
        && stdout.split(|byte| *byte == b'\n').any(|line| {
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            let mut fields = line.split(|byte| *byte == b'\t');
            if fields.next() != Some(b"!".as_slice()) {
                return false;
            }
            let _ = fields.next();
            matches!(fields.next(), Some(status) if status == b"[rejected] (fetch first)"
                || status == b"[rejected] (non-fast-forward)"
                || status == b"[rejected] (needs force)")
        })
}

fn push_retry_input(event: &TerminalEvent) -> Option<PushRetryInput> {
    match event {
        TerminalEvent::Key(key) if key.kind != KeyEventKind::Release => match key.code {
            KeyCode::Enter => Some(PushRetryInput::Retry),
            KeyCode::Esc => Some(PushRetryInput::Cancel),
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => None,
            KeyCode::Char('q') if key.modifiers == KeyModifiers::NONE => None,
            _ => Some(PushRetryInput::Ignore),
        },
        TerminalEvent::FocusLost | TerminalEvent::FocusGained | TerminalEvent::Resize(_, _) => None,
        _ => Some(PushRetryInput::Ignore),
    }
}

fn report_background_task(app: &mut App, result: Result<BackgroundCompletion>) -> (bool, Option<PushRequest>) {
    app.finish_background_task();
    match result {
        Ok(BackgroundCompletion::Success(message)) => {
            app.leave_success(message);
            (true, None)
        }
        Ok(BackgroundCompletion::Attention(message)) => {
            app.leave_attention(message);
            (true, None)
        }
        Ok(BackgroundCompletion::PushNeedsForce(request)) => {
            app.leave_attention(PUSH_RETRY_PROMPT);
            (false, Some(request))
        }
        Ok(BackgroundCompletion::PullRequests(_)) => {
            unreachable!("PR results are handled before reporting background tasks")
        }
        Err(err) => {
            app.leave_error(format!("{err:#}"));
            (false, None)
        }
    }
}

fn scan_change_ids(
    repository_path: &Path,
    bare: bool,
    enabled: bool,
    rows: &[SharedCommitRow],
) -> Result<change_id::Scan> {
    if !enabled {
        return Ok(change_id::Scan::default());
    }
    let mut repository = open_repository(repository_path, bare, false)?;
    repository.object_cache_size_if_unset(OBJECT_CACHE_SIZE);
    change_id::scan(&repository, &rows.iter().map(|row| row.id).collect::<Vec<_>>())
}

fn change_id_scan_needed(app: &App) -> bool {
    app.has_hidden_filter && !app.show_hidden
}

type SignatureVerification = (gix::ObjectId, bool);

fn start_signature_verification(
    repository_path: PathBuf,
    bare: bool,
    ids: Vec<gix::ObjectId>,
) -> mpsc::Receiver<Vec<SignatureVerification>> {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(gix::trace::in_thread(move || {
        let results = match open_repository(&repository_path, bare, false) {
            Ok(mut repository) => {
                repository.object_cache_size(None);
                ids.into_iter()
                    .map(|id| {
                        let result = repository
                            .find_commit(id)
                            .or_raise(|| message("could not read signed commit"))
                            .and_then(|commit| {
                                commit
                                    .verify_signature()
                                    .or_raise(|| message("could not verify commit signature"))
                                    .and_then(|outcome| {
                                        outcome.ok_or_raise(|| message("commit no longer has a signature"))
                                    })
                            });
                        match result {
                            Ok(outcome) if outcome.is_valid() => (id, true),
                            Ok(_) | Err(_) => (id, false),
                        }
                    })
                    .collect()
            }
            Err(_) => ids.into_iter().map(|id| (id, false)).collect(),
        };
        let _ = sender.send(results);
    }));
    receiver
}

fn start_history(
    repository: gix::ThreadSafeRepository,
    revisions: &[OsString],
    hidden_revisions: &[OsString],
    include_worktrees: bool,
    authors: SharedAuthors,
) -> (impl Fn() + use<>, mpsc::Receiver<Result<Event>>) {
    let cancelled = Arc::new(AtomicBool::new(false));
    let worker_cancelled = Arc::clone(&cancelled);
    let (sender, receiver) = mpsc::channel();
    let revisions = revisions.to_vec();
    let hidden_revisions = hidden_revisions.to_vec();
    std::thread::spawn(gix::trace::in_thread(move || {
        let mut repository = repository.to_thread_local();
        repository.object_cache_size_if_unset(OBJECT_CACHE_SIZE);
        let result = history::load(
            &repository,
            &revisions,
            &hidden_revisions,
            include_worktrees,
            &authors,
            || worker_cancelled.load(Ordering::Relaxed),
            |event| sender.send(Ok(event)).is_ok(),
        );
        if let Err(err) = result {
            let _ = sender.send(Err(err));
        }
    }));
    (move || cancelled.store(true, Ordering::Relaxed), receiver)
}

fn start_worktree_metadata(
    repository_path: PathBuf,
    bare: bool,
    paths: Vec<PathBuf>,
    hidden: Vec<OsString>,
    mut graph: HistoryGraph,
) -> mpsc::Receiver<(HistoryGraph, Result<WorktreeMetadata>)> {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(gix::trace::in_thread(move || {
        let result = open_repository(&repository_path, bare, false).and_then(|mut repository| {
            repository.object_cache_size_if_unset(OBJECT_CACHE_SIZE);
            worktrunk::graph_metadata_for_paths(&repository, paths, &hidden, &mut graph)
        });
        let _ = sender.send((graph, result));
    }));
    receiver
}

#[expect(
    clippy::too_many_arguments,
    reason = "the worker owns each independent refresh input"
)]
fn start_history_refresh(
    repository_path: PathBuf,
    bare: bool,
    revisions: Vec<OsString>,
    hidden_revisions: Vec<OsString>,
    include_remote_refs: bool,
    mut expand: std::collections::HashSet<gix::ObjectId>,
    authors: SharedAuthors,
    mut graph: HistoryGraph,
    kind: RefreshKind,
) -> mpsc::Receiver<HistoryRefreshResult> {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(gix::trace::in_thread(move || {
        let result = open_repository(&repository_path, bare, true)
            .or_raise(|| message("could not reopen repository for history refresh"))
            .and_then(|mut repository| {
                repository.object_cache_size_if_unset(OBJECT_CACHE_SIZE);
                if include_remote_refs {
                    for reference in repository
                        .references()
                        .or_raise(|| message("could not open references"))?
                        .remote_branches()
                        .or_raise(|| message("could not iterate remote-tracking references"))?
                    {
                        let mut reference = match reference {
                            Ok(reference) => reference,
                            Err(err) if history::is_missing_ref(&err) => continue,
                            Err(err) => {
                                return Err(message!("could not read remote-tracking reference: {err}").raise());
                            }
                        };
                        let Ok(commit_id) = reference.peel_to_id() else {
                            continue;
                        };
                        if commit_id
                            .header()
                            .or_raise(|| message("could not inspect remote-tracking reference"))?
                            .kind()
                            == gix::object::Kind::Commit
                        {
                            expand.insert(commit_id.detach());
                        }
                    }
                }
                let history = graph.refresh(
                    &repository,
                    &revisions,
                    &hidden_revisions,
                    matches!(&kind, RefreshKind::RefTree { .. }),
                    &expand,
                    &authors,
                )?;
                let worktree = matches!(
                    &kind,
                    RefreshKind::WorktreePreview {
                        load_metadata: true,
                        ..
                    }
                )
                .then(|| {
                    worktrunk::graph_metadata(&repository, &graph, &history.refs).map_err(|err| format!("{err:#}"))
                });
                Ok(HistoryRefresh { history, worktree })
            });
        let _ = sender.send(HistoryRefreshResult {
            bare,
            kind,
            graph,
            result,
        });
    }));
    receiver
}

fn invalidate_worktree_changes(changes: &mut Option<(usize, Changes)>) -> bool {
    if let Some((marker, _)) = changes {
        if *marker == WORKTREE_STATUS_FULL {
            return false;
        }
        *marker = WORKTREE_STATUS_FULL;
        return true;
    }
    false
}

fn mark_worktree_snapshot_pending(changes: &mut Option<(usize, Changes)>) {
    if let Some((marker, _)) = changes
        && *marker != WORKTREE_STATUS_FULL
    {
        *marker = WORKTREE_STATUS_PARTIAL;
    }
}

fn leave_recorded_success(
    app: &mut App,
    repository_path: &Path,
    bare: bool,
    title: &str,
    changes: &[edit::undo::RefChange],
    message: impl Into<String>,
) {
    let message = message.into();
    match record_undo(repository_path, bare, title, changes) {
        Ok(()) => app.leave_success(message),
        Err(err) => app.leave_attention(format!("{message}; undo history: {err:#}")),
    }
}

fn record_undo(repository_path: &Path, bare: bool, title: &str, changes: &[edit::undo::RefChange]) -> Result<()> {
    open_repository(repository_path, bare, false)
        .or_raise(|| message("could not reopen repository for undo history"))
        .and_then(|repo| edit::undo::record(&repo, title, changes).map(|_| ()))
}

fn clear_undo_history(repository_path: &Path, bare: bool) -> Result<()> {
    open_repository(repository_path, bare, false)
        .or_raise(|| message("could not reopen repository to clear undo history"))
        .and_then(|repo| edit::undo::clear(&repo))
}

fn record_and_clear_pending_undo(
    repository_path: &Path,
    bare: bool,
    title: &str,
    changes: &mut Vec<edit::undo::RefChange>,
) -> Result<()> {
    let result = record_undo(repository_path, bare, title, changes);
    changes.clear();
    result
}

fn refresh_rebase_session(app: &mut App, repository_path: &Path, bare: bool) -> bool {
    let summary = if bare {
        None
    } else {
        match open_repository(repository_path, bare, false).and_then(|repo| edit::rebase::session::status(&repo)) {
            Ok(summary) => summary,
            Err(err) => {
                app.leave_error(format!("rebase status: {err:#}"));
                return true;
            }
        }
    };
    app.set_rebase_session(summary)
}

fn restore_merge_conflict_resolution(
    app: &mut App,
    repository_path: &Path,
    bare: bool,
    pending: &mut Option<PendingConflictResolution>,
) -> bool {
    if bare || pending.is_some() || app.rebase_continuation_pending() {
        return false;
    }
    let restored = (|| -> Result<Option<PendingConflictResolution>> {
        let repository = open_repository(repository_path, bare, false)?;
        let Some(commit_id) = repository.head()?.id().map(gix::Id::detach) else {
            return Ok(None);
        };
        let commit = repository.find_commit(commit_id)?.decode()?.into_owned()?;
        if !edit::rebase::has_merge_replay(&commit) || !patch_id::is_unavailable(&commit) {
            return Ok(None);
        }
        drop(repository);
        Ok(Some(PendingConflictResolution {
            commit: commit_id,
            head: Some(conflict_head(repository_path, bare, commit_id)?),
            ref_changes: Vec::new(),
        }))
    })();
    match restored {
        Ok(Some(state)) => {
            *pending = Some(state);
            app.begin_conflict_resolution();
            app.leave_attention("resolve the checked-out merge conflict, then press <enter> to amend");
            true
        }
        Ok(None) => false,
        Err(err) => {
            tracing::warn!(error = %err, "could not restore merge conflict continuation");
            false
        }
    }
}

fn conflict_head(repository_path: &Path, bare: bool, commit: gix::ObjectId) -> Result<ConflictHead> {
    let repository = open_repository(repository_path, bare, false)
        .or_raise(|| message("could not reopen the repository after checking out a conflict"))?;
    let head = repository
        .head()
        .or_raise(|| message("could not inspect the conflicted HEAD"))?;
    let id = head
        .id()
        .map(gix::Id::detach)
        .ok_or_raise(|| message("the conflicted HEAD is unborn"))?;
    gix::error::ensure!(id == commit, "the conflict checkout did not leave HEAD at {commit}");
    let reference = head.referent_name().map(ToOwned::to_owned);
    drop(head);
    let name = reference
        .clone()
        .unwrap_or_else(|| "HEAD".try_into().expect("valid reference name"));
    gix::error::ensure!(
        edit::undo::state(&repository, name.as_ref())? == edit::undo::State::Object(commit),
        "the conflicted HEAD attachment does not directly reference {commit}"
    );
    let commit = repository.find_commit(commit)?.decode()?.into_owned()?;
    Ok(ConflictHead {
        reference,
        pending: edit::rebase::is_pending(&commit),
        parents: commit.parents.into_iter().collect(),
    })
}

fn reconcile_external_conflict(
    repository_path: &Path,
    bare: bool,
    pending: &mut Option<PendingConflictResolution>,
) -> Result<ExternalConflictResolution> {
    let state = pending
        .as_ref()
        .ok_or_raise(|| message("external conflict reconciliation requires pending state"))?;
    let Some(expected) = state.head.as_ref() else {
        return Ok(ExternalConflictResolution::Current);
    };
    let repository = open_repository(repository_path, bare, false)
        .or_raise(|| message("could not inspect external conflict resolution"))?;
    let head = repository
        .head()
        .or_raise(|| message("could not inspect HEAD after the conflict"))?;
    let reference = head.referent_name().map(ToOwned::to_owned);
    gix::error::ensure!(
        reference == expected.reference,
        message("HEAD attachment changed while resolving the conflict; return to the conflict checkout or exit")
    );
    let replacement = head
        .id()
        .map(gix::Id::detach)
        .ok_or_raise(|| message("HEAD became unborn while resolving the conflict"))?;
    drop(head);
    if replacement == state.commit {
        return Ok(ExternalConflictResolution::Current);
    }

    let replacement_commit = repository
        .find_commit(replacement)
        .or_raise(|| message("the replacement HEAD is not a commit"))?
        .decode()?
        .into_owned()?;
    gix::error::ensure!(
        replacement_commit.parents.as_slice() == expected.parents,
        message(
            "HEAD moved to an unrelated commit while resolving the conflict; return to the conflict checkout or exit"
        )
    );
    let index = repository
        .open_index()
        .or_raise(|| message("could not inspect the conflict index"))?;
    if index
        .entries()
        .iter()
        .any(|entry| entry.stage() != gix::index::entry::Stage::Unconflicted)
    {
        return Ok(ExternalConflictResolution::Changed);
    }
    if edit::create::index_tree(&repository, &index)? != replacement_commit.tree {
        return Ok(ExternalConflictResolution::Changed);
    }

    let name = expected
        .reference
        .clone()
        .unwrap_or_else(|| "HEAD".try_into().expect("valid reference name"));
    gix::error::ensure!(
        edit::undo::state(&repository, name.as_ref())? == edit::undo::State::Object(replacement),
        message("HEAD no longer directly references its replacement commit")
    );
    let finalized = if edit::rebase::is_pending(&replacement_commit) {
        drop(index);
        let graph = edit::loaded_view_graph(&repository)
            .or_raise(|| message("could not load history to finalize the external amend"))?;
        let outcome = edit::head::amend_index_reporting(repository, &graph)
            .or_raise(|| message("could not finalize the externally amended pending commit"))?
            .ok_or_raise(|| message("the externally amended pending commit was not finalized"))?;
        let selected = outcome
            .selected
            .ok_or_raise(|| message("finalizing the externally amended conflict did not select its result"))?;
        Some((selected, outcome.ref_changes))
    } else {
        None
    };
    let accepted = state.commit;
    let state = pending
        .as_mut()
        .expect("the pending conflict was inspected immediately before accepting the stage");
    state.ref_changes.push(edit::undo::RefChange {
        name,
        before: edit::undo::State::Object(accepted),
        after: edit::undo::State::Object(replacement),
    });
    let finalized_pending = finalized.is_some();
    let replacement = match finalized {
        Some((selected, changes)) => {
            state.ref_changes.extend(changes);
            selected
        }
        None => replacement,
    };
    state.commit = replacement;
    if finalized_pending {
        let head = conflict_head(repository_path, bare, replacement)?;
        let still_pending = head.pending;
        state.head = Some(head);
        if still_pending {
            return Ok(ExternalConflictResolution::Advanced(replacement));
        }
    }
    let state = pending
        .take()
        .expect("the completed conflict state was retained while checking for another stage");
    Ok(ExternalConflictResolution::Complete(replacement, state.ref_changes))
}

fn reconcile_external_conflict_reporting(
    app: &mut App,
    repository_path: &Path,
    bare: bool,
    pending: &mut Option<PendingConflictResolution>,
) -> ConflictReconcileStatus {
    if pending.is_none() {
        return ConflictReconcileStatus::Inactive;
    }
    match reconcile_external_conflict(repository_path, bare, pending) {
        Ok(ExternalConflictResolution::Advanced(replacement)) => {
            app.begin_conflict_resolution();
            app.leave_attention("merge replay reached another conflict; resolve it, then press <enter> to amend");
            app.select_commit_after_refresh(replacement);
            ConflictReconcileStatus::Advanced
        }
        Ok(ExternalConflictResolution::Complete(replacement, changes)) => {
            let message = format!("resolved rebase conflict as {}", replacement.to_hex_with_len(7));
            leave_recorded_success(app, repository_path, bare, "resolve rebase conflict", &changes, message);
            app.clear_rebase_conflict();
            app.set_worktree_conflicted(false);
            app.select_commit_after_refresh(replacement);
            tracing::info!(commit_id = %replacement, "recognized externally amended conflict resolution");
            ConflictReconcileStatus::Complete
        }
        Ok(ExternalConflictResolution::Current) => ConflictReconcileStatus::Amend,
        Ok(ExternalConflictResolution::Changed) => {
            app.leave_attention(
                "external conflict resolution is incomplete; finish it, return to the conflict checkout, or press q",
            );
            ConflictReconcileStatus::Blocked
        }
        Err(err) => {
            app.leave_attention(format!("conflict resolution remains pending: {err:#}"));
            ConflictReconcileStatus::Blocked
        }
    }
}

fn tracked_ref_update<T>(
    repo: &gix::Repository,
    name: &str,
    update: impl FnOnce(&gix::Repository) -> Result<T>,
) -> Result<(T, Result<Vec<edit::undo::RefChange>>)> {
    let name: gix::refs::FullName =
        gix::refs::FullName::try_from(name).or_raise(|| message("tracked reference name is invalid"))?;
    let before = edit::undo::state(repo, name.as_ref());
    let value = update(repo)?;
    let changes = before.and_then(|before| {
        edit::undo::state(repo, name.as_ref()).map(|after| {
            (before != after)
                .then_some(edit::undo::RefChange { name, before, after })
                .into_iter()
                .collect()
        })
    });
    Ok((value, changes))
}

fn leave_tracked_success(
    app: &mut App,
    repository_path: &Path,
    bare: bool,
    title: &str,
    changes: Result<Vec<edit::undo::RefChange>>,
    message: impl Into<String>,
) {
    let message = message.into();
    match changes {
        Ok(changes) => leave_recorded_success(app, repository_path, bare, title, &changes, message),
        Err(err) => app.leave_attention(format!("{message}; undo history: {err:#}")),
    }
}

fn remembered_change_selection(view: &app::ChangesView, changes: Option<&Changes>) -> Option<(BString, usize)> {
    let selected = view.selected_path_index()?;
    changes.and_then(|changes| {
        changes
            .paths
            .get(selected)
            .map(|change| (change.path.clone(), selected.saturating_sub(view.offset)))
    })
}

fn decoration_head(decorations: &Decorations) -> Option<gix::ObjectId> {
    decorations.iter().find_map(|(id, decorations)| {
        decorations
            .iter()
            .any(|decoration| decoration.kind == history::DecorationKind::Head)
            .then_some(*id)
    })
}

fn decoration_review_roots(decorations: &Decorations) -> Vec<gix::ObjectId> {
    decorations
        .iter()
        .filter_map(|(id, decorations)| {
            decorations
                .iter()
                .any(|decoration| decoration.kind == history::DecorationKind::Review)
                .then_some(*id)
        })
        .collect()
}

fn current_worktree_branch(refs: &history::RefSnapshot) -> Option<(gix::ObjectId, bool)> {
    refs.worktrees
        .iter()
        .find(|worktree| {
            worktree.is_current
                && worktree
                    .reference
                    .as_ref()
                    .is_some_and(|reference| reference.as_bstr().starts_with(b"refs/heads/"))
        })
        .map(|worktree| (worktree.label_id, worktree.is_detached))
}

fn active_branch_name(refs: &history::RefSnapshot) -> Option<BString> {
    refs.active_branch.as_ref().map(|branch| branch.shorten().to_owned())
}

fn push_remote_name(repository: &gix::Repository, branch: &BStr) -> BString {
    repository
        .branch_remote_name(branch, gix::remote::Direction::Push)
        .or_else(|| repository.remote_default_name(gix::remote::Direction::Push))
        .unwrap_or_else(|| "origin".into())
}

fn background_progress_snapshot(source: &BackgroundProgressSource) -> app::BackgroundProgress {
    match source.kind {
        #[cfg(feature = "blocking-network-client")]
        BackgroundProgressKind::Fetch => fetch_progress_snapshot(source),
        BackgroundProgressKind::RemoveWorktree => remove_worktree_progress_snapshot(source),
    }
}

#[cfg(feature = "blocking-network-client")]
fn fetch_progress_snapshot(source: &BackgroundProgressSource) -> app::BackgroundProgress {
    let mut tasks = Vec::new();
    source.tree.sorted_snapshot(&mut tasks);
    let mut completed = 0;
    let mut detail = "setup".to_owned();
    for (_, task) in tasks {
        let step = task
            .progress
            .as_ref()
            .map_or(0, |progress| progress.step.load(Ordering::Relaxed));
        let within = |start: usize, end: usize| {
            let Some(total) = task.progress.as_ref().and_then(|progress| progress.done_at) else {
                return start;
            };
            start
                + ((end - start) as u128 * step.min(total) as u128)
                    .checked_div(total as u128)
                    .unwrap_or((end - start) as u128) as usize
        };
        let name = task.name.to_ascii_lowercase();
        let mapped = if task.id == *b"TIXF" {
            step.min(95)
        } else if task.id == *b"FERP" {
            if name.contains("enumerating") {
                within(15, 20)
            } else if name.contains("counting") {
                within(20, 25)
            } else if name.contains("compressing") {
                within(25, 30)
            } else if name.contains("receiving") {
                within(30, 75)
            } else if name.contains("resolving") {
                within(75, 90)
            } else {
                15
            }
        } else if task.id == *b"BWRB" || task.id == *b"IWIO" {
            within(30, 75)
        } else if task.id == *b"IWRO" {
            within(75, 90)
        } else if task.id == *b"IWBW" {
            within(90, 95)
        } else if name.starts_with("authentication") || name.starts_with("handshake") {
            5
        } else if name.starts_with("negotiate") {
            10
        } else if name.starts_with("receiving pack") {
            30
        } else {
            continue;
        };
        if mapped >= completed {
            completed = mapped;
            detail = if let Some(total) = task.progress.as_ref().and_then(|progress| progress.done_at) {
                format!("{} {}/{total}", task.name, step.min(total))
            } else if step > 0 {
                format!("{} {step}", task.name)
            } else {
                task.name
            };
        }
    }
    app::BackgroundProgress {
        text: format!("{}: {detail}", source.label),
        completed,
        total: 100,
    }
}

fn remove_worktree_progress_snapshot(source: &BackgroundProgressSource) -> app::BackgroundProgress {
    let mut tasks = Vec::new();
    source.tree.sorted_snapshot(&mut tasks);
    let mut completed = 0;
    let mut detail = "validate".to_owned();
    for (_, task) in tasks {
        let step = task
            .progress
            .as_ref()
            .map_or(0, |progress| progress.step.load(Ordering::Relaxed));
        let within = |start: usize, end: usize| {
            let Some(total) = task.progress.as_ref().and_then(|progress| progress.done_at) else {
                return start;
            };
            start
                + ((end - start) as u128 * step.min(total) as u128)
                    .checked_div(total as u128)
                    .unwrap_or((end - start) as u128) as usize
        };
        let mapped = match task.name.to_ascii_lowercase().as_str() {
            "validate" => within(0, 5),
            "scan worktree" => 5,
            "remove worktree" => within(10, 85),
            "scan administration" => 85,
            "remove administration" => within(90, 100),
            _ => continue,
        };
        if mapped >= completed {
            completed = mapped;
            detail = if let Some(total) = task.progress.as_ref().and_then(|progress| progress.done_at) {
                format!("{} {}/{total}", task.name, step.min(total))
            } else if step > 0 {
                format!("{} {step}", task.name)
            } else {
                task.name
            };
        }
    }
    app::BackgroundProgress {
        text: format!("{}: {detail}", source.label),
        completed,
        total: 100,
    }
}

fn decoration_successor(selected: gix::ObjectId, current: &Decorations, next: &Decorations) -> Option<gix::ObjectId> {
    let selected_decorations = current.get(&selected)?;
    let mut matches = next.iter().filter_map(|(id, decorations)| {
        decorations
            .iter()
            .any(|decoration| selected_decorations.contains(decoration))
            .then_some(*id)
    });
    let successor = matches.next()?;
    (successor != selected && matches.all(|candidate| candidate == successor)).then_some(successor)
}

fn update_hidden_branch_updates(app: &mut App, graph: Option<&HistoryGraph>, refs: &history::RefSnapshot) {
    let updates = graph.map_or_else(HashMap::new, |graph| {
        graph.hidden_branch_updates(
            &refs.view_tips,
            refs.hidden
                .iter()
                .filter(|(name, _)| name.starts_with(b"refs/heads/"))
                .filter_map(|(_, target)| target.try_id().map(ToOwned::to_owned)),
        )
    });
    app.set_hidden_branch_updates(updates);
}

fn restore_change_selection(view: &mut app::ChangesView, changes: &Changes, remembered: Option<(BString, usize)>) {
    let Some((path, viewport_row)) = remembered else {
        return;
    };
    if let Some(selected) = changes.paths.iter().position(|change| change.path == path) {
        view.selected = selected;
        view.offset = selected.saturating_sub(viewport_row);
    }
}

fn load_visible_history_metadata(
    repository: &gix::Repository,
    app: &mut App,
    authors: &SharedAuthors,
    render_rows: usize,
) -> Result<()> {
    let start = app.offset.min(app.history_len());
    let end = start.saturating_add(render_rows).min(app.history_len());
    for index in app.visible_history_indices(start..end) {
        if app.rows[index].metadata_loaded {
            continue;
        }
        let (metadata, attributions) = history::load_metadata(repository, app.rows[index].id, authors)
            .or_raise(|| message("could not load visible commit"))?;
        app.set_metadata(index, metadata, attributions);
    }
    Ok(())
}

fn prepare_terminal_frame(frame: &mut ratatui::Frame<'_>) {
    // Ratatui 0.30 emits trailing-cell clears for VS16 emojis. Crossterm writes
    // those blanks after the wide glyph, shifting the row. Keep the measured
    // width while skipping the covered cells during diffing.
    for cell in &mut frame.buffer_mut().content {
        if cell.diff_option == CellDiffOption::None
            && cell.symbol().contains('\u{fe0f}')
            && let Some(width) = NonZeroU16::new(cell.cell_width()).filter(|width| width.get() > 1)
        {
            cell.set_diff_option(CellDiffOption::ForcedWidth(width));
        }
    }
}

fn resized_terminal_area<B: ratatui::backend::Backend>(
    terminal: &mut ratatui::Terminal<B>,
) -> std::result::Result<Rect, B::Error> {
    terminal.autoresize()?;
    Ok(terminal.get_frame().area())
}

fn redraw_menu<B: ratatui::backend::Backend>(
    terminal: &mut ratatui::Terminal<B>,
    background: Option<&(Rect, Buffer)>,
    app: &mut App,
    command_picker: &mut Menu<CommandId>,
    decorations: &Decorations,
    ref_tree: &ref_tree::Tree,
) -> std::result::Result<bool, B::Error> {
    if !command_picker.is_open() && !app.auto_merge_picker.is_open() {
        return Ok(false);
    }
    let area = resized_terminal_area(terminal)?;
    let Some((bounds, background)) = background.filter(|(_, buffer)| buffer.area == area) else {
        return Ok(false);
    };
    let cursor = {
        let mut frame = terminal.get_frame();
        frame.buffer_mut().clone_from(background);
        let cursor = draw_active_menu(&mut frame, *bounds, app, command_picker, decorations, ref_tree);
        prepare_terminal_frame(&mut frame);
        cursor
    };
    terminal.apply_buffer_with_cursor(cursor)?;
    Ok(true)
}

fn draw_active_menu(
    frame: &mut ratatui::Frame<'_>,
    bounds: Rect,
    app: &mut App,
    command_picker: &mut Menu<CommandId>,
    decorations: &Decorations,
    ref_tree: &ref_tree::Tree,
) -> Option<Position> {
    if command_picker.is_open() {
        let commands = view_commands(app, decorations, ref_tree);
        command_picker.sync(&command_picker_items(&commands));
        ui::draw_command_menu(frame, bounds, command_picker, &commands)
    } else if app.auto_merge_picker.is_open() {
        ui::draw_menu(
            frame,
            bounds,
            &mut app.auto_merge_picker,
            app.auto_merge_picker_title,
            "no matching inputs",
            |frame, area, index| {
                frame.render_widget(
                    ratatui::widgets::Paragraph::new(app.auto_merge_options[index].label.as_str()),
                    area,
                );
            },
        )
    } else {
        None
    }
}

#[expect(clippy::too_many_arguments, reason = "drawing needs the complete view state")]
fn draw(
    terminal: &mut Terminal,
    app: &mut App,
    command_picker: &mut Menu<CommandId>,
    menu_background: &mut Option<(Rect, Buffer)>,
    decorations: &Decorations,
    mailmap: &gix::mailmap::Snapshot,
    authors: &SharedAuthors,
    fill_repository: &mut FillRepository,
    commit_message: &mut Option<(gix::ObjectId, BString)>,
    tree_changes: &mut TreeChangesCache,
    worktree_changes: &mut Option<(usize, Changes)>,
    status_monitor: &mut Option<FilesystemMonitor>,
    status_retry: &mut Option<Instant>,
    history_graph: &mut Option<HistoryGraph>,
    selection_cache: &mut Option<SelectionRelationCache>,
    line_diff_pool: &mut Option<LineDiffPool>,
    focused: bool,
    ref_tree: &mut ref_tree::Tree,
    filesystem_responses: &mut logging::FilesystemResponses,
    picker: Option<&mut worktrunk::Worktrees>,
    picker_focused: bool,
) -> Result<()> {
    *menu_background = None;
    if command_picker.is_open() || app.auto_merge_picker.is_open() || picker_focused {
        app.update_graph_hover(None, false);
        ref_tree.update_hover(None, false);
    }
    let frame_area =
        resized_terminal_area(terminal).or_raise(|| message("could not resize the terminal before drawing"))?;
    let history_area = picker.as_ref().map_or(frame_area, |picker| {
        worktrunk::areas(frame_area, picker.display_row_count())[1]
    });
    let render_rows = history_area.height.saturating_sub(1) as usize;
    if !history_is_ready_to_draw(app.state, app.rows.len()) {
        if let Some(picker) = picker {
            let mut frame = terminal.get_frame();
            let area = frame.area();
            let [list, history] = worktrunk::areas(area, picker.display_row_count());
            frame.render_widget(ratatui::widgets::Clear, history);
            worktrunk::draw(&mut frame, list, picker, picker_focused);
            prepare_terminal_frame(&mut frame);
            terminal
                .apply_buffer_with_cursor(None)
                .or_raise(|| message("could not draw worktree picker"))?;
            filesystem_responses.frame_presented();
        }
        return Ok(());
    }
    if ref_tree.is_active() {
        {
            let mut frame = terminal.get_frame();
            let area = frame.area();
            let [list, history] = picker.as_ref().map_or([Rect::default(), area], |picker| {
                worktrunk::areas(area, picker.display_row_count())
            });
            if let Some(picker) = picker {
                worktrunk::draw(&mut frame, list, picker, picker_focused);
            }
            ref_tree.draw(&mut frame, history, history_graph.as_ref(), app);
            *menu_background = command_picker.is_open().then(|| (history, frame.buffer_mut().clone()));
            let cursor = draw_active_menu(&mut frame, history, app, command_picker, decorations, ref_tree);
            prepare_terminal_frame(&mut frame);
            terminal
                .apply_buffer_with_cursor(cursor)
                .or_raise(|| message("could not draw ref-tree overview"))?;
        }

        filesystem_responses.frame_presented();
        return Ok(());
    }
    app.unseen_filesystem_redraw = unseen_filesystem_redraw(
        app.unseen_filesystem_redraw,
        focused,
        filesystem_responses.has_queued_frame(),
    );
    if let Some((_, changes)) = worktree_changes.as_ref() {
        app.set_worktree_conflicted(changes.paths.iter().any(|change| change.kind == ChangeKind::Unmerged));
    }
    app.viewport_rows = app.viewport_rows.min(render_rows.max(1));
    app.prepare_history_viewport();
    let start = app.offset.min(app.history_len());
    let end = start.saturating_add(render_rows).min(app.history_len());
    let visible_indices = app.visible_history_indices(start..end);
    let repository_fill_allowed = !app.has_rebase_conflict();
    let notes_to_load: Vec<_> = visible_indices
        .iter()
        .map(|index| app.rows[*index].id)
        .filter(|id| repository_fill_allowed && !app.notes_loaded(*id))
        .collect();
    let enrichments_to_load: Vec<_> = visible_indices
        .iter()
        .map(|index| app.rows[*index].id)
        .filter(|id| repository_fill_allowed && !app.enrichment_loaded(*id))
        .collect();
    let tree_enrichments_to_load: Vec<_> = visible_indices
        .iter()
        .map(|index| app.rows[*index].id)
        .filter(|id| repository_fill_allowed && !app.tree_enrichment_loaded(*id))
        .collect();
    let patch_enrichments_to_load: Vec<_> = visible_indices
        .iter()
        .map(|index| app.rows[*index].id)
        .filter(|id| repository_fill_allowed && !app.patch_enrichment_loaded(*id))
        .collect();
    let changes_visible = app.changes_visible();
    let selected_id = app.selected.and_then(|index| app.rows.get(index)).map(|row| row.id);
    app.selection_relation = selection_cache
        .as_ref()
        .filter(|cached| Some(cached.id) == selected_id)
        .and_then(|cached| cached.relation);
    let relation_to_load = matches!(app.state, State::Complete | State::Cancelled)
        .then_some(selected_id)
        .flatten()
        .filter(|id| selection_cache.as_ref().is_none_or(|cached| cached.id != *id));
    let selected = (app.show_commit || app.changes_mode.is_some())
        .then_some(selected_id)
        .flatten();
    let message_to_load = app
        .show_commit
        .then_some(selected)
        .flatten()
        .filter(|_| repository_fill_allowed)
        .filter(|id| commit_message.as_ref().map(|(cached, _)| cached) != Some(id));
    if message_to_load.is_some() {
        app.reset_commit_view();
    }
    if changes_visible && selected.is_some() && tree_changes.as_ref().map(|(target, _)| target.selected()) != selected {
        app.changes_parent = 0;
    }
    let desired_tree_changes = (changes_visible && app.changes_mode.is_some())
        .then(|| app.selected_tree_diff_target())
        .flatten();
    let tree_changes_changed =
        desired_tree_changes.is_some_and(|target| tree_changes.as_ref().is_none_or(|(cached, _)| *cached != target));
    let tree_selection = tree_changes_changed
        .then(|| remembered_change_selection(&app.tree_changes, tree_changes.as_ref().map(|(_, changes)| changes)))
        .flatten();
    let tree_changes_to_load = desired_tree_changes.filter(|target| !tree_changes.activate(*target));
    if tree_changes_changed
        && tree_changes_to_load.is_none()
        && let Some(changes) = tree_changes.as_ref().map(|(_, changes)| changes)
    {
        restore_change_selection(&mut app.tree_changes, changes, tree_selection.clone());
    }
    let worktree_changes_to_load = worktree_status_visible(app, false)
        && status_retry.is_none_or(|deadline| deadline <= Instant::now())
        && worktree_changes
            .as_ref()
            .is_none_or(|(marker, _)| *marker != WORKTREE_STATUS_CURRENT);
    let worktree_selection = worktree_changes_to_load
        .then(|| {
            remembered_change_selection(
                &app.worktree_changes,
                worktree_changes.as_ref().map(|(_, changes)| changes),
            )
        })
        .flatten();
    if !app.show_commit
        || selected.is_none()
        || (!repository_fill_allowed && commit_message.as_ref().map(|(id, _)| *id) != selected)
    {
        *commit_message = None;
    }
    if app.changes_mode.is_none() {
        tree_changes.clear();
        *worktree_changes = None;
        *status_retry = None;
    }
    if let Some(id) = relation_to_load
        && let Some(graph) = history_graph
    {
        let refs = graph.selection_refs(id, decorations);
        let hidden: Vec<_> = app.hidden_ids().into_iter().collect();
        let relation = graph.selection_relation(id, &refs, &hidden);
        *selection_cache = Some(SelectionRelationCache { id, refs, relation });
        app.selection_relation = relation;
    }
    if !notes_to_load.is_empty()
        || !enrichments_to_load.is_empty()
        || !tree_enrichments_to_load.is_empty()
        || !patch_enrichments_to_load.is_empty()
        || visible_indices.iter().any(|index| !app.rows[*index].metadata_loaded)
        || message_to_load.is_some()
        || tree_changes_to_load.is_some()
        || worktree_changes_to_load
    {
        let mut one_shot_repository = None;
        let repository = if fill_repository.retain {
            match &mut fill_repository.retained {
                Some(repository) => repository,
                slot @ None => slot.insert(open_fill_repository(&fill_repository.path, fill_repository.bare)?),
            }
        } else {
            one_shot_repository.insert(open_fill_repository(&fill_repository.path, fill_repository.bare)?)
        };
        if !notes_to_load.is_empty() {
            let mut notes = repository.notes().or_raise(|| message("could not open Git notes"))?;
            for id in notes_to_load {
                let loaded = notes
                    .get(id)
                    .or_raise(|| message("could not load visible commit notes"))?
                    .into_iter()
                    .map(|note| {
                        let mut blob = note.blob;
                        BString::from(blob.take_data())
                    })
                    .collect();
                app.set_notes(id, loaded);
            }
        }
        if !enrichments_to_load.is_empty() {
            let mut notes = enrich::open(repository)?;
            for id in enrichments_to_load {
                let loaded = crate::change_id::for_commit(repository, id)
                    .and_then(|change_id| enrich::load(&mut notes, change_id));
                match loaded {
                    Ok(enrichment) => app.set_enrichment(id, enrichment),
                    Err(err) => {
                        tracing::warn!(commit_id = %id, error = %err, "ignored malformed tix enrichment");
                        app.set_enrichment(id, enrich::Enrichment::default());
                    }
                }
            }
        }
        if !tree_enrichments_to_load.is_empty() {
            let mut notes = enrich::open_tree(repository)?;
            let mut forge_notes = app.forge_ci.notes(repository).unwrap_or_else(|err| {
                tracing::warn!(error = %err, "ignored Forge CI notes");
                None
            });
            for id in tree_enrichments_to_load {
                let loaded = enrich::tree_id(repository, id).and_then(|tree_id| {
                    enrich::load_tree_for_display(repository, &mut notes, forge_notes.as_mut(), tree_id)
                });
                match loaded {
                    Ok(enrichment) => app.set_tree_enrichment(id, enrichment),
                    Err(err) => {
                        tracing::warn!(commit_id = %id, error = %err, "ignored malformed tix tree enrichment");
                        app.set_tree_enrichment(id, enrich::TreeEnrichment::default());
                    }
                }
            }
        }
        if !patch_enrichments_to_load.is_empty() {
            let mut notes = enrich::open_patch(repository)?;
            for commit_id in patch_enrichments_to_load {
                let state = match load_patch_enrichment_state(repository, &mut notes, commit_id) {
                    Ok(state) => state,
                    Err(err) => {
                        tracing::warn!(%commit_id, error = %err, "ignored malformed tix patch enrichment");
                        app::PatchEnrichmentState::Stale
                    }
                };
                app.set_patch_enrichment(commit_id, state);
            }
        }
        if let Some(id) = message_to_load {
            *commit_message = Some((id, load_commit_message(repository, id)?));
        }
        if let Some(target) = tree_changes_to_load {
            repository.object_cache_size(OBJECT_CACHE_SIZE);
            let loaded = load_changes(
                repository,
                target,
                line_diff_pool
                    .as_mut()
                    .ok_or_raise(|| message("line diff pool is missing while the changes pane is visible"))?,
            );
            repository.object_cache_size(None);
            let loaded = loaded?;
            app.changes_parent = loaded.parent.map_or(0, |parent| parent.index);
            restore_change_selection(&mut app.tree_changes, &loaded, tree_selection);
            tree_changes.insert((target, loaded));
        }
        if worktree_changes_to_load {
            let started = Instant::now();
            repository.object_cache_size(OBJECT_CACHE_SIZE);
            let line_diff_pool = line_diff_pool
                .as_mut()
                .ok_or_raise(|| message("line diff pool is missing while the changes pane is visible"))?;
            let full = worktree_changes
                .as_ref()
                .is_none_or(|(marker, _)| *marker == WORKTREE_STATUS_FULL);
            let loaded = if let Some(monitor) = status_monitor {
                monitor.refresh_changes(
                    repository,
                    full,
                    worktree_changes.as_ref().map(|(_, changes)| changes),
                    line_diff_pool,
                )
            } else {
                load_worktree_changes(repository, line_diff_pool)
            };
            repository.object_cache_size(None);
            match loaded {
                Ok(loaded) => {
                    tracing::debug!(
                        full,
                        path_count = loaded.paths.len(),
                        elapsed_ms = started.elapsed().as_millis(),
                        "loaded worktree changes"
                    );
                    *status_retry = None;
                    if !app
                        .worktree_changes
                        .error
                        .as_deref()
                        .is_some_and(|message| message.starts_with("filesystem watch:"))
                    {
                        app.worktree_changes.error = None;
                    }
                    app.set_worktree_conflicted(loaded.paths.iter().any(|change| change.kind == ChangeKind::Unmerged));
                    restore_change_selection(&mut app.worktree_changes, &loaded, worktree_selection);
                    *worktree_changes = Some((WORKTREE_STATUS_CURRENT, loaded));
                }
                Err(err) => {
                    logging::worktree_status_failed(repository.git_dir(), full, started.elapsed(), &err);
                    app.worktree_changes.error = Some(format!("status: {err:#}"));
                    *status_retry = Some(Instant::now() + Duration::from_secs(5));
                    // A presentation failure may follow a successful snapshot refresh. Force a
                    // fresh coverage report on retry so content-derived line counts are retried too.
                    if let Some((marker, _)) = worktree_changes.as_mut() {
                        *marker = WORKTREE_STATUS_FULL;
                    }
                }
            }
        }
        load_visible_history_metadata(repository, app, authors, render_rows)?;
    }
    let message = commit_message.as_ref().map(|(_, message)| message.as_bstr());
    let tree_changes = tree_changes.as_ref().map(|(_, changes)| changes);
    let worktree_changes = worktree_changes.as_ref().map(|(_, changes)| changes);
    let cursor = {
        let mut frame = terminal.get_frame();
        let area = frame.area();
        let [list, history] = picker.as_ref().map_or([Rect::default(), area], |picker| {
            worktrunk::areas(area, picker.display_row_count())
        });
        if let Some(picker) = picker {
            worktrunk::draw(&mut frame, list, picker, picker_focused);
        }
        ui::draw_with_worktree(
            &mut frame,
            history,
            app,
            decorations,
            mailmap,
            message,
            tree_changes,
            worktree_changes,
        );
        *menu_background = (command_picker.is_open() || app.auto_merge_picker.is_open())
            .then(|| (history, frame.buffer_mut().clone()));
        let cursor = draw_active_menu(&mut frame, history, app, command_picker, decorations, ref_tree);
        prepare_terminal_frame(&mut frame);
        cursor
    };
    if matches!(app.state, State::Complete | State::Cancelled) {
        let response_ids = filesystem_responses.active_reference_ids().to_vec();
        filesystem_responses.finish_after_frame(&response_ids, "completed");
    }
    terminal
        .apply_buffer_with_cursor(cursor)
        .or_raise(|| gix::error::message("could not draw terminal frame"))?;
    filesystem_responses.frame_presented();
    Ok(())
}

fn git_command(path: &Path) -> Command {
    #[cfg(test)]
    {
        gix_testtools::git_command(path)
    }
    #[cfg(not(test))]
    {
        let mut command = Command::new("git");
        command.arg("-C").arg(path);
        command
    }
}

fn open_repository(repository_path: &Path, bare: bool, isolated: bool) -> Result<gix::Repository> {
    #[cfg(test)]
    let options = {
        let _ = isolated;
        gix::open::Options::isolated()
    };
    #[cfg(not(test))]
    let options = if isolated {
        gix::open::Options::isolated()
    } else {
        gix::open::Options::default()
    };
    let options = options.open_path_as_is(bare);
    let options = if bare {
        options.cli_overrides(["core.bare=true"])
    } else {
        options
    };
    let mut repository = gix::open_opts(repository_path, options)?;
    if bare {
        repository.set_workdir(None)?;
    }
    #[cfg(test)]
    let repository = test_repository::with_defaults(repository)?;
    Ok(repository)
}

fn configured_author_identity(repository: &gix::Repository) -> Option<gix::actor::Identity> {
    match repository.author() {
        Some(Ok(author)) => Some(author.actor().to_owned()),
        Some(Err(err)) => {
            tracing::warn!(error = %err, "could not resolve configured Git author");
            None
        }
        None => None,
    }
}

fn open_history_repository(repository_path: &mut PathBuf, common_dir: &Path) -> Result<(gix::Repository, bool)> {
    match open_repository(repository_path, false, false) {
        Ok(repository) => Ok((repository, false)),
        Err(_err) if worktree_repository_is_gone(repository_path, common_dir) => {
            let repository = recover_common_repository(common_dir).or_raise(|| {
                message("could not recover before history traversal after the worktree repository disappeared")
            })?;
            common_dir.clone_into(repository_path);
            Ok((repository, true))
        }
        Err(err) => Err(err).or_raise(|| message("could not open repository for history view")),
    }
}

fn recover_common_repository(common_dir: &Path) -> Result<gix::Repository> {
    std::env::set_current_dir(common_dir).or_raise(|| {
        message!(
            "could not change directory to common repository at {}",
            common_dir.display()
        )
    })?;
    open_repository(common_dir, true, false)
        .or_raise(|| message!("could not open common repository at {} as bare", common_dir.display()))
}

fn recover_event_loop_repository(
    repository_path: &mut PathBuf,
    common_dir: &Path,
    bare: &mut bool,
    cwd: Option<&Path>,
) -> Result<Option<gix::Repository>> {
    if *bare || cwd.is_some_and(|cwd| !worktree_administration_is_gone(repository_path, common_dir, cwd)) {
        return Ok(None);
    }
    let repository = recover_common_repository(common_dir)
        .or_raise(|| message("could not recover after the worktree repository disappeared"))?;
    common_dir.clone_into(repository_path);
    *bare = true;
    Ok(Some(repository))
}

fn normalize_common_dir(common_dir: PathBuf) -> Result<PathBuf> {
    let current_dir = std::env::current_dir().or_raise(|| message("could not obtain current directory"))?;
    gix::path::normalize(common_dir.into(), &current_dir)
        .map(Into::into)
        .ok_or_raise(|| message("common repository path could not be normalized"))
}

fn worktree_repository_is_gone(repository_path: &Path, common_dir: &Path) -> bool {
    std::env::current_dir().map_or(true, |cwd| {
        worktree_administration_is_gone(repository_path, common_dir, &cwd)
    })
}

fn worktree_administration_is_gone(repository_path: &Path, common_dir: &Path, cwd: &Path) -> bool {
    let missing = |name| {
        std::fs::symlink_metadata(repository_path.join(name))
            .is_err_and(|err| err.kind() == std::io::ErrorKind::NotFound)
    };
    let linked = gix::path::normalize(repository_path.into(), cwd).as_deref() != Some(common_dir);
    missing("HEAD") || linked && (missing("commondir") || missing("gitdir"))
}

/// Workers can report an error after the loop has already switched to the common repository.
fn retry_after_worktree_removal<T>(
    result: Result<T>,
    repository_path: &Path,
    common_dir: &Path,
    requested_bare: bool,
    current_bare: bool,
) -> Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(err) if !requested_bare && (current_bare || worktree_repository_is_gone(repository_path, common_dir)) => {
            tracing::warn!(error = %err, "retrying interrupted view load after worktree removal");
            Ok(None)
        }
        Err(err) => Err(err),
    }
}

fn open_fill_repository(repository_path: &Path, bare: bool) -> Result<gix::Repository> {
    let mut repository = open_repository(repository_path, bare, false)
        .or_raise(|| message("could not open repository for history view"))?;
    repository.object_cache_size(None);
    Ok(repository)
}

fn prepare_file_diff(repository_path: &Path, bare: bool, change: &FileChange, path: &PathChange) -> Result<FileDiff> {
    let mut repository = open_repository(repository_path, bare, false)
        .or_raise(|| message("could not open repository for file diff"))?;
    repository.object_cache_size(OBJECT_CACHE_SIZE);
    prepare_file_diff_with_repository(&repository, change, path)
}

fn prepare_commit_diff(
    repository_path: &Path,
    bare: bool,
    target: app::TreeDiffTarget,
    cached: Option<&Changes>,
    title: BString,
) -> Result<CommitDiff> {
    let mut repository = open_repository(repository_path, bare, false)
        .or_raise(|| message("could not open repository for commit diff"))?;
    repository.object_cache_size(OBJECT_CACHE_SIZE);
    prepare_commit_diff_with_repository(&repository, target, cached, title)
}

fn prepare_commit_diff_with_repository(
    repository: &gix::Repository,
    target: app::TreeDiffTarget,
    cached: Option<&Changes>,
    title: BString,
) -> Result<CommitDiff> {
    let loaded = cached
        .is_none()
        .then(|| {
            let mut changes = load_changes_without_lines(repository, target)?;
            add_line_counts(repository, &mut changes)?;
            Ok::<_, Error>(changes)
        })
        .transpose()?;
    let changes = cached
        .or(loaded.as_ref())
        .ok_or_raise(|| message("commit diff changes were neither cached nor loaded"))?;
    prepare_changes_diff(repository, changes, title)
}

fn prepare_changes_diff(repository: &gix::Repository, changes: &Changes, title: BString) -> Result<CommitDiff> {
    let mut external = Vec::new();
    let mut lines = Vec::new();
    let mut file_headers = Vec::new();
    for (change, path) in changes.diffs.iter().zip(&changes.paths) {
        let group = path.group.worktree_label();
        let file_diff = if group.is_some()
            && let FileChange::Unavailable(reason) = change
        {
            PreparedFileDiff::BuiltIn(BuiltInDiff::new(
                path.path.clone(),
                vec![format!("Diff unavailable: {reason}").into()],
            ))
        } else {
            prepare_file_diff_content(repository, change, path)?
        };
        match file_diff {
            PreparedFileDiff::External(command) => external.push(command),
            PreparedFileDiff::BuiltIn(diff) => {
                if let Some(group) = group {
                    file_headers.push((lines.len(), lines.len()));
                    lines.push(format!("{group} · {}", path.path.to_str_lossy()).into());
                } else {
                    file_headers.extend(
                        diff.file_headers
                            .into_iter()
                            .map(|(start, header)| (start + lines.len(), header + lines.len())),
                    );
                }
                lines.extend(diff.lines);
            }
        }
    }
    let line_counts = changes.paths.iter().map(|path| path.lines).collect::<Vec<_>>();
    let summary = ui::commit_diff_summary(changes, &line_counts, changes.lines_added, changes.lines_removed);
    let mut diff = BuiltInDiff::new(title, lines);
    diff.file_headers = file_headers;
    let internal = prepare_pager(repository, diff.with_summary(summary))?;
    Ok(CommitDiff { external, internal })
}

fn prepare_file_diff_with_repository(
    repository: &gix::Repository,
    change: &FileChange,
    path: &PathChange,
) -> Result<FileDiff> {
    match prepare_file_diff_content(repository, change, path)? {
        PreparedFileDiff::External(command) => Ok(FileDiff::External(command)),
        PreparedFileDiff::BuiltIn(diff) => prepare_pager(repository, diff),
    }
}

fn prepare_file_diff_content(
    repository: &gix::Repository,
    change: &FileChange,
    path: &PathChange,
) -> Result<PreparedFileDiff> {
    let mut resources = prepare_file_diff_resources(repository, change)?;
    let global_command = repository
        .config_snapshot()
        .trusted_program(gix::config::tree::Diff::EXTERNAL)?
        .map(gix::path::os_string_into_bstring)
        .transpose()
        .or_raise(|| message("external diff command is not representable on this platform"))?;
    let prepared = resources
        .prepare_diff()
        .map_err(gix::Error::from)
        .or_raise(|| message("could not prepare selected diff"))?;
    match prepared.operation {
        gix::diff::blob::platform::prepare_diff::Operation::ExternalCommand { command, .. } => {
            let command = command.to_owned();
            prepare_external_diff(repository, &resources, command).map(PreparedFileDiff::External)
        }
        gix::diff::blob::platform::prepare_diff::Operation::InternalDiff {
            algorithm,
            change: text_change,
        } => {
            if let Some(command) = global_command {
                return prepare_external_diff(repository, &resources, command).map(PreparedFileDiff::External);
            }
            let input = text_change.patch_input();
            let diff = gix::diff::blob::diff_with_slider_heuristics(algorithm, &input);
            let rendered = gix::diff::blob::UnifiedDiff::new(
                &diff,
                &input,
                gix::diff::blob::unified_diff::ConsumeBinaryHunk::new(BString::default(), "\n"),
                gix::diff::blob::unified_diff::ContextSize::symmetrical(3),
            )
            .consume()
            .or_raise(|| message("could not render selected diff"))?;
            Ok(PreparedFileDiff::BuiltIn(built_in_diff(
                path,
                change,
                Some(rendered),
                false,
            )))
        }
        gix::diff::blob::platform::prepare_diff::Operation::SourceOrDestinationIsBinary => {
            Ok(PreparedFileDiff::BuiltIn(built_in_diff(path, change, None, true)))
        }
        gix::diff::blob::platform::prepare_diff::Operation::NeitherExists => {
            bail!(
                "neither side of '{}' exists; refresh the changes and select an existing file",
                path.path
            );
        }
    }
}

fn prepare_file_diff_resources(repository: &gix::Repository, change: &FileChange) -> Result<gix::diff::blob::Platform> {
    if let FileChange::Unavailable(message) = change {
        bail!("{message}");
    }
    let mut resources = match change {
        FileChange::Tree(_) => repository.diff_resource_cache(
            gix::diff::blob::pipeline::Mode::ToGitUnlessBinaryToTextIsPresent,
            Default::default(),
        )?,
        FileChange::Worktree { .. } => worktree_diff_cache(
            repository,
            gix::diff::blob::pipeline::Mode::ToGitUnlessBinaryToTextIsPresent,
        )?
        .ok_or_raise(|| message("a working tree is required to show this diff"))?,
        FileChange::Unavailable(_) => unreachable!("handled above"),
    };
    resources.options.skip_internal_diff_if_external_is_configured = true;
    match change {
        FileChange::Tree(change) => {
            change.attach(repository, repository).diff(&mut resources)?;
        }
        FileChange::Worktree { old, new } => {
            set_worktree_resources(repository, &mut resources, old.as_ref(), new.as_ref())?;
        }
        FileChange::Unavailable(_) => unreachable!("handled above"),
    }
    Ok(resources)
}

fn prepare_pager(repository: &gix::Repository, diff: BuiltInDiff) -> Result<FileDiff> {
    let Some(program) = repository.config_snapshot().trusted_program("core.pager")? else {
        return Ok(FileDiff::BuiltIn(diff));
    };
    if program.is_empty() || program == "cat" {
        return Ok(FileDiff::BuiltIn(diff));
    }
    let command = gix::command::prepare(program)
        .command_may_be_shell_script_disallow_manual_argument_splitting()
        .with_context(
            repository
                .command_context()
                .or_raise(|| message("could not prepare pager environment"))?,
        )
        .env("GIT_PAGER_IN_USE", "true")
        .stdin(Stdio::piped())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .try_into()?;
    Ok(FileDiff::Pager { command, diff })
}

fn prepare_external_diff(
    repository: &gix::Repository,
    resources: &gix::diff::blob::Platform,
    command: BString,
) -> Result<gix::diff::blob::platform::prepare_diff_command::Command> {
    resources
        .prepare_diff_command(
            command,
            repository
                .command_context()
                .or_raise(|| message("could not prepare external diff environment"))?,
            0,
            1,
        )
        .or_raise(|| message("could not prepare external diff command"))
}

fn diff_sides<'a>(
    path: &'a PathChange,
    change: &'a FileChange,
) -> (
    Option<&'a BStr>,
    Option<&'a BStr>,
    Option<gix::objs::tree::EntryMode>,
    Option<gix::objs::tree::EntryMode>,
) {
    match change {
        FileChange::Tree(gix::object::tree::diff::ChangeDetached::Addition { entry_mode, .. }) => {
            (None, Some(path.path.as_bstr()), None, Some(*entry_mode))
        }
        FileChange::Tree(gix::object::tree::diff::ChangeDetached::Deletion { entry_mode, .. }) => {
            (Some(path.path.as_bstr()), None, Some(*entry_mode), None)
        }
        FileChange::Tree(gix::object::tree::diff::ChangeDetached::Modification {
            previous_entry_mode,
            entry_mode,
            ..
        }) => (
            Some(path.path.as_bstr()),
            Some(path.path.as_bstr()),
            Some(*previous_entry_mode),
            Some(*entry_mode),
        ),
        FileChange::Tree(gix::object::tree::diff::ChangeDetached::Rewrite {
            source_entry_mode,
            entry_mode,
            ..
        }) => (
            path.source.as_ref().map(|path| path.as_bstr()),
            Some(path.path.as_bstr()),
            Some(*source_entry_mode),
            Some(*entry_mode),
        ),
        FileChange::Worktree { old, new } => (
            old.as_ref().map(|resource| resource.path.as_bstr()),
            new.as_ref().map(|resource| resource.path.as_bstr()),
            old.as_ref().map(|resource| resource.mode),
            new.as_ref().map(|resource| resource.mode),
        ),
        FileChange::Unavailable(_) => (
            (path.kind != ChangeKind::Added).then_some(path.path.as_bstr()),
            (path.kind != ChangeKind::Deleted).then_some(path.path.as_bstr()),
            None,
            None,
        ),
    }
}

fn built_in_diff(path: &PathChange, change: &FileChange, rendered: Option<BString>, binary: bool) -> BuiltInDiff {
    let (old_path, new_path, old_mode, new_mode) = diff_sides(path, change);
    let display_path = |path: Option<&gix::bstr::BStr>, prefix: &str| -> BString {
        path.map_or_else(
            || "/dev/null".into(),
            |path| format!("{prefix}{}", path.to_str_lossy()).into(),
        )
    };
    let mut lines = vec![
        format!("--- {}", display_path(old_path, "a/").to_str_lossy()).into(),
        format!("+++ {}", display_path(new_path, "b/").to_str_lossy()).into(),
    ];
    if old_mode != new_mode {
        if let Some(mode) = old_mode {
            lines.push(format!("old mode {}", mode.kind().as_octal_str()).into());
        }
        if let Some(mode) = new_mode {
            lines.push(format!("new mode {}", mode.kind().as_octal_str()).into());
        }
    }
    if binary {
        lines.push("Binary files differ".into());
    } else if let Some(rendered) = rendered {
        lines.extend(
            rendered
                .lines_with_terminator()
                .map(|line| BString::from(line.strip_suffix(b"\n").unwrap_or(line))),
        );
    }
    let mut diff = BuiltInDiff::new(
        format!("{} {}", path.kind.letter(), path.path.to_str_lossy()).into(),
        lines,
    );
    diff.file_headers.push((0, usize::from(new_path.is_some())));
    diff
}

fn show_file_diff(
    terminal: &mut Terminal,
    diff: FileDiff,
    enhanced_keyboard: bool,
    picker: Option<(&worktrunk::Worktrees, bool)>,
) -> Result<bool> {
    match diff {
        FileDiff::External(command) => run_external_diff(terminal, command, enhanced_keyboard).map(|()| false),
        FileDiff::Pager { command, diff } => run_pager(terminal, command, &diff, enhanced_keyboard).map(|()| false),
        FileDiff::BuiltIn(diff) => show_diff_view(terminal, DiffView::Patch(&diff), picker),
    }
}

fn show_structural_diff(
    terminal: &mut Terminal,
    diff: &structural_diff::Diff,
    settings: &mut structural_diff::Settings,
    picker: Option<(&worktrunk::Worktrees, bool)>,
) -> Result<bool> {
    let colors = terminal.backend().diff_colors();
    let graphics = terminal.backend().enabled();
    show_diff_view(
        terminal,
        DiffView::Structural(structural_diff::View::new(diff, settings, &colors, graphics)),
        picker,
    )
}

fn show_commit_diff(
    terminal: &mut Terminal,
    diff: CommitDiff,
    enhanced_keyboard: bool,
    picker: Option<(&worktrunk::Worktrees, bool)>,
) -> Result<bool> {
    if show_file_diff(terminal, diff.internal, enhanced_keyboard, picker)? {
        return Ok(true);
    }
    for command in diff.external {
        run_external_diff(terminal, command, enhanced_keyboard)?;
    }
    Ok(false)
}

#[tracing::instrument(skip_all, fields(commit_id = %id))]
fn edit_note(
    terminal: &mut Terminal,
    repository_path: &Path,
    bare: bool,
    id: gix::ObjectId,
    enhanced_keyboard: bool,
) -> Result<Option<(enrich::Enrichment, Result<Vec<edit::undo::RefChange>>)>> {
    let (editor, enrichment, document) = {
        let repository = open_repository(repository_path, bare, false)
            .or_raise(|| message("could not open repository before editing note"))?;
        let change_id = change_id::for_commit(&repository, id)?;
        let enrichment = enrich::load(&mut enrich::open(&repository)?, change_id)?;
        let document = enrichment.note.clone().unwrap_or_default();
        let editor = repository
            .editor_command()
            .or_raise(|| message("could not prepare Git editor"))?
            .ok_or_raise(|| message("no Git editor is available"))?;
        (editor, enrichment, document)
    };
    let edited = edit::edit_document(
        terminal,
        editor,
        &document,
        &format!("tix-note-{}.md", std::process::id()),
        enhanced_keyboard,
    )?;
    let cleaned = edit::reword::cleanup_message(edited.as_deref().unwrap_or(&document), None);
    let desired_note = (!cleaned.is_empty()).then_some(cleaned.as_bstr());
    if enrichment.note.as_ref().map(|note| note.as_bstr()) == desired_note {
        return Ok(None);
    }

    let repository = open_repository(repository_path, bare, false)
        .or_raise(|| message("could not reopen repository after editing note"))?;
    let name: gix::refs::FullName = enrich::REF_NAME.try_into().expect("valid enrich ref");
    let before = edit::undo::state(&repository, name.as_ref());
    let enrichment = enrich::set_note(&repository, id, desired_note.map(AsRef::as_ref))?;
    let changes = before.and_then(|before| {
        edit::undo::state(&repository, name.as_ref()).map(|after| {
            (before != after)
                .then_some(edit::undo::RefChange { name, before, after })
                .into_iter()
                .collect()
        })
    });
    Ok(Some((enrichment, changes)))
}

#[tracing::instrument(skip_all, fields(commit_id = %id))]
fn edit_git_note(
    terminal: &mut Terminal,
    repository_path: &Path,
    bare: bool,
    id: gix::ObjectId,
    enhanced_keyboard: bool,
) -> Result<Option<(bool, Result<Vec<edit::undo::RefChange>>)>> {
    let (editor, reference, document) = {
        let repository = open_repository(repository_path, bare, false)
            .or_raise(|| message("could not open repository before editing Git note"))?;
        let editor = repository
            .editor_command()
            .or_raise(|| message("could not prepare Git editor"))?
            .ok_or_raise(|| message("no Git editor is available"))?;
        let notes = repository.notes()?;
        let reference = notes
            .default_ref()
            .ok_or_raise(|| message("no default Git notes reference is configured"))?
            .to_owned();
        let mut notes = notes.with_refs([reference.as_bstr()])?;
        let document = notes
            .get(id)?
            .first()
            .map(|note| note.blob.data.clone())
            .unwrap_or_default();
        (editor, reference, document)
    };
    let edited = edit::edit_document(
        terminal,
        editor,
        &document,
        &format!("tix-git-note-{}.md", std::process::id()),
        enhanced_keyboard,
    )?;
    let cleaned = edit::reword::cleanup_message(edited.as_deref().unwrap_or(&document), None);
    if cleaned == document {
        return Ok(None);
    }

    let repository = open_repository(repository_path, bare, false)
        .or_raise(|| message("could not reopen repository after editing Git note"))?;
    let changes = set_git_note_reporting(
        &repository,
        reference.as_ref(),
        id,
        (!cleaned.is_empty()).then_some(cleaned.as_ref()),
    )?;
    Ok(Some((!cleaned.is_empty(), changes)))
}

fn set_git_note_reporting(
    repository: &gix::Repository,
    reference: &gix::refs::FullNameRef,
    id: gix::ObjectId,
    data: Option<&[u8]>,
) -> Result<Result<Vec<edit::undo::RefChange>>> {
    let name = reference.to_owned();
    let before = edit::undo::state(repository, reference);
    let mut notes = repository.notes()?;
    match data {
        Some(data) => {
            notes
                .replace_at_ref(reference, id, data)
                .or_raise(|| message("could not save Git note"))?;
        }
        None => {
            notes
                .remove(reference.as_partial_name().to_owned(), id)
                .or_raise(|| message("could not remove Git note"))?;
        }
    }
    Ok(before.and_then(|before| {
        edit::undo::state(repository, reference).map(|after| {
            (before != after)
                .then_some(edit::undo::RefChange { name, before, after })
                .into_iter()
                .collect()
        })
    }))
}

#[cfg(test)]
pub(crate) fn set_git_note(
    repository: &gix::Repository,
    reference: &gix::refs::FullNameRef,
    id: gix::ObjectId,
    data: Option<&[u8]>,
) -> Result<Vec<edit::undo::RefChange>> {
    set_git_note_reporting(repository, reference, id, data)?
}

#[tracing::instrument(skip_all, fields(commit_id = %id))]
fn reword_commit(
    terminal: &mut Terminal,
    repository_path: &Path,
    bare: bool,
    revisions: &[OsString],
    hidden_revisions: &[OsString],
    id: gix::ObjectId,
    enhanced_keyboard: bool,
) -> Result<Option<edit::reword::Perform>> {
    let (editor, document, change_id) = {
        let mut repository = open_repository(repository_path, bare, false)
            .or_raise(|| message("could not open repository before editing commit"))?;
        repository.object_cache_size(None);
        let change_id = change_id::for_commit(&repository, id)?;
        let (editor, document) = edit::reword::document(&repository, id)?;
        (editor, document, change_id)
    };
    let Some(edited) = edit::edit_document(
        terminal,
        editor,
        &document,
        &format!("tix-reword-{}.md", std::process::id()),
        enhanced_keyboard,
    )?
    else {
        return Ok(None);
    };

    run_with_todo_progress(terminal, move |report| {
        let mut repository = open_repository(repository_path, bare, false)
            .or_raise(|| message("could not reopen repository after editing commit"))?;
        repository.object_cache_size(None);
        let (graph, id) = edit::reword::relocate_after_editor(&repository, revisions, hidden_revisions, change_id)?;
        edit::reword::apply_conflict_reporting(repository, &graph, id, &edited, report)
    })
    .map(Some)
}

pub(crate) fn load_rebase_todo_commits(
    repository: &gix::Repository,
    app: &mut App,
    authors: &SharedAuthors,
    scope: &[gix::ObjectId],
) -> Result<Vec<edit::todo::Commit>> {
    let row_indices: HashMap<_, _> = app
        .rows
        .iter()
        .enumerate()
        .map(|(index, row)| (row.id, index))
        .collect();
    let mut notes = repository.notes().or_raise(|| message("could not open Git notes"))?;
    for id in scope {
        let index = row_indices
            .get(id)
            .copied()
            .ok_or_raise(|| message("an editable commit disappeared from the history view"))?;
        if !app.rows[index].metadata_loaded {
            let (metadata, attributions) = history::load_metadata(repository, *id, authors)
                .or_raise(|| message("could not load editable commit metadata"))?;
            app.set_metadata(index, metadata, attributions);
        }
        let loaded = notes
            .get(*id)
            .or_raise(|| message("could not load commit notes"))?
            .into_iter()
            .map(|note| {
                let mut blob = note.blob;
                BString::from(blob.take_data())
            })
            .collect();
        app.set_notes(*id, loaded);
    }
    let mailmap = repository.open_mailmap();
    scope
        .iter()
        .map(|id| {
            let row = row_indices
                .get(id)
                .and_then(|index| app.rows.get(*index))
                .ok_or_raise(|| message("an editable commit disappeared while formatting the todo"))?;
            Ok(edit::todo::Commit {
                id: *id,
                parents: row.parent_ids.to_vec(),
                info: ui::todo_metadata(app, row, &mailmap),
            })
        })
        .collect()
}

#[tracing::instrument(skip_all, fields(base = %base, commits = commits.len()))]
#[expect(
    clippy::too_many_arguments,
    reason = "the editor bridges terminal, repository, and selected view state"
)]
fn rebase_history(
    terminal: &mut Terminal,
    repository_path: &Path,
    bare: bool,
    graph: &HistoryGraph,
    base: gix::ObjectId,
    onto: gix::ObjectId,
    commits: Vec<edit::todo::Commit>,
    revisions: &[OsString],
    enhanced_keyboard: bool,
) -> Result<Option<edit::rebase::PlanPerform>> {
    let (prepared, editor) = {
        let mut repository = open_repository(repository_path, bare, false)
            .or_raise(|| message("could not open repository before rebasing"))?;
        repository.object_cache_size(None);
        let editor = repository
            .editor_command()
            .or_raise(|| message("could not prepare Git editor"))?
            .ok_or_raise(|| message("no Git editor is available"))?;
        let prepared = edit::todo::prepare(
            &repository,
            base,
            onto,
            &commits,
            &[],
            edit::todo::OntoKind::UpdatedBase,
            false,
        )?;
        (prepared, editor)
    };
    let edited = edit::edit_document(
        terminal,
        editor,
        &prepared.document,
        &format!("tix-rebase-{}.md", std::process::id()),
        enhanced_keyboard,
    )?;
    let edited = match edited {
        Some(edited) => edited,
        None if prepared.apply_unchanged => prepared.document.clone(),
        None => return Ok(None),
    };
    let mut repository = open_repository(repository_path, bare, false)
        .or_raise(|| message("could not reopen repository after editing rebase"))?;
    repository.object_cache_size(None);
    let Some(parsed) = edit::todo::parse(&repository, &edited)? else {
        return Ok(None);
    };
    run_rebase_plan(terminal, repository.into_sync(), graph, parsed.plan, revisions).map(Some)
}

fn stage_resolved_conflict_paths(repository: &gix::Repository) -> Result<()> {
    let index = repository
        .open_index()
        .or_raise(|| message("could not inspect the conflict index"))?;
    let mut paths: Vec<BString> = index
        .entries()
        .iter()
        .filter(|entry| entry.stage() != gix::index::entry::Stage::Unconflicted)
        .map(|entry| entry.path(&index).to_owned())
        .collect();
    paths.sort();
    paths.dedup();
    if paths.is_empty() {
        return Ok(());
    }

    let workdir = repository
        .workdir()
        .ok_or_raise(|| message("cannot resolve a conflict without a worktree"))?;
    let mut command = git_command(workdir);
    command.arg("--literal-pathspecs").args(["add", "-A", "--"]);
    for path in &paths {
        command.arg(gix::path::from_bstr(path.as_bstr())?.as_ref());
    }
    let output = command
        .output()
        .or_raise(|| message("could not launch git add for resolved paths").with_program(command.get_program()))?;
    if !output.status.success() {
        bail!("git add for resolved paths failed".with_command_output(&command, output));
    }

    let index = repository
        .open_index()
        .or_raise(|| message("could not verify the resolved conflict index"))?;
    if index
        .entries()
        .iter()
        .any(|entry| entry.stage() != gix::index::entry::Stage::Unconflicted)
    {
        bail!("the conflict index still has unresolved entries");
    }
    Ok(())
}

fn preview_todo_rebase_conflict(
    app: &mut App,
    conflict: &edit::rebase::PlanConflict,
    authors: &SharedAuthors,
    view_tips: &[gix::ObjectId],
    hidden_tips: &[gix::ObjectId],
) -> Result<()> {
    let repo = conflict.repository();
    let mut rows = Vec::with_capacity(conflict.produced().len());
    let mut attributions = Vec::new();
    for id in conflict.produced().iter().rev().copied() {
        let commit = repo.find_commit(id)?;
        let parent_ids = commit.parent_ids().map(gix::Id::detach).collect();
        let (metadata, mut row_attributions) = history::load_metadata(repo, id, authors)?;
        let attribution_start = attributions.len();
        let attribution_len = metadata.attributions.len();
        attributions.append(&mut row_attributions);
        rows.push(app::Commit {
            id,
            parent_ids,
            committer_time: metadata.committer_time,
            author_time: metadata.author_time,
            author: metadata.author,
            attributions: attribution_start..attribution_start + attribution_len,
            title: metadata.title,
            metadata_loaded: true,
            is_empty: metadata.is_empty,
            has_agent_marker: metadata.has_agent_marker,
            is_review: metadata.is_review,
            has_merge_replay: metadata.has_merge_replay,
            signature: metadata.signature,
        });
    }
    let view_tips = view_tips.iter().filter_map(|id| conflict.map(*id)).collect::<Vec<_>>();
    let hidden_tips = hidden_tips
        .iter()
        .filter_map(|id| conflict.map(*id))
        .collect::<Vec<_>>();
    if let Some(rows) = app.start_refresh(
        app::LoadedCommits { rows, attributions },
        &view_tips,
        &hidden_tips,
        false,
    ) {
        let (rows, graph, elapsed) = app::compute_lanes(rows);
        app.finish_lane_computation(rows, graph, elapsed);
    }
    Ok(())
}

fn discard_todo_rebase_preview(app: &mut App, refs: &history::RefSnapshot) {
    // An asynchronous refresh can draw the discarded preview before replacing its rows.
    if let Some(rows) = app.start_refresh(
        Vec::new().into(),
        &refs.view_tips,
        if app.show_hidden { &[] } else { &refs.hidden_tips },
        false,
    ) {
        let (rows, graph, elapsed) = app::compute_lanes(rows);
        app.finish_lane_computation(rows, graph, elapsed);
    }
    app.clear_rebase_conflict();
}

enum RebaseWorkerEvent<T> {
    Progress(edit::rebase::Progress),
    Complete(Result<T>),
}

enum TravelWorkerEvent<T> {
    Rebased(gix::ObjectId),
    Complete(Result<T>),
}

fn run_with_rebase_selection<T: Send>(
    operation: impl FnOnce(&mut dyn FnMut(gix::ObjectId)) -> Result<T> + Send,
    mut render: impl FnMut(gix::ObjectId) -> Result<()>,
) -> Result<T> {
    std::thread::scope(|scope| {
        let (sender, receiver) = mpsc::channel();
        let worker = scope.spawn(gix::trace::in_thread(move || {
            let mut report = |id| {
                let _ = sender.send(TravelWorkerEvent::Rebased(id));
            };
            let result = operation(&mut report);
            let _ = sender.send(TravelWorkerEvent::Complete(result));
        }));
        let mut last_draw: Option<Instant> = None;
        let mut latest = None;
        let mut rendered = None;
        let mut complete = None;
        let mut render_error = None;
        let result = loop {
            let event = if complete.is_some() {
                None
            } else if render_error.is_none()
                && latest != rendered
                && let Some(last_draw) = last_draw
            {
                match receiver.recv_timeout(FRAME_INTERVAL.saturating_sub(last_draw.elapsed())) {
                    Ok(event) => Some(event),
                    Err(mpsc::RecvTimeoutError::Timeout) => None,
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        break Err(message("time-travel worker stopped unexpectedly").raise());
                    }
                }
            } else {
                match receiver.recv() {
                    Ok(event) => Some(event),
                    Err(_) => break Err(message("time-travel worker stopped unexpectedly").raise()),
                }
            };
            match event {
                Some(TravelWorkerEvent::Rebased(id)) => latest = Some(id),
                Some(TravelWorkerEvent::Complete(result)) => complete = Some(result),
                None => {}
            }
            if render_error.is_none()
                && latest != rendered
                && (last_draw.is_none()
                    || last_draw.is_some_and(|last_draw| last_draw.elapsed() >= FRAME_INTERVAL)
                    || complete.is_some())
            {
                if complete.is_some()
                    && let Some(last_draw) = last_draw
                {
                    std::thread::sleep(FRAME_INTERVAL.saturating_sub(last_draw.elapsed()));
                }
                let id = latest.expect("a changed rebased commit is available");
                if let Err(err) = render(id) {
                    render_error = Some(err);
                    continue;
                }
                rendered = latest;
                last_draw = Some(Instant::now());
            }
            if let Some(result) = complete.take() {
                break result;
            }
        };
        if let Some(err) = render_error {
            tracing::warn!(error = %err, "time-travel animation stopped");
        }
        if worker.join().is_err() {
            return Err(message("time-travel worker panicked").raise());
        }
        result
    })
}

fn run_rebase_plan(
    terminal: &mut Terminal,
    repository: gix::ThreadSafeRepository,
    graph: &HistoryGraph,
    plan: edit::rebase::Plan,
    revisions: &[OsString],
) -> Result<edit::rebase::PlanPerform> {
    run_with_todo_progress(terminal, move |report| {
        let mut repository = repository.to_thread_local();
        repository.object_cache_size(None);
        edit::rebase::perform_plan_with_progress(
            &repository,
            graph,
            plan,
            edit::rebase::CheckoutOptions {
                revisions,
                ..Default::default()
            },
            report,
        )
    })
}

fn run_with_todo_progress<T: Send>(
    terminal: &mut Terminal,
    operation: impl FnOnce(&mut dyn FnMut(edit::rebase::Progress)) -> Result<T> + Send,
) -> Result<T> {
    std::thread::scope(|scope| {
        let (sender, receiver) = mpsc::sync_channel(1);
        let worker = scope.spawn(gix::trace::in_thread(move || {
            let mut report = |progress| {
                let _ = sender.try_send(RebaseWorkerEvent::Progress(progress));
            };
            let result = operation(&mut report);
            let _ = sender.send(RebaseWorkerEvent::Complete(result));
        }));
        let started = Instant::now();
        let mut last_draw = started;
        let mut latest = None;
        let mut rendered = None;
        let result = loop {
            let now = Instant::now();
            let timeout = if now.duration_since(started) < TODO_PROGRESS_DELAY {
                Some(TODO_PROGRESS_DELAY.saturating_sub(now.duration_since(started)))
            } else if latest != rendered {
                Some(FRAME_INTERVAL.saturating_sub(now.duration_since(last_draw)))
            } else {
                None
            };
            let event = match timeout {
                Some(timeout) => match receiver.recv_timeout(timeout) {
                    Ok(event) => Some(event),
                    Err(mpsc::RecvTimeoutError::Timeout) => None,
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        break Err(message("rebase worker stopped unexpectedly").raise());
                    }
                },
                None => match receiver.recv() {
                    Ok(event) => Some(event),
                    Err(_) => break Err(message("rebase worker stopped unexpectedly").raise()),
                },
            };
            match event {
                Some(RebaseWorkerEvent::Progress(progress)) => latest = Some(progress),
                Some(RebaseWorkerEvent::Complete(result)) => break result,
                None => {}
            }
            let now = Instant::now();
            if todo_progress_visible(now.duration_since(started))
                && latest != rendered
                && now.duration_since(last_draw) >= FRAME_INTERVAL
            {
                let progress = latest.expect("a changed progress snapshot is available");
                if let Err(err) = terminal.draw(|frame| {
                    ui::draw_todo_progress(frame, progress);
                    prepare_terminal_frame(frame);
                }) {
                    break Err(err).or_raise(|| message("could not draw rebase progress"));
                }
                rendered = latest;
                last_draw = now;
            }
        };
        if worker.join().is_err() {
            return Err(message("rebase worker panicked").raise());
        }
        result
    })
}

fn load_patch_enrichment_state(
    repository: &gix::Repository,
    notes: &mut gix::note::Platform<'_>,
    commit_id: gix::ObjectId,
) -> Result<app::PatchEnrichmentState> {
    let object = repository.find_commit(commit_id)?;
    let commit = object.decode()?;
    if let Some(patch_id) = patch_id::for_display(repository, &commit)? {
        let change_id = change_id::effective(commit_id, commit.extra_headers().find_all(change_id::HEADER));
        let enrichment = enrich::load_patch(notes, change_id, patch_id)?;
        Ok(app::PatchEnrichmentState::Fresh {
            refackiewed: enrichment.refackiewed,
        })
    } else if commit.extra_headers().find(patch_id::HEADER).is_some() || edit::rebase::is_pending(&commit.into_owned()?)
    {
        Ok(app::PatchEnrichmentState::Stale)
    } else {
        Ok(app::PatchEnrichmentState::Missing)
    }
}

fn todo_progress_visible(elapsed: Duration) -> bool {
    elapsed >= TODO_PROGRESS_DELAY
}

#[tracing::instrument(skip_all, fields(parent = ?parent, ?kind))]
fn create_commit(
    terminal: &mut Terminal,
    repository_path: &Path,
    bare: bool,
    graph: &HistoryGraph,
    parent: Option<gix::ObjectId>,
    kind: edit::create::Kind,
    enhanced_keyboard: bool,
) -> Result<Option<edit::rebase::Perform>> {
    let mut repository = open_repository(repository_path, bare, false)
        .or_raise(|| message("could not open repository before creating commit"))?;
    repository.object_cache_size(None);
    let mut prepared = match kind {
        edit::create::Kind::Normal => edit::create::prepare(repository, parent)?,
        edit::create::Kind::Empty => edit::create::prepare_empty(repository, parent)?,
        edit::create::Kind::Below => edit::create::prepare_below(
            repository,
            parent.ok_or_raise(|| message("creating a commit below HEAD requires an existing commit"))?,
        )?,
    };
    if kind != edit::create::Kind::Empty && prepared.is_empty {
        bail!("the new commit would be empty; use new-empty instead");
    }
    let editor = prepared.editor.take().expect("prepared commits have an editor");
    let Some(edited) = edit::edit_document(
        terminal,
        editor,
        &prepared.document,
        &format!("tix-commit-{}.md", std::process::id()),
        enhanced_keyboard,
    )?
    else {
        return Ok(None);
    };
    let outcome = run_with_todo_progress(terminal, move |report| {
        let mut repository = open_repository(repository_path, bare, false)
            .or_raise(|| message("could not reopen repository after editing commit"))?;
        repository.object_cache_size(None);
        edit::create::apply_conflict_reporting(repository, graph, prepared, &edited, report)
    })?;
    Ok(Some(outcome))
}

#[tracing::instrument(skip_all)]
fn split_commit(
    terminal: &mut Terminal,
    repository_path: &Path,
    bare: bool,
    graph: &HistoryGraph,
    enhanced_keyboard: bool,
) -> Result<Option<edit::rebase::Outcome>> {
    let mut repository = open_repository(repository_path, bare, false)
        .or_raise(|| message("could not open repository before splitting HEAD"))?;
    repository.object_cache_size(None);
    let mut prepared = edit::split::prepare(repository, false)?;
    let editor = prepared.editor.take().expect("prepared splits have an editor");
    let Some(edited) = edit::edit_document(
        terminal,
        editor,
        &prepared.document,
        &format!("tix-split-{}.md", std::process::id()),
        enhanced_keyboard,
    )?
    else {
        return Ok(None);
    };
    run_with_todo_progress(terminal, move |report| {
        let mut repository = open_repository(repository_path, bare, false)
            .or_raise(|| message("could not reopen repository after editing split"))?;
        repository.object_cache_size(None);
        edit::split::apply_reporting(repository, graph, prepared, &edited, report)
    })
    .map(Some)
}

#[tracing::instrument(skip_all, fields(commit_id = %id))]
fn remove_commit(
    terminal: &mut Terminal,
    repository_path: &Path,
    bare: bool,
    graph: &HistoryGraph,
    id: gix::ObjectId,
    mode: edit::delete::Mode,
) -> Result<edit::delete::Perform> {
    run_with_todo_progress(terminal, move |report| {
        let mut repository = open_repository(repository_path, bare, false)
            .or_raise(|| message!("could not open repository to {} commit", mode.verb()))?;
        repository.object_cache_size(None);
        edit::delete::perform_conflict(repository, graph, id, mode, report)
    })
}

fn run_external_diff(
    terminal: &mut Terminal,
    mut command: gix::diff::blob::platform::prepare_diff_command::Command,
    enhanced_keyboard: bool,
) -> Result<()> {
    with_suspended_terminal(terminal, enhanced_keyboard, || {
        let status = command
            .status()
            .or_raise(|| message("could not launch external diff").with_program(command.get_program()));
        interrupt::finish_external();
        external_diff_status(&command, status?)
    })
}

fn run_pager(terminal: &mut Terminal, mut command: Command, diff: &BuiltInDiff, enhanced_keyboard: bool) -> Result<()> {
    with_suspended_terminal(terminal, enhanced_keyboard, || {
        let start = Instant::now();
        let mut child = command
            .spawn()
            .or_raise(|| message("could not launch diff pager").with_program(command.get_program()))?;
        let write_result = child.stdin.take().map_or_else(
            || Err(io::Error::other("pager stdin was not piped")),
            |mut stdin| diff.write_to(&mut stdin),
        );
        let status = child
            .wait()
            .or_raise(|| message("could not wait for diff pager").with_program(command.get_program()));
        interrupt::finish_external();
        interrupt::check().or_error()?;
        pager_write_result(write_result)
            .or_raise(|| message("diff pager communication failed").with_program(command.get_program()))?;
        pager_status(&command, status?)?;
        if pager_needs_acknowledgement(start.elapsed()) {
            wait_for_keypress()?;
        }
        Ok(())
    })
}

fn wait_for_keypress() -> Result<()> {
    terminal::enable_raw_mode().or_raise(|| message("could not read external program acknowledgement"))?;
    loop {
        if interrupt::requested() {
            return Ok(());
        }
        if matches!(
            read_terminal_event().or_raise(|| message("could not read external program acknowledgement"))?,
            Some(TerminalEvent::Key(KeyEvent {
                kind: KeyEventKind::Press,
                ..
            }))
        ) {
            return Ok(());
        }
    }
}

fn with_suspended_terminal<T>(
    terminal: &mut Terminal,
    enhanced_keyboard: bool,
    operation: impl FnOnce() -> Result<T>,
) -> Result<T> {
    interrupt::check().or_error()?;
    let suspend = terminal
        .backend_mut()
        .cleanup()
        .and_then(|()| disable_input(terminal.backend_mut(), enhanced_keyboard))
        .and_then(|()| terminal.show_cursor())
        .and_then(|()| terminal::disable_raw_mode())
        .and_then(|()| {
            execute!(
                terminal.backend_mut(),
                ResetColor,
                cursor::MoveTo(0, 0),
                Clear(ClearType::All)
            )
        });
    if let Err(err) = suspend {
        let _ = terminal::enable_raw_mode();
        let _ = enable_input(terminal.backend_mut(), enhanced_keyboard);
        let _ = terminal.hide_cursor();
        return Err(err).or_raise(|| message("could not suspend terminal for external program"));
    }

    let result = operation();
    let restore = terminal::enable_raw_mode()
        .and_then(|()| enable_input(terminal.backend_mut(), enhanced_keyboard))
        .and_then(|()| terminal.hide_cursor())
        .and_then(|()| terminal.clear());
    interrupt::check().or_error()?;
    let value = result?;
    restore.or_raise(|| message("could not restore terminal after external program"))?;
    Ok(value)
}

struct RemoteDeleteOutcome {
    deleted: usize,
    failures: Vec<String>,
}

fn push_remote_deletions(repository_path: &Path, groups: &[ref_tree::RemoteDeletion]) -> RemoteDeleteOutcome {
    let mut outcome = RemoteDeleteOutcome {
        deleted: 0,
        failures: Vec::new(),
    };
    for group in groups {
        if interrupt::requested() {
            break;
        }
        let result = (|| -> Result<ExitStatus> {
            let mut command = git_command(repository_path);
            command
                .arg("push")
                .arg(gix::path::from_bstr(group.remote.as_bstr())?.as_ref());
            for reference in &group.references {
                let mut refspec = b":".to_vec();
                refspec.extend_from_slice(reference.as_bstr());
                command.arg(gix::path::from_bstr(refspec.as_bstr())?.as_ref());
            }
            command.status().or_error()
        })();
        match result {
            Ok(status) if status.success() => outcome.deleted += group.references.len(),
            Ok(status) => outcome.failures.push(format!("{} exited with {status}", group.remote)),
            Err(err) => outcome.failures.push(format!("{}: {err}", group.remote)),
        }
    }
    interrupt::finish_external();
    outcome
}

fn external_diff_status(command: &Command, status: ExitStatus) -> Result<()> {
    if status.success() || status.code() == Some(1) {
        Ok(())
    } else {
        bail!("external diff failed".with_command_status(command, status))
    }
}

fn pager_write_result(result: io::Result<()>) -> Result<()> {
    match result {
        Err(err) if err.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        result => result.or_raise(|| message("could not write diff to pager")),
    }
}

fn pager_status(command: &Command, status: ExitStatus) -> Result<()> {
    if status.success() {
        Ok(())
    } else {
        bail!("diff pager failed".with_command_status(command, status))
    }
}

fn pager_needs_acknowledgement(elapsed: Duration) -> bool {
    elapsed <= IMMEDIATE_PAGER_EXIT
}

fn show_diff_view(
    terminal: &mut Terminal,
    mut diff: DiffView<'_>,
    picker: Option<(&worktrunk::Worktrees, bool)>,
) -> Result<bool> {
    let mut offset = 0usize;
    let mut horizontal_offset = 0usize;
    let mut focused = true;
    let ansi_color_disabled = Colored::ansi_color_disabled_memoized();
    loop {
        if interrupt::requested() {
            return Ok(true);
        }
        let size = terminal
            .size()
            .or_raise(|| message("could not determine diff viewport"))?;
        let frame_area = Rect::new(0, 0, size.width, size.height);
        let [list_area, diff_area] = picker.map_or([Rect::default(), frame_area], |(picker, _)| {
            worktrunk::areas(frame_area, picker.display_row_count())
        });
        let page = usize::from(diff_area.height.saturating_sub(2)).max(1);
        let end = diff.end_offset(page);
        let max = diff.max_offset(page);
        let horizontal_page = usize::from(diff.areas(diff_area)[1].width).max(1);
        let horizontal_max = diff.max_width().saturating_sub(horizontal_page);
        offset = offset.min(max);
        let page = page - usize::from(page > 1 && diff.sticky_header_index(offset).is_some());
        horizontal_offset = horizontal_offset.min(horizontal_max);
        let override_no_color = ansi_color_disabled && matches!(&diff, DiffView::Structural(view) if view.colored());
        if override_no_color {
            Colored::set_ansi_color_disabled(false);
        }
        let drawn = terminal.draw(|frame| {
            if let Some((picker, focused)) = picker {
                worktrunk::draw(frame, list_area, picker, focused);
            }
            diff.draw(frame, diff_area, offset, horizontal_offset);
            prepare_terminal_frame(frame);
        });
        if override_no_color {
            Colored::set_ansi_color_disabled(true);
        }
        drawn.or_raise(|| message("could not draw file diff"))?;
        let Some(event) = read_terminal_event().or_raise(|| message("could not read file diff input"))? else {
            continue;
        };
        if let DiffView::Structural(view) = &mut diff {
            match &event {
                TerminalEvent::Mouse(mouse) if focused => {
                    view.set_pointer(Some(Position::new(mouse.column, mouse.row)));
                }
                TerminalEvent::FocusLost => {
                    view.set_pointer(None);
                    view.close_prefix();
                }
                _ => {}
            }
        }
        let key = match event {
            TerminalEvent::FocusLost => {
                focused = false;
                continue;
            }
            TerminalEvent::FocusGained => {
                focused = true;
                continue;
            }
            TerminalEvent::Resize(_, _) => continue,
            TerminalEvent::Mouse(mouse) if focused => {
                if let DiffView::Structural(view) = &mut diff {
                    match mouse.kind {
                        MouseEventKind::Down(_) if view.close_prefix() => continue,
                        MouseEventKind::ScrollUp
                        | MouseEventKind::ScrollDown
                        | MouseEventKind::ScrollLeft
                        | MouseEventKind::ScrollRight => {
                            view.close_prefix();
                        }
                        _ => {}
                    }
                }
                if !diff.scroll_tree(mouse, diff_area, offset)
                    && let Some(position) = diff.mouse(mouse, diff_area, offset, horizontal_offset)
                {
                    (offset, horizontal_offset) = position;
                }
                continue;
            }
            TerminalEvent::Key(key) if focused && key.kind != KeyEventKind::Release => key,
            _ => continue,
        };
        if diff.key(key) {
            continue;
        }
        if !key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) {
            match key.code {
                KeyCode::Home | KeyCode::Char('g') => {
                    offset = 0;
                    continue;
                }
                KeyCode::End | KeyCode::Char('G') => {
                    offset = end;
                    continue;
                }
                _ => {}
            }
        }
        match action(key) {
            Some(Action::OpenDiff) => return Ok(false),
            Some(Action::ForceQuit | Action::Quit | Action::Cancel) => return Ok(true),
            Some(Action::MoveUp) => offset = offset.saturating_sub(1),
            Some(Action::MoveDown) => offset = offset.saturating_add(1).min(max),
            Some(Action::PageUp) => offset = offset.saturating_sub(page),
            Some(Action::PageDown) => offset = offset.saturating_add(page).min(max),
            Some(Action::HalfPageUp) => offset = offset.saturating_sub((page / 2).max(1)),
            Some(Action::HalfPageDown) => offset = offset.saturating_add((page / 2).max(1)).min(max),
            Some(Action::First) => offset = 0,
            Some(Action::Last) => offset = end,
            Some(Action::ScrollLeft) => horizontal_offset = horizontal_offset.saturating_sub(horizontal_page),
            Some(Action::ScrollRight) => {
                horizontal_offset = horizontal_offset.saturating_add(horizontal_page).min(horizontal_max);
            }
            _ => {}
        }
    }
}

fn load_commit_message(repository: &gix::Repository, id: gix::ObjectId) -> Result<BString> {
    let commit = repository.find_commit(id)?;
    Ok(commit.message_raw_sloppy().to_owned())
}

fn load_changes(
    repository: &gix::Repository,
    target: app::TreeDiffTarget,
    line_diff_pool: &mut LineDiffPool,
) -> Result<Changes> {
    let mut out = load_changes_without_lines(repository, target)?;
    let diffs = std::mem::take(&mut out.diffs);
    for (path, (change, lines)) in out.paths.iter_mut().zip(line_diff_pool.line_counts(diffs)?) {
        path.lines = lines;
        if let Some((insertions, removals)) = lines {
            out.lines_added += u64::from(insertions);
            out.lines_removed += u64::from(removals);
        }
        out.diffs.push(change);
    }
    Ok(out)
}

fn load_changes_without_lines(repository: &gix::Repository, target: app::TreeDiffTarget) -> Result<Changes> {
    load_changes_with_diff_options(repository, target, None)
}

fn load_changes_with_diff_options(
    repository: &gix::Repository,
    target: app::TreeDiffTarget,
    options: Option<gix::diff::Options>,
) -> Result<Changes> {
    let app::TreeDiffTarget::Commit {
        id,
        parent: requested_parent,
    } = target
    else {
        let app::TreeDiffTarget::Branch { base, tip } = target else {
            unreachable!("all tree diff targets are covered")
        };
        let old_tree = repository.find_commit(base)?.tree()?;
        let new_tree = repository.find_commit(tip)?.tree()?;
        let mut changes = load_tree_changes_with_diff_options(repository, Some(&old_tree), &new_tree, None, options)?;
        changes.range = Some(app::ComparedRange { base, tip });
        return Ok(changes);
    };
    let commit = repository.find_commit(id)?;
    let marked_parent = {
        let decoded = commit.decode()?;
        edit::rebase::marked_parent_ref(&decoded)?
    };
    let parents: Vec<_> = commit.parent_ids().map(gix::Id::detach).collect();
    let parent_index = requested_parent.checked_rem(parents.len()).unwrap_or_default();
    let selected_parent = parents.get(parent_index).copied();
    let (parent, compared_parent) = match marked_parent {
        Some(parent) => (parent, None),
        None => (
            selected_parent,
            (parents.len() > 1).then(|| ComparedParent {
                index: parent_index,
                total: parents.len(),
                id: selected_parent.expect("a merge has parents"),
            }),
        ),
    };
    let new_tree = commit.tree()?;
    let old_tree = match parent {
        Some(parent) => Some(repository.find_commit(parent)?.tree()?),
        None => None,
    };
    load_tree_changes_with_diff_options(repository, old_tree.as_ref(), &new_tree, compared_parent, options)
}

fn load_tree_changes_without_lines(
    repository: &gix::Repository,
    old_tree: Option<&gix::Tree<'_>>,
    new_tree: &gix::Tree<'_>,
    parent: Option<ComparedParent>,
) -> Result<Changes> {
    load_tree_changes_with_diff_options(repository, old_tree, new_tree, parent, None)
}

fn load_tree_changes_with_diff_options(
    repository: &gix::Repository,
    old_tree: Option<&gix::Tree<'_>>,
    new_tree: &gix::Tree<'_>,
    parent: Option<ComparedParent>,
    options: Option<gix::diff::Options>,
) -> Result<Changes> {
    let changes = repository.diff_tree_to_tree(old_tree, Some(new_tree), options)?;
    let mut out = Changes {
        parent,
        ..Changes::default()
    };
    for change in changes {
        use gix::object::tree::diff::ChangeDetached;
        let (kind, source, path, is_tree) = match &change {
            ChangeDetached::Addition {
                entry_mode, location, ..
            } => (ChangeKind::Added, None, location.clone(), entry_mode.is_tree()),
            ChangeDetached::Deletion {
                entry_mode, location, ..
            } => (ChangeKind::Deleted, None, location.clone(), entry_mode.is_tree()),
            ChangeDetached::Modification {
                previous_entry_mode,
                entry_mode,
                location,
                ..
            } => (
                if previous_entry_mode.kind() == entry_mode.kind() {
                    ChangeKind::Modified
                } else {
                    ChangeKind::TypeChanged
                },
                None,
                location.clone(),
                previous_entry_mode.is_tree() && entry_mode.is_tree(),
            ),
            ChangeDetached::Rewrite {
                source_location,
                source_entry_mode,
                entry_mode,
                location,
                copy,
                ..
            } => (
                if *copy { ChangeKind::Copied } else { ChangeKind::Renamed },
                Some(source_location.clone()),
                location.clone(),
                source_entry_mode.is_tree() || entry_mode.is_tree(),
            ),
        };
        if is_tree {
            continue;
        }
        out.paths.push(PathChange {
            kind,
            group: ChangeGroup::Tree,
            source,
            path,
            lines: None,
        });
        out.diffs.push(FileChange::tree(change));
    }
    Ok(out)
}

fn add_line_counts(repository: &gix::Repository, changes: &mut Changes) -> Result<Vec<LineCounts>> {
    let mut cache = without_textconv(repository.diff_resource_cache_for_tree_diff()?);
    let mut worktree = if changes
        .diffs
        .iter()
        .any(|change| matches!(change, FileChange::Worktree { .. }))
    {
        worktree_diff_cache(repository, gix::diff::blob::pipeline::Mode::ToGit)?.map(without_textconv)
    } else {
        None
    };
    let mut counts = Vec::with_capacity(changes.diffs.len());
    for (path, change) in changes.paths.iter_mut().zip(&changes.diffs) {
        let lines = line_counts_for_change(repository, change, &mut cache, worktree.as_mut())?;
        path.lines = lines;
        if let Some((added, removed)) = lines {
            changes.lines_added += u64::from(added);
            changes.lines_removed += u64::from(removed);
        }
        counts.push(lines);
        cache.clear_resource_cache_keep_allocation();
        if let Some(worktree) = &mut worktree {
            worktree.clear_resource_cache_keep_allocation();
        }
    }
    Ok(counts)
}

fn entry_mode(mode: gix::index::entry::Mode) -> Result<gix::objs::tree::EntryMode> {
    mode.to_tree_entry_mode()
        .ok_or_raise(|| message("status entry cannot be represented in a tree"))
}

fn staged_change(change: gix::diff::index::Change) -> Result<(PathChange, FileChange)> {
    use gix::diff::index::Change;
    use gix::object::tree::diff::ChangeDetached;

    let (kind, source, path, diff) = match change {
        Change::Addition {
            location,
            entry_mode: mode,
            id,
            ..
        } => {
            let entry_mode = entry_mode(mode)?;
            let path = location.into_owned();
            let diff = ChangeDetached::Addition {
                location: path.clone(),
                entry_mode,
                relation: None,
                id: id.into_owned(),
            };
            (ChangeKind::Added, None, path, diff)
        }
        Change::Deletion {
            location,
            entry_mode: mode,
            id,
            ..
        } => {
            let entry_mode = entry_mode(mode)?;
            let path = location.into_owned();
            let diff = ChangeDetached::Deletion {
                location: path.clone(),
                entry_mode,
                relation: None,
                id: id.into_owned(),
            };
            (ChangeKind::Deleted, None, path, diff)
        }
        Change::Modification {
            location,
            previous_entry_mode,
            previous_id,
            entry_mode: mode,
            id,
            ..
        } => {
            let previous_entry_mode = entry_mode(previous_entry_mode)?;
            let current_entry_mode = entry_mode(mode)?;
            let path = location.into_owned();
            let kind = if previous_entry_mode.kind() == current_entry_mode.kind() {
                ChangeKind::Modified
            } else {
                ChangeKind::TypeChanged
            };
            let diff = ChangeDetached::Modification {
                location: path.clone(),
                previous_entry_mode,
                previous_id: previous_id.into_owned(),
                entry_mode: current_entry_mode,
                id: id.into_owned(),
            };
            (kind, None, path, diff)
        }
        Change::Rewrite {
            source_location,
            source_entry_mode,
            source_id,
            location,
            entry_mode: mode,
            id,
            copy,
            ..
        } => {
            let source_entry_mode = entry_mode(source_entry_mode)?;
            let current_entry_mode = entry_mode(mode)?;
            let source = source_location.into_owned();
            let path = location.into_owned();
            let diff = ChangeDetached::Rewrite {
                source_location: source.clone(),
                source_entry_mode,
                source_relation: None,
                source_id: source_id.into_owned(),
                similarity: None,
                entry_mode: current_entry_mode,
                id: id.into_owned(),
                location: path.clone(),
                relation: None,
                copy,
            };
            (
                if copy { ChangeKind::Copied } else { ChangeKind::Renamed },
                Some(source),
                path,
                diff,
            )
        }
    };
    Ok((
        PathChange {
            kind,
            group: ChangeGroup::Staged,
            source,
            path,
            lines: None,
        },
        FileChange::tree(diff),
    ))
}

fn worktree_resource(entry: &gix::index::Entry, path: &gix::bstr::BStr) -> Result<DiffResource> {
    Ok(DiffResource {
        id: entry.id,
        mode: entry_mode(entry.mode)?,
        path: path.to_owned(),
    })
}

fn unstaged_change(
    item: gix::status::index_worktree::Item,
    object_hash: gix::hash::Kind,
) -> Result<Option<(PathChange, FileChange, bool)>> {
    use gix::status::index_worktree::Item;
    use gix::status::plumbing::index_as_worktree::{Change, EntryStatus};

    let (kind, source, path, diff, tracked) = match item {
        Item::Modification {
            entry,
            rela_path,
            status,
            ..
        } => {
            let old = worktree_resource(&entry, rela_path.as_bstr())?;
            match status {
                EntryStatus::Conflict { .. } => (
                    ChangeKind::Unmerged,
                    None,
                    rela_path,
                    FileChange::Unavailable("an unmerged path has no single file diff"),
                    true,
                ),
                EntryStatus::IntentToAdd => (
                    ChangeKind::Added,
                    None,
                    rela_path.clone(),
                    FileChange::Worktree {
                        old: None,
                        new: Some(DiffResource {
                            id: entry.id.kind().null(),
                            mode: old.mode,
                            path: rela_path,
                        }),
                    },
                    true,
                ),
                EntryStatus::NeedsUpdate(_) => return Ok(None),
                EntryStatus::Change(Change::Removed) => (
                    ChangeKind::Deleted,
                    None,
                    rela_path,
                    FileChange::Worktree {
                        old: Some(old),
                        new: None,
                    },
                    true,
                ),
                EntryStatus::Change(Change::Type { worktree_mode }) => {
                    let new_mode = entry_mode(worktree_mode)?;
                    (
                        ChangeKind::TypeChanged,
                        None,
                        rela_path.clone(),
                        FileChange::Worktree {
                            old: Some(old),
                            new: Some(DiffResource {
                                id: entry.id.kind().null(),
                                mode: new_mode,
                                path: rela_path,
                            }),
                        },
                        true,
                    )
                }
                EntryStatus::Change(Change::Modification {
                    executable_bit_changed, ..
                }) => {
                    let mode = if executable_bit_changed {
                        if old.mode.is_executable() {
                            gix::objs::tree::EntryKind::Blob
                        } else {
                            gix::objs::tree::EntryKind::BlobExecutable
                        }
                        .into()
                    } else {
                        old.mode
                    };
                    (
                        ChangeKind::Modified,
                        None,
                        rela_path.clone(),
                        FileChange::Worktree {
                            old: Some(old),
                            new: Some(DiffResource {
                                id: entry.id.kind().null(),
                                mode,
                                path: rela_path,
                            }),
                        },
                        true,
                    )
                }
                EntryStatus::Change(Change::SubmoduleModification(_)) => (
                    ChangeKind::Modified,
                    None,
                    rela_path,
                    FileChange::Unavailable("submodule changes don't have a file diff"),
                    true,
                ),
            }
        }
        Item::DirectoryContents { entry, .. } => {
            let mut path = entry.rela_path;
            let diff = if entry.disk_kind == Some(gix::dir::entry::Kind::Directory) {
                path.push(b'/');
                FileChange::Unavailable("untracked directories don't have a file diff; stage their files first")
            } else {
                let mode = match entry.disk_kind {
                    Some(gix::dir::entry::Kind::File) => gix::objs::tree::EntryKind::Blob.into(),
                    Some(gix::dir::entry::Kind::Symlink) => gix::objs::tree::EntryKind::Link.into(),
                    _ => return Ok(None),
                };
                FileChange::Worktree {
                    old: None,
                    new: Some(DiffResource {
                        id: object_hash.null(),
                        mode,
                        path: path.clone(),
                    }),
                }
            };
            (ChangeKind::Added, None, path, diff, false)
        }
        Item::Rewrite {
            source,
            dirwalk_entry,
            copy,
            ..
        } => {
            let source = source.rela_path().to_owned();
            let path = dirwalk_entry.rela_path;
            (
                if copy { ChangeKind::Copied } else { ChangeKind::Renamed },
                Some(source),
                path,
                FileChange::Unavailable("unstaged rewrite diffs aren't available"),
                true,
            )
        }
    };
    Ok(Some((
        PathChange {
            kind,
            group: ChangeGroup::Unstaged,
            source,
            path,
            lines: None,
        },
        diff,
        tracked,
    )))
}

fn load_worktree_changes_without_lines(
    repository: &gix::Repository,
    untracked: gix::status::UntrackedFiles,
) -> Result<Changes> {
    let items = repository
        .status(gix::progress::Discard, Some(repository.status_thread_pool(None, None)?))?
        .should_interrupt(gix::interrupt::is_triggered)
        .untracked_files(untracked)
        .index_worktree_options_mut(|options| {
            options.sorting = Some(gix::status::plumbing::index_as_worktree_with_renames::Sorting::ByPathCaseSensitive);
        })
        .into_vec(None)?;
    status_rows(items, repository.object_hash())
}

fn load_worktree_diff_changes(repository: &gix::Repository) -> Result<Changes> {
    let mut changes = load_worktree_changes_without_lines(repository, gix::status::UntrackedFiles::Files)?;
    add_line_counts(repository, &mut changes)?;
    Ok(changes)
}

fn worktree_row_key(path: &PathChange) -> (bool, bool, &gix::bstr::BStr) {
    (
        path.kind != ChangeKind::Unmerged,
        path.group != ChangeGroup::Staged,
        path.path.as_bstr(),
    )
}

fn status_rows(items: impl IntoIterator<Item = gix::status::Item>, object_hash: gix::hash::Kind) -> Result<Changes> {
    let mut rows = Vec::new();
    let mut has_tracked_changes = false;
    for item in items {
        match item {
            gix::status::Item::TreeIndex(change) => {
                has_tracked_changes = true;
                rows.push(staged_change(change)?);
            }
            gix::status::Item::IndexWorktree(item) => {
                if let Some((path, diff, tracked)) = unstaged_change(item, object_hash)? {
                    has_tracked_changes |= tracked;
                    rows.push((path, diff));
                }
            }
        }
    }
    rows.sort_by(|(a, _), (b, _)| worktree_row_key(a).cmp(&worktree_row_key(b)));

    let (paths, diffs): (Vec<_>, Vec<_>) = rows.into_iter().unzip();
    Ok(Changes {
        paths,
        diffs,
        has_tracked_changes,
        ..Changes::default()
    })
}

fn add_worktree_line_counts(mut out: Changes, line_diff_pool: &mut LineDiffPool) -> Result<Changes> {
    let diffs = std::mem::take(&mut out.diffs);
    for (path, (change, lines)) in out.paths.iter_mut().zip(line_diff_pool.line_counts(diffs)?) {
        path.lines = lines;
        if let Some((insertions, removals)) = lines {
            out.lines_added += u64::from(insertions);
            out.lines_removed += u64::from(removals);
        }
        out.diffs.push(change);
    }
    Ok(out)
}

fn load_worktree_changes(repository: &gix::Repository, line_diff_pool: &mut LineDiffPool) -> Result<Changes> {
    let status = repository
        .status(gix::progress::Discard, Some(repository.status_thread_pool(None, None)?))
        .or_raise(|| message("could not initialize worktree status"))?
        .should_interrupt(gix::interrupt::is_triggered)
        .untracked_files(gix::status::UntrackedFiles::Collapsed)
        .index_worktree_options_mut(|options| {
            options.sorting = Some(gix::status::plumbing::index_as_worktree_with_renames::Sorting::ByPathCaseSensitive);
        })
        .into_iter(Vec::<BString>::new())
        .or_raise(|| message("could not start worktree status"))?;
    let mut items = Vec::new();
    let mut warnings = std::collections::BTreeSet::new();
    for item in status {
        match item {
            Ok(item) => items.push(item),
            Err(err) => {
                let Some(entry) = err.error().downcast_ref::<gix::status::plumbing::EntryError>() else {
                    return Err(err.and_raise(message("could not obtain worktree status")));
                };
                warnings.insert(worktree_status_warning(entry, &err, err.probable_cause()));
            }
        }
    }
    let mut rows = status_rows(items, repository.object_hash())?;
    rows.status_errors = warnings;
    add_worktree_line_counts(rows, line_diff_pool)
}

fn worktree_status_warning(
    entry: &gix::status::plumbing::EntryError,
    err: &dyn std::fmt::Display,
    cause: &dyn std::error::Error,
) -> (Option<BString>, String) {
    let diagnostic = match &entry.relative_path {
        Some(path) => format!("{path:?} · {cause}"),
        None => format!("{err:#}"),
    };
    (entry.relative_path.clone(), diagnostic)
}

fn monitored_worktree_changes(
    repository: &gix::Repository,
    refresh: &gix::status::monitor::Refresh,
    previous: Option<&Changes>,
    pool: &mut LineDiffPool,
) -> Result<Changes> {
    use gix::status::monitor::Change;

    let snapshot = refresh.snapshot();

    // Indexed and external attributes can change without a local attribute event.
    // Keep their contents and the resolved configuration alongside reusable counts.
    let index = repository.index_or_load_from_head_or_empty()?;
    let ignore_case = repository
        .config_snapshot()
        .boolean("core.ignoreCase")
        .unwrap_or_default();
    let case = if ignore_case {
        gix::glob::pattern::Case::Fold
    } else {
        gix::glob::pattern::Case::Sensitive
    };
    let mut global_attributes = Vec::new();
    for path in repository
        .attribute_global_paths()?
        .into_iter()
        .chain([repository.common_dir().join("info/attributes")])
    {
        let contents = match std::fs::read(&path) {
            Ok(contents) => Some(contents),
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::IsADirectory | io::ErrorKind::NotADirectory
                ) || cfg!(windows) && err.kind() == io::ErrorKind::PermissionDenied =>
            {
                None
            }
            Err(err) => {
                return Err(err).or_raise(|| message!("could not read attributes at {}", path.display()));
            }
        };
        global_attributes.push((path, contents));
    }
    let staged_diff_key = StagedDiffKey {
        configuration: repository.config_snapshot().plumbing().to_bstring(),
        configuration_metadata: repository
            .config_snapshot()
            .plumbing()
            .sections()
            .map(|section| section.meta().clone())
            .collect(),
        global_attributes,
        indexed_attributes: gix_worktree::stack::State::AttributesStack(Default::default()).id_mappings_from_index(
            &index,
            index.path_backing(),
            case,
        ),
    };
    let configuration_changed = pool.staged_diff_key.as_ref().is_none_or(|previous| {
        previous.configuration != staged_diff_key.configuration
            || previous.configuration_metadata != staged_diff_key.configuration_metadata
    });
    if configuration_changed {
        pool.active = None;
        pool.last_used = None;
    }
    let external_attributes_changed = pool
        .staged_diff_key
        .as_ref()
        .is_none_or(|previous| previous.global_attributes != staged_diff_key.global_attributes);
    let staged_diff_key_changed = pool.staged_diff_key.as_ref() != Some(&staged_diff_key);
    let rank = |group| match group {
        ChangeGroup::Staged => 0,
        ChangeGroup::Unstaged => 1,
        ChangeGroup::Tree => 2,
    };
    let mut out = if previous.is_none() || refresh.coverage().is_full() {
        // The display can lag behind an already published snapshot after a presentation failure.
        status_rows(snapshot.iter().flatten().cloned(), repository.object_hash())?
    } else {
        // Compare once. All removals must precede additions when a path changes origin.
        let changes: Vec<_> = refresh.changes().collect();
        let removed = status_rows(
            changes.iter().copied().filter_map(|change| match change {
                Change::Deletion(item) | Change::Modification { previous: item, .. } => Some(item.clone()),
                Change::Addition(_) => None,
            }),
            repository.object_hash(),
        )?;
        let mut removals: HashMap<_, Vec<_>> = HashMap::new();
        for (path, diff) in removed.paths.iter().zip(&removed.diffs) {
            removals
                .entry((rank(path.group), path.path.as_bstr()))
                .or_default()
                .push((path, diff));
        }
        let mut rows = Vec::new();
        for (path, diff) in previous
            .into_iter()
            .flat_map(|changes| changes.paths.iter().zip(&changes.diffs))
        {
            if let Some(removed) = removals.get_mut(&(rank(path.group), path.path.as_bstr()))
                && let Some(position) = removed
                    .iter()
                    .position(|(old, old_diff)| old.kind == path.kind && old.source == path.source && *old_diff == diff)
            {
                removed.remove(position);
            } else {
                rows.push((path.clone(), diff.clone()));
            }
        }
        let added = status_rows(
            changes.into_iter().filter_map(|change| match change {
                Change::Addition(item) | Change::Modification { current: item, .. } => Some(item.clone()),
                Change::Deletion(_) => None,
            }),
            repository.object_hash(),
        )?;
        rows.extend(added.paths.into_iter().zip(added.diffs));
        rows.sort_by(|(a, _), (b, _)| worktree_row_key(a).cmp(&worktree_row_key(b)));
        let (paths, diffs) = rows.into_iter().unzip();
        Changes {
            paths,
            diffs,
            ..Changes::default()
        }
    };
    out.status_errors = snapshot
        .entry_errors()
        .map(|err| worktree_status_warning(err.error(), err, err.probable_cause()))
        .collect();
    out.has_tracked_changes = snapshot.iter().flatten().any(|item| {
        matches!(
            item,
            gix::status::Item::TreeIndex(_)
                | gix::status::Item::IndexWorktree(
                    gix::status::index_worktree::Item::Modification { .. }
                        | gix::status::index_worktree::Item::Rewrite { .. }
                )
        )
    });
    let mut old: HashMap<_, Vec<_>> = HashMap::new();
    for (path, diff) in previous
        .into_iter()
        .flat_map(|changes| changes.paths.iter().zip(&changes.diffs))
    {
        old.entry((rank(path.group), path.path.as_bstr()))
            .or_default()
            .push((path, diff));
    }
    let mut positions = Vec::new();
    let mut diffs = Vec::new();
    for (position, (path, diff)) in out.paths.iter_mut().zip(&out.diffs).enumerate() {
        let covered = match path.group {
            ChangeGroup::Staged => staged_diff_key_changed,
            ChangeGroup::Unstaged if configuration_changed || external_attributes_changed => true,
            ChangeGroup::Unstaged => refresh.coverage().covers_worktree_path(path.path.as_bstr()),
            ChangeGroup::Tree => true,
        };
        if !covered
            && let Some((old_path, _)) = old.get(&(rank(path.group), path.path.as_bstr())).and_then(|rows| {
                rows.iter().find(|(old_path, old_diff)| {
                    old_path.kind == path.kind && old_path.source == path.source && *old_diff == diff
                })
            })
        {
            path.lines = old_path.lines;
        } else {
            positions.push(position);
            diffs.push(diff.clone());
        }
    }
    if !diffs.is_empty() {
        for (position, (diff, lines)) in positions.into_iter().zip(pool.line_counts(diffs)?) {
            out.paths[position].lines = lines;
            out.diffs[position] = diff;
        }
    }
    for (added, removed) in out.paths.iter().filter_map(|path| path.lines) {
        out.lines_added += u64::from(added);
        out.lines_removed += u64::from(removed);
    }
    pool.staged_diff_key = Some(staged_diff_key);
    Ok(out)
}

fn actor_bytes(author: &app::Author) -> Vec<u8> {
    let mut out = Vec::with_capacity(author.name.len() + author.email.len() + 3);
    out.extend_from_slice(author.name);
    out.extend_from_slice(b" <");
    out.extend_from_slice(author.email);
    out.push(b'>');
    out
}

fn should_draw(dirty: bool, streaming: bool, since_draw: Duration) -> bool {
    dirty && (!streaming || since_draw >= FRAME_INTERVAL)
}

fn history_is_ready_to_draw(state: State, commits: usize) -> bool {
    commits != 0 || state != State::Loading
}

fn poll_timeout(
    streaming: bool,
    events: usize,
    dirty: bool,
    since_draw: Duration,
    wake_after: Option<Duration>,
) -> Option<Duration> {
    let frame_timeout = streaming.then(|| {
        if events == EVENT_BATCH_SIZE {
            Duration::ZERO
        } else if dirty {
            FRAME_INTERVAL.saturating_sub(since_draw)
        } else {
            FRAME_INTERVAL
        }
    });
    match (frame_timeout, wake_after) {
        (Some(frame), Some(wake_after)) => Some(frame.min(wake_after)),
        (Some(frame), None) => Some(frame),
        (None, wake_after) => wake_after,
    }
}

fn action(key: KeyEvent) -> Option<Action> {
    action_with_shortcut_groups(key, false, false, false, false)
}

#[derive(Debug, Eq, PartialEq)]
enum MenuInput<T> {
    Pass,
    Handled,
    Submit(T),
}

type CommandMenuInput = MenuInput<Action>;

fn command_picker_items(commands: &[MenuCommand]) -> Vec<MenuItem<'_, CommandId>> {
    commands
        .iter()
        .map(|command| {
            MenuItem::with_search_prefix(
                command.label,
                command.search_prefix(),
                command.group.prefix(),
                command.id,
            )
        })
        .collect()
}

fn view_commands(app: &App, decorations: &Decorations, ref_tree: &ref_tree::Tree) -> Vec<MenuCommand> {
    if ref_tree.is_active() {
        ref_tree.commands(app)
    } else {
        command_menu::commands(app, decorations, app.has_verifiable_signatures())
    }
}

fn opens_command_menu(event: &TerminalEvent, command_menu_open: bool, ref_tree_active: bool) -> bool {
    !command_menu_open
        && !ref_tree_active
        && matches!(
            event,
            TerminalEvent::Key(KeyEvent {
                code: KeyCode::Char('p'),
                modifiers: KeyModifiers::NONE,
                kind: KeyEventKind::Press,
                ..
            })
        )
}

fn swallow_command_menu_key_event(event: &TerminalEvent, suppressed: &mut Option<KeyCode>) -> bool {
    let Some(expected) = suppressed.take() else {
        return false;
    };
    match event {
        TerminalEvent::Key(key) if key.code == expected && key.kind == KeyEventKind::Repeat => {
            *suppressed = Some(expected);
            true
        }
        TerminalEvent::Key(key) if key.code == expected && key.kind == KeyEventKind::Release => true,
        _ => false,
    }
}

fn command_menu_input(event: &TerminalEvent, menu: &mut Menu<CommandId>, commands: &[MenuCommand]) -> CommandMenuInput {
    let items = command_picker_items(commands);
    match menu_input(event, menu, &items) {
        MenuInput::Pass => CommandMenuInput::Pass,
        MenuInput::Handled => CommandMenuInput::Handled,
        MenuInput::Submit(id) => CommandMenuInput::Submit(
            commands
                .iter()
                .find(|command| command.id == id)
                .expect("a submitted command came from the current catalog")
                .action
                .clone(),
        ),
    }
}

fn menu_input<T: Clone + Eq>(event: &TerminalEvent, menu: &mut Menu<T>, items: &[MenuItem<'_, T>]) -> MenuInput<T> {
    match event {
        TerminalEvent::FocusGained | TerminalEvent::FocusLost | TerminalEvent::Resize(_, _) => MenuInput::Pass,
        TerminalEvent::Mouse(_) => MenuInput::Handled,
        TerminalEvent::Paste(text) => {
            menu.paste(text, items);
            MenuInput::Handled
        }
        TerminalEvent::Key(key) if key.kind == KeyEventKind::Release => MenuInput::Handled,
        TerminalEvent::Key(key) if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) => {
            MenuInput::Pass
        }
        TerminalEvent::Key(key) => {
            let selected = match key.code {
                KeyCode::Esc => {
                    menu.close();
                    return MenuInput::Handled;
                }
                KeyCode::Enter => menu.submit_selected(items),
                KeyCode::Up => {
                    menu.up(items);
                    None
                }
                KeyCode::Down => {
                    menu.down(items);
                    None
                }
                KeyCode::Left => {
                    menu.left();
                    None
                }
                KeyCode::Right => {
                    menu.right();
                    None
                }
                KeyCode::Home => {
                    menu.home();
                    None
                }
                KeyCode::End => {
                    menu.end();
                    None
                }
                KeyCode::Backspace => {
                    menu.backspace(items);
                    None
                }
                KeyCode::Delete => {
                    menu.delete(items);
                    None
                }
                KeyCode::Char('p') if key.kind == KeyEventKind::Repeat && menu.query().is_empty() => None,
                KeyCode::Char(digit)
                    if digit.is_ascii_digit()
                        && !key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                {
                    menu.submit_digit(digit, items)
                }
                KeyCode::Char(character) if !key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => {
                    menu.insert(character, items);
                    None
                }
                _ => None,
            };
            selected.map_or(MenuInput::Handled, MenuInput::Submit)
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
enum PastedCommit {
    Unique(gix::ObjectId),
    Ambiguous {
        change_id: gix::hash::ChangeId,
        candidates: Vec<gix::ObjectId>,
    },
}

fn resolve_pasted_commit(
    repository: &gix::Repository,
    pasted: &str,
    change_id_candidates: impl IntoIterator<Item = gix::ObjectId>,
) -> Result<PastedCommit> {
    let id = pasted.trim();
    let (id, paired_change_id) = id
        .split_once(char::is_whitespace)
        .map_or((id, None), |(id, change_id)| (id, Some(change_id.trim())));
    gix::error::ensure!(
        !id.is_empty(),
        message("expected a commit hash, optionally followed by its change ID, or a full change ID")
    );
    if id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        let object = repository
            .rev_parse(id.as_bytes().as_bstr())
            .or_raise(|| message("could not resolve pasted commit ID"))?
            .single()
            .ok_or_raise(|| message("pasted commit ID is ambiguous"))?
            .object()
            .or_raise(|| message("could not read pasted object"))?;
        gix::error::ensure!(
            object.kind == gix::object::Kind::Commit,
            message("pasted object is not a commit")
        );
        if let Some(paired_change_id) = paired_change_id {
            let paired_change_id = gix::hash::ChangeId::from_reverse_hex(paired_change_id.as_bytes())
                .or_raise(|| message("expected a full reverse-hex change ID after the commit ID"))?;
            gix::error::ensure!(
                change_id::for_commit(repository, object.id)? == paired_change_id,
                "pasted change ID does not match the commit"
            );
        }
        return Ok(PastedCommit::Unique(object.id));
    }

    gix::error::ensure!(
        paired_change_id.is_none(),
        "expected the commit ID before the change ID"
    );
    let change_id = gix::hash::ChangeId::from_reverse_hex(id.as_bytes())
        .or_raise(|| message("expected a commit hash, optionally followed by its change ID, or a full change ID"))?;
    let mut candidates = Vec::new();
    for commit_id in change_id_candidates {
        if change_id::for_commit(repository, commit_id)? == change_id {
            candidates.push(commit_id);
        }
    }
    match candidates.len() {
        0 => bail!("pasted change ID is not present in the Tix view"),
        1 => Ok(PastedCommit::Unique(candidates[0])),
        _ => Ok(PastedCommit::Ambiguous { change_id, candidates }),
    }
}

fn diagnostic_key(character: char) -> KeyEvent {
    let code = match character {
        '\t' => KeyCode::Tab,
        '\n' | '\r' => KeyCode::Enter,
        '\u{1b}' => KeyCode::Esc,
        character => KeyCode::Char(character),
    };
    let modifiers = if character.is_uppercase() {
        KeyModifiers::SHIFT
    } else {
        KeyModifiers::NONE
    };
    KeyEvent::new(code, modifiers)
}

fn next_diagnostic_input(inputs: &mut VecDeque<KeyEvent>, state: State, busy: bool) -> Option<KeyEvent> {
    (state == State::Complete && !busy)
        .then(|| inputs.pop_front())
        .flatten()
}

fn diagnostic_action(key: KeyEvent, app: &App) -> Option<Action> {
    app_action(key, app).filter(|action| {
        (action_allowed_during_rebase_continuation(Some(action), app.changes_focus.is_some())
            || matches!(action, Action::ToggleActions | Action::ToggleEnrich))
            && !matches!(
                action,
                Action::Copy | Action::CopyPath(_) | Action::CopyAuthor | Action::ForceQuit | Action::Quit
            )
    })
}

fn app_action(key: KeyEvent, app: &App) -> Option<Action> {
    if key.code == KeyCode::Enter && key.modifiers.contains(KeyModifiers::SHIFT) {
        return (key.kind == KeyEventKind::Press).then_some(Action::OpenStructuralDiff);
    }
    if app.tree_selection_active() {
        if key.kind == KeyEventKind::Release {
            return None;
        }
        if matches!(key.code, KeyCode::Esc | KeyCode::Enter | KeyCode::Char(' ')) && key.kind != KeyEventKind::Press {
            return None;
        }
        if key.code == KeyCode::Esc {
            return Some(Action::Cancel);
        }
        if app.topological_navigation_active() {
            return topological_selection_action(key);
        }
        if key.code == KeyCode::Enter {
            return Some(Action::ConfirmTreeSelection);
        }
        if app.tree_selection_source_active() && key.modifiers == KeyModifiers::NONE {
            match key.code {
                KeyCode::Char('h') => return Some(Action::PreviousTreeLeaf),
                KeyCode::Char('l') => return Some(Action::NextTreeLeaf),
                _ => {}
            }
        }
    }
    if key.code == KeyCode::Char(' ')
        && app.changes_focus.is_none()
        && !app.entry_selection_active()
        && !app.topological_navigation_active()
        && !key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
    {
        return (key.kind == KeyEventKind::Press).then_some(if key.modifiers.contains(KeyModifiers::SHIFT) {
            Action::SelectSubtree
        } else {
            Action::SelectTree
        });
    }
    if app.entry_selection_active() {
        return entry_selection_action(key);
    }
    if app.topological_navigation_active() {
        return topological_selection_action(key);
    }
    if key.kind == KeyEventKind::Press && key.modifiers.is_empty() && app.can_position_selection() {
        if app.viewport_expanded
            && let KeyCode::Char(letter) = key.code
            && let Some(action) = command_menu::shortcut_action(command_menu::CommandGroup::Viewport, letter)
        {
            return Some(action);
        }
        if key.code == KeyCode::Char('z') {
            return Some(Action::ToggleViewport);
        }
    }
    if key.kind != KeyEventKind::Release {
        #[expect(
            clippy::manual_range_patterns,
            reason = "these are separate keys that only happen to be consecutive letters"
        )]
        let shifted = key.modifiers.contains(KeyModifiers::SHIFT) || matches!(key.code, KeyCode::Char('J' | 'K' | 'L'));
        if shifted {
            if app.changes_focus.is_none() {
                match key.code {
                    KeyCode::Up | KeyCode::Char('k' | 'K') => return Some(Action::TopologicalUp),
                    KeyCode::Down | KeyCode::Char('j' | 'J') => {
                        return Some(Action::TopologicalDown);
                    }
                    _ => {}
                }
            } else {
                match key.code {
                    KeyCode::Up | KeyCode::Char('k' | 'K') => return Some(Action::MoveUp),
                    KeyCode::Down | KeyCode::Char('j' | 'J') => return Some(Action::MoveDown),
                    KeyCode::Left => return Some(Action::ScrollLeft),
                    KeyCode::Right | KeyCode::Char('l' | 'L') => return Some(Action::ScrollRight),
                    _ => {}
                }
            }
        }

        let paging = match key.code {
            KeyCode::PageUp => Some((Action::PageUp, app.viewport_rows.max(1), false)),
            KeyCode::PageDown => Some((Action::PageDown, app.viewport_rows.max(1), true)),
            KeyCode::Char('u' | 'U') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                Some((Action::HalfPageUp, (app.viewport_rows / 2).max(1), false))
            }
            KeyCode::Char('d' | 'D') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                Some((Action::HalfPageDown, (app.viewport_rows / 2).max(1), true))
            }
            KeyCode::Char('b' | 'B') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                Some((Action::PageUp, app.viewport_rows.max(1), false))
            }
            KeyCode::Char('f' | 'F') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                Some((Action::PageDown, app.viewport_rows.max(1), true))
            }
            _ => None,
        };
        if let Some((cursor_action, distance, down)) = paging {
            let shifted =
                key.modifiers.contains(KeyModifiers::SHIFT) || matches!(key.code, KeyCode::Char('U' | 'D' | 'B' | 'F'));
            if !shifted || app.changes_focus.is_some() || app.commit_paging_active() {
                return Some(cursor_action);
            }
            return Some(if down {
                Action::PanDownBy(distance)
            } else {
                Action::PanUpBy(distance)
            });
        }
    }
    let action = action_with_shortcut_groups(
        key,
        app.history_display_expanded,
        app.actions_expanded,
        app.enrich_expanded,
        app.information_expanded || app.changes_focus.is_some(),
    );
    match action {
        Some(Action::ForgeSync) if !app.forge_sync_available => Some(Action::First),
        Some(Action::ForgeSync) if key.kind != KeyEventKind::Press => None,
        Some(Action::Push) if app.changes_focus == Some(ChangePane::Tree) && !app.actions_expanded => {
            Some(Action::CycleChangesParent)
        }
        action => action,
    }
}

fn cancel_undo_redo_on_input(event: &TerminalEvent, app: &mut App) -> bool {
    let cancel = match event {
        TerminalEvent::Key(key) if key.kind == KeyEventKind::Release || matches!(key.code, KeyCode::Modifier(_)) => {
            false
        }
        // Classify repeats without dismissing the prompt; the action decoder still ignores them.
        TerminalEvent::Key(key) => !matches!(
            app_action(
                KeyEvent {
                    kind: KeyEventKind::Press,
                    ..*key
                },
                app,
            ),
            Some(Action::Undo | Action::Redo | Action::Cancel)
        ),
        TerminalEvent::FocusLost | TerminalEvent::Mouse(_) | TerminalEvent::Paste(_) => true,
        TerminalEvent::FocusGained | TerminalEvent::Resize(_, _) => false,
    };
    cancel && app.cancel_undo_redo_confirmation()
}

fn entry_selection_action(key: KeyEvent) -> Option<Action> {
    if key.kind == KeyEventKind::Release {
        return None;
    }
    match key.code {
        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => Some(Action::ForceQuit),
        KeyCode::Char('q') if key.modifiers == KeyModifiers::NONE => Some(Action::Quit),
        KeyCode::Esc => Some(Action::Cancel),
        KeyCode::Enter => Some(Action::SubmitEntrySelection),
        KeyCode::Backspace => Some(Action::SelectEntryBackspace),
        KeyCode::Char(digit)
            if digit.is_ascii_digit() && !key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
        {
            Some(Action::SelectEntryInput(digit.to_string()))
        }
        _ => None,
    }
}

fn topological_selection_action(key: KeyEvent) -> Option<Action> {
    if key.kind == KeyEventKind::Release {
        return None;
    }
    match key.code {
        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => Some(Action::ForceQuit),
        KeyCode::Char('q') if key.modifiers == KeyModifiers::NONE => Some(Action::Quit),
        KeyCode::Esc => Some(Action::CancelTopological),
        KeyCode::Enter => Some(Action::SubmitTopological),
        KeyCode::Left | KeyCode::Char('h' | 'H')
            if !key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
        {
            Some(Action::PreviousChild)
        }
        KeyCode::Right | KeyCode::Char('l' | 'L')
            if !key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
        {
            Some(Action::NextChild)
        }
        _ => None,
    }
}

fn action_allowed_during_rebase_continuation(action: Option<&Action>, changes_focused: bool) -> bool {
    matches!(
        action,
        None | Some(
            Action::MoveUp
                | Action::MoveDown
                | Action::MoveUpBy(_)
                | Action::MoveDownBy(_)
                | Action::SelectHistoryRow { .. }
                | Action::SelectChangeRoot(_)
                | Action::SelectChange { .. }
                | Action::PanUpBy(_)
                | Action::PanDownBy(_)
                | Action::PositionSelection(_)
                | Action::TopologicalUp
                | Action::TopologicalDown
                | Action::PreviousChild
                | Action::NextChild
                | Action::SubmitTopological
                | Action::CancelTopological
                | Action::CycleDuplicate
                | Action::ScrollLeft
                | Action::ScrollRight
                | Action::HalfPageUp
                | Action::HalfPageDown
                | Action::PageUp
                | Action::PageDown
                | Action::First
                | Action::Last
                | Action::ToggleDate
                | Action::CycleIds
                | Action::ToggleName
                | Action::ToggleEmail
                | Action::ToggleTrailers
                | Action::ToggleMailmap
                | Action::ToggleForgeCi
                | Action::CycleRefs
                | Action::ToggleRefs
                | Action::SelectEntry
                | Action::SelectEntryInput(_)
                | Action::SelectEntryBackspace
                | Action::SubmitEntrySelection
                | Action::ToggleHistoryDisplay
                | Action::ToggleInformation
                | Action::ToggleViewport
                | Action::ToggleAlign
                | Action::ToggleCommit
                | Action::ToggleCommitFullscreen
                | Action::ToggleActions
                | Action::ToggleChanges
                | Action::ToggleChangesVisibility
                | Action::ToggleRefTree
                | Action::ToggleHidden
                | Action::Refresh
                | Action::ToggleChangesFocus
                | Action::CycleChangesParent
                | Action::Copy
                | Action::CopyPath(_)
                | Action::CopyAuthor
                | Action::OpenStructuralDiff
                | Action::ForceQuit
                | Action::Quit
        )
    ) || (changes_focused
        && matches!(
            action,
            Some(Action::OpenDiff | Action::Cancel | Action::Quit | Action::Delete)
        ))
}

fn action_with_shortcut_groups(
    key: KeyEvent,
    history_display_expanded: bool,
    actions_expanded: bool,
    enrich_expanded: bool,
    information_expanded: bool,
) -> Option<Action> {
    if key.kind == KeyEventKind::Release {
        return None;
    }
    let code = match key.code {
        KeyCode::Char(letter) if key.modifiers.contains(KeyModifiers::SHIFT) => KeyCode::Char(match letter {
            '2' => '@',
            '/' => '?',
            letter => letter.to_ascii_uppercase(),
        }),
        code => code,
    };
    let action = match code {
        KeyCode::Tab => Some(Action::ToggleChangesFocus),
        KeyCode::Enter if key.modifiers.contains(KeyModifiers::SHIFT) => {
            (key.kind == KeyEventKind::Press).then_some(Action::OpenStructuralDiff)
        }
        KeyCode::Enter => Some(Action::OpenDiff),
        KeyCode::Char('c' | 'C') if key.modifiers.contains(KeyModifiers::CONTROL) => Some(Action::ForceQuit),
        KeyCode::Char('b' | 'B') if key.modifiers.contains(KeyModifiers::CONTROL) => Some(Action::PageUp),
        KeyCode::Char('f' | 'F') if key.modifiers.contains(KeyModifiers::CONTROL) => Some(Action::PageDown),
        KeyCode::Char('u' | 'U') if key.modifiers.contains(KeyModifiers::CONTROL) => Some(Action::HalfPageUp),
        KeyCode::Char('d' | 'D') if key.modifiers.contains(KeyModifiers::CONTROL) => Some(Action::HalfPageDown),
        KeyCode::Char('v') => Some(Action::ToggleHistoryDisplay),
        KeyCode::Char('a') => Some(Action::ToggleActions),
        KeyCode::Char('n') => Some(Action::ToggleEnrich),
        KeyCode::Char('?') => Some(Action::ToggleInformation),
        _ => None,
    }
    .or_else(|| {
        let KeyCode::Char(letter) = code else {
            return None;
        };
        use command_menu::CommandGroup::{Actions, Enrich, Information, View};
        [
            (actions_expanded, Actions),
            (history_display_expanded, View),
            (enrich_expanded, Enrich),
            (information_expanded, Information),
        ]
        .into_iter()
        .filter(|(expanded, _)| *expanded)
        .find_map(|(_, group)| command_menu::shortcut_action(group, letter))
    })
    .or(match code {
        KeyCode::Char('u') => Some(Action::Undo),
        KeyCode::Char('U') => Some(Action::Redo),
        KeyCode::Char('P') => Some(Action::Push),
        KeyCode::Char('H') => Some(Action::ToggleHidden),
        KeyCode::Char('C') => Some(Action::ToggleChangesVisibility),
        KeyCode::Char('q') => Some(Action::Quit),
        KeyCode::Esc => Some(Action::Cancel),
        KeyCode::Up | KeyCode::Char('k') => Some(Action::MoveUp),
        KeyCode::Down | KeyCode::Char('j') => Some(Action::MoveDown),
        KeyCode::Char('x') => Some(Action::CycleDuplicate),
        KeyCode::Char('h') => Some(Action::ScrollLeft),
        KeyCode::Char('l') => Some(Action::ScrollRight),
        KeyCode::PageUp => Some(Action::PageUp),
        KeyCode::PageDown => Some(Action::PageDown),
        KeyCode::Home | KeyCode::Char('g') => Some(Action::First),
        KeyCode::End | KeyCode::Char('G') => Some(Action::Last),
        KeyCode::Char('R') => Some(Action::Refresh),
        KeyCode::Char('2') if key.modifiers == KeyModifiers::NONE => Some(Action::TimeTravel { stash: true }),
        KeyCode::Char('@') => Some(Action::TimeTravel { stash: false }),
        KeyCode::Char('m' | ']') => Some(Action::ToggleCommit),
        KeyCode::Char('`') if key.modifiers == KeyModifiers::NONE => Some(Action::ToggleCommitFullscreen),
        KeyCode::Char('r') => Some(Action::ToggleRefs),
        KeyCode::Char('s') => Some(Action::VerifySignatures),
        KeyCode::Char('t') => Some(Action::ToggleRefTree),
        KeyCode::Char('[') => Some(Action::ToggleAlign),
        KeyCode::Char('Y') => Some(Action::CopyAuthor),
        KeyCode::Char('y') => Some(Action::Copy),
        _ => None,
    });
    action.filter(|action| {
        key.kind == KeyEventKind::Press || !matches!(action, Action::Undo | Action::Redo | Action::Quit)
    })
}

fn copy_selected_path_action(
    action: Action,
    app: &App,
    tree_changes: Option<&Changes>,
    worktree_changes: Option<&Changes>,
) -> Action {
    if action != Action::Copy {
        return action;
    }
    let (pane, changes) = match app.changes_focus {
        Some(pane @ ChangePane::Tree) => (pane, tree_changes),
        Some(pane @ ChangePane::Worktree) => (pane, worktree_changes),
        None => return action,
    };
    changes
        .and_then(|changes| changes.paths.get(app.changes(pane).selected_path_index()?))
        .map_or(action, |change| Action::CopyPath(change.path.clone()))
}

fn repeats_viewport(action: &Action) -> bool {
    matches!(
        action,
        Action::MoveUp
            | Action::MoveDown
            | Action::MoveUpBy(_)
            | Action::MoveDownBy(_)
            | Action::PanUpBy(_)
            | Action::PanDownBy(_)
            | Action::TopologicalUp
            | Action::TopologicalDown
            | Action::HalfPageUp
            | Action::HalfPageDown
            | Action::PageUp
            | Action::PageDown
            | Action::First
            | Action::Last
    )
}

fn retains_fill_repository(kind: KeyEventKind, action: Option<&Action>, changes_focused: bool) -> bool {
    !changes_focused && kind == KeyEventKind::Repeat && action.is_some_and(repeats_viewport)
}

fn mouse_scroll_action(
    kind: MouseEventKind,
    modifiers: KeyModifiers,
    distance: usize,
    changes_focused: bool,
) -> Option<Action> {
    let shifted = modifiers.contains(KeyModifiers::SHIFT);
    match kind {
        MouseEventKind::ScrollUp if shifted || changes_focused => Some(Action::MoveUpBy(distance.max(1))),
        MouseEventKind::ScrollDown if shifted || changes_focused => Some(Action::MoveDownBy(distance.max(1))),
        MouseEventKind::ScrollUp => Some(Action::PanUpBy(distance.max(1))),
        MouseEventKind::ScrollDown => Some(Action::PanDownBy(distance.max(1))),
        MouseEventKind::ScrollLeft => Some(Action::ScrollLeft),
        MouseEventKind::ScrollRight => Some(Action::ScrollRight),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use gix::error::TestResult;

    use super::*;
    use std::collections::HashSet;

    fn refresh_worktree_changes(
        repository: &gix::Repository,
        monitor: &mut gix::status::WorktreeStatusHandle,
        previous: Option<&Changes>,
        pool: &mut LineDiffPool,
    ) -> Result<Changes> {
        let refresh = monitor.refresh(repository, || false)?;
        monitored_worktree_changes(repository, &refresh, previous, pool)
    }

    #[test]
    fn worktrunk_keys_navigate_focus_and_promote() {
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        assert_eq!(
            worktrunk_input(key(KeyCode::Char('j')), 1, 4, 2),
            Some(WorktrunkInput::Select(2))
        );
        for (ch, selected, expected) in [
            ('n', 1, 2),
            ('p', 1, 0),
            ('N', 1, 2),
            ('P', 1, 0),
            ('n', 3, 3),
            ('p', 0, 0),
        ] {
            for kind in [KeyEventKind::Press, KeyEventKind::Repeat] {
                assert_eq!(
                    worktrunk_input(
                        KeyEvent::new_with_kind(KeyCode::Char(ch), KeyModifiers::CONTROL, kind),
                        selected,
                        4,
                        2,
                    ),
                    Some(WorktrunkInput::Select(expected)),
                    "Ctrl-n/p presses and repeats move one row within the list bounds"
                );
            }
            assert_eq!(
                worktrunk_input(key(KeyCode::Char(ch)), selected, 4, 2),
                None,
                "n/p only navigate when Control is held"
            );
            assert_eq!(
                worktrunk_input(
                    KeyEvent::new_with_kind(KeyCode::Char(ch), KeyModifiers::CONTROL, KeyEventKind::Release),
                    selected,
                    4,
                    2,
                ),
                None,
                "releasing Ctrl-n/p does not move the selection again"
            );
        }
        assert_eq!(
            worktrunk_input(key(KeyCode::PageDown), 1, 4, 2),
            Some(WorktrunkInput::Select(3))
        );
        assert_eq!(
            worktrunk_input(key(KeyCode::Tab), 1, 4, 2),
            Some(WorktrunkInput::FocusHistory)
        );
        assert_eq!(
            worktrunk_input(key(KeyCode::Enter), 1, 4, 2),
            Some(WorktrunkInput::Promote)
        );
        assert_eq!(
            worktrunk_input(key(KeyCode::Char('q')), 1, 4, 2),
            Some(WorktrunkInput::Cancel { force: false })
        );
        assert_eq!(
            worktrunk_input(
                KeyEvent::new_with_kind(KeyCode::Esc, KeyModifiers::NONE, KeyEventKind::Repeat),
                1,
                4,
                2,
            ),
            None,
            "an Escape repeat cannot quit the picker after its press closed a modal"
        );
        assert_eq!(
            worktrunk_input(key(KeyCode::Char('/')), 1, 4, 2),
            Some(WorktrunkInput::StartSearch)
        );
        assert_eq!(
            worktrunk_input(key(KeyCode::Char('d')), 1, 4, 2),
            Some(WorktrunkInput::Remove(gix::worktree::remove::Force::Never))
        );
        assert_eq!(
            worktrunk_input(key(KeyCode::Char('D')), 1, 4, 2),
            Some(WorktrunkInput::Remove(gix::worktree::remove::Force::DiscardChanges))
        );
        assert_eq!(
            worktrunk_input(
                KeyEvent::new_with_kind(KeyCode::Char('d'), KeyModifiers::NONE, KeyEventKind::Repeat),
                1,
                4,
                2,
            ),
            None,
            "holding d cannot confirm a destructive action"
        );
        let search_cases = [
            (
                KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL),
                WorktrunkInput::Search(worktrunk::SearchInput::Up(1)),
            ),
            (
                KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL),
                WorktrunkInput::Search(worktrunk::SearchInput::Down(1)),
            ),
            (
                key(KeyCode::Char('j')),
                WorktrunkInput::Search(worktrunk::SearchInput::Insert('j')),
            ),
            (
                key(KeyCode::PageDown),
                WorktrunkInput::Search(worktrunk::SearchInput::Down(2)),
            ),
            (key(KeyCode::Esc), WorktrunkInput::CancelSearch),
            (key(KeyCode::Enter), WorktrunkInput::SubmitSearch),
        ];
        for (key, expected) in search_cases {
            assert_eq!(worktrunk_search_input(key, 2), Some(expected));
        }
        assert_eq!(
            worktrunk_search_input(
                KeyEvent::new_with_kind(KeyCode::Char('/'), KeyModifiers::NONE, KeyEventKind::Repeat),
                2,
            ),
            None,
            "a repeated opener does not leak into the search query"
        );
    }

    #[test]
    fn history_modals_preempt_worktrunk_input() {
        let mut app = App::new(1);
        assert!(worktrunk_owns_input(&app, true, true));

        app.arm_rebase_continuation();
        assert!(
            !worktrunk_owns_input(&app, true, true),
            "a conflicted rebase receives Escape instead of the worktree picker quitting"
        );
        assert_eq!(
            app_action(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &app),
            Some(Action::Cancel)
        );
    }

    #[test]
    fn diagnostic_worktrunk_inputs_are_read_only() {
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        assert_eq!(
            diagnostic_worktrunk_input(worktrunk_input(key(KeyCode::Char('j')), 1, 4, 2)),
            Some(WorktrunkInput::Select(2)),
            "diagnostics use worktree navigation"
        );
        for input in [
            worktrunk_input(key(KeyCode::Char('d')), 1, 4, 2),
            worktrunk_input(key(KeyCode::Enter), 1, 4, 2),
            worktrunk_input(key(KeyCode::Char('q')), 1, 4, 2),
        ] {
            assert_eq!(
                diagnostic_worktrunk_input(input),
                None,
                "diagnostics ignore mutating or terminating worktree input"
            );
        }
    }

    #[test]
    fn worktrunk_removal_requires_the_same_path_and_force_twice() {
        let path = Path::new("/worktrees/topic");
        let mut armed = None;
        assert!(!confirm_worktree_removal(
            &mut armed,
            path,
            gix::worktree::remove::Force::Never
        ));
        assert!(!confirm_worktree_removal(
            &mut armed,
            path,
            gix::worktree::remove::Force::DiscardChanges
        ));
        assert!(confirm_worktree_removal(
            &mut armed,
            path,
            gix::worktree::remove::Force::DiscardChanges
        ));
        assert!(armed.is_none(), "confirmation consumes the armed removal");

        let removal = WorktrunkInput::Remove(gix::worktree::remove::Force::Never);
        assert!(!disarms_worktree_removal(
            Some(&removal),
            &TerminalEvent::Key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE))
        ));
        assert!(disarms_worktree_removal(
            Some(&WorktrunkInput::Select(1)),
            &TerminalEvent::Key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE))
        ));
        assert!(disarms_worktree_removal(
            None,
            &TerminalEvent::Key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE))
        ));
        assert!(
            !disarms_worktree_removal(
                None,
                &TerminalEvent::Key(KeyEvent::new_with_kind(
                    KeyCode::Char('x'),
                    KeyModifiers::NONE,
                    KeyEventKind::Release,
                ))
            ),
            "release events do not cancel an armed command"
        );
    }

    #[test]
    fn worktrunk_refresh_waits_for_background_tasks_and_preview_workers() {
        assert!(worktrunk_refresh_blocked(true, false, false, false));
        assert!(worktrunk_refresh_blocked(false, true, false, false));
        assert!(worktrunk_refresh_blocked(false, false, true, false));
        assert!(worktrunk_refresh_blocked(false, false, false, true));
        assert!(!worktrunk_refresh_blocked(false, false, false, false));
    }

    #[test]
    fn latest_worktrunk_preview_request_is_queued_first() {
        let mut requested = None;
        let mut queue = VecDeque::from([0, 1, 2]);

        request_worktree_preview(Some(1), &mut requested, &mut queue);
        request_worktree_preview(Some(2), &mut requested, &mut queue);

        assert_eq!(requested, Some(2));
        assert_eq!(queue, [2, 1, 0], "the latest selection moves to the front once");
    }

    #[test]
    fn clearing_an_uncached_worktrunk_request_keeps_its_preload_queued() {
        let mut requested = Some(1);
        let mut queue = VecDeque::from([1, 0]);

        clear_worktree_preview_request(1, false, &mut requested, &mut queue);

        assert_eq!(requested, None);
        assert_eq!(
            queue,
            [1, 0],
            "uncached metadata must still be loaded in the background"
        );

        requested = Some(1);
        clear_worktree_preview_request(1, true, &mut requested, &mut queue);
        assert_eq!(queue, [0], "cached metadata needs no background reload");
    }

    #[test]
    fn pasted_ids_must_uniquely_name_commit_objects() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("history.sh")?;
        let repository = test_repository::open(fixture.path())?;
        let commit = repository.rev_parse_single("topic")?.detach();
        let abbreviated = commit.to_hex_with_len(8).to_string();

        assert_eq!(
            resolve_pasted_commit(&repository, &format!("\n{abbreviated}\n"), [])?,
            PastedCommit::Unique(commit)
        );
        assert_eq!(
            resolve_pasted_commit(&repository, &commit.to_string(), [])?,
            PastedCommit::Unique(commit)
        );

        let change_id = change_id::for_commit(&repository, commit)?;
        assert_eq!(
            resolve_pasted_commit(&repository, &change_id.to_string(), [commit])?,
            PastedCommit::Unique(commit),
            "a unique change ID resolves in the Tix view"
        );
        let mut sibling = repository.find_commit(commit)?.decode()?.into_owned()?;
        sibling
            .extra_headers
            .push((change_id::HEADER.into(), change_id.to_string().into()));
        let sibling = repository.write_object(&sibling)?.detach();
        assert_eq!(
            resolve_pasted_commit(&repository, &change_id.to_string(), [commit, sibling])?,
            PastedCommit::Ambiguous {
                change_id,
                candidates: vec![commit, sibling]
            },
            "all siblings are returned when a pasted change ID is ambiguous"
        );

        for copied in [
            format!("{commit} {change_id}"),
            format!("\n{abbreviated}\t{change_id}\n"),
        ] {
            assert_eq!(
                resolve_pasted_commit(&repository, &copied, [commit, sibling])?,
                PastedCommit::Unique(commit),
                "the leading commit hash disambiguates a copied pair of IDs"
            );
        }
        assert_eq!(
            resolve_pasted_commit(&repository, &format!("{sibling} {change_id}"), [commit, sibling])?,
            PastedCommit::Unique(sibling),
            "a sibling's copied hash selects that occurrence of the shared change"
        );

        let wrong_change_id = gix::hash::ChangeId::from(gix::ObjectId::null(repository.object_hash()));
        for invalid in [
            format!("{commit} {wrong_change_id}"),
            format!("{commit} {commit}"),
            format!("{change_id} {commit}"),
            format!("{commit} {change_id} extra"),
        ] {
            assert!(
                resolve_pasted_commit(&repository, &invalid, [commit, sibling]).is_err(),
                "copied pairs must contain exactly a commit hash and its full change ID"
            );
        }
        for invalid in ["topic", "dead beef", ""] {
            assert!(
                resolve_pasted_commit(&repository, invalid, []).is_err(),
                "{invalid:?} is not exactly one object or change ID"
            );
        }
        let blob = repository.write_blob(b"not a commit")?.detach();
        assert!(
            resolve_pasted_commit(&repository, &blob.to_string(), []).is_err(),
            "an existing non-commit object is rejected"
        );
        Ok(())
    }

    #[test]
    fn command_menu_intercepts_text_paste_and_recalls_exact_submissions() {
        let app = App::new(1);
        let commands = command_menu::commands(&app, &Decorations::default(), false);
        let items = command_picker_items(&commands);
        let mut menu = Menu::default();
        menu.open(&items);

        assert_eq!(
            command_menu_input(
                &TerminalEvent::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
                &mut menu,
                &commands,
            ),
            CommandMenuInput::Handled,
            "the first opening has no default command"
        );
        assert_eq!(
            command_menu_input(&TerminalEvent::Paste("r\nf\tt".into()), &mut menu, &commands),
            CommandMenuInput::Handled,
            "paste edits the query instead of reaching commit paste"
        );
        assert_eq!(menu.query(), "rft");
        assert_eq!(
            command_menu_input(
                &TerminalEvent::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
                &mut menu,
                &commands,
            ),
            CommandMenuInput::Submit(Action::ToggleRefTree)
        );

        menu.open(&items);
        assert_eq!(
            command_menu_input(
                &TerminalEvent::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
                &mut menu,
                &commands,
            ),
            CommandMenuInput::Submit(Action::ToggleRefTree),
            "reopening recalls the exact submitted command"
        );
        menu.open(&items);
        assert_eq!(
            command_menu_input(
                &TerminalEvent::Key(KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE)),
                &mut menu,
                &commands,
            ),
            CommandMenuInput::Submit(Action::ToggleAlign),
            "digits execute their visible row"
        );
    }

    #[test]
    fn forge_sync_is_available_from_the_palette_and_actions() {
        use command_menu::CommandGroup;

        let mut app = App::new(1);
        let decorations = Decorations::default();
        let mut ref_tree = ref_tree::Tree::default();
        assert!(
            view_commands(&app, &decorations, &ref_tree)
                .iter()
                .all(|command| command.id != CommandId::ForgeSync),
            "a worktree without a forge target has no sync command"
        );
        app.forge_sync_available = true;
        for (from_ref_tree, commands) in [
            (false, view_commands(&app, &decorations, &ref_tree)),
            (true, ref_tree.commands(&app)),
        ] {
            let command = commands
                .iter()
                .find(|command| command.id == CommandId::ForgeSync)
                .expect("both views share the forge sync command");
            assert_eq!(
                (command.group, command.shortcut),
                (CommandGroup::Actions, "ag"),
                "the action menu offers a g"
            );
            let items = command_picker_items(&commands);
            let mut menu = Menu::default();
            menu.open(&items);
            command_menu_input(&TerminalEvent::Paste("forge sync".into()), &mut menu, &commands);
            let CommandMenuInput::Submit(action) = command_menu_input(
                &TerminalEvent::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
                &mut menu,
                &commands,
            ) else {
                panic!("the palette finds Forge sync");
            };
            assert_eq!(action, Action::ForgeSync, "the palette dispatches Forge sync");

            let shortcut = KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE);
            app.actions_expanded = true;
            if from_ref_tree {
                assert_eq!(
                    ref_tree.handle_key(shortcut, &mut app),
                    ref_tree::Input::ForgeSync,
                    "the ref-tree shortcut requests the same sync"
                );
            } else {
                assert_eq!(
                    app_action(shortcut, &app),
                    Some(action.clone()),
                    "the history shortcut dispatches the same action"
                );
                assert_eq!(app.update(action), vec![Effect::ForgeSync], "history requests a sync");
            }
        }
    }

    #[test]
    fn menu_filters_choices_and_consumes_escape() -> gix_testtools::Result {
        let main = gix::refs::Target::Symbolic("refs/remotes/origin/main".try_into()?);
        let topic = gix::refs::Target::Symbolic("refs/remotes/origin/topic".try_into()?);
        let items = [
            MenuItem::new("origin/main", main),
            MenuItem::new("origin/topic", topic.clone()),
        ];
        let mut menu = Menu::default();
        menu.open(&items);
        assert_eq!(
            menu_input(
                &TerminalEvent::Key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::NONE)),
                &mut menu,
                &items
            ),
            MenuInput::Handled,
            "p filters the picker instead of opening the command popup"
        );
        assert_eq!(menu.query(), "p");
        assert_eq!(
            menu_input(
                &TerminalEvent::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
                &mut menu,
                &items
            ),
            MenuInput::Submit(topic),
            "Enter submits the filtered reference identity"
        );
        menu.open(&items);
        assert_eq!(
            menu_input(
                &TerminalEvent::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
                &mut menu,
                &items
            ),
            MenuInput::Handled,
            "Escape closes the picker without reaching history's cancellation action"
        );
        assert!(!menu.is_open());
        Ok(())
    }

    #[test]
    fn command_menu_opener_accepts_only_an_unmodified_history_press_while_closed() {
        assert!(opens_command_menu(
            &TerminalEvent::Key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::NONE)),
            false,
            false,
        ));
        assert!(!opens_command_menu(
            &TerminalEvent::Key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::NONE)),
            true,
            false,
        ));
        assert!(
            !opens_command_menu(
                &TerminalEvent::Key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::NONE)),
                false,
                true,
            ),
            "the reference tree handles its documented pin shortcut"
        );
        assert!(!opens_command_menu(
            &TerminalEvent::Key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::SHIFT)),
            false,
            false,
        ));
        assert!(!opens_command_menu(
            &TerminalEvent::Key(KeyEvent::new(KeyCode::Char('P'), KeyModifiers::NONE)),
            false,
            false,
        ));
        assert!(!opens_command_menu(
            &TerminalEvent::Key(KeyEvent::new_with_kind(
                KeyCode::Char('p'),
                KeyModifiers::NONE,
                KeyEventKind::Repeat,
            )),
            false,
            false,
        ));

        let mut app = App::new(1);
        app.state = State::Complete;
        app.set_active_branch(Some("topic".into()));
        let commands = command_menu::commands(&app, &Decorations::default(), false);
        let items = command_picker_items(&commands);
        for (character, modifiers) in [
            ('p', KeyModifiers::NONE),
            ('P', KeyModifiers::NONE),
            ('p', KeyModifiers::SHIFT),
            ('H', KeyModifiers::NONE),
            ('h', KeyModifiers::SHIFT),
        ] {
            let mut menu = Menu::default();
            menu.open(&items);
            assert_eq!(
                command_menu_input(
                    &TerminalEvent::Key(KeyEvent::new(KeyCode::Char(character), modifiers)),
                    &mut menu,
                    &commands,
                ),
                CommandMenuInput::Handled,
                "direct shortcut letters edit the query while the command popup is open"
            );
            assert_eq!(menu.query(), character.to_string());
            assert!(menu.is_open(), "typing does not submit or dismiss the command popup");
        }
    }

    #[test]
    fn command_menu_closing_key_repeats_do_not_reach_the_main_view() {
        let mut suppressed = Some(KeyCode::Enter);
        assert!(swallow_command_menu_key_event(
            &TerminalEvent::Key(KeyEvent::new_with_kind(
                KeyCode::Enter,
                KeyModifiers::NONE,
                KeyEventKind::Repeat,
            )),
            &mut suppressed,
        ));
        assert_eq!(suppressed, Some(KeyCode::Enter));
        assert!(swallow_command_menu_key_event(
            &TerminalEvent::Key(KeyEvent::new_with_kind(
                KeyCode::Enter,
                KeyModifiers::NONE,
                KeyEventKind::Release,
            )),
            &mut suppressed,
        ));
        assert_eq!(suppressed, None);

        let mut suppressed = Some(KeyCode::Esc);
        assert!(!swallow_command_menu_key_event(
            &TerminalEvent::Key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE)),
            &mut suppressed,
        ));
        assert_eq!(suppressed, None, "another key ends suppression and remains actionable");
    }

    #[test]
    fn shades_terminal_background_by_one_sixteenth() {
        assert_eq!(shade_terminal_background((0, 0, 0), true), (15, 15, 15));
        assert_eq!(shade_terminal_background((255, 255, 255), false), (240, 240, 240));
        assert_eq!(shade_terminal_background((32, 64, 128), true), (45, 75, 135));
        assert_eq!(shade_terminal_background((32, 64, 128), false), (30, 60, 120));
    }

    #[test]
    fn scans_change_ids_only_for_the_current_filtered_view() {
        let mut app = App::new(1);
        assert!(!change_id_scan_needed(&app), "unrestricted history needs no scan");

        app.configure_hidden_filter(true);
        assert!(
            change_id_scan_needed(&app),
            "excluded hidden tips make the view limited"
        );

        app.show_hidden = true;
        assert!(
            !change_id_scan_needed(&app),
            "expanding hidden history makes the current view unrestricted"
        );
    }

    #[test]
    fn pending_changes_are_recorded_during_shutdown_before_they_are_cleared() -> gix_testtools::Result {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let fixture = gix_testtools::scripted_fixture_writable("history.sh")?;
        let repository = test_repository::open(fixture.path())?;
        let id = repository.rev_parse_single("topic")?.detach();
        let name: gix::refs::FullName = "refs/heads/cancelled-conflict".try_into()?;
        let status = gix_testtools::git_command(fixture.path())
            .args(["update-ref", name.as_bstr().to_str_lossy().as_ref(), &id.to_string()])
            .status()?;
        assert!(
            status.success(),
            "the cancelled operation has an applied reference change"
        );
        let mut changes = vec![edit::undo::RefChange {
            name: name.clone(),
            before: edit::undo::State::Missing,
            after: edit::undo::State::Object(id),
        }];

        let guard = interrupt::install()?;
        gix::interrupt::trigger();
        record_and_clear_pending_undo(fixture.path(), false, "materialize rebase conflict", &mut changes)?;
        assert!(changes.is_empty(), "the cancellation releases its accumulator");
        drop(guard);

        let repository = test_repository::open(fixture.path())?;
        edit::undo::plan_undo(&repository)?
            .expect("the cancelled operation was journalled")
            .apply(&repository)?;
        assert!(
            repository.try_find_reference(name.as_ref())?.is_none(),
            "the recorded cancellation remains undoable"
        );
        Ok(())
    }

    #[test]
    fn recognizes_an_external_conflict_amend_and_keeps_it_undoable() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_conflict.sh")?;
        let repository = test_repository::open(fixture.path())?;
        let original = repository.head_id()?.detach();
        let mut commit = repository.find_commit(original)?.decode()?.into_owned()?;
        let original_parent = commit
            .parents
            .first()
            .copied()
            .ok_or_raise(|| message("the fixture tip has a parent"))?;
        commit
            .extra_headers
            .push(("tix-rebase-parent".into(), original_parent.to_string().into()));
        let accepted = repository.write_object(&commit)?.detach();
        let status = gix_testtools::git_command(fixture.path())
            .args([
                "update-ref",
                "refs/heads/main",
                &accepted.to_string(),
                &original.to_string(),
            ])
            .status()?;
        assert!(status.success(), "the fixture checks out a materialized pending commit");
        let head = conflict_head(fixture.path(), false, accepted)?;
        let mut pending = Some(PendingConflictResolution {
            commit: accepted,
            head: Some(head),
            ref_changes: Vec::new(),
        });
        let status = gix_testtools::git_command(fixture.path())
            .args(["commit", "--amend", "-qm", "externally resolved"])
            .status()?;
        assert!(status.success(), "git performs the external amend");
        let replacement = test_repository::open(fixture.path())?.head_id()?.detach();
        assert_ne!(replacement, accepted, "the external amend replaces HEAD");
        let replacement_commit = test_repository::open(fixture.path())?
            .find_commit(replacement)?
            .decode()?
            .into_owned()?;
        assert!(
            edit::rebase::is_pending(&replacement_commit),
            "git preserves the pending marker while amending"
        );

        let mut app = App::new(1);
        assert_eq!(
            reconcile_external_conflict_reporting(&mut app, fixture.path(), false, &mut pending),
            ConflictReconcileStatus::Complete,
            "a clean same-parent replacement completes conflict resolution"
        );
        assert!(pending.is_none(), "completed conflict state is released");

        let repository = test_repository::open(fixture.path())?;
        let finalized = repository.head_id()?.detach();
        assert_ne!(finalized, replacement, "Tix strips the preserved pending marker");
        assert!(
            !edit::rebase::is_pending(&repository.find_commit(finalized)?.decode()?.into_owned()?),
            "the recognized resolution is fully materialized"
        );
        edit::undo::plan_undo(&repository)?
            .expect("the external amend was added to the undo queue")
            .apply(&repository)?;
        assert_eq!(
            repository.head_id()?,
            accepted,
            "undo restores the materialized conflict commit"
        );
        Ok(())
    }

    #[test]
    fn external_merge_amends_resume_successive_conflicts_and_keep_one_undo_record() -> gix_testtools::Result {
        let (fixture, outcome) = edit::head::tests::merge_conflict_fixture()?;
        let accepted_commit_id = outcome
            .selected
            .ok_or_raise(|| gix::error::message("the first merge conflict is selected"))?;
        let mut pending = Some(PendingConflictResolution {
            commit: accepted_commit_id,
            head: Some(conflict_head(fixture.path(), false, accepted_commit_id)?),
            ref_changes: Vec::new(),
        });
        let mut app = App::new(1);
        for (contents, message, expected) in [
            ("tip\n", "resolve parent phase", ConflictReconcileStatus::Advanced),
            ("resolved\n", "resolve combine phase", ConflictReconcileStatus::Complete),
        ] {
            std::fs::write(fixture.path().join("file"), contents)?;
            let status = gix_testtools::git_command(fixture.path())
                .args(["add", "file"])
                .status()?;
            assert!(status.success(), "the current merge-phase resolution is staged");
            let status = gix_testtools::git_command(fixture.path())
                .args(["commit", "--amend", "-qm", message])
                .status()?;
            assert!(
                status.success(),
                "Git records the current stage and preserves replay headers"
            );
            assert_eq!(
                reconcile_external_conflict_reporting(&mut app, fixture.path(), false, &mut pending),
                expected,
                "an external amend resolves one stage of the merge replay"
            );
            if expected == ConflictReconcileStatus::Advanced {
                let repo = test_repository::open(fixture.path())?;
                let state = pending
                    .as_ref()
                    .ok_or_raise(|| gix::error::message("another conflict retains continuation state"))?;
                assert_eq!(
                    state.commit,
                    repo.head_id()?.detach(),
                    "continuation tracks the next conflicted commit"
                );
                assert!(
                    repo.open_index()?
                        .entries()
                        .iter()
                        .any(|entry| entry.stage() != gix::index::entry::Stage::Unconflicted),
                    "the next phase has real unresolved index entries"
                );
                assert!(
                    edit::undo::plan_undo(&repo)?.is_none(),
                    "undo is recorded after every phase finishes"
                );
            }
        }
        assert!(
            pending.is_none(),
            "the final merge resolution releases continuation state"
        );
        let repo = test_repository::open(fixture.path())?;
        let resolved_commit_id = repo.head_id()?.detach();
        edit::undo::plan_undo(&repo)?
            .ok_or_raise(|| gix::error::message("both external amends are recorded together"))?
            .apply(&repo)?;
        assert_eq!(
            repo.head_id()?,
            accepted_commit_id,
            "undo restores the first conflict checkout"
        );
        assert!(
            edit::undo::plan_undo(&repo)?.is_none(),
            "both merge phases form one undo action"
        );
        edit::undo::plan_redo(&repo)?
            .ok_or_raise(|| gix::error::message("the complete external resolution remains available for redo"))?
            .apply(&repo)?;
        assert_eq!(
            repo.head_id()?,
            resolved_commit_id,
            "redo restores the final merge resolution"
        );
        assert_eq!(
            std::fs::read_to_string(fixture.path().join("file"))?,
            "resolved\n",
            "redo restores the final resolved worktree contents"
        );
        let status = gix_testtools::git_command(fixture.path())
            .args(["status", "--porcelain"])
            .output()?;
        assert!(status.status.success(), "Git can inspect the restored checkout");
        assert!(
            status.stdout.is_empty(),
            "the index and worktree match the final resolved HEAD after redo"
        );
        assert!(
            edit::undo::plan_redo(&repo)?.is_none(),
            "both merge phases form one redo action"
        );
        Ok(())
    }

    #[test]
    fn restores_merge_conflict_continuation_after_restart_but_keeps_lazy_merges_lazy() -> gix_testtools::Result {
        for eager in [false, true] {
            let (fixture, outcome) = edit::head::tests::merge_replay_fixture(eager)?;
            let commit_id = outcome
                .selected
                .ok_or_raise(|| gix::error::message("the prepared merge is selected"))?;
            let mut app = App::new(1);
            let mut pending = None;
            assert_eq!(
                restore_merge_conflict_resolution(&mut app, fixture.path(), false, &mut pending),
                eager,
                "only a materialized conflict is restored as an active resolution"
            );
            if eager {
                let state = pending
                    .as_ref()
                    .ok_or_raise(|| gix::error::message("the restarted conflict is ready to continue"))?;
                assert_eq!(
                    state.commit, commit_id,
                    "the resumed state tracks the checked-out merge"
                );
                assert!(
                    state.ref_changes.is_empty(),
                    "a new session records only its own reference edits"
                );
                assert!(app.has_conflict_marker(), "the restarted conflict remains visible");
                std::fs::write(fixture.path().join("file"), "tip\n")?;
                let status = gix_testtools::git_command(fixture.path())
                    .args(["add", "file"])
                    .status()?;
                assert!(status.success(), "the conflict is staged before restarting again");
                pending = None;
                assert!(
                    restore_merge_conflict_resolution(&mut app, fixture.path(), false, &mut pending),
                    "a staged resolution still needs its merge replay to continue"
                );
            } else {
                assert!(
                    pending.is_none(),
                    "a lazy merge is not treated as an already materialized conflict"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn external_conflict_resolution_requires_a_commit_and_rejects_unrelated_head_moves() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_conflict.sh")?;
        let accepted = test_repository::open(fixture.path())?.head_id()?.detach();
        let head = conflict_head(fixture.path(), false, accepted)?;
        let mut pending = Some(PendingConflictResolution {
            commit: accepted,
            head: Some(head),
            ref_changes: Vec::new(),
        });
        std::fs::write(fixture.path().join("file"), "resolved but not committed\n")?;
        let status = gix_testtools::git_command(fixture.path())
            .args(["add", "file"])
            .status()?;
        assert!(status.success(), "the resolution is staged");
        let mut app = App::new(1);
        assert_eq!(
            reconcile_external_conflict_reporting(&mut app, fixture.path(), false, &mut pending),
            ConflictReconcileStatus::Amend,
            "staging alone still requires an amend"
        );
        assert!(pending.is_some(), "staged state remains mandatory");

        let status = gix_testtools::git_command(fixture.path())
            .args(["reset", "--hard", "HEAD~1"])
            .status()?;
        assert!(status.success(), "git moves HEAD away from the conflict checkout");
        assert_eq!(
            reconcile_external_conflict_reporting(&mut app, fixture.path(), false, &mut pending),
            ConflictReconcileStatus::Blocked,
            "an unrelated external HEAD move is not mistaken for conflict resolution"
        );
        assert!(
            pending.is_some(),
            "invalid external movement remains explicit until exit"
        );
        Ok(())
    }

    #[test]
    fn retains_unseen_filesystem_redraws_until_focus_returns() {
        assert!(!unseen_filesystem_redraw(false, false, false));
        assert!(unseen_filesystem_redraw(false, false, true));
        assert!(unseen_filesystem_redraw(true, false, false));
        assert!(!unseen_filesystem_redraw(true, true, true));
    }

    #[test]
    fn follows_a_reference_across_a_rewrite() {
        let old = gix::ObjectId::Sha1([1; 20]);
        let new = gix::ObjectId::Sha1([2; 20]);
        let decoration = history::Decoration {
            name: "refs/patches/topic/selected".into(),
            kind: history::DecorationKind::Special,
        };
        let current = Decorations::from([(old, vec![decoration.clone()])]);
        let next = Decorations::from([(new, vec![decoration])]);

        assert_eq!(decoration_successor(old, &current, &next), Some(new));
        assert_eq!(
            decoration_successor(old, &current, &current),
            None,
            "unchanged refs must not replace an explicitly requested selection such as a related pin"
        );
    }

    #[test]
    fn finds_the_current_worktree_branch_in_attached_and_remembered_states() {
        let id = gix::ObjectId::Sha1([1; 20]);
        let mut refs = history::RefSnapshot {
            view: Default::default(),
            hidden: Default::default(),
            view_tips: Vec::new(),
            hidden_tips: Vec::new(),
            pins: Vec::new(),
            active_branch: None,
            #[cfg(feature = "blocking-network-client")]
            fetch_remote: None,
            worktrees: vec![history::WorktreeCheckout {
                id,
                label_id: id,
                checkout_name: "main".into(),
                head_reference: "main-worktree/HEAD".try_into().expect("valid main worktree HEAD"),
                reference: Some("refs/heads/main".try_into().expect("valid branch name")),
                is_current: true,
                is_detached: false,
            }],
        };
        assert_eq!(current_worktree_branch(&refs), Some((id, false)));

        refs.worktrees[0].is_detached = true;
        assert_eq!(current_worktree_branch(&refs), Some((id, true)));
        refs.worktrees[0].reference = None;
        assert_eq!(
            current_worktree_branch(&refs),
            None,
            "manual detachment has no branch to move"
        );
    }

    #[test]
    fn push_rejects_unfinished_commits_in_all_parent_paths() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("history.sh")?;
        let repository = test_repository::open(fixture.path())?;
        let head_commit_id = repository.head_id()?.detach();
        let original = repository.find_commit(head_commit_id)?.decode()?.into_owned()?;
        let parent_commit_id = original.parents[0];
        repository.reference(
            "refs/namespaces/push-test/refs/heads/to-push",
            head_commit_id,
            gix::refs::transaction::PreviousValue::MustNotExist,
            "a namespaced branch is not the source used by native Git push",
        )?;
        gix_testtools::git(fixture.path(), "config gitoxide.core.refsNamespace push-test")?;
        gix_testtools::git(fixture.path(), "config core.useReplaceRefs false")?;
        assert!(
            test_repository::open(fixture.path())?.namespace().is_some(),
            "gix must see the namespace that native Git ignores for local push sources"
        );
        for (name, value) in [
            ("tix-rebase-parent", parent_commit_id.to_string()),
            (
                "tix-rebase-merge",
                format!(
                    "{head_commit_id} 0 parent {head_commit_id} {parent_commit_id} {}",
                    original.parents[1]
                ),
            ),
            (
                "tix-rebase-merge",
                format!(
                    "{head_commit_id} 1 combine {head_commit_id} {parent_commit_id} {}",
                    original.parents[1]
                ),
            ),
            (patch_id::HEADER, String::from_utf8(patch_id::UNAVAILABLE.to_vec())?),
            ("gpgsig", String::new()),
            ("gpgsig-sha256", String::new()),
        ] {
            let mut unfinished = original.clone();
            unfinished.extra_headers.push((name.into(), value.into()));
            let unfinished_commit_id = repository.write_object(&unfinished)?.detach();
            for prefix in ["refs/replace", "refs/namespaces/push-test/refs/replace"] {
                repository.reference(
                    format!("{prefix}/{unfinished_commit_id}").as_str(),
                    head_commit_id,
                    gix::refs::transaction::PreviousValue::MustNotExist,
                    "replacement views must not hide the original commit that Git transfers",
                )?;
            }
            assert!(
                !edit::rebase::is_pending(
                    &test_repository::open_with(fixture.path(), ["core.useReplaceRefs=true"])?
                        .find_commit(unfinished_commit_id)?
                        .decode()?
                        .into_owned()?
                ),
                "the replacement view disguises the unfinished original commit"
            );
            let mut merge = original.clone();
            merge.parents = vec![head_commit_id, unfinished_commit_id].into();
            let merge_commit_id = repository.write_object(&merge)?.detach();
            edit::auto_merge::Definition {
                inputs: vec![edit::auto_merge::Input {
                    source: edit::auto_merge::InputSource::Reference("refs/heads/main".try_into()?),
                    commit_id: unfinished_commit_id,
                    muted: true,
                }],
            }
            .store(&mut merge);
            let auto_merge_commit_id = repository.write_object(&merge)?.detach();

            for tip_commit_id in [unfinished_commit_id, merge_commit_id, auto_merge_commit_id] {
                repository.reference(
                    "refs/heads/to-push",
                    tip_commit_id,
                    gix::refs::transaction::PreviousValue::Any,
                    "test push validation",
                )?;
                let before = gix_testtools::repository::snapshot(fixture.path())?;
                for force_with_lease in [false, true] {
                    let err = push_branch(
                        repository.git_dir(),
                        "missing-remote".into(),
                        "to-push".into(),
                        &[head_commit_id],
                        force_with_lease.then_some("--force-with-lease".into()),
                    )
                    .err()
                    .ok_or_raise(|| {
                        gix::error::message(
                            "the push must fail when Git cannot confirm the pending history is published",
                        )
                    })?;
                    let message = format!("{err:#}");
                    assert!(message.contains("not finalized"), "{name}: {message}");
                    assert!(
                        message.contains("to-push"),
                        "the error identifies the branch: {message}"
                    );
                    assert!(
                        message.contains(&unfinished_commit_id.to_hex_with_len(7).to_string()),
                        "the error identifies the unfinished ancestor: {message}"
                    );
                    assert!(
                        !repository.common_dir().join("refs/heads/to-push.lock").exists(),
                        "refusing to push releases the source branch lock"
                    );
                }
                assert_eq!(
                    gix_testtools::repository::snapshot(fixture.path())?,
                    before,
                    "refusing to push must not replay commits or change local state"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn push_ignores_unfinished_history_outside_the_visible_view() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("history.sh")?;
        let remote = gix_testtools::tempfile::tempdir()?;
        gix_testtools::git(remote.path(), "init -q --bare")?;
        let repository = test_repository::open(fixture.path())?;
        let remote_repository = test_repository::open(remote.path())?;
        let original = repository.head_commit()?.decode()?.into_owned()?;
        let mut unfinished = original.clone();
        unfinished
            .extra_headers
            .push(("tix-rebase-parent".into(), original.parents[0].to_string().into()));
        let unfinished_commit_id = repository.write_object(&unfinished)?.detach();
        let child = |message: &str| -> Result<gix::ObjectId> {
            let mut commit = original.clone();
            commit.parents = vec![unfinished_commit_id].into();
            commit.message = message.into();
            Ok(repository.write_object(&commit)?.detach())
        };
        let left_commit_id = child("left")?;
        let right_commit_id = child("right")?;
        let external_commit_id = child("outside the pushed ancestry")?;
        let mut merge = original;
        merge.parents = vec![left_commit_id, right_commit_id].into();
        let merge_commit_id = repository.write_object(&merge)?.detach();

        for (branch, commit_id, hidden_tips) in [
            ("unbounded-tip", unfinished_commit_id, Vec::new()),
            ("unbounded-merge", merge_commit_id, Vec::new()),
            ("hidden-tip", merge_commit_id, vec![unfinished_commit_id]),
            ("hidden-parent", merge_commit_id, vec![right_commit_id]),
            ("hidden-external", merge_commit_id, vec![external_commit_id]),
        ] {
            let reference = format!("refs/heads/{branch}");
            repository.reference(
                reference.as_str(),
                commit_id,
                gix::refs::transaction::PreviousValue::MustNotExist,
                "test visible push history",
            )?;
            let _source_lock = hidden_tips
                .is_empty()
                .then(|| {
                    gix::lock::Marker::acquire_to_hold_resource(
                        repository.common_dir().join(&reference),
                        gix::lock::acquire::Fail::Immediately,
                        Some(repository.common_dir().to_owned()),
                        Default::default(),
                    )
                })
                .transpose()?;
            for force_with_lease in [false, true] {
                assert!(
                    matches!(
                        push_branch(
                            repository.git_dir(),
                            gix::path::into_bstr(remote.path())?.as_ref(),
                            branch.into(),
                            &hidden_tips,
                            force_with_lease.then_some("--force-with-lease".into()),
                        )?,
                        PushOutcome::Pushed(_)
                    ),
                    "hidden commits are not checked; an unbounded view also skips validation locks"
                );
                assert_eq!(
                    remote_repository.find_reference(reference.as_str())?.id(),
                    commit_id,
                    "both push attempts preserve the original history, including hidden pending ancestors"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn push_ignores_pending_commits_already_on_the_destination() -> gix::error::TestResult {
        let fixture = gix_testtools::scripted_fixture_writable("history.sh")?;
        let remote = gix_testtools::tempfile::tempdir()?;
        gix_testtools::git(remote.path(), "init -q --bare")?;
        let repository = test_repository::open(fixture.path())?;
        let mut commit = repository.head_commit()?.decode()?.into_owned()?;
        let hidden_commit_id = commit.parents[0];
        commit
            .extra_headers
            .push(("tix-rebase-parent".into(), hidden_commit_id.to_string().into()));
        let pending_commit_id = repository.write_object(&commit)?.detach();
        commit.extra_headers.clear();
        commit.parents = vec![pending_commit_id].into();
        let published_commit_id = repository.write_object(&commit)?.detach();
        commit.parents = vec![published_commit_id].into();
        let outgoing_commit_id = repository.write_object(&commit)?.detach();

        repository.reference(
            "refs/heads/outgoing",
            outgoing_commit_id,
            gix::refs::transaction::PreviousValue::MustNotExist,
            "test push validation",
        )?;
        assert!(
            gix_testtools::git_command(fixture.path())
                .args(["remote", "add", "origin"])
                .arg(remote.path())
                .status()?
                .success(),
            "fixture configures the named push remote"
        );
        gix_testtools::git(
            fixture.path(),
            &format!("push -q origin {published_commit_id}:refs/heads/published"),
        )?;
        gix_testtools::git(
            fixture.path(),
            "config remote.origin.push refs/heads/outgoing:refs/heads/published",
        )?;

        let push = |lease| {
            push_branch(
                fixture.path(),
                "origin".into(),
                "outgoing".into(),
                &[hidden_commit_id],
                lease,
            )
        };
        assert!(
            matches!(push(None)?, PushOutcome::Pushed(_)),
            "the pending ancestor is already part of the destination's history"
        );
        let remote_repository = test_repository::open(remote.path())?;
        assert_eq!(
            remote_repository.find_reference("refs/heads/published")?.id(),
            outgoing_commit_id,
            "the push updates the mapped destination"
        );

        gix_testtools::git(
            fixture.path(),
            &format!("update-ref refs/heads/outgoing {published_commit_id}"),
        )?;
        let PushOutcome::NeedsForce(lease) = push(None)? else {
            panic!("the dry run must not authorize a non-fast-forward push");
        };
        assert!(
            matches!(push(Some(lease.as_bstr()))?, PushOutcome::Pushed(_)),
            "the confirmed force retry excludes history already on the destination"
        );
        assert_eq!(
            remote_repository.find_reference("refs/heads/published")?.id(),
            published_commit_id,
            "the confirmed retry updates the mapped destination"
        );

        #[cfg(unix)]
        {
            gix_testtools::git(
                fixture.path(),
                &format!("update-ref refs/heads/outgoing {outgoing_commit_id}"),
            )?;
            // Change the destination after the dry run and before the actual push sees it.
            std::fs::write(
                repository.git_dir().join("test-receive-pack"),
                "#!/bin/sh
if test -f .git/push-preview-ran; then
    git -C \"$1\" update-ref -d refs/heads/published || exit 1
else
    touch .git/push-preview-ran || exit 1
fi
exec git receive-pack \"$1\"
",
            )?;
            gix_testtools::git(
                fixture.path(),
                "config remote.origin.receivepack 'sh .git/test-receive-pack'",
            )?;
            let err = push(None)
                .err()
                .ok_or_raise(|| message("the lease must reject a destination deleted after the dry run"))?;
            assert!(
                format!("{err:#}").contains("[rejected] (stale info)"),
                "Git rejects the now-stale explicit lease: {err:#}"
            );
            assert!(
                remote_repository.try_find_reference("refs/heads/published")?.is_none(),
                "the push did not recreate the deleted branch"
            );
            gix_testtools::git(fixture.path(), "config --unset remote.origin.receivepack")?;
        }
        gix_testtools::git(remote.path(), "update-ref -d refs/heads/published")?;
        let err = push(None)
            .err()
            .ok_or_raise(|| message("a deleted destination no longer supplies a validation boundary"))?;
        assert!(
            format!("{err:#}").contains(&format!(
                "commit {} is not finalized",
                pending_commit_id.to_hex_with_len(7)
            )),
            "the stale tracking ref must not exempt the pending commit: {err:#}"
        );
        assert!(
            remote_repository.try_find_reference("refs/heads/published")?.is_none(),
            "the push must not republish the pending history"
        );
        Ok(())
    }

    #[test]
    fn push_locks_its_source_through_completion_from_a_linked_worktree() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("history.sh")?;
        let remote = gix_testtools::tempfile::tempdir()?;
        gix_testtools::git(remote.path(), "init -q --bare")?;
        gix_testtools::git(fixture.path(), "worktree add -q --detach linked main")?;
        gix_testtools::git(fixture.path(), "symbolic-ref refs/heads/to-push refs/heads/main")?;
        gix_testtools::git(fixture.path(), "pack-refs --all --prune")?;
        let repository = test_repository::open(fixture.path().join("linked"))?;
        let main_commit_id = repository.rev_parse_single("main")?.detach();
        let mut unfinished = repository.find_commit(main_commit_id)?.decode()?.into_owned()?;
        unfinished
            .extra_headers
            .push(("tix-rebase-parent".into(), unfinished.parents[0].to_string().into()));
        let unfinished_commit_id = repository.write_object(&unfinished)?.detach();
        let hook = repository.common_dir().join("hooks/pre-push");
        std::fs::create_dir_all(hook.parent().expect("the hook has a directory"))?;
        std::fs::write(
            &hook,
            format!(
                "#!/bin/sh\n\
                 if git -c core.filesRefLockTimeout=0 update-ref refs/heads/main {unfinished_commit_id} {main_commit_id} \
                 2>\"$(git rev-parse --git-common-dir)/push-lock-error\"; then\n\
                 exit 1\n\
                 fi\n"
            ),
        )?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755))?;
        }
        let remote_repository = test_repository::open(remote.path())?;
        for branch in ["main", "to-push"] {
            assert!(
                matches!(
                    push_branch(
                        repository.git_dir(),
                        gix::path::into_bstr(remote.path())?.as_ref(),
                        branch.into(),
                        &unfinished.parents,
                        None,
                    )?,
                    PushOutcome::Pushed(_)
                ),
                "a direct or symbolic source remains locked throughout the actual Git push"
            );
            let message = std::fs::read_to_string(repository.common_dir().join("push-lock-error"))?;
            assert!(message.contains("cannot lock ref"), "{message}");
            assert_eq!(
                remote_repository.find_reference("refs/heads/main")?.id(),
                main_commit_id,
                "the remote receives the validated history"
            );
            assert_eq!(
                repository.rev_parse_single("main")?,
                main_commit_id,
                "a concurrent rewrite cannot replace the source with unfinished history"
            );
            for name in ["main", "to-push"] {
                assert!(
                    !repository.common_dir().join(format!("refs/heads/{name}.lock")).exists(),
                    "push completion releases source and symbolic-target locks"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn push_allows_auto_merges_in_any_state() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("history.sh")?;
        let remote = gix_testtools::tempfile::tempdir()?;
        gix_testtools::git(remote.path(), "init -q --bare")?;
        let repository = test_repository::open(fixture.path())?;
        let remote_repository = test_repository::open(remote.path())?;
        let original = repository.head_commit()?.decode()?.into_owned()?;
        for muted in [false, true] {
            let mut commit = original.clone();
            edit::auto_merge::Definition {
                inputs: original
                    .parents
                    .iter()
                    .zip(["refs/heads/main", "refs/heads/merged"])
                    .map(|(commit_id, reference)| {
                        Ok(edit::auto_merge::Input {
                            source: edit::auto_merge::InputSource::Reference(
                                gix::refs::FullName::try_from(reference).or_error()?,
                            ),
                            commit_id: *commit_id,
                            muted,
                        })
                    })
                    .collect::<Result<_>>()?,
            }
            .store(&mut commit);
            commit.extra_headers.extend([
                ("tix-rebase-parent".into(), original.parents[0].to_string().into()),
                (patch_id::HEADER.into(), patch_id::UNAVAILABLE.into()),
                ("gpgsig".into(), BString::default()),
            ]);
            let auto_merge_commit_id = repository.write_object(&commit)?.detach();
            let mut descendant = original.clone();
            descendant.parents = vec![auto_merge_commit_id].into();
            let descendant_commit_id = repository.write_object(&descendant)?.detach();
            for (suffix, commit_id) in [("tip", auto_merge_commit_id), ("ancestor", descendant_commit_id)] {
                let branch = format!("auto-{muted}-{suffix}");
                let reference = format!("refs/heads/{branch}");
                repository.reference(
                    reference.as_str(),
                    commit_id,
                    gix::refs::transaction::PreviousValue::MustNotExist,
                    "test AutoMerge push",
                )?;
                for force_with_lease in [false, true] {
                    assert!(
                        matches!(
                            push_branch(
                                repository.git_dir(),
                                gix::path::into_bstr(remote.path())?.as_ref(),
                                branch.as_str().into(),
                                &original.parents,
                                force_with_lease.then_some("--force-with-lease".into()),
                            )?,
                            PushOutcome::Pushed(_)
                        ),
                        "AutoMerges with pending markers and included or muted inputs are publishable"
                    );
                    assert_eq!(
                        remote_repository.find_reference(reference.as_str())?.id(),
                        commit_id,
                        "the remote receives the exact history without replay or AutoMerge refresh"
                    );
                }
            }
        }
        Ok(())
    }

    #[test]
    fn pushes_the_remembered_active_branch_and_retries_rewrites_with_a_lease() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("history.sh")?;
        let remote = gix_testtools::tempfile::tempdir()?;
        let initialized = gix_testtools::git_command(remote.path())
            .args(["init", "-q", "--bare"])
            .arg(remote.path())
            .status()?;
        assert!(initialized.success(), "git creates the local bare remote");
        let remote_added = gix_testtools::git_command(fixture.path())
            .args(["remote", "add", "origin"])
            .arg(remote.path())
            .status()?;
        assert!(remote_added.success(), "git configures the push remote");
        let pinned = gix_testtools::git_command(fixture.path())
            .args(["symbolic-ref", "refs/worktree/tix/pins/HEAD", "refs/heads/main"])
            .status()?;
        assert!(pinned.success(), "git remembers main through the HEAD pin");
        let detached = gix_testtools::git_command(fixture.path())
            .args(["checkout", "-q", "--detach", "main~2"])
            .status()?;
        assert!(detached.success(), "the worktree moves away from the remembered branch");

        let repository = test_repository::open(fixture.path())?;
        let main_id = repository.rev_parse_single("main")?.detach();
        assert_ne!(
            repository.head_id()?,
            main_id,
            "the detached checkout differs from main"
        );
        let snapshot = history::snapshot(&repository, &[], &[], false)?;
        let branch = snapshot
            .active_branch
            .as_ref()
            .ok_or_raise(|| message("the HEAD pin identifies a branch"))?
            .shorten()
            .to_owned();
        let remote_name = push_remote_name(&repository, branch.as_bstr());
        assert_eq!(remote_name, "origin", "the sole remote is the push fallback");
        let git_dir = repository.git_dir().to_owned();
        drop(repository);

        let PushOutcome::Pushed(message) = push_branch(&git_dir, remote_name.as_bstr(), branch.as_bstr(), &[], None)?
        else {
            panic!("the empty remote accepts the initial push");
        };
        assert_eq!(message, "pushed main to origin");
        assert_eq!(
            test_repository::open(remote.path())?
                .find_reference("refs/heads/main")?
                .id(),
            main_id,
            "the branch named by the pin is pushed, not detached HEAD"
        );

        let topic_id = test_repository::open(fixture.path())?
            .rev_parse_single("topic")?
            .detach();
        let rewritten = gix_testtools::git_command(fixture.path())
            .args(["update-ref", "refs/heads/main", &topic_id.to_hex().to_string()])
            .status()?;
        assert!(rewritten.success(), "the pushed branch is rewritten locally");
        assert!(
            matches!(
                push_branch(&git_dir, remote_name.as_bstr(), branch.as_bstr(), &[], None)?,
                PushOutcome::NeedsForce(_)
            ),
            "a non-fast-forward push offers the guarded retry"
        );
        let PushOutcome::Pushed(message) = push_branch(
            &git_dir,
            remote_name.as_bstr(),
            branch.as_bstr(),
            &[],
            Some("--force-with-lease".into()),
        )?
        else {
            panic!("a forced retry cannot request another retry");
        };
        assert_eq!(message, "pushed main to origin");
        assert_eq!(
            test_repository::open(remote.path())?
                .find_reference("refs/heads/main")?
                .id(),
            topic_id,
            "force-with-lease updates the rewritten branch"
        );

        let stale_remote = gix_testtools::git_command(remote.path())
            .args(["update-ref", "refs/heads/main", &main_id.to_hex().to_string()])
            .status()?;
        assert!(stale_remote.success(), "the remote changes without local knowledge");
        let err = match push_branch(
            &git_dir,
            remote_name.as_bstr(),
            branch.as_bstr(),
            &[],
            Some("--force-with-lease".into()),
        ) {
            Err(err) => err,
            Ok(_) => panic!("a stale lease fails permanently"),
        };
        let message = format!("{err:#}");
        assert!(message.contains("[rejected] (stale info)"), "{message}");
        assert!(message.contains("failed to push some refs"), "{message}");
        Ok(())
    }

    #[test]
    fn force_push_to_a_url_remote_uses_the_tip_observed_before_the_initial_push() -> gix::error::TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let fixture = gix_testtools::scripted_fixture_writable("history.sh")?;
        let remote = gix_testtools::tempfile::tempdir()?;
        assert!(
            gix_testtools::git_command(remote.path())
                .args(["init", "-q", "--bare"])
                .status()?
                .success()
        );
        let git = |args: &[&str]| gix_testtools::git_command(fixture.path()).args(args).status();
        let remote_url = remote.path().to_string_lossy().into_owned();
        assert!(
            git(&[
                "push",
                "-q",
                &remote_url,
                "topic:refs/heads/incoming",
                "merged:refs/heads/other"
            ])?
            .success()
        );
        assert!(git(&["branch", "local-pr", "main"])?.success());
        assert!(git(&["config", "branch.local-pr.remote", &remote_url])?.success());
        assert!(git(&["config", "branch.local-pr.pushRemote", &remote_url])?.success());
        assert!(git(&["config", "branch.local-pr.merge", "refs/heads/incoming"])?.success());
        let PushOutcome::NeedsForce(lease) =
            push_branch(fixture.path(), remote_url.as_str().into(), "local-pr".into(), &[], None)?
        else {
            panic!("the divergent upstream needs a guarded force retry")
        };
        let unseen_commit_id = test_repository::open(fixture.path())?
            .rev_parse_single("merged")?
            .detach();
        assert!(
            gix_testtools::git_command(remote.path())
                .args([
                    "update-ref",
                    "refs/heads/incoming",
                    &unseen_commit_id.to_hex().to_string()
                ])
                .status()?
                .success()
        );
        assert!(
            push_branch(
                fixture.path(),
                remote_url.as_str().into(),
                "local-pr".into(),
                &[],
                Some(lease.as_bstr())
            )
            .is_err(),
            "a change between the initial push and its confirmation cannot be overwritten"
        );
        assert_eq!(
            test_repository::open(remote.path())?
                .find_reference("refs/heads/incoming")?
                .id(),
            unseen_commit_id
        );
        let original_commit_id = test_repository::open(fixture.path())?
            .rev_parse_single("topic")?
            .detach();
        assert!(
            gix_testtools::git_command(remote.path())
                .args([
                    "update-ref",
                    "refs/heads/incoming",
                    &original_commit_id.to_hex().to_string()
                ])
                .status()?
                .success()
        );
        assert!(
            matches!(
                push_branch(
                    fixture.path(),
                    remote_url.as_str().into(),
                    "local-pr".into(),
                    &[],
                    Some(lease.as_bstr())
                )?,
                PushOutcome::Pushed(_)
            ),
            "a URL remote without a tracking ref supports the confirmed force retry"
        );
        assert_eq!(
            test_repository::open(remote.path())?
                .find_reference("refs/heads/incoming")?
                .id(),
            test_repository::open(fixture.path())?.rev_parse_single("local-pr")?,
            "the upstream receives the rewritten local branch"
        );
        assert_eq!(
            observe_push_lease(fixture.path(), remote_url.as_str().into(), "refs/heads/missing".into())?,
            "--force-with-lease=refs/heads/missing:",
            "a missing remote branch gets a must-not-exist lease"
        );
        assert!(
            observe_push_lease(
                fixture.path(),
                format!("{remote_url}/missing").as_str().into(),
                "refs/heads/incoming".into()
            )
            .is_err(),
            "a transport failure cannot be mistaken for a missing branch"
        );
        Ok(())
    }

    #[test]
    fn push_uses_the_pr_upstream_when_the_local_branch_has_a_different_name() -> gix::error::TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let fixture = gix_testtools::scripted_fixture_writable("history.sh")?;
        let remote = gix_testtools::tempfile::tempdir()?;
        assert!(
            gix_testtools::git_command(remote.path())
                .args(["init", "-q", "--bare"])
                .status()?
                .success()
        );
        let git = |args: &[&str]| gix_testtools::git_command(fixture.path()).args(args).status();
        assert!(git(&["remote", "add", "fork", &remote.path().to_string_lossy()])?.success());
        assert!(git(&["branch", "local-pr", "topic"])?.success());
        for (key, value) in [
            ("remote", "fork"),
            ("pushRemote", "fork"),
            ("merge", "refs/heads/topic"),
        ] {
            assert!(git(&["config", &format!("branch.local-pr.{key}"), value])?.success());
        }
        let expected = test_repository::open(fixture.path())?
            .rev_parse_single("topic")?
            .detach();
        assert!(matches!(
            push_branch(fixture.path(), "fork".into(), "local-pr".into(), &[], None)?,
            PushOutcome::Pushed(_)
        ));
        let repository = test_repository::open(remote.path())?;
        assert_eq!(
            repository.find_reference("refs/heads/topic")?.id(),
            expected,
            "the PR head branch receives the push"
        );
        assert!(
            repository.try_find_reference("refs/heads/local-pr")?.is_none(),
            "a local alias must not create an unrelated remote branch"
        );
        let local = test_repository::open(fixture.path())?;
        let cached = "refs/tix/github/base/project/pull/12/head";
        local.reference(
            cached,
            expected,
            gix::refs::transaction::PreviousValue::MustNotExist,
            "test fetched PR lease",
        )?;
        assert!(git(&["config", "branch.local-pr.tixPullRequest", cached])?.success());
        let rewritten_commit_id = local.head_id()?.detach();
        assert!(
            git(&[
                "update-ref",
                "refs/heads/local-pr",
                &rewritten_commit_id.to_hex().to_string()
            ])?
            .success()
        );
        let PushOutcome::NeedsForce(lease) = push_branch(fixture.path(), "fork".into(), "local-pr".into(), &[], None)?
        else {
            panic!("rewritten PR history needs a force retry")
        };
        local.reference(
            cached,
            rewritten_commit_id,
            gix::refs::transaction::PreviousValue::Any,
            "test background cache refresh",
        )?;
        assert!(
            matches!(
                push_branch(
                    fixture.path(),
                    "fork".into(),
                    "local-pr".into(),
                    &[],
                    Some(lease.as_bstr())
                )?,
                PushOutcome::Pushed(_)
            ),
            "the cached PR head supplies the lease for the original remote branch"
        );
        assert_eq!(
            test_repository::open(remote.path())?
                .find_reference("refs/heads/topic")?
                .id(),
            rewritten_commit_id
        );
        assert!(git(&["update-ref", "refs/heads/local-pr", &expected.to_hex().to_string()])?.success());
        assert!(
            push_branch(
                fixture.path(),
                "fork".into(),
                "local-pr".into(),
                &[],
                Some(lease.as_bstr())
            )
            .is_err(),
            "a stale PR lease cannot overwrite unseen remote changes"
        );
        assert_eq!(
            test_repository::open(remote.path())?
                .find_reference("refs/heads/topic")?
                .id(),
            rewritten_commit_id
        );
        Ok(())
    }

    #[test]
    fn only_initial_local_push_rejections_offer_force_with_lease() {
        for reason in ["fetch first", "non-fast-forward", "needs force"] {
            let output = format!("!\trefs/heads/main:refs/heads/main\t[rejected] ({reason})\n");
            assert!(
                retryable_push_rejection(false, output.as_bytes()),
                "{reason} needs a force retry"
            );
            assert!(
                !retryable_push_rejection(true, output.as_bytes()),
                "the force-with-lease attempt is final"
            );
        }
        for output in [
            "!\trefs/heads/main:refs/heads/main\t[remote rejected] (hook declined)\n",
            "!\trefs/heads/main:refs/heads/main\t[rejected] (stale info)\n",
            "fatal: could not read from remote repository\n",
        ] {
            assert!(
                !retryable_push_rejection(false, output.as_bytes()),
                "unrelated failures do not suggest force"
            );
        }
    }

    #[cfg(feature = "blocking-network-client")]
    #[test]
    fn selects_the_branch_fetch_remote_then_origin_or_the_sole_remote() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("history.sh")?;
        let git = |args: &[&str]| gix_testtools::git_command(fixture.path()).args(args).status();
        assert!(git(&["remote", "add", "origin", "./origin.git"])?.success());
        assert!(git(&["remote", "add", "upstream", "./upstream.git"])?.success());
        assert!(git(&["config", "branch.main.remote", "upstream"])?.success());

        let repository = test_repository::open(fixture.path())?;
        assert_eq!(
            history::snapshot(&repository, &[], &[], false)?
                .fetch_remote
                .as_ref()
                .map(|name| name.as_bstr()),
            Some(b"upstream".as_bstr())
        );
        drop(repository);

        assert!(git(&["config", "branch.main.remote", "./direct.git"])?.success());
        let repository = test_repository::open(fixture.path())?;
        assert_eq!(
            history::snapshot(&repository, &[], &[], false)?.fetch_remote,
            Some(BString::from("./direct.git")),
            "a direct destination takes precedence over the default named remote for fetch"
        );
        assert_eq!(
            push_remote_name(&repository, b"main".as_bstr()),
            "./direct.git",
            "a direct destination takes precedence over the default named remote for push"
        );
        drop(repository);

        assert!(git(&["config", "--unset", "branch.main.remote"])?.success());
        let repository = test_repository::open(fixture.path())?;
        assert_eq!(
            history::snapshot(&repository, &[], &[], false)?
                .fetch_remote
                .as_ref()
                .map(|name| name.as_bstr()),
            Some(b"origin".as_bstr())
        );
        drop(repository);

        assert!(git(&["checkout", "-q", "--detach"])?.success());
        let repository = test_repository::open(fixture.path())?;
        let snapshot = history::snapshot(&repository, &[], &[], false)?;
        assert_eq!(snapshot.active_branch, None);
        assert_eq!(
            snapshot.fetch_remote.as_ref().map(|name| name.as_bstr()),
            Some(b"origin".as_bstr())
        );
        drop(repository);

        assert!(git(&["remote", "remove", "origin"])?.success());
        let repository = test_repository::open(fixture.path())?;
        assert_eq!(
            history::snapshot(&repository, &[], &[], false)?
                .fetch_remote
                .as_ref()
                .map(|name| name.as_bstr()),
            Some(b"upstream".as_bstr())
        );
        drop(repository);

        assert!(git(&["remote", "remove", "upstream"])?.success());
        let repository = test_repository::open(fixture.path())?;
        assert_eq!(history::snapshot(&repository, &[], &[], false)?.fetch_remote, None);
        Ok(())
    }

    #[cfg(feature = "blocking-network-client")]
    #[test]
    fn fetches_configured_refspecs_into_remote_tracking_refs_with_gix() -> gix_testtools::Result {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let fixture = gix_testtools::scripted_fixture_writable("history.sh")?;
        let remote = gix_testtools::tempfile::tempdir()?;
        assert!(
            gix_testtools::git_command(remote.path())
                .args(["init", "-q", "--bare"])
                .arg(remote.path())
                .status()?
                .success()
        );
        assert!(
            gix_testtools::git_command(fixture.path())
                .args(["remote", "add", "origin"])
                .arg(remote.path())
                .status()?
                .success()
        );
        assert!(
            gix_testtools::git_command(fixture.path())
                .args(["push", "-q", "origin", "main"])
                .status()?
                .success()
        );
        assert!(
            gix_testtools::git_command(fixture.path())
                .args(["update-ref", "-d", "refs/remotes/origin/main"])
                .status()?
                .success()
        );

        let expected = test_repository::open(fixture.path())?
            .rev_parse_single("main")?
            .detach();
        let message = fetch_remote(
            fixture.path(),
            false,
            b"origin".as_bstr(),
            &std::collections::HashSet::from([expected]),
            gix::progress::tree::Root::new(),
        )?;
        assert_eq!(message, "fetched origin");
        assert_eq!(
            test_repository::open(fixture.path())?
                .find_reference("refs/remotes/origin/main")?
                .id(),
            expected,
            "the configured fetch refspec updates its tracking reference"
        );
        assert_eq!(
            history::all_pins(&test_repository::open(fixture.path())?)?[0].target,
            gix::refs::Target::Symbolic("refs/remotes/origin/main".try_into()?),
            "a new ref at a visible commit is pinned even when no pack is received"
        );
        Ok(())
    }

    #[cfg(feature = "blocking-network-client")]
    #[test]
    fn fetch_pins_changed_refs_connected_to_the_starting_view() -> gix::error::TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let fixture = gix_testtools::scripted_fixture_writable("fetch.sh")?;
        let local = fixture.path().join("local");
        let _cwd = gix_testtools::set_current_dir(&local)?;
        let repository = test_repository::open(&local)?;
        let visible_commit_id = repository.rev_parse_single("main")?.detach();
        let base_commit_id = repository.rev_parse_single("main^")?.detach();
        let visible = std::collections::HashSet::from([visible_commit_id, base_commit_id]);
        let (existing_pin, _) = edit::time_travel::create_or_reuse_pin(
            &repository,
            gix::refs::Target::Symbolic("refs/remotes/custom/pinned".try_into()?),
            visible_commit_id,
            "test existing symbolic pin",
        )?;
        let (direct_pin, _) = edit::time_travel::create_or_reuse_pin(
            &repository,
            gix::refs::Target::Object(visible_commit_id),
            visible_commit_id,
            "test direct pin at a fetched target",
        )?;
        drop(repository);

        fetch_remote(
            &local,
            false,
            b"origin".as_bstr(),
            &visible,
            gix::progress::tree::Root::new(),
        )?;
        let repository = test_repository::open(&local)?;
        let pins = history::all_pins(&repository)?;
        let mut targets: Vec<_> = pins.iter().filter_map(|pin| pin.target.try_name()).collect();
        targets.sort();
        assert_eq!(
            targets.iter().map(|name| name.as_bstr()).collect::<Vec<_>>(),
            [
                "refs/remotes/custom/advanced",
                "refs/remotes/custom/forced",
                "refs/remotes/custom/merged",
                "refs/remotes/custom/new",
                "refs/remotes/custom/pinned",
                "refs/remotes/custom/same",
                "refs/tags/annotated",
            ]
            .map(|name| name.as_bytes().as_bstr()),
            "new, fast-forwarded, and forced refs reaching the view are pinned, including through second parents"
        );
        assert!(
            pins.iter().any(|pin| pin.name == existing_pin.name),
            "the existing symbolic pin is reused"
        );
        assert!(
            pins.contains(&direct_pin),
            "a direct pin is preserved alongside new symbolic pins"
        );
        let snapshot = history::snapshot(&repository, &[], &[], false)?;
        for pin in &pins {
            assert!(
                snapshot.view_tips.contains(&pin.id),
                "fetched pinned tips enter the refreshed view"
            );
        }
        let advanced_commit_id = repository.rev_parse_single("refs/remotes/custom/advanced")?.detach();
        edit::time_travel::remove_pins(&local, false, advanced_commit_id)?;
        let retained = history::all_pins(&repository)?;
        drop(repository);
        fetch_remote(
            &local,
            false,
            b"origin".as_bstr(),
            &visible,
            gix::progress::tree::Root::new(),
        )?;
        assert_eq!(
            history::all_pins(&test_repository::open(&local)?)?,
            retained,
            "an up-to-date fetch neither duplicates pins nor restores intentionally removed pins"
        );
        Ok(())
    }

    #[cfg(feature = "blocking-network-client")]
    #[test]
    fn fetch_progress_maps_real_tasks_into_monotonic_phases() {
        let tree = gix::progress::tree::Root::new();
        let source = BackgroundProgressSource {
            tree: Arc::clone(&tree),
            label: "fetching origin".into(),
            kind: BackgroundProgressKind::Fetch,
        };
        let mut phase = tree.add_child_with_id("connect/auth", *b"TIXF");
        phase.init(Some(100), gix::progress::steps());
        phase.set(5);
        let mut values = vec![fetch_progress_snapshot(&source).completed];

        let mut fetch = phase.add_child("negotiate (round 1)");
        values.push(fetch_progress_snapshot(&source).completed);
        let remote = fetch.add_child_with_id("remote: Counting objects", *b"FERP");
        remote.init(Some(100), gix::progress::count("objects"));
        remote.set(50);
        values.push(fetch_progress_snapshot(&source).completed);
        let indexing = fetch.add_child_with_id("indexing", *b"IWIO");
        indexing.init(Some(100), gix::progress::count("objects"));
        indexing.set(50);
        values.push(fetch_progress_snapshot(&source).completed);
        let resolving = fetch.add_child_with_id("Resolving", *b"IWRO");
        resolving.init(Some(100), gix::progress::count("objects"));
        resolving.set(50);
        values.push(fetch_progress_snapshot(&source).completed);
        let writing = fetch.add_child_with_id("writing index file", *b"IWBW");
        writing.init(Some(100), gix::progress::bytes());
        writing.set(50);
        values.push(fetch_progress_snapshot(&source).completed);

        assert_eq!(values, [5, 10, 22, 52, 82, 92]);
        assert!(
            values.windows(2).all(|pair| pair[0] <= pair[1]),
            "progress never moves backwards between phases"
        );
    }

    #[test]
    fn worktree_removal_progress_maps_stable_phases() {
        let tree = gix::progress::tree::Root::new();
        let source = BackgroundProgressSource {
            tree: Arc::clone(&tree),
            label: "removing topic".into(),
            kind: BackgroundProgressKind::RemoveWorktree,
        };
        let validate = tree.add_child("validate");
        validate.init(Some(1), gix::progress::count("worktree"));
        validate.set(1);
        let mut values = vec![remove_worktree_progress_snapshot(&source).completed];
        let scan = tree.add_child("scan worktree");
        scan.init(None, gix::progress::count("entries"));
        scan.set(30);
        values.push(remove_worktree_progress_snapshot(&source).completed);
        let remove = tree.add_child("remove worktree");
        remove.init(Some(100), gix::progress::count("entries"));
        remove.set(50);
        values.push(remove_worktree_progress_snapshot(&source).completed);
        let scan_admin = tree.add_child("scan administration");
        scan_admin.init(None, gix::progress::count("entries"));
        values.push(remove_worktree_progress_snapshot(&source).completed);
        let remove_admin = tree.add_child("remove administration");
        remove_admin.init(Some(10), gix::progress::count("entries"));
        remove_admin.set(10);
        values.push(remove_worktree_progress_snapshot(&source).completed);

        assert_eq!(values, [5, 5, 47, 85, 100]);
    }

    #[test]
    fn only_worktree_removal_blocks_forced_exit() {
        assert!(BackgroundTaskKind::RemoveWorktree.blocks_exit());
        assert!(!BackgroundTaskKind::References.blocks_exit());
    }

    #[test]
    fn background_task_results_set_notice_severity_and_release_the_slot() {
        let mut app = App::new(1);
        app.start_background_task("running");
        assert!(report_background_task(&mut app, Ok(BackgroundCompletion::Success("done".into()))).0);
        assert_eq!(app.notice().map(|notice| notice.kind), Some(app::NoticeKind::Success));
        assert!(app.background_progress().is_none());

        app.start_background_task("running");
        assert!(report_background_task(&mut app, Ok(BackgroundCompletion::Attention("partly done".into()))).0);
        assert_eq!(app.notice().map(|notice| notice.kind), Some(app::NoticeKind::Attention));

        app.start_background_task("running");
        assert!(!report_background_task(&mut app, Err(message("failed").raise())).0);
        assert_eq!(app.notice().map(|notice| notice.kind), Some(app::NoticeKind::Error));
        assert!(app.background_progress().is_none());

        app.start_background_task("running");
        let (succeeded, retry) = report_background_task(
            &mut app,
            Ok(BackgroundCompletion::PushNeedsForce(PushRequest {
                repository_path: "repository".into(),
                remote: "origin".into(),
                branch: "main".into(),
                hidden_tips: Vec::new(),
                lease: Some("--force-with-lease".into()),
            })),
        );
        assert!(!succeeded);
        assert_eq!(
            retry
                .as_ref()
                .and_then(|request| request.lease.as_ref())
                .map(|lease| lease.as_bstr()),
            Some("--force-with-lease".into()),
            "the rejected push preserves its lease through the confirmation prompt"
        );
        assert_eq!(
            app.notice(),
            Some(app::Notice {
                kind: app::NoticeKind::Attention,
                text: PUSH_RETRY_PROMPT.into(),
            })
        );
        assert!(app.background_progress().is_none());
    }

    #[test]
    fn reference_watcher_observes_new_loose_refs() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("history.sh")?;
        let repository = test_repository::open(fixture.path())?;
        let mut monitor = repository.monitor(gix::notify::Options {
            worktree_coverage: None,
            ..Default::default()
        })?;
        // Finish registration and its verification before making the observed change.
        for _ in 0..3 {
            let initial = monitor.service(Instant::now(), || Ok(repository.clone()));
            assert!(
                initial.errors.is_empty(),
                "initial monitoring succeeds: {:?}",
                initial.errors
            );
        }
        let topic = repository.rev_parse_single("topic")?;
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut attempt = 0;
        while Instant::now() < deadline {
            // Compatibility watchers have no startup fence. Keep producing distinct completed
            // updates until the native stream reports one, rather than sleeping for readiness.
            let name = format!("refs/heads/watched-{attempt}");
            attempt += 1;
            let status = gix_testtools::git_command(fixture.path())
                .args(["update-ref", &name, &topic.to_hex().to_string()])
                .status()?;
            assert!(status.success(), "git updates a loose reference");
            let outcome = monitor.service(Instant::now(), || Ok(repository.clone()));
            assert!(
                outcome.errors.is_empty(),
                "native monitoring succeeds: {:?}",
                outcome.errors
            );
            if outcome.changes.references {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Err("reference monitoring did not report the completed loose-reference update".into())
    }

    #[test]
    fn caches_recent_tree_changes_by_commit_and_parent() {
        let id = |value| {
            let mut bytes = [0; 20];
            bytes[19] = value;
            gix::ObjectId::Sha1(bytes)
        };
        let mut cache = TreeChangesCache::default();
        cache.insert((
            app::TreeDiffTarget::Commit { id: id(42), parent: 0 },
            Changes::default(),
        ));
        cache.insert((
            app::TreeDiffTarget::Commit { id: id(42), parent: 1 },
            Changes {
                lines_added: 42,
                ..Changes::default()
            },
        ));
        assert!(cache.activate(app::TreeDiffTarget::Commit { id: id(42), parent: 0 }));
        assert_eq!(
            cache.as_ref().map(|(target, _)| *target),
            Some(app::TreeDiffTarget::Commit { id: id(42), parent: 0 })
        );
        assert!(cache.activate(app::TreeDiffTarget::Commit { id: id(42), parent: 1 }));
        assert_eq!(
            cache.as_ref().map(|(_, changes)| changes.lines_added),
            Some(42),
            "each merge parent retains its own diff result"
        );
        cache.insert((
            app::TreeDiffTarget::Branch {
                base: id(42),
                tip: id(43),
            },
            Changes {
                lines_removed: 43,
                ..Changes::default()
            },
        ));
        assert!(cache.activate(app::TreeDiffTarget::Commit { id: id(42), parent: 1 }));
        assert_eq!(
            cache.as_ref().map(|(_, changes)| changes.lines_added),
            Some(42),
            "a branch range cannot replace the base commit's ordinary diff"
        );
        cache.clear();

        for value in 0..=TREE_CHANGES_CACHE_SIZE as u8 {
            cache.insert((
                app::TreeDiffTarget::Commit {
                    id: id(value),
                    parent: usize::from(value),
                },
                Changes {
                    lines_added: u64::from(value),
                    ..Changes::default()
                },
            ));
        }

        assert!(
            cache.activate(app::TreeDiffTarget::Commit { id: id(1), parent: 1 }),
            "a recently viewed commit and parent restores its computed diff"
        );
        assert_eq!(cache.as_ref().map(|(_, changes)| changes.lines_added), Some(1));
        assert!(
            !cache.activate(app::TreeDiffTarget::Commit { id: id(0), parent: 0 }),
            "the oldest entry is evicted at the bound"
        );
        cache.clear();
        assert!(
            cache.as_ref().is_none(),
            "closing the changes view releases cached diffs"
        );
    }

    #[test]
    fn copies_the_selected_path_from_the_focused_changes_block() {
        let mut app = App::new(1);
        app.changes_focus = Some(ChangePane::Tree);
        app.set_changes_bounds(ChangePane::Tree, 2, 2, [None; 2], 80, 0);
        drop(app.update(Action::MoveDown));
        let changes = Changes {
            paths: ["first", "dir/second"]
                .into_iter()
                .map(|path| app::PathChange {
                    kind: ChangeKind::Modified,
                    group: ChangeGroup::Tree,
                    source: None,
                    path: path.into(),
                    lines: None,
                })
                .collect(),
            ..Changes::default()
        };

        assert_eq!(
            copy_selected_path_action(Action::Copy, &app, Some(&changes), None),
            Action::CopyPath("dir/second".into())
        );
        app.changes_focus = None;
        assert_eq!(
            copy_selected_path_action(Action::Copy, &app, Some(&changes), None),
            Action::Copy,
            "history retains commit-id copying"
        );
    }

    #[test]
    fn loads_commit_messages_from_an_existing_repository() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_read_only("history.sh")?;
        let repository = test_repository::open(&fixture)?;
        let id = repository.rev_parse_single("topic")?.detach();

        assert!(
            load_commit_message(&repository, id)?.starts_with(b"topic\n\n--- agent\n\nCo-authored-by:"),
            "on-demand loading retains the full commit message"
        );
        Ok(())
    }

    #[test]
    fn creates_replaces_and_removes_a_git_note() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("history.sh")?;
        let repository = test_repository::open(fixture.path())?;
        let id = repository.rev_parse_single("topic")?.detach();
        let notes = repository.notes()?;
        let reference = notes
            .default_ref()
            .expect("the test repository has a default notes ref")
            .to_owned();

        for expected in [b"first".as_slice(), b"second".as_slice()] {
            set_git_note(&repository, reference.as_ref(), id, Some(expected))?;
            let mut notes = repository.notes()?.with_refs([reference.as_bstr()])?;
            assert_eq!(
                notes.get(id)?.first().map(|note| note.blob.data.as_slice()),
                Some(expected),
                "the default note is created or replaced"
            );
        }

        set_git_note(&repository, reference.as_ref(), id, None)?;
        let mut notes = repository.notes()?.with_refs([reference.as_bstr()])?;
        assert!(notes.get(id)?.is_empty(), "empty editor content removes the note");
        Ok(())
    }

    #[test]
    fn selection_relation_prefers_tracking_counts_and_handles_missing_upstreams() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_read_only("history.sh")?;
        let repository = test_repository::open(&fixture)?;
        let topic = repository.rev_parse_single("topic")?.detach();
        let main = repository.rev_parse_single("main")?.detach();
        let authors = gix::parallel::OwnShared::new(gix::parallel::Mutable::new(Authors::default()));
        let mut graph = None;
        history::load(
            &repository,
            &[OsString::from("topic"), OsString::from("main")],
            &[],
            false,
            &authors,
            || false,
            |event| {
                if let Event::Complete(value) = event {
                    graph = Some(value);
                }
                true
            },
        )?;
        let mut graph = graph.expect("history traversal returns its graph");
        let tracking = SelectionRef {
            name: "topic".into(),
            upstream: Some(Some(main)),
        };
        assert_eq!(
            graph.selection_relation(topic, &[tracking.clone(), tracking], &[]),
            Some(SelectionRelation::Tracking { ahead: 1, behind: 2 }),
            "one upstream comparison wins over the visible-history fallback"
        );
        assert_eq!(
            graph.selection_relation(
                topic,
                &[SelectionRef {
                    name: "topic".into(),
                    upstream: Some(None),
                }],
                &[],
            ),
            None,
            "a configured but missing tracking ref does not masquerade as an untracked branch"
        );
        assert_eq!(
            graph.selection_relation(
                topic,
                &[SelectionRef {
                    name: "tag: topic".into(),
                    upstream: None,
                }],
                &[main],
            ),
            Some(SelectionRelation::Visible(1))
        );
        Ok(())
    }

    #[test]
    fn selection_refs_resolve_the_configured_fetch_tracking_branch() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("history.sh")?;
        let path = fixture.path();
        for args in [
            ["config", "remote.origin.url", "https://example.com/repo"],
            ["config", "remote.origin.fetch", "+refs/heads/*:refs/remotes/origin/*"],
            ["config", "branch.topic.remote", "origin"],
            ["config", "branch.topic.merge", "refs/heads/main"],
        ] {
            let status = gix_testtools::git_command(path).args(args).status()?;
            assert!(status.success(), "git config prepares the tracking relationship");
        }
        let repository = test_repository::open(path)?;
        let topic = repository.rev_parse_single("topic")?.detach();
        let main = repository.rev_parse_single("main")?.detach();
        let status = gix_testtools::git_command(path)
            .args(["update-ref", "refs/remotes/origin/main", &main.to_hex().to_string()])
            .status()?;
        assert!(status.success(), "the configured tracking ref exists");
        let repository = test_repository::open(path)?;
        let authors = gix::parallel::OwnShared::new(gix::parallel::Mutable::new(Authors::default()));
        let mut graph = None;
        history::load(
            &repository,
            &[OsString::from("topic")],
            &[],
            false,
            &authors,
            || false,
            |event| {
                if let Event::Complete(value) = event {
                    graph = Some(value);
                }
                true
            },
        )?;
        let mut graph = graph.expect("history traversal returns its graph");
        let refs = graph.selection_refs(topic, &history::decorations(&repository, &[], &[])?);
        assert_eq!(refs[0].upstream, Some(Some(main)));
        assert_eq!(
            graph.selection_relation(topic, &refs, &[]),
            Some(SelectionRelation::Tracking { ahead: 1, behind: 2 }),
            "the dynamically scheduled upstream has enough cached ancestry for comparison"
        );
        Ok(())
    }

    #[test]
    fn pending_rebase_changes_use_the_recorded_parent() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("history.sh")?;
        let repository = crate::test_repository::open(fixture.path())?;
        let actual_parent = repository.rev_parse_single("main")?.detach();

        let topic = repository.rev_parse_single("topic")?.detach();
        let mut marked = repository.find_commit(topic)?.decode()?.into_owned()?;
        let original_parent = marked.parents[0];
        marked.parents = [actual_parent].into_iter().collect();
        marked
            .extra_headers
            .push(("tix-rebase-parent".into(), original_parent.to_hex().to_string().into()));
        let marked_topic = repository.write_object(&marked)?.detach();
        let changes = load_changes_without_lines(
            &repository,
            app::TreeDiffTarget::Commit {
                id: marked_topic,
                parent: 0,
            },
        )?;
        assert_eq!(
            changes
                .paths
                .iter()
                .map(|change| change.path.as_bstr())
                .collect::<Vec<_>>(),
            ["topic", "topic-extra"],
            "the recorded parent preserves the commit's original changes"
        );
        assert_eq!(
            changes.parent, None,
            "the actual parent isn't presented as the comparison base"
        );

        let root = repository.rev_parse_single("v1^{}")?.detach();
        let mut marked_root = repository.find_commit(root)?.decode()?.into_owned()?;
        marked_root.parents = [actual_parent].into_iter().collect();
        marked_root.extra_headers.push((
            "tix-rebase-parent".into(),
            gix::ObjectId::null(repository.object_hash())
                .to_hex()
                .to_string()
                .into(),
        ));
        let marked_root = repository.write_object(&marked_root)?.detach();
        let changes = load_changes_without_lines(
            &repository,
            app::TreeDiffTarget::Commit {
                id: marked_root,
                parent: 0,
            },
        )?;
        assert_eq!(
            changes
                .paths
                .iter()
                .map(|change| change.path.as_bstr())
                .collect::<Vec<_>>(),
            ["root"],
            "a recorded null parent compares the pending root to the empty tree"
        );
        Ok(())
    }

    #[test]
    fn submodule_tree_changes_have_no_blob_diff_or_line_counts() -> TestResult {
        let fixture = gix_testtools::scripted_fixture_writable("submodule-changes.sh")?;
        let repository = test_repository::open(fixture.path())?;
        let mut pool = LineDiffPool::new(fixture.path(), false, 2);
        for (revision, kind) in [
            ("added", ChangeKind::Added),
            ("modified", ChangeKind::Modified),
            ("to-file", ChangeKind::TypeChanged),
            ("to-submodule", ChangeKind::TypeChanged),
            ("deleted", ChangeKind::Deleted),
        ] {
            let target = app::TreeDiffTarget::Commit {
                id: repository.rev_parse_single(revision)?.detach(),
                parent: 0,
            };
            let mut changes = load_changes(&repository, target, &mut pool)?;
            assert_eq!(
                changes.paths,
                [PathChange {
                    kind,
                    group: ChangeGroup::Tree,
                    source: None,
                    path: "submodule".into(),
                    lines: None,
                }],
                "{revision} retains the submodule row without line counts"
            );
            assert_eq!(
                (changes.lines_added, changes.lines_removed),
                (0, 0),
                "{revision} excludes gitlinks from text totals"
            );
            assert_eq!(
                add_line_counts(&repository, &mut changes)?,
                [None],
                "commit editors also avoid blob diffs for {revision}"
            );
            let error = prepare_file_diff_with_repository(&repository, &changes.diffs[0], &changes.paths[0])
                .err()
                .expect("submodule file diffs are unavailable");
            assert!(
                error.to_string().contains("submodule changes don't have a file diff"),
                "{revision} reports the unsupported diff without trying to load a blob"
            );
        }
        Ok(())
    }

    #[test]
    fn diff_stats_ignore_textconv_while_patches_use_it() -> TestResult {
        let fixture = gix_testtools::scripted_fixture_read_only("textconv.sh")?;
        let repository = test_repository::open(&fixture)?;
        let target = app::TreeDiffTarget::Commit {
            id: repository.head_id()?.detach(),
            parent: 0,
        };
        let mut pool = LineDiffPool::new(&fixture, false, 2);
        let changes = load_changes(&repository, target, &mut pool)?;
        assert_eq!(
            gix_testtools::git(&fixture, "diff --no-textconv --numstat HEAD~ HEAD")?,
            "-\t-\tsample.bin\n1\t1\tsample.txt\n",
            "Git excludes textconv output from the reference stats"
        );
        assert_eq!(
            changes.paths.iter().map(|path| path.lines).collect::<Vec<_>>(),
            [None, Some((1, 1))],
            "tree stats count the original text and exclude binary content"
        );
        let worktree = load_worktree_changes(&repository, &mut pool)?;
        for path in &worktree.paths {
            assert_eq!(
                path.lines,
                (path.path == "sample.txt").then_some((1, 1)),
                "staged and unstaged stats ignore textconv"
            );
        }
        for cached in [None, Some(&changes)] {
            let commit = prepare_commit_diff_with_repository(&repository, target, cached, "textconv".into())?;
            let FileDiff::BuiltIn(diff) = commit.internal else {
                return Err("the fixture has no external diff or pager".into());
            };
            let summary = diff.summary.expect("commit diffs include statistics");
            assert!(summary[0].to_string().contains("Bin"), "binary stats stay binary");
            assert!(
                summary[1].to_string().ends_with("2 +- 0"),
                "text stats count one original insertion and removal"
            );
            assert_eq!(
                diff.lines.iter().filter(|line| *line == "+after").count(),
                3,
                "text patches keep their doubled lines and binary patches keep decoded text"
            );
        }
        Ok(())
    }

    #[test]
    fn loads_changes_against_each_merge_parent() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_read_only("history.sh")?;
        let repository = crate::test_repository::open(&fixture)?;
        let mut line_diff_pool_slot = None;
        sync_line_diff_pool(&mut line_diff_pool_slot, true, &fixture, false, 2);
        let line_diff_pool = line_diff_pool_slot.as_mut().expect("changes enable the line diff pool");
        assert!(
            line_diff_pool.active.is_none(),
            "workers start only with an uncached diff"
        );

        let root = load_changes(
            &repository,
            app::TreeDiffTarget::Commit {
                id: repository.rev_parse_single("v1^{}")?.detach(),
                parent: 0,
            },
            line_diff_pool,
        )?;
        assert_eq!(
            line_diff_pool.active.as_ref().map(|active| active.workers.len()),
            Some(2),
            "an uncached diff creates the requested workers"
        );
        let started = Instant::now();
        line_diff_pool.last_used = Some(started);
        let just_before_expiry = started + LINE_DIFF_POOL_IDLE.saturating_sub(Duration::from_nanos(1));
        assert_eq!(
            line_diff_pool.idle_timeout(just_before_expiry),
            Some(Duration::from_nanos(1)),
            "the event loop can wake exactly when workers expire"
        );
        assert!(
            !line_diff_pool.expire(just_before_expiry),
            "workers remain available until their idle timeout"
        );
        assert!(
            line_diff_pool.expire(started + LINE_DIFF_POOL_IDLE),
            "workers expire exactly at their idle timeout"
        );
        assert!(line_diff_pool.active.is_none(), "expiry releases every worker");
        assert_eq!(
            root.paths,
            [PathChange {
                kind: ChangeKind::Added,
                group: ChangeGroup::Tree,
                source: None,
                path: "root".into(),
                lines: Some((1, 0)),
            }],
            "root commits are compared to the empty tree"
        );
        assert_eq!((root.parent, root.lines_added, root.lines_removed), (None, 1, 0));
        assert_eq!(root.diffs.len(), 1, "the original change is retained for file diffs");
        match prepare_file_diff_with_repository(&repository, &root.diffs[0], &root.paths[0])? {
            FileDiff::BuiltIn(diff) => {
                assert_eq!(diff.title, "A root");
                assert!(diff.lines.iter().any(|line| line == "+root"));
            }
            FileDiff::External(_) => unreachable!("isolated repositories have no external diff"),
            FileDiff::Pager { .. } => {
                unreachable!("isolated repositories have no pager")
            }
        }

        let external_repository = crate::test_repository::open_with(&fixture, ["diff.external=test --flag"])?;
        match prepare_file_diff_with_repository(&external_repository, &root.diffs[0], &root.paths[0])? {
            FileDiff::External(command) => assert!(
                command
                    .get_args()
                    .any(|arg| arg.to_string_lossy().contains("test --flag")),
                "the configured helper is prepared with shell semantics"
            ),
            FileDiff::BuiltIn(_) => unreachable!("configured external diffs take precedence"),
            FileDiff::Pager { .. } => unreachable!("configured external diffs take precedence"),
        }

        let pager_repository = crate::test_repository::open_with(&fixture, ["core.pager=delta --dark"])?;
        match prepare_file_diff_with_repository(&pager_repository, &root.diffs[0], &root.paths[0])? {
            FileDiff::Pager { command, diff } => {
                assert!(
                    command
                        .get_args()
                        .any(|arg| arg.to_string_lossy().contains("delta --dark")),
                    "the configured pager is prepared with shell semantics"
                );
                let mut patch = Vec::new();
                diff.write_to(&mut patch)?;
                assert!(patch.starts_with(b"--- /dev/null\n+++ b/root\n"));
                assert!(patch.ends_with(b"\n"), "pagers receive a complete final line");
            }
            FileDiff::BuiltIn(_) | FileDiff::External(_) => {
                unreachable!("configured pagers receive built-in diffs")
            }
        }

        for setting in ["core.pager=", "core.pager=cat"] {
            let repository = test_repository::open_with(&fixture, [setting])?;
            assert!(
                matches!(
                    prepare_file_diff_with_repository(&repository, &root.diffs[0], &root.paths[0])?,
                    FileDiff::BuiltIn(_)
                ),
                "disabled pagers retain the built-in viewer"
            );
        }

        let topic_id = repository.rev_parse_single("topic")?.detach();
        let topic_target = app::TreeDiffTarget::Commit {
            id: topic_id,
            parent: 0,
        };
        let topic = load_changes(&repository, topic_target, line_diff_pool)?;
        assert!(
            line_diff_pool.active.is_some(),
            "the next uncached diff recreates workers"
        );
        assert_eq!(
            topic.paths,
            [
                PathChange {
                    kind: ChangeKind::Added,
                    group: ChangeGroup::Tree,
                    source: None,
                    path: "topic".into(),
                    lines: Some((1, 0)),
                },
                PathChange {
                    kind: ChangeKind::Added,
                    group: ChangeGroup::Tree,
                    source: None,
                    path: "topic-extra".into(),
                    lines: Some((1, 0)),
                }
            ],
            "parallel line diffs retain tree-diff order and status"
        );
        assert_eq!((topic.lines_added, topic.lines_removed), (2, 0));
        let title: BString = format!("{} author topic", topic_id.to_hex_with_len(7)).into();
        let commit_diff = prepare_commit_diff_with_repository(&repository, topic_target, None, title.clone())?;
        assert!(commit_diff.external.is_empty());
        let FileDiff::BuiltIn(diff) = commit_diff.internal else {
            unreachable!("an isolated repository uses the built-in commit viewer")
        };
        assert_eq!(diff.title, title);
        let summary = diff
            .summary
            .as_ref()
            .expect("whole-commit diffs have a summary")
            .last()
            .expect("the aggregate follows path statistics")
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect::<String>();
        assert!(
            summary.contains("A 2 · +2"),
            "the raw-content diff pass supplies aggregate counts"
        );
        let topic_position = diff
            .lines
            .iter()
            .position(|line| line == "+++ b/topic")
            .expect("the first path is present");
        let extra_position = diff
            .lines
            .iter()
            .position(|line| line == "+++ b/topic-extra")
            .expect("the second path is present");
        assert!(
            topic_position < extra_position,
            "whole-commit patches retain tree-diff order"
        );
        let summary_rows = diff.summary.as_ref().expect("commit diffs have a summary").len() + 1;
        for header in [topic_position, extra_position] {
            assert_eq!(
                DiffView::Patch(&diff).sticky_header_index(summary_rows + header + 1),
                Some(summary_rows + header),
                "aggregated patches freeze each file's own header after the summary"
            );
        }
        let base = repository.rev_parse_single("v1^{}")?.detach();
        let branch_target = app::TreeDiffTarget::Branch { base, tip: topic_id };
        let branch = load_changes(&repository, branch_target, line_diff_pool)?;
        assert_eq!(branch.range, Some(app::ComparedRange { base, tip: topic_id }));
        assert_eq!(
            branch
                .paths
                .iter()
                .map(|change| change.path.as_bstr())
                .collect::<Vec<_>>(),
            ["main", "topic", "topic-extra"],
            "branch diffs compare the boundary tree directly to its unique leaf"
        );
        let branch_diff =
            prepare_commit_diff_with_repository(&repository, branch_target, Some(&branch), "branch".into())?;
        let FileDiff::BuiltIn(branch_diff) = branch_diff.internal else {
            unreachable!("an isolated repository uses the built-in branch viewer")
        };
        assert!(
            branch_diff
                .summary
                .expect("branch diffs have a summary")
                .last()
                .expect("the branch aggregate follows path statistics")
                .to_string()
                .contains(&format!("{}..{}", base.to_hex_with_len(7), topic_id.to_hex_with_len(7))),
            "the whole-diff viewer identifies the compared range"
        );
        let empty =
            prepare_commit_diff_with_repository(&repository, topic_target, Some(&Changes::default()), title.clone())?;
        let FileDiff::BuiltIn(empty) = empty.internal else {
            unreachable!("empty commits retain the built-in viewer")
        };
        assert!(empty.lines.is_empty(), "an empty commit opens an empty patch");
        assert!(
            empty
                .summary
                .expect("empty commits have a summary")
                .iter()
                .flat_map(|line| &line.spans)
                .any(|span| span.content.contains("No changes")),
            "empty commits explain the absent patch"
        );

        let pager_diff =
            prepare_commit_diff_with_repository(&pager_repository, topic_target, Some(&topic), title.clone())?;
        assert!(pager_diff.external.is_empty());
        let FileDiff::Pager { diff, .. } = pager_diff.internal else {
            unreachable!("one configured pager receives the aggregate commit patch")
        };
        let mut streamed = Vec::new();
        diff.write_to(&mut streamed)?;
        assert!(
            streamed.starts_with(
                format!("{title}\n topic       | 1 + +1\n topic-extra | 1 + +1\nroot · A 2 · +2 \n\n").as_bytes()
            ),
            "the pager receives path statistics and the aggregate before the patch"
        );
        let external_diff =
            prepare_commit_diff_with_repository(&external_repository, topic_target, Some(&topic), title.clone())?;
        assert_eq!(
            external_diff.external.len(),
            2,
            "external diff commands remain per-path"
        );
        let FileDiff::BuiltIn(summary) = external_diff.internal else {
            unreachable!("an all-external commit still shows its summary")
        };
        assert!(
            summary.lines.is_empty(),
            "external patches aren't duplicated internally"
        );

        let merge = repository.rev_parse_single("main")?.detach();
        let first_parent_target = app::TreeDiffTarget::Commit { id: merge, parent: 0 };
        let first_parent = load_changes(&repository, first_parent_target, line_diff_pool)?;
        assert_eq!(
            first_parent.parent,
            Some(ComparedParent {
                index: 0,
                total: 2,
                id: repository.rev_parse_single("main^1")?.detach(),
            })
        );
        assert_eq!(
            first_parent.paths,
            [PathChange {
                kind: ChangeKind::Added,
                group: ChangeGroup::Tree,
                source: None,
                path: "merged".into(),
                lines: Some((1, 0)),
            }],
            "the default merge diff compares the result to its first parent"
        );

        let second_parent_target = app::TreeDiffTarget::Commit { id: merge, parent: 1 };
        let second_parent = load_changes(&repository, second_parent_target, line_diff_pool)?;
        assert_eq!(
            second_parent.parent,
            Some(ComparedParent {
                index: 1,
                total: 2,
                id: repository.rev_parse_single("main^2")?.detach(),
            })
        );
        assert_eq!(
            second_parent.paths,
            [PathChange {
                kind: ChangeKind::Added,
                group: ChangeGroup::Tree,
                source: None,
                path: "main".into(),
                lines: Some((1, 0)),
            }],
            "later parents can be selected independently"
        );
        let second_parent_diff = prepare_commit_diff_with_repository(
            &repository,
            second_parent_target,
            Some(&second_parent),
            "merge title".into(),
        )?;
        let FileDiff::BuiltIn(diff) = second_parent_diff.internal else {
            unreachable!("an isolated repository uses the built-in commit viewer")
        };
        assert!(
            diff.summary
                .expect("merge diff has a summary")
                .iter()
                .flat_map(|line| &line.spans)
                .any(|span| span.content.contains("vs parent 2/2")),
            "the commit viewer identifies the selected merge parent"
        );
        assert_eq!(
            load_changes(
                &repository,
                app::TreeDiffTarget::Commit { id: merge, parent: 2 },
                line_diff_pool,
            )?
            .parent,
            first_parent.parent,
            "parent selection wraps around"
        );
        sync_line_diff_pool(&mut line_diff_pool_slot, false, &fixture, false, 2);
        assert!(
            line_diff_pool_slot.is_none(),
            "hiding changes immediately releases the pool"
        );
        Ok(())
    }

    #[test]
    fn configures_a_common_repository_as_bare_for_tree_changes() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_read_only("history.sh")?;
        let git_dir = test_repository::open(&fixture)?.git_dir().to_owned();
        let repository = open_repository(&git_dir, true, false)?;

        assert_eq!(
            repository.config_snapshot().boolean("core.bare"),
            Some(true),
            "repository configuration suppresses worktree operations"
        );
        let mut line_diff_pool = LineDiffPool::new(&git_dir, true, 1);
        let root = repository.rev_parse_single("v1^{}")?.detach();
        assert_eq!(
            load_changes(
                &repository,
                app::TreeDiffTarget::Commit { id: root, parent: 0 },
                &mut line_diff_pool,
            )?
            .paths
            .len(),
            1,
            "tree changes remain available without a worktree"
        );
        Ok(())
    }

    #[test]
    fn detects_a_removed_per_worktree_repository_even_if_the_current_directory_resolves() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_read_only("history.sh")?;
        assert!(
            std::env::current_dir().is_ok(),
            "the process directory remains available"
        );
        let missing = fixture.join("missing-worktree-git-dir");
        assert!(worktree_repository_is_gone(&missing, &fixture));
        let Err(err) = recover_common_repository(&missing) else {
            panic!("a missing common repository cannot be recovered")
        };
        assert!(
            format!("{err:#}").contains("could not change directory to common repository"),
            "recovery failures retain actionable context"
        );
        Ok(())
    }

    #[test]
    fn normalizes_a_common_directory_through_a_missing_per_worktree_directory() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_read_only("history.sh")?;
        let git_dir = test_repository::open(&fixture)?.git_dir().to_owned();
        let indirect = git_dir.join("worktrees/missing/../..");
        assert!(
            !git_dir.join("worktrees/missing").exists(),
            "the intermediate path is absent"
        );
        assert_eq!(normalize_common_dir(indirect)?, git_dir);
        Ok(())
    }

    #[test]
    fn startup_validation_returns_only_detached_hidden_revision_data() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("history.sh")?;
        let repository = test_repository::open(fixture.path())?;
        let mut git_dir = repository.git_dir().to_owned();
        let common_dir = repository.common_dir().to_owned();
        drop(repository);

        for auto_hide in [false, true] {
            let (hide, unavailable) = validate_hidden_revisions(&mut git_dir, &common_dir, &[], auto_hide)?;
            assert!(
                hide.is_empty(),
                "a stale remote HEAD does not offer a hidden-history filter"
            );
            assert!(unavailable.is_empty(), "missing defaults are silently ignored");
            assert!(
                validate_hidden_revisions(&mut git_dir, &common_dir, &[OsString::from("missing")], auto_hide).is_err(),
                "invalid explicit filters fail when no other exclusion resolves"
            );
        }
        for args in [
            ["config", "remote.origin.url", "."],
            ["config", "remote.origin.fetch", "+refs/heads/*:refs/remotes/origin/*"],
            ["symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/main"],
        ] {
            let output = gix_testtools::git_command(fixture.path()).args(args).output()?;
            assert!(
                output.status.success(),
                "git {args:?} configures the integration branch: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }

        for auto_hide in [false, true] {
            let (hide, unavailable) = validate_hidden_revisions(&mut git_dir, &common_dir, &[], auto_hide)?;
            assert_eq!(
                hide,
                [OsString::from("refs/heads/main")],
                "the same integration branch is available for startup hiding and the history toggle"
            );
            assert!(unavailable.is_empty(), "the inferred local branch resolves");
        }

        let (hide, unavailable) =
            validate_hidden_revisions(&mut git_dir, &common_dir, &[OsString::from("topic")], false)?;
        assert_eq!(
            hide,
            [OsString::from("topic")],
            "explicit filters alone are not broadened"
        );
        assert!(unavailable.is_empty(), "the explicit branch resolves");
        assert!(
            validate_hidden_revisions(&mut git_dir, &common_dir, &[OsString::from("missing")], false).is_err(),
            "without auto-hide, inference does not mask an invalid explicit filter"
        );

        let (hide, unavailable) =
            validate_hidden_revisions(&mut git_dir, &common_dir, &[OsString::from("topic")], true)?;
        assert_eq!(
            hide,
            [OsString::from("topic"), OsString::from("refs/heads/main")],
            "auto-hide adds inferred defaults to explicit exclusions"
        );
        assert!(unavailable.is_empty(), "both exclusions resolve");

        let (hide, unavailable) =
            validate_hidden_revisions(&mut git_dir, &common_dir, &[OsString::from("missing")], true)?;
        assert_eq!(
            hide,
            [OsString::from("refs/heads/main")],
            "valid inferred exclusions remain usable"
        );
        assert_eq!(
            unavailable.len(),
            1,
            "the invalid explicit exclusion produces a warning"
        );
        assert_eq!(
            unavailable[0].0,
            OsString::from("missing"),
            "the warning identifies the invalid explicit exclusion"
        );
        Ok(())
    }

    #[test]
    fn ref_tree_refresh_loads_remote_branches_without_expanding_history() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("history.sh")?;
        let repository = test_repository::open(fixture.path())?;
        let topic_commit_id = repository.rev_parse_single("topic")?.detach();
        let blob_id = repository.write_blob(b"not a commit")?.detach();
        repository.reference(
            "refs/remotes/origin/non-commit",
            blob_id,
            gix::refs::transaction::PreviousValue::MustNotExist,
            "test optional non-commit remote reference",
        )?;
        let authors = gix::parallel::OwnShared::new(gix::parallel::Mutable::new(Authors::default()));
        let hidden = vec![OsString::from("merged")];
        let mut graph = HistoryGraph::default();
        let history = graph.refresh(&repository, &[], &hidden, false, &HashSet::new(), &authors)?;
        let expected_refs = history.refs;
        let expected_scope: HashSet<_> = graph.edit_commit_ids().into_iter().collect();
        let mut app = App::new(20);
        let rows = app
            .start_refresh(
                history.commits,
                &expected_refs.view_tips,
                &expected_refs.hidden_tips,
                false,
            )
            .ok_or_raise(|| gix::error::message("initial history needs lanes"))?;
        let (rows, lanes, elapsed) = app::compute_lanes(rows);
        app.finish_lane_computation(rows, lanes, elapsed);
        let expected_rows: Vec<_> = app.rows.iter().map(|row| row.id).collect();
        let mut tree = ref_tree::Tree::default();
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 20))?;

        for (step, (kind, include_remote_refs)) in [
            (RefreshKind::History, false),
            (RefreshKind::RefTree { enter: true }, true),
            (RefreshKind::History, true),
            (RefreshKind::History, false),
        ]
        .into_iter()
        .enumerate()
        {
            let mut commit = repository.find_commit(topic_commit_id)?.decode()?.into_owned()?;
            commit.parents = vec![topic_commit_id].into();
            commit.message = format!("remote commit {step}").into();
            let remote_commit_id = repository.write_object(&commit)?.detach();
            for name in ["refs/remotes/origin/topic", "refs/remotes/upstream/topic"] {
                repository.reference(
                    name,
                    remote_commit_id,
                    gix::refs::transaction::PreviousValue::Any,
                    "test remote reference refresh",
                )?;
            }
            let HistoryRefreshResult {
                graph: refreshed_graph,
                result,
                ..
            } = start_history_refresh(
                repository.git_dir().to_owned(),
                false,
                Vec::new(),
                hidden.clone(),
                include_remote_refs,
                HashSet::new(),
                authors.clone(),
                graph,
                kind,
            )
            .recv_timeout(Duration::from_secs(5))?;
            graph = refreshed_graph;
            let history = result?.history;
            assert_eq!(
                graph.index(remote_commit_id).is_some(),
                include_remote_refs,
                "only ref-tree entry and active ref-tree refreshes load remote-only history"
            );
            assert!(graph.index(blob_id).is_none(), "non-commit remote targets are ignored");
            assert_eq!(history.refs, expected_refs, "remote refs do not become history tips");
            assert_eq!(
                graph.edit_commit_ids().into_iter().collect::<HashSet<_>>(),
                expected_scope,
                "remote-only commits never expand the edit scope"
            );
            tree.rebuild(&graph, &history.refs, &history.decorations);
            terminal.draw(|frame| tree.draw(frame, frame.area(), Some(&graph), &mut App::new(10)))?;
            let screen: String = terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(ratatui::buffer::Cell::symbol)
                .collect();
            for label in ["origin/topic", "upstream/topic"] {
                assert_eq!(
                    screen.contains(label),
                    include_remote_refs,
                    "the ref-tree renders each remote label at its freshly loaded tip"
                );
            }
            let rows = app
                .start_refresh(
                    history.commits,
                    &history.refs.view_tips,
                    &history.refs.hidden_tips,
                    false,
                )
                .ok_or_raise(|| gix::error::message("refreshed history needs lanes"))?;
            let (rows, lanes, elapsed) = app::compute_lanes(rows);
            app.finish_lane_computation(rows, lanes, elapsed);
            assert_eq!(
                app.rows.iter().map(|row| row.id).collect::<Vec<_>>(),
                expected_rows,
                "returning to history preserves its rows and hidden boundaries"
            );
        }
        Ok(())
    }

    #[test]
    fn recovers_from_partially_removed_worktree_administration() -> gix_testtools::Result {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let previous_dir = std::env::current_dir()?;
        let fixture = gix_testtools::scripted_fixture_writable("history.sh")?;
        let common_dir = test_repository::open(fixture.path())?.git_dir().canonicalize()?;
        let common_head = std::fs::read(common_dir.join("HEAD"))?;
        let common_index = std::fs::read(common_dir.join("index"))?;
        for removed in ["HEAD", "commondir", "gitdir"] {
            let worktree = fixture.path().join(format!("removed-{removed}"));
            let output = gix_testtools::git_command(fixture.path())
                .args(["worktree", "add", "--detach"])
                .arg(&worktree)
                .output()?;
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
            let mut repository_path = test_repository::open(&worktree)?.git_dir().to_owned();
            std::env::set_current_dir(&worktree)?;
            let mut bare = false;
            let cwd = std::env::current_dir()?;
            assert!(
                recover_event_loop_repository(&mut repository_path, &common_dir, &mut bare, Some(&cwd))?.is_none(),
                "an intact linked worktree stays active"
            );

            std::fs::remove_file(repository_path.join(removed))?;
            assert!(repository_path.is_dir(), "the administration directory still exists");
            assert!(std::env::current_dir().is_ok(), "the checkout still exists");
            assert!(
                open_fill_repository(&repository_path, false).is_err(),
                "{removed} is needed to reopen the repository"
            );

            let recovered = recover_event_loop_repository(&mut repository_path, &common_dir, &mut bare, Some(&cwd))?
                .expect("partial removal must recover before the next view load");
            assert!(
                bare && recovered.workdir().is_none(),
                "recovery after removing {removed} never adopts the main worktree: bare={bare}, workdir={:?}, core.bare={:?}",
                recovered.workdir(),
                recovered.config_snapshot().boolean("core.bare")
            );
            assert_eq!(
                repository_path, common_dir,
                "later opens use the surviving common repository"
            );
            assert_eq!(
                std::env::current_dir()?,
                common_dir,
                "CWD leaves the disappearing checkout"
            );
            assert!(
                !history::snapshot(&recovered, &[], &[], false)?.view_tips.is_empty(),
                "history remains available"
            );
        }
        assert_eq!(
            std::fs::read(common_dir.join("HEAD"))?,
            common_head,
            "recovery preserves the main worktree HEAD"
        );
        assert_eq!(
            std::fs::read(common_dir.join("index"))?,
            common_index,
            "recovery preserves the main worktree index"
        );
        std::env::set_current_dir(previous_dir)?;
        Ok(())
    }

    #[test]
    fn retries_view_and_worker_errors_after_worktree_removal() -> gix_testtools::Result {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let previous_dir = std::env::current_dir()?;
        let fixture = gix_testtools::scripted_fixture_writable("history.sh")?;
        let common_dir = test_repository::open(fixture.path())?.git_dir().canonicalize()?;
        let worktree = fixture.path().join("removed");
        let output = gix_testtools::git_command(fixture.path())
            .args(["worktree", "add", "--detach"])
            .arg(&worktree)
            .output()?;
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let repository = test_repository::open(&worktree)?;
        let mut repository_path = repository.git_dir().to_owned();
        std::env::set_current_dir(&worktree)?;
        let authors = gix::parallel::OwnShared::new(gix::parallel::Mutable::new(Authors::default()));
        let mut graph = HistoryGraph::default();
        let expected = graph
            .refresh(&repository, &[], &[], false, &Default::default(), &authors)?
            .refs
            .view_tips;
        let invalid_revision = [OsString::from("does-not-exist")];
        assert!(
            retry_after_worktree_removal(
                history::snapshot(&repository, &invalid_revision, &[], false),
                &repository_path,
                &common_dir,
                false,
                false
            )
            .is_err(),
            "ordinary repository errors still propagate"
        );

        std::fs::remove_file(repository_path.join("HEAD"))?;
        assert!(
            retry_after_worktree_removal(
                open_fill_repository(&repository_path, false),
                &repository_path,
                &common_dir,
                false,
                false
            )?
            .is_none(),
            "a render interrupted after the boundary retries"
        );
        assert!(
            retry_after_worktree_removal(
                history::snapshot(&repository, &[], &[], false),
                &repository_path,
                &common_dir,
                false,
                false
            )?
            .is_none(),
            "a snapshot interrupted after opening retries"
        );
        let (_, initial) = start_history(repository.into_sync(), &[], &[], false, authors.clone());
        let refresh = start_history_refresh(
            repository_path.clone(),
            false,
            Vec::new(),
            Vec::new(),
            false,
            Default::default(),
            authors.clone(),
            graph,
            RefreshKind::History,
        );
        let initial_result = initial.recv_timeout(Duration::from_secs(5))?;
        let HistoryRefreshResult {
            bare: requested_bare,
            graph,
            result,
            ..
        } = refresh.recv_timeout(Duration::from_secs(5))?;
        assert!(
            initial_result.is_err() && result.is_err(),
            "both workers observed the incomplete repository"
        );

        let mut bare = false;
        let recovered = recover_event_loop_repository(
            &mut repository_path,
            &common_dir,
            &mut bare,
            Some(&std::env::current_dir()?),
        )?
        .expect("the boundary recovers before queued results are consumed");
        assert!(
            retry_after_worktree_removal(initial_result, &repository_path, &common_dir, false, bare)?.is_none(),
            "late initial-history errors also retry"
        );
        assert!(
            retry_after_worktree_removal(result, &repository_path, &common_dir, requested_bare, bare)?.is_none(),
            "late refresh errors retry even though the current repository is intact"
        );
        assert!(
            retry_after_worktree_removal(
                history::snapshot(&recovered, &invalid_revision, &[], false),
                &repository_path,
                &common_dir,
                true,
                true
            )
            .is_err(),
            "errors from the surviving repository are never swallowed"
        );
        drop(recovered);

        let refreshed = start_history_refresh(
            repository_path,
            bare,
            Vec::new(),
            Vec::new(),
            false,
            Default::default(),
            authors,
            graph,
            RefreshKind::History,
        )
        .recv_timeout(Duration::from_secs(5))?
        .result?;
        assert_eq!(
            refreshed.history.refs.view_tips, expected,
            "the returned graph can refresh the surviving history"
        );
        std::env::set_current_dir(previous_dir)?;
        Ok(())
    }

    #[test]
    fn opens_the_common_repository_when_the_initial_worktree_is_already_gone() -> gix_testtools::Result {
        const COMMON_DIR: &str = "GIX_TIX_TEST_REMOVED_WORKTREE_COMMON_DIR";
        if let Some(git_dir) = std::env::var_os(COMMON_DIR).map(PathBuf::from) {
            let mut stale_git_dir = git_dir.join("worktrees/deleted");
            let (repository, recovered) = open_history_repository(&mut stale_git_dir, &git_dir)?;

            assert!(
                recovered,
                "a missing per-worktree repository uses the common repository"
            );
            assert_eq!(stale_git_dir, git_dir, "future opens use the surviving repository");
            assert_eq!(
                repository.config_snapshot().boolean("core.bare"),
                Some(true),
                "recovery configures the common repository as bare"
            );

            let mut stale_git_dir = git_dir.join("worktrees/deleted-during-event-loop");
            let mut bare = false;
            assert!(
                recover_event_loop_repository(
                    &mut stale_git_dir,
                    &git_dir,
                    &mut bare,
                    Some(&std::env::current_dir()?)
                )?
                .is_some(),
                "the event-loop boundary recovers before its next action"
            );
            assert_eq!(
                stale_git_dir, git_dir,
                "future event-loop opens use the common repository"
            );
            assert!(bare, "future event-loop opens treat the common repository as bare");
            return Ok(());
        }

        let fixture = gix_testtools::scripted_fixture_read_only("history.sh")?;
        let git_dir = test_repository::open(&fixture)?.git_dir().canonicalize()?;
        let mut command = Command::new(std::env::current_exe()?);
        let status = gix_testtools::configure_git_environment(&mut command, &git_dir)
            .current_dir(&git_dir)
            .env(COMMON_DIR, &git_dir)
            .args([
                "--exact",
                "tests::opens_the_common_repository_when_the_initial_worktree_is_already_gone",
            ])
            .status()?;
        assert!(status.success(), "the isolated recovery process completes successfully");
        Ok(())
    }

    #[test]
    fn file_diffs_count_only_validated_text() -> gix_testtools::TestResult {
        let (fixture, ()) = gix_testtools::scripted_fixture_read_only_with_post("history.sh", 1, |fixture| {
            if let gix_testtools::FixtureState::Uninitialized(path) = fixture {
                // Keep empty, binary, and missing paths distinct, with an optional per-path external driver.
                std::fs::write(path.join(".gitattributes"), "* diff=validated\n")?;
                std::fs::write(
                    path.join("text"),
                    "root
added
",
                )?;
                std::fs::write(path.join("empty"), b"")?;
                std::fs::write(path.join("binary"), b"\0binary\n")?;
            }
            Ok(())
        })?;
        for external in [
            None,
            Some("diff.external=test --flag"),
            Some("diff.validated.command=test --flag"),
        ] {
            let repository = crate::test_repository::open_with(&fixture, external)?;
            let root_blob_id = repository.rev_parse_single("HEAD:root")?.detach();
            let (mut tree_cache, mut worktree_cache) = line_diff_state(&repository)?;
            for (old_path, new_path, kind, counts, patch_line) in [
                (None, Some("text"), ChangeKind::Added, Some((2, 0)), Some("+added")),
                (Some("deleted"), None, ChangeKind::Deleted, Some((0, 1)), Some("-root")),
                (
                    Some("text"),
                    Some("text"),
                    ChangeKind::Modified,
                    Some((1, 0)),
                    Some("+added"),
                ),
                (None, Some("empty"), ChangeKind::Added, Some((0, 0)), None),
                (None, Some("binary"), ChangeKind::Added, None, None),
                (None, Some("missing"), ChangeKind::Added, None, None),
            ] {
                let name = new_path.or(old_path).expect("each case has a resource path");
                let change = FileChange::Worktree {
                    old: old_path.map(|path| DiffResource {
                        id: root_blob_id,
                        mode: gix::objs::tree::EntryKind::Blob.into(),
                        path: path.into(),
                    }),
                    new: new_path.map(|path| DiffResource {
                        id: repository.object_hash().null(),
                        mode: gix::objs::tree::EntryKind::Blob.into(),
                        path: path.into(),
                    }),
                };
                let path = PathChange {
                    kind,
                    group: ChangeGroup::Unstaged,
                    source: None,
                    path: name.into(),
                    lines: None,
                };
                assert_eq!(
                    line_counts_for_change(&repository, &change, &mut tree_cache, worktree_cache.as_mut())?,
                    counts,
                    "only existing text contributes line counts for {name} with {external:?}"
                );
                let prepared = prepare_file_diff_content(&repository, &change, &path);
                if name == "missing" {
                    let err = prepared.err().expect("neither side exists, so no patch can be opened");
                    assert!(
                        err.to_string()
                            .contains("refresh the changes and select an existing file"),
                        "a stale path produces actionable feedback instead of an empty patch or external command"
                    );
                    continue;
                }
                match prepared? {
                    PreparedFileDiff::External(_) => {
                        assert!(external.is_some(), "external commands require configuration");
                        assert!(counts.is_some(), "binary input must not launch an external command");
                    }
                    PreparedFileDiff::BuiltIn(diff) => {
                        if name == "binary" {
                            assert!(
                                diff.lines.iter().any(|line| line == "Binary files differ"),
                                "binary input is reported without text tokenization"
                            );
                        } else {
                            assert!(
                                external.is_none(),
                                "configured external commands take precedence for text"
                            );
                            if let Some(line) = patch_line {
                                assert!(
                                    diff.lines.iter().any(|actual| actual == line),
                                    "the patch contains {line}"
                                );
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn worktree_changes_put_conflicts_before_staged_and_unstaged_paths() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("history.sh")?;
        let path = fixture.path();
        let git = |args: &[&str]| -> std::io::Result<std::process::ExitStatus> {
            gix_testtools::git_command(path)
                .args(["-c", "commit.gpgsign=false"])
                .args(args)
                .status()
        };

        assert!(git(&["switch", "-q", "-c", "conflict-other"])?.success());
        std::fs::write(path.join("root"), "other\n")?;
        std::fs::write(path.join("main"), "other\n")?;
        assert!(git(&["commit", "-qam", "other"])?.success());
        assert!(git(&["switch", "-q", "main"])?.success());
        std::fs::write(path.join("root"), "ours\n")?;
        std::fs::write(path.join("main"), "ours\n")?;
        assert!(git(&["commit", "-qam", "ours"])?.success());
        assert!(
            !git(&["merge", "--no-edit", "conflict-other"])?.success(),
            "the fixture deliberately leaves two unresolved paths"
        );

        std::fs::write(path.join("staged"), "staged\n")?;
        std::fs::write(path.join("both"), "index\n")?;
        assert!(git(&["add", "staged", "both"])?.success());
        std::fs::write(path.join("both"), "index\nworktree\n")?;
        std::fs::write(path.join("untracked"), "untracked\n")?;
        std::fs::write(path.join(".git/info/exclude"), "ignored\n")?;
        std::fs::write(path.join("ignored"), "ignored\n")?;

        let repository = test_repository::open(path)?;
        let mut line_diff_pool = LineDiffPool::new(path, false, 2);
        let changes = load_worktree_changes(&repository, &mut line_diff_pool)?;
        let rows: Vec<_> = changes
            .paths
            .iter()
            .map(|change| (change.group, change.kind, change.path.to_string()))
            .collect();
        assert_eq!(
            rows,
            [
                (ChangeGroup::Unstaged, ChangeKind::Unmerged, "main".into()),
                (ChangeGroup::Unstaged, ChangeKind::Unmerged, "root".into()),
                (ChangeGroup::Staged, ChangeKind::Added, "both".into()),
                (ChangeGroup::Staged, ChangeKind::Added, "staged".into()),
                (ChangeGroup::Unstaged, ChangeKind::Added, ".mailmap".into()),
                (ChangeGroup::Unstaged, ChangeKind::Modified, "both".into()),
                (ChangeGroup::Unstaged, ChangeKind::Added, "untracked".into()),
            ],
            "conflicts precede staged and unstaged paths, with raw-path sorting within each group and ignored files excluded"
        );
        assert!(changes.lines_added > 0, "available file diffs contribute line counts");
        assert!(
            changes.has_tracked_changes,
            "staged and tracked worktree changes are classified once"
        );
        for (path, diff) in changes.paths.iter().zip(&changes.diffs) {
            if path.kind != ChangeKind::Unmerged {
                prepare_file_diff_with_repository(&repository, diff, path)
                    .or_raise(|| message!("{} should produce a staged or worktree diff", path.path))?;
            }
        }
        let conflict = changes
            .paths
            .iter()
            .position(|change| change.kind == ChangeKind::Unmerged)
            .expect("the conflict is visible");
        assert!(
            prepare_file_diff_with_repository(&repository, &changes.diffs[conflict], &changes.paths[conflict])
                .err()
                .expect("conflicts cannot produce a single file diff")
                .to_string()
                .contains("no single file diff"),
            "opening an unresolved path produces actionable feedback"
        );
        let project = repository.monitor(Default::default())?;
        let mut monitor = project.worktree_status(&repository, Default::default())?;
        let mut cached = refresh_worktree_changes(&repository, &mut monitor, None, &mut line_diff_pool)?;
        assert_eq!(
            cached, changes,
            "monitored status preserves conflict ordering and keeps each diff with its path"
        );
        std::fs::write(path.join("another"), "untracked\n")?;
        update_monitored_changes(
            &repository,
            &mut monitor,
            &mut cached,
            &gix::notify::Changes::worktree_paths(["another"]),
            &mut line_diff_pool,
        )?;
        assert_eq!(
            cached,
            load_worktree_changes(&repository, &mut line_diff_pool)?,
            "an incremental update keeps conflicts above staged and unstaged files"
        );
        Ok(())
    }

    fn update_monitored_changes(
        repository: &gix::Repository,
        monitor: &mut gix::status::WorktreeStatusHandle,
        cached: &mut Changes,
        changes: &gix::notify::Changes,
        pool: &mut LineDiffPool,
    ) -> Result<()> {
        monitor.invalidate_changes(changes);
        *cached = refresh_worktree_changes(repository, monitor, Some(cached), pool)?;
        Ok(())
    }

    #[test]
    fn worktree_changes_collapse_untracked_directories_like_git() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("create_commit.sh")?;
        let path = fixture.path();
        std::fs::create_dir_all(path.join("target/debug/deps"))?;
        for index in 0..128 {
            std::fs::write(
                path.join(format!("target/debug/deps/artifact-{index}")),
                "build output\n",
            )?;
        }
        std::fs::write(path.join(".git/info/exclude"), "*.cache\n")?;
        std::fs::write(path.join("target/keep.cache"), "ignored\n")?;
        let repository = test_repository::open(path)?;
        let mut pool = LineDiffPool::new(path, false, 2);
        let project = repository.monitor(Default::default())?;
        let mut monitor = project.worktree_status(&repository, Default::default())?;
        let mut cached = refresh_worktree_changes(&repository, &mut monitor, None, &mut pool)?;
        let git_status = gix_testtools::git_command(path)
            .args(["status", "--porcelain=v1", "-z", "--untracked-files=normal"])
            .output()?;
        assert!(
            git_status.status.success(),
            "Git supplies the reference untracked listing"
        );
        let expected: Vec<BString> = git_status
            .stdout
            .split(|byte| *byte == 0)
            .filter_map(|entry| entry.strip_prefix(b"?? ").map(BString::from))
            .collect();
        let actual: Vec<_> = cached
            .paths
            .iter()
            .filter(|change| change.group == ChangeGroup::Unstaged && change.kind == ChangeKind::Added)
            .map(|change| change.path.clone())
            .collect();
        assert_eq!(
            actual, expected,
            "untracked directories occupy the same single row as in Git"
        );
        let directory = cached
            .paths
            .iter()
            .position(|change| change.path == "target/")
            .expect("the build directory is visible");
        assert_eq!(
            cached.paths[directory].lines, None,
            "directory contents are not line-diffed"
        );
        assert!(
            matches!(cached.diffs[directory], FileChange::Unavailable(_)),
            "a directory is not opened as an individual file diff"
        );
        let whole = load_worktree_diff_changes(&repository)?;
        assert_eq!(
            whole
                .paths
                .iter()
                .filter(|change| change.path.starts_with(b"target/"))
                .count(),
            128,
            "the whole worktree diff expands an untracked directory and excludes ignored paths"
        );

        for present in [true, false, true] {
            let file = path.join("target/debug/deps/new-artifact");
            if present {
                std::fs::create_dir_all(path.join("target/debug/deps"))?;
                std::fs::write(file, "new output\n")?;
            } else {
                std::fs::remove_dir_all(path.join("target/debug"))?;
            }
            update_monitored_changes(
                &repository,
                &mut monitor,
                &mut cached,
                &gix::notify::Changes::worktree_paths(["target/debug/deps/new-artifact"]),
                &mut pool,
            )?;
            assert_eq!(
                cached,
                load_worktree_changes(&repository, &mut pool)?,
                "child events preserve directory collapsing and remove directories with only ignored contents"
            );
        }
        Ok(())
    }

    #[test]
    fn incremental_worktree_status_preserves_nested_directory_ignores() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("history.sh")?;
        let path = fixture.path();
        test_repository::disable_autocrlf(path)?;
        // A broad exception cannot re-include output beneath an ignored build tree.
        std::fs::write(path.join(".gitignore"), "!out/\n")?;
        std::fs::create_dir_all(path.join("timesheets/gitime/gt-core/fuzz/target/debug/out"))?;
        std::fs::write(path.join("timesheets/gitime/.gitignore"), "/gt-core/fuzz/target/\n")?;
        std::fs::write(path.join("timesheets/gitime/gt-core/fuzz/Cargo.toml"), "tracked\n")?;
        std::fs::write(path.join("timesheets/tracked"), "before\n")?;
        std::fs::write(
            path.join("timesheets/gitime/gt-core/fuzz/target/debug/out/artifact"),
            "ignored build output\n",
        )?;
        let status = gix_testtools::git_command(path).args(["add", "timesheets"]).status()?;
        assert!(status.success(), "Git tracks the project and its ignore rule");

        let repository = test_repository::open(path)?;
        let mut pool = LineDiffPool::new(path, false, 2);
        let project = repository.monitor(Default::default())?;
        let mut monitor = project.worktree_status(&repository, Default::default())?;
        let mut cached = refresh_worktree_changes(&repository, &mut monitor, None, &mut pool)?;
        std::fs::write(path.join("timesheets/tracked"), "after\n")?;
        std::fs::write(path.join("timesheets/untracked"), "new\n")?;
        let expected = load_worktree_changes(&repository, &mut pool)?;
        assert!(
            expected.paths.iter().all(|change| !change.path.contains_str("target/")),
            "a full refresh excludes the ignored build tree"
        );

        for relative in [
            "timesheets/untracked",
            "timesheets",
            "timesheets/gitime/gt-core/fuzz/target",
            "timesheets/tracked",
        ] {
            update_monitored_changes(
                &repository,
                &mut monitor,
                &mut cached,
                &gix::notify::Changes::worktree_paths([relative]),
                &mut pool,
            )?;
            assert_eq!(cached, expected, "the event at {relative} preserves nested ignores");
        }
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn incremental_worktree_status_does_not_write_to_the_worktree() -> gix_error::TestResult {
        let (root, ()) = gix_testtools::scripted_fixture_read_only_with_post("history.sh", 2, |state| {
            if let gix_testtools::FixtureState::Uninitialized(path) = state {
                std::fs::File::open(path)?.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1_000_000_000))?;
            }
            Ok(())
        })?;
        let repo = test_repository::open(&root)?;
        let options = repo
            .open_options()
            .clone_without_trust()
            .filter_config_section(|_| false);
        let repo = gix::open_opts(&root, options)?;
        let mut pool = LineDiffPool::new(&root, false, 1);
        let project = repo.monitor(Default::default())?;
        let mut monitor = project.worktree_status(&repo, Default::default())?;
        let cached = refresh_worktree_changes(&repo, &mut monitor, None, &mut pool)?;
        monitor.invalidate_changes(&gix::notify::Changes::worktree_paths(["main"]));
        let before = std::fs::metadata(&root)?.modified()?;
        let update = monitor.refresh(&repo, || false)?;
        assert!(
            matches!(update.coverage().unstaged(), Some(gix::notify::Scope::Paths(paths)) if paths.iter().any(|path| path.path == "main")),
            "the fixture exercises scoped status"
        );
        monitored_worktree_changes(&repo, &update, Some(&cached), &mut pool)?;
        assert_eq!(
            std::fs::metadata(&root)?.modified()?,
            before,
            "refreshing the changes pane must not create temporary entries that invalidate the monitor"
        );
        Ok(())
    }

    #[test]
    fn worktree_status_keeps_readable_changes_alongside_entry_errors() -> TestResult {
        let root = gix_testtools::scripted_fixture_read_only("worktree-status-entry-error.sh")?;
        let repository = test_repository::open(&root)?;
        let mut pool = LineDiffPool::new(&root, false, 1);
        let project = repository.monitor(Default::default())?;
        let mut monitor = project.worktree_status(&repository, Default::default())?;
        let mut changes = refresh_worktree_changes(&repository, &mut monitor, None, &mut pool)?;
        assert_eq!(
            changes,
            load_worktree_changes(&repository, &mut pool)?,
            "monitored and unmonitored status show the same rows and warnings"
        );
        assert_eq!(changes.paths.len(), 1);
        assert_eq!(changes.paths[0].path, "sibling", "the readable sibling remains visible");
        assert_eq!(changes.status_errors.len(), 1);
        let (_, warning) = changes.status_errors.first().expect("one entry failed");
        assert!(
            warning.contains("bad") && warning.contains("missing"),
            "the warning names the path and filter"
        );
        assert!(
            load_worktree_changes_without_lines(&repository, gix::status::UntrackedFiles::Files).is_err(),
            "edits require a complete scan"
        );

        let expected = changes.clone();
        for path in ["sibling", "bad"] {
            monitor.invalidate_changes(&gix::notify::Changes::worktree_paths([path]));
            let refresh = monitor.refresh(&repository, || false)?;
            assert!(
                matches!(refresh.coverage().unstaged(), Some(gix::notify::Scope::Paths(_))),
                "refresh stays scoped"
            );
            changes = monitored_worktree_changes(&repository, &refresh, Some(&changes), &mut pool)?;
            assert_eq!(
                changes, expected,
                "refreshing {path} neither loses nor duplicates the warning"
            );
        }
        let available = test_repository::open_with(&root, ["filter.missing.clean=cat"])?;
        let update = gix::notify::Changes::worktree_paths(["bad"]);
        update_monitored_changes(&available, &mut monitor, &mut changes, &update, &mut pool)?;
        assert!(
            changes.status_errors.is_empty(),
            "a successful check clears the warning"
        );
        assert_eq!(changes.paths.len(), 2, "the recovered path rejoins the worktree");
        update_monitored_changes(&repository, &mut monitor, &mut changes, &update, &mut pool)?;
        assert_eq!(changes, expected, "a new failure replaces the previously readable row");
        Ok(())
    }

    #[test]
    fn incremental_worktree_status_matches_a_full_refresh() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("history.sh")?;
        test_repository::disable_autocrlf(fixture.path())?;
        let path = fixture.path();
        let repository = test_repository::open(path)?;
        let mut pool = LineDiffPool::new(path, false, 2);
        let project = repository.monitor(Default::default())?;
        let mut monitor = project.worktree_status(&repository, Default::default())?;
        let mut cached = refresh_worktree_changes(&repository, &mut monitor, None, &mut pool)?;

        std::fs::write(path.join("main"), "changed in worktree\n")?;
        std::fs::write(path.join("literal[brackets]"), "untracked\n")?;
        let parts = gix::notify::Changes::worktree_paths(["main", "literal[brackets]"]);
        update_monitored_changes(&repository, &mut monitor, &mut cached, &parts, &mut pool)?;
        assert_eq!(
            cached,
            load_worktree_changes(&repository, &mut pool)?,
            "path-limited changes equal a fresh status"
        );

        let status = gix_testtools::git_command(path).args(["add", "main"]).status()?;
        assert!(status.success(), "git stages the tracked change");
        std::fs::write(path.join("main"), "changed in index\nand worktree\n")?;
        let parts = gix::notify::Changes {
            references: true,
            index: true,
            ..gix::notify::Changes::worktree_paths(["main"])
        };
        update_monitored_changes(&repository, &mut monitor, &mut cached, &parts, &mut pool)?;
        assert_eq!(
            cached,
            load_worktree_changes(&repository, &mut pool)?,
            "combined staged and worktree replacement equals a fresh status"
        );

        let main = std::fs::read(path.join("main"))?;
        for directory in [true, false] {
            if directory {
                std::fs::remove_file(path.join("main"))?;
                std::fs::create_dir(path.join("main"))?;
                std::fs::write(path.join("main/untracked"), "new\n")?;
            } else {
                std::fs::remove_dir_all(path.join("main"))?;
                std::fs::write(path.join("main"), &main)?;
            }
            update_monitored_changes(&repository, &mut monitor, &mut cached, &parts, &mut pool)?;
            assert_eq!(
                cached,
                load_worktree_changes(&repository, &mut pool)?,
                "delta replacement preserves tracked and untracked rows sharing a raw path"
            );
        }

        std::fs::create_dir_all(path.join("nested"))?;
        std::fs::write(path.join("nested/untracked"), "untracked\n")?;
        let parts = gix::notify::Changes::worktree_paths(["nested"]);
        update_monitored_changes(&repository, &mut monitor, &mut cached, &parts, &mut pool)?;
        assert_eq!(
            cached,
            load_worktree_changes(&repository, &mut pool)?,
            "directory scopes include their descendants"
        );

        std::fs::write(path.join("nested/.gitignore"), "untracked\n")?;
        update_monitored_changes(&repository, &mut monitor, &mut cached, &parts, &mut pool)?;
        assert_eq!(
            cached,
            load_worktree_changes(&repository, &mut pool)?,
            "a scoped ignore change removes newly ignored cache rows"
        );

        let topic = repository.rev_parse_single("topic")?.detach();
        drop(repository);
        let status = gix_testtools::git_command(path)
            .args(["update-ref", "refs/heads/main", &topic.to_string()])
            .status()?;
        assert!(status.success(), "git moves the checked-out branch");
        let repository = test_repository::open(path)?;
        update_monitored_changes(
            &repository,
            &mut monitor,
            &mut cached,
            &gix::notify::Changes {
                references: true,
                ..Default::default()
            },
            &mut pool,
        )?;
        assert_eq!(
            cached,
            load_worktree_changes(&repository, &mut pool)?,
            "a staged-only replacement follows the new HEAD tree"
        );
        Ok(())
    }

    #[test]
    fn monitored_staged_line_counts_reuse_unchanged_blobs() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("history.sh")?;
        let root = fixture.path();
        test_repository::disable_autocrlf(root)?;
        std::fs::remove_file(root.join(".mailmap"))?;
        for path in ["main", "root"] {
            std::fs::write(root.join(path), "one\ntwo\n")?;
        }
        let status = gix_testtools::git_command(root)
            .args(["add", "main", "root"])
            .status()?;
        assert!(status.success(), "both tracked files are staged");
        let repository = test_repository::open(root)?;
        let mut pool = LineDiffPool::new(root, false, 2);
        let project = repository.monitor(Default::default())?;
        let mut monitor = project.worktree_status(&repository, Default::default())?;
        let mut cached = refresh_worktree_changes(&repository, &mut monitor, None, &mut pool)?;
        let last_batch = pool.last_used;
        update_monitored_changes(
            &repository,
            &mut monitor,
            &mut cached,
            &gix::notify::Changes::index(),
            &mut pool,
        )?;
        assert_eq!(
            pool.last_used, last_batch,
            "unchanged staged blobs do not start another diff batch"
        );
        assert_eq!(
            (cached.lines_added, cached.lines_removed),
            (4, 2),
            "both staged rows retain their original line counts"
        );

        std::fs::write(root.join("main"), "one\ntwo\nthree\n")?;
        let status = gix_testtools::git_command(root).args(["add", "main"]).status()?;
        assert!(status.success(), "another hunk changes the staged blob");
        update_monitored_changes(
            &repository,
            &mut monitor,
            &mut cached,
            &gix::notify::Changes::index(),
            &mut pool,
        )?;
        assert_eq!(
            (cached.lines_added, cached.lines_removed),
            (5, 2),
            "the new staged blob gets fresh counts"
        );
        assert_eq!(
            cached,
            load_worktree_changes(&repository, &mut pool)?,
            "cached results equal a full diff"
        );
        Ok(())
    }

    #[test]
    fn monitored_line_counts_follow_configuration_and_indexed_attributes() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("history.sh")?;
        let root = fixture.path();
        test_repository::disable_autocrlf(root)?;
        std::fs::remove_file(root.join(".mailmap"))?;
        std::fs::write(root.join("main"), "one\ntwo\n")?;
        std::fs::write(root.join(".gitattributes"), "main diff=counting\n")?;
        let status = gix_testtools::git_command(root)
            .args(["add", "main", ".gitattributes"])
            .status()?;
        assert!(status.success(), "the staged file uses a configurable diff driver");
        let repository = test_repository::open(root)?;
        let mut pool = LineDiffPool::new(root, false, 2);
        let project = repository.monitor(Default::default())?;
        let mut monitor = project.worktree_status(&repository, Default::default())?;
        let mut cached = refresh_worktree_changes(&repository, &mut monitor, None, &mut pool)?;
        let lines = |changes: &Changes, group| {
            changes
                .paths
                .iter()
                .find(|path| path.group == group && path.path == "main")
                .expect("the requested main row is present")
                .lines
        };
        assert_eq!(
            lines(&cached, ChangeGroup::Staged),
            Some((2, 1)),
            "the initial staged file is counted as text"
        );
        drop(repository);
        for binary in ["true", "false"] {
            let status = gix_testtools::git_command(root)
                .args(["config", "diff.counting.binary", binary])
                .status()?;
            assert!(status.success(), "the diff driver changes without changing the blobs");
            let repository = test_repository::open(root)?;
            update_monitored_changes(
                &repository,
                &mut monitor,
                &mut cached,
                &gix::notify::Changes::index(),
                &mut pool,
            )?;
            assert_eq!(
                lines(&cached, ChangeGroup::Staged),
                (binary == "false").then_some((2, 1)),
                "an index-only event reopens changed configuration for unchanged staged blobs"
            );
        }

        std::fs::write(root.join(".gitattributes"), "main -diff\n")?;
        let status = gix_testtools::git_command(root)
            .args(["add", ".gitattributes"])
            .status()?;
        assert!(
            status.success(),
            "indexed attributes change while the main blob stays the same"
        );
        let repository = test_repository::open(root)?;
        update_monitored_changes(
            &repository,
            &mut monitor,
            &mut cached,
            &gix::notify::Changes::index(),
            &mut pool,
        )?;
        assert_eq!(
            lines(&cached, ChangeGroup::Staged),
            None,
            "an index-only event invalidates attribute-dependent counts"
        );

        std::fs::write(root.join(".gitattributes"), "main diff\n")?;
        std::fs::write(root.join("main"), "one\ntwo\nthree\n")?;
        pool.invalidate();
        update_monitored_changes(
            &repository,
            &mut monitor,
            &mut cached,
            &gix::notify::Changes {
                attributes: true,
                ..Default::default()
            },
            &mut pool,
        )?;
        assert_eq!(
            lines(&cached, ChangeGroup::Staged),
            None,
            "staged diffs still use indexed attributes"
        );
        assert_eq!(
            lines(&cached, ChangeGroup::Unstaged),
            Some((1, 0)),
            "worktree diffs use current worktree attributes"
        );
        assert_eq!(
            cached,
            load_worktree_changes(&repository, &mut pool)?,
            "attribute invalidation preserves full-refresh parity"
        );
        Ok(())
    }

    #[test]
    fn monitored_staged_line_counts_follow_external_attributes() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("history.sh")?;
        let root = fixture.path();
        test_repository::disable_autocrlf(root)?;
        std::fs::remove_file(root.join(".mailmap"))?;
        let external = gix_testtools::tempfile::tempdir()?;
        let global_attributes = external.path().join("attributes");
        let status = gix_testtools::git_command(root)
            .args(["config", "core.attributesFile"])
            .arg(&global_attributes)
            .status()?;
        assert!(
            status.success(),
            "the repository uses a missing external attribute file"
        );
        std::fs::write(root.join("main"), "one\ntwo\n")?;
        let status = gix_testtools::git_command(root).args(["add", "main"]).status()?;
        assert!(status.success(), "the changed text file is staged");
        let repository = test_repository::open(root)?;
        let mut pool = LineDiffPool::new(root, false, 2);
        let project = repository.monitor(Default::default())?;
        let mut monitor = project.worktree_status(&repository, Default::default())?;
        let mut cached = refresh_worktree_changes(&repository, &mut monitor, None, &mut pool)?;
        let lines = |changes: &Changes| {
            changes
                .paths
                .iter()
                .find(|path| path.group == ChangeGroup::Staged && path.path == "main")
                .expect("the staged main row is present")
                .lines
        };
        assert_eq!(lines(&cached), Some((2, 1)), "absent attributes leave the file as text");
        for attributes in [global_attributes, repository.common_dir().join("info/attributes")] {
            for contents in [Some("main -diff\n"), Some("main diff\n"), None] {
                if let Some(contents) = contents {
                    std::fs::write(&attributes, contents)?;
                } else {
                    std::fs::remove_file(&attributes)?;
                }
                update_monitored_changes(
                    &repository,
                    &mut monitor,
                    &mut cached,
                    &gix::notify::Changes::index(),
                    &mut pool,
                )?;
                assert_eq!(
                    lines(&cached),
                    (contents != Some("main -diff\n")).then_some((2, 1)),
                    "an index-only event reads created, changed, and removed attribute files"
                );
            }
        }
        Ok(())
    }

    #[test]
    #[cfg(unix)]
    fn diff_and_pager_errors_keep_status_in_metadata() -> TestResult {
        use std::os::unix::process::ExitStatusExt;

        let command = Command::new("viewer");
        external_diff_status(&command, ExitStatus::from_raw(0))?;
        external_diff_status(&command, ExitStatus::from_raw(1 << 8))?;
        pager_status(&command, ExitStatus::from_raw(0))?;
        for (result, expected) in [
            (
                external_diff_status(&command, ExitStatus::from_raw(2 << 8)),
                "external diff failed",
            ),
            (
                pager_status(&command, ExitStatus::from_raw(2 << 8)),
                "diff pager failed",
            ),
        ] {
            let err = result.expect_err("a failing external program remains visible");
            let diagnostic = err
                .downcast_any_ref::<gix::error::Message>()
                .expect("program failures carry metadata");
            assert_eq!(diagnostic.message, expected, "prose describes the operation");
            let rendered = diagnostic.to_string();
            assert_eq!(
                rendered.matches("exit status:").count(),
                1,
                "status appears only in metadata"
            );
            assert_eq!(
                err.metadata_merged()["exit_code"],
                2.into(),
                "the exit code is retained"
            );
        }
        Ok(())
    }

    #[test]
    fn pager_keeps_carriage_returns_in_hunks() -> gix_testtools::TestResult {
        let fixture = gix_testtools::scripted_fixture_read_only("pager-line-ending.sh")?;
        let repository = test_repository::open_with(&fixture, ["core.pager=delta"])?;
        let mut pool = LineDiffPool::new(&fixture, false, 1);
        let changes = load_worktree_changes(&repository, &mut pool)?;
        let [path] = changes.paths.as_slice() else {
            unreachable!("only one file changed");
        };
        assert_eq!(path.lines, Some((1, 1)), "changing CRLF to LF replaces one line");
        let FileDiff::Pager { diff, .. } = prepare_file_diff_with_repository(&repository, &changes.diffs[0], path)?
        else {
            unreachable!("the configured pager receives the built-in diff");
        };
        let mut patch = Vec::new();
        diff.write_to(&mut patch)?;
        assert!(
            patch.ends_with(b"-b\r\n+b\n"),
            "the pager receives the difference between CRLF and LF: {:?}",
            patch.as_bstr()
        );
        Ok(())
    }

    #[test]
    fn monitored_line_counts_follow_coverage_even_when_status_items_are_equal() -> TestResult {
        let fixture = gix_testtools::scripted_fixture_writable("history.sh")?;
        test_repository::disable_autocrlf(fixture.path())?;
        let root = fixture.path();
        for path in ["main", "root"] {
            std::fs::write(root.join(path), "changed\n")?;
        }
        let repository = test_repository::open(root)?;
        let mut index = repository.open_index()?;
        // Keep the baseline outside the racy timestamp window when Git later rewrites the index.
        for entry in index.entries_mut() {
            entry.stat.mtime.secs = 1;
            entry.stat.mtime.nsecs = 0;
        }
        index.remove_tree();
        index.write(Default::default(), repository.refs.shared_repository_permissions, None)?;
        let mut pool = LineDiffPool::new(root, false, 2);
        let project = repository.monitor(Default::default())?;
        let mut monitor = project.worktree_status(&repository, Default::default())?;
        let previous = refresh_worktree_changes(&repository, &mut monitor, None, &mut pool)?;
        for path in ["main", "root"] {
            std::fs::write(root.join(path), "one\ntwo\n")?;
        }
        monitor.invalidate_changes(&gix::notify::Changes::worktree_paths(["main"]));
        let update = monitor.refresh(&repository, || false)?;
        assert!(!update.changed(), "same-sized edits can preserve all raw status items");
        let mut current = monitored_worktree_changes(&repository, &update, Some(&previous), &mut pool)?;
        let lines = |changes: &Changes, name: &str| {
            changes
                .paths
                .iter()
                .find(|path| path.path == name)
                .expect("modified path is visible")
                .lines
        };
        assert_eq!(lines(&current, "main"), Some((2, 1)), "covered content is diffed again");
        assert_eq!(
            lines(&current, "root"),
            Some((1, 1)),
            "the other path keeps its counts until its event arrives"
        );
        std::fs::write(root.join("aaa"), "new indexed file\n")?;
        let status = gix_testtools::git_command(root).args(["add", "aaa"]).status()?;
        assert!(status.success(), "Git inserts an index entry before the modified paths");
        monitor.invalidate_changes(&gix::notify::Changes::index());
        let update = monitor.refresh(&repository, || false)?;
        assert!(
            matches!(update.coverage().unstaged(), Some(gix::notify::Scope::Paths(paths))
                if paths.iter().all(|scope| scope.path != "root")),
            "index metadata rebinding leaves root outside the refreshed worktree paths"
        );
        assert!(
            update.changes().any(|change| matches!(
                change,
                gix::status::monitor::Change::Modification { previous, current }
                    if previous.location() == "root" && current.location() == "root"
            )),
            "index insertion rebinds the untouched status item's metadata"
        );
        current = monitored_worktree_changes(&repository, &update, Some(&current), &mut pool)?;
        assert_eq!(
            lines(&current, "root"),
            Some((1, 1)),
            "metadata-only deltas preserve counts outside the refreshed worktree paths"
        );
        update_monitored_changes(
            &repository,
            &mut monitor,
            &mut current,
            &gix::notify::Changes::worktree_paths(["root"]),
            &mut pool,
        )?;
        assert_eq!(
            current,
            load_worktree_changes(&repository, &mut pool)?,
            "both delivered events restore full-refresh parity"
        );
        Ok(())
    }

    #[test]
    fn monitored_worktree_status_full_retry_reconciles_a_discarded_display_update() -> TestResult {
        let fixture = gix_testtools::scripted_fixture_writable("history.sh")?;
        let root = fixture.path();
        test_repository::disable_autocrlf(root)?;
        let original = std::fs::read(root.join("main"))?;
        std::fs::write(root.join("main"), "changed\n")?;
        let repository = test_repository::open(root)?;
        let mut pool = LineDiffPool::new(root, false, 2);
        let project = repository.monitor(Default::default())?;
        let mut monitor = project.worktree_status(&repository, Default::default())?;
        let previous = refresh_worktree_changes(&repository, &mut monitor, None, &mut pool)?;

        std::fs::write(root.join("main"), original)?;
        std::fs::write(root.join("new-file"), "new\n")?;
        monitor.invalidate_changes(&gix::notify::Changes::worktree_paths(["main", "new-file"]));
        let discarded = monitor.refresh(&repository, || false)?;
        assert!(
            discarded.changed(),
            "the monitor advances before display population finishes"
        );

        monitor.invalidate();
        let retry = monitor.refresh(&repository, || false)?;
        drop(project);
        assert!(
            monitor.is_closed(),
            "the display can consume the published result after closure"
        );
        assert!(
            retry.changes().next().is_none(),
            "retrying the same successful snapshot has no structural delta"
        );
        let current = monitored_worktree_changes(&repository, &retry, Some(&previous), &mut pool)?;
        assert_eq!(
            current,
            load_worktree_changes(&repository, &mut pool)?,
            "full coverage repairs missed additions and deletions in the displayed cache"
        );
        Ok(())
    }

    #[test]
    fn streams_diff_bytes_and_accepts_early_pager_exit() -> gix_testtools::Result {
        let diff = BuiltInDiff::new(
            "M file".into(),
            vec![BString::from("--- a/file"), BString::from(vec![b'+', 0xff])],
        );
        let mut patch = Vec::new();

        diff.write_to(&mut patch)?;

        assert_eq!(patch, b"--- a/file\n+\xff\n", "patch bytes reach the pager unchanged");
        pager_write_result(Err(io::Error::new(io::ErrorKind::BrokenPipe, "pager quit")))
            .expect("an early pager exit is normal");
        assert!(
            pager_write_result(Err(io::Error::other("write failed"))).is_err(),
            "other write failures remain visible"
        );
        #[cfg(unix)]
        assert!(
            pager_status(
                &Command::new("pager"),
                std::os::unix::process::ExitStatusExt::from_raw(1 << 8)
            )
            .is_err(),
            "a failing pager remains visible"
        );
        assert!(
            pager_needs_acknowledgement(Duration::ZERO),
            "an immediately closing pager leaves its output visible"
        );
        assert!(
            pager_needs_acknowledgement(Duration::from_millis(250)),
            "the threshold is inclusive"
        );
        assert!(
            !pager_needs_acknowledgement(Duration::from_millis(251)),
            "longer-running pagers restore tix immediately"
        );
        Ok(())
    }

    #[test]
    fn fullscreen_commit_keys_scroll_lines_half_pages_and_boundaries() {
        let mut app = App::new(1);
        app.show_commit = true;
        app.commit_fullscreen = true;
        app.set_commit_bounds(6, 20);
        let key = |code, modifiers| KeyEvent::new(code, modifiers);

        for (key, offset) in [
            (key(KeyCode::Char('j'), KeyModifiers::NONE), 1),
            (key(KeyCode::Char('d'), KeyModifiers::CONTROL), 4),
            (key(KeyCode::Char('u'), KeyModifiers::CONTROL), 1),
            (key(KeyCode::Char('k'), KeyModifiers::NONE), 0),
            (key(KeyCode::Char('g'), KeyModifiers::SHIFT), 20),
            (key(KeyCode::Char('g'), KeyModifiers::NONE), 0),
            (key(KeyCode::Char('G'), KeyModifiers::NONE), 20),
            (key(KeyCode::Home, KeyModifiers::NONE), 0),
            (key(KeyCode::End, KeyModifiers::NONE), 20),
        ] {
            let action = app_action(key, &app).expect("message navigation has a binding");
            assert!(app.update(action).is_empty(), "scrolling has no repository effects");
            assert_eq!(app.commit_offset, offset, "{key:?} scrolls the full-screen message");
        }

        app.update(Action::First);
        let repeat = KeyEvent::new_with_kind(KeyCode::Char('j'), KeyModifiers::NONE, KeyEventKind::Repeat);
        app.update(app_action(repeat, &app).expect("holding j continues to scroll"));
        assert_eq!(app.commit_offset, 1);
        assert_eq!(
            app_action(
                KeyEvent {
                    kind: KeyEventKind::Release,
                    ..repeat
                },
                &app
            ),
            None,
            "key releases do not scroll"
        );
    }

    #[test]
    fn quit_requires_a_deliberate_press_for_each_panel() {
        let mut app = App::new(1);
        app.show_commit = true;
        let key = |kind| KeyEvent::new_with_kind(KeyCode::Char('q'), KeyModifiers::NONE, kind);
        let quit = app_action(key(KeyEventKind::Press), &app).expect("q has a quit action");
        assert!(app.update(quit).is_empty());
        assert!(!app.show_commit, "the press closes the message");
        for kind in [KeyEventKind::Repeat, KeyEventKind::Release] {
            assert_eq!(
                app_action(key(kind), &app),
                None,
                "holding q cannot close the next panel"
            );
        }
        assert_eq!(app.changes_mode, Some(ChangesMode::Both), "changes await another press");
    }

    #[test]
    fn undo_and_redo_ignore_key_repeats_and_releases() {
        let mut app = App::new(2);
        for (code, modifiers) in [
            (KeyCode::Char('u'), KeyModifiers::NONE),
            (KeyCode::Char('U'), KeyModifiers::NONE),
            (KeyCode::Char('u'), KeyModifiers::SHIFT),
        ] {
            let press = KeyEvent::new(code, modifiers);
            let action = app_action(press, &app).expect("undo/redo have shortcuts");
            assert!(
                app.update(action.clone()).is_empty(),
                "the first press only arms the command"
            );
            for kind in [KeyEventKind::Repeat, KeyEventKind::Release] {
                let key = KeyEvent::new_with_kind(code, modifiers, kind);
                assert!(
                    !cancel_undo_redo_on_input(&TerminalEvent::Key(key), &mut app),
                    "repeats and releases preserve the prompt for a deliberate second press"
                );
                assert_eq!(
                    app_action(key, &app),
                    None,
                    "only deliberate presses can arm or confirm undo/redo"
                );
            }
            let effect = if action == Action::Undo {
                Effect::Undo
            } else {
                Effect::Redo
            };
            assert_eq!(app.update(action), vec![effect], "a second deliberate press confirms");
        }
        assert_eq!(
            app_action(
                KeyEvent::new_with_kind(KeyCode::Char('u'), KeyModifiers::CONTROL, KeyEventKind::Repeat),
                &app,
            ),
            Some(Action::HalfPageUp),
            "holding Ctrl-u still navigates"
        );
    }

    #[test]
    fn undo_confirmation_cancels_on_input_that_bypasses_app_actions() {
        let key = |code, modifiers| TerminalEvent::Key(KeyEvent::new(code, modifiers));
        for (event, cancels) in [
            (key(KeyCode::Char('p'), KeyModifiers::NONE), true),
            (key(KeyCode::Char('t'), KeyModifiers::NONE), true),
            (key(KeyCode::Char('~'), KeyModifiers::NONE), true),
            (key(KeyCode::Char('u'), KeyModifiers::CONTROL), true),
            (
                TerminalEvent::Mouse(crossterm::event::MouseEvent {
                    kind: MouseEventKind::ScrollDown,
                    column: 0,
                    row: 0,
                    modifiers: KeyModifiers::NONE,
                }),
                true,
            ),
            (TerminalEvent::Paste("commit".into()), true),
            (TerminalEvent::FocusLost, true),
            (TerminalEvent::FocusGained, false),
            (TerminalEvent::Resize(100, 30), false),
            (
                key(
                    KeyCode::Modifier(crossterm::event::ModifierKeyCode::LeftShift),
                    KeyModifiers::SHIFT,
                ),
                false,
            ),
        ] {
            let mut app = App::new(2);
            app.update(Action::Undo);
            assert_eq!(cancel_undo_redo_on_input(&event, &mut app), cancels, "{event:?}");
            assert_eq!(app.notice().is_none(), cancels, "cancellation removes the prompt");
            assert_eq!(
                app.update(Action::Undo),
                if cancels { vec![] } else { vec![Effect::Undo] },
                "{event:?} determines whether the next press rearms or confirms"
            );
        }

        let mut app = App::new(2);
        app.update(Action::Undo);
        assert!(
            !cancel_undo_redo_on_input(&key(KeyCode::Esc, KeyModifiers::NONE), &mut app),
            "Escape stays armed until App can consume it locally"
        );
        assert!(!worktrunk_owns_input(&app, true, true));
        assert!(app.update(Action::Cancel).is_empty());
        assert!(
            worktrunk_owns_input(&app, true, true),
            "the following Escape can reach the picker"
        );
    }

    #[test]
    fn viewport_prefix_positions_selection_before_direct_shortcuts() {
        use app::{ChangePane, ViewportPosition};

        let mut app = App::new(7);
        app.changes_focus = Some(ChangePane::Tree);
        app.set_changes_bounds(ChangePane::Tree, 7, 20, [None; 2], 80, 0);
        let key = |letter| KeyEvent::new(KeyCode::Char(letter), KeyModifiers::NONE);
        for (letter, position) in [
            ('z', ViewportPosition::Center),
            ('t', ViewportPosition::Top),
            ('b', ViewportPosition::Bottom),
        ] {
            assert_eq!(app_action(key('z'), &app), Some(Action::ToggleViewport));
            app.update(Action::ToggleViewport);
            assert!(app.viewport_expanded, "z opens its discoverable command group");
            let action = Action::PositionSelection(position);
            assert_eq!(
                app_action(key(letter), &app),
                Some(action.clone()),
                "z{letter} positions the viewport before ordinary letter shortcuts"
            );
            app.update(action);
            assert!(!app.viewport_expanded, "positioning closes the prefix");
        }
        assert_eq!(
            app_action(key('t'), &app),
            Some(Action::ToggleRefTree),
            "t keeps its ordinary meaning outside the viewport prefix"
        );
        app.update(Action::ToggleViewport);
        assert_eq!(app_action(key('j'), &app), Some(Action::MoveDown));
        app.update(Action::MoveDown);
        assert!(!app.viewport_expanded, "navigation dismisses the prefix");
        for modifiers in [KeyModifiers::CONTROL, KeyModifiers::ALT, KeyModifiers::SHIFT] {
            assert_eq!(
                app_action(KeyEvent::new(KeyCode::Char('z'), modifiers), &app),
                None,
                "only an unmodified z opens the viewport prefix"
            );
        }
        app.show_commit = true;
        app.commit_fullscreen = true;
        assert_eq!(app_action(key('z'), &app), None, "a message has no selected text row");
        assert_eq!(
            app_action(key('z'), &App::new(7)),
            None,
            "empty views have no row to position"
        );
    }

    #[test]
    fn maps_navigation_and_control_c() {
        assert_eq!(
            action(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)),
            Some(Action::ToggleChangesFocus)
        );
        assert_eq!(
            action(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            Some(Action::OpenDiff)
        );
        assert_eq!(
            action(KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT)),
            Some(Action::OpenStructuralDiff),
            "Shift+Enter opens the built-in structural diff"
        );
        for kind in [KeyEventKind::Repeat, KeyEventKind::Release] {
            assert_eq!(
                action(KeyEvent::new_with_kind(KeyCode::Enter, KeyModifiers::SHIFT, kind)),
                None,
                "holding Shift+Enter does not launch another tool"
            );
        }
        assert_eq!(
            action(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE)),
            Some(Action::PageUp)
        );
        assert_eq!(
            action(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::CONTROL)),
            Some(Action::PageUp)
        );
        assert_eq!(
            action(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL)),
            Some(Action::PageDown)
        );
        assert_eq!(
            action(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL)),
            Some(Action::HalfPageUp)
        );
        assert_eq!(
            action(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::NONE)),
            Some(Action::Undo)
        );
        assert_eq!(
            action(KeyEvent::new(KeyCode::Char('U'), KeyModifiers::NONE)),
            Some(Action::Redo)
        );
        assert_eq!(
            action(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::SHIFT)),
            Some(Action::Redo)
        );
        assert_eq!(
            action(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL)),
            Some(Action::HalfPageDown)
        );
        assert_eq!(
            action(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE)),
            Some(Action::ScrollLeft)
        );
        assert_eq!(
            action(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE)),
            Some(Action::ScrollRight)
        );
        assert_eq!(
            action(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::SHIFT)),
            Some(Action::Last),
            "terminals that report shifted letters in lowercase still map Shift-G to the first commit"
        );
        assert_eq!(action(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE)), None);
        assert_eq!(action(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE)), None);
        assert_eq!(action(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE)), None);
        assert_eq!(
            action(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE)),
            Some(Action::ToggleActions)
        );
        assert_eq!(
            action(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE)),
            Some(Action::ToggleEnrich)
        );
        assert_eq!(
            action_with_shortcut_groups(
                KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE),
                false,
                false,
                true,
                false
            ),
            Some(Action::ToggleChecksPass)
        );
        assert_eq!(
            action_with_shortcut_groups(
                KeyEvent::new(KeyCode::Char('t'), KeyModifiers::NONE),
                false,
                false,
                true,
                false
            ),
            Some(Action::ToggleTodo)
        );
        assert_eq!(
            action_with_shortcut_groups(
                KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE),
                false,
                false,
                true,
                false
            ),
            Some(Action::EditNote)
        );
        assert_eq!(
            action_with_shortcut_groups(
                KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE),
                false,
                false,
                true,
                false
            ),
            Some(Action::EditGitNote)
        );
        assert_eq!(
            action_with_shortcut_groups(
                KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE),
                false,
                false,
                true,
                false
            ),
            Some(Action::ToggleEnrich)
        );
        assert_eq!(
            action(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE)),
            Some(Action::ToggleCommit)
        );
        assert_eq!(
            action(KeyEvent::new(KeyCode::Char('`'), KeyModifiers::NONE)),
            Some(Action::ToggleCommitFullscreen),
            "backtick toggles the commit pane size"
        );
        assert_eq!(
            action(KeyEvent::new_with_kind(
                KeyCode::Char('`'),
                KeyModifiers::NONE,
                KeyEventKind::Release
            )),
            None,
            "releasing backtick leaves the pane size alone"
        );
        assert_eq!(
            action(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE)),
            Some(Action::ToggleRefs)
        );
        assert_eq!(
            action(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::NONE)),
            Some(Action::ToggleRefTree)
        );
        assert_eq!(
            action(KeyEvent::new(KeyCode::Char('@'), KeyModifiers::NONE)),
            Some(Action::TimeTravel { stash: false }),
            "the terminal's direct at-sign event carries the worktree when travelling"
        );
        assert_eq!(
            action(KeyEvent::new(KeyCode::Char('2'), KeyModifiers::SHIFT)),
            Some(Action::TimeTravel { stash: false }),
            "terminals which preserve the base character map Shift-2 to travel with the worktree"
        );
        assert_eq!(
            action(KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE)),
            Some(Action::TimeTravel { stash: true }),
            "an unshifted 2 stashes the worktree before travelling"
        );
        for modifiers in [KeyModifiers::CONTROL, KeyModifiers::ALT] {
            assert_eq!(
                action(KeyEvent::new(KeyCode::Char('2'), modifiers)),
                None,
                "the new stash shortcut requires a bare 2"
            );
        }
        assert_eq!(
            action(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::SHIFT)),
            Some(Action::Refresh),
            "terminals which preserve lowercase shifted letters map Shift-R to refresh"
        );
        assert_eq!(
            action(KeyEvent::new(KeyCode::Char('R'), KeyModifiers::NONE)),
            Some(Action::Refresh),
            "terminals which encode Shift-R as an uppercase letter map it to refresh"
        );
        assert_eq!(
            action(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE)),
            Some(Action::ToggleHistoryDisplay)
        );
        assert_eq!(
            action(KeyEvent::new(KeyCode::Char('?'), KeyModifiers::SHIFT)),
            Some(Action::ToggleInformation)
        );
        assert_eq!(
            action(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::SHIFT)),
            Some(Action::ToggleInformation),
            "terminals which preserve the base character map Shift-/ to information"
        );
        assert_eq!(
            action(KeyEvent::new(
                KeyCode::Modifier(crossterm::event::ModifierKeyCode::LeftShift),
                KeyModifiers::SHIFT,
            )),
            None,
            "standalone Shift has no application behavior"
        );
        for (key, expected) in [
            ('d', Action::ToggleDate),
            ('i', Action::CycleIds),
            ('c', Action::SelectEntry),
            ('s', Action::ToggleEmail),
            ('e', Action::ToggleName),
            ('t', Action::ToggleTrailers),
            ('m', Action::ToggleMailmap),
            ('r', Action::CycleRefs),
            ('f', Action::ToggleForgeCi),
            ('h', Action::ToggleHidden),
        ] {
            assert_eq!(
                action_with_shortcut_groups(
                    KeyEvent::new(KeyCode::Char(key), KeyModifiers::NONE),
                    true,
                    false,
                    false,
                    false
                ),
                Some(expected),
                "{key} is available after the view prefix"
            );
        }
        for (history, actions, enrich, information) in [
            (true, false, false, false),
            (false, true, false, false),
            (false, false, true, false),
            (false, false, false, true),
        ] {
            for (key, expected) in [
                ('v', Action::ToggleHistoryDisplay),
                ('a', Action::ToggleActions),
                ('n', Action::ToggleEnrich),
                ('?', Action::ToggleInformation),
            ] {
                assert_eq!(
                    action_with_shortcut_groups(
                        KeyEvent::new(KeyCode::Char(key), KeyModifiers::NONE),
                        history,
                        actions,
                        enrich,
                        information,
                    ),
                    Some(expected),
                    "{key} switches prefix menus regardless of the active menu"
                );
            }
            assert_eq!(
                action_with_shortcut_groups(
                    KeyEvent::new(KeyCode::Char('p'), KeyModifiers::NONE),
                    history,
                    actions,
                    enrich,
                    information,
                ),
                None,
                "p remains available to the command-menu opener regardless of the active menu"
            );
            for (key, expected) in [
                (KeyEvent::new(KeyCode::Char('P'), KeyModifiers::NONE), Action::Push),
                (KeyEvent::new(KeyCode::Char('p'), KeyModifiers::SHIFT), Action::Push),
                (
                    KeyEvent::new(KeyCode::Char('H'), KeyModifiers::NONE),
                    Action::ToggleHidden,
                ),
                (
                    KeyEvent::new(KeyCode::Char('h'), KeyModifiers::SHIFT),
                    Action::ToggleHidden,
                ),
            ] {
                assert_eq!(
                    action_with_shortcut_groups(key, history, actions, enrich, information),
                    Some(expected),
                    "direct shortcuts work regardless of the active prefix menu"
                );
            }
        }
        assert_eq!(
            action_with_shortcut_groups(
                KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE),
                true,
                false,
                false,
                false
            ),
            Some(Action::ToggleHistoryDisplay),
            "v closes the view shortcut group"
        );
        for (key, expected) in [
            ('o', Action::Reword),
            ('w', Action::NewCommit),
            ('e', Action::Amend),
            ('l', Action::Spill),
            ('d', Action::Delete),
            ('i', Action::TogglePin),
        ] {
            assert_eq!(
                action_with_shortcut_groups(
                    KeyEvent::new(KeyCode::Char(key), KeyModifiers::NONE),
                    false,
                    true,
                    false,
                    false
                ),
                Some(expected),
                "{key} is available on the commit line after the actions prefix"
            );
        }
        for (key, expected) in [
            (
                KeyEvent::new(KeyCode::Char('W'), KeyModifiers::NONE),
                Action::NewBelowCommit,
            ),
            (
                KeyEvent::new(KeyCode::Char('w'), KeyModifiers::SHIFT),
                Action::NewBelowCommit,
            ),
            (
                KeyEvent::new(KeyCode::Char('N'), KeyModifiers::NONE),
                Action::NewEmptyCommit,
            ),
            (
                KeyEvent::new(KeyCode::Char('n'), KeyModifiers::SHIFT),
                Action::NewEmptyCommit,
            ),
            (KeyEvent::new(KeyCode::Char('S'), KeyModifiers::NONE), Action::Split),
            (KeyEvent::new(KeyCode::Char('s'), KeyModifiers::SHIFT), Action::Split),
            (KeyEvent::new(KeyCode::Char('E'), KeyModifiers::NONE), Action::Erase),
            (KeyEvent::new(KeyCode::Char('e'), KeyModifiers::SHIFT), Action::Erase),
            (KeyEvent::new(KeyCode::Char('M'), KeyModifiers::NONE), Action::AutoMerge),
            (
                KeyEvent::new(KeyCode::Char('m'), KeyModifiers::SHIFT),
                Action::AutoMerge,
            ),
            (KeyEvent::new(KeyCode::Char('R'), KeyModifiers::NONE), Action::Remerge),
            (KeyEvent::new(KeyCode::Char('r'), KeyModifiers::SHIFT), Action::Remerge),
            (KeyEvent::new(KeyCode::Char('T'), KeyModifiers::NONE), Action::Stash),
            (KeyEvent::new(KeyCode::Char('t'), KeyModifiers::SHIFT), Action::Stash),
            (
                KeyEvent::new(KeyCode::Char('X'), KeyModifiers::NONE),
                Action::RemoveAutoMergeInput,
            ),
            (
                KeyEvent::new(KeyCode::Char('x'), KeyModifiers::SHIFT),
                Action::RemoveAutoMergeInput,
            ),
        ] {
            assert_eq!(
                action_with_shortcut_groups(key, false, true, false, false),
                Some(expected),
                "shifted action shortcuts remain available without shadowing top-level prefixes"
            );
        }
        for (key, expected) in [
            ('b', Action::Rebase),
            ('u', Action::RebaseUpdate),
            ('r', Action::Review),
            ('s', Action::Squash),
            ('f', Action::Fixorb),
            ('h', Action::Attach),
            ('x', Action::RemoveFromAutoMerge),
        ] {
            assert_eq!(
                action_with_shortcut_groups(
                    KeyEvent::new(KeyCode::Char(key), KeyModifiers::NONE),
                    false,
                    true,
                    false,
                    false
                ),
                Some(expected),
                "{key} is available after the actions prefix"
            );
        }
        for key in [
            KeyEvent::new(KeyCode::Char('P'), KeyModifiers::NONE),
            KeyEvent::new(KeyCode::Char('p'), KeyModifiers::SHIFT),
        ] {
            assert_eq!(
                action_with_shortcut_groups(key, false, true, false, false),
                Some(Action::Push),
                "Shift-P also pushes after the actions prefix"
            );
        }
        #[cfg(feature = "blocking-network-client")]
        for key in [
            KeyEvent::new(KeyCode::Char('F'), KeyModifiers::NONE),
            KeyEvent::new(KeyCode::Char('f'), KeyModifiers::SHIFT),
        ] {
            assert_eq!(
                action_with_shortcut_groups(key, false, true, false, false),
                Some(Action::Fetch),
                "Shift-F fetches only after the actions prefix"
            );
        }
        assert_eq!(
            action_with_shortcut_groups(
                KeyEvent::new(KeyCode::Char('P'), KeyModifiers::NONE),
                false,
                false,
                false,
                false,
            ),
            Some(Action::Push),
            "bare Shift-P pushes without an actions prefix"
        );
        for (history, actions, enrich, expected) in [
            (true, false, false, Action::ToggleName),
            (false, true, false, Action::Amend),
            (false, false, true, Action::ToggleChecksPass),
        ] {
            assert_eq!(
                action_with_shortcut_groups(
                    KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE),
                    history,
                    actions,
                    enrich,
                    true,
                ),
                Some(expected),
                "an open submenu takes priority over the focused changes shortcut"
            );
        }
        assert_eq!(
            action_with_shortcut_groups(
                KeyEvent::new(KeyCode::Char('t'), KeyModifiers::NONE),
                false,
                true,
                false,
                false
            ),
            Some(Action::ToggleRefTree),
            "removed insertion shortcuts no longer shadow direct navigation"
        );
        for (key, stash) in [('@', false), ('2', true)] {
            assert_eq!(
                action_with_shortcut_groups(
                    KeyEvent::new(KeyCode::Char(key), KeyModifiers::NONE),
                    false,
                    true,
                    false,
                    false
                ),
                Some(Action::TimeTravel { stash }),
                "both time-travel keys remain available while actions are expanded"
            );
        }
        assert_eq!(
            action_with_shortcut_groups(
                KeyEvent::new(KeyCode::Char('b'), KeyModifiers::CONTROL),
                false,
                true,
                false,
                false
            ),
            Some(Action::PageUp),
            "navigation keeps priority over the actions shortcut"
        );
        assert_eq!(
            action(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE)),
            Some(Action::VerifySignatures)
        );
        assert_eq!(
            action(KeyEvent::new(KeyCode::Char('['), KeyModifiers::NONE)),
            Some(Action::ToggleAlign)
        );
        assert_eq!(action(KeyEvent::new(KeyCode::Char('\\'), KeyModifiers::NONE)), None);
        assert_eq!(
            action(KeyEvent::new(KeyCode::Char(']'), KeyModifiers::NONE)),
            Some(Action::ToggleCommit)
        );
        assert_eq!(action(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE)), None);
        assert_eq!(
            action_with_shortcut_groups(
                KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE),
                false,
                true,
                false,
                false
            ),
            Some(Action::Review),
            "the actions shortcut takes priority over the direct reference toggle"
        );
        assert_eq!(action(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::NONE)), None);
        assert_eq!(
            action(KeyEvent::new(KeyCode::Char('P'), KeyModifiers::NONE)),
            Some(Action::Push)
        );
        assert_eq!(
            action(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::SHIFT)),
            Some(Action::Push)
        );
        assert_eq!(action(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE)), None);
        assert_eq!(
            action_with_shortcut_groups(
                KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE),
                false,
                false,
                false,
                true
            ),
            Some(Action::ToggleChanges),
            "e changes is scoped to the information prefix"
        );
        assert_eq!(
            action(KeyEvent::new(KeyCode::Char('Y'), KeyModifiers::SHIFT)),
            Some(Action::CopyAuthor)
        );
        assert_eq!(
            action(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
            Some(Action::ForceQuit)
        );
        assert_eq!(
            action(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE)),
            Some(Action::CycleDuplicate)
        );
    }

    #[test]
    fn shifted_command_keys_have_the_same_meaning_in_both_terminal_encodings() {
        for (view, actions, enrich, information) in [
            (false, false, false, false),
            (true, false, false, false),
            (false, true, false, false),
            (false, false, true, false),
            (false, false, false, true),
        ] {
            for letter in ['r', 'y', 'f', 'm', 'u', 'n', 's', 'x', 'h', 'p', 'c'] {
                assert_eq!(
                    action_with_shortcut_groups(
                        KeyEvent::new(KeyCode::Char(letter), KeyModifiers::SHIFT),
                        view,
                        actions,
                        enrich,
                        information,
                    ),
                    action_with_shortcut_groups(
                        KeyEvent::new(KeyCode::Char(letter.to_ascii_uppercase()), KeyModifiers::NONE),
                        view,
                        actions,
                        enrich,
                        information,
                    ),
                    "Shift-{letter} must not depend on how the terminal encodes it"
                );
            }
        }
    }

    #[test]
    fn entry_selection_accepts_only_its_numeric_input_and_exit_keys() {
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        assert_eq!(
            entry_selection_action(key(KeyCode::Char('4'))),
            Some(Action::SelectEntryInput("4".into()))
        );
        assert_eq!(
            entry_selection_action(key(KeyCode::Backspace)),
            Some(Action::SelectEntryBackspace)
        );
        assert_eq!(
            entry_selection_action(key(KeyCode::Enter)),
            Some(Action::SubmitEntrySelection)
        );
        assert_eq!(entry_selection_action(key(KeyCode::Esc)), Some(Action::Cancel));
        assert_eq!(entry_selection_action(key(KeyCode::Char('j'))), None);
    }

    #[test]
    fn tree_selection_keys_require_deliberate_confirmations_and_restore_normal_navigation() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_read_only("rebase_edit.sh")?;
        let repository = test_repository::open(&fixture)?;
        let authors = gix::parallel::OwnShared::new(gix::parallel::Mutable::new(Authors::default()));
        let mut graph = HistoryGraph::default();
        let history = graph.refresh(&repository, &[], &[], false, &HashSet::new(), &authors)?;
        let mut app = App::new(10);
        let rows = app
            .start_refresh(history.commits, &history.refs.view_tips, &[], false)
            .ok_or_raise(|| gix::error::message("initial history needs lanes"))?;
        let (rows, lanes, elapsed) = app::compute_lanes(rows);
        app.finish_lane_computation(rows, lanes, elapsed);
        app.set_worktree_head(Some(repository.head_id()?.detach()), false);
        app.select_commit(repository.rev_parse_single("HEAD~1")?.detach());
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        assert_eq!(app_action(key(KeyCode::Char(' ')), &app), Some(Action::SelectTree));
        app.update(Action::SelectTree);
        assert!(
            app.tree_selection_active(),
            "Space arms a source before any operation is chosen"
        );
        for code in [KeyCode::Char(' '), KeyCode::Enter] {
            for kind in [KeyEventKind::Repeat, KeyEventKind::Release] {
                assert_eq!(
                    app_action(KeyEvent::new_with_kind(code, KeyModifiers::NONE, kind), &app),
                    None,
                    "holding a selection key never changes membership or advances the workflow"
                );
            }
        }
        assert_eq!(
            app_action(key(KeyCode::Char('h')), &app),
            Some(Action::PreviousTreeLeaf)
        );
        assert_eq!(app_action(key(KeyCode::Char('l')), &app), Some(Action::NextTreeLeaf));
        assert_eq!(app_action(key(KeyCode::Char('j')), &app), Some(Action::MoveDown));
        assert_eq!(app_action(key(KeyCode::Char('K')), &app), Some(Action::TopologicalUp));
        assert_eq!(
            app_action(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::SHIFT), &app),
            Some(Action::SelectSubtree)
        );
        assert_eq!(
            app_action(key(KeyCode::Enter), &app),
            Some(Action::ConfirmTreeSelection)
        );
        let target = app
            .selected_tree_diff_target()
            .expect("tree selection highlights a commit");
        let structural_diff = app_action(KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT), &app)
            .expect("Shift+Enter inspects the highlighted commit");
        assert_eq!(
            app.update(structural_diff),
            vec![Effect::OpenCommitStructuralDiff(target)]
        );
        assert!(
            app.tree_selection_source_active(),
            "inspection does not confirm the transplant source"
        );
        app.update(Action::ConfirmTreeSelection);
        assert!(
            app.tree_selection_active(),
            "source confirmation does not apply a rebase"
        );
        assert_eq!(app_action(key(KeyCode::Esc), &app), Some(Action::Cancel));
        app.update(Action::Cancel);
        assert!(!app.tree_selection_active(), "Escape aborts the full flow");
        assert_eq!(app_action(key(KeyCode::Char('h')), &app), Some(Action::ScrollLeft));
        assert_eq!(app_action(key(KeyCode::Enter), &app), Some(Action::OpenDiff));
        Ok(())
    }

    #[test]
    fn topological_selection_accepts_only_choice_and_exit_keys() {
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        assert_eq!(
            topological_selection_action(key(KeyCode::Char('h'))),
            Some(Action::PreviousChild)
        );
        assert_eq!(
            topological_selection_action(key(KeyCode::Left)),
            Some(Action::PreviousChild)
        );
        assert_eq!(
            topological_selection_action(key(KeyCode::Char('l'))),
            Some(Action::NextChild)
        );
        assert_eq!(
            topological_selection_action(key(KeyCode::Right)),
            Some(Action::NextChild)
        );
        assert_eq!(
            topological_selection_action(key(KeyCode::Enter)),
            Some(Action::SubmitTopological)
        );
        assert_eq!(
            topological_selection_action(key(KeyCode::Esc)),
            Some(Action::CancelTopological)
        );
        assert_eq!(topological_selection_action(key(KeyCode::Char('j'))), None);
    }

    #[test]
    fn diagnostic_inputs_replay_only_read_only_actions() {
        let mut app = App::new(1);
        assert_eq!(diagnostic_action(diagnostic_key('j'), &app), Some(Action::MoveDown));
        assert_eq!(diagnostic_action(diagnostic_key('l'), &app), Some(Action::ScrollRight));
        assert_eq!(diagnostic_action(diagnostic_key('G'), &app), Some(Action::Last));
        assert_eq!(
            diagnostic_action(diagnostic_key('u'), &app),
            None,
            "undo is not replayed"
        );
        for key in ['2', '@'] {
            assert_eq!(
                diagnostic_action(diagnostic_key(key), &app),
                None,
                "neither time-travel mode is replayed by read-only diagnostics"
            );
        }

        app.actions_expanded = true;
        assert_eq!(
            diagnostic_action(diagnostic_key('b'), &app),
            None,
            "repository-changing submenu actions are not replayed"
        );
    }

    #[test]
    fn shift_p_pushes_directly_and_preserves_the_tree_parent_shortcut() {
        for key in [
            KeyEvent::new(KeyCode::Char('P'), KeyModifiers::NONE),
            KeyEvent::new(KeyCode::Char('p'), KeyModifiers::SHIFT),
        ] {
            let mut app = App::new(1);
            app.state = State::Complete;
            app.set_active_branch(Some("topic".into()));
            for focus in [None, Some(ChangePane::Worktree)] {
                app.changes_focus = focus;
                let action = app_action(key, &app).expect("Shift-P is a direct shortcut");
                assert_eq!(
                    app.update(action),
                    vec![Effect::Push("topic".into())],
                    "Shift-P pushes from history and Worktree without a prefix"
                );
            }
            app.changes_focus = Some(ChangePane::Tree);
            assert_eq!(
                app_action(key, &app),
                Some(Action::CycleChangesParent),
                "Tree retains its local comparison-parent shortcut"
            );
            app.actions_expanded = true;
            assert_eq!(app_action(key, &app), Some(Action::Push), "a Shift-P explicitly pushes");
        }
    }

    #[test]
    fn shift_h_toggles_hidden_history_from_history_and_changes() {
        for key in [
            KeyEvent::new(KeyCode::Char('H'), KeyModifiers::NONE),
            KeyEvent::new(KeyCode::Char('H'), KeyModifiers::SHIFT),
            KeyEvent::new(KeyCode::Char('h'), KeyModifiers::SHIFT),
        ] {
            let mut app = App::new(1);
            app.state = State::Complete;
            app.configure_hidden_filter(true);
            for focus in [None, Some(ChangePane::Tree), Some(ChangePane::Worktree)] {
                app.changes_focus = focus;
                for show_hidden in [false, true] {
                    app.show_hidden = show_hidden;
                    let action = app_action(key, &app).expect("Shift-H is a direct shortcut");
                    assert_eq!(
                        app.update(action),
                        vec![Effect::Reload(!show_hidden)],
                        "Shift-H toggles hidden history without a prefix from any pane"
                    );
                }
                assert_eq!(
                    app_action(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE), &app),
                    Some(Action::ScrollLeft),
                    "ordinary h still pans the focused pane"
                );
            }
        }
    }

    #[test]
    fn shift_c_toggles_changes_visibility_and_preserves_the_information_cycle() {
        for key in [
            KeyEvent::new(KeyCode::Char('C'), KeyModifiers::NONE),
            KeyEvent::new(KeyCode::Char('C'), KeyModifiers::SHIFT),
            KeyEvent::new(KeyCode::Char('c'), KeyModifiers::SHIFT),
        ] {
            for (worktree_available, mode) in [
                (true, ChangesMode::Both),
                (true, ChangesMode::Tree),
                (false, ChangesMode::Tree),
            ] {
                for focus in [None, Some(ChangePane::Tree), Some(ChangePane::Worktree)] {
                    let mut app = App::new(1);
                    app.changes_mode = Some(mode);
                    app.changes_focus = focus;
                    app.set_worktree_changes_available(worktree_available);
                    let action = app_action(key, &app).expect("Shift-C is a direct shortcut");
                    app.update(action);
                    assert_eq!(app.changes_mode, None, "one press hides every visible changes pane");
                    assert_eq!(app.changes_focus, None, "hiding changes returns focus to history");

                    let action = app_action(key, &app).expect("Shift-C works with changes hidden");
                    app.update(action);
                    assert_eq!(
                        app.changes_mode,
                        Some(if worktree_available {
                            ChangesMode::Both
                        } else {
                            ChangesMode::Tree
                        }),
                        "showing changes enables both panes, or only Tree in bare repositories"
                    );
                }
            }
        }

        let mut app = App::new(1);
        let prefix = KeyEvent::new(KeyCode::Char('?'), KeyModifiers::NONE);
        app.update(app_action(prefix, &app).expect("? opens the information group"));
        for expected in [Some(ChangesMode::Tree), None, Some(ChangesMode::Both)] {
            let key = KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE);
            app.update(app_action(key, &app).expect("? e retains the changes cycle"));
            assert_eq!(app.changes_mode, expected, "? e keeps all three display states");
            assert!(app.information_expanded, "the information group stays open");
        }
    }

    #[test]
    fn shift_applies_topology_to_directions_and_viewport_movement_to_pages() {
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        let shifted = |code| KeyEvent::new(code, KeyModifiers::SHIFT);
        let mut app = App::new(8);
        app.information_expanded = true;
        assert_eq!(
            app_action(key(KeyCode::Char('o')), &app),
            None,
            "the topo toggle is gone"
        );
        app.information_expanded = false;

        for (key, expected) in [
            (shifted(KeyCode::Up), Action::TopologicalUp),
            (shifted(KeyCode::Char('k')), Action::TopologicalUp),
            (key(KeyCode::Char('K')), Action::TopologicalUp),
            (shifted(KeyCode::Down), Action::TopologicalDown),
            (shifted(KeyCode::Char('j')), Action::TopologicalDown),
            (key(KeyCode::Char('J')), Action::TopologicalDown),
        ] {
            assert_eq!(app_action(key, &app), Some(expected));
        }

        assert_eq!(app_action(key(KeyCode::Up), &app), Some(Action::MoveUp));
        app.history_display_expanded = true;
        assert_eq!(app_action(key(KeyCode::Char('h')), &app), Some(Action::ToggleHidden));
        app.history_display_expanded = false;

        let control = |character| KeyEvent::new(KeyCode::Char(character), KeyModifiers::CONTROL);
        let control_shift =
            |character| KeyEvent::new(KeyCode::Char(character), KeyModifiers::CONTROL | KeyModifiers::SHIFT);
        for (key, expected) in [
            (key(KeyCode::PageUp), Action::PageUp),
            (key(KeyCode::PageDown), Action::PageDown),
            (control('u'), Action::HalfPageUp),
            (control('d'), Action::HalfPageDown),
            (control('b'), Action::PageUp),
            (control('f'), Action::PageDown),
            (shifted(KeyCode::PageUp), Action::PanUpBy(8)),
            (shifted(KeyCode::PageDown), Action::PanDownBy(8)),
            (control_shift('u'), Action::PanUpBy(4)),
            (control_shift('d'), Action::PanDownBy(4)),
            (control_shift('b'), Action::PanUpBy(8)),
            (control_shift('f'), Action::PanDownBy(8)),
        ] {
            assert_eq!(app_action(key, &app), Some(expected));
        }
        assert_eq!(
            app_action(KeyEvent::new(KeyCode::Char('U'), KeyModifiers::CONTROL), &app),
            Some(Action::PanUpBy(4)),
            "uppercase Ctrl paging retains its Shift meaning instead of invoking redo"
        );

        app.changes_focus = Some(ChangePane::Tree);
        app.history_display_expanded = true;
        assert_eq!(
            app_action(shifted(KeyCode::Left), &app),
            Some(Action::ScrollLeft),
            "shifted directions remain pane-local while changes are focused"
        );
        assert_eq!(
            app_action(key(KeyCode::PageUp), &app),
            Some(Action::PageUp),
            "focused panes retain their own paging"
        );

        app.changes_focus = None;
        app.show_commit = true;
        app.set_commit_bounds(2, 1);
        assert_eq!(
            app_action(key(KeyCode::PageUp), &app),
            Some(Action::PageUp),
            "overflowing commit messages retain their own paging"
        );
    }

    #[test]
    fn diagnostic_inputs_wait_for_completed_work() {
        let key = diagnostic_key('j');
        let mut inputs = VecDeque::from([key]);
        assert!(next_diagnostic_input(&mut inputs, State::Loading, false).is_none());
        assert!(next_diagnostic_input(&mut inputs, State::Complete, true).is_none());
        assert_eq!(inputs.len(), 1, "premature checks do not consume input");
        assert_eq!(next_diagnostic_input(&mut inputs, State::Complete, false), Some(key));
    }

    #[test]
    fn tree_is_direct_while_trailers_remain_scoped_to_the_view_prefix() {
        let key = KeyEvent::new(KeyCode::Char('t'), KeyModifiers::NONE);
        assert_eq!(
            action_with_shortcut_groups(key, true, false, false, false),
            Some(Action::ToggleTrailers),
            "v t retains its trailer action"
        );
        assert_eq!(
            action_with_shortcut_groups(key, false, false, false, false),
            Some(Action::ToggleRefTree),
            "plain t toggles the ref-tree"
        );
    }

    #[test]
    fn retains_the_fill_repository_only_for_repeated_viewport_navigation() {
        for action in [Action::MoveDown, Action::PageDown] {
            assert!(retains_fill_repository(KeyEventKind::Repeat, Some(&action), false));
        }
        assert!(!retains_fill_repository(
            KeyEventKind::Repeat,
            Some(&Action::MoveDown),
            true
        ));
        assert!(!retains_fill_repository(
            KeyEventKind::Press,
            Some(&Action::MoveDown),
            false
        ));
        assert!(!retains_fill_repository(
            KeyEventKind::Release,
            Some(&Action::MoveDown),
            false
        ));
        assert!(!retains_fill_repository(
            KeyEventKind::Repeat,
            Some(&Action::ScrollRight),
            false
        ));
        assert!(!retains_fill_repository(
            KeyEventKind::Repeat,
            Some(&Action::ToggleDate),
            false
        ));
    }

    #[test]
    fn enhanced_keyboard_reports_repeats_for_printable_navigation_keys() {
        let flags = keyboard_enhancement_flags();
        assert!(
            flags.contains(KeyboardEnhancementFlags::REPORT_EVENT_TYPES),
            "enhanced input distinguishes presses, repeats, and releases"
        );
        assert!(
            flags.contains(KeyboardEnhancementFlags::REPORT_ALL_KEYS_AS_ESCAPE_CODES),
            "printable navigation and standalone modifiers must use enhanced input"
        );
    }

    #[test]
    fn mouse_modifiers_restore_shift_state_without_keyboard_release_events() {
        let mouse = |modifiers| {
            TerminalEvent::Mouse(crossterm::event::MouseEvent {
                kind: MouseEventKind::Moved,
                column: 2,
                row: 3,
                modifiers,
            })
        };
        let mut shift = HeldModifier::new(KeyModifiers::SHIFT);
        assert!(
            shift.update(&mouse(KeyModifiers::SHIFT), true),
            "Shift-motion enables the selected-row preview"
        );
        assert!(
            !shift.update(&mouse(KeyModifiers::NONE), true),
            "motion without Shift clears a release missed outside the terminal"
        );
        assert!(
            !shift.update(&mouse(KeyModifiers::SHIFT), false),
            "unfocused input cannot start a preview"
        );
    }

    #[test]
    fn held_shift_preview_requires_enhanced_input_and_tracks_both_shift_keys() {
        let key = |shift, kind| {
            TerminalEvent::Key(KeyEvent::new_with_kind(
                KeyCode::Modifier(shift),
                KeyModifiers::SHIFT,
                kind,
            ))
        };
        let mut shift = HeldModifier::new(KeyModifiers::SHIFT);
        let left = key(ModifierKeyCode::LeftShift, KeyEventKind::Press);
        assert!(
            !shift.update(&left, false),
            "legacy keyboard input cannot enable the preview"
        );
        assert!(
            shift.update(&left, true),
            "pressing Shift enables the preview immediately"
        );
        assert!(
            shift.update(&key(ModifierKeyCode::LeftShift, KeyEventKind::Repeat), true),
            "repeats do not toggle the preview"
        );
        assert!(shift.update(&key(ModifierKeyCode::RightShift, KeyEventKind::Press), true));
        assert!(
            shift.update(&key(ModifierKeyCode::LeftShift, KeyEventKind::Release), true),
            "releasing one Shift keeps the preview while the other is held"
        );
        assert!(
            shift.update(&TerminalEvent::Resize(80, 24), true),
            "resize retains held modifiers"
        );
        assert!(
            !shift.update(&key(ModifierKeyCode::RightShift, KeyEventKind::Release), true),
            "releasing the last Shift clears the preview even if its event still carries the Shift flag"
        );
        let app = App::new(1);
        assert_eq!(
            app_action(
                KeyEvent::new(KeyCode::Modifier(ModifierKeyCode::LeftShift), KeyModifiers::SHIFT),
                &app
            ),
            None,
            "holding Shift alone remains a display-only action"
        );
    }

    #[test]
    fn held_shift_preview_recovers_after_focus_and_nested_input() {
        let mut shift = HeldModifier::new(KeyModifiers::SHIFT);
        let shifted = TerminalEvent::Key(KeyEvent::new(KeyCode::Up, KeyModifiers::SHIFT));
        assert!(
            shift.update(&shifted, true),
            "a shifted key recovers a press received outside this input loop"
        );
        assert!(
            shift.update(
                &TerminalEvent::Key(KeyEvent::new_with_kind(
                    KeyCode::Up,
                    KeyModifiers::SHIFT,
                    KeyEventKind::Release
                )),
                true
            ),
            "releasing a navigation key does not release Shift"
        );
        assert!(
            !shift.update(&TerminalEvent::FocusLost, true),
            "lost focus clears the preview"
        );
        assert!(!shift.update(&shifted, false), "unfocused input cannot reenable it");
        assert!(
            !shift.update(&TerminalEvent::FocusGained, true),
            "focus alone does not restore stale modifiers"
        );
        assert!(shift.update(&shifted, true));
        assert!(
            !shift.update(
                &TerminalEvent::Key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)),
                true
            ),
            "an unshifted key corrects a release consumed by another input loop"
        );
        assert!(shift.update(&shifted, true));
        assert!(
            !shift.update(
                &TerminalEvent::Key(KeyEvent::new_with_kind(
                    KeyCode::Modifier(ModifierKeyCode::LeftShift),
                    KeyModifiers::NONE,
                    KeyEventKind::Release
                )),
                true
            ),
            "a standalone release also clears an inferred press"
        );
    }

    #[test]
    fn alt_hover_and_shift_preview_track_modifiers_independently() {
        let mut shift = HeldModifier::new(KeyModifiers::SHIFT);
        let mut alt = HeldModifier::new(KeyModifiers::ALT);
        let mut update = |event, enabled| (shift.update(&event, enabled), alt.update(&event, enabled));
        let key = |code, modifiers, kind| TerminalEvent::Key(KeyEvent::new_with_kind(code, modifiers, kind));
        let mouse = |modifiers| {
            TerminalEvent::Mouse(crossterm::event::MouseEvent {
                kind: MouseEventKind::Moved,
                column: 2,
                row: 3,
                modifiers,
            })
        };
        let left_alt = KeyCode::Modifier(ModifierKeyCode::LeftAlt);
        let right_alt = KeyCode::Modifier(ModifierKeyCode::RightAlt);
        let both = KeyModifiers::SHIFT | KeyModifiers::ALT;
        for kind in [KeyEventKind::Press, KeyEventKind::Repeat] {
            assert_eq!(
                update(key(left_alt, KeyModifiers::ALT, kind), true),
                (false, true),
                "Option enables hover without enabling the selected-row preview"
            );
        }
        assert_eq!(
            update(
                key(KeyCode::Modifier(ModifierKeyCode::LeftShift), both, KeyEventKind::Press),
                true
            ),
            (true, true),
            "Shift can enable its preview while Alt remains held"
        );
        assert_eq!(update(key(right_alt, both, KeyEventKind::Press), true), (true, true));
        assert_eq!(
            update(key(left_alt, both, KeyEventKind::Release), true),
            (true, true),
            "releasing one Option key retains hover while the other is held"
        );
        assert_eq!(
            update(key(right_alt, both, KeyEventKind::Release), true),
            (true, false),
            "the final Option release restores Shift preview even if its event still carries Alt"
        );
        assert_eq!(
            update(mouse(KeyModifiers::ALT), true),
            (false, true),
            "mouse reporting recovers Alt and a missed Shift release without enhanced keyboard events"
        );
        assert_eq!(
            update(TerminalEvent::Resize(80, 24), true),
            (false, true),
            "resize retains Alt inferred from mouse movement"
        );
        assert_eq!(update(TerminalEvent::FocusLost, true), (false, false));
        assert_eq!(update(TerminalEvent::FocusGained, true), (false, false));
        assert_eq!(update(mouse(KeyModifiers::SHIFT), true), (true, false));
        assert_eq!(
            update(mouse(KeyModifiers::ALT), false),
            (false, false),
            "unfocused or suspended input clears both modifiers"
        );
        assert_eq!(
            update(key(KeyCode::Down, KeyModifiers::ALT, KeyEventKind::Press), true),
            (false, true),
            "an Alt-modified key recovers a press received outside the input loop"
        );
        assert_eq!(
            update(key(left_alt, KeyModifiers::NONE, KeyEventKind::Release), true),
            (false, false),
            "standalone Option release also clears an inferred press"
        );
        let app = App::new(1);
        for code in [left_alt, right_alt] {
            assert_eq!(
                app_action(KeyEvent::new(code, KeyModifiers::ALT), &app),
                None,
                "Option alone is display-only"
            );
        }
        assert_eq!(
            app_action(KeyEvent::new(KeyCode::Down, KeyModifiers::ALT), &app),
            Some(Action::MoveDown),
            "Alt-modified navigation retains its ordinary action"
        );
    }

    #[test]
    fn key_releases_do_not_cancel_suspended_operations() {
        let key = |kind| TerminalEvent::Key(KeyEvent::new_with_kind(KeyCode::Char('t'), KeyModifiers::NONE, kind));
        assert!(is_key_press(&key(KeyEventKind::Press)));
        assert!(is_key_press(&key(KeyEventKind::Repeat)));
        assert!(!is_key_press(&key(KeyEventKind::Release)));
    }

    #[test]
    fn force_push_retry_accepts_enter_or_escape_and_ignores_other_input() {
        let key = |code| TerminalEvent::Key(KeyEvent::new(code, KeyModifiers::NONE));
        assert_eq!(push_retry_input(&key(KeyCode::Enter)), Some(PushRetryInput::Retry));
        assert_eq!(push_retry_input(&key(KeyCode::Esc)), Some(PushRetryInput::Cancel));
        assert_eq!(push_retry_input(&key(KeyCode::Char('j'))), Some(PushRetryInput::Ignore));
        assert_eq!(push_retry_input(&key(KeyCode::Char('q'))), None, "quit still works");
        assert_eq!(
            push_retry_input(&TerminalEvent::Key(KeyEvent::new(
                KeyCode::Char('c'),
                KeyModifiers::CONTROL
            ))),
            None,
            "forced quit still works"
        );
    }

    #[test]
    fn materialized_rebases_allow_inspection_and_path_discard_but_block_history_changes() {
        for action in [
            Action::MoveDown,
            Action::CycleDuplicate,
            Action::ToggleChangesFocus,
            Action::ToggleChangesVisibility,
            Action::ToggleCommit,
            Action::ToggleCommitFullscreen,
            Action::ToggleActions,
            Action::ToggleViewport,
            Action::PositionSelection(app::ViewportPosition::Center),
            Action::Refresh,
            Action::ToggleHidden,
            Action::ToggleRefTree,
            Action::Copy,
            Action::ForceQuit,
        ] {
            assert!(action_allowed_during_rebase_continuation(Some(&action), false));
        }
        for action in [
            Action::Undo,
            Action::Redo,
            Action::Amend,
            Action::Spill,
            Action::Delete,
            Action::Rebase,
            Action::TimeTravel { stash: false },
            Action::TimeTravel { stash: true },
            Action::VerifySignatures,
        ] {
            assert!(
                !action_allowed_during_rebase_continuation(Some(&action), false),
                "{action:?} cannot invalidate a materialized rebase"
            );
        }
        assert!(
            action_allowed_during_rebase_continuation(Some(&Action::Quit), false),
            "history q always remains available"
        );
        for action in [Action::OpenDiff, Action::Cancel, Action::Quit, Action::Delete] {
            assert!(
                action_allowed_during_rebase_continuation(Some(&action), true),
                "{action:?} retains its changes-pane behavior"
            );
        }
        assert!(
            !action_allowed_during_rebase_continuation(Some(&Action::OpenDiff), false),
            "history Enter is reserved for continuation"
        );
        assert!(
            action_allowed_during_rebase_continuation(Some(&Action::OpenStructuralDiff), false),
            "Shift+Enter inspects history without continuing the rebase"
        );
        assert!(
            !action_allowed_during_rebase_continuation(Some(&Action::Cancel), false),
            "history Escape is reserved for stopping"
        );
    }

    #[test]
    fn builtin_diff_mouse_wheels_scroll_and_respect_viewport_bounds() {
        let diff = BuiltInDiff::new(
            "patch".into(),
            (0..80_000).map(|index| format!("line {index:010}").into()).collect(),
        );
        let view = DiffView::Patch(&diff);
        let area = Rect::new(4, 3, 8, 7);
        let mouse = MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: 5,
            row: 5,
            modifiers: KeyModifiers::NONE,
        };
        for (kind, expected) in [
            (MouseEventKind::ScrollUp, (69_999, 3)),
            (MouseEventKind::ScrollDown, (70_001, 3)),
            (MouseEventKind::ScrollLeft, (70_000, 0)),
            (MouseEventKind::ScrollRight, (70_000, 7)),
        ] {
            assert_eq!(
                view.mouse(MouseEvent { kind, ..mouse }, area, 70_000, 3),
                Some(expected),
                "wheels navigate both axes beyond the terminal scroll integer limit"
            );
        }
        assert_eq!(
            view.mouse(
                MouseEvent {
                    kind: MouseEventKind::ScrollUp,
                    ..mouse
                },
                area,
                0,
                0
            ),
            Some((0, 0)),
            "upward scrolling stops at the beginning"
        );
        let max = view.max_offset(5);
        assert_eq!(
            view.mouse(mouse, area, max, 7),
            Some((max, 7)),
            "downward scrolling stops at the end"
        );
        for (column, row) in [
            (area.x - 1, area.y),
            (area.right(), area.y),
            (area.x, area.y - 1),
            (area.x, area.bottom()),
        ] {
            assert!(
                view.mouse(MouseEvent { column, row, ..mouse }, area, 10, 0).is_none(),
                "events outside the diff, including the worktree picker, do not scroll it"
            );
        }
        assert!(
            view.mouse(
                MouseEvent {
                    kind: MouseEventKind::Moved,
                    ..mouse
                },
                area,
                10,
                0
            )
            .is_none(),
            "pointer movement does not scroll the diff"
        );
        assert!(
            view.mouse(
                MouseEvent {
                    kind: MouseEventKind::Down(MouseButton::Left),
                    ..mouse
                },
                area,
                10,
                0
            )
            .is_none(),
            "patch contents do not create file-tree links"
        );
    }

    #[test]
    fn shift_switches_mouse_scrolling_from_viewport_to_cursor_navigation() {
        assert_eq!(
            mouse_scroll_action(MouseEventKind::ScrollUp, KeyModifiers::NONE, 4, false),
            Some(Action::PanUpBy(4))
        );
        assert_eq!(
            mouse_scroll_action(MouseEventKind::ScrollDown, KeyModifiers::SHIFT, 3, false),
            Some(Action::MoveDownBy(3))
        );
        assert_eq!(
            mouse_scroll_action(MouseEventKind::ScrollLeft, KeyModifiers::NONE, 1, false),
            Some(Action::ScrollLeft)
        );
        assert_eq!(
            mouse_scroll_action(MouseEventKind::ScrollRight, KeyModifiers::SHIFT, 1, false),
            Some(Action::ScrollRight)
        );
        assert_eq!(
            mouse_scroll_action(MouseEventKind::ScrollUp, KeyModifiers::NONE, 2, true),
            Some(Action::MoveUpBy(2)),
            "focused changes retain cursor navigation"
        );
        assert_eq!(
            mouse_scroll_action(MouseEventKind::Moved, KeyModifiers::NONE, 1, false),
            None
        );
        assert!(repeats_viewport(
            &mouse_scroll_action(MouseEventKind::ScrollDown, KeyModifiers::NONE, 2, false)
                .expect("vertical scrolling has an action")
        ));
        assert!(!repeats_viewport(
            &mouse_scroll_action(MouseEventKind::ScrollRight, KeyModifiers::NONE, 1, false)
                .expect("horizontal scrolling has an action")
        ));
    }

    #[test]
    fn copies_parsed_author_bytes_without_validation() {
        let author = app::Author {
            name: b"Author > Name".as_bstr(),
            email: b"author<@example.com".as_bstr(),
        };

        assert_eq!(
            actor_bytes(&author),
            b"Author > Name <author<@example.com>",
            "parsed author bytes are copied even if they aren't valid serialization tokens"
        );
    }

    #[test]
    fn rendering_is_reactive_and_capped_while_streaming() {
        assert!(
            !history_is_ready_to_draw(State::Loading, 0),
            "the initial empty frame remains outside terminal scrollback"
        );
        assert!(
            history_is_ready_to_draw(State::Loading, 1),
            "the first commit makes loading history renderable"
        );
        assert!(
            history_is_ready_to_draw(State::Computing, 0),
            "an empty completed traversal remains renderable"
        );
        assert!(
            !should_draw(false, false, Duration::MAX),
            "clean frames are never redrawn"
        );
        assert!(
            should_draw(true, false, Duration::ZERO),
            "idle changes redraw immediately"
        );
        assert!(
            !should_draw(true, true, FRAME_INTERVAL.saturating_sub(Duration::from_nanos(1))),
            "streaming frames wait for the 60 fps deadline"
        );
        assert!(
            should_draw(true, true, FRAME_INTERVAL),
            "streaming frames draw at the deadline"
        );
        assert_eq!(
            poll_timeout(false, 0, false, Duration::ZERO, None),
            None,
            "idle waits reactively for terminal input"
        );
        assert_eq!(
            poll_timeout(true, EVENT_BATCH_SIZE, true, Duration::ZERO, None),
            Some(Duration::ZERO),
            "saturated history batches keep processing"
        );
        assert_eq!(
            poll_timeout(true, 1, true, Duration::from_millis(10), None),
            Some(FRAME_INTERVAL.saturating_sub(Duration::from_millis(10))),
            "dirty streaming frames wait only until their deadline"
        );
        assert_eq!(
            poll_timeout(false, 0, false, Duration::ZERO, Some(REPEAT_IDLE)),
            Some(REPEAT_IDLE),
            "repeat-idle restoration wakes an otherwise idle event loop"
        );
        assert_eq!(
            poll_timeout(true, 1, true, Duration::from_millis(10), Some(REPEAT_IDLE)),
            Some(FRAME_INTERVAL.saturating_sub(Duration::from_millis(10))),
            "the earlier frame deadline takes precedence over repeat-idle restoration"
        );
    }

    #[test]
    fn repainting_wide_emoji_keeps_terminal_columns_aligned() -> gix_testtools::Result {
        for symbol in ["✔️", "👯‍♂️", "⚠️"] {
            let mut output = Vec::new();
            {
                let mut terminal = ratatui::Terminal::with_options(
                    CrosstermBackend::new(&mut output),
                    TerminalOptions {
                        viewport: Viewport::Fixed(Rect::new(0, 0, 20, 1)),
                    },
                )?;
                // A changes pane left text in both cells that the emoji will cover.
                terminal
                    .get_frame()
                    .render_widget("abcdefghijklmnop", Rect::new(0, 0, 20, 1));
                prepare_terminal_frame(&mut terminal.get_frame());
                terminal.apply_buffer_with_cursor(None)?;
                terminal
                    .get_frame()
                    .render_widget(format!("{symbol}  ● row"), Rect::new(4, 0, 16, 1));
                prepare_terminal_frame(&mut terminal.get_frame());
                terminal.apply_buffer_with_cursor(None)?;
            }
            let output = String::from_utf8(output)?;
            let (_, following) = output.rsplit_once(symbol).expect("the wide emoji was emitted");
            assert!(
                following.starts_with("\u{1b}[1;7H"),
                "after {symbol:?}, the cursor must move past both columns before writing the row: {following:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn terminal_resize_is_applied_before_visible_rows_are_selected() -> gix_testtools::Result {
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 2))?;
        terminal.backend_mut().resize(80, 20);

        assert_eq!(terminal.get_frame().area().height, 2, "the cached frame is still short");
        assert_eq!(
            resized_terminal_area(&mut terminal)?.height,
            20,
            "the metadata pass sees every row that the next frame can draw"
        );
        Ok(())
    }

    #[test]
    fn starts_worktree_watching_for_the_combined_view() {
        assert!(worktree_watcher_needed(false, Some(ChangesMode::Both)));
        assert!(!worktree_watcher_needed(false, Some(ChangesMode::Tree)));
        assert!(!worktree_watcher_needed(false, None));
        assert!(!worktree_watcher_needed(true, Some(ChangesMode::Both)));
    }

    #[test]
    fn a_clean_worktree_releases_status_and_rediscovers_a_submodule_commit() -> gix_error::TestResult {
        use gix::notify::{CoverageStatus, Scope};

        let fixture = gix_testtools::scripted_fixture_writable("create_commit.sh")?;
        let root = fixture.path();
        gix_testtools::git(root, "-c protocol.file.allow=always submodule add -q ./ child")?;
        gix_testtools::git(root, "commit -qm 'record submodule' -- .gitmodules child")?;
        let repo = test_repository::open(root)?;
        let mut monitor = FilesystemMonitor::new(&repo, Default::default())?;
        let startup = monitor.service(Instant::now(), || Ok(repo.clone()));
        assert!(startup.errors.is_empty(), "project watches start: {:?}", startup.errors);
        let mut pool = LineDiffPool::new(root, false, 1);
        let dirty = monitor.refresh_changes(&repo, true, None, &mut pool)?;
        assert!(
            !dirty.paths.is_empty() && monitor.status.is_some(),
            "dirty status is retained"
        );
        gix_testtools::git(root, "restore --staged --worktree tracked")?;
        std::fs::remove_file(root.join("untracked"))?;
        let clean = monitor.refresh_changes(&repo, true, Some(&dirty), &mut pool)?;
        assert!(
            clean.paths.is_empty() && monitor.status.is_none(),
            "an empty snapshot releases the handle even with an initialized submodule"
        );
        // Drain setup and cleanup events before asking what the submodule commit invalidates.
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut quiet_since = Instant::now();
        loop {
            let outcome = monitor.service(Instant::now(), || Ok(repo.clone()));
            assert!(
                outcome.errors.is_empty(),
                "settling watches succeeds: {:?}",
                outcome.errors
            );
            if outcome.coverage != CoverageStatus::Healthy || !outcome.changes.is_empty() {
                quiet_since = Instant::now();
            } else if quiet_since.elapsed() >= Duration::from_millis(350) {
                break;
            }
            assert!(Instant::now() < deadline, "checkout and submodule watches settle");
            std::thread::sleep(Duration::from_millis(10));
        }
        gix_testtools::git(root.join("child"), "commit -qm 'advance HEAD' --allow-empty")?;
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            let outcome = monitor.service(Instant::now(), || Ok(repo.clone()));
            assert!(
                outcome.errors.is_empty(),
                "servicing the checkout succeeds: {:?}",
                outcome.errors
            );
            if match outcome.changes.worktree {
                Some(Scope::All) => true,
                Some(Scope::Paths(paths)) => paths.iter().any(|p| p.path == "child"),
                None => false,
            } {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "the project reports the gitlink without a manual refresh"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let dirty = monitor.refresh_changes(&repo, false, Some(&clean), &mut pool)?;
        assert!(
            matches!(dirty.paths.as_slice(), [row] if row.path == "child"),
            "the changes pane shows the submodule"
        );
        assert!(monitor.status.is_some(), "the checkout is subscribed again");
        Ok(())
    }

    #[test]
    fn worktree_monitor_preserves_options_and_skips_unchanged_coverage() -> gix_error::TestResult {
        let fixture = gix_testtools::scripted_fixture_read_only("history.sh")?;
        for all_worktrees in [false, true] {
            let options = gix::notify::Options {
                all_worktrees,
                worktree_filter: Some(Vec::new()),
                additional_paths: vec![gix::notify::InvalidationPath {
                    id: gix::notify::InvalidationId(1),
                    path: fixture.join("application-state"),
                    changes: gix::notify::Changes::index(),
                }],
                worktree_coverage: Some(gix::notify::WorktreeCoverage::All),
                metadata_debounce: Duration::from_millis(42),
                max_latency: Duration::from_millis(84),
                retry_interval: Duration::from_secs(2),
                thread_pool: Some(gix::parallel::ThreadPool::new(2, None)?),
                ..Default::default()
            };
            let initial = FilesystemMonitor::new(&test_repository::open(&fixture)?, options)?;
            let options = initial.repository.options().clone();
            let mut monitor = Some(initial);
            sync_worktree_monitor(&mut monitor, true, false, || {
                panic!("unchanged coverage must not reopen")
            })?;
            assert_eq!(
                monitor
                    .as_ref()
                    .expect("unchanged monitoring remains active")
                    .repository
                    .options()
                    .worktree_coverage,
                options.worktree_coverage,
                "enabling an already enabled monitor preserves its selected coverage"
            );
            let mut opens = 0;
            for enabled in [false, true] {
                sync_worktree_monitor(&mut monitor, enabled, false, || {
                    opens += 1;
                    test_repository::open(&fixture)
                })?;
                let actual = monitor
                    .as_ref()
                    .expect("successful replacement restores monitoring")
                    .repository
                    .options();
                assert_eq!(
                    actual.thread_pool.as_ref().map(gix::parallel::ThreadPool::size),
                    Some(2),
                    "coverage transitions preserve the shared worker budget"
                );
                assert_eq!(
                    actual.worktree_coverage,
                    enabled.then_some(gix::notify::WorktreeCoverage::ExcludeIgnoredFiles),
                    "enabling excludes ignored file notifications; disabling removes worktree coverage"
                );
                assert_eq!(
                    (
                        actual.metadata,
                        actual.all_worktrees,
                        &actual.worktree_filter,
                        &actual.additional_paths,
                        actual.metadata_debounce,
                        actual.max_latency,
                        actual.retry_interval,
                    ),
                    (
                        options.metadata,
                        options.all_worktrees,
                        &options.worktree_filter,
                        &options.additional_paths,
                        options.metadata_debounce,
                        options.max_latency,
                        options.retry_interval,
                    ),
                    "coverage transitions preserve every other configured option"
                );
                sync_worktree_monitor(&mut monitor, enabled, false, || {
                    panic!("repeating a coverage selection must not reopen")
                })?;
            }
            assert_eq!(opens, 2, "only actual coverage transitions open a fresh repository");
        }
        Ok(())
    }

    #[test]
    fn worktree_monitor_keeps_coverage_when_reopening_fails() -> gix_error::TestResult {
        let fixture = gix_testtools::scripted_fixture_read_only("history.sh")?;
        let initial = FilesystemMonitor::new(&test_repository::open(&fixture)?, Default::default())?;
        let layout = initial.repository.layout().clone();
        let mut monitor = Some(initial);
        let err = sync_worktree_monitor(&mut monitor, false, false, || bail!(message("repository unavailable")))
            .expect_err("the failed reopen is propagated");
        assert!(
            format!("{err:#}").contains("repository unavailable"),
            "the reopen failure retains its cause"
        );
        let monitor = monitor.expect("reopen failure leaves the old monitor in its slot");
        assert_eq!(
            monitor.repository.layout(),
            &layout,
            "a failed reopen preserves the layout"
        );
        assert_eq!(
            monitor.repository.options().worktree_coverage,
            Some(gix::notify::WorktreeCoverage::ExcludeIgnoredFiles),
            "a failed reopen preserves coverage"
        );
        Ok(())
    }

    #[test]
    fn worktree_monitor_keeps_preview_unmonitored() -> gix_error::TestResult {
        let mut monitor = None;
        for enabled in [false, true] {
            for repository_changed in [false, true] {
                sync_worktree_monitor(&mut monitor, enabled, repository_changed, || {
                    panic!("preview mode must not reopen for monitoring")
                })?;
                assert!(monitor.is_none(), "preview mode never creates a monitor");
            }
        }
        Ok(())
    }

    #[test]
    fn worktree_monitor_construction_failure_leaves_an_empty_slot() -> gix_error::TestResult {
        let fixture = gix_testtools::scripted_fixture_read_only("history.sh")?;
        let mut monitor = Some(FilesystemMonitor::new(
            &test_repository::open(&fixture)?,
            Default::default(),
        )?);
        // Isolated opens cannot expand '~': dependency discovery fails only when constructing the monitor.
        let repository = test_repository::open_with(&fixture, ["core.excludesFile=~/ignore"])?;
        let err = sync_worktree_monitor(&mut monitor, false, false, || Ok(repository))
            .expect_err("invalid monitoring dependencies prevent replacement construction");
        assert!(
            format!("{err:#}").contains("could not create replacement filesystem monitor"),
            "the error comes from construction, not reopening"
        );
        assert!(
            monitor.is_none(),
            "construction failure cannot restore the dropped monitor"
        );
        Ok(())
    }

    #[test]
    fn worktree_monitor_recovery_replaces_even_disabled_coverage() -> gix_error::TestResult {
        let fixture = gix_testtools::scripted_fixture_read_only("history.sh")?;
        let repository = test_repository::open(&fixture)?;
        for worktree_coverage in [None, Some(gix::notify::WorktreeCoverage::ExcludeIgnoredFiles)] {
            let mut monitor = Some(FilesystemMonitor::new(
                &repository,
                gix::notify::Options {
                    worktree_coverage,
                    ..Default::default()
                },
            )?);
            let mut recovered = test_repository::open_with(repository.common_dir(), ["core.bare=true"])?;
            recovered.set_workdir(None)?;
            sync_worktree_monitor(&mut monitor, false, true, || Ok(recovered))?;
            let monitor = monitor.expect("successful recovery restores monitoring");
            assert_eq!(
                monitor.repository.layout().worktree,
                None,
                "recovery replaces the checkout layout"
            );
            assert_eq!(
                monitor.repository.options().worktree_coverage,
                None,
                "common-repository recovery always disables worktree coverage"
            );
        }
        Ok(())
    }

    #[test]
    fn status_redraws_require_a_view_that_can_consume_them() {
        let mut app = App::new(2);
        app.changes_mode = Some(ChangesMode::Both);
        app.state = State::Loading;
        assert!(
            !worktree_status_visible(&app, false),
            "initial loading must keep receiving history"
        );
        app.state = State::Complete;
        assert!(
            worktree_status_visible(&app, false),
            "the combined view consumes status"
        );
        assert!(
            !worktree_status_visible(&app, true),
            "ref-tree draws cannot consume pending status"
        );
        app.changes_suppressed = true;
        assert!(
            !worktree_status_visible(&app, false),
            "suppressed panes cannot consume pending status"
        );
        app.changes_suppressed = false;
        app.changes_mode = Some(ChangesMode::Tree);
        assert!(
            !worktree_status_visible(&app, false),
            "tree-only views leave worktree status pending"
        );
    }

    #[test]
    fn hidden_status_and_presentation_retries_preserve_monitor_service_deadlines() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("history.sh")?;
        let repository = test_repository::open(fixture.path())?;
        let mut monitor = FilesystemMonitor::new(&repository, Default::default())?;
        monitor.status = Some(monitor.repository.worktree_status(&repository, Default::default())?);
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let outcome = monitor.service(Instant::now(), || Ok(repository.clone()));
            assert!(outcome.errors.is_empty(), "watch registration succeeds");
            if worktree_monitor_timeout(&monitor, false, None, Instant::now()) != Some(Duration::ZERO) {
                break;
            }
            assert!(Instant::now() < deadline, "watch registration settles");
            std::thread::sleep(Duration::from_millis(10));
        }
        let now = Instant::now();
        let service = monitor.repository.next_timeout(now);
        assert_eq!(
            worktree_monitor_timeout(&monitor, true, None, now),
            Some(Duration::ZERO),
            "the initial snapshot is dirty"
        );
        assert_eq!(
            worktree_monitor_timeout(&monitor, false, None, now),
            service,
            "hidden consumers only service watches"
        );
        assert_eq!(
            worktree_monitor_timeout(&monitor, false, Some(now), now),
            service,
            "hidden expired retries do not spin"
        );
        assert_eq!(
            worktree_monitor_timeout(&monitor, true, Some(now + Duration::from_secs(5)), now),
            service,
            "presentation retry gates the dirty snapshot, preserving native polling"
        );
        assert_eq!(
            worktree_monitor_timeout(&monitor, true, Some(now), now),
            Some(Duration::ZERO),
            "visible retries run at their deadline"
        );
        Ok(())
    }

    #[test]
    fn restores_changed_path_selection_after_reordering() {
        let path = |path: &str| PathChange {
            kind: ChangeKind::Modified,
            group: ChangeGroup::Unstaged,
            source: None,
            path: path.into(),
            lines: None,
        };
        let previous = Changes {
            paths: ["a", "b", "selected"].into_iter().map(path).collect(),
            ..Changes::default()
        };
        let mut view = app::ChangesView::default();
        view.selected = 2;
        view.offset = 1;
        let remembered = remembered_change_selection(&view, Some(&previous));
        let refreshed = Changes {
            paths: ["x", "y", "z", "selected"].into_iter().map(path).collect(),
            ..Changes::default()
        };

        restore_change_selection(&mut view, &refreshed, remembered);

        assert_eq!(view.selected, 3, "the same path remains selected");
        assert_eq!(view.offset, 2, "the path retains its relative viewport row");
    }

    #[test]
    fn partial_cache_invalidation_can_escalate_to_a_full_refresh() {
        let mut changes = Some((WORKTREE_STATUS_CURRENT, Changes::default()));
        mark_worktree_snapshot_pending(&mut changes);
        assert_eq!(
            changes.as_ref().map(|(marker, _)| *marker),
            Some(WORKTREE_STATUS_PARTIAL)
        );
        assert!(
            invalidate_worktree_changes(&mut changes),
            "application operations supersede pending scopes"
        );
        mark_worktree_snapshot_pending(&mut changes);
        assert_eq!(changes.as_ref().map(|(marker, _)| *marker), Some(WORKTREE_STATUS_FULL));
        assert!(
            !invalidate_worktree_changes(&mut changes),
            "repeated invalidations coalesce"
        );
    }

    #[test]
    fn todo_progress_appears_at_three_hundred_milliseconds() {
        assert!(!todo_progress_visible(Duration::from_millis(299)));
        assert!(todo_progress_visible(TODO_PROGRESS_DELAY));
    }

    #[test]
    fn fast_time_travel_draws_the_first_and_latest_rebased_commits() -> TestResult {
        let ids = [
            gix::ObjectId::Sha1([1; 20]),
            gix::ObjectId::Sha1([2; 20]),
            gix::ObjectId::Sha1([3; 20]),
        ];
        let mut rendered = Vec::new();

        run_with_rebase_selection(
            |report| {
                for id in ids {
                    report(id);
                }
                Ok(())
            },
            |id| {
                rendered.push(id);
                Ok(())
            },
        )?;

        assert_eq!(rendered.first(), Some(&ids[0]), "the first completed rebase is drawn");
        assert_eq!(rendered.last(), Some(&ids[2]), "the latest completed rebase is drawn");
        Ok(())
    }

    #[test]
    fn slow_time_travel_draws_every_rebased_selection() -> TestResult {
        let ids = [gix::ObjectId::Sha1([1; 20]), gix::ObjectId::Sha1([2; 20])];
        let mut rendered = Vec::new();

        run_with_rebase_selection(
            |report| {
                for id in ids {
                    report(id);
                    std::thread::sleep(FRAME_INTERVAL * 2);
                }
                Ok(())
            },
            |id| {
                rendered.push(id);
                Ok(())
            },
        )?;

        assert_eq!(rendered, ids, "slow travel renders each completed rebase");
        Ok(())
    }

    #[test]
    fn failed_animation_frame_preserves_completed_time_travel() -> TestResult {
        let completed = run_with_rebase_selection(
            |report| {
                report(gix::ObjectId::Sha1([1; 20]));
                Ok(42)
            },
            |_| Err(message("frame failed").raise()),
        )?;

        assert_eq!(completed, 42, "animation failure cannot hide a completed mutation");
        Ok(())
    }

    #[test]
    fn continuing_a_conflict_commits_the_complete_resolved_index() -> gix_testtools::Result {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let fixture = gix_testtools::scripted_fixture_writable("rebase_conflict.sh")?;
        let git = |args: &[&str]| gix_testtools::git_command(fixture.path()).args(args).output();
        #[cfg(unix)]
        let conflict_path = ":(glob)*";
        #[cfg(not(unix))]
        let conflict_path = "file";
        let deleted_path = "deleted-conflict";
        std::fs::write(fixture.path().join(conflict_path), b"conflict base\n")?;
        std::fs::write(fixture.path().join(deleted_path), b"delete base\n")?;
        assert!(
            git(&["--literal-pathspecs", "add", "--", conflict_path, deleted_path,])?
                .status
                .success()
        );
        assert!(git(&["commit", "-qm", "conflict base"])?.status.success());
        assert!(git(&["checkout", "-q", "-b", "conflict-side"])?.status.success());
        std::fs::write(fixture.path().join(conflict_path), b"side\n")?;
        std::fs::write(fixture.path().join(deleted_path), b"side\n")?;
        assert!(git(&["commit", "-qam", "side"])?.status.success());
        assert!(git(&["checkout", "-q", "main"])?.status.success());
        std::fs::write(fixture.path().join(conflict_path), b"main\n")?;
        std::fs::write(fixture.path().join(deleted_path), b"main\n")?;
        assert!(git(&["commit", "-qam", "main"])?.status.success());
        assert!(
            !git(&["merge", "--no-edit", "conflict-side"])?.status.success(),
            "the fixture produces an ordinary unmerged index"
        );
        std::fs::write(fixture.path().join(conflict_path), b"resolved\n")?;
        std::fs::remove_file(fixture.path().join(deleted_path))?;
        std::fs::write(fixture.path().join("already-staged"), b"staged\n")?;
        assert!(git(&["add", "already-staged"])?.status.success());
        std::fs::write(fixture.path().join("unrelated"), b"unstaged\n")?;

        let repository = test_repository::open(fixture.path())?;
        let lock = repository.index_path().with_extension("lock");
        std::fs::write(&lock, b"")?;
        let err = stage_resolved_conflict_paths(&repository).expect_err("an existing index lock prevents staging");
        let diagnostic = err
            .downcast_any_ref::<gix::error::Message>()
            .expect("staging failures carry metadata");
        assert_eq!(
            diagnostic.message, "git add for resolved paths failed",
            "prose describes staging without repeating status or stderr"
        );
        let rendered = diagnostic.to_string();
        assert_eq!(
            rendered.matches("exit_status=").count(),
            1,
            "status appears only in metadata"
        );
        assert!(
            err.metadata_merged()["stderr"].to_string().contains("index.lock"),
            "captured stderr explains the lock failure"
        );
        std::fs::remove_file(lock)?;
        stage_resolved_conflict_paths(&repository)?;

        let index = repository.index_or_empty()?;
        assert!(
            index
                .entries()
                .iter()
                .all(|entry| entry.stage() == gix::index::entry::Stage::Unconflicted),
            "resolved paths no longer retain conflict stages"
        );
        let staged = git(&["diff", "--cached", "--name-only"])?.stdout;
        assert_eq!(
            staged.as_bstr().lines().collect::<HashSet<_>>(),
            HashSet::from([
                b"already-staged".as_slice(),
                conflict_path.as_bytes(),
                deleted_path.as_bytes(),
            ]),
            "edited and deleted resolutions join changes that were already staged"
        );

        let head = repository.head_id()?.detach();
        let parent = repository
            .find_commit(head)?
            .parent_ids()
            .next()
            .map(gix::Id::detach)
            .ok_or_raise(|| message("the conflicted commit has a parent"))?;
        let plan = edit::rebase::Plan {
            eager: Vec::new(),
            selection: None,
            base: parent,
            scope: vec![head],
            steps: vec![edit::rebase::PlanStep {
                parents: vec![edit::rebase::PlanParent::Existing(parent)],
                commit: edit::rebase::PlanCommit::Resolved(head),
                squash: Vec::new(),
            }],
            checkout: Some(edit::rebase::PlanCheckout {
                target: edit::rebase::PlanParent::Step(0),
                reference: None,
            }),
            expected_refs: Vec::new(),
        };
        let graph = HistoryGraph::for_commits(&repository, &plan.scope)?;
        let outcome = edit::rebase::perform_plan(&repository, &graph, plan)?.complete()?;
        let resolved = outcome
            .map(head)
            .ok_or_raise(|| message("the conflicted commit is retained"))?;

        let repository = test_repository::open(fixture.path())?;
        assert_eq!(repository.head_id()?, resolved, "HEAD selects the resolved commit");
        for (path, expected) in [
            (conflict_path, b"resolved\n".as_slice()),
            ("already-staged", b"staged\n"),
        ] {
            let object = format!("{resolved}:{path}");
            assert_eq!(
                git(&["show", &object])?.stdout,
                expected,
                "{path} is absorbed into HEAD"
            );
        }
        let deleted = format!("{resolved}:{deleted_path}");
        assert!(
            !git(&["cat-file", "-e", &deleted])?.status.success(),
            "a deleted conflict is absent from HEAD"
        );
        assert!(
            git(&["diff", "--cached", "--quiet"])?.status.success(),
            "the resolved commit leaves no staged changes"
        );
        assert!(
            repository
                .index_or_empty()?
                .entries()
                .iter()
                .all(|entry| entry.stage() == gix::index::entry::Stage::Unconflicted),
            "the final index has no conflict stages"
        );
        assert!(
            history::all_pins(&repository)?.iter().all(history::Pin::is_head),
            "continuing a resolved plan creates no ordinary pin for its superseded conflict checkout"
        );
        assert!(
            !git(&["ls-files", "--error-unmatch", "unrelated"])?.status.success(),
            "unrelated unstaged paths remain untouched"
        );
        Ok(())
    }

    #[test]
    fn rebase_todo_loads_metadata_for_the_entire_editable_scope() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_conflict.sh")?;
        let repository = test_repository::open(fixture.path())?;
        let scope = ["HEAD", "HEAD~1", "HEAD~2"]
            .into_iter()
            .map(|revision| Ok(repository.rev_parse_single(revision)?.detach()))
            .collect::<gix_testtools::Result<Vec<_>>>()?;
        let unloaded_author = Box::leak(Box::new(app::Author {
            name: b"".as_bstr(),
            email: b"".as_bstr(),
        }));
        let rows = scope
            .iter()
            .map(|id| {
                let commit = repository.find_commit(*id)?;
                Ok(app::Commit {
                    id: *id,
                    parent_ids: commit.parent_ids().map(gix::Id::detach).collect(),
                    committer_time: gix::date::Time::default(),
                    author_time: gix::date::Time::default(),
                    author: unloaded_author,
                    attributions: 0..0,
                    title: BString::default(),
                    metadata_loaded: false,
                    is_empty: false,
                    has_agent_marker: false,
                    is_review: false,
                    has_merge_replay: false,
                    signature: app::SignatureState::Unsigned,
                })
            })
            .collect::<gix_testtools::Result<Vec<_>>>()?;
        let mut app = App::new(1);
        app.extend_commits(rows);
        let authors = gix::parallel::OwnShared::new(gix::parallel::Mutable::new(Authors::default()));

        let commits = load_rebase_todo_commits(&repository, &mut app, &authors, &scope)?;

        assert!(app.rows.iter().all(|row| row.metadata_loaded));
        for (commit, title) in commits.iter().zip(["tip", "middle", "base"]) {
            assert!(
                commit.info.contains("author"),
                "author metadata is loaded: {}",
                commit.info
            );
            assert!(commit.info.contains(title), "the real title is loaded: {}", commit.info);
            assert!(
                !commit.info.contains("1970-01-01"),
                "missing dates never leak into the editor: {}",
                commit.info
            );
        }
        Ok(())
    }

    #[test]
    fn todo_conflict_preview_restores_persisted_history_before_redrawing() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_conflict.sh")?;
        let repo = crate::test_repository::open_with(
            fixture.path(),
            ["user.name=preview author", "user.email=preview@example.com"],
        )?;
        let before = gix_testtools::repository::snapshot(fixture.path())?;
        let authors = gix::parallel::OwnShared::new(gix::parallel::Mutable::new(Authors::default()));
        let mut graph = HistoryGraph::default();
        let history = graph.refresh(&repo, &[], &["HEAD~2".into()], false, &HashSet::new(), &authors)?;
        let mut app = App::new(usize::MAX);
        let rows = app
            .start_refresh(
                history.commits,
                &history.refs.view_tips,
                &history.refs.hidden_tips,
                false,
            )
            .ok_or_raise(|| message("the initial history computes lanes"))?;
        let (rows, lanes, elapsed) = app::compute_lanes(rows);
        app.finish_lane_computation(rows, lanes, elapsed);
        let original_rows = app.rows.iter().map(|row| row.id).collect::<Vec<_>>();
        let original_hidden = app.hidden_ids();
        let base_commit_id = repo.rev_parse_single("HEAD~2")?.detach();
        let middle_commit_id = repo.rev_parse_single("HEAD~1")?.detach();
        let tip_commit_id = repo.head_id()?.detach();
        let edit::rebase::PlanPerform::Conflict(conflict) = edit::rebase::perform_plan(
            &repo,
            &graph,
            edit::rebase::Plan {
                eager: Vec::new(),
                selection: None,
                base: base_commit_id,
                scope: vec![middle_commit_id, tip_commit_id],
                steps: vec![edit::rebase::PlanStep {
                    parents: vec![edit::rebase::PlanParent::Existing(base_commit_id)],
                    commit: edit::rebase::PlanCommit::Pick(tip_commit_id),
                    squash: Vec::new(),
                }],
                checkout: Some(edit::rebase::PlanCheckout {
                    target: edit::rebase::PlanParent::Step(0),
                    reference: None,
                }),
                expected_refs: edit::rebase::capture_refs(&repo, &[middle_commit_id, tip_commit_id], &[tip_commit_id])?,
            },
        )?
        else {
            return Err("the reordered history should conflict".into());
        };
        preview_todo_rebase_conflict(
            &mut app,
            &conflict,
            &authors,
            &history.refs.view_tips,
            &history.refs.hidden_tips,
        )?;
        app.arm_rebase_conflict(conflict.commit());
        app.select_commit(conflict.commit());

        assert_eq!(
            app.rows
                .get(app.selected.expect("the conflict is selected"))
                .map(|row| row.id),
            Some(conflict.commit()),
            "the displayed conflict row is the prepared result, not its original source"
        );
        assert!(
            repo.find_commit(conflict.commit()).is_err(),
            "the preview commit exists only in the suspended rebase's object memory"
        );
        assert_eq!(
            app_action(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &app),
            Some(Action::Cancel),
            "Escape discards the preview"
        );
        drop(conflict);
        discard_todo_rebase_preview(&mut app, &history.refs);

        let target = app
            .selected_tree_diff_target()
            .ok_or_raise(|| message("the restored selection has a diff"))?;
        load_changes_without_lines(&repo, target)
            .or_raise(|| message("the next frame can load changes before any async refresh"))?;
        load_commit_message(&repo, target.selected())
            .or_raise(|| message("the next frame can also populate the commit message pane"))?;
        assert_eq!(
            app.rows.iter().map(|row| row.id).collect::<Vec<_>>(),
            original_rows,
            "cancellation restores the real history synchronously"
        );
        assert_eq!(app.hidden_ids(), original_hidden, "the hidden boundary is restored");
        assert_eq!(
            gix_testtools::repository::snapshot(fixture.path())?,
            before,
            "discarding the preview leaves the repository unchanged"
        );
        Ok(())
    }
}
