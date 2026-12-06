/// Commit counts for a tip relative to a base.
#[derive(Debug, Default, Copy, Clone, Eq, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Outcome {
    /// Commits reachable from the tip, but not from the base.
    pub ahead: usize,
    /// Commits reachable from the base, but not from the tip.
    pub behind: usize,
}

pub(crate) mod function {
    use gix_error::{Result, ResultExt, message};
    use gix_hash::ObjectId;
    use gix_revwalk::graph;

    use super::Outcome;
    use crate::{
        Graph, PriorityQueue,
        merge_base::{
            Flags,
            function::{GenThenTime, GenerationKind, insert_input_commits},
        },
    };

    const BOTH: Flags = Flags::COMMIT1.union(Flags::COMMIT2);

    /// Count commits reachable exclusively from `tip_commit_id` or `base_commit_id`, matching
    /// `git rev-list --left-right --count tip...base`. Equal commits return zero for both counts.
    /// All input commits must exist. Missing parents are treated as the end of the available history.
    ///
    /// # Performance
    ///
    /// Reuse `graph` to retain cached commits between calls. Its flags are automatically cleared.
    /// With nonzero, unsaturated commit-graph generations, traversal stops once only shared history remains.
    /// Otherwise, the walk may visit all available ancestors to account for colors arriving at already visited commits.
    /// The walk uses corrected commit dates if every commit-graph layer provides them, and topological levels otherwise.
    /// When using corrected dates, it can defer shared commits whose topological levels are too low to reach the next exclusive commit.
    /// Exact counts can require substantially more traversal than [`is_ancestor()`](crate::merge_base::is_ancestor()).
    pub fn ahead_behind_counts(
        tip_commit_id: ObjectId,
        base_commit_id: ObjectId,
        graph: &mut Graph<'_, '_, graph::Commit<Flags>>,
    ) -> Result<Outcome> {
        let _span = gix_trace::coarse!("gix_revision::ahead_behind_counts()", ?tip_commit_id, ?base_commit_id);
        insert_input_commits(tip_commit_id, &[base_commit_id], graph)?;
        if tip_commit_id == base_commit_id {
            return Ok(Outcome::default());
        }

        graph.reset_commit_data(drop);
        let kind = GenerationKind::from_graph(graph);
        let bound_shared_history = matches!(kind, GenerationKind::CorrectedCommitDate)
            && graph
                .commit_graph()
                .is_some_and(gix_commitgraph::Graph::generation_numbers_available);
        let mut queue = PriorityQueue::new();
        let mut deferred_shared = PriorityQueue::new();
        let mut pending_exclusive = 2;
        let mut pending_outside_commit_graph = 0;
        let mut unreliable_generations = false;
        for (commit_id, color) in [(tip_commit_id, Flags::COMMIT1), (base_commit_id, Flags::COMMIT2)] {
            let commit = graph.get_mut(&commit_id).expect("input commits were inserted");
            let info = GenThenTime::new(commit, kind);
            pending_outside_commit_graph += usize::from(info.is_outside_commit_graph());
            unreliable_generations |= !info.has_reliable_generation() && !info.is_outside_commit_graph();
            commit.data = color | Flags::ENQUEUED;
            queue.insert(info, commit_id);
        }

        // Commits outside the commit-graph sort first; zero or saturated generations can violate parent ordering.
        while pending_exclusive != 0 || pending_outside_commit_graph != 0 || unreliable_generations {
            let next = if bound_shared_history {
                pop_with_topological_bound(&mut queue, &mut deferred_shared, graph)
            } else {
                queue.pop_value()
            };
            let Some(commit_id) = next else {
                break;
            };
            let commit = graph.get_mut(&commit_id).expect("everything queued is in graph");
            pending_outside_commit_graph -= usize::from(commit.generation.is_none());
            let colors = commit.data & BOTH;
            pending_exclusive -= usize::from(colors != BOTH);
            commit.data.remove(Flags::ENQUEUED);
            for parent_commit_id in commit.parents.clone() {
                graph
                    .get_or_insert_full_commit(parent_commit_id, |parent| {
                        if parent.data.contains(colors) {
                            return;
                        }
                        let info = GenThenTime::new(parent, kind);
                        unreliable_generations |= !info.has_reliable_generation() && !info.is_outside_commit_graph();
                        if parent.data.contains(Flags::ENQUEUED) {
                            pending_exclusive -= usize::from(!parent.data.contains(BOTH));
                        } else {
                            pending_outside_commit_graph += usize::from(info.is_outside_commit_graph());
                            queue.insert(info, parent_commit_id);
                            parent.data |= Flags::ENQUEUED;
                        }
                        parent.data |= colors;
                        pending_exclusive += usize::from(!parent.data.contains(BOTH));
                    })
                    .or_raise(|| message("could not insert parent commit into graph for ahead/behind traversal"))?;
            }
        }

        // Date ordering can revisit commits, so count only after their colors have settled.
        let mut counts = Outcome::default();
        graph.reset_commit_data(|flags| {
            let colors = flags & BOTH;
            counts.ahead += usize::from(colors == Flags::COMMIT1);
            counts.behind += usize::from(colors == Flags::COMMIT2);
        });
        Ok(counts)
    }

    fn pop_with_topological_bound(
        queue: &mut PriorityQueue<GenThenTime, ObjectId>,
        deferred_shared: &mut PriorityQueue<graph::Generation, ObjectId>,
        graph: &Graph<'_, '_, graph::Commit<Flags>>,
    ) -> Option<ObjectId> {
        while let Some((_, &commit_id)) = queue.peek() {
            let commit = graph.get(&commit_id).expect("everything queued is in graph");
            let level = commit.generation.filter(graph::Generation::is_reliable);
            if commit.data.contains(BOTH)
                && let Some(level) = level
            {
                deferred_shared.insert(level, commit_id);
                queue.pop_value();
                continue;
            }
            // The date-ordered queue accounts for commits with later corrected dates. A deferred
            // shared commit can only reach this commit if it has a higher topological level.
            if deferred_shared
                .peek()
                .is_some_and(|(shared_level, _)| level.is_none_or(|level| *shared_level > level))
            {
                return deferred_shared.pop_value();
            }
            return queue.pop_value();
        }
        deferred_shared.pop_value()
    }
}
