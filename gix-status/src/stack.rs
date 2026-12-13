use std::{
    borrow::Cow,
    path::{Path, PathBuf},
};

use bstr::BStr;
use gix_error::Message;
use gix_fs::{Stack, stack::ToNormalPathComponents};

use crate::SymlinkCheck;

const CANNOT_STEP_THROUGH_SYMLINK: &str = "Cannot step through symlink to perform an lstat";

pub(crate) fn is_symlink_step_error(err: &std::io::Error) -> bool {
    err.get_ref()
        .and_then(|source| source.downcast_ref::<Message>())
        .is_some_and(|err| gix_error::classify(err).is_validation() && err.message == CANNOT_STEP_THROUGH_SYMLINK)
}

impl SymlinkCheck {
    /// Create a new stack that starts operating at `root`.
    pub fn new(root: PathBuf) -> Self {
        Self {
            inner: gix_fs::Stack::new(root),
        }
    }

    /// Return a valid filesystem path located in our root by appending `relative_path`, which is guaranteed to
    /// not pass through a symbolic link. That way the caller can be sure to not be misled by an attacker that
    /// tries to make us reach outside of the repository.
    ///
    /// Note that the file pointed to by `relative_path` may still be a symbolic link, or not exist at all,
    /// and that an error may also be produced if directories on the path leading to the leaf
    /// component of `relative_path` are missing.
    ///
    /// On Windows, junctions are traversed like directories, just like Git for Windows does.
    pub fn verified_path(&mut self, relative_path: impl ToNormalPathComponents) -> std::io::Result<&Path> {
        self.inner.make_relative_path_current(relative_path, &mut Delegate)?;
        Ok(self.inner.current())
    }

    /// Like [`Self::verified_path()`], but do not fail if there is no directory entry at `relative_path` or on the way
    /// to `relative_path`. Instead.
    /// For convenience, this incarnation is tuned to be easy to use with Git paths, i.e. slash-separated `BString` path.
    pub fn verified_path_allow_nonexisting(&mut self, relative_path: &BStr) -> std::io::Result<Cow<'_, Path>> {
        let rela_path = gix_path::from_bstr(relative_path)
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidInput, err))?;
        if let Err(err) = self.verified_path(rela_path.as_ref()) {
            if err.kind() == std::io::ErrorKind::NotFound {
                Ok(Cow::Owned(self.inner.root().join(rela_path)))
            } else {
                Err(err)
            }
        } else {
            Ok(Cow::Borrowed(self.inner.current()))
        }
    }
}

struct Delegate;

impl gix_fs::stack::Delegate for Delegate {
    fn push_directory(&mut self, _stack: &Stack) -> std::io::Result<()> {
        Ok(())
    }

    fn push(&mut self, is_last_component: bool, stack: &Stack) -> std::io::Result<()> {
        if is_last_component {
            return Ok(());
        }

        if is_symlink(stack.current())? {
            return Err(std::io::Error::other(
                gix_error::message!("{}", CANNOT_STEP_THROUGH_SYMLINK).validation(),
            ));
        }
        Ok(())
    }

    fn pop_directory(&mut self) {}
}

#[cfg(not(windows))]
fn is_symlink(path: &Path) -> std::io::Result<bool> {
    Ok(path.symlink_metadata()?.is_symlink())
}

/// Return `true` only if `path` is a symlink in the sense of Git for Windows, whose `lstat()` reports
/// `S_IFLNK` for `IO_REPARSE_TAG_SYMLINK` alone (see `file_attr_to_st_mode()` in `compat/mingw.c`).
///
/// [`std::fs::FileType::is_symlink()`] is also `true` for junctions and other name-surrogate reparse
/// points, which Git traverses like directories. Rejecting them would make tracked files below a
/// junction appear removed, even though `git status` considers them unchanged.
///
/// Traversing junctions doesn't weaken the protection against symlinked ancestors: checkouts only
/// ever create symlinks from repository content, so a junction can only have been created locally.
#[cfg(windows)]
#[allow(unsafe_code)]
fn is_symlink(path: &Path) -> std::io::Result<bool> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_TAG_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FileAttributeTagInfo,
        GetFileInformationByHandleEx,
    };
    const IO_REPARSE_TAG_SYMLINK: u32 = 0xA000_000C;

    // Only reparse points need the extra handle to read their tag, keeping the common case to one `lstat`.
    if !path.symlink_metadata()?.is_symlink() {
        return Ok(false);
    }
    let file = std::fs::OpenOptions::new()
        .access_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let mut info = FILE_ATTRIBUTE_TAG_INFO {
        FileAttributes: 0,
        ReparseTag: 0,
    };
    // SAFETY: the handle is open for the duration of the call and `info` is a correctly sized
    // `FILE_ATTRIBUTE_TAG_INFO`, as required by `FileAttributeTagInfo`.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileAttributeTagInfo,
            (&raw mut info).cast(),
            size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
        )
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(info.ReparseTag == IO_REPARSE_TAG_SYMLINK)
}
