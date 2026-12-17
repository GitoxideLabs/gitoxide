//! Submodule plumbing and abstractions
//!
use std::{
    cell::{Ref, RefCell, RefMut},
    ops::ControlFlow,
    path::{Path, PathBuf},
};

use gix_error::{OptionExt, ResultExt, bail, message};
use gix_fs::symlink::Junctions;
use gix_ref::{Category, FullName};
pub use gix_submodule::*;

use crate::{
    Repository, Result, Submodule,
    bstr::{BStr, BString, ByteVec},
    open::RelatedRepositoryKind,
    worktree::IndexPersistedOrInMemory,
};

pub(crate) type ModulesFileStorage = gix_parallel::OwnShared<gix_fs::SharedFileSnapshotMut<File>>;
/// A lazily loaded and auto-updated worktree index.
pub type ModulesSnapshot = gix_fs::SharedFileSnapshot<File>;

/// The name of the file containing (sub) module information.
pub(crate) const MODULES_FILE: &str = ".gitmodules";

mod url;

/// A platform maintaining state needed to interact with submodules, created by [`Repository::submodules()].
pub(crate) struct SharedState<'repo> {
    repo: &'repo Repository,
    pub(crate) modules: ModulesSnapshot,
    is_active: RefCell<Option<IsActiveState>>,
    index: RefCell<Option<IndexPersistedOrInMemory>>,
}

impl<'repo> SharedState<'repo> {
    pub(crate) fn new(repo: &'repo Repository, modules: ModulesSnapshot) -> Self {
        SharedState {
            repo,
            modules,
            is_active: RefCell::new(None),
            index: RefCell::new(None),
        }
    }

    fn repo(&self) -> &'repo Repository {
        self.repo
    }

    fn index(&self) -> Result<Ref<'_, IndexPersistedOrInMemory>> {
        {
            let mut state = self.index.borrow_mut();
            if state.is_none() {
                *state = self.repo.index_or_load_from_head()?.into();
            }
        }
        Ok(Ref::map(self.index.borrow(), |opt| {
            opt.as_ref().expect("just initialized")
        }))
    }

    fn active_state_mut(&self) -> Result<RefMut<'_, IsActiveState>> {
        let mut state = self.is_active.borrow_mut();
        if state.is_none() {
            let config = self.repo.trusted_submodule_config()?;
            let platform = self
                .modules
                .is_active_platform(&config, self.repo.config.pathspec_defaults()?)?;
            let index = self.index()?;
            let attributes = self
                .repo
                .attributes_only(
                    &index,
                    gix_worktree::stack::state::attributes::Source::WorktreeThenIdMapping
                        .adjust_for_bare(self.repo.is_bare()),
                )?
                .detach();
            *state = Some(IsActiveState {
                config,
                platform,
                attributes,
            });
        }
        Ok(RefMut::map(state, |opt| opt.as_mut().expect("populated above")))
    }
}

struct IsActiveState {
    config: gix_config::File,
    platform: IsActivePlatform,
    attributes: gix_worktree::Stack,
}

