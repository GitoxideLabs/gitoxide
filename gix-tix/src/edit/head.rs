use gix::{
    ObjectId, Result,
    bstr::BStr,
    error::{OptionExt, ResultExt, bail, message},
};

use super::{create, rebase};
use crate::{ChangeKind, PathChange};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Amend,
    Spill,
}

#[cfg(test)]
#[tracing::instrument(skip_all, fields(?kind))]
pub fn perform(
    repo: gix::Repository,
    graph: &crate::history::HistoryGraph,
    kind: Kind,
    selected_paths: Option<(&[PathChange], Option<ObjectId>)>,
) -> Result<Option<ObjectId>> {
    Ok(perform_inner(
        repo,
        graph,
        kind,
        selected_paths,
        false,
        rebase::PendingCheckout::Reject,
        |_| {},
    )?
    .and_then(|outcome| outcome.selected))
}

pub(crate) fn perform_with_changes(
    repo: gix::Repository,
    graph: &crate::history::HistoryGraph,
    kind: Kind,
    selected_paths: Option<(&[PathChange], Option<ObjectId>)>,
    pending_checkout: rebase::PendingCheckout,
    report: impl FnMut(rebase::Progress),
) -> Result<Option<rebase::Outcome>> {
    perform_inner(repo, graph, kind, selected_paths, false, pending_checkout, report)
}

pub(crate) fn amend_reporting(
    repo: gix::Repository,
    graph: &crate::history::HistoryGraph,
) -> Result<Option<rebase::Outcome>> {
    perform_inner(
        repo,
        graph,
        Kind::Amend,
        None,
        false,
        rebase::PendingCheckout::FinalizeEditedHead,
        |_| {},
    )
}

#[tracing::instrument(skip_all)]
#[cfg(test)]
pub fn amend_index(repo: gix::Repository, graph: &crate::history::HistoryGraph) -> Result<Option<ObjectId>> {
    Ok(perform_inner(
        repo,
        graph,
        Kind::Amend,
        None,
        true,
        rebase::PendingCheckout::FinalizeEditedHead,
        |_| {},
    )?
    .and_then(|outcome| outcome.selected))
}

pub(crate) fn amend_index_reporting(
    repo: gix::Repository,
    graph: &crate::history::HistoryGraph,
) -> Result<Option<rebase::Outcome>> {
    perform_inner(
        repo,
        graph,
        Kind::Amend,
        None,
        true,
        rebase::PendingCheckout::FinalizeEditedHead,
        |_| {},
    )
}

fn perform_inner(
    mut repo: gix::Repository,
    graph: &crate::history::HistoryGraph,
    kind: Kind,
    selected_paths: Option<(&[PathChange], Option<ObjectId>)>,
    index_only: bool,
    pending_checkout: rebase::PendingCheckout,
    mut report: impl FnMut(rebase::Progress),
) -> Result<Option<rebase::Outcome>> {
    let head = repo
        .head_id()
        .or_raise(|| message("editing requires an existing HEAD commit"))?
        .detach();
    let mut commit = repo.find_commit(head)?.decode()?.into_owned()?;
    super::auto_merge::ensure_editable(&commit)?;
    repo.workdir()
        .ok_or_raise(|| message("editing HEAD requires a worktree"))?;
    repo.commit_signing_options_if_enabled()
        .or_raise(|| message("could not resolve commit signing configuration"))?;
    repo = repo.with_object_memory();
    let old_tree = commit.tree;
    let pending = rebase::is_pending(&commit);
    let merge_replay = rebase::has_merge_replay(&commit);
    let review = super::review::is_review(&commit);
    let parent_tree = match commit.parents.first().copied() {
        Some(parent) => repo.find_commit(parent)?.tree_id()?.detach(),
        None => repo.empty_tree().id,
    };
    let selected_amend_path = match (kind, selected_paths) {
        (Kind::Amend, Some(([path], _))) => Some(path),
        (Kind::Amend, Some(_)) => bail!("amending requires exactly one selected path"),
        _ => None,
    };
    let tree = match kind {
        Kind::Spill => match selected_paths {
            Some((paths, selected_parent)) => {
                spill_paths_tree(&repo, old_tree, selected_parent.unwrap_or(parent_tree), paths)?
            }
            None => parent_tree,
        },
        Kind::Amend => {
            let index = repo.index_or_empty().or_raise(|| message("could not load the index"))?;
            if index
                .entries()
                .iter()
                .any(|entry| entry.stage() != gix::index::entry::Stage::Unconflicted)
            {
                bail!("cannot amend with unresolved index conflicts");
            }
            if let Some(path) = selected_amend_path {
                amend_path_tree(&repo, old_tree, path, &index)?
            } else if index_only || merge_replay {
                let index_tree = create::index_tree(&repo, &index)?;
                if index_tree == old_tree && !pending {
                    return Ok(None);
                }
                index_tree
            } else {
                let index_tree = create::index_tree(&repo, &index)?;
                if index_tree != old_tree {
                    index_tree
                } else {
                    let baseline = repo.find_tree(old_tree)?;
                    create::worktree_tree(&repo, &baseline)?
                }
            }
        }
    };
    if tree == old_tree && !pending {
        return Ok(None);
    }
    commit.tree = tree;
    let edit = rebase::Edit::Replace { target: head, commit };
    let signature = if review {
        rebase::Signature::Remove
    } else {
        rebase::Signature::RedoIfNeeded
    };
    let tree_mode = if review {
        rebase::Tree::LeaveAsIsAndMarkDescendants
    } else {
        rebase::Tree::LeaveAsIsAndMark
    };
    let performed = match selected_amend_path {
        Some(path) if pending_checkout == rebase::PendingCheckout::FinalizeEditedHead => {
            let mut paths = vec![path.path.clone()];
            if path.kind == ChangeKind::Renamed
                && let Some(source) = &path.source
            {
                paths.push(source.clone());
            }
            rebase::perform_resetting_index_paths_finalizing_pending_checkout_with_progress(
                &repo,
                graph,
                edit,
                signature,
                tree_mode,
                paths,
                &mut report,
            )?
        }
        Some(path) => {
            let mut paths = vec![path.path.clone()];
            if path.kind == ChangeKind::Renamed
                && let Some(source) = &path.source
            {
                paths.push(source.clone());
            }
            rebase::perform_resetting_index_paths_with_progress(
                &repo,
                graph,
                edit,
                signature,
                tree_mode,
                paths,
                &mut report,
            )?
        }
        _ if kind == Kind::Amend && pending_checkout == rebase::PendingCheckout::FinalizeEditedHead => {
            rebase::perform_finalizing_pending_checkout_with_progress(
                &repo,
                graph,
                edit,
                signature,
                tree_mode,
                &mut report,
            )?
        }
        _ => rebase::perform_with_progress(&repo, graph, edit, signature, tree_mode, None, &mut report)?,
    };
    let outcome = match performed {
        rebase::Perform::Conflict(conflict)
            if pending && kind == Kind::Amend && pending_checkout == rebase::PendingCheckout::FinalizeEditedHead =>
        {
            gix::error::ensure!(
                repo.try_find_reference(rebase::session::REF)?.is_none(),
                "the resolution encounters another conflict; use `tix rebase continue --materialize-conflicts` or continue in the TUI to accept it"
            );
            conflict.persist(rebase::CheckoutOptions::default())?
        }
        performed => performed.complete()?,
    };
    Ok(Some(outcome))
}

