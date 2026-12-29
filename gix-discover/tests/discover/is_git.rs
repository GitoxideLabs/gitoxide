use crate::upwards::repo_path;
use gix_testtools::TestResult;

#[cfg(target_os = "macos")]
#[test]
fn verify_on_exfat() -> TestResult {
    use std::process::Command;

    use gix_discover::repository::Kind;

    let fixtures = gix_testtools::scripted_fixture_read_only("make_exfat_repo_darwin.sh")?;
    let mount_point = tempfile::tempdir()?;

    let _cleanup = {
        // Mount dmg file
        Command::new("hdiutil")
            .args(["attach", "-nobrowse", "-mountpoint"])
            .arg(mount_point.path())
            .arg(fixtures.as_path().join("exfat_repo.dmg"))
            .status()?;

        // Ensure that the mount point is always cleaned up
        defer::defer({
            let mount_point = mount_point.path().to_owned();
            move || {
                Command::new("hdiutil")
                    .arg("detach")
                    .arg(&mount_point)
                    .status()
                    .expect("detach temporary test dmg filesystem successfully");
            }
        })
    };

    let is_git = gix_discover::is_git(&mount_point.path().join(".git"));

    assert!(
        matches!(is_git, Ok(Kind::WorkTree { linked_git_dir: None })),
        "repo on exFAT is recognized as a valid worktree repo"
    );
    Ok(())
}

#[test]
fn missing_configuration_file_is_not_a_dealbreaker_in_bare_repo() -> TestResult {
    for name in ["bare-no-config-after-init.git", "bare-no-config.git"] {
        let repo = repo_path()?.join(name);
        let kind = gix_discover::is_git(&repo)?;
        assert_eq!(kind, gix_discover::repository::Kind::PossiblyBare);
    }
    Ok(())
}

#[test]
fn bare_repo_with_index_file_looks_still_looks_like_bare() -> TestResult {
    let repo = repo_path()?.join("bare-with-index.git");
    let kind = gix_discover::is_git(&repo)?;
    assert_eq!(kind, gix_discover::repository::Kind::PossiblyBare);
    Ok(())
}

#[test]
fn non_bare_repo_without_workdir() -> TestResult {
    let repo = repo_path()?.join("non-bare-without-worktree");
    let kind = gix_discover::is_git(&repo)?;
    assert_eq!(
        kind,
        gix_discover::repository::Kind::PossiblyBare,
        "typically due to misconfiguration, but worktrees could also be configured in Git configuration"
    );
    Ok(())
}

#[test]
fn non_bare_repo_without_workdir_with_index() -> TestResult {
    let repo = repo_path()?.join("non-bare-without-worktree-with-index");
    let kind = gix_discover::is_git(&repo)?;
    assert_eq!(
        kind,
        gix_discover::repository::Kind::PossiblyBare,
        "this means it has to be validated later"
    );
    Ok(())
}

#[test]
fn bare_repo_with_index_file_looks_still_looks_like_bare_if_it_was_renamed() -> TestResult {
    for repo_name in ["bare-with-index-bare", "bare-with-index-no-config-bare"] {
        let repo = repo_path()?.join(repo_name);
        let kind = gix_discover::is_git(&repo)?;
        assert_eq!(kind, gix_discover::repository::Kind::PossiblyBare);
    }
    Ok(())
}

#[test]
fn no_bare_repo_without_index_file_looks_like_worktree() -> TestResult {
    let repo = repo_path()?.join("non-bare-without-index").join(".git");
    let kind = gix_discover::is_git(&repo)?;
    assert_eq!(kind, gix_discover::repository::Kind::WorkTree { linked_git_dir: None });
    Ok(())
}

#[test]
fn non_bare_repo_with_git_extension_is_not_a_worktree() -> TestResult {
    let worktree = repo_path()?.join("repo.git");
    let err = gix_discover::is_git(&worktree).unwrap_err();
    insta::assert_debug_snapshot!(err, "repo.git isn't a .git directory after all", @"Missing HEAD at \".git/HEAD\"");
    assert!(
        err.is_not_found(),
        "a missing repository marker is classified as not found"
    );
    Ok(())
}

#[test]
fn missing_configuration_file_is_not_a_dealbreaker_in_nonbare_repo() -> TestResult {
    for name in ["worktree-no-config-after-init/.git", "worktree-no-config/.git"] {
        let repo = repo_path()?.join(name);
        let kind = gix_discover::is_git(&repo)?;
        assert_eq!(kind, gix_discover::repository::Kind::WorkTree { linked_git_dir: None });
    }
    Ok(())
}

#[test]
fn split_worktree_using_configuration() -> TestResult {
    for name in [
        "repo-with-worktree-in-config",
        "repo-with-worktree-in-config-unborn",
        "repo-with-worktree-in-config-unborn-no-worktreedir",
        "repo-with-worktree-in-config-unborn-empty-worktreedir",
        "repo-with-worktree-in-config-unborn-worktreedir-missing-value",
    ] {
        let repo = repo_path()?.join(name);
        let kind = gix_discover::is_git(&repo)?;
        assert_eq!(
            kind,
            gix_discover::repository::Kind::PossiblyBare,
            "{name}: we think these are bare as we don't read the configuration in this case - \
            a shortcoming to favor performance which still comes out correct in `gix`"
        );
    }
    Ok(())
}

#[test]
fn reftable() -> TestResult {
    let Some(root) = gix_testtools::scripted_fixture_read_only_with_git_version("make_reftable_repo.sh", |version| {
        version >= (2, 44, 0)
    })?
    else {
        return Ok(());
    };
    let repo_path = root.join("reftable-clone/.git");
    let kind = gix_discover::is_git(&repo_path)?;
    assert_eq!(kind, gix_discover::repository::Kind::WorkTree { linked_git_dir: None });
    Ok(())
}

#[test]
fn repo_with_detached_head_is_discovered_as_worktree() -> TestResult {
    let repo = gix_testtools::scripted_fixture_read_only("make_detached_head_repo.sh")?;
    assert_eq!(
        std::fs::read_to_string(repo.join(".git/HEAD"))?.trim().len(),
        gix_testtools::object_hash().len_in_hex(),
        "the detached HEAD contains an object id in the fixture's hash format"
    );

    let kind = gix_discover::is_git(&repo.join(".git"))?;
    assert_eq!(
        kind,
        gix_discover::repository::Kind::WorkTree { linked_git_dir: None },
        "a detached HEAD does not prevent worktree discovery"
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn gitfile_targets_must_be_traversable_as_written() -> TestResult {
    let root = gix_testtools::scripted_fixture_read_only("make_symlinked_nested_repo.sh")?;
    for component in ["missing", "regular-file"] {
        assert!(
            gix_discover::is_git(&root.join(format!("gitfile-{component}"))).is_err(),
            "the filesystem cannot traverse {component}/.."
        );
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn gitfile_targets_can_ascend_at_the_filesystem_root() -> TestResult {
    let checkout = gix_testtools::scripted_fixture_read_only("make_symlinked_nested_repo.sh")?.join("root-parent");
    let expected = std::fs::read_to_string(checkout.join("expected"))?;
    let (git_dir, worktree) = gix_discover::upwards(&checkout)?.into_repository_and_work_tree_directories();
    assert_eq!(worktree.as_ref(), Some(&checkout), "discovery stops at the gitfile");
    assert_eq!(
        git_dir,
        std::path::Path::new(expected.trim_end()),
        "Git stays at the root"
    );
    Ok(())
}
