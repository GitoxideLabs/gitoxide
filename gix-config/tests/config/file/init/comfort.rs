use crate::TestResult;
use gix_config::source;

use serial_test::serial;

#[test]
#[serial]
fn from_globals() -> TestResult {
    let _environment = gix_testtools::isolate_git_environment()?;
    let worktree_dir = crate::scripted_fixture_read_only("make_config_repo.sh")?;
    let _environment = _environment.set(
        "GIT_CONFIG_GLOBAL",
        worktree_dir.join(".gitconfig").display().to_string(),
    );
    let config = gix_config::File::from_globals()?;
    assert!(!config.is_void(), "the fixture supplies global configuration");
    assert!(config.sections().all(|section| {
        let kind = section.meta().source.kind();
        kind != source::Kind::Repository && kind != source::Kind::Override
    }));
    Ok(())
}

#[test]
fn relative_global_config_resolves_includes_from_its_own_directory() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let fixture = crate::scripted_fixture_read_only("make_config_repo.sh")?;
    let git_dir = fixture.join(".git");
    let _cwd = gix_testtools::set_current_dir(&git_dir)?;
    let _environment = gix_testtools::isolate_git_environment()?.set("GIT_CONFIG_GLOBAL", "../system.config");
    for config in [
        gix_config::File::from_globals()?,
        gix_config::File::from_git_dir(git_dir, None)?,
    ] {
        assert_eq!(
            config.raw_value("a.system-override")?,
            "from-b.config",
            "the include is relative to the global file, not the working directory"
        );
    }
    Ok(())
}

#[cfg(any(unix, windows))]
#[test]
#[serial]
fn global_hostname_includes_are_resolved_once() -> TestResult {
    let environment = gix_testtools::isolate_git_environment()?;
    let fixture = crate::scripted_fixture_read_only("hostname-include.sh")?;
    let git_dir = crate::scripted_fixture_read_only("make_config_repo.sh")?.join(".git");
    let _environment = environment
        .set("HOME", fixture.display().to_string())
        .set("USERPROFILE", fixture.display().to_string())
        .set("GIT_CONFIG_GLOBAL", fixture.join("shared.config").display().to_string());
    let expected = std::fs::read_to_string(fixture.join("expected"))?;
    let expected = expected.lines().map(crate::file::bstring).collect::<Vec<_>>();
    assert_eq!(
        gix_config::File::from_globals()?.raw_values("test.value")?,
        expected,
        "standalone globals resolve hostname includes"
    );
    assert_eq!(
        gix_config::File::from_git_dir(git_dir, None)?.raw_values("test.value")?,
        expected,
        "repository context must not duplicate global includes"
    );
    Ok(())
}

#[test]
#[serial]
fn from_environment_overrides() -> TestResult {
    let _environment = gix_testtools::isolate_git_environment()?.set("GIT_CONFIG_COUNT", "0");
    let config = gix_config::File::from_environment_overrides()?;
    assert!(config.is_void());
    Ok(())
}

#[test]
#[serial]
fn from_git_dir() -> TestResult {
    let _environment = gix_testtools::isolate_git_environment()?;
    let worktree_dir = crate::scripted_fixture_read_only("make_config_repo.sh")?;
    let git_dir = worktree_dir.join(".git");
    let _environment = _environment
        .set(
            "GIT_CONFIG_SYSTEM",
            worktree_dir.join("system.config").display().to_string(),
        )
        .set("HOME", worktree_dir.display().to_string())
        .set("USERPROFILE", worktree_dir.display().to_string())
        .unset("GIT_CONFIG_GLOBAL")
        .unset("GIT_CONFIG_NOSYSTEM")
        .unset("XDG_CONFIG_HOME")
        .set("GIT_CONFIG_COUNT", "1")
        .set("GIT_CONFIG_KEY_0", "include.path")
        .set(
            "GIT_CONFIG_VALUE_0",
            worktree_dir.join("c.config").display().to_string(),
        );

    let config = gix_config::File::from_git_dir(git_dir, None)?;
    assert_eq!(
        config.string_by("a", None, "local").expect("present"),
        "value",
        "a value from the local repo configuration"
    );
    assert_eq!(config.string("a.local").expect("present"), "value");
    assert_eq!(
        config.string_by("a", None, "local-include").expect("present"),
        "from-a.config",
        "an override from a local repo include"
    );
    assert_eq!(
        config.string_by("a", None, "system").expect("present"),
        "from-system.config",
        "system configuration can be overridden with GIT_CONFIG_SYSTEM"
    );
    assert_eq!(
        config.string_by("a", None, "system-override").expect("present"),
        "from-b.config",
        "globals resolve their includes"
    );
    assert_eq!(
        config.string_by("a", None, "user").expect("present"),
        "from-user.config",
        "per-user configuration"
    );
    assert_eq!(
        config.string_by("env", None, "override").expect("present"),
        "from-c.config",
        "environment includes are resolved"
    );

    assert_eq!(
        config.string_by("a", None, "git").expect("present"),
        "git-application",
        "we load the XDG directories, based on the HOME fallback"
    );
    Ok(())
}

#[test]
#[serial]
fn from_git_dir_matches_global_conditions_against_local_urls() -> TestResult {
    let fixture = crate::scripted_fixture_read_only("include-remote-urls.sh")?;
    let environment =
        gix_testtools::isolate_git_environment()?.set("GIT_CONFIG_GLOBAL", fixture.join("global").to_string_lossy());
    let config = gix_config::File::from_git_dir(fixture.join("repo/.git"), None)?;
    let expected = std::fs::read_to_string(fixture.join("expected"))?;
    assert_eq!(
        config.raw_values("test.marker")?,
        expected.lines().collect::<Vec<_>>(),
        "global conditions see URLs from local includes"
    );
    let _environment = environment.set("GIT_CONFIG_GLOBAL", "global");
    let cwd = gix_path::realpath(&fixture)?;
    let relative = gix_config::File::from_git_dir("repo/.git".into(), Some(&cwd))?;
    assert_eq!(
        relative.raw_values("test.marker")?,
        config.raw_values("test.marker")?,
        "relative global and repository inputs share the supplied working directory"
    );
    Ok(())
}

#[test]
#[serial]
fn from_git_dir_with_worktree_extension() -> TestResult {
    let _environment = gix_testtools::isolate_git_environment()?;
    let fixture = crate::scripted_fixture_read_only("config_with_worktree_extension.sh")?;
    let cwd = gix_path::realpath(&fixture)?;
    let git_dir = std::path::PathBuf::from("main-worktree/.git");
    let err = gix_config::File::from_git_dir(git_dir.clone(), None)
        .expect_err("a relative Git directory cannot be read without an explicit working directory");
    assert!(err.is_validation(), "missing working-directory context: {err:?}");

    let config = gix_config::File::from_git_dir(git_dir, Some(&cwd))?;

    assert_eq!(
        config
            .string_by("extensions", None, "worktreeConfig")
            .expect("extension present"),
        "true"
    );
    assert_eq!(
        config.string_by("worktree", None, "override").expect("section present"),
        "set in the main worktree"
    );

    Ok(())
}