///Access
impl Submodule<'_> {
    /// Return the submodule's configured name as it appears in `submodule.<name>.*`.
    ///
    /// Note that this name is not guaranteed to be valid and may contain traversal components if
    /// the configuration was crafted manually.
    ///
    /// Use [`validated_name()`](Self::validated_name()) to obtain a validated submodule name.
    pub fn name(&self) -> &BStr {
        self.name.as_ref()
    }

    /// Return the submodule's name after validating it for safe use in paths like `.git/modules/<name>`.
    pub fn validated_name(&self) -> Result<&BStr> {
        gix_validate::submodule::name(self.name()).or_error()
    }
    /// Return the path at which the submodule can be found, relative to the repository.
    ///
    /// Use [`try_path()`](Self::try_path()) if the path field is optional.
    /// For details, see [gix_submodule::File::path()].
    pub fn path(&self) -> Result<BString> {
        self.state.modules.path(self.name())
    }

    /// Return the submodule's path relative to the repository, or `None` if its path field is missing.
    ///
    /// A present but empty or invalid path remains an error. For details, see [gix_submodule::File::try_path()].
    pub fn try_path(&self) -> Result<Option<BString>> {
        self.state.modules.try_path(self.name())
    }

    /// Return the raw configured URL of the submodule, parsed as a Git URL.
    ///
    /// This method takes into consideration submodule configuration overrides.
    /// Relative URLs like `./module` or `../module` are returned unchanged and parsed as local file paths,
    /// even when they refer to a location relative to the superproject's remote.
    /// Use [`resolved_url()`](Self::resolved_url()) to obtain a URL suitable for cloning or fetching.
    pub fn url(&self) -> Result<gix_url::Url> {
        self.state.modules.url(self.name())
    }

    /// Return the `update` field from this submodule's configuration, if present, or `None`.
    ///
    /// This method takes into consideration submodule configuration overrides.
    pub fn update(&self) -> Result<Option<config::Update>> {
        self.state.modules.update(self.name())
    }

    /// Return the `branch` field from this submodule's configuration, if present, or `None`.
    ///
    /// This method takes into consideration submodule configuration overrides. Use
    /// [`resolved_branch()`](Self::resolved_branch) to resolve a configured `.` and apply the default.
    pub fn branch(&self) -> Result<Option<config::Branch>> {
        self.state.modules.branch(self.name())
    }

    /// Return the resolved branch name on the submodule's remote, honoring configuration overrides.
    ///
    /// For example, `main` becomes `refs/heads/main`, and an unset branch returns `HEAD` for the remote's default branch.
    /// A configured `.` inherits the superproject's current branch, including an unborn branch, and requires a symbolic
    /// `HEAD` pointing under `refs/heads/`.
    ///
    /// Use [`FullName::shorten()`] for the short name (for example, to build the remote-tracking ref for
    /// `git submodule update --remote`).
    pub fn resolved_branch(&self) -> Result<FullName> {
        match self.branch()?.unwrap_or_default() {
            config::Branch::Name(mut name) => {
                if name != "HEAD" {
                    name.insert_str(0, Category::LocalBranch.prefix());
                }
                FullName::try_from(name).or_raise(|| message!("Invalid branch name for submodule '{}'", self.name()))
            }
            config::Branch::CurrentInSuperproject => {
                let head = self.state.repo().head()?;
                let reference = head.referent_name().ok_or_raise(|| {
                    message!(
                        "Cannot inherit the branch for submodule '{}' from a detached HEAD in the superproject",
                        self.name()
                    )
                })?;
                if reference.category() != Some(Category::LocalBranch) {
                    bail!(message!(
                        "Cannot inherit the branch for submodule '{}' from superproject HEAD '{reference}' outside refs/heads/",
                        self.name()
                    ));
                }
                Ok(reference.to_owned())
            }
        }
    }

    /// Return the `fetchRecurseSubmodules` field from this submodule's configuration, or retrieve the value from `fetch.recurseSubmodules` if unset.
    pub fn fetch_recurse(&self) -> Result<Option<config::FetchRecurse>> {
        Ok(match self.state.modules.fetch_recurse(self.name())? {
            Some(val) => Some(val),
            None => {
                let repo = self.state.repo();
                let key = &crate::config::tree::Fetch::RECURSE_SUBMODULES;
                key.try_into_recurse_submodules(repo.config.resolved.boolean_filter(key, repo.filter_config_section()))?
            }
        })
    }

    /// Return the `ignore` field from this submodule's configuration, if present, or `None`.
    ///
    /// This method takes into consideration submodule configuration overrides.
    pub fn ignore(&self) -> Result<Option<config::Ignore>> {
        self.state.modules.ignore(self.name())
    }

    /// Return the `shallow` field from this submodule's configuration, if present, or `None`.
    ///
    /// If `true`, the submodule will be checked out with `depth = 1`. If unset, `false` is assumed.
    pub fn shallow(&self) -> Result<Option<bool>> {
        self.state.modules.shallow(self.name())
    }

    /// Returns true if this submodule is considered active and can thus participate in an operation.
    ///
    /// Please see the [plumbing crate documentation](gix_submodule::IsActivePlatform::is_active()) for details.
    pub fn is_active(&self) -> Result<bool> {
        let IsActiveState {
            config,
            platform,
            attributes,
        } = &mut *self.state.active_state_mut()?;
        let is_active = platform.is_active(config, self.name.as_ref(), &mut |relative_path, _, is_dir, out| {
            attributes.collect_attributes(relative_path, is_dir, &self.state.repo().objects, out)
        })?;
        Ok(is_active)
    }

    /// Return the object id of the submodule as stored in the index of the superproject,
    /// or `None` if it was deleted from the index.
    ///
    /// If `None`, but `Some()` when calling [`Self::head_id()`], then the submodule was just deleted but the change
    /// wasn't yet committed. Note that `None` is also returned if the entry at the submodule path isn't a submodule.
    /// If `Some()`, but `None` when calling [`Self::head_id()`], then the submodule was just added without having committed the change.
    pub fn index_id(&self) -> Result<Option<gix_hash::ObjectId>> {
        let path = self.path()?;
        Ok(self
            .state
            .index()?
            .entry_by_path(BStr::new(&path))
            .and_then(|entry| (entry.mode == gix_index::entry::Mode::COMMIT).then_some(entry.id)))
    }

    /// Return the object id of the submodule as stored in `HEAD^{tree}` of the superproject, or `None` if it wasn't yet committed.
    ///
    /// If `Some()`, but `None` when calling [`Self::index_id()`], then the submodule was just deleted but the change
    /// wasn't yet committed. Note that `None` is also returned if the entry at the submodule path isn't a submodule.
    /// If `None`, but `Some()` when calling [`Self::index_id()`], then the submodule was just added without having committed the change.
    pub fn head_id(&self) -> Result<Option<gix_hash::ObjectId>> {
        let path = self.path()?;
        Ok(self
            .state
            .repo()
            .head_commit()?
            .tree()?
            .peel_to_entry_by_path(gix_path::from_bstring(path)?)?
            .and_then(|entry| (entry.mode().is_commit()).then_some(entry.inner.oid)))
    }

    /// Return the path at which the repository of the submodule should be located.
    ///
    /// Linked superprojects keep submodule repositories in their private Git directory.
    /// The returned directory might not exist yet.
    pub fn git_dir(&self) -> Result<PathBuf> {
        git_dir_from_name(self.state.repo().git_dir(), self.validated_name()?)
    }

    /// Return the submodule's checkout location, or `None` if the superproject has no working directory.
    ///
    /// The returned directory might not exist yet. Use [`path()`](Self::path()) to obtain the configured
    /// relative path regardless of whether the superproject has a working directory.
    pub fn work_dir(&self) -> Result<Option<PathBuf>> {
        let Some(work_dir) = self.state.repo().workdir() else {
            return Ok(None);
        };
        work_dir_from_relative_path(work_dir, self.path()?.as_ref()).map(Some)
    }

    /// Return the submodule's repository location, honoring old-form `.git` directories and gitdir
    /// file targets in the superproject's worktree.
    ///
    /// Fall back to the name-derived [`git_dir()`](Self::git_dir()) when no checkout `.git` entry exists.
    /// This fallback directory might not exist yet for uninitialized submodules.
    ///
    /// Note that paths returned aren't fully verified, i.e. the `.git` repository might be corrupt or otherwise
    /// invalid - it's left to the caller to try to open it. `.git` files are parsed when present and their target
    /// is required to be a directory though, as a malformed gitdir file means a broken submodule checkout.
    ///
    /// Symbolic links in the configured submodule path are rejected, but Windows directory junctions
    /// are followed, even outside the worktree. Symlinks in the superproject's own path are allowed.
    ///
    /// Without a superproject worktree, there is no checkout `.git` entry to inspect. Repository lookup
    /// therefore uses the name-derived location returned by [`git_dir()`](Self::git_dir()).
    /// For example, a bare superproject at `/repos/project.git` with submodule name `library` and configured
    /// path `vendor/lib` returns `/repos/project.git/modules/library`, even if that directory does not exist.
    /// It does not inspect `vendor/lib/.git` relative to the current directory, as there is no superproject
    /// worktree to anchor that checkout path.
    pub fn git_dir_try_old_form(&self) -> Result<PathBuf> {
        self.git_dir_try_old_form_inner(true)
    }

    /// Return the best-known submodule repository path, optionally parsing a `.git` file target
    /// and requiring it to be a directory if `validate_gitdir_file_target` is `true`.
    ///
    /// Validation may be skipped when callers only need coarse state, like `status_opts()` with
    /// `Ignore::All`, which returns before opening or inspecting the submodule repository.
    fn git_dir_try_old_form_inner(&self, validate_gitdir_file_target: bool) -> Result<PathBuf> {
        let git_dir = self
            .git_dir()
            .or_raise(|| gix_error::validation("The submodule name is invalid"))?;
        let Some(worktree_gitdir) = self.worktree_gitdir()? else {
            return Ok(git_dir);
        };
        Ok(git_dir_from_worktree_gitdir(&worktree_gitdir, validate_gitdir_file_target)?.unwrap_or(git_dir))
    }

    fn state_inner(&self, validate_gitdir_file_target: bool) -> Result<State> {
        let maybe_old_path = self.git_dir_try_old_form_inner(validate_gitdir_file_target)?;
        let worktree_git = self.worktree_gitdir()?;
        let repo = self.state.repo();
        let superproject_configuration = repo
            .config
            .resolved
            .sections_by_name_and_filter("submodule", repo.filter_config_section())
            .into_iter()
            .flatten()
            .any(|section| section.header().subsection_name() == Some(self.name.as_ref()));
        Ok(State {
            repository_exists: maybe_old_path.is_dir(),
            is_old_form: worktree_git.as_deref().is_some_and(Path::is_dir),
            worktree_checkout: worktree_git.as_deref().is_some_and(Path::exists),
            superproject_configuration,
        })
    }

    /// Query various parts of the submodule and assemble it into state information.
    #[doc(alias = "status", alias = "git2")]
    pub fn state(&self) -> Result<State> {
        self.state_inner(true)
    }

    /// Open the submodule as repository, or `None` if it wasn't initialized yet or opening was
    /// skipped by the [configured callback](crate::open::Options::configure_related_repository).
    ///
    /// Checkout paths follow the same rules as [`git_dir_try_old_form()`](Self::git_dir_try_old_form),
    /// including following Windows directory junctions while rejecting symbolic links below the worktree root.
    ///
    /// More states can be derived here:
    ///
    /// * *initialized* - a repository exists, i.e. `Some(repo)` and the working tree is present.
    /// * *uninitialized* - a repository does not exist, i.e. `None`
    /// * *deinitialized* - a repository does exist, i.e. `Some(repo)`, but its working tree is empty.
    ///
    /// Also see the [state()](Self::state()) method for learning about the submodule.
    /// The repository can also be used to learn about the submodule `HEAD`, i.e. where its working tree is at,
    /// which may differ compared to the superproject's index or `HEAD` commit.
    pub fn open(&self) -> Result<Option<Repository>> {
        Ok(match self.open_inner()? {
            ControlFlow::Continue(repo) => repo,
            ControlFlow::Break(_) => None,
        })
    }

    fn open_inner(&self) -> Result<ControlFlow<PathBuf, Option<Repository>>> {
        open(self.state.repo(), &self.git_dir_try_old_form()?, self.path()?.as_ref())
    }

    /// Return the location of the submodule checkout's `.git` entry, or `None` if the superproject has no worktree.
    ///
    /// This is usually a file containing a `gitdir:` pointer to the submodule's repository, but is a directory
    /// in old-form submodules.
    fn worktree_gitdir(&self) -> Result<Option<PathBuf>> {
        worktree_gitdir(self.state.repo(), self.path()?.as_ref())
    }
}

