use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU16, AtomicU32, AtomicUsize, Ordering},
    },
    time::SystemTime,
};

use arc_swap::ArcSwap;

/// An id to refer to an index file or a multipack index file
pub type IndexId = usize;
pub(crate) type StateId = u32;
pub(crate) type Generation = u32;
pub(crate) type AtomicGeneration = AtomicU32;

/// A way to indicate which pack indices we have seen already and which of them are loaded, along with an idea
/// of whether stored `PackId`s are still usable.
#[derive(Default, Copy, Clone, Debug)]
pub struct SlotIndexMarker {
    /// The generation the `loaded_until_index` belongs to. Indices of different generations are completely incompatible.
    /// This value changes once the internal representation is compacted, something that may happen only if there is no handle
    /// requiring stable pack indices.
    pub(crate) generation: Generation,
    /// A unique id identifying the index state as well as all loose databases we have last observed.
    /// If it changes in any way, the value is different.
    pub(crate) state_id: StateId,
}

/// A way to load and refer to a pack uniquely, namespaced by their indexing mechanism, aka multi-pack or not.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub struct PackId {
    /// This is the index in the slot map at which the packs index is located.
    pub(crate) index: IndexId,
    /// If the pack is in a multi-pack index, this additional index is the pack-index within the multi-pack index identified by `index`.
    pub(crate) multipack_index: Option<gix_pack::multi_index::PackIndex>,
}

impl PackId {
    /// Returns the maximum of indices we can represent.
    pub(crate) const fn max_indices() -> usize {
        (1 << 15) - 1
    }
    /// Returns the maximum of packs we can represent if stored in a multi-index.
    pub(crate) const fn max_packs_in_multi_index() -> gix_pack::multi_index::PackIndex {
        (1 << 16) - 1
    }
    /// Packs have a built-in identifier to make data structures simpler, and this method represents ourselves as such id
    /// to be convertible back and forth. We essentially compress ourselves into a u32.
    ///
    /// Bit 16 is a marker to tell us if it's a multi-pack or not, the ones before are the index file itself, the ones after
    /// are used to encode the pack index within the multi-pack.
    pub(crate) fn to_intrinsic_pack_id(self) -> gix_pack::data::Id {
        assert!(self.index < (1 << 15), "There shouldn't be more than 2^15 indices");
        match self.multipack_index {
            None => self.index as gix_pack::data::Id,
            Some(midx) => {
                assert!(
                    midx <= Self::max_packs_in_multi_index(),
                    "There shouldn't be more than 2^16 packs per multi-index"
                );
                (self.index as gix_pack::data::Id | (1 << 15)) | (midx << 16) as gix_pack::data::Id
            }
        }
    }

    pub(crate) fn from_intrinsic_pack_id(pack_id: gix_pack::data::Id) -> Self {
        if pack_id & (1 << 15) == 0 {
            PackId {
                index: (pack_id & 0x7fff) as IndexId,
                multipack_index: None,
            }
        } else {
            PackId {
                index: (pack_id & 0x7fff) as IndexId,
                multipack_index: Some(pack_id >> 16),
            }
        }
    }
}

/// An index that changes only if the packs directory changes and its contents is re-read.
#[derive(Default)]
pub struct SlotMapIndex {
    /// A refresh can append slots. Older snapshots share the same slots at the same indices.
    pub(crate) files: Arc<Vec<Arc<MutableIndexAndPack>>>,
    /// The index into the slot map at which we expect an index or pack file. Neither of these might be already loaded.
    pub(crate) slot_indices: Vec<usize>,
    /// A list of loose object databases as resolved by their alternates file in the `object_directory`.
    /// The first entry is this repository's directory for the loose file database.
    /// All other entries are the loose stores of alternates.
    /// It's in an Arc to be shared to Handles, but not to be shared across SlotMapIndices.
    pub(crate) loose_dbs: Arc<Vec<crate::loose::Store>>,

