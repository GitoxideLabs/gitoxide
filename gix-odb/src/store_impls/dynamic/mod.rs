//! The standard object store which should fit all needs.
use std::{cell::RefCell, ops::Deref, sync::Arc, time::Duration};

use crate::Store;

fn error_to_io(err: impl Into<gix_error::Error>) -> std::io::Error {
    let err = err.into();
    let kind = err
        .downcast_any_ref::<std::io::Error>()
        .map_or(std::io::ErrorKind::Other, std::io::Error::kind);
    std::io::Error::new(kind, err)
}

/// This effectively acts like a handle but exists to be usable from the actual `crate::Handle` implementation which adds caches on top.
/// Each store is quickly cloned and contains thread-local state for shared packs.
pub struct Handle<S>
where
    S: Deref<Target = Store> + Clone,
{
    pub(crate) store: S,
    /// Defines what happens when there is no more indices to load.
    pub refresh: RefreshMode,
    /// The maximum recursion depth for resolving ref-delta base objects, that is objects referring to other objects within
    /// a pack.
    /// Recursive loops are possible only in purposefully crafted packs.
    /// This value doesn't have to be huge as in typical scenarios, these kind of objects are rare and chains supposedly are
    /// even more rare.
    pub max_recursion_depth: usize,

    /// If true, replacements will not be performed even if these are available.
    pub ignore_replacements: bool,

    /// The compression level to use when this handle causes a loose object database to be opened.
    ///
    /// Changing this value does not affect loose object databases that are already open or change the value in other handles.
    pub loose_compression: gix_zlib::Compression,

    /// The parsed `core.sharedRepository` policy applied when this handle writes loose objects.
    ///
    /// Changes take effect on the next write, including already-open loose databases, without affecting other handles.
    pub shared_repository_permissions: gix_fs::SharedPermissions,
    /// How to sync newly written loose objects before publication, or `None` to skip syncing.
    pub sync_method: Option<gix_fs::FsyncMethod>,

    pub(crate) token: Option<handle::Mode>,
    snapshot: RefCell<load_index::Snapshot>,
    /// Shared by clones so locations remain usable across pack-counting and pack-writing workers.
    /// Like the Store, this must stay thread-safe even when `parallel` is disabled for `HandleArc`.
    // ponytail: one retention lock per clone family; shard by index if updates contend.
    retained_indices: Arc<parking_lot::Mutex<Vec<handle::IndexLookup>>>,
    inflate: RefCell<gix_zlib::Inflate>,
    packed_object_count: RefCell<Option<u64>>,
}

/// Context for [`Store::load_one_index()`].
///
/// It is typically created by [`Handle::index_ctx()`] from handle-local settings and the marker of its current
/// snapshot. [`Store::load_all_indices()`] creates it directly as that operation has no handle.
#[derive(Clone, Copy)]
pub(crate) struct IndexCtx {
    refresh_mode: RefreshMode,
    force_refresh: bool,
    marker: types::SlotIndexMarker,
    loose_compression: gix_zlib::Compression,
}

impl IndexCtx {
    fn force_refresh(mut self) -> Self {
        self.force_refresh = true;
        self
    }
}

/// Decide what happens when all indices are loaded.
#[derive(Default, Clone, Copy, Debug, Eq, PartialEq)]
pub enum RefreshMode {
    /// Check for new or changed pack indices (and pack data files) when the last known index is loaded.
    /// During runtime handles configured for stable pack locations retain the corresponding indices and packs.
    #[default]
    AfterAllIndicesLoaded,
    /// Check for new or changed pack indices only if the last successful refresh is at least this old.
    ///
    /// This throttles filesystem scans caused by repeated misses. A duration of zero behaves like
    /// [`AfterAllIndicesLoaded`](Self::AfterAllIndicesLoaded).
    AfterDuration(Duration),
    /// Use this if you expect a lot of missing objects that shouldn't trigger refreshes even after all packs are loaded.
    /// This comes at the risk of not learning that the packs have changed in the mean time.
    Never,
}

impl RefreshMode {
    /// Set this refresh mode to never refresh.
    pub fn never(&mut self) {
        *self = RefreshMode::Never;
    }
}

mod find;

///
pub mod prefix;

mod header;

///
pub mod iter;

mod write;

///
pub mod init;

pub(crate) mod types;
pub use types::Metrics;

#[cfg(feature = "test-support")]
impl Store {
    pub(crate) fn debug(&self, point: init::debug::Point) {
        if let Some(debug) = &self.state.debug {
            debug.at(point);
        }
    }

    pub(crate) fn now(&self) -> std::time::Instant {
        self.state
            .debug
            .as_ref()
            .map_or_else(std::time::Instant::now, init::debug::Options::now)
    }
}

#[cfg(not(feature = "test-support"))]
impl Store {
    pub(crate) fn now(&self) -> std::time::Instant {
        std::time::Instant::now()
    }
}

pub(crate) mod handle;

mod load_index;

///
pub mod verify;

mod load_one;

mod metrics;

mod access;

///
pub mod structure;
