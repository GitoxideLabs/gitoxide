#![cfg(feature = "sha1")]

use std::{fs, path::Path, process::Command};

use gix::error::TestResult;
use gix_testtools::{git, tempfile::TempDir};

fn fixture() -> TestResult<TempDir> {
    let temp = TempDir::new()?;
    git(temp.path(), "init --initial-branch=main repo")?;
    let main = temp.path().join("repo");
    git(&main, "commit --allow-empty -m base")?;
    git(&main, "worktree add -b task/old ../custom")?;
    Ok(temp)
}

fn tix(path: &Path) -> Command {
    let home = path.parent().expect("fixture root");
    let mut command = Command::new(env!("CARGO_BIN_EXE_tix"));
    gix_testtools::configure_git_environment(&mut command, path)
        .stdin(std::process::Stdio::null())
        .current_dir(path)
        .env("HOME", home)
        .env("XDG_STATE_HOME", home.join("state"))
        .env_remove("TIX_WORKTRUNK_CD_FILE")
        .env_remove("TIX_WORKTRUNK_CWD");
    command
}

#[test]
fn match_uses_switch_naming_and_hands_off_the_renamed_checkout() -> TestResult {
    let temp = fixture()?;
    let root = gix::path::realpath(temp.path())?;
    let custom = root.join("custom");
    fs::write(custom.join("local"), "pending")?;
    git(&custom, "add local")?;
    fs::write(custom.join("local"), "more work")?;
    git(&custom, "config branch.task/old.description repurpose")?;
    let matched = root.join("repo.task-old");
    for from in [&custom, &matched] {
        let output = tix(from).args(["worktree", "match"]).output()?;
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        assert_eq!(String::from_utf8(output.stdout)?.trim(), matched.to_string_lossy());
        assert!(!custom.exists(), "matching again leaves the moved worktree in place");
    }
    let handoff = root.join("handoff");
    let output = tix(&root.join("repo"))
        .env("TIX_WORKTRUNK_CWD", &matched)
        .env("TIX_WORKTRUNK_CD_FILE", &handoff)
        .args(["wt", "match", "feature/next"])
        .output()?;
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(output.stdout.is_empty(), "the wrapper receives the path instead");
    let moved = root.join("repo.feature-next");
    assert_eq!(fs::read_to_string(handoff)?, moved.to_string_lossy());
    assert!(!matched.exists());
    assert_eq!(git(&moved, "branch --show-current")?, "feature/next\n");
    assert_eq!(git(&moved, "config branch.feature/next.description")?, "repurpose\n");
    assert_eq!(git(&moved, "show :local")?, "pending", "the index survives");
    assert_eq!(fs::read_to_string(moved.join("local"))?, "more work");
    assert!(!git(&moved, "worktree list --porcelain")?.contains("prunable"));
    Ok(())
}

#[test]
fn match_refuses_collisions_and_ineligible_worktrees_without_renaming() -> TestResult {
    let temp = fixture()?;
    let root = temp.path();
    let main = root.join("repo");
    let custom = root.join("custom");
    let reject = |path: &Path, name: &str| -> TestResult {
        let output = tix(path).args(["wt", "match", name]).output()?;
        assert!(!output.status.success(), "must not match {name}");
        assert!(output.stdout.is_empty(), "no handoff on refusal");
        Ok(())
    };
    reject(&main, "wrong")?;
    fs::create_dir(root.join("repo.busy"))?;
    reject(&custom, "busy")?;
    reject(&custom, "main")?;
    reject(&custom, "bad..name")?;
    git(&main, "worktree lock ../custom")?;
    reject(&custom, "locked")?;
    git(&main, "worktree unlock ../custom")?;
    // Git rejects a missing but still registered destination after the branch rename.
    git(&main, "worktree add --detach ../repo.stale")?;
    fs::remove_dir_all(root.join("repo.stale"))?;
    reject(&custom, "stale")?;
    assert_eq!(git(&custom, "branch --show-current")?, "task/old\n");
    assert_eq!(git(&main, "branch --show-current")?, "main\n");
    assert!(
        git(&main, "branch --list stale")?.is_empty(),
        "a failed move rolls the rename back"
    );
    git(&custom, "switch --detach")?;
    reject(&custom, "detached")?;
    Ok(())
}
