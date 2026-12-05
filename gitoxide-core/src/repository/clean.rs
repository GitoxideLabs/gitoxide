use crate::OutputFormat;

pub struct Options {
    pub debug: bool,
    pub format: OutputFormat,
    pub execute: bool,
    pub ignored: bool,
    pub precious: bool,
    pub directories: bool,
    pub repositories: bool,
    pub pathspec_matches_result: bool,
}
pub(crate) mod function {
    use std::{borrow::Cow, path::Path};

    use gix::{
        Pathspec, Result,
        bstr::BString,
        dir::{
            EntryRef,
            entry::{Kind, PathspecMatch, Status},
            walk::{self, EmissionMode, ForDeletionMode, IgnoredForDeletion},
        },
        error::{ResultExt, bail, unsupported},
    };

    use crate::{OutputFormat, repository::clean::Options};

    pub fn clean(
        repo: gix::Repository,
        out: &mut dyn std::io::Write,
        err: &mut dyn std::io::Write,
        patterns: Vec<BString>,
        Options {
            debug,
            format,
            mut execute,
            ignored,
            precious,
            directories,
            repositories,
            pathspec_matches_result,
        }: Options,
    ) -> Result<()> {
        if format != OutputFormat::Human {
            bail!(gix::error::unsupported("JSON output isn't implemented yet"));
        }
        let Some(workdir) = repo.workdir() else {
            bail!(unsupported("Need a worktree to clean, this is a bare repository"));
        };

        let index = repo.index_or_empty()?;
        let directories = directories || !pathspec_matches_result && !patterns.is_empty();
        let has_pathspec_filter = patterns.iter().any(|pattern| !pattern.is_empty() && pattern != ":");
        let mut collect = InterruptibleCollect {
            skip_untracked_directories: !directories && !has_pathspec_filter,
            ..Default::default()
        };
        // Don't let a directory we'll skip hide files matched by a result pathspec.
        let emission = if directories || !has_pathspec_filter {
            EmissionMode::CollapseDirectory
        } else {
            EmissionMode::Matching
        };
        let options = repo
            .dirwalk_options()?
            .emit_pruned(true)
            .for_deletion(Some(ForDeletionMode::IgnoredDirectoriesCanHideNestedRepositories))
            .ignored_for_deletion(match (ignored, precious) {
                (true, true) => IgnoredForDeletion::All,
                (true, false) => IgnoredForDeletion::Expendable,
                (false, true) => IgnoredForDeletion::Precious,
                (false, false) => IgnoredForDeletion::None,
            })
            .emit_untracked(emission)
            .emit_ignored(Some(emission))
            .empty_patterns_match_prefix(true)
            .emit_empty_directories(true);
        let prefix = repo.prefix()?;
        if pathspec_matches_result {
            let pathspec = repo.pathspec(
                patterns,
                &index,
                gix::worktree::stack::state::attributes::Source::WorktreeThenIdMapping,
                gix::pathspec::Options {
                    empty_patterns_match_prefix: true,
                    inherit_ignore_case: true,
                },
            )?;
            // Exclusions must prevent collapse, not just filter out individual results.
            let search = pathspec.search().exclusions_for_result_traversal(prefix, workdir)?;
            collect.result_pathspec = Some(pathspec);
            let walk = repo.dirwalk_with_search(&index, search, options, &mut collect);
            if let Some(err) = collect.error.take() {
                return Err(err);
            }
            walk?;
        } else {
            repo.dirwalk(&index, patterns, options, &mut collect)?;
        }

        let prefix = prefix.unwrap_or(Path::new(""));
        let entries = collect.inner.into_entries_by_path();
        let mut entries_to_clean = 0;
        let mut skipped_directories = 0;
        let mut skipped_ignored = 0;
        let mut skipped_precious = 0;
        let mut skipped_repositories = 0;
        let mut pruned_entries = 0;
        for (entry, dir_status) in entries.into_iter() {
            if dir_status.is_some() {
                if debug {
                    writeln!(
                        err,
                        "DBG: prune \"{}\" {:?} as parent dir is used instead",
                        entry.rela_path, entry.status
                    )
                    .ok();
                }
                continue;
            }

            let pathspec_includes_entry = entry.pathspec_match.is_some_and(|m| m != PathspecMatch::Excluded);
            pruned_entries += usize::from(!pathspec_includes_entry);
            if !pathspec_includes_entry && debug {
                writeln!(err, "DBG: prune \"{}\"", entry.rela_path).ok();
            }
            if entry.status.is_pruned() || !pathspec_includes_entry {
                continue;
            }

            let keep = match entry.status {
                Status::Pruned => {
                    unreachable!("BUG: we skipped these above")
                }
                Status::Tracked => {
                    unreachable!("BUG: tracked aren't emitted")
                }
                Status::Ignored(gix::ignore::Kind::Expendable) => {
                    skipped_ignored += usize::from(!ignored);
                    ignored
                }
                Status::Ignored(gix::ignore::Kind::Precious) => {
                    skipped_precious += usize::from(!precious);
                    precious
                }
                Status::Untracked => true,
            };
            let Some(disk_kind) = entry.disk_kind else {
                if debug {
                    writeln!(err, "DBG: ignoring unreadable entry at \"{}\" ", entry.rela_path).ok();
                }
                continue;
            };
            if !keep {
                if debug {
                    writeln!(err, "DBG: prune \"{}\" as -x or -p is missing", entry.rela_path).ok();
                }
                continue;
            }

            match disk_kind {
                Kind::Untrackable => {
                    if debug {
                        writeln!(err, "DBG: skipped untrackable entry at \"{}\"", entry.rela_path).ok();
                    }
                    continue;
                }
                Kind::File | Kind::Symlink => {}
                Kind::Directory => {
                    if !directories {
                        skipped_directories += 1;
                        if debug {
                            writeln!(err, "DBG: prune \"{}\" as -d is missing", entry.rela_path).ok();
                        }
                        continue;
                    }
                }
                Kind::Repository => {
                    if !repositories {
                        skipped_repositories += 1;
                        if debug {
                            writeln!(err, "DBG: skipped repository at \"{}\"", entry.rela_path).or_error()?;
                        }
                        continue;
                    }
                }
            }

            let entry_path = gix::path::from_bstr(entry.rela_path)?;
            let display_path = gix::path::relativize_with_prefix(&entry_path, prefix);
            if gix::interrupt::is_triggered() {
                execute = false;
            }
            let mut may_remove_this_entry = execute;
            writeln!(
                out,
                "{maybe}{suffix} {}{} {status}",
                display_path.display(),
                if disk_kind.is_dir() { "/" } else { Default::default() },
                status = match entry.status {
                    Status::Ignored(kind) => {
                        Cow::Owned(format!(
                            "({})",
                            match kind {
                                gix::ignore::Kind::Precious => "💲",
                                gix::ignore::Kind::Expendable => "🗑️",
                            }
                        ))
                    }
                    Status::Untracked => {
                        "".into()
                    }
                    status =>
                        if debug {
                            format!("(DBG: {status:?})").into()
                        } else {
                            "".into()
                        },
                },
                maybe = if entry.property == Some(gix::dir::entry::Property::EmptyDirectoryAndCWD) {
                    may_remove_this_entry = false;
                    if execute {
                        "Refusing to remove empty current working directory"
                    } else {
                        "Would refuse to remove empty current working directory"
                    }
                } else if execute {
                    "removing"
                } else {
                    "WOULD remove"
                },
                suffix = match disk_kind {
                    Kind::Untrackable => unreachable!("always skipped earlier"),
                    Kind::Directory if entry.property == Some(gix::dir::entry::Property::EmptyDirectory) => {
                        " empty"
                    }
                    Kind::Repository => {
                        " repository"
                    }
                    Kind::File | Kind::Symlink | Kind::Directory => {
                        ""
                    }
                },
            )
            .or_error()?;

            if may_remove_this_entry {
                let path = workdir.join(entry_path);
                if disk_kind.is_dir() {
                    std::fs::remove_dir_all(path).or_error()?;
                } else {
                    std::fs::remove_file(path).or_error()?;
                }
            } else {
                entries_to_clean += 1;
            }
        }
        if !execute {
            let mut messages = Vec::new();
            messages.extend((skipped_directories > 0).then(|| {
                format!(
                    "Skipped {skipped_directories} {directories} - show with -d",
                    directories = plural("directory", "directories", skipped_directories)
                )
            }));
            messages.extend((skipped_repositories > 0).then(|| {
                format!(
                    "Skipped {skipped_repositories} {repositories} - show with -r",
                    repositories = plural("repository", "repositories", skipped_repositories)
                )
            }));
            messages.extend((skipped_ignored > 0).then(|| {
                format!(
                    "Skipped {skipped_ignored} expendable {entries} - show with -x",
                    entries = plural("entry", "entries", skipped_ignored)
                )
            }));
            messages.extend((skipped_precious > 0).then(|| {
                format!(
                    "Skipped {skipped_precious} precious {entries} - show with -p",
                    entries = plural("entry", "entries", skipped_precious)
                )
            }));
            messages.extend((pruned_entries > 0 && has_pathspec_filter).then(|| {
                format!(
                    "try to adjust your pathspec to reveal some of the {pruned_entries} pruned {entries} - show with --debug",
                    entries = plural("entry", "entries", pruned_entries)
                )
            }));
            let make_msg = || -> String {
                if messages.is_empty() {
                    return String::new();
                }
                messages.join("; ")
            };
            let wrap_in_parens = |msg: String| if msg.is_empty() { msg } else { format!(" ({msg})") };
            if entries_to_clean > 0 {
                let msg = make_msg();
                if !msg.is_empty() {
                    writeln!(err, "\n{msg}").ok();
                }
            } else {
                writeln!(err, "Nothing to clean{}", wrap_in_parens(make_msg())).or_error()?;
            }
            if gix::interrupt::is_triggered() {
                writeln!(err, "Result may be incomplete as it was interrupted").or_error()?;
            }
        }
        Ok(())
    }

