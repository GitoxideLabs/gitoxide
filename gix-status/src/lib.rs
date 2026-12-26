//! This crate includes the various diffs `git` can do between different representations
//! of the repository state, like comparisons between…
//!
//! * index and working tree
//! * *tree and index*
//!
//! …while also being able to check if the working tree is dirty, quickly, by instructing the operation to stop once the first
//! change was found.
//!
//! ### Tree-Index Status
//!
//! This status is not actually implemented here as it's not implemented directly. Instead, one creates an Index from a tree
//! and then diffs two indices with `gix_diff::index(index_from_tree, usually_dot_git_index)`. This adds about 15% to the runtime
//! and comes at the cost of another index in memory.
//! Once there are generators implementing depth-first tree iteration should become trivial, but for now it's very hard if one
//! wants to return referenced state of the iterator (which is not possible).
//!
//! ### Difference to `gix-diff`
//!
//! Technically, `status` is just another form of diff between different kind of sides, i.e. an index and a working tree.
//! This is the difference to `gix-diff`, which compares only similar items.
//!
//! ### Feature Flags
#![cfg_attr(
    all(doc, feature = "document-features"),
    doc = ::document_features::document_features!()
)]
#![cfg_attr(all(doc, feature = "document-features"), feature(doc_cfg))]
#![deny(missing_docs, unsafe_code)]

#[cfg(target_has_atomic = "64")]
use std::sync::atomic::AtomicU64;

#[cfg(not(target_has_atomic = "64"))]
use portable_atomic::AtomicU64;

pub mod index_as_worktree;
pub use index_as_worktree::function::index_as_worktree;

#[cfg(windows)]
pub(crate) mod fscache;

#[cfg(feature = "worktree-rewrites")]
pub mod index_as_worktree_with_renames;
#[cfg(feature = "worktree-rewrites")]
pub use index_as_worktree_with_renames::function::index_as_worktree_with_renames;

/// A stack for read-only checks of symbolic links in parent components, with a configurable Windows junction policy.
///
/// It can efficiently validate paths when these are queried in sort-order, which leads to each component
/// to only be checked once.
pub struct SymlinkCheck {
    /// Supports querying additional information, like the stack root.
    pub inner: gix_fs::Stack,
    junctions: gix_fs::symlink::Junctions,
    directory_stats: Option<Vec<(bstr::BString, gix_index::entry::Stat)>>,
}

mod stack;

/// A worktree entry whose status could not be determined.
/// The enclosing [`gix_error::Exn`] retains the underlying cause.
#[derive(Debug)]
pub struct EntryError {
    /// The on-disk path, including the worktree root. An index path that cannot be
    /// represented on this platform is shown as escaped bytes below the root.
    pub path: std::path::PathBuf,
    /// The repository-relative Git path, including the original bytes for unrepresentable index paths.
    /// Absent if the directory walk failed before it could construct a Git path.
    pub relative_path: Option<bstr::BString>,
    /// Position in the input index if the failed check was for an index entry.
    pub entry_index: Option<usize>,
    /// The operation that could not be completed.
    pub operation: &'static str,
}

impl EntryError {
    pub(crate) fn at(
        root: &std::path::Path,
        relative: &bstr::BStr,
        entry_index: Option<usize>,
        operation: &'static str,
    ) -> Self {
        let path = match gix_path::from_byte_slice(relative) {
            Ok(path) => root.join(path),
            Err(_) => root.join(format!("{relative:?}")),
        };
        Self {
            path,
            relative_path: Some(relative.to_owned()),
            entry_index,
            operation,
        }
    }
}

impl std::fmt::Display for EntryError {
    #[expect(
        clippy::unnecessary_debug_formatting,
        reason = "escape native names that cannot be displayed losslessly"
    )]
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Could not {} at {:?}", self.operation, self.path)
    }
}

impl std::error::Error for EntryError {}

/// Live metadata observed for leading worktree directories during one status scan.
#[doc(hidden)]
#[derive(Default)]
pub struct DirectoryStats(std::collections::HashMap<bstr::BString, Option<gix_index::entry::Stat>>);

impl DirectoryStats {
    /// Return the stat for an exact worktree-relative path if all observations agreed.
    pub fn get(&self, path: &bstr::BStr) -> Option<gix_index::entry::Stat> {
        self.0.get(path).copied().flatten()
    }
}
