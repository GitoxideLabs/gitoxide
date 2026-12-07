use gix_error::{Error, ErrorExt, OptionExt, Result, ResultExt, corruption, message};
use gix_hash::oid;
use gix_hashtable::hash_table::{Entry, HashTable};
use gix_object::FindExt;
use gix_revwalk::PriorityQueue;
use smallvec::SmallVec;

use crate::commit::{
    Info, ParentIds, Parents, Topo,
    topo::{Commit, CommitIdx, GraphCommit, Sorting, WalkFlags},
};

fn missing_indegree() -> Error {
    message("Indegree information is missing").corrupted_error()
}

// Git's priority queue works as a LIFO stack if no compare function is set,
// which is the case for `--topo-order.` However, even in that case the initial
// items of the queue are sorted according to the commit time before beginning
// the walk.
#[derive(Debug)]
pub(in crate::commit) enum Queue {
    Date(PriorityQueue<i64, CommitIdx>),
    Topo(Vec<(i64, CommitIdx)>),
}

impl Queue {
    pub(super) fn new(s: Sorting) -> Self {
        match s {
            Sorting::DateOrder => Self::Date(PriorityQueue::new()),
            Sorting::TopoOrder => Self::Topo(vec![]),
        }
    }

    pub(super) fn push(&mut self, commit_time: i64, idx: CommitIdx) {
        match self {
            Self::Date(q) => q.insert(commit_time, idx),
            Self::Topo(q) => q.push((commit_time, idx)),
        }
    }

    fn pop(&mut self) -> Option<CommitIdx> {
        match self {
            Self::Date(q) => q.pop().map(|(_, idx)| idx),
            Self::Topo(q) => q.pop().map(|(_, idx)| idx),
        }
    }

    pub(super) fn initial_sort(&mut self) {
        if let Self::Topo(inner_vec) = self {
            inner_vec.sort_by_key(|a| a.0);
        }
    }

    pub(super) fn clear(&mut self) {
        match self {
            Self::Date(q) => q.clear(),
            Self::Topo(q) => q.clear(),
        }
    }
}