    /// A static value that doesn't ever change for a particular clone of this index.
    pub(crate) generation: Generation,
    /// The number of indices loaded thus far when the index of the slot map was last examined, which can change as new indices are loaded
    /// in parallel.
    /// Shared across SlotMapIndex instances of the same generation.
    pub(crate) next_index_to_load: Arc<AtomicUsize>,
    /// Incremented by one up to `slot_indices.len()` once an attempt to load an index completed.
    /// If a load failed, there will also be an increment.
    /// Shared across SlotMapIndex instances of the same generation.
    pub(crate) loaded_indices: Arc<AtomicUsize>,
    /// The amount of indices that are currently being loaded.
    /// Zero if no loading operation is currently happening, or more otherwise.
    pub(crate) num_indices_currently_being_loaded: Arc<AtomicU16>,
}

impl SlotMapIndex {
    pub(crate) fn state_id(self: &Arc<SlotMapIndex>) -> StateId {
        // We let the loaded indices take part despite not being part of our own snapshot.
        // This is to account for indices being loaded in parallel without actually changing the snapshot itself.
        let mut hash = crc32fast::Hasher::new();
        hash.update(&(Arc::as_ptr(self) as usize).to_be_bytes());
        hash.update(&self.loaded_indices.load(Ordering::SeqCst).to_be_bytes());
        hash.finalize()
    }

    pub(crate) fn marker(self: &Arc<SlotMapIndex>) -> SlotIndexMarker {
        SlotIndexMarker {
            generation: self.generation,
            state_id: self.state_id(),
        }
    }

    /// Returns true if we already know at least one loose object db, a sign of being initialized
    pub(crate) fn is_initialized(&self) -> bool {
        !self.loose_dbs.is_empty()
    }
}

#[derive(Clone)]
pub(crate) struct OnDiskFile<T: Clone> {
    /// The last known path of the file
    path: Arc<PathBuf>,
    state: OnDiskFileState<T>,
}

#[derive(Clone)]
pub(crate) enum OnDiskFileState<T: Clone> {
    /// The file is on disk and can be loaded from there.
    Unloaded,
    Loaded(T),
    /// The file was loaded, but appeared to be missing on disk after reconciling our state with what's on disk.
    /// As there were handles that required pack-id stability we had to keep the item to allow finding it on later
    /// lookups.
    Garbage(T),
    /// File is missing on disk and could not be loaded when we tried or turned missing after reconciling our state.
    Missing,
    /// Loading failed while the file had the recorded modification time and length.
    Failed {
        error: Arc<std::io::Error>,
        metadata: Option<(Option<SystemTime>, u64)>,
    },
}

impl<T: Clone> OnDiskFile<T> {
    fn metadata(&self) -> Option<(Option<SystemTime>, u64)> {
        let metadata = std::fs::metadata(&*self.path).ok()?;
        Some((metadata.modified().ok(), metadata.len()))
    }

    fn clone_error(error: &Arc<std::io::Error>) -> std::io::Error {
        #[derive(Debug)]
        struct SharedLoadError(Arc<std::io::Error>);

        impl std::fmt::Display for SharedLoadError {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                std::fmt::Display::fmt(&self.0, f)
            }
        }

