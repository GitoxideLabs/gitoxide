use crate::OutputFormat;

pub struct Options {
    pub format: OutputFormat,
    pub bare: bool,
    pub handshake_info: bool,
    pub no_tags: bool,
    pub shallow: gix::remote::fetch::Shallow,
    pub ref_name: Option<gix::refs::PartialName>,
    pub revision: Option<gix::bstr::BString>,
    #[cfg(unix)]
    pub cache_daemon: Option<gix::credentials::program::cache::DaemonCommand>,
}

pub const PROGRESS_RANGE: std::ops::RangeInclusive<u8> = 1..=3;

pub(crate) mod function {
    use std::{borrow::Cow, ffi::OsStr};

    use gix::{
        NestedProgress, Result,
        bstr::BString,
        error::{OptionExt, ResultExt, bail},
        remote::fetch::Status,
    };

    use super::Options;
    use crate::{OutputFormat, repository::fetch::function::print_updates};

    pub fn clone<P>(
        url: impl AsRef<OsStr>,
        directory: Option<impl Into<std::path::PathBuf>>,
        overrides: Vec<BString>,
        mut progress: P,
        mut out: impl std::io::Write,
        mut err: impl std::io::Write,
        Options {
            format,
            handshake_info,
            bare,
            no_tags,
            ref_name,
            revision,
            shallow,
            #[cfg(unix)]
            cache_daemon,
        }: Options,
    ) -> Result<()>
    where
        P: NestedProgress,
        P::SubProgress: 'static,
    {
        if format != OutputFormat::Human {
            bail!(gix::error::unsupported("JSON output isn't yet supported for fetching."));
        }

        let url = gix::path::os_str_into_bstr(url.as_ref())?;
        let directory = directory.map_or_else(
            || {
                let parsed = gix::url::parse(url)?;
                let path = gix::path::from_bstr(Cow::Borrowed(parsed.path.as_ref()))?;
                if !bare && path.extension() == Some(OsStr::new("git")) {
                    path.file_stem().map(Into::into)
                } else {
                    path.file_name().map(Into::into)
                }
                .ok_or_raise(|| gix::error::validation("Filename extraction failed - path too short"))
            },
            |dir| Ok(dir.into()),
        )?;
        let mut prepare = gix::clone::PrepareFetch::new(
            url,
            directory,
            if bare {
                gix::create::Kind::Bare
            } else {
                gix::create::Kind::WithWorktree
            },
            gix::create::Options::default(),
            {
                let mut opts = gix::open::Options::default().config_overrides(overrides);
                #[cfg(unix)]
                {
                    opts = opts.credential_cache_daemon(cache_daemon);
                }
                opts.permissions.config.git_binary = true;
                opts
            },
        )?;
        if no_tags {
            prepare = prepare.configure_remote(|r| Ok(r.with_fetch_tags(gix::remote::fetch::Tags::None)));
        }
        let (mut checkout, fetch_outcome) = prepare
            .with_shallow(shallow)
            .with_ref_name(ref_name.as_ref())?
            .with_revision(revision)?
            .fetch_then_checkout(&mut progress, &gix::interrupt::is_triggered)?;

        let (repo, outcome) = if bare {
            (checkout.persist(), None)
        } else {
            let (repo, outcome) = checkout.main_worktree(progress, &gix::interrupt::is_triggered)?;
            (repo, Some(outcome))
        };

        if handshake_info {
            writeln!(out, "Handshake Information").or_error()?;
            writeln!(out, "\t{:?}", fetch_outcome.handshake).or_error()?;
        }

        match fetch_outcome.status {
            Status::NoPackReceived { dry_run, .. } => {
                assert!(!dry_run, "dry-run unsupported");
                writeln!(err, "The cloned repository appears to be empty").or_error()?;
            }
            Status::Change {
                update_refs, negotiate, ..
            } => {
                // Bare clones don't persist the refspecs used for their initial fetch.
                let ref_specs = fetch_outcome.ref_map.refspecs.clone();
                print_updates(
                    &repo,
                    &negotiate,
                    update_refs,
                    &ref_specs,
                    fetch_outcome.ref_map,
                    &mut out,
                    &mut err,
                )?;
            }
        }

        match outcome {
            Some(gix::worktree::state::checkout::Outcome { collisions, errors, .. })
                if !(collisions.is_empty() && errors.is_empty()) =>
            {
                let mut messages = Vec::new();
                if !errors.is_empty() {
                    messages.push(format!("kept going through {} errors(s)", errors.len()));
                    for record in errors {
                        writeln!(err, "{}: {}", record.path, record.error).ok();
                    }
                }
                if !collisions.is_empty() {
                    messages.push(format!("encountered {} collision(s)", collisions.len()));
                    for col in collisions {
                        writeln!(err, "{}: collision ({:?})", col.path, col.error_kind).ok();
                    }
                }
                bail!(
                    "One or more errors occurred - checkout is incomplete: {}",
                    messages.join(", ")
                );
            }
            _ => {}
        }
        Ok(())
    }
}