/// Join the Git path `relative_path` to the superproject's `work_dir`, preserving path spelling.
fn work_dir_from_relative_path(work_dir: &Path, relative_path: &BStr) -> Result<PathBuf> {
    Ok(work_dir.join(gix_path::from_bstr(relative_path)?))
}

/// Locate the `.git` entry of the checkout at `relative_path` below `repo`'s worktree,
/// without requiring a configured submodule name. Return `None` if `repo` has no worktree.
/// Validate `relative_path`, but leave inspecting the `.git` entry to the caller.
/// Like Git for Windows, follow directory junctions but reject symbolic links in the checkout path.
pub(crate) fn worktree_gitdir(repo: &Repository, relative_path: &BStr) -> Result<Option<PathBuf>> {
    let relative_path = gix_path::from_bstr(relative_path)?;
    let Some(work_dir) = repo.workdir() else {
        return Ok(None);
    };
    let path = gix_fs::symlink::validate_relative_path_with(work_dir, &relative_path, Junctions::Allow)?;
    Ok(Some(path.join(gix_discover::DOT_GIT_DIR)))
}

/// Resolve the checkout's `.git` directory or gitdir file at `worktree_gitdir`, or return `None` if absent.
/// If `validate_gitdir_file_target` is `true`, require gitdir files to point to a directory.
/// Otherwise, malformed gitdir files also return `None` so callers can use their fallback.
pub(crate) fn git_dir_from_worktree_gitdir(
    worktree_gitdir: &Path,
    validate_gitdir_file_target: bool,
) -> Result<Option<PathBuf>> {
    if worktree_gitdir.is_dir() {
        return Ok(Some(worktree_gitdir.to_owned()));
    }
    if !worktree_gitdir.is_file() {
        return Ok(None);
    }
    if !validate_gitdir_file_target {
        return Ok(gix_discover::path::from_gitdir_file(worktree_gitdir).ok());
    }
    let git_dir = gix_discover::path::from_gitdir_file(worktree_gitdir).or_raise(|| {
        gix_error::validation(format!(
            "The gitdir file at \"{}\" contains an invalid gitdir target",
            worktree_gitdir.display()
        ))
    })?;
    if !git_dir.is_dir() {
        bail!(gix_error::validation(format!(
            "The gitdir file at \"{}\" contains an invalid gitdir target: \"{}\"",
            worktree_gitdir.display(),
            git_dir.display()
        )));
    }
    Ok(Some(git_dir))
}

