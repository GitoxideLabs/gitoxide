use std::path::PathBuf;

use crate::{File, Marker};

mod error {
    use std::{
        fmt,
        fmt::{Debug, Display},
    };

    /// The error returned when committing a lock file or marker.
    #[derive(Debug)]
    #[non_exhaustive]
    pub struct Error<T: Debug> {
        /// The io error that prevented the attempt to succeed
        pub error: std::io::Error,
        /// The file or marker retained on error, if any.
        pub instance: T,
    }

    impl<T: Debug> Display for Error<T> {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            Display::fmt(&self.error, f)
        }
    }

    impl<T: Debug> std::error::Error for Error<T> {
        fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
            Some(&self.error)
        }
    }
}
pub use error::Error;

impl Marker {
    /// Commit the changes written to the previously open file and overwrite the original file atomically, returning the resource path
    /// on success.
    ///
    /// This fails for markers which weren't created with [`File::close()`]
    pub fn commit(mut self) -> Result<PathBuf, Error<Self>> {
        if !self.created_from_file {
            return Err(Error {
                error: std::io::Error::other("refusing to commit marker that was never opened"),
                instance: self,
            });
        }
        let resource_path = self.resource_path();
        match self.inner.persist(&resource_path) {
            Ok(_) => Ok(resource_path),
            Err(err) => Err(Error {
                error: err.error,
                instance: {
                    self.inner = err.handle;
                    self
                },
            }),
        }
    }
}

impl File {
    /// Commit the changes written to this lock file and overwrite the original file atomically, returning the resource path
    /// and an open file handle on success.
    ///
    /// Filesystems that require a closed file for renaming can reject this operation. Dropping the returned handle
    /// discards close errors, including delayed write failures that can surface after the original has been replaced.
    /// Prefer [`Self::commit_closed()`] when the caller has finished writing or explicitly close the returned
    /// [`std::fs::File`] yourself.
    pub fn commit(mut self) -> Result<(PathBuf, Option<std::fs::File>), Error<Self>> {
        let resource_path = self.resource_path();
        match self.inner.persist(&resource_path) {
            Ok(possibly_file) => Ok((resource_path, possibly_file)),
            Err(err) => Err(Error {
                error: err.error,
                instance: {
                    self.inner = err.handle;
                    self
                },
            }),
        }
    }

    /// Close this lock file and atomically replace the resource, returning its path on success.
    /// If closing fails, discard the lock file. If renaming fails, return the closed lock in [`Error::instance`]
    /// so the caller can retry the rename.
    pub fn commit_closed(self) -> Result<PathBuf, Error<Option<Marker>>> {
        self.close()
            .map_err(|error| Error { error, instance: None })?
            .commit()
            .map_err(|err| Error {
                error: err.error,
                instance: Some(err.instance),
            })
    }
}
