use gix_error::Result;
use std::{
    io,
    path::{Path, PathBuf},
    time::Duration,
};

use bstr::ByteVec;
use gix_path::{realpath_opts, realpath_opts_visit_symlinks, realpath_strict};

fn assert_validation<T>(result: Result<T>) -> gix_error::Error {
    let err = result.err().expect("input should be invalid");
    assert!(err.is_validation(), "error should be classified as validation");
    err
}

#[test]
fn fuzzed_timeout() -> gix_testtools::TestResult {
    let path = PathBuf::from(std::fs::read("tests/fixtures/fuzzed/54k-path-components.path")?.into_string()?);
    assert_eq!(path.components().count(), 54862);
    let start = std::time::Instant::now();
    assert!(
        realpath_opts(&path, Path::new("/cwd"), gix_path::realpath::MAX_SYMLINKS).is_err(),
        "reject the fuzzed path even if a filesystem lookup fails before the work limit is reached"
    );
    assert!(
        start.elapsed() < Duration::from_millis(if cfg!(windows) { 2000 } else { 1000 }),
        "took too long: {:.02} , we can't take too much time for this, and should keep the amount of work reasonable\
        as paths can be part of URls which sometimes are canonicalized",
        start.elapsed().as_secs_f32()
    );
    let cwd = gix_testtools::fixture_path("fuzzed");
    let detours = "missing/../".repeat(2049);
    let err = assert_validation(realpath_opts(Path::new(&detours), &cwd, 0));
    insta::assert_debug_snapshot!(err, "the work limit also applies when each individual lookup uses a short path", @"Cannot resolve symlinks in path with more than 2048 components (takes too long)");
    Ok(())
}

#[test]
fn assorted() -> gix_testtools::TestResult {
    let cwd = tempfile::tempdir()?;
    let cwd = cwd.path();
    let symlinks_disabled = 0;

    insta::assert_debug_snapshot!(assert_validation(realpath_opts("".as_ref(), cwd, symlinks_disabled)), "assorted", @"Empty is not a valid path");

    assert_eq!(
        realpath_opts("b/.git".as_ref(), cwd, symlinks_disabled)?,
        cwd.join("b").join(".git"),
        "relative paths are prefixed with current dir"
    );

    assert_eq!(
        realpath_opts("b//.git".as_ref(), cwd, symlinks_disabled)?,
        cwd.join("b").join(".git"),
        "empty path components are ignored"
    );

    assert_eq!(
        realpath_opts("./tmp/.git".as_ref(), cwd, symlinks_disabled)?,
        cwd.join("tmp").join(".git"),
        "path starting with dot is relative and is prefixed with current dir"
    );

    assert_eq!(
        realpath_opts("./tmp/a/./.git".as_ref(), cwd, symlinks_disabled)?,
        cwd.join("tmp").join("a").join(".git"),
        "all ./ path components are ignored unless they the one at the beginning of the path"
    );

    assert_eq!(
        realpath_opts("./b/../tmp/.git".as_ref(), cwd, symlinks_disabled)?,
        cwd.join("tmp").join(".git"),
        "dot dot goes to parent path component"
    );

    {
        #[cfg(not(windows))]
        let absolute_path = Path::new("/c/d/.git");
        #[cfg(windows)]
        let absolute_path = Path::new(r"C:\c\d\.git");
        assert_eq!(
            realpath_opts(absolute_path, cwd, symlinks_disabled)?,
            absolute_path,
            "absolute path without symlinks has nothing to resolve and remains unchanged"
        );
    }

    Ok(())
}

#[test]
fn missing_components() -> gix_testtools::TestResult {
    let cwd = gix_path::realpath(gix_testtools::fixture_path("fuzzed"))?;
    assert_eq!(
        realpath_strict(Path::new("../fuzzed/missing"), &cwd, 0)?,
        cwd.join("missing"),
        "strict resolution permits a missing final component"
    );
    for (path, resolved) in [
        ("missing/leaf", "missing/leaf"),
        ("missing/../leaf", "leaf"),
        ("missing/", "missing"),
        ("missing/.", "missing"),
    ] {
        let err = realpath_strict(Path::new(path), &cwd, 0).expect_err("the missing component isn't final");
        assert_eq!(
            err.downcast_any_ref::<io::Error>().map(io::Error::kind),
            Some(io::ErrorKind::NotFound),
            "strict resolution reports the missing component in {path}"
        );
        assert_eq!(
            realpath_opts(Path::new(path), &cwd, 0)?,
            cwd.join(resolved),
            "forgiving resolution tolerates missing components in {path}"
        );
    }
    Ok(())
}

