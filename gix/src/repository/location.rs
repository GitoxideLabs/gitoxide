use crate::error::{ResultExt, bail, message};
use std::{
    borrow::Cow,
    path::{Path, PathBuf},
};

use crate::{Result, bstr::BStr};

impl crate::Repository {
    /// Return the Git directory as spelled before anchoring it to the opening directory.
    /// Use this for display and [`Self::git_dir()`] for filesystem access.
    pub fn git_dir_original(&self) -> &Path {
        self.original.git_dir.as_deref().unwrap_or_else(|| self.git_dir())
    }

    /// Return the original spelling of the resolved common directory for display.
    /// Without a separate common directory this is [`Self::git_dir_original()`].
    pub fn common_dir_original(&self) -> &Path {
        self.original
            .common_dir
            .as_deref()
            .or(self.common_dir.as_deref())
            .unwrap_or_else(|| self.git_dir_original())
    }

    /// Return the worktree root as spelled before anchoring it to the opening directory, if any.
    /// This is the selected root, not necessarily the path supplied to discovery.
    /// Use this for display and [`Self::workdir()`] for filesystem access.
    pub fn workdir_original(&self) -> Option<&Path> {
        self.workdir()
            .map(|path| self.original.work_tree.as_deref().unwrap_or(path))
    }

    /// Return the absolute path to the private Git directory, synonymous with [`Self::path()`].
    pub fn git_dir(&self) -> &std::path::Path {
        self.refs.git_dir()
    }

    /// The trust we place in the git-dir, with lower amounts of trust causing access to configuration to be limited.
    /// With automatic trust, an untrusted worktree can also reduce trust in the Git directory.
    pub fn git_dir_trust(&self) -> gix_sec::Trust {
        self.options.git_dir_trust.expect("definitely set by now").level()
    }

    /// Return the current working directory as present during the instantiation of this repository.
    ///
    /// Repository roots are already absolute. Use this base for relative inputs, or
    /// [`Self::realpath()`] to also resolve symlinks.
    ///
    /// On Windows, the captured path uses its on-disk spelling when it can be resolved.
    /// The path also reflects `core.precomposeUnicode`.
    pub fn current_dir(&self) -> &Path {
        self.options
            .current_dir
            .as_deref()
            .expect("BUG: cwd is always set after instantiation")
    }

    /// Resolve symlinks in `path` and return an absolute path, allowing missing components like
    /// [`gix::path::realpath()`][crate::path::realpath()].
    ///
    /// Relative paths are resolved from the repository's captured [`current_dir()`][Self::current_dir()],
    /// not the process's current directory or the worktree root. The result honors `core.precomposeUnicode`
    /// as read when opening the repository.
    pub fn realpath(&self, path: impl AsRef<Path>) -> Result<PathBuf> {
        self.realpath_options().resolve_relative(path, self.current_dir())
    }

