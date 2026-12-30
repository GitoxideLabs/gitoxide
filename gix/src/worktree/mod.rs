use std::{ffi::OsStr, path::PathBuf};

#[cfg(feature = "worktree-archive")]
pub use gix_archive as archive;
#[cfg(feature = "excludes")]
pub use gix_worktree::*;
#[cfg(feature = "worktree-mutation")]
pub use gix_worktree_state as state;
#[cfg(feature = "worktree-stream")]
pub use gix_worktree_stream as stream;

/// Add linked worktrees.
#[cfg(feature = "worktree-mutation")]
pub mod add;
#[cfg(feature = "worktree-mutation")]
mod checkout;
#[cfg(feature = "worktree-mutation")]
fn strict_realpath_options(repo: &Repository) -> gix_path::realpath::Options<'static> {
    repo.realpath_options().with_allow_missing_parents(false)
}

#[cfg(feature = "worktree-mutation")]
mod gitfile {
    use std::path::{Path, PathBuf};

    use crate::{
        Error, Repository, Result,
        error::{ResultExt, ensure, message, validation},
    };

    pub(super) fn validate(
        repo: &Repository,
        path: &Path,
        expected_git_dir: &Path,
        mismatch: impl FnOnce(PathBuf, PathBuf) -> Error,
    ) -> Result<()> {
        let cwd = repo.current_dir();
        let path = cwd.join(path);
        ensure!(
            path.is_absolute(),
            validation("A relative gitfile path must be anchored to an absolute working directory")
        );
        ensure!(
            path.metadata().or_error()?.is_file(),
            validation(format!("Expected a regular gitfile at \"{}\"", path.display()))
        );
        let git_dir = gix_discover::path::from_gitdir_file(&path)?;
        ensure!(
            git_dir.is_absolute(),
            validation(format!(
                "The gitfile at \"{}\" has a target that cannot be anchored to its containing directory",
                path.display()
            ))
        );

        // Check the layout as written, so normalization can't hide an invalid component.
        let common_dir = gix_discover::path::from_plain_file_relative_to_file(&git_dir.join("commondir"))
            .transpose()
            .or_error()?
            .unwrap_or_else(|| git_dir.clone());
        ensure!(
            common_dir.is_absolute(),
            validation(format!(
                "Cannot anchor the common directory at \"{}\"",
                common_dir.display()
            ))
        );
        // Git creates a `refs` directory as a discovery marker even for reftable repositories.
        for directory in [common_dir.join("objects"), common_dir.join("refs")] {
            ensure!(
                directory.is_dir(),
                message!("Expected a directory at \"{}\"", directory.display()).not_found()
            );
        }

        let actual = super::strict_realpath_options(repo).resolve(&git_dir, cwd)?;
        let expected = super::strict_realpath_options(repo)
            .resolve(expected_git_dir, cwd)
            .or_raise(|| {
                message!(
                    "Could not resolve the private Git directory \"{}\"",
                    expected_git_dir.display()
                )
            })?;
        if !super::remove::path_eq(&actual, &expected, repo.config.ignore_case) {
            return Err(mismatch(expected, actual));
        }

        // Use the repository's hash kind only once we know the target belongs to it. Look up HEAD without following it:
        // an unborn branch or a detached ID that doesn't exist yet does not make the gitfile invalid.
        let refs = crate::RefStore::for_linked_worktree(git_dir, common_dir, repo.object_hash());
        let head = refs
            .find("HEAD")
            .or_raise(|| message!("Could not read HEAD for the worktree at \"{}\"", path.display()))?;
        let valid_target = head
            .target
            .try_name()
            .is_none_or(|name| name.as_bstr().starts_with(b"refs/"));
        ensure!(
            head.name.as_bstr() == "HEAD" && valid_target,
            message!("Expected a valid HEAD for the worktree at \"{}\"", path.display()).corrupted()
        );
        Ok(())
    }
}
/// Remove linked worktrees.
#[cfg(feature = "worktree-mutation")]
pub mod remove;

use crate::{
    Repository, Result,
    bstr::{BStr, BString},
};

#[cfg(feature = "index")]
pub(crate) type IndexStorage = gix_parallel::OwnShared<gix_fs::SharedFileSnapshotMut<gix_index::File>>;
/// A lazily loaded and auto-updated worktree index.
#[cfg(feature = "index")]
pub type Index = gix_fs::SharedFileSnapshot<gix_index::File>;

