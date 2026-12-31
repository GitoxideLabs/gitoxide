use gix_path::{Canonical, canonicalize};
use std::{io::ErrorKind, path::PathBuf};

#[test]
fn only_existing_absolute_paths_have_a_canonical_spelling() -> gix_error::TestResult {
    for path in ["", ".", "..", "dir/file"] {
        assert_eq!(
            canonicalize(path).expect_err("no process CWD fallback").kind(),
            ErrorKind::InvalidInput
        );
    }
    let root = tempfile::tempdir()?;
    let path = root.path();
    assert_eq!(
        canonicalize(path.join("missing"))
            .expect_err("the leaf must exist")
            .kind(),
        ErrorKind::NotFound
    );
    let native = path.canonicalize()?;
    let resolved: Canonical = canonicalize(path)?;
    assert_eq!(
        resolved.as_ref(),
        native,
        "retain native spelling, including verbatim prefixes"
    );
    assert_eq!(PathBuf::from(resolved), native);
    Ok(())
}

#[cfg(unix)]
#[test]
fn follows_links_before_parent_components() -> gix_error::TestResult {
    let root = tempfile::tempdir()?;
    let parent = root.path().join("parent");
    std::fs::create_dir_all(parent.join("child"))?;
    std::os::unix::fs::symlink("parent/child", root.path().join("link"))?;
    assert_eq!(canonicalize(root.path().join("link/.."))?, canonicalize(parent)?);
    Ok(())
}

#[cfg(windows)]
#[test]
fn drive_relative_and_rooted_inputs_need_an_explicit_drive_and_root() {
    for path in [r"C:repo", r"\repo"] {
        assert_eq!(
            canonicalize(path).expect_err("no implicit drive context").kind(),
            ErrorKind::InvalidInput
        );
    }
}
