use std::cmp::{Ordering, Reverse};

use gix_commitgraph::{AncestryGeneration, GenerationOrder};
use gix_error::{OptionExt, Result, ResultExt, message};
use gix_hash::ObjectId;
use gix_revwalk::graph;

use crate::{Graph, PriorityQueue, merge_base::Flags};

/// Given a commit at `first` id, traverse the commit `graph` and return all possible merge-base between it and `others`,
/// sorted by descending commit time. Equal timestamps retain traversal order.
/// Returns `None` if there is no merge-base as `first` and `others` don't share history.
/// If `others` is empty, `Some(first)` is returned.
///
/// All input commits must exist. After validating them, if `first` is contained in `others`, it is returned as the
/// only merge-base without traversing their parents. This is even the case if some commits of `others` are disjoint.
///
/// Additionally, this function isn't stable and results may differ dependeing on the order in which `first` and `others` are
/// provided due to its special rules.
///
/// If a stable result is needed, use [`merge_base::octopus()`](crate::merge_base::octopus()).
///
/// # Performance
///
/// For repeated calls, be sure to re-use `graph` as its content will be kept and reused for a great speed-up. The contained flags
/// will automatically be cleared.
/// With reliable commit-graph generations, the walk stops once either side's non-stale frontier is exhausted
/// and no merge-base candidates remain queued. When ordering by topological levels, this requires computed
/// levels in every commit-graph layer.
/// When all candidates are outside the commit-graph, redundancy checks stop once only shared ancestry remains queued.
pub fn merge_base(
    first: ObjectId,
    others: &[ObjectId],
    graph: &mut Graph<'_, '_, graph::Commit<Flags>>,
) -> Result<Option<nonempty::NonEmpty<ObjectId>>> {
    let _span = gix_trace::coarse!("gix_revision::merge_base()", ?first, ?others);
    insert_input_commits(first, others, graph)?;
    if others.is_empty() || others.contains(&first) {
        return Ok(Some(nonempty::NonEmpty::new(first)));
    }

    graph.reset_commit_data(drop);
    let order = graph.generation_order();
    let bases = paint_down_to_common(first, others, PaintMode::MergeBases, graph, order)?;

    let mut bases = match bases.as_slice() {
        [] => return Ok(None),
        [base_commit_id] => return Ok(Some(nonempty::NonEmpty::new(*base_commit_id))),
        _ => remove_redundant(&bases, graph, order)?,
    };
    bases.sort_by_key(|commit_id| Reverse(graph.get(commit_id).expect("merge bases were traversed").commit_time));
    Ok(nonempty::NonEmpty::from_vec(bases))
}

/// Return `true` if `ancestor_commit_id` can be reached from `descendant_commit_id` by following parents, similar to
/// `git merge-base --is-ancestor`. Equal IDs return `true` without consulting the graph.
/// Queries across unrelated histories return `false`.
///
/// For distinct IDs, both input commits and all traversed parents must exist. Represent intentional shallow
/// boundaries by clearing those roots' parents in the graph.
///
/// # Performance
///
/// For repeated calls, be sure to re-use `graph` as its content will be kept and reused for a great speed-up. The contained flags
/// will automatically be cleared.
/// With a commit-graph, there is no traversal if `descendant_commit_id` is in it but `ancestor_commit_id` isn't, or if
/// both have reliable generations and the one of `ancestor_commit_id` isn't lower. Otherwise, a reliable generation
/// of `ancestor_commit_id` stops the walk once only commits with a lower generation remain.
/// Like in Git, the walk uses corrected commit dates if all commit-graph layers provide them, and topological levels
/// otherwise. Nonzero, unsaturated topological levels can still rule out commits when corrected dates cannot, but
/// only if all layers have computed topological levels.
/// Once the walk finds `ancestor_commit_id` among a commit's parents, it validates that full parent list before stopping.
pub fn is_ancestor(
    ancestor_commit_id: ObjectId,
    descendant_commit_id: ObjectId,
    graph: &mut Graph<'_, '_, graph::Commit<Flags>>,
) -> Result<bool> {
    let _span = gix_trace::coarse!(
        "gix_revision::merge_base::is_ancestor()",
        ?ancestor_commit_id,
        ?descendant_commit_id
    );
    if ancestor_commit_id == descendant_commit_id {
        return Ok(true);
    }
    insert_input_commits(ancestor_commit_id, &[descendant_commit_id], graph)?;

    let order = graph.generation_order();
    let ancestor_commit = graph.get(&ancestor_commit_id).expect("input commits were inserted");
    let descendant_commit = graph.get(&descendant_commit_id).expect("input commits were inserted");
    // A commit-graph contains all ancestors of its commits regardless of generation availability.
    if (ancestor_commit.generation.is_none() && descendant_commit.generation.is_some())
        || [order, order.topological()].into_iter().any(|order| {
            compare_generations(
                ancestor_commit.ancestry_generation(order),
                descendant_commit.ancestry_generation(order),
            )
            .is_some_and(Ordering::is_ge)
        })
    {
        return Ok(false);
    }

    graph.reset_commit_data(drop);
    paint_down_to_common(
        ancestor_commit_id,
        &[descendant_commit_id],
        PaintMode::Ancestor,
        graph,
        order,
    )?;
    Ok(graph
        .get(&ancestor_commit_id)
        .expect("input commits were inserted")
        .data
        .contains(Flags::COMMIT2))
}

