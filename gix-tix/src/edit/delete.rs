use std::{io::Write, path::Path};

use gix::{
    ObjectId, Result,
    bstr::ByteSlice,
    error::{OptionExt, ResultExt, bail, message},
};

use super::rebase;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Mode {
    Delete,
    Erase,
}

impl Mode {
    pub(crate) fn verb(self) -> &'static str {
        match self {
            Self::Delete => "delete",
            Self::Erase => "erase",
        }
    }
}

pub(crate) struct Outcome {
    pub selected: Option<ObjectId>,
    pub notice: Option<String>,
    pub cancelled_review: bool,
    pub review_return: Option<gix::refs::FullName>,
    pub ref_changes: Vec<super::undo::RefChange>,
}

pub(crate) enum Perform {
    Complete(Outcome),
    Conflict(Conflict),
}

#[cfg(test)]
impl Perform {
    fn complete(self) -> Result<Outcome> {
        match self {
            Perform::Complete(outcome) => Ok(outcome),
            Perform::Conflict(_) => bail!("deleting the commit would cause a merge conflict"),
        }
    }
}

pub(crate) struct Conflict {
    rebase: rebase::Conflict,
}

impl Conflict {
    pub(crate) fn into_rebase(self) -> rebase::Conflict {
        self.rebase
    }
}

#[cfg(test)]
#[tracing::instrument(skip_all, fields(commit_id = %id))]
pub(crate) fn perform(repo: gix::Repository, graph: &crate::history::HistoryGraph, id: ObjectId) -> Result<Outcome> {
    perform_conflict(repo, graph, id, Mode::Delete, |_| {})?.complete()
}

#[tracing::instrument(skip_all, fields(commit_id = %id))]
pub(crate) fn perform_conflict(
    repo: gix::Repository,
    graph: &crate::history::HistoryGraph,
    id: ObjectId,
    mode: Mode,
    report: impl FnMut(rebase::Progress),
) -> Result<Perform> {
    gix::error::ensure!(
        graph.is_in_edit_scope(id) && !graph.is_read_only(id),
        "cannot remove a commit outside editable history"
    );
    let commit = repo.find_commit(id)?.decode()?.into_owned()?;
    let review = super::review::reference(&commit)?;
    let deletions = if let Some(name) = &review {
        gix::error::ensure!(
            !graph.commits_with_descendants().any(|parent| parent == id),
            "cannot remove a review commit with descendants"
        );
        let deletions = super::review::resources(&repo, name.clone())?;
        gix::error::ensure!(
            !deletions.iter().any(
                |(name, target)| name.as_bstr().starts_with(crate::history::REVIEW_ROOT_PREFIX)
                    && target.try_id() != Some(id.as_ref())
            ),
            "the selected commit is no longer the current review root"
        );
        deletions
    } else {
        Vec::new()
    };
    let review_return = if repo.head_id().ok().map(gix::Id::detach) == Some(id) && !deletions.is_empty() {
        match super::review::return_to(&commit)? {
            Some(name) => Some(name),
            None => {
                let review = review
                    .as_ref()
                    .ok_or_raise(|| message("the review return anchor is missing"))?;
                repo.find_reference(review.as_ref())?
                    .target()
                    .try_name()
                    .map(ToOwned::to_owned)
            }
        }
    } else {
        None
    };
    let trees = match mode {
        Mode::Delete => rebase::Tree::LeaveAsIsAndMark,
        Mode::Erase => rebase::Tree::LeaveAsIs,
    };
    let result = if deletions.is_empty() {
        rebase::perform_with_progress(
            &repo,
            graph,
            rebase::Edit::Remove { target: id },
            rebase::Signature::RedoIfNeeded,
            trees,
            None,
            report,
        )
    } else {
        rebase::perform_deleting_refs_with_progress(
            &repo,
            graph,
            rebase::Edit::Remove { target: id },
            rebase::Signature::RedoIfNeeded,
            trees,
            deletions,
            report,
        )
    }?;
    Ok(match result {
        rebase::Perform::Complete(outcome) => Perform::Complete(Outcome {
            selected: outcome.selected,
            notice: outcome.notice,
            cancelled_review: review.is_some(),
            review_return,
            ref_changes: outcome.ref_changes,
        }),
        rebase::Perform::Conflict(rebase) => {
            gix::error::ensure!(
                review_return.is_none(),
                message("a checked-out review root cannot suspend while returning from review")
            );
            Perform::Conflict(Conflict { rebase })
        }
    })
}

