use std::fs;

use gix::discard::Change::{RemoveAddition, RestoreFromIndex};
use gix_testtools::{Creation, TestResult, scripted_fixture_writable_with_args};

#[test]
fn validates_every_restore_before_replacing_files() -> TestResult {
    let fixture = scripted_fixture_writable_with_args("discard.sh", ["blocked-restore"], Creation::CopyFromReadOnly)?;
    let root = fixture.path();
    let repo = gix::open_opts(root, gix::open::Options::isolated())?;

    assert!(
        repo.discard(&[RestoreFromIndex("file".into()), RestoreFromIndex("blocked".into())])
            .is_err(),
        "a tracked file cannot be restored over a directory"
    );
    assert_eq!(fs::read(root.join("file"))?, b"edited", "preflight precedes writes");
    assert_eq!(
        fs::read(root.join("blocked/keep"))?,
        b"untracked",
        "the blocker survives"
    );

    fs::hard_link(root.join("file"), root.join("alias"))?;
    repo.discard(&[RestoreFromIndex("file".into())])?;
    assert_eq!(
        fs::read(root.join("file"))?,
        b"indexed\r\n",
        "the selected path is restored using unselected index attributes"
    );
    assert_eq!(fs::read(root.join("alias"))?, b"edited", "its hard link is untouched");
    Ok(())
}

#[test]
fn untracked_paths_are_literal_regardless_of_pathspec_configuration() -> TestResult {
    let fixture = scripted_fixture_writable_with_args("discard.sh", ["literal-untracked"], Creation::CopyFromReadOnly)?;
    let root = fixture.path();
    let repo = gix::open_opts(
        root,
        gix::open::Options::isolated().config_overrides(["gitoxide.pathspec.literal=true"]),
    )?;

    assert!(
        repo.discard(&[RemoveAddition("/".into())]).is_err(),
        "reject the root scope"
    );
    repo.discard(&[RemoveAddition("file[1]".into()), RemoveAddition("dir[1]/".into())])?;
    assert!(!root.join("file[1]").try_exists()?, "the selected path was removed");
    assert!(
        !root.join("dir[1]/remove").try_exists()?,
        "the selected scope was cleaned"
    );
    assert_eq!(
        fs::read(root.join("dir[1]/nested/keep"))?,
        b"nested checkout",
        "nested repositories survive"
    );
    assert_eq!(fs::read(root.join("file1"))?, b"unrelated", "glob matches survive");
    assert!(!repo.index_path().try_exists()?, "cleanup does not create an index");
    Ok(())
}

#[test]
fn restoring_ignore_rules_protects_selected_untracked_files() -> TestResult {
    let fixture =
        scripted_fixture_writable_with_args("discard.sh", ["restored-ignore-rules"], Creation::CopyFromReadOnly)?;
    let root = fixture.path();
    let repo = gix::open_opts(root, gix::open::Options::isolated())?;

    let err = repo
        .discard(&[
            RestoreFromIndex(".gitignore".into()),
            RemoveAddition("untracked".into()),
        ])
        .expect_err("the restored ignore rule changes cleanup eligibility");
    assert!(
        err.to_string().contains("changed during discard"),
        "the error identifies the changed cleanup eligibility"
    );
    assert_eq!(
        fs::read(root.join("untracked"))?,
        b"local data",
        "cleanup preserves the now ignored file"
    );
    Ok(())
}
