use std::{
    collections::{HashMap, HashSet},
    ops::Range,
};

use gix::{
    ObjectId, Result,
    bstr::{BString, ByteSlice},
    diff::blob::{self, Hunk},
    error::{ResultExt, ensure},
    object::tree::diff::ChangeDetached as Change,
    objs::tree::EntryKind,
};

use super::rebase;
use crate::history::HistoryGraph;

pub(crate) struct Step {
    pub fixup: Option<gix::objs::Commit>,
    // None drops the source after all of its changes have reached the new parent.
    pub tree: Option<ObjectId>,
}

struct Target {
    commit_id: ObjectId,
    tree_id: ObjectId,
    parent_tree_id: ObjectId,
    replay: Vec<Update>,
    fixes: Vec<Update>,
}

#[derive(Clone)]
struct Update {
    path: BString,
    kind: EntryKind,
    blob_id: Option<ObjectId>,
}

pub(crate) fn perform(
    repo: &gix::Repository,
    graph: &HistoryGraph,
    source_id: ObjectId,
    mut report: impl FnMut(rebase::Progress),
) -> Result<Option<rebase::Outcome>> {
    report(rebase::Progress::default());
    ensure!(
        graph.is_in_edit_scope(source_id) && !graph.is_read_only(source_id),
        "fixorb requires an editable commit"
    );
    let repo = repo.clone().with_object_memory();
    let source = repo.find_commit(source_id)?.decode()?.into_owned()?;
    ensure!(
        eligible(&source),
        "fixorb requires a single-parent commit without pending replay or review state"
    );

    let mut seen = HashSet::new();
    let forks: HashSet<_> = graph
        .commits_with_descendants()
        .filter(|id| !seen.insert(*id))
        .collect();
    let mut targets = Vec::new();
    let mut commit_id = source.parents[0];
    ensure!(
        graph.parents_of(source_id).as_deref() == Some(&[commit_id]),
        "fixorb needs the source parent in the graph"
    );
    let mut tree_id = repo.find_commit(commit_id)?.tree_id()?.detach();
    let parent = repo.find_tree(tree_id)?;
    // Share the walk across files, stopping as soon as every hunk has a host.
    let mut next_target = || -> Result<Option<Target>> {
        if !graph.is_in_edit_scope(commit_id)
            || graph.is_read_only(commit_id)
            || forks.contains(&commit_id)
            || graph.parents_of(commit_id).is_none_or(|parents| parents.len() != 1)
        {
            return Ok(None);
        }
        let commit = repo.find_commit(commit_id)?.decode()?.into_owned()?;
        if !eligible(&commit) {
            return Ok(None);
        }
        let parent_tree_id = repo.find_commit(commit.parents[0])?.tree_id()?.detach();
        let target = Target {
            commit_id,
            tree_id,
            parent_tree_id,
            replay: Vec::new(),
            fixes: Vec::new(),
        };
        commit_id = commit.parents[0];
        tree_id = parent_tree_id;
        Ok(Some(target))
    };
    for change in repo.diff_tree_to_tree(&parent, &repo.find_tree(source.tree)?, gix::diff::Options::default())? {
        distribute(&repo, &mut targets, &mut next_target, change)?;
    }
    let Some(oldest) = targets.iter().rposition(|target| !target.fixes.is_empty()) else {
        return Ok(None);
    };

    let head = repo.head()?.id().map(gix::Id::detach);
    if !head.is_some_and(|id| graph.is_ancestor_in_edit_scope(source_id, id)) {
        let descendants = graph
            .descendants_in_parent_order(source_id)
            .expect("the source is in the edit scope");
        ensure!(
            !rebase::capture_refs(&repo, &descendants, &[])?.is_empty(),
            "no mutable reference retains the fixorb source or a descendant"
        );
    }

    // Insert on the edge leading to the source. Refs on a target still point at the target itself.
    let mut steps = HashMap::new();
    let mut child = source_id;
    let mut root = source_id;
    let mut child_tree = source.tree;
    for target in targets.into_iter().take(oldest + 1) {
        let replayed = updated_tree(&repo, target.tree_id, &target.replay)?;
        let fixed = updated_tree(&repo, replayed, &target.fixes)?;
        let fixup = if fixed == replayed {
            None
        } else {
            let target_commit = repo.find_commit(target.commit_id)?;
            let mut title = BString::from("fixup! ");
            title.extend_from_slice(&target_commit.decode()?.message_summary());
            title.push(b'\n');
            Some(gix::objs::Commit {
                tree: fixed,
                parents: Default::default(),
                author: source.author.clone(),
                committer: source.committer.clone(),
                encoding: None,
                message: title,
                extra_headers: Vec::new(),
            })
        };
        root = child;
        steps.insert(
            child,
            Step {
                fixup,
                tree: (child != source_id || fixed != source.tree).then_some(child_tree),
            },
        );
        child = target.commit_id;
        child_tree = replayed;
    }
    let mut outcome = rebase::perform_with_progress(
        &repo,
        graph,
        rebase::Edit::Fixorb { root, steps },
        rebase::Signature::RedoIfNeeded,
        rebase::Tree::LeaveAsIs,
        None,
        report,
    )?
    .complete()?;
    outcome.selected = outcome.map(source_id);
    Ok(Some(outcome))
}