/// Open the submodule repository at `git_dir` without inheriting repository-local environment overrides
/// or trust from `superproject`. Infer its checkout from `relative_path` below `superproject`'s worktree,
/// preserving path spelling and configuration precedence.
/// Include the checkout's `.git` entry in trust checks while opening the resolved repository path.
pub(crate) fn open(
    superproject: &Repository,
    git_dir: &Path,
    relative_path: &BStr,
) -> Result<ControlFlow<PathBuf, Option<Repository>>> {
    let work_dir = superproject
        .workdir()
        .map(|work_dir| work_dir_from_relative_path(work_dir, relative_path))
        .transpose()?;
    let worktree_gitdir = worktree_gitdir(superproject, relative_path)?;
    let original_path = worktree_gitdir
        .as_deref()
        .filter(|path| path.is_dir() || path.is_file())
        .unwrap_or(git_dir);
    let kind = match gix_discover::is_git(git_dir) {
        Ok(kind) => kind,
        Err(_) => return Ok(ControlFlow::Continue(None)),
    };
    let cwd = superproject.current_dir();
    let (git_dir, work_dir) = match work_dir {
        Some(work_dir) => (git_dir.to_owned(), Some(work_dir)),
        None => gix_discover::repository::Path::from_dot_git_dir(git_dir.to_owned(), kind, cwd)
            .expect("the Git directory was validated with is_git()")
            .into_repository_and_work_tree_directories(),
    };
    // Only repository ownership establishes initial trust; initialization checks the effective checkout after configuration.
    let trust = gix_discover::repository::trust(&git_dir, None, cwd, (original_path, None))?;
    let mut options = superproject.options.clone_without_trust().with_trust(trust);

    options.current_dir = Some(cwd.to_owned());
    options.retain_inferred_worktree_when_bare = superproject.workdir().is_some();
    let ControlFlow::Continue(options) = options.configure_related_open(
        superproject,
        RelatedRepositoryKind::Submodule,
        &git_dir,
        work_dir.as_deref(),
    )?
    else {
        return Ok(ControlFlow::Break(cwd.join(git_dir)));
    };
    match crate::ThreadSafeRepository::open_from_paths(git_dir, work_dir, options, None) {
        Ok(repo) => Ok(ControlFlow::Continue(Some(repo.into()))),
        Err(err)
            if err
                .error()
                // Nested not-found causes may instead describe invalid repository configuration.
                .downcast_ref::<gix_error::Message>()
                .is_some_and(|error| error.class == Some(gix_error::Class::NotFound)) =>
        {
            Ok(ControlFlow::Continue(None))
        }
        Err(err) => Err(err),
    }
}

