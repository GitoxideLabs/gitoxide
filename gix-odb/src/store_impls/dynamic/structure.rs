use gix_error::Result;
use std::{path::PathBuf, sync::Arc};

use crate::{Store, types::IndexAndPacks};

/// A record of a structural element of an object database.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Record {
    /// A loose object database.
    LooseObjectDatabase {
        /// The root of the object database.
        objects_directory: PathBuf,
        /// The amount of object files.
        num_objects: usize,
    },
    /// A pack index file
    Index {
        /// The location of the index file,
        path: PathBuf,
        /// Whether or not the index is mapped into memory.
        state: IndexState,
    },
    /// A multi-index file
    MultiIndex {
        /// The location of the multi-index file,
        path: PathBuf,
        /// Whether or not the index is mapped into memory.
        state: IndexState,
    },
    /// An empty slot was encountered, this is possibly happening as the ODB changes during query with
    /// a file being removed.
    Empty,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
/// Possible stats of pack indices.
pub enum IndexState {
    /// The index is active in memory because a mapping exists.
    Loaded,
    /// The index couldn't be unloaded as it was still in use, but that can happen another time.
    ///
    /// Dynamic stores no longer produce this state because stable handles retain resources outside the current catalog.
    Disposable,
    /// The index isn't loaded/memory mapped.
    Unloaded,
}

impl Store {
    /// Mark the known disk state stale after the caller changed the object database.
    ///
    /// This makes the next miss eligible for a refresh and cached load failures eligible for retry.
    /// It performs no I/O and preserves successfully loaded mappings.
    /// Ongoing loads of current resources and refreshes finish first so they cannot overwrite this invalidation.
    pub fn mark_disk_state_stale(&self) {
        let _write = self.state.write.lock();
        let catalog = self.state.catalog.load();
        for &slot_id in &catalog.index.slot_indices {
            let slot = &catalog.slots[slot_id];
            let _slot_write = slot.write.lock();
            let mut files = slot.files.load_full();
            if let Some(files) = Arc::make_mut(&mut files).as_mut() {
                files.invalidate_load_errors();
            }
            slot.files.store(files);
        }
        *self.state.last_successful_disk_state_consolidation.lock() = None;
        self.state
            .num_disk_state_stale_marks
            .fetch_add(1, std::sync::atomic::Ordering::Release);
    }

    /// Return information about all files known to us as well as their loading state.
    ///
    /// Note that this call is expensive as it gathers additional information about loose object databases.
    /// Note that it may change as we collect information due to the highly volatile nature of the
    /// implementation. The likelihood of actual changes is low though as these still depend on something
    /// changing on disk and somebody reading at the same time.
    pub fn structure(&self) -> Result<Vec<Record>> {
        let _span = gix_trace::detail!("gix_odb::Store::structure()");
        let catalog = self.state.catalog.load();
        if !catalog.index.is_initialized() {
            self.consolidate_with_disk_state(true, false /*load one new index*/, self.loose_compression, None)?;
        }
        let catalog = self.state.catalog.load();
        let index = &catalog.index;
        let slots = &catalog.slots;
        let mut res: Vec<_> = index
            .loose_dbs
            .iter()
            .map(|db| Record::LooseObjectDatabase {
                objects_directory: db.path.clone(),
                num_objects: db.iter().count(),
            })
            .collect();

        for slot in index.slot_indices.iter().map(|idx| &slots[*idx]) {
            let files = slot.files.load();
            let record = match &**files {
                Some(index) => {
                    let state = if index.index_is_loaded() {
                        IndexState::Loaded
                    } else {
                        IndexState::Unloaded
                    };
                    match index {
                        IndexAndPacks::Index(b) => Record::Index {
                            path: b.index.path().into(),
                            state,
                        },
                        IndexAndPacks::MultiIndex(b) => Record::MultiIndex {
                            path: b.multi_index.path().into(),
                            state,
                        },
                    }
                }
                None => Record::Empty,
            };
            res.push(record);
        }
        Ok(res)
    }

    /// Provide a list of all `objects` directories of `alternate` object database paths.
    /// This list might be empty if there are no alternates.
    ///
    /// Read more about alternates in the documentation of the [`resolve`][crate::alternate::resolve()] function.
    pub fn alternate_db_paths(&self) -> Result<Vec<PathBuf>> {
        let catalog = self.state.catalog.load();
        if !catalog.index.is_initialized() {
            self.consolidate_with_disk_state(true, false /*load one new index*/, self.loose_compression, None)?;
        }
        let catalog = self.state.catalog.load();
        Ok(catalog
            .index
            .loose_dbs
            .iter()
            .skip(
                1, /* first odb is always the primary one, all the follows is alternates */
            )
            .map(|db| db.path.clone())
            .collect())
    }
}
