use std::{borrow::Cow, collections::BTreeMap, io, path::Path};

use gix::{
    Result,
    bstr::{BStr, BString, ByteSlice},
    dir::walk::{EmissionMode, IgnoredDirectories},
    error::{ResultExt, bail, message, unsupported},
    status::{
        self, index_worktree,
        plumbing::index_as_worktree::{Change, EntryStatus},
    },
};

use crate::OutputFormat;

mod color;
mod monitor;
mod porcelain;
mod pretty;
pub(super) mod view;

pub use monitor::monitor;
pub(super) use monitor::{Highlights, write_snapshot};

pub(super) const STAGED_STYLE: console::Style = console::Style::new().green();
pub(super) const WORKTREE_STYLE: console::Style = console::Style::new().red();

pub enum Submodules {
    /// display all information about submodules, including ref changes, modifications and untracked files.
    All,
    /// Compare only the configuration of the superprojects commit with the actually checked out `HEAD` commit.
    RefChange,
    /// See if there are worktree modifications compared to the index, but do not check for untracked files.
    Modifications,
    /// Ignore submodule changes, keeping initial additions and staged type changes.
    None,
}

#[derive(Copy, Clone)]
pub enum Ignored {
    Collapsed,
    Matching,
}

#[derive(Copy, Clone)]
pub enum Format {
    Pretty,
    PorcelainV2,
}

pub struct Options {
    pub ignored: Option<Ignored>,
    /// Assume skipped ignored directories contain entries when collapsing ignored output.
    pub skip_ignored_directory_checks: bool,
    pub format: Format,
    /// Whether pretty output is destined for a terminal, for automatic color selection.
    pub stdout_is_terminal: bool,
    pub nul: bool,
    pub branch: bool,
    pub show_stash: bool,
    pub output_format: OutputFormat,
    /// Style the compact status codes with terminal colors.
    pub color: bool,
    pub submodules: Option<Submodules>,
    pub thread_pool: Option<gix::parallel::ThreadPool>,
    pub statistics: bool,
    /// Show commit counts relative to the current branch's locally available fetch upstream.
    /// Counts are exact with a commit-graph. Without one, a date cutoff can overcount when clocks are skewed.
    pub ahead_behind: bool,
    pub allow_write: bool,
    pub index_worktree_renames: Option<f32>,
    pub untracked: Option<gix::status::UntrackedFiles>,
}

impl Options {
    fn rewrites(&self) -> Option<gix::diff::Rewrites> {
        self.index_worktree_renames.map(|percentage| gix::diff::Rewrites {
            copies: None,
            percentage: Some(percentage),
            limit: 0,
            track_empty: false,
        })
    }

    fn submodules(&self) -> status::Submodule {
        match &self.submodules {
            Some(mode) => {
                let ignore = match mode {
                    Submodules::All => gix::submodule::config::Ignore::None,
                    Submodules::RefChange => gix::submodule::config::Ignore::Dirty,
                    Submodules::Modifications => gix::submodule::config::Ignore::Untracked,
                    Submodules::None => gix::submodule::config::Ignore::All,
                };
                status::Submodule::Given {
                    ignore,
                    check_dirty: false,
                }
            }
            None => status::Submodule::AsConfigured { check_dirty: false },
        }
    }
}

