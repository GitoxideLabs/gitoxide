use gix_testtools::TestResult;
use std::{borrow::Cow, path::Path};

use gix::bstr::BString;
use gix::config::tree::Key;

use crate::util::named_subrepo_opts;

#[test]
fn reload_preserves_the_gitfile_checkout_as_a_fallback() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only("make_unlisted_gitlinks.sh")?;
    let checkout = fixture.join("listed-gitfile-worktree-inference/d");
    let mut repo = gix::open_opts(&checkout, gix::open::Options::isolated())?;
    assert_eq!(repo.workdir(), Some(checkout.as_path()));
    repo.reload()?;
    assert_eq!(repo.workdir(), Some(checkout.as_path()), "the gitfile selected d");

    let root = fixture.join("listed-gitfile-worktree-config");
    let checkout = root.join("d");
    let mut repo = gix::open_opts(
        &checkout,
        gix::open::Options::isolated().filter_config_section(|_| false),
    )?;
    repo.reload_with(|opts| opts.filter_config_section(|_| true))?;
    assert_eq!(
        repo.workdir(),
        Some(root.join(".git/checkout").as_path()),
        "core.worktree takes precedence"
    );
    repo.reload_with(|opts| opts.filter_config_section(|_| false))?;
    assert_eq!(
        repo.workdir(),
        Some(checkout.as_path()),
        "the fallback survives configuration changes"
    );
    Ok(())
}

#[test]
fn open_permissions_is_isolated() {
    assert!(gix::open::Permissions::isolated().is_isolated());
    assert!(!gix::open::Permissions::all().is_isolated());
}

#[test]
fn environment_discovery_defaults_to_ignoring_unrelated_ceilings() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let fixture = gix_testtools::scripted_fixture_read_only("make_basic_repo.sh")?;
    let ceiling = gix_testtools::tempfile::tempdir()?;
    let _environment = gix_testtools::Env::new().set("GIT_CEILING_DIRECTORIES", ceiling.path().display().to_string());

    for repo in [
        gix::discover_with_environment_overrides(&fixture)?,
        gix::open::Options::isolated().discover_with_environment_overrides(&fixture)?,
    ] {
        assert_eq!(
            repo.workdir(),
            Some(fixture.as_path()),
            "an unrelated ceiling allows discovery"
        );
    }

    let result = gix::discover_with_environment_overrides_opts(
        &fixture,
        gix::discover::upwards::Options {
            match_ceiling_dir_or_error: true,
            ..Default::default()
        },
        gix::open::Options::isolated(),
    );
    let err = result.expect_err("an explicit strict policy requires a matching environment ceiling");
    assert!(
        err.is_validation(),
        "a nonmatching ceiling violates the explicit policy"
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn discovery_uses_the_physical_current_dir_for_the_worktree_prefix() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only("make_basic_repo.sh")?;
    let dir = gix_testtools::tempfile::tempdir()?;
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(fixture.join("some/very"), &link)?;
    let repo = gix::ThreadSafeRepository::discover_opts(
        ".",
        gix::discover::upwards::Options {
            current_dir: Some(&link),
            ..Default::default()
        },
        |_, _| {
            std::fs::remove_file(&link).expect("opening must not resolve the link again after discovery");
            gix::open::Options::isolated()
        },
    )?
    .to_thread_local();
    assert_eq!(
        repo.prefix()?,
        Some(Path::new("some/very")),
        "relative revisions use the physical prefix"
    );
    Ok(())
}

#[test]
fn discovery_opens_relative_paths_from_the_configured_current_dir() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let fixture = gix_testtools::scripted_fixture_read_only("make_basic_repo.sh")?;
    let _cwd = gix_testtools::set_current_dir(fixture.join("repo.git"))?;
    let _env = gix_testtools::Env::new().set("GIT_INDEX_FILE", "custom-index");
    let git_dir = fixture.join(".git");
    for (cwd, start) in [(&fixture, "some/very/deeply/nested/subdir"), (&git_dir, "objects")] {
        let mut repo = gix::discover_opts(
            start,
            gix::discover::upwards::Options {
                current_dir: Some(cwd),
                ..Default::default()
            },
            crate::restricted_and_git(),
        )?;
        assert_eq!(repo.index_path(), cwd.join("custom-index"));
        repo.reload()?;
        assert_eq!(
            repo.index_path(),
            cwd.join("custom-index"),
            "reload keeps the index base"
        );
        assert_eq!(
            repo.workdir().expect("the fixture has a worktree").canonicalize()?,
            fixture.canonicalize()?,
            "the fixture is opened from {start}"
        );
        assert_eq!(
            repo.git_dir().canonicalize()?,
            git_dir.canonicalize()?,
            "the repository uses the fixture's Git directory from {start}"
        );
    }
    Ok(())
}

#[test]
fn discovery_checks_the_worktree_from_the_configured_current_dir() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let fixture = gix_testtools::scripted_fixture_read_only("make_repository_trust.sh")?;
    let _cwd = gix_testtools::set_current_dir(fixture.join("bare.git"))?;
    let _env = gix_testtools::Env::new().set("GIT_WORK_TREE", "checkout");
    let repo = gix::discover_opts(
        "promoted",
        gix::discover::upwards::Options {
            current_dir: Some(&fixture),
            ..Default::default()
        },
        crate::restricted_and_git().bail_if_untrusted(true),
    )?;
    assert_eq!(
        repo.workdir(),
        Some(fixture.join("checkout").as_path()),
        "strict discovery checks and opens the same checkout"
    );
    assert_eq!(
        repo.git_dir_trust(),
        gix::sec::Trust::Full,
        "the configured checkout is owned by the current user"
    );
    Ok(())
}

#[test]
#[serial_test::serial]
fn inherited_subrepository_options_keep_permissions_and_recompute_paths_and_trust() -> TestResult {
    let environment = gix_testtools::isolate_git_environment()?;
    let parent = named_subrepo_opts(
        "make_submodules.sh",
        "with-submodules",
        crate::restricted_and_git().with_trust(gix_sec::Trust::Reduced),
    )?;
    let expected = parent
        .submodules()?
        .expect("configured submodules")
        .next()
        .expect("one submodule")
        .open()?
        .expect("initialized submodule");
    let _environment = environment
        .set(
            "GIT_WORK_TREE",
            parent.workdir().expect("worktree").display().to_string(),
        )
        .set("GIT_INDEX_FILE", parent.index_path().display().to_string())
        .set("GIT_NAMESPACE", "parent-only");
    let actual = gix::open_opts(
        expected.workdir().expect("submodule worktree"),
        parent.open_options().for_subrepository(),
    )?;
    assert_eq!(
        actual.workdir(),
        expected.workdir(),
        "the parent worktree is not inherited"
    );
    assert_eq!(
        actual.index_path().canonicalize()?,
        expected.index_path().canonicalize()?,
        "the parent index is not inherited"
    );
    assert!(actual.namespace().is_none(), "the parent namespace is not inherited");
    assert_eq!(
        actual.git_dir_trust(),
        gix_sec::Trust::Full,
        "trust is derived from the subrepository instead of copied from its parent"
    );
    assert_eq!(
        actual.open_options().permissions,
        parent.open_options().permissions,
        "the caller's permissions survive"
    );
    assert_eq!(
        actual.config_snapshot().string("user.name"),
        Some("gitoxide".into()),
        "explicit configuration overrides survive"
    );
    Ok(())
}

#[test]
#[serial_test::serial]
fn git_dir_environment_override_supplies_initial_trust() -> TestResult {
    use gix::sec::Trust;

    let _environment = gix_testtools::isolate_git_environment()?;
    let fallback = gix_testtools::tempfile::TempDir::new()?;
    crate::init_repo_isolated(fallback.path(), gix::create::Kind::WithWorktree)?;
    let overridden = gix_testtools::tempfile::TempDir::new()?;
    let overridden = crate::init_repo_isolated(overridden.path(), gix::create::Kind::WithWorktree)?;
    let _environment = _environment
        .unset("GIT_WORK_TREE")
        .set("GIT_DIR", overridden.git_dir().to_string_lossy().into_owned());

    for (enforce, expected) in [(false, Trust::Full), (true, Trust::Reduced)] {
        let open_options_by_trust = |options: gix::open::Options, trust| {
            assert_eq!(
                trust,
                Trust::Full,
                "the callback receives the selected repository's trust"
            );
            assert_eq!(
                options.permissions,
                gix::open::Permissions::all(),
                "the callback receives full-trust defaults"
            );
            if enforce {
                options.with_enforced_trust(Trust::Reduced)
            } else {
                gix::open::Options::isolated()
            }
        };
        for repo in [
            gix::ThreadSafeRepository::discover_with_environment_overrides_opts(
                fallback.path(),
                Default::default(),
                open_options_by_trust,
            )?,
            gix::ThreadSafeRepository::open_with_environment_overrides(fallback.path(), open_options_by_trust)?,
        ] {
            assert_eq!(
                repo.git_dir(),
                overridden.git_dir(),
                "the git-dir from the environment replaces the fallback"
            );
            assert_eq!(
                repo.to_thread_local().git_dir_trust(),
                expected,
                "the callback may override trust; unset trust inherits the selected repository's trust"
            );
        }
    }
    Ok(())
}

#[test]
fn git_dir_environment_override_respects_worktree_permissions() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let fixture = gix_testtools::scripted_fixture_read_only("make_repository_trust.sh")?;
    let git_dir = fixture.join("promoted/embedded");
    let checkout = fixture.join("checkout");
    let _environment = gix_testtools::Env::new()
        .set("GIT_DIR", git_dir.display().to_string())
        .set("GIT_WORK_TREE", checkout.display().to_string());

    let repo = crate::restricted().discover_with_environment_overrides(&fixture)?;
    assert_eq!(repo.git_dir(), git_dir, "explicit GIT_DIR still selects the repository");
    assert_eq!(
        repo.workdir()
            .expect("the repository config supplies a checkout")
            .canonicalize()?,
        fixture.join("promoted").canonicalize()?,
        "the denied environment override leaves the configured checkout in use"
    );
    let repo = crate::restricted_and_git().discover_with_environment_overrides(&fixture)?;
    assert_eq!(
        repo.workdir(),
        Some(checkout.as_path()),
        "permitted GIT_WORK_TREE takes precedence"
    );
    let repo = crate::restricted()
        .with_trust(gix::sec::Trust::Reduced)
        .discover_with_environment_overrides(&fixture)?;
    assert!(
        repo.workdir().is_none(),
        "denied GIT_WORK_TREE cannot supply a fallback checkout"
    );
    let _cwd = gix_testtools::set_current_dir(&fixture)?;
    let _environment = gix_testtools::Env::new()
        .unset("GIT_CONFIG_NOSYSTEM")
        .set("GIT_DIR", "bare.git")
        .set("GIT_WORK_TREE", "promoted");
    let strict = |mut options: gix::open::Options| {
        options.permissions.config.system = true;
        options
            .system_config_path(fixture.join("trusted-worktrees.config"))
            .with_trust(gix::sec::Trust::Reduced)
            .bail_if_untrusted(true)
            .discover_with_environment_overrides(&fixture)
    };
    let approved = strict(crate::restricted_and_git())?;
    assert_eq!(
        approved.git_dir_trust(),
        gix::sec::Trust::Full,
        "safe.directory approves the selected checkout"
    );
    assert!(
        strict(crate::restricted()).is_err(),
        "a denied override cannot approve the Git directory"
    );
    Ok(())
}

#[test]
#[cfg(any(unix, windows))]
fn discovery_checks_ownership_before_applying_open_trust() -> TestResult {
    use gix::{discover::upwards, sec::Trust};

    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let fixture = gix_testtools::scripted_fixture_read_only("make_repository_trust.sh")?;
    let git_dir = fixture.join("missing-common.git");
    let options = upwards::Options {
        trust: upwards::TrustPolicy::Required(Trust::Full),
        ..Default::default()
    };
    for result in [
        gix::discover_opts(
            &git_dir,
            options,
            crate::restricted().with_enforced_trust(Trust::Reduced),
        ),
        crate::restricted().with_trust(Trust::Reduced).discover(&git_dir),
    ] {
        let err = result.expect_err("discovery cannot check ownership of the missing common directory");
        assert!(
            err.to_string().contains("Could not determine trust level for path"),
            "the opening trust override must not skip discovery's ownership check: {err}"
        );
    }
    Ok(())
}

