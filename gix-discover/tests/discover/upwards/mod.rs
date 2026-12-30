use gix_testtools::{Result, TestResult};
use std::path::PathBuf;

use gix_discover::repository::Kind;

fn expected_trust() -> gix_sec::Trust {
    if std::env::var_os("GIX_TEST_EXPECT_REDUCED_TRUST").is_some() {
        gix_sec::Trust::Reduced
    } else {
        gix_sec::Trust::Full
    }
}

mod ceiling_dirs;

fn optional_repository_missing(err: &gix_error::Error) -> bool {
    use gix_discover::upwards::Error;
    matches!(
        err.downcast_any_ref::<Error>(),
        Some(
            Error::NoGitRepository { .. }
                | Error::NoGitRepositoryWithinCeiling { .. }
                | Error::NoGitRepositoryWithinFs { .. }
        )
    )
}

#[test]
fn discovery_error_variants_are_intrinsically_classified() {
    use gix_discover::upwards::Error;
    use gix_error::{ErrorExt, message};

    for err in [
        Error::NoGitRepository { path: "start".into() },
        Error::NoGitRepositoryWithinCeiling {
            path: "start".into(),
            ceiling_height: 1,
        },
        Error::NoGitRepositoryWithinFs {
            path: "start".into(),
            limit: "limit".into(),
        },
        Error::NoTrustedGitRepository {
            path: "start".into(),
            candidate: "candidate".into(),
            required: gix_sec::Trust::Full,
            trust: gix_sec::Trust::Reduced,
        },
    ] {
        let rejected_trust = matches!(err, Error::NoTrustedGitRepository { .. });
        let err = err.raise_erased();
        assert_eq!(
            err.is_not_found(),
            !rejected_trust,
            "only absent repositories are not found"
        );
        assert_eq!(
            err.is_permission_denied(),
            rejected_trust,
            "trust rejection requires authorization"
        );

        let err = err.raise(message("repository discovery failed")).into_error();
        assert_eq!(
            err.is_not_found(),
            !rejected_trust,
            "classification survives context and conversion"
        );
        assert_eq!(
            err.is_permission_denied(),
            rejected_trust,
            "authorization classification survives context"
        );
        assert!(
            err.downcast_any_ref::<Error>().is_some(),
            "the concrete discovery error remains available for recovery"
        );
        assert!(
            err.classify()
                .next()
                .expect("intrinsic classification")
                .error()
                .is::<Error>(),
            "the classification identifies the discovery error rather than its marker"
        );
    }
}

#[test]
fn optional_repository_recovery_excludes_io_and_untrusted_candidates() -> TestResult {
    use gix_discover::upwards::{Error, Options, TrustPolicy};
    use gix_error::ErrorExt;

    let root = gix_testtools::tempfile::tempdir()?;
    let start = root.path().join("not-a-repository");
    std::fs::create_dir(&start)?;
    let options = || Options {
        current_dir: Some(root.path()),
        trust: TrustPolicy::Assume(gix_sec::Trust::Reduced),
        cross_fs: true,
        ..Default::default()
    };
    let err = gix_discover::upwards_opts(&start, options()).expect_err("no repository in temporary ancestry");
    assert!(
        optional_repository_missing(&err),
        "exhausting the search allows the optional-repository fallback"
    );
    assert!(
        err.is_not_found(),
        "missing repositories retain their broad classification"
    );
    assert!(
        matches!(err.downcast_any_ref::<Error>(), Some(Error::NoGitRepository { path }) if path == &start),
        "discovery retains the starting path"
    );
    assert!(
        err.classify()
            .next()
            .expect("not-found classification")
            .error()
            .is::<Error>(),
        "the classification identifies the discovery error"
    );

    let err = gix_discover::upwards_opts(&start.join("missing"), options()).expect_err("the input directory is absent");
    assert!(
        err.is_not_found(),
        "missing directories also have the broad NotFound class"
    );
    assert!(
        !optional_repository_missing(&err),
        "missing-directory I/O is not an optional repository outcome"
    );
    assert!(
        err.downcast_any_ref::<std::io::Error>().is_some(),
        "the original I/O cause is retained"
    );

    let err = Error::NoTrustedGitRepository {
        path: start.clone(),
        candidate: start.join(".git"),
        required: gix_sec::Trust::Full,
        trust: gix_sec::Trust::Reduced,
    }
    .raise();
    assert!(
        err.is_permission_denied() && !err.is_not_found(),
        "a present but untrusted repository requires authorization, not an absence fallback"
    );
    assert!(
        !optional_repository_missing(&err),
        "the fallback must propagate untrusted candidates"
    );
    Ok(())
}

// macOS filesystems require valid UTF-8 names.
#[cfg(all(unix, not(target_os = "macos")))]
#[test]
fn discovery_errors_preserve_non_utf8_paths() -> TestResult {
    use std::os::unix::ffi::OsStrExt;

    let root = gix_testtools::tempfile::tempdir()?;
    let start = root.path().join(std::ffi::OsStr::from_bytes(b"directory-\xff"));
    std::fs::create_dir(&start)?;
    let err = gix_discover::upwards_opts(
        &start,
        gix_discover::upwards::Options {
            current_dir: Some(root.path()),
            ceiling_dirs: vec![root.path().to_owned()],
            trust: gix_discover::upwards::TrustPolicy::Assume(gix_sec::Trust::Reduced),
            ..Default::default()
        },
    )
    .expect_err("no repository before the ceiling");
    assert!(
        matches!(err.downcast_any_ref::<gix_discover::upwards::Error>(),
            Some(gix_discover::upwards::Error::NoGitRepositoryWithinCeiling { path, ceiling_height: 1 }) if path == &start),
        "the payload preserves native path bytes and stops before searching the ceiling directory"
    );
    Ok(())
}

