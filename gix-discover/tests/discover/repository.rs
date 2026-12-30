use gix_discover::repository::{trust, trust_with_common_dir};

#[test]
fn a_supplied_common_directory_takes_precedence() -> gix_testtools::TestResult {
    let root = gix_testtools::scripted_fixture_read_only("make_linked_ownership_repo.sh")?;
    let git_dir = root.join("main/.git/worktrees/linked");
    trust(&git_dir, None, &root, (&git_dir, None))?;
    assert!(
        trust_with_common_dir(&git_dir, &root.join("missing"), None, &root).is_err(),
        "a valid commondir cannot replace a missing supplied directory"
    );

    let invalid = gix_testtools::scripted_fixture_read_only("make_commondir_files.sh")?.join("empty");
    assert!(
        trust(&invalid, None, &root, (&invalid, None)).is_err(),
        "reading the empty commondir would fail"
    );
    trust_with_common_dir(&invalid, &root.join("main/.git"), None, &root)?;
    Ok(())
}