#[test]
fn options_open_and_discover_honor_initial_and_enforced_trust() -> TestResult {
    use gix::{discover::upwards, sec::Trust};

    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let fixture = gix_testtools::scripted_fixture_read_only("make_repository_trust.sh")?;
    let worktree = fixture.join("promoted");
    let git_dir = worktree.join(".git");
    let subdir = worktree.join("subdir");
    let bare = fixture.join("bare.git");
    type Select = fn(gix::open::Options, &Path) -> gix::Result<gix::Repository>;
    let check_trust = |start: &Path, select: Select| -> TestResult {
        let mut approved = crate::restricted().system_config_path(fixture.join("trusted-worktrees.config"));
        approved.permissions.config.system = true;
        for (options, expected, reason) in [
            (
                crate::restricted().with_trust(Trust::Reduced),
                Trust::Reduced,
                "explicit trust takes precedence over ownership",
            ),
            (
                approved.clone_without_trust().with_trust(Trust::Reduced),
                Trust::Full,
                "safe.directory can promote initial trust",
            ),
            (
                approved.with_enforced_trust(Trust::Reduced),
                Trust::Reduced,
                "safe.directory cannot promote enforced trust",
            ),
        ] {
            let repo = select(options, start)?;
            assert_eq!(repo.git_dir(), git_dir, "open the selected repository from {start:?}");
            assert_eq!(repo.git_dir_trust(), expected, "{reason} when opening from {start:?}");
        }
        Ok(())
    };

    check_trust(&subdir, |options, start| {
        options.discover_with_environment_overrides(start)
    })?;
    check_trust(&subdir, |options, start| {
        gix::discover_with_environment_overrides_opts(start, Default::default(), options)
    })?;

    let environment = gix_testtools::Env::new().set("GIT_DIR", bare.display().to_string());
    check_trust(&subdir, |options, start| options.discover(start))?;
    check_trust(&subdir, |options, start| {
        gix::discover_opts(
            start,
            upwards::Options {
                trust: upwards::TrustPolicy::Required(Trust::Full),
                ..Default::default()
            },
            options,
        )
    })?;
    let repo = gix::discover_opts(
        &subdir,
        upwards::Options {
            trust: upwards::TrustPolicy::Assume(Trust::Reduced),
            ..Default::default()
        },
        crate::restricted(),
    )?;
    assert_eq!(
        repo.git_dir_trust(),
        Trust::Reduced,
        "without an open trust override, the discovery policy supplies initial trust"
    );
    check_trust(&subdir, |options, start| {
        gix::ThreadSafeRepository::discover_opts(start, Default::default(), |_, _| options).map(Into::into)
    })?;
    let repo = gix::ThreadSafeRepository::discover_opts(
        &subdir,
        upwards::Options {
            trust: upwards::TrustPolicy::Assume(Trust::Reduced),
            ..Default::default()
        },
        |options, trust| {
            assert_eq!(
                trust,
                Trust::Reduced,
                "the callback receives trust from upward discovery"
            );
            assert_eq!(
                options.permissions,
                gix::open::Permissions::secure(),
                "the callback receives reduced-trust defaults"
            );
            crate::restricted().config_overrides(["core.abbrev=12"])
        },
    )?
    .to_thread_local();
    assert_eq!(
        repo.git_dir_trust(),
        Trust::Reduced,
        "replacement options inherit discovery trust when they do not specify trust"
    );
    assert_eq!(
        repo.config_snapshot().integer("core.abbrev"),
        Some(12),
        "opening uses the options returned by the callback"
    );
    check_trust(&worktree, |options, start| options.open(start))?;

    let _environment = environment.set("GIT_DIR", git_dir.display().to_string());
    check_trust(&bare, |options, start| {
        options.discover_with_environment_overrides(start)
    })?;
    check_trust(&bare, |options, start| {
        gix::discover_with_environment_overrides_opts(start, Default::default(), options)
    })
}

#[test]
fn core_worktree_paths_are_literal() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only("make_literal_worktree_paths.sh")?;
    let baseline = std::fs::read_to_string(fixture.join("worktrees.baseline"))?;
    for line in baseline.lines() {
        let (repo, path) = line
            .split_once('\t')
            .expect("baseline contains repository and worktree paths");
        let repo_path = fixture.join(repo);
        // Canonicalize Windows short names as well as symlinks before comparing paths.
        let expected = repo_path.join(path).canonicalize()?;
        for home_permission in [gix_sec::Permission::Deny, gix_sec::Permission::Allow] {
            let mut options = gix::open::Options::isolated();
            options.permissions.env.home = home_permission;
            let repo = gix::open_opts(&repo_path, options)?;
            assert_eq!(
                repo.workdir().expect("core.worktree is configured").canonicalize()?,
                expected,
                "{path} matches Git's literal worktree path regardless of home-directory access"
            );
        }
    }
    Ok(())
}

#[test]
fn core_worktree_cli_override_does_not_override_bare() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only("make_config_repos.sh")?;
    let worktree = gix_testtools::tempfile::TempDir::new()?;
    let repo = gix::open_opts(
        fixture.join("bare-repo"),
        gix::open::Options::isolated().cli_overrides([format!("core.worktree={}", worktree.path().display())]),
    )?;

    assert_eq!(
        repo.workdir(),
        None,
        "core.worktree from -c does not override core.bare in Git"
    );
    assert!(repo.is_bare(), "the CLI override leaves the bare repository bare");
    Ok(())
}

#[test]
fn enforced_full_trust_keeps_the_configured_checkout() -> TestResult {
    use gix::sec::Trust;
    let fixture = gix_testtools::scripted_fixture_read_only("make_repository_trust.sh")?;
    let repo = gix::open_opts(
        fixture.join("demoted"),
        crate::restricted()
            .with_enforced_trust(Trust::Full)
            .bail_if_untrusted(true),
    )?;
    assert_eq!(repo.git_dir_trust(), Trust::Full, "the caller decided repository trust");
    assert_eq!(
        repo.workdir(),
        Some(fixture.join("missing").as_path()),
        "the local checkout setting stays eligible even when ownership cannot be checked"
    );
    Ok(())
}

#[test]
fn enforced_reduced_trust_survives_safe_directory_and_reload() -> TestResult {
    use gix::{bstr::ByteSlice, config::tree::Diff, sec::Trust};
    let fixture = gix_testtools::scripted_fixture_read_only("make_repository_trust.sh")?;
    let path = fixture.join("promoted");
    let mut options = crate::restricted()
        .with_enforced_trust(Trust::Reduced)
        .config_overrides([Diff::ALGORITHM.validated_assignment("minimal".into())?])
        .system_config_path(fixture.join("trusted-worktrees.config"));
    options.permissions.config.system = true;
    let mut repo = gix::open_opts(&path, options)?;
    let reduced_limits = gix_pack::data::DecodeLimits {
        max_entry_bytes: Some(64 * 1024 * 1024),
        max_decode_workspace_bytes: Some(64 * 1024 * 1024),
    };
    assert_eq!(
        repo.git_dir_trust(),
        Trust::Reduced,
        "safe.directory cannot promote enforced trust"
    );
    assert!(
        repo.config_snapshot()
            .plumbing()
            .to_bstring()
            .contains_str("algorithm = histogram # Bound the search on repeated lines"),
        "the serialized diff setting explains why Histogram was selected"
    );
    #[cfg(feature = "blob-diff")]
    assert_eq!(
        repo.diff_algorithm()?,
        gix::diff::blob::Algorithm::Histogram,
        "reduced trust selects Histogram over the configured algorithm"
    );
    assert_eq!(
        repo.workdir(),
        Some(path.as_path()),
        "the local checkout setting stays ineligible"
    );
    assert_eq!(
        repo.objects.store_ref().decode_limits(),
        reduced_limits,
        "reduced trust sets both size limits"
    );
    assert_eq!(
        repo.reload()?.git_dir_trust(),
        Trust::Reduced,
        "reload retains enforcement"
    );
    assert_eq!(
        repo.objects.store_ref().decode_limits(),
        reduced_limits,
        "reload retains both size limits"
    );
    let err = repo
        .reload_with(|options| options.bail_if_untrusted(true))
        .expect_err("strict opening requires full trust");
    assert!(err.is_permission_denied(), "enforced reduced trust fails a strict open");
    repo.reload_with(|options| options.with_enforced_trust(None))?;
    assert_eq!(
        repo.git_dir_trust(),
        Trust::Full,
        "clearing enforcement restores automatic trust"
    );
    #[cfg(feature = "blob-diff")]
    assert_eq!(
        repo.diff_algorithm()?,
        gix::diff::blob::Algorithm::MyersMinimal,
        "full trust restores the configured diff algorithm"
    );
    assert_eq!(
        repo.objects.store_ref().decode_limits(),
        gix_pack::data::DecodeLimits::default(),
        "full trust defaults to no size limits"
    );
    Ok(())
}

#[test]
fn size_limits_accept_only_trusted_configuration() -> TestResult {
    use gix::sec::Trust;
    use gix_pack::data::DecodeLimits;
    use std::io::Write as _;

    let (fixture, ()) =
        gix_testtools::scripted_fixture_read_only_with_post("make_repository_trust.sh", 2, |fixture| {
            if let gix_testtools::FixtureState::Uninitialized(path) = fixture {
                std::fs::OpenOptions::new()
                    .append(true)
                    .open(path.join("promoted/.git/config"))?
                    .write_all(
                        b"
[gitoxide \"objects\"]
    maxDecodeWorkspaceBytes = 2m
    maxPackEntryBytes = 0
",
                    )?;
            }
            Ok(())
        })?;
    let path = fixture.join("promoted");
    let full = gix::open_opts(&path, crate::restricted().with_enforced_trust(Trust::Full))?;
    assert_eq!(
        full.objects.store_ref().decode_limits(),
        DecodeLimits {
            max_entry_bytes: None,
            max_decode_workspace_bytes: Some(2 * 1024 * 1024),
        },
        "trusted repository settings configure each limit independently"
    );
    let reduced = gix::open_opts(
        &path,
        crate::restricted()
            .with_enforced_trust(Trust::Reduced)
            .config_overrides(["gitoxide.objects.maxPackEntryBytes=4m", "core.bigFileThreshold=1"]),
    )?;
    assert_eq!(
        reduced.objects.store_ref().decode_limits(),
        DecodeLimits {
            max_entry_bytes: Some(4 * 1024 * 1024),
            max_decode_workspace_bytes: Some(64 * 1024 * 1024),
        },
        "reduced trust ignores local limits and accepts a trusted override independently of core.bigFileThreshold"
    );
    let disabled = gix::open_opts(
        &path,
        crate::restricted()
            .with_enforced_trust(Trust::Reduced)
            .config_overrides(["gitoxide.objects.maxDecodeWorkspaceBytes=0"]),
    )?;
    assert_eq!(
        disabled.objects.store_ref().decode_limits(),
        DecodeLimits {
            max_entry_bytes: Some(64 * 1024 * 1024),
            max_decode_workspace_bytes: None,
        },
        "an explicit zero disables only the selected limit"
    );
    Ok(())
}

#[test]
fn opening_trust_is_local_to_each_worktree() -> TestResult {
    use gix::{config::tree::Core, sec::Trust};
    let fixture = gix_testtools::scripted_fixture_read_only("make_worktree_repo.sh")?;
    let options = |enforced| {
        let options = crate::restricted().config_overrides_by_trust(|trust, _| {
            let abbrev = match trust {
                Trust::Reduced => "12",
                Trust::Full => "14",
            };
            Ok(vec![Core::ABBREV.validated_assignment(abbrev.into())?])
        });
        if enforced {
            options.with_enforced_trust(Trust::Reduced)
        } else {
            options.with_trust(Trust::Reduced)
        }
    };
    for enforced in [true, false] {
        let main = gix::open_opts(fixture.join("repo"), options(enforced))?;
        assert_eq!(
            main.config_snapshot().integer("core.abbrev"),
            Some(12),
            "the main repository applies its own trust policy"
        );
        let linked = main
            .worktree_proxy_by_id("wt-a")?
            .expect("the fixture has a registered worktree")
            .into_repo()?;
        assert_eq!(
            linked.git_dir_trust(),
            Trust::Full,
            "a linked checkout determines its own trust"
        );
        assert_eq!(
            linked.config_snapshot().integer("core.abbrev"),
            Some(14),
            "the linked checkout reruns the same callback with its own trust"
        );
        let linked = gix::open_opts(fixture.join("wt-a"), options(enforced))?;
        assert_eq!(
            linked.main_repo()?.git_dir_trust(),
            Trust::Full,
            "the main checkout determines its own trust"
        );
    }
    let main = gix::open_opts(
        fixture.join("repo"),
        options(true).with_enforced_trust(Trust::Full).bail_if_untrusted(true),
    )?;
    let err = main
        .worktree_proxy_by_id("wt-deleted")?
        .expect("the deleted checkout is still registered")
        .into_repo_with_possibly_inaccessible_worktree()
        .expect_err("a strict open must check the other checkout's ownership");
    assert!(
        err.is_permission_denied(),
        "the main checkout's full trust is local to it"
    );
    Ok(())
}

#[test]
fn safe_directory_promotion_applies_to_worktree_and_namespace() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only("make_repository_trust.sh")?;
    let mut options = crate::restricted()
        .with_trust(gix::sec::Trust::Reduced)
        .system_config_path(fixture.join("trusted-worktrees.config"))
        .bail_if_untrusted(true);
    options.permissions.config.system = true;
    let repo = gix::open_opts(fixture.join("promoted"), options)?;
    assert_eq!(
        repo.git_dir_trust(),
        gix::sec::Trust::Full,
        "protected configuration approves the discovered checkout"
    );
    assert_eq!(
        repo.workdir()
            .expect("the approved repository has a checkout")
            .canonicalize()?,
        fixture.join("checkout").canonicalize()?,
        "trust the configured worktree path after approval"
    );
    assert_eq!(
        repo.namespace().map(gix_ref::Namespace::as_bstr),
        Some("refs/namespaces/local/".into()),
        "the reference store uses the promoted worktree configuration"
    );
    Ok(())
}

