use gix_error::Result;
use std::{
    io,
    path::{Path, PathBuf},
    time::Duration,
};

use bstr::ByteVec;
use gix_path::{realpath, realpath::Options};

fn limit(max_symlinks: u8) -> Options<'static> {
    Options::default().with_max_symlinks(max_symlinks)
}

#[test]
fn explicit_base_and_unicode_composition() -> gix_testtools::TestResult {
    let tmp = canonicalized_tempdir()?;
    let cwd = tmp.path();
    let decomposed = "missing-e\u{301}";
    assert_eq!(
        Options::default().resolve_relative(decomposed, cwd)?,
        cwd.join(decomposed),
        "relative names use the supplied base and retain their spelling by default"
    );
    assert_eq!(
        Options::default()
            .with_precompose_unicode(true)
            .resolve_relative(decomposed, cwd)?,
        cwd.join("missing-é"),
        "precomposition also applies to the missing leaf"
    );
    for invalid in [Path::new(""), Path::new("relative")] {
        assert_validation(Options::default().resolve_relative("leaf", invalid));
        assert_validation(Options::default().resolve_relative(cwd, invalid));
    }
    Ok(())
}

#[test]
fn a_base_is_only_needed_for_relative_input() -> gix_testtools::TestResult {
    let tmp = canonicalized_tempdir()?;
    let absolute = tmp.path().join("missing");
    assert_eq!(realpath(&absolute)?, absolute, "absolute input needs no base");
    assert_eq!(
        limit(0).resolve(&absolute)?,
        absolute,
        "the component walker needs no base for absolute input either"
    );
    assert_eq!(
        Options::default().resolve_relative("missing", Some(tmp.path()))?,
        absolute,
        "an optional base anchors relative input"
    );
    assert_validation(Options::default().resolve_relative("missing", None));
    assert_eq!(
        Options::default().resolve_relative(&absolute, None)?,
        absolute,
        "an absent optional base still accepts fully qualified input"
    );
    for path in [".", "..", "missing", "missing/../other"] {
        assert_validation(realpath(path));
        assert_validation(limit(0).resolve(path));
    }
    #[cfg(windows)]
    for path in [r"\missing", r"C:missing", r"C:", r"1:missing"] {
        assert_validation(realpath(path));
        assert_validation(limit(0).resolve(path));
    }
    Ok(())
}

#[test]
fn precomposition_happens_after_following_symlinks() -> gix_testtools::TestResult {
    let tmp = canonicalized_tempdir()?;
    let cwd = tmp.path();
    let link = "link-e\u{301}";
    create_symlink(cwd.join(link), "target-a\u{308}")?;
    let mut visited = Vec::new();
    let resolved = limit(1)
        .with_precompose_unicode(true)
        .with_symlink_visitor(&mut |path| {
            visited.push(path.to_owned());
            Ok(())
        })
        .resolve_relative(link, cwd)?;
    assert_eq!(visited, [cwd.join(link)], "the visitor sees the actual link spelling");
    assert_eq!(resolved, cwd.join("target-ä"), "the symlink target is precomposed");
    Ok(())
}

fn assert_validation<T>(result: Result<T>) -> gix_error::Error {
    let err = result.err().expect("input should be invalid");
    assert!(err.is_validation(), "error should be classified as validation");
    err
}

#[test]
fn fuzzed_timeout() -> gix_testtools::TestResult {
    let path = PathBuf::from(std::fs::read("tests/fixtures/fuzzed/54k-path-components.path")?.into_string()?);
    assert_eq!(path.components().count(), 54862);
    let cwd = std::env::current_dir()?;
    let start = std::time::Instant::now();
    assert!(
        Options::default().resolve_relative(&path, cwd.as_path()).is_err(),
        "reject the fuzzed path even if a filesystem lookup fails before the work limit is reached"
    );
    assert!(
        start.elapsed() < Duration::from_millis(if cfg!(windows) { 2000 } else { 1000 }),
        "took too long: {:.02} , we can't take too much time for this, and should keep the amount of work reasonable\
        as paths can be part of URls which sometimes are canonicalized",
        start.elapsed().as_secs_f32()
    );
    let cwd = cwd.join(gix_testtools::fixture_path("fuzzed"));
    let detours = "missing/../".repeat(2049);
    let err = assert_validation(limit(0).resolve_relative(&detours, cwd.as_path()));
    insta::assert_debug_snapshot!(err, "the work limit also applies when each individual lookup uses a short path", @"Cannot resolve symlinks in path with more than 2048 components (takes too long)");
    Ok(())
}