/// Append `name` textually below the `modules` directory in `git_dir`,
/// like Git's `repo_git_path_append(..., "modules/%s", name)`.
///
/// In particular, don't use `Path::join()` for `name`: absolute-looking names are valid in Git,
/// but joining them as a path would discard the `.git/modules` prefix.
fn git_dir_from_name(git_dir: &Path, name: &BStr) -> Result<PathBuf> {
    let mut git_dir = git_dir.join("modules").into_os_string();
    git_dir.push(std::path::MAIN_SEPARATOR_STR);
    git_dir.push(gix_path::from_bstr(name)?.as_os_str());
    Ok(git_dir.into())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::bstr::ByteSlice;

    #[test]
    fn git_dir_from_name_keeps_git_compatible_names_below_modules() -> gix_testtools::TestResult {
        let common_dir = Path::new("repo").join(".git");
        let modules_dir = common_dir.join("modules");

        for name in [
            b"/etc/cron.d/x" as &[u8],
            br"\Windows\Temp\x",
            br"\\host\share\x",
            b"//host/share/x",
            br"C:\Windows\Temp\x",
            b"C:/Windows/Temp/x",
            b"C:x",
        ] {
            let actual = super::git_dir_from_name(&common_dir, name.as_bstr())?;
            assert!(
                actual.starts_with(&modules_dir),
                "Git-compatible name {name:?} must remain below {} instead of producing {}",
                modules_dir.display(),
                actual.display()
            );
        }
        Ok(())
    }
}