#[test]
fn safe_bare_repository_in_global_config_respects_git_dir() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let fixture = gix_testtools::scripted_fixture_read_only("make_repository_trust.sh")?;
    let bare = fixture.join("bare.git");
    let env = gix_testtools::Env::new().set(
        "GIT_CONFIG_GLOBAL",
        fixture.join("explicit.config").display().to_string(),
    );
    assert_eq!(
        gix::discover(&bare)?.git_dir_trust(),
        gix::sec::Trust::Reduced,
        "global policy applies to discovery"
    );
    let _env = env.set("GIT_DIR", bare.display().to_string());
    let selected = gix::discover_with_environment_overrides(&fixture)?;
    assert_eq!(selected.git_dir(), bare, "GIT_DIR selects a bare repository explicitly");
    assert_eq!(
        selected.git_dir_trust(),
        gix::sec::Trust::Full,
        "explicit selection retains ownership trust"
    );
    Ok(())
}

fn bare_repository_baseline() -> TestResult<Option<std::path::PathBuf>> {
    Ok(gix_testtools::scripted_fixture_read_only_with_args_with_git_version(
        "make_repository_trust.sh",
        ["discovery-baseline"],
        |version| version >= (2, 38, 0),
    )?)
}

#[test]
fn safe_bare_repository_resolves_relative_global_config_from_the_configured_cwd() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let Some(fixture) = bare_repository_baseline()? else {
        return Ok(());
    };
    let cwd = fixture.join("promoted/embedded");
    let _cwd = gix_testtools::set_current_dir(cwd.join("deep"))?;
    let _env = gix_testtools::Env::new().set("GIT_CONFIG_GLOBAL", "../../explicit.config");
    let discover = |strict| {
        let mut options = crate::restricted_and_git().bail_if_untrusted(strict);
        options.permissions.config.user = true;
        gix::discover_opts(
            ".",
            gix::discover::upwards::Options {
                current_dir: Some(&cwd),
                ..Default::default()
            },
            options,
        )
    };
    let status = std::fs::read_to_string(fixture.join("discovery-baseline/relative-global/promoted/embedded/exit"))?;
    assert_eq!(status.trim(), "128", "Git applies the global policy when run with -C");
    let err = discover(true).expect_err("strict discovery honors the relative global policy");
    assert!(
        err.is_permission_denied() && err.to_string().contains("safe.bareRepository"),
        "{err}"
    );
    let repo = discover(false)?;
    assert_eq!(
        repo.git_dir_trust(),
        gix::sec::Trust::Reduced,
        "the policy reduces trust"
    );
    assert_eq!(
        repo.config_snapshot().string("safe.directory"),
        Some("*".into()),
        "the regular load reads the same file"
    );
    assert_eq!(
        gix::config_path(gix::config::Source::User, repo.open_options())?.canonicalize()?,
        fixture.join("explicit.config").canonicalize()?,
        "path lookup with the captured options selects the loaded file"
    );
    Ok(())
}

#[test]
fn safe_bare_repository_limits_discovery_before_using_local_configuration() -> TestResult {
    use gix::{config::tree::Core, sec::Trust};

    let fixture = gix_testtools::scripted_fixture_read_only("make_repository_trust.sh")?;
    let options = || {
        let mut opts = crate::restricted().system_config_path(fixture.join("explicit.config"));
        opts.permissions.config.system = true;
        opts
    };
    let embedded = fixture.join("promoted/embedded");
    let mut repo = options().discover(embedded.join("objects"))?;
    assert_eq!(
        repo.git_dir_trust(),
        Trust::Reduced,
        "even safe.directory=* cannot approve discovery"
    );
    assert_eq!(
        repo.config_snapshot().trusted_program(Core::SSH_COMMAND)?,
        None,
        "ignore local commands"
    );
    assert_eq!(repo.workdir(), None, "local core.worktree cannot supply a checkout");
    repo.reload()?;
    assert_eq!(
        repo.git_dir_trust(),
        Trust::Reduced,
        "reload retains the discovery policy"
    );
    repo.reload_with(|_| options())?;
    assert_eq!(
        repo.git_dir_trust(),
        Trust::Reduced,
        "replacing options cannot turn discovery into explicit selection"
    );
    let err = options()
        .bail_if_untrusted(true)
        .discover(&embedded)
        .expect_err("Git rejects implicit bare repositories");
    assert!(
        err.is_permission_denied() && err.to_string().contains("safe.bareRepository"),
        "{err}"
    );
    for invalid in ["safe.bareRepository", "safe.bareRepository=unknown"] {
        let err = options()
            .cli_overrides([invalid, "safe.bareRepository=all"])
            .discover(&embedded)
            .expect_err("a later valid assignment cannot mask an invalid one");
        assert!(err.is_validation(), "{invalid} must fail validation: {err}");
    }
    for repo in [
        options().open(&embedded)?,
        options()
            .cli_overrides(["safe.bareRepository=all"])
            .discover(&embedded)?,
        options().with_enforced_trust(Trust::Full).discover(&embedded)?,
    ] {
        assert_eq!(
            repo.git_dir_trust(),
            Trust::Full,
            "explicit selection or policy permits full trust"
        );
    }
    let mixed_case = fixture.join("declared-bare/.GIT");
    if mixed_case.is_dir() {
        let repo = options().bail_if_untrusted(true).discover(&mixed_case)?;
        assert_eq!(repo.git_dir(), mixed_case, "policy leaves the caller's spelling intact");
    }
    for path in [
        "declared-bare",
        "promoted/.git/objects",
        "promoted/.git/modules/nested/sub",
        "promoted/.git/worktrees/secondary",
    ] {
        let repo = options().bail_if_untrusted(true).discover(fixture.join(path))?;
        assert_eq!(repo.git_dir_trust(), Trust::Full, "Git permits {path}");
    }
    Ok(())
}

#[test]
fn strict_safe_bare_repository_rejects_a_candidate_before_loading_local_config() -> TestResult {
    let Some(fixture) = bare_repository_baseline()? else {
        return Ok(());
    };
    let git_dir = fixture.join("malformed.git");
    let baseline = fixture.join("discovery-baseline/explicit/malformed.git");
    assert_eq!(
        std::fs::read_to_string(baseline.join("exit"))?.trim(),
        "128",
        "Git rejects discovery"
    );
    let git_error = std::fs::read_to_string(baseline.join("error"))?;
    assert!(
        git_error.contains("safe.bareRepository"),
        "Git reports the protected policy: {git_error}"
    );

    let options = || {
        crate::restricted()
            .cli_overrides(["safe.bareRepository=explicit"])
            .strict_config(true)
    };
    let err = options()
        .bail_if_untrusted(true)
        .discover(&git_dir)
        .expect_err("strict discovery stops at the protected policy");
    assert!(
        err.is_permission_denied() && err.to_string().contains("safe.bareRepository"),
        "{err}"
    );
    let err = options()
        .discover(&git_dir)
        .expect_err("inspection still parses the local config");
    assert!(
        err.to_string().contains("Repository configuration could not be loaded"),
        "{err}"
    );
    Ok(())
}

#[test]
#[cfg(unix)]
fn safe_bare_repository_honors_an_outer_admin_ancestor_from_absolute_and_relative_paths() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let Some(fixture) = bare_repository_baseline()? else {
        return Ok(());
    };
    let name = "promoted/.git/modules/sub/.git/archive";
    let status = std::fs::read_to_string(
        fixture
            .join("discovery-baseline/explicit")
            .join(name)
            .join("objects/exit"),
    )?;
    assert_eq!(
        status.trim(),
        "0",
        "Git allows discovery beneath the outer .git/modules"
    );
    let git_dir = fixture.join(name);
    let options = || {
        crate::restricted()
            .cli_overrides(["safe.bareRepository=explicit"])
            .bail_if_untrusted(true)
    };
    let direct = options().discover(&git_dir);
    let _cwd = gix_testtools::set_current_dir(&git_dir)?;
    let from_child = options().discover("objects");
    assert!(
        direct.is_ok() && from_child.is_ok(),
        "both searches find the exempt repository: {direct:?}, {from_child:?}"
    );
    for repo in [direct?, from_child?] {
        assert_eq!(
            repo.current_dir().join(repo.git_dir()).canonicalize()?,
            git_dir.canonicalize()?,
            "both spellings designate the same Git directory"
        );
    }
    Ok(())
}

#[test]
fn safe_bare_repository_discovery_matches_git_in_strict_mode() -> TestResult {
    use gix::{bstr::ByteSlice, sec::Trust};

    let Some(fixture) = bare_repository_baseline()? else {
        return Ok(());
    };
    let read_path = |path: &Path| -> TestResult<Option<std::path::PathBuf>> {
        let bytes = std::fs::read(path)?;
        let bytes = bytes.trim_end();
        if bytes.is_empty() {
            return Ok(None);
        }
        Ok(Some(gix::path::from_bstr(bytes.as_bstr())?.canonicalize()?))
    };
    for (start, git_dir, checkout) in [
        ("promoted/embedded", "promoted/embedded", Some("promoted")),
        ("promoted/embedded/deep/nested", "promoted/embedded", Some("promoted")),
        ("promoted/docs/meta", "promoted/docs/meta", Some("promoted/docs")),
        ("promoted/local-include", "promoted/local-include", Some("promoted")),
        ("promoted/no-checkout", "promoted/no-checkout", None),
        ("bare.git", "bare.git", None),
    ] {
        let git_dir = fixture.join(git_dir).canonicalize()?;
        let checkout = checkout.map(|path| fixture.join(path).canonicalize()).transpose()?;
        for (policy, overrides, explicit) in [
            ("unset", &[][..], false),
            ("wildcard", &["safe.directory=*"], false),
            ("all", &["safe.bareRepository=all"], false),
            ("explicit", &["safe.bareRepository=explicit"], true),
            (
                "explicit-wildcard",
                &["safe.bareRepository=explicit", "safe.directory=*"],
                true,
            ),
        ] {
            let options = || {
                let mut options = gix::open::Options::isolated().cli_overrides(overrides.iter().copied());
                options.permissions.config.includes = true;
                options
            };
            let baseline = fixture.join("discovery-baseline").join(policy).join(start);
            let git_exit = std::fs::read_to_string(baseline.join("exit"))?;
            let git_error = std::fs::read_to_string(baseline.join("error"))?;
            let strict = options().bail_if_untrusted(true).discover(fixture.join(start));
            let repo = if explicit {
                assert_eq!(git_exit.trim(), "128", "{start} with {policy}: Git refuses discovery");
                assert!(
                    git_error.contains("safe.bareRepository"),
                    "{start} with {policy}: {git_error}"
                );
                let err = strict.expect_err("strict discovery rejects an implicitly selected Git directory");
                assert!(
                    err.is_permission_denied() && err.to_string().contains("safe.bareRepository"),
                    "{start} with {policy}: {err}"
                );
                options().discover(fixture.join(start))?
            } else {
                assert_eq!(git_exit.trim(), "0", "{start} with {policy}: {git_error}");
                assert_eq!(
                    read_path(&baseline.join("git-dir"))?.as_deref(),
                    Some(git_dir.as_path()),
                    "{start} with {policy}: Git finds the expected metadata directory"
                );
                assert_eq!(
                    read_path(&baseline.join("worktree"))?,
                    checkout,
                    "{start} with {policy}: Git finds a checkout only when configured"
                );
                assert_eq!(
                    std::fs::read_to_string(baseline.join("branch"))?.trim_end(),
                    "main",
                    "{start} with {policy}: Git reads the fixture's branch"
                );
                strict?
            };
            assert_eq!(repo.git_dir().canonicalize()?, git_dir, "{start} with {policy}");
            assert_eq!(
                repo.git_dir_trust(),
                if explicit { Trust::Reduced } else { Trust::Full },
                "{start} with {policy}"
            );
            assert_eq!(
                repo.workdir().map(Path::canonicalize).transpose()?.as_deref(),
                if explicit { None } else { checkout.as_deref() },
                "{start} with {policy}: only full trust uses the configured checkout"
            );
            assert_eq!(
                repo.is_bare(),
                start == "bare.git",
                "{start} with {policy}: core.bare still describes the repository layout"
            );
            let branch = repo.head_name()?.expect("the fixture initializes a symbolic HEAD");
            assert_eq!(branch.shorten(), "main", "{start} with {policy}: HEAD remains readable");
            if start == "promoted/local-include" {
                assert_eq!(
                    repo.config_snapshot().string("test.includeMarker"),
                    Some(BString::from("loaded")),
                    "{policy}: the local include is loaded without controlling protected policy"
                );
            }
        }
    }
    Ok(())
}