/// A type to represent an index which either was loaded from disk as it was persisted there, or created on the fly in memory.
#[cfg(feature = "index")]
#[expect(
    clippy::large_enum_variant,
    reason = "will be removed once `gix-error` is used consistently"
)]
#[derive(Clone)]
pub enum IndexPersistedOrInMemory {
    /// The index as loaded from disk, and shared across clones of the owning `Repository`.
    Persisted(Index),
    /// A temporary index as created from the `HEAD^{tree}`, with the file path set to the place where it would be stored naturally.
    ///
    /// Note that unless saved explicitly, it will not persist.
    InMemory(gix_index::File),
}

#[cfg(feature = "index")]
impl From<Index> for IndexPersistedOrInMemory {
    fn from(value: Index) -> Self {
        IndexPersistedOrInMemory::Persisted(value)
    }
}

#[cfg(feature = "index")]
impl From<gix_index::File> for IndexPersistedOrInMemory {
    fn from(value: gix_index::File) -> Self {
        IndexPersistedOrInMemory::InMemory(value)
    }
}

/// A stand-in to a worktree as result of a worktree iteration.
///
/// It provides access to typical worktree state, but may not actually point to a valid checkout as the latter has been moved or
/// deleted.
#[derive(Debug, Clone)]
pub struct Proxy<'repo> {
    pub(crate) parent: &'repo Repository,
    pub(crate) git_dir: PathBuf,
}

/// Access
impl<'repo> crate::Worktree<'repo> {
    /// Read the location of the checkout, the base of the work tree
    pub fn base(&self) -> &'repo std::path::Path {
        self.path
    }

    /// Return true if this worktree is the main worktree associated with a non-bare git repository.
    ///
    /// It cannot be removed.
    pub fn is_main(&self) -> bool {
        id(self.parent.git_dir(), self.parent.common_dir.is_some()).is_none()
    }

    /// Return true if this worktree cannot be pruned, moved or deleted, which is useful if it is located on an external storage device.
    ///
    /// Always false for the main worktree.
    pub fn is_locked(&self) -> bool {
        !self.is_main() && Proxy::new(self.parent, self.parent.git_dir()).is_locked()
    }

    /// Provide a reason for the locking of this worktree, if it is locked at all.
    ///
    /// Always `Ok(None)` for the main worktree. For linked worktrees, see [`Proxy::lock_reason()`]
    /// for how the reason is read and when errors are returned.
    pub fn lock_reason(&self) -> Result<Option<BString>> {
        if self.is_main() {
            return Ok(None);
        }
        Proxy::new(self.parent, self.parent.git_dir()).lock_reason()
    }

    /// Return the ID of the repository worktree, if it is a linked worktree, or `Ok(None)` if it's the main worktree.
    /// Return an error if its directory name cannot be represented as Git bytes.
    pub fn id(&self) -> Result<Option<&BStr>> {
        id(self.parent.git_dir(), self.parent.common_dir.is_some())
            .map(gix_path::os_str_into_bstr)
            .transpose()
    }

    /// Returns true if the `.git` file or directory exists within the worktree.
    ///
    /// This is an indicator for the worktree to be checked out particularly if the parent repository is a submodule.
    pub fn dot_git_exists(&self) -> bool {
        self.path.join(gix_discover::DOT_GIT_DIR).exists()
    }
}

pub(crate) fn id(git_dir: &std::path::Path, has_common_dir: bool) -> Option<&OsStr> {
    if !has_common_dir {
        return None;
    }
    let candidate = git_dir.file_name().expect("at least one directory level");
    (git_dir.parent()?.file_name()? == "worktrees").then_some(candidate)
}

/// Mutation
#[cfg(feature = "worktree-mutation")]
impl crate::Worktree<'_> {
    /// Set or clear this linked worktree's lock, preventing pruning, moving, and removal while locked.
    ///
    /// `Some(reason)` creates or replaces the lock reason; an empty reason locks without an explanation.
    /// `None` unlocks, succeeding even if already unlocked. The main worktree cannot be locked or unlocked.
    /// See [`Proxy::set_lock()`] for storage and concurrency details.
    pub fn set_lock(&self, reason: Option<&BStr>) -> Result<()> {
        use crate::error::{bail, validation};

        if self.is_main() {
            bail!(validation("The main worktree cannot be locked or unlocked"));
        }
        Proxy::new(self.parent, self.parent.git_dir()).set_lock(reason)
    }
}

///
pub mod proxy;

///
#[cfg(feature = "index")]
pub mod open_index {
    use crate::Result;

