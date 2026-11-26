use std::cmp::{Ordering, Reverse};

use gix_commitgraph::Position;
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
/// With a commit-graph providing reliable generations, the walk stops once either side's non-stale
/// frontier is exhausted and no merge-base candidates remain queued.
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
    let bases = paint_down_to_common(first, others, false, graph)?;

    let mut bases = match bases.as_slice() {
        [] => return Ok(None),
        [(base_commit_id, _)] => return Ok(Some(nonempty::NonEmpty::new(*base_commit_id))),
        _ => remove_redundant(&bases, graph)?,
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
/// both have nonzero, unsaturated generations and the one of `ancestor_commit_id` isn't lower. Otherwise, such a
/// generation of `ancestor_commit_id` stops the walk once only commits with a lower generation remain.
/// Like in Git, generations are corrected commit dates if all layers of the commit-graph have them, which limits the walk
/// to recent history, and topological levels otherwise. The latter still rule out commits if the former can't.
/// In any case, the walk stops once `ancestor_commit_id` is reached.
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

    let kind = GenerationKind::from_graph(graph);
    let ancestor_commit = graph.get(&ancestor_commit_id).expect("input commits were inserted");
    let descendant_commit = graph.get(&descendant_commit_id).expect("input commits were inserted");
    let ancestor = GenThenTime::new(ancestor_commit, kind);
    let descendant = GenThenTime::new(descendant_commit, kind);
    // A commit-graph contains all ancestors of its commits, and parents have lower generations than their children.
    // The latter is true for each kind of generation, so topological ones can rule out what corrected commit dates can't.
    if (ancestor.is_outside_commit_graph() && !descendant.is_outside_commit_graph())
        || [kind, GenerationKind::TopologicalGeneration].into_iter().any(|kind| {
            GenThenTime::new(ancestor_commit, kind)
                .reliable_generation_cmp(&GenThenTime::new(descendant_commit, kind))
                .is_some_and(Ordering::is_ge)
        })
    {
        return Ok(false);
    }

    graph.reset_commit_data(drop);
    paint_down_to_common(ancestor_commit_id, &[descendant_commit_id], true, graph)?;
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
    commits: &[(ObjectId, GenThenTime)],
    graph: &mut Graph<'_, '_, graph::Commit<Flags>>,
) -> Result<Vec<ObjectId>> {
    graph.reset_commit_data(drop);
    let _span = gix_trace::detail!("gix_revision::remove_redundant()", num_commits = %commits.len());
    let sorted_commits = {
        let mut v = commits.to_vec();
        v.sort_by_key(|a| a.1);
        v
    };
    let mut min_gen_pos = 0;
    let mut min_gen = sorted_commits[min_gen_pos].1.generation;

    let kind = GenerationKind::from_graph(graph);
    let mut walk_start = Vec::with_capacity(commits.len());
    let mut can_prune = true;
    for (id, info) in commits {
        // Infinity orders an unusable corrected date first, but isn't a lower bound for it.
        // Only a genuinely uncached candidate cannot be reached from a cached commit.
        can_prune &= info.has_reliable_generation() || info.is_outside_commit_graph();
        let commit = graph.get_mut(id).expect("previously added");
        commit.data |= Flags::RESULT;
        for parent_id in commit.parents.clone() {
            graph
                .get_or_insert_full_commit(parent_id, |parent| {
                    // prevent double-addition
                    if !parent.data.contains(Flags::STALE) {
                        parent.data |= Flags::STALE;
                        walk_start.push((parent_id, GenThenTime::new(parent, kind)));
                    }
                })
                .or_raise(|| message("could not insert parent commit into graph"))?;
        }
    }
    walk_start.sort_by_key(|a| a.0);
    // allow walking everything at first.
    walk_start
        .iter_mut()
        .for_each(|(id, _)| graph.get_mut(id).expect("added previously").data.remove(Flags::STALE));
    let mut count_still_independent = commits.len();

    let mut stack = Vec::new();
    while let Some((commit_id, commit_info)) = walk_start.pop().filter(|_| count_still_independent > 1) {
        stack.clear();
        graph.get_mut(&commit_id).expect("added").data |= Flags::STALE;
        stack.push((commit_id, commit_info));

        while let Some((commit_id, commit_info)) = stack.last().copied() {
            let commit = graph.get_mut(&commit_id).expect("all commits have been added");
            let commit_parents = commit.parents.clone();
            if commit.data.contains(Flags::RESULT) {
                commit.data.remove(Flags::RESULT);
                count_still_independent -= 1;
                if count_still_independent <= 1 {
                    break;
                }
                if *commit_id == *sorted_commits[min_gen_pos].0 {
                    while min_gen_pos < commits.len() - 1
                        && graph
                            .get(&sorted_commits[min_gen_pos].0)
                            .expect("already added")
                            .data
                            .contains(Flags::STALE)
                    {
                        min_gen_pos += 1;
                    }
                    min_gen = sorted_commits[min_gen_pos].1.generation;
                }
            }

            if can_prune && commit_info.generation < min_gen {
                stack.pop();
                continue;
            }

            let previous_len = stack.len();
            for parent_id in &commit_parents {
                if graph
                    .get_or_insert_full_commit(*parent_id, |parent| {
                        if !parent.data.contains(Flags::STALE) {
                            parent.data |= Flags::STALE;
                            stack.push((*parent_id, GenThenTime::new(parent, kind)));
                        }
                    })
                    .or_raise(|| message("could not insert parent commit into graph"))?
                    .is_some()
                {
                    break;
                }
            }

            if previous_len == stack.len() {
                stack.pop();
            }
        }
    }

    Ok(commits
        .iter()
        .filter_map(|(id, _info)| {
            graph
                .get(id)
                .filter(|commit| !commit.data.contains(Flags::STALE))
                .map(|_| *id)
        })
        .collect())
}

