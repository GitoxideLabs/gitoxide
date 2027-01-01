use crate::{
    Result,
    bstr::BStr,
    status::{index_worktree, tree_index},
    worktree::IndexPersistedOrInMemory,
};

/// An iterator for changes between the index and the worktree and the head-tree and the index.
///
/// Note that depending on the underlying configuration, there might be a significant delay until the first
/// item is received due to the buffering necessary to perform rename tracking and/or sorting.
///
/// ### Submodules
///
/// Note that submodules can be set to 'inactive', which will not exclude them from the status operation, similar to
/// how `git status` includes them.
///
/// ### Index Changes
///
/// Changes to the index are collected, and it's possible to write the index back using [Outcome::write_changes()].
/// Note that these changes are not observable, they will always be kept.
///
/// A failure while checking a worktree entry yields an error with [`gix_status::EntryError`] as its root
/// context. This also applies to discovered names that cannot be converted to Git path bytes.
/// The error carries the original native path, including any unpaired UTF-16 surrogate.
/// Use [`gix_status::EntryError::relative_path`] for the Git spelling when available.
/// [`gix_status::EntryError::entry_index`] identifies the entry in the input index for tracked checks.
/// Iteration continues with the other entries. An incomplete scan suppresses index refresh so
/// advancing its timestamp cannot hide a racily clean file.
///
/// ### Deviation
///
/// Git can compare unfiltered contents when an optional filter fails. Here, a failed comparison
/// replaces the modification item even when the executable bit changed. This also applies to
/// candidates that fail hashing or similarity scoring during rewrite detection.
/// See [`Repository::index_worktree_status()`](crate::Repository::index_worktree_status).
///
/// ### Cancellation
///
/// To interrupt a scan, have the predicate supplied through [`should_interrupt()`](crate::status::Platform::should_interrupt)
/// return `true` until the scan stops. An interrupted scan produces no outcome.
///
/// With `parallel`, using no pool or starting from a worker of the same pool runs
/// the producers inline during iterator construction. Other callers receive items asynchronously.
/// With `parallel`, [`next()`](Iterator::next) reports an error once when interrupted and then returns `None`.
/// An already observed scan failure takes precedence over a cancellation error. The iterator stops without waiting
/// for workers or reading further results. Previously yielded items do not represent a complete scan.
/// Dropping the iterator also requests worker cancellation without waiting for them to finish.
///
/// Without `parallel`, the scan runs in [`Platform::into_iter()`](crate::status::Platform::into_iter), which
/// propagates scan failures directly and checks for cancellation after each successful scan.
pub struct Iter {
    #[cfg(feature = "parallel")]
    pub(super) pending: Option<super::Pending>,
    #[cfg(feature = "parallel")]
    pub(super) should_interrupt: Option<crate::status::Interrupt<'static>>,
    #[cfg(feature = "parallel")]
    pub(super) stop_workers: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// Without parallelization, the iterator has to buffer all changes in advance.
    #[cfg(not(feature = "parallel"))]
    pub(super) items: std::vec::IntoIter<Result<Item>>,
    /// The outcome of the operation, only available once the operation has ended.
    pub(in crate::status) out: Option<Outcome>,
    /// Pending `(entry_index, change)` updates for [`Outcome::write_changes()`].
    ///
    /// While collecting results, `Some` (even with an empty buffer) allows more updates to be queued.
    /// An entry error sets this to `None`, discarding queued updates and disabling write-back:
    /// advancing the index timestamp after an incomplete scan could hide a racily clean file.
    /// Finalizing the outcome also takes the buffer, leaving `None`.
    pub(super) index_changes: Option<Vec<(usize, ApplyChange)>>,
}

/// The item produced by the [iterator](Iter).
#[derive(Clone, PartialEq, Debug)]
pub enum Item {
    /// A change between the index and the worktree.
    ///
    /// Note that untracked changes are also collected here.
    IndexWorktree(index_worktree::Item),
    /// A change between the three of `HEAD` and the index.
    TreeIndex(gix_diff::index::Change),
}