fn amend_path_tree(
    repo: &gix::Repository,
    commit_tree: ObjectId,
    change: &PathChange,
    index: &gix::index::File,
) -> Result<ObjectId> {
    gix::error::ensure!(
        !change.path.ends_with(b"/"),
        "cannot amend an untracked directory as one path; stage its files first"
    );
    match change.group {
        crate::ChangeGroup::Staged => {
            let index_tree = create::index_tree(repo, index)?;
            apply_path_from_tree(repo, commit_tree, index_tree, change)
        }
        crate::ChangeGroup::Unstaged => {
            let baseline = repo.find_tree(commit_tree)?;
            create::worktree_tree_with_changes(
                repo,
                &baseline,
                &crate::Changes {
                    paths: vec![change.clone()],
                    ..crate::Changes::default()
                },
            )
        }
        crate::ChangeGroup::Tree => bail!("a tree change cannot be amended from the worktree"),
    }
}

fn apply_path_from_tree(
    repo: &gix::Repository,
    commit_tree: ObjectId,
    source_tree: ObjectId,
    change: &PathChange,
) -> Result<ObjectId> {
    let mut editor = repo.find_tree(commit_tree)?.edit()?;
    if change.kind == ChangeKind::Renamed
        && let Some(source) = &change.source
    {
        editor.remove(source)?;
    }
    if change.kind == ChangeKind::Deleted {
        editor.remove(&change.path)?;
    } else {
        let source = repo.find_tree(source_tree)?;
        let entry = source
            .lookup_entry(
                change
                    .path
                    .split(|byte| *byte == b'/')
                    .map(|component| BStr::new(component).to_owned()),
            )?
            .ok_or_raise(|| message("the selected path is absent from its source tree"))?;
        editor.upsert(&change.path, entry.mode().kind(), entry.object_id())?;
    }
    Ok(editor.write()?.detach())
}

fn spill_paths_tree(
    repo: &gix::Repository,
    commit_tree: ObjectId,
    parent_tree: ObjectId,
    changes: &[PathChange],
) -> Result<ObjectId> {
    let parent = repo.find_tree(parent_tree)?;
    let mut editor = repo.find_tree(commit_tree)?.edit()?;
    // Remove first, as a removed path can be the directory of a restored one.
    for change in changes {
        if matches!(
            change.kind,
            ChangeKind::Added | ChangeKind::Renamed | ChangeKind::Copied
        ) {
            editor.remove(&change.path)?;
        }
    }
    for change in changes {
        match change.kind {
            ChangeKind::Added | ChangeKind::Copied => {}
            ChangeKind::Deleted | ChangeKind::Modified | ChangeKind::TypeChanged => {
                restore_path(&parent, &mut editor, &change.path)?;
            }
            ChangeKind::Renamed => {
                restore_path(
                    &parent,
                    &mut editor,
                    change
                        .source
                        .as_ref()
                        .ok_or_raise(|| message("a rename has no source path"))?,
                )?;
            }
            ChangeKind::Unmerged => bail!("cannot spill an unmerged path"),
        }
    }
    Ok(editor.write()?.detach())
}