        impl std::error::Error for SharedLoadError {
            fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
                Some(self.0.as_ref())
            }
        }

        std::io::Error::new(error.kind(), SharedLoadError(Arc::clone(error)))
    }

    fn error_depends_on_content(error: &std::io::Error) -> bool {
        matches!(
            error.kind(),
            std::io::ErrorKind::InvalidData | std::io::ErrorKind::UnexpectedEof
        ) || error
            .get_ref()
            .and_then(|source| source.downcast_ref::<gix_error::Error>())
            .is_some_and(|error| error.downcast_any_ref::<std::io::Error>().is_none())
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
    /// Return true if we hold a memory map of the file already.
    pub fn is_loaded(&self) -> bool {
        matches!(self.state, OnDiskFileState::Loaded(_) | OnDiskFileState::Garbage(_))
    }

    pub fn is_missing(&self) -> bool {
        matches!(self.state, OnDiskFileState::Missing)
    }

    pub fn is_failed(&self) -> bool {
        matches!(self.state, OnDiskFileState::Failed { .. })
    }

    fn failure_is_unchanged(&self) -> bool {
        matches!(&self.state, OnDiskFileState::Failed { metadata: Some(metadata), .. } if Some(*metadata) == self.metadata())
    }

    /// Return true if we are to be collected as garbage
    pub fn is_disposable(&self) -> bool {
        matches!(self.state, OnDiskFileState::Garbage(_) | OnDiskFileState::Missing)
    }

    /// If the file is missing, we don't consider this failure but instead return Ok(None) to allow recovery.
    /// when we know that loading is necessary. This also works around borrow check, which is a nice coincidence.
    pub fn load_with_recovery(&mut self, load: impl FnOnce(&Path) -> std::io::Result<T>) -> std::io::Result<Option<T>> {
        use OnDiskFileState::*;
        match &self.state {
            Loaded(v) | Garbage(v) => return Ok(Some(v.clone())),
            Missing => return Ok(None),
            Failed { error, metadata }
                if metadata.is_some() && Self::error_depends_on_content(error) && *metadata == self.metadata() =>
            {
                return Err(Self::clone_error(error));
            }
            Unloaded | Failed { .. } => {}
        }
        let metadata = self.metadata();
        match load(&self.path) {
            Ok(v) => {
                self.state = OnDiskFileState::Loaded(v.clone());
                Ok(Some(v))
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                self.state = OnDiskFileState::Missing;
                Ok(None)
            }
            Err(err) => {
                let error = Arc::new(err);
                self.state = Failed {
                    error: Arc::clone(&error),
                    metadata: metadata.filter(|before| Some(*before) == self.metadata()),
                };
                Err(Self::clone_error(&error))
            }
        }
    }

    pub fn loaded(&self) -> Option<&T> {
        use OnDiskFileState::*;
        match &self.state {
            Loaded(v) | Garbage(v) => Some(v),
            Unloaded | Missing | Failed { .. } => None,
        }
    }

    pub fn put_back(&mut self) {
        match std::mem::replace(&mut self.state, OnDiskFileState::Missing) {
            OnDiskFileState::Garbage(v) => self.state = OnDiskFileState::Loaded(v),
            OnDiskFileState::Missing => self.state = OnDiskFileState::Unloaded,
            other @ (OnDiskFileState::Loaded(_) | OnDiskFileState::Unloaded | OnDiskFileState::Failed { .. }) => {
                self.state = other;
            }
        }
    }

    pub fn trash(&mut self) {
        match std::mem::replace(&mut self.state, OnDiskFileState::Missing) {
            OnDiskFileState::Loaded(v) => self.state = OnDiskFileState::Garbage(v),
            other @ (OnDiskFileState::Garbage(_)
            | OnDiskFileState::Unloaded
            | OnDiskFileState::Missing
            | OnDiskFileState::Failed { .. }) => {
                self.state = other;
            }
        }
    }
}

#[derive(Clone)]
pub(crate) struct IndexFileBundle {
    pub index: OnDiskFile<Arc<gix_pack::index::File>>,
    pub data: OnDiskFile<Arc<gix_pack::data::File>>,
}

#[derive(Clone)]
pub(crate) struct MultiIndexFileBundle {
    pub multi_index: OnDiskFile<Arc<gix_pack::multi_index::File>>,
    pub data: Vec<OnDiskFile<Arc<gix_pack::data::File>>>,
}

#[derive(Clone)]
pub(crate) enum IndexAndPacks {
    Index(IndexFileBundle),
    /// Note that there can only be one multi-pack file per repository, but thanks to git alternates, there can be multiple overall.
    MultiIndex(MultiIndexFileBundle),
}