#[test]
fn assorted() -> gix_testtools::TestResult {
    let cwd = tempfile::tempdir()?;
    let cwd = cwd.path();

    insta::assert_debug_snapshot!(assert_validation(limit(0).resolve_relative("", cwd)), "assorted", @"Empty is not a valid path");

    assert_eq!(
        limit(0).resolve_relative("b/.git", cwd)?,
        cwd.join("b").join(".git"),
        "relative paths are prefixed with current dir"
    );

    assert_eq!(
        limit(0).resolve_relative("b//.git", cwd)?,
        cwd.join("b").join(".git"),
        "empty path components are ignored"
    );

    assert_eq!(
        limit(0).resolve_relative("./tmp/.git", cwd)?,
        cwd.join("tmp").join(".git"),
        "path starting with dot is relative and is prefixed with current dir"
    );

    assert_eq!(
        limit(0).resolve_relative("./tmp/a/./.git", cwd)?,
        cwd.join("tmp").join("a").join(".git"),
        "all ./ path components are ignored unless they the one at the beginning of the path"
    );

    assert_eq!(
        limit(0).resolve_relative("./b/../tmp/.git", cwd)?,
        cwd.join("tmp").join(".git"),
        "dot dot goes to parent path component"
    );

    {
        #[cfg(not(windows))]
        let absolute_path = Path::new("/c/d/.git");
        #[cfg(windows)]
        let absolute_path = Path::new(r"C:\c\d\.git");
        assert_eq!(
            limit(0).resolve(absolute_path)?,
            absolute_path,
            "absolute path without symlinks has nothing to resolve and remains unchanged"
        );
    }

    Ok(())
}

#[test]
fn missing_components() -> gix_testtools::TestResult {
    let strict = || Options::strict().with_max_symlinks(0);
    let cwd = Options::default().resolve_relative(
        gix_testtools::fixture_path("fuzzed"),
        std::env::current_dir()?.as_path(),
    )?;
    assert_eq!(
        strict().resolve_relative("../fuzzed/missing", cwd.as_path())?,
        cwd.join("missing"),
        "strict resolution permits a missing final component"
    );
    for (path, resolved) in [
        ("missing/leaf", "missing/leaf"),
        ("missing/../leaf", "leaf"),
        ("missing/", "missing"),
        ("missing/.", "missing"),
    ] {
        let err = strict()
            .resolve_relative(path, cwd.as_path())
            .expect_err("the missing component isn't final");
        assert_eq!(
            err.downcast_any_ref::<io::Error>().map(io::Error::kind),
            Some(io::ErrorKind::NotFound),
            "strict resolution reports the missing component in {path}"
        );
        assert_eq!(
            strict()
                .with_allow_missing_parents(true)
                .resolve_relative(path, cwd.as_path())?,
            cwd.join(resolved),
            "allowing missing parents switches strict options back to forgiving resolution for {path}"
        );
    }
    Ok(())
}

#[test]
fn non_directory_components() -> gix_testtools::TestResult {
    let cwd = Options::default().resolve_relative(
        gix_testtools::fixture_path("fuzzed"),
        std::env::current_dir()?.as_path(),
    )?;
    let file = "54k-path-components.path";
    for allow_missing_parents in [true, false] {
        for (path, resolved) in [(format!("{file}/../leaf"), "leaf"), (format!("{file}/."), file)] {
            assert_eq!(
                limit(0)
                    .with_allow_missing_parents(allow_missing_parents)
                    .resolve_relative(&path, cwd.as_path())?,
                cwd.join(resolved),
                "like Git, handle `.` and `..` without requiring {file} to be a directory"
            );
        }
    }
    let err = realpath(cwd.join(file).join("leaf")).expect_err("don't ignore non-missing lookup errors");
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
    let verbatim_existing = verbatim_cwd.join("Existing");
    for (path, base, expected) in [
        (detour, cwd.path(), &existing),
        (detour, verbatim_cwd.as_path(), &verbatim_existing),
        (verbatim_detour.as_path(), cwd.path(), &verbatim_existing),
    ] {
        for options in [Options::strict(), Options::default()] {
            assert_eq!(
                options.resolve_relative(path, base)?,
                *expected,
                "native resolution recovers the directory's case in the supplied namespace for {path:?}"
            );
        }
    }
    assert_eq!(
        Options::strict().resolve_relative(detour.join("MissingLeaf"), cwd.path())?,
        existing.join("MissingLeaf"),
        "native strict resolution recovers the existing parent's spelling and preserves a missing leaf"
    );
    assert_eq!(
        Options::strict().resolve_relative(detour.join("MissingLeaf"), verbatim_cwd.as_path())?,
        verbatim_existing.join("MissingLeaf"),
        "a missing leaf stays in the verbatim namespace of its base directory"
    );
    assert!(
        Options::strict()
            .with_max_symlinks(0)
            .resolve_relative(detour, cwd.path())
            .is_err(),
        "a custom symlink limit keeps the component-wise resolver"
    );
    assert!(
        Options::strict().resolve_relative(r"missing\leaf", cwd.path()).is_err(),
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
    for options in [Options::strict(), Options::default()] {
        assert_eq!(
            options.resolve_relative(link, cwd.path())?,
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
                limit(0).resolve_relative(input, cwd)?,
                cwd.join(suffix),
                "{input} uses the supplied directory on its drive, including verbatim directories"
            );
        }
        assert_eq!(
            limit(0).resolve_relative(r"C:\repo", cwd)?,
            Path::new(r"C:\repo"),
            "a fully qualified path still ignores the supplied directory"
        );
    }
    Ok(())
}

