use gix_testtools::TestResult;

#[test]
fn version_gate_checks_the_git_used_inside_bash() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    #[cfg(unix)]
    let (_shim, _environment) = {
        use std::os::unix::fs::PermissionsExt;

        // Model Bash finding a different Git by adding the shim only after Bash is launched.
        let shim = tempfile::tempdir()?;
        let bash_bin = shim.path().join("bash-bin");
        std::fs::create_dir(&bash_bin)?;
        for (path, script) in [
            (
                shim.path().join("bash"),
                r#"#!/bin/sh
PATH="${0%/*}/bash-bin:${PATH#*:}" exec bash "$@"
"#,
            ),
            (
                bash_bin.join("git"),
                "#!/bin/sh\nprintf '%s\\n' 'git version 1.2.3.test'\n",
            ),
        ] {
            std::fs::write(&path, script)?;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
        }
        let path = std::env::var_os("PATH").ok_or("the test uses PATH to find Bash")?;
        let path = std::env::join_paths(std::iter::once(shim.path().to_owned()).chain(std::env::split_paths(&path)))?
            .into_string()
            .map_err(|_| "the test PATH must be UTF-8")?;
        (shim, gix_testtools::Env::new().set("PATH", path))
    };
    let (major, minor, patch) = *gix_testtools::GIT_BASH_VERSION;
    #[cfg(unix)]
    assert_ne!(
        (major, minor, patch),
        *gix_testtools::GIT_VERSION,
        "the regression must distinguish Bash's Git from the direct Git command"
    );
    let mut checked_version = None;
    let fixture = gix_testtools::scripted_fixture_read_only_with_args_with_git_version(
        "make_git_version.sh",
        [format!("{major}.{minor}.{patch}")],
        |version| {
            checked_version = Some(version);
            true
        },
    )?
    .expect("compatible Git allows fixture generation");
    let (major, minor, patch) = checked_version.expect("the version gate is evaluated");
    assert_eq!(
        (major, minor, patch),
        *gix_testtools::GIT_BASH_VERSION,
        "fixture gates expose the Git version resolved by Bash"
    );
    let actual = std::fs::read_to_string(fixture.join("git-version"))?;
    let suffix = actual
        .strip_prefix(&format!("git version {major}.{minor}.{patch}"))
        .expect("the script uses the Git version inspected by the gate");
    assert!(
        suffix.starts_with(['.', ' ', '\n', '\r']),
        "vendor suffixes and line endings follow the complete patch version"
    );
    Ok(())
}

#[test]
fn incompatible_read_only_fixtures_without_an_archive_are_unavailable() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    assert!(
        gix_testtools::scripted_fixture_read_only_with_args_with_git_version(
            "make_git_version.sh",
            ["incompatible-without-archive"],
            |_| false,
        )?
        .is_none(),
        "incompatible Git never runs the fixture script when its archive is missing"
    );
    Ok(())
}
