use std::{
    collections::{BTreeMap, HashSet, VecDeque},
    ffi::OsStr,
    ops::{Deref, Range},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU16, Ordering},
    },
    time::{Duration, Instant},
};

use gix_error::{ErrorExt, Message, Result};

use crate::store::{IndexCtx, RefreshMode, handle, types};

pub(crate) struct Snapshot {
    /// Loaded indices, initially largest first. A hit moves its index to the front.
    pub(crate) indices: Vec<handle::IndexLookup>,
    /// The catalog index these pack lookups and loose databases belong to.
    pub(crate) index: Arc<SlotMapIndex>,
    /// remember what this state represents and to compare to other states.
    pub(crate) marker: types::SlotIndexMarker,
}

pub(crate) struct IndexCursor {
    first: Range<usize>,
    remaining: Vec<Range<usize>>,
}

impl IndexCursor {
    pub(crate) fn ranges(self) -> impl Iterator<Item = Range<usize>> {
        std::iter::once(self.first).chain(self.remaining)
    }
}

// Keep the first pass on the slice iterator. Only a retry needs to select unsearched ranges.
macro_rules! scan_indices {
    ($cursor:ident, $indices:expr, $iter:ident, $($label:lifetime:)? for $item:pat => $body:block) => {
        let cursor: Option<$crate::store::load_index::IndexCursor> = $cursor.take();
        if let Some(cursor) = cursor {
            for range in cursor.ranges() {
                $($label:)? for $item in (range.start..).zip(($indices)[range].$iter()) $body
            }
        } else {
            $($label:)? for $item in ($indices).$iter().enumerate() $body
        }
    };
}
pub(crate) use scan_indices;

impl Snapshot {
    /// If the catalog still matches, scan only new indices and reuse the loose miss.
    #[cold]
    pub(crate) fn resume_after_miss(&mut self, next: Snapshot) -> Option<IndexCursor> {
        let previous = std::mem::replace(self, next);
        if !Arc::ptr_eq(&previous.index, &self.index) {
            return None;
        }
        let start = previous
            .indices
            .iter()
            .zip(&self.indices)
            .take_while(|(a, b)| a.same_index(b))
            .count();
        let mut first = start..self.indices.len();
        let mut remaining = Vec::<Range<usize>>::new();
        if start < previous.indices.len() {
            // A move-to-front, an eager multi-pack index or a repaired slot can break the common prefix.
            let searched = previous.indices[start..]
                .iter()
                .map(|idx| (idx.slot_id, idx))
                .collect::<BTreeMap<_, _>>();
            first.end = start;
            for (pos, idx) in (start..).zip(&self.indices[start..]) {
                if searched.get(&idx.slot_id).is_some_and(|old| old.same_index(idx)) {
                    continue;
                }
                let range = remaining.last_mut().unwrap_or(&mut first);
                if range.end == pos {
                    range.end += 1;
                } else if range.start == range.end {
                    *range = pos..pos + 1;
                } else {
                    remaining.push(pos..pos + 1);
                }
            }
        }
        Some(IndexCursor { first, remaining })
    }

    /// Return whether this snapshot observes a different store state than `marker`.
    /// Loading or refreshing indices can change it; reordering indices within the snapshot does not.
    pub(crate) fn store_state_changed_since(&self, marker: types::SlotIndexMarker) -> bool {
        self.marker.generation != marker.generation || self.marker.state_id != marker.state_id
    }

    /// Move the index at `idx`, which just answered a lookup, to the front, and the ones before it back by one slot.
    ///
    /// Swapping it with the front index instead would move that one to where the answer came from, so lookups that
    /// alternate between a few indices, like the two sides of a tree diff, would keep probing everything in between.
    #[inline(always)]
    pub(crate) fn move_to_front(&mut self, idx: usize) {
        // For the first few slots, adjacent swaps are cheaper than the `memmove()` of `rotate_right()`.
        if idx < 8 {
            for i in (0..idx).rev() {
                self.indices.swap(i, i + 1);
            }
        } else {
            self.indices[..=idx].rotate_right(1);
        }
    }
}

use crate::store::types::{Catalog, Generation, IndexAndPacks, MutableIndexAndPack, SlotMapIndex};

/// Expose the original error as a source so its metadata survives sharing.
#[derive(Debug)]
struct SharedRefresh(Arc<gix_error::Error>);

impl std::fmt::Display for SharedRefresh {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self.0.as_ref(), f)
    }
}

impl std::error::Error for SharedRefresh {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.0.as_ref())
    }
}

impl super::Store {
    /// Load all indices, refreshing from disk only if needed.
    pub(crate) fn load_all_indices(&self) -> Result<Snapshot> {
        let mut snapshot = self.collect_snapshot();
        while let Some(new_snapshot) = self.load_one_index(IndexCtx {
            refresh_mode: RefreshMode::Never,
            force_refresh: false,
            marker: snapshot.marker,
            loose_compression: self.loose_compression,
        })? {
            snapshot = new_snapshot;
        }
        Ok(snapshot)
    }

