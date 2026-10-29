use std::{collections::BTreeMap, path::PathBuf};

use crate::error::{ErrorExt, ResultExt, bail, message};
use crate::{
    Result, Worktree,
    bstr::{BStr, ByteSlice},
    worktree,
};

/// Interact with individual worktrees and their information.
impl crate::Repository {
    /// Return all references checked out or reserved by bisect or rebase in the main and linked worktrees.
    ///
    /// Each key maps to the worktree directories in which it is checked out. Besides branch names,
    /// `HEAD` is recorded for every worktree with a readable head, and all symbolic references in
    /// the chain from `HEAD` to its referent are included. Bisect and rebase also reserve their original
    /// branch while `HEAD` is detached; rebases with `--update-refs` also reserve their intermediate branches.
    /// Bare repositories and worktrees whose `HEAD` itself cannot be read are ignored;
    /// invalid referents and malformed update-ref records are errors.
    ///
    /// The repository's current reference namespace is used for every inspected worktree.
    pub fn checked_out_branches(&self) -> Result<BTreeMap<gix_ref::FullName, Vec<PathBuf>>> {
        self.checked_out_branches_inner(self.namespace())
    }

    /// Like [`checked_out_branches()`][Self::checked_out_branches()], but ignore the repository's reference namespace.
    ///
    /// Resolve each worktree's `HEAD` and its referents in the default namespace.
    /// Use this for worktree creation, which ignores reference namespaces like `git worktree add`.
    #[cfg(feature = "worktree-mutation")]
    pub(crate) fn checked_out_branches_without_namespace(&self) -> Result<BTreeMap<gix_ref::FullName, Vec<PathBuf>>> {
        self.checked_out_branches_inner(None)
    }

    fn checked_out_branches_inner(
        &self,
        namespace: Option<&gix_ref::Namespace>,
    ) -> Result<BTreeMap<gix_ref::FullName, Vec<PathBuf>>> {
        let mut map = BTreeMap::new();
        for repo in self
            .worktrees_including_main()
            .or_raise(|| message("Failed to read or iterate worktree directories"))?
        {
            let mut repo = repo.or_raise(|| message("Could not open a worktree repository"))?;
            repo.refs.namespace = namespace.cloned();
            if repo.workdir().is_some() && repo.find_reference("HEAD").is_ok() {
                insert_head(Some(repo.head()?), &mut map)?;
            }
        }
        Ok(map)
    }