fn eligible(commit: &gix::objs::Commit) -> bool {
    commit.parents.len() == 1
        && !super::auto_merge::is_auto_merge(commit)
        && !super::review::is_review(commit)
        && !rebase::is_pending(commit)
}

fn updated_tree(repo: &gix::Repository, tree_id: ObjectId, updates: &[Update]) -> Result<ObjectId> {
    if updates.is_empty() {
        return Ok(tree_id);
    }
    let mut tree = repo.find_tree(tree_id)?.edit()?;
    for update in updates {
        if let Some(blob_id) = update.blob_id {
            tree.upsert(update.path.as_bstr(), update.kind, blob_id)?;
        } else {
            tree.remove(update.path.as_bstr())?;
        }
    }
    Ok(tree.write()?.detach())
}

fn hunks(before: &[u8], after: &[u8]) -> Vec<Hunk> {
    let input = blob::InternedInput::new(before, after);
    blob::diff_with_slider_heuristics(blob::Algorithm::Histogram, &input)
        .hunks()
        .collect()
}

// Map an untouched range back through the patch. Insertions touch either neighboring line.
fn trace(range: &Range<u32>, changes: &[Hunk]) -> Option<Range<u32>> {
    let insertion = range.is_empty();
    let index = changes
        .partition_point(|change| change.after.end < range.start || !insertion && change.after.end == range.start);
    if let Some(next) = changes.get(index)
        && (next.after.start < range.end || insertion && next.after.start == range.end)
    {
        return None;
    }
    let Some(previous) = changes[..index].last() else {
        return Some(range.clone());
    };
    let start = range.start - previous.after.end + previous.before.end;
    Some(start..start + (range.end - range.start))
}

