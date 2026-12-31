use crate::{Result, TestResult};
use std::path::{Path, PathBuf};

use gix_config::file::{includes, init};

#[test]
fn simple() -> TestResult {
    let (config, root) = config_with_includes("basic")?;
    compare_baseline(&config, "user.this", root.join("expected"));
    assert_eq!(config.string("user.that"), None);
    Ok(())
}

#[test]
fn inclusion_order() -> TestResult {
    let (config, root) = config_with_includes("inclusion-order")?;
    for key in ["one", "two", "three", "four", "five"] {
        compare_baseline(&config, format!("user.{key}"), root.join(format!("expected.{key}")));
    }
    Ok(())
}

#[test]
fn globs() -> TestResult {
    let (config, root) = config_with_includes("globs")?;
    for key in ["dss", "dse", "dsm", "ssm"] {
        compare_baseline(&config, format!("user.{key}"), root.join(format!("expected.{key}")));
    }
    assert_eq!(config.string("user.no"), None);
    Ok(())
}

#[test]
fn rejects_remote_urls_in_direct_and_nested_hasconfig_includes() -> TestResult {
    for name in ["forbidden-url-direct", "forbidden-url-nested"] {
        let err = config_with_includes(name).expect_err("remote URLs in a hasconfig branch are rejected");
        assert!(
            format!("{err:?}").contains("Conditional includes cannot define remote URLs"),
            "remote URLs in conditional includes are invalid: {err:?}"
        );
    }

    Ok(())
}

#[test]
fn enforces_include_depth_in_nonmatching_hasconfig_branch() -> TestResult {
    let root = crate::scripted_fixture_read_only("hasconfig.sh")?.join("nonmatching-include-cycle");
    let mut config = gix_config::File::from_path_no_includes(root.join("config"), gix_config::Source::Local)?;
    let result = config.resolve_includes(init::Options {
        includes: includes::Options::follow(Default::default(), Default::default()),
        ..Default::default()
    });
    let git_status = std::fs::read_to_string(root.join("expected.status"))?;
    assert_eq!(
        result.is_err(),
        git_status.trim_end() != "0",
        "Git and gix agree on the cycle behind the nonmatching condition"
    );
    let err = result.expect_err("URL lookahead follows the cycle until the include depth limit");
    assert!(
        err.is_validation() && format!("{err:?}").contains("of the file include chain"),
        "the cycle fails at the include depth limit: {err:?}"
    );
    Ok(())
}

#[test]
fn searches_all_config_sources_and_their_nested_includes() -> TestResult {
    use crate::file::init::from_paths::into_meta;
    let dir = crate::scripted_fixture_read_only("include-remote-urls.sh")?;
    let config = gix_config::File::from_paths_metadata(
        into_meta([dir.join("global"), dir.join("repo/.git/config")]),
        init::Options {
            includes: includes::Options::follow(Default::default(), Default::default()),
            ..Default::default()
        },
    )?
    .expect("configuration files exist");
    let expected = std::fs::read_to_string(dir.join("expected"))?;
    assert_eq!(
        config.raw_values("test.marker")?,
        expected.lines().collect::<Vec<_>>(),
        "both conditions match the later URL and the nameless remote is ignored"
    );
    Ok(())
}

#[test]
fn validates_conditional_includes_during_url_collection() -> TestResult {
    let dir = crate::scripted_fixture_read_only("include-remote-urls.sh")?;
    let git_dir = dir.join("repo/.git");
    for name in ["inactive-hasconfig", "active-gitdir"] {
        let mut config = gix_config::File::from_path_no_includes(dir.join(name), gix_config::Source::Local)?;
        let result = config.resolve_includes(init::Options {
            includes: includes::Options::follow(
                Default::default(),
                includes::conditional::Context {
                    git_dir: Some(&git_dir),
                    ..Default::default()
                },
            ),
            ..Default::default()
        });
        let status = std::fs::read_to_string(dir.join(format!("{name}.status")))?;
        assert_eq!(
            result.is_err(),
            status.trim_end() != "0",
            "Git and gix agree for {name}"
        );
    }
    Ok(())
}

#[test]
fn later_includes_supply_urls_to_root_and_nested_conditions() -> TestResult {
    let (config, root) = config_with_includes("no-cycle")?;
    let expected = std::fs::read_to_string(root.join("expected"))?;
    assert_eq!(
        config.raw_values("user.name")?,
        expected.lines().collect::<Vec<_>>(),
        "later includes provide URLs while matched values retain their original positions"
    );
    Ok(())
}

fn compare_baseline(config: &gix_config::File, key: impl AsRef<str>, expected: impl AsRef<Path>) {
    let expected = expected.as_ref();
    let key = key.as_ref();
    assert_eq!(
        config
            .string(key)
            .unwrap_or_else(|| panic!("key '{key} should be included")),
        std::fs::read_to_string(expected)
            .unwrap_or_else(|err| panic!("Couldn't find \"{}\" for reading: {err}", expected.display()))
            .trim(),
        "baseline with git should match: '{key}' != \"{}\"",
        expected.display()
    );
}

fn config_with_includes(name: &str) -> Result<(gix_config::File, PathBuf)> {
    let root = crate::scripted_fixture_read_only("hasconfig.sh")?.join(name);
    let options = init::Options {
        includes: includes::Options::follow(Default::default(), Default::default()),
        ..Default::default()
    };

    let config = gix_config::File::from_paths_metadata(
        Some(gix_config::file::Metadata::try_from_path(
            root.join("config"),
            gix_config::Source::Local,
        )?),
        options,
    )?
    .expect("non-empty");
    Ok((config, root))
}