#[test]
fn safe_bare_repository_distinguishes_gitfiles_from_direct_discovery() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only("make_worktree_repo.sh")?;
    let options = || {
        crate::restricted()
            .config_overrides(["safe.bareRepository=explicit"])
            .bail_if_untrusted(true)
    };
    let linked = options().discover(fixture.join("worktree-of-natively-bare-repo"))?;
    let err = options()
        .discover(linked.git_dir())
        .expect_err("the private directory is outside .git/worktrees");
    assert!(
        err.is_permission_denied(),
        "only the checkout selected this directory via a gitfile"
    );
    Ok(())
}

#[test]
fn safe_bare_repository_honors_command_line_includes_in_order() -> TestResult {
    let Some(fixture) = bare_repository_baseline()? else {
        return Ok(());
    };
    let start = "promoted/embedded";
    let include = format!("include.path={}", fixture.join("explicit.config").display());
    let options = |overrides, includes| {
        let mut options = gix::open::Options::isolated()
            .bail_if_untrusted(true)
            .cli_overrides(overrides);
        options.permissions.config.includes = includes;
        options
    };
    let overrides = ["safe.bareRepository=all", include.as_str()];
    let baseline = fixture.join("discovery-baseline");
    let git_exit = |policy: &str| std::fs::read_to_string(baseline.join(policy).join(start).join("exit"));
    assert_eq!(git_exit("cli-include")?.trim(), "128", "Git reads the included policy");
    let err = options(overrides.to_vec(), true)
        .discover(fixture.join(start))
        .expect_err("the included policy denies implicit discovery");
    assert!(
        err.is_permission_denied() && err.to_string().contains("safe.bareRepository"),
        "{err}"
    );

    assert_eq!(
        git_exit("cli-after-include")?.trim(),
        "0",
        "Git applies the final assignment"
    );
    let repo =
        options([overrides.as_slice(), &["safe.bareRepository=all"]].concat(), true).discover(fixture.join(start))?;
    assert_eq!(repo.git_dir_trust(), gix::sec::Trust::Full, "the final assignment wins");
    assert_eq!(
        repo.config_snapshot().string("safe.directory"),
        Some("*".into()),
        "normal config loads the include too"
    );
    options(overrides.to_vec(), false).discover(fixture.join(start))?;
    Ok(())
}

#[test]
fn repository_dependent_includes_do_not_change_safety_policy() -> TestResult {
    use gix::sec::Trust;

    let fixture = gix_testtools::scripted_fixture_read_only("make_repository_trust.sh")?;
    let git_dir = fixture.join("promoted/embedded");
    let conditional = fixture.join("conditional.config");
    let options = |from_cli| {
        let mut options = crate::restricted();
        if from_cli {
            options = options.cli_overrides([format!("include.path={}", conditional.display())]);
        } else {
            options = options.system_config_path(&conditional);
            options.permissions.config.system = true;
        }
        options.permissions.config.includes = true;
        options
    };
    for repo in [
        options(false).discover(&git_dir)?,
        options(true).discover(&git_dir)?,
        options(false).with_trust(Trust::Reduced).open(&git_dir)?,
        options(true).with_trust(Trust::Reduced).open(&git_dir)?,
    ] {
        assert_eq!(
            repo.git_dir_trust(),
            Trust::Reduced,
            "safety policy is resolved without repository data"
        );
        assert_eq!(
            repo.config_snapshot().string("test.marker"),
            Some(BString::from("matched")),
            "normal configuration still resolves repository-dependent includes"
        );
    }
    Ok(())
}

#[test]
fn safe_directory_accepts_command_scope() -> TestResult {
    use gix::sec::Trust;

    let fixture = gix_testtools::scripted_fixture_read_only("make_repository_trust.sh")?;
    let git_dir = fixture.join("bare.git");
    let repo = crate::restricted()
        .with_trust(Trust::Reduced)
        .cli_overrides([format!("safe.directory={}", git_dir.display())])
        .open(&git_dir)?;
    assert_eq!(
        repo.git_dir_trust(),
        Trust::Full,
        "command scope can approve a repository"
    );
    Ok(())
}

#[test]
fn safe_directory_dot_approves_only_the_current_directory() -> TestResult {
    use gix::sec::Trust;

    let fixture = gix_testtools::scripted_fixture_read_only("make_basic_repo.sh")?;
    for (cwd, allowed, expected) in [
        ("", ".", Trust::Full),
        ("some", ".", Trust::Reduced),
        ("some", "..", Trust::Reduced),
        ("", "./", Trust::Reduced),
        ("bare.git", ".", Trust::Full),
        ("bare.git/objects", ".", Trust::Reduced),
    ] {
        let cwd = fixture.join(cwd);
        let repo = gix::discover_opts(
            ".",
            gix::discover::upwards::Options {
                current_dir: Some(&cwd),
                ..Default::default()
            },
            crate::restricted()
                .with_trust(Trust::Reduced)
                .cli_overrides([format!("safe.directory={allowed}")]),
        )?;
        assert_eq!(repo.git_dir_trust(), expected, "safe.directory={allowed} from {cwd:?}");
    }
    Ok(())
}

#[cfg(unix)] // Windows normalizes `..` before looking up the parent.
#[test]
fn safe_directory_ignores_an_entry_with_a_missing_parent() -> TestResult {
    use gix::sec::Trust;

    let fixture = gix_testtools::scripted_fixture_read_only("make_repository_trust.sh")?;
    let git_dir = fixture.join("bare.git");
    let missing = fixture.join("absent/../bare.git");
    let repo = crate::restricted()
        .with_trust(Trust::Reduced)
        .cli_overrides([format!("safe.directory={}", missing.display())])
        .open(&git_dir)?;
    assert_eq!(
        repo.git_dir_trust(),
        Trust::Reduced,
        "a missing parent cannot be erased to grant trust"
    );
    Ok(())
}

#[test]
fn safe_directory_wildcard_approves_only_descendants() -> TestResult {
    use gix::sec::Trust;

    let fixture = gix_testtools::scripted_fixture_read_only("make_repository_trust.sh")?;
    let base = fixture.join("promoted");
    let options = || {
        let mut options = crate::restricted()
            .with_trust(Trust::Reduced)
            .system_config_path(fixture.join("wildcard.config"));
        options.permissions.config.system = true;
        options
    };
    assert_eq!(
        options().open(&base)?.git_dir_trust(),
        Trust::Reduced,
        "the wildcard excludes the base"
    );
    assert_eq!(
        options().open(base.join("embedded"))?.git_dir_trust(),
        Trust::Full,
        "the wildcard includes repositories below the base"
    );
    Ok(())
}

#[test]
fn safe_directory_matches_the_discovered_checkout_or_bare_git_directory() -> TestResult {
    use gix::sec::Trust;

    let fixture = gix_testtools::scripted_fixture_read_only("make_repository_trust.sh")?;
    let options = || {
        let mut options = crate::restricted()
            .with_trust(Trust::Reduced)
            .system_config_path(fixture.join("trusted-git-dirs.config"));
        options.permissions.config.system = true;
        options
    };
    for name in ["promoted", "declared-bare"] {
        let path = fixture.join(name);
        let repo = gix::open_opts(&path, options())?;
        assert_eq!(
            repo.git_dir_trust(),
            Trust::Reduced,
            "{name}: only the Git directory was approved"
        );
        let err = gix::open_opts(&path, options().bail_if_untrusted(true))
            .expect_err("strict opening requires approval of the discovered checkout");
        assert!(err.is_permission_denied(), "{name}: an unapproved checkout is unsafe");
        assert!(
            err.to_string()
                .contains(&format!("\"{}\"", gix::path::realpath(&path)?.display())),
            "{name}: the error identifies the discovered checkout"
        );
    }
    let repo = gix::open_opts(fixture.join("bare.git"), options().bail_if_untrusted(true))?;
    assert_eq!(
        repo.git_dir_trust(),
        Trust::Full,
        "a repository discovered without a checkout can be approved by its Git directory"
    );
    Ok(())
}

#[cfg(not(target_os = "wasi"))]
#[test]
fn late_worktree_demotion_applies_to_local_and_worktree_configuration() -> TestResult {
    use gix::{config::tree::Core, sec::Trust};
    let fixture = gix_testtools::scripted_fixture_read_only("make_repository_trust.sh")?;
    for (initial_trust, system_config) in [
        (Trust::Full, "fallback.config"),
        (Trust::Reduced, "trusted-worktrees.config"),
    ] {
        let mut options = crate::restricted()
            .with_trust(initial_trust)
            .strict_config(true)
            .system_config_path(fixture.join(system_config));
        options.permissions.config.system = true;
        let repo = gix::open_opts(fixture.join("demoted"), options)?;
        assert_eq!(
            repo.workdir(),
            Some(fixture.join("demoted").as_path()),
            "{system_config}: losing trust in core.worktree restores the inferred checkout"
        );
        assert_eq!(
            repo.git_dir_trust(),
            Trust::Reduced,
            "{system_config}: failure to verify checkout ownership reduces trust"
        );
        assert_eq!(
            repo.config_snapshot().trusted_program(Core::SSH_COMMAND)?,
            Some("system-program".into()),
            "{system_config}: a reduced-trust local section cannot supply a program"
        );
        assert_eq!(
            repo.namespace().map(gix_ref::Namespace::as_bstr),
            Some("refs/namespaces/system/".into()),
            "{system_config}: the reference store falls back to the trusted namespace"
        );
        assert_eq!(
            repo.config_snapshot()
                .integer("gitoxide.core.defaultPackCacheMemoryLimit"),
            Some(16 * 1024 * 1024),
            "{system_config}: the cache policy uses final reduced trust"
        );
    }
    Ok(())
}

#[test]
fn reduced_trust_caps_worker_counts() -> TestResult {
    use gix::{
        config::tree::{Checkout, Index, Pack},
        sec::Trust,
    };

    let fixture = gix_testtools::scripted_fixture_read_only("make_basic_repo.sh")?;
    let automatic = gix::parallel::num_threads(None).min(4) as i64;
    for (overrides, expected) in [
        (None, [automatic; 3]),
        (
            Some([
                Pack::THREADS.validated_assignment("0".into())?,
                Index::THREADS.validated_assignment("true".into())?,
                Checkout::WORKERS.validated_assignment("-1".into())?,
            ]),
            [automatic; 3],
        ),
        (
            Some([
                Pack::THREADS.validated_assignment("2".into())?,
                Index::THREADS.validated_assignment("false".into())?,
                Checkout::WORKERS.validated_assignment("3".into())?,
            ]),
            [2, 1, 3],
        ),
        (
            Some([
                Pack::THREADS.validated_assignment("30".into())?,
                Index::THREADS.validated_assignment("31".into())?,
                Checkout::WORKERS.validated_assignment("32".into())?,
            ]),
            [4; 3],
        ),
    ] {
        let repo = gix::open::Options::isolated()
            .with_enforced_trust(Trust::Reduced)
            .cli_overrides(overrides.into_iter().flatten())
            .open(&fixture)?;
        let snapshot = repo.config_snapshot();
        let config = snapshot.plumbing();
        assert_eq!(config.integer("pack.threads")?, Some(expected[0]), "cap pack workers");
        assert_eq!(
            config.integer("checkout.workers")?,
            Some(expected[2]),
            "cap checkout workers"
        );
        let index_threads = config.string("index.threads").expect("a configured index worker count");
        assert_eq!(
            Index::THREADS.try_into_index_threads(index_threads)? as i64,
            expected[1],
            "cap index decoding workers without changing an explicit false"
        );
    }
    Ok(())
}