impl IndexAndPacks {
    pub(crate) fn index_path(&self) -> &Path {
        match self {
            IndexAndPacks::Index(index) => &index.index.path,
            IndexAndPacks::MultiIndex(index) => &index.multi_index.path,
        }
    }

    pub(crate) fn multi_index_checksum(&self) -> Option<gix_hash::ObjectId> {
        match self {
            IndexAndPacks::Index(_) => None,
            IndexAndPacks::MultiIndex(bundle) => bundle.multi_index.loaded().map(|index| index.checksum()),
        }
    }

    /// If we are garbage, put ourselves into the loaded state. Otherwise, put ourselves back to unloaded.
    pub(crate) fn put_back(&mut self) {
        match self {
            IndexAndPacks::Index(bundle) => {
                bundle.index.put_back();
                bundle.data.put_back();
            }
            IndexAndPacks::MultiIndex(bundle) => {
                bundle.multi_index.put_back();
                for data in &mut bundle.data {
                    data.put_back();
                }
            }
        }
    }

    // The inverse of `put_back()`, by trashing the content.
    pub(crate) fn trash(&mut self) {
        match self {
            IndexAndPacks::Index(bundle) => {
                bundle.index.trash();
                bundle.data.trash();
            }
            IndexAndPacks::MultiIndex(bundle) => {
                bundle.multi_index.trash();
                for data in &mut bundle.data {
                    data.trash();
                }
            }
        }
    }

    pub(crate) fn index_is_loaded(&self) -> bool {
        match self {
            Self::Index(bundle) => bundle.index.is_loaded(),
            Self::MultiIndex(bundle) => bundle.multi_index.is_loaded(),
        }
    }

    pub(crate) fn index_is_missing(&self) -> bool {
        match self {
            Self::Index(bundle) => bundle.index.is_missing(),
            Self::MultiIndex(bundle) => bundle.multi_index.is_missing(),
        }
    }

    pub(crate) fn index_is_failed(&self) -> bool {
        match self {
            Self::Index(bundle) => bundle.index.is_failed(),
            Self::MultiIndex(bundle) => bundle.multi_index.is_failed(),
        }
    }

    pub(crate) fn index_failure_is_unchanged(&self) -> bool {
        match self {
            Self::Index(bundle) => bundle.index.failure_is_unchanged(),
            Self::MultiIndex(bundle) => bundle.multi_index.failure_is_unchanged(),
        }
    }

    pub(crate) fn is_disposable(&self) -> bool {
        match self {
            Self::Index(bundle) => bundle.index.is_disposable() || bundle.data.is_disposable(),
            Self::MultiIndex(bundle) => {
                bundle.multi_index.is_disposable() || bundle.data.iter().any(OnDiskFile::is_disposable)
            }
        }
    }

    pub(crate) fn load_index(&mut self, object_hash: gix_hash::Kind) -> std::io::Result<()> {
        match self {
            IndexAndPacks::Index(bundle) => bundle
                .index
                .load_with_recovery(|path| {
                    gix_pack::index::File::at(path, object_hash)
                        .map(Arc::new)
                        .map_err(super::error_to_io)
                })
                .map(|_| ()),
            IndexAndPacks::MultiIndex(bundle) => {
                bundle.multi_index.load_with_recovery(|path| {
                    gix_pack::multi_index::File::at(path)
                        .map(Arc::new)
                        .map_err(super::error_to_io)
                })?;
                if let Some(multi_index) = bundle.multi_index.loaded() {
                    bundle.data = Self::index_names_to_pack_paths(multi_index);
                }
                Ok(())
            }
        }
    }

    pub(crate) fn new_single(index_path: PathBuf) -> Self {
        let data_path = index_path.with_extension("pack");
        Self::Index(IndexFileBundle {
            index: OnDiskFile {
                path: index_path.into(),
                state: OnDiskFileState::Unloaded,
            },
            data: OnDiskFile {
                path: data_path.into(),
                state: OnDiskFileState::Unloaded,
            },
        })
    }