    /// Return a list of all **linked** worktrees sorted by private git dir path as a lightweight proxy.
    ///
    /// This means the number is `0` even if there is the main worktree, as it is not counted as linked worktree.
    /// This also means it will be `1` if there is one linked worktree next to the main worktree.
    /// It's worth noting that a *bare* repository may have one or more linked worktrees, but has no *main* worktree,
    /// which is the reason why the *possibly* available main worktree isn't listed here.
    ///
    /// Use [`worktrees_including_main()`][Self::worktrees_including_main()] to open the main and linked repositories.
    ///
    /// Note that these need additional processing to become usable, but provide a first glimpse a typical worktree information.
    pub fn worktrees(&self) -> Result<Vec<worktree::Proxy<'_>>> {
        let mut res = Vec::new();
        let iter = match std::fs::read_dir(self.current_dir().join(self.common_dir()).join("worktrees")) {
            Ok(iter) => iter,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(res),
            Err(err) => bail!(err),
        };
        for entry in iter {
            let entry = entry.or_error()?;
            let worktree_git_dir = entry.path();
            res.extend(worktree::Proxy::new_if_gitdir_file_exists(self, worktree_git_dir));
        }
        res.sort_by(|a, b| a.git_dir.cmp(&b.git_dir));
        Ok(res)
    }

    /// Return an iterator over the main repository, then each linked worktree repository in private Git directory order.
    ///
    /// Each repository is yielded once, regardless of which worktree this method is called from. The main repository
    /// is included even if it is bare, matching `git worktree list`.
    ///
    /// Linked worktrees are listed immediately and opened during iteration. Opening errors are yielded
    /// per entry. All returned repositories have absolute paths. Missing or inaccessible checkout directories are
    /// allowed, as with
    /// [`Proxy::into_repo_with_possibly_inaccessible_worktree()`][worktree::Proxy::into_repo_with_possibly_inaccessible_worktree()].
    pub fn worktrees_including_main(&self) -> Result<impl Iterator<Item = Result<crate::Repository>> + '_> {
        Ok(std::iter::once_with(|| self.main_repo()).chain(
            self.worktrees()?
                .into_iter()
                .map(worktree::Proxy::into_repo_with_possibly_inaccessible_worktree),
        ))
    }

    /// Return the main checkout (if any) and the registered paths of all linked checkouts.
    /// Unlike `worktrees_including_main()`, this neither applies linked worktree configuration
    /// overrides nor discards errors reading a linked checkout's registered path.
    #[cfg(any(feature = "dirwalk", feature = "worktree-mutation"))]
    pub(crate) fn checkout_paths_including_main(&self) -> Result<Vec<PathBuf>> {
        let main = if self.kind() == crate::repository::Kind::LinkedWorkTree {
            self.main_repo()
                .or_raise(|| message("Could not open the main repository"))?
                .workdir()
                .map(ToOwned::to_owned)
        } else {
            self.workdir().map(|path| self.current_dir().join(path))
        };
        let mut paths: Vec<_> = main.into_iter().collect();
        for proxy in self.worktrees()? {
            paths.push(proxy.base().or_raise(|| {
                gix_error::message!("Could not determine the linked worktree for {:?}", proxy.git_dir())
            })?);
        }
        Ok(paths)
    }

    /// Return the worktree that [is identified](Worktree::id) by the given `id`, if it exists at
    /// `.git/worktrees/<id>` and its `gitdir` file exists.
    /// Return `Ok(None)` otherwise, or an error if `id` cannot be represented as a native path.
    pub fn worktree_proxy_by_id<'a>(&self, id: impl Into<&'a BStr>) -> Result<Option<worktree::Proxy<'_>>> {
        Ok(worktree::Proxy::new_if_gitdir_file_exists(
            self,
            self.common_dir()
                .join("worktrees")
                .join(gix_path::from_bstr(id.into())?),
        ))
    }

    /// Return the *repository* owning the main worktree, typically from a linked worktree.
    ///
    /// If this repository isn't a linked worktree and thus already "main", return a [clone](Clone::clone)
    /// of this in-memory repository handle. The main repository may be bare.
    ///
    /// The returned repository has absolute paths, leaving this handle unchanged. A cloned handle is anchored with
    /// [`make_paths_absolute()`][Self::make_paths_absolute()].
    pub fn main_repo(&self) -> Result<crate::Repository> {
        if self.kind() == crate::repository::Kind::LinkedWorkTree {
            let options = self.options.clone_for_linked_worktree().open_path_as_is(true);
            crate::ThreadSafeRepository::open_opts_inner(
                self.current_dir().join(self.common_dir()),
                options,
                Some((self, crate::open::RelatedRepositoryKind::MainRepository)),
            )
            .map(Into::into)
        } else {
            let mut repo = self.clone();
            repo.make_paths_absolute()?;
            Ok(repo)
        }
    }

    /// Rename this checkout or bare repository to `destination` and update its worktree links.
    /// Moving a linked checkout leaves its private Git directory and the other checkouts in place.
    /// Return the repository reopened at its new location with the original open options and trust
    /// policy, ignoring repository-local environment overrides that may still name the old location.
    /// If reopening fails, the repository has already moved and remains at `destination`.
    ///
    /// Relative destinations are resolved against [`current_dir()`](Self::current_dir). The parent must exist
    /// on the same filesystem, outside the source, and the destination must not exist, even as a dangling symlink.
    /// A move cannot carry another linked checkout along with it. Separate Git directories, locked
    /// linked checkouts and linked checkouts with initialized submodules are not supported.
    ///
    /// Link updates and the rename are not atomic. Avoid concurrent changes to the repository and destination.
    #[cfg(feature = "worktree-mutation")]
    pub fn relocate(mut self, destination: impl AsRef<std::path::Path>) -> Result<Self> {
        use std::{fs, io, path::Path};

        use crate::error::{OptionExt, validation};
        use crate::repository::Kind;

        let resolve = |path: &Path| {
            self.current_dir()
                .join(path)
                .canonicalize()
                .or_raise(|| message!("Could not resolve '{}'", path.display()))
        };
        let common_dir = resolve(self.common_dir())?;
        let source = match (self.kind(), self.workdir()) {
            (Kind::LinkedWorkTree, Some(workdir)) => {
                let source = resolve(workdir)?;
                if common_dir.starts_with(&source)
                    || resolve(self.git_dir())?.parent() != Some(&common_dir.join("worktrees"))
                {
                    bail!(validation("Expected a linked checkout registered outside its worktree"));
                }
                if crate::worktree::remove::has_populated_submodule(&self)? {
                    bail!(validation(
                        "Cannot relocate a linked worktree with initialized submodules"
                    ));
                }
                source
            }
            (Kind::Common, Some(workdir)) => {
                let source = resolve(workdir)?;
                if source.join(".git") != common_dir {
                    bail!(validation("Cannot relocate a checkout with a separate Git directory"));
                }
                source
            }
            (Kind::Common, None) if self.is_bare() => common_dir.clone(),
            _ => bail!(validation("Expected a main or linked checkout or a bare repository")),
        };
        let destination = destination.as_ref();
        let (parent, name) = destination
            .parent()
            .zip(destination.file_name())
            .ok_or_raise(|| validation("The relocation destination must name a directory"))?;
        let parent = resolve(parent)?;
        if !parent.is_dir() || parent.starts_with(&source) {
            bail!(validation(
                "The destination parent must be a directory outside the repository"
            ));
        }
        let destination = parent.join(name);
        match fs::symlink_metadata(&destination) {
            Ok(_) => bail!(validation("Relocation destination already exists").with("path", destination.as_path())),
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err.and_raise(message!("Could not inspect '{}'", destination.display()))),
        }

        let permissions = self.config.shared_repository_permissions;
        let reopen_at = if self.workdir().is_some() {
            destination.join(".git")
        } else {
            destination.clone()
        };
        let mut options = std::mem::take(&mut self.options)
            .without_repository_environment_overrides()
            .open_path_as_is(true);
        options.reload_worktree = None;
        drop(self);
        gix_worktree::relocate(
            &source,
            &destination,
            |from, to| {
                fs::rename(from, to)
                    .or_raise(|| message!("Could not rename '{}' to '{}'", from.display(), to.display()))
            },
            &common_dir,
            permissions,
        )?;
        options.open(reopen_at).or_raise(|| {
            message!(
                "Repository moved to '{}' but could not be reopened",
                destination.display()
            )
        })
    }

    /// Return the currently set worktree if there is one, acting as platform providing a validated worktree base path.
    ///
    /// Note that this would be `None` if this repository is `bare` and the parent [`Repository`](crate::Repository)
    /// was instantiated without registered worktree in the current working dir, even if no `.git` file or directory exists.
    /// It's merely based on configuration, see [Worktree::dot_git_exists()] for a way to perform more validation.
    pub fn worktree(&self) -> Option<Worktree<'_>> {
        self.workdir().map(|path| Worktree { parent: self, path })
    }

    /// Return true if this repository is bare, or in absence of a known configuration value, if it has no work tree.
    ///
    /// This is not to be confused with the [`worktree()`](crate::Repository::worktree()) method, which may exist if this instance
    /// was opened in a worktree that was created separately.
    pub fn is_bare(&self) -> bool {
        self.config.is_bare.unwrap_or_else(|| self.workdir().is_none())
    }

    /// If `id` points to a tree, produce a stream that yields one worktree entry after the other. The index of the tree at `id`
    /// is returned as well as it is an intermediate byproduct that might be useful to callers.
    ///
    /// The entries will look exactly like they would if one would check them out, with filters applied.
    /// The `export-ignore` attribute is used to skip blobs or directories to which it applies.
    /// Like `git archive`, resolve a relative `core.attributesFile` against the worktree root when started
    /// inside it, or against the repository's [captured current directory][Self::current_dir()] otherwise.
    #[cfg(feature = "worktree-stream")]
    pub fn worktree_stream(
        &self,
        id: impl Into<gix_hash::ObjectId>,
    ) -> Result<(gix_worktree_stream::Stream, gix_index::File)> {
        use gix_odb::HeaderExt;
        let id = id.into();
        let header = self.objects.header(id)?;
        if !header.kind().is_tree() {
            bail!(gix_error::validation(format!(
                "Needed {id} to be a tree to turn into a workspace stream, got {}",
                header.kind()
            )));
        }

        // TODO(perf): potential performance improvements could be to use the index at `HEAD` if possible (`index_from_head_tree…()`)
        // TODO(perf): when loading a non-HEAD tree, we effectively traverse the tree twice. This is usually fast though, and sharing
        //             an object cache between the copies of the ODB handles isn't trivial and needs a lock.
        let index = self.index_from_tree(&id)?;
        let attributes_base = if self.prefix()?.is_some() {
            self.pattern_file_base()
        } else {
            self.current_dir().to_owned()
        };
        let mut cache = self
            .attributes_only_with_base(
                &index,
                gix_worktree::stack::state::attributes::Source::IdMapping,
                self.workdir().unwrap_or(self.git_dir()),
                &attributes_base,
            )?
            .detach();
        let pipeline = gix_filter::Pipeline::new(
            self.command_context()?,
            self.object_hash(),
            crate::filter::Pipeline::options(self)?,
        );
        let objects = self.objects.clone().into_arc().expect("TBD error handling");
        let stream = gix_worktree_stream::from_tree(
            id,
            objects.clone(),
            pipeline,
            move |path, mode, attrs| -> std::io::Result<()> {
                let entry = cache.at_entry(path, Some(mode.into()), &objects)?;
                entry.matching_attributes(attrs);
                Ok(())
            },
        );
        Ok((stream, index))
    }

    /// Produce an archive from the `stream` and write it to `out` according to `options`.
    /// Use `blob` to provide progress for each entry written to `out`, and note that it should already be initialized to the amount
    /// of expected entries, with `should_interrupt` being queried between each entry to abort if needed, and on each write to `out`.
    ///
    /// ### Performance
    ///
    /// Be sure that `out` is able to handle a lot of write calls. Otherwise wrap it in a [`BufWriter`][std::io::BufWriter].
    ///
    /// ### Additional progress and fine-grained interrupt handling
    ///
    /// For additional progress reporting, wrap `out` into a writer that counts throughput on each write.
    /// This can also be used to react to interrupts on each write, instead of only for each entry.
    #[cfg(feature = "worktree-archive")]
    pub fn worktree_archive(
        &self,
        mut stream: gix_worktree_stream::Stream,
        out: impl std::io::Write + std::io::Seek,
        blobs: impl gix_utils::progress::Count,
        should_interrupt: &dyn Fn() -> bool,
        options: gix_archive::Options,
    ) -> Result<()> {
        let mut out = gix_utils::interrupt::Write {
            inner: out,
            should_interrupt,
        };
        if options.format == gix_archive::Format::InternalTransientNonPersistable {
            std::io::copy(&mut stream.into_read(), &mut out).or_raise(|| message("Could not copy stream"))?;
            return Ok(());
        }
        gix_archive::write_stream_seek(
            &mut stream,
            |stream| {
                if should_interrupt() {
                    bail!(gix_error::cancelled("Cancelled by user"));
                }
                let res = stream.next_entry();
                blobs.inc();
                res
            },
            out,
            options,
        )?;
        Ok(())
    }
}