#[test]
fn can_override_computed_trust() -> TestResult {
    let dir = repo_path()?.join("some/very/deeply/nested/subdir");
    let overridden_trust = match expected_trust() {
        gix_sec::Trust::Full => gix_sec::Trust::Reduced,
        gix_sec::Trust::Reduced => gix_sec::Trust::Full,
    };

    let outcome = gix_discover::upwards_opts(
        &dir,
        gix_discover::upwards::Options {
            trust: gix_discover::upwards::TrustPolicy::Assume(overridden_trust),
            ..Default::default()
        },
    )?;

    assert_eq!(
        outcome.kind,
        Kind::WorkTree { linked_git_dir: None },
        "discovery still finds the worktree"
    );
    assert_eq!(
        outcome.trust, overridden_trust,
        "the caller-provided trust is returned instead of the computed ownership trust"
    );
    if expected_trust() == gix_sec::Trust::Reduced {
        let err = gix_discover::upwards_opts(
            &dir,
            gix_discover::upwards::Options {
                trust: gix_discover::upwards::TrustPolicy::Required(gix_sec::Trust::Full),
                ..Default::default()
            },
        )
        .expect_err("a foreign-owned fixture cannot meet full trust");
        assert!(
            matches!(err.downcast_any_ref::<gix_discover::upwards::Error>(),
                Some(gix_discover::upwards::Error::NoTrustedGitRepository {
                    path, candidate, required: gix_sec::Trust::Full, trust: gix_sec::Trust::Reduced,
                }) if path == &dir && candidate.ends_with(".git")),
            "trust rejection retains the search path, candidate, and both trust levels"
        );
        assert!(
            !optional_repository_missing(&err),
            "an untrusted repository must be propagated"
        );
    }
    Ok(())
}

#[test]
fn from_bare_git_dir() -> TestResult {
    let dir = repo_path()?.join("bare.git");
    let outcome = gix_discover::upwards(&dir)?;
    assert!(outcome.probe.is_direct(), "the bare directory itself matched");
    assert_eq!(outcome.candidate, dir);
    assert_eq!(outcome.trust, expected_trust());
    let path = outcome.into_path();
    assert_eq!(path.as_ref(), dir, "the bare .git dir is directly returned");
    assert_eq!(path.kind(), Kind::PossiblyBare);
    Ok(())
}

#[test]
fn from_bare_with_index() -> TestResult {
    let dir = repo_path()?.join("bare-with-index.git");
    let outcome = gix_discover::upwards(&dir)?;
    assert_eq!(outcome.trust, expected_trust());
    let path = outcome.into_path();
    assert_eq!(path.as_ref(), dir, "the bare .git dir is directly returned");
    assert_eq!(path.kind(), Kind::PossiblyBare);
    Ok(())
}

#[test]
fn from_non_bare_without_index() -> TestResult {
    let dir = repo_path()?.join("non-bare-without-index");
    let outcome = gix_discover::upwards(&dir)?;
    assert_eq!(outcome.trust, expected_trust());
    let path = outcome.into_path();
    assert_eq!(path.as_ref(), dir, "now we refer to a worktree");
    assert_eq!(path.kind(), Kind::WorkTree { linked_git_dir: None });
    Ok(())
}

#[test]
fn from_non_bare_repo_with_git_extension() -> TestResult {
    let dir = repo_path()?.join("repo.git");
    let outcome = gix_discover::upwards(&dir)?;
    assert_eq!(outcome.trust, expected_trust());
    let path = outcome.into_path();
    assert_eq!(
        path.as_ref(),
        dir,
        "a non-bare repository named repo.git is returned as a worktree"
    );
    assert_eq!(path.kind(), Kind::WorkTree { linked_git_dir: None });
    Ok(())
}

#[test]
fn from_bare_git_dir_without_config_file() -> TestResult {
    for name in ["bare-no-config.git", "bare-no-config-after-init.git"] {
        let dir = repo_path()?.join(name);
        let outcome = gix_discover::upwards(&dir)?;
        assert_eq!(outcome.trust, expected_trust());
        let path = outcome.into_path();
        assert_eq!(path.as_ref(), dir, "the bare .git dir is directly returned");
        assert_eq!(path.kind(), Kind::PossiblyBare);
    }
    Ok(())
}

#[test]
fn from_inside_bare_git_dir() -> TestResult {
    let git_dir = repo_path()?.join("bare.git");
    let dir = git_dir.join("objects");
    let outcome = gix_discover::upwards(&dir)?;
    assert_eq!(outcome.trust, expected_trust());
    let path = outcome.into_path();
    assert_eq!(
        path.as_ref(),
        git_dir,
        "the bare .git dir is found while traversing upwards"
    );
    assert_eq!(path.kind(), Kind::PossiblyBare);
    Ok(())
}

