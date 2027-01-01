use gix_error::Result;
use std::collections::HashSet;

use gix_hash::{ObjectId, oid};
use gix_revwalk::PriorityQueue;

use crate::commit::{
    Parents, Topo,
    topo::{
        CommitIdx, Sorting, WalkFlags,
        iter::{intern, is_selected},
    },
};

/// Builder for [`Topo`].
pub struct Builder<Find, Predicate> {
    commit_graph: Option<gix_commitgraph::Graph>,
    find: Find,
    predicate: Predicate,
    sorting: Sorting,
    parents: Parents,
    tips: Vec<ObjectId>,
    tips_seen: HashSet<ObjectId>,
    ends: Vec<ObjectId>,
    require_exact: bool,
}

impl<Find> Builder<Find, fn(&oid) -> bool>
where
    Find: gix_object::Find,
{
    /// Create a new `Builder` for a [`Topo`] that reads commits from a repository with `find`.
    /// starting at the `tips` and ending at the `ends`. Like `git rev-list
    /// --topo-order ^ends tips`.
    pub fn from_iters(
        find: Find,
        tips: impl IntoIterator<Item = impl Into<ObjectId>>,
        ends: Option<impl IntoIterator<Item = impl Into<ObjectId>>>,
    ) -> Self {
        Self::new(find).with_tips(tips).with_ends(ends.into_iter().flatten())
    }

    /// Create a new `Builder` for a [`Topo`] that reads commits from a
    /// repository with `find`.
    pub fn new(find: Find) -> Self {
        Self {
            commit_graph: Default::default(),
            find,
            sorting: Default::default(),
            parents: Default::default(),
            tips: Default::default(),
            tips_seen: Default::default(),
            ends: Default::default(),
            require_exact: false,
            predicate: |_| true,
        }
    }

    /// Include a commit and traverse its parents only if `predicate` returns `true`.
    /// The predicate runs once per visible candidate, before looking it up. Rejected paths
    /// stop, but their ancestors can still be reached through other accepted paths.
    /// Hidden ancestry always follows all parents, independently of this predicate.
    pub fn with_predicate<Predicate>(self, predicate: Predicate) -> Builder<Find, Predicate>
    where
        Predicate: FnMut(&oid) -> bool,
    {
        Builder {
            commit_graph: self.commit_graph,
            find: self.find,
            sorting: self.sorting,
            parents: self.parents,
            tips: self.tips,
            tips_seen: self.tips_seen,
            ends: self.ends,
            require_exact: self.require_exact,
            predicate,
        }
    }
}

impl<Find, Predicate> Builder<Find, Predicate>
where
    Find: gix_object::Find,
    Predicate: FnMut(&oid) -> bool,
{
    /// Add commits to start reading from.
    ///
    /// The behavior is similar to specifying additional `tips` in `git rev-list --topo-order ^ends tips`.
    pub fn with_tips(mut self, tips: impl IntoIterator<Item = impl Into<ObjectId>>) -> Self {
        for tip in tips.into_iter().map(Into::into) {
            if self.tips_seen.insert(tip) {
                self.tips.push(tip);
            }
        }
        self
    }

    /// Add commits ending the traversal.
    ///
    /// These commits themselves will not be read, i.e. the behavior is similar to specifying additional
    /// `ends` in `git rev-list --topo-order ^ends tips`.
    pub fn with_ends(mut self, ends: impl IntoIterator<Item = impl Into<ObjectId>>) -> Self {
        self.ends.extend(ends.into_iter().map(Into::into));
        self
    }

    /// Set the `sorting` to use for the topological walk.
    pub fn sorting(mut self, sorting: Sorting) -> Self {
        self.sorting = sorting;
        self
    }

    /// Specify how to handle commit `parents` during traversal.
    pub fn parents(mut self, parents: Parents) -> Self {
        self.parents = parents;
        self
    }

    /// Set or unset the `commit_graph` to use for the iteration.
    ///
    /// Like in Git, its corrected commit dates limit how much history is visited before yielding commits
    /// if all of its layers have them, with topological generations doing so otherwise.
    pub fn with_commit_graph(mut self, commit_graph: Option<gix_commitgraph::Graph>) -> Self {
        self.commit_graph = commit_graph;
        self
    }

    /// Like [`crate::commit::Simple::require_exact()`], disable the date cutoff when `require_exact` is true.
    pub fn require_exact(mut self, require_exact: bool) -> Self {
        self.require_exact = require_exact;
        self
    }

    /// Build a new [`Topo`] instance.
    ///
    /// Without a commit graph, this visits the visible history before yielding commits.
    /// Unless [`Self::require_exact()`] is enabled, Git's date heuristic limits hidden ancestry,
    /// which can leave hidden ancestors beyond the stopping point when clocks are skewed.
    /// With a commit graph containing an uncomputed-generation layer, this explores all reachable
    /// history and computes indegrees before yielding, while still using the graph for lookups.
    /// An unreadable graph parent edge restarts the walk from the object database and skips commits already yielded.
    pub fn build(self) -> Result<Topo<Find, Predicate>> {
        let mut w = Topo {
            require_exact: self.require_exact,
            odb_first_parent_only: matches!(self.parents, Parents::First)
                && (self.commit_graph.is_none() || self.ends.is_empty()),
            commit_graph: self.commit_graph,
            graph_commits: Vec::new(),
            graph_roots: None,
            find: self.find,
            predicate: self.predicate,
            commits: Vec::new(),
            commit_idx_by_id: Default::default(),
            parents_pool: Vec::new(),
            explore_queue: PriorityQueue::new(),
            indegree_queue: PriorityQueue::new(),
            topo_queue: super::iter::Queue::new(self.sorting),
            parents: self.parents,
            min_gen: u64::MAX,
            buf: vec![],
        };
        let mut tips = Vec::new();
        for tip_id in &self.tips {
            let idx = intern(&mut w.commits, &mut w.commit_idx_by_id, tip_id)?;
            if is_selected(&mut w.commits, &mut w.predicate, idx) {
                tips.push(idx);
            }
        }
        let ends: Vec<_> = self
            .ends
            .iter()
            .map(|end_id| intern(&mut w.commits, &mut w.commit_idx_by_id, end_id))
            .collect::<Result<_>>()?;
        let had_graph = w.commit_graph.is_some();
        if let Err(err) = w.initialize(&tips, &ends) {
            if !had_graph || w.commit_graph.is_some() {
                return Err(err);
            }
            w.restart_without_graph(&tips, &ends)?;
        }
        if w.commit_graph.is_some() {
            w.graph_roots = Some((tips, ends));
        }
        Ok(w)
    }
}

