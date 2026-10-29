use gix_fs::symlink::Junctions;
use gix_testtools::TestResult;

fn stack() -> gix_fs::SymlinkCheck {
    stack_in("base", Junctions::Reject)
}

fn stack_in(dir: &str, junctions: Junctions) -> gix_fs::SymlinkCheck {
    gix_fs::SymlinkCheck::new(
        gix_testtools::scripted_fixture_read_only("symlink_stack.sh")
            .expect("valid script")
            .join(dir),
        junctions,
    )
}

#[test]
fn paths_not_going_through_symlink_directories_are_ok_and_point_to_correct_item() -> TestResult {
    for root in ["base", "symlink-base"] {
        let mut stack = stack_in(root, Junctions::Reject);
        for (rela_path, expectation) in [
            ("root-filelink", is_symlink as fn(&std::fs::Metadata) -> bool),
            ("root-dirlink", is_symlinked_dir),
            ("file", is_file),
            ("dir/file-in-dir", is_file),
            ("dir", is_dir),
            ("dir/subdir", is_dir),
            ("dir/filelink", is_symlink),
            ("dir/dirlink", is_symlinked_dir),
        ] {
            assert!(
                expectation(&stack.verified_path(rela_path)?.symlink_metadata()?),
                "{rela_path:?} expectation failed"
            );
        }
    }
    Ok(())
}

#[test]
fn leaf_file_does_not_have_to_exist() -> TestResult {
    assert!(!stack().verified_path("dir/does-not-exist")?.exists());
    let mut stack = stack();
    let expected = stack.inner.root().join("absent/parent/file");
    assert_eq!(
        stack
            .verified_path_allow_nonexisting("absent/parent/file".into())?
            .as_ref(),
        expected,
        "allowing missing parents still anchors paths inside the root"
    );
    Ok(())
}

#[test]
fn intermediate_directories_have_to_exist_or_not_found_error() -> TestResult {
    let err = stack()
        .verified_path("nonexisting-dir/file")
        .expect_err("the operation must fail");
    insta::assert_debug_snapshot!(gix_testtools::redact_debug_snapshot(&err, &[]), "intermediate directories have to exist or not found error", @"NotFound");
    assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
    assert!(
        !gix_fs::SymlinkCheck::is_symlink_step_error(&err),
        "missing parents are distinct from rejected symlinks"
    );
    Ok(())
}

#[test]
fn paths_leading_through_symlinks_are_rejected() {
    let mut stack = stack();
    let err = stack
        .verified_path("root-dirlink/file-in-dir")
        .expect_err("the operation must fail");
    assert!(
        gix_fs::SymlinkCheck::is_symlink_step_error(&err),
        "callers can classify a rejected symlink without losing its concrete I/O error"
    );
    insta::assert_debug_snapshot!(gix_testtools::redact_debug_snapshot(&err, &[]), "root-dirlink is a symlink to a directory", @r#"
    Custom {
        kind: Other,
        error: Message {
            message: "Cannot step through symlink to perform an lstat",
            class: Validation,
        },
    }
    "#);
    assert_eq!(
        err.kind(),
        std::io::ErrorKind::Other,
        "root-dirlink is a symlink to a directory"
    );

    let err = stack
        .verified_path("dir/dirlink/nothing")
        .expect_err("the operation must fail");
    insta::assert_debug_snapshot!(gix_testtools::redact_debug_snapshot(&err, &[]), "root-dirlink is a symlink to a directory", @r#"
    Custom {
        kind: Other,
        error: Message {
            message: "Cannot step through symlink to perform an lstat",
            class: Validation,
        },
    }
    "#);
    assert_eq!(
        err.kind(),
        std::io::ErrorKind::Other,
        "root-dirlink is a symlink to a directory"
    );
    assert!(
        stack_in("base", Junctions::Allow)
            .verified_path("root-dirlink/file-in-dir")
            .is_err(),
        "allowing junctions does not permit traversing symbolic links"
    );
}

#[cfg(windows)]
#[test]
fn windows_junction_traversal_is_configurable() -> TestResult {
    let root = gix_testtools::scripted_fixture_read_only("windows_junctions.sh")?.join("root");
    let missing_path = bstr::BStr::new("junction/missing/file");
    let mut rejecting = gix_fs::SymlinkCheck::new(root.clone(), Junctions::Reject);
    assert!(
        rejecting.verified_path("junction/file").is_err(),
        "containment checks reject a junction leading outside the worktree"
    );
    assert!(
        rejecting.verified_path_allow_nonexisting(missing_path).is_err(),
        "allowing missing components does not override the junction policy"
    );

    let mut allowing = gix_fs::SymlinkCheck::new(root.clone(), Junctions::Allow);
    let verified = allowing.verified_path("junction/file")?;
    assert_eq!(
        verified,
        root.join("junction/file"),
        "preserve the path through the junction"
    );
    assert!(
        verified.is_file(),
        "the verified path reaches the file through the junction"
    );
    assert_eq!(
        allowing.verified_path_allow_nonexisting(missing_path)?.as_ref(),
        root.join("junction/missing/file"),
        "allowing missing directories respects the same junction policy"
    );
    Ok(())
}

fn is_symlink(m: &std::fs::Metadata) -> bool {
    m.is_symlink()
}

fn is_symlinked_dir(m: &std::fs::Metadata) -> bool {
    m.is_symlink()
}
fn is_file(m: &std::fs::Metadata) -> bool {
    m.is_file()
}
fn is_dir(m: &std::fs::Metadata) -> bool {
    m.is_dir()
}