#[test]
#[cfg(windows)]
fn virtual_drive_paths_remain_absolute() -> gix_testtools::TestResult {
    for drive in ["1", "ä", "֍", "😀"] {
        for separator in ["/", r"\"] {
            let input = format!("{drive}:{separator}gix-realpath-test-missing{separator}..{separator}other");
            assert_eq!(
                limit(0).resolve(&input)?,
                Path::new(&format!(r"{drive}:\other")),
                "virtual drives must not be resolved against the supplied directory"
            );
            let input = format!("{drive}:{separator}..");
            assert!(
                limit(0).resolve(&input).is_err(),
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
        limit(0).resolve(&input)?,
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
            Options::default().resolve_relative(input, std::env::current_dir()?.as_path())?,
            expected,
            "the default lookup agrees with Windows drive-directory lookup"
        );
        assert_eq!(
            limit(40).resolve_relative(input, Path::new(r"Z:\unrelated"))?,
            expected,
            "a directory on another drive cannot supply the base, so it's looked up as escape hatch"
        );
    }
    Ok(())
}

#[test]
fn parent_components_stop_at_the_filesystem_root() -> gix_testtools::TestResult {
    let root = Path::new(if cfg!(windows) { r"C:\" } else { "/" });
    for allow_missing_parents in [true, false] {
        assert_eq!(
            limit(0)
                .with_allow_missing_parents(allow_missing_parents)
                .resolve_relative("../..", root)?,
            root,
            "like Git, the component walker leaves the root unchanged"
        );
    }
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
    for allow_missing_parents in [false, true] {
        assert_eq!(
            Options::default()
                .with_allow_missing_parents(allow_missing_parents)
                .resolve_relative(&path, tmp.path())?,
            native,
            "default lookup matches Git's path on this platform"
        );
        assert_eq!(
            limit(1)
                .with_allow_missing_parents(allow_missing_parents)
                .resolve_relative(&path, tmp.path())?,
            component_wise,
            "a custom limit follows the symlink before handling the parent component"
        );
    }
    let mut visited = Vec::new();
    assert_eq!(
        Options::default()
            .with_symlink_visitor(&mut |path| {
                visited.push(path.to_owned());
                Ok(())
            })
            .resolve_relative(&path, tmp.path())?,
        component_wise,
        "a symlink visitor uses component order even with the default limit"
    );
    assert!(
        Options::strict()
            .with_max_symlinks(1)
            .resolve_relative(link.join("missing/../file"), tmp.path())
            .is_err(),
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

    insta::assert_debug_snapshot!(assert_validation(limit(8).resolve_relative(link_path.join(".git"), dir)), "link cycle is detected", @"The maximum allowed number 8 of symlinks in path is exceeded");
    Ok(())
}

#[test]
fn symlink_with_absolute_path_gets_expanded() -> gix_testtools::TestResult {
    let tmp_dir = canonicalized_tempdir()?;
    let dir = tmp_dir.path();
    let link_from = dir.join("a").join("b").join("tmp_p_q_link");
    let link_to = dir.join("p").join("q");
    create_symlink(&link_from, &link_to)?;
    assert_eq!(
        limit(8).resolve_relative(link_from.join(".git"), dir)?,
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
        limit(8).resolve_relative(&path, dir.join("r").as_path())?,
        dir.join("r").join("p").join("q").join(".git"),
        "symlink to relative path gets expanded into absolute path"
    );
    let err = Options::strict()
        .with_max_symlinks(8)
        .resolve_relative(&path, dir.join("r").as_path())
        .expect_err("the missing target components aren't final");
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
    insta::assert_debug_snapshot!(assert_validation(limit(0).resolve_relative(Path::new(link_name).join(".git"), cwd.path())), "symlink processing is disabled if the value is zero", @"The maximum allowed number 0 of symlinks in path is exceeded");
    Ok(())
}

fn create_symlink(from: impl AsRef<Path>, to: impl AsRef<Path>) -> std::io::Result<()> {
    std::fs::create_dir_all(from.as_ref().parent().expect("a link has a parent directory"))?;

    #[cfg(not(windows))]
    {
        std::os::unix::fs::symlink(to, from)
    }

    #[cfg(windows)]
    std::os::windows::fs::symlink_file(to, from)
}

fn canonicalized_tempdir() -> std::result::Result<tempfile::TempDir, Box<dyn std::error::Error + Send + Sync>> {
    let canonicalized_tempdir =
        Options::default().resolve_relative(std::env::temp_dir(), std::env::current_dir()?.as_path())?;
    Ok(tempfile::tempdir_in(canonicalized_tempdir)?)
}