    pub(crate) fn new_multi_from_open_file(multi_index: Arc<gix_pack::multi_index::File>) -> Self {
        let data = Self::index_names_to_pack_paths(&multi_index);
        Self::MultiIndex(MultiIndexFileBundle {
            multi_index: OnDiskFile {
                path: Arc::new(multi_index.path().to_owned()),
                state: OnDiskFileState::Loaded(multi_index),
            },
            data,
        })
    }

    fn index_names_to_pack_paths(
        multi_index: &gix_pack::multi_index::File,
    ) -> Vec<OnDiskFile<Arc<gix_pack::data::File>>> {
        let parent_dir = multi_index.path().parent().expect("parent present");
        multi_index
            .index_names()
            .iter()
            .map(|idx| OnDiskFile {
                path: parent_dir.join(idx.with_extension("pack")).into(),
                state: OnDiskFileState::Unloaded,
            })
            .collect()
    }
}

#[derive(Default)]
pub(crate) struct MutableIndexAndPack {
    pub(crate) files: ArcSwap<Option<IndexAndPacks>>,
    pub(crate) write: parking_lot::Mutex<()>,
    /// The generation required at least to read this slot. If these mismatch, the caller is likely referring to a now changed slot
    /// that has different content under the same id.
    /// Must only be changed when the write lock is held.
    pub(crate) generation: AtomicGeneration,
}

