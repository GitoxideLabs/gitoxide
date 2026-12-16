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

pub fn show(
    repo: gix::Repository,
    pathspecs: Vec<BString>,
    mut out: impl std::io::Write,
    mut err: impl std::io::Write,
    mut progress: impl gix::NestedProgress + 'static,
    Options {
        ignored,
        skip_ignored_directory_checks,
        format,
        output_format,
        submodules,
        thread_limit,
        allow_write,
        statistics,
        ahead_behind,
        index_worktree_renames,
        untracked,
    }: Options,
) -> Result<()> {
    if output_format != OutputFormat::Human {
        bail!(gix::error::unsupported("Only human format is supported right now"));
    }
    if !matches!(format, Format::Simplified) {
        bail!(unsupported("Only the simplified format is currently implemented"));
    }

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
            opts.rewrites = index_worktree_renames.map(|percentage| gix::diff::Rewrites {
                copies: None,
                percentage: Some(percentage),
                limit: 0,
                track_empty: false,
            });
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
        .index_worktree_submodules(match submodules {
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
        })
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
        match item {
            status::Item::TreeIndex(change) => {
                let location = change.location();
                let status = match change {
                    gix::diff::index::Change::Addition { .. } => "A",
                    gix::diff::index::Change::Deletion { .. } => "D",
                    gix::diff::index::Change::Modification { .. } => "M",
                    gix::diff::index::Change::Rewrite {
                        ref source_location, ..
                    } => {
                        let source_location = gix::path::from_bstr(source_location.as_ref())?;
                        let source_location = gix::path::relativize_with_prefix(&source_location, prefix);
                        writeln!(
                            out,
                            "{status: >2}  {source_rela_path} → {dest_rela_path}",
                            status = "R",
                            source_rela_path = source_location.display(),
                            dest_rela_path =
                                gix::path::relativize_with_prefix(&gix::path::from_bstr(location)?, prefix).display(),
                        )
                        .or_error()?;
                        continue;
                    }
                };
                writeln!(
                    out,
                    "{status: >2}  {rela_path}",
                    rela_path = gix::path::relativize_with_prefix(&gix::path::from_bstr(location)?, prefix).display(),
                )
                .or_error()?;
            }
            status::Item::IndexWorktree(index_worktree::Item::Modification {
                entry: _,
                entry_index: _,
                rela_path,
                status,
            }) => print_index_entry_status(&mut out, prefix, rela_path.as_ref(), status).or_error()?,
            status::Item::IndexWorktree(index_worktree::Item::DirectoryContents {
                entry,
                collapsed_directory_status,
            }) => {
                if collapsed_directory_status.is_none() {
                    writeln!(
                        out,
                        "{status: >3} {rela_path}{slash}",
                        status = "?",
                        rela_path = gix::path::relativize_with_prefix(&gix::path::from_bstr(entry.rela_path)?, prefix)
                            .display(),
                        slash = if entry.disk_kind.unwrap_or(gix::dir::entry::Kind::File).is_dir() {
                            "/"
                        } else {
                            ""
                        }
                    )
                    .or_error()?;
                }
            }
            status::Item::IndexWorktree(index_worktree::Item::Rewrite {
                source, dirwalk_entry, ..
            }) => {
                // TODO: handle multi-status characters, there can also be modifications at the same time as determined by their ID and potentially diffstats.
                writeln!(
                    out,
                    "{status: >3} {source_rela_path} → {dest_rela_path}",
                    status = "R",
                    source_rela_path =
                        gix::path::relativize_with_prefix(&gix::path::from_bstr(source.rela_path())?, prefix).display(),
                    dest_rela_path = gix::path::relativize_with_prefix(
                        &gix::path::from_bstr(dirwalk_entry.rela_path.as_bstr())?,
                        prefix
                    )
                    .display(),
                )
                .or_error()?;
            }
        }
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

fn print_index_entry_status(
    out: &mut dyn std::io::Write,
    prefix: &Path,
    rela_path: &BStr,
    status: EntryStatus<(), gix::submodule::Status>,
) -> std::io::Result<()> {
    let char_storage;
    let status = match status {
        EntryStatus::Conflict { summary, entries: _ } => summary.as_str(),
        EntryStatus::Change(change) => {
            char_storage = change_to_char(&change);
            std::str::from_utf8(std::slice::from_ref(&char_storage)).expect("valid ASCII")
        }
        EntryStatus::NeedsUpdate(_stat) => {
            return Ok(());
        }
        EntryStatus::IntentToAdd => "A",
    };

    let rela_path = gix::path::from_bstr(rela_path).map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, err))?;
    let display_path = gix::path::relativize_with_prefix(&rela_path, prefix);
    writeln!(out, "{status: >3} {}", display_path.display())
}

fn change_to_char(change: &Change<(), gix::submodule::Status>) -> u8 {
    // Known status letters: https://github.com/git/git/blob/6807fcfedab84bc8cd0fbf721bc13c4e68cda9ae/diff.h#L613
    match change {
        Change::Removed => b'D',
        Change::Type { .. } => b'T',
        Change::SubmoduleModification(_) => b'M',
        Change::Modification {
            executable_bit_changed, ..
        } => {
            if *executable_bit_changed {
                b'X'
            } else {
                b'M'
            }
        }
    }
}
