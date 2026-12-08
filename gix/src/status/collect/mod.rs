//! Synchronous status collection for [`Platform::into_vec()`](crate::status::Platform::into_vec).
//!
//! It uses no background producer threads and finishes all workers before returning.

use gix_error::{ErrorExt, Exn, Result, ResultExt, message};
use gix_parallel::OwnShared;
use gix_status::{
    index_as_worktree::EntryStatus,
    index_as_worktree_with_renames::{Entry, VisitEntry},
};

use crate::{
    bstr::BString,
    status::{Item, Platform, index_worktree},
    worktree::IndexPersistedOrInMemory,
};

#[derive(Default)]
pub(super) struct Recorder<'a> {
    pub items: Vec<Item>,
    pub entry_errors: Option<&'a mut Vec<OwnShared<Exn<gix_status::EntryError>>>>,
    pub retain_needs_update: bool,
}

impl<'index> VisitEntry<'index> for Recorder<'_> {
    type ContentChange = ();
    type SubmoduleStatus = crate::submodule::Status;

    fn visit_entry_error(&mut self, error: Exn<gix_status::EntryError>) -> Result<()> {
        let Some(errors) = &mut self.entry_errors else {
            return Err(error.into());
        };
        errors.push(OwnShared::new(error));
        Ok(())
    }

    fn visit_entry(&mut self, entry: Entry<'index, (), Self::SubmoduleStatus>) -> std::ops::ControlFlow<()> {
        if self.retain_needs_update
            || !matches!(
                entry,
                Entry::Modification {
                    status: EntryStatus::NeedsUpdate(_),
                    ..
                }
            )
        {
            self.items.push(Item::IndexWorktree(entry.into()));
        }
        std::ops::ControlFlow::Continue(())
    }
}

impl<P: gix_utils::progress::Progress> Platform<'_, P> {
    /// Collect all status changes synchronously, optionally restricted to `patterns`.
    ///
    /// All scoped workers, including nested submodule status computations, finish before this method
    /// returns. The result owns its changes and retains no repository handle. Ordering is unspecified.
    ///
    /// Use [`Self::should_interrupt()`] to request cancellation. Cancellation or failure discards
    /// partial results and returns an error.
    pub fn into_vec(mut self, patterns: impl IntoIterator<Item = BString>) -> Result<Vec<Item>> {
        let should_interrupt = self.should_interrupt.take();
        self.into_vec_with_interrupt(patterns, should_interrupt.as_deref().unwrap_or(&|| false))
    }

    /// Synchronous submodule scans can borrow their parent's predicate even in parallel builds.
    pub(crate) fn into_vec_with_interrupt(
        self,
        patterns: impl IntoIterator<Item = BString>,
        should_interrupt: &(dyn Fn() -> bool + Sync),
    ) -> Result<Vec<Item>> {
        self.collect_internal(
            patterns.into_iter().collect(),
            true,
            true,
            should_interrupt,
            None,
            Recorder::default(),
        )
    }

    /// Collect owned changes matching the pathspec `patterns` in both requested comparisons.
    /// An empty `patterns` list imposes no path restriction.
    ///
    /// `staged` compares the selected HEAD tree to the index unless tree comparison is disabled
    /// on this platform. `unstaged` compares the index to the worktree. Both comparisons may
    /// run in one call, with staged changes collected first.
    ///
    /// For staged collection, `tree_index` must represent the selected tree if supplied.
    /// `None` builds an index from that tree on demand. The monitor lends its compact HEAD
    /// tree as a source without expanding it into a full index.
    ///
    /// `should_interrupt` requests cancellation by returning `true`. All scoped work finishes
    /// before return, and cancellation returns an error instead of partial results.
    ///
    /// Both comparisons append to `recorder.items`, which is returned on success. Supplying
    /// `recorder.entry_errors` collects per-entry worktree errors instead of failing the scan.
    /// Set `recorder.retain_needs_update` to keep stat-only index updates for later copy detection.
    pub(super) fn collect_internal(
        mut self,
        patterns: Vec<BString>,
        staged: bool,
        unstaged: bool,
        should_interrupt: &(dyn Fn() -> bool + Sync),
        tree_index: Option<&dyn gix_diff::index::Source>,
        mut recorder: Recorder<'_>,
    ) -> Result<Vec<Item>> {
        let interrupted = || {
            if should_interrupt() {
                Err(message("status collection was interrupted").raise())
            } else {
                Ok(())
            }
        };
        interrupted()?;
        self.finalize_dirwalk();
        let index = match self.index {
            Some(index) => index,
            None => IndexPersistedOrInMemory::Persisted(
                self.repo
                    .index_or_empty()
                    .or_raise(|| message("could not read index for status"))?,
            ),
        };
        if staged && let Some(tree_id) = self.head_tree {
            let expanded: gix_index::State;
            let tree_index = match tree_index {
                Some(index) => index,
                None => {
                    let tree_id = match tree_id {
                        Some(tree_id) => tree_id,
                        None => self
                            .repo
                            .head_tree_id_or_empty()
                            .or_raise(|| message("could not resolve HEAD tree for status"))?
                            .into(),
                    };
                    expanded = self.repo.index_from_tree(&tree_id)?.into();
                    &expanded
                }
            };
            let mut pathspec = self
                .repo
                .index_worktree_status_pathspec(&patterns, &index, self.index_worktree_options.dirwalk_options.as_ref())
                .or_raise(|| message("could not prepare staged status pathspec"))?;
            interrupted()?;
            self.repo
                .tree_index_status_from_index(
                    Some(tree_index),
                    &index,
                    Some(&mut pathspec),
                    self.tree_index_renames,
                    |change, _| {
                        let action = if should_interrupt() {
                            std::ops::ControlFlow::Break(())
                        } else {
                            recorder.items.push(Item::TreeIndex(change.into_owned()));
                            std::ops::ControlFlow::Continue(())
                        };
                        Ok(action)
                    },
                )
                .or_raise(|| message("could not collect staged status"))?;
            interrupted()?;
        }
        if unstaged {
            let submodules =
                index_worktree::BuiltinSubmoduleStatus::new(self.repo.clone().into_sync(), self.submodules)
                    .or_raise(|| message("could not prepare synchronous submodule status"))?
                    .synchronous(should_interrupt);
            interrupted()?;
            self.repo
                .index_worktree_status(
                    &index,
                    patterns,
                    &mut recorder,
                    gix_status::index_as_worktree::traits::FastEq,
                    submodules,
                    &mut { self.progress },
                    should_interrupt,
                    self.index_worktree_options,
                )
                .or_raise(|| message("could not collect worktree status"))?;
            interrupted()?;
        }
        interrupted()?;
        Ok(recorder.items)
    }
}

#[cfg(test)]
mod tests;