/// Validate input tips even when a shortcut or unrelated histories would otherwise stop traversal early.
pub(crate) fn insert_input_commits(
    first_commit_id: ObjectId,
    others: &[ObjectId],
    graph: &mut Graph<'_, '_, graph::Commit<Flags>>,
) -> Result {
    for commit_id in std::iter::once(&first_commit_id).chain(others) {
        graph
            .get_or_insert_full_commit(*commit_id, |_| {})
            .or_raise(|| message("could not insert commit into graph"))?
            .ok_or_raise(|| message!("Commit {commit_id} could not be found for revision traversal").not_found())?;
    }
    Ok(())
}

/// Remove all those commits from `commits` if they are in the history of another commit in `commits`.
/// That way, we return only the topologically most recent commits in `commits`.
/// Called with multiple candidate commits.
fn remove_redundant(
    commits: &[ObjectId],
    graph: &mut Graph<'_, '_, graph::Commit<Flags>>,
    order: GenerationOrder,
) -> Result<Vec<ObjectId>> {
    let _span = gix_trace::detail!("gix_revision::remove_redundant()", num_commits = %commits.len());
    if commits
        .iter()
        .all(|id| graph.get(id).expect("previously added").generation.is_none())
    {
        return remove_redundant_without_generations(commits, graph, order);
    }

    graph.reset_commit_data(drop);
    let mut sorted_bounds = Vec::new();
    let mut walk_start = Vec::with_capacity(commits.len());
    let mut can_prune = order.allows_cutoffs();
    for id in commits {
        let commit = graph.get_mut(id).expect("previously added");
        if can_prune {
            let bound = commit.ancestry_generation(order);
            // Only an outside candidate can safely sort last without a generation bound.
            can_prune = bound.is_some() || commit.generation.is_none();
            sorted_bounds.push(((generation_priority(commit, order), commit.commit_time), *id, bound));
        }
        commit.data |= Flags::RESULT;
        for parent_id in commit.parents.clone() {
            graph
                .get_or_insert_full_commit(parent_id, |parent| {
                    // prevent double-addition
                    if !parent.data.contains(Flags::STALE) {
                        parent.data |= Flags::STALE;
                        walk_start.push(((generation_priority(parent, order), parent.commit_time), parent_id));
                    }
                })
                .or_raise(|| message("could not insert parent commit into graph"))?;
        }
    }
    if can_prune {
        sorted_bounds.sort_by_key(|&(priority, _, _)| priority);
    } else {
        sorted_bounds.clear();
    }
    let mut lower_bounds = sorted_bounds.into_iter().peekable();
    walk_start.sort_by_key(|&(priority, _)| priority);
    // allow walking everything at first.
    walk_start
        .iter()
        .for_each(|(_, id)| graph.get_mut(id).expect("added previously").data.remove(Flags::STALE));
    let mut count_still_independent = commits.len();

    let mut stack = Vec::new();
    while let Some((_, commit_id)) = walk_start.pop().filter(|_| count_still_independent > 1) {
        stack.clear();
        graph.get_mut(&commit_id).expect("added").data |= Flags::STALE;
        stack.push((commit_id, 0));

        while let Some((commit_id, next_parent)) = stack.last_mut() {
            let commit = graph.get_mut(commit_id).expect("all commits have been added");
            let parent_id = commit.parents.get(*next_parent).copied();
            let in_commit_graph = commit.generation.is_some();
            let generation = if can_prune {
                commit.ancestry_generation(order)
            } else {
                None
            };
            if commit.data.contains(Flags::RESULT) {
                commit.data.remove(Flags::RESULT);
                count_still_independent -= 1;
                if count_still_independent <= 1 {
                    break;
                }
                while lower_bounds
                    .peek()
                    .is_some_and(|(_, id, _)| graph.get(id).expect("already added").data.contains(Flags::STALE))
                {
                    lower_bounds.next();
                }
            }

            if lower_bounds.peek().is_some_and(|&(_, _, bound)| match bound {
                Some(_) => compare_generations(generation, bound).is_some_and(Ordering::is_lt),
                // If the lowest candidate is outside the graph, all remaining candidates are outside it.
                None => in_commit_graph,
            }) {
                stack.pop();
                continue;
            }

            let Some(parent_id) = parent_id else {
                stack.pop();
                continue;
            };
            // Resume at the following parent after returning from this one.
            *next_parent += 1;
            graph
                .get_or_insert_full_commit(parent_id, |parent| {
                    if !parent.data.contains(Flags::STALE) {
                        parent.data |= Flags::STALE;
                        stack.push((parent_id, 0));
                    }
                })
                .or_raise(|| message("could not insert parent commit into graph"))?;
        }
    }

    Ok(commits
        .iter()
        .filter_map(|id| {
            graph
                .get(id)
                .filter(|commit| !commit.data.contains(Flags::STALE))
                .map(|_| *id)
        })
        .collect())
}