/// The data the thread sends over to the receiving iterator.
pub struct Outcome {
    /// The outcome of the index-to-worktree comparison operation.
    pub index_worktree: gix_status::index_as_worktree_with_renames::Outcome,
    /// The outcome of the diff between `HEAD^{tree}` and the index, or `None` if this outcome
    /// was skipped by [`skip_tree_index_if_unchanged()`](crate::status::Platform::skip_tree_index_if_unchanged)
    /// or produced with the [`into_index_worktree_iter()`](crate::status::Platform::into_index_worktree_iter()).
    pub tree_index: Option<tree_index::Outcome>,
    /// The worktree index that was used for the operation.
    /// It can be an in-memory expansion if paths outside the sparse-checkout cone are present on disk.
    pub worktree_index: IndexPersistedOrInMemory,
    pub(super) skip_hash: bool,
    pub(super) stat_options: gix_index::entry::stat::Options,
    pub(super) optional_locks: bool,
    pub(super) shared_repository_permissions: gix_fs::SharedPermissions,
    pub(super) index_sync_method: Option<gix_fs::FsyncMethod>,
    pub(super) changes: Option<Vec<(usize, ApplyChange)>>,
    pub(in crate::status) fsmonitor: Option<crate::status::fsmonitor::Refresh>,
    pub(super) submodule_index_updates: Vec<IndexUpdate>,
}

impl Outcome {
    /// Returns `true` if an index has received currently unapplied changes that *should* be written back.
    ///
    /// If they are not written back, subsequent `status` operations will take longer to complete, whereas the
    /// additional work can be prevented by writing the changes back to the affected indexes.
    /// Filesystem-monitor token changes alone do not request a write unless the reported path count exceeds
    /// `gitoxide.fsmonitor.forceUpdateThreshold` (100 by default, matching Git).
    /// Returns `false` when `gitoxide.core.optionalLocks` disables optional writes.
    /// An index expanded in memory for sparse worktree status also suppresses writes.
    /// An eligible staged comparison can provide a missing cache-tree even when no stat data changed.
    pub fn has_changes(&self) -> bool {
        self.optional_locks && (self.has_index_changes() || !self.submodule_index_updates.is_empty())
    }

    fn has_index_changes(&self) -> bool {
        self.cache_tree_to_write().is_some()
            || self.changes.as_ref().is_some_and(|changes| !changes.is_empty())
            || self
                .fsmonitor
                .as_ref()
                .is_some_and(super::super::fsmonitor::Refresh::has_changes)
    }

    fn cache_tree_to_write(&self) -> Option<&gix_index::extension::Tree> {
        self.tree_index.as_ref()?.tree_index.tree()
    }

    /// Write pending index changes, including those from full submodule scans.
    /// This can only be done once as the changes are consumed in the process, if there were any.
    /// Each write requires an available lock and a current index snapshot.
    /// Returns `None` if optional writes are disabled or no index can be updated.
    pub fn write_changes(&mut self) -> Option<Result> {
        let _span = gix_trace::coarse!("gix::status::index_worktree::Outcome::write_changes()");
        let mut written = false;
        for result in self.take_index_updates().filter_map(IndexUpdate::write) {
            if result.is_err() {
                return Some(result);
            }
            written = true;
        }
        written.then_some(Ok(()))
    }

    pub(crate) fn take_index_updates(&mut self) -> impl Iterator<Item = IndexUpdate> + use<> {
        self.take_index_update()
            .into_iter()
            .chain(std::mem::take(&mut self.submodule_index_updates))
    }

