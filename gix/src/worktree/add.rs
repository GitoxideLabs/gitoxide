use std::{
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

use gix_error::{ClassificationMarker, ErrorExt, OptionExt, ResultExt, bail, ensure, message, validation};
use gix_utils::progress::{NestedProgress, Progress};

use crate::{Result, repository::FormatVersion};
use gix_ref::transaction::{PreviousValue, RefEdit};

use crate::config::{
    cache::util::ApplyLeniency,
    tree::{Core, Extensions, Worktree},
};

/// The kind of `HEAD` to install in a newly added worktree.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Head {
    /// Check out an existing local branch in the default reference namespace.
    Attached(gix_ref::FullName),
    /// Check out a commit with a detached `HEAD`.
    Detached(gix_hash::ObjectId),
    /// Install a symbolic `HEAD` whose full target beneath `refs/` does not exist yet.
    ///
    /// Local branches must not be reserved by another worktree. Other symbolic targets may be shared.
    /// No branch, commit, or initial HEAD reflog is created.
    Unborn(gix_ref::FullName),
}

/// A rejection reported by [`Repository::add_worktree()`][crate::Repository::add_worktree()].
/// These errors are retained in the returned error chain for callers to inspect.
/// Invalid branch input is classified as [`gix_error::Class::Validation`], occupied branches and destinations
/// as [`gix_error::Class::Conflict`], and an observed cancellation as [`gix_error::Class::Cancelled`].
#[derive(Debug)]
#[expect(missing_docs)]
pub enum Error {
    NotLocalBranch {
        name: gix_ref::FullName,
    },
    CheckedOut {
        name: gix_ref::FullName,
        worktree_dirs: Vec<std::path::PathBuf>,
    },
    DestinationRegistered {
        destination: std::path::PathBuf,
    },
    ReferenceExists {
        name: gix_ref::FullName,
    },
    Interrupted,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::NotLocalBranch { name } => write!(f, "{name:?} is not a local branch"),
            Error::CheckedOut { name, worktree_dirs } => {
                write!(f, "The local branch {name:?} is checked out in {worktree_dirs:?}")
            }
            Error::DestinationRegistered { destination } => {
                write!(
                    f,
                    "The worktree destination {} is already registered",
                    destination.display()
                )
            }
            Error::ReferenceExists { name } => write!(f, "The unborn HEAD target {name:?} already exists"),
            Error::Interrupted => f.write_str("Adding the worktree was interrupted"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(match self {
            Error::NotLocalBranch { .. } => const { &ClassificationMarker::VALIDATION },
            Error::CheckedOut { .. } | Error::DestinationRegistered { .. } | Error::ReferenceExists { .. } => {
                const { &ClassificationMarker::CONFLICT }
            }
            Error::Interrupted => const { &ClassificationMarker::CANCELLED },
        })
    }
}