    impl crate::Worktree<'_> {
        /// A shortcut to [`crate::Repository::open_index()`].
        pub fn open_index(&self) -> Result<gix_index::File> {
            self.parent.open_index()
        }

        /// A shortcut to [`crate::Repository::index()`].
        pub fn index(&self) -> Result<crate::worktree::Index> {
            self.parent.index()
        }
    }
}

///
#[cfg(feature = "excludes")]
pub mod excludes {
    use crate::{AttributeStack, Result};

    impl crate::Worktree<'_> {
        /// Configure a file-system cache checking if files below the repository are excluded.
        ///
        /// This takes into consideration all the usual repository configuration, namely:
        ///
        /// * `$XDG_CONFIG_HOME/…/ignore` if `core.excludesFile` is *not* set, otherwise use the configured file.
        /// * `$GIT_DIR/info/exclude` if present.
        ///
        /// When only excludes are desired, this is the most efficient way to obtain them. Otherwise use
        /// [`Worktree::attributes()`][crate::Worktree::attributes()] for accessing both attributes and excludes.
        pub fn excludes(&self, overrides: Option<gix_ignore::Search>) -> Result<AttributeStack<'_>> {
            let index = self.index()?;
            self.parent.excludes(
                &index,
                overrides,
                gix_worktree::stack::state::ignore::Source::WorktreeThenIdMappingIfNotSkipped,
            )
        }
    }
}

///
#[cfg(feature = "attributes")]
pub mod attributes {
    use crate::{AttributeStack, Result, Worktree};

    impl<'repo> Worktree<'repo> {
        /// Configure a file-system cache checking if files below the repository are excluded or for querying their attributes.
        ///
        /// This takes into consideration all the usual repository configuration, namely:
        ///
        /// * `$XDG_CONFIG_HOME/…/ignore|attributes` if `core.excludesFile|attributesFile` is *not* set, otherwise use the configured file.
        /// * `$GIT_DIR/info/exclude|attributes` if present.
        pub fn attributes(&self, overrides: Option<gix_ignore::Search>) -> Result<AttributeStack<'repo>> {
            let index = self.index()?;
            self.parent.attributes(
                &index,
                gix_worktree::stack::state::attributes::Source::WorktreeThenIdMapping,
                gix_worktree::stack::state::ignore::Source::WorktreeThenIdMappingIfNotSkipped,
                overrides,
            )
        }

        /// Like [attributes()][Self::attributes()], but without access to exclude/ignore information.
        pub fn attributes_only(&self) -> Result<AttributeStack<'repo>> {
            let index = self.index()?;
            self.parent.attributes_only(
                &index,
                gix_worktree::stack::state::attributes::Source::WorktreeThenIdMapping,
            )
        }
    }
}

///
#[cfg(feature = "attributes")]
pub mod pathspec {
    use crate::{
        Result, Worktree,
        bstr::BStr,
        config::{cache::util::ApplyLeniencyDefaultValue, tree::gitoxide},
    };

    impl<'repo> Worktree<'repo> {
        /// Configure pathspecs `patterns` to be matched against, with pathspec attributes read from the worktree and then from the index
        /// if needed.
        ///
        /// Empty, nil (`:`), and exclusion-only pathspecs implicitly include paths only under the
        /// [repository prefix](crate::Repository::prefix).
        ///
        /// ### Deviation
        ///
        /// Pathspec attributes match case-insensitively by default if the underlying filesystem is configured that way.
        pub fn pathspec(&self, patterns: impl IntoIterator<Item = impl AsRef<BStr>>) -> Result<crate::Pathspec<'repo>> {
            let index = self.index()?;
            let inherit_ignore_case = gitoxide::Pathspec::INHERIT_IGNORE_CASE
                .enrich_error(
                    self.parent
                        .config
                        .resolved
                        .boolean("gitoxide.pathspec.inheritIgnoreCase"),
                )
                .with_lenient_default_value(
                    self.parent.config.lenient_config,
                    Some(gitoxide::Pathspec::INHERIT_IGNORE_CASE_DEFAULT),
                )?
                .unwrap_or(gitoxide::Pathspec::INHERIT_IGNORE_CASE_DEFAULT);
            self.parent.pathspec(
                patterns,
                &index,
                gix_worktree::stack::state::attributes::Source::WorktreeThenIdMapping,
                crate::pathspec::Options {
                    empty_patterns_match_prefix: true,
                    inherit_ignore_case,
                },
            )
        }
    }
}
