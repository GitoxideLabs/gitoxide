use std::{
    fs::{self, File, Metadata},
    io,
    ops::Deref,
    path::Path,
    time::SystemTime,
};

use gix_error::{Message, Result, ResultExt};

use gix_parallel::{MutableOnDemand, OwnShared, get_mut, get_ref};

/// A snapshot of a value and, for a file-backed value, the metadata of the handle used to read it.
#[gix_macros::unstable(since = "2023-04-13")]
#[derive(Debug)]
pub struct FileSnapshot<T: std::fmt::Debug> {
    value: T,
    stamp: Option<FileStamp>,
}

/// Lifecycle
impl<T: std::fmt::Debug> FileSnapshot<T> {
    /// Create a snapshot for `value`, which was obtained without reading a file.
    pub fn new(value: T) -> Self {
        FileSnapshot { value, stamp: None }
    }
}

impl<T: std::fmt::Debug> From<T> for FileSnapshot<T> {
    /// Store `value` in a snapshot without a file stamp.
    fn from(value: T) -> Self {
        FileSnapshot::new(value)
    }
}

impl<T: Clone + std::fmt::Debug> Clone for FileSnapshot<T> {
    fn clone(&self) -> Self {
        Self {
            value: self.value.clone(),
            stamp: self.stamp,
        }
    }
}

impl<T: Clone + std::fmt::Debug> FileSnapshot<T> {
    /// Consume the shared snapshot, returning its value if this is the only owner or cloning it otherwise.
    pub fn into_owned_or_cloned(self: OwnShared<Self>) -> T {
        match OwnShared::try_unwrap(self) {
            Ok(this) => this.value,
            Err(this) => this.value.clone(),
        }
    }
}

/// A snapshot of a resource which is up-to-date in the moment it is retrieved.
#[gix_macros::unstable(since = "2023-04-13")]
pub type SharedFileSnapshot<T> = OwnShared<FileSnapshot<T>>;

/// Use this type for fields in structs that are to store the [`FileSnapshot`], typically behind an [`OwnShared`].
///
/// Note that the resource itself is behind another [`OwnShared`] to allow it to be used without holding any kind of lock, hence
/// without blocking updates while it is used.
#[gix_macros::unstable(since = "2023-04-13")]
#[derive(Debug)]
pub struct SharedFileSnapshotMut<T: std::fmt::Debug>(MutableOnDemand<Option<SharedFileSnapshot<T>>>);

impl<T: std::fmt::Debug> Default for SharedFileSnapshotMut<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: std::fmt::Debug> Deref for FileSnapshot<T> {
    type Target = T;

    fn deref(&self) -> &Self::Target {
        &self.value
    }
}

impl<T: std::fmt::Debug> std::ops::DerefMut for FileSnapshot<T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.value
    }
}

/// Policy for symlinks in the final component of a file path.
#[gix_macros::unstable(since = "2026-11-30")]
#[derive(Debug, Clone, Copy)]
pub enum Symlinks {
    /// Access the file pointed to by a symlink.
    Follow,
    /// Treat the symlink as absent, using the guarantees of [`crate::open_read_only_no_follow()`].
    Ignore,
}

/// Metadata for checking whether a file has changed or been replaced.
///
/// The comparison includes the file's size, timestamps and, where available, its filesystem identity.
/// Filesystems with limited metadata or timestamp resolution may report the same stamp for different contents.
#[gix_macros::unstable(since = "2026-11-30")]
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct FileStamp {
    len: u64,
    modified: Option<SystemTime>,
    #[cfg(unix)]
    identity: (u64, u64),
    #[cfg(windows)]
    identity: Option<(u64, u64)>,
    #[cfg(unix)]
    changed: (i64, i64),
    #[cfg(not(unix))]
    created: Option<SystemTime>,
}

impl FileStamp {
    /// Get the stamp for the file at `path` without reading its contents.
    ///
    /// `symlinks` controls whether to follow or ignore a symlink in the final component of `path`.
    /// A missing file or an ignored symlink, including one to a directory, yields `Ok(None)`.
    /// Present paths must refer to regular files.
    pub fn at(path: &Path, symlinks: Symlinks) -> io::Result<Option<Self>> {
        Self::probe(path, symlinks)?
            .map(|stamp| stamp.ok_or_else(regular_file_required))
            .transpose()
    }

