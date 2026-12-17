use std::{
    io::{self, Write},
    path::Path,
    time::{Duration, Instant},
};

use gix::{
    Repository, Result,
    bstr::{BStr, ByteSlice},
    error::{ResultExt, bail, message, unsupported},
    notify::{Changes, RepositoryMonitor},
    status::{
        self, UntrackedFiles, WorktreeStatusHandle, index_worktree,
        monitor::Snapshot,
        plumbing::index_as_worktree::{Change, EntryStatus},
    },
};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use super::{Format, Options};
use crate::OutputFormat;

/// Follow one checkout without writing its index. Return the terminal's (columns, rows)
/// from `terminal_size`, or `None` to stream full, blank-line-separated snapshots.
pub fn monitor(
    mut open: impl FnMut() -> Result<Repository>,
    mut out: impl Write,
    mut err: impl Write,
    options: Options,
    terminal_size: impl Fn() -> Option<(usize, usize)>,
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
    let mut view = View::default();
    while !should_interrupt() {
        let outcome = project.service_with_status(Instant::now(), &mut open, checkout.handle.iter_mut());
        if outcome.primary.is_some() || checkout.handle.as_ref().is_some_and(WorktreeStatusHandle::is_closed) {
            checkout = Checkout::default();
        }
        for error in outcome.errors {
            view.clear(&mut out).or_error()?;
            writeln!(err, "watch: {error:#}").or_error()?;
        }

        let now = Instant::now();
        let mut next = None;
        if project.is_primary_missing() {
            next = Some("Waiting for the Git directory to return\n".to_owned());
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
                    view.clear(&mut out).or_error()?;
                    writeln!(err, "status: {error:#}").or_error()?;
                    next = Some("Status unavailable, retrying…\n".to_owned());
                }
            }
        }
        view.update(&mut out, next, terminal_size()).or_error()?;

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
    // Leave the last snapshot in scrollback, with the cursor ready for the shell.
    if view.size.is_some() {
        out.write_all(b"\r\x1b[2K").or_error()?;
        out.flush().or_error()?;
    }
    Ok(())
}

#[derive(Default)]
struct Checkout {
    handle: Option<WorktreeStatusHandle>,
    retry_at: Option<Instant>,
    header: Vec<u8>,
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
    ) -> Result<Option<String>> {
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
        if update_header {
            self.header.clear();
            print_ahead_behind(repo, &mut self.header)?;
        }
        // Entry errors aren't part of the item delta.
        if !update_header
            && self.retry_at.is_none()
            && was_complete
            && refresh.snapshot().is_complete()
            && !refresh.changed()
        {
            return Ok(None);
        }
        render(repo, refresh.snapshot(), &self.header).map(Some)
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

fn render(repo: &Repository, snapshot: &Snapshot, header: &[u8]) -> Result<String> {
    let mut out = header.to_vec();
    let mut quote_buf = Vec::new();
    let prefix = repo.prefix()?.unwrap_or(Path::new(""));
    for item in snapshot.iter().flatten() {
        print_item(&mut out, prefix, item, &mut quote_buf)?;
    }
    for error in snapshot.entry_errors() {
        let warning = format!("{}: {}", error.error(), error.probable_cause());
        writeln!(
            out,
            "  ! {}",
            gix::quote::for_display(warning.as_bytes().as_bstr(), &mut quote_buf)
        )
        .or_error()?;
    }
    if snapshot.is_clean() {
        writeln!(out, "Working tree clean").or_error()?;
    }
    String::from_utf8(out).or_error()
}

#[derive(Default)]
struct View {
    body: String,
    size: Option<(usize, usize)>,
    rows: usize,
}

impl View {
    fn clear(&mut self, out: &mut dyn Write) -> io::Result<()> {
        if self.size.take().is_some() {
            // The cursor rests on the footer. Erase only our rows, even when the list shrinks.
            write!(out, "\r\x1b[2K{}", "\x1b[A\x1b[2K".repeat(self.rows))?;
            self.rows = 0;
            out.flush()?;
        }
        Ok(())
    }

    fn update(&mut self, out: &mut dyn Write, next: Option<String>, size: Option<(usize, usize)>) -> io::Result<()> {
        let changed = next.as_ref().is_some_and(|body| *body != self.body);
        if !changed && self.size == size {
            return Ok(());
        }
        let first = self.body.is_empty();
        if let Some(body) = next {
            self.body = body;
        }
        let mut frame = Vec::new();
        self.clear(&mut frame)?;
        self.size = size;
        if let Some((width, height)) = size {
            let mut lines = self.body.lines();
            for line in lines.by_ref().take(height.saturating_sub(1)) {
                writeln!(frame, "{}", fit(line, width))?;
                self.rows += 1;
            }
            let hidden = lines.count();
            let mut footer = String::new();
            if hidden != 0 {
                footer = format!("+{hidden} more · ");
            }
            footer.push_str("Watching · Ctrl-C to stop");
            write!(frame, "{}", fit(&footer, width))?;
        } else {
            if !first {
                writeln!(frame)?;
            }
            frame.extend_from_slice(self.body.as_bytes());
        }
        out.write_all(&frame)?;
        out.flush()
    }
}

// Avoid wrapping into a row we can't account for on the next redraw.
fn fit(line: &str, width: usize) -> std::borrow::Cow<'_, str> {
    if line.width() < width {
        return line.into();
    }
    if width < 2 {
        return "".into();
    }
    let mut remaining = width - 2;
    for (idx, ch) in line.char_indices() {
        let Some(rest) = remaining.checked_sub(ch.width().unwrap_or(0)) else {
            return format!("{}…", &line[..idx]).into();
        };
        remaining = rest;
    }
    line.into()
}