/// Record the worktree directory under `HEAD`, its symbolic referents, and branches reserved by bisect or rebase.
///
/// Do nothing if `head` is absent or its repository has no worktree. A missing final referent
/// ends an unborn chain; other reference errors and unreadable operation branch files fail.
fn insert_head(head: Option<crate::Head<'_>>, out: &mut BTreeMap<gix_ref::FullName, Vec<PathBuf>>) -> Result {
    let Some((head, workdir)) = head.and_then(|head| head.repo.workdir().map(|workdir| (head, workdir))) else {
        return Ok(());
    };
    out.entry("HEAD".try_into().expect("valid reference name"))
        .or_default()
        .push(workdir.to_owned());
    let repo = head.repo;
    let mut reference = repo.find_reference("HEAD")?;
    while let gix_ref::TargetRef::Symbolic(name) = reference.target() {
        out.entry(name.to_owned()).or_default().push(workdir.to_owned());
        let Some(next) = repo
            .try_find_reference(name)
            .or_raise(|| message("Failed to follow a symbolic reference"))?
        else {
            break;
        };
        reference = next;
    }

    let git_dir = repo.git_dir();
    let rebase = if git_dir.join("rebase-apply").is_dir() {
        // `git am` uses the same directory but doesn't reserve a branch for rebase.
        (!git_dir.join("rebase-apply/applying").is_file()).then_some("rebase-apply/head-name")
    } else {
        git_dir
            .join("rebase-merge")
            .is_dir()
            .then_some("rebase-merge/head-name")
    };
    let bisect = git_dir.join("BISECT_LOG").is_file().then_some("BISECT_START");
    for path in rebase.into_iter().chain(bisect) {
        let contents = match std::fs::read(git_dir.join(path)) {
            Ok(contents) => contents,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => {
                return Err(err.and_raise(message!(
                    "Failed to read worktree operation state at {:?}",
                    git_dir.join(path)
                )));
            }
        };
        let name = contents.trim_end_with(|c| c == '\n');
        let name = if name.starts_with(b"refs/heads/") {
            name.to_owned()
        } else {
            // An operation started from detached HEAD doesn't reserve a branch.
            if name.is_empty() || name == b"detached HEAD" || gix_hash::ObjectId::from_hex(name).is_ok() {
                continue;
            }
            [b"refs/heads/".as_slice(), name].concat()
        };
        let Ok(name) = gix_ref::FullName::try_from(name.as_bstr()) else {
            continue;
        };
        let workdirs = out.entry(name).or_default();
        if !workdirs.iter().any(|path| path == workdir) {
            workdirs.push(workdir.to_owned());
        }
    }
    let path = git_dir.join("rebase-merge/update-refs");
    let contents = match std::fs::read(&path) {
        Ok(contents) => contents,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err.and_raise(message!("Failed to read rebase reservations at {path:?}"))),
    };
    let mut lines = contents.lines();
    while let Some(name) = lines.next() {
        let name = gix_ref::FullName::try_from(name.as_bstr())
            .or_raise(|| message!("Invalid reserved reference in {path:?}"))?;
        // Each sequencer record has a reference followed by its before and after object IDs.
        for _ in 0..2 {
            let hex = lines
                .next()
                .ok_or_else(|| message!("Incomplete rebase reservation in {path:?}").raise())?;
            let object_id = gix_hash::ObjectId::from_hex(hex)
                .or_raise(|| message!("Invalid rebase reservation object ID in {path:?}"))?;
            if object_id.kind() != repo.object_hash() {
                bail!(message!("Unexpected object hash in rebase reservations at {path:?}"));
            }
        }
        let workdirs = out.entry(name).or_default();
        if !workdirs.iter().any(|path| path == workdir) {
            workdirs.push(workdir.to_owned());
        }
    }
    Ok(())
}