#[test]
fn config_overrides_by_trust_take_precedence_and_rerun_on_reload() -> TestResult {
    use gix::{
        bstr::ByteSlice,
        config::tree::{Core, Pack, gitoxide},
        error::ErrorExt,
        sec::Trust,
    };
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering::Relaxed},
    };

    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let _environment = gix_testtools::Env::new().set("GIX_OBJECT_CACHE_MEMORY", "8m");
    let fixture = gix_testtools::scripted_fixture_read_only("make_config_repos.sh")?;
    let calls = Arc::new(AtomicUsize::new(0));
    let mut options = gix::open::Options::isolated()
        .with_enforced_trust(Trust::Reduced)
        .cli_overrides([Core::DELTA_BASE_CACHE_LIMIT.validated_assignment("4m".into())?])
        .config_overrides([
            gitoxide::Objects::CACHE_LIMIT.validated_assignment("6m".into())?,
            Pack::THREADS.validated_assignment("32".into())?,
        ])
        .config_overrides_by_trust({
            let calls = Arc::clone(&calls);
            move |trust, config| {
                calls.fetch_add(1, Relaxed);
                assert_eq!(
                    config.integer("core.deltaBaseCacheLimit")?,
                    Some(4 * 1024 * 1024),
                    "the callback can inspect command-line configuration"
                );
                assert_eq!(
                    config.integer("gitoxide.objects.cacheLimit")?,
                    Some(8 * 1024 * 1024),
                    "the callback can inspect environment overrides"
                );
                Ok(match trust {
                    Trust::Reduced => vec![gitoxide::Objects::CACHE_LIMIT.validated_assignment("0".into())?],
                    Trust::Full => Vec::new(),
                })
            }
        });
    options.permissions.env.objects = gix::sec::Permission::Allow;
    let mut repo = options.open(fixture.join("object-caches"))?;
    let snapshot = repo.config_snapshot();
    let (value, section) = snapshot
        .plumbing()
        .raw_value_with_section_filter("gitoxide.objects.cacheLimit", gix::config::section::is_trusted)?;
    assert_eq!(
        value, "0",
        "the policy takes precedence over environment and API overrides"
    );
    assert_eq!(
        section.meta().source,
        gix::config::Source::Api,
        "the override is API configuration"
    );
    assert!(
        section
            .to_bstring()
            .contains_str("# Applied by the repository opening trust policy"),
        "serialized overrides explain their origin"
    );
    assert!(
        !repo.objects.has_object_cache(),
        "the policy applies before opening the object store"
    );
    assert_eq!(
        snapshot.integer("core.deltaBaseCacheLimit"),
        Some(4 * 1024 * 1024),
        "the caller's policy replaces the default policy"
    );
    assert_eq!(
        snapshot.integer("pack.threads"),
        Some(32),
        "a custom policy also replaces the caps"
    );
    assert_eq!(calls.load(Relaxed), 1, "the policy runs once per open");

    repo.reload_with(|options| options.with_enforced_trust(Trust::Full))?;
    assert_eq!(
        repo.config_snapshot().integer("gitoxide.objects.cacheLimit"),
        Some(8 * 1024 * 1024),
        "a no-op policy restores the underlying value on reload"
    );
    assert_eq!(calls.load(Relaxed), 2, "reload reruns the same callback");
    let err = repo
        .reload_with(|options| {
            options.config_overrides_by_trust(|_, _| Err(gix::error::not_found("trust policy error").raise()))
        })
        .expect_err("a failing policy stops the open");
    assert!(err.is_not_found(), "the policy error retains its classification");
    Ok(())
}

#[test]
fn on_root_with_decomposed_unicode() -> TestResult {
    let tmp = gix_testtools::tempfile::TempDir::new()?;

    let decomposed = "a\u{308}";

    let root = tmp.path().join(decomposed);
    std::fs::create_dir(&root)?;

    let repo = crate::init_repo_isolated(root, gix::create::Kind::WithWorktree)?.to_thread_local();
    let precompose_unicode = repo
        .config_snapshot()
        .boolean("core.precomposeUnicode")
        .expect("created by init based on fs-capabilities");

    assert!(repo.git_dir().is_dir());
    let work_dir = repo.workdir().expect("non-bare");
    assert!(work_dir.is_dir());

    if precompose_unicode {
        assert!(
            matches!(
                gix::utils::str::precompose_path(repo.git_dir().into()),
                Cow::Borrowed(_),
            ),
            "there is no change, as the path is already precomposed"
        );
        assert!(matches!(
            gix::utils::str::precompose_path(work_dir.into()),
            Cow::Borrowed(_),
        ));
    } else {
        assert!(
            matches!(gix::utils::str::precompose_path(repo.git_dir().into()), Cow::Owned(_),),
            "this has an effect as the path isn't precomposed, a necessity on filesystems that don't fold decomposition"
        );
        assert!(matches!(
            gix::utils::str::precompose_path(work_dir.into()),
            Cow::Owned(_),
        ));
    }
    assert!(
        repo.workdir_path("").expect("non-bare").is_dir(),
        "decomposed or not, we generate a valid path given what Git would store"
    );

    Ok(())
}