/// A commit along with its position in the commit-graph, if known.
type QueuedCommit = (ObjectId, Option<Position>);

struct PaintQueue {
    queue: PriorityQueue<(PaintPriority, gix_date::SecondsSinceUnixEpoch, Reverse<usize>), QueuedCommit>,
    kind: GenerationKind,
    /// Git visits equal-priority commits in insertion order.
    next_sequence: usize,
    /// Non-stale queued commits carrying each color. Candidates count toward both sides, keeping the walk alive
    /// until they have been recorded, even if no exclusively colored commits remain on one side.
    non_stale: [usize; 2],
    /// Set once a commit of the commit-graph was visited whose generation is unreliable, which means that
    /// its ancestors may have been visited already.
    is_unordered: bool,
}

/// Each queue uses one variant, chosen by its `GenerationKind`, so only priorities of the same kind are compared.
#[derive(Debug, Copy, Clone, Eq, Ord, PartialEq, PartialOrd)]
enum PaintPriority {
    CorrectedCommitDate(u64),
    TopologicalGeneration(graph::Generation),
}

/// The kind of generation to order the commits of a walk by.
#[derive(Clone, Copy)]
pub(crate) enum GenerationKind {
    CorrectedCommitDate,
    TopologicalGeneration,
}

impl GenerationKind {
    /// Use corrected commit dates if every layer of the commit-graph has them, like Git does.
    pub(crate) fn from_graph(graph: &Graph<'_, '_, graph::Commit<Flags>>) -> Self {
        if graph
            .commit_graph()
            .is_some_and(gix_commitgraph::Graph::corrected_commit_dates_available)
        {
            GenerationKind::CorrectedCommitDate
        } else {
            GenerationKind::TopologicalGeneration
        }
    }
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

    fn insert(
        &mut self,
        commit_id: ObjectId,
        commit_pos: Option<Position>,
        commit: &mut graph::Commit<Flags>,
        flags: Flags,
    ) {
        if commit.data.contains(Flags::ENQUEUED) {
            self.update_counts(commit.data, false);
        } else {
            self.queue.insert(
                (
                    GenThenTime::new(commit, self.kind).generation,
                    commit.commit_time,
                    Reverse(self.next_sequence),
                ),
                (commit_id, commit_pos),
            );
            self.next_sequence += 1;
            commit.data |= Flags::ENQUEUED;
        }
        commit.data |= flags;
        self.update_counts(commit.data, true);
    }

