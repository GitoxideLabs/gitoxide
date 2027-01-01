use std::{
    io::{self, Write},
    path::Path,
};

use gix::{
    Result,
    bstr::{BStr, ByteSlice},
    diff::rewrites::Similarity,
    error::{OptionExt, ResultExt, message},
    index::entry::Mode,
    status::{
        index_worktree,
        plumbing::index_as_worktree::{Change, EntryStatus},
    },
};

use super::{
    Changes, StagedChange, SubmoduleChanges, display_prefix, other_path, relative_path, rewrite_code, staged_code,
    terminator,
};

pub(super) fn write(repo: &gix::Repository, changes: &Changes<'_>, nul: bool, out: &mut dyn Write) -> Result<()> {
    let null_id = repo.object_hash().null();
    let mut worktree = gix::status::plumbing::SymlinkCheck::new(
        repo.workdir()
            .ok_or_raise(|| message("Status requires a worktree"))?
            .to_owned(),
        gix::fs::symlink::Junctions::Allow,
    );
    let config = repo.config_snapshot();
    let executable_bit = config.boolean("core.fileMode").unwrap_or(true);
    let symlinks = config
        .boolean("core.symlinks")
        .unwrap_or(gix::fs::Capabilities::default().symlink);
    let quote_non_ascii = config.boolean("core.quotePath").unwrap_or(true);
    let prefix = if nul { Path::new("") } else { display_prefix(repo)? };
    let eol = terminator(nul);
    let mut conflicts = Vec::new();

    for (&path, change) in &changes.tracked {
        let staged = change.staged;
        let x = staged.map_or('.', staged_code);
        let mut rewrite = match staged {
            Some(StagedChange::Rewrite {
                source_location,
                similarity,
                ..
            }) => Some((
                source_location.as_ref(),
                x,
                similarity.map_or(100, Similarity::percentage),
            )),
            _ => None,
        };
        let (y, worktree_index, mode) = match change.worktree {
            Some(index_worktree::Item::Modification { entry, status, .. }) => {
                let (y, index, mode) = match status {
                    EntryStatus::Conflict { summary, entries } => {
                        conflicts.push((path, summary, entries, entry.mode));
                        continue;
                    }
                    EntryStatus::IntentToAdd => {
                        let mode = worktree_mode(&mut worktree, path, entry.mode, symlinks, executable_bit)?;
                        ('A', None, mode)
                    }
                    EntryStatus::Change(status) => {
                        let (y, mode) = match status {
                            Change::Removed => ('D', Mode::empty()),
                            Change::Type { worktree_mode } => ('T', *worktree_mode),
                            Change::SubmoduleModification(_) => ('M', entry.mode),
                            Change::Modification {
                                executable_bit_changed, ..
                            } => {
                                let mode = if *executable_bit_changed {
                                    gix::index::entry::mode::Change::ExecutableBit.apply(entry.mode)
                                } else {
                                    entry.mode
                                };
                                ('M', mode)
                            }
                        };
                        (y, Some((entry.mode, entry.id)), mode)
                    }
                    EntryStatus::NeedsUpdate(_) => unreachable!("stat-only changes were filtered"),
                };
                (y, index, Some(mode))
            }
            Some(index_worktree::Item::Rewrite {
                source,
                similarity,
                copy,
                ..
            }) => {
                let entry = match source {
                    index_worktree::RewriteSource::RewriteFromIndex { source_entry, .. } => Some(source_entry),
                    index_worktree::RewriteSource::CopyFromDirectoryEntry { .. } => None,
                };
                let index = entry.map(|entry| (entry.mode, entry.id));
                let y = rewrite_code(*copy);
                let mode = worktree_mode(
                    &mut worktree,
                    path,
                    entry.map_or(Mode::empty(), |e| e.mode),
                    symlinks,
                    executable_bit,
                )?;
                rewrite = rewrite.or(Some((
                    source.rela_path(),
                    y,
                    similarity.map_or(100, Similarity::percentage),
                )));
                (y, index, Some(mode))
            }
            Some(index_worktree::Item::DirectoryContents { .. }) => {
                unreachable!("untracked and ignored entries are separate")
            }
            None => ('.', None, None),
        };

        let (head, index) = match staged {
            Some(staged) => (
                staged.lhs_fields().map(|(_, _, mode, id)| (mode, id.to_owned())),
                staged.rhs_fields().map(|(_, _, mode, id)| (mode, id.to_owned())),
            ),
            None => (worktree_index, worktree_index),
        };
        let (mh, hh) = head.unwrap_or((Mode::empty(), null_id));
        let (mi, hi) = index.unwrap_or((Mode::empty(), null_id));
        let mw = mode.unwrap_or(mi);
        let sub = submodule_token([mh, mi, mw].iter().any(Mode::is_submodule), change.submodule);
        let record = if rewrite.is_some() { '2' } else { '1' };

        write!(
            out,
            "{record} {x}{y} {} {mh:06o} {mi:06o} {mw:06o} {hh} {hi} ",
            sub.as_bstr()
        )
        .or_error()?;
        if let Some((source, kind, score)) = rewrite {
            write!(out, "{kind}{score} ").or_error()?;
            write_path(out, path, prefix, nul, quote_non_ascii)?;
            out.write_all(if nul { b"\0" } else { b"\t" }).or_error()?;
            write_path(out, source, prefix, nul, quote_non_ascii)?;
        } else {
            write_path(out, path, prefix, nul, quote_non_ascii)?;
        }
        write!(out, "{eol}").or_error()?;
    }

    for (path, summary, stages, index_mode) in conflicts {
        let [(m1, h1), (m2, h2), (m3, h3)] = stages.each_ref().map(|entry| {
            entry
                .as_ref()
                .map_or((Mode::empty(), null_id), |entry| (entry.mode, entry.id))
        });
        let mw = worktree_mode(&mut worktree, path, index_mode, symlinks, executable_bit)?;
        // Git derives this token from the worktree mode for an unmerged entry.
        let sub = if mw.is_submodule() { "S..." } else { "N..." };
        write!(
            out,
            "u {} {sub} {m1:06o} {m2:06o} {m3:06o} {mw:06o} {h1} {h2} {h3} ",
            summary.as_str()
        )
        .or_error()?;
        write_path(out, path, prefix, nul, quote_non_ascii)?;
        write!(out, "{eol}").or_error()?;
    }
    for (code, entries) in [('?', &changes.untracked), ('!', &changes.ignored)] {
        for entry in entries.values() {
            write!(out, "{code} ").or_error()?;
            write_path(out, &other_path(entry), prefix, nul, quote_non_ascii)?;
            write!(out, "{eol}").or_error()?;
        }
    }
    Ok(())
}

