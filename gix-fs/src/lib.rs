//! A crate with file-system specific utilities.
//!
//! The stable API covers directory creation and cleanup, permission handling, and file operations:
//! [`dir::create::Retries`], [`dir::create::all()`], [`dir::remove::empty_upward_until_boundary()`],
//! [`permissions_from_mode()`], [`SharedPermissions`], [`set_shared_repository_permissions()`],
//! [`clear_readonly_attribute()`], and [`close()`].
//!
//! The parallel `0.x` releases include experimental APIs and may break in minor releases.
//! The `serde` and `walkdir` features are available in those releases.
//!
//! ## Examples
//!
//! In a `0.x` release, delegate side effects as a stack's current path changes:
//!
//! ```
//! # #[cfg(feature = "unstable")]
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! use std::path::{Path, PathBuf};
//!
//! use gix_fs::{
//!     stack::{Delegate, ToNormalPathComponents},
//!     Stack,
//! };
//!
//! let components = "src/lib.rs"
//!     .to_normal_path_components()
//!     .collect::<Result<Vec<_>, _>>()?;
//! assert_eq!(
//!     components
//!         .into_iter()
//!         .map(|component| component.to_string_lossy().into_owned())
//!         .collect::<Vec<_>>(),
//!     vec!["src", "lib.rs"]
//! );
//!
//! #[derive(Default)]
//! struct Recorder {
//!     directories: Vec<PathBuf>,
//!     paths: Vec<PathBuf>,
//! }
//!
//! impl Delegate for Recorder {
//!     fn push_directory(&mut self, stack: &Stack) -> std::io::Result<()> {
//!         self.directories.push(stack.current_relative().to_path_buf());
//!         Ok(())
//!     }
//!
//!     fn push(&mut self, _is_last_component: bool, stack: &Stack) -> std::io::Result<()> {
//!         self.paths.push(stack.current_relative().to_path_buf());
//!         Ok(())
//!     }
//!
//!     fn pop_directory(&mut self) {}
//! }
//!
//! # let dir = tempfile::tempdir()?;
//! let capabilities = gix_fs::Capabilities::probe_dir(dir.path());
//! let mut stack = Stack::new(dir.path().to_path_buf());
//! let mut recorder = Recorder::default();
//! stack.make_relative_path_current("src/lib.rs", &mut recorder)?;
//!
//! assert_eq!(stack.current_relative(), Path::new("src/lib.rs"));
//! assert_eq!(recorder.directories[0], Path::new(""));
//! assert_eq!(recorder.paths, vec![PathBuf::from("src"), PathBuf::from("src/lib.rs")]);
//! assert!(gix_fs::current_dir(capabilities.precompose_unicode)?.is_absolute());
//! # Ok(()) }
//! # #[cfg(not(feature = "unstable"))]
//! # fn main() {}
//! ```
//!
//! ## Feature Flags
#![cfg_attr(
    all(doc, feature = "document-features"),
    doc = ::document_features::document_features!()
)]
#![cfg_attr(all(doc, feature = "document-features"), feature(doc_cfg))]
#![deny(missing_docs, unsafe_code)]

use std::path::PathBuf;

/// Common knowledge about the worktree that is needed across most interactions with the work tree
#[gix_macros::unstable(since = "2023-04-16")]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(PartialEq, Eq, Debug, Hash, Ord, PartialOrd, Clone, Copy)]
pub struct Capabilities {
    /// If `true`, the filesystem will consider the precomposed umlaut `ä` similar to its decomposed form `"a\u{308}"` and consider them the same.
    /// If `false`, the filesystem will only see bytes which means that the above example could live side-by-side.
    ///
    /// Even though a filesystem that treats both forms the same will still reproduce the exact same byte sequence during traversal for instance,
    /// this might also mean that we see paths in their decomposed form (this happens when creating directory `ä` in MacOS Finder for example).
    ///
    /// If Git would store such decomposed paths in the repository, which only sees bytes, on linux this might mean the path will look strange
    /// at best, which is why it prefers to store precomposed unicode on systems where it matters, like MacOS and Windows.
    ///
    /// For best compatibility, and with this value being `true`, we will turn decomposed paths and input like command-line arguments into their
    /// precomposed forms, so no decomposed byte sequences should end up in storage.
    pub precompose_unicode: bool,
    /// If true, the filesystem ignores the case of input, which makes `A` the same file as `a`.
    /// This is also called case-folding.
    pub ignore_case: bool,
    /// If true, we assume the executable bit is honored as part of the files mode. If false, we assume the file system
    /// ignores the executable bit, hence it will be reported as 'off' even though we just tried to set it to be on.
    pub executable_bit: bool,
    /// If true, the file system supports symbolic links and we should try to create them. Otherwise symbolic links will be checked
    /// out as files which contain the link as text.
    pub symlink: bool,
}
#[cfg_attr(not(feature = "unstable"), allow(dead_code))]
mod capabilities;

