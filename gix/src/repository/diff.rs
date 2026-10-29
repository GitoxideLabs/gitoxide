use gix_error::ResultExt;
use gix_object::TreeRefIter;

use crate::{Repository, Result, Tree};

/// Diff-utilities
impl Repository {
    /// Look up a configured or built-in diff driver by its case-sensitive name.
    ///
    /// Custom values override the built-in language definition. Hunk-header patterns
    /// remain uncompiled until the caller asks the driver for its matcher.
    pub fn diff_driver(&self, name: impl AsRef<[u8]>) -> Result<Option<gix_diff::blob::Driver>> {
        let name = name.as_ref();
        if let Some(driver) = self
            .config
            .diff_drivers()?
            .into_iter()
            .find(|driver| driver.name == name)
        {
            return Ok(Some(driver));
        }
        Ok(
            gix_diff::blob::hunk_header::Definition::builtin(name).map(|definition| gix_diff::blob::Driver {
                name: name.into(),
                hunk_header: Some(definition),
                ..Default::default()
            }),
        )
    }

    /// Create a resource cache for diffable objects, and configured with everything it needs to know to perform diffs
    /// faithfully just like `git` would.
    /// `mode` controls what version of a resource should be diffed.
    /// `worktree_roots` determine if files can be read from the worktree, where each side of the diff operation can
    /// be represented by its own worktree root. `.gitattributes` are automatically read from the worktree if at least
    /// one worktree is present.
    ///
    /// Note that attributes will always be obtained from the current `HEAD` index even if the resources being diffed
    /// might live in another tree. Further, if one of the `worktree_roots` are set, attributes will also be read from
    /// the worktree. Otherwise, it will be skipped and attributes are read from the index tree instead.
    pub fn diff_resource_cache(
        &self,
        mode: gix_diff::blob::pipeline::Mode,
        worktree_roots: gix_diff::blob::pipeline::WorktreeRoots,
    ) -> Result<gix_diff::blob::Platform> {
        let worktree_roots = gix_diff::blob::pipeline::WorktreeRoots {
            old_root: worktree_roots.old_root.map(|root| self.current_dir().join(root)),
            new_root: worktree_roots.new_root.map(|root| self.current_dir().join(root)),
        };
        let index = self.index_or_load_from_head_or_empty()?;
        crate::diff::resource_cache(
            self,
            mode,
            self.attributes_only(
                &index,
                if worktree_roots.is_unset() {
                    gix_worktree::stack::state::attributes::Source::IdMapping
                } else {
                    gix_worktree::stack::state::attributes::Source::WorktreeThenIdMapping
                },
            )?
            .inner,
            worktree_roots,
        )
    }

    /// Report changes to tree entries from `old_tree` to `new_tree`.
    /// If `options` are unset, they will be filled in according to the git configuration of this repository, and with
    /// [full paths being tracked](crate::diff::Options::track_path()) as well, which typically means that
    /// rewrite tracking might be disabled if done so explicitly by the user.
    /// If `options` are set, the user can take full control over the settings.
    /// A blob-diff resource cache is prepared only when rewrite tracking is enabled.
    ///
    /// Note that this method exists to evoke similarity to `git2`, and makes it easier to fully control diff settings.
    /// A more fluent version is available through [`Tree::changes()`].
    /// For blob hunks or line counts, [attach a change](crate::ext::TreeDiffChangeExt::attach)
    /// and call [`crate::object::tree::diff::Change::diff`].
    pub fn diff_tree_to_tree<'a, 'old_repo: 'a, 'new_repo: 'a>(
        &self,
        old_tree: impl Into<Option<&'a Tree<'old_repo>>>,
        new_tree: impl Into<Option<&'a Tree<'new_repo>>>,
        options: impl Into<Option<crate::diff::Options>>,
    ) -> Result<Vec<crate::object::tree::diff::ChangeDetached>> {
        let opts = options
            .into()
            .map_or_else(|| crate::diff::Options::from_configuration(&self.config), Ok)?
            .into();

        let empty_tree = self.empty_tree();
        let old_tree = old_tree.into().unwrap_or(&empty_tree);
        let new_tree = new_tree.into().unwrap_or(&empty_tree);
        let mut out = Vec::new();
        gix_diff::tree_with_rewrites(
            TreeRefIter::from_bytes(&old_tree.data, old_tree.id.kind()),
            TreeRefIter::from_bytes(&new_tree.data, new_tree.id.kind()),
            || self.diff_resource_cache_for_tree_diff(),
            &mut Default::default(),
            &self.objects,
            |change| -> Result<_> {
                out.push(change.into_owned());
                Ok(std::ops::ControlFlow::Continue(()))
            },
            opts,
        )
        .or_error()?;
        Ok(out)
    }

    /// Return a resource cache suitable for diffing blobs from trees directly, where no worktree checkout exists.
    ///
    /// For more control, see [`diff_resource_cache()`](Self::diff_resource_cache).
    pub fn diff_resource_cache_for_tree_diff(&self) -> Result<gix_diff::blob::Platform> {
        self.diff_resource_cache(
            gix_diff::blob::pipeline::Mode::ToGit,
            gix_diff::blob::pipeline::WorktreeRoots::default(),
        )
    }
}
