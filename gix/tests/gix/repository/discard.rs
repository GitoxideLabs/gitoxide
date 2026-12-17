use std::fs;

use gix::discard::Change::{RemoveAddition, RestoreFromHead, RestoreFromIndex};
use gix_testtools::{Creation, TestResult, scripted_fixture_writable_with_args};

#[test]
fn discarding_another_path_preserves_resolve_undo() -> TestResult {
    let fixture = scripted_fixture_writable_with_args("discard.sh", ["resolve-undo"], Creation::CopyFromReadOnly)?;
    let root = fixture.path();
    let repo = gix::open_opts(root, gix::open::Options::isolated())?;
    let expected = fs::read_to_string(repo.git_dir().join("conflict-stages"))?;
    assert_eq!(expected.lines().count(), 3, "Git saved all three conflict stages");

    repo.discard(&[RestoreFromIndex("selected".into())])?;

    gix_testtools::git(root, "restore --merge -- conflict")?;
    assert_eq!(
        gix_testtools::git(root, "ls-files --unmerged -- conflict")?,
        expected,
        "Git can recover the conflict after discard rewrites the index"
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn discard_uses_the_lock_and_target_of_a_symlinked_index() -> TestResult {
    let fixture = scripted_fixture_writable_with_args("discard.sh", ["alternate-index"], Creation::CopyFromReadOnly)?;
    let root = fixture.path();
    let target = root.join("scratch/metadata/alternate.index");
    let alias = root.join("scratch/index-link");
    std::os::unix::fs::symlink("metadata/alternate.index", &alias)?;
    let repo = gix::open_opts(
        root,
        gix::open::Options::isolated().config_overrides(["gitoxide.core.indexFile=../scratch/index-link"]),
    )?;
    let hold = gix::lock::Marker::acquire_to_hold_resource(
        &target,
        gix::lock::acquire::Fail::Immediately,
        None,
        Default::default(),
    )?;
    let changes = [RestoreFromHead("tracked".into()), RemoveAddition("scratch/".into())];
    let err = repo.discard(&changes).expect_err("the target's lock excludes discard");
    assert!(err.classify().is_retryable(), "the target is already locked: {err}");
    assert_eq!(
        fs::read(root.join("tracked"))?,
        b"edited",
        "a lock conflict precedes worktree changes"
    );
    drop(hold);

    repo.discard(&changes)?;

    assert!(
        alias.symlink_metadata()?.is_symlink(),
        "discard keeps the configured link"
    );
    let disk = gix::index::File::at(&target, repo.object_hash(), false, Default::default())?;
    assert!(
        disk.entry_by_path("tracked".into()).is_none(),
        "discard committed the edit to the target"
    );
    assert!(
        !root.join("scratch/metadata/drop").try_exists()?,
        "cleanup removed the untracked sibling"
    );
    Ok(())
}

#[test]
fn discard_uses_worktree_attributes_for_unselected_attribute_files() -> TestResult {
    let fixture =
        scripted_fixture_writable_with_args("discard.sh", ["worktree-attributes"], Creation::CopyFromReadOnly)?;
    let root = fixture.path();
    let repo = gix::open_opts(root, gix::open::Options::isolated())?;

    repo.discard(&[
        RestoreFromIndex("from-index.txt".into()),
        RestoreFromHead("from-head.txt".into()),
    ])?;

    for name in ["from-index", "from-head"] {
        let expected = fs::read(repo.git_dir().join(name))?;
        assert!(
            expected.ends_with(b"\r\n"),
            "Git used the unstaged CRLF rule for {name}"
        );
        assert_eq!(
            fs::read(root.join(format!("{name}.txt")))?,
            expected,
            "discard matches Git's worktree bytes"
        );
    }
    repo.discard(&[
        RestoreFromIndex(".gitattributes".into()),
        RestoreFromIndex("from-index.txt".into()),
    ])?;
    assert_eq!(
        fs::read(root.join("from-index.txt"))?,
        b"staged\n",
        "selected attributes apply the target rule for the batch"
    );
    Ok(())
}

#[test]
fn discard_removes_an_index_entry_below_a_non_directory_parent() -> TestResult {
    let fixture = scripted_fixture_writable_with_args("discard.sh", ["blocked-removal"], Creation::CopyFromReadOnly)?;
    let root = fixture.path();
    let repo = gix::open_opts(root, gix::open::Options::isolated())?;
    let added = "dir/added".into();
    assert!(
        repo.discard(&[RestoreFromIndex(added)]).is_err(),
        "a non-directory parent prevents restore"
    );

    repo.discard(&[RestoreFromHead(added)])?;

    assert!(
        repo.open_index()?.entry_by_path(added).is_none(),
        "discard drops the staged entry"
    );
    assert_eq!(
        fs::read(root.join("dir"))?,
        b"local file",
        "discard preserves the unrelated obstruction"
    );
    Ok(())
}

#[test]
fn keeps_racy_unselected_edits_visible_after_rewriting_the_index() -> TestResult {
    // Copying the fixture can change the file and index timestamps set by the script.
    let fixture = scripted_fixture_writable_with_args("discard.sh", ["racy-index"], Creation::Execute)?;
    let root = fixture.path();
    let repo = gix::open_opts(root, gix::open::Options::isolated())?;
    let original = repo.open_index()?;
    let path = "unselected".into();
    let cached = original
        .entry_by_path(path)
        .expect("the unselected file has cached stat data")
        .stat;
    let on_disk = gix::index::fs::Metadata::from_path_no_follow(&root.join("unselected"))?;
    let stat_options = repo.stat_options()?;
    assert!(
        cached.matches(&gix::index::entry::Stat::from_fs(&on_disk)?, stat_options),
        "the edit matches its cached stat"
    );
    assert!(
        cached.is_racy(original.timestamp(), stat_options),
        "the edit is visible because the original stat is racy"
    );

    repo.discard(&[RestoreFromIndex("selected".into())])?;

    let rewritten = repo.open_index()?;
    let baseline = fs::read_to_string(repo.git_dir().join("discard-diff-files"))?;
    let expected = ["truncated", "unselected"];
    assert_eq!(
        baseline.lines().collect::<Vec<_>>(),
        expected,
        "Git detects both edits before discard"
    );
    assert_eq!(
        gix_testtools::git(root, "diff-files --name-only")?,
        baseline,
        "Git still detects both unselected edits after discard"
    );
    assert!(
        !cached.is_racy(rewritten.timestamp(), stat_options),
        "the new index advanced past the old stat"
    );
    assert_eq!(
        rewritten
            .entry_by_path(path)
            .expect("the unselected path stays indexed")
            .stat
            .size,
        0,
        "the old stat size forces a content check"
    );
    assert_eq!(
        rewritten
            .entry_by_path("selected".into())
            .expect("the restored path stays indexed")
            .stat
            .size,
        7,
        "the restored entry keeps its freshly collected size"
    );
    let mut modified = repo
        .status(gix::progress::Discard, None)?
        .into_index_worktree_iter([])?
        .map(|item| Ok(item?.rela_path().to_owned()))
        .collect::<gix::Result<Vec<_>>>()?;
    modified.sort();
    assert_eq!(
        modified, expected,
        "gix status also reports the file truncated to the smudged size"
    );
    Ok(())
}

#[test]
fn preserves_the_active_alternate_index_during_cleanup() -> TestResult {
    for restore in [false, true] {
        let fixture =
            scripted_fixture_writable_with_args("discard.sh", ["alternate-index"], Creation::CopyFromReadOnly)?;
        let root = fixture.path();
        let repo = gix::open_opts(root, gix::open::Options::isolated())?;
        let before = repo.open_index()?;
        let mut changes = vec![RemoveAddition("scratch/".into())];
        if restore {
            changes.push(RestoreFromIndex("tracked".into()));
        }

        repo.discard(&changes)?;

        let after = repo.open_index()?;
        let before = before.entry_by_path("keep".into()).expect("the fixture stages keep");
        let after = after.entry_by_path("keep".into()).expect("keep stays staged");
        assert_eq!(
            (after.id, after.mode, after.flags),
            (before.id, before.mode, before.flags),
            "unrelated staging survives with restore={restore}"
        );
        assert_eq!(
            fs::read(root.join("tracked"))?,
            if restore { b"indexed".as_slice() } else { b"edited" },
            "the restored worktree file reflects the requested change"
        );
        assert!(
            !root.join("scratch/metadata/drop").try_exists()?,
            "untracked sibling is removed"
        );
        assert!(
            !root.join("scratch/metadata/alternate.index.lock").try_exists()?,
            "the operation releases its lock"
        );
    }
    Ok(())
}

#[test]
fn rejects_overlapping_sparse_paths_before_discarding_any_path() -> TestResult {
    let fixture = scripted_fixture_writable_with_args("discard.sh", ["sparse-index"], Creation::CopyFromReadOnly)?;
    let root = fixture.path();
    let repo = gix::open_opts(
        root,
        gix::open::Options::isolated().config_overrides(["core.ignoreCase=true", "core.precomposeUnicode=true"]),
    )?;
    let index = repo.open_index()?;
    let omitted = "outside/omitted/file".into();
    assert!(index.is_sparse(), "the fixture must use a sparse index");
    assert!(
        index.entry_range(omitted).is_none(),
        "the tracked file is folded into outside/omitted/"
    );
    let original_index = fs::read(repo.index_path())?;

    for change in [
        RestoreFromHead(omitted),
        RemoveAddition(omitted),
        RemoveAddition("outside/omitted/".into()),
        RemoveAddition("outside/".into()),
        RemoveAddition("OUTSIDE/OMITTED/file".into()),
        RemoveAddition("outside/cafe\u{301}/file".into()),
    ] {
        let err = repo
            .discard(&[RestoreFromIndex("included/file".into()), change])
            .expect_err("the batch overlaps a collapsed sparse directory");
        assert!(
            err.classify().is_unsupported() && err.to_string().contains("sparse index"),
            "expected a sparse index error for {change:?}, got {err}"
        );
    }
    assert_eq!(
        fs::read(repo.index_path())?,
        original_index,
        "the sparse index is unchanged"
    );
    assert_eq!(
        fs::read(root.join("outside/omitted/file"))?,
        b"local data",
        "the recreated file stays"
    );
    assert_eq!(
        fs::read(root.join("included/file"))?,
        b"included edit",
        "the included file stays"
    );
    Ok(())
}

#[test]
fn discards_paths_outside_collapsed_directories_and_writes_the_expected_tree() -> TestResult {
    let fixture = scripted_fixture_writable_with_args("discard.sh", ["sparse-index"], Creation::CopyFromReadOnly)?;
    let root = fixture.path();
    let repo = gix::open_opts(root, gix::open::Options::isolated())?;
    let before = repo.open_index()?;
    let sparse_path = "outside/omitted/".into();
    let sparse = before
        .entry_by_path(sparse_path)
        .expect("fixture has a collapsed directory");

    repo.discard(&[
        RestoreFromIndex("included/from-index".into()),
        RestoreFromHead("included/file".into()),
        RestoreFromHead("included/deleted".into()),
        RestoreFromHead("included/added".into()),
        RemoveAddition("included/loose/".into()),
        RemoveAddition("outside/omitted-sibling".into()),
    ])?;

    let after = repo.open_index()?;
    assert!(after.is_sparse(), "the written index is still sparse");
    let preserved = after
        .entry_by_path(sparse_path)
        .expect("omitted directory stays collapsed");
    assert_eq!(
        (preserved.id, preserved.mode, preserved.flags, preserved.stat),
        (sparse.id, sparse.mode, sparse.flags, sparse.stat),
        "the collapsed directory entry is preserved"
    );
    assert_eq!(
        gix_testtools::git(root, "write-tree")?.trim(),
        fs::read_to_string(repo.git_dir().join("discard-tree"))?.trim(),
        "Git writes the same tree after either implementation restores the selected index entries"
    );
    for (path, contents) in [
        ("included/from-index", "restore from index"),
        ("included/file", "included"),
        ("included/deleted", "restore deleted file"),
        ("outside/omitted/file", "local data"),
    ] {
        assert_eq!(fs::read_to_string(root.join(path))?, contents, "contents of {path}");
    }
    for path in ["included/added", "included/loose/file", "outside/omitted-sibling"] {
        assert!(!root.join(path).try_exists()?, "{path} was discarded");
    }
    Ok(())
}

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
fn discard_uses_attributes_that_survive_untracked_cleanup() -> TestResult {
    let fixture =
        scripted_fixture_writable_with_args("discard.sh", ["untracked-attributes"], Creation::CopyFromReadOnly)?;
    let root = fixture.path();
    let repo = gix::open_opts(root, gix::open::Options::isolated())?;

    repo.discard(&[
        RemoveAddition(".gitattributes".into()),
        RemoveAddition("ignored/.gitattributes".into()),
        RestoreFromIndex("tracked.txt".into()),
        RestoreFromIndex("ignored/tracked.txt".into()),
    ])?;

    assert!(
        !root.join(".gitattributes").try_exists()?,
        "cleanup removes the untracked attributes"
    );
    assert_eq!(
        fs::read(root.join("tracked.txt"))?,
        b"indexed\n",
        "restoration skips the attributes scheduled for cleanup"
    );
    assert!(
        root.join("ignored/.gitattributes").try_exists()?,
        "cleanup keeps the ignored attributes"
    );
    assert_eq!(
        fs::read(root.join("ignored/tracked.txt"))?,
        b"indexed\r\n",
        "restoration uses the attributes protected from cleanup"
    );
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