    fn pop<'graph>(
        &mut self,
        graph: &'graph mut Graph<'_, '_, graph::Commit<Flags>>,
    ) -> Option<(
        GenThenTime,
        ObjectId,
        Option<Position>,
        &'graph mut graph::Commit<Flags>,
    )> {
        let (_, (commit_id, commit_pos)) = self.queue.pop()?;
        let commit = graph.get_mut(&commit_id).expect("everything queued is in graph");
        let info = GenThenTime::new(commit, self.kind);
        // Keep this commit counted until after the exit check so the last pending candidate is processed.
        // Side exhaustion is only final when children are visited before parents.
        self.is_unordered |= !info.has_reliable_generation() && !info.is_outside_commit_graph();
        if self.non_stale == [0, 0]
            || (!self.is_unordered && info.has_reliable_generation() && self.non_stale.contains(&0))
        {
            return None;
        }
        commit.data.remove(Flags::ENQUEUED);
        self.update_counts(commit.data, false);
        Some((info, commit_id, commit_pos, commit))
    }
}

/// Paint the histories of `first` and `others` in their own color and return the merge-base candidates found on the way.
/// With `is_ancestor_query`, only find out if `first` is an ancestor of one of the `others`: all parents must exist,
/// commits with a lower reliable generation than `first` are skipped as they can't reach it, and the walk stops once
/// it is reached. The returned candidates are incomplete then.
fn paint_down_to_common(
    first: ObjectId,
    others: &[ObjectId],
    is_ancestor_query: bool,
    graph: &mut Graph<'_, '_, graph::Commit<Flags>>,
) -> Result<Vec<(ObjectId, GenThenTime)>> {
    let mut queue = PaintQueue {
        queue: PriorityQueue::new(),
        kind: GenerationKind::from_graph(graph),
        next_sequence: 0,
        non_stale: [0; 2],
        is_unordered: false,
    };
    let mut first_generations = None;
    graph
        .get_or_insert_full_commit(first, |commit| {
            first_generations = is_ancestor_query.then(|| {
                [queue.kind, GenerationKind::TopologicalGeneration].map(|kind| GenThenTime::new(commit, kind))
            });
            queue.insert(first, None, commit, Flags::COMMIT1);
        })
        .or_raise(|| message("could not insert commit into graph"))?;

    for other in others {
        graph
            .get_or_insert_full_commit(*other, |commit| {
                queue.insert(*other, None, commit, Flags::COMMIT2);
            })
            .or_raise(|| message("could not insert commit into graph"))?;
    }

    let mut out = Vec::new();
    let mut parents_buf = ParentsBuf::default();
    let mut extra_positions = Vec::new();
    while let Some((info, commit_id, commit_pos, commit)) = queue.pop(graph) {
        if let Some([first, first_topological]) = &first_generations {
            // The walk is ordered by generation, so no remaining commit can reach `first` either.
            if info.reliable_generation_cmp(first).is_some_and(Ordering::is_lt) {
                break;
            }
            // Topological generations can still tell what corrected commit dates can't.
            if GenThenTime::new(commit, GenerationKind::TopologicalGeneration)
                .reliable_generation_cmp(first_topological)
                .is_some_and(Ordering::is_lt)
            {
                continue;
            }
        }
        let mut flags_without_result = commit.data & (Flags::COMMIT1 | Flags::COMMIT2 | Flags::STALE);
        if flags_without_result == (Flags::COMMIT1 | Flags::COMMIT2) {
            if !commit.data.contains(Flags::RESULT) {
                commit.data |= Flags::RESULT;
                out.push((commit_id, info));
            }
            flags_without_result |= Flags::STALE;
        }

        extra_positions.clear();
        for (parent_index, &parent_id) in parents_buf.copy(&commit.parents).iter().enumerate() {
            let known_pos =
                |cache: &gix_commitgraph::Graph| parent_position(cache, commit_pos, parent_index, &mut extra_positions);
            let parent = graph
                .get_or_insert_full_commit_at(parent_id, known_pos, |parent, parent_pos| {
                    if (parent.data & flags_without_result) != flags_without_result {
                        queue.insert(parent_id, parent_pos, parent, flags_without_result);
                    }
                })
                .or_raise(|| message("could not insert parent commit into graph"))?;
            if is_ancestor_query {
                parent.ok_or_raise(|| {
                    message!("Parent commit {parent_id} could not be found for ancestry traversal").not_found()
                })?;
                if parent_id == first && flags_without_result.contains(Flags::COMMIT2) {
                    return Ok(out);
                }
            }
        }
    }

    Ok(out)
}

