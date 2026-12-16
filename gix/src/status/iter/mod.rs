use std::ops::ControlFlow;
#[cfg(feature = "parallel")]
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

#[cfg(feature = "parallel")]
use crate::error::ErrorExt;
#[cfg(not(feature = "parallel"))]
use crate::error::bail;
use crate::error::{ResultExt, cancelled, message};
use gix_status::index_as_worktree::{Change, EntryStatus};

use crate::{
    Result,
    bstr::BString,
    config::cache::util::ApplyLeniencyDefault,
    status::{Platform, index_worktree, index_worktree::BuiltinSubmoduleStatus},
    worktree::IndexPersistedOrInMemory,
};

pub(super) mod types;
use types::{ApplyChange, Item, Iter, Outcome};

/// Lifecycle
impl<Progress> Platform<'_, Progress>
where
    Progress: gix_utils::progress::Progress,
{
    /// Turn the platform into an iterator for changes between the head-tree and the index, and the index and the working tree,
    /// while optionally listing untracked and/or ignored files.
    ///
    /// * `patterns`
    ///     - Optional patterns to use to limit the paths to look at. If empty, all paths are considered.
    ///
    /// See [`Iter`] for how cancellation is reported with and without the `parallel` feature.
    ///
    /// ### Important: Undefined ordering
    ///
    /// When compiled with the `parallel` feature, three operations are run at once:
    ///
    /// * a dirwalk to find untracked and possibly ignored files
    /// * an entry-by-entry check to see which of the tracked files changed, and how
    /// * a tree-index comparison
    ///
    /// All of these generate distinct events which may now happen in any order, so consumers
    /// that are ordering dependent have to restore their desired order.
    ///
    /// This isn't feasible to do here as it would mean that returned items would have to be delayed,
    /// degrading performance for everyone who isn't order-dependent.
    #[doc(alias = "diff_index_to_workdir", alias = "git2")]
    pub fn into_iter(self, patterns: impl IntoIterator<Item = BString>) -> Result<Iter> {
        self.into_iter_inner(patterns, true)
    }

    pub(crate) fn into_iter_inner(
        mut self,
        patterns: impl IntoIterator<Item = BString>,
        collect_submodule_index_updates: bool,
    ) -> Result<Iter> {
        self.finalize_dirwalk();
        let status_repository = self.status_repository();
        let repo = status_repository.as_ref().unwrap_or(self.repo);
        let index = match self.index {
            None => IndexPersistedOrInMemory::Persisted(repo.index_or_empty()?),
            Some(index) => index,
        };
        let expanded = super::sparse::worktree_index(repo, &index)?;
        let expanded_for_worktree = expanded.is_some();
        let index = expanded.map_or(index, IndexPersistedOrInMemory::InMemory);

        let obtain_tree_id = || -> Result<Option<gix_hash::ObjectId>> {
            Ok(match self.head_tree {
                Some(None) => Some(
                    repo.head_tree_id_or_empty()
                        .or_raise(|| message("Could not obtain the tree id pointed to by `HEAD`"))?
                        .into(),
                ),
                Some(Some(tree_id)) => Some(tree_id),
                None => None,
            })
        };

        let stat_options = repo.stat_options()?;
        let key = &crate::config::tree::gitoxide::Core::OPTIONAL_LOCKS;
        let optional_locks = key
            .enrich_error(repo.config.resolved.boolean(key))
            .with_lenient_default(repo.config.lenient_config)?
            .unwrap_or(true)
            && !expanded_for_worktree;
        let cache_tree = match (self.skip_tree_index_if_unchanged, optional_locks) {
            (false, _) => super::tree_index::CacheTree::Compare,
            (true, false) => super::tree_index::CacheTree::SkipUnchanged,
            (true, true) => super::tree_index::CacheTree::PopulateIfMissing,
        };
        let skip_hash = repo.index_skip_hash()?;
        let should_interrupt = self.should_interrupt;
        let mut submodule = BuiltinSubmoduleStatus::new(repo.clone().into_sync(), self.submodules)?;
        let submodule_index_updates = (optional_locks && collect_submodule_index_updates)
            .then(|| submodule.collect_index_updates())
            .flatten();
        #[cfg(feature = "parallel")]
        {
            let (tx, rx) = std::sync::mpsc::channel();
            let stop_workers = Arc::new(AtomicBool::new(false));
            let patterns: Vec<_> = patterns.into_iter().collect();
            let tree = if let Some(tree_id) = obtain_tree_id()? {
                std::thread::Builder::new()
                    .name("gix::status::tree_index::producer".into())
                    .spawn(crate::trace::in_thread({
                        let sync_repo = repo.clone().into_sync();
                        let should_interrupt = should_interrupt.clone();
                        let stop_workers = Arc::clone(&stop_workers);
                        let tx = tx.clone();
                        let tree_index_renames = self.tree_index_renames;
                        let index = index.clone();
                        let crate::Pathspec { repo: _, stack, search } = repo.index_worktree_status_pathspec(
                            &patterns,
                            &index,
                            self.index_worktree_options.dirwalk_options.as_ref(),
                        )?;
                        move || {
                            let interrupted = || {
                                stop_workers.load(Ordering::Relaxed) || caller_interrupted(should_interrupt.as_deref())
                            };
                            if interrupted() {
                                tx.send(Event::TreeFinished(Err(cancelled("Interrupted").raise()))).ok();
                                return;
                            }
                            let repo = sync_repo.to_thread_local();
                            let mut pathspec = crate::Pathspec {
                                repo: &repo,
                                stack,
                                search,
                            };
                            let result = repo.tree_index_status_inner(
                                &tree_id,
                                &index,
                                Some(&mut pathspec),
                                tree_index_renames,
                                cache_tree,
                                |change, _, _| {
                                    let action = if interrupted()
                                        || tx.send(Event::Item(Ok(change.into_owned().into()))).is_err()
                                    {
                                        std::ops::ControlFlow::Break(())
                                    } else {
                                        std::ops::ControlFlow::Continue(())
                                    };
                                    Ok(action)
                                },
                            );
                            tx.send(Event::TreeFinished(result)).ok();
                        }
                    }))
                    .or_raise(|| message("Failed to spawn producer thread"))?;
                None
            } else {
                Some(Ok(None))
            };
            std::thread::Builder::new()
                .name("gix::status::index_worktree::producer".into())
                .spawn(crate::trace::in_thread({
                    let repo = repo.clone().into_sync();
                    let options = self.index_worktree_options;
                    let should_interrupt = should_interrupt.clone();
                    let stop_workers = Arc::clone(&stop_workers);
                    let progress = self.progress;
                    move || {
                        let mut progress = progress;
                        let mut collect = Collect { tx };
                        let repo = repo.to_thread_local();
                        let out = repo.index_worktree_status_inner(
                            &index,
                            patterns,
                            &mut collect,
                            gix_status::index_as_worktree::traits::FastEq,
                            submodule,
                            &mut progress,
                            || stop_workers.load(Ordering::Relaxed) || caller_interrupted(should_interrupt.as_deref()),
                            options,
                            optional_locks,
                        );
                        let result = out.map(|(index_worktree, fsmonitor)| {
                            Box::new(Outcome {
                                index_worktree,
                                tree_index: None,
                                worktree_index: index,
                                changes: None,
                                skip_hash,
                                stat_options,
                                optional_locks,
                                shared_repository_permissions: repo.config.shared_repository_permissions,
                                index_sync_method: repo
                                    .config
                                    .fsync
                                    .method_for(crate::config::fsync::Components::INDEX),
                                fsmonitor,
                                submodule_index_updates: submodule_index_updates
                                    .map(|updates| updates.try_iter().collect())
                                    .unwrap_or_default(),
                            })
                        });
                        // Publish the result and drop the sender before user-provided progress cleanup.
                        collect.tx.send(Event::WorktreeFinished(result)).ok();
                    }
                }))
                .or_raise(|| message("Failed to spawn producer thread"))
                .inspect_err(|_| stop_workers.store(true, Ordering::Relaxed))?;

            Ok(Iter {
                pending: Some(Pending {
                    rx,
                    tree,
                    worktree: None,
                }),
                should_interrupt,
                stop_workers,
                index_changes: Some(Vec::new()),
                out: None,
            })
        }
        #[cfg(not(feature = "parallel"))]
        {
            let interrupted = || caller_interrupted(should_interrupt.as_deref());
            let check_cancellation = || -> Result<()> {
                if interrupted() {
                    bail!(cancelled("Interrupted"));
                }
                Ok(())
            };
            check_cancellation()?;
            let mut collect = Collect { items: Vec::new() };

            let options = self.index_worktree_options;
            let mut progress = self.progress;
            let patterns: Vec<BString> = patterns.into_iter().collect();
            let mut items = Vec::new();
            let tree_index = obtain_tree_id().and_then(|tree_id| {
                let Some(tree_id) = tree_id else {
                    return Ok(None);
                };
                let mut pathspec =
                    repo.index_worktree_status_pathspec(&patterns, &index, options.dirwalk_options.as_ref())?;
                repo.tree_index_status_inner(
                    &tree_id,
                    &index,
                    Some(&mut pathspec),
                    self.tree_index_renames,
                    cache_tree,
                    |change, _, _| {
                        items.push(Ok(change.into_owned().into()));
                        let action = if interrupted() {
                            std::ops::ControlFlow::Break(())
                        } else {
                            std::ops::ControlFlow::Continue(())
                        };
                        Ok(action)
                    },
                )
            })?;
            check_cancellation()?;
            let (out, fsmonitor) = repo.index_worktree_status_inner(
                &index,
                patterns,
                &mut collect,
                gix_status::index_as_worktree::traits::FastEq,
                submodule,
                &mut progress,
                interrupted,
                options,
                optional_locks,
            )?;
            check_cancellation()?;
            let mut iter = Iter {
                items: Vec::new().into_iter(),
                index_changes: Some(Vec::new()),
                out: None,
            };
            let mut out = Outcome {
                index_worktree: out,
                worktree_index: index,
                tree_index,
                changes: None,
                skip_hash,
                stat_options,
                optional_locks,
                shared_repository_permissions: repo.config.shared_repository_permissions,
                index_sync_method: repo.config.fsync.method_for(crate::config::fsync::Components::INDEX),
                fsmonitor,
                submodule_index_updates: submodule_index_updates
                    .map(|updates| updates.try_iter().collect())
                    .unwrap_or_default(),
            };
            items.extend(
                collect
                    .items
                    .into_iter()
                    .filter_map(|item| iter.maybe_keep_index_change(item)),
            );
            out.changes = iter.index_changes.take().filter(|changes| !changes.is_empty());
            iter.items = items.into_iter();
            iter.out = Some(out);
            Ok(iter)
        }
    }
}

