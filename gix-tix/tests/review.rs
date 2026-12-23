#![cfg(feature = "sha1")]

use std::{
    fs,
    path::Path,
    process::{Command, Output, Stdio},
};

use gix::{bstr::ByteSlice, error::TestResult, path::to_unix_separators_on_windows};
use gix_testtools::{git, tempfile::TempDir};

fn fixture() -> TestResult<TempDir> {
    let fixture = TempDir::new()?;
    let path = fixture.path().join("repo");
    fs::create_dir(&path)?;
    git(&path, "init --initial-branch=main")?;
    fs::write(path.join("file"), "base\n")?;
    git(&path, "add file")?;
    git(&path, "commit -m base")?;
    fs::write(path.join("file"), "tip\n")?;
    git(&path, "commit -am tip")?;
    Ok(fixture)
}

fn tix(path: &Path, args: &[&str]) -> TestResult<Output> {
    let home = path
        .parent()
        .expect("the fixture keeps its home outside the repository");
    let mut command = Command::new(env!("CARGO_BIN_EXE_tix"));
    gix_testtools::configure_git_environment(&mut command, path)
        .current_dir(path)
        .env("HOME", home)
        .env("XDG_STATE_HOME", home.join("state"))
        .stdin(Stdio::null())
        .args(args);
    Ok(command.output()?)
}

fn success(output: Output) -> TestResult<String> {
    assert!(
        output.status.success(),
        "the command succeeds: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(String::from_utf8(output.stdout)?)
}

fn failure(output: Output) -> TestResult<String> {
    assert!(!output.status.success(), "the command reports failure");
    assert!(output.stdout.is_empty(), "the failed command emits no primary data");
    Ok(String::from_utf8(output.stderr)?)
}

fn ids(output: &str) -> TestResult<(&str, &str)> {
    let (commit, change) = output
        .strip_suffix('\n')
        .and_then(|line| line.split_once(' '))
        .expect("stdout contains the commit and change IDs on a single line");
    gix::ObjectId::from_hex(commit.as_bytes())?;
    gix::hash::ChangeId::from_reverse_hex(change.as_bytes())?;
    Ok((commit, change))
}

#[test]
fn starts_and_finishes_a_review_from_head() -> TestResult {
    let fixture = fixture()?;
    let path = fixture.path().join("repo");
    let tip = git(&path, "rev-parse HEAD")?;
    let base = git(&path, "rev-parse HEAD^")?;
    let started = success(tix(&path, &["review", "start", "--base", "HEAD^"])?)?;
    let (review, change) = ids(&started)?;
    assert_eq!(
        git(&path, "rev-parse HEAD")?.trim(),
        review,
        "start reports the review checkout"
    );
    assert_eq!(git(&path, "rev-parse HEAD^")?, base, "the review starts at the base");
    assert_eq!(
        git(&path, "diff --name-only")?,
        "file\n",
        "the tip is visible as unstaged changes"
    );
    assert!(
        git(&path, "diff --cached --name-only")?.is_empty(),
        "the review index starts at the base"
    );
    let dirty = failure(tix(&path, &["review", "finish"])?)?;
    assert!(
        dirty.contains("clean index and worktree"),
        "finish reports the unstaged review changes: {dirty}"
    );

    fs::write(path.join("file"), "corrected\n")?;
    git(&path, "add file")?;
    success(tix(&path, &["amend", "--index"])?)?;
    let finished = success(tix(&path, &["review", "finish"])?)?;
    let (commit, finished_change) = ids(&finished)?;
    assert_eq!(
        finished_change, change,
        "the review change ID survives amend and finish"
    );
    assert_eq!(
        git(&path, "symbolic-ref HEAD")?,
        "refs/heads/main\n",
        "finish restores the saved branch"
    );
    assert_eq!(
        git(&path, "rev-parse HEAD")?.trim(),
        commit,
        "the saved branch includes the finished review"
    );
    assert_eq!(
        git(&path, "rev-parse HEAD^")?,
        tip,
        "finish puts the review corrections on the reviewed tip"
    );
    assert_eq!(
        git(&path, "show HEAD:file")?,
        "corrected\n",
        "the finished review contains the correction"
    );
    assert!(
        success(tix(&path, &["show", "-x", "HEAD~2"])?)?.contains('✨'),
        "finishing marks the review patch refackiewed"
    );
    assert!(
        success(tix(&path, &["op", "log"])?)?.contains("finish review"),
        "finish records one undo operation"
    );
    success(tix(&path, &["op", "undo"])?)?;
    assert!(
        git(&path, "rev-parse refs/worktree/tix/review/roots/1").is_ok(),
        "undo restores the active review"
    );
    success(tix(&path, &["op", "redo"])?)?;
    assert_eq!(
        git(&path, "rev-parse HEAD")?.trim(),
        commit,
        "redo restores the finished review"
    );
    Ok(())
}

#[test]
fn finishing_reports_the_linked_worktree_that_blocks_the_update() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_writable_with_args(
        "review-linked-worktree.sh",
        None::<String>,
        gix_testtools::Creation::Execute,
    )?;
    let path = fixture.path().join("repo");
    let linked = gix::path::realpath(fixture.path().join("linked"))?;
    success(tix(&path, &["review", "start", "--base", "HEAD^"])?)?;
    fs::write(path.join("file"), "correction\n")?;
    git(&path, "add file")?;
    success(tix(&path, &["amend", "--index"])?)?;
    let review = gix_testtools::repository::snapshot(&path)?;
    let other = gix_testtools::repository::snapshot(&linked)?;

    let blocked = failure(tix(&path, &["review", "finish"])?)?;
    let linked_path = to_unix_separators_on_windows(gix::path::into_bstr(linked.as_path())?);
    assert!(
        to_unix_separators_on_windows(blocked.as_bytes().as_bstr()).contains_str(linked_path.as_ref())
            && blocked.contains("'file'"),
        "finish identifies both the blocking checkout and file: {blocked}"
    );
    assert_eq!(
        gix_testtools::repository::snapshot(&path)?,
        review,
        "the review remains active"
    );
    assert_eq!(
        gix_testtools::repository::snapshot(&linked)?,
        other,
        "the linked edit stays intact"
    );
    Ok(())
}

