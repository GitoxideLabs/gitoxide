use crate::status::{Platform, Submodule, UntrackedFiles, index_worktree, tree_index};

/// Builder
#[cfg_attr(feature = "parallel", expect(clippy::elidable_lifetime_names))]
impl<'repo, Progress> Platform<'repo, Progress>
where
    Progress: gix_utils::progress::Progress,
{
    /// Call `cb` if directory walk options are present, even when untracked files are currently disabled.
    /// The directory walk is used to find untracked files or ignored files.
    ///
    /// `cb` will be able to run builder-methods on the passed dirwalk options.
    /// See [`index_worktree::Options::dirwalk_options`] for how deletion mode is used.
    pub fn dirwalk_options(mut self, cb: impl FnOnce(crate::dirwalk::Options) -> crate::dirwalk::Options) -> Self {
        if let Some(opts) = self.index_worktree_options.dirwalk_options.take() {
            self.index_worktree_options.dirwalk_options = Some(cb(opts));
        }
        self
    }
    /// Like [dirwalk_options()](Self::dirwalk_options), but taking a mutable instance instead.
    pub fn dirwalk_options_mut(&mut self, cb: impl FnOnce(&mut crate::dirwalk::Options)) -> &mut Self {
        if let Some(opts) = self.index_worktree_options.dirwalk_options.as_mut() {
            cb(opts);
        }
        self
    }
    /// A simple way to explicitly set the desired way of listing `untracked_files`, overriding any value
    /// set by the git configuration.
    ///
    /// The last call wins. [`None`](UntrackedFiles::None) skips the walk without discarding its options.
    /// If [`Self::index_worktree_options_mut()`] removed the options, this method cannot restore them.
    pub fn untracked_files(mut self, untracked_files: UntrackedFiles) -> Self {
        self.skip_dirwalk = untracked_files == UntrackedFiles::None;
        let mode = match untracked_files {
            UntrackedFiles::None => return self,
            UntrackedFiles::Collapsed => gix_dir::walk::EmissionMode::CollapseDirectory,
            UntrackedFiles::Files => gix_dir::walk::EmissionMode::Matching,
        };
        self.dirwalk_options(|opts| opts.emit_untracked(mode))
    }

    pub(super) fn finalize_dirwalk(&mut self) {
        if self.skip_dirwalk {
            self.index_worktree_options.dirwalk_options = None;
        }
    }

    /// Set the predicate that requests cancellation by returning `true`.
    ///
    /// Keep returning `true` until the scan stops. See [`Iter`](super::Iter) for details.
    pub fn should_interrupt(
        mut self,
        #[cfg(feature = "parallel")] should_interrupt: impl Fn() -> bool + Send + Sync + 'static,
        #[cfg(not(feature = "parallel"))] should_interrupt: impl Fn() -> bool + Sync + 'repo,
    ) -> Self {
        #[cfg(feature = "parallel")]
        let should_interrupt = std::sync::Arc::new(should_interrupt);
        #[cfg(not(feature = "parallel"))]
        let should_interrupt = Box::new(should_interrupt);
        self.should_interrupt = Some(should_interrupt);
        self
    }

    /// Configure how the `submodule_status` is obtained when looking at submodules that are still mentioned in the index.
    // If `None` is given, no submodule status check is performed.
    pub fn index_worktree_submodules(mut self, submodules: impl Into<Option<Submodule>>) -> Self {
        let submodules = submodules.into();
        self.submodules = match submodules {
            None => Submodule::Given {
                ignore: crate::submodule::config::Ignore::All,
                check_dirty: false,
            },
            Some(status) => status,
        };
        self
    }

    /// Set the `index` to use when making comparisons to the worktree and the head revision.
    ///
    /// Defaults to the current index, or an empty one if it doesn't exist (yet).
    pub fn index(mut self, index: crate::worktree::IndexPersistedOrInMemory) -> Self {
        self.index = Some(index);
        self
    }

    /// Configure the index-to-worktree rename tracking with `rewrites`, which is `None` by default.
    ///
    /// Untracked files from the directory walk may participate. See [`Self::index_worktree_intent_to_add_renames()`]
    /// for Git-style tracking limited to indexed paths.
    ///
    /// Also note that if `rewrites` are `Some()`, [`sorting`](index_worktree::Options::sorting) will automatically be
    /// configured to assure deterministic outcomes for rewrite solutions.
    pub fn index_worktree_rewrites(mut self, rewrites: impl Into<Option<gix_diff::Rewrites>>) -> Self {
        let rewrites = rewrites.into();
        self.index_worktree_options.rewrites = rewrites;
        self.index_worktree_options.rewrites_tracked_only = false;
        if rewrites.is_some() && self.index_worktree_options.sorting.is_none() {
            self.index_worktree_options.sorting =
                Some(gix_status::index_as_worktree_with_renames::Sorting::ByPathCaseSensitive);
        }
        self
    }

    /// Track worktree rewrites with intent-to-add destinations according to `status.renames` and `status.renameLimit`,
    /// falling back to their `diff` counterparts. Ordinary untracked files are excluded from rewrite matching.
    pub fn index_worktree_intent_to_add_renames(mut self) -> crate::Result<Self> {
        self.index_worktree_options.rewrites =
            self.repo
                .configured_status_rewrites()?
                .map(|rewrites| gix_diff::Rewrites {
                    track_empty: true,
                    ..rewrites
                });
        self.index_worktree_options.rewrites_tracked_only = true;
        Ok(self)
    }

    /// Adjust all options related to the index-worktree status.
    /// This is a catch-all in case there are no more specific methods that could be used instead to change
    /// the respective option.
    pub fn index_worktree_options_mut(mut self, cb: impl FnOnce(&mut index_worktree::Options)) -> Self {
        cb(&mut self.index_worktree_options);
        self
    }

    /// Set the tree at which the `HEAD` ref ought to reside.
    /// Setting this explicitly allows to compare the index to a tree that it possibly didn't originate from.
    ///
    /// If not set explicitly, it will be read via `HEAD^{tree}`.
    pub fn head_tree(mut self, tree: impl Into<gix_hash::ObjectId>) -> Self {
        self.head_tree = Some(Some(tree.into()));
        self
    }

    /// Skip constructing a second index when a validated cache-tree proves there are no staged changes.
    /// The iterator still produces all status items. Its [`tree_index`](crate::status::Outcome::tree_index)
    /// outcome is `None` when this shortcut is taken.
    /// With optional writes enabled, a full match can also supply a missing cache-tree for writeback.
    pub fn skip_tree_index_if_unchanged(mut self, enable: bool) -> Self {
        self.skip_tree_index_if_unchanged = enable;
        self
    }

    /// Configure how rename tracking should be performed when looking at changes between the [head tree](Self::head_tree())
    /// and the index.
    pub fn tree_index_track_renames(mut self, renames: tree_index::TrackRenames) -> Self {
        self.tree_index_renames = renames;
        self
    }

    pub(super) fn status_repository(&self) -> Option<crate::Repository> {
        (self.index.is_none() && !self.repo.index.for_status).then(|| self.repo.for_status())
    }
}
