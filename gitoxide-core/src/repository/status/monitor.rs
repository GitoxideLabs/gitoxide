use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    io::Write,
    ops::Bound,
    path::Path,
    time::{Duration, Instant},
};

use gix::{
    Repository, Result,
    bstr::{BStr, BString, ByteSlice},
    error::{ResultExt, bail, unsupported},
    notify::{Changes, RepositoryMonitor, Scope},
    status::{
        Item, UntrackedFiles, WorktreeStatusHandle,
        monitor::{Change, ItemKey, Origin, Refresh, Snapshot},
    },
};

use super::{
    Format, Options, ahead_behind_header,
    view::{Frame, TerminalSize, View},
    write_item,
};
use crate::OutputFormat;

/// Follow one checkout without writing its index. Return the terminal's (columns, rows)
/// from `terminal_size` to use its alternate screen, or `None` to stream full snapshots.
pub fn monitor(
    mut open: impl FnMut() -> Result<Repository>,
    out: impl Write,
    mut err: impl Write,
    options: Options,
    terminal_size: impl Fn() -> Option<TerminalSize>,
    should_interrupt: impl Fn() -> bool + Sync,
) -> Result<()> {
    if options.output_format != OutputFormat::Human || !matches!(options.format, Format::Pretty) || options.nul {
        bail!(unsupported("Monitored status requires human-readable output"));
    }
    if options.branch || options.show_stash {
        bail!(unsupported("Monitored status does not support branch or stash headers"));
    }
    if options.ignored.is_some() || options.skip_ignored_directory_checks || options.statistics {
        bail!(unsupported(
            "Monitored status does not support ignored files or scan statistics"
        ));
    }
    let mut project = open()?.monitor(gix::notify::Options {
        thread_pool: options.thread_pool.clone(),
        ..Default::default()
    })?;
    if project.layout().worktree.is_none() {
        bail!(unsupported("Monitored status requires a working tree"));
    }

    let mut checkout = Checkout::default();
    let mut view = View::new(out);
    while !should_interrupt() {
        let outcome = project.service_with_status(Instant::now(), &mut open, checkout.handle.iter_mut());
        if outcome.primary.is_some() || checkout.handle.as_ref().is_some_and(WorktreeStatusHandle::is_closed) {
            checkout = Checkout::default();
        }
        checkout.highlights.note(&outcome.changes);
        for error in outcome.errors {
            view.invalidate();
            writeln!(err, "watch: {error:#}").or_error()?;
            err.flush().or_error()?;
        }

        let now = Instant::now();
        let mut next = None;
        if project.is_primary_missing() {
            next = Some("Waiting for the Git directory to return".into());
        } else if checkout.due(now) {
            let result = open()
                .and_then(|repo| checkout.refresh(&project, &repo, &options, &outcome.changes, &should_interrupt));
            if should_interrupt() {
                break;
            }
            match result {
                Ok(body) => {
                    checkout.retry_at = None;
                    next = body;
                }
                Err(error) => {
                    // Opening and formatting can fail outside the handle's own retry schedule.
                    checkout.retry_at = Some(
                        checkout
                            .handle
                            .as_ref()
                            .and_then(WorktreeStatusHandle::refresh_failure)
                            .map(|failure| failure.retry_at)
                            .filter(|at| *at > now)
                            .unwrap_or_else(|| Instant::now() + project.options().retry_interval),
                    );
                    view.invalidate();
                    writeln!(err, "status: {error:#}").or_error()?;
                    err.flush().or_error()?;
                    next = Some("Status unavailable, retrying…".into());
                }
            }
        }
        view.update(next, terminal_size()).or_error()?;

        let now = Instant::now();
        let wait = project
            .next_timeout_with_status(now, checkout.handle.iter())
            .into_iter()
            .chain(
                checkout
                    .retry_at
                    .map(|at| at.saturating_duration_since(now))
                    .or_else(|| checkout.handle.as_ref()?.next_timeout(now)),
            )
            .fold(project.options().poll_interval, Duration::min);
        if !should_interrupt() {
            std::thread::sleep(wait);
        }
    }
    view.finish().or_error()
}

#[derive(Default)]
struct Checkout {
    handle: Option<WorktreeStatusHandle>,
    retry_at: Option<Instant>,
    header: Option<String>,
    highlights: Highlights,
}

