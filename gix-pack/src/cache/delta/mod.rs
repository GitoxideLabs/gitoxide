///
/// A tree that allows one-time iteration over all nodes and their children, consuming it in the process,
/// while being shareable among threads.
pub struct Tree<T> {
    /// The limits on inflated entries and each traversal task's workspace.
    decode_limits: crate::data::DecodeLimits,
    /// Whether the next offset is the end of the entry rather than an upper bound.
    exact_entry_ranges: bool,
    /// The root nodes, i.e. base objects
    root_items: Vec<tree::Item<T>>,
    /// The child nodes, i.e. those that rely a base object, like ref and ofs delta objects
    child_items: Vec<tree::Item<T>>,
    /// The last encountered node was either a root or a child.
    last_seen: Option<tree::NodeKind>,
    /// Future child offsets, associating their offset into the pack with their index in the items array.
    /// (parent_offset, child_index)
    ///
    /// None of these children have a parent yet, and each is listed only once.
    future_child_offsets: Vec<(crate::data::Offset, usize)>,
    /// Child indices waiting for an in-pack object with the given id to be resolved.
    ref_child_indices: tree::RefDeltaChildren,
}

///
pub mod traverse;

///
pub mod from_offsets;

/// Types associated with [Tree].
pub mod tree;