fn restore_path(
    parent: &gix::Tree<'_>,
    editor: &mut gix::object::tree::Editor<'_>,
    path: &gix::bstr::BString,
) -> Result<()> {
    let entry = parent
        .lookup_entry(
            path.split(|byte| *byte == b'/')
                .map(|component| BStr::new(component).to_owned()),
        )?
        .ok_or_raise(|| message("the path is absent from the parent tree"))?;
    editor
        .upsert(path, entry.mode().kind(), entry.object_id())
        .or_raise(|| message("could not restore the path from the parent tree"))?;
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use std::path::Path;

    use gix::bstr::ByteSlice;

    use super::*;

    fn open(path: &Path) -> gix_testtools::Result<gix::Repository> {
        Ok(crate::test_repository::open_with(
            path,
            ["user.name=editor", "user.email=editor@example.com"],
        )?)
    }

    fn git(path: &Path, args: &[&str]) -> gix_testtools::Result<Vec<u8>> {
        let output = gix_testtools::git_command(path).args(args).output()?;
        if !output.status.success() {
            return Err(format!("git {} failed: {}", args.join(" "), output.stderr.to_str_lossy()).into());
        }
        Ok(output.stdout)
    }

    pub(crate) fn merge_conflict_fixture() -> gix_testtools::Result<(gix_testtools::tempfile::TempDir, rebase::Outcome)>
    {
        merge_replay_fixture(true)
    }

    pub(crate) fn merge_replay_fixture(
        eager: bool,
    ) -> gix_testtools::Result<(gix_testtools::tempfile::TempDir, rebase::Outcome)> {
        // The recorded merge chose `base` over `middle`. Replacing its parents with
        // `middle` and `tip` first conflicts while replaying the second parent; choosing
        // `tip` then conflicts again when combining that candidate with `middle`.
        let fixture = gix_testtools::scripted_fixture_writable("rebase_conflict.sh")?;
        let repo = open(fixture.path())?;
        let tip_commit_id = repo.head_id()?.detach();
        let middle_commit_id = repo.rev_parse_single("HEAD~1")?.detach();
        let base_commit_id = repo.rev_parse_single("HEAD~2")?.detach();
        let mut merge = repo.find_commit(base_commit_id)?.decode()?.into_owned()?;
        let other_blob_id = repo.write_blob(b"merge-only edit\n")?;
        merge.tree = repo
            .find_tree(merge.tree)?
            .edit()?
            .upsert("other", gix::objs::tree::EntryKind::Blob, other_blob_id)?
            .write()?
            .detach();
        merge.parents = [base_commit_id, middle_commit_id].into_iter().collect();
        merge.message = "recorded manual merge resolution".into();
        let merge_commit_id = repo.write_object(&merge)?.detach();
        repo.reference(
            "refs/heads/side-new",
            tip_commit_id,
            gix::refs::transaction::PreviousValue::MustNotExist,
            "keep the new side parent",
        )?;
        git(fixture.path(), &["reset", "--hard", &merge_commit_id.to_string()])?;
        if !eager {
            git(
                fixture.path(),
                &["checkout", "-q", "--detach", &base_commit_id.to_string()],
            )?;
        }
        let graph = super::super::loaded_graph(&repo)?;
        let main: gix::refs::FullName = "refs/heads/main".try_into()?;
        let plan = rebase::Plan {
            base: base_commit_id,
            scope: vec![merge_commit_id],
            steps: vec![rebase::PlanStep {
                parents: vec![
                    rebase::PlanParent::Existing(middle_commit_id),
                    rebase::PlanParent::Existing(tip_commit_id),
                ],
                commit: rebase::PlanCommit::Pick(merge_commit_id),
                squash: Vec::new(),
            }],
            checkout: eager.then_some(rebase::PlanCheckout {
                target: rebase::PlanParent::Step(0),
                reference: Some(main.clone()),
            }),
            expected_refs: vec![rebase::PlanRef {
                name: main,
                old: Some(merge_commit_id),
                source: merge_commit_id,
                destination: rebase::RefDestination::Step(0),
                editable: true,
            }],
            eager: Vec::new(),
            selection: Some(rebase::PlanParent::Step(0)),
        };
        let outcome = match rebase::perform_plan(&repo, &graph, plan)? {
            rebase::PlanPerform::Conflict(conflict) if eager => {
                conflict.into_conflict().persist(rebase::CheckoutOptions::default())?
            }
            rebase::PlanPerform::Complete(outcome) if !eager => outcome,
            _ => return Err("independent changes to the recorded merge conflict only when replayed eagerly".into()),
        };
        if !eager {
            git(fixture.path(), &["checkout", "-q", "main"])?;
        }
        Ok((fixture, outcome))
    }

    #[test]
    fn amending_an_unchanged_lazy_merge_replays_every_parent_before_accepting_a_resolution() -> gix_testtools::Result {
        let (fixture, _) = merge_replay_fixture(false)?;
        let repo = open(fixture.path())?;
        let graph = super::super::loaded_graph(&repo)?;
        let outcome =
            amend_index_reporting(repo, &graph)?.ok_or_raise(|| message("amend replays the unchanged lazy merge"))?;
        let commit_id = outcome
            .selected
            .ok_or_raise(|| message("the first replay conflict is selected"))?;
        let repo = open(fixture.path())?;
        let commit = repo.find_commit(commit_id)?.decode()?.into_owned()?;
        let checkpoint_commit_id =
            rebase::replay_checkpoint(&commit)?.ok_or_raise(|| message("the merge retains its completed phases"))?;
        assert_eq!(
            git(fixture.path(), &["show", &format!("{checkpoint_commit_id}:file")])?,
            b"middle\n",
            "an untouched lazy baseline is not mistaken for a first-parent resolution"
        );
        std::fs::write(fixture.path().join("file"), "tip\n")?;
        git(fixture.path(), &["add", "file"])?;
        let graph = super::super::loaded_graph(&repo)?;
        let outcome = amend_index_reporting(repo, &graph)?
            .ok_or_raise(|| message("the first actual resolution advances the merge"))?;
        let repo = open(fixture.path())?;
        assert!(
            rebase::is_pending(
                &repo
                    .find_commit(
                        outcome
                            .selected
                            .ok_or_raise(|| message("the combine conflict is selected"))?
                    )?
                    .decode()?
                    .into_owned()?
            ),
            "the first parent's preserved update still conflicts with the second candidate"
        );
        Ok(())
    }

    #[test]
    fn editing_a_lazy_merge_requires_materializing_its_replay_first() -> gix_testtools::Result {
        let (fixture, _) = merge_replay_fixture(false)?;
        std::fs::write(fixture.path().join("file"), "unmaterialized edit\n")?;
        git(fixture.path(), &["add", "file"])?;
        let before = gix_testtools::repository::snapshot(fixture.path())?;
        let repo = open(fixture.path())?;
        let graph = super::super::loaded_graph(&repo)?;
        let err = match amend_index_reporting(repo, &graph) {
            Ok(_) => return Err("a lazy merge's edits cannot be interpreted as a conflict resolution".into()),
            Err(err) => err,
        };
        assert!(
            err.to_string().contains("time-travel"),
            "the diagnostic explains how to materialize the lazy merge: {err:#}"
        );
        assert_eq!(
            gix_testtools::repository::snapshot(fixture.path())?,
            before,
            "rejected edits leave repository state intact"
        );
        Ok(())
    }

    #[test]
    fn amend_resumes_each_merge_phase_before_finalizing() -> gix_testtools::Result {
        let (fixture, accepted) = merge_conflict_fixture()?;
        let repo = open(fixture.path())?;
        let pending_commit_id = accepted
            .selected
            .ok_or_raise(|| message("the first conflict is selected"))?;
        let parents = repo.find_commit(pending_commit_id)?.decode()?.into_owned()?.parents;
        std::fs::write(fixture.path().join("file"), "tip\n")?;
        git(fixture.path(), &["add", "file"])?;
        let graph = super::super::loaded_graph(&repo)?;
        let next = amend_index_reporting(repo, &graph)?
            .ok_or_raise(|| message("the staged parent-phase resolution advances replay"))?;
        let next_commit_id = next.selected.ok_or_raise(|| message("the next conflict is selected"))?;
        let repo = open(fixture.path())?;
        let next_commit = repo.find_commit(next_commit_id)?.decode()?.into_owned()?;
        assert!(
            rebase::is_pending(&next_commit),
            "the combine-phase conflict stays pending"
        );
        assert_eq!(
            next_commit.parents.as_slice(),
            parents.as_slice(),
            "every stage keeps the intended final ordered parents"
        );
        assert!(
            repo.open_index()?
                .entries()
                .iter()
                .any(|entry| entry.stage() != gix::index::entry::Stage::Unconflicted),
            "amend materializes real index conflict stages for the next replay phase"
        );

        std::fs::write(fixture.path().join("file"), "resolved\n")?;
        git(fixture.path(), &["add", "file"])?;
        let graph = super::super::loaded_graph(&repo)?;
        let final_outcome = amend_index_reporting(repo, &graph)?
            .ok_or_raise(|| message("the final stage resolution completes replay"))?;
        let final_commit_id = final_outcome
            .selected
            .ok_or_raise(|| message("the finalized merge is selected"))?;
        let repo = open(fixture.path())?;
        let final_commit = repo.find_commit(final_commit_id)?.decode()?.into_owned()?;
        assert!(
            !rebase::is_pending(&final_commit),
            "only the final stage clears replay metadata"
        );
        assert_eq!(
            final_commit.parents.as_slice(),
            parents.as_slice(),
            "the finalized merge retains both parents"
        );
        assert_eq!(
            git(fixture.path(), &["show", "HEAD:file"])?,
            b"resolved\n",
            "the final resolution is recorded"
        );
        Ok(())
    }

    #[test]
    fn an_unchanged_merge_resolution_uses_the_index_and_leaves_unstaged_changes_alone() -> gix_testtools::Result {
        let (fixture, _) = merge_conflict_fixture()?;
        git(fixture.path(), &["read-tree", "HEAD"])?;
        std::fs::write(fixture.path().join("file"), "base\n")?;
        std::fs::write(fixture.path().join("other"), "unrelated worktree edit\n")?;
        let repo = open(fixture.path())?;
        let graph = super::super::loaded_graph(&repo)?;
        let outcome = amend_reporting(repo, &graph)?
            .ok_or_raise(|| message("an all-ours stage resolution still advances replay"))?;
        let commit_id = outcome
            .selected
            .ok_or_raise(|| message("the finalized merge is selected"))?;
        let repo = open(fixture.path())?;
        assert!(
            !rebase::is_pending(&repo.find_commit(commit_id)?.decode()?.into_owned()?),
            "the unchanged candidate combines with the already replayed first parent"
        );
        assert_eq!(
            git(fixture.path(), &["show", "HEAD:file"])?,
            b"middle\n",
            "the first parent's update is retained"
        );
        assert_eq!(
            git(fixture.path(), &["show", "HEAD:other"])?,
            b"merge-only edit\n",
            "the staged resolution preserves the recorded merge-only edit"
        );
        assert_eq!(
            std::fs::read(fixture.path().join("other"))?,
            b"unrelated worktree edit\n",
            "unstaged content is not used to resolve the pending merge"
        );
        Ok(())
    }

    #[test]
    fn amend_prefers_the_index_and_leaves_worktree_files_alone() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("create_commit.sh")?;
        let repo = open(fixture.path())?;
        let old = repo.head_id()?.detach();
        let graph = super::super::loaded_graph(&repo)?;
        let new = amend_index(repo, &graph)?.expect("staged changes amend HEAD");
        assert_ne!(new, old);
        assert_eq!(std::fs::read(fixture.path().join("tracked"))?, b"unstaged\n");
        assert_eq!(git(fixture.path(), &["show", "HEAD:tracked"])?, b"staged\n");
        assert!(
            git(fixture.path(), &["diff", "--cached", "--name-only"])?.is_empty(),
            "the index follows the amended commit"
        );
        let commit = open(fixture.path())?.find_commit(new)?.decode()?.into_owned()?;
        assert!(
            !super::super::rebase::is_pending(&commit),
            "an unsigned amended commit already has its final tree and parent"
        );
        Ok(())
    }

    #[test]
    fn signed_worktree_amend_is_finalized_immediately() -> gix_testtools::Result {
        if !gix_testtools::signature::program_available("ssh-keygen") {
            return Ok(());
        }
        let (_key_home, key) = gix_testtools::signature::ssh_private_key()?;
        let fixture = gix_testtools::scripted_fixture_writable("create_commit.sh")?;
        git(fixture.path(), &["reset", "-q", "HEAD", "--", "tracked"])?;
        let repo = crate::test_repository::open_with(
            fixture.path(),
            [
                "user.name=editor".to_owned(),
                "user.email=editor@example.com".to_owned(),
                "commit.gpgSign=true".to_owned(),
                "gpg.format=ssh".to_owned(),
                format!("user.signingKey={}", key.display()),
                format!(
                    "gpg.ssh.allowedSignersFile={}",
                    gix_testtools::signature::fixture("ssh-allowed-signers").display()
                ),
            ],
        )?;
        let old = repo.head_id()?.detach();
        let signed = repo.find_commit(old)?.decode()?.sign(
            repo.commit_signing_options_if_enabled()?
                .expect("commit signing is configured"),
        )?;
        let signed = repo.write_object(&signed)?.detach();
        repo.find_reference("refs/heads/main")?
            .set_target_id(signed, "prepare signed worktree amend")?;
        let graph = super::super::loaded_graph(&repo)?;

        let amended = perform(repo.clone(), &graph, Kind::Amend, None)?.expect("the worktree change amends HEAD");
        assert_eq!(repo.head_id()?, amended, "HEAD follows the amended commit");
        assert!(
            git(fixture.path(), &["diff", "--cached", "--name-only"])?.is_empty(),
            "the amended index is clean"
        );
        assert!(
            git(fixture.path(), &["diff", "--name-only"])?.is_empty(),
            "the amended worktree is clean"
        );
        let commit = repo.find_commit(amended)?;
        assert!(
            !super::super::rebase::is_pending(&commit.decode()?.into_owned()?),
            "the checked-out amended commit needs no later replay"
        );
        assert!(
            commit
                .verify_signature()?
                .expect("the amended commit is signed")
                .is_valid(),
            "the amended commit receives a valid configured signature"
        );
        Ok(())
    }

    #[test]
    fn index_only_amend_does_not_fall_back_to_worktree_changes() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("create_commit.sh")?;
        git(fixture.path(), &["reset", "-q", "HEAD", "--", "tracked"])?;
        let repo = open(fixture.path())?;
        let old = repo.head_id()?.detach();
        let graph = super::super::loaded_graph(&repo)?;

        assert!(amend_index(repo, &graph)?.is_none(), "an unchanged index is a no-op");
        let repo = open(fixture.path())?;
        assert_eq!(repo.head_id()?, old, "HEAD remains unchanged");
        assert!(
            git(fixture.path(), &["diff", "--cached", "--name-only"])?.is_empty(),
            "the index remains clean"
        );
        assert_eq!(
            git(fixture.path(), &["diff", "--name-only"])?,
            b"tracked\n",
            "worktree-only changes remain uncommitted"
        );
        Ok(())
    }

    #[test]
    fn index_only_amend_finalizes_a_pending_commit_even_when_its_tree_is_unchanged() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        let repo = open(fixture.path())?;
        let old = repo.head_id()?.detach();
        let mut commit = repo.find_commit(old)?.decode()?.into_owned()?;
        let parent = commit.parents.first().copied().expect("the fixture HEAD has a parent");
        commit
            .extra_headers
            .push(("tix-rebase-parent".into(), parent.to_string().into()));
        let pending = repo.write_object(&commit)?.detach();
        repo.find_reference("refs/heads/main")?
            .set_target_id(pending, "prepare pending amend")?;
        let graph = super::super::loaded_graph(&repo)?;

        let finalized = amend_index(repo, &graph)?.expect("a pending commit must be finalized");
        let repo = open(fixture.path())?;
        assert_eq!(repo.head_id()?, finalized);
        assert!(
            !super::super::rebase::is_pending(&repo.find_commit(finalized)?.decode()?.into_owned()?),
            "an all-ours resolution removes the pending marker"
        );
        Ok(())
    }

    #[test]
    fn pending_path_amend_updates_the_index_even_when_the_commit_tree_is_unchanged() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        std::fs::write(fixture.path().join("base"), b"staged base\n")?;
        std::fs::write(fixture.path().join("other"), b"unrelated staging\n")?;
        git(fixture.path(), &["add", "base", "other"])?;
        std::fs::write(fixture.path().join("base"), b"base\n")?;
        let repo = open(fixture.path())?;
        let old_commit_id = repo.head_id()?.detach();
        let mut commit = repo.find_commit(old_commit_id)?.decode()?.into_owned()?;
        let old_tree_id = commit.tree;
        let parent_commit_id = commit.parents.first().copied().expect("the fixture HEAD has a parent");
        commit
            .extra_headers
            .push(("tix-rebase-parent".into(), parent_commit_id.to_string().into()));
        let pending_commit_id = repo.write_object(&commit)?.detach();
        repo.find_reference("refs/heads/main")?
            .set_target_id(pending_commit_id, "prepare pending path amend")?;
        let worktree = gix_testtools::repository::snapshot(fixture.path())?.worktree;
        let graph = super::super::loaded_graph(&repo)?;
        let selected = PathChange {
            kind: ChangeKind::Modified,
            group: crate::ChangeGroup::Unstaged,
            source: None,
            path: "base".into(),
            lines: None,
        };

        let finalized_commit_id = perform_with_changes(
            repo.clone(),
            &graph,
            Kind::Amend,
            Some((std::slice::from_ref(&selected), None)),
            rebase::PendingCheckout::FinalizeEditedHead,
            |_| {},
        )?
        .ok_or_raise(|| message("the selected path finalizes the pending commit"))?
        .selected
        .ok_or_raise(|| message("the finalized commit remains selected"))?;
        let finalized = repo.find_commit(finalized_commit_id)?.decode()?.into_owned()?;
        assert_eq!(
            finalized.tree, old_tree_id,
            "the selected worktree path restores content already present in the commit"
        );
        assert!(
            !rebase::is_pending(&finalized),
            "the amendment finalizes the pending HEAD"
        );
        assert_eq!(
            git(fixture.path(), &["show", ":base"])?,
            b"base\n",
            "explicit path amendment synchronizes its index entry with the committed worktree content"
        );
        assert_eq!(
            git(fixture.path(), &["diff", "--cached", "--name-only"])?,
            b"other\n",
            "only the selected path is consumed"
        );
        assert_eq!(
            git(fixture.path(), &["show", ":other"])?,
            b"unrelated staging\n",
            "unrelated staged contents remain available"
        );
        assert_eq!(
            gix_testtools::repository::snapshot(fixture.path())?.worktree,
            worktree,
            "finalizing the selected path leaves all worktree contents intact"
        );
        Ok(())
    }

    #[test]
    fn non_resolving_amend_rejects_a_pending_head() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        let repo = open(fixture.path())?;
        let old = repo.head_id()?.detach();
        let mut commit = repo.find_commit(old)?.decode()?.into_owned()?;
        let parent = commit.parents.first().copied().expect("the fixture HEAD has a parent");
        commit
            .extra_headers
            .push(("tix-rebase-parent".into(), parent.to_string().into()));
        let pending = repo.write_object(&commit)?.detach();
        repo.find_reference("refs/heads/main")?
            .set_target_id(pending, "prepare an externally checked-out pending commit")?;
        let graph = super::super::loaded_graph(&repo)?;

        let err = match perform(repo, &graph, Kind::Amend, None) {
            Ok(_) => return Err("a non-resolving amend must not resolve an arbitrary pending HEAD".into()),
            Err(err) => err,
        };
        assert!(err.to_string().contains("time-travel to HEAD"), "{err:#}");
        assert_eq!(open(fixture.path())?.head_id()?, pending);
        Ok(())
    }

    #[test]
    fn amend_preserves_pending_history_behind_a_final_parent() -> gix::error::TestResult {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        let repo = open(fixture.path())?;
        let mut parent = repo
            .find_commit(repo.rev_parse_single("HEAD~1")?)?
            .decode()?
            .into_owned()?;
        let mut pending = parent.clone();
        pending
            .extra_headers
            .push(("tix-rebase-parent".into(), pending.parents[0].to_string().into()));
        let pending_commit_id = repo.write_object(&pending)?.detach();
        parent.parents = [pending_commit_id].into_iter().collect();
        let parent_commit_id = repo.write_object(&parent)?.detach();
        let mut tip = repo.head_commit()?.decode()?.into_owned()?;
        tip.parents = [parent_commit_id].into_iter().collect();
        let tip_commit_id = repo.write_object(&tip)?.detach();
        repo.find_reference("refs/heads/main")?
            .set_target_id(tip_commit_id, "prepare a final checkout above older pending history")?;
        std::fs::write(fixture.path().join("tip"), b"amended\n")?;
        git(fixture.path(), &["add", "tip"])?;
        let graph = super::super::loaded_graph(&repo)?;

        let amended = amend_index(repo, &graph)?
            .ok_or_raise(|| message("an amend must succeed above the unchanged final parent"))?;
        let repo = open(fixture.path())?;
        let commit = repo.find_commit(amended)?.decode()?.into_owned()?;
        assert_eq!(
            commit.parents.as_slice(),
            &[parent_commit_id],
            "the amend keeps the recorded parent"
        );
        assert_ne!(commit.tree, tip.tree, "the staged content reaches the amended commit");
        assert!(!rebase::is_pending(&commit), "the amended commit is finalized");
        Ok(())
    }

    #[test]
    fn amend_rejects_an_unmarked_head_above_pending_ancestry() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        let repo = open(fixture.path())?;
        let old_tip = repo.head_id()?.detach();
        let middle = repo.rev_parse_single("HEAD~1")?.detach();
        let base = repo.rev_parse_single("HEAD~2")?.detach();
        let mut pending = repo.find_commit(middle)?.decode()?.into_owned()?;
        pending
            .extra_headers
            .push(("tix-rebase-parent".into(), base.to_string().into()));
        let pending = repo.write_object(&pending)?.detach();
        let mut tip = repo.find_commit(old_tip)?.decode()?.into_owned()?;
        tip.parents = [pending].into_iter().collect();
        let tip = repo.write_object(&tip)?.detach();
        repo.find_reference("refs/heads/main")?
            .set_target_id(tip, "prepare pending checkout ancestry")?;
        std::fs::write(fixture.path().join("tip"), b"amended\n")?;
        git(fixture.path(), &["add", "tip"])?;
        let before = gix_testtools::repository::snapshot(fixture.path())?;
        let graph = super::super::loaded_graph(&repo)?;

        let err = match amend_reporting(repo, &graph) {
            Ok(_) => return Err("amend must not preserve pending checkout ancestry".into()),
            Err(err) => err,
        };
        assert!(err.to_string().contains("time-travel to HEAD"), "{err:#}");
        assert_eq!(gix_testtools::repository::snapshot(fixture.path())?, before);
        Ok(())
    }

    fn assert_review_amend_does_not_cross_pending_base(index_only: bool) -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        let repo = open(fixture.path())?;
        let reviewed = repo.head_id()?.detach();
        let middle = repo.rev_parse_single("HEAD~1")?.detach();
        let base = repo.rev_parse_single("HEAD~2")?.detach();
        let mut pending = repo.find_commit(middle)?.decode()?.into_owned()?;
        pending
            .extra_headers
            .push(("tix-rebase-parent".into(), base.to_string().into()));
        let pending = repo.write_object(&pending)?.detach();
        let mut review = repo.find_commit(middle)?.decode()?.into_owned()?;
        review.parents = [pending].into_iter().collect();
        review.message = "review".into();
        review.extra_headers.clear();
        review
            .extra_headers
            .push(("tix-rebase".into(), "onto refs/worktree/tix/review/1".into()));
        let review = repo.write_object(&review)?.detach();
        repo.reference(
            "refs/worktree/tix/review/1",
            reviewed,
            gix::refs::transaction::PreviousValue::MustNotExist,
            "prepare active review",
        )?;
        drop(repo);
        git(fixture.path(), &["checkout", "-q", "--detach", &review.to_string()])?;
        std::fs::write(fixture.path().join("middle"), b"reviewed\n")?;
        git(fixture.path(), &["add", "middle"])?;

        let repo = open(fixture.path())?;
        let graph = super::super::loaded_graph(&repo)?;
        let amended = if index_only {
            amend_index(repo, &graph)?
        } else {
            perform(repo, &graph, Kind::Amend, None)?
        }
        .expect("staged review changes amend HEAD");
        let repo = open(fixture.path())?;
        let amended_commit = repo.find_commit(amended)?.decode()?.into_owned()?;
        assert_eq!(
            amended_commit.parents.first().copied(),
            Some(pending),
            "amending the review does not rewrite its pending base"
        );
        assert!(
            super::super::review::is_review(&amended_commit),
            "amending preserves the review identity"
        );
        assert!(
            super::super::rebase::is_pending(&repo.find_commit(pending)?.decode()?.into_owned()?),
            "the unrelated pending base remains lazy"
        );
        assert_eq!(git(fixture.path(), &["show", "HEAD:middle"])?, b"reviewed\n");
        Ok(())
    }

    #[test]
    fn review_amend_does_not_cross_its_boundary_when_checking_pending_ancestry() -> gix_testtools::Result {
        assert_review_amend_does_not_cross_pending_base(false)
    }

    #[test]
    fn index_only_review_amend_does_not_cross_its_pending_base() -> gix_testtools::Result {
        assert_review_amend_does_not_cross_pending_base(true)
    }

    #[test]
    fn amending_one_worktree_path_preserves_unrelated_staging() -> gix_testtools::Result {
        for (group, expected) in [
            (crate::ChangeGroup::Staged, b"staged\n".as_slice()),
            (crate::ChangeGroup::Unstaged, b"unstaged\n".as_slice()),
        ] {
            let fixture = gix_testtools::scripted_fixture_writable("create_commit.sh")?;
            std::fs::write(fixture.path().join("other"), "other\n")?;
            git(fixture.path(), &["add", "other"])?;
            let repo = open(fixture.path())?;
            let graph = super::super::loaded_graph(&repo)?;
            let selected = PathChange {
                kind: ChangeKind::Modified,
                group,
                source: None,
                path: "tracked".into(),
                lines: None,
            };
            let new = perform(repo, &graph, Kind::Amend, Some((std::slice::from_ref(&selected), None)))?
                .expect("the selected path changes HEAD");
            assert_eq!(git(fixture.path(), &["show", &format!("{new}:tracked")])?, expected);
            assert_eq!(
                git(fixture.path(), &["diff", "--cached", "--name-only"])?,
                b"other\n",
                "an unrelated addition remains staged"
            );
            assert_eq!(std::fs::read(fixture.path().join("tracked"))?, b"unstaged\n");
            let unstaged = git(fixture.path(), &["diff", "--name-only"])?;
            if group == crate::ChangeGroup::Staged {
                assert_eq!(unstaged, b"tracked\n", "the worktree-only delta remains");
            } else {
                assert!(unstaged.is_empty(), "the amended worktree version becomes clean");
            }
        }
        Ok(())
    }

    #[test]
    fn scoped_amend_rejects_collapsed_directories() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("create_commit.sh")?;
        std::fs::create_dir_all(fixture.path().join("target/debug"))?;
        std::fs::write(fixture.path().join("target/debug/artifact"), "build output\n")?;
        let before = gix_testtools::repository::snapshot(fixture.path())?;
        let repo = open(fixture.path())?;
        let graph = super::super::loaded_graph(&repo)?;
        let selected = PathChange {
            kind: ChangeKind::Added,
            group: crate::ChangeGroup::Unstaged,
            source: None,
            path: "target/".into(),
            lines: None,
        };

        let error = perform(repo, &graph, Kind::Amend, Some((std::slice::from_ref(&selected), None)))
            .expect_err("a collapsed directory cannot be amended as one file");

        assert!(
            error.to_string().contains("stage its files first"),
            "the error explains how to amend the directory"
        );
        assert_eq!(
            gix_testtools::repository::snapshot(fixture.path())?,
            before,
            "the repository remains unchanged"
        );
        Ok(())
    }

    #[test]
    fn scoped_amend_rolls_back_if_the_index_cannot_be_locked() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("create_commit.sh")?;
        let repo = open(fixture.path())?;
        let old = repo.head_id()?.detach();
        let index_before = std::fs::read(repo.index_path())?;
        let graph = super::super::loaded_graph(&repo)?;
        let selected = PathChange {
            kind: ChangeKind::Modified,
            group: crate::ChangeGroup::Staged,
            source: None,
            path: "tracked".into(),
            lines: None,
        };
        std::fs::write(fixture.path().join(".git/index.lock"), "locked")?;
        let err = perform(repo, &graph, Kind::Amend, Some((std::slice::from_ref(&selected), None)))
            .expect_err("an index lock prevents the amend");
        assert!(format!("{err:#}").contains("selected index paths"));
        let repo = open(fixture.path())?;
        assert_eq!(repo.head_id()?, old, "the rewritten ref is rolled back");
        assert_eq!(
            std::fs::read(repo.index_path())?,
            index_before,
            "the original index is restored"
        );
        Ok(())
    }

    #[test]
    fn scoped_amend_synchronizes_changed_index_paths() -> gix_testtools::Result {
        for kind in [
            ChangeKind::Added,
            ChangeKind::Deleted,
            ChangeKind::Renamed,
            ChangeKind::Copied,
        ] {
            let fixture = gix_testtools::scripted_fixture_writable("create_commit.sh")?;
            git(
                fixture.path(),
                &["restore", "--source=HEAD", "--staged", "--worktree", "tracked"],
            )?;
            std::fs::write(fixture.path().join("other"), "other\n")?;
            git(fixture.path(), &["add", "other"])?;
            let (path, source) = match kind {
                ChangeKind::Added => {
                    std::fs::write(fixture.path().join("added"), "added\n")?;
                    git(fixture.path(), &["add", "added"])?;
                    ("added", None)
                }
                ChangeKind::Deleted => {
                    std::fs::remove_file(fixture.path().join("tracked"))?;
                    git(fixture.path(), &["add", "-u", "tracked"])?;
                    ("tracked", None)
                }
                ChangeKind::Renamed => {
                    git(fixture.path(), &["mv", "tracked", "renamed"])?;
                    ("renamed", Some("tracked"))
                }
                ChangeKind::Copied => {
                    std::fs::copy(fixture.path().join("tracked"), fixture.path().join("copied"))?;
                    git(fixture.path(), &["add", "copied"])?;
                    ("copied", Some("tracked"))
                }
                _ => unreachable!("the test lists only path-shape changes"),
            };
            let repo = open(fixture.path())?;
            let graph = super::super::loaded_graph(&repo)?;
            let selected = PathChange {
                kind,
                group: crate::ChangeGroup::Staged,
                source: source.map(Into::into),
                path: path.into(),
                lines: None,
            };
            let new = perform(repo, &graph, Kind::Amend, Some((std::slice::from_ref(&selected), None)))?
                .expect("the selected path changes HEAD");
            let repo = open(fixture.path())?;
            let tree = repo.find_commit(new)?.tree()?;
            assert_eq!(
                tree.lookup_entry([path])?.is_some(),
                kind != ChangeKind::Deleted,
                "the destination follows the selected change"
            );
            if kind == ChangeKind::Renamed
                && let Some(source) = source
            {
                assert!(tree.lookup_entry([source])?.is_none(), "the renamed source is removed");
            } else if kind == ChangeKind::Copied {
                assert!(
                    tree.lookup_entry(["tracked"])?.is_some(),
                    "the copied source is retained"
                );
            }
            assert_eq!(
                git(fixture.path(), &["diff", "--cached", "--name-only"])?,
                b"other\n",
                "the unrelated addition remains staged"
            );
        }
        Ok(())
    }

    #[test]
    fn spill_moves_the_tip_tree_change_to_the_worktree() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        let repo = open(fixture.path())?;
        let old = repo.head_id()?.detach();
        let parent_tree = repo
            .find_commit(old)?
            .parent_ids()
            .next()
            .expect("tip has parent")
            .object()?
            .peel_to_tree()?
            .id;
        let graph = super::super::loaded_graph(&repo)?;
        let new = perform(repo, &graph, Kind::Spill, None)?.expect("the tip introduces changes");
        let repo = open(fixture.path())?;
        assert_eq!(repo.find_commit(new)?.tree_id()?, parent_tree);
        assert_eq!(
            std::fs::read(fixture.path().join("tip"))?,
            b"tip\n",
            "worktree content survives"
        );
        assert!(
            git(fixture.path(), &["diff", "--cached", "--name-only"])?.is_empty(),
            "the index follows the spilled commit"
        );
        assert_eq!(git(fixture.path(), &["status", "--short"])?, b"?? tip\n");
        let graph = super::super::loaded_graph(&repo)?;
        assert_eq!(
            perform(repo, &graph, Kind::Spill, None)?,
            None,
            "an empty spill is a no-op"
        );
        Ok(())
    }

    #[test]
    fn spilling_a_root_uses_the_empty_tree() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("create_commit.sh")?;
        let repo = open(fixture.path())?;
        let graph = super::super::loaded_graph(&repo)?;
        let new = perform(repo, &graph, Kind::Spill, None)?.expect("the root has a non-empty tree");
        let repo = open(fixture.path())?;
        assert_eq!(repo.find_commit(new)?.tree_id()?, repo.empty_tree().id);
        assert!(
            git(fixture.path(), &["diff", "--cached", "--name-only"])?.is_empty(),
            "the root spill resets the index to empty"
        );
        assert_eq!(std::fs::read(fixture.path().join("tracked"))?, b"unstaged\n");
        Ok(())
    }

    #[test]
    fn spilling_one_path_keeps_the_other_commit_changes() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        std::fs::write(fixture.path().join("other"), "other\n")?;
        git(fixture.path(), &["add", "other"])?;
        git(fixture.path(), &["commit", "--amend", "--no-edit"])?;
        let repo = open(fixture.path())?;
        let graph = super::super::loaded_graph(&repo)?;
        let selected = PathChange {
            kind: ChangeKind::Added,
            group: crate::ChangeGroup::Tree,
            source: None,
            path: "tip".into(),
            lines: None,
        };
        let new = perform(repo, &graph, Kind::Spill, Some((std::slice::from_ref(&selected), None)))?
            .expect("the selected path can be spilled");
        let repo = open(fixture.path())?;
        let tree = repo.find_commit(new)?.tree()?;
        assert!(
            tree.lookup_entry(["other"])?.is_some(),
            "the unselected addition remains committed"
        );
        assert!(
            tree.lookup_entry(["tip"])?.is_none(),
            "the selected addition is spilled"
        );
        assert_eq!(std::fs::read(fixture.path().join("tip"))?, b"tip\n");
        assert_eq!(git(fixture.path(), &["status", "--short"])?, b"?? tip\n");
        Ok(())
    }

    #[test]
    fn spilling_a_directory_replaced_by_a_file_does_not_depend_on_path_order() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_read_only("rebase_edit.sh")?;
        let repo = open(&fixture)?.with_object_memory();
        let tree = |paths: &[&str]| -> gix_testtools::Result<ObjectId> {
            let mut editor = repo.empty_tree().edit()?;
            for path in paths {
                editor.upsert(*path, gix::objs::tree::EntryKind::Blob, repo.write_blob(path)?)?;
            }
            Ok(editor.write()?.detach())
        };
        let parent = tree(&["dir/x", "dir/y"])?;
        let commit = tree(&["dir"])?;
        let mut changes = crate::load_tree_changes_without_lines(
            &repo,
            Some(&repo.find_tree(parent)?),
            &repo.find_tree(commit)?,
            None,
        )?
        .paths;
        for _ in 0..2 {
            assert_eq!(
                spill_paths_tree(&repo, commit, parent, &changes)?,
                parent,
                "the directory is back with all its files"
            );
            changes.reverse();
        }
        Ok(())
    }

    #[test]
    fn spilling_one_path_finalizes_a_signed_commit_and_allows_follow_up() -> gix_testtools::Result {
        if !gix_testtools::signature::program_available("ssh-keygen") {
            return Ok(());
        }
        let (_key_home, key) = gix_testtools::signature::ssh_private_key()?;
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        std::fs::write(fixture.path().join("other"), "other\n")?;
        git(fixture.path(), &["add", "other"])?;
        git(fixture.path(), &["commit", "--amend", "--no-edit"])?;
        let repo = crate::test_repository::open_with(
            fixture.path(),
            [
                "user.name=editor".to_owned(),
                "user.email=editor@example.com".to_owned(),
                "commit.gpgSign=true".to_owned(),
                "gpg.format=ssh".to_owned(),
                format!("user.signingKey={}", key.display()),
                format!(
                    "gpg.ssh.allowedSignersFile={}",
                    gix_testtools::signature::fixture("ssh-allowed-signers").display()
                ),
            ],
        )?;
        let old = repo.head_id()?.detach();
        let signed = repo.find_commit(old)?.decode()?.sign(
            repo.commit_signing_options_if_enabled()?
                .expect("commit signing is configured"),
        )?;
        let signed = repo.write_object(&signed)?.detach();
        repo.find_reference("refs/heads/main")?
            .set_target_id(signed, "prepare signed path spill")?;
        let graph = super::super::loaded_graph(&repo)?;
        let selected = PathChange {
            kind: ChangeKind::Added,
            group: crate::ChangeGroup::Tree,
            source: None,
            path: "tip".into(),
            lines: None,
        };

        let partially_spilled = perform(
            repo.clone(),
            &graph,
            Kind::Spill,
            Some((std::slice::from_ref(&selected), None)),
        )?
        .expect("the first path can be spilled");
        let commit = repo.find_commit(partially_spilled)?;
        assert!(
            !super::super::rebase::is_pending(&commit.decode()?.into_owned()?),
            "the directly spilled commit needs no later replay"
        );
        assert!(
            commit
                .verify_signature()?
                .expect("the partially spilled commit is signed")
                .is_valid(),
            "the partially spilled commit receives a valid configured signature"
        );
        assert!(
            commit.tree()?.lookup_entry(["other"])?.is_some(),
            "the unselected addition remains committed"
        );
        drop(commit);

        let graph = super::super::loaded_graph(&repo)?;
        assert!(
            perform(repo, &graph, Kind::Spill, None)?.is_some(),
            "the finalized partial spill permits a follow-up edit"
        );
        Ok(())
    }
}