impl Checkout {
    fn due(&self, now: Instant) -> bool {
        if let Some(at) = self.retry_at {
            return now >= at;
        }
        self.handle.as_ref().is_none_or(|handle| handle.refresh_due(now))
    }

    fn refresh(
        &mut self,
        project: &RepositoryMonitor,
        repo: &Repository,
        options: &Options,
        changes: &Changes,
        should_interrupt: impl Fn() -> bool + Sync,
    ) -> Result<Option<Frame>> {
        let settings = options.monitor_options(repo);
        let handle = match &mut self.handle {
            None => self.handle.insert(project.worktree_status(repo, settings)?),
            Some(handle) => {
                handle.set_options(settings);
                handle
            }
        };
        let previous = handle.snapshot();
        let was_complete = previous.is_some_and(Snapshot::is_complete);
        // Avoid walking history on each edit. Upstream refs can change independently of HEAD.
        let update_header = options.ahead_behind
            && (previous.is_none()
                || self.retry_at.is_some()
                || changes.references
                || changes.configuration
                || changes.layout);
        let refresh = handle.refresh(repo, should_interrupt)?;
        let updated = self.highlights.refresh(&refresh, repo);
        if update_header {
            self.header = ahead_behind_header(repo)?;
        }
        // Entry errors aren't part of the item delta.
        if !update_header && self.retry_at.is_none() && was_complete && refresh.snapshot().is_complete() && !updated {
            return Ok(None);
        }
        let mut out = Frame::default();
        if let Some(header) = &self.header {
            out.heading(header);
        }
        write_snapshot(
            &mut out,
            repo.prefix()?.unwrap_or(Path::new("")),
            refresh.snapshot(),
            &self.highlights,
            options.color,
        )?;
        Ok(Some(out))
    }
}

impl Options {
    fn monitor_options(&self, repo: &Repository) -> gix::status::monitor::Options {
        let mut untracked_files = self.untracked.unwrap_or_else(|| {
            // The status platform validates this setting during collection, including in strict mode.
            use gix::config::tree::Status;
            repo.config_snapshot()
                .string(Status::SHOW_UNTRACKED_FILES)
                .and_then(|value| Status::SHOW_UNTRACKED_FILES.try_into_show_untracked_files(value).ok())
                .unwrap_or_default()
        });
        if self.index_worktree_renames.is_some() && untracked_files == UntrackedFiles::Collapsed {
            untracked_files = UntrackedFiles::Files;
        }
        gix::status::monitor::Options {
            untracked_files,
            submodules: self.submodules(),
            worktree_rewrites: self.rewrites(),
            ..Default::default()
        }
    }
}

#[derive(Default)]
pub(in crate::repository) struct Highlights {
    pending: BTreeMap<BString, bool>,
    pending_bytes: usize,
    sequence: u64,
    rows: BTreeMap<Option<Origin>, BTreeSet<BString>>,
}

impl Highlights {
    pub(in crate::repository) fn marker(&self, item: &Item) -> Option<u64> {
        let (origin, path) = row_location(ItemKey::from(item));
        self.rows
            .get(&origin)
            .is_some_and(|paths| paths.contains(path))
            .then_some(self.sequence)
    }

    pub(in crate::repository) fn note(&mut self, changes: &Changes) {
        use gix::notify::plumbing::{EventKind, PathKind};

        let Some(Scope::Paths(paths)) = &changes.worktree else {
            return;
        };
        // shortcut: retain known paths up to the watch budget, revisit if retry backlogs need a larger limit.
        let limits = gix::notify::Options::default();
        for change in paths {
            let replaced_directory = change.path_kind == PathKind::Directory
                && matches!(change.kind, EventKind::Create | EventKind::Remove | EventKind::Rename);
            if let Some(replaced) = self.pending.get_mut(change.path.as_bstr()) {
                *replaced |= replaced_directory;
            } else if self.pending.len() < limits.max_scopes {
                let bytes = self.pending_bytes.saturating_add(change.path.len());
                if bytes <= limits.max_scope_bytes {
                    self.pending.insert(change.path.clone(), replaced_directory);
                    self.pending_bytes = bytes;
                }
            }
        }
    }