#[test]
fn from_git_dir() -> TestResult {
    let dir = repo_path()?.join(".git");
    let outcome = gix_discover::upwards(&dir)?;
    assert!(outcome.probe.is_direct(), "a directory named .git can itself match");
    assert_eq!(outcome.trust, expected_trust());
    assert_eq!(outcome.kind, Kind::WorkTree { linked_git_dir: None });
    assert_eq!(
        outcome.into_repository_and_work_tree_directories().0,
        dir,
        "the .git dir is directly returned if valid"
    );
    Ok(())
}

#[test]
fn from_working_dir() -> TestResult {
    let dir = repo_path()?;
    let outcome = gix_discover::upwards(&dir)?;
    assert!(
        !outcome.probe.is_direct(),
        "the checkout matched through its .git entry"
    );
    assert_eq!(outcome.candidate, dir.join(".git"));
    assert_eq!(outcome.trust, expected_trust());
    let path = outcome.into_path();
    assert_eq!(path.as_ref(), dir, "a working tree dir yields the git dir");
    assert_eq!(path.kind(), Kind::WorkTree { linked_git_dir: None });
    Ok(())
}

#[test]
fn from_working_dir_no_config() -> TestResult {
    for name in ["worktree-no-config-after-init", "worktree-no-config"] {
        let dir = repo_path()?.join(name);
        let outcome = gix_discover::upwards(&dir)?;
        assert_eq!(outcome.trust, expected_trust());
        let path = outcome.into_path();
        assert_eq!(path.kind(), Kind::WorkTree { linked_git_dir: None });
        assert_eq!(path.as_ref(), dir, "a working tree dir yields the git dir");
    }
    Ok(())
}

#[test]
fn from_nested_dir() -> TestResult {
    let working_dir = repo_path()?;
    let dir = working_dir.join("some/very/deeply/nested/subdir");
    let outcome = gix_discover::upwards(&dir)?;
    assert_eq!(outcome.trust, expected_trust());
    let path = outcome.into_path();
    assert_eq!(path.kind(), Kind::WorkTree { linked_git_dir: None });
    assert_eq!(path.as_ref(), working_dir, "a working tree dir yields the git dir");
    Ok(())
}

#[test]
fn dot_git_entry_precedes_a_direct_match_even_inside_dot_git() -> TestResult {
    let root = gix_testtools::scripted_fixture_read_only("make_nested_repos.sh")?.join("collision");
    let start = root.join(".git");
    let git_dir = std::fs::read_to_string(root.join("git-dir"))?;
    assert_eq!(git_dir.trim(), ".git", "Git chose the nested repository");
    let outcome = gix_discover::upwards(&start)?;
    assert_eq!(outcome.probe, gix_discover::upwards::Probe::DotGit);
    assert_eq!(outcome.candidate, start.join(git_dir.trim()));
    Ok(())
}

#[test]
fn an_invalid_dot_git_directory_does_not_skip_ancestors() -> TestResult {
    let repo = repo_path()?;
    let repo = gix_path::realpath(&repo, None)?;
    let start = repo.join("non-repo/.git");

    let path = gix_discover::upwards(&start)?.into_path();
    assert_eq!(
        path.as_ref(),
        repo,
        "after rejecting an invalid `.git`, discovery checks every physical ancestor"
    );
    Ok(())
}

#[test]
#[cfg(unix)]
fn from_symlinked_nested_dir_follows_target_ancestors() -> TestResult {
    let root = gix_testtools::scripted_fixture_read_only("make_symlinked_nested_repo.sh")?;
    for link in ["lexical-parent/link", "same-admin/link", "root-parent-link"] {
        let outcome = gix_discover::upwards(&root.join(link))?;
        assert_eq!(outcome.trust, expected_trust());
        let path = outcome.into_path();
        assert_eq!(
            path.kind(),
            Kind::WorkTree { linked_git_dir: None },
            "discovery through {link} finds the target's worktree"
        );
        assert_eq!(
            gix_path::realpath(path.as_ref(), None)?,
            gix_path::realpath(&root, None)?,
            "the checkout through {link} must be the physical parent even when the Git directory is shared"
        );
    }
    Ok(())
}

#[test]
#[cfg(unix)]
fn symlink_is_resolved_before_parent_component() -> TestResult {
    let root = gix_testtools::scripted_fixture_read_only("make_symlinked_nested_repo.sh")?;

    for path in [
        "lexical-parent/link/real-dir/..",
        "lexical-parent/link/real-dir",
        "lexical-parent/link/..",
        "lexical-parent/link",
    ] {
        let actual = gix_discover::upwards(&root.join(path))?.into_path();
        assert_eq!(
            gix_path::realpath(actual.as_ref(), None)?,
            gix_path::realpath(&root, None)?,
            "{path} follows the symlink before ascending, just like Git"
        );
    }
    Ok(())
}

