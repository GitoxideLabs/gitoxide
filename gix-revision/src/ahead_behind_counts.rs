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
            function::{GenThenTime, GenerationKind, ParentsBuf, insert_input_commits, parent_position},
        },
    };

    /// Count commits reachable exclusively from `tip_commit_id` or `base_commit_id`, matching
    /// `git rev-list --left-right --count tip...base`. Equal commits return zero for both counts.
    /// All input commits must exist. Missing parents are treated as the end of the available history.
    ///
    /// # Performance
    ///
    /// Reuse `graph` to retain cached commits between calls. Its flags are automatically cleared.
    /// With nonzero, unsaturated commit-graph generations, traversal stops once only shared history remains.
    /// Otherwise, the walk may visit all available ancestors to account for colors arriving at already visited commits.
    /// Like in Git, the generation is the corrected commit date if all layers of the commit-graph have it, which limits
    /// the walk to recent history, or the topological level otherwise.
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
        let both = Flags::COMMIT1 | Flags::COMMIT2;
        let mut queue = PriorityQueue::new();
        let mut pending_exclusive = 2;
        let mut pending_outside_commit_graph = 0;
        let mut unreliable_generations = false;
        for (commit_id, color) in [(tip_commit_id, Flags::COMMIT1), (base_commit_id, Flags::COMMIT2)] {
            let commit = graph.get_mut(&commit_id).expect("input commits were inserted");
            let info = GenThenTime::new(commit, kind);
            pending_outside_commit_graph += usize::from(info.is_outside_commit_graph());
            unreliable_generations |= !info.has_reliable_generation() && !info.is_outside_commit_graph();
            commit.data = color | Flags::ENQUEUED;
            queue.insert(info, (commit_id, None));
        }

        let mut parents_buf = ParentsBuf::default();
        let mut extra_positions = Vec::new();

        // Uncached commits sort before cached ones; zero or saturated generations can violate parent ordering.
        while pending_exclusive != 0 || pending_outside_commit_graph != 0 || unreliable_generations {
            let Some((info, (commit_id, commit_pos))) = queue.pop() else {
                break;
            };
            pending_outside_commit_graph -= usize::from(info.is_outside_commit_graph());
            let commit = graph.get_mut(&commit_id).expect("everything queued is in graph");
            let colors = commit.data & both;
            pending_exclusive -= usize::from(colors != both);
            commit.data.remove(Flags::ENQUEUED);
            extra_positions.clear();
            for (parent_index, &parent_commit_id) in parents_buf.copy(&commit.parents).iter().enumerate() {
                let known_pos = |cache: &gix_commitgraph::Graph| {
                    parent_position(cache, commit_pos, parent_index, &mut extra_positions)
                };
                graph
                    .get_or_insert_full_commit_at(parent_commit_id, known_pos, |parent, parent_pos| {
                        if parent.data.contains(colors) {
                            return;
                        }
                        let info = GenThenTime::new(parent, kind);
                        unreliable_generations |= !info.has_reliable_generation() && !info.is_outside_commit_graph();
                        if parent.data.contains(Flags::ENQUEUED) {
                            pending_exclusive -= usize::from((parent.data & both) != both);
                        } else {
                            pending_outside_commit_graph += usize::from(info.is_outside_commit_graph());
                            queue.insert(info, (parent_commit_id, parent_pos));
                            parent.data |= Flags::ENQUEUED;
                        }
                        parent.data |= colors;
                        pending_exclusive += usize::from((parent.data & both) != both);
                    })
                    .or_raise(|| message("could not insert parent commit into graph for ahead/behind traversal"))?;
            }
        }

        // Date ordering can revisit commits, so count only after their colors have settled.
        let mut counts = Outcome::default();
        graph.reset_commit_data(|flags| {
            let colors = flags & both;
            counts.ahead += usize::from(colors == Flags::COMMIT1);
            counts.behind += usize::from(colors == Flags::COMMIT2);
        });
        Ok(counts)
    }
}