#[test]
fn finishes_a_multi_commit_review_from_an_ancestor() -> TestResult {
    for (checkout, branch) in [
        ("checkout --detach HEAD^", None),
        ("checkout -b departure HEAD^^", Some("refs/heads/departure\n")),
    ] {
        let fixture = fixture()?;
        let path = fixture.path().join("repo");
        let base = git(&path, "rev-parse HEAD^")?;
        fs::write(path.join("file"), "second tip\n")?;
        git(&path, "commit -am 'second reviewed commit'")?;
        let tip = git(&path, "rev-parse HEAD")?;
        success(tix(&path, &["pin", "main"])?)?;
        git(&path, checkout)?;
        let departure = git(&path, "rev-parse HEAD")?;

        let started = success(tix(&path, &["review", "start", "--base", base.trim(), "main"])?)?;
        let (_, change) = ids(&started)?;
        fs::write(path.join("file"), "correction\n")?;
        git(&path, "add file")?;
        success(tix(&path, &["amend", "--index"])?)?;
        let finished = success(tix(&path, &["review", "finish", change])?)?;
        let (commit, finished_change) = ids(&finished)?;

        assert_eq!(finished_change, change, "the integrated review retains its change ID");
        assert_eq!(
            git(&path, "rev-parse main")?.trim(),
            commit,
            "the reviewed branch retains the result"
        );
        assert_eq!(
            git(&path, "rev-parse main^")?,
            tip,
            "the result extends the reviewed tip"
        );
        assert_eq!(
            git(&path, "show main:file")?,
            "correction\n",
            "finish integrates the review edits"
        );
        assert_eq!(
            git(&path, "rev-parse HEAD")?,
            departure,
            "finish restores the saved ancestor"
        );
        assert_eq!(
            git(&path, "symbolic-ref -q HEAD").ok().as_deref(),
            branch,
            "finish restores attachment"
        );
        assert!(
            git(&path, "status --porcelain")?.is_empty(),
            "the returned checkout is clean"
        );
    }
    Ok(())
}