fn print_ahead_behind(repo: &gix::Repository, out: &mut dyn io::Write) -> Result<()> {
    let Some(mut branch) = repo.head()?.try_into_referent() else {
        return Ok(());
    };
    let Some(upstream_name) = branch
        .remote_tracking_ref_name(gix::remote::Direction::Fetch)
        .transpose()
        .or_raise(|| message("Could not resolve the current branch's upstream"))?
    else {
        return Ok(());
    };
    let Some(mut upstream) = repo.try_find_reference(upstream_name.as_ref())? else {
        writeln!(
            out,
            "## {}...{} [gone]",
            branch.name().shorten(),
            upstream_name.shorten()
        )
        .or_error()?;
        return Ok(());
    };
    let tip_commit_id = branch.peel_to_id()?;
    let base_commit_id = upstream.peel_to_id()?;
    let counts = repo
        .ahead_behind_counts(tip_commit_id, base_commit_id)
        .or_raise(|| message("Could not count commits ahead of and behind the current branch's upstream"))?;
    writeln!(
        out,
        "## {}...{} [ahead {}, behind {}]",
        branch.name().shorten(),
        upstream_name.shorten(),
        counts.ahead,
        counts.behind
    )
    .or_error()
}

fn print_item(out: &mut dyn io::Write, prefix: &Path, item: &status::Item, quote_buf: &mut Vec<u8>) -> Result<()> {
    use gix::diff::index::Change as Staged;
    use index_worktree::Item as Unstaged;

    let mut source = None;
    let mut slash = "";
    match item {
        status::Item::TreeIndex(change) => {
            let code = match change {
                Staged::Addition { .. } => "A",
                Staged::Deletion { .. } => "D",
                Staged::Modification { .. } => "M",
                Staged::Rewrite { source_location, .. } => {
                    source = Some(source_location.as_bstr());
                    "R"
                }
            };
            write!(out, "{code:>2}  ").or_error()?;
        }
        status::Item::IndexWorktree(change) => {
            let code = match change {
                Unstaged::Modification { status, .. } => match status {
                    EntryStatus::Conflict { summary, .. } => summary.as_str(),
                    EntryStatus::Change(change) => change_code(change),
                    EntryStatus::NeedsUpdate(_) => return Ok(()),
                    EntryStatus::IntentToAdd => "A",
                },
                Unstaged::DirectoryContents {
                    entry,
                    collapsed_directory_status,
                } => {
                    if collapsed_directory_status.is_some() {
                        return Ok(());
                    }
                    if entry.disk_kind.is_some_and(|kind| kind.is_dir()) {
                        slash = "/";
                    }
                    "?"
                }
                Unstaged::Rewrite { source: origin, .. } => {
                    source = Some(origin.rela_path());
                    "R"
                }
            };
            write!(out, "{code:>3} ").or_error()?;
        }
    }
    let mut write_path = |out: &mut dyn io::Write, path: &BStr| -> Result<()> {
        let path = gix::path::from_bstr(path)?;
        let path = gix::path::relativize_with_prefix(&path, prefix);
        let bytes = path.as_os_str().as_encoded_bytes().as_bstr();
        write!(out, "{}", gix::quote::for_display(bytes, quote_buf)).or_error()
    };
    if let Some(source) = source {
        write_path(out, source)?;
        write!(out, " → ").or_error()?;
    }
    write_path(out, item.location())?;
    writeln!(out, "{slash}").or_error()
}

fn change_code(change: &Change<(), gix::submodule::Status>) -> &'static str {
    // Known status letters: https://github.com/git/git/blob/6807fcfedab84bc8cd0fbf721bc13c4e68cda9ae/diff.h#L613
    match change {
        Change::Removed => "D",
        Change::Type { .. } => "T",
        Change::SubmoduleModification(_) => "M",
        Change::Modification {
            executable_bit_changed, ..
        } => {
            if *executable_bit_changed {
                "X"
            } else {
                "M"
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::View;

    #[test]
    fn repaint_erases_only_the_previous_rows_and_footer() -> gix::error::TestResult {
        let mut view = View::default();
        let mut out = Vec::new();
        let size = Some((80, 3));
        let body = "  ? first
  ? second
  ? third
";
        view.update(&mut out, Some(body.into()), size)?;
        assert_eq!(
            String::from_utf8(std::mem::take(&mut out))?,
            "  ? first
  ? second
+1 more · Watching · Ctrl-C to stop",
            "the footer reserves one row and reports omitted paths"
        );
        view.update(&mut out, Some(body.into()), size)?;
        assert!(out.is_empty(), "an unchanged display doesn't repaint");
        view.update(&mut out, Some("Working tree clean\n".into()), size)?;
        assert_eq!(
            String::from_utf8(out)?,
            "\r\x1b[2K\x1b[A\x1b[2K\x1b[A\x1b[2KWorking tree clean
Watching · Ctrl-C to stop",
            "shrinking the list leaves no stale lines and preserves earlier terminal output"
        );
        Ok(())
    }

    #[test]
    fn resize_refits_the_last_snapshot_without_a_refresh() -> gix::error::TestResult {
        let mut view = View::default();
        let mut out = Vec::new();
        view.update(&mut out, Some("  ? 界界界\n".into()), Some((9, 5)))?;
        assert!(out.starts_with("  ? 界…\n".as_bytes()), "wide characters don't wrap");
        out.clear();
        view.update(&mut out, None, Some((80, 5)))?;
        assert!(
            String::from_utf8(out)?.contains("  ? 界界界\n"),
            "the complete path is retained"
        );
        Ok(())
    }
}
