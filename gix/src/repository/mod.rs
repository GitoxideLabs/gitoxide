//!
#![allow(clippy::empty_docs)]

/// The kind of Git repository, focussing on the repository data itself, i.e. what's in `.git`.
#[derive(Debug, Clone, Copy, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum Kind {
    /// An ordinary Git repository.
    Common,
    /// A submodule worktree, whose `git` repository lives in `.git/modules/**/<name>` of the parent repository.
    ///
    /// Note that 'old-form' submodules (with a nested `.git` directory) are represented as [`Kind::Common`].
    Submodule,
    /// A worktree, whose `git` repository lives in `.git/worktrees/**/<name>` of the parent repository.
    LinkedWorkTree,
}

/// A supported repository format version, as selected by `core.repositoryFormatVersion`.
///
/// See [Git's repository format specification](https://git-scm.com/docs/repository-version).
#[derive(Debug, Clone, Copy, Default, Eq, PartialEq)]
pub enum FormatVersion {
    /// The original SHA-1 repository format, used when no version is configured.
    ///
    /// Objects use SHA-1 identifiers, and references use loose files and `packed-refs`.
    /// Git honors these historical `extensions.*` keys even in version 0:
    ///
    /// - `noop`: changes no behavior; used for compatibility testing.
    /// - `preciousObjects`: forbids deleting objects, including during pruning and repacking.
    /// - `partialClone`: names the promisor remote that can supply intentionally omitted objects.
    /// - `worktreeConfig`: enables per-worktree `config.worktree` files in addition to the shared configuration.
    ///
    /// Unknown extension keys are ignored, but known version-1-only extensions such as `objectFormat` and
    /// `relativeWorktrees` are rejected. Enabling those requires [`V1`][Self::V1].
    #[default]
    V0,
    /// Version 0's base format with explicit extension negotiation.
    ///
    /// The version number alone does not change storage or enable features. Git and `gix` reject unrecognized
    /// `extensions.*` keys in the shared repository configuration of a version-1 repository.
    /// Examples of version-1-only extensions include:
    ///
    /// - `objectFormat`: selects SHA-1 or SHA-256 objects; without it, SHA-1 remains the default.
    ///   `gix` needs the corresponding `sha1` or `sha256` Cargo feature.
    /// - `compatObjectFormat`: makes Git also record each object's ID in a second object format.
    ///   `gix` doesn't record these IDs and refuses to open such repositories. When the repository
    ///   format version is absent, Git and `gix` ignore this extension.
    /// - `relativeWorktrees`: records that worktrees may use relative links to their administrative Git directories.
    ///   Creating relative links is controlled separately by `worktree.useRelativePaths`.
    /// - `refStorage`: selects Git's reference storage backend, including reftable.
    ///
    /// The historical version-0 extensions remain valid. Recognizing version 1 does not imply that `gix` supports
    /// every extension. With no extensions configured, prefer [`V0`][Self::V0] for compatibility with older readers.
    V1,
}

impl FormatVersion {
    const LEGACY_EXTENSIONS: [&str; 4] = ["noop", "preciousobjects", "partialclone", "worktreeconfig"];

    pub(crate) fn validate_extensions(self, config: &gix_config::File) -> crate::Result<()> {
        use crate::error::{bail, unsupported, validation};

        for section in config.sections_by_name("extensions").into_iter().flatten() {
            let subsection = section.header().subsection_name_original();
            for name in section.value_names() {
                let extension = name.to_ascii_lowercase();
                let error = match (self, subsection, extension.as_str()) {
                    // The bootstrap configuration validates these extensions individually.
                    (_, None, "objectformat" | "compatobjectformat" | "relativeworktrees") => continue,
                    (Self::V0, None, "noop-v1" | "objectstorage" | "refstorage" | "submodulepathconfig") => {
                        validation("Repository extension requires format version 1")
                    }
                    (Self::V0, _, _) | (Self::V1, None, "noop-v1") => continue,
                    (Self::V1, None, extension) if Self::LEGACY_EXTENSIONS.contains(&extension) => continue,
                    (Self::V1, None, "objectstorage" | "refstorage") => {
                        let Some(value) = section.value(&name) else {
                            bail!(validation("Repository storage extension requires a value").with("extension", name));
                        };
                        // Standard reftable repositories support metadata access. Reference access reports its own error.
                        if value == "files" || (extension == "refstorage" && value == "reftable") {
                            continue;
                        }
                        unsupported("Unsupported repository storage format").with_input(value)
                    }
                    (Self::V1, _, _) => unsupported("Unsupported repository extension"),
                }
                .with("extension", name);
                bail!(match subsection {
                    Some(subsection) => error.with("subsection", subsection),
                    None => error,
                });
            }
        }
        Ok(())
    }

