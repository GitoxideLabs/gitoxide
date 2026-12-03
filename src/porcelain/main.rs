use clap::{CommandFactory, Parser};
use gitoxide_core as core;
use gix::{
    Result,
    error::{OptionExt, ResultExt, message},
};

use crate::{
    porcelain::options::{Args, Subcommands},
    shared::pretty::prepare_and_run,
};

pub fn main() -> Result<()> {
    let args: Args = Args::parse_from(gix::env::args_os());
    gix::interrupt::init_handler_default(1)?;
    let verbose = !args.quiet;
    let config = args.config;
    #[cfg(feature = "gitoxide-core-tools")]
    let threads = args.threads;
    #[cfg(feature = "gitoxide-core-tools")]
    let discover = |directory: &std::path::Path| {
        gix::ThreadSafeRepository::discover_opts(directory, Default::default(), |options, _| config.apply(options))
            .map(Into::into)
    };

    match args.cmd {
        #[cfg(debug_assertions)]
        Subcommands::Panic => prepare_and_run(
            "panic-behaviour",
            verbose,
            crate::shared::STANDARD_RANGE,
            move |_progress, _out, _err| panic!("something went very wrong"),
        ),
        Subcommands::Init { directory } if !config.values.is_empty() => gix::ThreadSafeRepository::init_opts(
            directory.unwrap_or_default(),
            gix::create::Kind::WithWorktree,
            Default::default(),
            config.apply(gix::open::Options::default_for_level(gix::sec::Trust::Full)),
        )
        .or_raise(|| message("Repository initialization failed"))
        .map(|_| ()),
        Subcommands::Init { directory } => core::repository::init(directory).map(|_| ()),
        #[cfg(feature = "gitoxide-core-tools")]
        Subcommands::Tool(tool) => match tool {
            #[cfg(feature = "gitoxide-core-tools-query")]
            crate::porcelain::options::ToolCommands::Query(crate::porcelain::options::tools::Query {
                object_cache_size_mb,
                find_copies_harder,
                repo_dir,
                cmd,
            }) => {
                use gitoxide_core::query;
                prepare_and_run(
                    "query",
                    verbose,
                    crate::shared::STANDARD_RANGE,
                    move |mut progress, out, err| {
                        let engine = query::prepare_with_repository(
                            discover(&repo_dir)?,
                            &mut progress,
                            &mut *err,
                            query::Options {
                                object_cache_size_mb,
                                find_copies_harder,
                                threads,
                            },
                        )?;
                        match cmd {
                            None => writeln!(err, "Choose a command for the query engine").or_error()?,
                            Some(crate::porcelain::options::tools::query::Command::TracePath { path }) => {
                                engine.run(
                                    query::Command::TracePath {
                                        spec: crate::shared::parse_pathspec_argument(path),
                                    },
                                    out,
                                    progress,
                                )?;
                            }
                        }
                        Ok(())
                    },
                )
            }
            crate::porcelain::options::ToolCommands::EstimateHours(
                crate::porcelain::options::tools::EstimateHours {
                    working_dir,
                    rev_spec,
                    no_bots,
                    file_stats,
                    line_stats,
                    show_pii,
                    omit_unify_identities,
                },
            ) => {
                use gitoxide_core::hours;
                prepare_and_run(
                    "estimate-hours",
                    verbose,
                    crate::shared::STANDARD_RANGE,
                    move |progress, out, _err| {
                        hours::estimate_with_repository(
                            discover(&working_dir)?,
                            rev_spec.as_ref(),
                            progress,
                            hours::Context {
                                show_pii,
                                ignore_bots: no_bots,
                                threads,
                                file_stats,
                                line_stats,
                                omit_unify_identities,
                                out,
                            },
                        )
                    },
                )
            }
            crate::porcelain::options::ToolCommands::Find { root, debug } => {
                use gitoxide_core::organize;
                prepare_and_run(
                    "find",
                    verbose,
                    crate::shared::STANDARD_RANGE,
                    move |progress, out, _err| {
                        organize::discover(
                            root.unwrap_or_else(|| [std::path::Component::CurDir].iter().collect()),
                            out,
                            progress,
                            debug,
                            threads,
                        )
                    },
                )
            }
            crate::porcelain::options::ToolCommands::Organize {
                destination_directory,
                execute,
                repository_source,
            } => {
                use gitoxide_core::organize;
                prepare_and_run(
                    "organize",
                    verbose,
                    crate::shared::STANDARD_RANGE,
                    move |progress, _out, _err| {
                        let origin_url = if config.values.is_empty() {
                            None
                        } else {
                            gix::config(None, &config.apply(gix::open::Options::isolated()))?
                                .string("remote.origin.url")
                        };
                        organize::run_with_origin_override(
                            if execute {
                                organize::Mode::Execute
                            } else {
                                organize::Mode::Simulate
                            },
                            repository_source.unwrap_or_else(|| [std::path::Component::CurDir].iter().collect()),
                            destination_directory.unwrap_or_else(|| [std::path::Component::CurDir].iter().collect()),
                            progress,
                            threads,
                            origin_url.as_ref().map(AsRef::as_ref),
                        )
                    },
                )
            }
        },
        Subcommands::Completions { shell, out_dir } => {
            let mut app = Args::command();

            let shell = shell
                .or_else(clap_complete::Shell::from_env)
                .ok_or_raise(|| message("The shell could not be derived from the environment"))?;

            let bin_name = app.get_name().to_owned();
            if let Some(out_dir) = out_dir {
                clap_complete::generate_to(shell, &mut app, bin_name, &out_dir).or_error()?;
            } else {
                clap_complete::generate(shell, &mut app, bin_name, &mut std::io::stdout());
            }
            Ok(())
        }
    }?;
    Ok(())
}
