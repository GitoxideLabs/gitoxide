use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    path::PathBuf,
    time::{Duration, Instant},
};

use gix::{
    Error, ObjectId, Result,
    bstr::{BStr, BString, ByteSlice},
    error::{ErrorExt, OptionExt, ResultExt, bail, message},
    objs::Write,
    prelude::ObjectIdExt,
    refs::{
        Category, Target,
        transaction::{LogChange, PreviousValue, RefEdit, RefLog},
    },
};

use super::auto_merge;
use crate::history::{HistoryGraph, is_missing_ref};

mod merge;
pub(crate) mod session;

const ORIGINAL_PARENT: &[u8] = b"tix-rebase-parent";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Signature {
    InvalidateExisting,
    RedoIfNeeded,
    Remove,
}

enum CommitState {
    Unmarked(Signature),
    Pending { original_parent: Option<ObjectId> },
}

enum EnrichmentEdit<'a> {
    Commit(&'a crate::enrich::Headers),
    Patch(bool),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Tree {
    LeaveAsIs,
    LeaveAsIsAndMark,
    LeaveAsIsAndMarkDescendants,
    CherryPick,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PendingCheckout {
    Reject,
    FinalizeEditedHead,
}

pub(crate) enum Edit<'a> {
    Replace {
        target: ObjectId,
        commit: gix::objs::Commit,
    },
    Insert {
        anchor: Option<ObjectId>,
        commit: gix::objs::Commit,
        reset_index: bool,
    },
    InsertBelow {
        target: ObjectId,
        lower: gix::objs::Commit,
        upper: gix::objs::Commit,
    },
    Remove {
        target: ObjectId,
    },
    Fixorb {
        root: ObjectId,
        steps: HashMap<ObjectId, super::fixorb::Step>,
    },
    Split {
        target: ObjectId,
        source: gix::objs::Commit,
        upper: gix::objs::Commit,
    },
    Repeat {
        base: ObjectId,
        checkout: ObjectId,
        stash_before_persist: Option<gix::refs::FullName>,
    },
    Travel {
        base: ObjectId,
        checkout: ObjectId,
        stash_before_persist: Option<gix::refs::FullName>,
        /// Replay this route while retaining the outer graph for lazy descendant rewrites.
        scope: &'a HistoryGraph,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PlanParent {
    Existing(ObjectId),
    Step(usize),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum PlanCommit {
    Pick(ObjectId),
    Copy(ObjectId),
    /// Copy this AutoMerge's recorded result while leaving the original recipe live.
    FrozenCopy(ObjectId),
    Resolved(ObjectId),
    Empty(BString),
}

impl PlanCommit {
    pub(crate) fn source(&self) -> Option<ObjectId> {
        match self {
            Self::Pick(commit_id) | Self::Copy(commit_id) | Self::FrozenCopy(commit_id) | Self::Resolved(commit_id) => {
                Some(*commit_id)
            }
            Self::Empty(_) => None,
        }
    }

    pub(crate) fn rewritten_source(&self) -> Option<ObjectId> {
        self.source().filter(|_| !self.is_copy())
    }

    fn is_copy(&self) -> bool {
        matches!(self, Self::Copy(_) | Self::FrozenCopy(_))
    }

    fn is_frozen(&self) -> bool {
        matches!(self, Self::FrozenCopy(_))
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PlanStep {
    pub parents: Vec<PlanParent>,
    pub commit: PlanCommit,
    pub squash: Vec<PlanFold>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct PlanFold {
    pub commit_id: ObjectId,
    pub message: FoldMessage,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FoldMessage {
    Append,
    Discard,
    Replace,
}

impl From<ObjectId> for PlanFold {
    fn from(commit_id: ObjectId) -> Self {
        Self {
            commit_id,
            message: FoldMessage::Append,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct PlanRef {
    pub name: gix::refs::FullName,
    pub old: Option<ObjectId>,
    /// The logical origin in the todo, which can differ from the observed ref after a conflict.
    pub source: ObjectId,
    pub destination: RefDestination,
    pub editable: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RefDestination {
    Delete,
    Existing(ObjectId),
    Step(usize),
    /// Follow the source's rewrite, optionally through inserted children. Resolved before replay.
    Follow {
        tip: bool,
    },
}

impl From<PlanParent> for RefDestination {
    fn from(parent: PlanParent) -> Self {
        match parent {
            PlanParent::Existing(commit_id) => Self::Existing(commit_id),
            PlanParent::Step(index) => Self::Step(index),
        }
    }
}

impl RefDestination {
    pub(crate) fn placement(self) -> Option<PlanParent> {
        match self {
            Self::Existing(commit_id) => Some(PlanParent::Existing(commit_id)),
            Self::Step(index) => Some(PlanParent::Step(index)),
            Self::Delete | Self::Follow { .. } => None,
        }
    }

    pub(crate) fn resolve(self, produced: &[ObjectId]) -> Result<Option<ObjectId>> {
        match self {
            Self::Delete => Ok(None),
            Self::Existing(commit_id) => Ok(Some(commit_id)),
            Self::Step(index) => Ok(Some(
                *produced
                    .get(index)
                    .ok_or_raise(|| message("a reference points to an unproduced step"))?,
            )),
            Self::Follow { .. } => gix::error::bail!("reference following must be resolved before replay"),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PlanCheckout {
    pub target: PlanParent,
    pub reference: Option<gix::refs::FullName>,
}

#[derive(Clone, Debug)]
pub(crate) struct Plan {
    pub base: ObjectId,
    pub scope: Vec<ObjectId>,
    pub steps: Vec<PlanStep>,
    pub checkout: Option<PlanCheckout>,
    pub expected_refs: Vec<PlanRef>,
    /// Additional steps whose changed ancestry must be replayed before publication.
    pub eager: Vec<usize>,
    /// The result to focus after completion, independently of the checkout.
    pub selection: Option<PlanParent>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Progress {
    pub total: usize,
    pub processed: usize,
    pub cherry_picked: usize,
    pub signed: usize,
    pub cherry_pick_time: Duration,
    pub signing_time: Duration,
}

impl Progress {
    fn for_plan(plan: &Plan) -> Self {
        Progress {
            total: plan.steps.len() + plan.steps.iter().map(|step| step.squash.len()).sum::<usize>(),
            ..Progress::default()
        }
    }
}

pub(crate) enum PlanPerform {
    Complete(Outcome),
    Conflict(PlanConflict),
}

impl PlanPerform {
    #[cfg(test)]
    pub(crate) fn complete(self) -> Result<Outcome> {
        match self {
            PlanPerform::Complete(outcome) => Ok(outcome),
            PlanPerform::Conflict(conflict) => {
                bail!("rebase plan conflicts at {}", conflict.original())
            }
        }
    }
}

pub(crate) struct PlanConflict {
    conflict: Conflict,
    plan: Plan,
    produced: Vec<ObjectId>,
    collapsed_steps: HashSet<usize>,
    rewritten: HashMap<ObjectId, Option<ObjectId>>,
    conflict_step: usize,
    continuation_start: usize,
    remaining_squash: Vec<Vec<PlanFold>>,
    final_refs: HashSet<gix::refs::FullName>,
}

impl PlanConflict {
    pub(crate) fn original(&self) -> ObjectId {
        self.conflict.original()
    }

    pub(crate) fn commit(&self) -> ObjectId {
        self.conflict.commit
    }

    pub(crate) fn produced(&self) -> &[ObjectId] {
        &self.produced
    }

    pub(crate) fn repository(&self) -> &gix::Repository {
        &self.conflict.prepared.repo
    }

    pub(crate) fn persist_objects(&mut self) -> Result<()> {
        self.conflict.prepared.persist_objects()
    }

    pub(crate) fn save_continuation(&mut self, tips: Vec<ObjectId>, operation: &str) -> Result<Vec<u8>> {
        self.persist_objects()?;
        let document =
            super::todo::prepare_continuation(self.repository(), &self.continuation_plan(), tips, true)?.document;
        let previous = self.conflict.prepared.session.take();
        self.conflict.prepared.session = Some(session::Publication::pause(
            previous,
            self.repository(),
            self.commit(),
            document.clone(),
            operation,
        )?);
        Ok(document)
    }

    pub(crate) fn map(&self, id: ObjectId) -> Option<ObjectId> {
        self.rewritten.get(&id).copied().unwrap_or(Some(id))
    }

    pub(crate) fn continuation_plan(&self) -> Plan {
        let commit_at = |parent| match parent {
            PlanParent::Existing(commit_id) => commit_id,
            PlanParent::Step(index) => self.produced[index],
        };
        let mut positions: HashMap<_, _> = self.produced[..self.continuation_start]
            .iter()
            .map(|&commit_id| (commit_id, PlanParent::Existing(commit_id)))
            .collect();
        let mut continued = Vec::new();
        for (index, &commit_id) in self.produced.iter().enumerate().skip(self.continuation_start) {
            // A collapsed AutoMerge aliases its surviving parent, which may be outside the plan.
            if positions.contains_key(&commit_id) || self.collapsed_steps.contains(&index) {
                continue;
            }
            positions.insert(commit_id, PlanParent::Step(continued.len()));
            continued.push(index);
        }
        let remap = |parent| match parent {
            PlanParent::Existing(commit_id) => PlanParent::Existing(commit_id),
            PlanParent::Step(index) => positions
                .get(&self.produced[index])
                .copied()
                .unwrap_or(PlanParent::Existing(self.produced[index])),
        };
        let expected_refs = self
            .plan
            .expected_refs
            .iter()
            .filter(|expected| !self.final_refs.contains(&expected.name))
            .map(|expected| PlanRef {
                name: expected.name.clone(),
                old: expected.old,
                source: expected
                    .destination
                    .resolve(&self.produced)
                    .expect("the plan was produced")
                    .expect("continued refs have a target"),
                editable: expected.editable,
                destination: expected
                    .destination
                    .placement()
                    .map_or(expected.destination, |parent| remap(parent).into()),
            })
            .collect();
        let mut scope: Vec<_> = continued.iter().map(|&index| self.produced[index]).collect();
        scope.extend(self.remaining_squash.iter().flatten().map(|fold| fold.commit_id));
        let mut seen = HashSet::new();
        scope.retain(|commit_id| seen.insert(*commit_id));
        let base = match self.plan.steps[self.continuation_start].parents[0] {
            PlanParent::Existing(id) => id,
            PlanParent::Step(parent) => self.produced[parent],
        };
        Plan {
            base,
            scope,
            steps: continued
                .into_iter()
                .map(|index| {
                    let step = &self.plan.steps[index];
                    let commit = self
                        .conflict
                        .prepared
                        .repo
                        .find_commit(self.produced[index])
                        .expect("the plan produced every continuation commit");
                    let pending_merge = commit
                        .decode()
                        .expect("produced commits are valid")
                        .extra_headers()
                        .find(merge::HEADER)
                        .is_some();
                    let mut seen = HashSet::new();
                    let parents = step
                        .parents
                        .iter()
                        .filter(|parent| {
                            let commit_id = commit_at(**parent);
                            pending_merge || seen.insert(commit_id)
                        })
                        .copied()
                        .map(remap)
                        .collect();
                    PlanStep {
                        parents,
                        commit: if index == self.conflict_step {
                            PlanCommit::Resolved(self.produced[index])
                        } else {
                            PlanCommit::Pick(self.produced[index])
                        },
                        squash: self.remaining_squash[index].clone(),
                    }
                })
                .collect(),
            checkout: self.plan.checkout.as_ref().map(|checkout| PlanCheckout {
                target: remap(checkout.target),
                reference: checkout.reference.clone(),
            }),
            expected_refs,
            eager: self
                .plan
                .eager
                .iter()
                .filter_map(|&index| match remap(PlanParent::Step(index)) {
                    PlanParent::Existing(_) => None,
                    PlanParent::Step(index) => Some(index),
                })
                .filter({
                    let mut seen = HashSet::new();
                    move |index| seen.insert(*index)
                })
                .collect(),
            selection: self.plan.selection.map(remap),
        }
    }

    pub(crate) fn into_conflict(self) -> Conflict {
        self.conflict
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct CheckoutOptions<'a> {
    pub revisions: &'a [OsString],
    pub include_worktrees: bool,
}

pub(crate) struct Outcome {
    pub selected: Option<ObjectId>,
    pub notice: Option<String>,
    pub ref_rewrites: Vec<RefRewrite>,
    pub ref_changes: Vec<super::undo::RefChange>,
    /// Original AutoMerge IDs replaced by an existing input during a shared edit.
    pub(crate) collapsed: HashSet<ObjectId>,
    pub(super) departure_stash: Option<super::stash::SavedStash>,
    rewritten: HashMap<ObjectId, Option<ObjectId>>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct RefRewrite {
    pub name: gix::refs::FullName,
    pub old: ObjectId,
    pub new: ObjectId,
}

impl Outcome {
    pub(crate) fn map(&self, id: ObjectId) -> Option<ObjectId> {
        self.rewritten.get(&id).copied().unwrap_or(Some(id))
    }
}

pub(crate) enum Perform {
    Complete(Outcome),
    Conflict(Conflict),
}

impl Perform {
    pub(crate) fn complete(self) -> Result<Outcome> {
        match self {
            Perform::Complete(outcome) => Ok(outcome),
            Perform::Conflict(_) => bail!("an edit unexpectedly produced a merge conflict"),
        }
    }
}

pub(crate) struct Conflict {
    prepared: Prepared,
    index_plan: gix::merge::tree::IndexPlan,
    merged_tree: ObjectId,
    commit: ObjectId,
    original: ObjectId,
}

impl Conflict {
    pub(crate) fn original(&self) -> ObjectId {
        self.original
    }

    pub(crate) fn persist(mut self, checkout: CheckoutOptions<'_>) -> Result<Outcome> {
        self.prepared.selected = Some(self.commit);
        self.prepared.checkout_reference = None;
        self.prepared
            .finish(Some(checkout), Some((self.merged_tree, &self.index_plan)))
    }
}

fn write_index(
    repo: &gix::Repository,
    index: &mut gix::index::File,
    options: gix::index::write::Options,
) -> Result<()> {
    index.write(
        options,
        repo.refs.shared_repository_permissions,
        repo.fsync_settings().method_for(gix::config::fsync::Components::INDEX),
    )
}

fn materialize_conflict(
    repo: &gix::Repository,
    commit_id: ObjectId,
    merged_tree: ObjectId,
    index_plan: &gix::merge::tree::IndexPlan,
) -> Result<()> {
    let state = index_plan
        .to_index(
            gix::merge::tree::TreatAsUnresolved::git(),
            None,
            repo,
            repo.checkout_options(Default::default())?.validate,
        )
        .or_raise(|| message("could not construct the conflicting index from the merge result"))?;
    let mut index = gix::index::File::from_state(state, repo.index_path());
    index.remove_tree();
    let ours_tree = repo.find_commit(commit_id)?.tree_id()?.detach();
    let workdir = repo
        .workdir()
        .ok_or_raise(|| message("materializing a conflict requires a worktree"))?;
    super::delete::apply_tree_transition(workdir, ours_tree, merged_tree)
        .or_raise(|| message("could not check out the conflicting merge result"))?;
    if let Err(err) =
        write_index(repo, &mut index, Default::default()).or_raise(|| message("could not write the conflicting index"))
    {
        return match super::delete::apply_tree_transition(workdir, merged_tree, ours_tree) {
            Ok(()) => Err(err),
            Err(rollback) => Err(err.and_raise(message!("conflict checkout rollback failed: {rollback:#}"))),
        };
    }
    Ok(())
}

struct Prepared {
    repo: gix::Repository,
    reset_indices: HashSet<ObjectId>,
    current_index_only: bool,
    reset_index_paths: Option<Vec<BString>>,
    skip_worktree_transitions: bool,
    selected: Option<ObjectId>,
    notice: Option<String>,
    rewritten: HashMap<ObjectId, Option<ObjectId>>,
    collapsed: HashSet<ObjectId>,
    note_rewrites: Vec<(ObjectId, ObjectId)>,
    stash_rewritten: HashMap<ObjectId, Option<ObjectId>>,
    stash_before_persist: Option<(ObjectId, gix::refs::FullName)>,
    removed: HashSet<ObjectId>,
    committer: gix::actor::Signature,
    expected_refs: Option<Vec<PlanRef>>,
    checkout_reference: Option<gix::refs::FullName>,
    /// Already-consumed local changes are the current worktree's baseline before any checkout.
    checkout_tree: Option<ObjectId>,
    departure: Option<(ObjectId, Option<ObjectId>)>,
    pins: Vec<ObjectId>,
    delete_refs: Vec<(gix::refs::FullName, Target)>,
    enrichment: Option<(&'static str, ObjectId, BString)>,
    continuation: Option<(ObjectId, Vec<ObjectId>)>,
    release_continuation: Option<(ObjectId, Vec<ObjectId>)>,
    session: Option<session::Publication>,
}

pub(crate) fn capture_refs(repo: &gix::Repository, scope: &[ObjectId], tips: &[ObjectId]) -> Result<Vec<PlanRef>> {
    let scope: HashSet<_> = scope.iter().copied().collect();
    let tips: HashSet<_> = tips.iter().copied().collect();
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for reference in repo.references()?.all()? {
        let reference = match reference {
            Ok(reference) => reference,
            Err(err) if is_missing_ref(&err) => continue,
            Err(err) => bail!("could not inspect a reference before editing: {err}"),
        };
        if matches!(
            reference.name().category(),
            Some(Category::Tag | Category::RemoteBranch)
        ) || crate::edit::is_internal_ref(reference.name().as_bstr())
            || super::replay_refs::is_ref(reference.name().as_bstr())
        {
            continue;
        }
        let Some(old) = reference.try_id().map(gix::Id::detach) else {
            continue;
        };
        if scope.contains(&old) && seen.insert(reference.name().to_owned()) {
            out.push(PlanRef {
                name: reference.name().to_owned(),
                old: Some(old),
                source: old,
                destination: RefDestination::Follow {
                    tip: tips.contains(&old),
                },
                editable: !reference.name().as_bstr().starts_with(crate::history::PIN_PREFIX)
                    && !reference.name().as_bstr().starts_with(crate::history::REVIEW_PREFIX),
            });
        }
    }
    Ok(out)
}

pub(crate) fn squash_plan(
    repo: &gix::Repository,
    graph: &HistoryGraph,
    source: ObjectId,
    target: ObjectId,
) -> Result<Plan> {
    auto_merge::ensure_editable(&repo.find_commit(source)?.decode()?.into_owned()?)?;
    auto_merge::ensure_editable(&repo.find_commit(target)?.decode()?.into_owned()?)?;
    if source == target || !graph.is_ancestor(target, source) {
        bail!("the squash target must be a strict ancestor of the source");
    }
    let source_parents = graph
        .parents_of(source)
        .ok_or_raise(|| message("the squash source is not in the loaded history"))?;
    let [source_parent] = source_parents.as_slice() else {
        bail!("the squash source must have exactly one parent");
    };
    let source_parent = *source_parent;
    let target_parents = graph
        .parents_of(target)
        .ok_or_raise(|| message("the squash target is not in the loaded history"))?;
    let [base] = target_parents.as_slice() else {
        bail!("the squash target must have exactly one parent");
    };
    let base = *base;
    let scope = graph
        .descendants_in_parent_order(target)
        .ok_or_raise(|| message("the squash target is not in the loaded history"))?;
    let scope_set: HashSet<_> = scope.iter().copied().collect();
    let mut non_leaves = HashSet::new();
    for id in &scope {
        let parents = graph
            .parents_of(*id)
            .ok_or_raise(|| message("an affected squash commit is incomplete"))?;
        if parents.len() > 1 && !graph.auto_merges.contains_key(id) {
            bail!("descendant merge commits cannot be squashed");
        }
        non_leaves.extend(parents.into_iter().filter(|parent| scope_set.contains(parent)));
    }
    let tips: Vec<_> = scope.iter().copied().filter(|id| !non_leaves.contains(id)).collect();
    let mut steps = Vec::with_capacity(scope.len().saturating_sub(1));
    let mut step_by_id = HashMap::new();
    for id in scope.iter().copied().filter(|id| *id != source) {
        let original_parent = graph
            .parents_of(id)
            .and_then(|parents| parents.first().copied())
            .ok_or_raise(|| message("an affected squash commit has no parent"))?;
        let parent = if original_parent == source {
            source_parent
        } else {
            original_parent
        };
        let parent = step_by_id
            .get(&parent)
            .copied()
            .map_or(PlanParent::Existing(parent), PlanParent::Step);
        let index = steps.len();
        steps.push(PlanStep {
            parents: vec![parent],
            commit: PlanCommit::Pick(id),
            squash: (id == target).then_some(source.into()).into_iter().collect(),
        });
        step_by_id.insert(id, index);
    }
    let target_step = *step_by_id
        .get(&target)
        .ok_or_raise(|| message("the squash target has no plan step"))?;
    step_by_id.insert(source, target_step);

    let mut expected_refs = capture_refs(repo, &scope, &tips)?;
    let source_tip_target = PlanParent::Step(step_by_id[&source_parent]);
    for expected in &mut expected_refs {
        if expected.source == source && expected.destination == (RefDestination::Follow { tip: true }) {
            expected.destination = source_tip_target.into();
        }
    }
    let head = repo.head()?;
    let checkout = head
        .id()
        .map(gix::Id::detach)
        .filter(|id| scope_set.contains(id))
        .map(|id| {
            let reference = head
                .referent_name()
                .filter(|name| name.category() == Some(Category::LocalBranch))
                .map(ToOwned::to_owned);
            let target = reference
                .as_ref()
                .and_then(|name| {
                    expected_refs
                        .iter()
                        .find(|expected| expected.name == *name)
                        .and_then(|expected| expected.destination.placement())
                })
                .unwrap_or(PlanParent::Step(step_by_id[&id]));
            PlanCheckout { target, reference }
        });

    Ok(Plan {
        eager: Vec::new(),
        selection: None,
        base,
        scope,
        steps,
        checkout,
        expected_refs,
    })
}

pub(crate) fn copy_insert_plan(
    repo: &gix::Repository,
    graph: &HistoryGraph,
    source: ObjectId,
    target: ObjectId,
    target_is_read_only: bool,
) -> Result<Plan> {
    super::transplant::paste_plan(repo, graph, source, target, target_is_read_only)
}

#[tracing::instrument(skip_all, fields(signature = ?signature, tree = ?tree_mode))]
pub(crate) fn perform(
    repo: &gix::Repository,
    graph: &HistoryGraph,
    edit: Edit<'_>,
    signature: Signature,
    tree_mode: Tree,
) -> Result<Perform> {
    perform_inner(
        repo,
        graph,
        edit,
        signature,
        tree_mode,
        None,
        Vec::new(),
        None,
        PendingCheckout::Reject,
        None,
        |_, _| {},
    )
    .map(|(perform, _)| perform)
}

pub(crate) fn perform_with_progress(
    repo: &gix::Repository,
    graph: &HistoryGraph,
    edit: Edit<'_>,
    signature: Signature,
    tree_mode: Tree,
    checkout: Option<CheckoutOptions<'_>>,
    mut report: impl FnMut(Progress),
) -> Result<Perform> {
    perform_inner(
        repo,
        graph,
        edit,
        signature,
        tree_mode,
        checkout,
        Vec::new(),
        None,
        PendingCheckout::Reject,
        None,
        |_, progress| report(progress),
    )
    .map(|(perform, _)| perform)
}

#[cfg(test)]
pub(crate) fn perform_with_enrichment(
    repo: &gix::Repository,
    graph: &HistoryGraph,
    edit: Edit<'_>,
    signature: Signature,
    tree_mode: Tree,
    headers: &crate::enrich::Headers,
) -> Result<(Perform, Option<crate::enrich::Enrichment>)> {
    perform_inner(
        repo,
        graph,
        edit,
        signature,
        tree_mode,
        None,
        Vec::new(),
        None,
        PendingCheckout::Reject,
        Some(EnrichmentEdit::Commit(headers)),
        |_, _| {},
    )
}

pub(crate) fn perform_with_enrichment_and_progress(
    repo: &gix::Repository,
    graph: &HistoryGraph,
    edit: Edit<'_>,
    signature: Signature,
    tree_mode: Tree,
    headers: &crate::enrich::Headers,
    mut report: impl FnMut(Progress),
) -> Result<(Perform, Option<crate::enrich::Enrichment>)> {
    perform_inner(
        repo,
        graph,
        edit,
        signature,
        tree_mode,
        None,
        Vec::new(),
        None,
        PendingCheckout::Reject,
        Some(EnrichmentEdit::Commit(headers)),
        |_, progress| report(progress),
    )
}

pub(crate) fn perform_with_refackiewed_and_progress(
    repo: &gix::Repository,
    graph: &HistoryGraph,
    target: ObjectId,
    commit: gix::objs::Commit,
    enabled: bool,
    mut report: impl FnMut(Progress),
) -> Result<(Perform, crate::enrich::PatchEnrichment)> {
    let (performed, _) = perform_inner(
        repo,
        graph,
        Edit::Replace { target, commit },
        Signature::RedoIfNeeded,
        Tree::LeaveAsIsAndMark,
        None,
        Vec::new(),
        None,
        PendingCheckout::Reject,
        Some(EnrichmentEdit::Patch(enabled)),
        |_, progress| report(progress),
    )?;
    Ok((performed, crate::enrich::PatchEnrichment { refackiewed: enabled }))
}

pub(super) fn perform_finalizing_pending_checkout_with_progress(
    repo: &gix::Repository,
    graph: &HistoryGraph,
    edit: Edit<'_>,
    signature: Signature,
    tree_mode: Tree,
    mut report: impl FnMut(Progress),
) -> Result<Perform> {
    perform_inner(
        repo,
        graph,
        edit,
        signature,
        tree_mode,
        None,
        Vec::new(),
        None,
        PendingCheckout::FinalizeEditedHead,
        None,
        |_, progress| report(progress),
    )
    .map(|(perform, _)| perform)
}

pub(crate) fn perform_reporting_rebased(
    repo: &gix::Repository,
    graph: &HistoryGraph,
    edit: Edit<'_>,
    signature: Signature,
    tree_mode: Tree,
    mut report: impl FnMut(ObjectId),
) -> Result<Perform> {
    perform_inner(
        repo,
        graph,
        edit,
        signature,
        tree_mode,
        None,
        Vec::new(),
        None,
        PendingCheckout::Reject,
        None,
        |id, _| {
            if let Some(id) = id {
                report(id);
            }
        },
    )
    .map(|(perform, _)| perform)
}

pub(super) fn perform_resetting_index_paths_with_progress(
    repo: &gix::Repository,
    graph: &HistoryGraph,
    edit: Edit<'_>,
    signature: Signature,
    tree_mode: Tree,
    paths: Vec<BString>,
    mut report: impl FnMut(Progress),
) -> Result<Perform> {
    perform_inner(
        repo,
        graph,
        edit,
        signature,
        tree_mode,
        None,
        Vec::new(),
        Some(paths),
        PendingCheckout::Reject,
        None,
        |_, progress| report(progress),
    )
    .map(|(perform, _)| perform)
}

pub(super) fn perform_resetting_index_paths_finalizing_pending_checkout_with_progress(
    repo: &gix::Repository,
    graph: &HistoryGraph,
    edit: Edit<'_>,
    signature: Signature,
    tree_mode: Tree,
    paths: Vec<BString>,
    mut report: impl FnMut(Progress),
) -> Result<Perform> {
    perform_inner(
        repo,
        graph,
        edit,
        signature,
        tree_mode,
        None,
        Vec::new(),
        Some(paths),
        PendingCheckout::FinalizeEditedHead,
        None,
        |_, progress| report(progress),
    )
    .map(|(perform, _)| perform)
}

pub(super) fn perform_deleting_refs_with_progress(
    repo: &gix::Repository,
    graph: &HistoryGraph,
    edit: Edit<'_>,
    signature: Signature,
    tree_mode: Tree,
    deletions: Vec<(gix::refs::FullName, Target)>,
    mut report: impl FnMut(Progress),
) -> Result<Perform> {
    perform_inner(
        repo,
        graph,
        edit,
        signature,
        tree_mode,
        None,
        deletions,
        None,
        PendingCheckout::Reject,
        None,
        |_, progress| report(progress),
    )
    .map(|(perform, _)| perform)
}

#[expect(
    clippy::too_many_arguments,
    reason = "shared edit preparation plus rebased-commit reporting"
)]
fn perform_inner(
    repo: &gix::Repository,
    graph: &HistoryGraph,
    edit: Edit<'_>,
    signature: Signature,
    tree_mode: Tree,
    checkout_options: Option<CheckoutOptions<'_>>,
    delete_refs: Vec<(gix::refs::FullName, Target)>,
    reset_index_paths: Option<Vec<BString>>,
    pending_checkout: PendingCheckout,
    enrichment_headers: Option<EnrichmentEdit<'_>>,
    mut report: impl FnMut(Option<ObjectId>, Progress),
) -> Result<(Perform, Option<crate::enrich::Enrichment>)> {
    let session = if repo.try_find_reference(session::REF)?.is_some() {
        gix::error::ensure!(
            matches!(&edit, Edit::Replace { target, .. } if Some(*target) == repo.head()?.id().map(gix::Id::detach))
                && pending_checkout == PendingCheckout::FinalizeEditedHead
                && enrichment_headers.is_none(),
            "a rebase is paused; only conflict-resolution amendments are allowed until it is continued or stopped"
        );
        session::Publication::for_amend(repo)?
    } else {
        session::ensure_idle(repo)?;
        None
    };
    let mut repo = repo.clone();
    let header_only = matches!(enrichment_headers, Some(EnrichmentEdit::Patch(_)));
    let metadata_only = pending_checkout == PendingCheckout::Reject
        && reset_index_paths.is_none()
        && match &edit {
            Edit::Replace {
                target: commit_id,
                commit,
            } => {
                let original = repo.find_commit(*commit_id)?;
                let original = original.decode()?;
                original.tree() == commit.tree && original.parents().eq(commit.parents.iter().copied())
            }
            _ => false,
        };
    let (travel, replay_graph) = match &edit {
        Edit::Travel { scope, .. } => (true, *scope),
        _ => (false, graph),
    };
    let (repeat_checkout, stash_before_persist) = match &edit {
        Edit::Repeat {
            checkout,
            stash_before_persist,
            ..
        }
        | Edit::Travel {
            checkout,
            stash_before_persist,
            ..
        } => (Some(*checkout), stash_before_persist.clone()),
        _ => (None, None),
    };
    let mut insert_lower = None;
    let mut fixorb = HashMap::new();
    let mut distributed = None;
    let (root, replacement, inserted, reset_index, removed, repeat, mut split_upper) = match edit {
        Edit::Replace { target, commit } => (Some(target), Some(commit), false, false, false, false, None),
        Edit::Insert {
            anchor,
            commit,
            reset_index,
        } => (anchor, Some(commit), true, reset_index, false, false, None),
        Edit::InsertBelow { target, lower, upper } => {
            super::create::below_head(&repo, target)?;
            gix::error::ensure!(
                graph.is_in_edit_scope(target) && !graph.is_read_only(target),
                "cannot create below a commit outside editable history"
            );
            insert_lower = Some(lower);
            (Some(target), Some(upper), false, false, false, false, None)
        }
        Edit::Remove { target } => (Some(target), None, false, false, true, false, None),
        Edit::Fixorb { root, steps } => {
            fixorb = steps;
            (Some(root), None, false, false, false, false, None)
        }
        Edit::Split { target, source, upper } => (Some(target), Some(source), false, false, false, false, Some(upper)),
        Edit::Repeat { base, .. } | Edit::Travel { base, .. } => (Some(base), None, false, false, false, true, None),
    };
    let erase = removed && tree_mode == Tree::LeaveAsIs;
    let below = insert_lower.is_some();
    let extra_commits =
        usize::from(split_upper.is_some() || below) + fixorb.values().filter(|step| step.fixup.is_some()).count();

    if inserted && let Some(parent_commit_id) = root {
        let parent = repo.find_commit(parent_commit_id)?.decode()?.into_owned()?;
        gix::error::ensure!(
            auto_merge::is_auto_merge(&parent) || !is_pending(&parent),
            "the selected parent has a pending rebase; finish it before creating a commit"
        );
    }

    let mut affected = match root {
        Some(root) => graph
            .descendants_in_parent_order(root)
            .ok_or_raise(|| message("the edited commit is not in the loaded history"))?,
        None => Vec::new(),
    };
    let mut progress = Progress {
        total: affected.len() + extra_commits + usize::from(inserted && affected.is_empty()),
        ..Progress::default()
    };
    report(None, progress);
    let checkout = if repo.workdir().is_some() {
        repo.head()?.id().map(gix::Id::detach)
    } else {
        None
    };
    let mut checkout_path: HashSet<_> = checkout
        .filter(|_| !erase)
        .into_iter()
        .flat_map(|checkout| {
            affected
                .iter()
                .copied()
                .filter(move |id| graph.is_ancestor(*id, checkout))
        })
        .collect();
    if repeat {
        checkout_path = auto_merge::checkout_path(&repo, replay_graph, repeat_checkout)?;
        let mut included: HashSet<_> = affected.iter().copied().collect();
        for commit_id in &checkout_path {
            if graph.auto_merges.contains_key(commit_id)
                || is_pending(&repo.find_commit(*commit_id)?.decode()?.into_owned()?)
            {
                for descendant_commit_id in graph.descendants_in_parent_order(*commit_id).into_iter().flatten() {
                    if included.insert(descendant_commit_id) {
                        affected.push(descendant_commit_id);
                    }
                }
            }
        }
    }
    let mut auto = if graph.auto_merges.is_empty() && !repeat {
        auto_merge::Preparation {
            refs: Default::default(),
            optional: HashSet::new(),
            eager: HashSet::new(),
        }
    } else {
        // Erase uses the inputs' recorded snapshots, including inputs that are already pending.
        let auto_checkout = repeat_checkout.or(checkout).filter(|_| !below && !erase);
        checkout_path = auto_merge::checkout_path(&repo, replay_graph, auto_checkout)?;
        auto_merge::prepare(
            &repo,
            replay_graph,
            &mut affected,
            auto_checkout,
            root.filter(|id| tree_mode == Tree::CherryPick && graph.auto_merges.contains_key(id)),
            !travel,
        )?
    };
    progress.total = affected.len() + extra_commits + usize::from(inserted && affected.is_empty());
    let mut frozen_parents = HashSet::new();
    if travel {
        gix::error::ensure!(
            affected.iter().all(|commit_id| graph.is_in_edit_scope(*commit_id)),
            "time travel cannot rewrite commits outside the loaded edit scope"
        );
        for commit_id in replay_graph.edit_commit_ids() {
            frozen_parents.extend(
                replay_graph
                    .parents_or_load(&repo, commit_id)?
                    .into_iter()
                    .filter(|parent_commit_id| !replay_graph.is_in_edit_scope(*parent_commit_id)),
            );
        }
    }
    if pending_checkout == PendingCheckout::FinalizeEditedHead
        && root == checkout
        && let Some(commit) = replacement
            .as_ref()
            .filter(|commit| is_pending(commit) && crate::patch_id::is_unavailable(commit))
    {
        // A materialized conflict was prepared against these exact parent trees.
        frozen_parents.extend(commit.parents.iter().copied());
    }
    if !inserted && !below && !repeat && !checkout_path.is_empty() {
        let checkout = checkout.expect("a non-empty checkout path has a checkout");
        let mut checkout_scope: HashSet<_> = affected.iter().copied().collect();
        if !metadata_only && let Some(root) = root {
            checkout_scope.extend(graph.parents_or_load(&repo, root)?);
        }
        let review_boundary =
            (root == Some(checkout) && replacement.as_ref().is_some_and(super::review::is_review)).then_some(checkout);
        let scan_from = if pending_checkout == PendingCheckout::FinalizeEditedHead
            && root == Some(checkout)
            && replacement.as_ref().is_some_and(is_pending)
        {
            repo.find_commit(checkout)?.decode()?.into_owned()?.parents.to_vec()
        } else {
            vec![checkout]
        };
        for id in scan_from {
            reject_pending_checkout_path(&repo, id, review_boundary, |id| {
                graph.is_in_edit_scope(id) && !frozen_parents.contains(&id) && checkout_scope.contains(&id)
            })?;
        }
    }
    validate(
        &repo,
        graph,
        &affected,
        removed,
        repeat.then_some(root).flatten(),
        &frozen_parents,
    )?;

    repo = repo.with_object_memory();
    let mut replay = Replay::new(&repo)?;
    replay.frozen_parents = frozen_parents;

    let mut rewritten = HashMap::<ObjectId, Option<ObjectId>>::new();
    let mut collapsed = HashSet::new();
    let mut note_rewrites = Vec::new();
    let mut selected = None;
    let mut conflict = None;
    let mut eager_checkout_rewrite = false;
    let mut finalized_empty = HashSet::new();
    let lower_commit_id = insert_lower
        .take()
        .map(|commit| {
            let commit_id = replay.write(commit, None, CommitState::Unmarked(signature), false, &mut progress)?;
            progress.processed += 1;
            report(None, progress);
            selected = Some(commit_id);
            Ok::<_, gix::Error>(commit_id)
        })
        .transpose()?;
    if inserted {
        let mut commit = replacement
            .clone()
            .ok_or_raise(|| message("an inserted commit is required"))?;
        commit.parents = root.into_iter().collect();
        let id = replay.write(commit, None, CommitState::Unmarked(signature), false, &mut progress)?;
        progress.processed += 1;
        report(None, progress);
        selected = Some(id);
        if inserted {
            if let Some(root) = root {
                rewritten.insert(root, Some(id));
            } else {
                rewritten.insert(id, Some(id));
            }
        }
    } else if removed {
        let root = root.ok_or_raise(|| message("a removed commit is required"))?;
        let parent = graph
            .parents_of(root)
            .ok_or_raise(|| message("the removed commit is not in the loaded history"))?
            .first()
            .copied();
        rewritten.insert(root, parent);
        auto.refs.rewritten(root, None);
        selected = parent;
        progress.processed += 1;
        report(None, progress);
    }

    // The base is a parent, not a rewritten commit. Only HEAD's ref follows its new child.
    let mut expected_refs = if let Some(base_commit_id) = root.filter(|id| inserted && graph.is_read_only(*id)) {
        let head = repo.head()?;
        let new_commit_id = selected.ok_or_raise(|| message("an insertion must select its new commit"))?;
        let mut refs = capture_refs(&repo, &[base_commit_id], &[])?;
        for reference in &mut refs {
            reference.destination =
                RefDestination::Existing(if head.referent_name() == Some(reference.name.as_ref()) {
                    new_commit_id
                } else {
                    base_commit_id
                });
        }
        Some(refs)
    } else {
        None
    };

    let mut pending = affected;
    if inserted || removed {
        pending.retain(|id| Some(*id) != root);
    }
    for old_id in pending {
        let old_parents = graph.parents_or_load(&repo, old_id)?;
        let mut commit = match replacement.as_ref().filter(|_| Some(old_id) == root) {
            Some(commit) => commit.clone(),
            None => repo.find_commit(old_id)?.decode()?.into_owned()?,
        };
        let mut new_parents: Vec<_> = match lower_commit_id.filter(|_| Some(old_id) == root) {
            Some(commit_id) => vec![commit_id],
            None => old_parents
                .iter()
                .filter_map(|parent| auto_merge::mapped(*parent, &rewritten))
                .collect(),
        };
        let step = fixorb.remove(&old_id);
        let replayed = step.is_some();
        if let Some(step) = step {
            if let Some(mut fixup) = step.fixup {
                fixup.parents.push(new_parents[0]);
                new_parents[0] = replay.write(fixup, None, CommitState::Unmarked(signature), false, &mut progress)?;
                progress.processed += 1;
                report(None, progress);
            }
            let Some(tree) = step.tree else {
                gix::error::ensure!(
                    repo.find_commit(new_parents[0])?.tree_id()? == commit.tree,
                    "the distributed fixes do not reproduce the source tree"
                );
                distributed = Some(old_id);
                rewritten.insert(old_id, Some(new_parents[0]));
                auto.refs.rewritten(old_id, None);
                progress.processed += 1;
                report(Some(old_id), progress);
                continue;
            };
            commit.tree = tree;
        }
        if auto_merge::is_auto_merge(&commit) {
            let eager =
                !header_only && conflict.is_none() && (auto.eager.contains(&old_id) || erase && !is_pending(&commit));
            let (new_id, _, did_collapse) = replay.auto_merge(
                old_id,
                commit,
                &mut auto.refs,
                &rewritten,
                expected_refs.as_deref().map(|refs| (refs, &[][..])),
                eager,
                conflict.is_none(),
                &mut progress,
            )?;
            if did_collapse {
                collapsed.insert(old_id);
            }
            if travel
                && did_collapse
                && !replay_graph.is_in_edit_scope(new_id)
                && !rewritten.values().any(|rewritten| *rewritten == Some(new_id))
            {
                replay.frozen_parents.insert(new_id);
            }
            auto.refs.rewritten(old_id, Some(new_id));
            if new_id != old_id {
                rewritten.insert(old_id, Some(new_id));
                note_rewrites.push((old_id, new_id));
            }
            if Some(old_id) == root {
                selected = Some(new_id);
            }
            eager_checkout_rewrite |= eager && checkout_path.contains(&old_id);
            progress.processed += 1;
            report(Some(old_id), progress);
            continue;
        }
        if Some(old_id) != root
            && old_parents == new_parents
            && (erase || !is_pending(&commit) || travel && !replay_graph.is_in_edit_scope(old_id))
        {
            progress.processed += 1;
            report(None, progress);
            continue;
        }
        let recorded_parent = has_marker(&commit).then(|| marked_parent(&commit)).transpose()?;
        let resolving_merge_phase = Some(old_id) == root
            && pending_checkout == PendingCheckout::FinalizeEditedHead
            && has_merge_replay(&commit)
            && crate::patch_id::is_unavailable(&commit);
        if Some(old_id) == root
            && pending_checkout == PendingCheckout::FinalizeEditedHead
            && has_merge_replay(&commit)
            && !resolving_merge_phase
        {
            gix::error::ensure!(
                commit.tree == repo.find_commit(old_id)?.tree_id()?,
                "time-travel to HEAD to finish the pending merge before amending its content"
            );
        }
        if Some(old_id) == root && pending_checkout == PendingCheckout::FinalizeEditedHead {
            crate::patch_id::clear_unavailable(&mut commit);
        }
        let original_parents =
            recorded_parent.map_or_else(|| old_parents.clone(), |parent| parent.into_iter().collect::<Vec<_>>());
        let optional = auto.optional.contains(&old_id) && !checkout_path.contains(&old_id);
        let parent_pending = !erase && replay_parents_pending(&repo, &commit, &new_parents, &replay.frozen_parents)?;
        let resolving_merge = Some(old_id) == root
            && pending_checkout == PendingCheckout::FinalizeEditedHead
            && has_merge_replay(&commit);
        let eager = !header_only
            && conflict.is_none()
            && !parent_pending
            && if resolving_merge {
                true
            } else if repeat {
                checkout_path.contains(&old_id) || optional
            } else {
                Some(old_id) != root && (checkout_path.contains(&old_id) || optional)
            };
        eager_checkout_rewrite |= !repeat && eager;
        let mut commit_tree_mode = if replayed {
            Tree::LeaveAsIs
        } else if eager {
            Tree::CherryPick
        } else if repeat || conflict.is_some() || optional || tree_mode == Tree::LeaveAsIs && is_pending(&commit) {
            Tree::LeaveAsIsAndMark
        } else {
            tree_mode
        };
        let finalize_empty = !erase
            && original_parents.len() <= 1
            && !has_merge_replay(&commit)
            && !header_only
            && conflict.is_none()
            && !crate::patch_id::is_unavailable(&commit)
            && matches!(
                commit_tree_mode,
                Tree::LeaveAsIsAndMark | Tree::LeaveAsIsAndMarkDescendants
            )
            && empty_commit_has_final_parent(
                &repo,
                commit.tree,
                original_parents.first().copied(),
                new_parents.first().copied(),
            )?;
        if finalize_empty {
            commit_tree_mode = Tree::CherryPick;
            finalized_empty.insert(old_id);
        }
        let ReplayedTree {
            conflict: new_conflict,
            muted: optional_conflict,
        } = replay.tree(
            Some(old_id),
            &mut commit,
            if commit_tree_mode == Tree::CherryPick {
                &original_parents
            } else {
                &old_parents
            },
            &new_parents,
            commit_tree_mode,
            optional,
            resolving_merge_phase,
            eager.then_some(&mut progress),
        )?;
        let pending = commit_tree_mode == Tree::LeaveAsIsAndMark
            || (commit_tree_mode == Tree::LeaveAsIsAndMarkDescendants && Some(old_id) != root)
            || conflict.is_some()
            || optional_conflict
            || new_conflict.is_some();
        let preserve_pending_root =
            (recorded_parent.is_some() || has_merge_replay(&commit)) && pending_checkout == PendingCheckout::Reject;
        let is_conflicting_commit = new_conflict.is_some();
        let signature = if conflict.is_some() || is_conflicting_commit || (repeat && !eager) {
            Signature::InvalidateExisting
        } else if eager || finalize_empty {
            Signature::RedoIfNeeded
        } else {
            signature
        };
        let state = if pending && (repeat || Some(old_id) != root || preserve_pending_root) {
            replay.reparented_state(
                old_id,
                &commit,
                original_parents.first().copied(),
                conflict.is_none() && new_conflict.is_none() && !optional_conflict,
            )?
        } else {
            CommitState::Unmarked(signature)
        };
        let new_id = replay.write(commit, Some(old_id), state, new_conflict.is_some(), &mut progress)?;
        auto.refs.rewritten(old_id, Some(new_id));
        progress.processed += 1;
        report(Some(old_id), progress);
        if new_id != old_id {
            note_rewrites.push((old_id, new_id));
        }
        rewritten.insert(old_id, Some(new_id));
        if let Some((tree, index_plan)) = new_conflict {
            conflict = Some((old_id, tree, index_plan, new_id));
        }
        if Some(old_id) == root {
            if let Some(mut upper) = split_upper.take() {
                upper.parents = [new_id].into_iter().collect();
                let upper_id = replay.write(
                    upper,
                    None,
                    CommitState::Unmarked(Signature::RedoIfNeeded),
                    false,
                    &mut progress,
                )?;
                progress.processed += 1;
                report(None, progress);
                rewritten.insert(old_id, Some(upper_id));
                selected = Some(upper_id);
            } else if !below {
                selected = Some(new_id);
            }
        }
    }

    if let Some(refs) = &mut expected_refs
        && !repo.head()?.is_unborn()
    {
        let descendants: Vec<_> = rewritten.keys().copied().filter(|id| Some(*id) != root).collect();
        for mut reference in capture_refs(&repo, &descendants, &[])? {
            reference.destination =
                rewritten[&reference.source].map_or(RefDestination::Delete, RefDestination::Existing);
            refs.push(reference);
        }
        let head = repo.head()?;
        if head.referent_name().is_none()
            && let Some(old_commit_id) = head.id().map(gix::Id::detach)
            && let Some(new_commit_id) = rewritten.get(&old_commit_id)
        {
            refs.push(PlanRef {
                name: gix::refs::FullName::try_from("HEAD").or_error()?,
                old: Some(old_commit_id),
                source: old_commit_id,
                destination: new_commit_id.map_or(RefDestination::Delete, RefDestination::Existing),
                editable: false,
            });
        }
    }

    let marked = matches!(tree_mode, Tree::LeaveAsIsAndMark | Tree::LeaveAsIsAndMarkDescendants) || conflict.is_some();
    let skip_worktree_transitions = header_only
        || !below
            && !eager_checkout_rewrite
            && (inserted
                || (matches!(tree_mode, Tree::LeaveAsIsAndMark | Tree::LeaveAsIsAndMarkDescendants) && !removed));
    let mut reset_indices: HashSet<_> = (!header_only && ((inserted && reset_index) || (!inserted && marked)))
        .then_some(root)
        .flatten()
        .into_iter()
        .collect();
    if skip_worktree_transitions && !header_only {
        reset_indices.extend(finalized_empty);
    }
    if metadata_only {
        let mut changed = HashSet::new();
        for old_commit_id in reset_indices {
            if let Some(Some(new_commit_id)) = rewritten.get(&old_commit_id)
                && repo.find_commit(old_commit_id)?.tree_id()? != repo.find_commit(*new_commit_id)?.tree_id()?
            {
                changed.insert(old_commit_id);
            }
        }
        reset_indices = changed;
    }
    let stash_before_persist = stash_before_persist
        .map(|name| repo.head_id().map(|id| (id.detach(), name)))
        .transpose()?;
    let committer = replay.committer;
    let mut prepared = Prepared {
        repo,
        reset_indices,
        current_index_only: below,
        reset_index_paths,
        skip_worktree_transitions,
        selected,
        notice: auto.refs.notice(),
        note_rewrites,
        stash_rewritten: rewritten.clone(),
        stash_before_persist,
        rewritten,
        collapsed,
        removed: if removed { root } else { distributed }.into_iter().collect(),
        committer,
        expected_refs,
        checkout_reference: None,
        checkout_tree: (below || pending_checkout == PendingCheckout::FinalizeEditedHead)
            .then(|| replacement.as_ref().map(|commit| commit.tree))
            .flatten(),
        departure: None,
        pins: Vec::new(),
        delete_refs,
        enrichment: None,
        continuation: None,
        release_continuation: None,
        session,
    };
    let enrichment = prepare_enrichment(&mut prepared, enrichment_headers)?;
    let perform = match conflict {
        Some((original, merged_tree, index_plan, commit)) => Perform::Conflict(Conflict {
            prepared,
            index_plan,
            merged_tree,
            commit,
            original,
        }),
        None => Perform::Complete(prepared.finish(checkout_options, None)?),
    };
    Ok((perform, enrichment))
}

#[tracing::instrument(skip_all, fields(%review, %tip))]
#[expect(clippy::too_many_arguments, reason = "review preparation plus progress reporting")]
pub(super) fn finish_review_with_progress(
    repo: &gix::Repository,
    graph: &HistoryGraph,
    review: ObjectId,
    tip: ObjectId,
    review_ref: gix::refs::FullName,
    delete_refs: Vec<(gix::refs::FullName, Target)>,
    checkout: Option<(ObjectId, Option<gix::refs::FullName>)>,
    checkout_options: CheckoutOptions<'_>,
    mut report: impl FnMut(Progress),
) -> Result<Perform> {
    let mut repo = repo.clone();
    repo = repo.with_object_memory();
    let replay = Replay::new(&repo)?;

    let prefix = super::review::inserted_parents(&repo, graph, review, tip)?;
    let prefix_set: HashSet<_> = prefix.iter().copied().collect();
    let root_commit_id = prefix.first().copied().unwrap_or(review);
    let review_descendants = graph
        .descendants_in_parent_order(review)
        .ok_or_raise(|| message("the review commit is not in the loaded history"))?;
    // Only the ordinary review additions are inserted into the reviewed history.
    // Derived merges must wait for all input refs, including the reviewed tip.
    let mut review_set = HashSet::new();
    let review_ids: Vec<_> = review_descendants
        .iter()
        .copied()
        .filter(|id| {
            let ordinary = !graph.auto_merges.contains_key(id)
                && (*id == review
                    || graph
                        .parents_of(*id)
                        .is_some_and(|parents| parents.iter().all(|parent| review_set.contains(parent))));
            if ordinary {
                review_set.insert(*id);
            }
            ordinary
        })
        .collect();
    let mut affected = if prefix.is_empty() {
        review_descendants
    } else {
        graph
            .descendants_in_parent_order(root_commit_id)
            .ok_or_raise(|| message("the inserted review ancestry is incomplete"))?
    };
    affected.extend(
        graph
            .descendants_in_parent_order(tip)
            .ok_or_raise(|| message("the reviewed commit is not in the loaded history"))?,
    );
    let mut auto = auto_merge::prepare(
        &repo,
        graph,
        &mut affected,
        checkout.as_ref().map(|(id, _)| *id),
        None,
        true,
    )?;
    let natural_ids: Vec<_> = affected
        .into_iter()
        .filter(|id| *id != tip && !review_set.contains(id) && !prefix_set.contains(id))
        .collect();
    let mut progress = Progress {
        total: prefix.len() + review_ids.len() + natural_ids.len(),
        ..Progress::default()
    };
    report(progress);
    let mut checkout_path: HashSet<_> = if repo.workdir().is_some() {
        checkout
            .as_ref()
            .map(|(checkout, _)| {
                natural_ids
                    .iter()
                    .copied()
                    .filter(|id| graph.is_ancestor(*id, *checkout))
                    .collect()
            })
            .unwrap_or_default()
    } else {
        HashSet::new()
    };
    if !graph.auto_merges.is_empty() {
        checkout_path = auto_merge::checkout_path(&repo, graph, checkout.as_ref().map(|(id, _)| *id))?;
    }
    if !checkout_path.is_empty() {
        reject_pending_checkout_path(
            &repo,
            checkout.as_ref().expect("a non-empty checkout path has a checkout").0,
            None,
            |id| graph.is_in_edit_scope(id),
        )?;
    }

    let mut rewritten = HashMap::<ObjectId, Option<ObjectId>>::new();
    let mut note_rewrites = Vec::new();
    let mut finished_review = None;
    let mut conflict = None;
    for old in prefix.iter().chain(&review_ids) {
        let old_parents = graph
            .parents_of(*old)
            .ok_or_raise(|| message("a review descendant is incomplete"))?;
        let mut commit = repo.find_commit(*old)?.decode()?.into_owned()?;
        let new_parents = if *old == root_commit_id {
            vec![tip]
        } else {
            old_parents
                .iter()
                .filter_map(|parent| rewritten.get(parent).copied().unwrap_or(Some(*parent)))
                .collect()
        };
        if prefix_set.contains(old) {
            let replayed = replay.tree(
                Some(*old),
                &mut commit,
                &old_parents,
                &new_parents,
                Tree::CherryPick,
                false,
                false,
                Some(&mut progress),
            )?;
            gix::error::ensure!(
                replayed.conflict.is_none(),
                "added review ancestor {old} conflicts with the reviewed history; the review was left unchanged"
            );
        } else {
            commit.parents = new_parents.into_iter().collect();
        }
        if *old == review {
            super::review::remove_identity(&mut commit, review_ref.as_bstr());
            marker(&mut commit, false, None);
            merge::clear(&mut commit);
            crate::patch_id::refresh(&repo, &mut commit)?;
        }
        let new = replay.write(
            commit,
            Some(*old),
            CommitState::Unmarked(Signature::RedoIfNeeded),
            false,
            &mut progress,
        )?;
        progress.processed += 1;
        report(progress);
        if new != *old {
            note_rewrites.push((*old, new));
        }
        rewritten.insert(*old, Some(new));
        auto.refs.rewritten(*old, Some(new));
        if *old == review {
            finished_review = Some(new);
        }
    }
    let finished_review = finished_review.ok_or_raise(|| message("the review commit was not rewritten"))?;
    let non_leaves: HashSet<_> = review_ids
        .iter()
        .flat_map(|id| graph.parents_of(*id).unwrap_or_default())
        .filter(|parent| review_set.contains(parent))
        .collect();
    let leaves: Vec<_> = review_ids
        .iter()
        .filter(|id| !non_leaves.contains(*id))
        .copied()
        .collect();
    let insertion = if leaves.len() == 1 {
        rewritten[&leaves[0]].ok_or_raise(|| message("the review leaf disappeared"))?
    } else {
        finished_review
    };

    rewritten.insert(tip, Some(finished_review));
    for old in natural_ids {
        let old_parents = graph.parents_or_load(&repo, old)?;
        let mut commit = repo.find_commit(old)?.decode()?.into_owned()?;
        if auto_merge::is_auto_merge(&commit) {
            let eager = conflict.is_none() && auto.eager.contains(&old);
            let (commit_id, _, _) = replay.auto_merge(
                old,
                commit,
                &mut auto.refs,
                &rewritten,
                None,
                eager,
                conflict.is_none(),
                &mut progress,
            )?;
            auto.refs.rewritten(old, Some(commit_id));
            rewritten.insert(old, Some(commit_id));
            if old != commit_id {
                note_rewrites.push((old, commit_id));
            }
            progress.processed += 1;
            report(progress);
            continue;
        }
        let new_parents: Vec<_> = old_parents
            .iter()
            .filter_map(|parent| {
                if *parent == tip {
                    Some(insertion)
                } else {
                    rewritten.get(parent).copied().unwrap_or(Some(*parent))
                }
            })
            .collect();
        let recorded_parent = has_marker(&commit).then(|| marked_parent(&commit)).transpose()?;
        let original_parents =
            recorded_parent.map_or_else(|| old_parents.clone(), |parent| parent.into_iter().collect::<Vec<_>>());
        let optional = auto.optional.contains(&old) && !checkout_path.contains(&old);
        let parent_pending = replay_parents_pending(&repo, &commit, &new_parents, &replay.frozen_parents)?;
        let eager = conflict.is_none() && !parent_pending && (checkout_path.contains(&old) || optional);
        let mut mode = if eager {
            Tree::CherryPick
        } else {
            Tree::LeaveAsIsAndMark
        };
        let finalize_empty = original_parents.len() <= 1
            && !has_merge_replay(&commit)
            && conflict.is_none()
            && !crate::patch_id::is_unavailable(&commit)
            && empty_commit_has_final_parent(
                &repo,
                commit.tree,
                original_parents.first().copied(),
                new_parents.first().copied(),
            )?;
        if finalize_empty {
            mode = Tree::CherryPick;
        }
        let ReplayedTree {
            conflict: new_conflict,
            muted: optional_conflict,
        } = replay.tree(
            Some(old),
            &mut commit,
            &original_parents,
            &new_parents,
            mode,
            optional,
            false,
            eager.then_some(&mut progress),
        )?;
        let pending = !(eager || finalize_empty) || conflict.is_some() || new_conflict.is_some() || optional_conflict;
        let state = if pending {
            replay.reparented_state(
                old,
                &commit,
                recorded_parent.flatten().or_else(|| old_parents.first().copied()),
                conflict.is_none() && new_conflict.is_none() && !optional_conflict,
            )?
        } else {
            CommitState::Unmarked(Signature::RedoIfNeeded)
        };
        let new = replay.write(commit, Some(old), state, new_conflict.is_some(), &mut progress)?;
        progress.processed += 1;
        report(progress);
        if new != old {
            note_rewrites.push((old, new));
        }
        rewritten.insert(old, Some(new));
        auto.refs.rewritten(old, Some(new));
        if let Some((tree, index_plan)) = new_conflict {
            conflict = Some((old, tree, index_plan, new));
        }
    }

    let (selected, checkout_reference) = checkout.map_or((finished_review, None), |(old, reference)| {
        (rewritten.get(&old).copied().flatten().unwrap_or(old), reference)
    });
    let enrichment = crate::enrich::prepare_refackiewed(&repo, finished_review, true)?
        .map(|(object, data, _)| (crate::enrich::PATCH_REF_NAME, object, data));
    let committer = replay.committer;
    let mut prepared = Prepared {
        repo,
        reset_indices: HashSet::new(),
        current_index_only: false,
        reset_index_paths: None,
        skip_worktree_transitions: false,
        selected: Some(selected),
        notice: auto.refs.notice(),
        note_rewrites,
        stash_rewritten: rewritten.clone(),
        stash_before_persist: None,
        rewritten,
        collapsed: HashSet::new(),
        removed: HashSet::new(),
        committer,
        expected_refs: None,
        checkout_reference,
        checkout_tree: None,
        departure: None,
        pins: Vec::new(),
        delete_refs,
        enrichment,
        continuation: None,
        release_continuation: None,
        session: None,
    };
    match conflict {
        Some((original, merged_tree, index_plan, commit)) => Ok(Perform::Conflict(Conflict {
            prepared,
            index_plan,
            merged_tree,
            commit,
            original,
        })),
        None => Ok(Perform::Complete(prepared.finish(Some(checkout_options), None)?)),
    }
}

pub(crate) fn perform_plan(repo: &gix::Repository, graph: &HistoryGraph, plan: Plan) -> Result<PlanPerform> {
    perform_plan_with_progress(repo, graph, plan, CheckoutOptions::default(), |_| {})
}

#[tracing::instrument(skip_all, fields(base = %plan.base, steps = plan.steps.len()))]
pub(crate) fn perform_plan_with_progress(
    repo: &gix::Repository,
    graph: &HistoryGraph,
    mut plan: Plan,
    checkout_options: CheckoutOptions<'_>,
    mut report: impl FnMut(Progress),
) -> Result<PlanPerform> {
    let session = session::Publication::for_plan(repo, &mut plan)?;
    for step in &plan.steps {
        if step.commit.is_frozen() {
            let commit_id = step.commit.source().expect("a frozen step has a source");
            auto_merge::ensure_freezable(&repo.find_commit(commit_id)?.decode()?.into_owned()?)?;
            gix::error::ensure!(step.squash.is_empty(), "a frozen AutoMerge cannot be squashed into");
        }
    }
    let mut auto_refs = auto_merge::expand_plan(repo, graph, &mut plan)?;
    let dependencies = auto_merge::order_plan(repo, &mut plan, &mut auto_refs)?;
    let mut progress = Progress::for_plan(&plan);
    report(progress);
    let mut repo = repo.clone();
    let author = repo
        .author()
        .ok_or_raise(|| message("no Git author is configured"))?
        .or_raise(|| message("could not resolve the Git author"))?
        .to_owned()
        .or_raise(|| message("could not own the Git author"))?;
    repo = repo.with_object_memory();
    let replay = Replay::new(&repo)?;

    let scope: HashSet<_> = plan.scope.iter().copied().collect();
    let mut picked = HashSet::new();
    for step in &plan.steps {
        gix::error::ensure!(!step.parents.is_empty(), "a rebase step must have a parent");
        if let PlanCommit::Copy(id) = step.commit
            && auto_merge::is_auto_merge(&repo.find_commit(id)?.decode()?.into_owned()?)
        {
            bail!("copying an AutoMerge requires freezing its selected occurrence");
        }
        let source = step.commit.rewritten_source();
        for id in source.into_iter().chain(step.squash.iter().map(|fold| fold.commit_id)) {
            if !scope.contains(&id) || !picked.insert(id) {
                bail!("a rebase plan contains an invalid or duplicate pick");
            }
            let automatic = auto_merge::is_auto_merge(&repo.find_commit(id)?.decode()?.into_owned()?);
            if automatic && step.squash.iter().any(|fold| fold.commit_id == id) {
                bail!("an AutoMerge cannot be squashed");
            }
            if graph.parents_or_load(&repo, id)?.len() > 1 && !automatic && !step.squash.is_empty() {
                bail!("merge commits cannot be squashed");
            }
        }
        if let Some(commit_id) = step.commit.source() {
            let commit = repo.find_commit(commit_id)?.decode()?.into_owned()?;
            if step.commit.is_frozen() || !auto_merge::is_auto_merge(&commit) {
                let original_parents = replay_parents(&commit)?.unwrap_or_else(|| commit.parents.to_vec());
                gix::error::ensure!(
                    original_parents.len() <= 1 || step.squash.is_empty(),
                    message("merge commits cannot be squashed")
                );
                gix::error::ensure!(
                    original_parents.len() == step.parents.len(),
                    message("a rebase step must preserve its parent slots")
                );
            }
        }
    }

    let checkout_target = if repo.workdir().is_some() {
        plan.checkout
            .as_ref()
            .map(|checkout| checkout.target)
            .or(infer_plan_checkout(&repo, &plan)?)
    } else {
        None
    };
    if plan.checkout.is_none()
        && checkout_target.is_some()
        && !plan
            .steps
            .iter()
            .any(|step| matches!(step.commit, PlanCommit::Resolved(_)))
        && let Some(head) = repo.head()?.id().map(gix::Id::detach)
        && plan.scope.contains(&head)
    {
        reject_pending_checkout_path(&repo, head, None, |id| scope.contains(&id))?;
    }
    let mut eager = HashSet::new();
    let automatic: HashSet<_> = plan
        .steps
        .iter()
        .enumerate()
        .filter_map(|(index, step)| match step.commit {
            PlanCommit::Pick(commit_id) => Some((index, commit_id)),
            _ => None,
        })
        .map(|(index, commit_id)| -> Result<_> {
            Ok((
                index,
                auto_merge::is_auto_merge(&repo.find_commit(commit_id)?.decode()?.into_owned()?),
            ))
        })
        .collect::<Result<Vec<_>>>()?
        .into_iter()
        .filter_map(|(index, automatic)| automatic.then_some(index))
        .collect();
    for target in checkout_target
        .into_iter()
        .chain(plan.eager.iter().copied().map(PlanParent::Step))
    {
        let mut pending = vec![target];
        while let Some(parent) = pending.pop() {
            let PlanParent::Step(index) = parent else { continue };
            // The ordered plan is acyclic; required paths can share ancestors.
            if !eager.insert(index) || automatic.contains(&index) {
                continue;
            }
            pending.extend(
                &plan
                    .steps
                    .get(index)
                    .ok_or_raise(|| message("an eager step is missing"))?
                    .parents,
            );
        }
    }

    let mut optional = HashSet::new();
    let mut inputs: Vec<_> = eager
        .iter()
        .copied()
        .filter(|index| automatic.contains(index))
        .collect();
    let mut visited = HashSet::new();
    while let Some(index) = inputs.pop() {
        if !visited.insert(index) {
            continue;
        }
        for &parent in &dependencies[index] {
            if !eager.contains(&parent) {
                optional.insert(parent);
            }
            inputs.push(parent);
        }
    }
    let mut rewritten = HashMap::<ObjectId, Option<ObjectId>>::new();
    let mut note_rewrites = Vec::new();
    let mut produced = Vec::with_capacity(plan.steps.len());
    let mut collapsed_steps = HashSet::new();
    let mut checkout_tree = None;
    let mut delete_refs = Vec::new();
    let mut conflict = None;
    let mut marked = false;
    for (index, step) in plan.steps.iter().enumerate() {
        if automatic.contains(&index)
            && let PlanCommit::Pick(old_id) = step.commit
        {
            let commit = repo.find_commit(old_id)?.decode()?.into_owned()?;
            let materialize = conflict.is_none() && (eager.contains(&index) || optional.contains(&index));
            let (new_id, pending, collapsed) = replay.auto_merge(
                old_id,
                commit,
                &mut auto_refs,
                &rewritten,
                Some((&plan.expected_refs, &produced)),
                materialize,
                conflict.is_none(),
                &mut progress,
            )?;
            if collapsed {
                collapsed_steps.insert(index);
            }
            marked |= pending;
            rewritten.insert(old_id, Some(new_id));
            if old_id != new_id {
                note_rewrites.push((old_id, new_id));
            }
            produced.push(new_id);
            progress.processed += 1;
            report(progress);
            continue;
        }
        let mut resolved_head = None;
        let mut resolving_merge_phase = false;
        let parents = step
            .parents
            .iter()
            .map(|parent| match *parent {
                PlanParent::Existing(id) => {
                    repo.find_commit(id)
                        .or_raise(|| message("could not find a fork target"))?;
                    Ok(id)
                }
                PlanParent::Step(parent) => produced
                    .get(parent)
                    .copied()
                    .ok_or_raise(|| message("a fork points to a later commit")),
            })
            .collect::<Result<Vec<_>>>()?;
        let parent = parents[0];
        let optional_input = optional.contains(&index) && !eager.contains(&index) && step.squash.is_empty();
        let mut commit = match &step.commit {
            PlanCommit::Pick(id) | PlanCommit::Copy(id) | PlanCommit::FrozenCopy(id) => {
                repo.find_commit(*id)?.decode()?.into_owned()?
            }
            PlanCommit::Resolved(planned) => {
                let head = repo
                    .head()?
                    .peel_to_commit()
                    .or_raise(|| message("could not resolve the conflicted HEAD commit"))?;
                resolved_head = Some((*planned, head.id));
                let mut commit = head.decode()?.into_owned()?;
                let index = repo
                    .index_or_empty()
                    .or_raise(|| message("could not load the resolved conflict index"))?;
                if index
                    .entries()
                    .iter()
                    .any(|entry| entry.stage() != gix::index::entry::Stage::Unconflicted)
                {
                    bail!("the conflict index still has unresolved entries");
                }
                commit.tree = super::create::index_tree(&repo, &index)?;
                checkout_tree = Some(commit.tree);
                resolving_merge_phase = has_merge_replay(&commit) && crate::patch_id::is_unavailable(&commit);
                crate::patch_id::clear_unavailable(&mut commit);
                commit
            }
            PlanCommit::Empty(title) => gix::objs::Commit {
                tree: parent_tree(&repo, Some(parent))?,
                parents: [parent].into_iter().collect(),
                author: author.clone(),
                committer: replay.committer.clone(),
                encoding: None,
                message: title.clone(),
                extra_headers: Vec::new(),
            },
        };
        let parent_pending = replay_parents_pending(&repo, &commit, &parents, &replay.frozen_parents)?;
        let eager = conflict.is_none()
            && !parent_pending
            && (step.commit.is_copy() || eager.contains(&index) || optional_input || !step.squash.is_empty());
        if step.commit.is_frozen() {
            auto_merge::freeze(&mut commit)?;
        }
        if step.commit.is_copy()
            && let Some(reference) = super::review::reference(&commit)?
        {
            super::review::remove_identity(&mut commit, reference.as_bstr());
        }
        let graph_parents = match step.commit.source() {
            Some(commit_id) => graph.parents_or_load(&repo, commit_id)?,
            None => vec![parent],
        };
        let recorded_parent = has_marker(&commit).then(|| marked_parent(&commit)).transpose()?;
        if let PlanCommit::Pick(id) = step.commit
            && step.squash.is_empty()
            && !is_pending(&commit)
            && graph_parents == parents
        {
            rewritten.insert(id, Some(id));
            produced.push(id);
            progress.processed += 1;
            report(progress);
            continue;
        }
        let replay_parents = recorded_parent.map_or_else(
            || graph_parents.clone(),
            |parent| parent.into_iter().collect::<Vec<_>>(),
        );
        let finalize_empty = replay_parents.len() <= 1
            && !has_merge_replay(&commit)
            && conflict.is_none()
            && !crate::patch_id::is_unavailable(&commit)
            && step.squash.is_empty()
            && empty_commit_has_final_parent(&repo, commit.tree, replay_parents.first().copied(), Some(parent))?;
        // Like an unchanged ordinary pick, metadata-only freezing needs no replay, even behind a conflict.
        let finalize_frozen = step.commit.is_frozen() && !parent_pending && graph_parents == parents;
        let mode = if eager || finalize_empty || finalize_frozen {
            Tree::CherryPick
        } else {
            Tree::LeaveAsIsAndMark
        };
        let ReplayedTree {
            conflict: tree_conflict,
            muted: optional_conflict,
        } = replay.tree(
            step.commit.source(),
            &mut commit,
            &replay_parents,
            &parents,
            mode,
            optional_input,
            resolving_merge_phase,
            (eager && step.commit.source().is_some()).then_some(&mut progress),
        )?;
        let mut step_conflict = tree_conflict.map(|(merged, index_plan)| {
            (
                step.commit.source().expect("empty commits cannot conflict"),
                merged,
                index_plan,
                None,
            )
        });
        if step.commit.source().is_some() {
            progress.processed += 1;
            report(progress);
        }
        let mut squashed = Vec::with_capacity(step.squash.len());
        for fold in &step.squash {
            let source = repo.find_commit(fold.commit_id)?.decode()?.into_owned()?;
            gix::error::ensure!(
                !crate::patch_id::is_unavailable(&source),
                message("resolve and amend the conflicting commit before squashing it")
            );
            let graph_parents = graph
                .parents_of(fold.commit_id)
                .ok_or_raise(|| message("a squashed commit is incomplete"))?;
            let recorded_parent = has_marker(&source).then(|| marked_parent(&source)).transpose()?;
            let replay_parents = recorded_parent.map_or_else(
                || graph_parents.clone(),
                |parent| parent.into_iter().collect::<Vec<_>>(),
            );
            squashed.push((*fold, source, replay_parents));
        }
        let mut applied_squash = 0;
        if !squashed.is_empty() && conflict.is_none() && step_conflict.is_none() && !optional_conflict {
            for (squash_index, (fold, source, replay_parents)) in squashed.iter().enumerate() {
                let old_base = parent_tree(&repo, replay_parents.first().copied())?;
                let started = Instant::now();
                commit.tree = match cherry_pick_tree_outcome(&repo, old_base, commit.tree, source.tree)? {
                    TreeRewrite::Complete(tree) => tree,
                    TreeRewrite::Conflict {
                        ours,
                        merged,
                        index_plan,
                    } => {
                        step_conflict = Some((fold.commit_id, merged, index_plan, Some(squash_index)));
                        ours
                    }
                };
                applied_squash += 1;
                delete_refs.extend(super::review::deletions(&repo, source)?);
                if step_conflict.is_some() {
                    break;
                }
                progress.cherry_picked += 1;
                progress.cherry_pick_time += started.elapsed();
                progress.processed += 1;
                report(progress);
            }
            squash_message(&repo, &mut commit, &squashed[..applied_squash])?;
        }
        let state = if step_conflict.is_some() {
            CommitState::Unmarked(Signature::InvalidateExisting)
        } else if (eager || finalize_empty || finalize_frozen) && !optional_conflict {
            CommitState::Unmarked(Signature::RedoIfNeeded)
        } else {
            let original_parent = recorded_parent.flatten().or_else(|| graph_parents.first().copied());
            match step.commit.source() {
                Some(commit_id) => replay.reparented_state(
                    commit_id,
                    &commit,
                    original_parent,
                    conflict.is_none() && !optional_conflict,
                )?,
                None => CommitState::Pending { original_parent },
            }
        };
        marked |= matches!(state, CommitState::Pending { .. });
        let new_id = replay.write(
            commit,
            step.commit.source(),
            state,
            step_conflict.is_some(),
            &mut progress,
        )?;
        if matches!(step.commit, PlanCommit::Empty(_)) {
            progress.processed += 1;
        }
        report(progress);
        if let Some(old_id) = step.commit.rewritten_source() {
            rewritten.insert(old_id, Some(new_id));
            if old_id != new_id {
                note_rewrites.push((old_id, new_id));
            }
        } else if let Some(old_id) = step.commit.source()
            && old_id != new_id
        {
            note_rewrites.push((old_id, new_id));
        }
        if let Some((planned, actual)) = resolved_head
            && actual != planned
        {
            rewritten.insert(actual, Some(new_id));
            if actual != new_id {
                note_rewrites.push((actual, new_id));
            }
        }
        for fold in step.squash.iter().take(applied_squash) {
            rewritten.insert(fold.commit_id, Some(new_id));
            if fold.commit_id != new_id {
                note_rewrites.push((fold.commit_id, new_id));
            }
        }
        for fold in step.squash.iter().skip(applied_squash) {
            rewritten.insert(fold.commit_id, Some(new_id));
        }
        produced.push(new_id);
        if let Some((original, tree, index_plan, squash_index)) = step_conflict {
            let remaining_squash = squash_index.map_or_else(
                || step.squash.clone(),
                |squash_index| step.squash[squash_index + 1..].to_vec(),
            );
            conflict = Some((original, tree, index_plan, new_id, index, remaining_squash));
        }
    }

    let dropped: Vec<_> = plan.scope.iter().copied().filter(|id| !picked.contains(id)).collect();
    let removed: HashSet<_> = dropped.iter().copied().collect();
    for id in &dropped {
        let commit = repo.find_commit(*id)?.decode()?.into_owned()?;
        delete_refs.extend(super::review::deletions(&repo, &commit)?);
    }
    for dropped in dropped {
        let mut ancestor = graph
            .parents_of(dropped)
            .ok_or_raise(|| message("a dropped commit is incomplete"))?
            .first()
            .copied();
        while let Some(id) = ancestor {
            if let Some(new) = rewritten.get(&id).copied().flatten() {
                ancestor = Some(new);
                break;
            }
            if !scope.contains(&id) {
                break;
            }
            ancestor = graph
                .parents_of(id)
                .ok_or_raise(|| message("a dropped ancestor is incomplete"))?
                .first()
                .copied();
        }
        rewritten.insert(dropped, ancestor.or(Some(plan.base)));
    }

    let expected_refs: Vec<_> = plan
        .expected_refs
        .iter()
        .map(|expected| {
            let mut expected = expected.clone();
            expected.destination = expected
                .destination
                .resolve(&produced)?
                .map_or(RefDestination::Delete, RefDestination::Existing);
            Ok(expected)
        })
        .collect::<Result<_>>()?;

    let planned_non_leaves: HashSet<_> = dependencies.iter().flatten().copied().collect();
    let mut pins = Vec::new();
    for (index, id) in produced.iter().copied().enumerate() {
        if planned_non_leaves.contains(&index)
            || plan
                .checkout
                .as_ref()
                .is_some_and(|checkout| checkout.target == PlanParent::Step(index))
        {
            continue;
        }
        let referenced = expected_refs
            .iter()
            .any(|expected| expected.destination == RefDestination::Existing(id));
        if !referenced {
            pins.push(id);
        }
    }
    let selected = plan.checkout.as_ref().map(|checkout| match checkout.target {
        PlanParent::Existing(id) => id,
        PlanParent::Step(index) => produced[index],
    });
    let committer = replay.committer;
    let mut prepared = Prepared {
        repo,
        reset_indices: marked.then_some(plan.base).into_iter().collect(),
        current_index_only: false,
        reset_index_paths: None,
        skip_worktree_transitions: false,
        selected,
        notice: auto_refs.notice(),
        note_rewrites,
        rewritten: rewritten.clone(),
        collapsed: HashSet::new(),
        stash_rewritten: rewritten.clone(),
        stash_before_persist: None,
        removed,
        committer,
        expected_refs: Some(expected_refs.clone()),
        checkout_reference: plan.checkout.as_ref().and_then(|checkout| checkout.reference.clone()),
        checkout_tree,
        departure: None,
        pins,
        delete_refs,
        enrichment: None,
        continuation: None,
        release_continuation: plan.steps.iter().find_map(|step| match step.commit {
            PlanCommit::Resolved(commit_id) => Some((commit_id, plan.scope.clone())),
            _ => None,
        }),
        session,
    };
    tracing::info!(
        total = progress.total,
        processed = progress.processed,
        cherry_picked = progress.cherry_picked,
        signed = progress.signed,
        cherry_pick_ms = progress.cherry_pick_time.as_millis(),
        signing_ms = progress.signing_time.as_millis(),
        "prepared rebase plan"
    );
    let Some((original, merged_tree, index_plan, commit, conflict_step, conflict_remaining_squash)) = conflict else {
        let mut outcome = prepared.finish(plan.checkout.as_ref().map(|_| checkout_options), None)?;
        if let Some(selection) = plan.selection {
            outcome.selected = Some(match selection {
                PlanParent::Existing(commit_id) => commit_id,
                PlanParent::Step(index) => produced[index],
            });
        }
        return Ok(PlanPerform::Complete(outcome));
    };

    let continuation_start = checkout_target
        .and_then(|checkout| match checkout {
            PlanParent::Step(index) if index < conflict_step => Some(index),
            _ => None,
        })
        .map_or(conflict_step, |_| 0);
    let affected_steps: HashSet<_> = (continuation_start..plan.steps.len()).collect();
    let affected_ids: HashSet<_> = affected_steps.iter().map(|index| produced[*index]).collect();
    let final_refs: Vec<_> = expected_refs
        .iter()
        .filter(|expected| !matches!(expected.destination, RefDestination::Existing(commit_id) if affected_ids.contains(&commit_id)))
        .cloned()
        .collect();
    let final_ref_names = final_refs
        .iter()
        .map(|expected| expected.name.clone())
        .chain(prepared.delete_refs.iter().map(|(name, _)| name.clone()))
        .collect();
    let mut remaining_squash = vec![Vec::new(); plan.steps.len()];
    remaining_squash[conflict_step] = conflict_remaining_squash;
    for (index, step) in plan.steps.iter().enumerate().skip(conflict_step + 1) {
        remaining_squash[index].clone_from(&step.squash);
    }
    let mut continuation = produced[continuation_start..].to_vec();
    continuation.extend(remaining_squash.iter().flatten().map(|fold| fold.commit_id));
    prepared.continuation = Some((commit, continuation));
    prepared.selected = None;
    prepared.checkout_reference = None;
    prepared.departure = prepared.repo.head()?.id().map(|id| {
        let commit_id = id.detach();
        (commit_id, rewritten.get(&commit_id).copied().unwrap_or(Some(commit_id)))
    });
    prepared.reset_indices.clear();
    prepared.rewritten = final_refs
        .iter()
        .filter_map(|expected| expected.old.map(|old| Ok((old, expected.destination.resolve(&[])?))))
        .collect::<Result<_>>()?;
    prepared.expected_refs = Some(final_refs);
    prepared.pins.retain(|id| !affected_ids.contains(id));
    Ok(PlanPerform::Conflict(PlanConflict {
        conflict: Conflict {
            prepared,
            index_plan,
            merged_tree,
            commit,
            original,
        },
        plan,
        produced,
        collapsed_steps,
        rewritten,
        conflict_step,
        continuation_start,
        remaining_squash,
        final_refs: final_ref_names,
    }))
}

fn infer_plan_checkout(repo: &gix::Repository, plan: &Plan) -> Result<Option<PlanParent>> {
    let head = repo.head()?;
    Ok(head.referent_name().and_then(|name| {
        plan.expected_refs
            .iter()
            .find(|expected| expected.name.as_bstr() == name.as_bstr())
            .and_then(|expected| expected.destination.placement())
    }))
}

fn prepare_enrichment(
    prepared: &mut Prepared,
    headers: Option<EnrichmentEdit<'_>>,
) -> Result<Option<crate::enrich::Enrichment>> {
    let Some(headers) = headers else { return Ok(None) };
    let selected = prepared
        .selected
        .ok_or_raise(|| message("an enriched edit must select its commit"))?;
    match headers {
        EnrichmentEdit::Commit(headers) => {
            let Some((object, data, enrichment)) = crate::enrich::prepare_headers(&prepared.repo, selected, headers)?
            else {
                return Ok(None);
            };
            prepared.enrichment = Some((crate::enrich::REF_NAME, object, data));
            Ok(Some(enrichment))
        }
        EnrichmentEdit::Patch(enabled) => {
            if let Some((object, data, _)) = crate::enrich::prepare_refackiewed(&prepared.repo, selected, enabled)? {
                prepared.enrichment = Some((crate::enrich::PATCH_REF_NAME, object, data));
            }
            Ok(None)
        }
    }
}

impl Prepared {
    fn persist_objects(&mut self) -> Result<()> {
        let objects = self
            .repo
            .objects
            .take_object_memory()
            .ok_or_raise(|| message("candidate object memory was unavailable"))?;
        for (id, (kind, data)) in objects.iter() {
            self.repo
                .write_buf_with_known_id(*kind, data, *id)
                .or_raise(|| message("could not persist a prepared rebase object"))?;
        }
        self.repo.objects.set_object_memory(Default::default());
        Ok(())
    }

    fn finish(
        &mut self,
        checkout: Option<CheckoutOptions<'_>>,
        materialized: Option<(ObjectId, &gix::merge::tree::IndexPlan)>,
    ) -> Result<Outcome> {
        let _guard = super::mutation_lock(&self.repo)?;
        let Some((departure_commit_id, name)) = self.stash_before_persist.take() else {
            return self.finish_inner(checkout, materialized);
        };
        let repository_path = self.repo.git_dir().to_owned();
        let bare = self.repo.is_bare();
        let workdir = self
            .repo
            .workdir()
            .ok_or_raise(|| message("stashing changes requires a worktree"))?
            .to_owned();
        let saved = super::stash::save_if_dirty(&repository_path, bare, &workdir, departure_commit_id, name)?;
        let mut outcome = match self.finish_inner(checkout, materialized) {
            Ok(outcome) => outcome,
            Err(err) => {
                return Err(match saved {
                    Some(saved) => super::stash::restore_after_failure(&repository_path, bare, &workdir, saved, err),
                    None => err,
                });
            }
        };
        if let Some(mut saved) = saved {
            super::stash::remap(&self.repo, &mut saved, departure_commit_id, |commit_id| {
                outcome.map(commit_id)
            })?;
            super::time_travel::append_notice(&mut outcome.notice, "stashed departure changes".into());
            if let Some(warning) = saved.warning.take() {
                super::time_travel::append_notice(&mut outcome.notice, warning);
            }
            outcome.departure_stash = Some(saved);
        }
        Ok(outcome)
    }

    fn finish_inner(
        &mut self,
        checkout: Option<CheckoutOptions<'_>>,
        materialized: Option<(ObjectId, &gix::merge::tree::IndexPlan)>,
    ) -> Result<Outcome> {
        let mut resource_edits = super::stash::rewrite_edits(&self.repo, &self.stash_rewritten, &self.removed)?;
        let note_edits = note_rewrite_edits(&self.repo, &self.note_rewrites, &self.committer)?;
        let enrichment_edits = self
            .enrichment
            .take()
            .map(|(reference, object, data)| enrichment_edits(&self.repo, reference, object, data, &self.committer))
            .transpose()?
            .unwrap_or_else(|| super::stash::RewriteEdits {
                forward: Vec::new(),
                rollback: Vec::new(),
            });
        let continuation_edits = super::replay_refs::continuation_edits(
            &self.repo,
            self.continuation.as_ref().map(|(owner, ids)| (*owner, ids.as_slice())),
            self.release_continuation.as_ref().map(|(owner, _)| *owner),
        )?;
        resource_edits.forward.extend(continuation_edits.forward);
        resource_edits.rollback.extend(continuation_edits.rollback);
        resource_edits.forward.extend(note_edits.forward);
        resource_edits.rollback.extend(note_edits.rollback);
        resource_edits.forward.extend(enrichment_edits.forward);
        resource_edits.rollback.extend(enrichment_edits.rollback);
        self.persist_objects()?;
        let _ = self
            .repo
            .objects
            .take_object_memory()
            .ok_or_raise(|| message("candidate object memory was unavailable"))?;

        let mut restore_current_tree = self.checkout_tree;
        let checkout_index = if checkout.is_some() {
            let selected = self
                .selected
                .ok_or_raise(|| message("checkout completion requires a selected commit"))?;
            let workdir = self
                .repo
                .workdir()
                .ok_or_raise(|| message("checkout completion requires a worktree"))?;
            if let Some(reference) = &self.checkout_reference {
                super::time_travel::ensure_branch_is_available(&self.repo, reference.as_ref())?;
            }
            let old_tree = match self.checkout_tree {
                Some(tree_id) => tree_id,
                None => self.repo.head_commit()?.tree_id()?.detach(),
            };
            restore_current_tree = Some(old_tree);
            let new_tree = self.repo.find_commit(selected)?.tree_id()?.detach();
            super::delete::preflight_tree_transition(&self.repo, workdir, old_tree, new_tree)?;
            Some(IndexBackup::capture(self.repo.index_path().to_owned())?)
        } else {
            None
        };

        let transitions = worktree_transitions(
            &self.repo,
            &self.rewritten,
            self.expected_refs.as_deref(),
            self.skip_worktree_transitions,
            checkout.and(self.selected),
            self.checkout_tree,
        )?;
        let index_resets = (!self.reset_indices.is_empty())
            .then(|| {
                index_resets(
                    &self.repo,
                    &self.rewritten,
                    self.expected_refs.as_deref(),
                    &self.reset_indices,
                    self.current_index_only,
                )
            })
            .transpose()?;
        for transition in &transitions {
            super::delete::preflight_tree_transition(
                &transition.repo,
                &transition.workdir,
                transition.old,
                transition.new,
            )?;
        }
        let head = self.repo.head()?;
        let unborn = head.is_unborn();
        let current_ref = head.referent_name().map(ToOwned::to_owned);
        let mut deferred_ref_deletions = Vec::new();
        if let (Some(expected_refs), Some(current_ref)) = (&mut self.expected_refs, current_ref) {
            if expected_refs.iter().any(|expected| {
                expected.name == current_ref && expected.old.is_some() && expected.destination == RefDestination::Delete
            }) && checkout.is_none()
            {
                bail!("cannot delete the checked-out branch without selecting another checkout");
            }
            expected_refs.retain(|expected| {
                let defer = expected.name == current_ref
                    && expected.old.is_some()
                    && expected.destination == RefDestination::Delete;
                if defer {
                    deferred_ref_deletions.push((expected.name.clone(), expected.old.expect("checked above")));
                }
                !defer
            });
        }
        let updated_refs = update_refs(
            &self.repo,
            &self.rewritten,
            unborn,
            self.selected,
            &self.committer,
            self.expected_refs.take(),
            (&self.pins, &self.delete_refs),
            resource_edits,
            (
                &self.note_rewrites.iter().map(|(_, new)| *new).collect::<Vec<_>>(),
                &self
                    .stash_rewritten
                    .keys()
                    .copied()
                    .chain(
                        self.release_continuation
                            .iter()
                            .flat_map(|(_, ids)| ids.iter().copied()),
                    )
                    .chain(self.removed.iter().copied())
                    .collect::<Vec<_>>(),
                checkout.and(self.selected),
            ),
            self.session.as_mut(),
        )?;
        for (transitioned, transition) in transitions.iter().enumerate() {
            if let Err(err) = super::delete::apply_tree_transition(&transition.workdir, transition.old, transition.new)
            {
                return rollback(
                    &self.repo,
                    &self.committer,
                    &transitions[..transitioned],
                    &updated_refs.rollback,
                    err,
                );
            }
        }
        let mut index_resets = index_resets.unwrap_or_default();
        for index in 0..index_resets.len() {
            if let Err(mut err) = reset_index(&mut index_resets[index], self.reset_index_paths.as_deref()) {
                for applied in index_resets[..=index].iter().rev() {
                    if let Err(restore) = applied.backup.restore() {
                        err = err.and_raise(message!("index rollback failed: {restore}"));
                    }
                }
                return rollback(&self.repo, &self.committer, &transitions, &updated_refs.rollback, err);
            }
        }
        let mut outcome = Outcome {
            selected: self.selected,
            notice: self.notice.take(),
            ref_rewrites: updated_refs.rewritten,
            ref_changes: updated_refs.changes,
            collapsed: std::mem::take(&mut self.collapsed),
            departure_stash: None,
            rewritten: std::mem::take(&mut self.rewritten),
        };
        let mut materialized_tree = None;
        let completed = (|| -> Result<()> {
            if let Some(options) = checkout {
                let selected = outcome.selected.expect("checkout was preflighted");
                let revisions: Vec<_> = options
                    .revisions
                    .iter()
                    .filter_map(|revision| {
                        match revision
                            .to_str()
                            .and_then(|value| ObjectId::from_hex(value.as_bytes()).ok())
                        {
                            Some(commit_id) => outcome.map(commit_id).map(|id| OsString::from(id.to_string())),
                            None => Some(revision.clone()),
                        }
                    })
                    .collect();
                let (notice, changes) = super::time_travel::move_head_to_reporting(
                    self.repo.git_dir(),
                    self.repo.is_bare(),
                    selected,
                    self.checkout_reference.as_ref(),
                    &revisions,
                    options.include_worktrees,
                    |id| {
                        self.departure
                            .filter(|(old, _)| *old == id)
                            .map_or_else(|| outcome.map(id), |(_, new)| new)
                    },
                )?;
                if let Some(notice) = notice {
                    super::time_travel::append_notice(&mut outcome.notice, notice);
                }
                outcome.ref_changes.extend(changes);
                outcome.ref_changes.extend(super::time_travel::delete_deferred_refs(
                    self.repo.git_dir(),
                    self.repo.is_bare(),
                    &deferred_ref_deletions,
                )?);
                if let Some((merged_tree, index_plan)) = materialized {
                    materialize_conflict(&self.repo, selected, merged_tree, index_plan)?;
                    materialized_tree = Some(merged_tree);
                    outcome.notice = Some(format!(
                        "{}; ready to resolve conflicts",
                        outcome
                            .notice
                            .take()
                            .unwrap_or_else(|| format!("checked out {}", selected.to_hex_with_len(7)))
                    ));
                }
            }
            if let Some(session) = self.session.as_mut() {
                session.finish(&self.repo, &outcome.ref_changes)?;
                // The session owns undo recording across every pause and interface handoff.
                outcome.ref_changes.clear();
            }
            Ok(())
        })();
        if let Err(mut err) = completed {
            if let Some(merged_tree) = materialized_tree {
                let restored = (|| -> Result<()> {
                    write_index(
                        &self.repo,
                        &mut self.repo.index_from_tree(&merged_tree)?,
                        Default::default(),
                    )?;
                    super::delete::apply_tree_transition(
                        self.repo
                            .workdir()
                            .ok_or_raise(|| message("conflict rollback requires a worktree"))?,
                        merged_tree,
                        self.repo.head_commit()?.tree_id()?.detach(),
                    )
                })();
                if let Err(restore) = restored {
                    err = err.and_raise(message!("conflict checkout rollback failed: {restore:#}"));
                }
            }
            if let Err(rollback) =
                super::undo::rollback_with_worktrees(&self.repo, &outcome.ref_changes, restore_current_tree)
            {
                err = err.and_raise(message!("operation rollback failed: {rollback:#}"));
            }
            for backup in index_resets
                .iter()
                .map(|reset| &reset.backup)
                .chain(checkout_index.as_ref())
            {
                if let Err(restore) = backup.restore() {
                    err = err.and_raise(message!("index rollback failed: {restore}"));
                }
            }
            return Err(err);
        }
        Ok(outcome)
    }
}

fn note_rewrite_edits(
    repo: &gix::Repository,
    rewrites: &[(ObjectId, ObjectId)],
    committer: &gix::actor::Signature,
) -> Result<super::stash::RewriteEdits> {
    let empty = || super::stash::RewriteEdits {
        forward: Vec::new(),
        rollback: Vec::new(),
    };
    if rewrites.is_empty() {
        return Ok(empty());
    }
    let notes = repo.notes()?;
    let Some(name) = notes.default_ref().map(ToOwned::to_owned) else {
        return Ok(empty());
    };
    let (original_root, parent) = match repo.try_find_reference(name.as_ref())? {
        Some(mut reference) => {
            let parent = reference
                .try_id()
                .ok_or_raise(|| message("the default Git notes reference must be direct"))?
                .detach();
            let root = reference
                .peel_to_tree()
                .or_raise(|| message("could not read the default Git notes tree"))?
                .id;
            (root, Some(parent))
        }
        None => (ObjectId::empty_tree(repo.object_hash()), None),
    };
    let mut source_state = gix::note::plumbing::State::new(original_root, repo)?;
    let mut destination_state = gix::note::plumbing::State::new(original_root, repo)?;
    for &(old, new) in rewrites {
        let Some(source) = source_state
            .get(&old, repo)
            .or_raise(|| message("could not find a Git note to copy"))?
        else {
            continue;
        };
        let source = repo.find_blob(source)?;
        let destination = destination_state
            .get(&new, repo)
            .or_raise(|| message("could not inspect the successor Git note"))?;
        let data = match destination {
            Some(destination) => {
                let destination = repo.find_blob(destination)?;
                let mut data = destination.data.clone();
                data.extend_from_slice(b"\n\n");
                data.extend_from_slice(&source.data);
                data
            }
            None => source.data.clone(),
        };
        let note = repo.write_blob(data)?.detach();
        destination_state
            .replace(new, note, repo)
            .or_raise(|| message("could not copy a Git note onto its successor"))?;
    }
    let root = destination_state.root_tree_id();
    if root == original_root {
        return Ok(empty());
    }

    let mut time = gix::date::parse::TimeBuf::default();
    let actor = committer.to_ref(&mut time);
    let commit = repo
        .new_commit_as(actor, actor, "Notes copied by tix", root, parent)?
        .id;
    Ok(super::stash::RewriteEdits {
        forward: vec![ref_edit(name.clone(), parent, Some(commit))],
        rollback: vec![ref_edit(name, Some(commit), parent)],
    })
}

fn enrichment_edits(
    repo: &gix::Repository,
    reference: &'static str,
    object: ObjectId,
    data: BString,
    committer: &gix::actor::Signature,
) -> Result<super::stash::RewriteEdits> {
    let name: gix::refs::FullName = reference.try_into().expect("valid enrich ref");
    let (root, parent) = match repo.try_find_reference(name.as_ref())? {
        Some(mut reference) => {
            let parent = reference
                .try_id()
                .ok_or_raise(|| message("the tix enrich reference must be direct"))?
                .detach();
            let root = reference
                .peel_to_tree()
                .or_raise(|| message("could not read the tix enrich tree"))?
                .id;
            (root, Some(parent))
        }
        None => (ObjectId::empty_tree(repo.object_hash()), None),
    };
    let note = repo.write_blob(data)?.detach();
    let mut state = gix::note::plumbing::State::new(root, repo)?;
    let tree = state
        .replace(object, note, repo)
        .or_raise(|| message("could not prepare the tix enrichment"))?
        .tree;
    let author = repo
        .author()
        .ok_or_raise(|| message("no Git author is configured"))?
        .or_raise(|| message("could not resolve the Git author"))?
        .to_owned()?;
    let mut author_time = gix::date::parse::TimeBuf::default();
    let mut committer_time = gix::date::parse::TimeBuf::default();
    let commit = repo
        .new_commit_as(
            author.to_ref(&mut author_time),
            committer.to_ref(&mut committer_time),
            "Notes added by gitoxide",
            tree,
            parent,
        )?
        .id;
    Ok(super::stash::RewriteEdits {
        forward: vec![ref_edit(name.clone(), parent, Some(commit))],
        rollback: vec![ref_edit(name, Some(commit), parent)],
    })
}

fn rollback<T>(
    repo: &gix::Repository,
    committer: &gix::actor::Signature,
    transitions: &[Transition],
    refs: &[RefEdit],
    cause: Error,
) -> Result<T> {
    let mut failures = Vec::new();
    for transition in transitions.iter().rev() {
        if let Err(err) = super::delete::apply_tree_transition(&transition.workdir, transition.new, transition.old) {
            failures.push(format!("worktree rollback failed: {err:#}"));
        }
    }
    let mut time = gix::date::parse::TimeBuf::default();
    if let Err(err) = repo.edit_references_as(refs.iter().cloned(), Some(committer.to_ref(&mut time))) {
        failures.push(format!("reference rollback failed: {err}"));
    }
    if failures.is_empty() {
        Err(cause)
    } else {
        Err(cause.and_raise(message!("{}", failures.join("; "))))
    }
}

fn index_resets(
    repo: &gix::Repository,
    rewritten: &HashMap<ObjectId, Option<ObjectId>>,
    expected_refs: Option<&[PlanRef]>,
    reset_from: &HashSet<ObjectId>,
    current_only: bool,
) -> Result<Vec<IndexReset>> {
    let mut repos = vec![if current_only {
        repo.clone()
    } else {
        repo.main_repo()
            .or_raise(|| message("could not open the main worktree repository"))?
    }];
    if !current_only {
        for proxy in repo
            .worktrees()
            .or_raise(|| message("could not enumerate linked worktrees"))?
        {
            if let Ok(worktree_repo) = proxy.into_repo_with_possibly_inaccessible_worktree() {
                repos.push(worktree_repo);
            }
        }
    }
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for worktree_repo in repos {
        if !seen.insert(worktree_repo.git_dir().to_owned()) {
            continue;
        }
        let Ok(head) = worktree_repo.head() else {
            continue;
        };
        let head = head.detach_repo();
        let Some(old) = head.id() else {
            continue;
        };
        if !reset_from.contains(&old) {
            continue;
        }
        let new = match expected_refs {
            Some(refs) => {
                let name = head
                    .referent_name()
                    .map(gix::refs::FullNameRef::as_bstr)
                    .or_else(|| (worktree_repo.git_dir() == repo.git_dir()).then_some(b"HEAD".as_bstr()));
                refs.iter()
                    .find(|expected| Some(expected.name.as_bstr()) == name)
                    .map(|expected| expected.destination.resolve(&[]))
                    .transpose()?
                    .flatten()
            }
            None => rewritten.get(&old).copied().flatten(),
        };
        let Some(new) = new.filter(|new| *new != old) else {
            continue;
        };
        if let Some(workdir) = worktree_repo.workdir().filter(|path| path.is_dir()).map(PathBuf::from) {
            let index = worktree_repo.index_path();
            let index_path = index.to_owned();
            out.push(IndexReset {
                repo: worktree_repo,
                workdir,
                backup: IndexBackup::capture(index_path)?,
                new,
            });
        }
    }
    Ok(out)
}

struct IndexReset {
    repo: gix::Repository,
    workdir: PathBuf,
    backup: IndexBackup,
    new: ObjectId,
}

struct IndexBackup {
    path: PathBuf,
    contents: Option<Vec<u8>>,
}

impl IndexBackup {
    fn capture(path: PathBuf) -> Result<Self> {
        let contents = match std::fs::read(&path) {
            Ok(contents) => Some(contents),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
            Err(err) => return Err(err).or_raise(|| message("could not preserve an affected index")),
        };
        Ok(Self { path, contents })
    }

    fn restore(&self) -> std::io::Result<()> {
        match &self.contents {
            Some(contents) => std::fs::write(&self.path, contents),
            None => match std::fs::remove_file(&self.path) {
                Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(err),
                _ => Ok(()),
            },
        }
    }
}

fn reset_index(reset: &mut IndexReset, paths: Option<&[BString]>) -> Result<()> {
    if let Some(paths) = paths {
        return reset_index_paths(&reset.repo, reset.new, paths);
    }
    let mut command = crate::git_command(&reset.workdir);
    command.args(["reset", "--mixed", "--quiet"]).arg(reset.new.to_string());
    let output = command.output().or_raise(|| {
        message("could not update the index after inserting a commit").with_program(command.get_program())
    })?;
    if output.status.success() {
        Ok(())
    } else {
        bail!("git reset failed".with_command_output(&command, output))
    }
}

fn reset_index_paths(repo: &gix::Repository, id: ObjectId, paths: &[BString]) -> Result<()> {
    let tree = repo.find_commit(id)?.tree()?;
    let mut index = repo
        .open_index()
        .or_raise(|| message("could not load the index to update selected paths"))?;
    for path in paths {
        let previous = index
            .entry_by_path(path.as_bstr())
            .map(|entry| (entry.stat, entry.flags));
        index.remove_entries(|_, candidate, _| candidate == path.as_bstr());
        if let Some(entry) = tree.lookup_entry(
            path.split(|byte| *byte == b'/')
                .map(|component| BStr::new(component).to_owned()),
        )? {
            let (stat, flags) =
                previous.unwrap_or((gix::index::entry::Stat::default(), gix::index::entry::Flags::empty()));
            index.dangerously_push_entry(
                stat,
                entry.object_id(),
                flags,
                entry.mode().kind().into(),
                path.as_bstr(),
            );
        }
    }
    index.sort_entries();
    index.remove_tree();
    write_index(
        repo,
        &mut index,
        gix::index::write::Options {
            extensions: gix::index::write::Extensions::None,
            ..Default::default()
        },
    )
    .or_raise(|| message("could not update selected index paths"))
}

fn validate(
    repo: &gix::Repository,
    graph: &HistoryGraph,
    affected: &[ObjectId],
    removed: bool,
    repeat: Option<ObjectId>,
    frozen_parents: &HashSet<ObjectId>,
) -> Result<()> {
    for (position, id) in affected.iter().enumerate() {
        let parents = graph.parents_or_load(repo, *id)?;
        if parents.len() > 1
            && position == 0
            && removed
            && !auto_merge::is_auto_merge(&repo.find_commit(*id)?.decode()?.into_owned()?)
        {
            bail!("a merge commit cannot be removed");
        }
        if repeat == Some(*id) {
            let commit = repo.find_commit(*id)?.decode()?.into_owned()?;
            if !is_pending(&commit) && !auto_merge::is_auto_merge(&commit) {
                bail!("the root of a repeated rebase must be pending");
            }
        }
    }
    if let Some(base) = repeat
        && !auto_merge::is_auto_merge(&repo.find_commit(base)?.decode()?.into_owned()?)
        && parents_pending(repo, &graph.parents_or_load(repo, base)?, frozen_parents)?
    {
        bail!("the parent of a repeated rebase must not be pending");
    }
    Ok(())
}

fn reject_pending_checkout_path(
    repo: &gix::Repository,
    commit_id: ObjectId,
    review_boundary: Option<ObjectId>,
    is_in_scope: impl Fn(ObjectId) -> bool,
) -> Result<()> {
    let mut seen = HashSet::new();
    let mut pending = vec![commit_id];
    while let Some(commit_id) = pending.pop() {
        if !is_in_scope(commit_id) || !seen.insert(commit_id) {
            continue;
        }
        let commit = repo.find_commit(commit_id)?.decode()?.into_owned()?;
        if auto_merge::is_auto_merge(&commit) {
            continue;
        }
        gix::error::ensure!(
            !is_pending(&commit),
            message("the current checkout has a pending rebase; time-travel to HEAD before editing it")
        );
        if review_boundary != Some(commit_id) {
            pending.extend(commit.parents);
        }
    }
    Ok(())
}

enum TreeRewrite {
    Complete(ObjectId),
    Conflict {
        ours: ObjectId,
        merged: ObjectId,
        index_plan: gix::merge::tree::IndexPlan,
    },
}

pub(super) fn message_subject_and_body(message: &[u8]) -> (&[u8], &[u8]) {
    let is_blank = |line: &&[u8]| line.iter().all(u8::is_ascii_whitespace);
    let leading: usize = message
        .lines_with_terminator()
        .take_while(is_blank)
        .map(<[u8]>::len)
        .sum();
    let message = &message[leading..];
    let subject_len: usize = message
        .lines_with_terminator()
        .take_while(|line| !is_blank(line))
        .map(<[u8]>::len)
        .sum();
    let (subject, body) = message.split_at(subject_len);
    let separator: usize = body.lines_with_terminator().take_while(is_blank).map(<[u8]>::len).sum();
    (subject.trim_start(), &body[separator..])
}

fn squash_message(
    repo: &gix::Repository,
    commit: &mut gix::objs::Commit,
    squashed: &[(PlanFold, gix::objs::Commit, Vec<ObjectId>)],
) -> Result<()> {
    let squashed = if let Some(index) = squashed
        .iter()
        .rposition(|(fold, _, _)| fold.message == FoldMessage::Replace)
    {
        let source = &squashed[index].1;
        let (subject, body) = message_subject_and_body(&source.message);
        commit.message = if gix::objs::commit::MessageRef::from_bytes(subject)
            .summary()
            .starts_with(b"amend! ")
        {
            body.into()
        } else {
            source.message.clone()
        };
        &squashed[index + 1..]
    } else {
        squashed
    };
    let squashed = squashed
        .iter()
        .filter(|(fold, _, _)| fold.message == FoldMessage::Append);
    let mut known = HashSet::<(BString, BString)>::new();
    collect_co_authors(&commit.message, &mut known);
    for (_, source, _) in squashed.clone() {
        collect_co_authors(&source.message, &mut known);
    }
    known.insert(author_identity(&commit.author));
    let mut additional = Vec::new();
    for (_, source, _) in squashed.clone() {
        let author = author_identity(&source.author);
        if known.insert(author.clone()) {
            additional.push(author);
        }
    }

    let mut message = commit.message.to_vec();
    for (fold, source, _) in squashed {
        while message.last().is_some_and(|byte| matches!(byte, b'\n' | b'\r')) {
            message.pop();
        }
        let short = fold.commit_id.attach(repo).shorten()?;
        message.extend_from_slice(b"\n\n# ");
        message.extend_from_slice(short.to_string().as_bytes());
        message.push(b' ');
        message.extend_from_slice(
            gix::objs::commit::MessageRef::from_bytes(&source.message)
                .summary()
                .as_ref(),
        );
        message.extend_from_slice(b"\n\n");
        message.extend_from_slice(&source.message);
    }
    if !additional.is_empty() {
        let has_trailers = gix::objs::commit::MessageRef::from_bytes(&message)
            .body()
            .is_some_and(|body| body.trailers().next().is_some());
        while message.last().is_some_and(|byte| matches!(byte, b'\n' | b'\r')) {
            message.pop();
        }
        message.extend_from_slice(if has_trailers { b"\n" } else { b"\n\n" });
        for (name, email) in additional {
            message.extend_from_slice(b"Co-authored-by: ");
            message.extend_from_slice(&name);
            message.extend_from_slice(b" <");
            message.extend_from_slice(&email);
            message.extend_from_slice(b">\n");
        }
    }
    commit.message = message.into();
    Ok(())
}

fn author_identity(author: &gix::actor::Signature) -> (BString, BString) {
    (
        author.name.trim().to_owned().into(),
        author.email.trim().to_owned().into(),
    )
}

fn collect_co_authors(message: &[u8], out: &mut HashSet<(BString, BString)>) {
    let Some(body) = gix::objs::commit::MessageRef::from_bytes(message).body() else {
        return;
    };
    for trailer in body.trailers().co_authored_by() {
        let mut value: &[u8] = trailer.value.as_ref();
        let Ok(identity) = gix::actor::IdentityRef::from_bytes_consuming(&mut value) else {
            continue;
        };
        if value.trim().is_empty() {
            let identity = identity.trim();
            out.insert((identity.name.to_owned(), identity.email.to_owned()));
        }
    }
}

fn rewritten_tree(
    repo: &gix::Repository,
    commit: &gix::objs::Commit,
    old_parents: &[ObjectId],
    new_parents: &[ObjectId],
    mode: Tree,
) -> Result<TreeRewrite> {
    if mode != Tree::CherryPick || old_parents == new_parents {
        return Ok(TreeRewrite::Complete(commit.tree));
    }
    let old_base = parent_tree(repo, old_parents.first().copied())?;
    let new_base = parent_tree(repo, new_parents.first().copied())?;
    if commit.tree == old_base {
        return Ok(TreeRewrite::Complete(new_base));
    }
    if old_base == new_base {
        return Ok(TreeRewrite::Complete(commit.tree));
    }
    cherry_pick_tree_outcome(repo, old_base, new_base, commit.tree)
}

pub(super) fn cherry_pick_tree(
    repo: &gix::Repository,
    old_base: ObjectId,
    new_base: ObjectId,
    tree: ObjectId,
) -> Result<ObjectId> {
    match cherry_pick_tree_outcome(repo, old_base, new_base, tree)? {
        TreeRewrite::Complete(tree) => Ok(tree),
        TreeRewrite::Conflict { .. } => bail!("rebasing would cause a merge conflict"),
    }
}

fn cherry_pick_tree_outcome(
    repo: &gix::Repository,
    old_base: ObjectId,
    new_base: ObjectId,
    tree: ObjectId,
) -> Result<TreeRewrite> {
    if tree == old_base {
        return Ok(TreeRewrite::Complete(new_base));
    }
    if old_base == new_base {
        return Ok(TreeRewrite::Complete(tree));
    }
    let labels = gix::merge::blob::builtin_driver::text::Labels {
        ancestor: Some(BStr::new(b"parent")),
        current: Some(BStr::new(b"rebased parent")),
        other: Some(BStr::new(b"commit")),
    };
    let mut outcome = repo
        .merge_trees(old_base, new_base, tree, labels, repo.tree_merge_options()?)
        .or_raise(|| message("could not cherry-pick a descendant tree"))?;
    let unresolved = outcome.has_unresolved_conflicts(gix::merge::tree::TreatAsUnresolved::git());
    let merged = outcome.tree.write()?.detach();
    if unresolved {
        Ok(TreeRewrite::Conflict {
            ours: new_base,
            merged,
            index_plan: outcome.index,
        })
    } else {
        Ok(TreeRewrite::Complete(merged))
    }
}

fn parent_tree(repo: &gix::Repository, parent: Option<ObjectId>) -> Result<ObjectId> {
    match parent {
        Some(parent) => Ok(repo.find_commit(parent)?.tree_id()?.detach()),
        None => Ok(repo.empty_tree().id),
    }
}

fn empty_commit_has_final_parent(
    repo: &gix::Repository,
    tree: ObjectId,
    original_parent: Option<ObjectId>,
    rewritten_parent: Option<ObjectId>,
) -> Result<bool> {
    if tree != parent_tree(repo, original_parent)? {
        return Ok(false);
    }
    let Some(parent) = rewritten_parent else {
        return Ok(true);
    };
    Ok(!is_pending(&repo.find_commit(parent)?.decode()?.into_owned()?))
}

fn marker(commit: &mut gix::objs::Commit, add: bool, original_parent: Option<ObjectId>) {
    commit
        .extra_headers
        .retain(|(name, _)| name.as_slice() != ORIGINAL_PARENT);
    if add {
        let parent = original_parent.unwrap_or_else(|| ObjectId::null(commit.tree.kind()));
        commit
            .extra_headers
            .push((ORIGINAL_PARENT.into(), parent.to_hex().to_string().into()));
    }
}

fn marked_parent(commit: &gix::objs::Commit) -> Result<Option<ObjectId>> {
    commit
        .extra_headers
        .iter()
        .find(|(name, _)| name.as_slice() == ORIGINAL_PARENT)
        .map(|(_, value)| parse_marked_parent(value.as_bstr()))
        .transpose()
        .map(Option::flatten)
}

pub(crate) fn marked_parent_ref(commit: &gix::objs::CommitRef<'_>) -> Result<Option<Option<ObjectId>>> {
    commit
        .extra_headers()
        .find("tix-rebase-parent")
        .map(parse_marked_parent)
        .transpose()
}

fn parse_marked_parent(value: &BStr) -> Result<Option<ObjectId>> {
    ObjectId::from_hex(value)
        .or_raise(|| message("pending rebase has an invalid original parent"))
        .map(|id| (!id.is_null()).then_some(id))
}

pub(super) fn has_marker(commit: &gix::objs::Commit) -> bool {
    commit
        .extra_headers
        .iter()
        .any(|(name, _)| name.as_slice() == ORIGINAL_PARENT)
}

pub(crate) fn is_pending(commit: &gix::objs::Commit) -> bool {
    has_marker(commit)
        || has_merge_replay(commit)
        || crate::patch_id::is_unavailable(commit)
        || commit
            .extra_headers
            .iter()
            .any(|(name, value)| is_signature(name) && value.is_empty())
}

pub(crate) fn has_merge_replay(commit: &gix::objs::Commit) -> bool {
    commit.extra_headers.iter().any(|(name, _)| name == merge::HEADER)
}

pub(crate) fn replay_parents(commit: &gix::objs::Commit) -> Result<Option<Vec<ObjectId>>> {
    merge::parents(commit)
}

pub(crate) fn replay_source_ref(commit: &gix::objs::CommitRef<'_>) -> Result<Option<ObjectId>> {
    if commit.extra_headers().find(merge::HEADER).is_none() {
        return Ok(None);
    }
    merge::source(commit)
}

pub(crate) fn replay_checkpoint(commit: &gix::objs::Commit) -> Result<Option<ObjectId>> {
    merge::checkpoint(commit)
}

fn parents_pending(repo: &gix::Repository, parents: &[ObjectId], frozen_parents: &HashSet<ObjectId>) -> Result<bool> {
    for parent_commit_id in parents {
        if !frozen_parents.contains(parent_commit_id)
            && is_pending(&repo.find_commit(*parent_commit_id)?.decode()?.into_owned()?)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn replay_parents_pending(
    repo: &gix::Repository,
    commit: &gix::objs::Commit,
    parents: &[ObjectId],
    frozen_parents: &HashSet<ObjectId>,
) -> Result<bool> {
    if commit.parents.len() > 1 || has_merge_replay(commit) {
        merge::parents_pending(repo, commit, parents, frozen_parents)
    } else {
        parents_pending(repo, parents, frozen_parents)
    }
}

/// Bounded execution shared by edits, review completion, and todo replay.
struct Replay<'repo> {
    repo: &'repo gix::Repository,
    committer: gix::actor::Signature,
    signing: Option<gix::objs::signature::sign::Options>,
    /// Exact boundary snapshots; rewritten pending parents still need replay.
    frozen_parents: HashSet<ObjectId>,
}

struct ReplayedTree {
    conflict: Option<(ObjectId, gix::merge::tree::IndexPlan)>,
    muted: bool,
}

impl<'repo> Replay<'repo> {
    fn new(repo: &'repo gix::Repository) -> Result<Self> {
        Ok(Self {
            repo,
            committer: repo
                .committer()
                .ok_or_raise(|| message("no Git committer is configured"))?
                .or_raise(|| message("could not resolve the Git committer"))?
                .to_owned()
                .or_raise(|| message("could not own the Git committer"))?,
            signing: repo
                .commit_signing_options_if_enabled()
                .or_raise(|| message("could not resolve commit signing configuration"))?,
            frozen_parents: HashSet::new(),
        })
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "shared replay includes source identity and staged phase resolution"
    )]
    fn tree(
        &self,
        source_commit_id: Option<ObjectId>,
        commit: &mut gix::objs::Commit,
        old_parents: &[ObjectId],
        new_parents: &[ObjectId],
        mode: Tree,
        optional: bool,
        resolution: bool,
        progress: Option<&mut Progress>,
    ) -> Result<ReplayedTree> {
        if mode == Tree::CherryPick && crate::patch_id::is_unavailable(commit) {
            gix::error::ensure!(
                optional,
                "resolve and amend the conflicting commit, or continue its rebase, before replaying it"
            );
            // An optional input's unresolved placeholder has no replayable patch.
            commit.parents = new_parents.iter().copied().collect();
            return Ok(ReplayedTree {
                conflict: None,
                muted: true,
            });
        }
        let started = progress.as_ref().map(|_| Instant::now());
        let mut replayed = ReplayedTree {
            conflict: None,
            muted: false,
        };
        let ordinary_merge = old_parents.len() > 1 || has_merge_replay(commit);
        let tree = if ordinary_merge && mode != Tree::LeaveAsIs {
            merge::rewrite(
                self.repo,
                source_commit_id.ok_or_raise(|| message("a merge replay needs its source"))?,
                commit,
                new_parents,
                mode == Tree::CherryPick,
                resolution,
                &self.frozen_parents,
            )?
        } else {
            rewritten_tree(self.repo, commit, old_parents, new_parents, mode)?
        };
        commit.tree = match tree {
            TreeRewrite::Complete(tree) => tree,
            TreeRewrite::Conflict {
                ours,
                merged,
                index_plan,
            } => {
                if optional && !ordinary_merge {
                    replayed.muted = true;
                    commit.tree
                } else {
                    replayed.conflict = Some((merged, index_plan));
                    ours
                }
            }
        };
        if replayed.conflict.is_none()
            && !replayed.muted
            && let Some((progress, started)) = progress.zip(started)
        {
            progress.cherry_picked += 1;
            progress.cherry_pick_time += started.elapsed();
        }
        commit.parents = new_parents.iter().copied().collect();
        Ok(replayed)
    }

    /// Return the resulting commit, whether it has a pending replay marker, and whether it collapsed to an input.
    #[expect(
        clippy::too_many_arguments,
        reason = "derived replay needs the operation's ref read set and final placements"
    )]
    fn auto_merge(
        &self,
        old_id: ObjectId,
        mut commit: gix::objs::Commit,
        refs: &mut auto_merge::References,
        rewritten: &HashMap<ObjectId, Option<ObjectId>>,
        planned: Option<(&[PlanRef], &[ObjectId])>,
        eager: bool,
        can_finalize: bool,
        progress: &mut Progress,
    ) -> Result<(ObjectId, bool, bool)> {
        match auto_merge::rebuild(self.repo, &mut commit, refs, rewritten, planned, eager)? {
            auto_merge::Rebuilt::Empty => return Ok((old_id, false, false)),
            auto_merge::Rebuilt::Collapse(commit_id) => return Ok((commit_id, false, true)),
            auto_merge::Rebuilt::Commit => {}
        }
        for parent in &commit.parents {
            gix::error::ensure!(
                !auto_merge::contains(self.repo, old_id, *parent)?,
                message("an AutoMerge cannot track itself or its descendants")
            );
        }
        let original = self.repo.find_commit(old_id)?.decode()?.into_owned()?;
        if commit == original && !is_pending(&commit) {
            return Ok((old_id, false, false));
        }
        let state = if eager {
            CommitState::Unmarked(Signature::RedoIfNeeded)
        } else {
            self.reparented_state(old_id, &commit, original.parents.first().copied(), can_finalize)?
        };
        let pending = matches!(state, CommitState::Pending { .. });
        Ok((
            self.write(commit, Some(old_id), state, false, progress)?,
            pending,
            false,
        ))
    }

    fn reparented_state(
        &self,
        predecessor_commit_id: ObjectId,
        commit: &gix::objs::Commit,
        original_parent: Option<ObjectId>,
        can_finalize: bool,
    ) -> Result<CommitState> {
        if can_finalize && self.unchanged_parent_content(predecessor_commit_id, commit)? {
            Ok(CommitState::Unmarked(Signature::RedoIfNeeded))
        } else {
            Ok(CommitState::Pending { original_parent })
        }
    }

    fn unchanged_parent_content(&self, predecessor_commit_id: ObjectId, commit: &gix::objs::Commit) -> Result<bool> {
        let original = self.repo.find_commit(predecessor_commit_id)?.decode()?.into_owned()?;
        if is_pending(&original) || original.tree != commit.tree || original.parents.len() != commit.parents.len() {
            return Ok(false);
        }
        for (old_parent_commit_id, new_parent_commit_id) in original.parents.iter().zip(&commit.parents) {
            let new_parent = self.repo.find_commit(*new_parent_commit_id)?.decode()?.into_owned()?;
            if is_pending(&new_parent) || self.repo.find_commit(*old_parent_commit_id)?.tree_id()? != new_parent.tree {
                return Ok(false);
            }
        }
        match (
            auto_merge::Definition::from_commit(&original)?,
            auto_merge::Definition::from_commit(commit)?,
        ) {
            (None, None) => Ok(true),
            (Some(old), Some(new)) => {
                if old.inputs.len() != new.inputs.len() {
                    return Ok(false);
                }
                for (old, new) in old.inputs.iter().zip(&new.inputs) {
                    if old.source != new.source
                        || old.muted != new.muted
                        || self.repo.find_commit(old.commit_id)?.tree_id()?
                            != self.repo.find_commit(new.commit_id)?.tree_id()?
                    {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    fn write(
        &self,
        mut commit: gix::objs::Commit,
        predecessor: Option<ObjectId>,
        state: CommitState,
        conflicted: bool,
        progress: &mut Progress,
    ) -> Result<ObjectId> {
        if let Some(predecessor) = predecessor {
            crate::change_id::inherit(self.repo, &mut commit, predecessor)?;
        }
        commit.committer = self.committer.clone();
        let final_patch = matches!(state, CommitState::Unmarked(_));
        let signature = match state {
            CommitState::Unmarked(signature) => {
                marker(&mut commit, false, None);
                if !conflicted {
                    merge::clear(&mut commit);
                }
                signature
            }
            CommitState::Pending { original_parent } => {
                let ordinary_merge = has_merge_replay(&commit);
                marker(&mut commit, !ordinary_merge, original_parent);
                Signature::InvalidateExisting
            }
        };
        let mut seen = HashSet::new();
        commit.parents.retain(|parent| seen.insert(*parent));
        if conflicted {
            crate::patch_id::mark_unavailable(&mut commit);
        } else if final_patch && !crate::patch_id::is_unavailable(&commit) {
            let has_patch_id = commit
                .extra_headers
                .iter()
                .any(|(name, _)| name == crate::patch_id::HEADER);
            let metadata_only = !has_patch_id
                && predecessor
                    .map(|commit_id| self.unchanged_parent_content(commit_id, &commit))
                    .transpose()?
                    .unwrap_or(false);
            if !metadata_only {
                crate::patch_id::refresh(self.repo, &mut commit)?;
            }
        }
        let had_signature = commit.extra_headers.iter().any(|(name, _)| is_signature(name));
        commit.extra_headers.retain(|(name, _)| !is_signature(name));
        commit = match (signature, self.signing.clone()) {
            (Signature::RedoIfNeeded, Some(options)) => {
                let started = Instant::now();
                let signed = commit
                    .sign(options)
                    .or_raise(|| message("could not sign rebased commit"))?;
                progress.signed += 1;
                progress.signing_time += started.elapsed();
                signed
            }
            (Signature::InvalidateExisting, Some(_)) if had_signature => {
                let field = gix::objs::commit::signature_field_name(commit.tree.kind());
                commit.extra_headers.push((field.into(), BString::default()));
                commit
            }
            (Signature::Remove, _) => commit,
            _ => commit,
        };
        Ok(self.repo.write_object(&commit)?.detach())
    }
}

fn is_signature(name: &BString) -> bool {
    name.as_slice() == gix::objs::commit::SIGNATURE_FIELD_NAME.as_bytes()
        || name.as_slice() == gix::objs::commit::SIGNATURE_FIELD_NAME_SHA256.as_bytes()
}

struct Transition {
    repo: gix::Repository,
    workdir: PathBuf,
    old: ObjectId,
    new: ObjectId,
}

fn worktree_transitions(
    repo: &gix::Repository,
    rewritten: &HashMap<ObjectId, Option<ObjectId>>,
    expected_refs: Option<&[PlanRef]>,
    inserted: bool,
    checkout: Option<ObjectId>,
    checkout_tree: Option<ObjectId>,
) -> Result<Vec<Transition>> {
    if inserted {
        return Ok(Vec::new());
    }
    let mut repos = vec![
        repo.main_repo()
            .or_raise(|| message("could not open the main worktree repository"))?,
    ];
    for proxy in repo
        .worktrees()
        .or_raise(|| message("could not enumerate linked worktrees"))?
    {
        if let Ok(worktree_repo) = proxy.into_repo_with_possibly_inaccessible_worktree() {
            repos.push(worktree_repo);
        }
    }
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for worktree_repo in repos {
        if !seen.insert(worktree_repo.git_dir().to_owned()) {
            continue;
        }
        let Ok(head) = worktree_repo.head().map(gix::Head::detach_repo) else {
            continue;
        };
        let Some(old) = head.id() else {
            continue;
        };
        let name = head
            .referent_name()
            .map(gix::refs::FullNameRef::as_bstr)
            .or_else(|| (worktree_repo.git_dir() == repo.git_dir()).then_some(b"HEAD".as_bstr()));
        let planned = expected_refs.and_then(|refs| refs.iter().find(|expected| Some(expected.name.as_bstr()) == name));
        let new = match checkout.filter(|_| worktree_repo.git_dir() == repo.git_dir()) {
            Some(commit_id) => Some(Some(commit_id)),
            None => match planned {
                Some(expected) if expected.destination == RefDestination::Delete => {
                    if worktree_repo.git_dir() == repo.git_dir() {
                        continue;
                    }
                    gix::error::bail!(
                        "cannot delete {} because another worktree has it checked out",
                        expected.name.shorten()
                    );
                }
                Some(expected) => Some(expected.destination.resolve(&[])?),
                None if expected_refs.is_some() => None,
                None => rewritten.get(&old).copied(),
            },
        };
        let Some(new) = new else { continue };
        if worktree_repo.workdir().is_none() && worktree_repo.is_bare() {
            continue;
        }
        let old_tree = match checkout_tree.filter(|_| worktree_repo.git_dir() == repo.git_dir()) {
            Some(tree_id) => tree_id,
            None => worktree_repo.find_commit(old)?.tree_id()?.detach(),
        };
        let new_tree = match new {
            Some(new) => repo.find_commit(new)?.tree_id()?.detach(),
            None if head.referent_name().is_some() => repo.empty_tree().id,
            None => bail!("a detached checked-out root commit cannot be removed"),
        };
        if old_tree == new_tree {
            continue;
        }
        let workdir = worktree_repo
            .workdir()
            .filter(|path| path.is_dir())
            .ok_or_raise(|| message("an affected worktree is inaccessible"))?
            .to_owned();
        out.push(Transition {
            repo: worktree_repo,
            workdir,
            old: old_tree,
            new: new_tree,
        });
    }
    Ok(out)
}

#[expect(clippy::too_many_arguments)]
fn update_refs(
    repo: &gix::Repository,
    rewritten: &HashMap<ObjectId, Option<ObjectId>>,
    unborn: bool,
    inserted: Option<ObjectId>,
    committer: &gix::actor::Signature,
    expected_refs: Option<Vec<PlanRef>>,
    resources: (&[ObjectId], &[(gix::refs::FullName, Target)]),
    stash_edits: super::stash::RewriteEdits,
    replay_resources: (&[ObjectId], &[ObjectId], Option<ObjectId>),
    session: Option<&mut session::Publication>,
) -> Result<UpdatedRefs> {
    let (pins, delete_refs) = resources;
    let mut edits = stash_edits.forward;
    let mut rollback = stash_edits.rollback;
    let mut ref_rewrites = Vec::new();
    if let Some(expected_refs) = expected_refs {
        for PlanRef {
            name, old, destination, ..
        } in expected_refs
        {
            let new = destination.resolve(&[])?;
            if delete_refs.iter().any(|(delete, _)| delete == &name) {
                continue;
            }
            if old == new {
                continue;
            }
            if let (Some(old), Some(new)) = (old, new) {
                ref_rewrites.push(RefRewrite {
                    name: name.clone(),
                    old,
                    new,
                });
            }
            edits.push(ref_edit(name.clone(), old, new));
            rollback.push(ref_edit(name, new, old));
        }
    } else if !unborn {
        for reference in repo.references()?.all()? {
            let reference = match reference {
                Ok(reference) => reference,
                Err(err) if is_missing_ref(&err) => continue,
                Err(err) => bail!("could not inspect a reference before rebasing: {err}"),
            };
            if matches!(
                reference.name().category(),
                Some(Category::Tag | Category::RemoteBranch)
            ) || crate::edit::is_internal_ref(reference.name().as_bstr())
                || super::replay_refs::is_ref(reference.name().as_bstr())
            {
                continue;
            }
            let Some(old) = reference.try_id().map(gix::Id::detach) else {
                continue;
            };
            let Some(new) = rewritten.get(&old) else { continue };
            let name = reference.name().to_owned();
            if delete_refs.iter().any(|(delete, _)| delete == &name) {
                continue;
            }
            if let Some(new) = *new {
                ref_rewrites.push(RefRewrite {
                    name: name.clone(),
                    old,
                    new,
                });
            }
            edits.push(ref_edit(name.clone(), Some(old), *new));
            rollback.push(ref_edit(name, *new, Some(old)));
        }
        if let Some(head) = repo.try_find_reference("HEAD")?
            && let Some(old) = head.try_id().map(gix::Id::detach)
            && let Some(new) = rewritten.get(&old)
        {
            let name = head.name().to_owned();
            if let Some(new) = *new {
                ref_rewrites.push(RefRewrite {
                    name: name.clone(),
                    old,
                    new,
                });
            }
            edits.push(ref_edit(name.clone(), Some(old), *new));
            rollback.push(ref_edit(name, *new, Some(old)));
        }
    }
    if unborn {
        let name = repo
            .head()?
            .referent_name()
            .ok_or_raise(|| message("an unborn HEAD must point to a branch"))?
            .to_owned();
        let new = inserted.ok_or_raise(|| message("an unborn insertion must create a commit"))?;
        edits.push(RefEdit::update_with_log(
            name.clone(),
            new,
            PreviousValue::MustNotExist,
            log_change(),
        ));
        rollback.push(RefEdit::delete(
            name,
            PreviousValue::MustExistAndMatch(Target::Object(new)),
        ));
    }
    let mut reserved = HashSet::new();
    for id in pins {
        let name = pin_name(repo, *id, &reserved)?;
        reserved.insert(name.clone());
        edits.push(RefEdit::update_with_log(
            name.clone(),
            *id,
            PreviousValue::MustNotExist,
            log_change(),
        ));
        rollback.push(RefEdit::delete(
            name,
            PreviousValue::MustExistAndMatch(Target::Object(*id)),
        ));
    }
    for (name, target) in delete_refs {
        edits.push(RefEdit::delete(
            name.clone(),
            PreviousValue::MustExistAndMatch(target.clone()),
        ));
        rollback.push(RefEdit::update_with_log(
            name.clone(),
            target.clone(),
            PreviousValue::MustNotExist,
            log_change(),
        ));
    }
    let replay_edits = super::replay_refs::prepare(
        repo,
        replay_resources.0.iter().copied(),
        replay_resources.1.iter().copied(),
        &edits,
        replay_resources.2,
    )?;
    edits.extend(replay_edits.forward);
    rollback.extend(replay_edits.rollback);
    if let Some(session) = session {
        session.reserve(repo, &mut edits, &mut rollback)?;
    }
    if edits.is_empty() {
        return Ok(UpdatedRefs::default());
    }
    // Validate recordability before changing refs, but record the actual previous values:
    // a requested creation can be a no-op when the ref already has the requested target.
    super::undo::changes_from_edits(edits.iter().cloned())?;
    let mut time = gix::date::parse::TimeBuf::default();
    let applied = repo
        .edit_references_as(edits, Some(committer.to_ref(&mut time)))
        .or_raise(|| message("could not update references after rebasing"))?;
    let changes = super::undo::changes_from_edits(applied)?;
    ref_rewrites.sort_by(|a, b| a.name.cmp(&b.name));
    ref_rewrites.dedup();
    Ok(UpdatedRefs {
        rollback,
        rewritten: ref_rewrites,
        changes,
    })
}

#[derive(Default)]
struct UpdatedRefs {
    rollback: Vec<RefEdit>,
    rewritten: Vec<RefRewrite>,
    changes: Vec<super::undo::RefChange>,
}

fn pin_name(
    repo: &gix::Repository,
    id: ObjectId,
    reserved: &HashSet<gix::refs::FullName>,
) -> Result<gix::refs::FullName> {
    let hex = id.to_hex().to_string();
    let mut len = 8.min(hex.len());
    let mut number = 2;
    loop {
        let suffix = if len <= hex.len() {
            hex[..len].to_owned()
        } else {
            let suffix = format!("{hex}{number}");
            number += 1;
            suffix
        };
        let name = gix::refs::FullName::try_from(format!(
            "{}{}",
            String::from_utf8_lossy(crate::history::PIN_PREFIX),
            suffix
        ))
        .or_raise(|| message("generated an invalid tix pin name"))?;
        if !reserved.contains(&name) && repo.try_find_reference(name.as_ref())?.is_none() {
            return Ok(name);
        }
        if len < hex.len() {
            len += 1;
        } else {
            len = hex.len() + 1;
        }
    }
}

fn ref_edit(name: gix::refs::FullName, old: Option<ObjectId>, new: Option<ObjectId>) -> RefEdit {
    match (old, new) {
        (Some(old), Some(new)) => RefEdit::update_with_log(
            name,
            new,
            PreviousValue::MustExistAndMatch(Target::Object(old)),
            log_change(),
        ),
        (Some(old), None) => RefEdit::delete(name, PreviousValue::MustExistAndMatch(Target::Object(old))),
        (None, Some(new)) => RefEdit::update_with_log(name, new, PreviousValue::MustNotExist, log_change()),
        (None, None) => unreachable!("unchanged absent refs are filtered before editing"),
    }
}

fn log_change() -> LogChange {
    LogChange {
        mode: RefLog::AndReference,
        force_create_reflog: false,
        message: BString::from("tix rebase"),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use gix::bstr::ByteSlice;

    use super::*;

    fn move_insert_plan(
        repo: &gix::Repository,
        graph: &HistoryGraph,
        source: ObjectId,
        target: ObjectId,
        target_is_read_only: bool,
    ) -> Result<Plan> {
        stack_insert_plan(repo, graph, source, source, target, target_is_read_only)
    }

    fn stack_insert_plan(
        repo: &gix::Repository,
        graph: &HistoryGraph,
        base: ObjectId,
        head: ObjectId,
        target: ObjectId,
        target_is_read_only: bool,
    ) -> Result<Plan> {
        use super::super::transplant::{Connection, Mode, Placement, Request, Selection};
        super::super::transplant::plan(
            repo,
            graph,
            &Request {
                selection: Selection {
                    root: base,
                    leaves: vec![head],
                },
                mode: Mode::Move,
                connection: Connection::Insert,
                placement: Placement::Above,
                destination: target,
            },
            target_is_read_only,
        )
    }

    #[test]
    fn reset_index_errors_keep_stderr_in_metadata() -> gix_testtools::Result {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        let repo = open(fixture.path())?;
        let index = repo.index_path().to_owned();
        let lock = index.with_extension("lock");
        std::fs::write(&lock, b"")?;
        let mut reset = IndexReset {
            workdir: fixture.path().to_owned(),
            backup: IndexBackup::capture(index)?,
            new: repo.head_id()?.detach(),
            repo,
        };
        let err = reset_index(&mut reset, None).expect_err("an existing index lock prevents reset");
        assert_eq!(
            err.downcast_any_ref::<gix::error::Message>()
                .expect("reset failures carry metadata")
                .message,
            "git reset failed",
            "the operation context does not repeat stderr"
        );
        let metadata = err.metadata_merged();
        assert_eq!(
            metadata["program"],
            Path::new(crate::git_command(fixture.path()).get_program()).into(),
            "the program remains in metadata"
        );
        assert!(
            metadata["stderr"].to_string().contains("index.lock"),
            "captured stderr explains the lock failure"
        );
        Ok(())
    }

    fn open(path: &Path) -> gix_testtools::Result<gix::Repository> {
        Ok(crate::test_repository::open_with(
            path,
            [
                "user.name=rebasing committer",
                "user.email=rebasing@example.com",
                "core.notesRef=refs/notes/review",
            ],
        )?)
    }

    #[test]
    fn refackiewed_patch_stays_visible_while_lazy_and_survives_only_the_same_delta() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        let repo = open(fixture.path())?;
        let base_commit_id = repo.rev_parse_single("HEAD~2")?.detach();
        let middle_commit_id = repo.rev_parse_single("HEAD~1")?.detach();
        let graph = super::super::loaded_graph(&repo)?;
        let approved_commit_id =
            super::super::enrich::refackiewed(&repo, Some(&graph), repo.head_id()?.detach(), Some(true), |_| {})?
                .selected;
        let approved_patch_id = crate::patch_id::for_commit(&repo, approved_commit_id)?;
        let is_approved = |commit_id| -> Result<bool> {
            Ok(
                crate::enrich::load_patch_for_commit(&repo, &mut crate::enrich::open_patch(&repo)?, commit_id)?
                    .refackiewed,
            )
        };
        assert!(is_approved(approved_commit_id)?, "the original delta is approved");
        git(
            fixture.path(),
            &["checkout", "-q", "--detach", &base_commit_id.to_string()],
        )?;

        let graph = super::super::loaded_graph(&repo)?;
        let mut base = repo.find_commit(base_commit_id)?.decode()?.into_owned()?;
        base.tree = repo.object_hash().empty_tree();
        let lazy = perform(
            &repo,
            &graph,
            Edit::Replace {
                target: base_commit_id,
                commit: base,
            },
            Signature::RedoIfNeeded,
            Tree::LeaveAsIsAndMark,
        )?
        .complete()?;
        let pending_middle_commit_id = lazy
            .map(middle_commit_id)
            .ok_or_raise(|| message("the middle remains"))?;
        let pending_tip_commit_id = lazy
            .map(approved_commit_id)
            .ok_or_raise(|| message("the approved tip remains"))?;
        assert!(
            repo.find_commit(pending_tip_commit_id)?
                .decode()?
                .extra_headers()
                .find(crate::patch_id::HEADER)
                .is_some(),
            "lazy reparenting carries the stored ID without recomputing it"
        );
        assert_eq!(
            crate::patch_id::for_commit(&repo, pending_tip_commit_id)?,
            None,
            "a carried lazy ID cannot authorize enrichment changes"
        );
        assert!(
            is_approved(pending_tip_commit_id)?,
            "the retained source patch remains approved while replay is pending"
        );
        assert_eq!(
            crate::load_patch_enrichment_state(&repo, &mut crate::enrich::open_patch(&repo)?, pending_tip_commit_id)?,
            crate::app::PatchEnrichmentState::Fresh { refackiewed: true },
            "visible-row population retains the pending source patch's approval"
        );

        let graph = super::super::loaded_graph(&repo)?;
        let replayed = perform(
            &repo,
            &graph,
            Edit::Repeat {
                base: pending_middle_commit_id,
                checkout: pending_tip_commit_id,
                stash_before_persist: None,
            },
            Signature::RedoIfNeeded,
            Tree::CherryPick,
        )?
        .complete()?;
        let replayed_commit_id = replayed
            .map(pending_tip_commit_id)
            .ok_or_raise(|| message("the tip is replayed"))?;
        assert_eq!(
            crate::patch_id::for_commit(&repo, replayed_commit_id)?,
            approved_patch_id,
            "removing an unrelated ancestor file preserves the patch ID after full replay"
        );
        assert!(
            is_approved(replayed_commit_id)?,
            "the same change and delta retain approval"
        );

        let mut edited = repo.find_commit(replayed_commit_id)?.decode()?.into_owned()?;
        let approved_tree_id = edited.tree;
        edited.tree = parent_tree(&repo, edited.parents.first().copied())?;
        let graph = super::super::loaded_graph(&repo)?;
        let edited_commit_id = perform(
            &repo,
            &graph,
            Edit::Replace {
                target: replayed_commit_id,
                commit: edited,
            },
            Signature::RedoIfNeeded,
            Tree::LeaveAsIsAndMark,
        )?
        .complete()?
        .selected
        .ok_or_raise(|| message("the content edit selects its commit"))?;
        assert!(
            !is_approved(edited_commit_id)?,
            "changing the delta requires renewed approval"
        );
        let mut restored = repo.find_commit(edited_commit_id)?.decode()?.into_owned()?;
        restored.tree = approved_tree_id;
        let graph = super::super::loaded_graph(&repo)?;
        let restored_commit_id = perform(
            &repo,
            &graph,
            Edit::Replace {
                target: edited_commit_id,
                commit: restored,
            },
            Signature::RedoIfNeeded,
            Tree::LeaveAsIsAndMark,
        )?
        .complete()?
        .selected
        .ok_or_raise(|| message("the original delta is restored"))?;
        assert!(
            is_approved(restored_commit_id)?,
            "previously approved versions remain recorded"
        );
        Ok(())
    }

    #[test]
    fn unsigned_conflict_patch_ids_stay_unavailable_until_explicit_resolution() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_conflict.sh")?;
        let repo = crate::test_repository::open_with(fixture.path(), ["core.fsync=index", "core.fsyncMethod=fsync"])?;
        let graph = super::super::loaded_graph(&repo)?;
        let approved_commit_id =
            super::super::enrich::refackiewed(&repo, Some(&graph), repo.head_id()?.detach(), Some(true), |_| {})?
                .selected;
        let base_commit_id = repo.rev_parse_single("HEAD~2")?.detach();
        let middle_commit_id = repo.rev_parse_single("HEAD~1")?.detach();
        let graph = super::super::loaded_graph(&repo)?;
        let PlanPerform::Conflict(conflict) = perform_plan(
            &repo,
            &graph,
            Plan {
                eager: Vec::new(),
                selection: None,
                base: base_commit_id,
                scope: vec![middle_commit_id, approved_commit_id],
                steps: vec![PlanStep {
                    parents: vec![PlanParent::Existing(base_commit_id)],
                    commit: PlanCommit::Pick(approved_commit_id),
                    squash: Vec::new(),
                }],
                checkout: Some(PlanCheckout {
                    target: PlanParent::Step(0),
                    reference: None,
                }),
                expected_refs: capture_refs(&repo, &[middle_commit_id, approved_commit_id], &[approved_commit_id])?,
            },
        )?
        else {
            return Err("the source delta conflicts with its new base".into());
        };
        let placeholder_commit_id = conflict.commit();
        let placeholder = conflict
            .repository()
            .find_commit(placeholder_commit_id)?
            .decode()?
            .into_owned()?;
        assert!(
            !has_marker(&placeholder),
            "the todo conflict has no original-parent marker"
        );
        assert!(
            !placeholder.extra_headers.iter().any(|(name, _)| is_signature(name)),
            "the unsigned conflict has no signature marker either"
        );
        assert!(
            crate::patch_id::is_unavailable(&placeholder),
            "conflict state is persisted explicitly"
        );
        assert_eq!(
            crate::patch_id::for_commit(conflict.repository(), placeholder_commit_id)?,
            None
        );
        let conflict = conflict.into_conflict();
        assert_eq!(
            conflict
                .prepared
                .repo
                .fsync_settings()
                .method_for(gix::config::fsync::Components::INDEX),
            Some(gix::config::tree::Core::FSYNC_METHOD.try_into_method("fsync")?),
            "the repository retained for conflict publication keeps its index write policy"
        );
        conflict.persist(CheckoutOptions::default())?;
        assert_eq!(
            crate::patch_id::for_commit(&repo, placeholder_commit_id)?,
            None,
            "accepting the conflict does not certify its placeholder tree"
        );

        std::fs::write(fixture.path().join("file"), b"base\n")?;
        git(fixture.path(), &["add", "file"])?;
        let graph = super::super::loaded_graph(&repo)?;
        let premature = perform(
            &repo,
            &graph,
            Edit::Repeat {
                base: placeholder_commit_id,
                checkout: placeholder_commit_id,
                stash_before_persist: None,
            },
            Signature::RedoIfNeeded,
            Tree::CherryPick,
        );
        assert!(
            premature.is_err(),
            "ordinary replay cannot substitute the placeholder for the resolved index"
        );
        let resolved_commit_id = super::super::head::amend_index(repo.clone(), &graph)?
            .ok_or_raise(|| message("explicitly amending the resolution finalizes even an unchanged ours tree"))?;
        assert!(
            crate::patch_id::for_commit(&repo, resolved_commit_id)?.is_some(),
            "the resolved empty delta receives a fresh ID"
        );
        assert!(!is_pending(
            &repo.find_commit(resolved_commit_id)?.decode()?.into_owned()?
        ));
        assert!(
            !crate::enrich::load_patch_for_commit(&repo, &mut crate::enrich::open_patch(&repo)?, resolved_commit_id)?
                .refackiewed,
            "the new empty delta does not inherit the old nonempty approval"
        );
        Ok(())
    }

    #[test]
    fn checkout_failure_rolls_back_the_rewrite_and_index() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        let repo = open(fixture.path())?;
        let graph = super::super::loaded_graph(&repo)?;
        let base = repo.rev_parse_single("HEAD~2")?.detach();
        let middle = repo.rev_parse_single("HEAD~1")?.detach();
        let tip = repo.head_id()?.detach();
        let index = std::fs::read(repo.index_path())?;
        std::fs::write(repo.git_dir().join("HEAD.lock"), b"checkout contention")?;
        let result = perform_plan(
            &repo,
            &graph,
            Plan {
                eager: Vec::new(),
                selection: None,
                base,
                scope: vec![middle, tip],
                steps: vec![PlanStep {
                    parents: vec![PlanParent::Existing(base)],
                    commit: PlanCommit::Pick(tip),
                    squash: Vec::new(),
                }],
                checkout: Some(PlanCheckout {
                    target: PlanParent::Step(0),
                    reference: None,
                }),
                expected_refs: capture_refs(&repo, &[middle, tip], &[tip])?,
            },
        );
        assert!(result.is_err(), "completion includes the refused checkout");
        assert_eq!(repo.head_id()?, tip, "publication is rolled back when checkout fails");
        assert_eq!(
            repo.find_reference("refs/patches/middle")?.id(),
            middle,
            "other refs are restored too"
        );
        assert_eq!(
            std::fs::read(repo.index_path())?,
            index,
            "the original index is restored exactly"
        );
        assert!(
            fixture.path().join("middle").is_file(),
            "the original worktree is restored"
        );
        assert!(
            crate::history::all_pins(&repo)?.is_empty(),
            "failed completion leaves no provisional pins"
        );
        Ok(())
    }

    fn git(path: &Path, args: &[&str]) -> gix_testtools::Result<Vec<u8>> {
        let output = gix_testtools::git_command(path).args(args).output()?;
        if output.status.success() {
            Ok(output.stdout)
        } else {
            Err(format!(
                "git {} failed: {}",
                args.join(" "),
                String::from_utf8_lossy(&output.stderr)
            )
            .into())
        }
    }

    fn set_git_note(repo: &gix::Repository, id: ObjectId, data: &[u8]) -> gix_testtools::Result {
        let mut notes = repo.notes()?;
        let reference = notes
            .default_ref()
            .expect("the test repository has a default notes ref")
            .to_owned();
        notes.replace_at_ref(reference.as_ref(), id, data)?;
        Ok(())
    }

    fn git_note(repo: &gix::Repository, id: ObjectId) -> gix_testtools::Result<Option<Vec<u8>>> {
        let notes = repo.notes()?;
        let reference = notes
            .default_ref()
            .expect("the test repository has a default notes ref")
            .to_owned();
        let mut notes = notes.with_refs([reference.as_bstr()])?;
        Ok(notes.get(id)?.first().map(|note| note.blob.data.clone()))
    }

    #[test]
    fn rewords_a_middle_commit_and_reparents_all_linear_descendants() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        let repo = open(fixture.path())?;
        let graph = super::super::loaded_graph(&repo)?;
        let middle = repo.rev_parse_single("HEAD~1")?.detach();
        let old_tip = repo.head_id()?.detach();
        let old_tip_tree = repo.find_commit(old_tip)?.tree_id()?.detach();
        let mut commit = repo.find_commit(middle)?.decode()?.into_owned()?;
        commit.message = "rewritten middle".into();

        let mut progress = Vec::new();
        let outcome = perform_with_progress(
            &repo,
            &graph,
            Edit::Replace { target: middle, commit },
            Signature::RedoIfNeeded,
            Tree::LeaveAsIs,
            None,
            |update| progress.push(update),
        )?
        .complete()?;
        let progress = progress
            .last()
            .ok_or_raise(|| message("stack-edit progress is reported"))?;
        assert_eq!(progress.total, 2, "the edited commit and its descendant are counted");
        assert_eq!(progress.processed, 2, "the completed edit reports every commit");
        assert_eq!(progress.cherry_picked, 1, "only the checked-out descendant is replayed");
        let new_middle = outcome.selected.expect("replacement selects the rewritten commit");
        let new_tip = repo.head_id()?.detach();
        assert_ne!(new_tip, old_tip, "the descendant is rewritten");
        assert!(
            outcome.ref_rewrites.iter().any(|rewrite| {
                rewrite.name == "refs/heads/main" && rewrite.old == old_tip && rewrite.new == new_tip
            }),
            "the successful branch transaction reports its old and final descendant IDs"
        );
        assert_eq!(
            repo.find_commit(new_tip)?.parent_ids().next().map(gix::Id::detach),
            Some(new_middle),
            "the descendant follows the replacement"
        );
        assert_eq!(
            repo.find_commit(new_tip)?.tree_id()?,
            old_tip_tree,
            "a reword preserves descendant trees"
        );
        for (id, predecessor) in [(new_middle, middle), (new_tip, old_tip)] {
            let commit = repo.find_commit(id)?.decode()?.into_owned()?;
            assert_eq!(commit.committer.name, b"rebasing committer".as_bstr());
            assert_eq!(commit.committer.email, b"rebasing@example.com".as_bstr());
            assert_eq!(
                commit.committer.time.seconds, 978_307_200,
                "every rewritten commit receives the operation's current committer date"
            );
            assert_eq!(
                crate::change_id::effective(
                    id,
                    commit
                        .extra_headers
                        .iter()
                        .filter_map(|(name, value)| (name == crate::change_id::HEADER).then_some(value.as_ref()))
                ),
                gix::hash::ChangeId::from(predecessor),
                "each rewritten commit retains the identity of its predecessor"
            );
        }
        insta::assert_snapshot!(
            "reworded-middle-stack",
            gix_testtools::repository::snapshot_portable(fixture.path())?.to_string()
        );
        Ok(())
    }

    #[test]
    fn an_unchanged_checkout_descendant_retains_its_commit() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        let repo = open(fixture.path())?;
        let old_middle = repo.rev_parse_single("HEAD~1")?.detach();
        let old_tip = repo.head_id()?.detach();
        let mut middle_commit = repo.find_commit(old_middle)?.decode()?.into_owned()?;
        middle_commit.committer = repo
            .committer()
            .ok_or_raise(|| message("the test repository has a committer"))?
            .or_raise(|| message("the test committer is valid"))?
            .to_owned()?;
        crate::change_id::inherit(&repo, &mut middle_commit, old_middle)?;
        let middle = repo.write_object(&middle_commit)?.detach();
        let mut tip_commit = repo.find_commit(old_tip)?.decode()?.into_owned()?;
        tip_commit.parents = [middle].into_iter().collect();
        let tip = repo.write_object(&tip_commit)?.detach();
        repo.find_reference("refs/heads/main")?
            .set_target_id(tip, "prepare an unchanged checkout descendant")?;
        repo.find_reference("refs/patches/middle")?
            .set_target_id(middle, "prepare an unchanged target")?;
        repo.find_reference("refs/patches/tip")?
            .set_target_id(tip, "prepare an unchanged checkout descendant")?;
        let graph = super::super::loaded_graph(&repo)?;
        let mut reported = Vec::new();

        let outcome = perform_reporting_rebased(
            &repo,
            &graph,
            Edit::Replace {
                target: middle,
                commit: middle_commit,
            },
            Signature::Remove,
            Tree::LeaveAsIsAndMark,
            |id| reported.push(id),
        )?
        .complete()?;

        assert_eq!(outcome.map(middle), Some(middle), "the no-op target retains its ID");
        assert_eq!(outcome.map(tip), Some(tip), "its unaffected descendant retains its ID");
        assert_eq!(repo.head_id()?, tip, "HEAD remains on the original commit");
        assert_eq!(reported, [middle], "only the explicit target enters commit writing");
        Ok(())
    }

    #[test]
    fn git_notes_follow_each_actual_rewritten_successor() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        let repo = open(fixture.path())?;
        let graph = super::super::loaded_graph(&repo)?;
        let middle = repo.rev_parse_single("HEAD~1")?.detach();
        let old_tip = repo.head_id()?.detach();
        set_git_note(&repo, middle, b"middle note")?;
        set_git_note(&repo, old_tip, b"tip note")?;
        let mut commit = repo.find_commit(middle)?.decode()?.into_owned()?;
        commit.message = "rewritten middle".into();

        let outcome = perform(
            &repo,
            &graph,
            Edit::Replace { target: middle, commit },
            Signature::RedoIfNeeded,
            Tree::LeaveAsIs,
        )?
        .complete()?;
        let new_middle = outcome
            .selected
            .ok_or_raise(|| message("the replacement is selected"))?;
        let new_tip = repo.head_id()?.detach();
        for (old, new, note) in [
            (middle, new_middle, b"middle note".as_slice()),
            (old_tip, new_tip, b"tip note".as_slice()),
        ] {
            assert_eq!(
                git_note(&repo, old)?.as_deref(),
                Some(note),
                "the predecessor retains its Git note"
            );
            assert_eq!(
                git_note(&repo, new)?.as_deref(),
                Some(note),
                "the rewritten successor receives the Git note"
            );
        }
        assert!(
            repo.try_find_reference("refs/notes/review")?.is_some(),
            "the configured default notes ref is updated"
        );
        Ok(())
    }

    #[test]
    fn rewriting_a_stashed_commit_preserves_its_stash_association() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        let repo = open(fixture.path())?;
        let graph = super::super::loaded_graph(&repo)?;
        let middle = repo.rev_parse_single("HEAD~1")?.detach();
        let saved = repo.write_blob(b"saved worktree state")?.detach();
        let old_name = super::super::stash::reference(&repo, middle)?;
        repo.reference(old_name.clone(), saved, PreviousValue::MustNotExist, "test stash")?;
        let mut commit = repo.find_commit(middle)?.decode()?.into_owned()?;
        commit.message = "rewritten middle".into();

        let outcome = perform(
            &repo,
            &graph,
            Edit::Replace { target: middle, commit },
            Signature::RedoIfNeeded,
            Tree::LeaveAsIs,
        )?
        .complete()?;
        let rewritten = outcome.map(middle).expect("the stashed commit is retained");
        let new_name = super::super::stash::reference(&repo, rewritten)?;
        assert_eq!(
            old_name, new_name,
            "the association is independent of rewritten commit hashes"
        );
        assert_eq!(
            repo.find_reference(new_name.as_ref())?.id(),
            saved,
            "the saved state follows the rewritten commit without changing its target"
        );
        Ok(())
    }

    #[test]
    fn repeat_stashes_before_publication_and_restores_after_failure() -> gix_testtools::Result {
        for refuse_publication in [false, true] {
            let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
            let path = fixture.path();
            let repo = open(path)?;
            let base_commit_id = repo.rev_parse_single("HEAD~2")?.detach();
            let middle_commit_id = repo.rev_parse_single("HEAD~1")?.detach();
            let old_tip_commit_id = repo.head_id()?.detach();
            let graph = super::super::loaded_graph(&repo)?;
            let mut middle = repo.find_commit(middle_commit_id)?.decode()?.into_owned()?;
            middle.tree = repo.find_commit(base_commit_id)?.tree_id()?.detach();
            git(path, &["checkout", "-q", "--detach", &base_commit_id.to_string()])?;
            let pending = perform(
                &repo,
                &graph,
                Edit::Replace {
                    target: middle_commit_id,
                    commit: middle,
                },
                Signature::InvalidateExisting,
                Tree::LeaveAsIsAndMark,
            )?
            .complete()?;
            let pending_tip_commit_id = pending
                .map(old_tip_commit_id)
                .ok_or_raise(|| message("the pending tip remains"))?;
            git(path, &["checkout", "-q", "main"])?;
            std::fs::write(path.join("tip"), b"staged\n")?;
            git(path, &["add", "tip"])?;
            std::fs::write(path.join("tip"), b"unstaged\n")?;
            std::fs::write(path.join("untracked"), b"untracked\n")?;
            let before = gix_testtools::repository::snapshot(path)?;
            if refuse_publication {
                std::fs::write(repo.git_dir().join("refs/patches/tip.lock"), b"publication contention")?;
            }
            let old_stash_name = super::super::stash::reference(&repo, pending_tip_commit_id)?;
            let graph = super::super::loaded_graph(&repo)?;
            let result = perform(
                &repo,
                &graph,
                Edit::Repeat {
                    base: pending_tip_commit_id,
                    checkout: pending_tip_commit_id,
                    stash_before_persist: Some(old_stash_name.clone()),
                },
                Signature::RedoIfNeeded,
                Tree::CherryPick,
            );
            if refuse_publication {
                assert!(result.is_err(), "the locked patch ref prevents publishing the replay");
                assert_eq!(
                    gix_testtools::repository::snapshot(path)?,
                    before,
                    "a failed publication restores the departure index, worktree, and references"
                );
                continue;
            }

            let outcome = result?.complete()?;
            let rewritten_tip_commit_id = outcome
                .map(pending_tip_commit_id)
                .ok_or_raise(|| message("replaying retains the pending tip"))?;
            assert_eq!(
                repo.head_id()?,
                rewritten_tip_commit_id,
                "replay updates the checked-out tip"
            );
            assert!(
                !path.join("middle").exists(),
                "replay updates the worktree to its rewritten tree"
            );
            assert!(
                git(path, &["status", "--porcelain=v1", "--untracked-files=all"])?.is_empty(),
                "stashing precedes the pending checkout's index and worktree transition"
            );
            let saved = outcome
                .departure_stash
                .ok_or_raise(|| message("the replay returns its departure stash"))?;
            assert_eq!(
                saved.name,
                super::super::stash::reference(&repo, rewritten_tip_commit_id)?,
                "the saved handle follows the rewritten departure"
            );
            assert!(
                repo.try_find_reference(old_stash_name.as_ref())?.is_some(),
                "the change retains the same saved worktree reference"
            );
            super::super::stash::apply(repo.git_dir(), false, path, saved)?;
            assert_eq!(
                git(path, &["show", ":tip"])?,
                b"staged\n",
                "the index split is preserved"
            );
            assert_eq!(
                std::fs::read(path.join("tip"))?,
                b"unstaged\n",
                "unstaged changes are retained"
            );
            assert_eq!(
                std::fs::read(path.join("untracked"))?,
                b"untracked\n",
                "untracked files are retained"
            );
        }
        Ok(())
    }

    #[test]
    fn removes_a_middle_commit_by_cherry_picking_its_descendant() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        let repo = open(fixture.path())?;
        let graph = super::super::loaded_graph(&repo)?;
        let base = repo.rev_parse_single("HEAD~2")?.detach();
        let middle = repo.rev_parse_single("HEAD~1")?.detach();
        let old_tip_tree = repo.find_commit(repo.head_id()?)?.tree_id()?.detach();
        set_git_note(&repo, middle, b"removed note")?;

        let outcome = perform(
            &repo,
            &graph,
            Edit::Remove { target: middle },
            Signature::RedoIfNeeded,
            Tree::CherryPick,
        )?
        .complete()?;
        assert_eq!(outcome.selected, Some(base), "removal selects its parent");
        assert_eq!(outcome.map(base), Some(base), "the unaffected parent retains its ID");
        let tip = repo.head_id()?.detach();
        assert_eq!(
            repo.find_commit(tip)?.parent_ids().next().map(gix::Id::detach),
            Some(base),
            "the descendant is transplanted onto the removed commit's parent"
        );
        assert_ne!(
            repo.find_commit(tip)?.tree_id()?,
            old_tip_tree,
            "the removed commit's tree contribution is absent"
        );
        assert_eq!(git_note(&repo, middle)?.as_deref(), Some(b"removed note".as_slice()));
        assert_eq!(
            git_note(&repo, tip)?,
            None,
            "a dropped commit does not donate its Git note"
        );
        Ok(())
    }

    #[test]
    fn a_marked_rebase_can_be_repeated_and_clears_its_markers() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        let repo = open(fixture.path())?;
        let graph = super::super::loaded_graph(&repo)?;
        let base = repo.rev_parse_single("HEAD~2")?.detach();
        let middle = repo.rev_parse_single("HEAD~1")?.detach();
        let old_tip = repo.head_id()?.detach();
        let mut commit = repo.find_commit(middle)?.decode()?.into_owned()?;
        commit.tree = repo.find_commit(base)?.tree_id()?.detach();
        assert!(
            gix_testtools::git_command(fixture.path())
                .args(["checkout", "-q", "--detach", &base.to_string()])
                .status()?
                .success(),
            "the pending stack is prepared away from the current checkout"
        );
        let marked = perform(
            &repo,
            &graph,
            Edit::Replace { target: middle, commit },
            Signature::InvalidateExisting,
            Tree::LeaveAsIsAndMark,
        )?
        .complete()?;
        let tip = marked
            .map(old_tip)
            .ok_or_raise(|| message("marking retains the pending tip"))?;

        let graph = super::super::loaded_graph(&repo)?;
        let repeated = perform(
            &repo,
            &graph,
            Edit::Repeat {
                base: tip,
                checkout: tip,
                stash_before_persist: None,
            },
            Signature::RedoIfNeeded,
            Tree::CherryPick,
        )?
        .complete()?;
        let repeated_tip = repeated
            .map(tip)
            .ok_or_raise(|| message("repeating retains the pending tip"))?;
        let mut id = Some(repeated_tip);
        while let Some(current) = id {
            let commit = repo.find_commit(current)?.decode()?.into_owned()?;
            assert!(!has_marker(&commit), "repeating clears every pending marker");
            id = commit.parents.first().copied();
        }
        let files = gix_testtools::git_command(fixture.path())
            .args(["ls-tree", "-r", "--name-only", &repeated_tip.to_string()])
            .output()?;
        assert!(files.status.success());
        assert_eq!(
            files.stdout, b"base\ntip\n",
            "repeat cherry-picks the descendant against its recorded original parent"
        );
        Ok(())
    }

    #[test]
    fn a_repeat_finalizes_empty_descendants_above_legacy_signed_pending_commits() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        assert!(
            gix_testtools::git_command(fixture.path())
                .args(["commit", "--allow-empty", "-q", "-m", "newer"])
                .status()?
                .success(),
            "the fixture gains a second descendant"
        );
        let repo = open(fixture.path())?;
        let graph = super::super::loaded_graph(&repo)?;
        let base = repo.rev_parse_single("HEAD~3")?.detach();
        let middle = repo.rev_parse_single("HEAD~2")?.detach();
        let old_tip = repo.rev_parse_single("HEAD~1")?.detach();
        let old_newer = repo.head_id()?.detach();
        let mut commit = repo.find_commit(middle)?.decode()?.into_owned()?;
        commit.tree = repo.find_commit(base)?.tree_id()?.detach();
        assert!(
            gix_testtools::git_command(fixture.path())
                .args(["checkout", "-q", "--detach", &base.to_string()])
                .status()?
                .success(),
            "the legacy pending stack is prepared away from the current checkout"
        );
        let marked = perform(
            &repo,
            &graph,
            Edit::Replace { target: middle, commit },
            Signature::InvalidateExisting,
            Tree::LeaveAsIsAndMark,
        )?
        .complete()?;
        let pending_tip = marked.map(old_tip).expect("the first descendant remains");
        let pending_newer = marked.map(old_newer).expect("the second descendant remains");

        let mut legacy_tip = repo.find_commit(pending_tip)?.decode()?.into_owned()?;
        legacy_tip
            .extra_headers
            .push(("gpgsig".into(), "legacy signature".into()));
        let legacy_tip = repo.write_object(&legacy_tip)?.detach();
        let mut legacy_newer = repo.find_commit(pending_newer)?.decode()?.into_owned()?;
        legacy_newer.parents = [legacy_tip].into_iter().collect();
        legacy_newer
            .extra_headers
            .push(("gpgsig".into(), "legacy signature".into()));
        let legacy_newer = repo.write_object(&legacy_newer)?.detach();
        repo.find_reference("refs/heads/main")?
            .set_target_id(legacy_newer, "test legacy pending commits")?;
        drop(repo);

        assert!(
            gix_testtools::git_command(fixture.path())
                .args(["checkout", "-q", "main"])
                .status()?
                .success(),
            "the legacy pending stack becomes the current checkout"
        );
        assert!(
            gix_testtools::git_command(fixture.path())
                .args(["commit", "--allow-empty", "-q", "-m", "ordinary descendant"])
                .status()?
                .success(),
            "an ordinary commit can be created above pending history"
        );
        let repo = open(fixture.path())?;
        let ordinary = repo.head_id()?.detach();
        let graph = super::super::loaded_graph(&repo)?;
        let outcome = perform(
            &repo,
            &graph,
            Edit::Repeat {
                base: legacy_tip,
                checkout: legacy_tip,
                stash_before_persist: None,
            },
            Signature::RedoIfNeeded,
            Tree::CherryPick,
        )?
        .complete()?;
        let selected = outcome
            .map(legacy_tip)
            .expect("the selected pending commit is retained");
        assert!(!has_marker(&repo.find_commit(selected)?.decode()?.into_owned()?));
        let mut parent = selected;
        for id in [legacy_newer, ordinary].into_iter().map(|id| {
            outcome
                .map(id)
                .expect("every descendant is retained while repeating the rebase")
        }) {
            let commit = repo.find_commit(id)?.decode()?.into_owned()?;
            assert!(!is_pending(&commit), "empty descendants of a final parent are final");
            assert_eq!(commit.parents.first().copied(), Some(parent));
            assert!(
                commit
                    .extra_headers
                    .iter()
                    .all(|(name, _)| name != "gpgsig" && name != "gpgsig-sha256"),
                "final unsigned descendants discard stale signatures"
            );
            parent = id;
        }
        Ok(())
    }

    #[test]
    fn authoritative_replacements_do_not_record_an_original_parent() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        let repo = open(fixture.path())?;
        let graph = super::super::loaded_graph(&repo)?;
        let root = repo.rev_parse_single("HEAD~2")?.detach();
        let commit = repo.find_commit(root)?.decode()?.into_owned()?;
        let marked = perform(
            &repo,
            &graph,
            Edit::Replace { target: root, commit },
            Signature::InvalidateExisting,
            Tree::LeaveAsIsAndMark,
        )?
        .complete()?
        .selected
        .expect("the replacement selects its rewritten root");
        let commit = repo.find_commit(marked)?.decode()?.into_owned()?;
        assert!(
            !has_marker(&commit),
            "the replacement tree and unchanged parent need no later cherry-pick"
        );
        Ok(())
    }

    #[test]
    fn empty_descendants_of_a_finalized_parent_are_not_left_pending() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        let repo = open(fixture.path())?;
        let base = repo.rev_parse_single("HEAD~2")?.detach();
        let middle = repo.rev_parse_single("HEAD~1")?.detach();
        let tip = repo.head_id()?.detach();
        drop(repo);
        git(fixture.path(), &["checkout", "-q", "--detach", &base.to_string()])?;

        let repo = open(fixture.path())?;
        let mut empty = repo.find_commit(tip)?.decode()?.into_owned()?;
        empty.tree = repo.find_commit(middle)?.tree_id()?.detach();
        let empty = repo.write_object(&empty)?.detach();
        repo.find_reference("refs/heads/main")?
            .set_target_id(empty, "prepare an empty descendant")?;
        drop(repo);
        let linked_root = gix_testtools::tempfile::tempdir()?;
        let linked = linked_root.path().join("linked");
        assert!(
            gix_testtools::git_command(fixture.path())
                .args(["worktree", "add", "-q"])
                .arg(&linked)
                .arg("main")
                .status()?
                .success(),
            "the empty descendant is checked out in a linked worktree"
        );

        let repo = open(fixture.path())?;
        let graph = super::super::loaded_graph(&repo)?;
        let mut spilled = repo.find_commit(middle)?.decode()?.into_owned()?;
        spilled.tree = repo.find_commit(base)?.tree_id()?.detach();

        let outcome = perform(
            &repo,
            &graph,
            Edit::Replace {
                target: middle,
                commit: spilled,
            },
            Signature::InvalidateExisting,
            Tree::LeaveAsIsAndMark,
        )?
        .complete()?;
        let middle = outcome
            .map(middle)
            .ok_or_raise(|| message("the spilled commit is retained"))?;
        let empty = outcome
            .map(empty)
            .ok_or_raise(|| message("the empty descendant is retained"))?;
        let middle = repo.find_commit(middle)?.decode()?.into_owned()?;
        let empty = repo.find_commit(empty)?.decode()?.into_owned()?;

        assert!(!is_pending(&middle), "the edited commit is final");
        assert!(!is_pending(&empty), "its empty descendant is final too");
        assert_eq!(
            empty.tree, middle.tree,
            "the empty descendant follows its final parent tree"
        );
        assert_eq!(
            git(&linked, &["status", "--short"])?,
            b"?? middle\n",
            "the linked index follows the finalized commit while spilled bytes stay in its worktree"
        );
        Ok(())
    }

    #[test]
    fn rewrites_every_fork_without_flattening_it() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        let repo = open(fixture.path())?;
        let middle = repo.rev_parse_single("HEAD~1")?.detach();
        let tree = repo.find_commit(middle)?.tree_id()?.detach();
        let tree_hex = tree.to_string();
        let middle_hex = middle.to_string();
        let side = gix_testtools::git_command(fixture.path())
            .args([
                "-c",
                "commit.gpgSign=false",
                "commit-tree",
                &tree_hex,
                "-p",
                &middle_hex,
                "-m",
                "side",
            ])
            .env("GIT_AUTHOR_DATE", "2000-01-04T00:00:00 +0000")
            .env("GIT_COMMITTER_DATE", "2000-01-04T00:00:00 +0000")
            .output()?;
        assert!(side.status.success(), "the side commit fixture is created");
        let side = ObjectId::from_hex(side.stdout.trim())?;
        assert!(
            gix_testtools::git_command(fixture.path())
                .args(["update-ref", "refs/heads/side", &side.to_string()])
                .status()?
                .success(),
            "the side tip is made visible to history loading"
        );
        let graph = super::super::loaded_graph(&repo)?;
        let mut commit = repo.find_commit(middle)?.decode()?.into_owned()?;
        commit.message = "fork point".into();
        let rewritten_middle = perform(
            &repo,
            &graph,
            Edit::Replace { target: middle, commit },
            Signature::RedoIfNeeded,
            Tree::LeaveAsIs,
        )?
        .complete()?
        .selected
        .expect("the fork point is rewritten");

        let main = repo.head_id()?.detach();
        let side = repo.find_reference("refs/heads/side")?.id().detach();
        assert_ne!(main, side, "the two descendant lines remain distinct");
        for (name, tip) in [("main", main), ("side", side)] {
            assert_eq!(
                repo.find_commit(tip)?.parent_ids().next().map(gix::Id::detach),
                Some(rewritten_middle),
                "the {name} fork follows the rewritten fork point"
            );
        }
        Ok(())
    }

    #[test]
    fn a_lazy_edit_eagerly_detects_checkout_conflicts_without_observable_changes() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_conflict.sh")?;
        let repo = open(fixture.path())?;
        let graph = super::super::loaded_graph(&repo)?;
        let middle = repo.rev_parse_single("HEAD~1")?.detach();
        let before = gix_testtools::repository::snapshot(fixture.path())?;
        let objects_before = gix_testtools::git_command(fixture.path())
            .args(["count-objects", "-v"])
            .output()?
            .stdout;

        let Perform::Conflict(conflict) = perform(
            &repo,
            &graph,
            Edit::Remove { target: middle },
            Signature::RedoIfNeeded,
            Tree::LeaveAsIsAndMark,
        )?
        else {
            return Err("the unresolved cherry-pick should suspend the complete rebase".into());
        };
        drop(conflict);
        assert_eq!(
            gix_testtools::repository::snapshot(fixture.path())?,
            before,
            "refs, index, and worktree remain unchanged"
        );
        assert_eq!(
            gix_testtools::git_command(fixture.path())
                .args(["count-objects", "-v"])
                .output()?
                .stdout,
            objects_before,
            "failed in-memory rebases write no objects"
        );
        Ok(())
    }

    #[test]
    fn conflicting_enriched_edits_are_atomic_and_report_one_ref_transaction() -> gix_testtools::Result {
        let headers = crate::enrich::Headers {
            todo: true,
            message: Some("conflict note".into()),
        };
        let prepare = |repo: &gix::Repository| -> gix_testtools::Result<(HistoryGraph, ObjectId, gix::objs::Commit)> {
            let graph = super::super::loaded_graph(repo)?;
            let middle = repo.rev_parse_single("HEAD~1")?.detach();
            let base = repo.rev_parse_single("HEAD~2")?.detach();
            let mut commit = repo.find_commit(middle)?.decode()?.into_owned()?;
            commit.tree = repo.find_commit(base)?.tree_id()?.detach();
            commit.message = "rewritten middle".into();
            Ok((graph, middle, commit))
        };

        let cancelled = gix_testtools::scripted_fixture_writable("rebase_conflict.sh")?;
        let repo = open(cancelled.path())?;
        let (graph, middle, commit) = prepare(&repo)?;
        let before = gix_testtools::repository::snapshot(cancelled.path())?;
        let (Perform::Conflict(conflict), enrichment) = perform_with_enrichment(
            &repo,
            &graph,
            Edit::Replace { target: middle, commit },
            Signature::RedoIfNeeded,
            Tree::LeaveAsIsAndMark,
            &headers,
        )?
        else {
            return Err("the enriched edit should suspend on its checkout conflict".into());
        };
        assert!(enrichment.is_some(), "the enrichment is prepared in memory");
        drop(conflict);
        assert_eq!(
            gix_testtools::repository::snapshot(cancelled.path())?,
            before,
            "cancelling leaks neither history nor enrichment refs"
        );

        let accepted = gix_testtools::scripted_fixture_writable("rebase_conflict.sh")?;
        let repo = open(accepted.path())?;
        let (graph, middle, commit) = prepare(&repo)?;
        let (Perform::Conflict(conflict), _) = perform_with_enrichment(
            &repo,
            &graph,
            Edit::Replace { target: middle, commit },
            Signature::RedoIfNeeded,
            Tree::LeaveAsIsAndMark,
            &headers,
        )?
        else {
            return Err("the enriched edit should suspend on its checkout conflict".into());
        };
        let persisted = conflict.persist(CheckoutOptions::default())?;
        assert!(
            persisted
                .ref_changes
                .iter()
                .any(|change| change.name.as_bstr() == crate::enrich::REF_NAME.as_bytes()),
            "accepted conflict records the enrichment in the same undo change set"
        );
        assert!(
            persisted
                .ref_changes
                .iter()
                .any(|change| change.name == "refs/heads/main"),
            "the same change set also contains the rewritten branch"
        );
        Ok(())
    }

    #[test]
    fn an_edit_cannot_leave_the_checkout_on_pending_ancestry() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        let repo = open(fixture.path())?;
        let old_tip = repo.head_id()?.detach();
        let middle = repo.rev_parse_single("HEAD~1")?.detach();
        let base = repo.rev_parse_single("HEAD~2")?.detach();

        let mut pending = repo.find_commit(middle)?.decode()?.into_owned()?;
        pending
            .extra_headers
            .push((ORIGINAL_PARENT.into(), base.to_string().into()));
        let pending = repo.write_object(&pending)?.detach();
        let mut tip = repo.find_commit(old_tip)?.decode()?.into_owned()?;
        tip.parents = [pending].into_iter().collect();
        let tip = repo.write_object(&tip)?.detach();
        repo.find_reference("refs/heads/main")?
            .set_target_id(tip, "prepare pending checkout ancestry")?;
        let before = gix_testtools::repository::snapshot(fixture.path())?;
        let graph = super::super::loaded_graph(&repo)?;

        let err = match perform(
            &repo,
            &graph,
            Edit::Remove { target: tip },
            Signature::RedoIfNeeded,
            Tree::LeaveAsIsAndMark,
        ) {
            Ok(_) => return Err("removing HEAD must not expose its pending parent".into()),
            Err(err) => err,
        };
        assert!(err.to_string().contains("time-travel to HEAD"), "{err:#}");
        assert_eq!(gix_testtools::repository::snapshot(fixture.path())?, before);
        Ok(())
    }

    #[test]
    fn an_inferred_checkout_plan_rejects_pending_ancestry_in_its_scope() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        let repo = open(fixture.path())?;
        let old_tip = repo.head_id()?.detach();
        let middle = repo.rev_parse_single("HEAD~1")?.detach();
        let base = repo.rev_parse_single("HEAD~2")?.detach();

        let mut pending = repo.find_commit(middle)?.decode()?.into_owned()?;
        pending
            .extra_headers
            .push((ORIGINAL_PARENT.into(), base.to_string().into()));
        let pending = repo.write_object(&pending)?.detach();
        let mut tip = repo.find_commit(old_tip)?.decode()?.into_owned()?;
        tip.parents = [pending].into_iter().collect();
        let tip = repo.write_object(&tip)?.detach();
        repo.find_reference("refs/heads/main")?
            .set_target_id(tip, "prepare pending checkout ancestry")?;
        let graph = super::super::loaded_graph(&repo)?;
        let before = gix_testtools::repository::snapshot(fixture.path())?;

        let err = match perform_plan(
            &repo,
            &graph,
            Plan {
                eager: Vec::new(),
                selection: None,
                base,
                scope: vec![pending, tip],
                steps: vec![
                    PlanStep {
                        parents: vec![PlanParent::Existing(base)],
                        commit: PlanCommit::Pick(pending),
                        squash: Vec::new(),
                    },
                    PlanStep {
                        parents: vec![PlanParent::Step(0)],
                        commit: PlanCommit::Pick(tip),
                        squash: Vec::new(),
                    },
                ],
                checkout: None,
                expected_refs: capture_refs(&repo, &[pending, tip], &[tip])?,
            },
        ) {
            Ok(_) => return Err("an inferred checkout must reject pending ancestry in its plan scope".into()),
            Err(err) => err,
        };
        assert!(err.to_string().contains("time-travel to HEAD"), "{err:#}");
        assert_eq!(
            gix_testtools::repository::snapshot(fixture.path())?,
            before,
            "pending-plan rejection leaves the repository unchanged"
        );
        Ok(())
    }

    #[test]
    fn a_conflicting_todo_aborts_at_the_original_commit_without_observable_changes() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_conflict.sh")?;
        let repo = open(fixture.path())?;
        let graph = super::super::loaded_graph(&repo)?;
        let base = repo.rev_parse_single("HEAD~2")?.detach();
        let middle = repo.rev_parse_single("HEAD~1")?.detach();
        let tip = repo.head_id()?.detach();
        let before = gix_testtools::repository::snapshot(fixture.path())?;
        let objects_before = gix_testtools::git_command(fixture.path())
            .args(["count-objects", "-v"])
            .output()?
            .stdout;

        let PlanPerform::Conflict(conflict) = perform_plan(
            &repo,
            &graph,
            Plan {
                eager: Vec::new(),
                selection: None,
                base,
                scope: vec![middle, tip],
                steps: vec![PlanStep {
                    parents: vec![PlanParent::Existing(base)],
                    commit: PlanCommit::Pick(tip),
                    squash: Vec::new(),
                }],
                checkout: Some(PlanCheckout {
                    target: PlanParent::Step(0),
                    reference: None,
                }),
                expected_refs: capture_refs(&repo, &[middle, tip], &[tip])?,
            },
        )?
        else {
            return Err("the conflicting todo should abort before persistence".into());
        };
        assert_eq!(conflict.original(), tip, "the diagnostic identifies the source delta");
        assert_eq!(
            gix_testtools::repository::snapshot(fixture.path())?,
            before,
            "refs, index, checkout, and worktree remain unchanged"
        );
        assert_eq!(
            gix_testtools::git_command(fixture.path())
                .args(["count-objects", "-v"])
                .output()?
                .stdout,
            objects_before,
            "the discarded object-memory transaction writes no objects"
        );
        Ok(())
    }

    #[test]
    fn a_conflicting_squash_plan_produces_a_materializable_continuation() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_conflict.sh")?;
        std::fs::write(fixture.path().join("file"), b"source\n")?;
        assert!(
            gix_testtools::git_command(fixture.path())
                .args(["commit", "-qam", "source"])
                .status()?
                .success()
        );
        let repo = open(fixture.path())?;
        let graph = super::super::loaded_graph(&repo)?;
        let target = repo.rev_parse_single("HEAD~2")?.detach();
        let source = repo.head_id()?.detach();
        let before = gix_testtools::repository::snapshot(fixture.path())?;

        let PlanPerform::Conflict(conflict) = perform_plan(&repo, &graph, squash_plan(&repo, &graph, source, target)?)?
        else {
            return Err("the non-adjacent squash should suspend on its conflicting source delta".into());
        };
        assert_eq!(conflict.original(), source);
        assert!(
            conflict
                .continuation_plan()
                .steps
                .iter()
                .any(|step| matches!(step.commit, PlanCommit::Resolved(_))),
            "the ordinary todo continuation can resume the squash"
        );
        drop(conflict);
        assert_eq!(
            gix_testtools::repository::snapshot(fixture.path())?,
            before,
            "an unmaterialized squash conflict leaves the repository unchanged"
        );
        Ok(())
    }

    #[test]
    fn fixup_conflicts_continue_replacements_once_and_release_consumed_review_resources() -> gix_testtools::Result {
        for conflict_in_target in [true, false] {
            let fixture = gix_testtools::scripted_fixture_writable("rebase_conflict.sh")?;
            let repo = crate::test_repository::open_with(fixture.path(), ["core.sharedRepository=0640"])?;
            let base_commit_id = repo.rev_parse_single("HEAD~2")?.detach();
            let middle_commit_id = repo.rev_parse_single("HEAD~1")?.detach();
            let tip_commit_id = repo.head_id()?.detach();
            let target_commit_id = if conflict_in_target {
                tip_commit_id
            } else {
                middle_commit_id
            };
            // An empty replacement follows the conflicting target, or its delta skips the
            // intermediate tip and conflicts while being folded into the middle commit.
            let mut source = repo
                .find_commit(if conflict_in_target {
                    tip_commit_id
                } else {
                    base_commit_id
                })?
                .decode()?
                .into_owned()?;
            source.parents = [tip_commit_id].into_iter().collect();
            source.message = "amend! target\n\nreplacement message\n".into();
            source
                .extra_headers
                .push(("tix-rebase".into(), "onto refs/worktree/tix/review/1".into()));
            let source_commit_id = repo.write_object(&source)?.detach();
            let mut trailing = source.clone();
            trailing.parents = [source_commit_id].into_iter().collect();
            trailing.message = "fixup! target\n\nignored trailing message\n".into();
            trailing
                .extra_headers
                .retain(|(name, _)| name.as_slice() != b"tix-rebase");
            let trailing_commit_id = repo.write_object(&trailing)?.detach();
            repo.reference(
                "refs/worktree/tix/review/1",
                tip_commit_id,
                PreviousValue::MustNotExist,
                "review resource",
            )?;
            repo.reference(
                "refs/worktree/tix/review/stashes/1",
                tip_commit_id,
                PreviousValue::MustNotExist,
                "review stash",
            )?;
            repo.reference(
                "refs/heads/main",
                trailing_commit_id,
                PreviousValue::ExistingMustMatch(Target::Object(tip_commit_id)),
                "prepare fixup history",
            )?;
            git(fixture.path(), &["reset", "--hard", "HEAD"])?;
            let scope = vec![middle_commit_id, tip_commit_id, source_commit_id, trailing_commit_id];
            let graph = HistoryGraph::for_commits(&repo, &scope)?;
            let before = gix_testtools::repository::snapshot(fixture.path())?;
            let PlanPerform::Conflict(conflict) = perform_plan(
                &repo,
                &graph,
                Plan {
                    eager: Vec::new(),
                    selection: None,
                    base: base_commit_id,
                    expected_refs: capture_refs(&repo, &scope, &[trailing_commit_id])?,
                    scope,
                    steps: vec![PlanStep {
                        parents: vec![PlanParent::Existing(base_commit_id)],
                        commit: PlanCommit::Pick(target_commit_id),
                        squash: vec![
                            PlanFold {
                                commit_id: source_commit_id,
                                message: FoldMessage::Replace,
                            },
                            PlanFold {
                                commit_id: trailing_commit_id,
                                message: FoldMessage::Discard,
                            },
                        ],
                    }],
                    checkout: Some(PlanCheckout {
                        target: PlanParent::Step(0),
                        reference: Some("refs/heads/main".try_into()?),
                    }),
                },
            )?
            else {
                return Err("the incompatible same-line change must conflict".into());
            };
            assert_eq!(
                conflict.original(),
                if conflict_in_target {
                    target_commit_id
                } else {
                    source_commit_id
                },
                "the conflict identifies the delta being applied"
            );
            assert_eq!(
                gix_testtools::repository::snapshot(fixture.path())?,
                before,
                "preparing a fixup conflict leaves the repository unchanged"
            );
            let continuation = conflict.continuation_plan();
            let remaining_modes: Vec<_> = continuation.steps[0].squash.iter().map(|fold| fold.message).collect();
            assert_eq!(
                remaining_modes,
                if conflict_in_target {
                    vec![FoldMessage::Replace, FoldMessage::Discard]
                } else {
                    vec![FoldMessage::Discard]
                },
                "the conflicting fold's message is already in the partial result"
            );
            conflict.into_conflict().persist(CheckoutOptions::default())?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;

                assert_eq!(
                    std::fs::metadata(repo.index_path())?.permissions().mode() & 0o777,
                    0o640,
                    "materializing a fixup conflict applies the repository's sharing policy to the unmerged index"
                );
            }
            assert_eq!(
                repo.try_find_reference("refs/worktree/tix/review/1")?.is_some(),
                conflict_in_target,
                "review resources remain only until their source has been consumed"
            );
            std::fs::write(fixture.path().join("file"), b"resolved\n")?;
            git(fixture.path(), &["add", "file"])?;
            if !conflict_in_target {
                git(
                    fixture.path(),
                    &["commit", "--amend", "-qm", "manual resolution message"],
                )?;
            }
            let graph = HistoryGraph::for_commits(&repo, &continuation.scope)?;
            perform_plan(&repo, &graph, continuation)?.complete()?;
            let combined = repo.head_commit()?.decode()?.into_owned()?;
            assert_eq!(
                combined.message.as_slice(),
                if conflict_in_target {
                    b"replacement message\n".as_slice()
                } else {
                    b"manual resolution message\n".as_slice()
                },
                "resuming applies pending replacements but never repeats a consumed replacement"
            );
            assert_eq!(
                std::fs::read(fixture.path().join("file"))?,
                b"resolved\n",
                "the resolved tree survives remaining empty folds"
            );
            for name in ["refs/worktree/tix/review/1", "refs/worktree/tix/review/stashes/1"] {
                assert!(
                    repo.try_find_reference(name)?.is_none(),
                    "consumed review resource {name} is removed"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn a_todo_rebase_eagerly_replays_only_the_checkout_ancestry_and_keeps_the_branch_at_the_leaf()
    -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        let repo = open(fixture.path())?;
        let graph = super::super::loaded_graph(&repo)?;
        let base = repo.rev_parse_single("HEAD~2")?.detach();
        let middle = repo.rev_parse_single("HEAD~1")?.detach();
        let tip = repo.head_id()?.detach();
        let old_middle_tree = repo.find_commit(middle)?.tree_id()?.detach();
        let expected_refs = capture_refs(&repo, &[middle, tip], &[tip])?;

        let mut progress = Vec::new();
        let outcome = perform_plan_with_progress(
            &repo,
            &graph,
            Plan {
                eager: Vec::new(),
                selection: None,
                base,
                scope: vec![middle, tip],
                steps: vec![
                    PlanStep {
                        parents: vec![PlanParent::Existing(base)],
                        commit: PlanCommit::Pick(tip),
                        squash: Vec::new(),
                    },
                    PlanStep {
                        parents: vec![PlanParent::Step(0)],
                        commit: PlanCommit::Pick(middle),
                        squash: Vec::new(),
                    },
                    PlanStep {
                        parents: vec![PlanParent::Step(1)],
                        commit: PlanCommit::Empty("checkpoint".into()),
                        squash: Vec::new(),
                    },
                ],
                checkout: Some(PlanCheckout {
                    target: PlanParent::Step(0),
                    reference: None,
                }),
                expected_refs,
            },
            CheckoutOptions::default(),
            |update| progress.push(update),
        )?
        .complete()?;
        let progress = progress.last().ok_or_raise(|| message("rebase progress is reported"))?;
        assert_eq!(progress.total, 3, "every todo command contributes to the total");
        assert_eq!(progress.processed, 3, "eager, lazy, and empty commands are processed");
        assert_eq!(progress.cherry_picked, 1, "only the checkout ancestry is eager");
        assert_eq!(progress.signed, 0, "signing is counted only when configured");
        assert!(
            progress.cherry_pick_time > Duration::ZERO,
            "cherry-pick time accumulates"
        );
        let new_tip = outcome.map(tip).ok_or_raise(|| message("the picked tip is retained"))?;
        let new_middle = outcome
            .map(middle)
            .ok_or_raise(|| message("the picked middle is retained"))?;
        assert_eq!(
            outcome.selected,
            Some(new_tip),
            "the checkout still follows its picked commit"
        );
        let tip_commit = repo.find_commit(new_tip)?.decode()?.into_owned()?;
        assert!(!has_marker(&tip_commit), "the checkout ancestry is eagerly replayed");
        assert_eq!(tip_commit.parents.first().copied(), Some(base));
        let middle_commit = repo.find_commit(new_middle)?.decode()?.into_owned()?;
        assert!(
            has_marker(&middle_commit),
            "history outside the checkout ancestry stays lazy"
        );
        assert_eq!(
            middle_commit.tree, old_middle_tree,
            "a lazy rewrite keeps its original tree"
        );
        assert_eq!(middle_commit.parents.first().copied(), Some(new_tip));

        let empty_id = repo.find_reference("refs/heads/main")?.id().detach();
        let empty = repo.find_commit(empty_id)?.decode()?.into_owned()?;
        assert_eq!(
            empty.message, b"checkpoint",
            "the complete empty-commit title becomes its message"
        );
        assert!(has_marker(&empty), "an empty commit outside @ remains lazy");
        assert_eq!(empty.parents.first().copied(), Some(new_middle));
        assert_eq!(
            empty.tree, middle_commit.tree,
            "the empty commit reuses its parent tree"
        );
        assert!(
            repo.head()?.is_detached(),
            "moving @ below the branch tip detaches HEAD"
        );
        assert_eq!(repo.head_id()?, new_tip, "HEAD follows the checkout marker");
        assert_eq!(
            repo.find_reference("refs/heads/main")?.id(),
            empty_id,
            "the branch remains at the resulting leaf"
        );
        let pins = crate::history::all_pins(&repo)?;
        assert_eq!(pins.len(), 1, "the detached view retains the branch through a pin");
        assert_eq!(
            pins[0].target.try_name().expect("the pin is symbolic"),
            "refs/heads/main",
            "the visibility pin follows the branch symbolically"
        );
        Ok(())
    }

    #[test]
    fn a_pending_checkout_rewrites_only_from_the_first_pending_commit() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        let repo = open(fixture.path())?;
        let base = repo.rev_parse_single("HEAD~2")?.detach();
        let clean = repo.rev_parse_single("HEAD~1")?.detach();
        let old_tip = repo.head_id()?.detach();

        let mut checkout = repo.find_commit(old_tip)?.decode()?.into_owned()?;
        checkout.extra_headers.retain(|(name, _)| !is_signature(name));
        checkout.extra_headers.push((
            gix::objs::commit::signature_field_name(checkout.tree.kind()).into(),
            BString::default(),
        ));
        let checkout = repo.write_object(&checkout)?.detach();

        let mut descendant = repo.find_commit(checkout)?.decode()?.into_owned()?;
        descendant.parents = [checkout].into_iter().collect();
        descendant.message = "pending descendant".into();
        descendant
            .extra_headers
            .push((ORIGINAL_PARENT.into(), checkout.to_hex().to_string().into()));
        let descendant = repo.write_object(&descendant)?.detach();
        repo.reference(
            "refs/heads/main",
            descendant,
            PreviousValue::MustExistAndMatch(Target::Object(old_tip)),
            "test pending tip",
        )?;

        let graph = super::super::loaded_graph(&repo)?;
        let mut progress = Vec::new();
        let outcome = perform_plan_with_progress(
            &repo,
            &graph,
            Plan {
                eager: Vec::new(),
                selection: None,
                base,
                scope: vec![clean, checkout, descendant],
                steps: vec![
                    PlanStep {
                        parents: vec![PlanParent::Existing(base)],
                        commit: PlanCommit::Pick(clean),
                        squash: Vec::new(),
                    },
                    PlanStep {
                        parents: vec![PlanParent::Step(0)],
                        commit: PlanCommit::Pick(checkout),
                        squash: Vec::new(),
                    },
                    PlanStep {
                        parents: vec![PlanParent::Step(1)],
                        commit: PlanCommit::Pick(descendant),
                        squash: Vec::new(),
                    },
                ],
                checkout: Some(PlanCheckout {
                    target: PlanParent::Step(1),
                    reference: None,
                }),
                expected_refs: capture_refs(&repo, &[clean, checkout, descendant], &[descendant])?,
            },
            CheckoutOptions::default(),
            |update| progress.push(update),
        )?
        .complete()?;

        assert_eq!(
            outcome.map(clean),
            Some(clean),
            "the clean prefix retains its commit ID"
        );
        let rewritten_checkout = outcome
            .map(checkout)
            .ok_or_raise(|| message("the pending checkout is retained"))?;
        assert_ne!(rewritten_checkout, checkout, "the empty signature is materialized");
        assert_eq!(outcome.selected, Some(rewritten_checkout));
        assert!(
            !is_pending(&repo.find_commit(rewritten_checkout)?.decode()?.into_owned()?),
            "the selected commit is no longer pending"
        );
        let rewritten_descendant = outcome
            .map(descendant)
            .ok_or_raise(|| message("the descendant is retained"))?;
        let descendant = repo.find_commit(rewritten_descendant)?.decode()?.into_owned()?;
        assert!(
            !is_pending(&descendant),
            "an empty descendant of the finalized checkout is final too"
        );
        assert_eq!(descendant.parents.as_slice(), [rewritten_checkout]);
        assert_eq!(
            repo.find_reference("refs/heads/main")?.id(),
            rewritten_descendant,
            "the branch follows the finalized empty tip"
        );
        let progress = progress.last().ok_or_raise(|| message("rebase progress is reported"))?;
        assert_eq!(progress.processed, 3);
        assert_eq!(
            progress.cherry_picked, 1,
            "only the pending checkout is replayed eagerly"
        );
        Ok(())
    }

    #[test]
    fn a_todo_squash_materializes_one_commit_and_maps_every_source_to_it() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        let repo = open(fixture.path())?;
        let graph = super::super::loaded_graph(&repo)?;
        let base = repo.rev_parse_single("HEAD~2")?.detach();
        let middle = repo.rev_parse_single("HEAD~1")?.detach();
        let tip = repo.head_id()?.detach();
        let tip_tree = repo.find_commit(tip)?.tree_id()?.detach();
        set_git_note(&repo, middle, b"middle note")?;
        set_git_note(&repo, tip, b"tip note")?;

        let mut progress = Vec::new();
        let outcome = perform_plan_with_progress(
            &repo,
            &graph,
            Plan {
                eager: Vec::new(),
                selection: None,
                base,
                scope: vec![middle, tip],
                steps: vec![PlanStep {
                    parents: vec![PlanParent::Existing(base)],
                    commit: PlanCommit::Pick(middle),
                    squash: vec![tip.into()],
                }],
                checkout: None,
                expected_refs: capture_refs(&repo, &[middle, tip], &[tip])?,
            },
            CheckoutOptions::default(),
            |update| progress.push(update),
        )?
        .complete()?;
        let progress = progress.last().ok_or_raise(|| message("squash progress is reported"))?;
        assert_eq!(progress.total, 2, "both squash source commits contribute to the total");
        assert_eq!(progress.processed, 2);
        assert_eq!(progress.cherry_picked, 2, "both source trees are replayed eagerly");
        assert_eq!(progress.signed, 0, "the fixture has no signer configured");
        let combined = outcome
            .map(middle)
            .ok_or_raise(|| message("the first commit is retained"))?;
        assert_eq!(outcome.map(tip), Some(combined), "both source IDs map to one commit");
        let commit = repo.find_commit(combined)?.decode()?.into_owned()?;
        assert_eq!(commit.parents.as_slice(), [base]);
        assert_eq!(commit.tree, tip_tree, "all source tree changes are present");
        assert_eq!(commit.author.name, b"author".as_bstr());
        assert_eq!(commit.committer.name, b"rebasing committer".as_bstr());
        assert_eq!(
            crate::change_id::effective(combined, commit.extra_headers().find_all(crate::change_id::HEADER)),
            gix::hash::ChangeId::from(middle),
            "the primary picked commit supplies the squash identity"
        );
        assert!(!has_marker(&commit), "squash is eager even without a checkout marker");
        assert_eq!(
            commit.message,
            format!("middle\n\n# {} tip\n\ntip\n", tip.to_hex_with_len(7)).as_bytes(),
            "the source title permanently identifies the appended full message"
        );
        assert_eq!(repo.head_id()?, combined, "the branch follows the combined tip");
        assert_eq!(
            repo.find_reference("refs/patches/middle")?.id(),
            combined,
            "a ref on the first source follows the combined commit"
        );
        assert_eq!(
            git_note(&repo, combined)?.as_deref(),
            Some(b"middle note\n\ntip note".as_slice()),
            "squashed Git notes concatenate in source order"
        );
        Ok(())
    }

    #[test]
    fn fixup_replay_retains_the_target_identity_and_combines_notes() -> gix_testtools::Result {
        for (mode, replacement) in [
            (FoldMessage::Discard, b"replacement message\n".as_slice()),
            (FoldMessage::Replace, b"replacement message\n".as_slice()),
            (FoldMessage::Replace, b"".as_slice()),
            (FoldMessage::Replace, b"replacement\xff\n".as_slice()),
        ] {
            let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
            let repo = open(fixture.path())?;
            let base_commit_id = repo.rev_parse_single("HEAD~2")?.detach();
            let target_commit_id = repo.rev_parse_single("HEAD~1")?.detach();
            let old_tip_commit_id = repo.head_id()?.detach();
            let target = repo.find_commit(target_commit_id)?.decode()?.into_owned()?;
            let mut source = repo.find_commit(old_tip_commit_id)?.decode()?.into_owned()?;
            source.message = b"amend! middle\n\n".as_slice().into();
            source.message.extend_from_slice(replacement);
            source.author.name = "Other".into();
            source.author.email = "other@example.com".into();
            let source_commit_id = repo.write_object(&source)?.detach();
            repo.reference(
                "refs/heads/main",
                source_commit_id,
                PreviousValue::ExistingMustMatch(Target::Object(old_tip_commit_id)),
                "prepare fixup source",
            )?;
            let scope = vec![target_commit_id, source_commit_id];
            let graph = HistoryGraph::for_commits(&repo, &scope)?;
            set_git_note(&repo, target_commit_id, b"target note")?;
            set_git_note(&repo, source_commit_id, b"source note")?;
            let outcome = perform_plan(
                &repo,
                &graph,
                Plan {
                    eager: Vec::new(),
                    selection: None,
                    base: base_commit_id,
                    expected_refs: capture_refs(&repo, &scope, &[source_commit_id])?,
                    scope,
                    steps: vec![PlanStep {
                        parents: vec![PlanParent::Existing(base_commit_id)],
                        commit: PlanCommit::Pick(target_commit_id),
                        squash: vec![PlanFold {
                            commit_id: source_commit_id,
                            message: mode,
                        }],
                    }],
                    checkout: None,
                },
            )?
            .complete()?;
            let combined_commit_id = outcome
                .map(target_commit_id)
                .ok_or_raise(|| message("the target remains"))?;
            let combined = repo.find_commit(combined_commit_id)?.decode()?.into_owned()?;
            assert_eq!(
                outcome.map(source_commit_id),
                Some(combined_commit_id),
                "both IDs map to the folded result"
            );
            assert_eq!(combined.tree, source.tree, "the fixup's changes are retained");
            assert_eq!(
                combined.parents.as_slice(),
                [base_commit_id],
                "the fixup creates no separate commit"
            );
            assert_eq!(
                combined.author, target.author,
                "the target's author and timestamp are retained"
            );
            assert_eq!(combined.committer.name, b"rebasing committer".as_bstr());
            assert_eq!(
                crate::change_id::for_commit(&repo, combined_commit_id)?,
                crate::change_id::for_commit(&repo, target_commit_id)?,
                "the target's change identity is retained"
            );
            assert_eq!(
                combined.message.as_slice(),
                if mode == FoldMessage::Discard {
                    target.message.as_slice()
                } else {
                    replacement
                },
                "fixups discard source authorship and select the requested message"
            );
            assert_eq!(
                git_note(&repo, combined_commit_id)?.as_deref(),
                Some(b"target note\n\nsource note".as_slice()),
                "fixup notes retain the same source order as squash notes"
            );
            assert_eq!(
                repo.head_id()?,
                combined_commit_id,
                "the branch follows the folded result"
            );
        }
        Ok(())
    }

    #[test]
    fn squash_plan_moves_a_non_adjacent_source_into_its_target() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        std::fs::write(fixture.path().join("upper"), b"upper\n")?;
        assert!(
            gix_testtools::git_command(fixture.path())
                .args(["add", "upper"])
                .status()?
                .success(),
            "the extra source file is staged"
        );
        assert!(
            gix_testtools::git_command(fixture.path())
                .args(["commit", "-q", "-m", "upper"])
                .status()?
                .success(),
            "the non-adjacent squash source is committed"
        );
        assert!(
            gix_testtools::git_command(fixture.path())
                .args(["checkout", "-q", "-b", "side", "HEAD~2"])
                .status()?
                .success(),
            "a sibling branch starts at the squash target"
        );
        std::fs::write(fixture.path().join("side"), b"side\n")?;
        assert!(
            gix_testtools::git_command(fixture.path())
                .args(["add", "side"])
                .status()?
                .success()
        );
        assert!(
            gix_testtools::git_command(fixture.path())
                .args(["commit", "-q", "-m", "side"])
                .status()?
                .success()
        );
        assert!(
            gix_testtools::git_command(fixture.path())
                .args(["checkout", "-q", "main"])
                .status()?
                .success()
        );
        let repo = open(fixture.path())?;
        let graph = super::super::loaded_graph(&repo)?;
        let target = repo.rev_parse_single("HEAD~2")?.detach();
        let intermediate = repo.rev_parse_single("HEAD~1")?.detach();
        let source = repo.head_id()?.detach();
        let side = repo.rev_parse_single("side")?.detach();

        let plan = squash_plan(&repo, &graph, source, target)?;
        assert_eq!(plan.steps.len(), 3, "the source becomes part of the target step");
        let step_for = |id| {
            plan.steps
                .iter()
                .position(|step| step.commit == PlanCommit::Pick(id))
                .expect("the retained commit has a plan step")
        };
        let target_step = step_for(target);
        let intermediate_step = step_for(intermediate);
        let side_step = step_for(side);
        assert_eq!(plan.steps[target_step].squash, [source.into()]);
        assert_eq!(
            plan.steps[intermediate_step].parents,
            vec![PlanParent::Step(target_step)]
        );
        assert_eq!(plan.steps[side_step].parents, vec![PlanParent::Step(target_step)]);
        assert_eq!(
            plan.checkout.as_ref().map(|checkout| checkout.target),
            Some(PlanParent::Step(intermediate_step)),
            "the attached tip follows the reordered stack"
        );

        let outcome = perform_plan(&repo, &graph, plan)?.complete()?;
        let combined = outcome
            .map(target)
            .ok_or_raise(|| message("the squash target is retained"))?;
        assert_eq!(
            outcome.map(source),
            Some(combined),
            "the source maps to the combined commit"
        );
        let rewritten_intermediate = outcome
            .map(intermediate)
            .ok_or_raise(|| message("the intermediate commit is retained"))?;
        assert_eq!(
            repo.find_commit(rewritten_intermediate)?
                .parent_ids()
                .next()
                .map(gix::Id::detach),
            Some(combined),
            "the intermediate commit remains above the combined result"
        );
        assert_eq!(
            repo.head_id()?,
            rewritten_intermediate,
            "the attached branch remains at the final reordered tip"
        );
        let rewritten_side = outcome
            .map(side)
            .ok_or_raise(|| message("the sibling branch is retained"))?;
        assert_eq!(
            repo.find_commit(rewritten_side)?
                .parent_ids()
                .next()
                .map(gix::Id::detach),
            Some(combined),
            "a sibling fork remains attached to the rewritten target"
        );
        assert_eq!(repo.find_reference("refs/heads/side")?.id(), rewritten_side);
        Ok(())
    }

    #[test]
    fn stack_insert_moves_the_linear_range_and_reconnects_side_children() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        git(fixture.path(), &["checkout", "-q", "-b", "fork", "HEAD~1"])?;
        std::fs::write(fixture.path().join("fork"), b"fork\n")?;
        git(fixture.path(), &["add", "fork"])?;
        git(fixture.path(), &["commit", "-q", "-m", "fork"])?;
        git(fixture.path(), &["checkout", "-q", "-b", "destination", "main~2"])?;
        std::fs::write(fixture.path().join("destination"), b"destination\n")?;
        git(fixture.path(), &["add", "destination"])?;
        git(fixture.path(), &["commit", "-q", "-m", "destination"])?;
        std::fs::write(fixture.path().join("destination-child"), b"destination child\n")?;
        git(fixture.path(), &["add", "destination-child"])?;
        git(fixture.path(), &["commit", "-q", "-m", "destination child"])?;
        git(fixture.path(), &["checkout", "-q", "main"])?;

        let repo = open(fixture.path())?;
        let graph = super::super::loaded_graph(&repo)?;
        let old_parent = repo.rev_parse_single("main~2")?.detach();
        let base = repo.rev_parse_single("main~1")?.detach();
        let head = repo.head_id()?.detach();
        let fork = repo.rev_parse_single("fork")?.detach();
        let target = repo.rev_parse_single("destination~1")?.detach();
        let target_child = repo.rev_parse_single("destination")?.detach();

        let outcome = perform_plan(
            &repo,
            &graph,
            stack_insert_plan(&repo, &graph, base, head, target, false)?,
        )?
        .complete()?;
        let moved_base = outcome
            .map(base)
            .ok_or_raise(|| message("the stack base is retained"))?;
        let moved_head = outcome.map(head).ok_or_raise(|| message("HEAD is retained"))?;
        let rewritten_fork = outcome
            .map(fork)
            .ok_or_raise(|| message("the side child is retained"))?;
        let rewritten_target_child = outcome
            .map(target_child)
            .ok_or_raise(|| message("the target child is retained"))?;
        let parent = |id| -> gix_testtools::Result<Option<ObjectId>> {
            Ok(repo.find_commit(id)?.parent_ids().next().map(gix::Id::detach))
        };
        assert_eq!(
            parent(moved_base)?,
            Some(target),
            "the stack is inserted above the target"
        );
        assert_eq!(
            parent(moved_head)?,
            Some(moved_base),
            "the stack keeps its internal ancestry"
        );
        assert_eq!(
            parent(rewritten_fork)?,
            Some(old_parent),
            "a non-stack child reconnects to its moved parent's original parent"
        );
        assert_eq!(
            parent(rewritten_target_child)?,
            Some(moved_head),
            "the target's former child follows the moved stack"
        );
        assert_eq!(repo.head_id()?, moved_head, "checkout follows rewritten HEAD");
        for (name, expected) in [
            ("refs/patches/middle", moved_base),
            ("refs/patches/tip", moved_head),
            ("refs/heads/fork", rewritten_fork),
            ("refs/heads/destination", rewritten_target_child),
        ] {
            assert_eq!(
                repo.find_reference(name)?.id(),
                expected,
                "{name} follows its corresponding rewrite"
            );
        }
        Ok(())
    }

    #[test]
    fn stack_insert_onto_read_only_target_leaves_its_descendants_and_refs_untouched() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        git(fixture.path(), &["checkout", "-q", "-b", "destination", "main~2"])?;
        std::fs::write(fixture.path().join("destination"), b"destination\n")?;
        git(fixture.path(), &["add", "destination"])?;
        git(fixture.path(), &["commit", "-q", "-m", "destination"])?;
        let target = open(fixture.path())?.head_id()?.detach();
        git(fixture.path(), &["branch", "hidden", &target.to_string()])?;
        std::fs::write(fixture.path().join("destination-child"), b"destination child\n")?;
        git(fixture.path(), &["add", "destination-child"])?;
        git(fixture.path(), &["commit", "-q", "-m", "destination child"])?;
        let target_child = open(fixture.path())?.head_id()?.detach();
        git(fixture.path(), &["checkout", "-q", "main"])?;

        let repo = open(fixture.path())?;
        let graph = super::super::loaded_graph(&repo)?;
        let base = repo.rev_parse_single("main~1")?.detach();
        let head = repo.head_id()?.detach();
        let outcome = perform_plan(
            &repo,
            &graph,
            stack_insert_plan(&repo, &graph, base, head, target, true)?,
        )?
        .complete()?;
        let moved_base = outcome
            .map(base)
            .ok_or_raise(|| message("the moved base is retained"))?;
        let moved_head = outcome
            .map(head)
            .ok_or_raise(|| message("the moved HEAD is retained"))?;

        assert_eq!(
            repo.find_commit(moved_base)?.parent_ids().next().map(gix::Id::detach),
            Some(target),
            "the moved stack becomes another child of the hidden target"
        );
        assert_eq!(
            repo.find_commit(moved_head)?.parent_ids().next().map(gix::Id::detach),
            Some(moved_base)
        );
        assert_eq!(repo.find_reference("refs/heads/main")?.id(), moved_head);
        assert_eq!(repo.find_reference("refs/heads/hidden")?.id(), target);
        assert_eq!(
            repo.find_reference("refs/heads/destination")?.id(),
            target_child,
            "the target descendant branch is not rewritten"
        );
        assert_eq!(outcome.map(target_child), Some(target_child));
        Ok(())
    }

    #[test]
    fn stack_insert_rejects_invalid_ranges_and_cuts_around_excluded_descendants() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        git(fixture.path(), &["checkout", "-q", "-b", "cycle-target"])?;
        std::fs::write(fixture.path().join("cycle-target"), b"cycle target\n")?;
        git(fixture.path(), &["add", "cycle-target"])?;
        git(fixture.path(), &["commit", "-q", "-m", "cycle target"])?;
        git(fixture.path(), &["checkout", "-q", "main"])?;

        let repo = open(fixture.path())?;
        let graph = super::super::loaded_graph(&repo)?;
        let root = repo.rev_parse_single("main~2")?.detach();
        let base = repo.rev_parse_single("main~1")?.detach();
        let head = repo.head_id()?.detach();
        let target = repo.rev_parse_single("cycle-target")?.detach();
        let err = stack_insert_plan(&repo, &graph, target, head, root, false)
            .expect_err("the selected base must be in HEAD's ancestry");
        assert!(
            err.to_string().contains("eligible path from the source root"),
            "{err:#}"
        );
        let err = stack_insert_plan(&repo, &graph, base, head, base, false)
            .expect_err("the insertion target cannot be part of the stack");
        assert!(err.to_string().contains("must differ"), "{err:#}");
        let plan = stack_insert_plan(&repo, &graph, base, head, target, false)?;
        let err = stack_insert_plan(&repo, &graph, base, head, target, true)
            .expect_err("a read-only target cannot retain ancestry through the moved stack");
        assert!(err.to_string().contains("read-only"), "{err:#}");
        let outcome = perform_plan(&repo, &graph, plan)?.complete()?;
        let moved_base = outcome.map(base).ok_or_raise(|| message("the moved base survives"))?;
        let target = outcome
            .map(target)
            .ok_or_raise(|| message("the excluded target survives"))?;
        assert_eq!(
            repo.find_commit(target)?.parent_ids().next().map(gix::Id::detach),
            Some(root),
            "the excluded descendant bypasses every moved ancestor"
        );
        assert_eq!(
            repo.find_commit(moved_base)?.parent_ids().next().map(gix::Id::detach),
            Some(target)
        );
        Ok(())
    }

    #[test]
    fn copy_insert_preserves_the_source_and_inserts_above_target_children() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        let repo = open(fixture.path())?;
        let source = repo.head_id()?.detach();
        drop(repo);

        git(fixture.path(), &["checkout", "-q", "--orphan", "destination"])?;
        git(fixture.path(), &["rm", "-q", "-r", "-f", "."])?;
        std::fs::write(fixture.path().join("destination"), b"destination\n")?;
        git(fixture.path(), &["add", "destination"])?;
        git(fixture.path(), &["commit", "-q", "-m", "destination"])?;
        let target = open(fixture.path())?.head_id()?.detach();
        std::fs::write(fixture.path().join("destination-child"), b"child\n")?;
        git(fixture.path(), &["add", "destination-child"])?;
        git(fixture.path(), &["commit", "-q", "-m", "destination child"])?;
        let target_child = open(fixture.path())?.head_id()?.detach();
        git(fixture.path(), &["checkout", "-q", "main"])?;

        let repo = open(fixture.path())?;
        set_git_note(&repo, source, b"source note")?;
        let graph = super::super::loaded_graph(&repo)?;
        let outcome =
            perform_plan(&repo, &graph, copy_insert_plan(&repo, &graph, source, target, false)?)?.complete()?;
        let rewritten_child = outcome
            .map(target_child)
            .ok_or_raise(|| message("the target child is retained"))?;
        let copied = repo
            .find_commit(rewritten_child)?
            .parent_ids()
            .next()
            .map(gix::Id::detach)
            .ok_or_raise(|| message("the rewritten target child has a parent"))?;

        assert_eq!(
            repo.find_commit(copied)?.parent_ids().next().map(gix::Id::detach),
            Some(target)
        );
        assert_eq!(outcome.selected, Some(copied), "copy-insert selects the new copy");
        assert!(
            repo.head()?.is_detached(),
            "copy-insert detaches instead of moving the source branch"
        );
        assert_eq!(outcome.map(source), Some(source), "copying does not rewrite the source");
        assert_eq!(repo.head_id()?, copied, "copy-insert checks out the new copy");
        assert_eq!(repo.find_reference("refs/heads/main")?.id(), source);
        assert_eq!(repo.find_reference("refs/heads/destination")?.id(), rewritten_child);
        assert_eq!(git_note(&repo, source)?.as_deref(), Some(b"source note".as_slice()));
        assert_eq!(git_note(&repo, copied)?.as_deref(), Some(b"source note".as_slice()));
        drop(repo);

        let repo = open(fixture.path())?;
        assert!(
            repo.head()?.is_detached(),
            "the destination copy becomes the detached checkout"
        );
        assert_eq!(repo.head_id()?, copied);
        assert_eq!(repo.find_reference("refs/heads/main")?.id(), source);
        let pins = crate::history::all_pins(&repo)?;
        assert_eq!(pins.len(), 1, "the source branch stays visible through a HEAD pin");
        assert_eq!(
            pins[0].target.try_name().expect("the pin is symbolic"),
            "refs/heads/main"
        );
        Ok(())
    }

    #[test]
    fn copy_insert_keeps_the_source_occurrence_above_its_current_parent() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        let repo = open(fixture.path())?;
        let graph = super::super::loaded_graph(&repo)?;
        let target = repo.rev_parse_single("HEAD~1")?.detach();
        let source = repo.head_id()?.detach();

        let outcome =
            perform_plan(&repo, &graph, copy_insert_plan(&repo, &graph, source, target, false)?)?.complete()?;
        let copied = outcome
            .selected
            .ok_or_raise(|| message("copy-insert selects the inserted occurrence"))?;
        let retained_source = outcome
            .map(source)
            .ok_or_raise(|| message("the source occurrence is retained"))?;
        assert_ne!(copied, retained_source, "copy and source remain separate occurrences");
        assert_eq!(
            repo.find_commit(copied)?.parent_ids().next().map(gix::Id::detach),
            Some(target)
        );
        assert_eq!(
            repo.find_reference("refs/heads/main")?.id(),
            retained_source,
            "the source branch follows the ordinary source rewrite"
        );
        assert_eq!(
            repo.find_commit(retained_source)?
                .parent_ids()
                .next()
                .map(gix::Id::detach),
            Some(copied),
            "copying at the current parent creates two consecutive occurrences"
        );
        Ok(())
    }

    #[test]
    fn copy_insert_onto_read_only_head_leaves_its_existing_history_untouched() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        let repo = open(fixture.path())?;
        let target = repo.rev_parse_single("HEAD~2")?.detach();
        drop(repo);

        git(fixture.path(), &["checkout", "-q", "-b", "side", &target.to_string()])?;
        std::fs::write(fixture.path().join("side"), b"side\n")?;
        git(fixture.path(), &["add", "side"])?;
        git(fixture.path(), &["commit", "-q", "-m", "side"])?;
        let side = open(fixture.path())?.head_id()?.detach();
        git(fixture.path(), &["checkout", "-q", "main"])?;
        git(fixture.path(), &["merge", "-q", "--no-ff", "side", "-m", "merge side"])?;
        std::fs::write(fixture.path().join("source"), b"source\n")?;
        git(fixture.path(), &["add", "source"])?;
        git(fixture.path(), &["commit", "-q", "-m", "source"])?;
        let source = open(fixture.path())?.head_id()?.detach();
        git(fixture.path(), &["branch", "hidden", &target.to_string()])?;
        git(
            fixture.path(),
            &["update-ref", "refs/remotes/origin/empty", &target.to_string()],
        )?;
        git(fixture.path(), &["checkout", "-q", "-b", "empty", &target.to_string()])?;

        let repo = open(fixture.path())?;
        let graph = super::super::loaded_explicit_view_graph(
            &repo,
            &["HEAD".into(), source.to_string().into()],
            &["hidden".into()],
        )?;
        let outcome =
            perform_plan(&repo, &graph, copy_insert_plan(&repo, &graph, source, target, true)?)?.complete()?;
        let copied = outcome
            .selected
            .ok_or_raise(|| message("copy-insert selects the new copy"))?;

        assert_eq!(repo.find_reference("refs/heads/empty")?.id(), copied);
        for name in ["refs/heads/hidden", "refs/remotes/origin/empty"] {
            assert_eq!(
                repo.find_reference(name)?.id(),
                target,
                "{name} stays at the hidden base"
            );
        }
        assert_eq!(repo.find_reference("refs/heads/main")?.id(), source);
        assert_eq!(repo.find_reference("refs/heads/side")?.id(), side);
        assert_eq!(outcome.map(source), Some(source), "the source history is not rewritten");
        assert_eq!(
            repo.find_commit(copied)?.parent_ids().next().map(gix::Id::detach),
            Some(target),
            "the copy becomes another child of the hidden base"
        );
        assert_eq!(
            repo.head()?.referent_name().map(gix::refs::FullNameRef::as_bstr),
            Some(b"refs/heads/empty".as_bstr()),
            "HEAD stays attached to the branch advanced by the paste"
        );
        Ok(())
    }

    #[test]
    fn copy_insert_makes_an_ordinary_copy_of_a_review_source() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        let repo = open(fixture.path())?;
        let target = repo.rev_parse_single("HEAD~2")?.detach();
        let old_source = repo.head_id()?.detach();
        let mut source = repo.find_commit(old_source)?.decode()?.into_owned()?;
        source
            .extra_headers
            .push(("tix-rebase".into(), "onto refs/worktree/tix/review/1".into()));
        source
            .extra_headers
            .push(("tix-review-return-to".into(), "refs/worktree/tix/pins/review/1".into()));
        let source = repo.write_object(&source)?.detach();
        repo.reference(
            "refs/heads/main",
            source,
            PreviousValue::ExistingMustMatch(Target::Object(old_source)),
            "prepare review source",
        )?;
        let graph = super::super::loaded_graph(&repo)?;

        let outcome =
            perform_plan(&repo, &graph, copy_insert_plan(&repo, &graph, source, target, false)?)?.complete()?;
        let copied = outcome
            .selected
            .ok_or_raise(|| message("copy-insert selects the ordinary copy"))?;
        let retained = outcome
            .map(source)
            .ok_or_raise(|| message("copy-insert retains the review source"))?;
        let copied = repo.find_commit(copied)?.decode()?.into_owned()?;
        assert!(
            !super::super::review::is_review(&copied),
            "the copy does not duplicate review identity"
        );
        assert!(
            super::super::review::return_to(&copied)?.is_none(),
            "the copy does not own the review return path"
        );
        let retained = repo.find_commit(retained)?.decode()?.into_owned()?;
        assert!(
            super::super::review::is_review(&retained),
            "the source remains the active review"
        );
        assert!(
            super::super::review::return_to(&retained)?.is_some(),
            "the source keeps the review return path"
        );
        Ok(())
    }

    #[test]
    fn a_conflicting_copy_insert_produces_a_materializable_continuation() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_conflict.sh")?;
        let repo = open(fixture.path())?;
        let graph = super::super::loaded_graph(&repo)?;
        let target = repo.rev_parse_single("HEAD~2")?.detach();
        let source = repo.head_id()?.detach();
        let before = gix_testtools::repository::snapshot(fixture.path())?;

        let PlanPerform::Conflict(conflict) =
            perform_plan(&repo, &graph, copy_insert_plan(&repo, &graph, source, target, false)?)?
        else {
            return Err("copying the tip delta onto the root should conflict".into());
        };
        assert_eq!(conflict.original(), source);
        assert!(
            conflict
                .continuation_plan()
                .steps
                .iter()
                .any(|step| matches!(step.commit, PlanCommit::Resolved(_))),
            "the ordinary todo continuation can resume copy-insert"
        );
        drop(conflict);
        assert_eq!(
            gix_testtools::repository::snapshot(fixture.path())?,
            before,
            "an unmaterialized copy conflict leaves the repository unchanged"
        );
        Ok(())
    }

    #[test]
    fn move_insert_places_head_before_every_target_child_and_keeps_its_refs() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        git(fixture.path(), &["checkout", "-q", "-b", "side", "HEAD~2"])?;
        std::fs::write(fixture.path().join("side"), b"side\n")?;
        git(fixture.path(), &["add", "side"])?;
        git(fixture.path(), &["commit", "-q", "-m", "side"])?;
        git(fixture.path(), &["checkout", "-q", "main"])?;

        let repo = open(fixture.path())?;
        let graph = super::super::loaded_graph(&repo)?;
        let target = repo.rev_parse_single("main~2")?.detach();
        let middle = repo.rev_parse_single("main~1")?.detach();
        let source = repo.head_id()?.detach();
        let side = repo.rev_parse_single("side")?.detach();
        set_git_note(&repo, source, b"source note")?;

        let outcome =
            perform_plan(&repo, &graph, move_insert_plan(&repo, &graph, source, target, false)?)?.complete()?;
        let moved = outcome.map(source).ok_or_raise(|| message("HEAD is retained"))?;
        let rewritten_middle = outcome
            .map(middle)
            .ok_or_raise(|| message("the old source ancestry is retained"))?;
        let rewritten_side = outcome
            .map(side)
            .ok_or_raise(|| message("the target's side child is retained"))?;
        assert_eq!(
            repo.find_commit(moved)?.parent_ids().next().map(gix::Id::detach),
            Some(target),
            "HEAD is inserted directly above the target"
        );
        for (name, id) in [("middle", rewritten_middle), ("side", rewritten_side)] {
            assert_eq!(
                repo.find_commit(id)?.parent_ids().next().map(gix::Id::detach),
                Some(moved),
                "the target's {name} child follows moved HEAD"
            );
        }
        assert_eq!(repo.head_id()?, moved, "the attached branch follows HEAD itself");
        assert_eq!(repo.find_reference("refs/heads/side")?.id(), rewritten_side);
        assert_eq!(git_note(&repo, moved)?.as_deref(), Some(b"source note".as_slice()));
        Ok(())
    }

    #[test]
    fn move_insert_can_cross_a_descendant_or_unrelated_history() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        let repo = open(fixture.path())?;
        let middle = repo.rev_parse_single("main~1")?.detach();
        let tip = repo.head_id()?.detach();
        drop(repo);
        git(fixture.path(), &["checkout", "-q", "--detach", &middle.to_string()])?;

        let repo = open(fixture.path())?;
        let graph = super::super::loaded_graph(&repo)?;
        let base = repo.rev_parse_single("main~2")?.detach();
        let outcome = perform_plan(&repo, &graph, move_insert_plan(&repo, &graph, middle, tip, false)?)?.complete()?;
        let moved = outcome
            .map(middle)
            .ok_or_raise(|| message("detached HEAD is retained"))?;
        let rewritten_tip = outcome
            .map(tip)
            .ok_or_raise(|| message("the descendant target is retained"))?;
        assert_eq!(
            repo.find_commit(rewritten_tip)?
                .parent_ids()
                .next()
                .map(gix::Id::detach),
            Some(base),
            "the target reconnects around HEAD's old position"
        );
        assert_eq!(
            repo.find_commit(moved)?.parent_ids().next().map(gix::Id::detach),
            Some(rewritten_tip),
            "HEAD is reinserted above its former descendant"
        );
        let repo = open(fixture.path())?;
        assert!(repo.head()?.is_detached(), "a detached checkout remains detached");
        assert_eq!(repo.head_id()?, moved);
        drop(repo);

        git(fixture.path(), &["checkout", "-q", "main"])?;
        git(fixture.path(), &["checkout", "-q", "--orphan", "other"])?;
        git(fixture.path(), &["rm", "-q", "-r", "-f", "."])?;
        std::fs::write(fixture.path().join("other"), b"other\n")?;
        git(fixture.path(), &["add", "other"])?;
        git(fixture.path(), &["commit", "-q", "-m", "other"])?;
        let target = open(fixture.path())?.head_id()?.detach();
        git(fixture.path(), &["checkout", "-q", "main"])?;
        let repo = open(fixture.path())?;
        let source = repo.head_id()?.detach();
        let graph = super::super::loaded_graph(&repo)?;
        let outcome =
            perform_plan(&repo, &graph, move_insert_plan(&repo, &graph, source, target, false)?)?.complete()?;
        let moved = outcome
            .map(source)
            .ok_or_raise(|| message("HEAD is retained across histories"))?;
        assert_eq!(
            repo.find_commit(moved)?.parent_ids().next().map(gix::Id::detach),
            Some(target),
            "an unrelated target becomes HEAD's parent"
        );
        assert_eq!(repo.head_id()?, moved);
        Ok(())
    }

    #[test]
    fn a_conflicting_move_insert_produces_a_materializable_continuation() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_conflict.sh")?;
        let repo = open(fixture.path())?;
        let graph = super::super::loaded_graph(&repo)?;
        let target = repo.rev_parse_single("HEAD~2")?.detach();
        let source = repo.head_id()?.detach();
        let before = gix_testtools::repository::snapshot(fixture.path())?;

        let PlanPerform::Conflict(conflict) =
            perform_plan(&repo, &graph, move_insert_plan(&repo, &graph, source, target, false)?)?
        else {
            return Err("moving the tip delta onto the root should conflict".into());
        };
        assert_eq!(conflict.original(), source);
        assert!(
            conflict
                .continuation_plan()
                .steps
                .iter()
                .any(|step| matches!(step.commit, PlanCommit::Resolved(_))),
            "the ordinary todo continuation can resume the move"
        );
        drop(conflict);
        assert_eq!(
            gix_testtools::repository::snapshot(fixture.path())?,
            before,
            "an unmaterialized move conflict leaves the repository unchanged"
        );
        Ok(())
    }

    #[test]
    fn move_insert_rejects_a_root_head() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        let repo = open(fixture.path())?;
        let root = repo.rev_parse_single("main~2")?.detach();
        let target = repo.head_id()?.detach();
        drop(repo);
        git(fixture.path(), &["checkout", "-q", "--detach", &root.to_string()])?;
        let repo = open(fixture.path())?;
        let graph = super::super::loaded_graph(&repo)?;
        let err = move_insert_plan(&repo, &graph, root, target, false)
            .expect_err("root HEAD cannot be removed from its old position");
        assert!(err.to_string().contains("must have a parent"), "{err:#}");
        Ok(())
    }

    #[test]
    fn a_squash_group_reports_one_configured_signature() -> gix_testtools::Result {
        if !gix_testtools::signature::program_available("ssh-keygen") {
            return Ok(());
        }
        let (_key_home, key) = gix_testtools::signature::ssh_private_key()?;
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        let repo = crate::test_repository::open_with(
            fixture.path(),
            [
                "user.name=rebasing committer".to_owned(),
                "user.email=rebasing@example.com".to_owned(),
                "gitoxide.commit.committerDate=2001-01-01T00:00:00 +0000".to_owned(),
                "commit.gpgSign=true".to_owned(),
                "gpg.format=ssh".to_owned(),
                format!("user.signingKey={}", key.display()),
                format!(
                    "gpg.ssh.allowedSignersFile={}",
                    gix_testtools::signature::fixture("ssh-allowed-signers").display()
                ),
            ],
        )?;
        let graph = super::super::loaded_graph(&repo)?;
        let base = repo.rev_parse_single("HEAD~2")?.detach();
        let middle = repo.rev_parse_single("HEAD~1")?.detach();
        let tip = repo.head_id()?.detach();
        let mut updates = Vec::new();

        let outcome = perform_plan_with_progress(
            &repo,
            &graph,
            Plan {
                eager: Vec::new(),
                selection: None,
                base,
                scope: vec![middle, tip],
                steps: vec![PlanStep {
                    parents: vec![PlanParent::Existing(base)],
                    commit: PlanCommit::Pick(middle),
                    squash: vec![tip.into()],
                }],
                checkout: None,
                expected_refs: capture_refs(&repo, &[middle, tip], &[tip])?,
            },
            CheckoutOptions::default(),
            |progress| updates.push(progress),
        )?
        .complete()?;
        let progress = updates.last().ok_or_raise(|| message("signed progress is reported"))?;
        assert_eq!(progress.total, 2);
        assert_eq!(progress.processed, 2);
        assert_eq!(progress.cherry_picked, 2);
        assert_eq!(progress.signed, 1, "the combined result is signed only once");
        assert!(progress.signing_time > Duration::ZERO, "signing time accumulates");
        assert!(
            repo.find_commit(
                outcome
                    .map(middle)
                    .ok_or_raise(|| message("the squash result is retained"))?
            )?
            .verify_signature()?
            .expect("the squash result is signed")
            .is_valid(),
            "the reported signature is valid"
        );
        Ok(())
    }

    #[test]
    fn squash_messages_add_distinct_raw_authors_after_permanent_source_sections() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        let repo = open(fixture.path())?;
        let base = repo.rev_parse_single("HEAD~2")?.detach();
        let middle = repo.rev_parse_single("HEAD~1")?.detach();
        let tip = repo.head_id()?.detach();
        let mut first = repo.find_commit(base)?.decode()?.into_owned()?;
        first.author.name = "Alice".into();
        first.author.email = "alice@example.com".into();
        first.message = "first title\n\nfirst body".into();

        let mut bob = repo.find_commit(base)?.decode()?.into_owned()?;
        bob.author.name = "Bob".into();
        bob.author.email = "bob@example.com".into();
        bob.message = "bob title\n\nbob body".into();
        let mut carol = repo.find_commit(middle)?.decode()?.into_owned()?;
        carol.author.name = "Carol".into();
        carol.author.email = "carol@example.com".into();
        carol.message = "carol title\n\nCo-authored-by: Bob <bob@example.com>".into();
        let mut repeated_carol = repo.find_commit(tip)?.decode()?.into_owned()?;
        repeated_carol.author = carol.author.clone();
        repeated_carol.message = "carol follow-up".into();

        squash_message(
            &repo,
            &mut first,
            &[
                (base.into(), bob, Vec::new()),
                (middle.into(), carol, Vec::new()),
                (tip.into(), repeated_carol, Vec::new()),
            ],
        )?;
        assert_eq!(
            first.message,
            format!(
                "first title\n\nfirst body\n\n# {} bob title\n\nbob title\n\nbob body\n\n# {} carol title\n\ncarol title\n\nCo-authored-by: Bob <bob@example.com>\n\n# {} carol follow-up\n\ncarol follow-up\n\nCo-authored-by: Carol <carol@example.com>\n",
                base.to_hex_with_len(7),
                middle.to_hex_with_len(7),
                tip.to_hex_with_len(7)
            )
            .as_bytes(),
            "existing trailers suppress duplicates and repeated raw authors appear once"
        );
        Ok(())
    }

    #[test]
    fn fixup_message_modes_preserve_and_replace_raw_bytes() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        let repo = open(fixture.path())?;
        let source_commit_id = repo.head_id()?.detach();
        let original = repo.find_commit(source_commit_id)?.decode()?.into_owned()?;
        let target_message = b"target\xff  \r\n\r\nbody\r\n\r\nCo-authored-by: Existing <existing@example.com>\r\n";
        for (mode, source_message, expected) in [
            (
                FoldMessage::Discard,
                b"fixup! target\n\nignored\n".as_slice(),
                target_message.as_slice(),
            ),
            (
                FoldMessage::Replace,
                b"amend! target\n\nreplacement\xff\n".as_slice(),
                b"replacement\xff\n".as_slice(),
            ),
            (
                FoldMessage::Replace,
                b" \t\r\n\n   amend! wrapped\n target \r\n \t\r\n\n  replacement\xff \r\n\n".as_slice(),
                b"  replacement\xff \r\n\n".as_slice(),
            ),
            (
                FoldMessage::Replace,
                b"ordinary\n\ncomplete message\n".as_slice(),
                b"ordinary\n\ncomplete message\n".as_slice(),
            ),
            (FoldMessage::Replace, b"amend! target\n".as_slice(), b"".as_slice()),
            (
                FoldMessage::Replace,
                b"amend! target\r\n\r\n".as_slice(),
                b"".as_slice(),
            ),
        ] {
            let mut target = original.clone();
            target.message = target_message.as_slice().into();
            let author = target.author.clone();
            let mut source = original.clone();
            source.author.name = "Other".into();
            source.author.email = "other@example.com".into();
            source.message = source_message.into();
            squash_message(
                &repo,
                &mut target,
                &[(
                    PlanFold {
                        commit_id: source_commit_id,
                        message: mode,
                    },
                    source,
                    Vec::new(),
                )],
            )?;
            assert_eq!(
                target.message, expected,
                "{mode:?} retains precisely the selected message bytes"
            );
            assert_eq!(target.author, author, "message folding preserves target authorship");
        }
        Ok(())
    }

    #[test]
    fn mixed_fold_messages_append_only_after_the_last_replacement() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        let repo = open(fixture.path())?;
        let source_commit_id = repo.head_id()?.detach();
        let mut target = repo.find_commit(source_commit_id)?.decode()?.into_owned()?;
        target.message = "original target".into();
        let sources: Vec<_> = [
            (FoldMessage::Append, "before replacement", "Earlier"),
            (FoldMessage::Replace, "amend! target\n\nfirst replacement", "Ignored"),
            (FoldMessage::Append, "between replacements", "Earlier"),
            (FoldMessage::Replace, "amend! target\n\nlast replacement", "Ignored"),
            (
                FoldMessage::Discard,
                "fixup! target\n\nCo-authored-by: Carol <Carol@example.com>",
                "Ignored",
            ),
            (FoldMessage::Append, "bob title\n\nbob body", "Bob"),
            (
                FoldMessage::Append,
                "carol title\n\nCo-authored-by: Bob <Bob@example.com>",
                "Carol",
            ),
        ]
        .into_iter()
        .map(|(mode, message, name)| {
            let mut source = target.clone();
            source.message = message.into();
            source.author.name = name.into();
            source.author.email = format!("{name}@example.com").into();
            (
                PlanFold {
                    commit_id: source_commit_id,
                    message: mode,
                },
                source,
                Vec::new(),
            )
        })
        .collect();
        squash_message(&repo, &mut target, &sources)?;
        let short = source_commit_id.attach(&repo).shorten()?;
        assert_eq!(
            target.message,
            format!("last replacement\n\n# {short} bob title\n\nbob title\n\nbob body\n\n# {short} carol title\n\ncarol title\n\nCo-authored-by: Bob <Bob@example.com>\nCo-authored-by: Carol <Carol@example.com>\n").as_bytes(),
            "replacement discards earlier messages and authors, while retained squash trailers still suppress duplicates"
        );
        Ok(())
    }

    #[test]
    fn tip_refs_follow_the_primary_continuation_and_other_leaves_are_pinned() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        let repo = open(fixture.path())?;
        let graph = super::super::loaded_graph(&repo)?;
        let base = repo.rev_parse_single("HEAD~2")?.detach();
        let middle = repo.rev_parse_single("HEAD~1")?.detach();
        let tip = repo.head_id()?.detach();
        repo.reference(
            "refs/custom/tip",
            tip,
            PreviousValue::MustNotExist,
            "test custom tip reference",
        )?;

        let outcome = perform_plan(
            &repo,
            &graph,
            Plan {
                eager: Vec::new(),
                selection: None,
                base,
                scope: vec![middle, tip],
                steps: vec![
                    PlanStep {
                        parents: vec![PlanParent::Existing(base)],
                        commit: PlanCommit::Pick(tip),
                        squash: Vec::new(),
                    },
                    PlanStep {
                        parents: vec![PlanParent::Step(0)],
                        commit: PlanCommit::Pick(middle),
                        squash: Vec::new(),
                    },
                    PlanStep {
                        parents: vec![PlanParent::Step(0)],
                        commit: PlanCommit::Empty("side".into()),
                        squash: Vec::new(),
                    },
                ],
                checkout: Some(PlanCheckout {
                    target: PlanParent::Step(0),
                    reference: None,
                }),
                expected_refs: capture_refs(&repo, &[middle, tip], &[tip])?,
            },
        )?
        .complete()?;
        let primary = outcome
            .map(middle)
            .ok_or_raise(|| message("the primary leaf is retained"))?;
        for name in ["refs/heads/main", "refs/custom/tip"] {
            assert_eq!(
                repo.find_reference(name)?.id(),
                primary,
                "{name} follows the first continuation"
            );
        }
        let pins: Vec<_> = crate::history::all_pins(&repo)?
            .into_iter()
            .filter(|pin| !pin.is_head())
            .collect();
        assert_eq!(pins.len(), 1, "the secondary leaf receives one ordinary pin");
        assert_eq!(
            repo.find_commit(pins[0].id)?.parent_ids().next().map(gix::Id::detach),
            outcome.map(tip),
            "the pin retains the secondary fork"
        );
        Ok(())
    }

    #[test]
    fn dropping_a_referenced_tip_advances_its_refs_to_the_primary_leaf() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        let repo = open(fixture.path())?;
        let graph = super::super::loaded_graph(&repo)?;
        let base = repo.rev_parse_single("HEAD~2")?.detach();
        let middle = repo.rev_parse_single("HEAD~1")?.detach();
        let tip = repo.head_id()?.detach();

        perform_plan(
            &repo,
            &graph,
            Plan {
                eager: Vec::new(),
                selection: None,
                base,
                scope: vec![middle, tip],
                steps: vec![
                    PlanStep {
                        parents: vec![PlanParent::Existing(base)],
                        commit: PlanCommit::Pick(middle),
                        squash: Vec::new(),
                    },
                    PlanStep {
                        parents: vec![PlanParent::Step(0)],
                        commit: PlanCommit::Empty("replacement tip".into()),
                        squash: Vec::new(),
                    },
                ],
                checkout: None,
                expected_refs: capture_refs(&repo, &[middle, tip], &[tip])?,
            },
        )?
        .complete()?;
        assert_eq!(
            repo.find_commit(repo.head_id()?)?.message_raw()?,
            b"replacement tip",
            "the branch advances past the retained ancestor"
        );
        assert!(
            !is_pending(&repo.find_commit(repo.head_id()?)?.decode()?.into_owned()?),
            "the inferred checked-out replacement is fully replayed"
        );
        assert!(
            crate::history::all_pins(&repo)?.is_empty(),
            "the referenced replacement leaf needs no pin"
        );
        Ok(())
    }

    #[test]
    fn a_plan_without_checkout_does_not_infer_detached_head() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        let repo = open(fixture.path())?;
        let base = repo.rev_parse_single("HEAD~2")?.detach();
        let middle = repo.rev_parse_single("HEAD~1")?.detach();
        let tip = repo.head_id()?.detach();
        let mut plan = Plan {
            eager: Vec::new(),
            selection: None,
            base,
            scope: vec![middle, tip],
            steps: vec![
                PlanStep {
                    parents: vec![PlanParent::Existing(base)],
                    commit: PlanCommit::Pick(middle),
                    squash: Vec::new(),
                },
                PlanStep {
                    parents: vec![PlanParent::Step(0)],
                    commit: PlanCommit::Empty("replacement tip".into()),
                    squash: Vec::new(),
                },
            ],
            checkout: None,
            expected_refs: capture_refs(&repo, &[middle, tip], &[tip])?,
        };
        auto_merge::order_plan(&repo, &mut plan, &mut auto_merge::References::default())?;
        assert_eq!(
            infer_plan_checkout(&repo, &plan)?,
            Some(PlanParent::Step(1)),
            "an attached branch preserves its implicit checkout"
        );

        git(fixture.path(), &["checkout", "-q", "--detach", &tip.to_string()])?;
        assert_eq!(
            infer_plan_checkout(&repo, &plan)?,
            None,
            "a detached HEAD never supplies an implicit checkout"
        );
        Ok(())
    }

    #[test]
    fn a_todo_rebase_can_update_onto_a_hidden_branch_without_moving_it() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        let repo = open(fixture.path())?;
        let graph = super::super::loaded_graph(&repo)?;
        let base = repo.rev_parse_single("HEAD~2")?.detach();
        let middle = repo.rev_parse_single("HEAD~1")?.detach();
        let tip = repo.head_id()?.detach();
        let mut hidden = repo.find_commit(base)?.decode()?.into_owned()?;
        hidden.parents = [base].into_iter().collect();
        hidden.message = "updated hidden base".into();
        let onto = repo.write_object(&hidden)?.detach();
        repo.reference(
            "refs/heads/hidden",
            onto,
            PreviousValue::MustNotExist,
            "test hidden update target",
        )?;

        let outcome = perform_plan(
            &repo,
            &graph,
            Plan {
                eager: Vec::new(),
                selection: None,
                base: onto,
                scope: vec![middle, tip],
                steps: vec![
                    PlanStep {
                        parents: vec![PlanParent::Existing(onto)],
                        commit: PlanCommit::Pick(middle),
                        squash: Vec::new(),
                    },
                    PlanStep {
                        parents: vec![PlanParent::Step(0)],
                        commit: PlanCommit::Pick(tip),
                        squash: Vec::new(),
                    },
                ],
                checkout: Some(PlanCheckout {
                    target: PlanParent::Step(1),
                    reference: None,
                }),
                expected_refs: capture_refs(&repo, &[middle, tip], &[tip])?,
            },
        )?
        .complete()?;
        let new_middle = outcome
            .map(middle)
            .ok_or_raise(|| message("the middle commit is retained"))?;
        assert_eq!(
            repo.find_commit(new_middle)?.parent_ids().next().map(gix::Id::detach),
            Some(onto),
            "the visible stack starts at the latest hidden branch tip"
        );
        assert_eq!(
            repo.find_reference("refs/heads/hidden")?.id(),
            onto,
            "the hidden branch itself remains untouched"
        );
        Ok(())
    }

    #[test]
    fn a_todo_rebase_uses_the_reference_snapshot_from_before_editing() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        let repo = open(fixture.path())?;
        let graph = super::super::loaded_graph(&repo)?;
        let base = repo.rev_parse_single("HEAD~2")?.detach();
        let middle = repo.rev_parse_single("HEAD~1")?.detach();
        let tip = repo.head_id()?.detach();
        set_git_note(&repo, tip, b"atomic note")?;
        let notes_before = repo.find_reference("refs/notes/review")?.id().detach();
        let expected_refs = capture_refs(&repo, &[middle, tip], &[tip])?;
        assert!(
            gix_testtools::git_command(fixture.path())
                .args(["update-ref", "refs/heads/main", &base.to_string(), &tip.to_string()])
                .status()?
                .success(),
            "the branch moves while the editor is open"
        );

        let err = match perform_plan(
            &repo,
            &graph,
            Plan {
                eager: Vec::new(),
                selection: None,
                base,
                scope: vec![middle, tip],
                steps: vec![PlanStep {
                    parents: vec![PlanParent::Existing(base)],
                    commit: PlanCommit::Pick(tip),
                    squash: Vec::new(),
                }],
                checkout: None,
                expected_refs,
            },
        ) {
            Ok(_) => return Err("the stale reference snapshot must fail its compare-and-swap".into()),
            Err(err) => err,
        };
        assert_eq!(
            repo.find_reference("refs/heads/main")?.id(),
            base,
            "a concurrent branch update wins"
        );
        assert_eq!(
            repo.find_reference("refs/notes/review")?.id(),
            notes_before,
            "a failed branch transaction cannot partially advance the notes ref"
        );
        assert!(
            format!("{err:#}").contains("reference"),
            "the failure identifies reference persistence: {err:#}"
        );
        Ok(())
    }

    #[test]
    fn checked_out_linked_worktree_refs_move_but_cannot_be_deleted() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        let linked_root = gix_testtools::tempfile::tempdir()?;
        let linked = linked_root.path().join("linked");
        assert!(
            gix_testtools::git_command(fixture.path())
                .args(["worktree", "add", "-q", "-b", "linked"])
                .arg(&linked)
                .arg("HEAD")
                .status()?
                .success(),
            "the linked worktree is created"
        );
        let repo = open(fixture.path())?;
        let graph = super::super::loaded_graph(&repo)?;
        let base = repo.rev_parse_single("HEAD~2")?.detach();
        let middle = repo.rev_parse_single("HEAD~1")?.detach();
        let tip = repo.head_id()?.detach();
        let steps = || {
            vec![
                PlanStep {
                    parents: vec![PlanParent::Existing(base)],
                    commit: PlanCommit::Pick(middle),
                    squash: Vec::new(),
                },
                PlanStep {
                    parents: vec![PlanParent::Step(0)],
                    commit: PlanCommit::Pick(tip),
                    squash: Vec::new(),
                },
            ]
        };

        let mut deleting = capture_refs(&repo, &[middle, tip], &[tip])?;
        let linked_ref = deleting
            .iter_mut()
            .find(|reference| reference.name == "refs/heads/linked")
            .expect("the linked branch is captured");
        linked_ref.destination = RefDestination::Delete;
        let err = match perform_plan(
            &repo,
            &graph,
            Plan {
                eager: Vec::new(),
                selection: None,
                base,
                scope: vec![middle, tip],
                steps: steps(),
                checkout: None,
                expected_refs: deleting,
            },
        ) {
            Ok(_) => return Err("a checked-out linked branch was deleted".into()),
            Err(err) => err,
        };
        assert!(
            format!("{err:#}").contains("another worktree has it checked out"),
            "the refusal identifies the linked-worktree constraint"
        );

        let mut moving = capture_refs(&repo, &[middle, tip], &[tip])?;
        let linked_ref = moving
            .iter_mut()
            .find(|reference| reference.name == "refs/heads/linked")
            .expect("the linked branch is captured");
        linked_ref.destination = RefDestination::Step(0);
        let outcome = perform_plan(
            &repo,
            &graph,
            Plan {
                eager: Vec::new(),
                selection: None,
                base,
                scope: vec![middle, tip],
                steps: steps(),
                checkout: None,
                expected_refs: moving,
            },
        )?
        .complete()?;
        assert_eq!(
            repo.find_reference("refs/heads/linked")?.id(),
            outcome.map(middle).expect("the middle commit is retained"),
            "the linked branch moves to its explicit todo destination"
        );
        assert!(
            linked.join("middle").is_file(),
            "the linked worktree receives the new tree"
        );
        assert!(
            !linked.join("tip").exists(),
            "files beyond the moved branch are removed"
        );
        Ok(())
    }

    #[test]
    fn dropping_a_pick_moves_its_mutable_refs_to_the_nearest_retained_ancestor() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        let repo = open(fixture.path())?;
        let graph = super::super::loaded_graph(&repo)?;
        let base = repo.rev_parse_single("HEAD~2")?.detach();
        let middle = repo.rev_parse_single("HEAD~1")?.detach();
        let tip = repo.head_id()?.detach();
        repo.reference(
            "refs/patches/example",
            middle,
            gix::refs::transaction::PreviousValue::MustNotExist,
            "test reference",
        )?;
        let expected_refs = capture_refs(&repo, &[middle, tip], &[tip])?;

        perform_plan(
            &repo,
            &graph,
            Plan {
                eager: Vec::new(),
                selection: None,
                base,
                scope: vec![middle, tip],
                steps: vec![PlanStep {
                    parents: vec![PlanParent::Existing(base)],
                    commit: PlanCommit::Pick(tip),
                    squash: Vec::new(),
                }],
                checkout: None,
                expected_refs,
            },
        )?
        .complete()?;
        assert_eq!(
            repo.find_reference("refs/patches/example")?.id(),
            base,
            "the dropped commit's ref does not keep the old history alive"
        );
        Ok(())
    }

    #[test]
    fn squashing_stashed_changes_moves_one_stash_and_refuses_two() -> gix_testtools::Result {
        for two_stashes in [false, true] {
            let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
            let path = fixture.path();
            let repo = open(path)?;
            let source_commit_id = repo.head_id()?.detach();
            let target_commit_id = repo.rev_parse_single("HEAD~1")?.detach();
            std::fs::write(path.join("saved"), "saved source work\n")?;
            super::super::stash::save_manual(repo.git_dir(), false, source_commit_id)?;
            let source_name = super::super::stash::reference(&repo, source_commit_id)?;
            let target_name = super::super::stash::reference(&repo, target_commit_id)?;
            if two_stashes {
                git(path, &["checkout", "--detach", &target_commit_id.to_string()])?;
                std::fs::write(path.join("saved-target"), "saved target work\n")?;
                super::super::stash::save_manual(repo.git_dir(), false, target_commit_id)?;
                git(path, &["checkout", "main"])?;
            }
            let graph = super::super::loaded_graph(&repo)?;
            let before = gix_testtools::repository::snapshot(path)?;
            let result = perform_plan(
                &repo,
                &graph,
                squash_plan(&repo, &graph, source_commit_id, target_commit_id)?,
            );
            if two_stashes {
                let err = result.err().expect("combining saved states must be refused");
                assert!(err.to_string().contains("saved worktree state"), "{err:#}");
                assert_eq!(
                    gix_testtools::repository::snapshot(path)?,
                    before,
                    "both stashes and the checkout remain intact"
                );
            } else {
                result?.complete()?;
                assert_eq!(
                    super::super::stash::reference(&repo, repo.head_id()?.detach())?,
                    target_name,
                    "squashing retains the target's change identity"
                );
                assert!(
                    repo.try_find_reference(source_name.as_ref())?.is_none(),
                    "the source stash follows the combined change"
                );
                super::super::stash::restore_manual(repo.git_dir(), false, repo.head_id()?.detach())?;
                assert_eq!(
                    std::fs::read(path.join("saved"))?,
                    b"saved source work\n",
                    "the combined change can restore its saved state"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn dropping_a_stashed_commit_is_rejected_before_refs_change() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        let repo = open(fixture.path())?;
        let graph = super::super::loaded_graph(&repo)?;
        let base = repo.rev_parse_single("HEAD~2")?.detach();
        let middle = repo.rev_parse_single("HEAD~1")?.detach();
        let tip = repo.head_id()?.detach();
        let saved = repo.write_blob(b"saved worktree state")?.detach();
        let name = super::super::stash::reference(&repo, middle)?;
        repo.reference(name.clone(), saved, PreviousValue::MustNotExist, "test stash")?;

        let err = match perform_plan(
            &repo,
            &graph,
            Plan {
                eager: Vec::new(),
                selection: None,
                base,
                scope: vec![middle, tip],
                steps: vec![PlanStep {
                    parents: vec![PlanParent::Existing(base)],
                    commit: PlanCommit::Pick(tip),
                    squash: Vec::new(),
                }],
                checkout: None,
                expected_refs: capture_refs(&repo, &[middle, tip], &[tip])?,
            },
        ) {
            Ok(_) => panic!("dropping a commit with saved state must fail before producing an outcome"),
            Err(err) => err,
        };
        assert!(err.to_string().contains("cannot drop stashed commit"));
        assert_eq!(repo.head_id()?, tip, "HEAD remains at the original tip");
        assert_eq!(
            repo.find_reference(name.as_ref())?.id(),
            saved,
            "the stash association remains unchanged"
        );
        Ok(())
    }

    #[test]
    fn dropping_a_review_commit_removes_all_review_resources() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        let repo = open(fixture.path())?;
        let base = repo.rev_parse_single("HEAD~2")?.detach();
        let old_middle = repo.rev_parse_single("HEAD~1")?.detach();
        let old_tip = repo.head_id()?.detach();
        let mut middle = repo.find_commit(old_middle)?.decode()?.into_owned()?;
        middle
            .extra_headers
            .push(("tix-rebase".into(), "onto refs/worktree/tix/review/1".into()));
        let middle = repo.write_object(&middle)?.detach();
        let mut tip = repo.find_commit(old_tip)?.decode()?.into_owned()?;
        tip.parents = [middle].into_iter().collect();
        let tip = repo.write_object(&tip)?.detach();
        repo.reference(
            "refs/worktree/tix/review/1",
            old_middle,
            PreviousValue::MustNotExist,
            "test review resource",
        )?;
        repo.reference(
            "refs/worktree/tix/review/roots/1",
            middle,
            PreviousValue::MustNotExist,
            "test review root resource",
        )?;
        repo.reference(
            "refs/worktree/tix/review/stashes/1",
            old_tip,
            PreviousValue::MustNotExist,
            "test review stash resource",
        )?;
        repo.reference(
            "refs/heads/main",
            tip,
            PreviousValue::ExistingMustMatch(Target::Object(old_tip)),
            "prepare review history",
        )?;
        let graph = super::super::loaded_graph(&repo)?;

        perform_plan(
            &repo,
            &graph,
            Plan {
                eager: Vec::new(),
                selection: None,
                base,
                scope: vec![middle, tip],
                steps: vec![PlanStep {
                    parents: vec![PlanParent::Existing(base)],
                    commit: PlanCommit::Pick(tip),
                    squash: Vec::new(),
                }],
                checkout: None,
                expected_refs: capture_refs(&repo, &[middle, tip], &[tip])?,
            },
        )?
        .complete()?;
        assert!(
            repo.try_find_reference("refs/worktree/tix/review/1")?.is_none(),
            "dropping the review commit removes its associated resource"
        );
        assert!(
            repo.try_find_reference("refs/worktree/tix/review/roots/1")?.is_none(),
            "dropping the review commit removes its protected root"
        );
        assert!(
            repo.try_find_reference("refs/worktree/tix/review/stashes/1")?.is_none(),
            "dropping the review commit also removes its saved worktree state"
        );
        Ok(())
    }

    #[test]
    fn squashing_a_later_review_commit_removes_its_resources() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        let repo = open(fixture.path())?;
        let base = repo.rev_parse_single("HEAD~2")?.detach();
        let old_middle = repo.rev_parse_single("HEAD~1")?.detach();
        let old_tip = repo.head_id()?.detach();
        let old_tip_tree = repo.find_commit(old_tip)?.tree_id()?.detach();
        let mut middle = repo.find_commit(old_middle)?.decode()?.into_owned()?;
        middle
            .extra_headers
            .push(("tix-rebase".into(), "onto refs/worktree/tix/review/1".into()));
        let middle = repo.write_object(&middle)?.detach();
        let mut tip = repo.find_commit(old_tip)?.decode()?.into_owned()?;
        tip.parents = [middle].into_iter().collect();
        let tip = repo.write_object(&tip)?.detach();
        repo.reference(
            "refs/worktree/tix/review/1",
            old_middle,
            PreviousValue::MustNotExist,
            "test review resource",
        )?;
        repo.reference(
            "refs/worktree/tix/review/stashes/1",
            old_tip,
            PreviousValue::MustNotExist,
            "test review stash resource",
        )?;
        repo.reference(
            "refs/heads/main",
            tip,
            PreviousValue::ExistingMustMatch(Target::Object(old_tip)),
            "prepare review history",
        )?;
        let graph = super::super::loaded_graph(&repo)?;

        let outcome = perform_plan(
            &repo,
            &graph,
            Plan {
                eager: Vec::new(),
                selection: None,
                base,
                scope: vec![middle, tip],
                steps: vec![PlanStep {
                    parents: vec![PlanParent::Existing(base)],
                    commit: PlanCommit::Pick(tip),
                    squash: vec![middle.into()],
                }],
                checkout: None,
                expected_refs: capture_refs(&repo, &[middle, tip], &[tip])?,
            },
        )?
        .complete()?;
        let combined = outcome.map(tip).ok_or_raise(|| message("the first member remains"))?;
        assert_eq!(outcome.map(middle), Some(combined));
        assert_eq!(
            repo.find_commit(combined)?.tree_id()?,
            old_tip_tree,
            "reordered source deltas are composed into the combined tree"
        );
        assert!(
            repo.try_find_reference("refs/worktree/tix/review/1")?.is_none(),
            "the consumed review resource is removed"
        );
        assert!(
            repo.try_find_reference("refs/worktree/tix/review/stashes/1")?.is_none(),
            "the consumed review stash is removed"
        );
        Ok(())
    }
}