fn worktree_mode(
    worktree: &mut gix::status::plumbing::SymlinkCheck,
    path: &BStr,
    index_mode: Mode,
    symlinks: bool,
    executable_bit: bool,
) -> Result<Mode> {
    let metadata = worktree
        .verified_path(gix::path::from_bstr(path)?.as_ref())
        .and_then(std::fs::symlink_metadata);
    let metadata = match metadata {
        Ok(metadata) => metadata,
        Err(err)
            if matches!(err.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory)
                || err
                    .get_ref()
                    .and_then(|err| err.downcast_ref::<gix::error::Message>())
                    .is_some_and(|err| gix::error::classify(err).is_validation()) =>
        {
            return Ok(Mode::empty());
        }
        Err(err) => return Err(err).or_raise(|| gix::error::message!("Could not read worktree mode for {path:?}")),
    };
    Ok(
        if metadata.is_symlink() || (!symlinks && metadata.is_file() && index_mode == Mode::SYMLINK) {
            Mode::SYMLINK
        } else if metadata.is_file() {
            if (executable_bit && gix::fs::is_executable(&metadata))
                || (!executable_bit && index_mode == Mode::FILE_EXECUTABLE)
            {
                Mode::FILE_EXECUTABLE
            } else {
                Mode::FILE
            }
        } else if metadata.is_dir() && index_mode.is_submodule() {
            Mode::COMMIT
        } else {
            Mode::empty()
        },
    )
}

fn submodule_token(gitlink: bool, state: SubmoduleChanges) -> [u8; 4] {
    if gitlink {
        [
            b'S',
            if state.commit { b'C' } else { b'.' },
            if state.modified() { b'M' } else { b'.' },
            if state.untracked != 0 { b'U' } else { b'.' },
        ]
    } else {
        *b"N..."
    }
}

fn write_path(out: &mut dyn Write, path: &BStr, prefix: &Path, nul: bool, quote_non_ascii: bool) -> Result<()> {
    if nul {
        out.write_all(path)
    } else {
        let path = relative_path(path, prefix)?;
        out.write_all(&gix::quote::ansi_c::quote_with_non_ascii(&path, quote_non_ascii))
    }
    .or_error()
}