impl crate::Repository {
    /// Add and check out a linked worktree at `destination` with the given `head`.
    ///
    /// Attached heads must name an existing local branch which isn't checked out or reserved by an ongoing
    /// bisect or rebase in any worktree. Unborn heads leave the worktree and index empty without creating a
    /// branch or HEAD reflog. Their target must not exist, and local branches must not be reserved.
    /// Reference namespaces are ignored for branch lookup, occupancy checks, and the returned repository, like
    /// `git worktree add`. The source repository's namespace is preserved.
    /// The destination must either not exist or be an empty, unregistered directory. Any files created by this
    /// method are removed if adding the worktree fails or is interrupted.
    ///
    /// `progress` reports the number of files checked out and bytes written through the named `checkout` and
    /// `writing` child progress items, respectively. Have `should_interrupt` return `true` to request cancellation.
    /// It is checked before worktree preparation, during checkout, and again before writing the index and
    /// finalizing the worktree. An observed interruption returns an error and triggers the cleanup described above.
    ///
    /// With `extensions.worktreeConfig`, the source's `config.worktree` is copied before checkout, excluding
    /// `core.worktree` and `core.bare` key set to `true`.
    /// Active `info/sparse-checkout` patterns are copied from the source worktree's private Git directory.
    /// Checkout applies the destination's patterns and records excluded paths with `SKIP_WORKTREE` in a full index.
    /// Cone patterns are supported, but a sparse index is not produced yet, left as an optimisation.
    /// The new `HEAD` reflog records its initial commit when `core.logAllRefUpdates` permits it.
    ///
    /// Before checking out files, this may create and remove a temporary symlink in the new worktree to probe
    /// symlink support; see [`Self::filesystem_options()`] for when this happens.
    ///
    /// `core.sharedRepository` applies to repository metadata, including `HEAD`, its reflog, and the index.
    /// Like Git when preparing `<destination>/.git`, this also applies shared permissions to newly created
    /// destination and parent directories, as well as the common `worktrees` directory. Existing directories
    /// retain their permissions. The private Git directory and checked-out files and subdirectories use normal
    /// filesystem permissions, including the umask. As a deviation from Git, the linking files `.git`, `gitdir`,
    /// `commondir`, and `locked` also receive shared permissions.
    ///
    /// `worktree.useRelativePaths` selects relative links instead of the default absolute links. When enabled,
    /// the shared config is upgraded to repository format version 1 with `extensions.relativeWorktrees=true`.
    /// This compatibility marker remains set even if checkout fails, and requires Git 2.48 or newer.
    /// The parent repository's configuration snapshot is unchanged; call [`reload()`][Self::reload()] to refresh it.
    /// Source repository paths are anchored to its captured [`current_dir()`][Self::current_dir()], while a relative
    /// `destination` uses the process's current directory. The returned repository has absolute paths.
    pub fn add_worktree<P>(
        &self,
        destination: impl AsRef<Path>,
        head: Head,
        progress: P,
        should_interrupt: &(dyn Fn() -> bool + Sync),
    ) -> Result<(crate::Repository, gix_worktree_state::checkout::Outcome)>
    where
        P: NestedProgress,
        P::SubProgress: NestedProgress + 'static,
    {
        self.prepare_add_worktree(destination, head, should_interrupt)?
            .checkout(progress, should_interrupt)
    }

    /// Register a linked worktree at `destination` with the given `head`, without checking out files or creating its index.
    ///
    /// The same validation, configuration and HEAD initialization as [`Self::add_worktree()`] apply.
    /// Dropping the returned preparation rolls back the registration. Call [`PrepareCheckout::persist()`]
    /// to keep it without checkout, or [`PrepareCheckout::checkout()`] to check out and finish registration.
    /// Have `should_interrupt` return `true` to request cancellation, checked before preparation and before returning the handle.
    pub fn prepare_add_worktree(
        &self,
        destination: impl AsRef<Path>,
        head: Head,
        should_interrupt: &dyn Fn() -> bool,
    ) -> Result<PrepareCheckout> {
        self.prepare_worktree(destination.as_ref(), head, should_interrupt, false)
    }

    /// Register a linked worktree without checking out files, retaining any existing destination contents.
    ///
    /// The destination may be absent, empty, or populated, but must not contain a `.git` entry and must not
    /// already be registered. HEAD validation and configuration inheritance match [`Self::add_worktree()`].
    /// Only the `.git` link and private administration are created; no index or working files are written.
    /// On failure, existing contents are retained and newly created registration files are removed.
    /// The caller is responsible for preventing concurrent changes to the destination and its `.git` entry.
    /// To check out an initially empty destination later, use [`crate::Worktree::checkout()`].
    pub fn register_worktree(
        &self,
        destination: impl AsRef<Path>,
        head: Head,
        should_interrupt: &AtomicBool,
    ) -> Result<crate::Repository> {
        self.prepare_worktree(
            destination.as_ref(),
            head,
            &|| should_interrupt.load(Ordering::Relaxed),
            true,
        )?
        .persist()
    }

