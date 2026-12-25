use gix_error::ResultExt;
use gix_object::TreeRefIter;

use super::{Action, Change, Platform};
use crate::{Result, Tree};

/// Add the item to compare to.
impl<'old> Platform<'_, 'old> {
    /// Call `for_each` repeatedly with all changes needed to convert the source of the diff to `other`.
    ///
    /// `other` could also be created with the [`empty_tree()`][crate::Repository::empty_tree()] method to handle the first commit
    /// in a repository - it doesn't have a parent, equivalent to compare 'nothing' to something.
    /// A blob-diff resource cache is prepared only when rewrite tracking is enabled.
    pub fn for_each_to_obtain_tree<'new>(
        &mut self,
        other: &Tree<'new>,
        for_each: impl FnMut(Change<'_, 'old, 'new>) -> Result<Action>,
    ) -> Result<Option<gix_diff::rewrites::Outcome>> {
        self.for_each_to_obtain_tree_inner(other, None, for_each)
    }

    /// Call `for_each` for every change needed to convert the source to `other`, as in [`Self::for_each_to_obtain_tree()`].
    /// Use the supplied `resource_cache` for rewrite tracking when enabled.
    ///
    /// Reusing it between multiple invocations saves a lot of IOps as it avoids the creation
    /// of a temporary `resource_cache` that triggers reading or checking for multiple gitattribute files.
    /// Note that it's recommended to call [`gix_diff::blob::Platform::clear_resource_cache()`] between the calls
    /// to avoid runaway memory usage, as the cache isn't limited.
    ///
    /// Note that to do rename tracking like `git` does, one has to configure the `resource_cache` with
    /// a conversion pipeline that uses [`gix_diff::blob::pipeline::Mode::ToGit`].
    pub fn for_each_to_obtain_tree_with_cache<'new>(
        &mut self,
        other: &Tree<'new>,
        resource_cache: &mut gix_diff::blob::Platform,
        for_each: impl FnMut(Change<'_, 'old, 'new>) -> Result<Action>,
    ) -> Result<Option<gix_diff::rewrites::Outcome>> {
        self.for_each_to_obtain_tree_inner(other, Some(resource_cache), for_each)
    }

    pub(super) fn for_each_to_obtain_tree_inner<'new>(
        &mut self,
        other: &Tree<'new>,
        resource_cache: Option<&mut gix_diff::blob::Platform>,
        mut for_each: impl FnMut(Change<'_, 'old, 'new>) -> Result<Action>,
    ) -> Result<Option<gix_diff::rewrites::Outcome>> {
        let repo = self.lhs.repo;
        let mut storage = None;
        gix_diff::tree_with_rewrites(
            TreeRefIter::from_bytes(&self.lhs.data, self.lhs.id.kind()),
            TreeRefIter::from_bytes(&other.data, other.id.kind()),
            || match resource_cache {
                Some(cache) => Ok(cache),
                None => Ok(storage.insert(repo.diff_resource_cache_for_tree_diff()?)),
            },
            &mut self.state,
            &repo.objects,
            |change| for_each(Change::from_change_ref(change, repo, other.repo)),
            self.options.into(),
        )
        .or_error()
    }
}