/// Return the position of the parent at `parent_index` of the commit at `pos` in `cache`, if `pos` is known.
/// `pos` must be a position in `cache`, and `extra_positions` must be cleared before visiting another commit.
#[inline]
pub(crate) fn parent_position(
    cache: &gix_commitgraph::Graph,
    pos: Option<Position>,
    parent_index: usize,
    extra_positions: &mut Vec<Position>,
) -> Option<Position> {
    let pos = pos?;
    if parent_index < 2 {
        return cache.commit_at(pos).iter_parents().nth(parent_index)?.ok();
    }
    // Read the remaining edges of an octopus merge once, rather than restarting the iterator for each parent.
    #[cold]
    fn fill_extra_positions(cache: &gix_commitgraph::Graph, pos: Position, out: &mut Vec<Position>) {
        out.extend(cache.commit_at(pos).iter_parents().skip(2).map_while(Result::ok));
    }
    if extra_positions.is_empty() {
        fill_extra_positions(cache, pos, extra_positions);
    }
    extra_positions.get(parent_index - 2).copied()
}

/// Storage for a copy of the parents of a commit that doesn't allocate for up to two parents.
#[derive(Default)]
pub(crate) struct ParentsBuf {
    one: Option<ObjectId>,
    two: Option<[ObjectId; 2]>,
    many: Vec<ObjectId>,
}

impl ParentsBuf {
    /// Copy `parents` to be able to iterate them while changing the graph that owns them.
    pub(crate) fn copy(&mut self, parents: &[ObjectId]) -> &[ObjectId] {
        match *parents {
            [] => &[],
            [first] => std::slice::from_ref(self.one.insert(first)),
            [first, second] => self.two.insert([first, second]),
            _ => {
                self.many.clear();
                self.many.extend_from_slice(parents);
                &self.many
            }
        }
    }
}

// TODO(ST): Should this type be used for `describe` as well?
#[derive(Debug, Clone, Copy)]
pub(crate) struct GenThenTime {
    /// The corrected commit date or topological generation of the commit, depending on the [`GenerationKind`].
    /// Note that `u64::MAX` is used if the commit isn't in a commit-graph, or lacks its corrected commit date.
    generation: PaintPriority,
    time: gix_date::SecondsSinceUnixEpoch,
    is_outside_commit_graph: bool,
}

impl GenThenTime {
    /// Use the generation of `kind` for ordering `commit`.
    pub(crate) fn new(commit: &graph::Commit<Flags>, kind: GenerationKind) -> Self {
        let generation = match kind {
            GenerationKind::CorrectedCommitDate => PaintPriority::CorrectedCommitDate(
                commit
                    .generation
                    .and(commit.corrected_commit_date)
                    .map_or(u64::MAX, std::num::NonZeroU64::get),
            ),
            GenerationKind::TopologicalGeneration => {
                PaintPriority::TopologicalGeneration(commit.generation.unwrap_or(graph::Generation::INFINITY))
            }
        };
        GenThenTime {
            generation,
            time: commit.commit_time,
            is_outside_commit_graph: commit.generation.is_none(),
        }
    }

    /// Return `true` if the commit has no generation as it isn't in a commit-graph.
    pub(crate) fn is_outside_commit_graph(&self) -> bool {
        self.is_outside_commit_graph
    }

    /// Return `true` if the generation is from a commit-graph and neither zero nor saturated, as only then all parents
    /// of the commit are known to have a lower generation.
    pub(crate) fn has_reliable_generation(&self) -> bool {
        match self.generation {
            PaintPriority::CorrectedCommitDate(date) => date != u64::MAX,
            PaintPriority::TopologicalGeneration(level) => level.is_reliable(),
        }
    }

    /// Compare this generation to the one of `other` if both are reliable,
    /// as only commits with a higher generation can reach a commit then.
    fn reliable_generation_cmp(&self, other: &Self) -> Option<Ordering> {
        (self.has_reliable_generation() && other.has_reliable_generation())
            .then(|| self.generation.cmp(&other.generation))
    }
}

impl Eq for GenThenTime {}

impl PartialEq<Self> for GenThenTime {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl PartialOrd<Self> for GenThenTime {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for GenThenTime {
    fn cmp(&self, other: &Self) -> Ordering {
        self.generation.cmp(&other.generation).then(self.time.cmp(&other.time))
    }
}
