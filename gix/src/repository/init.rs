use std::cell::RefCell;

use crate::Result;

impl crate::Repository {
    #[expect(clippy::too_many_arguments)]
    pub(crate) fn from_refs_and_objects(
        refs: crate::RefStore,
        mut objects: crate::OdbHandle,
        work_tree: Option<std::path::PathBuf>,
        index_path: std::path::PathBuf,
        common_dir: Option<std::path::PathBuf>,
        config: crate::config::Cache,
        linked_worktree_options: crate::open::Options,
        #[cfg(feature = "index")] index: crate::worktree::IndexStorage,
        shallow_commits: crate::shallow::CommitsStorage,
        #[cfg(feature = "attributes")] modules: crate::submodule::ModulesFileStorage,
    ) -> Self {
        objects.refresh = config.object_refresh_mode;
        setup_objects(&mut objects, &config);
        crate::Repository {
            bufs: Some(RefCell::new(Vec::with_capacity(4))),
            work_tree,
            index_path,
            common_dir,
            objects,
            refs,
            config,
            options: linked_worktree_options,
            #[cfg(feature = "index")]
            index,
            shallow_commits,
            #[cfg(feature = "attributes")]
            modules,
        }
    }

    /// Convert this instance into a [`ThreadSafeRepository`][crate::ThreadSafeRepository].
    ///
    /// The conversion preserves in-memory configuration and the current object-handle defaults
    /// while dropping thread-local caches, buffers, and object memory.
    pub fn into_sync(self) -> crate::ThreadSafeRepository {
        self.into()
    }

    /// Reopen this repository in place using the stored open options.
    /// Use this to forcefully refresh Git configuration, drop caches, and release system resources
    /// for opened object database resources (if this is the last instance to a repository).
    ///
    /// This discards in-memory-only configuration edits and any other transient repository state that is recreated
    /// during opening. A checkout inferred from a gitfile remains the fallback when no configuration
    /// selects a worktree. Reload does not follow a retargeted gitfile.
    ///
    /// # Notes on relative paths
    ///
    /// Relative environment overrides keep using the captured [`current_dir()`](Self::current_dir).
    /// When the [`git_dir`](Self::git_dir()) is relative and the current working dir changed,
    /// then a reload will be performed on the joined path of both to make it succeed, which makes
    /// the reloaded repository git-dir absolute.
    pub fn reload(&mut self) -> Result<&mut Self> {
        self.reload_with(|options| options)
    }

    /// Reopen this repository in place after applying `configure` to a copy of its stored open options.
    ///
    /// Reload reuses the stored trust level unless `configure` changes or clears it with
    /// [`with_trust()`][crate::open::Options::with_trust()] or
    /// [`with_enforced_trust()`][crate::open::Options::with_enforced_trust()].
    /// The original discovery method still determines whether `safe.bareRepository` applies.
    /// The modified options are stored for subsequent reloads. On failure, this handle remains unchanged.
    /// Like [`reload()`][Self::reload()], this discards transient state and refreshes configuration and caches.
    ///
    /// # Example
    ///
    /// ```no_run
    /// # let mut repo = gix::open(".")?;
    /// repo.reload_with(|options| options.cli_overrides(["core.abbrev=8"]))?;
    /// # Ok::<_, gix::Error>(())
    /// ```
    pub fn reload_with(
        &mut self,
        configure: impl FnOnce(crate::open::Options) -> crate::open::Options,
    ) -> Result<&mut Self> {
        let mut git_dir = self.git_dir().to_owned();
        let mut options = self.options.clone_with_trust();
        let current_dir = options.current_dir.take();
        let mut worktree = options.reload_worktree.take();
        if git_dir.is_relative() && std::env::current_dir().is_ok_and(|cwd| self.current_dir() != cwd) {
            git_dir = self.current_dir().join(git_dir);
        }
        if git_dir.is_absolute()
            && let Some(path) = worktree.as_deref().filter(|path| path.is_relative())
        {
            worktree = Some(self.current_dir().join(path).into());
        }
        let mut options = configure(options).open_path_as_is(true);
        options.discovered_directly = self.options.discovered_directly;
        options.reload_worktree = worktree;
        options.current_dir = current_dir;
        *self = crate::ThreadSafeRepository::open_opts(git_dir, options)?.to_thread_local();
        Ok(self)
    }
}

pub(crate) fn setup_objects(objects: &mut crate::OdbHandle, config: &crate::config::Cache) {
    objects.shared_repository_permissions = config.shared_repository_permissions;
    #[cfg(feature = "max-performance")]
    {
        match config.pack_cache_bytes {
            None => match config.static_pack_cache_limit_bytes {
                None => objects.set_pack_cache(|| Box::<gix_pack::cache::lru::StaticLinkedList<64>>::default()),
                Some(limit) => {
                    objects.set_pack_cache(move || Box::new(gix_pack::cache::lru::StaticLinkedList::<64>::new(limit)));
                }
            },
            Some(0) => objects.unset_pack_cache(),
            Some(bytes) => objects.set_pack_cache(move || -> Box<gix_odb::cache::PackCache> {
                Box::new(gix_pack::cache::lru::MemoryCappedHashmap::new(bytes))
            }),
        }
        if config.object_cache_bytes == 0 {
            objects.unset_object_cache();
        } else {
            let bytes = config.object_cache_bytes;
            objects.set_object_cache(move || Box::new(gix_pack::cache::object::MemoryCappedHashmap::new(bytes)));
        }
    }
}
