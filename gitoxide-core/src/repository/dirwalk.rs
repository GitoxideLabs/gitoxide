use std::{io, ops::ControlFlow, time::Instant};

use gix::{
    Error, Pathspec, Result,
    bstr::BString,
    dir::{
        EntryRef,
        entry::{PathspecMatch, Status},
        walk::{Action, Delegate},
    },
    error::{ResultExt, bail, message, unsupported},
};

use crate::OutputFormat;

pub struct Options {
    pub output_format: OutputFormat,
    pub statistics: bool,
    pub entries: bool,
    pub dirwalk: gix::dirwalk::Options,
    pub emit_pruned: bool,
    pub empty_patterns_match_prefix: bool,
    pub pathspec_matches_result: bool,
}

pub fn walk(
    repo: gix::Repository,
    patterns: Vec<BString>,
    mut out: impl std::io::Write,
    mut err: impl std::io::Write,
    Options {
        output_format,
        statistics,
        entries,
        dirwalk,
        emit_pruned,
        empty_patterns_match_prefix,
        pathspec_matches_result,
    }: Options,
) -> Result<()> {
    if output_format != OutputFormat::Human {
        bail!(unsupported("Only human format is supported right now"));
    }
    let index = repo.index_or_empty()?;
    let start = statistics.then(Instant::now);
    let dirwalk = dirwalk
        .emit_pruned(emit_pruned)
        .empty_patterns_match_prefix(empty_patterns_match_prefix);
    let mut delegate = Entries {
        out: entries.then_some(&mut out as &mut dyn io::Write),
        error: None,
        result_pathspec: None,
        emit_pruned,
        returned_entries: 0,
    };
    let result = if pathspec_matches_result {
        let Some(workdir) = repo.workdir() else {
            bail!(unsupported("A working tree is required to perform a directory walk"));
        };
        let pathspec = repo.pathspec(
            patterns,
            &index,
            gix::worktree::stack::state::attributes::Source::WorktreeThenIdMapping,
            gix::pathspec::Options {
                empty_patterns_match_prefix,
                inherit_ignore_case: true,
            },
        )?;
        let prefix = if empty_patterns_match_prefix {
            repo.prefix()?
        } else {
            None
        };
        let search = pathspec
            .search()
            .exclusions_for_result_traversal(prefix, &repo.current_dir().join(workdir))?;
        delegate.result_pathspec = Some(pathspec);
        repo.dirwalk_with_search(&index, search, dirwalk, &mut delegate)
    } else {
        repo.dirwalk(&index, patterns, dirwalk, &mut delegate)
    };
    if let Some(error) = delegate.error {
        return Err(error);
    }
    let mut outcome = result?;
    if pathspec_matches_result {
        outcome.dirwalk.returned_entries = delegate.returned_entries;
    }
    let returned = outcome.dirwalk.returned_entries;

    if let Some(start) = start {
        let elapsed = start.elapsed();
        if entries {
            out.flush().or_error()?;
        }
        writeln!(err, "dirwalk done {returned} entries in {elapsed:.2?}").or_error()?;
        writeln!(err, "Traversal root {}", outcome.traversal_root.display()).or_error()?;
        writeln!(err, "{:?}", outcome.dirwalk).or_error()?;
    } else if !entries {
        writeln!(out, "{returned}").or_error()?;
    }
    Ok(())
}

struct Entries<'a> {
    out: Option<&'a mut dyn io::Write>,
    error: Option<Error>,
    result_pathspec: Option<Pathspec<'a>>,
    emit_pruned: bool,
    returned_entries: usize,
}

impl Delegate for Entries<'_> {
    fn should_interrupt(&self) -> bool {
        gix::interrupt::is_triggered()
    }

    fn can_recurse(&mut self, _entry: EntryRef<'_>, default: bool) -> bool {
        default
    }

    fn emit(&mut self, mut entry: EntryRef<'_>, collapsed_directory_status: Option<Status>) -> Action {
        if let Some(pathspec) = &mut self.result_pathspec {
            if !entry.status.is_pruned() && entry.pathspec_match.is_some_and(|m| m != PathspecMatch::Excluded) {
                match pathspec
                    .pattern_matching_relative_path(entry.rela_path.as_ref(), entry.disk_kind.map(|kind| kind.is_dir()))
                {
                    Ok(matched) => entry.pathspec_match = matched.map(Into::into),
                    Err(err) => {
                        self.error = Some(err);
                        return ControlFlow::Break(());
                    }
                }
            }
            if !self.emit_pruned && entry.pathspec_match.is_none_or(|m| m == PathspecMatch::Excluded) {
                return ControlFlow::Continue(());
            }
            self.returned_entries += 1;
        }
        if let Some(out) = self.out.as_mut()
            && let Err(error) = writeln!(
                out,
                "{entry:?} collapsed_directory_status={collapsed_directory_status:?}"
            )
            .or_raise(|| message("Could not write directory walk entry"))
        {
            self.error = Some(error);
            return ControlFlow::Break(());
        }
        ControlFlow::Continue(())
    }
}