fn remove_redundant_without_generations(
    commits: &[ObjectId],
    graph: &mut Graph<'_, '_, graph::Commit<Flags>>,
    order: GenerationOrder,
) -> Result<Vec<ObjectId>> {
    let mut independent = commits.to_vec();
    let mut others = Vec::with_capacity(commits.len() - 1);
    for &commit_id in commits {
        if independent.len() <= 1 {
            break;
        }
        if !independent.contains(&commit_id) {
            continue;
        }
        others.clear();
        others.extend(independent.iter().copied().filter(|&other_id| other_id != commit_id));
        graph.reset_commit_data(drop);
        paint_down_to_common(commit_id, &others, PaintMode::UncachedBases, graph, order)?;
        independent.retain(|id| {
            let opposite_color = if *id == commit_id {
                Flags::COMMIT2
            } else {
                Flags::COMMIT1
            };
            !graph
                .get(id)
                .expect("candidates were visited")
                .data
                .contains(opposite_color)
        });
    }
    Ok(independent)
}

struct PaintQueue {
    queue: PriorityQueue<(u64, gix_date::SecondsSinceUnixEpoch, Reverse<usize>), ObjectId>,
    order: GenerationOrder,
    /// Git visits equal-priority commits in insertion order.
    next_sequence: usize,
    /// Non-stale queued commits carrying each color. Candidates count toward both sides, keeping the walk alive
    /// until they have been recorded, even if no exclusively colored commits remain on one side.
    non_stale: [usize; 2],
    /// True if the graph cannot guarantee generation ordering, or if we have visited a cached commit
    /// whose generation is unreliable and whose ancestors may have been visited already.
    is_unordered: bool,
}

impl PaintQueue {
    fn update_counts(&mut self, flags: Flags, add: bool) {
        if flags.contains(Flags::STALE) {
            return;
        }
        for (side, count) in [Flags::COMMIT1, Flags::COMMIT2].into_iter().zip(&mut self.non_stale) {
            if flags.contains(side) {
                if add {
                    *count += 1;
                } else {
                    *count -= 1;
                }
            }
        }
    }

    fn insert(&mut self, commit_id: ObjectId, commit: &mut graph::Commit<Flags>, flags: Flags) {
        if commit.data.contains(Flags::ENQUEUED) {
            self.update_counts(commit.data, false);
        } else {
            self.queue.insert(
                (
                    generation_priority(commit, self.order),
                    commit.commit_time,
                    Reverse(self.next_sequence),
                ),
                commit_id,
            );
            self.next_sequence += 1;
            commit.data |= Flags::ENQUEUED;
        }
        commit.data |= flags;
        self.update_counts(commit.data, true);
    }

    fn pop(&mut self, graph: &mut Graph<'_, '_, graph::Commit<Flags>>) -> Option<ObjectId> {
        let ((priority, _, _), commit_id) = self.queue.pop()?;
        let commit = graph.get_mut(&commit_id).expect("everything queued is in graph");
        let reliable = self.order.is_reliable_priority(priority);
        // Keep this commit counted until after the exit check so the last pending candidate is processed.
        // Side exhaustion is only final when children are visited before parents.
        self.is_unordered |= !reliable && commit.generation.is_some();
        if self.non_stale == [0, 0] || (!self.is_unordered && reliable && self.non_stale.contains(&0)) {
            return None;
        }
        commit.data.remove(Flags::ENQUEUED);
        self.update_counts(commit.data, false);
        Some(commit_id)
    }
}