#[test]
fn relative_candidates_remain_usable_from_the_configured_current_dir() -> TestResult {
    use std::path::Path;

    let root = repo_path()?;
    for (base, start, candidate, worktree) in [
        ("bare.git", "objects", ".", None),
        ("bare.git/objects", ".", "..", None),
        ("subdir", "../bare.git/objects", "../bare.git", None),
        (".git", "objects", "../.git", Some("..")),
        ("worktrees/a", ".", ".git", Some(".")),
    ] {
        let cwd = root.join(base);
        let outcome = gix_discover::upwards_opts(
            Path::new(start),
            gix_discover::upwards::Options {
                current_dir: Some(&cwd),
                ..Default::default()
            },
        )?;
        assert_eq!(outcome.candidate, Path::new(candidate), "{start} from {base}");
        let (git_dir, work_dir) = outcome.into_repository_and_work_tree_directories();
        assert!(cwd.join(git_dir).join("HEAD").is_file(), "the Git directory is usable");
        assert_eq!(work_dir.as_deref(), worktree.map(Path::new), "checkout from {base}");
    }
    Ok(())
}

#[test]
fn discovery_returns_the_configured_current_dir_only_when_resolved() -> TestResult {
    let root = repo_path()?;
    let discover = |start: &str| {
        gix_discover::upwards_opts(
            start.as_ref(),
            gix_discover::upwards::Options {
                current_dir: Some(&root),
                ..Default::default()
            },
        )
    };
    assert_eq!(
        discover(".")?.resolved_current_dir,
        None,
        "a direct hit avoids resolving the base"
    );
    assert_eq!(
        discover("subdir")?.resolved_current_dir,
        Some(gix_path::realpath(&root, None)?),
        "ascending from a relative start makes the physical base available to the caller"
    );
    Ok(())
}

#[test]
fn relative_discovery_uses_the_configured_current_dir() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let outer = gix_testtools::scripted_fixture_read_only("make_nested_repos.sh")?;
    let _cwd = gix_testtools::set_current_dir(outer.join("inner/some"))?;
    for start in ["inner", "inner/.git", "inner/some/very"] {
        let outcome = gix_discover::upwards_opts(
            start.as_ref(),
            gix_discover::upwards::Options {
                current_dir: Some(&outer),
                ceiling_dirs: vec![outer.clone()],
                ..Default::default()
            },
        )?;
        assert_eq!(outcome.candidate, std::path::Path::new("inner/.git"));
        assert_eq!(
            outcome.probe.is_direct(),
            start == "inner/.git",
            "only a direct probe starts inside .git"
        );
        assert_eq!(
            outcome.into_path().as_ref(),
            std::path::Path::new("inner"),
            "{start} finds the inner repository relative to the configured directory"
        );
    }
    Ok(())
}

#[test]
fn relative_current_dir_is_rejected_before_probing() {
    let err = gix_discover::upwards_opts(
        ".".as_ref(),
        gix_discover::upwards::Options {
            current_dir: Some(".".as_ref()),
            ..Default::default()
        },
    )
    .expect_err("a relative base would make discovery depend on the process directory");
    assert!(err.is_validation());
}

#[test]
#[cfg(unix)]
fn relative_symlinks_use_the_configured_current_dir() -> TestResult {
    let root = gix_testtools::scripted_fixture_read_only("make_symlinked_nested_repo.sh")?;

    for (cwd, input, expected_worktree) in [
        (root.join("lexical-parent"), "link/..", std::path::Path::new("..")),
        (
            root.clone(),
            "gitfile-symlink-checkout/admin",
            std::path::Path::new("real-parent/repo"),
        ),
        (
            root.clone(),
            "linked-parent/repo/nested",
            std::path::Path::new("linked-parent/repo"),
        ),
    ] {
        let outcome = gix_discover::upwards_opts(
            input.as_ref(),
            gix_discover::upwards::Options {
                current_dir: Some(&cwd),
                ..Default::default()
            },
        )?;
        assert_eq!(
            outcome.into_repository_and_work_tree_directories().1.as_deref(),
            Some(expected_worktree),
            "{input} is resolved and returned relative to the configured current directory"
        );
    }
    Ok(())
}

#[test]
#[cfg(unix)]
fn discovery_preserves_the_git_directory_case_for_conditional_includes() -> TestResult {
    let root = gix_testtools::scripted_fixture_read_only("make_symlinked_nested_repo.sh")?;
    if !root.join("real-parent/REPO").is_dir() {
        return Ok(());
    }
    let expected = std::fs::read_to_string(root.join("case-baseline"))?;
    let outcome = gix_discover::upwards(&root.join("real-parent/REPO/link"))?;
    assert_eq!(
        outcome.candidate,
        std::path::Path::new(expected.trim_end()),
        "gitdir conditions compare the spelling found through the link"
    );
    Ok(())
}

#[test]
#[cfg(unix)]
fn a_checkout_alias_must_also_allow_access_to_dot_git() -> TestResult {
    let root = gix_testtools::scripted_fixture_read_only("make_symlinked_nested_repo.sh")?;
    let expected = std::fs::read_to_string(root.join("checkout/expected"))?;
    let outcome = gix_discover::upwards(&root.join("alias-23"))?;
    assert_eq!(
        outcome.candidate.canonicalize()?,
        std::path::Path::new(expected.trim_end()).canonicalize()?,
        "the complete candidate must be usable within the filesystem symlink limit"
    );
    Ok(())
}