#[test]
fn non_directory_components() -> gix_testtools::TestResult {
    let cwd = gix_path::realpath(gix_testtools::fixture_path("fuzzed"))?;
    let file = "54k-path-components.path";
    for resolve in [realpath_opts, realpath_strict] {
        for (path, resolved) in [(format!("{file}/../leaf"), "leaf"), (format!("{file}/."), file)] {
            assert_eq!(
                resolve(Path::new(&path), &cwd, 0)?,
                cwd.join(resolved),
                "like Git, handle `.` and `..` without requiring {file} to be a directory"
            );
        }
    }
    let err = gix_path::realpath(cwd.join(file).join("leaf")).expect_err("don't ignore non-missing lookup errors");
    assert_eq!(
        err.downcast_any_ref::<io::Error>().map(io::Error::kind),
        Some(io::ErrorKind::NotADirectory),
        "even forgiving resolution reports that a file cannot contain a child"
    );
    Ok(())
}

#[test]
#[cfg(windows)]
fn native_lookup_can_normalize_away_missing_components() -> gix_testtools::TestResult {
    let cwd = canonicalized_tempdir()?;
    let existing = cwd.path().join("Existing");
    std::fs::create_dir(&existing)?;
    let detour = Path::new(r"missing\..\existing");
    let verbatim_cwd = cwd.path().canonicalize()?;
    let mut verbatim_detour = verbatim_cwd.clone();
    verbatim_detour.as_mut_os_string().push(r"\missing\..\existing");
    let limit = gix_path::realpath::MAX_SYMLINKS;
    let verbatim_existing = verbatim_cwd.join("Existing");
    for (path, base, expected) in [
        (detour, cwd.path(), &existing),
        (detour, verbatim_cwd.as_path(), &verbatim_existing),
        (verbatim_detour.as_path(), Path::new(""), &verbatim_existing),
    ] {
        for resolve in [realpath_strict, realpath_opts] {
            assert_eq!(
                resolve(path, base, limit)?,
                *expected,
                "native resolution recovers the directory's case in the supplied namespace for {path:?}"
            );
        }
    }
    assert_eq!(
        realpath_strict(&detour.join("MissingLeaf"), cwd.path(), limit)?,
        existing.join("MissingLeaf"),
        "native strict resolution recovers the existing parent's spelling and preserves a missing leaf"
    );
    assert_eq!(
        realpath_strict(&detour.join("MissingLeaf"), &verbatim_cwd, limit)?,
        verbatim_existing.join("MissingLeaf"),
        "a missing leaf stays in the verbatim namespace of its base directory"
    );
    assert!(
        realpath_strict(detour, cwd.path(), 0).is_err(),
        "a custom symlink limit keeps the component-wise resolver"
    );
    assert!(
        realpath_strict(Path::new(r"missing\leaf"), cwd.path(), limit).is_err(),
        "native lookup does not allow a missing parent unless it is normalized away"
    );
    Ok(())
}

#[test]
#[cfg(windows)]
fn default_lookup_resolves_dangling_symlinks() -> gix_testtools::TestResult {
    let cwd = canonicalized_tempdir()?;
    let destination = Path::new("missing-target");
    let link = Path::new("link");
    create_symlink(cwd.path().join(link), destination)?;
    for resolve in [realpath_strict, realpath_opts] {
        assert_eq!(
            resolve(link, cwd.path(), gix_path::realpath::MAX_SYMLINKS)?,
            cwd.path().join(destination),
            "a dangling link still resolves to its target rather than the link itself"
        );
    }
    Ok(())
}