fn caller_interrupted(should_interrupt: Option<&(impl Fn() -> bool + ?Sized)>) -> bool {
    should_interrupt.is_some_and(|check| check())
}

#[cfg(feature = "parallel")]
const INTERRUPT_POLL_INTERVAL: Duration = Duration::from_millis(25);

#[cfg(feature = "parallel")]
enum Event {
    Item(Result<Item>),
    TreeFinished(Result<Option<super::tree_index::Outcome>>),
    WorktreeFinished(Result<Box<Outcome>>),
}

#[cfg(feature = "parallel")]
struct Pending {
    rx: std::sync::mpsc::Receiver<Event>,
    tree: Option<Result<Option<super::tree_index::Outcome>>>,
    worktree: Option<Result<Box<Outcome>>>,
}

#[cfg(feature = "parallel")]
impl Pending {
    fn take_error(&mut self) -> Option<crate::Error> {
        [
            self.tree.take().and_then(Result::err),
            self.worktree.take().and_then(Result::err),
        ]
        .into_iter()
        .flatten()
        .min_by_key(crate::Error::is_cancelled)
    }
}

impl Iterator for Iter {
    type Item = Result<Item>;

    fn next(&mut self) -> Option<Self::Item> {
        #[cfg(feature = "parallel")]
        loop {
            let pending = self.pending.as_mut()?;
            if caller_interrupted(self.should_interrupt.as_deref()) {
                return Some(Err(self.cancel(None)));
            }
            // Poll for cancellation rather than waiting for operations that cannot yet be interrupted, such as index::from-tree.
            let event = pending.rx.recv_timeout(INTERRUPT_POLL_INTERVAL);
            if caller_interrupted(self.should_interrupt.as_deref()) {
                let error = match event {
                    Ok(Event::Item(Err(err)) | Event::TreeFinished(Err(err)) | Event::WorktreeFinished(Err(err))) => {
                        Some(err)
                    }
                    _ => None,
                };
                return Some(Err(self.cancel(error)));
            }
            match event {
                Ok(Event::Item(item)) => {
                    if let Some(item) = self.maybe_keep_index_change(item) {
                        return Some(item);
                    }
                    continue;
                }
                Ok(Event::TreeFinished(result)) => pending.tree = Some(result),
                Ok(Event::WorktreeFinished(result)) => pending.worktree = Some(result),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    let err = pending
                        .take_error()
                        .unwrap_or_else(|| message("A status worker exited without reporting its result").raise());
                    self.pending = None;
                    return Some(Err(err));
                }
            }
            // Each producer sends its result after its last item, so both results mean the stream is drained.
            let Some(tree) = pending.tree.take_if(|_| pending.worktree.is_some()) else {
                continue;
            };
            let worktree = pending.worktree.take().expect("both producers reported their results");
            self.pending = None;
            return match (tree, worktree) {
                (Err(tree), Err(worktree)) => Some(Err(message("Both status scans failed")
                    .raise_all([tree.into_exn(), worktree.into_exn()])
                    .into_error())),
                (Err(err), Ok(_)) | (Ok(_), Err(err)) => Some(Err(err)),
                (Ok(tree), Ok(mut outcome)) => {
                    outcome.tree_index = tree;
                    outcome.changes = self.index_changes.take().filter(|changes| !changes.is_empty());
                    self.out = Some(*outcome);
                    None
                }
            };
        }
        #[cfg(not(feature = "parallel"))]
        self.items.next()
    }
}

