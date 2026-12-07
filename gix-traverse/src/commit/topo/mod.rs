//! Topological commit traversal, similar to `git log --topo-order`, which keeps track of graph state.

use bitflags::bitflags;

bitflags! {
    /// Set of flags to describe the state of a particular commit while iterating.
    // NOTE: The names correspond to the names of the flags in revision.h
    #[repr(transparent)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub(super) struct WalkFlags: u16 {
        /// Commit has been processed by the Explore walk
        const Explored = 0b000010;
        /// Commit has been processed by the Indegree walk
        const InDegree = 0b000100;
        /// Commit is deemed uninteresting for whatever reason
        const Uninteresting = 0b001000;
        /// Parents have been processed
        const Added = 0b100000;
        /// A precomputed hidden boundary whose parents must not be explored or counted.
        const Pruned = 0b1000000;
        /// The visible predicate accepted this commit.
        const Selected = 0b10000000;
        /// The visible predicate rejected this commit.
        const Rejected = 0b100000000;
        /// The indegree was initialized.
        const HasIndegree = 0b1000000000;
        /// Generation and commit time were read from the commit-graph or the object database.
        const Loaded = 0b10000000000;
        /// All parents this walk may need were read. Otherwise a nonempty range holds just the first graph parent.
        const ParentsLoaded = 0b100000000000;
        /// The position in the commit-graph is known.
        const InGraph = 0b1000000000000;
        /// An item already returned to the caller before a possible fallback to objects.
        const Yielded = 0b10000000000000;
    }
}

/// The index of a commit in `Topo::commits`.
#[derive(Debug, Clone, Copy)]
pub(super) struct CommitIdx(u32);

impl CommitIdx {
    pub(super) fn index(self) -> usize {
        self.0 as usize
    }
}

/// Data used by both object-database and commit-graph walks.
pub(super) struct Commit {
    id: gix_hash::ObjectId,
    /// Only valid if [`WalkFlags::Loaded`] is set.
    commit_time: gix_date::SecondsSinceUnixEpoch,
    /// Only valid if [`WalkFlags::HasIndegree`] is set.
    indegree: i32,
    /// The cached range in `Topo::parents_pool`. A first-parent walk need not cache the other parents.
    parents_start: u32,
    parents_len: u32,
    flags: WalkFlags,
}

#[derive(Clone, Copy)]
pub(super) struct GraphCommit {
    pos: gix_commitgraph::Position,
    generation: gix_commitgraph::Generation,
    /// Corrected commit date when available, otherwise the topological generation.
    priority: u64,
}

impl Default for GraphCommit {
    fn default() -> Self {
        Self {
            pos: gix_commitgraph::Position(0),
            generation: gix_commitgraph::Generation::UNCOMPUTED,
            priority: u64::MAX,
        }
    }
}

impl Commit {
    /// The range of parents in `Topo::parents_pool`, limited to the first parent if `first_only` is `true`.
    fn parents_range(&self, first_only: bool) -> std::ops::Range<usize> {
        let len = if first_only {
            self.parents_len.min(1)
        } else {
            self.parents_len
        };
        let start = self.parents_start as usize;
        start..start + len as usize
    }
}

/// Sorting to use for the topological walk.
///
/// ### Sample History
///
/// The following history will be referred to for explaining how the sort order works, with the number denoting the commit timestamp
/// (*their X-alignment doesn't matter*).
///
/// ```text
/// ---1----2----4----7 <- second parent of 8
///     \              \
///      3----5----6----8---
/// ```
#[derive(Clone, Copy, Debug, Default)]
pub enum Sorting {
    /// Show no parents before all of its children are shown, but otherwise show
    /// commits in the commit timestamp order.
    ///
    /// This is equivalent to `git rev-list --date-order`.
    #[default]
    DateOrder,
    /// Show no parents before all of its children are shown, and avoid
    /// showing commits on multiple lines of history intermixed.
    ///
    /// In the *sample history* the order would be `8, 6, 5, 3, 7, 4, 2, 1`.
    /// This is equivalent to `git rev-list --topo-order`.
    TopoOrder,
}

mod init;
pub use init::Builder;

pub(super) mod iter;