#[test]
#[cfg(unix)]
fn shortening_from_a_symlinked_current_dir_preserves_the_checkout() -> TestResult {
    let root = gix_testtools::scripted_fixture_read_only("make_symlinked_nested_repo.sh")?;
    for cwd in [root.join("lexical-parent/link"), root.join("same-admin/.git")] {
        let path = gix_discover::upwards_opts(
            ".".as_ref(),
            gix_discover::upwards::Options {
                current_dir: Some(&cwd),
                ..Default::default()
            },
        )?
        .into_path();
        assert_eq!(
            path.as_ref(),
            root.canonicalize()?,
            "the physical checkout is unambiguous when the parents of {cwd:?} disagree"
        );
    }
    Ok(())
}

#[test]
fn from_dir_with_dot_dot() -> TestResult {
    let outer = gix_testtools::scripted_fixture_read_only("make_nested_repos.sh")?;
    let inner = outer.join("inner");
    let relative = std::path::Path::new("some/very/deeply/nested/subdir/../../../../../..");
    for (input, expected) in [
        (relative.to_owned(), PathBuf::from("..")),
        (inner.join(relative), outer.clone()),
    ] {
        let outcome = gix_discover::upwards_opts(
            &input,
            gix_discover::upwards::Options {
                current_dir: Some(&inner),
                ..Default::default()
            },
        )?;
        assert_eq!(
            outcome.trust,
            expected_trust(),
            "the repository has the fixture's ownership"
        );
        let path = outcome.into_path();
        assert_eq!(path.kind(), Kind::WorkTree { linked_git_dir: None });
        assert_eq!(
            path.as_ref(),
            expected,
            "normalizing dot-dot components discovers the outer repository with minimal path components"
        );
    }
    Ok(())
}

#[test]
fn from_nested_dir_inside_a_git_dir() -> TestResult {
    let working_dir = repo_path()?;
    let dir = working_dir.join(".git").join("objects");
    let outcome = gix_discover::upwards(&dir)?;
    assert!(outcome.probe.is_direct(), "the ancestor .git directory itself matched");
    assert_eq!(outcome.trust, expected_trust());
    let path = outcome.into_path();
    assert_eq!(path.kind(), Kind::WorkTree { linked_git_dir: None });
    assert_eq!(path.as_ref(), working_dir, "we find .git directories on the way");
    Ok(())
}

#[test]
fn from_non_existing_worktree() -> TestResult {
    let top_level_repo = repo_path()?;
    let path = gix_discover::upwards(&top_level_repo.join("worktrees/b-private-dir-deleted"))?.into_path();
    assert_eq!(path, gix_discover::repository::Path::WorkTree(top_level_repo.clone()));

    let path = gix_discover::upwards(&top_level_repo.join("worktrees/from-bare/d-private-dir-deleted"))?.into_path();
    assert_eq!(path, gix_discover::repository::Path::WorkTree(top_level_repo));
    Ok(())
}

#[test]
fn from_existing_worktree_inside_dot_git() -> TestResult {
    let top_level_repo = repo_path()?;
    let path = gix_discover::upwards(&top_level_repo.join(".git/worktrees/a"))?.into_path();
    let suffix = std::path::Path::new(top_level_repo.file_name().unwrap())
        .join("worktrees")
        .join("a");
    assert!(
        matches!(path, gix_discover::repository::Path::LinkedWorkTree { work_dir, .. } if work_dir.ends_with(suffix)),
        "we can handle to start from within a (somewhat partial) worktree git dir"
    );
    Ok(())
}

#[test]
fn from_non_existing_worktree_inside_dot_git() -> TestResult {
    let top_level_repo = repo_path()?;
    let path = gix_discover::upwards(&top_level_repo.join(".git/worktrees/c-worktree-deleted"))?.into_path();
    let suffix = std::path::Path::new(top_level_repo.file_name().expect("fixture has a name"))
        .join("worktrees")
        .join("c-worktree-deleted");
    assert!(
        matches!(path, gix_discover::repository::Path::LinkedWorkTree { work_dir, .. } if work_dir.ends_with(suffix)),
        "it's no problem if work-dirs don't exist - this can be discovered later and a lot of operations are possible anyway."
    );
    Ok(())
}

#[test]
fn from_existing_worktree() -> TestResult {
    let top_level_repo = repo_path()?;
    let physical_repo = gix_path::realpath(&top_level_repo, None)?;
    for (discover_path, expected_worktree_path, expected_git_dir) in [
        (top_level_repo.join("worktrees/a"), "worktrees/a", ".git/worktrees/a"),
        (
            top_level_repo.join("worktrees/from-bare/c"),
            "worktrees/from-bare/c",
            "bare.git/worktrees/c",
        ),
    ] {
        let outcome = gix_discover::upwards(&discover_path)?;
        assert_eq!(outcome.trust, expected_trust());
        let path = outcome.into_path();
        assert!(matches!(path, gix_discover::repository::Path::LinkedWorkTree { .. }));
        let (git_dir, worktree) = path.into_repository_and_work_tree_directories();
        assert_eq!(
            git_dir.strip_prefix(&physical_repo),
            Ok(std::path::Path::new(expected_git_dir)),
            "we don't skip over worktrees and discover their git dir (gitdir is absolute in file)"
        );
        let worktree = worktree.expect("linked worktree is set");
        assert_eq!(
            worktree.strip_prefix(&top_level_repo),
            Ok(std::path::Path::new(expected_worktree_path)),
            "the worktree path is the .git file's directory"
        );
    }
    Ok(())
}