impl<Find, Predicate> Topo<Find, Predicate>
where
    Find: gix_object::Find,
    Predicate: FnMut(&oid) -> bool,
{
    fn cutoff(&self, generation: u64) -> u64 {
        if self.commit_graph.is_some() { generation } else { 0 }
    }

    pub(super) fn priority(&self, idx: CommitIdx) -> u64 {
        if let Some(graph) = &self.commit_graph
            && self.commits[idx.index()].flags.contains(WalkFlags::InGraph)
        {
            let commit = &self.graph_commits[idx.index()];
            graph
                .generation_order()
                .priority(Some(commit.generation), commit.corrected_commit_date)
                .unwrap_or(u64::MAX)
        } else {
            u64::MAX
        }
    }

    pub(super) fn compute_indegrees_to_depth(&mut self, gen_cutoff: u64) -> Result {
        while let Some((generation, _)) = self.indegree_queue.peek() {
            if *generation >= self.cutoff(gen_cutoff) {
                self.indegree_walk_step()?;
            } else {
                break;
            }
        }

        Ok(())
    }

    fn indegree_walk_step(&mut self) -> Result {
        if let Some((generation, idx)) = self.indegree_queue.pop() {
            self.explore_to_depth(generation)?;

            for parent_idx in self.collect_parents(idx)? {
                let parent = &mut self.commits[parent_idx.index()];
                if parent.flags.contains(WalkFlags::HasIndegree) {
                    parent.indegree = parent
                        .indegree
                        .checked_add(1)
                        .ok_or_raise(|| message("too many edges to one commit"))?;
                } else {
                    parent.flags |= WalkFlags::HasIndegree;
                    parent.indegree = 2;
                }

                if !parent.flags.contains(WalkFlags::InDegree) {
                    parent.flags |= WalkFlags::InDegree;
                    self.indegree_queue.insert(self.priority(parent_idx), parent_idx);
                }
            }
        }
        Ok(())
    }

    pub(super) fn explore_to_depth(&mut self, gen_cutoff: u64) -> Result {
        while let Some((generation, _)) = self.explore_queue.peek() {
            if *generation >= self.cutoff(gen_cutoff) {
                self.explore_walk_step()?;
            } else {
                break;
            }
        }
        Ok(())
    }

    fn explore_walk_step(&mut self) -> Result {
        if let Some((_, idx)) = self.explore_queue.pop() {
            let parents = self.collect_parents(idx)?;
            self.process_parents(idx, &parents)?;

            for parent_idx in parents {
                let parent = &mut self.commits[parent_idx.index()];
                if !parent.flags.contains(WalkFlags::Explored) {
                    parent.flags |= WalkFlags::Explored;
                    self.explore_queue.insert(self.priority(parent_idx), parent_idx);
                }
            }
        }
        Ok(())
    }

    fn expand_topo_walk(&mut self, idx: CommitIdx) -> Result {
        let parents = self.collect_parents(idx)?;
        self.process_parents(idx, &parents)?;

        for parent_idx in parents {
            let parent = &self.commits[parent_idx.index()];
            if parent.flags.contains(WalkFlags::Uninteresting) {
                continue;
            }

            let cutoff = self.cutoff(self.priority(parent_idx));
            if cutoff < self.min_gen {
                self.min_gen = cutoff;
                self.compute_indegrees_to_depth(self.min_gen)?;
            }

            let parent = &mut self.commits[parent_idx.index()];
            if !parent.flags.contains(WalkFlags::HasIndegree) {
                return Err(missing_indegree());
            }
            parent.indegree -= 1;
            if parent.indegree == 1 {
                self.topo_queue.push(parent.commit_time, parent_idx);
            }
        }

        Ok(())
    }

    fn process_parents(&mut self, idx: CommitIdx, parents: &[CommitIdx]) -> Result {
        let commit = &mut self.commits[idx.index()];
        if commit.flags.contains(WalkFlags::Added) {
            return Ok(());
        }

        commit.flags |= WalkFlags::Added;

        // Hidden ancestry follows all parents, even in first-parent mode.
        if commit.flags.contains(WalkFlags::Uninteresting) {
            for &parent_idx in parents {
                self.load_parents(parent_idx, false)?;
                for pool_idx in self.commits[parent_idx.index()].parents_range(false) {
                    let grand_parent_idx = self.parents_pool[pool_idx];
                    self.load(grand_parent_idx)?;
                    self.mark_uninteresting(grand_parent_idx);
                }
                self.mark_uninteresting(parent_idx);
            }
        }
        Ok(())
    }

    fn mark_uninteresting(&mut self, idx: CommitIdx) {
        let commit = &mut self.commits[idx.index()];
        if commit.flags.contains(WalkFlags::Uninteresting) {
            return;
        }
        commit.flags |= WalkFlags::Uninteresting;
        if commit.flags.contains(WalkFlags::Added) {
            // A late hidden mark must reach every parent, including ones skipped by first-parent traversal.
            commit.flags.remove(WalkFlags::Added);
            self.explore_queue.insert(self.priority(idx), idx);
        }
    }

    /// Return the parents to traverse from the loaded commit at `idx`, all of which are loaded as well.
    fn collect_parents(&mut self, idx: CommitIdx) -> Result<SmallVec<[CommitIdx; 2]>> {
        let commit = &self.commits[idx.index()];
        if commit.flags.contains(WalkFlags::Pruned) {
            return Ok(SmallVec::new());
        }
        let uninteresting = commit.flags.contains(WalkFlags::Uninteresting);
        let first_only = matches!(self.parents, Parents::First) && !uninteresting;
        self.load_parents(idx, first_only)?;

        let mut parents = SmallVec::new();
        for pool_idx in self.commits[idx.index()].parents_range(first_only) {
            let parent_idx = self.parents_pool[pool_idx];
            if uninteresting || is_selected(&mut self.commits, &mut self.predicate, parent_idx) {
                parents.push(parent_idx);
            }
        }
        for parent_idx in &parents {
            self.load(*parent_idx)?;
        }
        Ok(parents)
    }

    /// Read generation and commit time of the commit at `idx`, unless this was done before.
    pub(super) fn load(&mut self, idx: CommitIdx) -> Result {
        let commit = &mut self.commits[idx.index()];
        if commit.flags.contains(WalkFlags::Loaded) {
            return Ok(());
        }
        if let Some(graph) = &self.commit_graph {
            if !commit.flags.contains(WalkFlags::InGraph)
                && let Some(pos) = graph.lookup(commit.id)
            {
                commit.flags |= WalkFlags::InGraph;
                graph_commit_slot(&mut self.graph_commits, idx).pos = pos;
            }
            if commit.flags.contains(WalkFlags::InGraph) {
                let cached = &mut self.graph_commits[idx.index()];
                let graph_commit = graph.commit_at(cached.pos);
                cached.generation = graph_commit.generation();
                cached.corrected_commit_date = graph_commit.corrected_commit_date()?;
                commit.flags |= WalkFlags::Loaded;
                commit.commit_time = graph_commit.committer_timestamp() as i64;
                return Ok(());
            }
        }
        self.load_from_odb(idx)
    }

    /// Read the parents of the loaded commit at `idx`, unless this was done before.
    pub(super) fn load_parents(&mut self, idx: CommitIdx, first_only: bool) -> Result {
        let commit = &self.commits[idx.index()];
        if commit.flags.contains(WalkFlags::ParentsLoaded) || (first_only && commit.parents_len != 0) {
            return Ok(());
        }
        let Some(graph) = &self.commit_graph else {
            return self.load_from_odb(idx);
        };
        debug_assert!(
            commit.flags.contains(WalkFlags::Loaded | WalkFlags::InGraph),
            "only commits in the graph are loaded without their parents"
        );
        let parents_start = self.parents_pool.len();
        for parent_pos in graph.commit_at(self.graph_commits[idx.index()].pos).iter_parents() {
            let parent_pos = match parent_pos {
                Ok(pos) => pos,
                Err(err) => {
                    self.commit_graph = None;
                    return Err(err);
                }
            };
            let parent_idx = intern(&mut self.commits, &mut self.commit_idx_by_id, graph.id_at(parent_pos))?;
            let parent = &mut self.commits[parent_idx.index()];
            parent.flags |= WalkFlags::InGraph;
            graph_commit_slot(&mut self.graph_commits, parent_idx).pos = parent_pos;
            self.parents_pool.push(parent_idx);
            if first_only {
                // A late hidden mark can still request all parents. Don't inspect side edges before then.
                return self.set_parents(idx, parents_start, false);
            }
        }
        self.set_parents(idx, parents_start, true)
    }

    /// Read the parents and commit time of the commit at `idx` from the object database.
    fn load_from_odb(&mut self, idx: CommitIdx) -> Result {
        let parents_start = self.parents_pool.len();
        let commit_iter = self
            .find
            .find_commit_iter(&self.commits[idx.index()].id, &mut self.buf)?;
        let mut commit_time = 0;
        for token in commit_iter {
            use gix_object::commit::ref_iter::Token as T;
            match token {
                Ok(T::Tree { .. }) => continue,
                Ok(T::Parent { id }) => {
                    if !self.odb_first_parent_only || self.parents_pool.len() == parents_start {
                        let parent_idx = intern(&mut self.commits, &mut self.commit_idx_by_id, &id)?;
                        self.parents_pool.push(parent_idx);
                    }
                }
                Ok(T::Author { .. }) => continue,
                Ok(T::Committer { signature }) => {
                    commit_time = signature.seconds();
                    break;
                }
                Ok(_unused_token) => break,
                Err(err) => {
                    return Err(err.and_raise(corruption("A commit could not be decoded during traversal")));
                }
            }
        }
        let commit = &mut self.commits[idx.index()];
        commit.flags |= WalkFlags::Loaded;
        commit.commit_time = commit_time;
        self.set_parents(idx, parents_start, true)
    }

    /// Let the commit at `idx` own all parents in the pool from `parents_start` onward.
    fn set_parents(&mut self, idx: CommitIdx, parents_start: usize, complete: bool) -> Result {
        let start =
            u32::try_from(parents_start).or_raise(|| message("too many parent edges in the topological walk"))?;
        let len = u32::try_from(self.parents_pool.len() - parents_start)
            .or_raise(|| message("too many parents of one commit"))?;
        let commit = &mut self.commits[idx.index()];
        commit.flags.set(WalkFlags::ParentsLoaded, complete);
        commit.parents_start = start;
        commit.parents_len = len;
        Ok(())
    }

    fn pop_commit(&mut self) -> Option<Result<Info>> {
        loop {
            let idx = self.topo_queue.pop()?;
            self.commits[idx.index()].indegree = 0;
            if let Err(e) = self.expand_topo_walk(idx) {
                return Some(Err(e));
            }

            let commit = &mut self.commits[idx.index()];
            if commit.flags.contains(WalkFlags::Yielded) {
                continue;
            }
            commit.flags |= WalkFlags::Yielded;
            let commit = &self.commits[idx.index()];
            let mut parent_ids = ParentIds::new();
            for parent_idx in &self.parents_pool[commit.parents_range(matches!(self.parents, Parents::First))] {
                parent_ids.push(self.commits[parent_idx.index()].id);
            }
            let (generation, ancestry_generation) = match &self.commit_graph {
                Some(graph) if commit.flags.contains(WalkFlags::InGraph) => {
                    let cached = &self.graph_commits[idx.index()];
                    let generation = Some(cached.generation);
                    (
                        generation,
                        graph
                            .generation_order()
                            .ancestry_generation(generation, cached.corrected_commit_date),
                    )
                }
                _ => (None, None),
            };
            return Some(Ok(Info {
                id: commit.id,
                parent_ids,
                generation,
                ancestry_generation,
                commit_time: Some(commit.commit_time),
            }));
        }
    }
}

