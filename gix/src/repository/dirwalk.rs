use std::{collections::BTreeSet, io, path::Path};

use gix_dir::walk::DeletionRoots;

use crate::error::{ErrorExt, ResultExt, message};
use crate::{
    Error, Pathspec, Repository, Result,
    bstr::{BStr, BString},
    dirwalk,
    worktree::IndexPersistedOrInMemory,
};

impl Repository {
    /// Return default options suitable for performing a directory walk on this repository.
    ///
    /// Used in conjunction with [`dirwalk()`](Self::dirwalk())
    pub fn dirwalk_options(&self) -> Result<dirwalk::Options> {
        Ok(dirwalk::Options::from_fs_caps(self.config.fs_capabilities(None)?))
    }

    /// Perform a directory walk configured with `options` under control of the `delegate`. Use `patterns` to
    /// further filter entries. If the delegate's [`should_interrupt()`](gix_dir::walk::Delegate::should_interrupt)
    /// returns `true`, the walk stops with a cancellation error.
    ///
    /// The `index` is used to determine if entries are tracked, and for excludes and attributes
    /// lookup. Note that items will only count as tracked if they have the [`gix_index::entry::Flags::UPTODATE`]
    /// flag set.
    ///
    /// Walks for deletion mark other checkouts of this repository that are nested within the walk's worktree
    /// as `tracked` so they are not offered for removal. The active index and its lock are also protected
    /// if they are within the worktree. Ordinary walks do not give these paths special treatment.
    /// Deletion walks treat Windows directory junctions within the worktree as symbolic links.
    ///
    /// See [`gix_dir::walk::delegate::Collect`] for a delegate that collects all seen entries.
    pub fn dirwalk(
        &self,
        index: &gix_index::State,
        patterns: impl IntoIterator<Item = impl AsRef<BStr>>,
        options: dirwalk::Options,
        delegate: &mut dyn gix_dir::walk::Delegate,
    ) -> Result<dirwalk::Outcome<'_>> {
        self.dirwalk_inner(
            index,
            || {
                self.pathspec(
                    patterns,
                    index,
                    crate::worktree::stack::state::attributes::Source::WorktreeThenIdMapping,
                    crate::pathspec::Options {
                        empty_patterns_match_prefix: options.empty_patterns_match_prefix,
                        inherit_ignore_case: true,
                    },
                )
            },
            options,
            delegate,
            None,
        )
    }

    /// Like [`Self::dirwalk()`], but use an already prepared pathspec search for traversal.
    /// The caller is responsible for normalizing the search relative to this repository and choosing
    /// its matching scope. Attribute requirements use the same sources as in [`Self::dirwalk()`].
    pub fn dirwalk_with_search(
        &self,
        index: &gix_index::State,
        search: gix_pathspec::Search,
        options: dirwalk::Options,
        delegate: &mut dyn gix_dir::walk::Delegate,
    ) -> Result<dirwalk::Outcome<'_>> {
        self.dirwalk_inner(index, || self.dirwalk_pathspec(index, search), options, delegate, None)
    }

    pub(crate) fn dirwalk_pathspec(
        &self,
        index: &gix_index::State,
        search: gix_pathspec::Search,
    ) -> Result<Pathspec<'_>> {
        let stack = search
            .patterns()
            .any(|pattern| !pattern.attributes.is_empty())
            .then(|| {
                self.attributes_only(
                    index,
                    crate::worktree::stack::state::attributes::Source::WorktreeThenIdMapping,
                )
                .map(crate::AttributeStack::detach)
            })
            .transpose()?;
        Ok(Pathspec {
            search,
            stack,
            repo: self,
        })
    }

    pub(crate) fn dirwalk_inner<'repo>(
        &'repo self,
        index: &gix_index::State,
        make_pathspec: impl FnOnce() -> Result<Pathspec<'repo>>,
        options: dirwalk::Options,
        delegate: &mut dyn gix_dir::walk::Delegate,
        prepared: Option<&DeletionRoots<'_>>,
    ) -> Result<dirwalk::Outcome<'repo>> {
        let _span = gix_trace::coarse!("gix::dirwalk");
        let workdir = self
            .workdir()
            .ok_or_else(|| Error::from_error(message("A working tree is required to perform a directory walk")))?;
        let mut excludes = self.excludes(
            index,
            None,
            crate::worktree::stack::state::ignore::Source::WorktreeThenIdMappingIfNotSkipped,
        )?;
        let mut pathspec = make_pathspec()?;
        let fs_caps = self.config.fs_capabilities(None)?;
        let accelerate_lookup = fs_caps
            .ignore_case
            .then(|| index.prepare_icase_backing(gix_index::accelerate::Mode::Lazy));
        let mut opts = gix_dir::walk::Options::from(options);
        opts.preserve_pathspec_exclusions = pathspec.search.matches_exclusions_as_results();
        let mut protected_worktrees = BTreeSet::new();
        let protected_paths;
        let resolved;
        let standalone;
        let (git_dir_realpath, roots) = match prepared {
            Some(roots) => (roots.git_dir_realpath(), Some(roots)),
            None => {
                resolved = self.realpath_options().resolve(self.git_dir())?;
                standalone = opts
                    .for_deletion
                    .map(|_| DeletionRoots::new(workdir, &resolved))
                    .transpose()?;
                (resolved.as_path(), standalone.as_ref())
            }
        };
        if let Some(roots) = roots {
            let checkouts = self
                .checkout_paths_including_main()
                .or_raise(|| message("Could not list checkouts to protect them from deletion"))?;
            for checkout in checkouts {
                if checkout == workdir {
                    continue;
                }
                let real_checkout = match gix_path::canonicalize(&checkout) {
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
                    result => {
                        result.or_raise(|| gix_error::message!("Could not resolve the worktree at {checkout:?}"))?
                    }
                };
                add_protected_path(
                    &mut protected_worktrees,
                    roots.worktree(),
                    &real_checkout,
                    opts.precompose_unicode,
                )?;
            }
            opts.worktree_relative_worktree_dirs = (!protected_worktrees.is_empty()).then_some(&protected_worktrees);
            protected_paths = self.protected_index_paths(roots, opts.precompose_unicode)?;
            opts.protected_paths = (!protected_paths.is_empty()).then_some(&protected_paths);
        }
        let ctx = gix_dir::walk::Context {
            git_dir_realpath,
            current_dir: self.current_dir(),
            index,
            ignore_case_index_lookup: accelerate_lookup.as_ref(),
            pathspec: &mut pathspec.search,
            pathspec_attributes: &mut |relative_path, _, is_dir, out| {
                let stack = pathspec
                    .stack
                    .as_mut()
                    .expect("can only be called if attributes are used in patterns");
                stack.collect_attributes(relative_path, is_dir, &self.objects, out)
            },
            excludes: Some(&mut excludes.inner),
            objects: &self.objects,
            explicit_traversal_root: (!options.empty_patterns_match_prefix).then_some(workdir),
            cached_listing: None,
        };
        let (outcome, traversal_root) = match roots {
            Some(roots) => roots.walk(ctx, opts, delegate),
            None => gix_dir::walk(workdir, ctx, opts, delegate),
        }?;

        Ok(dirwalk::Outcome {
            dirwalk: outcome,
            traversal_root,
            excludes,
            pathspec,
        })
    }

    fn protected_index_paths(&self, roots: &DeletionRoots<'_>, precompose_unicode: bool) -> Result<BTreeSet<BString>> {
        let index = self.index_path();
        // `gix_index::File::write()` can lock and replace the configured symlink, while `Repository::discard()`
        // locks and updates its target. Preserve both lockfiles during cleanup even though these writers
        // don't contend for the same lock when the index is a symlink.
        let lock = gix_lock::acquire::lock_path(&index);
        let resource = gix_lock::acquire::resolve_symlink(&index);
        let target_lock = (resource != index).then(|| gix_lock::acquire::lock_path(&resource));
        let mut paths = BTreeSet::new();
        let mut protect = |path: &Path| {
            // Deletion walks already protect the Git directory and everything in it.
            if roots.git_dir().is_some_and(|git_dir| path.starts_with(git_dir)) {
                return Ok(());
            }
            add_protected_path(&mut paths, roots.worktree(), path, precompose_unicode)
        };
        for path in [&index, &lock].into_iter().chain(target_lock.as_ref()) {
            let real_path = match gix_path::canonicalize(path) {
                Ok(path) => path,
                Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
                Err(err) => return Err(err.and_raise(gix_error::message!("Could not resolve index path {path:?}"))),
            };
            protect(&real_path)?;
            // Removing a link in the configured path would make the index inaccessible even if its target remains.
            let mut visit = |link: &Path| {
                let parent = link.parent().expect("a symlink has a parent directory");
                let parent = gix_path::canonicalize(parent)
                    .or_raise(|| gix_error::message!("Could not resolve the parent of index path symlink {link:?}"))?;
                let link = parent.join(link.file_name().expect("a symlink has a name"));
                protect(&link)
            };
            gix_path::realpath::Options::default()
                .with_symlink_visitor(&mut visit)
                .resolve(path)?;
        }
        Ok(paths)
    }

    /// Create an iterator over a running traversal, which stops if the iterator is dropped.
    /// The walk stops with a cancellation error when `should_interrupt` returns `true`.
    /// Pass `|| false` to run without caller cancellation.
    /// With `parallel`, the predicate runs in the background worker, whose panics are returned as iteration errors.
    pub fn dirwalk_iter(
        &self,
        index: impl Into<IndexPersistedOrInMemory>,
        patterns: impl IntoIterator<Item = impl Into<BString>>,
        #[cfg(feature = "parallel")] should_interrupt: impl Fn() -> bool + Send + 'static,
        #[cfg(not(feature = "parallel"))] should_interrupt: impl Fn() -> bool,
        options: dirwalk::Options,
    ) -> Result<dirwalk::Iter> {
        dirwalk::Iter::new(
            self,
            index.into(),
            patterns.into_iter().map(Into::into).collect(),
            should_interrupt,
            options,
        )
    }
}

fn add_protected_path(
    paths: &mut BTreeSet<BString>,
    workdir: &gix_path::Canonical,
    path: &Path,
    precompose_unicode: bool,
) -> Result<()> {
    if let Ok(relative) = path.strip_prefix(workdir)
        && !relative.as_os_str().is_empty()
    {
        let relative = if precompose_unicode {
            gix_utils::str::precompose_path(relative.into())
        } else {
            relative.into()
        };
        paths.insert(gix_path::to_unix_separators_on_windows(gix_path::into_bstr(relative)?).into_owned());
    }
    Ok(())
}
