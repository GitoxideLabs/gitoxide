//! A stable work queue for propagating reachability flags to commit parents.
use std::cmp::Reverse;

use bitflags::Flags;
use gix_commitgraph::{AncestryGeneration, Generation, GenerationOrder};
use gix_date::SecondsSinceUnixEpoch;
use gix_error::Result;
use gix_hash::{ObjectId, oid};
use smallvec::SmallVec;

use crate::{Graph, PriorityQueue, graph::Commit};

// Git revision.c: limit_list() and still_interesting() allow SLOP more uninteresting commits.
const LOOKAHEAD: usize = 5;

type Priority = (u64, SecondsSinceUnixEpoch, Reverse<usize>);

/// Commit metadata and flags for a single paint walk. Metadata may be reused, but flags must start empty.
pub trait Store<F> {
    /// Data stored alongside commit metadata, typically `F` or `()` if flags are kept separately.
    type Data;

    /// Load `commit_id` if necessary and replace its flags with the result of `update` on the commit
    /// and its current flags. Skip missing commits.
    fn update(&mut self, commit_id: ObjectId, update: impl FnOnce(&Commit<Self::Data>, F) -> F) -> Result<()>;

    /// Return the flags and parents for `commit_id` without I/O, or `None` unless painted in this walk.
    fn painted(&mut self, commit_id: &oid) -> Option<(&mut F, &SmallVec<[ObjectId; 1]>)>;
}

impl<F: Flags + Copy + Default> Store<F> for Graph<'_, '_, Commit<F>> {
    type Data = F;

    fn update(&mut self, commit_id: ObjectId, update: impl FnOnce(&Commit<F>, F) -> F) -> Result<()> {
        self.get_or_insert_full_commit(commit_id, |commit| commit.data = update(commit, commit.data))?;
        Ok(())
    }

    fn painted(&mut self, commit_id: &oid) -> Option<(&mut F, &SmallVec<[ObjectId; 1]>)> {
        let commit = self.get_mut(commit_id)?;
        (!commit.data.is_empty()).then_some((&mut commit.data, &commit.parents))
    }
}

/// Propagate reachability flags until only excluded history remains.
///
/// Seed the tips with [`Self::insert()`], then use [`Self::pop()`] and insert the selected parents
/// with the returned flags. Use the same [`Store`] throughout. Read the final flags from the store:
/// a commit can gain another color after being popped if dates don't reflect ancestry.
pub struct Queue<F> {
    order: GenerationOrder,
    topological_bound: Option<GenerationOrder>,
    excluded: F,
    enqueued: F,
    commits: PriorityQueue<Priority, (ObjectId, Option<Generation>)>,
    deferred: PriorityQueue<Generation, ObjectId>,
    sequence: usize,
    /// Queued commits not yet carrying all excluded bits.
    interesting: usize,
    /// Commits outside the graph sort first and can still reach any commit inside it.
    outside: usize,
    /// Uncomputed layers or a saturated level can violate parent ordering.
    ordered: bool,
    date_cutoff: bool,
    last_interesting: SecondsSinceUnixEpoch,
    last_excluded: bool,
    lookahead: usize,
    paint: Vec<ObjectId>,
    pruned: gix_hashtable::HashSet<ObjectId>,
    revisit: Vec<ObjectId>,
}