    /// If `None` is returned, there is new indices and the caller should give up. This is a possibility even if it's allowed to refresh
    /// as here might be no change to pick up.
    pub(crate) fn load_one_index(
        &self,
        IndexCtx {
            refresh_mode,
            force_refresh,
            marker,
            loose_compression,
        }: IndexCtx,
    ) -> Result<Option<Snapshot>> {
        let catalog = self.state.catalog.load_full();
        let index = &catalog.index;
        if !index.is_initialized() {
            let snapshot = self.consolidate_with_disk_state(
                true,  /* needs_init */
                false, /* load one new index */
                loose_compression,
                None,
            )?;
            return Ok(snapshot.or_else(|| self.collect_snapshot_if_marker_changed(marker)));
        }

        if marker.generation != index.generation || marker.state_id != index.state_id() {
            // We have a more recent state already, provide it.
            Ok(Some(self.collect_snapshot()))
        } else {
            // always compare to the latest state
            // Nothing changed in the meantime, try to load another index…
            let loaded = self.load_next_index(catalog);
            if loaded.as_ref().is_ok_and(|loaded| *loaded) {
                Ok(Some(self.collect_snapshot()))
            } else {
                // A failed index must not hide healthy packs published since the previous refresh.
                let cooldown = match refresh_mode {
                    RefreshMode::AfterDuration(max_age) if !force_refresh => Some(max_age),
                    _ => None,
                };
                let snapshot = match refresh_mode {
                    RefreshMode::Never => None,
                    _ if cooldown.is_some_and(|max_age| {
                        Self::last_refresh_is_younger_than(
                            self.now(),
                            &self.state.last_successful_disk_state_consolidation.lock(),
                            max_age,
                        )
                    }) =>
                    {
                        #[cfg(feature = "test-support")]
                        self.debug(crate::store::init::debug::Point::RefreshThrottled);
                        None
                    }
                    RefreshMode::AfterAllIndicesLoaded | RefreshMode::AfterDuration(_) => {
                        if let Some(snapshot) = self.collect_snapshot_if_marker_changed(marker) {
                            return Ok(Some(snapshot));
                        }
                        #[cfg(feature = "test-support")]
                        self.debug(crate::store::init::debug::Point::RefreshRequested);
                        self.consolidate_with_disk_state(
                            false, /* needs init */
                            true,  /* load one new index */
                            loose_compression,
                            cooldown,
                        )?
                    }
                }
                // Publishing can race the freshness check or a coalesced refresh.
                .or_else(|| self.collect_snapshot_if_marker_changed(marker));
                match snapshot {
                    Some(snapshot) => Ok(Some(snapshot)),
                    None => loaded.map(|_| None),
                }
            }
        }
    }

    fn collect_snapshot_if_marker_changed(&self, marker: types::SlotIndexMarker) -> Option<Snapshot> {
        let catalog = self.state.catalog.load();
        let index = &catalog.index;
        (marker.generation != index.generation || marker.state_id != index.state_id()).then(|| self.collect_snapshot())
    }

    /// Check the shared refresh timestamp.
    ///
    /// Refresh and invalidation take `write` before updating the timestamp. An eligible lookup
    /// rechecks the timestamp under `write` before scanning.
    fn last_refresh_is_younger_than(
        now: Instant,
        last_refresh: &parking_lot::MutexGuard<'_, Option<Instant>>,
        max_age: Duration,
    ) -> bool {
        last_refresh.as_ref().is_some_and(|last| {
            // A concurrent refresh can leave a timestamp newer than our clock sample.
            now.checked_duration_since(*last)
                .is_none_or(|elapsed| elapsed < max_age)
        })
    }

