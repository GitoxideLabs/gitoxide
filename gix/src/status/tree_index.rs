use crate::{
    Repository, Result,
    config::tree,
    error::{ResultExt, message},
};

/// Specify how to perform rewrite tracking [Repository::tree_index_status()].
#[derive(Default, Debug, Copy, Clone, PartialEq)]
pub enum TrackRenames {
    /// Check `status.renames` and `status.renameLimit`, independently falling back to `diff.renames` and
    /// `diff.renameLimit` when unset. Default to performing rewrites if nothing is set.
    #[default]
    AsConfigured,
    /// Track renames according to the given configuration.
    Given(gix_diff::Rewrites),
    /// Do not track renames.
    Disabled,
}

/// The outcome of [Repository::tree_index_status()].
#[derive(Clone)]
pub struct Outcome {
    /// Additional information produced by the rename tracker.
    ///
    /// It may be `None` if rename tracking was disabled.
    pub rewrite: Option<gix_diff::rewrites::Outcome>,
    /// The index produced from the input `tree` for the purpose of diffing.
    ///
    /// At some point this might go away once it's possible to diff an index from a tree directly.
    pub tree_index: gix_index::State,
}

#[derive(Clone, Copy)]
pub(super) enum CacheTree {
    Compare,
    SkipUnchanged,
    PopulateIfMissing,
}