    // An outer `None` means absence. An inner `None` means a present character device.
    fn probe(path: &Path, symlinks: Symlinks) -> io::Result<Option<Option<Self>>> {
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;

            let mut options = fs::OpenOptions::new();
            if matches!(symlinks, Symlinks::Ignore) {
                // Directory reparse points need backup semantics even for metadata access.
                const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
                options.custom_flags(FILE_FLAG_BACKUP_SEMANTICS | crate::file::FILE_FLAG_OPEN_REPARSE_POINT);
            }
            // Query attributes and identity without requesting permission to read data.
            return match options.access_mode(0).open(path) {
                Ok(file) => {
                    let metadata = file.metadata()?;
                    if matches!(symlinks, Symlinks::Ignore) && metadata.is_symlink() {
                        return Ok(None);
                    }
                    Self::from_metadata(&metadata, Some(&file)).map(Some)
                }
                Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
                Err(err) => Err(err),
            };
        }
        #[cfg(not(windows))]
        {
            let metadata = match symlinks {
                Symlinks::Follow => fs::metadata(path),
                Symlinks::Ignore => fs::symlink_metadata(path),
            };
            match metadata {
                Ok(metadata) if matches!(symlinks, Symlinks::Ignore) && metadata.is_symlink() => Ok(None),
                Ok(metadata) => Self::from_metadata(&metadata, None).map(Some),
                Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
                Err(err) => Err(err),
            }
        }
    }

    /// Open the file at `path` for reading and capture its stamp from the same handle before reading its contents.
    ///
    /// `symlinks` controls whether to follow or ignore a symlink in the final component of `path`.
    /// A missing file or an ignored symlink yields `Ok(None)`.
    /// Present paths must refer to regular files.
    pub fn open(path: &Path, symlinks: Symlinks) -> io::Result<Option<(File, Self)>> {
        Self::open_with_optional_stamp(path, symlinks)?
            .map(|(file, stamp)| Ok((file, stamp.ok_or_else(regular_file_required)?)))
            .transpose()
    }

    /// Like [`Self::open()`], but also allow reading Unix character devices.
    /// A present character device returns its open handle with no stamp.
    pub fn open_with_optional_stamp(path: &Path, symlinks: Symlinks) -> io::Result<Option<(File, Option<Self>)>> {
        let file = match symlinks {
            Symlinks::Follow => File::open(path).map(crate::FileOrSymlink::File),
            Symlinks::Ignore => crate::open_read_only_no_follow(path),
        };
        match file {
            Ok(crate::FileOrSymlink::File(file)) => {
                let stamp = Self::from_metadata(&file.metadata()?, Some(&file))?;
                Ok(Some((file, stamp)))
            }
            Ok(crate::FileOrSymlink::Symlink) => Ok(None),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err),
        }
    }

    /// Build a stamp for a regular file or return `None` for a character device. On Windows, use `_file`, if provided,
    /// to query the filesystem identity of that same file.
    fn from_metadata(metadata: &Metadata, _file: Option<&File>) -> io::Result<Option<Self>> {
        #[cfg(unix)]
        use std::os::unix::fs::{FileTypeExt, MetadataExt};

        if !metadata.is_file() {
            #[cfg(unix)]
            if metadata.file_type().is_char_device() {
                return Ok(None);
            }
            return Err(regular_file_required());
        }
        Ok(Some(Self {
            len: metadata.len(),
            modified: metadata.modified().ok(),
            #[cfg(unix)]
            identity: (metadata.dev(), metadata.ino()),
            #[cfg(windows)]
            identity: _file
                .and_then(|file| winapi_util::file::information(file).ok())
                .and_then(|info| (info.file_index() != 0).then(|| (info.volume_serial_number(), info.file_index()))),
            #[cfg(unix)]
            changed: (metadata.ctime(), metadata.ctime_nsec()),
            #[cfg(not(unix))]
            created: metadata.created().ok(),
        }))
    }
}

fn regular_file_required() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "expected a regular file")
}

impl<T: std::fmt::Debug> SharedFileSnapshotMut<T> {
    /// Create an empty snapshot cache.
    pub fn new() -> Self {
        SharedFileSnapshotMut(MutableOnDemand::new(None))
    }

