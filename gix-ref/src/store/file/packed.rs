use gix_error::{Result, ResultExt, message};

use std::path::PathBuf;

use crate::store_impl::{file, packed};

impl file::Store {
    /// Return a packed transaction ready to receive updates. Use this to create or update `packed-refs`.
    /// Note that if you already have a [`packed::Buffer`] then use its [`packed::Buffer::into_transaction()`] method instead.
    pub(crate) fn packed_transaction(&self, lock_mode: gix_lock::acquire::Fail) -> Result<packed::Transaction> {
        let lock = gix_lock::File::acquire(
            self.packed_refs_path(),
            lock_mode,
            None,
            self.shared_repository_permissions,
            None,
        )
        .or_raise(|| message("Could not lock packed refs"))?;
        // We 'steal' the possibly existing packed buffer which may safe time if it's already there and fresh.
        // If nothing else is happening, nobody will get to see the soon stale buffer either, but if so, they will pay
        // for reloading it. That seems preferred over always loading up a new one.
        Ok(packed::Transaction::new_from_pack_and_lock(
            self.assure_packed_refs_uptodate()?,
            lock,
            self.precompose_unicode,
            self.namespace.clone(),
        ))
    }

    /// Try to open a new packed buffer. It's not an error if it doesn't exist, but yields `Ok(None)`.
    ///
    /// Note that it will automatically be memory mapped if it exceeds the default threshold of 32KB.
    /// Change the threshold with [file::Store::set_packed_buffer_mmap_threshold()].
    pub fn open_packed_buffer(&self) -> Result<Option<packed::Buffer>> {
        match packed::Buffer::open(
            self.packed_refs_path(),
            self.packed_buffer_mmap_threshold,
            self.object_hash,
        ) {
            Ok(buf) => Ok(Some(buf)),
            Err(err) if err.is_not_found() => Ok(None),
            Err(err) => Err(err),
        }
    }

    /// Return a packed buffer with shared ownership. Reuse the cached buffer when the available file metadata
    /// still matches, including the device and inode on Unix. The returned buffer remains a snapshot across later changes.
    ///
    /// Use this to make successive calls to [`file::Store::try_find_packed()`]
    /// or obtain iterators using [`file::Store::iter_packed()`] in a way that assures the packed-refs content won't change.
    pub fn cached_packed_buffer(&self) -> Result<Option<file::packed::SharedBufferSnapshot>> {
        self.assure_packed_refs_uptodate()
    }

    /// Return the path at which packed-refs would usually be stored
    pub fn packed_refs_path(&self) -> PathBuf {
        self.common_dir_resolved().join("packed-refs")
    }

    pub(crate) fn packed_refs_lock_path(&self) -> PathBuf {
        let mut p = self.packed_refs_path();
        p.set_extension("lock");
        p
    }
}

/// An up-to-date snapshot of the packed refs buffer.
pub type SharedBufferSnapshot = gix_fs::SharedFileSnapshot<packed::Buffer>;

pub(crate) mod modifiable {
    use gix_error::Result;
    use gix_parallel::OwnShared;

    use crate::{file, packed};

    pub(crate) type MutableSharedBuffer = OwnShared<gix_fs::SharedFileSnapshotMut<packed::Buffer>>;

    impl file::Store {
        /// Forcefully reload the packed refs buffer from disk, clearing the cache if the file is absent.
        /// I/O errors identify the packed-refs file in their `path` metadata.
        pub fn force_refresh_packed_buffer(&self) -> Result {
            let path = self.packed_refs_path();
            self.packed.force_refresh(&path, gix_fs::Symlinks::Follow, |file| {
                self.read_packed_file(file, path.clone())
            })
        }

        pub(crate) fn assure_packed_refs_uptodate(&self) -> Result<Option<super::SharedBufferSnapshot>> {
            let path = self.packed_refs_path();
            self.packed.recent_snapshot(&path, gix_fs::Symlinks::Follow, |file| {
                self.read_packed_file(file, path.clone())
            })
        }

        fn read_packed_file(&self, file: std::fs::File, path: std::path::PathBuf) -> Result<Option<packed::Buffer>> {
            packed::Buffer::from_file(file, path, self.packed_buffer_mmap_threshold, self.object_hash).map(Some)
        }
    }
}