/// Access
impl Iter {
    /// Return the scan outcome if available. With `parallel`, it is available once the iterator has drained the workers successfully.
    /// If the scan was cancelled, no outcome is available. See [`Iter`] for details.
    pub fn outcome_mut(&mut self) -> Option<&mut Outcome> {
        self.out.as_mut()
    }

    /// Consume the iterator and return the scan outcome, if available as described in [`Self::outcome_mut()`].
    pub fn into_outcome(mut self) -> Option<Outcome> {
        self.out.take()
    }
}

impl Iter {
    #[cfg(feature = "parallel")]
    fn cancel(&mut self, error: Option<crate::Error>) -> crate::Error {
        self.stop_workers.store(true, Ordering::Relaxed);
        let pending_error = self.pending.take().and_then(|mut pending| pending.take_error());
        error
            .into_iter()
            .chain(pending_error)
            .min_by_key(crate::Error::is_cancelled)
            .unwrap_or_else(|| cancelled("Interrupted").raise())
    }

    fn maybe_keep_index_change(&mut self, item: Result<Item>) -> Option<Result<Item>> {
        let item = match item {
            Ok(item) => item,
            Err(err) => {
                self.index_changes = None;
                return Some(Err(err));
            }
        };
        match item {
            Item::IndexWorktree(index_worktree::Item::Modification {
                status: EntryStatus::NeedsUpdate(stat),
                entry_index,
                ..
            }) => {
                if let Some(changes) = &mut self.index_changes {
                    changes.push((entry_index, ApplyChange::NewStat(stat)));
                }
                return None;
            }
            Item::IndexWorktree(index_worktree::Item::Modification {
                status:
                    EntryStatus::Change(Change::Modification {
                        set_entry_stat_size_zero,
                        ..
                    }),
                entry_index,
                ..
            }) if set_entry_stat_size_zero => {
                if let Some(changes) = &mut self.index_changes {
                    changes.push((entry_index, ApplyChange::SetSizeToZero));
                }
            }
            _ => {}
        }
        Some(Ok(item))
    }
}

