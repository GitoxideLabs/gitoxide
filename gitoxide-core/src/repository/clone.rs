use crate::OutputFormat;

pub struct Options {
    pub format: OutputFormat,
    pub bare: bool,
    pub handshake_info: bool,
    pub no_tags: bool,
    pub shallow: gix::remote::fetch::Shallow,
    pub ref_name: Option<gix::refs::PartialName>,
    pub revision: Option<gix::bstr::BString>,
}

pub const PROGRESS_RANGE: std::ops::RangeInclusive<u8> = 1..=3;

pub(crate) mod function {
    use std::{borrow::Cow, ffi::OsStr, path::PathBuf};

    use gix::{
        NestedProgress, Result,
        bstr::{BStr, BString},
        error::{OptionExt, ResultExt, bail},
        remote::fetch::Status,
    };

    use super::Options;
    use crate::{OutputFormat, repository::fetch::function::print_updates};

    pub(crate) fn directory_from_url(url: &BStr, bare: bool) -> Result<PathBuf> {
        let parsed = gix::url::parse(url)?;
        let mut path = gix::path::from_bstr(Cow::Borrowed(parsed.path_query_fragment().path))?;
        if path.as_ref().file_name() == Some(OsStr::new(".git")) {
            path = match path.as_ref().parent() {
                Some(parent) => Cow::Owned(parent.to_path_buf()),
                None => bail!(gix::error::validation("Filename extraction failed - path too short")),
            };
        }
        let name = if !bare && path.extension() == Some(OsStr::new("git")) {
            path.file_stem()
        } else {
            path.file_name()
        }
        .ok_or_raise(|| gix::error::validation("Filename extraction failed - path too short"))?;
        let name_bstr = gix::path::os_str_into_bstr(name)?;
        gix::validate::path::component(name_bstr, None, gix::validate::path::component::Options::default())
            .or_raise(|| gix::error::validation("Refusing unsafe clone destination directory derived from URL"))?;
        Ok(name.into())
    }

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
        let directory = directory.map_or_else(|| directory_from_url(url, bare), |dir| Ok(dir.into()))?;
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

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::function::directory_from_url;

    #[test]
    fn directory_from_url_strips_trailing_dot_git_segment_and_extension() {
        for (url, bare, expected) in [
            ("https://example.com/org/repo.git", false, "repo"),
            ("https://example.com/org/repo.git/", false, "repo"),
            ("https://example.com/org/repo.git", true, "repo.git"),
            ("https://example.com/org/repo/.git", false, "repo"),
            ("https://example.com/org/repo/.git/", false, "repo"),
            ("https://example.com/org/repo/.git", true, "repo"),
            ("https://example.com/.git.git", true, ".git.git"),
            ("https://example.com/org/repo.git?ref=.git#/.git", false, "repo"),
            ("file:///tmp/myrepo/.git", false, "myrepo"),
            ("ssh://git@example.com/org/repo.bundle", false, "repo.bundle"),
        ] {
            let dir = directory_from_url(url.into(), bare).unwrap_or_else(|err| panic!("{url} (bare={bare}): {err}"));
            assert_eq!(dir, Path::new(expected), "{url} (bare={bare})");
        }
    }

    #[test]
    fn directory_from_url_rejects_dot_git_and_unsafe_components() {
        for (url, bare) in [
            ("https://example.com/.git", false),
            ("https://example.com/.git", true),
            ("https://example.com/.git.git", false),
            ("https://example.com/%2egit.git", false),
            ("https://example.com/org/%2egit.git", false),
            ("https://example.com/org/.GIT.git", false),
            ("https://example.com/org/git~1.git", false),
            ("https://example.com/org/.git..git", false),
            ("https://example.com/org/.%e2%80%8cgit.git", false),
            ("https://example.com/org/CON.git", false),
        ] {
            let err = directory_from_url(url.into(), bare)
                .expect_err(&format!("{url} (bare={bare}) must be rejected as a clone destination"));
            assert!(err.is_validation(), "{url}: expected validation error, got {err:#?}");
        }
    }
}
