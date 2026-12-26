use crate::TestResult;
use std::fs;

use gix_config::{
    File,
    file::{includes, init},
};
use gix_testtools::tempfile::tempdir;
use serial_test::serial;

use crate::file::init::from_paths::escape_backslashes;

#[test]
#[serial]
fn empty_without_relevant_environment() -> TestResult {
    let _environment = gix_testtools::isolate_git_environment()?.unset("GIT_CONFIG_COUNT");
    let config = File::from_env(Default::default())?;
    assert!(config.is_none());
    Ok(())
}

#[test]
#[serial]
fn ignore_pairs_with_zero_or_empty_count() -> TestResult {
    let _environment = gix_testtools::isolate_git_environment()?
        .set("GIT_CONFIG_KEY_0", "core.key")
        .set("GIT_CONFIG_VALUE_0", "value");
    for count in ["0", ""] {
        let _count = gix_testtools::Env::new().set("GIT_CONFIG_COUNT", count);
        let config = File::from_env(Default::default())?;
        assert!(config.is_none(), "count {count:?} ignores environment pairs");
    }
    Ok(())
}

#[test]
#[serial]
fn parse_error_with_invalid_count() -> TestResult {
    let _environment = gix_testtools::isolate_git_environment()?.set("GIT_CONFIG_COUNT", "invalid");
    let err = File::from_env(Default::default()).expect_err("the configuration count is not an integer");
    assert!(err.is_validation(), "invalid counts are validation errors");
    insta::assert_debug_snapshot!(err, "parse error with invalid count", @r#"
    GIT_CONFIG_COUNT was not a positive integer, input="invalid"

    Caused by:
        0: invalid digit found in string
    "#);
    Ok(())
}

#[test]
#[serial]
fn single_key_value_pair() -> TestResult {
    let _environment = gix_testtools::isolate_git_environment()?
        .set("GIT_CONFIG_COUNT", "1")
        .set("GIT_CONFIG_KEY_0", "core.key")
        .set("GIT_CONFIG_VALUE_0", "value");

    let config = File::from_env(Default::default())?.unwrap();
    assert_eq!(config.raw_value("core.key")?, "value");
    assert_eq!(
        config.section_by_key("core")?.meta(),
        &gix_config::file::Metadata::from(gix_config::Source::Env),
        "source if configured correctly"
    );
    assert_eq!(config.num_values(), 1);
    Ok(())
}

#[test]
#[serial]
fn multiple_key_value_pairs() -> TestResult {
    let _environment = gix_testtools::isolate_git_environment()?
        .set("GIT_CONFIG_COUNT", "3")
        .set("GIT_CONFIG_KEY_0", "core.a")
        .set("GIT_CONFIG_VALUE_0", "a")
        .set("GIT_CONFIG_KEY_1", "core.b")
        .set("GIT_CONFIG_VALUE_1", "b")
        .set("GIT_CONFIG_KEY_2", "core.c")
        .set("GIT_CONFIG_VALUE_2", "c");

    let config = File::from_env(Default::default()).unwrap().unwrap();

    assert_eq!(config.raw_value("core.a").unwrap(), "a");
    assert_eq!(config.raw_value("core.b").unwrap(), "b");
    assert_eq!(config.raw_value("core.c").unwrap(), "c");
    assert_eq!(config.num_values(), 3);
    Ok(())
}

#[test]
#[serial]
fn error_on_relative_paths_in_include_paths() -> TestResult {
    let _environment = gix_testtools::isolate_git_environment()?
        .set("GIT_CONFIG_COUNT", "1")
        .set("GIT_CONFIG_KEY_0", "include.path")
        .set("GIT_CONFIG_VALUE_0", "some_git_config");

    let res = File::from_env(init::Options {
        includes: includes::Options {
            max_depth: 1,
            ..Default::default()
        }
        .strict(),
        ..Default::default()
    });
    let err = res.expect_err("relative includes without a configuration path must fail");
    insta::assert_debug_snapshot!(err.classify()
            .find(|classification| classification.class() == gix_error::Class::NotFound)
            .expect("the missing configuration path is retained")
            .error(), "error on relative paths in include paths", @r#"
    Message {
        message: "Include paths from environment variables must not be relative as no config file path exists as root",
        class: NotFound,
    }
    "#);
    Ok(())
}

#[test]
#[serial]
fn follow_include_paths() -> TestResult {
    let _environment = gix_testtools::isolate_git_environment()?;
    let dir = tempdir().unwrap();
    let a_path = dir.path().join("a");
    fs::write(&a_path, "[core]\nkey = changed").unwrap();
    let b_path = dir.path().join("b");
    fs::write(&b_path, "[core]\nkey = invalid").unwrap();

    let _environment = _environment
        .set("GIT_CONFIG_COUNT", "4")
        .set("GIT_CONFIG_KEY_0", "core.key")
        .set("GIT_CONFIG_VALUE_0", "value")
        .set("GIT_CONFIG_KEY_1", "INCLUDE.PATH")
        .set("GIT_CONFIG_VALUE_1", escape_backslashes(a_path))
        .set("GIT_CONFIG_KEY_2", "other.path")
        .set("GIT_CONFIG_VALUE_2", escape_backslashes(&b_path))
        .set("GIT_CONFIG_KEY_3", "include.origin.path")
        .set("GIT_CONFIG_VALUE_3", escape_backslashes(b_path));

    let config = File::from_env(init::Options {
        includes: includes::Options {
            max_depth: 1,
            ..Default::default()
        },
        ..Default::default()
    })
    .unwrap()
    .unwrap();

    assert_eq!(config.raw_value("core.key").unwrap(), "changed");
    assert_eq!(config.num_values(), 5);
    Ok(())
}

#[test]
#[serial]
fn includes_follow_environment_counter_order() -> TestResult {
    let fixture = crate::scripted_fixture_read_only("include-remote-urls.sh")?;
    let included = fixture.join("selected");
    let _environment = gix_testtools::isolate_git_environment()?
        .set("GIT_CONFIG_COUNT", "3")
        .set("GIT_CONFIG_KEY_0", "include.path")
        .set("GIT_CONFIG_VALUE_0", included.to_string_lossy())
        .set("GIT_CONFIG_KEY_1", "test.marker")
        .set("GIT_CONFIG_VALUE_1", "from-environment")
        .set("GIT_CONFIG_KEY_2", "INCLUDE.PATH")
        .set("GIT_CONFIG_VALUE_2", included.to_string_lossy());
    let config = File::from_env(init::Options {
        includes: includes::Options::follow(Default::default(), Default::default()),
        ..Default::default()
    })?
    .expect("configuration was supplied through the environment");
    let expected = fs::read_to_string(fixture.join("expected-env"))?;
    assert_eq!(
        config.raw_values("test.marker")?,
        expected.lines().collect::<Vec<_>>(),
        "the later include takes effect after the intervening environment setting"
    );
    Ok(())
}