///
#[cfg(feature = "status")]
pub mod status {
    use std::{ops::ControlFlow, sync::mpsc};

    #[cfg(feature = "status-monitor")]
    use gix_error::ErrorExt;
    use gix_submodule::config;

    use super::Status;
    use crate::{Result, Submodule, status::IndexUpdate};

    impl Submodule<'_> {
        /// Return the status of the submodule.
        ///
        /// Use `ignore` to control the portion of the submodule status to ignore. It can be obtained from
        /// submodule configuration using the [`ignore()`](Submodule::ignore()) method.
        /// If `check_dirty` is `true`, the computation will stop once the first in a ladder operations
        /// ordered from cheap to expensive shows that the submodule is dirty.
        /// Thus, submodules that are clean will still impose the complete set of computation, as given.
        #[doc(alias = "submodule_status", alias = "git2")]
        pub fn status(
            &self,
            ignore: config::Ignore,
            check_dirty: bool,
        ) -> Result<crate::submodule::status::types::Status> {
            self.status_opts(ignore, check_dirty, &mut |s| s)
        }
        /// Return the status of the submodule, just like [`status`](Self::status), but allows to adjust options
        /// for more control over how the status is performed.
        ///
        /// If `check_dirty` is `true`, the computation will stop once the first in a ladder operations
        /// ordered from cheap to expensive shows that the submodule is dirty. When checking for detailed
        /// status information (i.e. untracked file, modifications, HEAD-index changes) only the first change
        /// will be kept to stop as early as possible.
        ///
        /// Use `&mut std::convert::identity` for `adjust_options` if no specific options are desired.
        /// A reason to change them might be to enable sorting to enjoy deterministic order of changes.
        ///
        /// The status allows to easily determine if a submodule [has changes](Status::is_dirty).
        #[doc(alias = "submodule_status", alias = "git2")]
        pub fn status_opts(
            &self,
            ignore: config::Ignore,
            check_dirty: bool,
            adjust_options: &mut dyn for<'a> FnMut(
                crate::status::Platform<'a, gix_utils::progress::Discard>,
            )
                -> crate::status::Platform<'a, gix_utils::progress::Discard>,
        ) -> Result<Status> {
            self.status_opts_inner(
                ignore,
                check_dirty,
                adjust_options,
                None,
                #[cfg(feature = "status-monitor")]
                None,
            )
        }

        pub(crate) fn status_opts_inner(
            &self,
            ignore: config::Ignore,
            check_dirty: bool,
            adjust_options: &mut dyn for<'a> FnMut(
                crate::status::Platform<'a, gix_utils::progress::Discard>,
            )
                -> crate::status::Platform<'a, gix_utils::progress::Discard>,
            index_updates: Option<&mpsc::Sender<IndexUpdate>>,
            #[cfg(feature = "status-monitor")] should_interrupt: Option<&(dyn Fn() -> bool + Sync)>,
        ) -> Result<Status> {
            #[cfg(feature = "status-monitor")]
            if should_interrupt.is_some_and(|check| check()) {
                return Err(gix_error::message("submodule status collection was interrupted").raise());
            }
            let mut state = self.state_inner(ignore != config::Ignore::All)?;
            if ignore == config::Ignore::All {
                return Ok(Status {
                    state,
                    ..Default::default()
                });
            }

            let index_id = self.index_id()?;
            if !state.repository_exists {
                return Ok(Status {
                    state,
                    index_id,
                    ..Default::default()
                });
            }
            let sm_repo = match self.open_inner()? {
                ControlFlow::Break(git_dir) => return Err(crate::open::related_repository_skipped(&git_dir)),
                ControlFlow::Continue(None) => {
                    state.repository_exists = false;
                    return Ok(Status {
                        state,
                        index_id,
                        ..Default::default()
                    });
                }
                ControlFlow::Continue(Some(repo)) => repo,
            };

            Status {
                state,
                index_id,
                ..Default::default()
            }
            .with_worktree_status(
                &sm_repo,
                ignore,
                check_dirty,
                adjust_options,
                index_updates,
                #[cfg(feature = "status-monitor")]
                should_interrupt,
            )
        }
    }

    impl Status {
        pub(crate) fn with_worktree_status(
            mut self,
            repo: &crate::Repository,
            ignore: config::Ignore,
            check_dirty: bool,
            adjust_options: &mut dyn for<'a> FnMut(
                crate::status::Platform<'a, gix_utils::progress::Discard>,
            )
                -> crate::status::Platform<'a, gix_utils::progress::Discard>,
            index_updates: Option<&mpsc::Sender<IndexUpdate>>,
            #[cfg(feature = "status-monitor")] should_interrupt: Option<&(dyn Fn() -> bool + Sync)>,
        ) -> Result<Self> {
            self.checked_out_head_id = repo.head_id().ok().map(crate::Id::detach);
            if ignore == config::Ignore::Dirty || check_dirty && self.is_dirty() == Some(true) {
                return Ok(self);
            }

            if !self.state.worktree_checkout {
                return Ok(self);
            }
            let platform = adjust_options(
                repo.status(gix_utils::progress::Discard, None)?
                    .skip_tree_index_if_unchanged(true),
            )
            .index_worktree_options_mut(|opts| {
                if ignore == config::Ignore::Untracked {
                    opts.dirwalk_options = None;
                }
            });
            #[cfg(feature = "status-monitor")]
            if let Some(should_interrupt) = should_interrupt {
                // Fully collect even when `check_dirty` is `true`: dropping the iterator early
                // would let its producer retain this submodule repository after the monitor refresh returns.
                let mut changes = platform.into_vec_with_interrupt(None, should_interrupt)?;
                if check_dirty {
                    changes.truncate(1);
                }
                self.changes = Some(changes);
                return Ok(self);
            }
            let mut statuses = platform.into_iter_inner(None, index_updates.is_some())?;
            let mut changes = Vec::new();
            for change in statuses.by_ref() {
                changes.push(change?);
                if check_dirty {
                    break;
                }
            }
            if let Some(index_updates) = index_updates
                && let Some(mut outcome) = statuses.into_outcome()
            {
                for update in outcome.take_index_updates() {
                    index_updates.send(update).ok();
                }
            }
            self.changes = Some(changes);
            Ok(self)
        }

        /// Return `Some(true)` if the submodule status could be determined sufficiently and
        /// if there are changes that would render this submodule dirty.
        ///
        /// Return `Some(false)` if the submodule status could be determined and it has no changes
        /// at all.
        ///
        /// Return `None` if the repository clone or the worktree are missing entirely, which would leave
        /// it to the caller to determine if that's considered dirty or not.
        pub fn is_dirty(&self) -> Option<bool> {
            if !self.state.worktree_checkout || !self.state.repository_exists {
                return None;
            }
            let is_dirty =
                self.checked_out_head_id != self.index_id || self.changes.as_ref().is_some_and(|c| !c.is_empty());
            Some(is_dirty)
        }
    }

    pub(super) mod types {
        use crate::submodule::State;

        /// A simplified status of the Submodule.
        ///
        /// As opposed to the similar-sounding [`State`], it is more exhaustive and potentially expensive to compute,
        /// particularly for submodules without changes.
        ///
        /// It's produced by [Submodule::status()](crate::Submodule::status()).
        #[derive(Default, Clone, PartialEq, Debug)]
        pub struct Status {
            /// The cheapest part of the status that is always performed, to learn if the repository is cloned
            /// and if there is a worktree checkout.
            pub state: State,
            /// The commit at which the submodule is supposed to be according to the super-project's index.
            /// `None` means the computation wasn't performed, or the submodule didn't exist in the super-project's index anymore.
            pub index_id: Option<gix_hash::ObjectId>,
            /// The commit-id of the `HEAD` at which the submodule is currently checked out.
            /// `None` if the computation wasn't performed as it was skipped early, or if no repository was available or
            /// if the HEAD could not be obtained or wasn't born.
            pub checked_out_head_id: Option<gix_hash::ObjectId>,
            /// The set of changes obtained from running something akin to `git status` in the submodule working tree.
            ///
            /// `None` if the computation wasn't performed as the computation was skipped early, or if no working tree was
            /// available or repository was available.
            pub changes: Option<Vec<crate::status::Item>>,
        }
    }
}
#[cfg(feature = "status")]
pub use status::types::Status;

/// A summary of the state of all parts forming a submodule, which allows to answer various questions about it.
///
/// Note that expensive questions about its presence in the `HEAD` or the `index` are left to the caller.
#[derive(Default, Copy, Clone, Debug, Ord, PartialOrd, Eq, PartialEq, Hash)]
pub struct State {
    /// if the submodule repository has been cloned.
    pub repository_exists: bool,
    /// if the submodule repository is located directly in the worktree of the superproject.
    pub is_old_form: bool,
    /// if the worktree is checked out.
    pub worktree_checkout: bool,
    /// If submodule configuration was found in an eligible section of the superproject's configuration.
    /// Note that the presence of a single section is enough, independently of the actual values.
    pub superproject_configuration: bool,
}