enum PaintMode {
    MergeBases,
    Ancestor,
    UncachedBases,
}

/// Paint the histories of `first` and `others` in their own color and return the merge-base candidates found on the way.
/// In ancestor mode, skip commits with a lower reliable generation than `first`. The parents of each processed
/// commit must exist. If one is `first` and was reached from the `others`, stop after checking the full parent list.
/// The returned candidates are incomplete then.
fn paint_down_to_common(
    first: ObjectId,
    others: &[ObjectId],
    mode: PaintMode,
    graph: &mut Graph<'_, '_, graph::Commit<Flags>>,
    order: GenerationOrder,
) -> Result<Vec<ObjectId>> {
    let is_ancestor_query = matches!(mode, PaintMode::Ancestor);
    let topological_order = order.topological();
    let mut queue = PaintQueue {
        queue: PriorityQueue::new(),
        order,
        next_sequence: 0,
        non_stale: [0; 2],
        is_unordered: !order.allows_cutoffs(),
    };
    let mut first_generations = None;
    graph
        .get_or_insert_full_commit(first, |commit| {
            first_generations =
                is_ancestor_query.then(|| [order, topological_order].map(|order| commit.ancestry_generation(order)));
            queue.insert(first, commit, Flags::COMMIT1);
        })
        .or_raise(|| message("could not insert commit into graph"))?;

    for other in others {
        graph
            .get_or_insert_full_commit(*other, |commit| {
                queue.insert(*other, commit, Flags::COMMIT2);
            })
            .or_raise(|| message("could not insert commit into graph"))?;
    }

    let mut out = Vec::new();
    while let Some(commit_id) = queue.pop(graph) {
        let commit = graph.get_mut(&commit_id).expect("everything queued is in graph");
        // Commits in the commit-graph cannot reach candidates that are outside it.
        if matches!(mode, PaintMode::UncachedBases) && commit.generation.is_some() {
            continue;
        }
        if let Some([first, first_topological]) = first_generations {
            // The walk is ordered by generation, so no remaining commit can reach `first` either.
            if compare_generations(commit.ancestry_generation(order), first).is_some_and(Ordering::is_lt) {
                break;
            }
            // The queue isn't sorted by this secondary measure, so skip only this commit.
            if order.uses_corrected_commit_dates()
                && compare_generations(commit.ancestry_generation(topological_order), first_topological)
                    .is_some_and(Ordering::is_lt)
            {
                continue;
            }
        }
        let mut flags_without_result = commit.data & (Flags::COMMIT1 | Flags::COMMIT2 | Flags::STALE);
        if flags_without_result == (Flags::COMMIT1 | Flags::COMMIT2) {
            if !commit.data.contains(Flags::RESULT) {
                commit.data |= Flags::RESULT;
                out.push(commit_id);
            }
            flags_without_result |= Flags::STALE;
        }

        let mut found_ancestor = false;
        for parent_id in commit.parents.clone() {
            let parent = graph
                .get_or_insert_full_commit(parent_id, |parent| {
                    if (parent.data & flags_without_result) != flags_without_result {
                        queue.insert(parent_id, parent, flags_without_result);
                    }
                })
                .or_raise(|| message("could not insert parent commit into graph"))?;
            if is_ancestor_query {
                parent.ok_or_raise(|| {
                    message!("Parent commit {parent_id} could not be found for ancestry traversal").not_found()
                })?;
                found_ancestor |= parent_id == first && flags_without_result.contains(Flags::COMMIT2);
            }
        }
        if found_ancestor {
            break;
        }
    }

    Ok(out)
}

/// Visit commits with missing priorities first, without treating that priority as ancestry evidence.
pub(crate) fn generation_priority(commit: &graph::Commit<Flags>, order: GenerationOrder) -> u64 {
    order
        .priority(commit.generation, commit.corrected_commit_date)
        .unwrap_or_else(|| {
            if order.uses_corrected_commit_dates() {
                u64::MAX
            } else {
                u64::from(graph::Generation::INFINITY.get())
            }
        })
}

fn compare_generations(lhs: Option<AncestryGeneration>, rhs: Option<AncestryGeneration>) -> Option<Ordering> {
    lhs?.compare(rhs?)
}