#[test]
fn finishes_an_explicit_review_with_a_replacement_checkout() -> TestResult {
    let fixture = fixture()?;
    let path = fixture.path().join("repo");
    let reviewed_tip = git(&path, "rev-parse HEAD")?;
    git(&path, "commit --allow-empty -m successor")?;
    let started = success(tix(&path, &["review", "start", "HEAD^", "--base", "HEAD^^"])?)?;
    let (_, change) = ids(&started)?;
    git(&path, "add file")?;
    success(tix(&path, &["amend", "--index"])?)?;
    let amended_review = git(&path, "rev-parse HEAD")?;
    git(&path, "update-ref --no-deref -d refs/worktree/tix/pins/review/1")?;

    let missing = failure(tix(&path, &["review", "finish", change])?)?;
    assert!(
        missing.contains("--return-to"),
        "the missing return target suggests an explicit replacement: {missing}"
    );
    assert_eq!(
        git(&path, "rev-parse HEAD")?,
        amended_review,
        "finish waits for a return target"
    );
    let finished = success(tix(&path, &["review", "finish", change, "--return-to", "main"])?)?;
    let (commit, finished_change) = ids(&finished)?;
    assert_eq!(finished_change, change, "explicit review selection keeps the change ID");
    assert_eq!(
        git(&path, "rev-parse HEAD^")?.trim(),
        commit,
        "finish reports the review commit even when returning to its descendant"
    );
    assert_eq!(
        git(&path, "rev-parse HEAD^^")?,
        reviewed_tip,
        "start honored the explicitly selected tip"
    );
    assert!(
        git(&path, "symbolic-ref -q HEAD").is_err(),
        "a replacement checkout is detached"
    );
    Ok(())
}

#[test]
fn a_blocked_start_reports_the_prepared_review() -> TestResult {
    let fixture = fixture()?;
    let path = fixture.path().join("repo");
    fs::write(path.join("file"), "successor\n")?;
    git(&path, "commit -am successor")?;
    let departure = git(&path, "rev-parse HEAD")?;
    fs::write(path.join("file"), "local work\n")?;

    let blocked = failure(tix(&path, &["review", "start", "--base", "HEAD^^", "HEAD^"])?)?;
    assert!(
        blocked.contains("prepared review"),
        "the command reports partial success: {blocked}"
    );
    let prepared_review = git(&path, "rev-parse refs/worktree/tix/review/roots/1")?;
    assert!(
        blocked.contains(prepared_review.trim()),
        "the diagnostic identifies the prepared review: {blocked}"
    );
    assert_eq!(
        git(&path, "rev-parse HEAD")?,
        departure,
        "the blocked checkout keeps HEAD"
    );
    assert_eq!(
        fs::read_to_string(path.join("file"))?,
        "local work\n",
        "the blocked checkout keeps local edits"
    );
    Ok(())
}

#[test]
fn finish_requires_a_selection_when_nested_reviews_reach_head() -> TestResult {
    let fixture = fixture()?;
    let path = fixture.path().join("repo");
    success(tix(&path, &["review", "start", "--base", "HEAD^"])?)?;
    git(&path, "add file")?;
    success(tix(&path, &["amend", "--index"])?)?;
    git(&path, "commit --allow-empty -m 'review child'")?;
    let started = success(tix(&path, &["review", "start", "--base", "HEAD^"])?)?;
    let (review, change) = ids(&started)?;

    let ambiguous = failure(tix(&path, &["review", "finish"])?)?;
    assert!(
        ambiguous.contains("multiple active reviews"),
        "finish reports the ambiguity: {ambiguous}"
    );
    assert_eq!(
        git(&path, "rev-parse HEAD")?.trim(),
        review,
        "an ambiguous finish leaves the checkout alone"
    );
    success(tix(&path, &["review", "finish", change])?)?;
    assert!(
        git(&path, "rev-parse refs/worktree/tix/review/roots/1").is_ok(),
        "the outer review remains active"
    );
    assert!(
        git(&path, "rev-parse --verify --quiet refs/worktree/tix/review/roots/2").is_err(),
        "the explicit selection finishes the inner review"
    );
    Ok(())
}