    pub(in crate::repository) fn refresh(&mut self, refresh: &Refresh, repo: &Repository) -> bool {
        let notified = std::mem::take(&mut self.pending);
        self.pending_bytes = 0;
        let Some(previous) = refresh.previous_id() else {
            *self = Self::default();
            return true;
        };
        if previous == refresh.snapshot().id() {
            return false;
        }
        let mut changes = refresh.changes().peekable();
        let changed = changes.peek().is_some();
        let mut keys: BTreeSet<_> = changes.filter_map(Change::current).map(ItemKey::from).collect();
        // Use the notifications because status can widen the scan or keep an edited item equal.
        if !notified.is_empty() {
            use gix::status::index_worktree::Item as WorktreeItem;

            let ignore_case = repo
                .config_snapshot()
                .boolean(gix::config::tree::Core::IGNORE_CASE)
                .unwrap_or_default();
            let notified = if ignore_case {
                let mut folded = BTreeMap::<_, bool>::new();
                for (mut path, replaced) in notified {
                    path.make_ascii_lowercase();
                    *folded.entry(path).or_default() |= replaced;
                }
                folded
            } else {
                notified
            };
            let has_directory_replacements = notified.values().any(|replaced| *replaced);
            let matches_path = |path: &BStr, directory: bool| {
                let key = if ignore_case {
                    Cow::Owned(path.as_bytes().to_ascii_lowercase())
                } else {
                    Cow::Borrowed(path.as_bytes())
                };
                if notified.contains_key(key.as_ref().as_bstr())
                    || has_directory_replacements
                        && key
                            .iter()
                            .enumerate()
                            .any(|(index, byte)| *byte == b'/' && notified.get(key[..index].as_bstr()) == Some(&true))
                {
                    return true;
                }
                if !directory {
                    return false;
                }
                let mut prefix = key.into_owned();
                prefix.push(b'/');
                notified
                    .range::<BStr, _>((Bound::Included(prefix.as_bstr()), Bound::Unbounded))
                    .next()
                    .is_some_and(|(path, _)| path.starts_with(&prefix))
            };
            for item in refresh.snapshot().iter().flatten() {
                let Item::IndexWorktree(worktree) = item else { continue };
                let directory = matches!(worktree, WorktreeItem::DirectoryContents { entry, .. }
                    if entry.disk_kind.is_some_and(|kind| kind.is_dir()));
                if matches_path(item.location(), directory)
                    || item.source_location().is_some_and(|source| matches_path(source, false))
                {
                    keys.insert(ItemKey::from(item));
                }
            }
        }
        if !changed && keys.is_empty() {
            return false;
        }
        self.sequence = self.sequence.saturating_add(1);
        self.rows.clear();
        for key in keys {
            let (origin, path) = row_location(key);
            self.rows.entry(origin).or_default().insert(path.to_owned());
        }
        true
    }
}

fn row_location(key: ItemKey<'_>) -> (Option<Origin>, &BStr) {
    match key {
        ItemKey::Staged(path) => (None, path),
        ItemKey::Worktree(path, origin) => (Some(origin), path),
    }
}

