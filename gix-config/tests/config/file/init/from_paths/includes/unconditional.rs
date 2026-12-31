use crate::TestResult;
use std::fs;

use bstr::ByteSlice;
use gix_config::{
    File,
    file::{includes, init},
};
use gix_testtools::tempfile::tempdir;

use crate::file::{
    bstring,
    init::from_paths::{escape_backslashes, into_meta},
};

fn follow_options<'a>() -> init::Options<'a> {
    init::Options {
        includes: includes::Options::follow(Default::default(), Default::default()),
        ..Default::default()
    }
}

fn assert_include_depth(err: gix_error::Error) -> gix_error::Error {
    assert!(
        err.is_validation(),
        "exceeding the include depth is invalid configuration"
    );
    err
}

#[test]
fn multiple() -> TestResult {
    let dir = tempdir()?;

    let a_path = dir.path().join("a");
    fs::write(
        a_path.as_path(),
        "
[core]
  a = false
  sslVerify = true
  d = 41",
    )?;

    let b_path = dir.path().join("b");
    let relative_b_path: std::path::PathBuf = "b".into();
    fs::write(
        b_path.as_path(),
        "
[diff]
  renames = true",
    )?;
    let ignore_path = dir.path().join("ignore");
    fs::write(
        ignore_path.as_path(),
        "
[diff]
  renames = invalid",
    )?;

    let a_path_string = escape_backslashes(a_path.parent().unwrap());
    let non_canonical_path_a = format!("{a_path_string}/./a");
    let non_existing_path = escape_backslashes(dir.path().join("missing"));
    let c_path = dir.path().join("c");
    fs::write(
        c_path.as_path(),
        format!(
            "
[core]
  c = 12
  d = 42
[include]
  path = \"{}\"
  path = {}
  path = {}
[include.ignore]
  path = {}
[http]
  sslVerify = false",
            non_existing_path,
            non_canonical_path_a,
            relative_b_path.as_path().to_str().unwrap(),
            escape_backslashes(&ignore_path)
        ),
    )?;

    let config = File::from_paths_metadata(into_meta(vec![c_path]), follow_options())?.expect("non-empty");

    assert_eq!(config.string_by("core", None, "c"), Some(bstring("12")));
    assert_eq!(config.integer_by("core", None, "d")?, Some(41));
    assert_eq!(config.boolean_by("http", None, "sslVerify")?, Some(false));
    assert_eq!(config.boolean_by("diff", None, "renames")?, Some(true));
    assert_eq!(config.boolean_by("core", None, "a")?, Some(false));

    Ok(())
}

#[test]
fn multiple_paths_in_one_section() -> TestResult {
    let dir = crate::scripted_fixture_read_only("multi-path-includes.sh")?;
    let config = File::from_paths_metadata(into_meta([dir.join("config")]), follow_options())?.expect("non-empty");
    let serialized = config.to_bstring();
    let reloaded = File::try_from(serialized.as_bstr())?;
    for key in ["core.value", "include.path", "include.marker"] {
        let expected = fs::read_to_string(dir.join(key))?;
        let expected: Vec<_> = expected.lines().collect();
        assert_eq!(config.raw_values(key)?, expected, "include order matches Git for {key}");
        assert_eq!(
            reloaded.raw_values(key)?,
            expected,
            "serialization keeps the order for {key}"
        );
    }
    assert_eq!(
        config.raw_value("core.value")?,
        fs::read_to_string(dir.join("expected-winner"))?.trim_end(),
        "the last included value wins"
    );
    assert!(
        serialized.contains_str("path=sub/nested # inline comment from the root\n")
            && serialized.contains_str("\n# standalone comment from the root\n")
            && serialized.contains_str("path=note\n# note\npath=last\n# last\n[core]\nvalue=last\n"),
        "each comment stays with the directive that introduced it: {serialized}"
    );
    assert_eq!(
        config
            .sections_by_name("include")
            .expect("include directives exist")
            .filter(|section| section.meta().level == 0)
            .count(),
        3,
        "comment-only includes do not split a section"
    );
    Ok(())
}

