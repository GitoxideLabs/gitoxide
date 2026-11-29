mod from_git_dir_file {
    use gix_testtools::{Result, TestResult};
    use std::{
        io::Write,
        path::{Path, PathBuf},
    };

    use gix_testtools::tempfile::NamedTempFile;

    #[cfg(not(windows))]
    #[test]
    fn absolute_path_unix() -> TestResult {
        let (path, _) = write_and_read(b"gitdir: /absolute/path/.git")?;
        assert_eq!(path, Path::new("/absolute/path/.git"));
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn absolute_path_windows() -> TestResult {
        let (path, _) = write_and_read(b"gitdir: C:/absolute/path/.git")?;
        assert_eq!(path, Path::new("C:/absolute/path/.git"));

        let (path, _) = write_and_read(br"gitdir: C:\absolute\path\.git")?;
        assert_eq!(path, Path::new(r"C:\absolute\path\.git"));
        Ok(())
    }

    #[test]
    fn relative_path_is_made_absolute_relative_to_containing_dir() -> TestResult {
        let (path, gitdir_file) = write_and_read(b"gitdir: relative/path")?;
        assert_eq!(path, gitdir_file.parent().unwrap().join(Path::new("relative/path")));
        Ok(())
    }

    fn write_and_read(content: &[u8]) -> Result<(PathBuf, PathBuf)> {
        let file = gitdir_with_content(content)?;
        Ok((gix_discover::path::from_gitdir_file(file.path())?, file.path().into()))
    }

    fn gitdir_with_content(content: &[u8]) -> std::io::Result<NamedTempFile> {
        let mut file = tempfile::NamedTempFile::new()?;
        file.write_all(content)?;
        Ok(file)
    }
}

mod from_plain_file_relative_to_file {
    use crate::path::plain_file_with_content;
    use bstr::ByteSlice;
    use gix_testtools::{Result, TestResult};
    use std::path::{Path, PathBuf};

    #[test]
    fn trailing_whitespace_in_worktree_backlinks_matches_git() -> TestResult {
        let Some(fixture) =
            gix_testtools::scripted_fixture_read_only_with_git_version("make_worktree_gitdir_files.sh", |version| {
                version >= (2, 35, 0)
            })?
        else {
            return Ok(());
        };
        for case in ["git-whitespace", "form-feed", "non-breaking-space"] {
            let case_dir = fixture.join(case);
            let baseline = std::fs::read(case_dir.join("worktree-list"))?;
            let expected = baseline
                .split(|&byte| byte == b'\0')
                .rev()
                .find_map(|record| record.strip_prefix(b"worktree "))
                .expect("Git lists the linked worktree after the main worktree");
            let expected = gix_path::from_bstr(expected.as_bstr())?;
            let gitfile = gix_discover::path::from_plain_file_relative_to_file(&case_dir.join("gitdir"))
                .expect("the fixture has a gitdir file")?;
            assert_eq!(
                gix_discover::path::without_dot_git_dir(gitfile).as_path(),
                expected.as_ref(),
                "{case}: trim the same bytes as git worktree list"
            );
        }
        Ok(())
    }

    #[test]
    fn relative_path_is_made_absolute_relative_to_containing_dir() -> TestResult {
        let (path, plain_file) = write_and_read(b"relative/path\n")?;
        assert_eq!(path, plain_file.parent().unwrap().join(Path::new("relative/path")));
        Ok(())
    }

    #[test]
    fn empty_or_whitespace_only_path_is_invalid() -> TestResult {
        let mut error_snapshots = Vec::new();
        for content in [b"".as_slice(), b"   \n".as_slice()] {
            let file = plain_file_with_content(content)?;
            let err = gix_discover::path::from_plain_file_relative_to_file(file.path())
                .expect("file exists")
                .expect_err("empty paths must be rejected");
            error_snapshots.push(gix_testtools::redact_debug_snapshot(
                &(err),
                &[(&(file.path()).to_string_lossy(), "<path-file>")],
            ));
            assert_eq!(
                err.kind(),
                std::io::ErrorKind::InvalidData,
                "empty plain path files are malformed, just like in Git"
            );
        }
        insta::assert_debug_snapshot!(error_snapshots, "empty or whitespace only path is invalid", @r#"
        [
            Custom {
                kind: InvalidData,
                error: "Refusing to read an empty path from \"<path-file>\"",
            },
            Custom {
                kind: InvalidData,
                error: "Refusing to read an empty path from \"<path-file>\"",
            },
        ]
        "#);
        Ok(())
    }

    fn write_and_read(content: &[u8]) -> Result<(PathBuf, PathBuf)> {
        let file = plain_file_with_content(content)?;
        Ok((
            gix_discover::path::from_plain_file_relative_to_file(file.path())
                .expect("file exists")
                .expect("valid plain path"),
            file.path().into(),
        ))
    }
}

mod from_plain_file {
    use gix_testtools::TestResult;
    use std::path::Path;

    #[test]
    fn commondir_strips_only_trailing_cr_and_lf() -> TestResult {
        let fixture = gix_testtools::scripted_fixture_read_only("make_commondir_files.sh")?;
        for (case, expected) in [
            ("trailing-space", "relative/space "),
            ("trailing-nbsp", "relative/nbsp\u{a0}"),
            ("space-only", " "),
        ] {
            let path = gix_discover::path::from_plain_file(&fixture.join(case).join("commondir"))
                .expect("the commondir file exists")?;
            assert_eq!(path, Path::new(expected), "{case}: whitespace is part of the path");
        }
        Ok(())
    }

    #[test]
    fn empty_path_is_invalid() -> TestResult {
        let fixture = gix_testtools::scripted_fixture_read_only("make_commondir_files.sh")?;
        let mut error_snapshots = Vec::new();
        for case in ["empty", "crlf-only"] {
            let file = fixture.join(case).join("commondir");
            let err = gix_discover::path::from_plain_file(&file)
                .expect("the commondir file exists")
                .expect_err("empty paths must be rejected");
            error_snapshots.push(gix_testtools::redact_debug_snapshot(
                &err,
                &[(&file.to_string_lossy(), "<path-file>")],
            ));
            assert_eq!(
                err.kind(),
                std::io::ErrorKind::InvalidData,
                "empty plain path files are malformed, just like in Git"
            );
        }
        insta::assert_debug_snapshot!(error_snapshots, "empty commondir path is invalid", @r#"
        [
            Custom {
                kind: InvalidData,
                error: "Refusing to read an empty path from \"<path-file>\"",
            },
            Custom {
                kind: InvalidData,
                error: "Refusing to read an empty path from \"<path-file>\"",
            },
        ]
        "#);
        Ok(())
    }
}

fn plain_file_with_content(content: &[u8]) -> std::io::Result<tempfile::NamedTempFile> {
    let mut file = tempfile::NamedTempFile::new()?;
    std::io::Write::write_all(&mut file, content)?;
    Ok(file)
}

#[test]
fn repository_kind() {
    use gix_discover::path::{RepositoryKind::*, repository_kind};
    assert_eq!(repository_kind("hello".as_ref()), None);
    assert_eq!(repository_kind(".git".as_ref()), Some(Common));
    assert_eq!(repository_kind("foo/.git".as_ref()), Some(Common));
    assert_eq!(
        repository_kind("foo/other.git".as_ref()),
        None,
        "it makes no assumption beyond the standard name, nor does it consider suffixes"
    );
    assert_eq!(repository_kind(".git/modules".as_ref()), None);
    assert_eq!(
        repository_kind(".git/modules/actual-submodule".as_ref()),
        Some(Submodule)
    );
    assert_eq!(
        repository_kind(".git/worktrees/actual-worktree".as_ref()),
        Some(LinkedWorktree)
    );
}
