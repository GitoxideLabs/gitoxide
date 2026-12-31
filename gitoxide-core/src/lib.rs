//! The purpose of this crate is to abstract the user interface of `gix` (the command-line interface) from the actual implementation.
//! That way, one day it's possible to provide alternative frontends, including user interfaces.
//!
//! ### What is `gix`?
//!
//! `gix` is a tool to aid developers of `gitoxide` run their code in real-world situations and to validate the `gix` API.
//! This makes it more of a test-bed than a tool that could ever rival `git` in terms of feature-set.
//!
//! That said, `gix` may actively carve out a niche for itself where it sees the greatest benefits for users of `git`.
//!
//! ### This crate is internal - use `gix` instead.
//!
//! It's important to understand that this crate consider itself an implementation detail of the `gix` CLI and is not meant to be
//! used for external consumption by means of `cargo` dependency. This is emphasized by there being no other documentation.
//! There is also no intention of ever stabilizing this crate.
//!
//! If you want to get started with what powers `gix`, please take a look at the `gix` crate which provides all the building
//! blocks to create any application, including a carbon-copy of `git` itself (at least aspirationally as not all capabilities are
//! available in `gix` yet).
//!
//! For users of `gix`, this codebase might serve as elaborate example as most of not all of its APIs are used here.
//!
//! ## Feature Flags
#![cfg_attr(
    all(doc, feature = "document-features"),
    doc = ::document_features::document_features!()
)]
#![cfg_attr(all(doc, feature = "document-features"), feature(doc_cfg))]
#![cfg_attr(feature = "async-client", allow(unused))]
#![forbid(unsafe_code)]

use gix::{
    Result,
    error::{ResultExt, bail, message},
};
use std::str::FromStr;

#[derive(Debug, Eq, PartialEq, Hash, Clone, Copy)]
pub enum OutputFormat {
    Human,
    #[cfg(feature = "serde")]
    Json,
}

impl OutputFormat {
    pub fn variants() -> &'static [&'static str] {
        &[
            "human",
            #[cfg(feature = "serde")]
            "json",
        ]
    }
}

impl FromStr for OutputFormat {
    type Err = gix::Error;

    fn from_str(s: &str) -> std::result::Result<Self, Self::Err> {
        let s_lc = s.to_ascii_lowercase();
        Ok(match s_lc.as_str() {
            "human" => OutputFormat::Human,
            #[cfg(feature = "serde")]
            "json" => OutputFormat::Json,
            #[cfg(not(feature = "serde"))]
            "json" => return Err(message("JSON output requires the 'serde' feature").unsupported_error()),
            _ => return Err(message!("Invalid output format: '{s}'").validation_error()),
        })
    }
}

pub mod commitgraph;
#[cfg(feature = "corpus")]
pub mod corpus;
pub mod net;
pub mod notify;

#[cfg(feature = "estimate-hours")]
pub mod hours;
pub mod index;
pub mod mailmap;
#[cfg(feature = "organize")]
pub mod organize;
pub mod pack;
#[cfg(feature = "query")]
pub mod query;
#[cfg(feature = "blocking-client")]
pub mod remote;
pub mod repository;
#[cfg(feature = "tracing")]
pub mod trace;

mod discover;
pub use discover::discover;

pub fn trust(paths: &[std::path::PathBuf], mut out: impl std::io::Write) -> Result<()> {
    let trust_width = "Reduced".len();
    for path in paths {
        let trust = gix::sec::Trust::from_path_ownership(path).or_error()?;
        let trust = format!("{trust:?}");
        writeln!(out, "{trust:<trust_width$} {}", path.display()).or_error()?;
    }
    Ok(())
}

/// Write Git installation paths to `out` in `format`.
/// If `repo` is available, also show its paths, their original spellings where available, and its trust level.
pub fn env(repo: Option<&gix::Repository>, mut out: impl std::io::Write, format: OutputFormat) -> Result<()> {
    if format != OutputFormat::Human {
        bail!(gix::error::unsupported("JSON output isn't supported"));
    }

    let width = "original worktree dir".len();
    writeln!(
        out,
        "{field:>width$}: {}",
        std::path::Path::new(gix::path::env::shell()).display(),
        field = "shell",
    )
    .or_error()?;
    writeln!(
        out,
        "{field:>width$}: {:?}",
        gix::path::env::installation_config_prefix(),
        field = "config prefix",
    )
    .or_error()?;
    writeln!(
        out,
        "{field:>width$}: {:?}",
        gix::path::env::installation_config(),
        field = "config",
    )
    .or_error()?;
    writeln!(
        out,
        "{field:>width$}: {}",
        gix::path::env::exe_invocation().display(),
        field = "git exe",
    )
    .or_error()?;
    writeln!(
        out,
        "{field:>width$}: {:?}",
        gix::path::env::system_prefix(),
        field = "system prefix",
    )
    .or_error()?;
    writeln!(
        out,
        "{field:>width$}: {:?}",
        gix::path::env::core_dir(),
        field = "core dir",
    )
    .or_error()?;
    if let Some(repo) = repo {
        let trust = repo.git_dir_trust();
        writeln!(out, "{field:>width$}: {trust:?}", field = "repo trust").or_error()?;
        let cwd = repo.current_dir();
        for (field, path) in [
            ("git dir", Some(repo.git_dir())),
            ("common dir", Some(repo.common_dir())),
            ("worktree dir", repo.workdir()),
            ("index file", Some(repo.index_path().as_path())),
            ("shallow file", Some(repo.shallow_file()?.as_path())),
        ] {
            if let Some(path) = path {
                #[allow(clippy::unnecessary_debug_formatting, reason = "escape path bytes")]
                writeln!(out, "{field:>width$}: {:?}", cwd.join(path)).or_error()?;
            }
        }
        for (field, path) in [
            ("original git dir", Some(repo.git_dir_original())),
            ("original common dir", Some(repo.common_dir_original())),
            ("original worktree dir", repo.workdir_original()),
        ] {
            if let Some(path) = path {
                #[allow(clippy::unnecessary_debug_formatting, reason = "escape path bytes")]
                writeln!(out, "{field:>width$}: {path:?}").or_error()?;
            }
        }
    }
    Ok(())
}

#[cfg(all(feature = "async-client", feature = "blocking-client"))]
compile_error!("Cannot set both 'blocking-client' and 'async-client' features as they are mutually exclusive");

fn is_dir_to_mode(is_dir: bool) -> gix::index::entry::Mode {
    if is_dir {
        gix::index::entry::Mode::DIR
    } else {
        gix::index::entry::Mode::FILE
    }
}