    fn prepare_worktree(
        &self,
        destination: &Path,
        head: Head,
        should_interrupt: &dyn Fn() -> bool,
        preserve_contents: bool,
    ) -> Result<PrepareCheckout> {
        let repo = self.with_absolute_paths()?;
        let relative_paths = Worktree::USE_RELATIVE_PATHS
            .enrich_error(repo.config.resolved.boolean(Worktree::USE_RELATIVE_PATHS))
            .with_leniency(repo.config.lenient_config)?
            .unwrap_or_default();
        let (head_target, commit_id, root_tree_id) = match head {
            Head::Attached(name) => {
                if name.category() != Some(gix_ref::Category::LocalBranch) {
                    bail!(Error::NotLocalBranch { name });
                }
                let checked_out = repo.checked_out_branches_without_namespace()?;
                if let Some(worktree_dirs) = checked_out.get(&name) {
                    bail!(Error::CheckedOut {
                        name,
                        worktree_dirs: worktree_dirs.clone(),
                    });
                }
                let mut source = repo.as_ref().clone();
                source.clear_namespace();
                let mut reference = source
                    .find_reference(name.as_ref())
                    .or_raise(|| message("The local branch could not be found"))?;
                let commit = reference.peel_to_commit()?;
                let root_tree_id = commit.tree_id()?.detach();
                (gix_ref::Target::Symbolic(name), Some(commit.id), root_tree_id)
            }
            Head::Detached(commit_id) => {
                let root_tree_id = repo
                    .find_commit(commit_id)
                    .or_raise(|| message("The detached target is not an existing commit"))?
                    .tree_id()?
                    .detach();
                (gix_ref::Target::Object(commit_id), Some(commit_id), root_tree_id)
            }
            Head::Unborn(name) => {
                ensure!(
                    name.as_bstr().starts_with(b"refs/"),
                    validation("An unborn HEAD must point to a full reference beneath refs/")
                );
                let mut source = repo.as_ref().clone();
                source.clear_namespace();
                ensure!(
                    source.try_find_reference(name.as_ref())?.is_none(),
                    Error::ReferenceExists { name: name.clone() }
                );
                if name.category() == Some(gix_ref::Category::LocalBranch)
                    && let Some(worktree_dirs) = source.checked_out_branches_without_namespace()?.remove(&name)
                {
                    bail!(Error::CheckedOut { name, worktree_dirs });
                }
                (
                    gix_ref::Target::Symbolic(name),
                    None,
                    gix_hash::ObjectId::empty_tree(repo.object_hash()),
                )
            }
        };
        ensure!(!should_interrupt(), Error::Interrupted);

        let main_repo = repo
            .main_repo()
            .or_raise(|| message("Could not open a worktree repository"))?;
        let mut registered_destinations = main_repo.workdir().map(Path::to_owned).into_iter().collect::<Vec<_>>();
        // Read registered paths directly instead of using `worktrees_including_main()`, which can apply
        // `core.worktree` overrides and suppresses errors reading the registration's `gitdir` file.
        for worktree in repo.worktrees()? {
            registered_destinations.push(
                worktree
                    .base()
                    .or_raise(|| message("Failed to read or iterate worktree directories"))?,
            );
        }
        let context = gix_worktree::add::Context {
            common_dir: repo.common_dir(),
            git_dir: sparse_checkout_git_dir(&repo)?,
        };
        let options = gix_worktree::add::Options {
            relative_paths,
            shared_repository_permissions: repo.config.shared_repository_permissions,
        };
        let prepared = if preserve_contents {
            gix_worktree::add::prepare_in_place(destination, context, options)
        } else {
            gix_worktree::add::prepare(destination, context, options)
        }
        .or_raise(|| message("Could not prepare the linked worktree"))?;
        // `prepare()` already applied `gix_path::realpath()`, but that preserves component spelling.
        // Canonicalize the existing destination to also match Windows casing and short-name aliases.
        // The `realpath()` comparison below still handles registered paths whose directories are missing.
        let canonical_destination =
            std::fs::canonicalize(prepared.work_dir()).or_raise(|| message("Could not prepare the linked worktree"))?;
        for registered_destination in registered_destinations {
            let registered_destination = gix_path::realpath(registered_destination)
                .or_raise(|| message("Failed to resolve a registered worktree directory"))?;
            let same_destination = if registered_destination == prepared.work_dir() {
                true
            } else {
                match std::fs::canonicalize(&registered_destination) {
                    Ok(path) => path == canonical_destination,
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
                    Err(err) => {
                        bail!(err.and_raise(message("Failed to resolve a registered worktree directory")));
                    }
                }
            };
            if same_destination {
                bail!(Error::DestinationRegistered {
                    destination: destination.to_owned(),
                });
            }
        }
        if relative_paths {
            let mut config = repo
                .config_file_mut(repo.common_dir().join("config"))
                .or_raise(|| message("Could not enable relative worktrees in the shared configuration"))?;
            let version = Core::REPOSITORY_FORMAT_VERSION
                .try_into_repository_format_version(config.integer(Core::REPOSITORY_FORMAT_VERSION))
                .or_raise(|| message("Could not upgrade the repository format for relative worktrees"))?
                .unwrap_or_default();
            if version == FormatVersion::V0 {
                version.validate_upgrade_to_v1(&config)?;
                config
                    .set_raw_value(Core::REPOSITORY_FORMAT_VERSION, "1")
                    .or_raise(|| message("Could not set the repository format for relative worktrees"))?;
            }
            let enabled = Extensions::RELATIVE_WORKTREES
                .enrich_error(config.boolean(Extensions::RELATIVE_WORKTREES))?
                .unwrap_or_default();
            if version == FormatVersion::V0 || !enabled {
                config
                    .set_raw_value(Extensions::RELATIVE_WORKTREES, "true")
                    .or_raise(|| message("Could not set the repository format for relative worktrees"))?;
                config
                    .commit()
                    .or_raise(|| message("Could not enable relative worktrees in the shared configuration"))?;
            }
        }
        // Opening the repository requires HEAD. Preserve symbolic targets in this bootstrap file
        // so conditional configuration can see the branch before the real reference is created.
        let mut head_contents = Vec::new();
        match &head_target {
            gix_ref::Target::Object(_) => {
                repo.object_hash()
                    .null()
                    .write_hex_to(&mut head_contents)
                    .or_raise(|| message("Could not write the linked worktree HEAD"))?;
            }
            gix_ref::Target::Symbolic(name) => {
                head_contents.extend_from_slice(b"ref: ");
                head_contents.extend_from_slice(name.as_bstr());
            }
        }
        head_contents.push(b'\n');
        std::fs::write(prepared.git_dir().join("HEAD"), head_contents)
            .or_raise(|| message("Could not write the linked worktree HEAD"))?;

        if Extensions::WORKTREE_CONFIG
            .enrich_error(repo.config.resolved.boolean(Extensions::WORKTREE_CONFIG))
            .with_leniency(repo.config.lenient_config)?
            .unwrap_or_default()
        {
            copy_worktree_config(
                &repo.git_dir().join("config.worktree"),
                &prepared.git_dir().join("config.worktree"),
                repo.config.shared_repository_permissions,
            )?;
        }

        let options = repo.options.clone_for_linked_worktree().open_path_as_is(true);
        let mut repo = crate::ThreadSafeRepository::open_opts_inner(
            prepared.git_dir().to_owned(),
            options,
            Some((&repo, crate::open::RelatedRepositoryKind::LinkedWorktree)),
        )
        .or_raise(|| message("Could not open a worktree repository"))?
        .to_thread_local();
        repo.clear_namespace();
        if commit_id.is_some() {
            // The bootstrap HEAD is not a predecessor of the new worktree's initial reference.
            std::fs::remove_file(repo.git_dir().join("HEAD"))
                .or_raise(|| message("Could not remove the linked worktree's bootstrap HEAD"))?;
            repo.edit_reference(RefEdit::update(
                "HEAD".try_into().expect("valid reference name"),
                head_target,
                PreviousValue::MustNotExist,
                "",
            ))
            .or_raise(|| message("Could not initialize the linked worktree HEAD and its reflog"))?;
        } else {
            gix_fs::set_shared_repository_permissions(
                &repo.git_dir().join("HEAD"),
                repo.config.shared_repository_permissions,
            )
            .or_raise(|| message("Could not write the linked worktree HEAD"))?;
        }
        Ok(PrepareCheckout {
            repo,
            prepared,
            root_tree_id,
        })
    }
}