#[test]
fn from_existing_worktree_with_relative_linking_files() -> TestResult {
    let Some(fixture) =
        gix_testtools::scripted_fixture_read_only_with_git_version("make_worktree_relative_linking.sh", |version| {
            version >= (2, 48, 0)
        })?
    else {
        return Ok(());
    };
    let main = fixture.join("main");
    let linked = fixture.join("linked");
    let private_git_dir = main.join(".git/worktrees/linked");
    assert_eq!(
        std::fs::read_to_string(linked.join(".git"))?,
        "gitdir: ../main/.git/worktrees/linked\n",
        "the linked checkout uses a relative gitdir file"
    );
    let backlink = std::fs::read_to_string(private_git_dir.join("gitdir"))?;
    assert_eq!(
        backlink, "../../../../linked/.git\n",
        "the private git dir points back to the checkout with a relative path"
    );

    let realpath = |path: &std::path::Path| gix_path::realpath(path, None);
    for discover_path in [&linked, &private_git_dir] {
        let outcome = gix_discover::upwards(discover_path)?;
        assert_eq!(outcome.trust, expected_trust());
        assert_eq!(
            outcome.probe.is_direct(),
            discover_path == &private_git_dir,
            "only the checkout follows a gitfile"
        );
        if outcome.probe.is_direct() {
            assert_eq!(outcome.candidate, private_git_dir);
            assert!(matches!(outcome.kind, Kind::WorkTreeGitDir { .. }));
        } else {
            assert_eq!(outcome.candidate, linked.join(".git"));
            assert!(matches!(
                outcome.kind,
                Kind::WorkTree {
                    linked_git_dir: Some(_)
                }
            ));
        }
        let (actual_git_dir, actual_worktree) = outcome.into_repository_and_work_tree_directories();
        assert_eq!(
            realpath(&actual_git_dir)?,
            realpath(&private_git_dir)?,
            "discovery resolves the private git dir from relative worktree metadata"
        );
        assert_eq!(
            actual_worktree.as_deref().map(realpath).transpose()?,
            Some(realpath(&linked)?),
            "discovery resolves the linked worktree from relative worktree metadata"
        );
    }

    Ok(())
}

