use gix_testtools::TestResult;

fn stack() -> gix_status::SymlinkCheck {
    stack_in("base")
}

fn stack_in(dir: &str) -> gix_status::SymlinkCheck {
    gix_status::SymlinkCheck::new(
        crate::scripted_fixture_read_only("symlink_stack.sh")
            .expect("valid script")
            .join(dir),
    )
}

#[test]
fn paths_not_going_through_symlink_directories_are_ok_and_point_to_correct_item() -> TestResult {
    for root in ["base", "symlink-base"] {
        let mut stack = stack_in(root);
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
    Ok(())
}

#[test]
fn intermediate_directories_have_to_exist_or_not_found_error() -> TestResult {
    let err = stack()
        .verified_path("nonexisting-dir/file")
        .expect_err("the operation must fail");
    insta::assert_debug_snapshot!(gix_testtools::redact_debug_snapshot(&err, &[]), "intermediate directories have to exist or not found error", @"NotFound");
    assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
    Ok(())
}

#[test]
fn paths_leading_through_symlinks_are_rejected() {
    let mut stack = stack();
    let err = stack
        .verified_path("root-dirlink/file-in-dir")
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
}

#[test]
#[cfg(windows)]
fn windows_junctions_are_traversed_but_directory_symlinks_are_rejected() -> TestResult {
    let tmp = gix_testtools::tempfile::TempDir::new()?;
    let root = tmp.path();
    std::fs::create_dir(root.join("dir"))?;
    std::fs::write(root.join("dir").join("file"), b"content")?;
    let output = std::process::Command::new("cmd.exe")
        .args(["/D", "/C", "mklink", "/J", "junction", "dir"])
        .current_dir(root)
        .output()?;
    assert!(output.status.success(), "junction creation failed: {output:?}");

    let mut stack = gix_status::SymlinkCheck::new(root.to_owned());
    assert!(
        stack.verified_path("junction/file")?.is_file(),
        "Git for Windows treats junctions as directories"
    );

    match std::os::windows::fs::symlink_dir("dir", root.join("dirlink")) {
        Ok(()) => {
            let err = stack
                .verified_path("dirlink/file")
                .expect_err("directory symlinks remain rejected");
            assert_eq!(err.kind(), std::io::ErrorKind::Other, "{err:?}");
        }
        Err(err) if err.raw_os_error() == Some(1314) => {
            eprintln!("Skipping directory symlink check: symlink creation requires a privilege");
        }
        Err(err) => return Err(err.into()),
    }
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
