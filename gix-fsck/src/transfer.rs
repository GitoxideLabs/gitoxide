use std::sync::atomic::{AtomicBool, Ordering};

use gix_error::{Result, bail, message};
use gix_hash::ObjectId;
use gix_hashtable::sync::ObjectIdMap;
use gix_object::{FindExt, FindObjectOrHeader, Kind};
use gix_parallel::{SendIfParallel, ThreadPool};

/// Verify the trees of incoming commits, skipping objects reachable from trusted `boundary` trees.
///
/// Each entry in `trees` pairs a root with an optional parent tree for incremental checking.
/// The caller must check **every** incoming commit and ensure each parent is either already
/// connected or also checked in this acyclic history. A parent comparison is conditional on
/// that parent's success, so comparisons can run in any order. Gitlinks are excluded.
///
/// All work is joined before returning, including after an error or interruption.
pub fn check_trees(
    db: impl FindObjectOrHeader + Clone + SendIfParallel,
    boundary: Vec<ObjectId>,
    trees: Vec<(ObjectId, Option<ObjectId>)>,
    pool: &ThreadPool,
    should_interrupt: &(dyn Fn() -> bool + Sync),
) -> Result {
    if trees.is_empty() {
        return Ok(());
    }
    let check = Check {
        pool,
        should_interrupt,
        failed: AtomicBool::new(false),
        trees: Default::default(),
        blobs: Default::default(),
    };
    // Leave spare branches for thieves when a single large subtree dominates the walk.
    let jobs = if pool.size() == 1 { 1 } else { pool.size() * 8 };
    pool.install(move || {
        if !boundary.is_empty() {
            check.walk(
                db.clone(),
                boundary.into_iter().map(|id| (id, None)).collect(),
                true,
                jobs,
            )?;
        }
        check.walk(db, trees, false, jobs)
    })
}

struct Check<'a> {
    pool: &'a ThreadPool,
    should_interrupt: &'a (dyn Fn() -> bool + Sync),
    failed: AtomicBool,
    trees: ObjectIdMap<()>,
    blobs: ObjectIdMap<()>,
}

impl Check<'_> {
    fn walk(
        &self,
        db: impl FindObjectOrHeader + Clone + SendIfParallel,
        mut pending: Vec<(ObjectId, Option<ObjectId>)>,
        marking: bool,
        jobs: usize,
    ) -> Result {
        let (mut buf, mut base_buf) = (Vec::new(), Vec::new());
        while !pending.is_empty() {
            if self.failed.load(Ordering::Relaxed) {
                return Ok(());
            }
            if (self.should_interrupt)() {
                bail!(message("Connectivity check interrupted").cancelled());
            }
            if jobs > 1 && pending.len() > 1 {
                let rest = pending.split_off(pending.len() / 2);
                let other_db = db.clone();
                let (left, right) = self.pool.join(
                    move || {
                        self.walk(db, pending, marking, jobs / 2)
                            .inspect_err(|_| self.failed.store(true, Ordering::Relaxed))
                    },
                    move || {
                        self.walk(other_db, rest, marking, jobs - jobs / 2)
                            .inspect_err(|_| self.failed.store(true, Ordering::Relaxed))
                    },
                );
                return left.and(right);
            }
            let (tree_id, base) = pending.pop().expect("nonempty");
            // Only unconditional work can be shared, otherwise two comparisons could rely on each other.
            if base == Some(tree_id) || (base.is_none() && self.trees.insert(tree_id, ()).is_some()) {
                continue;
            }
            let mut parent = base
                .map(|id| db.find_tree(&id, &mut base_buf))
                .transpose()?
                .into_iter()
                .flat_map(|tree| tree.entries)
                .peekable();
            for entry in db.find_tree_iter(&tree_id, &mut buf)? {
                let entry = entry?;
                if entry.mode.is_commit() {
                    continue;
                }
                while parent.peek().is_some_and(|old| old < &entry) {
                    parent.next();
                }
                let prior = parent
                    .next_if(|old| old.cmp(&entry).is_eq())
                    .filter(|old| !old.mode.is_commit())
                    .map(|old| old.oid.to_owned());
                let id = entry.oid.to_owned();
                if prior == Some(id) {
                    continue;
                }
                if entry.mode.is_tree() {
                    pending.push((id, prior));
                } else if self.blobs.insert(id, ()).is_none() && !marking {
                    let Some(header) = db.try_header(&id)? else {
                        bail!(message!("Missing blob {id} in tree {tree_id}").not_found());
                    };
                    if header.kind != Kind::Blob {
                        bail!(message!("Expected a blob at {id}").corrupted());
                    }
                }
            }
        }
        Ok(())
    }
}