/// A registered linked worktree which owns rollback until persisted or successfully checked out.
///
/// Registration installs `.git`, HEAD, configuration and active sparse-checkout patterns, but no index or tracked files.
/// Drop performs best-effort rollback of checkout and private administration. Shared configuration
/// upgrades and attached branches are retained. Use [`Self::rollback()`] to observe cleanup errors.
#[must_use]
#[derive(Debug)]
pub struct PrepareCheckout {
    repo: crate::Repository,
    prepared: gix_worktree::add::PreparedWorktree,
    root_tree_id: gix_hash::ObjectId,
}

/// Access
impl PrepareCheckout {
    /// Access the repository with absolute paths before checking out or persisting its registration.
    pub fn repo(&self) -> &crate::Repository {
        &self.repo
    }
}

/// Lifecycle
impl PrepareCheckout {
    /// Complete registration without checkout and return the repository.
    ///
    /// The returned repository remains usable for object/reference access even if its checkout
    /// directory is later missing. Use [`crate::Worktree::checkout()`] for initial checkout.
    pub fn persist(self) -> Result<crate::Repository> {
        self.prepared
            .persist()
            .or_raise(|| message("Could not finish adding the linked worktree"))?;
        Ok(self.repo)
    }

    /// Explicitly undo registration, reporting checkout or administrative cleanup failures.
    pub fn rollback(self) -> Result<()> {
        self.prepared
            .rollback()
            .or_raise(|| message("Could not roll back the linked worktree"))
    }