#[cfg_attr(not(feature = "unstable"), allow(dead_code))]
mod file;
pub use file::{clear_readonly_attribute, close};
// Rustdoc duplicates notes on grouped re-exports, so document instability on the definitions.
#[cfg(feature = "unstable")]
pub use file::{FileOrSymlink, open_options_no_follow, open_read_only_no_follow};
#[cfg(not(feature = "unstable"))]
#[allow(unused_imports)]
pub(crate) use file::{FileOrSymlink, open_options_no_follow, open_read_only_no_follow};

#[cfg(feature = "unstable")]
mod sync;
#[cfg(feature = "unstable")]
pub use sync::{FsyncMethod, sync};

#[cfg_attr(not(feature = "unstable"), allow(dead_code))]
mod snapshot;
#[cfg(feature = "unstable")]
pub use snapshot::{FileSnapshot, FileStamp, SharedFileSnapshot, SharedFileSnapshotMut, Symlinks};
#[cfg(not(feature = "unstable"))]
#[allow(unused_imports)]
pub(crate) use snapshot::{FileSnapshot, SharedFileSnapshot, SharedFileSnapshotMut};

// Inline module bodies keep attribute-macro inputs compatible with Rust 1.88.
///
#[gix_macros::unstable(since = "2023-04-13")]
pub mod symlink {
    include!("symlink.rs");
}

/// Generic directory-entry and traversal wrappers with optional Unicode precomposition.
#[gix_macros::unstable(since = "2026-09-30")]
pub mod precompose {
    include!("precompose.rs");
}

/// Directory entries with optional Unicode precomposition.
#[gix_macros::unstable(since = "2024-01-17")]
pub mod read_dir {
    include!("read_dir.rs");
}
#[gix_macros::unstable(since = "2024-01-17")]
pub use read_dir::function::read_dir;

/// Recursive directory traversal with optional Unicode precomposition and Git-style sorting.
#[cfg(feature = "walkdir")]
#[gix_macros::unstable(since = "2026-09-30")]
pub mod walkdir {
    include!("walkdir.rs");
}
#[cfg(feature = "walkdir")]
#[gix_macros::unstable(since = "2026-10-29")]
pub use crate::walkdir::{WalkDir, walkdir_new, walkdir_sorted_new};

///
pub mod dir;

/// Return the current working directory. On Windows, resolve its on-disk spelling when possible,
/// as Git for Windows does in `mingw_getcwd()`.
///
/// Set `precompose_unicode` from `core.precomposeUnicode` to precompose valid Unicode paths,
/// turning `"a\u{308}"` into `ä`.
#[gix_macros::unstable(since = "2024-01-09")]
pub fn current_dir(precompose_unicode: bool) -> std::io::Result<PathBuf> {
    let cwd = std::env::current_dir()?;
    #[cfg(windows)]
    let cwd = gix_path::realpath(&cwd).unwrap_or(cwd);
    Ok(if precompose_unicode {
        gix_utils::str::precompose_path(cwd.into()).into_owned()
    } else {
        cwd
    })
}

/// Convert `mode` to Unix permissions, or return `None` on other platforms to allow creation with default permissions.
/// The process umask applies when creating a file, not during this conversion.
pub fn permissions_from_mode(mode: u32) -> Option<std::fs::Permissions> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        Some(std::fs::Permissions::from_mode(mode))
    }
    #[cfg(not(unix))]
    {
        let _ = mode;
        None
    }
}

// Keep permission types interchangeable across both published versions.
#[cfg(reexport_stable_types)]
pub use smart_release_stable::SharedPermissions;

/// Git's `core.sharedRepository` policy for permissions on newly created repository data.
#[cfg(not(reexport_stable_types))]
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SharedPermissions {
    /// Keep permissions as set by the process umask.
    #[default]
    Umask,
    /// Add owner and group read and write permissions (`0o660`).
    Group,
    /// Add owner and group read and write permissions, plus read permission for others (`0o664`).
    Everybody,
    /// Replace the nine Unix permission bits with the low nine bits of this mode.
    Explicit(u32),
}

