use gix_testtools::TestResult;
use std::path::Path;

use gix_discover::upwards::{Options, Outcome};

use crate::upwards::repo_path;

#[test]
fn repository_at_ceiling_is_not_probed() -> TestResult {
    let outer = gix_testtools::scripted_fixture_read_only("make_nested_repos.sh")?;
    let inner = outer.join("inner");
    let git_status = std::fs::read_to_string(outer.join("ceiling-at-inner.exit"))?;
    assert_eq!(git_status.trim(), "128", "Git stops before probing the ceiling");

    let start = inner.join("some");
    let err = gix_discover::upwards_opts(
        &start,
        Options {
            ceiling_dirs: vec![inner],
            ..Default::default()
        },
    )
    .expect_err("discovery must stop before probing the repository at the ceiling");
    assert!(
        matches!(err.downcast_any_ref::<gix_discover::upwards::Error>(),
            Some(gix_discover::upwards::Error::NoGitRepositoryWithinCeiling { path, ceiling_height: 1 }) if path == &start),
        "the ceiling is one directory above the starting path"
    );
    Ok(())
}

#[test]
fn ceiling_matching_can_differ_from_git_on_case_insensitive_filesystems() -> TestResult {
    let outer = gix_testtools::scripted_fixture_read_only("make_nested_repos.sh")?;
    let inner = outer.join("inner");
    let start = inner.join("limit/sub");
    let git_status = std::fs::read_to_string(outer.join("ceiling-case.exit"))?;
    // The fixture creates both `Limit` and `limit`, but never `LIMIT`.
    let case_insensitive = inner.join("LIMIT").try_exists()?;
    assert_eq!(
        git_status.trim(),
        if case_insensitive { "128" } else { "0" },
        "Git stops at Limit when getcwd() reports that spelling for limit/sub"
    );

    // On Windows, gix_path normally obtains the on-disk spelling through native
    // canonicalization. On Unix, its component walker preserves the supplied case.
    // We avoid an extra lookup, so `limit` can miss a ceiling named `Limit` even
    // when Git's getcwd() reports `Limit`.
    let (matching, unrelated) = if cfg!(windows) && case_insensitive {
        ("Limit", "limit")
    } else {
        ("limit", "Limit")
    };
    let discover = |ceiling: &str| {
        gix_discover::upwards_opts(
            &start,
            Options {
                ceiling_dirs: vec![inner.join(ceiling)],
                match_ceiling_dir_or_error: false,
                ..Default::default()
            },
        )
    };
    let err = discover(matching).expect_err("the ceiling matches the spelling used during traversal");
    assert!(
        matches!(err.downcast_any_ref::<gix_discover::upwards::Error>(),
            Some(gix_discover::upwards::Error::NoGitRepositoryWithinCeiling { path, ceiling_height: 1 }) if path == &start),
        "the ceiling applies without changing the caller's spelling of the start directory"
    );
    assert_repo_is_current_workdir(discover(unrelated)?, &inner);
    Ok(())
}

fn assert_repo_is_current_workdir(outcome: Outcome, work_dir: &Path) {
    assert_eq!(
        outcome
            .into_repository_and_work_tree_directories()
            .1
            .expect("work dir")
            .file_name(),
        work_dir.file_name()
    );
}

#[test]
fn git_dir_candidate_within_ceiling_allows_discovery() -> TestResult {
    let outer = gix_testtools::scripted_fixture_read_only("make_nested_repos.sh")?;
    let work_dir = outer.join("inner");
    let dir = work_dir.join("some/very/deeply/nested/subdir");
    let outcome = gix_discover::upwards_opts(
        &dir,
        Options {
            ceiling_dirs: vec![outer],
            ..Default::default()
        },
    )?;
    assert_repo_is_current_workdir(outcome, &work_dir);

    Ok(())
}

#[test]
fn ceiling_dir_is_ignored_if_we_are_standing_on_the_ceiling_and_no_match_is_required() -> TestResult {
    let work_dir = repo_path()?;
    let dir = work_dir.join("some/very/deeply/nested/subdir");
    // the ceiling dir is equal to the input dir, which itself doesn't contain a repository.
    // But we can ignore that just like git does (see https://github.com/GitoxideLabs/gitoxide/pull/723 for more information)
    // and imagine us to 'stand on the ceiling', hence we are already past it.
    let outcome = gix_discover::upwards_opts(
        &dir.clone(),
        Options {
            ceiling_dirs: vec![dir],
            match_ceiling_dir_or_error: false,
            ..Default::default()
        },
    )?;
    assert_repo_is_current_workdir(outcome, &work_dir);

    Ok(())
}

