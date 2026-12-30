use crate::{DOT_GIT_DIR, MODULES};
use bstr::ByteSlice;
use gix_error::Result;
use gix_error::ResultExt;
use std::ffi::OsStr;
use std::path::Path;
use std::{io::Read, path::PathBuf};

/// The kind of repository by looking exclusively at its `git_dir`.
#[derive(Debug, Copy, Clone, Ord, PartialOrd, Eq, PartialEq, Hash)]
pub enum RepositoryKind {
    /// The repository resides in `.git/modules/`.
    Submodule,
    /// The repository resides in `.git/worktrees/`.
    LinkedWorktree,
    /// The repository is in a `.git` directory.
    Common,
}

fn read_regular_file_content_with_size_limit(path: &std::path::Path) -> std::io::Result<Vec<u8>> {
    let mut file = std::fs::File::open(path)?;
    let max_file_size = 1024 * 64; // NOTE: git allows 1MB here
    let file_size = file.metadata()?.len();
    if file_size > max_file_size {
        return Err(std::io::Error::other(format!(
            "Refusing to open files larger than {} bytes, \"{}\" was {} bytes large",
            max_file_size,
            path.display(),
            file_size
        )));
    }
    let mut buf = Vec::with_capacity(512);
    file.read_to_end(&mut buf)?;
    Ok(buf)
}

/// Read a plain path file, returning `None` if the file is missing.
fn read_plain_file_content(path: &Path, trim_end: fn(&[u8]) -> &[u8]) -> Option<std::io::Result<Vec<u8>>> {
    let mut buf = match read_regular_file_content_with_size_limit(path) {
        Ok(buf) => buf,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return None,
        Err(err) => return Some(Err(err)),
    };
    let trimmed_len = trim_end(&buf).len();
    buf.truncate(trimmed_len);
    if buf.is_empty() {
        return Some(Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("Refusing to read an empty path from \"{}\"", path.display()),
        )));
    }
    Some(Ok(buf))
}

/// Guess the kind of repository by looking at its `git_dir` path and return it.
/// Return `None` if `git_dir` isn't called `.git` or isn't within `.git/worktrees` or `.git/modules`, or if it's
/// a `.git` suffix like in `foo.git`.
/// The check for markers is case-sensitive under the assumption that nobody meddles with standard directories.
///
/// As this considers only the path, it cannot recognize linked worktrees of repositories whose Git directory isn't
/// named `.git`, such as natively bare repositories. Inspect the worktree's `commondir` file to identify those.
pub fn repository_kind(git_dir: &Path) -> Option<RepositoryKind> {
    if git_dir.file_name() == Some(OsStr::new(DOT_GIT_DIR)) {
        return Some(RepositoryKind::Common);
    }

    let mut last_comp = None;
    git_dir.components().rev().skip(1).any(|c| {
        if c.as_os_str() == OsStr::new(DOT_GIT_DIR) {
            true
        } else {
            last_comp = Some(c.as_os_str());
            false
        }
    });
    let last_comp = last_comp?;
    if last_comp == OsStr::new(MODULES) {
        RepositoryKind::Submodule.into()
    } else if last_comp == OsStr::new("worktrees") {
        RepositoryKind::LinkedWorktree.into()
    } else {
        None
    }
}

/// Reads a plain path from a file such as `commondir`, removing only trailing CR and LF.
///
/// A path that is empty after removing these bytes is invalid.
pub fn from_plain_file(path: &std::path::Path) -> Option<std::io::Result<PathBuf>> {
    read_plain_file_content(path, crate::parse::trim_trailing_crlf).map(|res| {
        res.and_then(|path| {
            gix_path::from_bstring(path).map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))
        })
    })
}

/// Reads a plain path from a linked worktree's `gitdir` file, resolving relative paths against
/// the file's containing directory as needed.
///
/// Like Git's worktree backlink reader, this trims trailing space, tab, CR, and LF.
/// Unlike [`from_plain_file()`], it also trims space and tab. A path that is empty
/// after trimming is invalid.
///
/// The `path` argument is expected to name the path file itself, which is always supposed to be
/// a file path.
pub fn from_plain_file_relative_to_file(path: &std::path::Path) -> Option<std::io::Result<PathBuf>> {
    read_plain_file_content(path, |bytes| {
        bytes.trim_end_with(|c| c.is_ascii() && gix_utils::git_is_space(c as u8))
    })
    .map(|res| {
        res.and_then(|buf| {
            let plain_path =
                gix_path::from_bstring(buf).map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
            if !plain_path.is_relative() {
                return Ok(plain_path);
            }
            match path.parent() {
                Some(parent) => Ok(parent.join(plain_path)),
                _ => Err(std::io::Error::other(format!(
                    "\"{path}\" has no parent, but \"{plain_path}\" is relative. It's impossible",
                    path = path.display(),
                    plain_path = plain_path.display()
                ))),
            }
        })
    })
}

/// Reads typical `gitdir: ` files from disk as used by worktrees and submodules.
pub fn from_gitdir_file(path: &std::path::Path) -> Result<PathBuf> {
    let buf = read_regular_file_content_with_size_limit(path).or_error()?;
    let mut gitdir = crate::parse::gitdir(&buf)?;
    if let Some(parent) = path.parent() {
        gitdir = parent.join(gitdir);
    }
    Ok(gitdir)
}

/// Remove a trailing `.git` from `path`, returning `.` for `.git` alone.
pub fn without_dot_git_dir(mut path: PathBuf) -> PathBuf {
    if path.ends_with(DOT_GIT_DIR) {
        path.pop();
        if path.as_os_str().is_empty() {
            path.push(".");
        }
    }
    path
}