    fn take_index_update(&mut self) -> Option<IndexUpdate> {
        if !self.optional_locks || !self.has_index_changes() {
            self.changes = None;
            self.fsmonitor = None;
            return None;
        }
        let changes = self.changes.take().unwrap_or_default();
        let mut index = match &self.worktree_index {
            IndexPersistedOrInMemory::Persisted(persisted) => (***persisted).clone(),
            IndexPersistedOrInMemory::InMemory(index) => index.clone(),
        };

        let tree = index.remove_tree().or_else(|| self.cache_tree_to_write().cloned());
        // Mutable entry access drops FSMN. With no monitor update, carry its token
        // across unrelated writes without certifying any entries against it.
        let retained_token = index
            .fs_monitor()
            .filter(|_| self.fsmonitor.as_ref().is_none_or(|refresh| !refresh.update_monitor))
            .map(|monitor| monitor.token().clone());
        let untracked = index.set_untracked(None);
        let timestamp = index.timestamp();
        let entries = index.entries_mut();
        // Advancing the index timestamp must not make an unvisited same-size edit look clean.
        for entry in &mut *entries {
            if retained_token.is_some() {
                entry.flags.remove(gix_index::entry::Flags::FSMONITOR_VALID);
            }
            if !entry.mode.is_submodule() && entry.stat.is_racy(timestamp, self.stat_options) {
                entry.stat.size = 0;
            }
        }
        for (entry_index, change) in changes {
            let entry = &mut entries[entry_index];
            match change {
                ApplyChange::SetSizeToZero => {
                    entry.stat.size = 0;
                }
                ApplyChange::NewStat(new_stat) => {
                    entry.stat = new_stat;
                }
            }
        }

        let retained = retained_token.is_some();
        if retained {
            index.set_fs_monitor_token(retained_token);
        }
        let fresh_untracked = if let Some(fsmonitor) = self.fsmonitor.take() {
            fsmonitor.apply(&mut index)
        } else {
            index.set_untracked(untracked);
            false
        };
        if !fresh_untracked
            && (retained || index.fs_monitor().is_none())
            && let Some(mut cache) = index.set_untracked(None)
        {
            cache.invalidate_racy(index.timestamp());
            index.set_untracked(Some(cache));
        }

        // Status only updates stat data and monitor flags, leaving cached tree contents unchanged.
        index.set_tree(tree);
        Some(IndexUpdate {
            index,
            skip_hash: self.skip_hash,
            shared_repository_permissions: self.shared_repository_permissions,
            index_sync_method: self.index_sync_method,
        })
    }
}

pub(crate) struct IndexUpdate {
    index: gix_index::File,
    skip_hash: bool,
    shared_repository_permissions: gix_fs::SharedPermissions,
    index_sync_method: Option<gix_fs::FsyncMethod>,
}

impl IndexUpdate {
    fn write(mut self) -> Option<Result> {
        match self.index.write_if_unchanged(
            crate::index::write::Options {
                extensions: crate::index::write::Extensions::AllUnconditionally,
                skip_hash: self.skip_hash,
            },
            self.shared_repository_permissions,
            self.index_sync_method,
        ) {
            Ok(false) => None,
            result => Some(result.map(|_| ())),
        }
    }
}

pub(super) enum ApplyChange {
    SetSizeToZero,
    NewStat(crate::index::entry::Stat),
}

impl From<index_worktree::Item> for Item {
    fn from(value: index_worktree::Item) -> Self {
        Item::IndexWorktree(value)
    }
}

impl From<gix_diff::index::Change> for Item {
    fn from(value: gix_diff::index::Change) -> Self {
        Item::TreeIndex(value)
    }
}

/// Access
impl Item {
    /// The repository-relative path of this item, or the destination of a rename or copy.
    /// For deletions this is the path that was removed.
    pub fn location(&self) -> &BStr {
        match self {
            Item::IndexWorktree(change) => change.rela_path(),
            Item::TreeIndex(change) => change.location(),
        }
    }

    /// The repository-relative source of a staged or worktree rename or copy.
    /// Other items have no source. Use [`Self::location()`] for the destination.
    pub fn source_location(&self) -> Option<&BStr> {
        match self {
            Item::TreeIndex(gix_diff::index::Change::Rewrite { source_location, .. }) => Some(source_location.as_ref()),
            Item::IndexWorktree(index_worktree::Item::Rewrite { source, .. }) => Some(source.rela_path()),
            _ => None,
        }
    }
}
