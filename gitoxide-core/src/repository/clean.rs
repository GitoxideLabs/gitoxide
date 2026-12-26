use crate::OutputFormat;

pub struct Options {
    pub debug: bool,
    pub statistics: bool,
    pub format: OutputFormat,
    pub execute: bool,
    pub ignored: bool,
    pub precious: bool,
    pub directories: bool,
    pub repositories: bool,
    pub whole_ignored_directories: bool,
    pub pathspec_matches_result: bool,
}

pub(crate) mod function {
    use std::{collections::BTreeMap, path::Path, time::Instant};

    use gix::{
        Result,
        bstr::{BString, ByteSlice},
        clean::{Item, Skip},
        dir::entry::{Kind, Property, Status},
        error::{ResultExt, bail, unsupported},
        ignore::Kind as IgnoreKind,
    };

    use crate::{
        OutputFormat,
        repository::{clean::Options, quote_path},
    };

    pub fn clean(
        repo: gix::Repository,
        out: &mut dyn std::io::Write,
        err: &mut dyn std::io::Write,
        patterns: Vec<BString>,
        Options {
            debug,
            statistics,
            format,
            execute,
            ignored,
            precious,
            directories,
            repositories,
            whole_ignored_directories,
            pathspec_matches_result,
        }: Options,
    ) -> Result<()> {
        if format != OutputFormat::Human {
            bail!(unsupported("JSON output isn't implemented yet"));
        }
        let clean = repo
            .clean()
            .ignored(ignored)
            .precious(precious)
            .directories(directories)
            .repositories(repositories)
            .whole_ignored_directories(whole_ignored_directories)
            .pathspec_matches_result(pathspec_matches_result)
            .should_interrupt(&gix::interrupt::is_triggered);
        let prefix = repo.prefix()?.unwrap_or(Path::new(""));
        let mut walk_start = statistics.then(Instant::now);
        let mut walk_elapsed = None;
        let mut entries_to_clean = 0;
        let mut skipped_options = BTreeMap::new();
        let mut pruned_entries = 0;
        let show = |Item { entry, skip }: &Item| -> Result<()> {
            if let Some(start) = walk_start.take() {
                walk_elapsed = Some(start.elapsed());
            }
            let path = &entry.rela_path;
            let diagnostic = match skip {
                Some(Skip::Pathspec) => {
                    pruned_entries += 1;
                    format_args!("prune {path:?}")
                }
                Some(Skip::Pruned) => return Ok(()),
                Some(Skip::UnknownKind) => format_args!("ignoring unreadable entry at {path:?} "),
                Some(Skip::Untrackable) => format_args!("skipped untrackable entry at {path:?}"),
                Some(Skip::MissingOptions {
                    ignored,
                    directories,
                    repositories,
                }) => {
                    *skipped_options
                        .entry((*ignored, *directories, *repositories))
                        .or_insert(0) += 1;
                    if debug {
                        let kind = match entry.disk_kind {
                            Some(Kind::Directory) => "directory",
                            Some(Kind::Repository) => "repository",
                            _ => "entry",
                        };
                        let flags = missing_flags(*ignored, *directories, *repositories);
                        writeln!(err, "DBG: skipped {kind} at {path:?} - show with {flags}").or_error()?;
                    }
                    return Ok(());
                }
                Some(Skip::CurrentDirectory) | None => {
                    entries_to_clean += 1;
                    let path = gix::path::from_bstr(path.as_bstr())?;
                    let display_path = gix::path::relativize_with_prefix(&path, prefix);
                    let action = match (execute, skip) {
                        (true, Some(Skip::CurrentDirectory)) => "Refusing to remove empty current working directory",
                        (false, Some(Skip::CurrentDirectory)) => {
                            "Would refuse to remove empty current working directory"
                        }
                        (true, _) => "removing",
                        (false, _) => "WOULD remove",
                    };
                    let suffix = match entry.disk_kind {
                        Some(Kind::Repository) => " repository",
                        Some(Kind::Directory) if entry.property == Some(Property::EmptyDirectory) => " empty",
                        _ => "",
                    };
                    let slash = if entry.disk_kind.is_some_and(|kind| kind.is_dir()) {
                        "/"
                    } else {
                        ""
                    };
                    let status = match entry.status {
                        Status::Ignored(gix::ignore::Kind::Precious) => "(💲)",
                        Status::Ignored(gix::ignore::Kind::Expendable) => "(🗑️)",
                        _ => "",
                    };
                    return writeln!(out, "{action}{suffix} {}{slash} {status}", quote_path(&display_path)).or_error();
                }
            };
            if debug {
                writeln!(err, "DBG: {diagnostic}").ok();
            }
            Ok(())
        };
        let outcome = if execute {
            clean.execute_with(patterns, show)?
        } else {
            let outcome = clean.dry_run(patterns)?;
            outcome.items().iter().try_for_each(show)?;
            outcome
        };
        let walk_elapsed = walk_elapsed.or_else(|| walk_start.map(|start| start.elapsed()));

        let mut messages: Vec<_> = skipped_options
            .into_iter()
            .map(|((ignored, directories, repositories), count)| {
                let ignore_kind = match ignored {
                    Some(IgnoreKind::Expendable) => "expendable ",
                    Some(IgnoreKind::Precious) => "precious ",
                    None => "",
                };
                let (one, many) = if directories {
                    ("directory", "directories")
                } else if repositories {
                    ("repository", "repositories")
                } else {
                    ("entry", "entries")
                };
                let kind = plural(one, many, count);
                let flags = missing_flags(ignored, directories, repositories);
                format!("Skipped {count} {ignore_kind}{kind} - show with {flags}")
            })
            .collect();
        messages.extend((!execute && pruned_entries > 0 && outcome.has_pathspec_filter()).then(|| {
            format!(
                "try to adjust your pathspec to reveal some of the {pruned_entries} pruned {entries} - show with --debug",
                entries = plural("entry", "entries", pruned_entries)
            )
        }));
        let messages = messages.join("; ");
        if entries_to_clean == 0 {
            if messages.is_empty() {
                if !execute {
                    writeln!(err, "Nothing to clean").or_error()?;
                }
            } else {
                writeln!(err, "Nothing to clean ({messages})").or_error()?;
            }
        } else if !messages.is_empty() {
            writeln!(err, "\n{messages}").ok();
        }
        if gix::interrupt::is_triggered() {
            writeln!(err, "Result may be incomplete as it was interrupted").or_error()?;
        }
        if let Some(elapsed) = walk_elapsed {
            let removals = outcome.entries().count();
            let noun = plural("removal", "removals", removals);
            out.flush().or_error()?;
            writeln!(
                err,
                "Planned {removals} {noun} in {elapsed:.2?}\n{:#?}",
                outcome.statistics()
            )
            .or_error()?;
        }
        Ok(())
    }

    fn missing_flags(ignored: Option<IgnoreKind>, directories: bool, repositories: bool) -> String {
        [
            ignored.map(|kind| match kind {
                IgnoreKind::Expendable => "-x",
                IgnoreKind::Precious => "-p",
            }),
            directories.then_some("-d"),
            repositories.then_some("-r"),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" ")
    }

    fn plural<'a>(one: &'a str, many: &'a str, number: usize) -> &'a str {
        if number == 1 { one } else { many }
    }
}