pub fn show(
    repo: gix::Repository,
    pathspecs: Vec<BString>,
    mut out: impl std::io::Write,
    mut err: impl std::io::Write,
    mut progress: impl gix::NestedProgress + 'static,
    options: Options,
) -> Result<()> {
    let Options {
        ignored,
        skip_ignored_directory_checks,
        format,
        stdout_is_terminal,
        nul,
        branch,
        show_stash,
        output_format,
        allow_write,
        statistics,
        ahead_behind,
        untracked,
        ..
    } = options;
    if output_format != OutputFormat::Human {
        bail!(gix::error::unsupported("Only human format is supported right now"));
    }
    if nul && matches!(format, Format::Pretty) {
        bail!(unsupported("NUL termination requires the porcelain-v2 format"));
    }

    let start = std::time::Instant::now();
    let show_untracked = untracked.map_or_else(
        || {
            repo.config_snapshot()
                .boolean("status.showUntrackedFiles")
                .unwrap_or(true)
        },
        |mode| mode != status::UntrackedFiles::None,
    );
    let include_submodule_untracked = options
        .submodules
        .as_ref()
        .map_or(show_untracked, |mode| matches!(mode, Submodules::All));
    let ignore_submodules = matches!(options.submodules, Some(Submodules::None));
    let submodule_status = options.submodules();
    let worktree_rewrites = options.rewrites();
    let index_progress = progress.add_child("traverse index");
    let mut status = repo
        .status(index_progress, options.thread_pool)?
        .skip_tree_index_if_unchanged(true)
        .dirwalk_options(|opts| opts.allow_untyped_untracked(true))
        .should_interrupt(gix::interrupt::is_triggered);
    if let Some(untracked) = untracked {
        status = status.untracked_files(untracked);
    }
    status = if let Some(rewrites) = worktree_rewrites {
        status.index_worktree_rewrites(rewrites)
    } else {
        status.index_worktree_intent_to_add_renames()?
    };
    let mut iter = status
        .index_worktree_options_mut(|opts| {
            if let Some(dirwalk) = opts.dirwalk_options.as_mut() {
                if options.index_worktree_renames.is_some() {
                    dirwalk.set_emit_untracked(EmissionMode::Matching);
                }
                if let Some(ignored) = ignored {
                    let emission = match ignored {
                        Ignored::Collapsed if options.index_worktree_renames.is_none() => {
                            EmissionMode::CollapseDirectory
                        }
                        Ignored::Collapsed | Ignored::Matching => EmissionMode::Matching,
                    };
                    dirwalk
                        .set_ignored_directories(IgnoredDirectories::Inspect {
                            check_empty: emission == EmissionMode::CollapseDirectory && !skip_ignored_directory_checks,
                        })
                        .set_emit_ignored(Some(emission));
                }
            }
        })
        .index_worktree_submodules(submodule_status)
        .into_iter(pathspecs)?;

    let mut items = Vec::new();
    for item in iter.by_ref() {
        match item {
            Ok(item) => items.push(item),
            Err(error) if error.error().is::<status::plumbing::EntryError>() => {
                writeln!(err, "warning: {}: {}", error.error(), error.probable_cause()).or_error()?;
            }
            Err(error) => return Err(error),
        }
    }
    if gix::interrupt::is_triggered() {
        bail!(gix::error::cancelled("interrupted by user"));
    }

    if ignore_submodules {
        // Git lists initial index entries directly, before there is a HEAD tree to diff against.
        let initial = repo.head()?.is_unborn();
        items.retain(|item| match item {
            status::Item::TreeIndex(change) if !initial => !change
                .lhs_fields()
                .into_iter()
                .chain(change.rhs_fields())
                .all(|(_, _, mode, _)| mode.is_submodule()),
            status::Item::IndexWorktree(index_worktree::Item::Modification {
                entry,
                status: EntryStatus::Change(_),
                ..
            }) => !entry.mode.is_submodule(),
            _ => true,
        });
    }
    let changes = Changes::collect(&items, include_submodule_untracked);
    let colors = match format {
        Format::Pretty => color::Colors::from_config(&repo, stdout_is_terminal)?,
        Format::PorcelainV2 => color::Colors::default(),
    };
    if matches!(format, Format::Pretty) || branch || ahead_behind {
        print_branch(&repo, &mut out, format, nul, ahead_behind, &colors)?;
    }
    if show_stash && let Some(stash) = repo.try_find_reference("refs/stash")? {
        let mut log = stash.log_iter();
        if let Some(entries) = log.all().or_error()? {
            let mut count = 0;
            for entry in entries {
                entry.or_error()?;
                count += 1;
            }
            if count != 0 {
                match format {
                    Format::Pretty => {
                        writeln!(out, "{}", colors.header.paint(format_args!("Stash entries: {count}"))).or_error()?;
                    }
                    Format::PorcelainV2 => write!(out, "# stash {count}{}", terminator(nul)).or_error()?,
                }
            }
        }
    }
    match format {
        Format::Pretty => pretty::write(&repo, &changes, show_untracked, &colors, &mut out)?,
        Format::PorcelainV2 => porcelain::write(&repo, &changes, nul, &mut out)?,
    }
    if gix::interrupt::is_triggered() {
        bail!(gix::error::cancelled("interrupted by user"));
    }

    let outcome = iter.outcome_mut().expect("successful iteration has outcome");
    if outcome.has_changes() && allow_write {
        outcome.write_changes().transpose()?;
    }
    if statistics {
        writeln!(err, "{:#?}", outcome.index_worktree).ok();
    }

    let num_entries = outcome.worktree_index.entries().len();
    progress.init(Some(num_entries), gix::progress::count("files"));
    progress.set(num_entries);
    progress.show_throughput(start);
    Ok(())
}

