use crate::TestResult;
use gix_config::{file, file::init};

#[test]
fn missing_includes_are_ignored_by_default() -> TestResult {
    let fixture = crate::scripted_fixture_read_only("include-boundaries.sh")?;
    let missing_path = fixture.join("missing.config");
    let missing_path = missing_path
        .to_str()
        .expect("fixture path is UTF-8")
        .replace('\\', "\\\\");
    let input = format!(
        r#"
        [include]
            path = "{missing_path}"
            path = relative-missing.config
            path = ./also-relative-missing.config
            path = %(prefix)/no-install.config
            path = ~/no-user.config
            
        [includeIf "onbranch:no-branch"]
            path = no-branch-provided.config
        [includeIf "gitdir:./no-git-dir"]
            path = no-git-dir.config
    "#
    );

    let mut config: gix_config::File = input.parse()?;

    let mut follow_options = file::includes::Options::follow(Default::default(), Default::default());
    follow_options.err_on_missing_config_path = false;
    config.resolve_includes(init::Options {
        includes: follow_options,
        ..Default::default()
    })?;

    assert!(
        config
            .resolve_includes(init::Options {
                includes: follow_options.strict(),
                ..Default::default()
            })
            .is_err(),
        "strict mode fails if something couldn't be interpolated"
    );
    Ok(())
}

#[test]
fn hostname_conditions_use_the_supplied_hostname() -> TestResult {
    use gix_error::{ErrorExt, Result};
    let fixture = crate::scripted_fixture_read_only("hostname-include.sh")?;
    let matches = |hostname: Option<&(dyn Fn() -> Result<bstr::BString> + Sync)>| -> TestResult<bool> {
        let mut includes = file::includes::Options::follow_without_conditional(Some(&fixture));
        includes.conditional.hostname = hostname;
        let mut config: gix_config::File = r#"
            [includeIf "hostname:build*"]
                path = ~/machine.config
        "#
        .parse()?;
        config.resolve_includes(init::Options {
            includes,
            ..Default::default()
        })?;
        Ok(config.string("test.value").is_some())
    };
    assert!(
        matches(Some(&|| Ok("build.example.org".into())))?,
        "the glob matches a fully qualified name"
    );
    assert!(matches(Some(&|| Ok("build".into())))?, "the glob matches a short name");
    assert!(
        !matches(Some(&|| Ok("Build.example.org".into())))?,
        "matching is case-sensitive"
    );
    assert!(
        !matches(Some(&|| Err(gix_error::message("lookup failed").raise())))?,
        "lookup failure is a non-match"
    );
    assert!(
        !matches(Some(&|| Err(gix_error::unsupported("no hostname support").raise())))?,
        "unsupported lookup is a non-match"
    );
    assert!(!matches(None)?, "a missing provider disables hostname matching");
    Ok(())
}

#[test]
fn hostname_lookup_is_lazy_and_shared_with_nested_includes() -> TestResult {
    use gix_error::ErrorExt;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let fixture = crate::scripted_fixture_read_only("hostname-include.sh")?;
    for available in [true, false] {
        let calls = AtomicUsize::new(0);
        let lookup = || {
            calls.fetch_add(1, Ordering::Relaxed);
            available
                .then(|| "build".into())
                .ok_or_else(|| gix_error::message("lookup failed").raise())
        };
        let mut includes = file::includes::Options::follow_without_conditional(Some(&fixture));
        includes.conditional.hostname = Some(&lookup);
        let options = init::Options {
            includes,
            ..Default::default()
        };
        let mut plain: gix_config::File = "[test]\n".parse()?;
        plain.resolve_includes(options)?;
        assert_eq!(calls.load(Ordering::Relaxed), 0, "unrelated sections need no hostname");

        let mut config: gix_config::File = r#"
            [includeIf "hasconfig:remote.*.url:https://example.org/repo"]
                path = ~/inactive.config
            [includeIf "hostname:other"]
                path = ~/inactive.config
            [include]
                path = ~/shared.config
        "#
        .parse()?;
        config.resolve_includes(options)?;
        assert_eq!(
            calls.load(Ordering::Relaxed),
            1,
            "URL scanning and nested includes share one hostname lookup, including errors"
        );
        let mut expected = vec!["shared", "unconditional"];
        if available {
            expected.push("machine");
        }
        assert_eq!(
            config.raw_values("test.value")?,
            expected,
            "the unconditional include loads once regardless of hostname availability"
        );
    }
    Ok(())
}

#[cfg(any(unix, windows))]
#[test]
fn hostname_conditions_work_without_repository_context() -> TestResult {
    let fixture = crate::scripted_fixture_read_only("hostname-include.sh")?;
    let mut config = gix_config::File::from_path_no_includes(fixture.join("shared.config"), gix_config::Source::User)?;
    config.resolve_includes(init::Options {
        includes: file::includes::Options::follow_without_conditional(Some(&fixture)),
        ..Default::default()
    })?;
    let expected = std::fs::read_to_string(fixture.join("expected"))?;
    assert_eq!(
        config.raw_values("test.value")?,
        expected.lines().map(crate::file::bstring).collect::<Vec<_>>(),
        "only the matching hostname glob loads its machine-specific file"
    );
    Ok(())
}

#[test]
fn observer_reports_active_missing_empty_and_nested_includes() -> crate::Result {
    let dir = gix_testtools::tempfile::tempdir()?;
    let root = dir.path().join("config");
    std::fs::write(
        &root,
        "[include]\npath = missing\npath = empty\npath = nested\n\
         [includeIf \"onbranch:main\"]\npath = active\n\
         [includeIf \"onbranch:other\"]\npath = inactive\n",
    )?;
    std::fs::write(dir.path().join("empty"), "")?;
    std::fs::write(dir.path().join("nested"), "[include]\npath = nested-missing\n")?;
    let branch_name: gix_ref::FullName = "refs/heads/main".try_into()?;
    let mut config = gix_config::File::from_path_no_includes(root, gix_config::Source::Local)?;
    let mut observed = Vec::new();
    config.resolve_includes_with_observer(
        init::Options {
            includes: file::includes::Options::follow(
                Default::default(),
                file::includes::conditional::Context {
                    branch_name: Some(branch_name.as_ref()),
                    ..Default::default()
                },
            ),
            ..Default::default()
        },
        |path| observed.push(path.to_owned()),
    )?;
    assert_eq!(
        observed,
        ["missing", "empty", "nested", "nested-missing", "active"].map(|name| dir.path().join(name)),
        "observation follows actual include resolution, even without parsed sections in the target"
    );
    Ok(())
}

#[test]
fn observer_respects_disabled_resolution_and_missing_interpolation() -> crate::Result {
    let mut config: gix_config::File = "[include]\npath = ~/missing\n".parse()?;
    let mut observed = Vec::new();
    config.resolve_includes_with_observer(Default::default(), |path| observed.push(path.to_owned()))?;
    config.resolve_includes_with_observer(
        init::Options {
            includes: file::includes::Options::follow(Default::default(), Default::default()),
            ..Default::default()
        },
        |path| observed.push(path.to_owned()),
    )?;
    assert!(
        observed.is_empty(),
        "disabled includes and paths which cannot be interpolated produce no filesystem dependency"
    );
    Ok(())
}