#[test]
#[cfg(windows)]
fn drive_relative_paths_use_the_supplied_directory_on_the_same_drive() -> gix_testtools::TestResult {
    for cwd in [r"C:\gix-realpath-test-base", r"\\?\C:\gix-realpath-test-base"] {
        let cwd = Path::new(cwd);
        for (input, suffix) in [
            ("C:", ""),
            ("C:repo", "repo"),
            ("c:repo", "repo"),
            (r"C:repo\..\other", "other"),
        ] {
            assert_eq!(
                realpath_opts(Path::new(input), cwd, 0)?,
                cwd.join(suffix),
                "{input} uses the supplied directory on its drive, including verbatim directories"
            );
        }
        assert_eq!(
            realpath_opts(Path::new(r"C:\repo"), cwd, 0)?,
            Path::new(r"C:\repo"),
            "a fully qualified path still ignores the supplied directory"
        );
    }
    Ok(())
}

#[test]
#[cfg(windows)]
fn virtual_drive_paths_remain_absolute() -> gix_testtools::TestResult {
    let cwd = Path::new(r"C:\gix-realpath-test-base");
    for drive in ["1", "ä", "֍", "😀"] {
        for separator in ["/", r"\"] {
            let input = format!("{drive}:{separator}gix-realpath-test-missing{separator}..{separator}other");
            assert_eq!(
                realpath_opts(Path::new(&input), cwd, 0)?,
                Path::new(&format!(r"{drive}:\other")),
                "virtual drives must not be resolved against the supplied directory"
            );
            let input = format!("{drive}:{separator}..");
            assert!(
                realpath_opts(Path::new(&input), cwd, 0).is_err(),
                "parent traversal must not remove the virtual drive root"
            );
        }
    }
    Ok(())
}

#[test]
#[cfg(windows)]
fn virtual_drive_paths_preserve_unpaired_surrogates() -> gix_testtools::TestResult {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};

    let input = PathBuf::from(OsString::from_wide(&[b'1' as u16, b':' as u16, b'/' as u16, 0xd800]));
    let expected = PathBuf::from(OsString::from_wide(&[b'1' as u16, b':' as u16, b'\\' as u16, 0xd800]));
    assert_eq!(
        realpath_opts(&input, Path::new(r"C:\gix-realpath-test-base"), 0)?,
        expected,
        "native path normalization does not require the suffix to be valid Unicode"
    );
    Ok(())
}

#[test]
#[cfg(windows)]
fn drive_relative_paths_use_windows_drive_directories_when_needed() -> gix_testtools::TestResult {
    for input in ["C:", "C:gix-realpath-test-missing", "D:gix-realpath-test-missing"] {
        let input = Path::new(input);
        let expected = std::path::absolute(input)?;
        assert_eq!(
            gix_path::realpath(input)?,
            expected,
            "the convenience function agrees with Windows drive-directory lookup"
        );
        assert_eq!(
            realpath_opts(input, Path::new(r"Z:\unrelated"), 40)?,
            expected,
            "a directory on another drive cannot supply the base, so it's looked up as escape hatch"
        );
    }
    Ok(())
}