fn print_branch(
    repo: &gix::Repository,
    out: &mut dyn io::Write,
    format: Format,
    nul: bool,
    ahead_behind: bool,
    colors: &color::Colors,
) -> Result<()> {
    let head = repo.head()?;
    let commit_id = head.id();
    let name = head.referent_name();
    match format {
        Format::Pretty => {
            if let Some(name) = name {
                writeln!(
                    out,
                    "{}{}",
                    colors.header.paint("On branch "),
                    colors.on_branch.paint(name.shorten())
                )
                .or_error()?;
            } else if let Some(id) = commit_id {
                writeln!(
                    out,
                    "{}{}",
                    colors.detached.paint("HEAD detached at "),
                    colors.on_branch.paint(id.shorten()?)
                )
                .or_error()?;
            }
            if head.is_unborn() {
                writeln!(out, "\n{}", colors.header.paint("No commits yet")).or_error()?;
            }
        }
        Format::PorcelainV2 => {
            let eol = terminator(nul);
            match commit_id {
                Some(id) => write!(out, "# branch.oid {id}{eol}"),
                None => write!(out, "# branch.oid (initial){eol}"),
            }
            .or_error()?;
            out.write_all(b"# branch.head ").or_error()?;
            out.write_all(name.map_or(b"(detached)".as_slice(), |name| name.shorten().as_ref()))
                .or_error()?;
            out.write_all(&[eol as u8]).or_error()?;
        }
    }

    let Some(name) = name else { return Ok(()) };
    let Some(upstream_name) = repo
        .branch_remote_tracking_ref_name(name, gix::remote::Direction::Fetch)
        .transpose()
        .or_raise(|| message("Could not resolve the current branch's upstream"))?
    else {
        return Ok(());
    };
    let upstream = upstream_name.shorten();
    let eol = terminator(nul);
    if matches!(format, Format::PorcelainV2) {
        out.write_all(b"# branch.upstream ").or_error()?;
        out.write_all(upstream).or_error()?;
        out.write_all(&[eol as u8]).or_error()?;
    }
    let Some(tip_commit_id) = commit_id else { return Ok(()) };
    let Some(mut upstream_ref) = repo.try_find_reference(upstream_name.as_ref())? else {
        if matches!(format, Format::Pretty) {
            writeln!(
                out,
                "{}",
                colors.header.paint(format_args!(
                    "Your branch is based on '{upstream}', but the upstream is gone."
                ))
            )
            .or_error()?;
        }
        return Ok(());
    };
    let base_commit_id = upstream_ref.peel_to_id()?;
    let counts = if tip_commit_id == base_commit_id {
        Some((0, 0))
    } else if ahead_behind || repo.config_snapshot().boolean("status.aheadBehind").unwrap_or(true) {
        let counts = repo
            .ahead_behind_counts(tip_commit_id, base_commit_id, Default::default())
            .or_raise(|| message("Could not count commits ahead of and behind the current branch's upstream"))?;
        Some((counts.ahead, counts.behind))
    } else {
        None
    };
    let pretty_line = |out: &mut dyn io::Write, text| writeln!(out, "{}", colors.header.paint(text));
    match (format, counts) {
        (Format::PorcelainV2, Some((ahead, behind))) => write!(out, "# branch.ab +{ahead} -{behind}{eol}"),
        (Format::PorcelainV2, None) => write!(out, "# branch.ab +? -?{eol}"),
        (Format::Pretty, Some((0, 0))) => {
            pretty_line(out, format_args!("Your branch is up to date with '{upstream}'."))
        }
        (Format::Pretty, Some((ahead, 0))) => pretty_line(
            out,
            format_args!("Your branch is ahead of '{upstream}' by {ahead} commit(s)."),
        ),
        (Format::Pretty, Some((0, behind))) => pretty_line(
            out,
            format_args!("Your branch is behind '{upstream}' by {behind} commit(s)."),
        ),
        (Format::Pretty, Some((ahead, behind))) => pretty_line(
            out,
            format_args!("Your branch and '{upstream}' have diverged ({ahead} ahead, {behind} behind)."),
        ),
        (Format::Pretty, None) => pretty_line(
            out,
            format_args!("Your branch and '{upstream}' point to different commits."),
        ),
    }
    .or_error()
}