impl<Find, Predicate> Iterator for Topo<Find, Predicate>
where
    Find: gix_object::Find,
    Predicate: FnMut(&oid) -> bool,
{
    type Item = Result<Info>;

    fn next(&mut self) -> Option<Self::Item> {
        let next = self.pop_commit()?;
        if next.is_err()
            && self.commit_graph.is_none()
            && let Some((tips, ends)) = self.graph_roots.take()
        {
            if let Err(err) = self.restart_without_graph(&tips, &ends) {
                return Some(Err(err));
            }
            return self.pop_commit();
        }
        Some(next)
    }
}

fn graph_commit_slot(commits: &mut Vec<GraphCommit>, idx: CommitIdx) -> &mut GraphCommit {
    let index = idx.index();
    if index >= commits.len() {
        commits.resize(index + 1, GraphCommit::default());
    }
    &mut commits[index]
}

/// Return the index of the commit with `id`, which is added to `commits` if it wasn't seen before.
pub(super) fn intern(
    commits: &mut Vec<Commit>,
    commit_idx_by_id: &mut HashTable<CommitIdx>,
    commit_id: &oid,
) -> Result<CommitIdx> {
    use std::hash::BuildHasher;
    let hasher = gix_hashtable::hash::Builder;
    match commit_idx_by_id.entry(
        hasher.hash_one(commit_id),
        |idx| commits[idx.index()].id == commit_id,
        |idx| hasher.hash_one(commits[idx.index()].id),
    ) {
        Entry::Occupied(entry) => Ok(*entry.get()),
        Entry::Vacant(entry) => {
            let idx = CommitIdx(
                u32::try_from(commits.len()).or_raise(|| message("too many commits in the topological walk"))?,
            );
            commits.push(Commit {
                id: commit_id.to_owned(),
                commit_time: 0,
                indegree: 0,
                parents_start: 0,
                parents_len: 0,
                flags: WalkFlags::empty(),
            });
            entry.insert(idx);
            Ok(idx)
        }
    }
}

pub(super) fn is_selected(commits: &mut [Commit], predicate: &mut impl FnMut(&oid) -> bool, idx: CommitIdx) -> bool {
    let commit = &mut commits[idx.index()];
    if !commit.flags.intersects(WalkFlags::Selected | WalkFlags::Rejected) {
        commit.flags.insert(if predicate(&commit.id) {
            WalkFlags::Selected
        } else {
            WalkFlags::Rejected
        });
    }
    commit.flags.contains(WalkFlags::Selected)
}