    /// Validate that upgrading this repository format to version 1 will not activate unsupported extensions.
    ///
    /// For version 0, permit only Git's grandfathered `noop`, `preciousObjects`, `partialClone`, and `worktreeConfig`
    /// extensions, without subsections. Unknown extensions that version 0 ignores become significant in version 1.
    /// Version 1 needs no upgrade and is accepted without checking its extensions.
    ///
    /// This only checks extension names; it neither validates values nor modifies `config`.
    pub fn validate_upgrade_to_v1(self, config: &gix_config::File) -> crate::Result<()> {
        use gix_error::bail;

        if self == Self::V1 {
            return Ok(());
        }
        for section in config.sections_by_name("extensions").into_iter().flatten() {
            for name in section.value_names() {
                if section.header().subsection_name().is_some()
                    || !Self::LEGACY_EXTENSIONS
                        .iter()
                        .any(|known| name.eq_ignore_ascii_case(known))
                {
                    let mut error =
                        gix_error::unsupported("Cannot upgrade repository format with unsupported extension")
                            .with("extension", name);
                    if let Some(subsection) = section.header().subsection_name_original() {
                        error = error.validation().with("subsection", subsection);
                    }
                    bail!(error);
                }
            }
        }
        Ok(())
    }
}

#[cfg(any(feature = "attributes", feature = "excludes"))]
pub mod attributes;
///
#[cfg(feature = "blame")]
mod blame;
#[cfg(feature = "blame")]
mod blame_ignore;
#[cfg(feature = "blame")]
mod blame_worktree;
/// Local branch operations.
pub mod branch;
mod cache;
#[cfg(feature = "worktree-mutation")]
mod checkout;
#[cfg(feature = "worktree-mutation")]
mod clean;
mod config;

#[cfg(feature = "pack-generate")]
mod bundle;
///
#[cfg(feature = "blob-diff")]
mod diff;
///
#[cfg(feature = "dirwalk")]
mod dirwalk;
///
#[cfg(feature = "attributes")]
pub mod filter;
///
pub mod freelist;
#[cfg(feature = "fsmonitor-server")]
mod fsmonitor;
/// Repack and expire local objects.
#[cfg(feature = "object-maintenance")]
pub mod gc;
mod graph;
#[cfg(feature = "command")]
mod hooks;
pub(crate) mod identity;
mod impls;
#[cfg(feature = "index")]
mod index;
pub(crate) mod init;
mod location;
#[cfg(feature = "mailmap")]
mod mailmap;
/// Repository object retention and maintenance.
#[cfg(feature = "index")]
pub mod maintenance;
///
#[cfg(feature = "merge")]
mod merge;

#[cfg(feature = "notes")]
mod note;
mod object;
/// Generate packs from repository objects.
#[cfg(feature = "pack-generate")]
pub mod pack;
/// Reference packing.
pub mod pack_refs;
#[cfg(feature = "attributes")]
mod pathspec;
mod reference;
/// Reflog expiration across worktrees.
pub mod reflog;
mod remote;
#[cfg(feature = "worktree-mutation")]
mod reset;
mod revision;
mod shallow;
mod state;
#[cfg(feature = "attributes")]
mod submodule;
mod thread_safe;
pub(crate) mod worktree;

///
#[cfg(feature = "blame")]
pub mod blame_file {
    /// Options to be passed to [Repository::blame_file()](crate::Repository::blame_file()).
    #[derive(Default, Debug, Clone)]
    pub struct Options {
        /// The algorithm to use for diffing. If `None`, `diff.algorithm` will be used.
        pub diff_algorithm: Option<gix_diff::blob::Algorithm>,
        /// The ranges to blame in the file.
        pub ranges: gix_blame::BlameRanges,
        /// Don't consider commits before the given date.
        pub since: Option<gix_date::Time>,
        /// Determine if rename tracking should be performed, and how.
        pub rewrites: Option<gix_diff::Rewrites>,
        /// The kind of supplied [`gix_blame::Start::Contents`], defaulting to a regular blob.
        /// Ignored when blaming a commit.
        pub contents_mode: Option<gix_object::tree::EntryKind>,
        /// Apply configured textconv drivers to committed blobs. Disabled by default.
        /// Supplied contents must already be converted to the same text representation.
        pub textconv: bool,
        /// Revisions whose changes should be attributed to surrounding commits, when possible.
        /// `None` loads `blame.ignoreRevsFile`; `Some(Vec::new())` disables configured exclusions.
        /// Explicit IDs must resolve to commits, possibly through annotated tags.
        pub ignored_revisions: Option<Vec<gix_hash::ObjectId>>,
    }
}
