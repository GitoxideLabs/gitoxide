//! Provide multiple traversal implementations with different performance envelopes.
//!
//! Use [`Simple`] for fast walks that maintain minimal state, or [`Topo`] for a more elaborate traversal.
use gix_commitgraph::{AncestryGeneration, CorrectedCommitDate, Generation};
use gix_error::Result;
use gix_hash::ObjectId;
use gix_object::FindExt;
use gix_revwalk::PriorityQueue;
use smallvec::SmallVec;

/// A fast iterator over the ancestors of one or more starting commits.
pub struct Simple<Find, Predicate, CommitGraph = gix_commitgraph::Graph> {
    objects: Find,
    commit_graph: Option<CommitGraph>,
    predicate: Predicate,
    state: simple::State,
    parents: Parents,
    sorting: simple::Sorting,
}

/// Simple ancestors traversal, without the need to keep track of graph-state.
pub mod simple;

/// A commit walker that walks in topographical order, like `git rev-list
/// --topo-order` or `--date-order` depending on the chosen [`topo::Sorting`].
///
/// Instantiate with [`topo::Builder`].
pub struct Topo<Find, Predicate> {
    commit_graph: Option<gix_commitgraph::Graph>,
    /// Commit-graph metadata, indexed like `commits`.
    ///
    /// Cached graph positions let the walker read parents without looking up commit IDs again.
    /// Traversal priorities let it limit how much history it explores before yielding commits.
    /// Keeping this metadata separate keeps `commits` smaller for walks without a commit graph.
    graph_commits: Vec<topo::GraphCommit>,
    /// Tips and ends passed to [`Self::restart_without_graph()`] if a graph edge is unreadable during iteration.
    /// Consumed on the first restart attempt, even if it fails, so later errors cannot trigger another restart.
    graph_roots: Option<(Vec<topo::CommitIdx>, Vec<topo::CommitIdx>)>,
    find: Find,
    predicate: Predicate,
    /// All commits seen so far, in order of discovery.
    commits: Vec<topo::Commit>,
    /// Maps commit ids to their index in `commits`.
    commit_idx_by_id: gix_hashtable::hash_table::HashTable<topo::CommitIdx>,
    /// The parents of all loaded `commits`, with each commit owning one contiguous range.
    parents_pool: Vec<topo::CommitIdx>,
    /// Graphless first-parent walks handle hidden side ancestry in the separate frontier walk.
    odb_first_parent_only: bool,
    explore_queue: PriorityQueue<u64, topo::CommitIdx>,
    indegree_queue: PriorityQueue<u64, topo::CommitIdx>,
    topo_queue: topo::iter::Queue,
    parents: Parents,
    min_gen: u64,
    buf: Vec<u8>,
}

pub mod topo;

/// Specify how to handle commit parents during traversal.
#[derive(Default, Copy, Clone)]
pub enum Parents {
    /// Traverse all parents, useful for traversing the entire ancestry.
    #[default]
    All,
    /// Only traverse along the first parent, which commonly ignores all branches.
    First,
}

/// The collection of parent ids we saw as part of the iteration.
///
/// Note that this list is truncated if [`Parents::First`] was used.
pub type ParentIds = SmallVec<[gix_hash::ObjectId; 1]>;

/// Information about a commit that we obtained naturally as part of the iteration.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Info {
    /// The id of the commit.
    pub id: gix_hash::ObjectId,
    /// All parent ids we have encountered. Note that these will be at most one if [`Parents::First`] is enabled.
    pub parent_ids: ParentIds,
    /// The stored v1 topological level, including uncomputed or capped values. See [`Self::generation()`].
    pub generation: Option<Generation>,
    /// The graph's usable ancestry key, if any. See [`Self::ancestry_generation()`].
    pub ancestry_generation: Option<AncestryGeneration>,
    /// The time at which the commit was created. It will only be `Some(_)` if the chosen traversal was
    /// taking dates into consideration.
    pub commit_time: Option<gix_date::SecondsSinceUnixEpoch>,
}

