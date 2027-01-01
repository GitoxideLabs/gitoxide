use crate::{File, Version, write};
use gix_error::{Result, ResultExt, message};
use gix_fs::SharedPermissions;

/// Collect small writes into chunks before hashing or writing them out.
const BUFFER_CAPACITY: usize = 64 * 1024;

impl File {
    /// Write the index to `out` with `options`, to be readable by [`File::at()`], returning the version that was actually written
    /// to retain all information of this index.
    /// Also returns the checksum written to the trailer, which is null if [`write::Options::skip_hash`] is set.
    /// Unlike [`File::checksum()`], this preserves the on-disk representation of an omitted checksum.
    /// Writes are buffered as needed; `out` need not be buffered and its `flush()` method is not called.
    ///
    /// Cache extensions are invalidated by default, without mutating the in-memory caches.
    /// See [`File::write()`] for how to retain valid caches after changing entries.
    /// When retaining cached worktree stat data across a rewrite, call
    /// [`State::invalidate_racy_stat()`](crate::State::invalidate_racy_stat()) before collecting any fresh stats.
    pub fn write_to(
        &self,
        mut out: impl std::io::Write,
        options: write::Options,
    ) -> Result<(Version, gix_hash::ObjectId)> {
        let _span = gix_trace::detail!("gix_index::File::write_to()", skip_hash = options.skip_hash);
        let write_body = |out: &mut dyn std::io::Write| -> Result<Version> {
            let capacity =
                if self.state.entries().is_empty() && self.state.tree().is_none() && self.state.untracked().is_none() {
                    0
                } else {
                    BUFFER_CAPACITY
                };
            let mut buffered = std::io::BufWriter::with_capacity(capacity, out);
            let version = self.state.write_to(&mut buffered, options);
            // Take pending bytes even on error: dropping the buffer would try to write them again.
            let (out, tail) = buffered.into_parts();
            let version = version?;
            let tail = tail.expect("a panicking writer would have unwound the call to write_to()");
            if !tail.is_empty() {
                out.write_all(&tail).map_err(gix_hash::io::from_std_io)?;
            }
            Ok(version)
        };
        let (version, hash) = if options.skip_hash {
            (write_body(&mut out)?, self.state.object_hash.null())
        } else {
            let mut hasher = gix_hash::io::Write::new(&mut out, self.state.object_hash);
            let version = write_body(&mut hasher)?;
            (version, hasher.hash.try_finalize()?)
        };
        out.write_all(hash.as_slice()).map_err(gix_hash::io::from_std_io)?;
        Ok((version, hash))
    }

    /// Write ourselves to the path we were read from after acquiring a lock, using `options`.
    ///
    /// The checksum is updated after a successful write, or cleared if [`write::Options::skip_hash`] is set.
    /// The sharing policy `shared_repository_permissions` applies to the newly written index.
    /// If `sync_method` is `Some`, sync the lock file with that method before publishing it.
    ///
    /// ### Cache extensions
    ///
    /// By default, [`write::Extensions::All`] writes all supported optional extensions, but conservatively invalidates
    /// the tree-cache and untracked cache so Git recomputes them. The in-memory caches are left untouched.
    ///
    /// [`write::Extensions::AllUnconditionally`] and [`write::Extensions::Given`] write selected caches
    /// as-is. They must already match the current entries and worktree: a stale tree-cache can cause
    /// `git commit` or `git write-tree` to capture outdated subtree content, and a stale untracked cache
    /// can hide files whose tracked status changed.
    ///
    /// A newly constructed index can use [`State::copy_metadata_from()`](crate::State::copy_metadata_from())
    /// with its original state to retain and selectively invalidate both caches before writing with
    /// [`write::Extensions::AllUnconditionally`].
    /// Mutable entry or path access removes the tree-cache. Callers restoring it with
    /// [`State::set_tree()`](crate::State::set_tree()) must ensure it is current.
    pub fn write(
        &mut self,
        options: write::Options,
        shared_repository_permissions: SharedPermissions,
        sync_method: Option<gix_fs::FsyncMethod>,
    ) -> Result {
        let _span = gix_trace::detail!("gix_index::File::write()", path = ?self.path);
        let lock = self.acquire_lock(shared_repository_permissions)?;
        self.write_locked(lock, options, sync_method)
    }

    /// Like [`write()`](Self::write), but only replace the index if its on-disk snapshot is still current.
    /// Return `false` if the lock cannot be acquired immediately or the snapshot cannot be verified,
    /// including for a newly constructed index. Errors writing or committing the locked index are propagated.
    /// If the index has no checksum, verify the complete file against the original snapshot.
    /// Use `options` and `shared_repository_permissions` as in [`write()`](Self::write).
    /// When `sync_method` is set, sync the lock file before publishing it.
    pub fn write_if_unchanged(
        &mut self,
        options: write::Options,
        shared_repository_permissions: SharedPermissions,
        sync_method: Option<gix_fs::FsyncMethod>,
    ) -> Result<bool> {
        let Some(snapshot) = &self.snapshot else {
            return Ok(false);
        };
        let Ok(lock) = self.acquire_lock(shared_repository_permissions) else {
            return Ok(false);
        };
        if !snapshot.matches(&self.path).unwrap_or(false) {
            return Ok(false);
        }
        self.write_locked(lock, options, sync_method)?;
        Ok(true)
    }

    fn acquire_lock(&self, permissions: SharedPermissions) -> Result<gix_lock::File> {
        gix_lock::File::acquire_to_update_resource(&self.path, gix_lock::acquire::Fail::Immediately, None, permissions)
            .or_raise(|| message("Could not acquire lock for index file"))
    }

    fn write_locked(
        &mut self,
        mut lock: gix_lock::File,
        options: write::Options,
        sync_method: Option<gix_fs::FsyncMethod>,
    ) -> Result {
        let (version, digest) = self
            .write_to(&mut lock, options)
            .or_raise(|| message("Could not write index"))?;
        if let Some(method) = sync_method {
            lock.with_mut(|file| gix_fs::sync(file, method))
                .or_raise(|| message("Could not sync index lock file"))?;
        }
        // Capture the written bytes while the lock is ours, then check the writer's close before publishing.
        let file = if digest.is_null() {
            std::fs::File::open(lock.lock_path()).ok()
        } else {
            None
        };
        let snapshot = super::Snapshot::new(digest, file);
        lock.commit_closed()
            .or_raise(|| message("Could not commit lock for index file"))?;
        self.state.version = version;
        self.snapshot = snapshot;
        Ok(())
    }
}