/// Adjust `permissions` according to Git's shared-repository permission policy.
///
/// See [`set_shared_repository_permissions()`] for platform-specific behavior.
/// Keep directory file-type bits in `permissions` so search access and setgid can be applied correctly.
#[gix_macros::unstable(since = "2026-09-01")]
pub fn adjust_shared_repository_permissions(
    permissions: std::fs::Permissions,
    shared_repository_permissions: SharedPermissions,
) -> std::fs::Permissions {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut tweak = match shared_repository_permissions {
            SharedPermissions::Umask => return permissions,
            SharedPermissions::Group => 0o660,
            SharedPermissions::Everybody => 0o664,
            SharedPermissions::Explicit(mode) => mode & 0o777,
        };
        let mut permissions = permissions;
        let mode = permissions.mode();
        // Follow Git's calc_shared_perm() in path.c.
        if mode & 0o200 == 0 {
            tweak &= !0o222;
        }
        if mode & 0o100 != 0 {
            tweak |= (tweak & 0o444) >> 2;
        }
        let mut adjusted = if matches!(shared_repository_permissions, SharedPermissions::Explicit(_)) {
            (mode & !0o777) | tweak
        } else {
            mode | tweak
        };
        // Directory handling follows Git's adjust_shared_perm() in path.c.
        if mode & 0o170000 == 0o040000 {
            adjusted |= (adjusted & 0o444) >> 2;
            // Git's DIR_HAS_BSD_GROUP_SEMANTICS defaults exclude Darwin.
            if !cfg!(any(target_os = "freebsd", target_os = "openbsd")) && adjusted & 0o060 != 0 {
                adjusted |= 0o2000;
            }
        }
        permissions.set_mode(adjusted);
        permissions
    }
    #[cfg(not(unix))]
    {
        let _ = shared_repository_permissions;
        permissions
    }
}

/// Apply the parsed Git sharing policy to an existing entry at `path`, following symbolic links.
///
/// Apply this to a newly created entry after the operating system has applied the process umask, before making
/// the entry visible at its final path. Permission bits not governed by the policy are preserved.
/// Read-only files stay read-only, and executable files gain execute bits wherever the policy grants read access.
/// Directories gain search permissions alongside read permissions and setgid where needed to inherit the parent group.
///
/// No metadata is read or written for [`SharedPermissions::Umask`] or on non-Unix platforms.
pub fn set_shared_repository_permissions(
    path: &std::path::Path,
    shared_repository_permissions: SharedPermissions,
) -> std::io::Result<()> {
    #[cfg(unix)]
    if shared_repository_permissions != SharedPermissions::Umask {
        let current = std::fs::metadata(path)?.permissions();
        let adjusted = adjust_shared_repository_permissions(current.clone(), shared_repository_permissions);
        if current != adjusted {
            std::fs::set_permissions(path, adjusted)?;
        }
    }
    #[cfg(not(unix))]
    let _ = (path, shared_repository_permissions);
    Ok(())
}

/// A stack of path components with the delegation of side-effects as the currently set path changes, component by component.
///
/// Use this type for related normalized paths, such as `src/lib.rs` followed by `src/main.rs`, when a
/// [`stack::Delegate`] should maintain directory state or perform side effects. Shared leading directories
/// are cached; filesystem checks, including symlink rejection, are the delegate's responsibility.
/// For one-shot containment and symlink validation, use [`symlink::validate_relative_path()`] instead.
/// It also accepts nonescaping parent components, such as `modules/../lib`, which this type rejects.
#[gix_macros::unstable(since = "2023-04-16")]
#[derive(Clone)]
pub struct Stack {
    /// The prefix/root for all paths we handle.
    root: PathBuf,
    /// The path currently represented by the stack, including `root`.
    current: PathBuf,
    /// The portion of `current` relative to `root`.
    current_relative: PathBuf,
    /// The number of components in `current_relative`.
    valid_components: usize,
    /// Whether `current` has active delegate directory state.
    /// Terminal relative entries leave this `false`, even if they are directories.
    ///
    /// A new stack starts at `root` with this flag `false`. It becomes `true` once
    /// [`stack::Delegate::push_directory()`] succeeds for the root, before any relative components are pushed.
    current_has_directory_state: bool,
}

#[cfg(unix)]
/// Returns whether a file has the executable permission set.
#[gix_macros::unstable(since = "2023-07-20")]
pub fn is_executable(metadata: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    (metadata.mode() & 0o111) != 0
}

/// Classifiers for IO-errors.
#[gix_macros::unstable(since = "2024-12-22")]
pub mod io_err {
    use std::io::ErrorKind;

    /// Return `true` if `err` indicates that the entry doesn't exist on disk.
    pub fn is_not_found(err: ErrorKind, _raw_err: Option<i32>) -> bool {
        err == ErrorKind::NotFound || err == ErrorKind::NotADirectory
    }
}

#[cfg(not(unix))]
/// Returns whether a file has the executable permission set.
#[gix_macros::unstable(since = "2023-07-20")]
pub fn is_executable(_metadata: &std::fs::Metadata) -> bool {
    false
}

///
#[gix_macros::unstable(since = "2023-04-16")]
pub mod stack {
    include!("stack.rs");
}

/// A read-only stack that rejects parent symlinks and uses a configurable Windows junction policy.
///
/// Sorted queries let shared leading directories be checked only once. Callers must ensure
/// those directories do not change while the checker is in use. The root itself may be a symlink.
#[gix_macros::unstable(since = "2026-10-29")]
#[derive(Clone)]
pub struct SymlinkCheck {
    /// Supports querying additional information, like the stack root.
    pub inner: Stack,
    junctions: symlink::Junctions,
}

#[cfg_attr(not(feature = "unstable"), allow(dead_code))]
mod symlink_check;