#[test]
fn parent_components_stop_at_the_filesystem_root() -> gix_testtools::TestResult {
    let root = Path::new(if cfg!(windows) { r"C:\" } else { "/" });
    for resolve in [realpath_opts, realpath_strict] {
        assert_eq!(
            resolve(Path::new("../.."), root, 0)?,
            root,
            "like Git, the component walker leaves the root unchanged"
        );
    }
    assert_validation(realpath_opts(Path::new("../.."), Path::new("relative"), 0));
    Ok(())
}

#[test]
fn parent_components_and_symlinks_follow_platform_order() -> gix_testtools::TestResult {
    let tmp = canonicalized_tempdir()?;
    let target = tmp.path().join("target/nested");
    std::fs::create_dir_all(&target)?;
    let link = tmp.path().join("link");
    #[cfg(windows)]
    std::os::windows::fs::symlink_dir(&target, &link)?;
    #[cfg(not(windows))]
    create_symlink(&link, &target)?;
    let path = link.join("../file");
    let component_wise = tmp.path().join("target/file");
    let native = if cfg!(windows) {
        tmp.path().join("file")
    } else {
        component_wise.clone()
    };
    std::fs::write(&component_wise, [])?;
    std::fs::write(tmp.path().join("file"), [])?;
    for resolve in [realpath_strict, realpath_opts] {
        assert_eq!(
            resolve(&path, tmp.path(), gix_path::realpath::MAX_SYMLINKS)?,
            native,
            "default lookup matches Git's path on this platform"
        );
        assert_eq!(
            resolve(&path, tmp.path(), 1)?,
            component_wise,
            "a custom limit follows the symlink before handling the parent component"
        );
    }
    let mut visited = Vec::new();
    assert_eq!(
        realpath_opts_visit_symlinks(&path, tmp.path(), gix_path::realpath::MAX_SYMLINKS, |path| {
            visited.push(path.to_owned());
            Ok(())
        })?,
        component_wise,
        "a symlink visitor uses component order even with the default limit"
    );
    assert!(
        realpath_strict(&link.join("missing/../file"), tmp.path(), 1).is_err(),
        "a symlink does not relax validation of the remaining path"
    );
    assert_eq!(visited, [link], "the visitor receives the link it follows");
    Ok(())
}

#[test]
fn link_cycle_is_detected() -> gix_testtools::TestResult {
    let tmp_dir = canonicalized_tempdir()?;
    let dir = tmp_dir.path();
    let link_name = "link";
    let link_destination = dir.join(link_name);
    let link_path = dir.join(link_name);
    create_symlink(&link_path, link_destination)?;
    let max_symlinks = 8;

    insta::assert_debug_snapshot!(assert_validation(realpath_opts(&link_path.join(".git"), "".as_ref(), max_symlinks)), "link cycle is detected", @"The maximum allowed number 8 of symlinks in path is exceeded");
    Ok(())
}

#[test]
fn symlink_with_absolute_path_gets_expanded() -> gix_testtools::TestResult {
    let tmp_dir = canonicalized_tempdir()?;
    let dir = tmp_dir.path();
    let link_from = dir.join("a").join("b").join("tmp_p_q_link");
    let link_to = dir.join("p").join("q");
    create_symlink(&link_from, &link_to)?;
    let max_symlinks = 8;
    assert_eq!(
        realpath_opts(&link_from.join(".git"), tmp_dir.path(), max_symlinks)?,
        link_to.join(".git"),
        "symlink with absolute path gets expanded"
    );
    Ok(())
}

#[test]
fn symlink_to_relative_path_gets_expanded_into_absolute_path() -> gix_testtools::TestResult {
    let cwd = canonicalized_tempdir()?;
    let dir = cwd.path();
    let link_name = "pq_link";
    create_symlink(dir.join("r").join(link_name), Path::new("p").join("q"))?;
    let path = Path::new(link_name).join(".git");
    assert_eq!(
        realpath_opts(&path, &dir.join("r"), 8)?,
        dir.join("r").join("p").join("q").join(".git"),
        "symlink to relative path gets expanded into absolute path"
    );
    let err = realpath_strict(&path, &dir.join("r"), 8).expect_err("the missing target components aren't final");
    assert_eq!(
        err.downcast_any_ref::<io::Error>().map(io::Error::kind),
        Some(io::ErrorKind::NotFound),
        "strict resolution applies the same rule to components from a symlink target"
    );
    Ok(())
}

#[test]
fn symlink_processing_is_disabled_if_the_value_is_zero() -> gix_testtools::TestResult {
    let cwd = canonicalized_tempdir()?;
    let link_name = "x_link";
    create_symlink(cwd.path().join(link_name), Path::new("link destination does not exist"))?;
    insta::assert_debug_snapshot!(assert_validation(realpath_opts(&Path::new(link_name).join(".git"), cwd.path(), 0)), "symlink processing is disabled if the value is zero", @"The maximum allowed number 0 of symlinks in path is exceeded");
    Ok(())
}

fn create_symlink(from: impl AsRef<Path>, to: impl AsRef<Path>) -> std::io::Result<()> {
    std::fs::create_dir_all(from.as_ref().parent().unwrap())?;

    #[cfg(not(windows))]
    {
        std::os::unix::fs::symlink(to, from)
    }

    #[cfg(windows)]
    std::os::windows::fs::symlink_file(to, from)
}

fn canonicalized_tempdir() -> std::result::Result<tempfile::TempDir, Box<dyn std::error::Error + Send + Sync>> {
    let canonicalized_tempdir = gix_path::realpath(std::env::temp_dir())?;
    Ok(tempfile::tempdir_in(canonicalized_tempdir)?)
}
