//! A library for performing object database integrity and connectivity checks
#![deny(unsafe_code, missing_docs)]

use std::collections::VecDeque;

use gix_error::{Result, ResultExt, bail, message};
use gix_hash::ObjectId;
use gix_hashtable::HashSet;
use gix_object::{Exists, FindExt, Kind, tree::EntryKind};

/// Perform a connectivity check.
pub struct Connectivity<T, F>
where
    T: FindExt + Exists,
    F: FnMut(&ObjectId, Kind),
{
    /// ODB handle to use for the check
    db: T,
    /// Closure to invoke when a missing object is encountered
    missing_cb: F,
    /// Set of Object IDs already (or about to be) scanned during the check
    seen: HashSet,
    /// A buffer to keep a single object at a time.
    buf: Vec<u8>,
}

impl<T, F> Connectivity<T, F>
where
    T: FindExt + Exists,
    F: FnMut(&ObjectId, Kind),
{
    /// Instantiate a connectivity check.
    pub fn new(db: T, missing_cb: F) -> Connectivity<T, F> {
        Connectivity {
            db,
            missing_cb,
            seen: HashSet::default(),
            buf: Default::default(),
        }
    }

    /// Run the connectivity check on the provided commit `oid`.
    ///
    /// ### Algorithm
    ///
    /// Walk the trees and blobs referenced by the commit and verify they exist in the ODB.
    /// Any objects previously encountered by this instance will be skipped silently.
    /// Referenced trees and blobs absent from the ODB are reported to `missing_cb`.
    /// Missing commits, unreadable trees, and failed blob existence checks cause an error.
    ///     - TODO: consider how to handle a missing commit (invoke `missing_cb`, or possibly return a Result?)
    pub fn check_commit(&mut self, oid: &ObjectId) -> Result {
        let mut visited_tree_ids = Vec::new();
        self.check_commit_inner(oid, &mut visited_tree_ids).inspect_err(|_| {
            self.seen.take(oid);
            for tree_id in visited_tree_ids.drain(..) {
                self.seen.take(&tree_id);
            }
        })
    }

    fn check_commit_inner(&mut self, oid: &ObjectId, visited_tree_ids: &mut Vec<ObjectId>) -> Result {
        // Attempt to insert the commit ID in the set, and if already present, return immediately
        if !self.seen.insert(*oid) {
            return Ok(());
        }
        // Obtain the commit's tree ID
        let tree_id = {
            let commit = self.db.find_commit(oid, &mut self.buf)?;
            commit.tree()
        };

        let mut tree_ids = VecDeque::from_iter(Some(tree_id));
        while let Some(tree_id) = tree_ids.pop_front() {
            if self.seen.insert(tree_id) {
                visited_tree_ids.push(tree_id);
                if !self.check_tree(&tree_id, &mut tree_ids)? {
                    visited_tree_ids.pop();
                }
            }
        }

        Ok(())
    }

    /// Blobs are checked right away, trees are stored in `tree_ids` for the parent to iterate them, and only
    /// if they have not been `seen` yet. Return `false` if the tree was missing and its callback completed.
    fn check_tree(&mut self, oid: &ObjectId, tree_ids: &mut VecDeque<ObjectId>) -> Result<bool> {
        if *oid == ObjectId::empty_tree(oid.kind()) {
            return Ok(true);
        }
        let Some(tree) = self.db.try_find(oid, &mut self.buf)? else {
            (self.missing_cb)(oid, Kind::Tree);
            return Ok(false);
        };
        if tree.kind != Kind::Tree {
            bail!(message!("Expected object of kind Tree but got {} at {oid}", tree.kind).validation());
        }
        let tree = gix_object::TreeRef::from_bytes(tree.data, tree.object_hash)
            .or_raise(|| message!("Could not decode tree {oid}").corrupted())?;

        for entry_ref in tree.entries.iter() {
            match entry_ref.mode.kind() {
                EntryKind::Tree => {
                    let tree_id = entry_ref.oid.to_owned();
                    tree_ids.push_back(tree_id);
                }
                EntryKind::Blob | EntryKind::BlobExecutable | EntryKind::Link => {
                    let blob_id = entry_ref.oid.to_owned();
                    if self.seen.insert(blob_id) {
                        check_blob(&self.db, &blob_id, &mut self.missing_cb).inspect_err(|_| {
                            self.seen.take(&blob_id);
                        })?;
                    }
                }
                EntryKind::Commit => {
                    // Skip submodules as they wouldn't be in this repository!
                }
            }
        }
        Ok(true)
    }
}

fn check_blob<F>(db: impl Exists, oid: &ObjectId, mut missing_cb: F) -> Result
where
    F: FnMut(&ObjectId, Kind),
{
    if !db.exists(oid)? {
        missing_cb(oid, Kind::Blob);
    }
    Ok(())
}

/// Raw object structure checks and Git-compatible diagnostic policy.
pub mod objects;
