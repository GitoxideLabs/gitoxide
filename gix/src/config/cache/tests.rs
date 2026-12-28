use std::path::Path;

use gix_sec::Permission;
use gix_testtools::{Env, TestResult, tempfile::tempdir};

use super::{Cache, StageOne};
use crate::open::Permissions;

fn cache(directory: &Path, permissions: Permissions) -> TestResult<Cache> {
    let branch_name: gix_ref::FullName = "refs/heads/main".try_into()?;
    let config = StageOne::new(directory, directory, gix_sec::Trust::Full, false, false)?.resolve(
        gix_config::file::includes::conditional::Context {
            git_dir: Some(directory),
            branch_name: Some(branch_name.as_ref()),
            ..Default::default()
        },
        None,
        None,
        None,
        None,
        permissions.env,
        permissions.config,
        false,
        &[],
        &[],
        false,
    )?;
    Ok(Cache::from_resolved(
        config,
        crate::config::section::is_trusted,
        permissions.env,
        permissions.attributes,
        false,
    )?)
}

#[test]
fn configuration_sources_preserve_missing_and_empty_roots() -> TestResult {
    let dir = tempdir()?;
    let config_path = dir.path().join("config");
    for contents in [None, Some("")] {
        if let Some(contents) = contents {
            std::fs::write(&config_path, contents)?;
        }
        let cache = cache(dir.path(), Permissions::isolated())?;
        assert_eq!(
            cache.source_paths,
            std::slice::from_ref(&config_path),
            "roots do not require a parsed section"
        );
    }
    std::fs::write(&config_path, "[extensions]\nworktreeConfig = true\n")?;
    let cache = cache(dir.path(), Permissions::isolated())?;
    assert_eq!(
        cache.source_paths,
        [config_path, dir.path().join("config.worktree")],
        "enabled worktree configuration remains a dependency while missing"
    );
    Ok(())
}

#[test]
fn configuration_sources_obey_permissions_and_include_conditions() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let dir = tempdir()?;
    let system = dir.path().join("system");
    let xdg = dir.path().join("xdg");
    std::fs::create_dir_all(xdg.join("git"))?;
    std::fs::write(xdg.join("git/config"), "")?;
    std::fs::write(
        dir.path().join("config"),
        "[include]\npath = missing\n[includeIf \"onbranch:main\"]\npath = active\n\
         [includeIf \"onbranch:other\"]\npath = inactive\n",
    )?;
    let _env = Env::new()
        .unset("GIT_CONFIG_NOSYSTEM")
        .unset("GIT_CONFIG_GLOBAL")
        .set("GIT_CONFIG_SYSTEM", system.to_str().expect("UTF-8 temporary path"))
        .set("XDG_CONFIG_HOME", xdg.to_str().expect("UTF-8 temporary path"));
    let mut permissions = Permissions::isolated();
    permissions.env.git_prefix = Permission::Allow;
    permissions.env.xdg_config_home = Permission::Allow;
    permissions.config.system = true;
    permissions.config.git = true;
    permissions.config.includes = true;
    let cache = cache(dir.path(), permissions)?;
    let mut expected = [
        dir.path().join("config"),
        system,
        xdg.join("git/config"),
        dir.path().join("missing"),
        dir.path().join("active"),
    ];
    expected.sort();
    assert_eq!(
        cache.source_paths, expected,
        "allowed missing roots and active includes are kept; denied sources and inactive includes are absent"
    );
    let isolated = self::cache(dir.path(), Permissions::isolated())?;
    assert_eq!(
        isolated.source_paths,
        [dir.path().join("config")],
        "disabling include resolution also disables observing include targets"
    );
    Ok(())
}

#[test]
fn hasconfig_matches_remote_urls_across_file_and_environment_sources() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let Some(dir) =
        gix_testtools::scripted_fixture_read_only_with_git_version("make_hasconfig_sources.sh", |version| {
            version >= (2, 36, 0)
        })?
    else {
        return Ok(());
    };
    let included = dir.join("environment-include");
    let local = dir.join("environment-local");
    let matched = dir.join("environment-env");
    let _env = Env::new()
        .set("GIT_CONFIG_COUNT", "4")
        .set("GIT_CONFIG_KEY_0", "include.path")
        .set("GIT_CONFIG_VALUE_0", included.to_str().expect("UTF-8 temporary path"))
        .set("GIT_CONFIG_KEY_1", "includeIf.hasconfig:remote.*.url:local.path")
        .set("GIT_CONFIG_VALUE_1", local.to_str().expect("UTF-8 temporary path"))
        .set("GIT_CONFIG_KEY_2", "includeIf.hasconfig:remote.*.url:env.path")
        .set("GIT_CONFIG_VALUE_2", matched.to_str().expect("UTF-8 temporary path"))
        .set("GIT_CONFIG_KEY_3", "remote.origin.url")
        .set("GIT_CONFIG_VALUE_3", "env");
    let mut permissions = Permissions::isolated();
    permissions.config.env = true;
    permissions.config.includes = true;
    let cache = cache(&dir, permissions)?;
    let baseline = std::fs::read_to_string(dir.join("expected"))?;
    assert_eq!(
        cache.resolved.strings("test.marker").expect("Git followed includes"),
        baseline.lines().collect::<Vec<_>>(),
        "Git evaluates both directions of cross-source matches in configuration order"
    );
    assert_eq!(
        cache.source_paths,
        [dir.join("config"), matched, included, local, dir.join("file-match")],
        "watch every matched file"
    );
    Ok(())
}

