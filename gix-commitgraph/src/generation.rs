use std::{cmp::Ordering, num::NonZeroU64};

use crate::Generation;

/// A finite corrected commit date (generation version 2), in seconds since the Unix epoch.
///
/// In a valid commit-graph, it is the maximum of one, the committer timestamp, and one more than
/// each parent's corrected date. It is not the original timestamp. Obtain an [`AncestryGeneration`]
/// from a graph-backed commit when using this value to rule out ancestry.
#[derive(Debug, Clone, Copy, Eq, PartialEq, Ord, PartialOrd, Hash)]
#[repr(transparent)]
pub struct CorrectedCommitDate(NonZeroU64);

impl CorrectedCommitDate {
    pub(crate) fn new(value: u64) -> Option<Self> {
        NonZeroU64::new(value).filter(|value| value.get() != u64::MAX).map(Self)
    }

    /// Return the corrected timestamp. Zero and the reserved infinity value cannot occur.
    pub const fn get(self) -> u64 {
        self.0.get()
    }
}

/// A generation selected for ancestry comparisons in a valid commit-graph.
///
/// This is either a corrected date from an all-v2 chain or an unsaturated topological level
/// from a chain with no uncomputed layers. Compare keys from the same commit-graph context;
/// the key does not carry graph identity or verify its parent edges. A lower key cannot reach
/// a higher key, but a higher key need not reach a lower one.
///
/// # Example
///
/// In a v1 graph with parent links `A -> R` and `C -> B -> R`, the root `R` has level 1,
/// `A` and `B` have level 2, and `C` has level 3. Comparing `A`'s key to `C`'s with
/// [`Self::compare()`] gives `Less`, ruling out a path from `A` to `C` through parents.
/// Comparing `C` to either `A` or `B` gives `Greater`, but only `B` is an ancestor of `C`.
#[derive(Debug, Clone, Copy, Eq, PartialEq, Hash)]
pub struct AncestryGeneration(Kind);

#[derive(Debug, Clone, Copy, Eq, PartialEq, Hash)]
enum Kind {
    Topological(Generation),
    CorrectedDate(CorrectedCommitDate),
}

impl AncestryGeneration {
    /// Compare keys using the same generation measure, or return `None` if their measures differ.
    pub fn compare(self, other: Self) -> Option<Ordering> {
        match (self.0, other.0) {
            (Kind::Topological(a), Kind::Topological(b)) => Some(a.cmp(&b)),
            (Kind::CorrectedDate(a), Kind::CorrectedDate(b)) => Some(a.cmp(&b)),
            _ => None,
        }
    }

    /// Return the reliable v1 level if this key uses topological generations.
    pub fn topological_level(self) -> Option<Generation> {
        match self.0 {
            Kind::Topological(level) => Some(level),
            Kind::CorrectedDate(_) => None,
        }
    }

    /// Return the v2 corrected date if this key uses corrected commit dates.
    pub fn corrected_commit_date(self) -> Option<CorrectedCommitDate> {
        match self.0 {
            Kind::Topological(_) => None,
            Kind::CorrectedDate(date) => Some(date),
        }
    }
}

/// The generation measure and cutoff eligibility of a whole [`crate::Graph`].
///
/// Obtain this from the graph before ordering its commits, including when caching decoded metadata.
/// The default represents a walk without a commit-graph and does not allow cutoffs.
#[derive(Debug, Default, Clone, Copy, Eq, PartialEq)]
pub struct GenerationOrder {
    pub(crate) corrected_dates: bool,
    pub(crate) topological_generations: bool,
}

/// Builder
impl GenerationOrder {
    /// Use v1 levels for this graph, for example as an additional bound in a v2-ordered walk.
    pub fn topological(self) -> Self {
        GenerationOrder {
            corrected_dates: false,
            ..self
        }
    }
}

/// Access
impl GenerationOrder {
    /// Return whether `self` uses v2 corrected dates rather than v1 topological levels.
    pub fn uses_corrected_commit_dates(&self) -> bool {
        self.corrected_dates
    }

    /// Return whether the measure selected by `self` is available in every layer of the graph.
    ///
    /// To check v1 coverage even when `self` selects v2, use [`Self::topological()`] first.
    /// The v1 check relies on Git's invariant that each file contains either all zero (uncomputed)
    /// or all nonzero levels, without validating that invariant. Even when every layer has computed
    /// levels, individual levels may be capped at [`Generation::MAX`]. Use
    /// [`Self::ancestry_generation()`] to check both graph and entry eligibility.
    pub fn allows_cutoffs(&self) -> bool {
        self.corrected_dates || self.topological_generations
    }

    /// Return a graph commit's numeric queue priority, or `None` if it lacks the selected measure.
    ///
    /// Use this as a heap or sort key to decide which commit to visit next. Only compare priorities
    /// from the same order. V1 priorities include zero and capped levels, so a priority can exist
    /// even when the commit has no usable ancestry key. Use [`Self::ancestry_generation()`] to
    /// decide whether to skip a path, not the numeric priority alone.
    ///
    /// `level` must be the stored v1 value from this graph, or `None` for a commit outside it.
    /// `corrected_date` must be from the same commit.
    pub fn priority(&self, level: Option<Generation>, corrected_date: Option<CorrectedCommitDate>) -> Option<u64> {
        let level = level?;
        if self.corrected_dates {
            corrected_date.map(CorrectedCommitDate::get)
        } else {
            Some(u64::from(level.get()))
        }
    }

    /// Check whether `priority` is a usable value in this order's measure.
    ///
    /// This does not consider uncomputed layers elsewhere in the graph. For ancestry cutoffs,
    /// also require [`Self::allows_cutoffs()`] or use [`Self::ancestry_generation()`] instead.
    pub fn is_reliable_priority(&self, priority: u64) -> bool {
        if self.corrected_dates {
            CorrectedCommitDate::new(priority).is_some()
        } else {
            u32::try_from(priority).is_ok_and(|level| Generation::new(level).is_reliable())
        }
    }

    /// Select a usable ancestry key from metadata already read from this graph.
    ///
    /// Unlike [`Self::priority()`], which orders work, this lets you rule out ancestry. Compare
    /// keys from the same valid graph with [`AncestryGeneration::compare()`]: a commit with a lower
    /// key cannot reach one with a higher key through its parents.
    ///
    /// The same requirements as for `priority()` apply to `level` and `corrected_date`. Return `None`
    /// if the selected measure is missing or if v1 is selected but the graph or commit lacks reliable levels.
    pub fn ancestry_generation(
        &self,
        level: Option<Generation>,
        corrected_date: Option<CorrectedCommitDate>,
    ) -> Option<AncestryGeneration> {
        let level = level?;
        if self.corrected_dates {
            corrected_date.map(|date| AncestryGeneration(Kind::CorrectedDate(date)))
        } else {
            (self.topological_generations && level.is_reliable())
                .then_some(AncestryGeneration(Kind::Topological(level)))
        }
    }
}