pub(super) fn preflight_tree_transition(
    repo: &gix::Repository,
    workdir: &Path,
    old: ObjectId,
    new: ObjectId,
) -> Result<()> {
    let mut index = gix::tempfile::writable_at(
        std::env::temp_dir().join(format!(
            "tix-delete-index-{}-{old}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )),
        gix::tempfile::ContainingDirectory::Exists,
        gix::tempfile::AutoRemove::Tempfile,
    )
    .or_raise(|| message("could not create a temporary index for delete preflight"))?;
    index
        .write_all(&std::fs::read(repo.index_path()).or_raise(|| message("could not read the index before deleting"))?)
        .or_raise(|| message("could not copy the index for delete preflight"))?;
    index
        .flush()
        .or_raise(|| message("could not flush the delete preflight index"))?;
    let index = index
        .take()
        .ok_or_raise(|| message("the delete preflight index disappeared"))?;
    let refresh = crate::git_command(workdir)
        .env("GIT_INDEX_FILE", index.path())
        .args(["update-index", "-q", "--refresh"])
        .output()
        .or_raise(|| message("could not refresh the index before deleting"))?;
    if !refresh.status.success() {
        bail!("{}", refresh.stderr.to_str_lossy().trim());
    }
    run_read_tree(workdir, Some(index.path()), true, old, new)
        .or_raise(|| message!("local changes prevent updating the worktree at '{}'", workdir.display()))
}

pub(super) fn apply_tree_transition(workdir: &Path, old: ObjectId, new: ObjectId) -> Result<()> {
    let refresh = crate::git_command(workdir)
        .args(["update-index", "-q", "--refresh"])
        .output()
        .or_raise(|| message("could not refresh the index before applying delete"))?;
    if !refresh.status.success() {
        bail!("{}", refresh.stderr.to_str_lossy().trim());
    }
    run_read_tree(workdir, None, false, old, new).or_raise(|| message("could not update the index and worktree"))
}

fn run_read_tree(workdir: &Path, index: Option<&Path>, dry_run: bool, old: ObjectId, new: ObjectId) -> Result<()> {
    let mut command = crate::git_command(workdir);
    command.arg("read-tree");
    if let Some(index) = index {
        command.env("GIT_INDEX_FILE", index);
    }
    if dry_run {
        command.arg("-n");
    }
    let output = command
        .args(["-m", "-u"])
        .arg(old.to_string())
        .arg(new.to_string())
        .output()
        .or_raise(|| message("could not run git read-tree"))?;
    if output.status.success() {
        Ok(())
    } else {
        bail!("{}", output.stderr.to_str_lossy().trim())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(path: &Path) -> gix_testtools::Result<gix::Repository> {
        Ok(crate::test_repository::open(path)?)
    }

    #[test]
    fn erasing_a_conflicting_ancestor_keeps_the_checkout_and_fork_snapshots() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_conflict.sh")?;
        let repo = open(fixture.path())?;
        let tip_commit_id = repo.head_id()?.detach();
        let target_commit_id = repo.rev_parse_single("HEAD~1")?.detach();
        let base_commit_id = repo.rev_parse_single("HEAD~2")?.detach();
        let mut fork = repo.find_commit(tip_commit_id)?.decode()?.into_owned()?;
        fork.message = "fork containing only the erased commit's changes\n".into();
        fork.tree = repo.find_commit(target_commit_id)?.tree_id()?.detach();
        let fork_commit_id = repo.write_object(&fork)?.detach();
        repo.reference(
            "refs/heads/fork",
            fork_commit_id,
            gix::refs::transaction::PreviousValue::MustNotExist,
            "retain an off-checkout descendant",
        )?;
        fork.extra_headers
            .push(("tix-rebase-parent".into(), target_commit_id.to_string().into()));
        let pending_commit_id = repo.write_object(&fork)?.detach();
        repo.reference(
            "refs/heads/pending",
            pending_commit_id,
            gix::refs::transaction::PreviousValue::MustNotExist,
            "retain a pending descendant with an empty recorded patch",
        )?;
        let graph = super::super::loaded_graph(&repo)?;
        assert!(
            matches!(
                perform_conflict(repo.clone(), &graph, target_commit_id, Mode::Delete, |_| {})?,
                Perform::Conflict(_)
            ),
            "delete would suspend while cherry-picking the same-line edit"
        );
        std::fs::write(fixture.path().join("file"), b"staged\n")?;
        gix_testtools::git(fixture.path(), "add file")?;
        std::fs::write(fixture.path().join("file"), b"unstaged\n")?;
        let index = std::fs::read(repo.index_path())?;

        let Perform::Complete(outcome) = perform_conflict(repo.clone(), &graph, target_commit_id, Mode::Erase, |_| {})?
        else {
            return Err("erasing must finish without replaying the checkout".into());
        };
        assert_eq!(outcome.selected, Some(base_commit_id), "erase selects the new parent");
        for (branch, original_commit_id, was_pending) in [
            ("main", tip_commit_id, false),
            ("fork", fork_commit_id, false),
            ("pending", pending_commit_id, true),
        ] {
            let reference = repo.find_reference(format!("refs/heads/{branch}").as_str())?;
            let rewritten = repo.find_commit(reference.id())?;
            let commit = rewritten.decode()?.into_owned()?;
            assert_eq!(
                commit.parents.as_slice(),
                [base_commit_id],
                "{branch} bypasses the erased commit"
            );
            assert_eq!(
                commit.tree,
                repo.find_commit(original_commit_id)?.tree_id()?,
                "{branch} keeps its exact tree"
            );
            assert_eq!(
                rebase::is_pending(&commit),
                was_pending,
                "{branch} keeps its replay status"
            );
            assert_eq!(
                rebase::marked_parent_ref(&rewritten.decode()?)?,
                was_pending.then_some(Some(target_commit_id)),
                "pending replay retains its original base"
            );
        }
        assert_eq!(std::fs::read(repo.index_path())?, index, "staged changes remain intact");
        assert_eq!(
            std::fs::read(fixture.path().join("file"))?,
            b"unstaged\n",
            "worktree edits remain intact"
        );
        Ok(())
    }

    #[test]
    fn erasing_keeps_recorded_merge_resolutions_and_parent_order() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_merge.sh")?;
        gix_testtools::git(fixture.path(), "checkout diamond")?;
        let repo = open(fixture.path())?;
        let base_commit_id = repo.rev_parse_single("main")?.detach();
        let left_commit_id = repo.rev_parse_single("left")?.detach();
        let right_commit_id = repo.rev_parse_single("right")?.detach();
        let extra_commit_id = repo.rev_parse_single("extra")?.detach();
        let cases = [
            ("diamond", vec![base_commit_id, right_commit_id]),
            ("octopus", vec![base_commit_id, right_commit_id, extra_commit_id]),
        ];
        let original_trees = cases
            .iter()
            .map(|(branch, _)| repo.find_commit(repo.rev_parse_single(*branch)?)?.tree_id())
            .collect::<Result<Vec<_>>>()?;

        let graph = super::super::loaded_graph(&repo)?;
        perform_conflict(repo.clone(), &graph, left_commit_id, Mode::Erase, |_| {})?.complete()?;
        assert_eq!(
            repo.rev_parse_single("left")?,
            base_commit_id,
            "the erased tip ref follows its parent"
        );
        for ((branch, parents), tree_id) in cases.into_iter().zip(original_trees) {
            let commit = repo
                .find_commit(repo.rev_parse_single(branch)?)?
                .decode()?
                .into_owned()?;
            assert_eq!(commit.parents.as_slice(), parents, "{branch} keeps its parent order");
            assert_eq!(commit.tree, tree_id, "{branch} keeps its recorded merge resolution");
            assert!(!rebase::is_pending(&commit), "{branch} is finalized during erase");
        }
        Ok(())
    }

    #[test]
    fn deletes_a_tip_atomically_and_preserves_untracked_files() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("forget_commit.sh")?;
        crate::test_repository::disable_autocrlf(fixture.path())?;
        let repository = open(fixture.path())?;
        let top = repository.head_id()?.detach();
        let parent = repository
            .find_commit(top)?
            .parent_ids()
            .next()
            .expect("top has a parent")
            .detach();

        let graph = super::super::loaded_graph(&repository)?;
        assert_eq!(perform(repository.clone(), &graph, top)?.selected, Some(parent));
        let state = gix_testtools::repository::snapshot(fixture.path())?;
        assert_eq!(
            state.head,
            gix_testtools::repository::Head::Symbolic {
                name: b"refs/heads/main".into(),
                id: parent,
            },
            "the attached branch is retargeted to the parent"
        );
        assert_eq!(
            std::fs::read(fixture.path().join("tracked"))?,
            b"base\n",
            "the selected commit's tracked change is discarded"
        );
        assert!(
            !fixture.path().join("added").exists(),
            "the selected commit's added file is removed"
        );
        assert_eq!(
            std::fs::read(fixture.path().join("untracked"))?,
            b"untracked\n",
            "unrelated untracked files survive"
        );
        assert_eq!(
            state.index_tree,
            Some(repository.find_commit(parent)?.tree_id()?.detach()),
            "the index matches the parent tree"
        );
        for name in ["refs/heads/main", "refs/patches/forget"] {
            assert_eq!(
                repository.find_reference(name)?.id(),
                parent,
                "{name} follows the delete"
            );
        }
        for name in ["refs/tags/keep", "refs/remotes/origin/keep"] {
            assert_eq!(repository.find_reference(name)?.id(), top, "{name} remains immutable");
        }
        Ok(())
    }

    #[test]
    fn refuses_conflicting_local_changes_without_mutating_repository_state() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("forget_commit.sh")?;
        std::fs::write(fixture.path().join("tracked"), b"local\n")?;
        let before = gix_testtools::repository::snapshot(fixture.path())?;
        let repository = open(fixture.path())?;
        let top = repository.head_id()?.detach();
        assert!(
            perform(repository.clone(), &super::super::loaded_graph(&repository)?, top).is_err(),
            "overlapping local changes are rejected"
        );
        assert_eq!(
            gix_testtools::repository::snapshot(fixture.path())?,
            before,
            "a failed preflight leaves refs, index, commits, and worktree unchanged"
        );
        Ok(())
    }

    #[test]
    fn deleting_the_checked_out_root_leaves_an_unborn_branch() -> gix_testtools::Result {
        let fixture = gix_testtools::tempfile::tempdir()?;
        let git = |args: &[&str]| -> std::io::Result<std::process::ExitStatus> {
            gix_testtools::git_command(fixture.path()).args(args).status()
        };
        assert!(git(&["init", "-q", "-b", "main"])?.success());
        assert!(git(&["config", "user.name", "author"])?.success());
        assert!(git(&["config", "user.email", "author@example.com"])?.success());
        std::fs::write(fixture.path().join("tracked"), b"root\n")?;
        assert!(git(&["add", "tracked"])?.success());
        assert!(git(&["-c", "commit.gpgSign=false", "commit", "-q", "-m", "root"])?.success());
        std::fs::write(fixture.path().join("untracked"), b"keep\n")?;
        let repository = open(fixture.path())?;
        let root = repository.head_id()?.detach();

        let graph = super::super::loaded_graph(&repository)?;
        assert_eq!(perform(repository.clone(), &graph, root)?.selected, None);
        let state = gix_testtools::repository::snapshot(fixture.path())?;
        assert_eq!(
            state.head,
            gix_testtools::repository::Head::Unborn(b"refs/heads/main".into()),
            "deleting the root branch leaves symbolic HEAD unborn"
        );
        assert!(state.index.is_empty(), "the index becomes empty");
        assert!(
            !fixture.path().join("tracked").exists(),
            "tracked root content is removed"
        );
        assert_eq!(std::fs::read(fixture.path().join("untracked"))?, b"keep\n");
        Ok(())
    }

    #[test]
    fn deleting_without_a_worktree_only_retargets_references() -> gix_testtools::Result {
        let source = gix::path::realpath(gix_testtools::scripted_fixture_read_only("forget_commit.sh")?)?;
        let fixture = gix_testtools::tempfile::tempdir()?;
        assert!(
            gix_testtools::git_command(fixture.path())
                .args(["clone", "-q", "--bare"])
                .arg(source)
                .arg(fixture.path())
                .status()?
                .success()
        );
        let repository = open(fixture.path())?;
        assert!(repository.is_bare(), "the scenario has no worktree");
        let top = repository.head_id()?.detach();
        let parent = repository
            .find_commit(top)?
            .parent_ids()
            .next()
            .expect("top has a parent")
            .detach();
        let graph = super::super::loaded_graph(&repository)?;
        assert_eq!(perform(repository.clone(), &graph, top)?.selected, Some(parent));
        assert_eq!(repository.head_id()?, parent, "HEAD's branch moves without checkout");
        Ok(())
    }

    #[test]
    fn refuses_to_delete_a_checked_out_detached_root() -> gix_testtools::Result {
        let fixture = gix_testtools::tempfile::tempdir()?;
        let git = |args: &[&str]| -> std::io::Result<std::process::ExitStatus> {
            gix_testtools::git_command(fixture.path()).args(args).status()
        };
        assert!(git(&["init", "-q", "-b", "main"])?.success());
        assert!(git(&["config", "user.name", "author"])?.success());
        assert!(git(&["config", "user.email", "author@example.com"])?.success());
        assert!(
            git(&[
                "-c",
                "commit.gpgSign=false",
                "commit",
                "--allow-empty",
                "-q",
                "-m",
                "root"
            ])?
            .success()
        );
        assert!(git(&["checkout", "-q", "--detach"])?.success());
        assert!(git(&["branch", "-D", "main"])?.success());
        let before = gix_testtools::repository::snapshot(fixture.path())?;
        let repository = open(fixture.path())?;
        let root = repository.head_id()?.detach();
        assert!(
            perform(repository.clone(), &super::super::loaded_graph(&repository)?, root).is_err(),
            "detached HEAD cannot become unborn"
        );
        assert_eq!(gix_testtools::repository::snapshot(fixture.path())?, before);
        Ok(())
    }
}