fn terminator(nul: bool) -> char {
    if nul { '\0' } else { '\n' }
}

#[derive(Default)]
struct Changes<'a> {
    tracked: BTreeMap<&'a BStr, Tracked<'a>>,
    untracked: BTreeMap<&'a BStr, &'a gix::dir::Entry>,
    ignored: BTreeMap<&'a BStr, &'a gix::dir::Entry>,
}

#[derive(Default)]
struct Tracked<'a> {
    staged: Option<&'a StagedChange>,
    worktree: Option<&'a index_worktree::Item>,
    submodule: SubmoduleChanges,
}

type StagedChange = gix::diff::index::Change;

impl<'a> Changes<'a> {
    fn collect(items: &'a [status::Item], include_submodule_untracked: bool) -> Self {
        use gix::dir::entry::Status::{Ignored, Untracked};
        use index_worktree::Item as Worktree;

        let mut changes = Self::default();
        for item in items {
            let path = item.location();
            match item {
                status::Item::TreeIndex(change) => changes.tracked.entry(path).or_default().staged = Some(change),
                status::Item::IndexWorktree(Worktree::DirectoryContents {
                    entry,
                    collapsed_directory_status: None,
                }) => {
                    match entry.status {
                        Untracked => changes.untracked.insert(path, entry),
                        Ignored(_) => changes.ignored.insert(path, entry),
                        _ => None,
                    };
                }
                status::Item::IndexWorktree(Worktree::DirectoryContents { .. }) => {}
                status::Item::IndexWorktree(Worktree::Modification {
                    status: EntryStatus::NeedsUpdate(_),
                    ..
                }) => {}
                status::Item::IndexWorktree(Worktree::Modification {
                    entry,
                    status: EntryStatus::Change(Change::Removed),
                    ..
                }) if entry.flags.contains(gix::index::entry::Flags::INTENT_TO_ADD) => {}
                status::Item::IndexWorktree(worktree) => {
                    let submodule = match worktree {
                        Worktree::Modification {
                            status: EntryStatus::Change(Change::SubmoduleModification(status)),
                            ..
                        } => {
                            let changes = SubmoduleChanges::from_status(status, include_submodule_untracked);
                            if changes == SubmoduleChanges::default() {
                                continue;
                            }
                            changes
                        }
                        _ => SubmoduleChanges::default(),
                    };
                    let tracked = changes.tracked.entry(path).or_default();
                    tracked.worktree = Some(worktree);
                    tracked.submodule = submodule;
                }
            }
        }
        changes
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct SubmoduleChanges {
    commit: bool,
    staged: usize,
    unstaged: usize,
    conflicts: usize,
    untracked: usize,
}

impl SubmoduleChanges {
    fn modified(self) -> bool {
        self.staged != 0 || self.unstaged != 0 || self.conflicts != 0
    }

    fn from_status(status: &gix::submodule::Status, include_untracked: bool) -> Self {
        use index_worktree::Item as Worktree;

        let mut changes = Self {
            commit: status.checked_out_head_id.is_some() && status.checked_out_head_id != status.index_id,
            ..Default::default()
        };
        for item in status.changes.iter().flatten() {
            match item {
                status::Item::TreeIndex(_) => changes.staged += 1,
                status::Item::IndexWorktree(Worktree::DirectoryContents {
                    entry,
                    collapsed_directory_status,
                }) => {
                    if include_untracked
                        && collapsed_directory_status.is_none()
                        && entry.status == gix::dir::entry::Status::Untracked
                    {
                        changes.untracked += 1;
                    }
                }
                status::Item::IndexWorktree(Worktree::Modification {
                    status: EntryStatus::Change(Change::SubmoduleModification(child)),
                    ..
                }) => {
                    let child = Self::from_status(child, include_untracked);
                    changes.unstaged += usize::from(child.commit || child.modified());
                    changes.untracked += child.untracked;
                }
                status::Item::IndexWorktree(Worktree::Modification {
                    status: EntryStatus::Conflict { .. },
                    ..
                }) => changes.conflicts += 1,
                status::Item::IndexWorktree(Worktree::Modification {
                    status: EntryStatus::NeedsUpdate(_),
                    ..
                }) => {}
                status::Item::IndexWorktree(_) => changes.unstaged += 1,
            }
        }
        changes
    }
}

fn staged_code(change: &StagedChange) -> char {
    match change {
        StagedChange::Addition { .. } => 'A',
        StagedChange::Deletion { .. } => 'D',
        StagedChange::Modification {
            previous_entry_mode,
            entry_mode,
            ..
        } => {
            // Git treats an executable-bit change as a modification of the same file type.
            if previous_entry_mode.bits() & 0o170000 == entry_mode.bits() & 0o170000 {
                'M'
            } else {
                'T'
            }
        }
        StagedChange::Rewrite { copy, .. } => rewrite_code(*copy),
    }
}

fn rewrite_code(copy: bool) -> char {
    if copy { 'C' } else { 'R' }
}

fn other_path(entry: &gix::dir::Entry) -> Cow<'_, BStr> {
    if entry.disk_kind.is_some_and(|kind| kind.is_dir()) {
        let mut path = entry.rela_path.clone();
        path.push(b'/');
        Cow::Owned(path)
    } else {
        Cow::Borrowed(entry.rela_path.as_bstr())
    }
}

fn display_prefix(repo: &gix::Repository) -> Result<&Path> {
    if repo.config_snapshot().boolean("status.relativePaths") == Some(false) {
        Ok(Path::new(""))
    } else {
        Ok(repo.prefix()?.unwrap_or(Path::new("")))
    }
}

fn relative_path<'a>(path: &'a BStr, prefix: &Path) -> Result<Cow<'a, BStr>> {
    if prefix.as_os_str().is_empty() {
        return Ok(Cow::Borrowed(path));
    }
    let relative = gix::path::from_bstr(path)?;
    let relative = gix::path::relativize_with_prefix(relative.as_ref(), prefix);
    let relative = gix::path::into_bstr(relative)?;
    let mut relative = gix::path::to_unix_separators_on_windows(relative).into_owned();
    if path.ends_with(b"/") && !relative.ends_with(b"/") {
        relative.push(b'/');
    }
    Ok(Cow::Owned(relative))
}