#[cfg(feature = "parallel")]
impl Drop for Iter {
    fn drop(&mut self) {
        if self.pending.is_some() {
            self.stop_workers.store(true, Ordering::Relaxed);
        }
    }
}

struct Collect {
    #[cfg(feature = "parallel")]
    tx: std::sync::mpsc::Sender<Event>,
    #[cfg(not(feature = "parallel"))]
    items: Vec<Result<Item>>,
}

impl<'index> gix_status::index_as_worktree_with_renames::VisitEntry<'index> for Collect {
    type ContentChange =
        <gix_status::index_as_worktree::traits::FastEq as gix_status::index_as_worktree::traits::CompareBlobs>::Output;
    type SubmoduleStatus = <BuiltinSubmoduleStatus as gix_status::index_as_worktree::traits::SubmoduleStatus>::Output;

    fn visit_entry_error(&mut self, error: crate::Exn<gix_status::EntryError>) -> Result<()> {
        let _ = self.send(Err(error.into()));
        Ok(())
    }

    fn visit_entry(
        &mut self,
        entry: gix_status::index_as_worktree_with_renames::Entry<'index, Self::ContentChange, Self::SubmoduleStatus>,
    ) -> ControlFlow<()> {
        self.send(Ok(Item::IndexWorktree(entry.into())))
    }
}

impl Collect {
    fn send(&mut self, item: Result<Item>) -> ControlFlow<()> {
        #[cfg(feature = "parallel")]
        if self.tx.send(Event::Item(item)).is_err() {
            return ControlFlow::Break(());
        }
        #[cfg(not(feature = "parallel"))]
        self.items.push(item);
        ControlFlow::Continue(())
    }
}