#[test]
fn optional_pattern_sources_keep_configured_missing_paths_and_default_selection() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let dir = tempdir()?;
    let xdg = dir.path().join("xdg");
    let _env = Env::new().set("XDG_CONFIG_HOME", xdg.to_str().expect("UTF-8 temporary path"));
    let mut permissions = Permissions::isolated();
    permissions.env.xdg_config_home = Permission::Allow;
    permissions.attributes.git = true;
    let cache = cache(dir.path(), permissions)?;
    assert_eq!(
        cache.excludes_file(None, &mut |_| {})?,
        Some(xdg.join("git/ignore")),
        "unset ignore source uses XDG"
    );
    assert_eq!(
        cache
            .attribute_global_paths(permissions.attributes, None, &mut |_| {})?
            .into_iter()
            .flatten()
            .collect::<Vec<_>>(),
        [xdg.join("git/attributes")],
        "allowed default attribute paths are selected even while absent"
    );
    {
        let _env = Env::new().set("XDG_CONFIG_HOME", "missing/xdg");
        for current_dir in [None, Some(dir.path())] {
            let expected = current_dir.unwrap_or(Path::new("")).join("missing/xdg/git/ignore");
            let mut observed = Vec::new();
            assert_eq!(
                cache.excludes_file(current_dir, &mut |path| observed.push(path.to_owned()))?,
                Some(expected.clone()),
                "relative fallbacks use the supplied directory without requiring the path to exist"
            );
            assert_eq!(
                observed,
                [expected],
                "observers receive the same resolved fallback as consumers"
            );
        }
    }

    std::fs::write(
        dir.path().join("config"),
        "[core]\nexcludesFile = missing-ignore\nattributesFile = missing-attributes\n",
    )?;
    let cache = self::cache(dir.path(), Permissions::isolated())?;
    assert_eq!(
        cache.excludes_file(None, &mut |_| {})?,
        Some("missing-ignore".into()),
        "a configured missing ignore file suppresses the default"
    );
    assert_eq!(
        cache
            .attribute_global_paths(permissions.attributes, None, &mut |_| {})?
            .into_iter()
            .flatten()
            .collect::<Vec<_>>(),
        [std::path::PathBuf::from("missing-attributes")],
        "configured attributes suppress the default without checking existence"
    );
    Ok(())
}

#[test]
fn optional_pattern_sources_preserve_permission_semantics() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let dir = tempdir()?;
    let _env = Env::new().set(
        "XDG_CONFIG_HOME",
        dir.path().join("xdg").to_str().expect("UTF-8 temporary path"),
    );
    let mut permissions = Permissions::isolated();
    permissions.env.xdg_config_home = Permission::Forbid;
    permissions.attributes.git = true;
    let cache = cache(dir.path(), permissions)?;
    assert!(
        cache.excludes_file(None, &mut |_| {}).is_err(),
        "ignore lookup reports forbidden fallback access"
    );
    assert_eq!(
        cache
            .attribute_global_paths(permissions.attributes, None, &mut |_| {})?
            .into_iter()
            .flatten()
            .count(),
        0,
        "attribute lookup tolerates forbidden fallback access"
    );
    Ok(())
}

#[test]
fn optional_pattern_candidates_use_fallback_until_present() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let dir = tempdir()?;
    let _cwd = gix_testtools::set_current_dir(dir.path())?;
    let xdg = dir.path().join("xdg");
    let _env = Env::new().set("XDG_CONFIG_HOME", xdg.to_str().expect("UTF-8 temporary path"));
    std::fs::write(
        dir.path().join("config"),
        "[core]\nexcludesFile = :(optional)missing-ignore\nattributesFile = :(optional)missing-attributes\n",
    )?;
    let mut permissions = Permissions::isolated();
    permissions.env.xdg_config_home = Permission::Allow;
    permissions.attributes.git = true;
    let cache = cache(dir.path(), permissions)?;
    let mut ignores = Vec::new();
    assert_eq!(
        cache.excludes_file(None, &mut |path| ignores.push(path.to_owned()))?,
        Some(xdg.join("git/ignore")),
        "the missing optional ignore file still selects the default"
    );
    assert_eq!(
        ignores,
        ["missing-ignore".into(), xdg.join("git/ignore")],
        "both the missing optional candidate and selected fallback remain observable"
    );

    let mut attributes = Vec::new();
    assert_eq!(
        cache
            .attribute_global_paths(permissions.attributes, None, &mut |path| attributes
                .push(path.to_owned()))?
            .into_iter()
            .flatten()
            .collect::<Vec<_>>(),
        [xdg.join("git/attributes")],
        "the missing optional attribute file still selects the default"
    );
    assert_eq!(
        attributes,
        ["missing-attributes".into(), xdg.join("git/attributes")],
        "attribute assembly and monitoring share selection without losing the missing candidate"
    );

    std::fs::write(dir.path().join("missing-ignore"), "")?;
    std::fs::write(dir.path().join("missing-attributes"), "")?;
    assert_eq!(
        cache.excludes_file(None, &mut |_| {})?,
        Some("missing-ignore".into()),
        "the same selection logic starts using an optional candidate once it exists"
    );
    assert_eq!(
        cache
            .attribute_global_paths(permissions.attributes, None, &mut |_| {})?
            .into_iter()
            .flatten()
            .collect::<Vec<_>>(),
        [std::path::PathBuf::from("missing-attributes")],
        "an existing optional attribute file suppresses the default"
    );
    Ok(())
}