fn ahead_behind_header(repo: &gix::Repository) -> Result<Option<String>> {
    Ok(AheadBehind::default()
        .resolve(repo, |ahead, behind| format!("[ahead {ahead}, behind {behind}]"))?
        .map(|(branch, upstream)| format!("## {branch}...{upstream}")))
}

#[derive(Default)]
pub(super) struct AheadBehind {
    // Shared ref notifications don't identify which upstream moved.
    comparison: Option<(
        gix::ObjectId,
        gix::ObjectId,
        gix::revision::plumbing::ahead_behind_counts::Outcome,
    )>,
}

impl AheadBehind {
    pub(super) fn resolve(
        &mut self,
        repo: &gix::Repository,
        format_counts: impl FnOnce(usize, usize) -> String,
    ) -> Result<Option<(String, String)>> {
        let Some(mut branch) = repo.head()?.try_into_referent() else {
            return Ok(None);
        };
        let Some(upstream_name) = branch
            .remote_tracking_ref_name(gix::remote::Direction::Fetch)
            .transpose()
            .or_raise(|| message("Could not resolve the current branch's upstream"))?
        else {
            return Ok(None);
        };
        let branch_name = branch.name().shorten().to_string();
        let name = upstream_name.shorten();
        let Some(mut upstream) = repo.try_find_reference(upstream_name.as_ref())? else {
            return Ok(Some((branch_name, format!("{name} [gone]"))));
        };
        let tip_commit_id = branch.peel_to_id()?.detach();
        let base_commit_id = upstream.peel_to_id()?.detach();
        let counts = match self.comparison {
            Some((tip, base, counts)) if (tip, base) == (tip_commit_id, base_commit_id) => counts,
            _ => {
                let counts = repo
                    .ahead_behind_counts(tip_commit_id, base_commit_id, Default::default())
                    .or_raise(|| {
                        message("Could not count commits ahead of and behind the current branch's upstream")
                    })?;
                self.comparison = Some((tip_commit_id, base_commit_id, counts));
                counts
            }
        };
        let status = format_counts(counts.ahead, counts.behind);
        let upstream = if status.is_empty() {
            name.to_string()
        } else {
            format!("{name} {status}")
        };
        Ok(Some((branch_name, upstream)))
    }
}

