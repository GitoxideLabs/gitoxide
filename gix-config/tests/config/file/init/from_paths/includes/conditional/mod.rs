use crate::{Result, TestResult};
use std::{fs, path::Path, str::FromStr};

use gix_config::{
    File,
    file::{includes, init},
    path,
};
use gix_testtools::tempfile::tempdir;

use crate::file::{bstring, init::from_paths::escape_backslashes};

mod gitdir;
mod hasconfig;
mod onbranch;

#[test]
fn include_and_includeif_correct_inclusion_order_and_delayed_resolve_include() -> TestResult {
    let dir = tempdir()?;
    let config_path = dir.path().join("root.config");
    let first_include_path = dir.path().join("first-incl");
    let second_include_path = dir.path().join("second-incl");
    let include_if_path = dir.path().join("incl-if");
    fs::write(
        first_include_path.as_path(),
        "
; first include beginning
[section]
  value = first-incl-path
# first include end no nl",
    )?;

    fs::write(
        second_include_path.as_path(),
        "; second include beginning
[section]
  value = second-incl-path ; post value comment
# second include end
",
    )?;

    fs::write(
        include_if_path.as_path(),
        "
# includeIf beginning
[section]
  value = incl-if-path
; include if end no nl",
    )?;

    let root_config = format!(
        r#" ; root beginning
# root pre base
[section]
    value = base # base comment
; root post base    
[include]
  path = {}
  path = {} ; paths are multi-values
# root past first include
[section]
  value = base-past-first-include
# root before include-if no-nl
[includeIf "gitdir:root/"]
  path = {}
[section]
  value = base-past-includeIf
[include]
  path = {}
# root past last include
[section]
  value = base-past-second-include 
; root last include"#,
        escape_backslashes(&first_include_path),
        escape_backslashes(&first_include_path),
        escape_backslashes(&include_if_path),
        escape_backslashes(&second_include_path),
    );
    fs::write(config_path.as_path(), &root_config)?;

    let dir = dir.path().join("root/.git");
    fs::create_dir_all(dir.parent().expect("the test Git directory has a parent"))?;
    for delayed_resolve in [false, true] {
        let meta = gix_config::file::Metadata::try_from_path(&config_path, gix_config::Source::Api)?;
        let options = options_with_git_dir(&dir);
        let mut config = if delayed_resolve {
            let mut config = File::from_bytes_owned(&mut root_config.as_bytes().into(), meta, Default::default())?;
            config.resolve_includes(options)?;
            config
        } else {
            File::from_paths_metadata(Some(meta), options)?.expect("non-empty")
        };

        assert_eq!(
            config.strings_by("section", None, "value"),
            Some(vec![
                bstring("base"),
                bstring("first-incl-path"),
                bstring("first-incl-path"),
                bstring("base-past-first-include"),
                bstring("incl-if-path"),
                bstring("base-past-includeIf"),
                bstring("second-incl-path"),
                bstring("base-past-second-include"),
            ]),
            "include order isn't changed also in relation to the root configuration, delayed_resolve = {delayed_resolve}",
        );
        assert_eq!(config.sections().count(), 12, "the first include splits its section");

        let config_string = config.to_string();
        let deserialized = File::from_str(&config_string)?;
        assert_eq!(config, config, "equality comparisons work");
        assert_eq!(
            deserialized.sections().count(),
            config.sections().count(),
            "sections must match to have a chance for equality"
        );
        assert_eq!(config, deserialized, "we can round-trip the information at least");
        assert_eq!(
            deserialized.to_string(),
            config_string,
            "serialization works exactly as before"
        );
        config.append("# appended\n".parse()?)?;
        assert_eq!(
            config.to_string(),
            config_string + "# appended\n",
            "comments follow the last section, not the last include"
        );

        let mut expected = config.raw_values("section.value")?;
        let mut values = config.raw_values_mut("section.value")?;
        assert_eq!(values.get()?, expected, "mutable lookup follows the same file order");
        values.set_string_at(1, "edited include")?;
        expected[1] = bstring("edited include");
        assert_eq!(
            config.raw_values("section.value")?,
            expected,
            "index 1 edits the first included value, not the next value from the root file"
        );
    }
    Ok(())
}

#[test]
fn include_section_and_key_names_ignore_case_but_conditions_do_not() -> TestResult {
    let fixture = crate::scripted_fixture_read_only("make_include_case.sh")?;
    let git_dir = fixture.join(".git");

    for (name, included) in [
        ("include.config", true),
        ("gitdir.config", true),
        ("uppercase-gitdir.config", false),
    ] {
        let mut config = File::from_path_no_includes(fixture.join(name), gix_config::Source::Local)?;
        config.resolve_includes(options_with_git_dir(&git_dir))?;
        assert_eq!(
            config.string("test.marker").is_some(),
            included,
            "{name}: include directives and keys ignore case, but condition prefixes do not"
        );
    }
    Ok(())
}

fn options_with_git_dir(git_dir: &Path) -> init::Options<'_> {
    init::Options {
        includes: includes::Options::follow(
            path::interpolate::Context {
                home_dir: Some(git_dir.parent().unwrap()),
                ..Default::default()
            },
            includes::conditional::Context {
                git_dir: Some(git_dir),
                ..Default::default()
            },
        ),
        ..Default::default()
    }
}

fn git_init(dir: impl AsRef<std::path::Path>, bare: bool) -> Result {
    let dir = dir.as_ref();
    let mut args = vec!["init"];
    if bare {
        args.push("--bare");
    }
    std::fs::create_dir_all(dir)?;
    let output = gix_testtools::git_command(dir).args(args).output()?;

    assert!(output.status.success(), "{output:?}, {}", dir.display());
    Ok(())
}

fn create_symlink(from: impl AsRef<Path>, to: impl AsRef<Path>) {
    std::fs::create_dir_all(from.as_ref().parent().unwrap()).unwrap();
    #[cfg(not(windows))]
    std::os::unix::fs::symlink(to, from).unwrap();
    #[cfg(windows)]
    std::os::windows::fs::symlink_file(to, from).unwrap();
}