fn distribute(
    repo: &gix::Repository,
    targets: &mut Vec<Target>,
    next_target: &mut impl FnMut() -> Result<Option<Target>>,
    change: Change,
) -> Result<()> {
    let (path, mut blob_id, new_id, mut kind) = match change {
        Change::Modification {
            location,
            previous_entry_mode,
            previous_id,
            entry_mode,
            id,
        } if previous_entry_mode.is_blob() && entry_mode.is_blob() && previous_id != id => {
            (location, previous_id, Some(id), previous_entry_mode.kind())
        }
        Change::Deletion {
            location,
            entry_mode,
            id,
            ..
        } if entry_mode.is_blob() => (location, id, None, entry_mode.kind()),
        _ => return Ok(()),
    };
    let new = new_id.map(|id| repo.find_blob(id)).transpose()?;
    let after = new.as_ref().map_or(&[][..], |blob| blob.data.as_slice());
    let mut current = repo.find_blob(blob_id)?;
    if current.data.contains(&0) || after.contains(&0) {
        return Ok(());
    }
    let mut pending: Vec<_> = hunks(&current.data, after).into_iter().enumerate().collect();
    let mut owners = vec![None; pending.len()];
    // Save coordinates only where the file changed. Index zero is the source parent.
    let mut versions = Vec::new();
    for index in 0.. {
        if pending.is_empty() {
            break;
        }
        crate::interrupt::check().or_error()?;
        if index == targets.len() {
            let Some(target) = next_target()? else { break };
            targets.push(target);
        }
        let parent = repo
            .find_tree(targets[index].parent_tree_id)?
            .lookup_entry(path.split(|b| *b == b'/'))?;
        if parent
            .as_ref()
            .is_some_and(|entry| entry.object_id() == blob_id && entry.mode().kind() == kind)
        {
            continue;
        }
        versions.push((index, blob_id, kind, pending.clone()));
        let Some(parent) = parent.filter(|entry| entry.mode().is_blob()) else {
            for (id, _) in pending {
                owners[id] = Some(index);
            }
            break;
        };
        blob_id = parent.object_id();
        kind = parent.mode().kind();
        let previous = repo.find_blob(blob_id)?;
        if previous.data.contains(&0) {
            break;
        }
        let changes = hunks(&previous.data, &current.data);
        pending.retain_mut(|(id, hunk)| {
            if let Some(range) = trace(&hunk.before, &changes) {
                hunk.before = range;
                true
            } else {
                owners[*id] = Some(index);
                false
            }
        });
        current = previous;
    }

    // Earlier fixes are already present when replaying this version. Add its own fixes separately.
    let replacement: Vec<_> = after.lines_with_terminator().collect();
    let mut start = 0;
    for (index, blob_id, kind, edits) in versions {
        let original = repo.find_blob(blob_id)?;
        let lines: Vec<_> = original.data.lines_with_terminator().collect();
        let render = |min: usize| -> Result<Option<Update>> {
            let mut selected = edits
                .iter()
                .filter(|(id, _)| owners[*id].is_some_and(|owner| owner >= min))
                .peekable();
            if selected.peek().is_none() {
                return Ok(None);
            }
            let mut content = Vec::new();
            let mut cursor = 0;
            for (_, edit) in selected {
                content.extend_from_slice(&lines[cursor..edit.before.start as usize]);
                content.extend_from_slice(&replacement[edit.after.start as usize..edit.after.end as usize]);
                cursor = edit.before.end as usize;
            }
            content.extend_from_slice(&lines[cursor..]);
            let blob_id = new_id
                .map(|_| repo.write_blob(content.concat()).map(gix::Id::detach))
                .transpose()?;
            Ok(Some(Update {
                path: path.clone(),
                kind,
                blob_id,
            }))
        };
        if let Some(update) = render(index)? {
            for target in &mut targets[start..index] {
                target.replay.push(update.clone());
            }
            if owners.contains(&Some(index)) {
                targets[index].fixes.push(update);
                if let Some(earlier) = render(index + 1)? {
                    targets[index].replay.push(earlier);
                }
            } else {
                targets[index].replay.push(update);
            }
        }
        start = index + 1;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::undo;

    #[test]
    fn trace_keeps_hunks_whole_and_matches_both_insertion_edges() {
        let changes = [Hunk {
            before: 2..5,
            after: 2..3,
        }];
        assert_eq!(
            trace(&(1..2), &changes),
            Some(1..2),
            "adjacent replacements pass through"
        );
        assert_eq!(trace(&(3..4), &changes), Some(5..6), "a deletion shifts later lines");
        for range in [2..2, 3..3, 1..4] {
            assert_eq!(
                trace(&range, &changes),
                None,
                "an overlap or neighboring insertion belongs here"
            );
        }
    }

    #[test]
    fn fixorb_groups_hunks_replays_the_stack_and_keeps_only_unmatched_changes() -> gix::error::TestResult {
        for last in ["base", "unmatched"] {
            let fixture = gix_testtools::scripted_fixture_writable_with_args(
                "fixorb.sh",
                [last],
                gix_testtools::Creation::CopyFromReadOnly,
            )?;
            let repo = crate::test_repository::open(fixture.path())?;
            let graph = crate::edit::loaded_explicit_view_graph(&repo, &["HEAD".into()], &["main".into()])?;
            let head = repo.head_commit()?;
            let source = repo.find_commit(repo.rev_parse_single("HEAD^")?)?;
            let earlier = repo.rev_parse_single("HEAD~4")?;
            assert!(
                perform(&repo, &graph, earlier.detach(), |_| {})?.is_none(),
                "the hidden base cannot host any hunk"
            );
            assert_eq!(repo.head_id()?, head.id, "an unmatched source leaves the stack alone");
            let outcome = perform(&repo, &graph, source.id, |_| {})?.expect("two targets");
            let tip = repo.head_commit()?;
            assert_eq!(tip.tree_id()?, head.tree_id()?, "descendant keeps its exact snapshot");
            let mut current = repo.find_commit(tip.parent_ids().next().expect("source position"))?;
            assert_eq!(current.tree_id()?, source.tree_id()?, "all original edits survive");
            assert_eq!(
                outcome.selected,
                Some(current.id),
                "selection follows the source position"
            );
            if last != "base" {
                assert_eq!(
                    crate::change_id::for_commit(&repo, current.id)?,
                    crate::change_id::for_commit(&repo, source.id)?
                );
                assert_eq!(current.message_raw()?, "corrections\n");
                let parent_id = current.parent_ids().next().expect("remainder parent");
                current = repo.find_commit(parent_id)?;
            }
            for (subject, content) in [
                ("intervening", "new more top - FIRST - SECOND - base"),
                ("fixup! nearer", "new more top - FIRST - SECOND - base"),
                ("nearer", "new top - FIRST - SECOND - base"),
                ("fixup! earlier", "top - FIRST - SECOND - base"),
            ] {
                assert_eq!(
                    current.message_raw()?.trim(),
                    subject.as_bytes(),
                    "one fixup per matching commit"
                );
                let blob = current
                    .tree()?
                    .lookup_entry(["file"])?
                    .expect("tracked file")
                    .object()?
                    .try_into_blob()?;
                assert_eq!(
                    blob.data,
                    format!("{}\n", content.replace(' ', "\n")).as_bytes(),
                    "snapshot at {subject}"
                );
                let other = current
                    .tree()?
                    .lookup_entry(["other"])?
                    .expect("second path")
                    .object()?
                    .try_into_blob()?;
                let expected = match subject {
                    "fixup! earlier" => "original",
                    "nearer" => "replacement",
                    _ => "fixed",
                };
                assert_eq!(
                    other.data,
                    expected.as_bytes(),
                    "the closest overlapping edit owns this hunk"
                );
                assert!(
                    current.tree()?.lookup_entry(["obsolete"])?.is_none(),
                    "the earlier fixup deletes the file it introduced"
                );
                let parent_id = current.parent_ids().next().expect("stack parent");
                current = repo.find_commit(parent_id)?;
            }
            assert_eq!(current.id, earlier, "oldest target and base are untouched");
            undo::record(&repo, "fixorb", &outcome.ref_changes)?;
            undo::plan_undo(&repo)?.expect("one undo record").apply(&repo)?;
            assert_eq!(repo.head_id()?, head.id, "undo restores the original stack");
        }
        Ok(())
    }
}