fn write_item(
    out: &mut dyn io::Write,
    prefix: &Path,
    item: &status::Item,
    mut quote_buf: Option<&mut Vec<u8>>,
    color: bool,
) -> Result<bool> {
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
            let code = STAGED_STYLE.apply_to(code).force_styling(color);
            write!(out, "{code:>2}  ").or_error()?;
        }
        status::Item::IndexWorktree(change) => {
            let code = match change {
                Unstaged::Modification { status, .. } => match status {
                    EntryStatus::Conflict { summary, .. } => summary.as_str(),
                    EntryStatus::Change(change) => change_code(change),
                    EntryStatus::NeedsUpdate(_) => return Ok(false),
                    EntryStatus::IntentToAdd => "A",
                },
                Unstaged::DirectoryContents {
                    entry,
                    collapsed_directory_status,
                } => {
                    if collapsed_directory_status.is_some() {
                        return Ok(false);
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
            let code = WORKTREE_STYLE.apply_to(code).force_styling(color);
            write!(out, "{code:>3} ").or_error()?;
        }
    }
    let mut write_path = |out: &mut dyn io::Write, path: &BStr| -> Result<()> {
        if prefix.as_os_str().is_empty()
            && let Some(buf) = quote_buf.as_deref_mut()
        {
            return write!(out, "{}", gix::quote::for_display(path, buf)).or_error();
        }
        let path = gix::path::from_bstr(path)?;
        let path = gix::path::relativize_with_prefix(&path, prefix);
        if let Some(buf) = quote_buf.as_deref_mut() {
            let bytes = path.as_os_str().as_encoded_bytes().as_bstr();
            write!(out, "{}", gix::quote::for_display(bytes, buf)).or_error()
        } else {
            write!(out, "{}", path.display()).or_error()
        }
    };
    if let Some(source) = source {
        write_path(out, source)?;
        write!(out, " → ").or_error()?;
    }
    write_path(out, item.location())?;
    write!(out, "{slash}").or_error()?;
    Ok(true)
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
    use std::io::Write;

    use super::*;

    #[test]
    fn snapshot_quotes_staged_paths_with_invalid_utf8() -> gix::error::TestResult {
        let item = status::Item::TreeIndex(gix::diff::index::Change::Deletion {
            location: std::borrow::Cow::Borrowed(b"old-\xff".as_bstr()),
            index: 0,
            entry_mode: gix::index::entry::Mode::FILE,
            id: std::borrow::Cow::Owned(gix::ObjectId::null(gix::hash::Kind::Sha1)),
        });
        let mut out = Vec::new();
        assert!(
            write_item(&mut out, Path::new(""), &item, Some(&mut Vec::new()), false)?,
            "the staged item is printable"
        );
        writeln!(out)?;
        assert_eq!(
            String::from_utf8(out)?,
            " D  \"old-\\xff\"\n",
            "a Git path is displayable even if it cannot be represented by a native path"
        );
        Ok(())
    }
}