#[test]
fn non_bare_reftable() -> TestResult {
    let Some(root) = gix_testtools::scripted_fixture_read_only_with_git_version("make_reftable_repo.sh", |version| {
        version >= (2, 44, 0)
    })?
    else {
        return Ok(());
    };
    let repo = gix::open_opts(root.join("reftable-clone"), gix::open::Options::isolated())?;
    let err = repo.head_id().expect_err("reftable references are not supported");
    assert!(err.is_unsupported(), "the reference backend requires changing strategy");
    insta::assert_debug_snapshot!(err.probable_cause(), "accessing HEAD explains that the reference storage backend is unsupported", @r#"
    Message {
        message: "This reference uses an unsupported storage backend, such as reftable",
        class: Unsupported,
    }
    "#);
    assert!(!repo.is_bare());
    assert_eq!(repo.kind(), gix::repository::Kind::Common);
    assert_ne!(
        repo.workdir(),
        None,
        "Otherwise it can be used, but it's hard to do without refs"
    );
    Ok(())
}

#[test]
fn bare_repo_with_index() -> TestResult {
    let repo = named_subrepo_opts(
        "make_basic_repo.sh",
        "bare-repo-with-index.git",
        gix::open::Options::isolated(),
    )?;
    assert!(
        repo.is_bare(),
        "it's properly classified as it reads the configuration (and has no worktree)"
    );
    assert_eq!(repo.kind(), gix::repository::Kind::Common);
    assert_eq!(repo.workdir(), None);
    Ok(())
}

#[test]
fn git_index_file_overrides_the_index_in_the_git_dir() -> TestResult {
    let repository = gix_testtools::scripted_fixture_writable("make_basic_repo.sh")?;
    let index_file = repository.path().join(".git/temporary-index");
    let repo = gix::open_opts(repository.path(), gix::open::Options::isolated())?;
    assert_eq!(
        repo.index_path(),
        repo.git_dir().join("index"),
        "this repo has no override"
    );
    #[cfg(feature = "index")]
    assert_eq!(
        repo.index()?.entries().len(),
        1,
        "the regular index is distinguishable from the override"
    );

    let mut repo = gix::open_opts(
        repository.path(),
        gix::open::Options::isolated().config_overrides([format!("gitoxide.core.indexFile={}", index_file.display())]),
    )?;
    assert_eq!(repo.index_path(), index_file, "the override was picked up");

    let changed_index_file = repository.path().join(".git/changed-index");
    {
        let mut config = repo.config_snapshot_mut();
        config.set_value(
            &gix::config::tree::gitoxide::Core::INDEX_FILE,
            changed_index_file.to_string_lossy(),
        )?;
    }
    assert_eq!(
        repo.index_path(),
        index_file,
        "the index location is repository state established during opening, like the git-dir and worktree"
    );

    #[cfg(feature = "index")]
    {
        gix::index::File::from_state(gix::index::State::new(repo.object_hash()), index_file).write(
            Default::default(),
            repo.refs.shared_repository_permissions,
            None,
        )?;
        assert!(
            repo.index()?.entries().is_empty(),
            "the configured index is read, and it's initially empty"
        );
    }
    Ok(())
}

#[test]
#[cfg(feature = "index")]
fn index_paths_are_absolute_and_use_the_selected_values_base() -> TestResult {
    use std::io::Write;

    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let repository = gix_testtools::scripted_fixture_writable("make_basic_repo.sh")?;
    let repo = gix::open_opts(repository.path(), gix::open::Options::isolated())?;
    let opening_cwd = repo.current_dir().to_owned();
    let git_dir = repo.git_dir().to_owned();
    assert!(repo.index_path().is_absolute(), "the default index path is absolute");
    assert_eq!(
        repo.index_path(),
        git_dir.join("index"),
        "the default index uses the private Git directory"
    );

    // Quoting is parsed before resolving a configured path, including filenames with spaces.
    writeln!(
        std::fs::OpenOptions::new().append(true).open(git_dir.join("config"))?,
        r#"
[gitoxide "core"]
    indexFile = "disk index"
"#
    )?;
    for (source, options, filename) in [
        ("disk", gix::open::Options::isolated(), "disk index"),
        (
            "API",
            gix::open::Options::isolated().config_overrides(["gitoxide.core.indexFile=api-index"]),
            "api-index",
        ),
        (
            "CLI",
            gix::open::Options::isolated().cli_overrides(["gitoxide.core.indexFile=cli-index"]),
            "cli-index",
        ),
    ] {
        let repo = gix::open_opts(repository.path(), options)?;
        assert!(repo.index_path().is_absolute(), "the {source} index path is absolute");
        assert_eq!(
            repo.index_path(),
            git_dir.join(filename),
            "relative {source} values use the private Git directory, not the opening CWD"
        );
    }
    let absolute_index = opening_cwd.join("absolute index");
    let repo = gix::open_opts(
        repository.path(),
        gix::open::Options::isolated()
            .config_overrides([format!("gitoxide.core.indexFile={}", absolute_index.display())]),
    )?;
    assert_eq!(
        repo.index_path(),
        absolute_index,
        "an absolute configured path is unchanged"
    );

    let _environment = gix_testtools::Env::new().set("GIT_INDEX_FILE", "environment index");
    let mut options = gix::open::Options::isolated()
        .config_overrides(["gitoxide.core.indexFile=api-index"])
        .cli_overrides(["gitoxide.core.indexFile=cli-index"]);
    options.permissions.env.git_prefix = gix_sec::Permission::Allow;
    let repo = gix::open_opts(repository.path(), options)?;
    assert!(
        repo.index_path().is_absolute(),
        "the environment-selected index path is absolute"
    );
    assert_eq!(
        repo.index_path(),
        opening_cwd.join("environment index"),
        "GIT_INDEX_FILE overrides disk, API, and CLI values and uses the opening CWD"
    );
    let _absolute_environment = gix_testtools::Env::new().set("GIT_INDEX_FILE", absolute_index.display().to_string());
    let mut options = gix::open::Options::isolated();
    options.permissions.env.git_prefix = gix_sec::Permission::Allow;
    let repo = gix::open_opts(repository.path(), options)?;
    assert_eq!(
        repo.index_path(),
        absolute_index,
        "an absolute environment path is unchanged"
    );

    drop(_absolute_environment);
    let mut options = gix::open::Options::isolated()
        .config_overrides(["gitoxide.core.indexFile=missing index"])
        .filter_config_section(|metadata| metadata.source != gix::config::Source::EnvOverride);
    options.permissions.env.git_prefix = gix_sec::Permission::Allow;
    let repo = gix::open_opts(repository.path(), options)?;
    let selected_index = git_dir.join("missing index");
    assert_eq!(
        repo.index_path(),
        selected_index,
        "a filtered-out environment override does not change the selected API value's base"
    );
    assert!(
        repo.index_path().is_absolute(),
        "a missing index still has an absolute path"
    );
    assert!(repo.try_index()?.is_none(), "opening permits a missing selected index");
    assert_eq!(
        repo.index_or_empty()?.path(),
        selected_index,
        "an in-memory index retains the absolute selected path"
    );
    Ok(())
}

#[test]
#[cfg(windows)]
fn drive_relative_index_is_rejected_during_opening() -> TestResult {
    let (source, _fixture) = crate::basic_rw_repo()?;
    gix::open_opts(
        source.git_dir(),
        crate::restricted().config_overrides(["gitoxide.core.indexFile=C:custom-index"]),
    )
    .expect_err("opening rejects an unresolved drive-relative index instead of capturing an unstable path");
    Ok(())
}

#[test]
#[cfg(windows)]
fn drive_relative_common_dir_is_rejected_during_opening() -> TestResult {
    let repository = gix_testtools::scripted_fixture_writable("make_basic_repo.sh")?;
    let git_dir = repository.path().join(".git");
    assert!(
        git_dir.is_absolute(),
        "the private Git directory is opened with an absolute path"
    );
    std::fs::write(git_dir.join("commondir"), b"C:other.git\n")?;

    let err = gix::open_opts(git_dir, gix::open::Options::isolated().with_trust(gix_sec::Trust::Full))
        .expect_err("opening rejects an unresolved drive-relative common directory before loading stores");
    assert!(
        err.is_validation(),
        "the common directory is rejected as an invalid path without requiring its config or stores to exist: {err:?}"
    );
    Ok(())
}

#[test]
#[cfg(feature = "index")]
fn git_index_file_missing_yields_no_index() -> TestResult {
    let repository = gix_testtools::scripted_fixture_read_only("make_basic_repo.sh")?;
    let index_file = repository.join(".git/missing");
    let repo = gix::open_opts(
        &repository,
        gix::open::Options::isolated().config_overrides([format!("gitoxide.core.indexFile={}", index_file.display())]),
    )?;

    assert!(
        repo.git_dir().join("index").is_file(),
        "the regular index would be found without the override"
    );
    assert!(repo.try_index()?.is_none(), "a missing override reports no index");
    assert!(
        repo.index_or_empty()?.entries().is_empty(),
        "the usual empty-index semantics apply"
    );
    Ok(())
}

#[test]
fn git_index_file_empty_is_invalid_even_with_lenient_config() -> TestResult {
    assert!(
        gix::config::tree::gitoxide::Core::INDEX_FILE
            .validated_assignment("".into())
            .is_err(),
        "the key itself rejects empty values"
    );
    let repository = gix_testtools::scripted_fixture_read_only("make_basic_repo.sh")?;
    let err = gix::open_opts(
        repository,
        gix::open::Options::isolated().config_overrides(["gitoxide.core.indexFile="]),
    )
    .expect_err("an empty index path must be rejected");

    insta::assert_debug_snapshot!(err, "an empty index path is never ignored, even though configuration is lenient by default", @r#"
    Invalid configuration value, environment_override="GIT_INDEX_FILE", input="", key="gitoxide.core.indexFile"

    Caused by:
        0: index file path must not be empty
    "#);
    Ok(())
}

#[test]
#[cfg(feature = "index")]
fn git_index_file_receives_writes_while_the_git_dir_index_is_locked() -> TestResult {
    let repository = gix_testtools::scripted_fixture_writable("make_basic_repo.sh")?;
    let index_file = repository.path().join(".git/temporary-index");
    let repo = gix::open_opts(
        repository.path(),
        gix::open::Options::isolated().config_overrides([format!("gitoxide.core.indexFile={}", index_file.display())]),
    )?;
    let git_dir_index = repo.git_dir().join("index");
    let git_dir_index_before = std::fs::read(&git_dir_index)?;

    // `git commit <paths>` holds this lock for the duration of the commit, hooks included.
    assert!(!index_file.exists());
    std::fs::write(repo.git_dir().join("index.lock"), [])?;
    let mut index = (**repo.index_or_empty()?).clone();
    index.write(Default::default(), repo.refs.shared_repository_permissions, None)?;

    assert!(index_file.is_file(), "the write lands on the configured index");
    assert_eq!(
        std::fs::read(&git_dir_index)?,
        git_dir_index_before,
        "the regular index is left untouched"
    );
    Ok(())
}

#[test]
fn non_bare_repo_with_git_extension() -> TestResult {
    let repo = named_subrepo_opts("make_basic_repo.sh", "repo.git", gix::open::Options::isolated())?;
    assert_eq!(repo.kind(), gix::repository::Kind::Common);
    assert!(!repo.is_bare());
    assert!(
        repo.workdir()
            .expect("non-bare repository has a worktree")
            .ends_with("repo.git"),
        "the repo.git directory itself is the worktree"
    );
    assert!(
        repo.git_dir().ends_with("repo.git/.git"),
        "the repository metadata is in repo.git/.git"
    );
    Ok(())
}

#[test]
fn non_bare_turned_bare() -> TestResult {
    let repo = named_subrepo_opts(
        "make_worktree_repo.sh",
        "non-bare-turned-bare",
        gix::open::Options::isolated(),
    )?;
    assert!(
        repo.is_bare(),
        "the configuration dictates this, even though it looks like a main worktree"
    );
    assert_eq!(repo.kind(), gix::repository::Kind::Common);
    assert_eq!(repo.workdir(), None);
    Ok(())
}

#[test]
fn worktree_of_bare_repo() -> TestResult {
    let repo = named_subrepo_opts(
        "make_worktree_repo.sh",
        "worktree-of-bare-repo",
        gix::open::Options::isolated().bail_if_untrusted(true),
    )?;
    let main = repo.main_repo()?;
    assert!(
        main.git_dir().ends_with(".git"),
        "the bare main repository looks like a checkout"
    );
    assert_eq!(
        main.workdir(),
        None,
        "the parent of the common directory is not a checkout"
    );
    assert_eq!(
        main.git_dir_trust(),
        gix::sec::Trust::Full,
        "the main Git directory is owned"
    );
    assert_ne!(
        repo.workdir(),
        None,
        "we have opened the repo through a worktree, which is never bare"
    );
    assert!(
        !repo
            .worktree()
            .expect("the worktree is available, it's linked")
            .is_main(),
        "linked worktrees can exist for any repository, even bare"
    );
    assert!(
        repo.is_bare(),
        "this repository is bare per configuration, and the worktree is linked"
    );
    assert_eq!(repo.kind(), gix::repository::Kind::LinkedWorkTree);
    Ok(())
}

#[test]
fn worktree_of_natively_bare_repo() -> TestResult {
    let repo = named_subrepo_opts(
        "make_worktree_repo.sh",
        "worktree-of-natively-bare-repo",
        gix::open::Options::isolated(),
    )?;
    assert_ne!(
        repo.workdir(),
        None,
        "we have opened the repo through a worktree, which is never bare"
    );
    assert!(
        !repo
            .worktree()
            .expect("the worktree is available, it's linked")
            .is_main(),
        "linked worktrees can exist for any repository, even bare"
    );
    assert!(
        repo.is_bare(),
        "the shared config has core.bare=true, which a linked worktree inherits even though it has a workdir"
    );
    assert_eq!(repo.kind(), gix::repository::Kind::LinkedWorkTree);
    Ok(())
}

#[test]
fn worktree_of_bare_repo_with_uppercase_admin_directory() -> TestResult {
    let (fixture, ()) = gix_testtools::scripted_fixture_read_only_with_post("make_worktree_repo.sh", 1, |fixture| {
        if let gix_testtools::FixtureState::Uninitialized(path) = fixture {
            let bare = path.join("natively-bare-repo");
            // Use an intermediate name so the case change works on case-insensitive filesystems too.
            std::fs::rename(bare.join("worktrees"), bare.join("worktrees-tmp"))?;
            std::fs::rename(bare.join("worktrees-tmp"), bare.join("WORKTREES"))?;
            std::fs::write(
                path.join("worktree-of-natively-bare-repo/.git"),
                "gitdir: ../natively-bare-repo/WORKTREES/worktree-of-natively-bare-repo\n",
            )?;
        }
        Ok(())
    })?;
    let checkout = fixture.join("worktree-of-natively-bare-repo");
    let repo = gix::open_opts(&checkout, gix::open::Options::isolated())?;
    assert_eq!(
        repo.workdir(),
        Some(checkout.as_path()),
        "commondir identifies the linked worktree even if the administrative path uses uppercase WORKTREES"
    );
    Ok(())
}

#[test]
fn natively_bare_repo_itself_is_common() -> TestResult {
    let repo = named_subrepo_opts(
        "make_worktree_repo.sh",
        "natively-bare-repo",
        gix::open::Options::isolated(),
    )?;
    assert!(repo.is_bare());
    assert_eq!(repo.workdir(), None, "the bare repository itself has no worktree");
    assert_eq!(
        repo.git_dir(),
        repo.common_dir(),
        "there is no linked-worktree redirection"
    );
    assert_eq!(repo.kind(), gix::repository::Kind::Common);
    Ok(())
}

#[test]
fn non_bare_non_git_repo_without_worktree() -> TestResult {
    let repo = named_subrepo_opts(
        "make_basic_repo.sh",
        "non-bare-without-worktree",
        gix::open::Options::isolated(),
    )?;
    assert!(!repo.is_bare());
    assert_eq!(repo.kind(), gix::repository::Kind::Common);
    assert_eq!(repo.workdir(), None, "it doesn't assume that workdir exists");

    let repo = gix::open_opts(
        repo.git_dir().join("objects").join(".."),
        gix::open::Options::isolated(),
    )?;
    assert!(!repo.is_bare());
    assert_eq!(repo.kind(), gix::repository::Kind::Common);
    assert_eq!(
        repo.workdir(),
        None,
        "it figures this out even if a non-normalized gitdir is used"
    );
    Ok(())
}

#[test]
fn none_bare_repo_without_index() -> TestResult {
    let mut repo = named_subrepo_opts(
        "make_basic_repo.sh",
        "non-bare-repo-without-index",
        gix::open::Options::isolated(),
    )?;
    assert!(!repo.is_bare(), "worktree isn't dependent on an index file");
    assert_eq!(repo.kind(), gix::repository::Kind::Common);
    assert!(repo.worktree().is_some());
    assert_eq!(
        repo.workdir_path(BString::from("this")).map(|p| p.is_file()),
        Some(true)
    );
    #[expect(clippy::needless_borrows_for_generic_args)]
    let actual = repo.workdir_path(&BString::from("this")).map(|p| p.is_file());
    assert_eq!(actual, Some(true));
    assert!(
        repo.workdir_path("this")
            .expect("non-bare")
            .strip_prefix(repo.workdir().expect("non-bare"))
            .is_ok(),
        "this is a minimal path"
    );

    let old = repo.set_workdir(None)?;
    assert_eq!(
        old.as_ref().and_then(|wd| wd.file_name()?.to_str()),
        Some("non-bare-repo-without-index")
    );
    assert!(repo.workdir().is_none(), "the workdir was unset");
    assert!(repo.worktree().is_none(), "the worktree was unset");
    assert!(
        !repo.is_bare(),
        "this is based on `core.bare`, not on the lack of worktree"
    );
    assert_eq!(repo.kind(), gix::repository::Kind::Common);

    assert_eq!(repo.set_workdir(old.clone())?, None, "nothing was set before");
    assert_eq!(repo.workdir(), old.as_deref());

    let worktree = repo.worktree().expect("should be present after setting");
    assert!(worktree.is_main(), "it's still the main worktree");
    Ok(())
}

#[test]
fn non_bare_split_worktree() -> TestResult {
    for (name, worktree_exists) in [
        ("repo-with-worktree-in-config-unborn-no-worktreedir", false),
        ("repo-with-worktree-in-config-unborn", true),
        ("repo-with-worktree-in-config", true),
    ] {
        let repo = named_subrepo_opts("make_worktree_repo.sh", name, gix::open::Options::isolated())?;
        assert!(repo.git_dir().is_dir());
        assert!(
            !repo.is_bare(),
            "core.bare describes the repository layout even when the checkout is unavailable"
        );
        assert_eq!(repo.kind(), gix::repository::Kind::Common);
        assert_eq!(
            repo.workdir().map(std::path::Path::is_dir),
            worktree_exists.then_some(true),
            "{name}: a split Git directory has no inferred checkout if its configured path loses trust"
        );
    }
    Ok(())
}

#[test]
fn non_bare_split_worktree_invalid_worktree_path_boolean() -> TestResult {
    let err = named_subrepo_opts(
        "make_worktree_repo.sh",
        "repo-with-worktree-in-config-unborn-worktreedir-missing-value",
        gix::open::Options::isolated().strict_config(true),
    )
    .expect_err("a bare worktree-path key is invalid in strict mode");
    assert!(err.is_validation(), "in strict mode, we fail just like git does");
    insta::assert_debug_snapshot!(err, "non bare split worktree invalid worktree path boolean", @r#"Invalid configuration value, environment_override="GIT_WORK_TREE", key="core.worktree""#);
    Ok(())
}

#[test]
fn non_bare_split_worktree_invalid_worktree_path_empty() -> TestResult {
    // "repo-with-worktree-in-config-unborn-worktreedir-missing-value",
    let err = named_subrepo_opts(
        "make_worktree_repo.sh",
        "repo-with-worktree-in-config-unborn-empty-worktreedir",
        gix::open::Options::isolated(),
    )
    .unwrap_err();
    insta::assert_debug_snapshot!(err, "DEVIATION: could not read path at core.worktree as empty is always invalid, git tries to use an empty path, even though it's better to reject it", @r#"
    The path at the 'core.worktree' configuration could not be interpolated, input=""

    Caused by:
        0: path is missing
    "#);
    assert!(
        err.is_validation(),
        "DEVIATION: could not read path at core.worktree as empty is always invalid, git tries to use an empty path, even though it's better to reject it"
    );
    let validation = err
        .classify()
        .filter(|classification| classification.class() == gix_error::Class::Validation)
        .find_map(|classification| classification.error().downcast_ref::<gix::error::Message>())
        .expect("the invalid core.worktree path remains classified");
    insta::assert_debug_snapshot!(validation, "non bare split worktree invalid worktree path empty", @r#"
    Message {
        message: "The path at the 'core.worktree' configuration could not be interpolated",
        class: Validation,
        values: {input: Bytes("")},
    }
    "#);
    Ok(())
}

#[test]
fn bare_with_worktree_is_still_bare() -> TestResult {
    let repo = named_subrepo_opts("make_config_repos.sh", "bare-link", gix::open::Options::isolated())?;
    assert!(
        repo.is_bare(),
        "the configuration file states that it's bare and we respect that"
    );
    assert_eq!(repo.kind(), gix::repository::Kind::Common);
    assert_eq!(
        repo.workdir(),
        None,
        "we aren't grabby and don't provide a worktree then"
    );
    assert!(repo.worktree().is_none(), "the same here: don't recognise a worktree");
    Ok(())
}

mod missing_config_file {

    use crate::util::named_subrepo_opts;
    use gix_testtools::TestResult;

    #[test]
    fn bare() -> TestResult {
        let repo = named_subrepo_opts("make_config_repos.sh", "bare-no-config", gix::open::Options::isolated())?;
        assert!(
            repo.is_bare(),
            "without config, we can't really know what the repo is actually but can guess by not having a worktree"
        );
        assert_eq!(repo.kind(), gix::repository::Kind::Common);
        assert_eq!(repo.workdir(), None);
        assert!(repo.worktree().is_none());
        assert_eq!(
            repo.config_snapshot().meta().source,
            gix::config::Source::Local,
            "config always refers to the local one for safety"
        );
        Ok(())
    }

    #[test]
    fn non_bare() -> TestResult {
        let repo = named_subrepo_opts(
            "make_config_repos.sh",
            "worktree-no-config",
            gix::open::Options::isolated(),
        )?;
        assert!(
            !repo.is_bare(),
            "without config, we can't really know what the repo is actually but can guess as there is a worktree"
        );
        assert_eq!(repo.kind(), gix::repository::Kind::Common);
        assert!(repo.workdir().is_some());
        assert!(repo.worktree().is_some());
        assert_eq!(
            repo.config_snapshot().meta().source,
            gix::config::Source::Local,
            "config always refers to the local one for safety"
        );
        Ok(())
    }
}

mod not_a_repository {
    use gix_testtools::TestResult;

    #[test]
    fn shows_proper_error() -> TestResult {
        let mut error_snapshots = Vec::new();
        for name in ["empty-dir", "with-files"] {
            let name = format!("not-a-repo-{name}");
            let repo_path = gix_testtools::scripted_fixture_read_only("make_config_repos.sh")?.join(name);
            let err = gix::open_opts(&repo_path, gix::open::Options::isolated()).unwrap_err();
            error_snapshots.push(gix_testtools::redact_debug_snapshot(
                &(err),
                &[(&(repo_path).to_string_lossy(), "<repository>")],
            ));
            assert!(err.is_not_found());
        }
        insta::assert_debug_snapshot!(error_snapshots, "shows proper error", @r#"
        [
            "<repository>" does not appear to be a git repository
            
            Caused by:
                0: Missing HEAD at ".git/HEAD",
            "<repository>" does not appear to be a git repository
            
            Caused by:
                0: Missing HEAD at ".git/HEAD",
        ]
        "#);
        Ok(())
    }
}

mod relative_worktrees_extension {
    #[test]
    fn requires_v1_and_a_valid_boolean() -> gix_testtools::TestResult {
        for name in [
            "relative-worktrees-false-with-repository-format-v0",
            "relative-worktrees-true-with-repository-format-v0",
            "relative-worktrees-invalid-with-repository-format-v1",
        ] {
            let err = crate::util::named_subrepo_opts("make_config_repos.sh", name, crate::restricted())
                .expect_err("relativeWorktrees is a v1-only boolean extension");
            assert!(err.is_validation(), "the invalid extension is reported: {err:?}");
        }
        Ok(())
    }
}

mod object_format_extension {
    use crate::util::named_subrepo_opts;
    use gix_testtools::TestResult;

    #[test]
    fn repository_extensions_follow_git_format_version() -> TestResult {
        use gix_error::Class;

        let fixtures = gix_testtools::scripted_fixture_read_only("make_config_repos.sh")?;
        for (name, rejection) in [
            ("unknown-extension-unversioned", None),
            ("unknown-extension-0", None),
            ("unknown-extension-1", Some(("futureExtension", Class::Unsupported))),
            ("noop-v1-extension-0", Some(("NoOp-v1", Class::Validation))),
            ("noop-v1-extension-1", None),
            ("extension-subsection", Some(("noop", Class::Unsupported))),
            ("unversioned-format-extensions", None),
        ] {
            let path = fixtures.join(name);
            let git_status = std::fs::read_to_string(path.join("git-object-format.status"))?;
            assert_eq!(
                git_status.trim() == "0",
                rejection.is_none(),
                "Git's behavior for {name}: {}",
                std::fs::read_to_string(path.join("git-object-format.stderr"))?
            );

            let repo = gix::open_opts(&path, gix::open::Options::isolated());
            if let Some((extension, class)) = rejection {
                let err = repo.expect_err("the extension prevents opening the repository");
                assert_eq!(
                    err.classify().next().map(|item| item.class()),
                    Some(class),
                    "the error class for {name}"
                );
                let diagnostic = err.probable_cause().to_string();
                assert!(
                    diagnostic.contains(&format!("extension=\"{extension}\"")),
                    "the error identifies the extension in {name}: {diagnostic}"
                );
                if name == "extension-subsection" {
                    assert!(
                        diagnostic.contains("subsection=\"scope\""),
                        "the error includes the subsection"
                    );
                }
            } else {
                #[cfg(feature = "sha1")]
                {
                    let git_hash = std::fs::read_to_string(path.join("git-object-format.stdout"))?;
                    assert_eq!(
                        repo?.object_hash().to_string(),
                        git_hash.trim(),
                        "the storage hash for {name}"
                    );
                }
                #[cfg(not(feature = "sha1"))]
                assert_eq!(
                    repo.expect_err("the repository still requires SHA-1")
                        .probable_cause()
                        .to_string(),
                    "Cannot handle objects formatted as \"sha1\"",
                    "the storage hash is the only reason {name} cannot be opened"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn rejects_alternate_object_storage() -> TestResult {
        let err = named_subrepo_opts(
            "make_config_repos.sh",
            "alternate-object-storage",
            gix::open::Options::isolated(),
        )
        .expect_err("opening the default object store would ignore the configured location");
        assert!(err.is_unsupported(), "alternate storage paths require backend support");
        assert_eq!(
            err.metadata().find_map(|metadata| metadata.get("extension")),
            Some(&gix_error::MetadataValue::from("objectStorage")),
            "the error identifies the storage extension"
        );
        Ok(())
    }

    #[test]
    fn rejects_object_format_on_v0_repo() -> TestResult {
        let mut error_snapshots = Vec::new();
        // objectFormat is a "v1-only" extension: git refuses to operate on a version-0 repo that
        // sets it, even for sha1 (unlike grandfathered extensions like preciousObjects, which v0
        // still honours). This rejection was introduced in git 2.29.0 (2020). We match it.
        for name in [
            "objectformat-sha256-with-repository-format-v0",
            "objectformat-sha1-with-repository-format-v0",
        ] {
            let err = named_subrepo_opts("make_config_repos.sh", name, gix::open::Options::isolated())
                .expect_err("a v0 repository setting extensions.objectFormat must be rejected");
            error_snapshots.push(gix_testtools::redact_debug_snapshot(&(err), &[]));
            assert!(
                err.is_validation(),
                "objectFormat on a v0 repository must be rejected, got {err:?} for {name}"
            );
        }
        insta::assert_debug_snapshot!(error_snapshots, "rejects object format on v0 repo", @"
        [
            Repository configuration could not be loaded
            
            Caused by:
                0: extensions.objectFormat is a v1-only extension, but the repository format version is 0; set core.repositoryFormatVersion=1 to use it, or remove extensions.objectFormat to fall back to the default Sha1 format (if supported by this build),
            Repository configuration could not be loaded
            
            Caused by:
                0: extensions.objectFormat is a v1-only extension, but the repository format version is 0; set core.repositoryFormatVersion=1 to use it, or remove extensions.objectFormat to fall back to the default Sha1 format (if supported by this build),
        ]
        ");
        Ok(())
    }

    #[test]
    fn rejects_compat_object_format() -> TestResult {
        let err = named_subrepo_opts(
            "make_config_repos.sh",
            "compat-object-format-with-repository-format-v1",
            gix::open::Options::isolated(),
        )
        .expect_err("gix doesn't record the compatibility object IDs Git expects");
        assert!(err.is_unsupported(), "the extension is known, but not implemented");
        assert_eq!(
            err.probable_cause().to_string(),
            "extensions.compatObjectFormat is not supported",
            "the error identifies the unsupported extension"
        );

        let err = named_subrepo_opts(
            "make_config_repos.sh",
            "compat-object-format-with-repository-format-v0",
            gix::open::Options::isolated(),
        )
        .expect_err("compatObjectFormat is a v1-only extension");
        assert!(err.is_validation(), "the contradictory configuration is invalid input");
        assert_eq!(
            err.probable_cause().to_string(),
            "extensions.compatObjectFormat is a v1-only extension, but the repository format version is 0",
            "the error identifies the extension that requires format version 1"
        );
        Ok(())
    }

    #[test]
    fn ignores_compat_object_format_without_repository_format_version() -> TestResult {
        let repo = named_subrepo_opts(
            "make_config_repos.sh",
            "compat-object-format-without-repository-format-version",
            gix::open::Options::isolated(),
        );
        #[cfg(feature = "sha1")]
        assert_eq!(
            repo?.object_hash(),
            gix::hash::Kind::Sha1,
            "the legacy format uses SHA-1"
        );
        #[cfg(not(feature = "sha1"))]
        assert_eq!(
            repo.expect_err("the legacy format requires SHA-1")
                .probable_cause()
                .to_string(),
            "Cannot handle objects formatted as \"sha1\"",
            "the error identifies the unavailable storage hash"
        );
        Ok(())
    }

    #[test]
    fn rejects_future_repository_format_versions() -> TestResult {
        let err = named_subrepo_opts(
            "make_config_repos.sh",
            "repository-format-v2-with-objectformat-sha1",
            gix::open::Options::isolated(),
        )
        .expect_err("future repository format versions must be rejected");
        assert!(
            err.is_unsupported(),
            "future repository format versions must be rejected before interpreting extensions, got {err:?}"
        );
        insta::assert_debug_snapshot!(err.probable_cause(), "rejects future repository format versions", @r#"
        Message {
            message: "Unsupported repository format version; only versions 0 and 1 are supported",
            class: Unsupported,
            values: {input: I64(2), key: String("core.repositoryFormatVersion")},
        }
        "#);
        Ok(())
    }
}

mod open_path_as_is {

    use crate::util::{named_subrepo_opts, repo_opts};
    use gix::error::Message;
    use gix_testtools::TestResult;

    fn open_path_as_is() -> gix::open::Options {
        gix::open::Options::isolated().open_path_as_is(true)
    }

    #[test]
    fn bare_repos_open_normally() -> TestResult {
        assert!(named_subrepo_opts("make_basic_repo.sh", "bare.git", open_path_as_is())?.is_bare());
        Ok(())
    }

    #[test]
    fn worktrees_cannot_be_opened() -> TestResult {
        let err = repo_opts("make_basic_repo.sh", open_path_as_is()).unwrap_err();
        insta::assert_debug_snapshot!(gix_testtools::redact_debug_snapshot(&(err), &[(&(gix_testtools::scripted_fixture_read_only("make_basic_repo.sh")?).to_string_lossy(), "<worktree>")]), "worktrees cannot be opened", @r#"
        "<worktree>" does not appear to be a git repository

        Caused by:
            0: Missing HEAD at ".git/HEAD"
        "#);
        assert!(err.is_not_found());
        assert_eq!(
            err.error().downcast_ref::<Message>().and_then(|error| error.class),
            Some(gix_error::Class::NotFound),
            "the outer not-a-repository classification survives erasure"
        );
        Ok(())
    }

    #[test]
    fn git_dir_within_worktrees_open_normally() -> TestResult {
        assert!(!named_subrepo_opts("make_basic_repo.sh", ".git", open_path_as_is())?.is_bare());
        Ok(())
    }
}

mod submodules {
    use crate::Result;
    use std::path::Path;

    #[test]
    fn by_their_worktree_checkout_and_git_modules_dir() {
        let dir = gix_testtools::scripted_fixture_read_only("make_submodules.sh").unwrap();
        let parent_repo = Path::new("with-submodules");
        let modules = parent_repo.join(".git").join("modules");
        for module in ["m1", "dir/m1"] {
            let submodule_m1_workdir = parent_repo.join(module);
            let submodule_m1_gitdir = modules.join(module);

            for discover_dir in [
                submodule_m1_workdir.clone(),
                submodule_m1_workdir.join("subdir"),
                submodule_m1_gitdir.clone(),
            ] {
                let repo = discover_repo(discover_dir).unwrap();
                assert_eq!(repo.kind(), gix::repository::Kind::Submodule);
                assert_eq!(repo.workdir().expect("non-bare"), dir.join(&submodule_m1_workdir));
                assert_eq!(repo.git_dir(), dir.join(&submodule_m1_gitdir));

                let repo = gix::open_opts(repo.workdir().expect("non-bare"), gix::open::Options::isolated()).unwrap();
                assert_eq!(repo.kind(), gix::repository::Kind::Submodule);
                assert_eq!(repo.workdir().expect("non-bare"), dir.join(&submodule_m1_workdir));
                assert_eq!(repo.git_dir(), dir.join(&submodule_m1_gitdir));
            }
        }
    }

    fn discover_repo(name: impl AsRef<Path>) -> Result<gix::Repository> {
        let dir = gix_testtools::scripted_fixture_read_only("make_submodules.sh")?;
        let repo_dir = dir.join(name);
        Ok(gix::discover_opts(repo_dir, Default::default(), crate::restricted())?)
    }
}

mod object_caches {

    use crate::util::named_subrepo_opts;
    use gix::config::tree::{Core, Key, gitoxide};
    use gix_testtools::TestResult;

    #[test]
    fn default_git_and_custom_caches() -> TestResult {
        let opts = gix::open::Options::isolated();
        let mut repo = named_subrepo_opts("make_config_repos.sh", "object-caches", opts)?;
        assert_eq!(
            repo.objects.has_object_cache(),
            cfg!(feature = "max-performance"),
            "configured object caching requires the performance feature"
        );
        assert_eq!(
            repo.objects.has_pack_cache(),
            cfg!(feature = "max-performance"),
            "configured pack caching requires the performance feature"
        );
        let overrides = [
            Core::DELTA_BASE_CACHE_LIMIT.validated_assignment("128m".into())?,
            gitoxide::Core::DEFAULT_PACK_CACHE_MEMORY_LIMIT.validated_assignment("128m".into())?,
            gitoxide::Objects::CACHE_LIMIT.validated_assignment("128m".into())?,
        ];
        repo.reload_with(|options| {
            options
                .with_enforced_trust(gix::sec::Trust::Reduced)
                .config_overrides(overrides)
        })?;
        for key in [
            "core.deltaBaseCacheLimit",
            "gitoxide.core.defaultPackCacheMemoryLimit",
            "gitoxide.objects.cacheLimit",
        ] {
            assert_eq!(repo.config_snapshot().integer(key), Some(16 * 1024 * 1024), "cap {key}");
        }
        assert_eq!(repo.objects.has_object_cache(), cfg!(feature = "max-performance"));
        assert_eq!(repo.objects.has_pack_cache(), cfg!(feature = "max-performance"));

        repo.reload_with(|options| options.with_enforced_trust(gix::sec::Trust::Full))?;
        assert_eq!(
            repo.config_snapshot().integer("core.deltaBaseCacheLimit"),
            Some(128 * 1024 * 1024),
            "reopening with full trust removes the cap"
        );
        Ok(())
    }

    #[test]
    fn reduced_trust_preserves_small_and_disabled_caches() -> TestResult {
        let fixture = gix_testtools::scripted_fixture_read_only("make_basic_repo.sh")?;
        let options = || gix::open::Options::isolated().with_enforced_trust(gix::sec::Trust::Reduced);
        let repo = options().open(&fixture)?;
        let config = repo.config_snapshot();
        assert_eq!(
            config.integer("core.deltaBaseCacheLimit"),
            None,
            "keep the default pack cache selected"
        );
        assert_eq!(
            config.integer("gitoxide.objects.cacheLimit"),
            None,
            "don't enable an object cache by default"
        );
        assert_eq!(repo.objects.has_pack_cache(), cfg!(feature = "max-performance"));
        assert!(!repo.objects.has_object_cache(), "the object cache defaults to off");

        let repo = options()
            .config_overrides([
                Core::DELTA_BASE_CACHE_LIMIT.validated_assignment("0".into())?,
                gitoxide::Core::DEFAULT_PACK_CACHE_MEMORY_LIMIT.validated_assignment("1m".into())?,
                gitoxide::Objects::CACHE_LIMIT.validated_assignment("2m".into())?,
            ])
            .open(&fixture)?;
        let config = repo.config_snapshot();
        assert_eq!(
            config.integer("core.deltaBaseCacheLimit"),
            Some(0),
            "an explicit zero still disables the pack cache"
        );
        assert_eq!(
            config.integer("gitoxide.core.defaultPackCacheMemoryLimit"),
            Some(1024 * 1024),
            "keep a lower pack cache budget"
        );
        assert_eq!(
            config.integer("gitoxide.objects.cacheLimit"),
            Some(2 * 1024 * 1024),
            "keep a lower object cache budget"
        );
        assert!(
            !repo.objects.has_pack_cache(),
            "the delta cache setting takes precedence over the default pack cache limit"
        );
        Ok(())
    }

    #[test]
    fn disabled() -> TestResult {
        let opts = gix::open::Options::isolated();
        let repo = named_subrepo_opts("make_config_repos.sh", "disabled-object-caches", opts)?;
        assert!(!repo.objects.has_object_cache());
        assert!(!repo.objects.has_pack_cache());
        Ok(())
    }
}

mod object_refresh {
    use std::time::Duration;

    use gix_odb::store::RefreshMode;

    use crate::util::repo_opts;

    #[test]
    fn cloning_preserves_runtime_refresh_overrides() -> gix_testtools::TestResult {
        let mut repo = repo_opts("make_packed_and_loose.sh", gix::open::Options::isolated())?.to_thread_local();
        for mode in [
            RefreshMode::AfterAllIndicesLoaded,
            RefreshMode::Never,
            RefreshMode::AfterDuration(Duration::from_secs(60)),
        ] {
            repo.objects.refresh = mode;
            assert_eq!(
                repo.clone().objects.refresh_mode(),
                mode,
                "cloning preserves the handle's runtime override instead of restoring cached configuration"
            );
        }
        Ok(())
    }

    #[test]
    fn unrelated_config_edits_preserve_runtime_refresh_overrides() -> gix_testtools::TestResult {
        let mut repo = repo_opts("make_packed_and_loose.sh", gix::open::Options::isolated())?.to_thread_local();
        repo.objects.refresh_never();
        {
            let mut config = repo.config_snapshot_mut();
            config.set_raw_value("user.name", "temporary")?;
            let mut committed = config.commit_auto_rollback()?;
            assert_eq!(
                committed
                    .repo
                    .as_deref_mut()
                    .expect("auto-rollback retains its repository")
                    .objects
                    .refresh_mode(),
                RefreshMode::Never,
                "applying an unrelated edit keeps the runtime refresh override"
            );
            committed.rollback()?;
        }
        {
            let mut config = repo.config_snapshot_mut();
            config.set_raw_value("gitoxide.objects.cacheLimit", "1m")?;
            let mut committed = config.commit_auto_rollback()?;
            assert_eq!(
                committed
                    .repo
                    .as_deref_mut()
                    .expect("auto-rollback retains its repository")
                    .objects
                    .refresh_mode(),
                RefreshMode::Never,
                "a cache-limit-only edit keeps the runtime refresh override"
            );
            committed.rollback()?;
        }
        assert_eq!(
            repo.objects.refresh_mode(),
            RefreshMode::Never,
            "rolling back an unchanged refreshAfter value also keeps the runtime override"
        );
        Ok(())
    }

    #[test]
    fn defaults_to_a_configurable_freshness_window() -> crate::Result {
        let mut default = repo_opts("make_packed_and_loose.sh", crate::util::restricted())?.to_thread_local();
        assert_eq!(
            default.objects.refresh_mode(),
            RefreshMode::AfterDuration(Duration::from_secs(1)),
            "gix avoids repeated miss-triggered filesystem scans by default"
        );
        {
            let mut config = default.config_snapshot_mut();
            config.set_raw_value("gitoxide.objects.refreshAfter", "50")?;
            config.commit()?;
        }
        assert_eq!(
            default.objects.refresh_mode(),
            RefreshMode::AfterDuration(Duration::from_millis(50)),
            "committing configuration updates the active object handle"
        );

        let mut configured = repo_opts(
            "make_packed_and_loose.sh",
            gix::open::Options::isolated().config_overrides(["gitoxide.objects.refreshAfter=250"]),
        )?
        .to_thread_local();
        assert_eq!(
            configured.objects.refresh_mode(),
            RefreshMode::AfterDuration(Duration::from_millis(250)),
            "gitoxide.objects.refreshAfter configures the freshness window"
        );
        Ok(())
    }

    #[cfg(feature = "max-performance")]
    #[test]
    fn rejected_refresh_configuration_preserves_object_cache_settings() -> gix_testtools::TestResult {
        let mut repo = repo_opts(
            "make_basic_repo.sh",
            gix::open::Options::isolated()
                .strict_config(true)
                .config_overrides(["gitoxide.objects.cacheLimit=0", "gitoxide.objects.refreshAfter=1000"]),
        )?
        .to_thread_local();
        assert!(!repo.objects.has_object_cache(), "the initial object cache is disabled");
        {
            let mut config = repo.config_snapshot_mut();
            config.set_raw_value("gitoxide.objects.cacheLimit", "1024")?;
            config.set_raw_value("gitoxide.objects.refreshAfter", "invalid")?;
            config
                .commit()
                .expect_err("strict configuration rejects a malformed refresh duration");
        }
        assert_eq!(
            repo.config_snapshot().integer("gitoxide.objects.cacheLimit"),
            Some(0),
            "a rejected snapshot preserves the original configuration"
        );
        assert!(
            !repo.clone().objects.has_object_cache(),
            "cloning after a rejected snapshot also preserves the cached settings"
        );
        {
            let mut config = repo.config_snapshot_mut();
            config.set_raw_value("gitoxide.objects.cacheLimit", "1024")?;
            config.set_raw_value("gitoxide.objects.refreshAfter", "50")?;
            config.commit()?;
        }
        assert!(
            repo.objects.has_object_cache(),
            "retrying the same cache limit with a valid refresh duration enables the live cache"
        );
        assert_eq!(
            repo.objects.refresh_mode(),
            RefreshMode::AfterDuration(Duration::from_millis(50)),
            "the accepted snapshot updates the live refresh policy too"
        );
        Ok(())
    }
}

mod worktree {
    use gix::open;

    #[test]
    fn with_worktree_configs() -> gix_testtools::TestResult {
        let fixture_dir = gix_testtools::scripted_fixture_read_only("make_worktree_repo_with_configs.sh")?;
        let worktree_base = fixture_dir.join("repo/.git/worktrees");

        {
            let base = open(fixture_dir.join("repo"))?;
            let base_config = base.config_snapshot();

            assert_eq!(
                base.workdir(),
                Some(fixture_dir.join("repo").as_path()),
                "the main worktree"
            );
            assert_eq!(base.git_dir(), fixture_dir.join("repo/.git"), "git dir and…");
            assert_eq!(
                base.common_dir(),
                fixture_dir.join("repo/.git"),
                "…common dir are the same"
            );

            assert_eq!(
                base_config.string("worktree.setting").expect("exists"),
                "set in the main worktree"
            );
            assert_eq!(
                base_config.string("shared.setting").expect("exists"),
                "set in the shared config"
            );
            assert_eq!(
                base_config.string("override.setting").expect("exists"),
                "set in the shared config"
            );
        }

        {
            let wt1 = open(fixture_dir.join("wt-1"))?;
            let wt1_config = wt1.config_snapshot();
            assert_eq!(
                wt1.workdir(),
                Some(fixture_dir.join("wt-1").as_path()),
                "a linked worktree in its own location"
            );
            assert_eq!(
                wt1.git_dir(),
                worktree_base.join("wt-1"),
                "whose git-dir is within the common dir"
            );
            assert_eq!(
                wt1.common_dir(),
                worktree_base.join("wt-1/../.."),
                "the common dir is the `git-dir` of the repository with the main worktree"
            );

            assert_eq!(wt1_config.string("worktree.setting").expect("exists"), "set in wt-1");
            assert_eq!(
                wt1_config.string("shared.setting").expect("exists"),
                "set in the shared config"
            );
            assert_eq!(
                wt1_config.string("override.setting").expect("exists"),
                "set in the shared config"
            );
        }

        {
            let wt2 = open(fixture_dir.join("wt-2"))?;
            let wt2_config = wt2.config_snapshot();
            assert_eq!(
                wt2.workdir(),
                Some(fixture_dir.join("wt-2").as_path()),
                "another linked worktree as sibling to wt-1"
            );
            assert_eq!(wt2.git_dir(), worktree_base.join("wt-2"));
            assert_eq!(wt2.common_dir(), worktree_base.join("wt-2/../.."));

            assert_eq!(wt2_config.string("worktree.setting").expect("exists"), "set in wt-2");
            assert_eq!(
                wt2_config.string("shared.setting").expect("exists"),
                "set in the shared config"
            );
            assert_eq!(
                wt2_config.string("override.setting").expect("exists"),
                "override in wt-2"
            );
        }

        Ok(())
    }
}

#[test]
fn configuration_overrides_preserve_cross_section_order() -> TestResult {
    use std::fmt::Write;

    let fixture = gix_testtools::scripted_fixture_read_only("make_config_repos.sh")?;
    let repo_path = fixture.join("bare-repo");
    let overrides = [
        "audit.first.value=one",
        "audit.second.value=two",
        "audit.first.value=three",
    ];
    let mut git = gix_testtools::git_command(&repo_path);
    for value in overrides {
        git.args(["-c", value]);
    }
    let expected = git.args(["config", "--get-regexp", r"^audit\..*\.value$"]).output()?;
    assert!(expected.status.success(), "Git accepts ordered command-line overrides");
    let expected = String::from_utf8(expected.stdout)?;
    for options in [
        crate::restricted().config_overrides(overrides),
        crate::restricted().cli_overrides(overrides),
    ] {
        let repo = gix::open_opts(&repo_path, options)?;
        let mut actual = String::new();
        for section in repo.config_snapshot().plumbing().sections() {
            if section.header().name() != "audit" {
                continue;
            }
            let name = section
                .header()
                .subsection_name()
                .expect("test overrides have a subsection");
            for (key, value) in section.body() {
                writeln!(actual, "audit.{name}.{key} {value}")?;
            }
        }
        assert_eq!(
            actual, expected,
            "API and CLI overrides retain the order supplied, including when a subsection reappears"
        );
    }
    Ok(())
}
