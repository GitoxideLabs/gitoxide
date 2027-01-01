use std::{io, path::Path};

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

mod monitor;
pub use monitor::monitor;

pub enum Submodules {
    /// display all information about submodules, including ref changes, modifications and untracked files.
    All,
    /// Compare only the configuration of the superprojects commit with the actually checked out `HEAD` commit.
    RefChange,
    /// See if there are worktree modifications compared to the index, but do not check for untracked files.
    Modifications,
    /// Ignore all submodule changes.
    None,
}

#[derive(Copy, Clone)]
pub enum Ignored {
    Collapsed,
    Matching,
}

#[derive(Copy, Clone)]
pub enum Format {
    Simplified,
    PorcelainV2,
}

pub struct Options {
    pub ignored: Option<Ignored>,
    /// Assume skipped ignored directories contain entries when collapsing ignored output.
    pub skip_ignored_directory_checks: bool,
    pub format: Format,
    pub output_format: OutputFormat,
    pub submodules: Option<Submodules>,
    pub thread_limit: Option<usize>,
    pub statistics: bool,
    /// Show exact commit counts relative to the current branch's locally available fetch upstream.
    pub ahead_behind: bool,
    pub allow_write: bool,
    pub index_worktree_renames: Option<f32>,
    pub untracked: Option<gix::status::UntrackedFiles>,
}

impl Options {
    fn validate_format(&self) -> Result<()> {
        if self.output_format != OutputFormat::Human {
            bail!(unsupported("Only human format is supported right now"));
        }
        if !matches!(self.format, Format::Simplified) {
            bail!(unsupported("Only the simplified format is currently implemented"));
        }
        Ok(())
    }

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
                gix::status::Submodule::Given {
                    ignore,
                    check_dirty: false,
                }
            }
            None => gix::status::Submodule::AsConfigured { check_dirty: false },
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
    options.validate_format()?;
    let Options {
        ignored,
        skip_ignored_directory_checks,
        thread_limit,
        allow_write,
        statistics,
        ahead_behind,
        untracked,
        ..
    } = options;
    let start = std::time::Instant::now();
    if ahead_behind {
        print_ahead_behind(&repo, &mut out)?;
    }
    let prefix = repo.prefix()?.unwrap_or(Path::new(""));
    let index_progress = progress.add_child("traverse index");
    let mut status = repo
        .status(index_progress)?
        .should_interrupt(gix::interrupt::is_triggered);
    if let Some(untracked) = untracked {
        status = status.untracked_files(untracked);
    }
    let mut iter = status
        .index_worktree_options_mut(|opts| {
            opts.rewrites = options.rewrites();
            if let Some(dirwalk) = opts.dirwalk_options.as_mut() {
                if opts.rewrites.is_some() {
                    dirwalk.set_emit_untracked(EmissionMode::Matching);
                }
                if let Some(ignored) = ignored {
                    let emission = match ignored {
                        Ignored::Collapsed if opts.rewrites.is_none() => EmissionMode::CollapseDirectory,
                        Ignored::Collapsed | Ignored::Matching => EmissionMode::Matching,
                    };
                    dirwalk
                        .set_ignored_directories(IgnoredDirectories::Inspect {
                            check_empty: emission == EmissionMode::CollapseDirectory && !skip_ignored_directory_checks,
                        })
                        .set_emit_ignored(Some(emission));
                }
            }
            opts.thread_limit = thread_limit.or(opts.thread_limit);
            opts.sorting = Some(gix::status::plumbing::index_as_worktree_with_renames::Sorting::ByPathCaseSensitive);
        })
        .index_worktree_submodules(options.submodules())
        .into_iter(pathspecs)?;

    for item in iter.by_ref() {
        let item = match item {
            Ok(item) => item,
            Err(error) if error.error().is::<status::plumbing::EntryError>() => {
                writeln!(err, "warning: {}: {}", error.error(), error.probable_cause()).or_error()?;
                continue;
            }
            Err(error) => return Err(error),
        };
        print_item(&mut out, prefix, &item, None)?;
    }
    if gix::interrupt::is_triggered() {
        bail!(gix::error::cancelled("interrupted by user"));
    }

    let out = iter.outcome_mut().expect("successful iteration has outcome");

    if out.has_changes() && allow_write {
        out.write_changes().transpose()?;
    }

    if statistics {
        writeln!(err, "{outcome:#?}", outcome = out.index_worktree).ok();
    }

    progress.init(Some(out.worktree_index.entries().len()), gix::progress::count("files"));
    progress.set(out.worktree_index.entries().len());
    progress.show_throughput(start);
    Ok(())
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
        .ahead_behind_counts(
            tip_commit_id,
            base_commit_id,
            gix::revision::plumbing::ahead_behind_counts::Options { require_exact: true },
        )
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

fn print_item(
    out: &mut dyn io::Write,
    prefix: &Path,
    item: &status::Item,
    mut quote_buf: Option<&mut Vec<u8>>,
) -> Result<()> {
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