#[test]
#[cfg(unix)]
fn from_symlinked_worktree_with_relative_linking_files() -> TestResult {
    let Some(fixture) =
        gix_testtools::scripted_fixture_read_only_with_git_version("make_worktree_relative_linking.sh", |version| {
            version >= (2, 48, 0)
        })?
    else {
        return Ok(());
    };
    let main = fixture.join("actual/main");
    let linked_symlink = fixture.join("linked-symlink");

    let outcome = gix_discover::upwards(&linked_symlink)?;
    assert_eq!(outcome.trust, expected_trust());
    let (actual_git_dir, actual_worktree) = outcome.into_repository_and_work_tree_directories();
    assert_eq!(
        gix_path::realpath(&actual_git_dir, None)?,
        gix_path::realpath(main.join(".git/worktrees/linked"), None)?,
        "the private git dir is found through a relative gitdir file reached via a symlinked checkout"
    );
    assert_eq!(
        actual_worktree.as_deref(),
        Some(linked_symlink.as_path()),
        "the discovered worktree remains the user-provided symlinked checkout"
    );

    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn cross_fs_allows_discovery_to_reach_the_ceiling() -> TestResult {
    use std::{os::unix::fs::MetadataExt, path::Path};

    use gix_discover::upwards::{Error, Options};

    // Use the existing devpts mount so the test needs no mount privileges.
    let start = Path::new("/dev/pts");
    let parent = Path::new("/dev");
    if !start.try_exists()? || start.metadata()?.dev() == parent.metadata()?.dev() {
        return Ok(());
    }

    let options = || Options {
        ceiling_dirs: vec!["/".into()],
        ..Default::default()
    };
    let err = gix_discover::upwards_opts(start, options()).expect_err("discovery stops at the device boundary");
    assert!(
        matches!(err.downcast_any_ref::<Error>(), Some(Error::NoGitRepositoryWithinFs { path, limit })
            if path == start && limit == parent),
        "by default discovery stops before probing /dev: {err}"
    );

    let err = gix_discover::upwards_opts(
        start,
        Options {
            cross_fs: true,
            ..options()
        },
    )
    .expect_err("the ceiling still applies across filesystems");
    assert!(
        matches!(err.downcast_any_ref::<Error>(), Some(Error::NoGitRepositoryWithinCeiling { path, ceiling_height: 2 })
            if path == start),
        "crossing into /dev allows discovery to reach the ceiling at /: {err}"
    );
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn cross_fs() -> TestResult {
    use std::process::Command;

    use gix_discover::upwards::Options;
    if gix_testtools::is_ci::cached() {
        // Don't run on CI as it's too slow there, resource busy, it fails more often than it succeeds by now.
        return Ok(());
    }

    let top_level_repo = gix_testtools::scripted_fixture_writable("make_basic_repo.sh")?;

    let _cleanup = {
        // Create an empty dmg file
        let dmg_location = tempfile::tempdir()?;
        let dmg_file = dmg_location.path().join("temp.dmg");
        Command::new("hdiutil")
            .args(["create", "-size", "1m"])
            .arg(&dmg_file)
            .status()?;

        // Mount the separate filesystem directly inside the repository so physical parent
        // traversal reaches the repository when crossing filesystem boundaries is allowed.
        let mount_point = top_level_repo.path().join("remote");
        std::fs::create_dir(&mount_point)?;
        Command::new("hdiutil")
            .args(["attach", "-nobrowse", "-mountpoint"])
            .arg(&mount_point)
            .arg(&dmg_file)
            .status()?;

        // Ensure that the mount point is always cleaned up
        defer::defer({
            let arg = mount_point;
            move || {
                Command::new("hdiutil")
                    .arg("detach")
                    .arg(arg)
                    .status()
                    .expect("detach temporary test dmg filesystem successfully");
            }
        })
    };

    let res = gix_discover::upwards(&top_level_repo.path().join("remote"))
        .expect_err("the cross-fs option should prevent us from discovering the repo");
    insta::assert_debug_snapshot!(gix_testtools::redact_debug_snapshot(&res, &[
        (&top_level_repo.path().canonicalize()?.to_string_lossy(), "<repository>"),
        (&top_level_repo.path().to_string_lossy(), "<repository>"),
    ]), "discovery stops at the filesystem boundary", @"Could not find a git repository in \"<repository>/remote\" or in any of its parents within device limits below \"<repository>\"");
    assert!(res.is_not_found());
    assert!(
        matches!(res.downcast_any_ref::<gix_discover::upwards::Error>(),
            Some(gix_discover::upwards::Error::NoGitRepositoryWithinFs { path, limit })
                if path == &top_level_repo.path().join("remote")
                    && limit == &top_level_repo.path().canonicalize()?),
        "filesystem limits retain the starting path and the physical stopping directory"
    );
    assert!(
        optional_repository_missing(&res),
        "a filesystem search limit allows the fallback"
    );

    let outcome = gix_discover::upwards_opts(
        &top_level_repo.path().join("remote"),
        Options {
            cross_fs: true,
            ..Default::default()
        },
    )?;

    assert_eq!(
        outcome
            .into_repository_and_work_tree_directories()
            .1
            .expect("work dir")
            .file_name(),
        top_level_repo.path().file_name()
    );

    Ok(())
}

#[test]
fn do_not_shorten_absolute_paths() -> TestResult {
    let top_level_repo = repo_path()?;
    let repo_path = gix_discover::upwards(&top_level_repo)?.into_path();

    match repo_path {
        gix_discover::repository::Path::WorkTree(work_dir) => {
            assert!(work_dir.is_absolute());
        }
        _ => panic!("expected worktree path"),
    }

    Ok(())
}

#[cfg(unix)]
#[test]
fn preserves_symlinked_ancestor_of_absolute_paths() -> TestResult {
    let root = gix_testtools::scripted_fixture_read_only("make_symlinked_nested_repo.sh")?;
    let worktree = root.join("linked-parent/repo");

    for input in ["", "nested", "nested/..", ".git/objects"] {
        let outcome = gix_discover::upwards(&worktree.join(input))?;
        let (git_dir, actual_worktree) = outcome.into_repository_and_work_tree_directories();
        assert_eq!(
            git_dir,
            worktree.join(".git"),
            "{input} retains the symlinked spelling for the git directory"
        );
        assert_eq!(
            actual_worktree.as_deref(),
            Some(worktree.as_path()),
            "{input} retains the symlinked spelling for the worktree"
        );
    }

    let bare = root.join("linked-parent/bare.git");
    for input in ["", "objects"] {
        let outcome = gix_discover::upwards(&bare.join(input))?;
        let (git_dir, actual_worktree) = outcome.into_repository_and_work_tree_directories();
        assert_eq!(
            git_dir, bare,
            "{input} retains the symlinked spelling for a bare repository"
        );
        assert_eq!(actual_worktree, None, "a bare repository has no worktree");
    }
    Ok(())
}

mod dot_git_only {
    use crate::upwards::repo_path;
    use gix_testtools::TestResult;

    fn find_dot_git(base: impl AsRef<std::path::Path>) -> gix_discover::repository::Path {
        gix_discover::upwards_opts(
            base.as_ref(),
            gix_discover::upwards::Options {
                dot_git_only: true,
                ..Default::default()
            },
        )
        .expect("we can discover the repo")
        .into_path()
    }

    fn assert_is_worktree_at(repo_path: gix_discover::repository::Path, expected: impl AsRef<std::path::Path>) {
        match repo_path {
            gix_discover::repository::Path::WorkTree(work_dir) => {
                assert_eq!(work_dir, expected.as_ref());
            }
            _ => panic!("expected worktree path"),
        }
    }

    #[test]
    fn succeeds_in_worktree_dir() -> TestResult {
        let top_level_repo = repo_path()?;
        for base in [
            top_level_repo.join("some/very/deeply/nested/subdir"),
            top_level_repo.clone(),
        ] {
            let repo_path = find_dot_git(base);
            assert_is_worktree_at(repo_path, &top_level_repo);
        }
        Ok(())
    }

    #[test]
    fn succeeds_from_within_dot_git_dir() -> TestResult {
        let top_level_repo = repo_path()?;
        for inside_git_dir in [top_level_repo.join(".git"), top_level_repo.join(".git").join("refs")] {
            let repo_path = find_dot_git(inside_git_dir);
            assert_is_worktree_at(repo_path, &top_level_repo);
        }
        Ok(())
    }

    #[test]
    fn bare_repos_are_ignored() -> TestResult {
        let top_level_repo = repo_path()?;
        for bare_dir in [
            top_level_repo.join("bare.git"),
            top_level_repo.join("bare.git").join("refs"),
        ] {
            let repo_path = find_dot_git(bare_dir);
            assert_is_worktree_at(repo_path, &top_level_repo);
        }
        Ok(())
    }
}

mod submodules {
    use gix_testtools::TestResult;

    #[cfg(unix)]
    #[test]
    fn gitfile_target_is_returned_from_the_repository_that_was_checked() -> TestResult {
        let root = gix_testtools::scripted_fixture_read_only("make_symlinked_nested_repo.sh")?;
        let expected_git_dir = gix_path::realpath(root.join("real-parent/repo/.git"), None)?;
        for checkout in [root.join("gitfile-checkout"), root.join("gitfile-symlink-checkout")] {
            let outcome = gix_discover::upwards(&checkout)?;
            let with_ceiling = gix_discover::upwards_opts(
                &checkout,
                gix_discover::upwards::Options {
                    ceiling_dirs: vec![root.clone()],
                    ..Default::default()
                },
            )?;
            assert_eq!(
                with_ceiling, outcome,
                "resolving the checkout first must preserve the gitfile target"
            );
            let (git_dir, worktree) = outcome.into_repository_and_work_tree_directories();
            assert_eq!(
                git_dir, expected_git_dir,
                "discovery returns the directory whose ownership it checked for {checkout:?}"
            );
            assert_eq!(
                worktree.as_deref(),
                Some(checkout.as_path()),
                "the gitfile identifies its checkout"
            );
        }
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn gitfile_is_resolved_from_the_physical_configured_directory() -> TestResult {
        let fixture = gix_testtools::scripted_fixture_read_only("make_submodules.sh")?;
        let parent = fixture.join("with-submodules");
        let alias = gix_testtools::tempfile::tempdir()?;
        std::os::unix::fs::symlink(parent.join("m1"), alias.path().join("link"))?;
        let cwd = alias.path().join("link/..");
        let outcome = gix_discover::upwards_opts(
            "m1".as_ref(),
            gix_discover::upwards::Options {
                current_dir: Some(&cwd),
                ..Default::default()
            },
        )?;
        let (git_dir, _) = outcome.into_repository_and_work_tree_directories();
        assert_eq!(
            cwd.join(git_dir).canonicalize()?,
            parent.join(".git/modules/m1").canonicalize()?,
            "the submodule gitfile target stays in the physical parent repository"
        );
        Ok(())
    }

    #[test]
    fn by_their_worktree_checkout() -> TestResult {
        let dir = gix_testtools::scripted_fixture_read_only("make_submodules.sh")?;
        let parent = dir.join("with-submodules");
        let modules = parent.join(".git").join("modules");
        for module in ["m1", "dir/m1"] {
            let submodule_m1_workdir = parent.join(module);
            let submodule_m1_gitdir = modules.join(module);
            let outcome = gix_discover::upwards(&submodule_m1_workdir)?;
            assert!(
                matches!(outcome.kind, gix_discover::repository::Kind::Submodule { .. }),
                "the original probe identifies a submodule before conversion to a linked worktree"
            );
            let path = outcome.into_path();
            assert!(
                matches!(path, gix_discover::repository::Path::LinkedWorkTree{ref work_dir, ref git_dir} if work_dir == &submodule_m1_workdir && git_dir == &submodule_m1_gitdir),
                "{path:?} should match {submodule_m1_workdir:?} {submodule_m1_gitdir:?}"
            );

            let path = gix_discover::upwards(&submodule_m1_workdir.join("subdir"))?.into_path();
            assert!(
                matches!(path, gix_discover::repository::Path::LinkedWorkTree{ref work_dir, ref git_dir} if work_dir == &submodule_m1_workdir && git_dir == &submodule_m1_gitdir),
                "{path:?} should match {submodule_m1_workdir:?} {submodule_m1_gitdir:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn by_their_module_git_dir() -> TestResult {
        let dir = gix_testtools::scripted_fixture_read_only("make_submodules.sh")?;
        let modules = dir.join("with-submodules").join(".git").join("modules");
        for module in ["m1", "dir/m1"] {
            let submodule_m1_gitdir = modules.join(module);
            let path = gix_discover::upwards(&submodule_m1_gitdir)?.into_path();
            assert!(
                matches!(path, gix_discover::repository::Path::Repository(ref dir) if dir == &submodule_m1_gitdir),
                "{path:?} should match {submodule_m1_gitdir:?}"
            );
        }
        Ok(())
    }
}

pub(crate) fn repo_path() -> Result<PathBuf> {
    gix_testtools::scripted_fixture_read_only("make_basic_repo.sh")
}