    /// Use the same Unicode normalization as the paths captured when opening.
    pub(crate) fn realpath_options(&self) -> gix_path::realpath::Options<'static> {
        gix_path::realpath::Options::default().with_precompose_unicode(self.refs.precompose_unicode)
    }

    /// Return the absolute path to the common directory, falling back to [`Self::git_dir()`].
    pub fn common_dir(&self) -> &std::path::Path {
        self.common_dir.as_deref().unwrap_or_else(|| self.git_dir())
    }

    /// Return the absolute path to the worktree index file, which may or may not exist.
    ///
    /// It may have been overridden with
    /// [gitoxide.core.indexFile][crate::config::tree::gitoxide::Core::INDEX_FILE]. Relative configured paths use the
    /// private Git directory; relative `GIT_INDEX_FILE` overrides use [`current_dir()`][Self::current_dir()].
    /// The path is anchored lexically when opening, without canonicalization, and only re-evaluated by
    /// [`reload()`](Self::reload()). Configuration text remains unchanged.
    pub fn index_path(&self) -> PathBuf {
        self.index_path.clone()
    }

    /// The absolute path to the `.gitmodules` file in the worktree, if a worktree is available.
    #[cfg(feature = "attributes")]
    pub fn modules_path(&self) -> Option<PathBuf> {
        self.workdir().map(|wtd| wtd.join(crate::submodule::MODULES_FILE))
    }

    /// The absolute path to the `.git` directory itself, or equivalent if this is a bare repository.
    pub fn path(&self) -> &std::path::Path {
        self.git_dir()
    }

    /// Return the absolute path to the worktree, if there is one.
    #[deprecated(since = "0.71.0", note = "Use `workdir()` instead")]
    #[doc(alias = "workdir", alias = "git2")]
    pub fn work_dir(&self) -> Option<&std::path::Path> {
        self.work_tree.as_deref()
    }

    /// Forcefully set the given `workdir` to be the worktree of this repository, *in memory*,
    /// no matter if it had one or not, or unset it with `None`.
    /// Resolve relative paths against [`Self::current_dir()`] and return the previous absolute path, if any.
    ///
    /// Fail if the `workdir`, if not `None`, isn't accessible or isn't a directory.
    /// No change is performed on error.
    ///
    /// ### About Worktrees
    ///
    /// * When setting a main worktree to a linked worktree directory, this repository instance
    ///   will still claim that it is the [main worktree](crate::Worktree::is_main()) as that depends
    ///   on the `git_dir`, not the worktree dir.
    /// * When setting a linked worktree to a main worktree directory, this repository instance
    ///   will still claim that it is *not* a [main worktree](crate::Worktree::is_main()) as that depends
    ///   on the `git_dir`, not the worktree dir.
    #[doc(alias = "git2")]
    pub fn set_workdir(&mut self, workdir: impl Into<Option<PathBuf>>) -> Result<Option<PathBuf>> {
        let mut workdir = workdir.into();
        let mut original = None;
        if let Some(path) = workdir.as_mut() {
            original = crate::open::anchor(path, self.current_dir())?;
            _ = std::fs::read_dir(path).or_error()?;
        }
        self.original.work_tree = original;
        Ok(std::mem::replace(&mut self.work_tree, workdir))
    }

    /// Return the absolute path to the worktree, if there is one.
    pub fn workdir(&self) -> Option<&std::path::Path> {
        self.work_tree.as_deref()
    }

    /// Turn the repository-relative Git path `rela_path` into a filesystem path qualified with the
    /// [`workdir()`](Self::workdir()) of this instance, if one is available.
    ///
    /// This is useful for accessing a path obtained from repository data, such as an index or tree entry, in the
    /// worktree. It performs no normalization or containment checks. Use [`normalize_path()`](Self::normalize_path)
    /// first for paths supplied relative to the current working directory, absolute paths, or paths with `.` or `..`
    /// components.
    pub fn workdir_path(&self, rela_path: impl AsRef<BStr>) -> Option<PathBuf> {
        self.workdir()
            .and_then(|wd| gix_path::from_bstr(rela_path.as_ref()).ok().map(|path| wd.join(path)))
    }

    /// Normalize `path` into a repository-relative Git path with slash separators.
    ///
    /// This is useful for turning user-supplied filesystem paths into paths suitable for querying repository data.
    /// To access the corresponding file in a non-bare repository, pass the result to
    /// [`workdir_path()`](Self::workdir_path).
    ///
    /// Relative paths are interpreted from [`current_dir()`](Self::current_dir), as captured when this repository was
    /// instantiated, if it is inside the worktree. Otherwise they are considered repository-relative.
    /// An empty path or `.` refers to that directory, and the result is empty if that directory is the repository root.
    ///
    /// Absolute paths must be within the worktree, or within the Git directory for bare repositories.
    /// Paths which traverse outside of the repository are rejected. Note that passing absolute paths is expensive
    /// as their realpath has to be determined.
    pub fn normalize_path<'a>(&self, path: &'a (impl gix_utils::AsBStr + ?Sized)) -> Result<Cow<'a, BStr>> {
        let path = gix_path::from_bstr(Cow::Borrowed(path.as_bstr()))?;
        let path = if gix_path::is_absolute(path.as_ref()) {
            let root = self.realpath(self.workdir().unwrap_or_else(|| self.git_dir()))?;
            let absolute = path.into_owned();
            let relative = if let Ok(relative) = absolute.strip_prefix(&root) {
                relative.to_owned()
            } else {
                self.realpath(&absolute)?
                    .strip_prefix(&root)
                    .or_raise(|| {
                        gix_error::validation(format!(
                            "The absolute path \"{}\" is not inside the repository at \"{}\"",
                            absolute.display(),
                            root.display()
                        ))
                    })?
                    .to_owned()
            };
            Cow::Owned(relative)
        } else if let Some(prefix) = self.prefix()?.filter(|prefix| !prefix.as_os_str().is_empty()) {
            Cow::Owned(prefix.join(path.as_ref()))
        } else {
            path
        };

        let path = match path {
            Cow::Borrowed(path) => gix_path::normalize_and_clean(Cow::Borrowed(path), Path::new(""))
                .ok_or_else(|| message!("The path \"{}\" leaves the repository", path.display()).validation_error())?,
            Cow::Owned(path) => {
                if gix_path::normalize_and_clean(Cow::Borrowed(path.as_path()), Path::new("")).is_none() {
                    bail!("The path \"{}\" leaves the repository".validation(), path.display());
                }
                gix_path::normalize_and_clean(Cow::Owned(path), Path::new(""))
                    .expect("path was just validated as normalizable")
            }
        };
        Ok(gix_path::to_unix_separators_on_windows(gix_path::into_bstr(path)?))
    }

    // TODO: tests, respect precomposeUnicode
    /// The directory of the binary path of the current process.
    pub fn install_dir(&self) -> Result<PathBuf> {
        crate::path::install_dir().or_error()
    }

    /// Returns the relative path which is the components between the working tree and the current working dir (CWD).
    /// Note that it may be `None` if there is no work tree, or if CWD isn't inside of the working tree directory.
    ///
    /// Here, CWD means the repository's captured [`current_dir()`](Self::current_dir).
    // TODO: tests, details - there is a lot about environment variables to change things around.
    pub fn prefix(&self) -> Result<Option<&Path>> {
        let Some(root) = self.workdir() else {
            return Ok(None);
        };
        let root = self.realpath(root)?;
        Ok(self.current_dir().strip_prefix(&root).ok())
    }

    /// Return the kind of repository as measured by its Git directory location.
    pub fn kind(&self) -> crate::repository::Kind {
        use gix_discover::path::RepositoryKind::*;
        match gix_discover::path::repository_kind(self.git_dir()) {
            Some(Submodule) => crate::repository::Kind::Submodule,
            Some(LinkedWorktree) => crate::repository::Kind::LinkedWorkTree,
            // Opening a linked worktree resolves its `commondir` file, making its private Git directory
            // differ from the shared one. This also detects worktrees of natively bare repositories, whose
            // private Git directory isn't below a directory named `.git` and thus isn't recognized by the path
            // heuristic in `repository_kind()`.
            None if self.git_dir() != self.common_dir() => crate::repository::Kind::LinkedWorkTree,
            None | Some(Common) => crate::repository::Kind::Common,
        }
    }

    /// Returns `Some(true)` if the reference database [is untouched](gix_ref::file::Store::is_pristine()).
    /// This typically indicates that the repository is new and empty.
    /// Return `None` if a defect in the database makes the answer uncertain.
    #[doc(alias = "is_empty", alias = "git2")]
    pub fn is_pristine(&self) -> Option<bool> {
        use gix_utils::AsBStr;
        let name = self
            .config
            .resolved
            .string(crate::config::tree::Init::DEFAULT_BRANCH)
            .unwrap_or_else(|| "master".into());
        let default_branch_ref_name = gix_ref::Category::LocalBranch
            .to_full_name(name.as_bstr())
            .unwrap_or_else(|_| gix_ref::FullName::try_from("refs/heads/master").expect("known to be valid"));
        self.refs.is_pristine(default_branch_ref_name.as_ref())
    }
}