    /// load a new index (if not yet loaded), and return true if one was indeed loaded (leading to a `state_id()` change) of the current index.
    /// Note that interacting with the slot-map is inherently racy and we have to deal with it, being conservative in what we even try to load
    /// as our index might already be out-of-date as we try to use it to learn what's next.
    fn load_next_index(&self, mut catalog: Arc<Catalog>) -> Result<bool> {
        'retry_with_changed_index: loop {
            let index = &catalog.index;
            let previous_state_id = index.state_id();
            'retry_with_next_slot_index: loop {
                // Register before claiming a slot: otherwise another caller could see an
                // exhausted cursor before the claimed load becomes observable.
                let ongoing_operation = IncOnNewAndDecOnDrop::new(&index.num_indices_currently_being_loaded);
                match index
                    .next_index_to_load
                    .try_update(Ordering::SeqCst, Ordering::SeqCst, |current| {
                        (current != index.slot_indices.len()).then_some(current + 1)
                    }) {
                    Ok(slot_map_index) => {
                        // This slot-map index is in bounds and was only given to us.
                        let _ongoing_operation = ongoing_operation;
                        let slot_id = index.slot_indices[slot_map_index];
                        #[cfg(feature = "test-support")]
                        self.debug(crate::store::init::debug::Point::IndexLoadClaimed {
                            slot: slot_id,
                            active_loads: index.num_indices_currently_being_loaded.load(Ordering::SeqCst),
                        });
                        let slot = &catalog.slots[slot_id];
                        let _lock = slot.write.lock();
                        #[cfg(feature = "test-support")]
                        self.debug(crate::store::init::debug::Point::IndexSlotLocked { slot: slot_id });
                        if slot.generation.load(Ordering::SeqCst) > index.generation {
                            // There is a disk consolidation in progress which just overwrote a slot that could be disposed with some other
                            // index, one we didn't intend to load.
                            // Continue with the next slot index in the hope there is something else we can do…
                            continue 'retry_with_next_slot_index;
                        }
                        let mut bundle = slot.files.load_full();
                        let bundle_mut = Arc::make_mut(&mut bundle);
                        if let Some(files) = bundle_mut.as_mut() {
                            // these are always expected to be set, unless somebody raced us. We handle this later by retrying.
                            let res = {
                                let res = files.load_index(self.state.object_hash);
                                slot.files.store(bundle);
                                index.loaded_indices.fetch_add(1, Ordering::SeqCst);
                                #[cfg(feature = "test-support")]
                                self.debug(crate::store::init::debug::Point::IndexLoadCompleted {
                                    slot: slot_id,
                                    outcome: if res.is_ok() {
                                        crate::store::init::debug::LoadOutcome::Success
                                    } else {
                                        crate::store::init::debug::LoadOutcome::Failure
                                    },
                                });
                                res
                            };
                            match res {
                                Ok(_) => {
                                    break 'retry_with_next_slot_index;
                                }
                                Err(_) => continue 'retry_with_next_slot_index,
                            }
                        }
                    }
                    Err(_nothing_more_to_load) => {
                        drop(ongoing_operation);
                        #[cfg(feature = "test-support")]
                        self.debug(crate::store::init::debug::Point::IndexLoadWaiting);
                        // There can be contention as many threads start working at the same time and take all the
                        // slots to load indices for. Some threads might just be left-over and have to wait for something
                        // to change.
                        // TODO: potentially hot loop - could this be a condition variable?
                        while index.num_indices_currently_being_loaded.load(Ordering::SeqCst) != 0 {
                            std::thread::yield_now();
                        }
                        break 'retry_with_next_slot_index;
                    }
                }
            }
            // Let callers search newly loaded indices before reporting failures from other slots.
            let retry = if previous_state_id == index.state_id() {
                self.retry_failed_index(&catalog)
            } else {
                Ok(true)
            };
            if previous_state_id == index.state_id() {
                let potentially_new_catalog = self.state.catalog.load_full();
                if Arc::ptr_eq(&potentially_new_catalog, &catalog) {
                    // No newly usable index remains; report any deferred load failure.
                    return retry;
                } else {
                    // the index changed, worth trying again
                    catalog = potentially_new_catalog;
                    continue 'retry_with_changed_index;
                }
            } else {
                // something inarguably changed, probably an index was loaded. 'probably' because we consider failed loads valid attempts,
                // even they don't change anything for the caller which would then do a round for nothing.
                return Ok(true);
            }
        }
    }

    fn retry_failed_index(&self, catalog: &Catalog) -> Result<bool> {
        let index = &catalog.index;
        let claimed = index.next_index_to_load.load(Ordering::SeqCst);
        let mut first_error = None;
        for &slot_id in index.slot_indices.iter().take(claimed) {
            let slot = &catalog.slots[slot_id];
            // A claimed slot still publishes Unloaded while its loader holds the lock.
            if !Option::as_ref(&slot.files.load()).is_some_and(IndexAndPacks::index_is_failed) {
                continue;
            }
            #[cfg(feature = "test-support")]
            self.debug(crate::store::init::debug::Point::IndexRetrySlotLocking { slot: slot_id });
            let _lock = slot.write.lock();
            if slot.generation.load(Ordering::SeqCst) > index.generation {
                continue;
            }
            let mut bundle = slot.files.load_full();
            let Some(files) = Arc::make_mut(&mut bundle).as_mut() else {
                continue;
            };
            if let Some(err) = files.unchanged_index_load_error() {
                first_error.get_or_insert(err);
                continue;
            }
            if !files.index_is_failed() {
                continue;
            }
            let res = files.load_index(self.state.object_hash);
            slot.files.store(bundle);
            if res.is_ok() {
                index.loaded_indices.fetch_add(1, Ordering::SeqCst);
            }
            #[cfg(feature = "test-support")]
            self.debug(crate::store::init::debug::Point::IndexLoadCompleted {
                slot: slot_id,
                outcome: if res.is_ok() {
                    crate::store::init::debug::LoadOutcome::Success
                } else {
                    crate::store::init::debug::LoadOutcome::Failure
                },
            });
            match res {
                Ok(()) => return Ok(true),
                Err(err) => {
                    first_error.get_or_insert(err);
                }
            }
        }
        match first_error {
            Some(err) => Err(err.raise()),
            None => Ok(false),
        }
    }

    /// Refresh the catalog from disk, reusing unchanged resource nodes.
    /// `load_new_index` is an optimization to provide one newly loaded index after refreshing the catalog.
    /// `cooldown` is the minimum time since the last successful refresh before another scan can start.
    /// Capacity failures include [metadata](gix_error::Error::metadata()) `current` (unsigned slot count), `needed`
    /// (unsigned additional slots), or `limit` (unsigned maximum generation).
    pub(crate) fn consolidate_with_disk_state(
        &self,
        needs_init: bool,
        load_new_index: bool,
        loose_compression: gix_zlib::Compression,
        cooldown: Option<std::time::Duration>,
    ) -> Result<Option<Snapshot>> {
        let stale_marks = self.state.num_disk_state_stale_marks.load(Ordering::Acquire);
        let completed_refreshes = self
            .state
            .num_disk_state_consolidations_completed
            .load(Ordering::Acquire);
        #[cfg(feature = "test-support")]
        self.debug(crate::store::init::debug::Point::RefreshCompletionObserved);
        let previous_catalog = self.state.catalog.load_full();

        // IMPORTANT: get a lock after we recorded the previous state.
        #[cfg(feature = "test-support")]
        self.debug(crate::store::init::debug::Point::RefreshLocking);
        let write = self.state.write.lock();
        #[cfg(feature = "test-support")]
        self.debug(crate::store::init::debug::Point::RefreshLockAcquired);
        let objects_directory = self.path();

        // Now we know the catalog isn't going to change anymore, even though threads might still load indices in the meantime.
        let catalog = self.state.catalog.load_full();
        let index = Arc::clone(&catalog.index);
        let current_completed_refreshes = self
            .state
            .num_disk_state_consolidations_completed
            .load(Ordering::Acquire);
        let stale_marks_unchanged = stale_marks == self.state.num_disk_state_stale_marks.load(Ordering::Acquire);
        if completed_refreshes != current_completed_refreshes && stale_marks_unchanged {
            let last_error = self.state.last_disk_state_consolidation_error.lock();
            if let Some((generation, error)) = last_error.as_ref()
                && *generation == current_completed_refreshes
            {
                return Err(SharedRefresh(Arc::clone(error)).raise());
            }
            return Ok((!Arc::ptr_eq(&previous_catalog, &catalog)).then(|| self.collect_snapshot()));
        }
        if !Arc::ptr_eq(&previous_catalog, &catalog) && stale_marks_unchanged {
            // Someone else took the lock before and changed the catalog. Return it without doing any additional work.
            return Ok(Some(self.collect_snapshot()));
        }

        let was_uninitialized = !index.is_initialized();

        // We might not be able to detect by pointer if the state changed, as this itself is racy. So we keep track of double-initialization
        // using a flag, which means that if `needs_init` was true we saw the index uninitialized once, but now that we are here it's
        // initialized meaning that somebody was faster, and we couldn't detect it by comparisons to the index.
        // If so, make sure we collect the snapshot instead of returning None in case nothing actually changed, which is likely with a
        // race like this.
        if !was_uninitialized && needs_init {
            return Ok(Some(self.collect_snapshot()));
        }
        // A refresh can finish after the lookup checks the cooldown and before we sample completion.
        if cooldown.is_some_and(|max_age| {
            Self::last_refresh_is_younger_than(
                self.now(),
                &self.state.last_successful_disk_state_consolidation.lock(),
                max_age,
            )
        }) {
            return Ok(None);
        }
        self.state.num_disk_state_consolidation.fetch_add(1, Ordering::Relaxed);
        #[cfg(feature = "test-support")]
        self.debug(crate::store::init::debug::Point::RefreshScanStarted);

        let alternates = match crate::alternate::resolve(objects_directory.to_owned(), &self.state.current_dir) {
            Ok(alternates) => alternates,
            Err(err) => return self.finish_refresh(current_completed_refreshes, Err(err)),
        };
        let db_paths: Vec<_> = std::iter::once(objects_directory.to_owned())
            .chain(alternates)
            .collect();

        // turn db paths into loose object databases. Reuse what's there, but only if it is in the right order.
        let loose_dbs = if was_uninitialized
            || db_paths.len() != index.loose_dbs.len()
            || db_paths
                .iter()
                .zip(index.loose_dbs.iter().map(|ldb| &ldb.path))
                .any(|(lhs, rhs)| lhs != rhs)
        {
            Arc::new(
                db_paths
                    .iter()
                    .map(|path| {
                        crate::loose::Store::at_opts(
                            path,
                            self.state.object_hash,
                            crate::loose::Options {
                                compression: loose_compression,
                                shared_repository_permissions: self.shared_repository_permissions,
                                sync_method: self.sync_method,
                                max_decode_workspace_bytes: self.state.decode_limits.max_decode_workspace_bytes,
                            },
                        )
                    })
                    .collect::<Vec<_>>(),
            )
        } else {
            Arc::clone(&index.loose_dbs)
        };

        let indices_by_size = match Self::collect_indices_sorted_by_size(
            db_paths,
            index.slot_indices.len().into(),
            self.state.use_multi_pack_index.then_some(self.state.object_hash),
        ) {
            Ok(indices) => indices,
            Err(err) => return self.finish_refresh(current_completed_refreshes, Err(err)),
        };
        let mut slots = Arc::clone(&catalog.slots);
        let mut idx_by_index_path: BTreeMap<_, _> = index
            .slot_indices
            .iter()
            .filter_map(|&idx| {
                let f = &slots[idx];
                Option::as_ref(&f.files.load()).map(|f| (f.index_path().to_owned(), idx))
            })
            .collect();

        let mut new_slot_map_indices = Vec::new(); // these indices into the slot map still exist there/didn't change
        let mut index_paths_to_add = if was_uninitialized {
            VecDeque::with_capacity(indices_by_size.len())
        } else {
            Default::default()
        };

        // Figure out this number based on what we see while handling the existing indices
        let mut num_loaded_indices = 0;
        let mut needs_index_reload = false;
        for (index_info, _) in indices_by_size {
            match idx_by_index_path.remove(index_info.path()) {
                Some(slot_idx) => {
                    let slot = &slots[slot_idx];
                    let files_guard = slot.files.load();
                    let Some(files) = Option::as_ref(&files_guard) else {
                        index_paths_to_add.push_back(index_info);
                        continue;
                    };
                    if index_info.is_multi_index() && files.multi_index_checksum() != index_info.multi_index_checksum()
                    {
                        drop(files_guard);
                        // Publish the replacement through the new catalog. Existing snapshots retain the old resource node.
                        let replacement = Arc::new(MutableIndexAndPack::default());
                        Self::set_slot_to_index(&write, &replacement, index_info, index.generation);
                        Arc::make_mut(&mut slots)[slot_idx] = replacement;
                        num_loaded_indices += 1;
                        new_slot_map_indices.push(slot_idx);
                    } else {
                        let (is_loaded, changed) =
                            match Self::assure_slot_matches_index(&write, slot, index_info, index.generation) {
                                Ok(outcome) => outcome,
                                Err(index_info) => {
                                    index_paths_to_add.push_back(index_info);
                                    continue;
                                }
                            };
                        if is_loaded {
                            num_loaded_indices += 1;
                        }
                        needs_index_reload |= changed;
                        new_slot_map_indices.push(slot_idx);
                    }
                }
                None => index_paths_to_add.push_back(index_info),
            }
        }
        let num_indices_needed = new_slot_map_indices.len() + index_paths_to_add.len();
        let slot_limit = self.state.slot_limit.unwrap_or(usize::MAX);
        if num_indices_needed > slot_limit {
            return self.finish_refresh(
                current_completed_refreshes,
                Err(Message::new("The object database has too few index slots")
                    .with("current", slots.len())
                    .with("needed", num_indices_needed - slots.len())
                    .raise()),
            );
        }
        if num_indices_needed > slots.len() {
            let additional_slots = num_indices_needed - slots.len();
            Arc::make_mut(&mut slots)
                .extend(std::iter::repeat_with(|| Arc::new(MutableIndexAndPack::default())).take(additional_slots));
        }
        let mut next_possibly_free_index = index.slot_indices.iter().max().map_or(0, |idx| (idx + 1) % slots.len());
        let mut num_indices_checked = 0;
        let mut needs_generation_change = false;
        let mut slot_indices_to_remove: Vec<_> = idx_by_index_path.into_values().collect();
        while let Some(mut index_info) = index_paths_to_add.pop_front() {
            'increment_slot_index: loop {
                if num_indices_checked == slots.len() {
                    return self.finish_refresh(
                        current_completed_refreshes,
                        Err(Message::new("The object database has too few index slots")
                            .with("current", slots.len())
                            .with("needed", index_paths_to_add.len() + 1) // include the index just popped off
                            .raise()),
                    );
                }
                // Don't allow duplicate indicates, we need a 1:1 mapping.
                if new_slot_map_indices.contains(&next_possibly_free_index) {
                    next_possibly_free_index = (next_possibly_free_index + 1) % slots.len();
                    num_indices_checked += 1;
                    continue 'increment_slot_index;
                }
                let slot_index = next_possibly_free_index;
                let slot = &slots[slot_index];
                next_possibly_free_index = (next_possibly_free_index + 1) % slots.len();
                num_indices_checked += 1;
                match Self::try_set_index_slot(&write, slot, index_info, index.generation) {
                    Ok(dest_was_empty) => {
                        new_slot_map_indices.push(slot_index);
                        if !dest_was_empty {
                            slot_indices_to_remove.retain(|idx| *idx != slot_index);
                            needs_generation_change = true;
                        }
                        break 'increment_slot_index;
                    }
                    Err(unused_index_info) => index_info = unused_index_info,
                }
                // This isn't racy as it's only us who can change the Option::Some/None state of a slot.
            }
        }
        assert_eq!(
            index_paths_to_add.len(),
            0,
            "By this time we have assigned all new files to slots"
        );

        let generation = if needs_generation_change {
            match index.generation.checked_add(1) {
                Some(generation) => generation,
                None => {
                    // A wrapped generation could return an object from the wrong pack.
                    return self.finish_refresh(
                        current_completed_refreshes,
                        Err(Message::new("Cannot advance the object database generation")
                            .with("limit", Generation::MAX)
                            .raise()),
                    );
                }
            }
        } else {
            index.generation
        };
        let index_unchanged = Arc::ptr_eq(&slots, &catalog.slots)
            && generation == index.generation
            && index.slot_indices == new_slot_map_indices
            && !needs_index_reload;
        let new_index = if !index_unchanged || loose_dbs != index.loose_dbs {
            Arc::new(SlotMapIndex {
                slot_indices: new_slot_map_indices,
                loose_dbs,
                generation,
                // if there was a prior generation, some indices might already be loaded. But we deal with it by trying to load the next index then,
                // until we find one.
                next_index_to_load: if index_unchanged {
                    Arc::clone(&index.next_index_to_load)
                } else {
                    Default::default()
                },
                loaded_indices: if index_unchanged {
                    Arc::clone(&index.loaded_indices)
                } else {
                    Arc::new(num_loaded_indices.into())
                },
                num_indices_currently_being_loaded: Default::default(),
            })
        } else {
            Arc::clone(&index)
        };
        if !Arc::ptr_eq(&new_index, &index) || !Arc::ptr_eq(&slots, &catalog.slots) {
            self.state.catalog.store(Arc::new(Catalog {
                index: Arc::clone(&new_index),
                slots: Arc::clone(&slots),
            }));
            #[cfg(feature = "test-support")]
            self.debug(crate::store::init::debug::Point::IndexStatePublished);
        }

        // Remove deleted items only after publishing the catalog which no longer references them.
        for slot in slot_indices_to_remove.into_iter().map(|idx| &slots[idx]) {
            let _lock = slot.write.lock();
            let mut files = slot.files.load_full();
            let files_mut = Arc::make_mut(&mut files);
            // Set the generation before changing the value so readers of old generations refresh instead of observing replacement data.
            slot.generation.store(generation, Ordering::SeqCst);
            *files_mut = None;
            slot.files.store(files);
        }

        let new_catalog = self.state.catalog.load_full();
        let new_index = &new_catalog.index;
        let snapshot = if index.state_id() == new_index.state_id() {
            // there was no change, and nothing was loaded in the meantime, reflect that in the return value to not get into loops.
            None
        } else {
            if load_new_index {
                // Search the refreshed sources first; failed slots retain their errors for a later miss.
                let _ = self.load_next_index(new_catalog);
            }
            Some(self.collect_snapshot())
        };
        if !was_uninitialized {
            *self.state.last_successful_disk_state_consolidation.lock() = Some(self.now());
        }
        self.finish_refresh(current_completed_refreshes, Ok(snapshot))
    }

    fn finish_refresh<T>(&self, previous_completion: usize, result: Result<T>) -> Result<T> {
        let completion = previous_completion + 1;
        match result {
            Ok(value) => {
                *self.state.last_disk_state_consolidation_error.lock() = None;
                self.state
                    .num_disk_state_consolidations_completed
                    .store(completion, Ordering::Release);
                #[cfg(feature = "test-support")]
                self.debug(crate::store::init::debug::Point::RefreshScanCompleted {
                    outcome: crate::store::init::debug::LoadOutcome::Success,
                });
                Ok(value)
            }
            Err(err) => {
                let err = Arc::new(err);
                *self.state.last_disk_state_consolidation_error.lock() = Some((completion, Arc::clone(&err)));
                self.state
                    .num_disk_state_consolidations_completed
                    .store(completion, Ordering::Release);
                #[cfg(feature = "test-support")]
                self.debug(crate::store::init::debug::Point::RefreshScanCompleted {
                    outcome: crate::store::init::debug::LoadOutcome::Failure,
                });
                Err(SharedRefresh(err).raise())
            }
        }
    }

    /// Read failures include [metadata](gix_error::Error::metadata()) `path` (native directory or index path).
    pub(crate) fn collect_indices_sorted_by_size(
        db_paths: Vec<PathBuf>,
        initial_capacity: Option<usize>,
        multi_pack_index_object_hash: Option<gix_hash::Kind>,
    ) -> Result<Vec<(Either, u64)>> {
        let mut indices_by_size = Vec::with_capacity(initial_capacity.unwrap_or_default());
        for db_path in db_paths {
            let packs = db_path.join("pack");
            let entries = match std::fs::read_dir(&packs) {
                Ok(e) => e,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
                Err(err) => {
                    return Err(err.and_raise(Message::new("Could not read pack directory").with("path", packs)));
                }
            };
            let indices = entries
                .filter_map(std::result::Result::ok)
                .filter_map(|e| e.metadata().map(|md| (e.path(), md)).ok())
                .filter(|(_, md)| md.file_type().is_file())
                .filter(|(p, _)| {
                    let ext = p.extension();
                    (ext == Some(OsStr::new("idx")) && p.with_extension("pack").is_file())
                        || (multi_pack_index_object_hash.is_some() && ext.is_none() && is_multipack_index(p))
                })
                .map(|(p, md)| (p, md.len()))
                .collect::<Vec<_>>();

            let multi_index_info = multi_pack_index_object_hash.and_then(|hash| {
                indices.iter().find_map(|(p, size)| {
                    is_multipack_index(p)
                        .then(|| {
                            // we always open the multi-pack here to be able to remove indices
                            gix_pack::multi_index::File::at(p)
                                .ok()
                                .filter(|midx| midx.object_hash() == hash)
                                .map(|midx| (midx, *size))
                        })
                        .flatten()
                })
            });
            if let Some((multi_index, flen)) = multi_index_info {
                let index_names_in_multi_index: HashSet<_> = multi_index
                    .index_names()
                    .iter()
                    .map(std::path::PathBuf::as_path)
                    .collect();
                let mut indices_not_in_multi_index: Vec<(Either, _)> = indices
                    .into_iter()
                    .filter_map(|(path, size)| {
                        (path != multi_index.path()
                            && !index_names_in_multi_index
                                .contains(Path::new(path.file_name().expect("file name present"))))
                        .then_some((Either::IndexPath(path), size))
                    })
                    .collect();
                indices_not_in_multi_index.insert(0, (Either::MultiIndexFile(Arc::new(multi_index)), flen));
                indices_by_size.extend(indices_not_in_multi_index);
            } else {
                indices_by_size.extend(
                    indices
                        .into_iter()
                        .filter_map(|(p, size)| (!is_multipack_index(&p)).then_some((Either::IndexPath(p), size))),
                );
            }
        }
        // Unlike libgit2, do not sort by modification date, but by size and put the biggest indices first. That way
        // the chance to hit an object should be higher. We leave it to the handle to sort by LRU.
        // Git itself doesn't change the order which may save time, but we want it to be stable which also helps some tests.
        // NOTE: this will work well for well-packed repos or those using geometric repacking, but force us to open a lot
        //       of files when dealing with new objects, as there is no notion of recency here as would be with unmaintained
        //       repositories. Different algorithms should be provided, like newest packs first, and possibly a mix of both
        //       with big packs first, then sorting by recency for smaller packs.
        //       We also want to implement `fetch.unpackLimit` to alleviate this issue a little.
        indices_by_size.sort_by(|l, r| l.1.cmp(&r.1).reverse());
        Ok(indices_by_size)
    }

    /// returns `Ok(dest_slot_was_empty)` if the copy could happen because dest-slot was actually free or disposable.
    fn try_set_index_slot(
        lock: &parking_lot::MutexGuard<'_, ()>,
        dest_slot: &MutableIndexAndPack,
        index_info: Either,
        current_generation: Generation,
    ) -> std::result::Result<bool, Either> {
        let (dest_slot_was_empty, generation) = match &**dest_slot.files.load() {
            Some(bundle) => {
                if bundle.index_path() == index_info.path() {
                    // it might be possible to see ourselves in case all slots are taken, but there are still a few more destination
                    // slots to look for.
                    return Err(index_info);
                }
                // Since we overwrite an existing slot, we have to increment the generation to prevent anyone from trying to use it while
                // before we are replacing it with a different value.
                // In detail:
                // We need to declare this to be the future to avoid anything in that slot to be returned to people who
                // last saw the old state. They will then try to get a new index which by that time, might be happening
                // in time so they get the latest one. If not, they will probably get into the same situation again until
                // it finally succeeds. Alternatively, the object will be reported unobtainable, but at least it won't return
                // some other object.
                (false, current_generation + 1)
            }
            None => (true, current_generation),
        };
        Self::set_slot_to_index(lock, dest_slot, index_info, generation);
        Ok(dest_slot_was_empty)
    }

    fn set_slot_to_index(
        _lock: &parking_lot::MutexGuard<'_, ()>,
        slot: &MutableIndexAndPack,
        index_info: Either,
        generation: Generation,
    ) {
        let _lock = slot.write.lock();
        let mut files = slot.files.load_full();
        let files_mut = Arc::make_mut(&mut files);
        // set the generation before we actually change the value, otherwise readers of old generations could observe the new one.
        // We rather want them to turn around here and update their index, which, by that time, might actually already be available.
        // If not, they would fail unable to load a pack or index they need, but that's preferred over returning wrong objects.
        // Safety: can't race as we hold the lock, have to set the generation beforehand to help avoid others to observe the value.
        slot.generation.store(generation, Ordering::SeqCst);
        *files_mut = Some(index_info.into_index_and_packs());
        slot.files.store(files);
    }

    /// Returns whether the index was left loaded and whether its file needs another load attempt.
    fn assure_slot_matches_index(
        _structural_lock: &parking_lot::MutexGuard<'_, ()>,
        slot: &MutableIndexAndPack,
        index_info: Either,
        current_generation: Generation,
    ) -> std::result::Result<(bool, bool), Either> {
        let _slot_lock = slot.write.lock();
        let mut files = slot.files.load_full();
        let Some(bundle) = Arc::make_mut(&mut files).as_mut() else {
            return Err(index_info);
        };
        assert_eq!(
            bundle.index_path(),
            index_info.path(),
            "Parallel writers cannot change the file the slot points to."
        );
        let (outcome, changed_slot) = if bundle.index_is_missing() || bundle.index_is_failed() {
            if bundle.index_failure_is_unchanged() {
                return Ok((false, false));
            }
            *bundle = index_info.into_index_and_packs();
            ((false, true), true)
        } else {
            let changed_slot = bundle.prepare_retry_if_available();
            ((bundle.index_is_loaded(), changed_slot), changed_slot)
        };
        if changed_slot {
            // Safety: the structural and slot locks keep the slot associated with the current generation while publishing it.
            slot.generation.store(current_generation, Ordering::SeqCst);
            slot.files.store(files);
        }
        Ok(outcome)
    }

    pub(crate) fn collect_snapshot(&self) -> Snapshot {
        // We don't observe changes-on-disk in our 'wait-for-load' loop.
        // That loop is meant to help assure the marker (which includes the amount of loaded indices) matches
        // the actual amount of indices we collect.
        let catalog = self.state.catalog.load();
        let index = &catalog.index;
        let slots = &catalog.slots;
        #[cfg(feature = "test-support")]
        let mut reported_wait = false;
        loop {
            if index.num_indices_currently_being_loaded.deref().load(Ordering::SeqCst) != 0 {
                #[cfg(feature = "test-support")]
                if !reported_wait {
                    self.debug(crate::store::init::debug::Point::SnapshotWaitingForIndexLoad);
                    reported_wait = true;
                }
                std::thread::yield_now();
                continue;
            }
            let marker = index.marker();
            let indices = if index.is_initialized() {
                index
                    .slot_indices
                    .iter()
                    .map(|idx| (*idx, &slots[*idx]))
                    .filter_map(|(id, file)| {
                        let lookup = match (**file.files.load()).as_ref()? {
                            types::IndexAndPacks::Index(bundle) => handle::SingleOrMultiIndex::Single {
                                index: bundle.index.loaded()?.clone(),
                                data: bundle.data.loaded().cloned(),
                                retained: false,
                            },
                            types::IndexAndPacks::MultiIndex(multi) => handle::SingleOrMultiIndex::Multi {
                                index: multi.multi_index.loaded()?.clone(),
                                data: multi.data.iter().map(|f| f.loaded().cloned()).collect(),
                                pack_id_to_index: multi
                                    .data
                                    .iter()
                                    .enumerate()
                                    .filter_map(|(idx, file)| {
                                        file.loaded()
                                            .map(|pack| (pack.id, idx as gix_pack::multi_index::PackIndex))
                                    })
                                    .collect(),
                                retained: vec![false; multi.data.len()],
                            },
                        };
                        handle::IndexLookup {
                            file: lookup,
                            slot: Arc::clone(file),
                            slot_id: id,
                        }
                        .into()
                    })
                    .collect()
            } else {
                Vec::new()
            };

            return Snapshot {
                indices,
                index: Arc::clone(index),
                marker,
            };
        }
    }
}