    /// Reload the file at `path` under exclusive cache access, even if its stamp is unchanged.
    ///
    /// `symlinks` controls whether to follow or ignore a symlink in the final component of `path`.
    /// Once the file is open and its stamp is captured, `read` receives the handle and returns the value to cache.
    /// A missing file, an ignored symlink, or `Ok(None)` from `read` clears the cache.
    /// I/O and `read` errors are propagated and preserve the previous snapshot.
    pub fn force_refresh(
        &self,
        path: &Path,
        symlinks: Symlinks,
        read: impl FnOnce(File) -> Result<Option<T>>,
    ) -> Result {
        let mut state = get_mut(&self.0);
        *state = Self::load(path, symlinks, false, read)?;
        Ok(())
    }

    /// Reuse the cached snapshot while its stamp matches the file at `path`.
    ///
    /// `symlinks` controls whether to follow or ignore a symlink in the final component of `path`.
    /// If the cache needs updating, recheck the file under exclusive cache access. If a fresh value is still needed,
    /// open the file, capture its stamp, and pass the handle to `read` to obtain the new value.
    /// A missing file, an ignored symlink, or `Ok(None)` from `read` leaves the cache empty.
    /// I/O and `read` errors are propagated and preserve the previous snapshot.
    pub fn recent_snapshot(
        &self,
        path: &Path,
        symlinks: Symlinks,
        read: impl FnOnce(File) -> Result<Option<T>>,
    ) -> Result<Option<SharedFileSnapshot<T>>> {
        self.recent_snapshot_impl(path, symlinks, false, read)
    }

    /// Like [`Self::recent_snapshot()`], but also allow reading Unix character devices.
    /// Character devices are reread on every lookup because they have no stamp.
    pub fn recent_snapshot_with_unstamped_reads(
        &self,
        path: &Path,
        symlinks: Symlinks,
        read: impl FnOnce(File) -> Result<Option<T>>,
    ) -> Result<Option<SharedFileSnapshot<T>>> {
        self.recent_snapshot_impl(path, symlinks, true, read)
    }

    fn recent_snapshot_impl(
        &self,
        path: &Path,
        symlinks: Symlinks,
        allow_unstamped_reads: bool,
        read: impl FnOnce(File) -> Result<Option<T>>,
    ) -> Result<Option<SharedFileSnapshot<T>>> {
        let observe = || {
            let result = if allow_unstamped_reads {
                FileStamp::probe(path, symlinks)
            } else {
                FileStamp::at(path, symlinks).map(|stamp| stamp.map(Some))
            };
            result.or_raise(|| Message::new("Could not check the cached file").with("path", path))
        };
        let state = get_ref(&self.0);
        let current = observe()?;
        let current_stamp = current.flatten();
        if match &*state {
            Some(snapshot) => current_stamp.is_some() && snapshot.stamp == current_stamp,
            None => current.is_none(),
        } {
            return Ok(state.clone());
        }
        drop(state);

        let mut state = get_mut(&self.0);
        match observe()? {
            None => *state = None,
            Some(Some(stamp)) if state.as_ref().is_some_and(|snapshot| snapshot.stamp == Some(stamp)) => {}
            Some(_) => *state = Self::load(path, symlinks, allow_unstamped_reads, read)?,
        }
        Ok(state.clone())
    }

    /// Open the file at `path` using the `symlinks` policy for its final component.
    /// Pass the handle to `read` to obtain the value, or return `Ok(None)` if the file is absent
    /// or `read` treats it as absent.
    fn load(
        path: &Path,
        symlinks: Symlinks,
        allow_unstamped_reads: bool,
        read: impl FnOnce(File) -> Result<Option<T>>,
    ) -> Result<Option<SharedFileSnapshot<T>>> {
        let opened = if allow_unstamped_reads {
            FileStamp::open_with_optional_stamp(path, symlinks)
        } else {
            FileStamp::open(path, symlinks).map(|opened| opened.map(|(file, stamp)| (file, Some(stamp))))
        };
        let Some((file, stamp)) =
            opened.or_raise(|| Message::new("Could not open the cached file").with("path", path))?
        else {
            return Ok(None);
        };
        Ok(read(file)?.map(|value| OwnShared::new(FileSnapshot { value, stamp })))
    }
}