/// A snapshot about resource usage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Metrics {
    /// The total amount of handles which can be used to access object information.
    pub num_handles: usize,
    /// The amount of refreshes performed to reconcile with the ODB state on disk.
    pub num_refreshes: usize,
    /// The amount of indices that are currently open and will be returned to handles.
    pub open_reachable_indices: usize,
    /// The amount of reachable, known indices, which aren't opened yet.
    pub known_reachable_indices: usize,
    /// The amount of packs which are open in memory and will be returned to handles.
    pub open_reachable_packs: usize,
    /// The amount of packs that are reachable and will be returned to handles. They aren't open yet.
    pub known_packs: usize,
    /// The amount of slots which are empty.
    ///
    /// Over time these will fill, but they can be emptied as files are removed from disk.
    pub unused_slots: usize,
    /// Unreachable indices are still using slots, but aren't returned to new handles anymore unless they still happen to
    /// know their id.
    ///
    /// This allows to keep files available while they are still potentially required for operations like pack generation, despite
    /// the file on disk being removed or changed.
    pub unreachable_indices: usize,
    /// Equivalent to `unreachable_indices`, but for mapped packed data files
    pub unreachable_packs: usize,
    /// The amount of loose object databases currently available for object retrieval.
    ///
    /// There may be more than one if 'alternates' are used.
    pub loose_dbs: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cloned_load_errors_have_the_original_io_error_as_immediate_source() -> gix_error::TestResult {
        use std::error::Error as _;

        #[derive(Debug)]
        struct RootCause;

        impl std::fmt::Display for RootCause {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("root cause")
            }
        }
        impl std::error::Error for RootCause {}

        let dir = tempfile::tempdir()?;
        let path = dir.path().join("pack.idx");
        std::fs::write(&path, b"unchanged")?;
        let mut file: OnDiskFile<PathBuf> = OnDiskFile {
            path: Arc::new(path),
            state: OnDiskFileState::Unloaded,
        };
        for _attempt in 0..2 {
            let err = file
                .load_with_recovery(|_| Err(std::io::Error::new(std::io::ErrorKind::InvalidData, RootCause)))
                .expect_err("the loader always fails");
            let original = err
                .source()
                .and_then(|source| source.downcast_ref::<std::io::Error>())
                .expect("the immediate source is the original I/O error");
            assert_eq!(original.kind(), std::io::ErrorKind::InvalidData);
            assert!(
                original
                    .get_ref()
                    .is_some_and(|source| source.downcast_ref::<RootCause>().is_some()),
                "the original error retains its own source chain"
            );
        }
        Ok(())
    }

    #[test]
    fn replacement_during_failed_load_is_retried() -> gix_error::TestResult {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("pack");
        let replacement = dir.path().join("replacement");
        std::fs::write(&path, b"broken")?;
        std::fs::write(&replacement, b"valid replacement")?;
        let mut file = OnDiskFile {
            path: Arc::new(path),
            state: OnDiskFileState::Unloaded,
        };

        file.load_with_recovery(|path| {
            assert_eq!(std::fs::read(path)?, b"broken", "the load sees the malformed file");
            std::fs::rename(&replacement, path)?;
            Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "broken pack"))
        })
        .expect_err("the first load reports the old file's parse error");
        assert_eq!(
            file.load_with_recovery(|path| std::fs::read(path))?,
            Some(b"valid replacement".to_vec()),
            "the old error must not prevent opening the replacement"
        );
        Ok(())
    }

    mod pack_id {
        use super::PackId;

        #[test]
        fn to_intrinsic_roundtrip() {
            let single = PackId {
                index: (1 << 15) - 1,
                multipack_index: None,
            };
            let multi = PackId {
                index: (1 << 15) - 1,
                multipack_index: Some((1 << 16) - 1),
            };
            assert_eq!(PackId::from_intrinsic_pack_id(single.to_intrinsic_pack_id()), single);
            assert_eq!(PackId::from_intrinsic_pack_id(multi.to_intrinsic_pack_id()), multi);
        }

        #[test]
        #[should_panic]
        fn max_supported_index_count() {
            PackId {
                index: 1 << 15,
                multipack_index: None,
            }
            .to_intrinsic_pack_id();
        }
    }

    #[test]
    fn transient_io_failures_are_retried_without_content_changes() -> gix_error::TestResult {
        use gix_error::ErrorExt;

        let dir = tempfile::tempdir()?;
        let path = dir.path().join("pack");
        std::fs::write(&path, b"unchanged pack")?;
        for kind in [
            std::io::ErrorKind::PermissionDenied,
            std::io::ErrorKind::Interrupted,
            std::io::ErrorKind::WouldBlock,
            std::io::ErrorKind::Other,
        ] {
            for wrapped in [false, true] {
                let mut file = OnDiskFile {
                    path: Arc::new(path.clone()),
                    state: OnDiskFileState::Unloaded,
                };
                let metadata = file.metadata();
                let error = file
                    .load_with_recovery(|_| {
                        let error = std::io::Error::new(kind, "pack temporarily unavailable");
                        Err(if wrapped {
                            super::super::error_to_io(error.raise())
                        } else {
                            error
                        })
                    })
                    .expect_err("the first load reports its transient failure");
                assert_eq!(error.kind(), kind, "the original I/O error kind is preserved");
                assert_eq!(
                    file.load_with_recovery(|_| Ok(42))?,
                    Some(42),
                    "access can recover without changing the file contents"
                );
                assert_eq!(file.metadata(), metadata, "retrying needs no metadata change");
            }
        }
        Ok(())
    }

    #[test]
    fn unchanged_load_failures_are_not_retried() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("pack");
        std::fs::write(&path, b"broken")?;
        let mut file = OnDiskFile {
            path: Arc::new(path),
            state: OnDiskFileState::Unloaded,
        };
        let mut attempts = 0;

        for _ in 0..2 {
            let err = file
                .load_with_recovery(|_| {
                    attempts += 1;
                    Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "broken pack"))
                })
                .expect_err("an unchanged broken file remains unavailable");
            assert_eq!(
                err.kind(),
                std::io::ErrorKind::InvalidData,
                "the original error kind is preserved"
            );
        }
        assert_eq!(attempts, 1, "an unchanged file is opened only once");

        std::fs::write(file.path(), b"valid replacement")?;
        assert_eq!(
            file.load_with_recovery(|_| {
                attempts += 1;
                Ok(42)
            })?,
            Some(42),
            "changed file metadata permits another load"
        );
        assert_eq!(attempts, 2, "the replacement is opened once");
        Ok(())
    }
}
