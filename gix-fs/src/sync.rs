use std::{fs::File, io};

/// Strategy for writing a file's buffered data to storage.
#[gix_macros::unstable(since = "2026-12-28")]
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum FsyncMethod {
    /// Write data and metadata and flush the storage cache where supported.
    Fsync {
        /// Trace synchronization failures and let the write continue.
        best_effort: bool,
    },
    /// Try writing cached data without a hardware cache flush, falling back to [`Self::Fsync`] on failure.
    WriteoutOnly {
        /// Trace synchronization failures and let the write continue.
        best_effort: bool,
    },
    /// Share one hardware cache flush across a batch of loose objects.
    ///
    /// Git requests [`Self::WriteoutOnly`] for each loose object in the batch, then fully syncs
    /// a temporary file in the object directory before moving the objects to their final names.
    /// This avoids requesting a hardware cache flush for every object.
    ///
    /// [`sync()`] operates on one file at a time and never batches calls. It treats
    /// this mode as [`Self::Fsync`], just as Git does outside a loose-object batch.
    Batch {
        /// Trace synchronization failures and let the write continue.
        best_effort: bool,
    },
}

impl Default for FsyncMethod {
    /// Match Git's defaults, using writeout on Apple platforms and batch on Windows.
    fn default() -> Self {
        if cfg!(target_vendor = "apple") {
            Self::WriteoutOnly { best_effort: false }
        } else if cfg!(windows) {
            Self::Batch { best_effort: false }
        } else {
            Self::Fsync { best_effort: false }
        }
    }
}

impl FsyncMethod {
    /// Set whether to trace and ignore synchronization failures using `best_effort`.
    pub fn with_best_effort(self, best_effort: bool) -> Self {
        match self {
            Self::Fsync { .. } => Self::Fsync { best_effort },
            Self::WriteoutOnly { .. } => Self::WriteoutOnly { best_effort },
            Self::Batch { .. } => Self::Batch { best_effort },
        }
    }
}

/// Synchronize `file` using `method`.
/// Like Git, [`FsyncMethod::WriteoutOnly`] falls back to a full sync if writeout is unavailable or fails
/// for any reason. When the selected method enables `best_effort`, trace any final sync error and return success.
#[gix_macros::unstable(since = "2026-12-28")]
pub fn sync(file: &File, method: FsyncMethod) -> io::Result<()> {
    let result = match method {
        #[cfg(any(target_vendor = "apple", target_os = "linux", windows))]
        FsyncMethod::WriteoutOnly { .. } => writeout_or_sync(writeout(file), || file.sync_all()),
        _ => file.sync_all(),
    };
    match result {
        Err(_err)
            if matches!(
                method,
                FsyncMethod::Fsync { best_effort: true }
                    | FsyncMethod::WriteoutOnly { best_effort: true }
                    | FsyncMethod::Batch { best_effort: true }
            ) =>
        {
            gix_trace::warn!("File synchronization using {method:?} failed with {_err}");
            Ok(())
        }
        result => result,
    }
}

#[cfg(any(target_vendor = "apple", target_os = "linux", windows, test))]
fn writeout_or_sync(writeout: io::Result<()>, sync_all: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
    writeout.or_else(|_| sync_all())
}

#[cfg(any(target_vendor = "apple", target_os = "linux"))]
fn writeout(file: &File) -> io::Result<()> {
    use std::os::fd::AsRawFd;

    let fd = file.as_raw_fd();
    loop {
        // SAFETY: The descriptor remains valid for the duration of the call.
        #[cfg(target_vendor = "apple")]
        #[expect(unsafe_code)]
        let result = unsafe { libc::fsync(fd) };
        // SAFETY: The descriptor remains valid and a length of zero selects the whole file.
        #[cfg(target_os = "linux")]
        #[expect(unsafe_code)]
        let result = unsafe {
            libc::sync_file_range(
                fd,
                0,
                0,
                libc::SYNC_FILE_RANGE_WAIT_BEFORE | libc::SYNC_FILE_RANGE_WRITE | libc::SYNC_FILE_RANGE_WAIT_AFTER,
            )
        };
        if result == 0 {
            return Ok(());
        }
        let err = io::Error::last_os_error();
        if !cfg!(target_vendor = "apple") || err.kind() != io::ErrorKind::Interrupted {
            return Err(err);
        }
    }
}

#[cfg(windows)]
fn writeout(file: &File) -> io::Result<()> {
    use std::{os::windows::io::AsRawHandle, ptr};

    use windows_sys::{
        Wdk::Storage::FileSystem::NtFlushBuffersFileEx,
        Win32::{
            Foundation::{RtlNtStatusToDosError, STATUS_SUCCESS},
            System::{IO::IO_STATUS_BLOCK, SystemServices::FLUSH_FLAGS_FILE_DATA_ONLY},
        },
    };

    let mut io_status = IO_STATUS_BLOCK::default();
    // SAFETY: This operation is synchronous, and both the file handle and status buffer remain valid through the call.
    #[expect(unsafe_code)]
    let status = unsafe {
        NtFlushBuffersFileEx(
            file.as_raw_handle(),
            FLUSH_FLAGS_FILE_DATA_ONLY,
            ptr::null(),
            0,
            &mut io_status,
        )
    };
    if status == STATUS_SUCCESS {
        return Ok(());
    }
    // SAFETY: Translating an NTSTATUS requires no pointers or handles.
    #[expect(unsafe_code)]
    Err(io::Error::from_raw_os_error(
        unsafe { RtlNtStatusToDosError(status) } as i32
    ))
}

#[test]
fn failed_writeout_returns_the_full_sync_result() -> gix_testtools::TestResult {
    let failed = || Err(io::Error::other("writeout failed"));
    writeout_or_sync(failed(), || Ok(()))?;
    let err = writeout_or_sync(failed(), || Err(io::ErrorKind::PermissionDenied.into()))
        .expect_err("a failed full sync must be reported");
    assert_eq!(
        err.kind(),
        io::ErrorKind::PermissionDenied,
        "return the full sync error"
    );
    Ok(())
}