#[test]
fn discovery_fails_if_we_require_a_matching_ceiling_dir_but_are_standing_on_it() -> TestResult {
    let work_dir = repo_path()?;
    let dir = work_dir.join("some/very/deeply/nested/subdir");
    let err = gix_discover::upwards_opts(
        &dir.clone(),
        Options {
            ceiling_dirs: vec![dir],
            match_ceiling_dir_or_error: true,
            ..Default::default()
        },
    )
    .unwrap_err();
    insta::assert_debug_snapshot!(err, "since standing on the ceiling dir doesn't match it, we get exactly the semantically correct error", @"None of the passed ceiling directories prefixed the git-dir candidate, making them ineffective.");

    assert!(
        err.is_validation(),
        "since standing on the ceiling dir doesn't match it, we get exactly the semantically correct error"
    );
    Ok(())
}

#[test]
fn ceiling_dir_limits_are_respected_and_prevent_discovery() -> TestResult {
    let work_dir = repo_path()?;
    let dir = work_dir.join("some/very/deeply/nested/subdir");

    let err = gix_discover::upwards_opts(
        &dir,
        Options {
            ceiling_dirs: vec![work_dir.join("some/../some")],
            ..Default::default()
        },
    )
    .expect_err("ceiling dir prevents discovery as it ends on level too early, and they are also absolutized");
    assert!(err.is_not_found());
    assert!(
        matches!(err.downcast_any_ref::<gix_discover::upwards::Error>(),
            Some(gix_discover::upwards::Error::NoGitRepositoryWithinCeiling { path, ceiling_height: 4 }) if path == &dir),
        "the recovery error retains the starting path and ceiling height"
    );
    insta::assert_debug_snapshot!(gix_testtools::redact_debug_snapshot(&(err), &[(&(work_dir).to_string_lossy(), "<repo>")]), "ceiling dir limits are respected and prevent discovery", @"Could not find a git repository in \"<repo>/some/very/deeply/nested/subdir\" or in any of its parents within ceiling height of 4");
    assert!(
        super::optional_repository_missing(&err),
        "a ceiling-limited search allows the fallback"
    );

    Ok(())
}

#[test]
fn no_matching_ceiling_dir_error_can_be_suppressed() -> TestResult {
    let work_dir = repo_path()?;
    let dir = work_dir.join("some/very/deeply/nested/subdir");
    let outcome = gix_discover::upwards_opts(
        &dir,
        Options {
            match_ceiling_dir_or_error: false,
            ceiling_dirs: vec![
                work_dir.join("some/very/deeply/nested/subdir/too-deep"),
                work_dir.join("some/very/deeply/nested/unrelated-dir"),
                work_dir.join("a/completely/unrelated/dir"),
            ],
            ..Default::default()
        },
    )?;
    assert_repo_is_current_workdir(outcome, &work_dir);

    Ok(())
}

#[test]
fn more_restrictive_ceiling_dirs_overrule_less_restrictive_ones() -> TestResult {
    let work_dir = repo_path()?;
    let dir = work_dir.join("some/very/deeply/nested/subdir");
    let err = gix_discover::upwards_opts(
        &dir,
        Options {
            ceiling_dirs: vec![work_dir.clone(), work_dir.join("some")],
            ..Default::default()
        },
    )
    .expect_err("more restrictive ceiling dirs overrule less restrictive ones");
    assert!(err.is_not_found());
    insta::assert_debug_snapshot!(gix_testtools::redact_debug_snapshot(&(err), &[(&(work_dir).to_string_lossy(), "<repo>")]), "more restrictive ceiling dirs overrule less restrictive ones", @"Could not find a git repository in \"<repo>/some/very/deeply/nested/subdir\" or in any of its parents within ceiling height of 4");

    Ok(())
}