#[test]
fn next_sources_frontmatter_follows_the_entire_include() -> TestResult {
    let dir = crate::scripted_fixture_read_only("multi-path-includes.sh")?;
    let config = File::from_paths_metadata(into_meta([dir.join("first"), dir.join("second")]), follow_options())?
        .expect("both sources exist");
    assert_eq!(
        config.to_string(),
        "[include]
path=child
# child
[include]
path=note
# note
# second source
[core]
value=second
",
        "the next source's comment follows the child's postmatter on a separate line"
    );
    Ok(())
}

#[test]
fn only_existing_files_count_toward_the_depth_limit() -> TestResult {
    let dir = crate::scripted_fixture_read_only("include-boundaries.sh")?;
    let config = File::from_paths_metadata(into_meta([dir.join("at-limit/0")]), follow_options())?
        .expect("the root config exists");
    assert_eq!(
        config.raw_value("core.level")?,
        fs::read_to_string(dir.join("at-limit/expected"))?.trim_end(),
        "the tenth included file is read even if it names a missing file"
    );
    assert_eq!(
        fs::read_to_string(dir.join("over-limit/0.status"))?.trim_end(),
        "128",
        "Git rejects the eleventh include"
    );
    let config = File::from_paths_metadata(into_meta([dir.join("over-limit/0")]), follow_options());
    assert_include_depth(config.expect_err("an existing file beyond the depth limit is an error"));
    Ok(())
}

