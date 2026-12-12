use std::fs;

use gix_testtools::{Creation, TestResult, scripted_fixture_writable_with_args, tempfile::TempDir};
use gix_worktree_state::{checkout::Options, discard};

#[cfg(unix)]
#[test]
fn replacement_uses_the_indexed_executable_mode_and_umask() -> TestResult {
    use gix_index::entry::{Mode, Stage};
    use std::os::unix::fs::PermissionsExt;

    for executable_bit in [false, true] {
        let (fixture, mut index, objects, mut options) = fixture("full-index")?;
        options.fs.executable_bit = executable_bit;
        let path = "restore".into();
        index
            .entry_mut_by_path_and_stage(path, Stage::Unconflicted)
            .expect("fixture stages restore")
            .mode = Mode::FILE_EXECUTABLE;

        discard(&mut index, fixture.path(), objects, &[path], &[], options)?;

        let mode = fixture.path().join("restore").metadata()?.permissions().mode() & 0o777;
        assert_eq!(
            mode,
            0o777 & !gix_testtools::umask(),
            "exclusive creation honors indexed mode with core.fileMode={executable_bit}"
        );
    }
    Ok(())
}

#[test]
fn restores_and_removes_only_selected_paths() -> TestResult {
    let (fixture, mut index, objects, options) = fixture("full-index")?;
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
    let (fixture, mut index, objects, options) = fixture("full-index")?;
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

#[test]
fn sparse_index_paths_are_checked_before_discarding() -> TestResult {
    let (fixture, mut index, objects, options) = fixture("sparse-index")?;
    assert!(index.is_sparse(), "the fixture must use a sparse index");

    let workdir = fixture.path();
    let restore = ["included/file".into()];
    let err = discard(
        &mut index,
        workdir,
        objects.clone(),
        &restore,
        &["omitted/file".into()],
        options.clone(),
    )
    .expect_err("the removal overlaps a collapsed sparse directory");
    assert!(
        err.classify().is_unsupported(),
        "expected a sparse index error, got {err}"
    );
    assert_eq!(
        fs::read(workdir.join("omitted/file"))?,
        b"local data",
        "the recreated file stays"
    );
    assert_eq!(
        fs::read(workdir.join("included/file"))?,
        b"edited",
        "preflight precedes restoration"
    );

    discard(
        &mut index,
        workdir,
        objects,
        &restore,
        &["included/untracked".into()],
        options,
    )?;
    assert_eq!(
        fs::read(workdir.join("included/file"))?,
        b"indexed",
        "disjoint file is restored"
    );
    assert!(
        !workdir.join("included/untracked").try_exists()?,
        "disjoint file is removed"
    );
    Ok(())
}

fn fixture(layout: &str) -> TestResult<(TempDir, gix_index::File, gix_odb::HandleArc, Options)> {
    let fixture = scripted_fixture_writable_with_args("discard.sh", [layout], Creation::CopyFromReadOnly)?;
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