    /// Consume this preparation, check out its selected tree, and complete registration.
    ///
    /// Before checking out files, this may create and remove a temporary symlink in the new worktree to probe
    /// symlink support; see [`crate::Repository::filesystem_options()`] for when this happens.
    ///
    /// `progress` reports files checked out and bytes written through the `checkout` and `writing`
    /// child progress items, respectively. Have `should_interrupt` return `true` to request cancellation;
    /// it is checked before and during checkout.
    ///
    /// Failure or cancellation rolls back its checkout and private administration. A destination
    /// which existed before preparation is left empty; parent directories are retained.
    pub fn checkout<P>(
        self,
        progress: P,
        should_interrupt: &(dyn Fn() -> bool + Sync),
    ) -> Result<(crate::Repository, gix_worktree_state::checkout::Outcome)>
    where
        P: NestedProgress,
        P::SubProgress: NestedProgress + 'static,
    {
        match checkout_tree(&self.repo, &self.root_tree_id, progress, should_interrupt, None) {
            Ok(outcome) => Ok((self.persist()?, outcome)),
            Err(err) => {
                if let Err(cleanup) = self.rollback() {
                    return Err(err.and_raise(cleanup));
                }
                Err(err)
            }
        }
    }
}

pub(crate) fn checkout_tree<P>(
    repo: &crate::Repository,
    root_tree_id: &gix_hash::oid,
    mut progress: P,
    should_interrupt: &(dyn Fn() -> bool + Sync),
    index_lock: Option<gix_lock::File>,
) -> Result<gix_worktree_state::checkout::Outcome>
where
    P: NestedProgress,
    P::SubProgress: NestedProgress + 'static,
{
    ensure!(!should_interrupt(), Error::Interrupted);
    let repo = repo.with_absolute_paths()?;
    let index_lock = match index_lock {
        Some(lock) => lock,
        None => gix_lock::File::acquire(
            repo.index_path(),
            gix_lock::acquire::Fail::Immediately,
            None,
            repo.config.shared_repository_permissions,
            Some(&gix_lock::acquire::resolve_symlink),
        )
        .or_raise(|| message("Could not lock the index for initial checkout"))?,
    };
    let work_dir = repo
        .workdir()
        .ok_or_raise(|| validation("A bare repository has no worktree to check out"))?;
    let mut index = repo
        .index_from_tree(root_tree_id)
        .or_raise(|| message("Could not create an index from the target tree"))?;
    let mut checkout_options = repo.checkout_options(gix_worktree::stack::state::attributes::Source::IdMapping)?;
    checkout_options.destination_is_initially_empty = true;
    if let Some(git_dir) = sparse_checkout_git_dir(&repo)?
        && let Some(patterns) = gix_worktree::sparse::read_patterns(git_dir).or_raise(|| {
            message!(
                "Could not read sparse-checkout patterns at {}",
                git_dir.join("info/sparse-checkout").display()
            )
        })?
    {
        let cone = Core::SPARSE_CHECKOUT_CONE
            .enrich_error(repo.config.resolved.boolean(Core::SPARSE_CHECKOUT_CONE))
            .with_leniency(repo.config.lenient_config)?
            .unwrap_or_default();
        gix_worktree::sparse::apply_patterns(
            &mut index,
            &patterns,
            &repo.git_dir().join("info/sparse-checkout"),
            cone,
            if checkout_options.fs.ignore_case {
                gix_ignore::glob::pattern::Case::Fold
            } else {
                gix_ignore::glob::pattern::Case::Sensitive
            },
        )?;
    }

    let mut files = progress.add_child("checkout");
    let mut bytes = progress.add_child("writing");
    files.init(Some(index.entries().len()), crate::progress::count("files"));
    bytes.init(None, crate::progress::bytes());
    let started = std::time::Instant::now();
    let outcome = gix_worktree_state::checkout(
        &mut index,
        work_dir,
        repo.objects
            .clone()
            .into_arc()
            .or_raise(|| message("Failed to reopen the object database for checkout"))?,
        &files,
        &bytes,
        should_interrupt,
        checkout_options,
    )?;
    files.show_throughput(started);
    bytes.show_throughput(started);
    ensure!(!should_interrupt(), Error::Interrupted);
    ensure!(
        outcome.errors.is_empty()
            && outcome.collisions.is_empty()
            && outcome.delayed_paths_unknown.is_empty()
            && outcome.delayed_paths_unprocessed.is_empty(),
        message!("Initial checkout was incomplete: {outcome:?}")
    );
    let mut index_writer = std::io::BufWriter::with_capacity(64 * 1024, index_lock);
    index.write_to(&mut index_writer, Default::default())?;
    index_writer
        .into_inner()
        .map_err(std::io::IntoInnerError::into_error)
        .or_raise(|| message("Could not flush the initial checkout index"))?
        .commit()
        .or_raise(|| message("Could not install the initial checkout index"))?;
    Ok(outcome)
}

