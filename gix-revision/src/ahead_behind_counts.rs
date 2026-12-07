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
    use gix_commitgraph::{AncestryGeneration, GenerationOrder};
    use gix_error::{Result, ResultExt, message};
    use gix_hash::ObjectId;
    use gix_revwalk::graph;

    use super::Outcome;
    use crate::{
        Graph, PriorityQueue,
        merge_base::{
            Flags,
            function::{generation_priority, insert_input_commits},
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
    /// With reliable commit-graph generations, traversal stops once only shared history remains. Uncomputed topological
    /// levels in any layer prevent that shortcut when topological levels are used. The walk may then visit all available
    /// ancestors to account for colors arriving at already visited commits.
    /// The walk uses corrected commit dates if every commit-graph layer provides them, and topological levels otherwise.
    /// When using corrected dates, it can defer shared commits whose reliable topological levels are too low to reach the
    /// next exclusive commit, provided all layers have computed topological levels.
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
        let order = graph.generation_order();
        let topological_order = order.topological();
        let bound_shared_history = order.uses_corrected_commit_dates() && topological_order.allows_cutoffs();
        let mut queue = PriorityQueue::new();
        let mut deferred_shared = PriorityQueue::new();
        let mut pending_exclusive = 2;
        let mut pending_outside_commit_graph = 0;
        let mut unreliable_generations = !order.allows_cutoffs();
        for (commit_id, color) in [(tip_commit_id, Flags::COMMIT1), (base_commit_id, Flags::COMMIT2)] {
            let commit = graph.get_mut(&commit_id).expect("input commits were inserted");
            let priority = generation_priority(commit, order);
            pending_outside_commit_graph += usize::from(commit.generation.is_none());
            unreliable_generations |= commit.generation.is_some() && !order.is_reliable_priority(priority);
            commit.data = color | Flags::ENQUEUED;
            queue.insert((priority, commit.commit_time), commit_id);
        }

        // Commits outside the commit-graph sort first; zero or saturated generations can violate parent ordering.
        while pending_exclusive != 0 || pending_outside_commit_graph != 0 || unreliable_generations {
            let next = if bound_shared_history {
                pop_with_topological_bound(&mut queue, &mut deferred_shared, graph, topological_order)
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
                        let priority = generation_priority(parent, order);
                        unreliable_generations |= parent.generation.is_some() && !order.is_reliable_priority(priority);
                        if parent.data.contains(Flags::ENQUEUED) {
                            pending_exclusive -= usize::from(!parent.data.contains(BOTH));
                        } else {
                            pending_outside_commit_graph += usize::from(parent.generation.is_none());
                            queue.insert((priority, parent.commit_time), parent_commit_id);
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
        queue: &mut PriorityQueue<(u64, gix_date::SecondsSinceUnixEpoch), ObjectId>,
        deferred_shared: &mut PriorityQueue<graph::Generation, ObjectId>,
        graph: &Graph<'_, '_, graph::Commit<Flags>>,
        topological_order: GenerationOrder,
    ) -> Option<ObjectId> {
        while let Some((_, &commit_id)) = queue.peek() {
            let commit = graph.get(&commit_id).expect("everything queued is in graph");
            let level = commit
                .ancestry_generation(topological_order)
                .and_then(AncestryGeneration::topological_level);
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