// Outside of this method we will never assign new slot indices.
fn is_multipack_index(path: &Path) -> bool {
    path.file_name() == Some(OsStr::new("multi-pack-index"))
}

struct IncOnNewAndDecOnDrop<'a>(&'a AtomicU16);
impl<'a> IncOnNewAndDecOnDrop<'a> {
    pub fn new(v: &'a AtomicU16) -> Self {
        v.fetch_add(1, Ordering::SeqCst);
        Self(v)
    }
}
impl Drop for IncOnNewAndDecOnDrop<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

pub(crate) enum Either {
    IndexPath(PathBuf),
    MultiIndexFile(Arc<gix_pack::multi_index::File>),
}

impl Either {
    fn path(&self) -> &Path {
        match self {
            Either::IndexPath(p) => p,
            Either::MultiIndexFile(f) => f.path(),
        }
    }

    fn into_index_and_packs(self) -> IndexAndPacks {
        match self {
            Either::IndexPath(path) => IndexAndPacks::new_single(path),
            Either::MultiIndexFile(file) => IndexAndPacks::new_multi_from_open_file(file),
        }
    }

    fn multi_index_checksum(&self) -> Option<gix_hash::ObjectId> {
        match self {
            Either::IndexPath(_) => None,
            Either::MultiIndexFile(file) => Some(file.checksum()),
        }
    }

