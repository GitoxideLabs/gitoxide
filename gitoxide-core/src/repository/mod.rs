use std::fmt::Formatter;
use std::path::{Path, PathBuf};

use gix::{
    Result,
    bstr::{BString, ByteSlice},
    error::{ResultExt, message},
};

#[cfg(feature = "archive")]
pub mod archive;
pub mod branch;
pub mod cat;
pub use cat::function::cat;
pub mod blame;
pub mod commit;
pub mod config;
mod credential;
pub use credential::function as credential;
pub mod attributes;
#[cfg(feature = "clean")]
pub mod clean;
#[cfg(feature = "clean")]
pub use clean::function::clean;
pub mod diff;
pub mod dirty;
pub mod dirwalk;
mod editor;
pub use editor::function as editor;
#[cfg(feature = "blocking-client")]
pub mod clone;
pub mod exclude;
#[cfg(feature = "blocking-client")]
pub mod fetch;
#[cfg(feature = "blocking-client")]
pub use clone::function::clone;
#[cfg(feature = "blocking-client")]
pub use fetch::function::fetch;

pub mod commitgraph;
mod fsck;
pub use fsck::function as fsck;
pub mod index;
pub mod log;
pub mod mailmap;
mod merge_base;
pub use merge_base::merge_base;
pub mod fsmonitor;
pub mod merge;
pub mod odb;
pub mod remote;
pub mod revision;
pub mod status;
pub mod submodule;
pub mod tag;
pub mod tree;
pub mod verify;
pub mod watch;
pub mod worktree;

pub fn init(directory: Option<PathBuf>) -> Result<gix::discover::repository::Path> {
    gix::create::into(
        directory.unwrap_or_default(),
        gix::create::Kind::WithWorktree,
        gix::create::Options::default(),
    )
    .or_raise(|| message("Repository initialization failed"))
}

/// Return `text` as is if it is safe for display, or quoted and escaped if it is not.
///
/// To write many values, use [`gix::quote::for_display()`] directly as it can reuse a buffer.
pub(crate) fn quote(text: impl AsRef<[u8]>) -> String {
    gix::quote::for_display(text.as_ref().as_bstr(), &mut Vec::new()).to_string()
}

/// Like [`quote()`], but for a `path`, which is shown with slashes so its separators don't cause quoting on Windows.
pub(crate) fn quote_path(path: &Path) -> String {
    let bytes = path.as_os_str().as_encoded_bytes().as_bstr();
    quote(&*gix::path::to_unix_separators_on_windows(bytes))
}

pub enum PathsOrPatterns {
    Paths(Box<dyn std::iter::Iterator<Item = BString>>),
    Patterns(Vec<BString>),
}

struct HexId<'a>(gix::Id<'a>, bool);

impl<'a> HexId<'a> {
    pub fn new(id: gix::Id<'a>, long_hex: bool) -> Self {
        HexId(id, long_hex)
    }
}

impl std::fmt::Display for HexId<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        let HexId(id, long_hex) = self;
        if *long_hex {
            id.fmt(f)
        } else {
            id.shorten_or_id().fmt(f)
        }
    }
}