/// Select the worktree's private Git directory when sparse checkout is enabled.
/// Invalid `core.sparseCheckout` configuration follows the repository's leniency setting.
fn sparse_checkout_git_dir(repo: &crate::Repository) -> Result<Option<&Path>> {
    let is_enabled = Core::SPARSE_CHECKOUT
        .enrich_error(repo.config.resolved.boolean(Core::SPARSE_CHECKOUT))
        .with_leniency(repo.config.lenient_config)?
        .unwrap_or_default();
    Ok(is_enabled.then_some(repo.git_dir()))
}

fn copy_worktree_config(
    source: &Path,
    destination: &Path,
    shared_repository_permissions: gix_fs::SharedPermissions,
) -> Result<()> {
    let mut config = match gix_config::File::from_path_no_includes(source.to_owned(), gix_config::Source::Worktree) {
        Ok(config) => config,
        Err(err) if err.is_not_found() => return Ok(()),
        Err(err) => {
            bail!(err.and_raise(message("Could not read the source worktree configuration")));
        }
    };
    if Core::BARE.enrich_error(config.boolean(Core::BARE))?.unwrap_or_default()
        && let Ok(mut values) = config.raw_values_mut(Core::BARE)
    {
        values.delete_all();
    }
    if let Ok(mut values) = config.raw_values_mut(Core::WORKTREE) {
        values.delete_all();
    }
    let mut destination_file =
        std::fs::File::create(destination).or_raise(|| message("Could not write the new worktree configuration"))?;
    config
        .write_to(&mut destination_file)
        .or_raise(|| message("Could not write the new worktree configuration"))?;
    gix_fs::set_shared_repository_permissions(destination, shared_repository_permissions)
        .or_raise(|| message("Could not write the new worktree configuration"))?;
    Ok(())
}