impl<F: Flags + Copy> Queue<F> {
    /// Use the store's `commit_graph` for ordering and exact cutoffs. Without it, allow Git's date
    /// heuristic unless `require_exact` is set: once only excluded commits older than the last interesting
    /// one remain, stop after five excluded commits. Equal dates are processed in insertion order.
    /// Skewed dates can leave shared ancestors unmarked.
    ///
    /// A commit carrying all `excluded` bits is uninteresting. For a symmetric difference, pass both
    /// sides so shared history can be deferred by topological level even when ordered by corrected dates.
    /// For a range, use [`Self::for_range()`]. Reserve the distinct `enqueued` bit for this queue.
    pub fn new(commit_graph: Option<&gix_commitgraph::Graph>, require_exact: bool, excluded: F, enqueued: F) -> Self {
        let order = commit_graph
            .map(gix_commitgraph::Graph::generation_order)
            .unwrap_or_default();
        Self {
            order,
            topological_bound: order.uses_corrected_commit_dates().then(|| order.topological()),
            excluded,
            enqueued,
            commits: PriorityQueue::new(),
            deferred: PriorityQueue::new(),
            sequence: 0,
            interesting: 0,
            outside: 0,
            ordered: order.allows_cutoffs(),
            date_cutoff: !require_exact && commit_graph.is_none(),
            last_interesting: SecondsSinceUnixEpoch::MAX,
            last_excluded: false,
            lookahead: LOOKAHEAD,
            paint: Vec::new(),
            pruned: Default::default(),
            revisit: Vec::new(),
        }
    }

    /// Like [`Self::new()`], but for a range where `hidden` alone excludes a commit.
    /// Hidden ancestry often dominates a range walk. Keep it in the primary generation order
    /// rather than moving each hidden commit through a second queue.
    pub fn for_range(
        commit_graph: Option<&gix_commitgraph::Graph>,
        require_exact: bool,
        hidden: F,
        enqueued: F,
    ) -> Self {
        Self {
            topological_bound: None,
            ..Self::new(commit_graph, require_exact, hidden, enqueued)
        }
    }

    /// Whether the walk can stop based on dates rather than proven ancestry.
    pub fn uses_date_cutoff(&self) -> bool {
        self.date_cutoff
    }

    /// Record that the caller skipped some parents of the interesting `commit_id` returned by
    /// [`Self::pop()`]. If it becomes excluded, return it again so exclusion can follow every parent.
    pub fn skipped_parents(&mut self, commit_id: ObjectId) {
        if self.date_cutoff {
            self.pruned.insert(commit_id);
        }
    }

    /// Add `color` to `commit_id` in `store`, scheduling its parents for propagation as needed.
    /// Return true if a previously interesting commit just became excluded. Missing commits end a path.
    pub fn insert(&mut self, store: &mut impl Store<F>, commit_id: ObjectId, color: F) -> Result<bool> {
        let mut newly_excluded = false;
        store.update(commit_id, |commit, flags| {
            let new = self.add_color(commit_id, commit, flags, color);
            newly_excluded = !flags.is_empty() && !flags.contains(self.excluded) && new.contains(self.excluded);
            new
        })?;
        Ok(newly_excluded)
    }

    fn add_color<T>(&mut self, commit_id: ObjectId, commit: &Commit<T>, mut flags: F, color: F) -> F {
        if flags.contains(color) {
            return flags;
        }
        let was_excluded = flags.contains(self.excluded);
        let was_empty = flags.is_empty();
        flags.insert(color);
        if was_excluded {
            // The overlap matters to the caller, but further paint cannot make this path visible again.
            return flags;
        }
        let excluded = flags.contains(self.excluded);
        if flags.contains(self.enqueued) {
            self.interesting -= usize::from(excluded);
        } else if was_empty || !self.date_cutoff {
            // The exact walk revisits commits that gain a color. The cutoff walk repaints their
            // loaded ancestry instead, without spending a second lookahead step on the same commit.
            let generation = self
                .order
                .priority(commit.generation, commit.corrected_commit_date)
                .unwrap_or(u64::MAX);
            self.ordered &= commit.generation.is_none() || self.order.is_reliable_priority(generation);
            self.outside += usize::from(generation == u64::MAX);
            let level = self
                .topological_bound
                .and_then(|order| commit.ancestry_generation(order))
                .and_then(AncestryGeneration::topological_level);
            // Git's prio-queue.c breaks ties by insertion order. The cutoff can split a group of equals.
            self.commits.insert(
                (generation, commit.commit_time, Reverse(self.sequence)),
                (commit_id, level),
            );
            self.sequence += 1;
            self.interesting += usize::from(!excluded);
            flags.insert(self.enqueued);
        }
        if self.date_cutoff && excluded {
            self.propagate_exclusion(commit_id, &commit.parents);
        }
        flags
    }