impl Info {
    /// Return the stored v1 topological level if the commit was read from a commit-graph.
    ///
    /// This is still the v1 value on a v2 graph and may be uncomputed or capped. Use
    /// [`Self::ancestry_generation()`] for a comparable ancestry key instead.
    pub fn generation(&self) -> Option<Generation> {
        self.generation
    }

    /// Return whether this entry was read from a commit-graph, even if it has no usable ancestry key.
    pub fn is_commit_graph_backed(&self) -> bool {
        self.generation.is_some()
    }

    /// Return the graph's usable generation for ancestry comparisons, if available.
    ///
    /// Unlike [`Self::generation()`], this uses the v2 corrected commit date when all graph layers
    /// provide it. Otherwise it uses the v1 topological level only if every layer has computed
    /// levels and this entry's level is computed and unsaturated. Entries read from the object database have neither.
    /// A corrected date that cannot be decoded is a traversal error, not a fallback to v1.
    ///
    /// Use [`AncestryGeneration::compare()`] on keys from the same valid commit-graph context.
    /// A lower key rules out reaching a higher key through parent edges; a higher key does not prove ancestry.
    pub fn ancestry_generation(&self) -> Option<AncestryGeneration> {
        self.ancestry_generation
    }

    /// Return the corrected commit date (v2), if it is the graph's selected generation measure.
    ///
    /// This is not the original committer timestamp in [`Self::commit_time`], and it is available
    /// independently of the walk's sorting mode.
    pub fn corrected_commit_date(&self) -> Option<CorrectedCommitDate> {
        self.ancestry_generation()
            .and_then(AncestryGeneration::corrected_commit_date)
    }
}

/// Information about a commit that can be obtained either from a [`gix_object::CommitRefIter`] or
/// a [`gix_commitgraph::file::Commit`].
#[derive(Clone, Copy)]
pub enum Either<'buf, 'commit_graph> {
    /// See [`gix_object::CommitRefIter`].
    CommitRefIter(gix_object::CommitRefIter<'buf>),
    /// See [`gix_commitgraph::file::Commit`].
    CommitGraph(gix_commitgraph::file::Commit<'commit_graph>),
}

impl Either<'_, '_> {
    /// Get a commit’s `tree_id` by either getting it from a [`gix_commitgraph::Graph`], if
    /// present, or a [`gix_object::CommitRefIter`] otherwise.
    pub fn tree_id(self) -> Result<ObjectId> {
        match self {
            Self::CommitRefIter(mut commit_ref_iter) => commit_ref_iter.tree_id(),
            Self::CommitGraph(commit) => Ok(commit.root_tree_id().into()),
        }
    }

    /// Get a committer timestamp by either getting it from a [`gix_commitgraph::Graph`], if
    /// present, or a [`gix_object::CommitRefIter`] otherwise.
    pub fn commit_time(self) -> Result<gix_date::SecondsSinceUnixEpoch> {
        match self {
            Self::CommitRefIter(commit_ref_iter) => commit_ref_iter.committer().map(|c| c.seconds()),
            Self::CommitGraph(commit) => Ok(commit.committer_timestamp() as gix_date::SecondsSinceUnixEpoch),
        }
    }
}

/// Find information about a commit by either getting it from a [`gix_commitgraph::Graph`], if
/// present, or a [`gix_object::CommitRefIter`] otherwise.
pub fn find<'commit_graph, 'buf, Find>(
    commit_graph: Option<&'commit_graph gix_commitgraph::Graph>,
    objects: Find,
    id: &gix_hash::oid,
    buf: &'buf mut Vec<u8>,
) -> Result<Either<'buf, 'commit_graph>>
where
    Find: gix_object::Find,
{
    match commit_graph.and_then(|commit_graph| commit_graph.commit_by_id(id).map(Either::CommitGraph)) {
        Some(c) => Ok(c),
        None => objects.find_commit_iter(id, buf).map(Either::CommitRefIter),
    }
}