    fn is_multi_index(&self) -> bool {
        matches!(self, Either::MultiIndexFile(_))
    }
}

impl Eq for Either {}

impl PartialEq<Self> for Either {
    fn eq(&self, other: &Self) -> bool {
        self.path().eq(other.path())
    }
}

impl PartialOrd<Self> for Either {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Either {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.path().cmp(other.path())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_skips_searched_indices_even_after_insertions_and_reordering() -> gix_error::TestResult {
        let dir = gix_testtools::scripted_fixture_read_only("make_overlapping_packs.sh")?;
        let handle = crate::at(dir.join(".git/objects"), gix_testtools::object_hash())?;
        let store = handle.store_ref();
        store.alternate_db_paths()?;
        let mut snapshot = store.collect_snapshot();
        for pos in 0..10 {
            let next = store
                .load_one_index(handle.index_ctx(snapshot.marker))?
                .expect("ten indices to load");
            let cursor = snapshot.resume_after_miss(next).expect("the catalog is unchanged");
            assert!(
                cursor.ranges().flatten().eq([pos]),
                "each pass probes just the new index"
            );
        }
        snapshot.indices.remove(4);
        snapshot.indices.remove(1);
        snapshot.move_to_front(3);
        let mut cursor = snapshot.resume_after_miss(store.collect_snapshot());
        let mut searched = Vec::new();
        scan_indices!(cursor, snapshot.indices, iter, for (idx, _) => { searched.push(idx) });
        assert!(
            searched == [1, 4],
            "concurrent loads can fill gaps before previously loaded indices"
        );
        searched.clear();
        scan_indices!(cursor, snapshot.indices, iter, for (idx, _) => { searched.push(idx) });
        assert!(
            searched.into_iter().eq(0..10),
            "restarting without a complete miss searches all indices"
        );
        Ok(())
    }

