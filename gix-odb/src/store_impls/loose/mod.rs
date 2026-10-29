//! An object database storing each object in a zlib compressed file with its hash in the path
/// The maximum size that an object header can have. `git2` says 64, and `git` says 32 but also mentions it can be larger.
const HEADER_MAX_SIZE: usize = 64;
use std::path::{Path, PathBuf};

/// Options for use in [`Store::at_opts()`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    /// The compression level to use when writing loose objects.
    ///
    /// Git uses [`Compression::BEST_SPEED`](gix_zlib::Compression::BEST_SPEED) unless configured otherwise with
    /// `core.looseCompression` or `core.compression`.
    pub compression: gix_zlib::Compression,
    /// The parsed `core.sharedRepository` policy for new loose objects and fanout directories.
    ///
    /// Defaults to [`gix_fs::SharedPermissions::Umask`]. Objects remain read-only.
    pub shared_repository_permissions: gix_fs::SharedPermissions,
    /// How to sync newly written loose objects before publication, or `None` to skip syncing.
    pub sync_method: Option<gix_fs::FsyncMethod>,
    /// Maximum decode workspace in bytes, counting only the inflated loose object body.
    /// Defaults to `None`, which imposes no explicit limit.
    pub max_decode_workspace_bytes: Option<u64>,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            compression: gix_zlib::Compression::BEST_SPEED,
            shared_repository_permissions: gix_fs::SharedPermissions::Umask,
            sync_method: None,
            max_decode_workspace_bytes: None,
        }
    }
}

/// A database for reading and writing objects to disk, one file per object.
#[derive(Clone, PartialEq, Eq)]
pub struct Store {
    /// The directory in which objects are stored, containing 256 folders representing the hashes first byte.
    pub(crate) path: PathBuf,
    /// The kind of hash we should assume during iteration and when writing new objects.
    pub(crate) object_hash: gix_hash::Kind,
    /// The compression level to use when writing loose objects.
    pub(crate) compression: gix_zlib::Compression,
    pub(crate) shared_repository_permissions: gix_fs::SharedPermissions,
    pub(crate) sync_method: Option<gix_fs::FsyncMethod>,
    pub(crate) max_decode_workspace_bytes: Option<u64>,
}

/// Initialization
impl Store {
    /// Initialize the object database with the `objects_directory` containing the hexadecimal
    /// first byte subdirectories, which in turn contain all loose objects.
    ///
    /// In a git repository, this would be `.git/objects`.
    ///
    /// Use `object_hash` to specify the db’s hash.
    pub fn at(objects_directory: impl Into<PathBuf>, object_hash: gix_hash::Kind) -> Store {
        Self::at_opts(objects_directory, object_hash, Default::default())
    }

    /// Initialize the object database with the `objects_directory` containing the hexadecimal
    /// first byte subdirectories, which in turn contain all loose objects.
    ///
    /// In a git repository, this would be `.git/objects`.
    ///
    /// Use `object_hash` to specify the db’s hash and `options` to configure compression, permissions,
    /// synchronization, and the decode workspace limit.
    pub fn at_opts(objects_directory: impl Into<PathBuf>, object_hash: gix_hash::Kind, options: Options) -> Store {
        let Options {
            compression,
            shared_repository_permissions,
            sync_method,
            max_decode_workspace_bytes,
        } = options;
        Store {
            path: objects_directory.into(),
            object_hash,
            compression,
            shared_repository_permissions,
            sync_method,
            max_decode_workspace_bytes,
        }
    }

    /// Return the path to our `objects` directory.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Return the kind of hash we would iterate and write.
    pub fn object_hash(&self) -> gix_hash::Kind {
        self.object_hash
    }
}

/// Return the loose-object path for `id` beneath the objects directory `root`.
fn hash_path(id: &gix_hash::oid, root: &Path) -> PathBuf {
    let mut hex = gix_hash::Kind::hex_buf();
    let hex = id.hex_to_buf(hex.as_mut());
    let mut path = PathBuf::with_capacity(root.as_os_str().len() + hex.len() + 2 /* path separators */);
    path.as_mut_os_string().push(root.as_os_str());
    path.push(&hex[..2]);
    path.push(&hex[2..]);
    path
}

mod find;
///
pub mod iter;
/// Prune unprotected loose objects by modification time.
pub mod prune;
///
pub mod verify;

/// The type for an iterator over `Result<gix_hash::ObjectId, Error>)`
pub struct Iter {
    inner: gix_fs::walkdir::DirEntryIter,
    hash_hex_len: usize,
}

mod write;