#[test]
fn malformed_include_paths_are_errors() -> TestResult {
    let dir = crate::scripted_fixture_read_only("include-boundaries.sh")?;
    for name in [
        "implicit",
        "directory-include",
        "directory/empty",
        "directory/quoted-empty",
    ] {
        let status = fs::read_to_string(dir.join(format!("{name}.status")))?;
        let result = File::from_paths_metadata(into_meta([dir.join(name)]), follow_options());
        assert_eq!(result.is_err(), status.trim_end() != "0", "Git and gix agree on {name}");
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn nonregular_include_targets_do_not_imply_a_directory_error() -> TestResult {
    let dir = crate::scripted_fixture_read_only("include-boundaries.sh")?;
    let config = File::from_paths_metadata(into_meta([dir.join("null-include")]), follow_options())?
        .expect("the root config exists");
    assert_eq!(
        config.raw_value("test.marker")?,
        fs::read_to_string(dir.join("null.expected"))?.trim_end(),
        "reading through the /dev/null include agrees with Git"
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn include_io_errors_follow_leniency() -> TestResult {
    let dir = crate::scripted_fixture_read_only("include-boundaries.sh")?;
    if !gix_testtools::fixture_has_symlinks(&dir)? {
        return Ok(());
    }
    let load = |ignore_io_errors| {
        File::from_paths_metadata(
            into_meta([dir.join("io-error")]),
            init::Options {
                ignore_io_errors,
                ..follow_options()
            },
        )
    };
    assert!(load(false).is_err(), "a symlink loop is reported in strict mode");
    let config = load(true)?.expect("the root config exists");
    assert_eq!(
        config.raw_value("test.marker")?,
        "present",
        "lenient mode skips the unreachable include"
    );
    Ok(())
}

#[cfg(windows)]
#[test]
fn rooted_include_uses_the_supplied_drive_without_an_including_file() -> TestResult {
    let included = crate::scripted_fixture_read_only("make_include_case.sh")?.join("included");
    let rooted: std::path::PathBuf = included.components().skip(1).collect();
    let input = format!(
        "
[include]
  path = \"{}\"
",
        escape_backslashes(&rooted)
    );
    let mut config = File::try_from(input.as_bytes().as_bstr())?;
    let mut options = follow_options();
    let err = config
        .resolve_includes(options)
        .expect_err("the current drive is not implicit");
    assert!(err.is_validation());
    let mut config = File::try_from(input.as_bytes().as_bstr())?;
    options.includes.conditional.current_dir = included.parent();
    config.resolve_includes(options)?;
    assert_eq!(
        config.raw_value("test.marker")?,
        "found",
        "a rooted include uses the supplied drive without requiring a source config path"
    );
    Ok(())
}

#[test]
fn eof_continuations_end_before_the_next_include() -> TestResult {
    let dir = crate::scripted_fixture_read_only("include-eof-continuations.sh")?;
    let config = File::from_paths_metadata(into_meta([dir.join("config")]), follow_options())?.expect("non-empty");
    let mut serialized = Vec::new();
    config.write_to(&mut serialized)?;
    let reloaded = File::try_from(serialized.as_bstr())?;

    for entry in fs::read_to_string(dir.join("expected"))?.lines() {
        let (key, value) = entry.split_once(' ').expect("Git lists each key before its value");
        assert_eq!(
            reloaded.raw_value(key)?,
            value,
            "the reloaded value for {key} matches Git's separate parsing of includes"
        );
    }

    let lf_section = config.section("lf", None)?.id();
    serialized.clear();
    config.write_to_filter(&mut serialized, |section| section.id() == lf_section)?;
    assert_eq!(
        serialized,
        fs::read(dir.join("lf"))?,
        "a continuation at the end of the output needs no extra terminator"
    );
    Ok(())
}

#[test]
fn respect_max_depth() -> TestResult {
    let dir = tempdir()?;

    // 0 includes 1 - base level
    // 1 includes 2
    // 2 includes 3
    // 3 includes 4
    // 4 has no includes
    let max_depth = 4u8;
    for (i, next_i) in (0..max_depth).zip(1..=max_depth) {
        let path = dir.path().join(i.to_string());
        let next_path = dir.path().join(next_i.to_string());
        fs::write(
            path.as_path(),
            format!(
                "
        [core]
          i = {i} 
        [include]
          path = {}",
                escape_backslashes(&next_path),
            ),
        )?;
    }

    fs::write(
        dir.path().join(max_depth.to_string()),
        "
        [core]
          i = {}"
            .replace("{}", &max_depth.to_string()),
    )?;

    let config =
        File::from_paths_metadata(into_meta(vec![dir.path().join("0")]), follow_options())?.expect("non-empty");
    assert_eq!(config.integers_by("core", None, "i")?, Some(vec![0, 1, 2, 3, 4]));
    assert_eq!(config.integers("core.i")?, Some(vec![0, 1, 2, 3, 4]));

    fn make_options(max_depth: u8, error_on_max_depth_exceeded: bool) -> init::Options<'static> {
        init::Options {
            includes: includes::Options {
                max_depth,
                err_on_max_depth_exceeded: error_on_max_depth_exceeded,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    // with max_allowed_depth of 1 and 4 levels of includes and error_on_max_depth_exceeded: false, max_allowed_depth is exceeded and the value of level 1 is returned
    // this is equivalent to running git with --no-includes option
    let options = make_options(1, false);
    let config = File::from_paths_metadata(into_meta(vec![dir.path().join("0")]), options)?.expect("non-empty");
    assert_eq!(config.integer_by("core", None, "i")?, Some(1));
    assert_eq!(config.integer("core.i")?, Some(1));

    // with default max_allowed_depth of 10 and 4 levels of includes, last level is read
    let options = init::Options {
        includes: includes::Options::follow(Default::default(), Default::default()),
        ..Default::default()
    };
    let config = File::from_paths_metadata(into_meta(vec![dir.path().join("0")]), options)?.expect("non-empty");
    assert_eq!(config.integer_by("core", None, "i")?, Some(4));

    // with max_allowed_depth of 5, the base and 4 levels of includes, last level is read
    let options = make_options(5, false);
    let config = File::from_paths_metadata(into_meta(vec![dir.path().join("0")]), options)?.expect("non-empty");
    assert_eq!(config.integer_by("core", None, "i")?, Some(4));

    // with max_allowed_depth of 2 and 4 levels of includes, max_allowed_depth is exceeded and error is returned
    let options = make_options(2, true);
    let config = File::from_paths_metadata(into_meta(vec![dir.path().join("0")]), options);
    insta::assert_debug_snapshot!(assert_include_depth(config.expect_err("the configured include depth must be enforced")), "include-depth limits report the configured maximum", @"
    Could not initialize configuration from a path

    Caused by:
        0: Could not resolve configuration includes
        1: The maximum allowed length 2 of the file include chain built by following nested resolve_includes is exceeded
    ");

    // with max_allowed_depth of 2 and 4 levels of includes and error_on_max_depth_exceeded: false , max_allowed_depth is exceeded and the value of level 2 is returned
    let options = make_options(2, false);
    let config = File::from_paths_metadata(into_meta(vec![dir.path().join("0")]), options)?.expect("non-empty");
    assert_eq!(config.integer_by("core", None, "i")?, Some(2));

    // with max_allowed_depth of 0 and 4 levels of includes, max_allowed_depth is exceeded and error is returned
    let options = make_options(0, true);
    let config = File::from_paths_metadata(into_meta(vec![dir.path().join("0")]), options);
    insta::assert_debug_snapshot!(assert_include_depth(config.expect_err("the configured include depth must be enforced")), "include-depth limits report the configured maximum", @"
    Could not initialize configuration from a path

    Caused by:
        0: Could not resolve configuration includes
        1: The maximum allowed length 0 of the file include chain built by following nested resolve_includes is exceeded
    ");
    Ok(())
}

#[test]
fn simple() -> TestResult {
    let dir = tempdir()?;

    let a_path = dir.path().join("a");
    let b_path = dir.path().join("b");

    fs::write(
        a_path.as_path(),
        format!(
            "
[core]
  b = true
[include]
  path = {}
[core]
  b = true
[include]
  path = {}",
            escape_backslashes(&b_path),
            escape_backslashes(&b_path)
        ),
    )?;

    fs::write(
        b_path.as_path(),
        "
[core]
  b = false",
    )?;

    let config = File::from_paths_metadata(into_meta(vec![a_path]), follow_options())?.expect("non-empty");
    assert_eq!(config.boolean_by("core", None, "b")?, Some(false));
    assert_eq!(
        config.raw_values("core.b")?,
        ["true", "false", "true", "false"],
        "both the middle and trailing include preserve lookup order"
    );
    Ok(())
}

#[test]
fn cycle_detection() -> TestResult {
    let dir = tempdir()?;

    let a_path = dir.path().join("a");
    let b_path = dir.path().join("b");

    fs::write(
        a_path.as_path(),
        format!(
            "
[core]
  b = 0
[include]
  path = {}",
            escape_backslashes(&b_path),
        ),
    )?;

    fs::write(
        b_path.as_path(),
        format!(
            "
[core]
  b = 1
[include]
  path = {}",
            escape_backslashes(&a_path),
        ),
    )?;

    let options = init::Options {
        includes: includes::Options {
            max_depth: 4,
            err_on_max_depth_exceeded: true,
            ..Default::default()
        },
        ..Default::default()
    };
    let config = File::from_paths_metadata(into_meta(vec![a_path.clone()]), options);
    insta::assert_debug_snapshot!(assert_include_depth(config.expect_err("the configured include depth must be enforced")), "include-depth limits report the configured maximum", @"
    Could not initialize configuration from a path

    Caused by:
        0: Could not resolve configuration includes
        1: The maximum allowed length 4 of the file include chain built by following nested resolve_includes is exceeded
    ");

    let options = init::Options {
        includes: includes::Options {
            max_depth: 4,
            err_on_max_depth_exceeded: false,
            ..Default::default()
        },
        ..Default::default()
    };
    let config = File::from_paths_metadata(into_meta(vec![a_path]), options)?.expect("non-empty");
    assert_eq!(config.integers_by("core", None, "b")?, Some(vec![0, 1, 0, 1, 0]));
    Ok(())
}

#[test]
fn nested() -> TestResult {
    let dir = tempdir()?;

    let a_path = dir.path().join("a");
    fs::write(
        a_path.as_path(),
        "
[core]
  a = false
  c = 1",
    )?;

    let b_path = dir.path().join("b");
    fs::write(
        b_path.as_path(),
        format!(
            "
[core]
  b = true
[include]
  path = {}",
            escape_backslashes(&a_path)
        ),
    )?;

    let c_path = dir.path().join("c");
    fs::write(
        c_path.as_path(),
        format!(
            "
[core]
  c = 12
[include]
  path = {}",
            escape_backslashes(&b_path)
        ),
    )?;

    let config = File::from_paths_metadata(into_meta(vec![c_path]), follow_options())?.expect("non-empty");

    assert_eq!(config.integer_by("core", None, "c")?, Some(1));
    assert_eq!(config.boolean_by("core", None, "b")?, Some(true));
    assert_eq!(config.boolean_by("core", None, "a")?, Some(false));
    Ok(())
}