impl Repository {
    /// Produce the `git status` portion that shows the difference between `tree_id` (usually `HEAD^{tree}`) and the `worktree_index`
    /// (typically the current `.git/index`), and pass all changes to `cb(change, tree_index, worktree_index)` with
    /// full access to both indices that contributed to the change.
    ///
    /// The tree is converted into a complete index before diffing. Matching valid cache-tree nodes
    /// reuse entries from `worktree_index`, avoiding reads of those tree objects.
    /// If `worktree_index` is sparse, the callback receives a fully expanded in-memory version of it.
    /// Set `pathspec` to `Some(_)` to further reduce the set of files to check.
    ///
    /// ### Notes
    ///
    /// * This is a low-level method - prefer the [`Repository::status()`] platform instead for access to various iterators
    ///   over the same information.
    pub fn tree_index_status<'repo>(
        &'repo self,
        tree_id: &gix_hash::oid,
        worktree_index: &gix_index::State,
        pathspec: Option<&mut crate::Pathspec<'repo>>,
        renames: TrackRenames,
        cb: impl FnMut(
            gix_diff::index::ChangeRef<'_, '_>,
            &gix_index::State,
            &gix_index::State,
        ) -> Result<gix_diff::index::Action>,
    ) -> Result<Outcome> {
        Ok(self
            .tree_index_status_inner(tree_id, worktree_index, pathspec, renames, CacheTree::Compare, cb)?
            .expect("the complete tree index was requested"))
    }

    pub(super) fn tree_index_status_inner<'repo>(
        &'repo self,
        tree_id: &gix_hash::oid,
        worktree_index: &gix_index::State,
        pathspec: Option<&mut crate::Pathspec<'repo>>,
        renames: TrackRenames,
        cache_tree: CacheTree,
        mut cb: impl FnMut(
            gix_diff::index::ChangeRef<'_, '_>,
            &gix_index::State,
            &gix_index::State,
        ) -> Result<gix_diff::index::Action>,
    ) -> Result<Option<Outcome>> {
        let _span = gix_trace::coarse!("gix::tree_index_status");
        let validate = self.config.protect_options()?;
        if !matches!(cache_tree, CacheTree::Compare) && worktree_index.tree_is_known_equal(tree_id, validate) {
            self.tree_index_status_from_index(None, worktree_index, pathspec, renames, |_, _| {
                Ok(std::ops::ControlFlow::Continue(()))
            })?;
            return Ok(None);
        }
        let populate = matches!(cache_tree, CacheTree::PopulateIfMissing)
            && worktree_index.tree().is_none()
            && !worktree_index.is_sparse();
        let mut tree_index = if populate {
            gix_index::State::from_tree(tree_id, self, validate)
        } else {
            gix_index::State::from_tree_with_cache(tree_id, self, validate, worktree_index)
        }
        .or_raise(|| message!("Could not create index from tree at {tree_id}"))?;
        if tree_index.tree().is_some() {
            // A pathspec can hide staged changes. Compare all entries before publishing a cache-tree.
            use gix_index::entry::Flags;
            let matches_index = tree_index.entries().len() == worktree_index.entries().len()
                && tree_index
                    .entries()
                    .iter()
                    .zip(worktree_index.entries())
                    .all(|(tree, index)| {
                        tree.id == index.id
                            && tree.mode == index.mode
                            && tree.path(&tree_index) == index.path(worktree_index)
                            && !index
                                .flags
                                .intersects(Flags::STAGE_MASK | Flags::INTENT_TO_ADD | Flags::REMOVE)
                    });
            if matches_index {
                self.tree_index_status_from_index(None, worktree_index, pathspec, renames, |_, _| {
                    Ok(std::ops::ControlFlow::Continue(()))
                })?;
                return Ok(Some(Outcome {
                    rewrite: None,
                    tree_index,
                }));
            }
            tree_index.remove_tree();
        }
        let rewrite = self.tree_index_status_from_index(
            Some(&tree_index),
            worktree_index,
            pathspec,
            renames,
            |change, worktree_index| cb(change, &tree_index, worktree_index),
        )?;
        Ok(Some(Outcome { rewrite, tree_index }))
    }

    pub(crate) fn tree_index_status_from_index<'repo>(
        &'repo self,
        tree_index: Option<&dyn gix_diff::index::Source>,
        worktree_index: &gix_index::State,
        pathspec: Option<&mut crate::Pathspec<'repo>>,
        renames: TrackRenames,
        mut cb: impl FnMut(gix_diff::index::ChangeRef<'_, '_>, &gix_index::State) -> Result<gix_diff::index::Action>,
    ) -> Result<Option<gix_diff::rewrites::Outcome>> {
        let rewrites = match renames {
            TrackRenames::AsConfigured => self.configured_status_rewrites()?,
            TrackRenames::Given(rewrites) => Some(rewrites),
            TrackRenames::Disabled => None,
        };
        let Some(tree_index) = tree_index else {
            gix_trace::debug!("matching root cache-tree; skipping staged comparison");
            return Ok(None);
        };
        let mut resource_cache = None;
        if rewrites.is_some() {
            resource_cache = Some(self.diff_resource_cache_for_tree_diff()?);
        }
        let mut pathspec_storage = None;
        if pathspec.is_none() {
            pathspec_storage = self
                .pathspec(
                    None::<&str>,
                    &gix_index::State::new(self.object_hash()),
                    gix_worktree::stack::state::attributes::Source::IdMapping,
                    crate::pathspec::Options {
                        empty_patterns_match_prefix: true,
                        ..Default::default()
                    },
                )
                .expect("Impossible for this to fail without patterns")
                .into();
        }

        let pathspec =
            pathspec.unwrap_or_else(|| pathspec_storage.as_mut().expect("set if pathspec isn't set by user"));
        let expanded = worktree_index
            .is_sparse()
            .then(|| worktree_index.expanded_sparse(self, self.config.protect_options()?))
            .transpose()?;
        let worktree_index = expanded.as_deref().unwrap_or(worktree_index);
        gix_diff::index(
            tree_index,
            worktree_index,
            |change| cb(change, worktree_index),
            rewrites
                .zip(resource_cache.as_mut())
                .map(|(rewrites, resource_cache)| gix_diff::index::RewriteOptions {
                    resource_cache,
                    find: self,
                    rewrites,
                }),
            &mut pathspec.search,
            &mut |relative_path, _, is_dir, out| {
                let stack = pathspec.stack.as_mut().expect("initialized in advance");
                stack.collect_attributes(relative_path, is_dir, &pathspec.repo.objects, out)
            },
        )
    }

    pub(super) fn configured_status_rewrites(&self) -> Result<Option<gix_diff::Rewrites>> {
        let (rewrites, is_configured) = crate::diff::utils::new_rewrites_inner(
            &self.config.resolved,
            self.config.lenient_config,
            &tree::Status::RENAMES,
            &tree::Status::RENAME_LIMIT,
        )?;
        Ok(if is_configured {
            rewrites
        } else {
            Some(Default::default())
        })
    }
}
