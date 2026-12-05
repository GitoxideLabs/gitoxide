use crate::error::{ResultExt, message};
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
    /// Note that dirwalks for the purpose of deletion will be initialized with the worktrees of this repository
    /// if they fall into the working directory of this repository as well to mark them as `tracked`. That way
    /// it's hard to accidentally flag them for deletion.
    /// This is intentionally not the case when deletion is not intended so they look like
    /// untracked repositories instead.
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
        self.dirwalk_inner(
            index,
            || {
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
            },
            options,
            delegate,
        )
    }

    fn dirwalk_inner<'repo>(
        &'repo self,
        index: &gix_index::State,
        make_pathspec: impl FnOnce() -> Result<Pathspec<'repo>>,
        options: dirwalk::Options,
        delegate: &mut dyn gix_dir::walk::Delegate,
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

        let git_dir_realpath =
            crate::path::realpath_opts(self.git_dir(), self.current_dir(), crate::path::realpath::MAX_SYMLINKS)?;
        let fs_caps = self.config.fs_capabilities(None)?;
        let accelerate_lookup = fs_caps.ignore_case.then(|| index.prepare_icase_backing());
        let mut opts = gix_dir::walk::Options::from(options);
        let worktree_relative_worktree_dirs_storage;
        if let Some(workdir) = self.workdir().filter(|_| opts.for_deletion.is_some()) {
            let linked_worktrees = self
                .worktrees()
                .or_raise(|| message("Could not list worktrees to assure they are no candidates for deletion"))?;
            if !linked_worktrees.is_empty() {
                let real_workdir = gix_path::realpath_opts(
                    workdir,
                    self.options.current_dir_or_empty(),
                    gix_path::realpath::MAX_SYMLINKS,
                )?;
                worktree_relative_worktree_dirs_storage = linked_worktrees
                    .into_iter()
                    .filter_map(|proxy| proxy.base().ok())
                    .filter_map(|base| base.strip_prefix(&real_workdir).map(ToOwned::to_owned).ok())
                    .map(|rela_path| {
                        Ok(gix_path::to_unix_separators_on_windows(gix_path::into_bstr(rela_path)?).into_owned())
                    })
                    .collect::<Result<_>>()?;
                opts.worktree_relative_worktree_dirs = Some(&worktree_relative_worktree_dirs_storage);
            }
        }
        let (outcome, traversal_root) = gix_dir::walk(
            workdir,
            gix_dir::walk::Context {
                git_dir_realpath: git_dir_realpath.as_ref(),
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
            },
            opts,
            delegate,
        )?;

        Ok(dirwalk::Outcome {
            dirwalk: outcome,
            traversal_root,
            excludes,
            pathspec,
        })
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
