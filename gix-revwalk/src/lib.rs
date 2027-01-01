//! Utility types for traversing the git commit-graph.
//!
//! This crate considers itself very much *plumbing* and is meant for consumption by other plumbing crates.
#![deny(missing_docs)]
#![forbid(unsafe_code)]

/// A graph of commits which additionally allows to associate data with commits.
///
/// It starts empty, but each access may fill it with commit information.
/// Note that the traversal can be accelerated if a [commit-graph][gix_commitgraph::Graph] is also made available.
///
/// ### About replacements
///
/// Object replacements is an object database feature to substitute one object with another. We assume that this is transparently
/// implemented by the `find` function that returns objects. We also assume that the commit-graph was written with replacements
/// active to provide a consistent view.
///
/// ### Odb or `find` configuration
///
/// The `find` handle should be setup to *quickly determine if an object exists or not* to assure quick operation *on shallow repositories*.
/// This typically means that it should not re-read the odb if there is an object miss.
///
/// Most usage of the Graph will benefit from fast ODB lookups, so setting up an object cache will be beneficial. If that's not the case,
/// the method docs will inform about that.
///
/// Additionally, and only if `T` is [`Commit<T>`][graph::Commit], there is *no need for an object cache* as we keep track of
/// everything related to commit traversal in our own hashmap.
pub struct Graph<'find, 'commit_graph, T> {
    /// A way to resolve a commit from the object database.
    find: Box<dyn gix_object::Find + 'find>,
    /// The on-disk commit-graph used to accelerate commit access.
    commit_graph: Option<CommitGraph<'commit_graph>>,
    /// The set of cached commits that we have seen once, along with data associated with them.
    map: graph::IdMap<T>,
    /// The IDs to revisit during a sparse reset. `None` means the next reset must visit every entry.
    dirty_ids: Option<Vec<gix_hash::ObjectId>>,
    /// A buffer for writing commit data into.
    buf: Vec<u8>,
    /// Another buffer we typically use to store parents.
    parent_buf: Vec<u8>,
}

#[expect(
    clippy::large_enum_variant,
    reason = "avoid a separate allocation for owned commit-graphs"
)]
enum CommitGraph<'commit_graph> {
    Borrowed(&'commit_graph gix_commitgraph::Graph),
    Owned(gix_commitgraph::Graph),
}

impl CommitGraph<'_> {
    fn as_ref(&self) -> &gix_commitgraph::Graph {
        match self {
            Self::Borrowed(graph) => graph,
            Self::Owned(graph) => graph,
        }
    }
}

///
pub mod graph;

pub mod paint;

/// A utility type implementing a queue which can be used to automatically sort data by its time in ascending order.
///
/// Note that the performance of this queue is very relevant to overall algorithm performance of many graph-walking algorithms,
/// and as it stands our implementation is about 6% slower in practice, probably also depending on the size of the stored data.
#[derive(Default)]
pub struct PriorityQueue<K: Ord, T>(std::collections::BinaryHeap<queue::Item<K, T>>);
mod queue;

#[cfg(test)]
mod tests {
    use super::{Graph, graph::Commit};

    #[test]
    fn full_reset_releases_dirty_id_storage() {
        let mut graph = Graph::new(gix_object::find::Never, None);
        let commit_id = gix_hash::Kind::shortest().null();
        graph.insert(
            commit_id,
            Commit {
                parents: Default::default(),
                commit_time: 0,
                generation: None,
                corrected_commit_date: None,
                data: (),
            },
        );
        graph.reset_commit_data(drop);

        graph.dirty_ids.as_mut().expect("sparse tracking resumed").reserve(8);
        assert!(graph.get_mut(&commit_id).is_some(), "the cached commit is present");
        assert!(
            graph.dirty_ids.is_none(),
            "switching to a full reset drops the tracking allocation"
        );

        graph.reset_commit_data(drop);
        assert_eq!(
            graph.dirty_ids.as_ref().map(Vec::capacity),
            Some(0),
            "the completed full reset starts tracking again without retaining the old allocation"
        );
    }
}