pub(in crate::repository) fn write_snapshot(
    out: &mut Frame,
    prefix: &Path,
    snapshot: &Snapshot,
    highlights: &Highlights,
    color: bool,
) -> Result<()> {
    let mut quote_buf = Vec::new();
    for item in snapshot.iter().flatten() {
        let mut text = Vec::new();
        if !write_item(&mut text, prefix, item, Some(&mut quote_buf), color)? {
            continue;
        }
        let marker = highlights.marker(item).map(|update| {
            format!(
                " {}",
                console::style(format_args!("[{update}]"))
                    .cyan()
                    .bold()
                    .force_styling(color)
            )
        });
        out.detail(String::from_utf8(text).or_error()?, marker);
    }
    for error in snapshot.entry_errors() {
        let warning = format!("{}: {}", error.error(), error.probable_cause());
        out.detail(
            format!(
                "  ! {}",
                gix::quote::for_display(warning.as_bytes().as_bstr(), &mut quote_buf)
            ),
            None,
        );
    }
    if snapshot.is_clean() {
        out.detail("Working tree clean", None);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editing_a_staged_file_marks_only_the_worktree_row() -> gix::error::TestResult {
        let fixture = gix_testtools::scripted_fixture_writable("index-entries-json.sh")?;
        let root = fixture.path();
        let repo = gix::open_opts(root, gix::open::Options::isolated())?;
        let monitor = repo.monitor(Default::default())?;
        let mut handle = monitor.worktree_status(&repo, Default::default())?;
        std::fs::write(root.join("first"), "one")?;
        let mut highlights = Highlights::default();
        highlights.refresh(&handle.refresh(&repo, || false)?, &repo);

        std::fs::write(root.join("first"), "two")?;
        let changes = Changes::worktree_paths(["first"]);
        highlights.note(&changes);
        handle.invalidate_changes(&changes);
        let refresh = handle.refresh(&repo, || false)?;
        assert!(highlights.refresh(&refresh, &repo), "the worktree edit is visible");

        let mut snapshot = Frame::default();
        write_snapshot(&mut snapshot, Path::new(""), refresh.snapshot(), &highlights, false)?;
        let snapshot = snapshot.to_string();
        assert_eq!(
            snapshot,
            " A  first
 A  later
  M first [1]
",
            "editing a staged file does not mark its unchanged staged row"
        );
        Ok(())
    }

    #[test]
    fn scan_scope_does_not_mark_unedited_siblings() -> gix::error::TestResult {
        let fixture = gix_testtools::scripted_fixture_writable_with_args(
            "watch-status.sh",
            None::<String>,
            gix_testtools::Creation::Execute,
        )?;
        let root = fixture.path().join("primary");
        let repo = gix::open_opts(&root, gix::open::Options::isolated())?;
        let monitor = repo.monitor(Default::default())?;
        let mut handle = monitor.worktree_status(
            &repo,
            gix::status::monitor::Options {
                untracked_files: UntrackedFiles::Collapsed,
                ..Default::default()
            },
        )?;
        std::fs::write(root.join("dir/primary.txt"), "local edit")?;
        std::fs::write(root.join("dir/new"), "one")?;
        std::fs::create_dir(root.join("collapsed"))?;
        std::fs::write(root.join("collapsed/child"), "one")?;
        let mut highlights = Highlights::default();
        highlights.refresh(&handle.refresh(&repo, || false)?, &repo);

        std::fs::write(root.join("dir/new"), "two")?;
        let changes = Changes::worktree_paths(["dir/new"]);
        highlights.note(&changes);
        handle.invalidate_changes(&changes);
        let refresh = handle.refresh(&repo, || false)?;
        assert!(
            refresh.coverage().covers_worktree_path(b"dir/primary.txt".as_bstr()),
            "the scan widens to the tracked sibling"
        );
        assert!(highlights.refresh(&refresh, &repo), "the untracked edit has a marker");
        assert_eq!(
            highlights.rows,
            BTreeMap::from([(Some(Origin::Directory), BTreeSet::from([BString::from("dir/new")]))]),
            "only the path from the edit receives a marker"
        );
        std::fs::write(root.join("collapsed/child"), "two")?;
        let changes = Changes::worktree_paths(["collapsed/child"]);
        highlights.note(&changes);
        handle.invalidate_changes(&changes);
        let next_batch = Changes {
            worktree: Some(Scope::Paths(
                (0..gix::notify::Options::default().max_scopes)
                    .map(|idx| gix::notify::PathChange {
                        path: format!("other/{idx}").into(),
                        kind: gix::notify::plumbing::EventKind::Any,
                        path_kind: gix::notify::plumbing::PathKind::File,
                    })
                    .collect(),
            )),
            ..Default::default()
        };
        highlights.note(&next_batch);
        handle.invalidate_changes(&next_batch);
        assert!(
            highlights.refresh(&handle.refresh(&repo, || false)?, &repo),
            "known edits still have markers when accumulated paths exceed the scan budget"
        );
        assert_eq!(
            highlights.rows,
            BTreeMap::from([(Some(Origin::Directory), BTreeSet::from([BString::from("collapsed")]))]),
            "an edit beneath an untracked directory marks its collapsed row"
        );
        std::fs::write(root.join("dir/primary.txt"), "other edit")?;
        let replacement = Changes {
            worktree: Some(Scope::Paths(vec![gix::notify::PathChange {
                path: "dir".into(),
                kind: gix::notify::plumbing::EventKind::Rename,
                path_kind: gix::notify::plumbing::PathKind::Directory,
            }])),
            ..Default::default()
        };
        highlights.note(&replacement);
        handle.invalidate_changes(&replacement);
        assert!(
            highlights.refresh(&handle.refresh(&repo, || false)?, &repo),
            "a directory replacement can change a dirty file without changing its status item"
        );
        assert!(
            highlights
                .rows
                .get(&Some(Origin::Index))
                .is_some_and(|paths| paths.contains(b"dir/primary.txt".as_bstr())),
            "the tracked descendant is highlighted when only its directory was reported"
        );
        Ok(())
    }
}