#[test]
fn nonmatching_relative_ceiling_is_ignored_after_resolving_start_path() -> TestResult {
    let outer = gix_testtools::scripted_fixture_read_only("make_nested_repos.sh")?;
    let inner = outer.join("inner");
    let dir = Path::new("some/very/deeply/nested/subdir/../../../../../..");
    let outcome = gix_discover::upwards_opts(
        dir,
        Options {
            current_dir: Some(&inner),
            match_ceiling_dir_or_error: false,
            ceiling_dirs: vec![Path::new("./some").into()],
            ..Default::default()
        },
    )?;

    assert_eq!(
        outcome.into_repository_and_work_tree_directories().1.as_deref(),
        Some(Path::new("..")),
        "the start path resolves to the outer fixture; the relative ceiling does not contain it and is ignored"
    );

    Ok(())
}

#[test]
fn no_matching_ceiling_dirs_errors_by_default() -> TestResult {
    let relative_work_dir = repo_path()?;
    let dir = relative_work_dir.join("some");
    let res = gix_discover::upwards_opts(
        &dir,
        Options {
            ceiling_dirs: vec!["/something/somewhere".into()],
            ..Default::default()
        },
    );

    let err = res.expect_err("an unrelated ceiling directory cannot match");
    insta::assert_debug_snapshot!(err, "the canonicalized ceiling dir doesn't have the same root as the git dir candidate, and can never match.", @"None of the passed ceiling directories prefixed the git-dir candidate, making them ineffective.");
    assert!(
        err.is_validation(),
        "the canonicalized ceiling dir doesn't have the same root as the git dir candidate, and can never match."
    );
    Ok(())
}

#[test]
fn ceilings_are_adjusted_to_match_search_dir() -> TestResult {
    // This test changes the process-wide CWD to resolve relative search and ceiling paths against the fixture.
    // Restoring it afterward does not prevent races with other tests, so run the body in an isolated child.
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let outer = gix_testtools::scripted_fixture_read_only("make_nested_repos.sh")?;
    let work_dir = outer.join("inner");
    let _cwd = gix_testtools::set_current_dir(&work_dir)?;
    let outcome = gix_discover::upwards_opts(
        Path::new("some"),
        Options {
            ceiling_dirs: vec![outer],
            ..Default::default()
        },
    )?;
    assert_eq!(
        outcome.into_repository_and_work_tree_directories().1.as_deref(),
        Some(Path::new(".")),
        "an absolute ceiling matches the relative search and preserves its relative result"
    );

    let outcome = gix_discover::upwards_opts(
        &work_dir.join("some"),
        Options {
            ceiling_dirs: vec![Path::new("..").into()],
            ..Default::default()
        },
    )?;
    assert_eq!(
        outcome.into_repository_and_work_tree_directories().1.as_deref(),
        Some(work_dir.as_path()),
        "a relative ceiling matches the absolute search and preserves its absolute result"
    );
    Ok(())
}

#[test]
#[cfg(unix)]
fn ceiling_dirs_limit_the_physical_symlink_target() -> TestResult {
    let root = gix_testtools::scripted_fixture_read_only("make_symlinked_nested_repo.sh")?;
    let search_dir = root.join("lexical-parent/link/real-dir");
    let err = gix_discover::upwards_opts(
        &search_dir,
        Options {
            ceiling_dirs: vec![root.join("subdir")],
            ..Default::default()
        },
    )
    .expect_err("the physical ceiling prevents discovery of the repository above it");
    insta::assert_debug_snapshot!(gix_testtools::redact_debug_snapshot(&(err), &[(&(root).to_string_lossy(), "<fixture>")]), "the symlink target matches the ceiling before traversal reaches the repository", @"Could not find a git repository in \"<fixture>/lexical-parent/link/real-dir\" or in any of its parents within ceiling height of 1");

    assert!(
        err.is_not_found(),
        "the symlink target matches the ceiling before traversal reaches the repository"
    );
    let cwd = root.join("lexical-parent/link");
    for start in [Path::new("real-dir"), &search_dir] {
        let err = gix_discover::upwards_opts(
            start,
            Options {
                current_dir: Some(&cwd),
                ceiling_dirs: vec![".".into()],
                ..Default::default()
            },
        )
        .expect_err("the relative ceiling denotes the physical working directory");
        assert!(
            matches!(
                err.downcast_any_ref::<gix_discover::upwards::Error>(),
                Some(gix_discover::upwards::Error::NoGitRepositoryWithinCeiling { ceiling_height: 1, .. })
            ),
            "the same ceiling applies to {start:?}"
        );
    }
    Ok(())
}