#[test]
fn deletes_temporary_commits_after_finishing_a_review() -> TestResult {
    let fixture = fixture()?;
    let path = fixture.path().join("repo");
    let tip = git(&path, "rev-parse HEAD")?;
    fs::write(path.join("natural"), "keep\n")?;
    git(&path, "add natural")?;
    git(&path, "commit -m successor")?;

    let started = success(tix(&path, &["review", "start", "--base", "HEAD^^", "HEAD^"])?)?;
    let (_, change) = ids(&started)?;
    fs::write(path.join("file"), "correction\n")?;
    git(&path, "add file")?;
    success(tix(&path, &["amend", "--index"])?)?;
    fs::write(path.join("scratch"), "review notes\n")?;
    git(&path, "add scratch")?;
    git(&path, "commit -m 'review notes'")?;
    success(tix(&path, &["review", "finish"])?)?;

    assert_eq!(
        git(&path, "show HEAD:scratch")?,
        "review notes\n",
        "finish carries the review successor"
    );
    success(tix(&path, &["delete", "HEAD^"])?)?;
    assert!(
        !path.join("scratch").exists(),
        "deleting the review successor removes its changes"
    );
    success(tix(&path, &["delete", change])?)?;
    assert_eq!(
        git(&path, "rev-parse HEAD^")?,
        tip,
        "the original reviewed tip remains in history"
    );
    assert_eq!(git(&path, "show HEAD:file")?, "tip\n", "the review correction is gone");
    assert_eq!(
        git(&path, "show HEAD:natural")?,
        "keep\n",
        "the original successor survives replay"
    );
    success(tix(&path, &["op", "undo"])?)?;
    assert_eq!(
        git(&path, "show HEAD:file")?,
        "correction\n",
        "the most recent delete is undoable"
    );
    Ok(())
}

#[test]
fn deleting_an_active_review_requires_its_current_leaf() -> TestResult {
    let fixture = fixture()?;
    let path = fixture.path().join("repo");
    let tip = git(&path, "rev-parse HEAD")?;
    let started = success(tix(&path, &["review", "start", "--base", "HEAD^"])?)?;
    let (original_review, change) = ids(&started)?;
    fs::write(path.join("file"), "correction\n")?;
    git(&path, "add file")?;
    success(tix(&path, &["amend", "--index"])?)?;
    let current_review = git(&path, "rev-parse HEAD")?;
    git(&path, "commit --allow-empty -m 'review child'")?;

    let rejected = failure(tix(&path, &["delete", change])?)?;
    assert!(
        rejected.contains("descendants"),
        "a review with descendants cannot be cancelled: {rejected}"
    );
    success(tix(&path, &["delete", "HEAD"])?)?;
    let stale = failure(tix(&path, &["delete", original_review])?)?;
    assert!(
        stale.contains("current review root"),
        "the original commit cannot cancel its amended review: {stale}"
    );
    assert_eq!(
        git(&path, "rev-parse refs/worktree/tix/review/roots/1")?,
        current_review,
        "failed deletions preserve the active review"
    );
    success(tix(&path, &["delete", change])?)?;
    assert_eq!(
        git(&path, "symbolic-ref HEAD")?,
        "refs/heads/main\n",
        "cancelling restores the saved branch"
    );
    assert_eq!(
        git(&path, "rev-parse HEAD")?,
        tip,
        "cancelling leaves the reviewed commit intact"
    );
    assert!(
        git(&path, "rev-parse --verify --quiet refs/worktree/tix/pins/review/1").is_err(),
        "cancelling consumes the saved return pin"
    );
    Ok(())
}