    #[test]
    fn loose_misses_only_apply_to_one_lookup_and_catalog() -> gix_error::TestResult {
        let dir = gix_testtools::scripted_fixture_read_only("make_overlapping_packs.sh")?;
        let handle = crate::at(dir.join("primary/objects"), gix_testtools::object_hash())?;
        let store = handle.store_ref();
        let mut snapshot = store.collect_snapshot();
        store.alternate_db_paths()?;
        let retry = snapshot.resume_after_miss(store.collect_snapshot());
        assert!(retry.is_none(), "a changed catalog requires a new loose probe");
        assert_eq!(
            snapshot.index.loose_dbs.len(),
            2,
            "a changed catalog makes both directories searchable"
        );
        let loaded = store.load_all_indices()?;
        assert!(
            snapshot.resume_after_miss(loaded).is_some(),
            "loading more indices doesn't require another filesystem probe"
        );
        Ok(())
    }

    #[test]
    fn shared_refresh_preserves_error_details() {
        let original = Arc::new(gix_error::retryable("refresh failed").with("current", 1usize).raise());
        let shared = SharedRefresh(Arc::clone(&original)).raise();
        assert!(
            shared.is_retryable(),
            "waiting handles retain the original classification"
        );
        assert_eq!(
            shared.metadata().collect::<Vec<_>>(),
            original.metadata().collect::<Vec<_>>(),
            "waiting handles retain the complete error metadata"
        );
    }

    #[test]
    fn a_vacant_recorded_slot_can_be_reconciled() {
        let structural_lock = parking_lot::Mutex::new(());
        let guard = structural_lock.lock();
        let slot = MutableIndexAndPack::default();

        let requeued = super::super::Store::assure_slot_matches_index(
            &guard,
            &slot,
            Either::IndexPath(PathBuf::from("reappeared.idx")),
            0,
        )
        .expect_err("a vacant slot returns its disk entry for reinstallation");
        assert_eq!(
            requeued.path(),
            Path::new("reappeared.idx"),
            "the scanned disk entry is preserved"
        );
    }
}