impl<Find, Predicate> Topo<Find, Predicate>
where
    Find: gix_object::Find,
    Predicate: FnMut(&oid) -> bool,
{
    pub(super) fn restart_without_graph(&mut self, tips: &[CommitIdx], ends: &[CommitIdx]) -> Result {
        // Queues, indegrees and hidden flags may have been computed from graph edges.
        // Keep predicate decisions and suppress commits returned before the fallback.
        for commit in &mut self.commits {
            commit.flags &= WalkFlags::Selected | WalkFlags::Rejected | WalkFlags::Yielded;
            commit.parents_start = 0;
            commit.parents_len = 0;
        }
        self.graph_commits = Vec::new();
        self.parents_pool.clear();
        self.explore_queue.clear();
        self.indegree_queue.clear();
        self.topo_queue.clear();
        self.odb_first_parent_only = matches!(self.parents, Parents::First);
        self.min_gen = u64::MAX;
        self.initialize(tips, ends)
    }

    fn initialize(&mut self, tips: &[CommitIdx], ends: &[CommitIdx]) -> Result {
        // Both tips and ends start in the explore and indegree queues.
        let tip_flags = WalkFlags::Explored | WalkFlags::InDegree | WalkFlags::HasIndegree;
        let end_flags = tip_flags | WalkFlags::Uninteresting;

        for (idx, flags) in tips
            .iter()
            .map(|idx| (*idx, tip_flags))
            .chain(ends.iter().map(|idx| (*idx, end_flags)))
        {
            self.load(idx)?;
            let priority = self.priority(idx);
            let commit = &mut self.commits[idx.index()];
            commit.indegree = 1;
            commit.flags |= flags;

            self.min_gen = self.min_gen.min(priority);
            self.explore_queue.insert(priority, idx);
            self.indegree_queue.insert(priority, idx);
        }

        if self.commit_graph.is_none() && !ends.is_empty() {
            let mut sorted_tips: Vec<_> = tips.iter().map(|idx| self.commits[idx.index()].id).collect();
            let end_ids: Vec<_> = ends.iter().map(|idx| self.commits[idx.index()].id).collect();
            sorted_tips.sort_unstable();
            let hidden = crate::commit::simple::compute_hidden_frontier(
                &sorted_tips,
                &end_ids,
                &self.find,
                None,
                self.parents,
                self.require_exact,
                |id| {
                    let idx = intern(&mut self.commits, &mut self.commit_idx_by_id, id)?;
                    Ok(is_selected(&mut self.commits, &mut self.predicate, idx))
                },
            )?;
            // Limit the range before computing indegrees, as Git does before sorting a limited walk.
            for id in hidden.keys().chain(&end_ids) {
                let idx = intern(&mut self.commits, &mut self.commit_idx_by_id, id)?;
                self.commits[idx.index()].flags |= WalkFlags::Uninteresting | WalkFlags::Pruned;
            }
        } else {
            // NOTE: Parents of the ends must also be marked uninteresting for some
            // reason. See handle_commit()
            for &end_idx in ends {
                self.load_parents(end_idx, false)?;
                for pool_idx in self.commits[end_idx.index()].parents_range(false) {
                    let parent_idx = self.parents_pool[pool_idx];
                    self.load(parent_idx)?;
                    self.commits[parent_idx.index()].flags |= WalkFlags::Uninteresting;
                }
            }
        }

        if self
            .commit_graph
            .as_ref()
            .is_some_and(|graph| !graph.generation_order().allows_cutoffs())
        {
            // An unseen zero-generation layer can lead back to higher generations. Settle all
            // hidden marks before counting indegrees, and disable depth limits for the whole walk.
            self.min_gen = 0;
            self.explore_to_depth(self.min_gen)?;
        }
        self.compute_indegrees_to_depth(self.min_gen)?;

        // NOTE: in Git the ends are also added to the topo_queue in addition to
        // the tips, but then in simplify_commit() Git is told to ignore it. For
        // now the tests pass.
        for &idx in tips {
            let commit = &self.commits[idx.index()];
            if commit.indegree == 1 && !commit.flags.contains(WalkFlags::Uninteresting) {
                self.topo_queue.push(commit.commit_time, idx);
            }
        }

        self.topo_queue.initial_sort();
        Ok(())
    }
}