    /// Return the next commit ID, its flags and parents from `store`, or stop once painting is complete.
    /// Insert all selected parents and report any [`Self::skipped_parents()`] before calling this again.
    /// The final call also finishes cached paint.
    pub fn pop(&mut self, store: &mut impl Store<F>) -> Option<(ObjectId, F, SmallVec<[ObjectId; 1]>)> {
        if self.lookahead == 0 {
            return None;
        }
        if self.date_cutoff {
            self.paint_cached(store);
            if let Some(commit_id) = self.revisit.pop() {
                // Reopening a pruned edge isn't another step into excluded history.
                let (flags, parents) = store.painted(&commit_id).expect("a pruned commit has paint");
                return Some((commit_id, *flags, parents.clone()));
            }
            if self.last_excluded && !self.still_interesting() {
                // A backdated tip may have exposed an ancestor after its excluded child was queued.
                for (commit_id, _) in self.commits.iter_unordered() {
                    let (_, parents) = store.painted(commit_id).expect("queued commits have paint");
                    self.paint.extend(parents.iter().copied());
                }
                self.paint_cached(store);
                return None;
            }
        } else if self.interesting == 0 && self.outside == 0 && self.ordered {
            return None;
        }
        let (commit_id, time) = self.next_commit(store)?;
        let (flags, parents) = store.painted(&commit_id).expect("queued commits have paint");
        flags.remove(self.enqueued);
        self.last_excluded = flags.contains(self.excluded);
        if !self.last_excluded {
            self.interesting -= 1;
            self.last_interesting = time.expect("only excluded commits can be deferred");
        }
        Some((commit_id, *flags, parents.clone()))
    }

    fn still_interesting(&mut self) -> bool {
        let newest = self.commits.peek().map(|((_, time, _), _)| *time);
        if self.interesting != 0 || newest.is_some_and(|time| time >= self.last_interesting) {
            self.lookahead = LOOKAHEAD;
        } else {
            self.lookahead -= 1;
        }
        self.lookahead != 0
    }

    fn next_commit(&mut self, store: &mut impl Store<F>) -> Option<(ObjectId, Option<SecondsSinceUnixEpoch>)> {
        // With corrected dates, defer excluded commits whose topological level is too low to
        // reach the next interesting commit. Deferred commits never participate in a date cutoff.
        while let Some((_, &(commit_id, level))) = self.commits.peek() {
            if let Some(level) = level
                && store
                    .painted(&commit_id)
                    .expect("queued commits have paint")
                    .0
                    .contains(self.excluded)
            {
                self.deferred.insert(level, commit_id);
                self.commits.pop_value();
                continue;
            }
            if self
                .deferred
                .peek()
                .is_some_and(|(other, _)| level.is_none_or(|level| *other > level))
            {
                break;
            }
            let ((generation, time, _), _) = self.commits.pop()?;
            self.outside -= usize::from(generation == u64::MAX);
            return Some((commit_id, Some(time)));
        }
        self.deferred.pop_value().map(|id| (id, None))
    }

    fn propagate_exclusion(&mut self, commit_id: ObjectId, parents: &[ObjectId]) {
        if self.pruned.remove(&commit_id) {
            self.revisit.push(commit_id);
        }
        self.paint.extend_from_slice(parents);
    }

    // Like Git's mark_parents_uninteresting(), follow only ancestry touched by this walk.
    fn paint_cached(&mut self, store: &mut impl Store<F>) {
        while let Some(commit_id) = self.paint.pop() {
            if let Some((flags, parents)) = store.painted(&commit_id)
                && !flags.contains(self.excluded)
            {
                self.interesting -= usize::from(flags.contains(self.enqueued));
                flags.insert(self.excluded);
                self.propagate_exclusion(commit_id, parents);
            }
        }
    }
}
