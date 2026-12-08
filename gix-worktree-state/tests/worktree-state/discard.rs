use std::fs;

use gix_testtools::{TestResult, tempfile::TempDir};
use gix_worktree_state::{checkout::Options, discard};

#[test]
fn restores_and_removes_only_selected_paths() -> TestResult {
    let (fixture, mut index, objects, options) = fixture()?;
    let workdir = fixture.path();
    let kept_entry = index
        .entry_by_path("keep".into())
        .expect("the fixture stages keep")
        .clone();

    discard(
        &mut index,
        workdir,
        objects,
        &["restore".into()],
        &["drop[1]".into(), "missing".into()],
        options,
    )?;

    assert_eq!(
        fs::read(workdir.join("restore"))?,
        b"indexed\r\n",
        "restoration uses the unselected attributes from the index"
    );
    assert!(
        !workdir.join(".gitattributes").try_exists()?,
        "using index attributes does not restore the attribute file"
    );
    assert_eq!(
        index
            .entry_by_path("restore".into())
            .expect("restore stays indexed")
            .stat
            .size,
        b"indexed\r\n".len() as u32,
        "the restored entry's stat records the filtered size on disk"
    );
    assert_eq!(
        fs::read(workdir.join("keep"))?,
        b"untouched edit",
        "unselected edits survive"
    );
    assert_eq!(
        index.entry_by_path("keep".into()),
        Some(&kept_entry),
        "unselected index entries are unchanged"
    );
    assert!(
        !workdir.join("drop[1]").try_exists()?,
        "the selected addition is removed"
    );
    assert_eq!(
        fs::read(workdir.join("drop1"))?,
        b"glob match",
        "removal paths are literal"
    );
    assert!(
        !workdir.join("missing").try_exists()?,
        "missing removal paths are a no-op"
    );
    Ok(())
}

#[test]
fn invalid_selections_fail_before_restoring_or_removing_files() -> TestResult {
    let (fixture, mut index, objects, options) = fixture()?;
    let workdir = fixture.path();
    let original_entries = index.entries().to_vec();
    let restore_path = "restore".into();
    let remove_path = "drop[1]".into();
    let conflicted_path = "conflicted".into();

    for (restore, remove, expected_error) in [
        (
            &[restore_path, conflicted_path][..],
            &[remove_path][..],
            "requires a stage-zero index entry",
        ),
        (
            &[restore_path][..],
            &[remove_path, conflicted_path][..],
            "cannot remove an indexed path",
        ),
        (
            &[restore_path][..],
            &[remove_path, "directory".into()][..],
            "Could not discard",
        ),
    ] {
        let err = discard(&mut index, workdir, objects.clone(), restore, remove, options.clone())
            .expect_err("an invalid selection must fail");
        assert!(
            err.to_string().contains(expected_error),
            "expected {expected_error:?}, got {err}"
        );
        assert_eq!(
            fs::read(workdir.join("restore"))?,
            b"edited",
            "preflight precedes restoration"
        );
        assert_eq!(
            fs::read(workdir.join("drop[1]"))?,
            b"discard me",
            "preflight precedes removal"
        );
        assert_eq!(
            fs::read(workdir.join("conflicted"))?,
            b"unmerged content",
            "the indexed file survives"
        );
        assert_eq!(
            fs::read(workdir.join("directory/keep"))?,
            b"directory content",
            "directories cannot be removed"
        );
        assert_eq!(
            index.entries(),
            original_entries.as_slice(),
            "failed preflight leaves the index unchanged"
        );
    }
    Ok(())
}

fn fixture() -> TestResult<(TempDir, gix_index::File, gix_odb::HandleArc, Options)> {
    let fixture = gix_testtools::scripted_fixture_writable("discard.sh")?;
    let git_dir = fixture.path().join(".git");
    let object_hash = gix_testtools::object_hash();
    let index = gix_index::File::at(git_dir.join("index"), object_hash, false, Default::default())?;
    let objects = crate::odb_at(git_dir.join("objects"))?.into_arc()?;
    let options = Options::new(gix_filter::Pipeline::new(
        Default::default(),
        object_hash,
        Default::default(),
    ));
    Ok((fixture, index, objects, options))
}
