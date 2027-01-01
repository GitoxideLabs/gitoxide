/// Commit counts for a tip relative to a base.
#[derive(Debug, Default, Copy, Clone, Eq, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Outcome {
    /// Commits reachable from the tip, but not from the base.
    pub ahead: usize,
    /// Commits reachable from the base, but not from the tip.
    pub behind: usize,
}

/// Control the accuracy of [`crate::ahead_behind_counts()`] without a commit-graph.
#[derive(Debug, Default, Copy, Clone, Eq, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Options {
    /// Disable the date cutoff to keep counts exact even with skewed commit dates.
    /// This can require visiting all available ancestors. With a commit-graph, counts are always exact.
    pub require_exact: bool,
}

pub(crate) mod function {
    use gix_error::{Result, ResultExt, message};
    use gix_hash::ObjectId;
    use gix_revwalk::{Graph, graph, paint};

    use super::{Options, Outcome};
    use crate::merge_base::{Flags, function::insert_input_commits};

    const BOTH: Flags = Flags::COMMIT1.union(Flags::COMMIT2);

    /// Count commits reachable exclusively from `tip_commit_id` or `base_commit_id` using `graph`.
    /// Equal commits return zero for both counts. Both inputs must exist; missing parents end the available history.
    ///
    /// Without a commit-graph, the default `options` allow a date cutoff modeled on Git's `rev-list --left-right
    /// --count tip...base`. The walk allows five shared commits once the queue contains only shared commits older
    /// than the last exclusive commit. Clock skew can cause overcounts; set [`Options::require_exact`] to prevent this.
    /// With a commit-graph the result is always exact, unlike Git's revision walk which can still apply its date cutoff.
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
        options: Options,
    ) -> Result<Outcome> {
        let _span = gix_trace::coarse!("gix_revision::ahead_behind_counts()", ?tip_commit_id, ?base_commit_id);
        let mut queue = paint::Queue::new(graph.commit_graph(), options.require_exact, BOTH, Flags::ENQUEUED);
        let bases = if queue.uses_date_cutoff() {
            // Like Git's handle_dotdot_1(), exclude merge bases before a backdated tip can make us
            // revisit its base and spend an extra lookahead step. This also validates both inputs.
            crate::merge_base(tip_commit_id, &[base_commit_id], graph)?
        } else {
            insert_input_commits(tip_commit_id, &[base_commit_id], graph)?;
            None
        };
        if tip_commit_id == base_commit_id {
            return Ok(Outcome::default());
        }

        graph.reset_commit_data(drop);
        let tips = [(tip_commit_id, Flags::COMMIT1), (base_commit_id, Flags::COMMIT2)];
        for (commit_id, color) in bases.into_iter().flatten().map(|id| (id, BOTH)).chain(tips) {
            queue.insert(graph, commit_id, color)?;
        }

        while let Some((_, colors, parents)) = queue.pop(graph) {
            for parent_commit_id in parents {
                queue
                    .insert(graph, parent_commit_id, colors)
                    .or_raise(|| message("could not insert parent commit into graph for ahead/behind traversal"))?;
            }
        }

        // Date ordering can revisit commits, so use the colors left by the walk.
        let mut counts = Outcome::default();
        graph.reset_commit_data(|flags| {
            let colors = flags & BOTH;
            counts.ahead += usize::from(colors == Flags::COMMIT1);
            counts.behind += usize::from(colors == Flags::COMMIT2);
        });
        Ok(counts)
    }
}