    fn plural<'a>(one: &'a str, many: &'a str, number: usize) -> &'a str {
        if number == 1 { one } else { many }
    }

    #[derive(Default)]
    struct InterruptibleCollect<'repo> {
        inner: gix::dir::walk::delegate::Collect,
        skip_untracked_directories: bool,
        result_pathspec: Option<Pathspec<'repo>>,
        error: Option<gix::Error>,
    }

    impl gix::dir::walk::Delegate for InterruptibleCollect<'_> {
        fn can_recurse(&mut self, entry: EntryRef<'_>, default: bool) -> bool {
            // Without `-d` or a pathspec, `git clean` still looks for untracked files in
            // tracked directories, but does not descend into untracked or ignored directories.
            // Exempt the worktree root (empty relative path), which need not be tracked.
            if self.skip_untracked_directories && !entry.rela_path.is_empty() && entry.status != Status::Tracked {
                return false;
            }
            default
        }

        fn should_interrupt(&self) -> bool {
            gix::interrupt::is_triggered()
        }

        fn emit(&mut self, mut entry: EntryRef<'_>, collapsed_directory_status: Option<Status>) -> walk::Action {
            if let Some(pathspec) = &mut self.result_pathspec
                && !entry.status.is_pruned()
                && entry.pathspec_match.is_some_and(|m| m != PathspecMatch::Excluded)
            {
                match pathspec
                    .pattern_matching_relative_path(entry.rela_path.as_ref(), entry.disk_kind.map(|kind| kind.is_dir()))
                {
                    Ok(matched) => entry.pathspec_match = matched.map(Into::into),
                    Err(err) => {
                        self.error = Some(err);
                        return std::ops::ControlFlow::Break(());
                    }
                }
            }
            self.inner.emit(entry, collapsed_directory_status)
        }
    }
}
