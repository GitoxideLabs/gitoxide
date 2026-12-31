mod util;

use crate::TestResult;
use gix_testtools::Env;
use serial_test::serial;
use util::{Condition, GitEnv, assert_section_value};

use crate::file::init::from_paths::escape_backslashes;

#[test]
fn empty_patterns_match_after_adding_the_implicit_prefix() -> TestResult {
    for condition in ["gitdir:", "gitdir/i:"] {
        assert_section_value(Condition::new(condition), GitEnv::repo_name("worktree")?)?;
    }
    Ok(())
}

#[test]
fn relative_path_with_trailing_slash_matches_like_star_star() -> TestResult {
    assert_section_value(Condition::new("gitdir:worktree/"), GitEnv::repo_name("worktree")?).map_err(Into::into)
}

#[test]
fn relative_path_without_trailing_slash_does_not_match() -> TestResult {
    Ok(assert_section_value(
        Condition::new("gitdir:worktree").expect_original_value(),
        GitEnv::repo_name("worktree")?,
    )?)
}

#[test]
fn relative_path_without_trailing_slash_and_dot_git_suffix_matches() -> TestResult {
    assert_section_value(Condition::new("gitdir:worktree/.git"), GitEnv::repo_name("worktree")?).map_err(Into::into)
}

#[test]
fn tilde_slash_expands_the_current_user_home() -> TestResult {
    let env = GitEnv::repo_name(std::path::Path::new("subdir").join("worktree"))?;
    assert_section_value(Condition::new("gitdir:~/subdir/worktree/"), env).map_err(Into::into)
}

#[test]
fn failed_user_expansion_matches_the_literal_pattern() -> TestResult {
    let temp = gix_testtools::tempfile::tempdir()?;
    let name = format!(
        "~gix-config-{}",
        temp.path()
            .file_name()
            .expect("temporary directory has a name")
            .to_string_lossy()
    );
    let git_dir = temp.path().join(&name);
    super::git_init(&git_dir, true)?;
    std::fs::write(git_dir.join("included.config"), "[section]\nvalue = included\n")?;
    for condition in ["gitdir", "gitdir/i"] {
        std::fs::write(
            git_dir.join("config"),
            format!(
                r#"[core]
bare = true
[includeIf "{condition}:{name}"]
path = included.config
"#
            ),
        )?;
        assert_eq!(
            gix_testtools::git(&git_dir, "config --get section.value")?.trim_end(),
            "included",
            "Git matches the literal directory name when user expansion fails"
        );
        for strict in [false, true] {
            let mut options = super::options_with_git_dir(&git_dir);
            options.includes.interpolate.home_for_user = Some(|_| None);
            options.includes.err_on_interpolation_failure = strict;
            let result = gix_config::File::from_paths_metadata(
                Some(gix_config::file::Metadata::try_from_path(
                    git_dir.join("config"),
                    gix_config::Source::Local,
                )?),
                options,
            );
            if strict {
                assert!(result.is_err(), "strict mode still reports the failed lookup");
            } else {
                let config = result?.expect("the repository config exists");
                assert_eq!(
                    config.string("section.value"),
                    Some(crate::file::bstring("included")),
                    "{condition} preserves the original pattern when the user is unknown"
                );
            }
        }
    }
    Ok(())
}

#[test]
fn tilde_alone_does_not_match_even_if_home_is_git_directory() -> TestResult {
    let env = GitEnv::repo_in_home()?;
    assert_section_value(Condition::new("gitdir:~").expect_original_value(), env).map_err(Into::into)
}

#[test]
fn explicit_star_star_prefix_and_suffix_match_zero_or_more_path_components() -> TestResult {
    assert_section_value(Condition::new("gitdir:**/worktree/**"), GitEnv::repo_name("worktree")?).map_err(Into::into)
}

#[test]
fn double_slash_does_not_match() -> TestResult {
    Ok(assert_section_value(
        Condition::new("gitdir://worktree").expect_original_value(),
        GitEnv::repo_name("worktree")?,
    )?)
}

#[test]
fn absolute_git_dir_with_os_separators_match() -> TestResult {
    Ok(assert_section_value(
        original_value_on_windows(Condition::new("gitdir:$gitdir")),
        GitEnv::repo_name("worktree")?,
    )?)
}

#[test]
fn absolute_worktree_dir_with_os_separators_does_not_match_if_trailing_slash_is_missing() -> TestResult {
    Ok(assert_section_value(
        Condition::new("gitdir:$worktree").expect_original_value(),
        GitEnv::repo_name("worktree")?,
    )?)
}

#[test]
fn absolute_worktree_dir_with_os_separators_matches_with_trailing_glob() -> TestResult {
    Ok(assert_section_value(
        original_value_on_windows(Condition::new(format!(
            "gitdir:$worktree{}**",
            std::path::MAIN_SEPARATOR
        ))),
        GitEnv::repo_name("worktree")?,
    )?)
}

#[test]
fn dot_slash_path_is_replaced_with_directory_containing_the_including_config_file() -> TestResult {
    Ok(assert_section_value(
        Condition::new("gitdir:./").set_user_config_instead_of_repo_config(),
        GitEnv::repo_name("worktree")?,
        // the user configuration is in $HOME, which is parent to $HOME/worktree, and the pattern path ends up being $HOME/**, including worktree/.git
    )?)
}

#[test]
#[serial]
fn dot_slash_from_environment_causes_error() -> TestResult {
    let _isolated_environment = gix_testtools::isolate_git_environment()?;
    let env = GitEnv::repo_name("worktree")?;
    // Only slashes can be used as matches, even on Windows.
    let git_dir = env.git_dir().to_string_lossy().replace('\\', "/");

    {
        let _environment = Env::new()
            .set("GIT_CONFIG_COUNT", "1")
            .set("GIT_CONFIG_KEY_0", format!("includeIf.gitdir:{git_dir}.path"))
            .set("GIT_CONFIG_VALUE_0", "./include.path");

        let res = gix_config::File::from_env(env.to_init_options());
        let err = res.expect_err("resolving the relative include path must fail");
        assert!(
            err.is_not_found(),
            "relative environment includes have no configuration-file base"
        );
        insta::assert_debug_snapshot!(err, "relative environment includes and patterns require a containing configuration file", @"
        Could not resolve includes in environment configuration

        Caused by:
            0: Include paths from environment variables must not be relative as no config file path exists as root
        ");
    }

    let absolute_path = escape_backslashes(env.home_dir().join("include.config"));
    {
        let _environment = Env::new()
            .set("GIT_CONFIG_COUNT", "1")
            .set("GIT_CONFIG_KEY_0", "includeIf.gitdir:./worktree/.path")
            .set("GIT_CONFIG_VALUE_0", &absolute_path);

        let res = gix_config::File::from_env(env.to_init_options());
        let err = res.expect_err("resolving the relative pattern must fail");
        assert!(
            err.is_not_found(),
            "relative environment includes have no configuration-file base"
        );
        insta::assert_debug_snapshot!(err, "relative environment includes and patterns require a containing configuration file", @"
        Could not resolve includes in environment configuration

        Caused by:
            0: Include paths from environment variables must not be relative as no config file path exists as root
        ");
    }

    {
        let _environment = Env::new()
            .set("GIT_CONFIG_COUNT", "1")
            .set("GIT_CONFIG_KEY_0", format!("includeIf.gitdir:{git_dir}.path"))
            .set("GIT_CONFIG_VALUE_0", absolute_path);

        let res = gix_config::File::from_env(env.to_init_options());
        assert!(res.is_ok(), "missing paths are ignored as before");
    }

    Ok(())
}

#[test]
fn dot_dot_slash_prefixes_are_not_special_and_are_not_what_you_want() -> TestResult {
    Ok(assert_section_value(
        Condition::new("gitdir:../")
            .set_user_config_instead_of_repo_config()
            .expect_no_value(),
        GitEnv::repo_name("worktree")?,
    )?)
}

#[test]
fn leading_dots_are_not_special() -> TestResult {
    assert_section_value(Condition::new("gitdir:.hidden/"), GitEnv::repo_name(".hidden")?).map_err(Into::into)
}

#[test]
fn dot_slash_path_with_dot_git_suffix_matches() -> TestResult {
    Ok(assert_section_value(
        Condition::new("gitdir:./worktree/.git").set_user_config_instead_of_repo_config(),
        GitEnv::repo_name("worktree")?,
    )?)
}

#[test]
fn dot_slash_matches_the_literal_real_config_parent() -> TestResult {
    use gix_config::{File, Source};

    let fixture = gix_testtools::scripted_fixture_read_only("gitdir-relative-config.sh")?;
    if !gix_testtools::fixture_has_symlinks(&fixture)? {
        return Ok(());
    }
    for source in ["[d]", "link"] {
        for repo in ["[d]", "d"] {
            let source_dir = fixture.join(source);
            let git_dir = fixture.join(repo).join("repo/.git");
            let mut config = File::from_path_no_includes(source_dir.join("root"), Source::Local)?;
            config.resolve_includes(super::options_with_git_dir(&git_dir))?;
            let expected = std::fs::read_to_string(source_dir.join(format!("expected-{repo}")))?;
            assert_eq!(
                config.string("test.marker"),
                expected.lines().next().map(crate::file::bstring),
                "Git and gix agree for {source}/root and {repo}/repo"
            );
        }
    }
    #[cfg(unix)]
    {
        let mut config = File::from_path_no_includes(fixture.join("link/parent-of-root"), Source::Local)?;
        config.resolve_includes(super::options_with_git_dir(&fixture.join("[d]/repo/.git")))?;
        assert_eq!(
            config.raw_value("test.marker")?,
            std::fs::read_to_string(fixture.join("link/expected-parent-of-root"))?.trim_end(),
            "a parent component at the filesystem root is harmless"
        );
    }
    Ok(())
}

#[test]
fn globbing_and_wildcards() -> TestResult {
    Ok(assert_section_value(
        Condition::new("gitdir:stan?ard/glo*ng/[xwz]ildcards/.git").set_user_config_instead_of_repo_config(),
        GitEnv::repo_name("standard/globbing/wildcards")?,
    )?)
}

#[test]
fn resolves_relative_gitdir_against_the_supplied_current_dir() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only("make_include_case.sh")?;
    let cwd = gix_path::realpath(fixture.join(".git"))?;
    let physical = gix_path::to_unix_separators_on_windows(gix_path::into_bstr(&cwd)?);
    let include = escape_backslashes(fixture.join("included"));
    let mut options = super::options_with_git_dir(std::path::Path::new("../.git"));
    let mut config: gix_config::File = format!(
        r#"
        [includeIf "gitdir:{physical}"]
            path = "{include}"
        [includeIf "gitdir/i:**/.GIT/../.GIT"]
            path = "{include}"
        "#
    )
    .parse()?;
    for invalid_cwd in [None, Some(std::path::Path::new("relative"))] {
        options.includes.conditional.current_dir = invalid_cwd;
        let err = config
            .resolve_includes(options)
            .expect_err("a relative Git directory requires an absolute working directory");
        assert!(
            err.is_validation() && format!("{err:?}").contains("Could not resolve the git directory to its real path"),
            "realpath rejects working-directory context {invalid_cwd:?}: {err:?}"
        );
    }

    options.includes.conditional.current_dir = Some(&cwd);
    config.resolve_includes(options)?;
    assert_eq!(
        config.raw_values("test.marker")?,
        [crate::file::bstring("found"), crate::file::bstring("found")],
        "both the physical path and the fallback spelling use the supplied working directory"
    );
    Ok(())
}

#[test]
fn relative_config_bases_require_an_absolute_current_dir() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only("multi-path-includes.sh")?;
    let git_dir = fixture.join(".git");
    let mut options = super::options_with_git_dir(&git_dir);
    for section in ["include", r#"includeIf "gitdir:./.git""#] {
        let input = format!(
            "
            [{section}]
                path = missing
        "
        );
        for cwd in [None, Some(std::path::Path::new("relative"))] {
            options.includes.conditional.current_dir = cwd;
            let mut config = gix_config::File::from_bytes_no_includes(
                input.as_bytes(),
                gix_config::file::Metadata::api().at("config"),
                options,
            )?;
            let err = config
                .resolve_includes(options)
                .expect_err("no implicit working directory");
            assert!(err.is_validation(), "{section} rejects {cwd:?}: {err:?}");
        }
    }
    Ok(())
}

#[test]
fn dot_slash_requires_existing_config_parents_even_for_a_future_repo() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only("multi-path-includes.sh")?;
    let git_dir = fixture.join("future/.git");
    let mut options = super::options_with_git_dir(&git_dir);
    options.includes.allow_missing_git_dir_parents = true;
    let mut config = gix_config::File::from_bytes_no_includes(
        br#"
        [includeIf "gitdir:./future/.git"]
            path = last
        "#,
        gix_config::file::Metadata::api().at(fixture.join("missing/config")),
        options,
    )?;
    let err = config
        .resolve_includes(options)
        .expect_err("only the config leaf may be missing");
    assert!(err.is_not_found(), "missing config parents are reported: {err:?}");
    Ok(())
}

#[test]
fn dot_slash_resolves_relative_config_paths_against_the_supplied_current_dir() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let fixture = gix_testtools::scripted_fixture_read_only("multi-path-includes.sh")?;
    let cwd = gix_path::realpath(fixture.join("sub"))?;
    let _process_cwd = gix_testtools::set_current_dir(&fixture)?;
    let git_dir = cwd.join(".git");
    let mut options = super::options_with_git_dir(&git_dir);
    options.includes.conditional.current_dir = Some(&cwd);
    let config = gix_config::File::from_paths_metadata([gix_config::file::Metadata::api().at("two")], options)?
        .expect("the input and its nested include use the supplied directory");
    assert_eq!(
        config.raw_value("core.value")?,
        "two",
        "the root is read from the supplied directory"
    );

    // `config` exists only in the process directory, `nested` only in the supplied directory.
    for (config_path, git_dir) in [("config", git_dir.as_path()), ("nested", ".git".as_ref())] {
        let mut options = super::options_with_git_dir(git_dir);
        options.includes.conditional.current_dir = Some(&cwd);
        let mut config = gix_config::File::from_bytes_no_includes(
            br#"
            [includeIf "gitdir:./.git"]
                path = one
            "#,
            gix_config::file::Metadata::api().at(config_path),
            options,
        )?;
        config.resolve_includes(options)?;
        assert_eq!(
            config.raw_value("core.value")?,
            "one",
            "both the pattern and the include path are relative to {config_path} in the supplied directory"
        );
    }
    Ok(())
}

#[test]
fn resolves_gitdir_before_trying_the_supplied_spelling() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only("make_include_case.sh")?;
    let git_dir = fixture.join("missing/child");
    let include = escape_backslashes(fixture.join("included"));
    for (condition, pattern) in [("gitdir", "**/missing/child"), ("gitdir/i", "**/MISSING/CHILD")] {
        let mut config: gix_config::File = format!(
            r#"
            [includeIf "{condition}:{pattern}"]
                path = "{include}"
            "#
        )
        .parse()?;
        let err = config
            .resolve_includes(super::options_with_git_dir(&git_dir))
            .expect_err("cannot match the supplied spelling when strict resolution fails");
        assert!(
            err.is_not_found(),
            "{condition} reports the missing path component: {err:?}"
        );
    }
    Ok(())
}

#[test]
#[cfg(windows)]
fn resolves_gitdir_through_a_missing_detour() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only("make_include_case.sh")?;
    let git_dir = fixture.join("missing/../.GIT");
    let include = escape_backslashes(fixture.join("included"));
    let mut config: gix_config::File = format!(
        r#"
        [includeIf "gitdir:**/.git"]
            path = "{include}"
        [includeIf "gitdir:**/missing/../.GIT"]
            path = "{include}"
        "#
    )
    .parse()?;
    config.resolve_includes(super::options_with_git_dir(&git_dir))?;
    assert_eq!(
        config.raw_values("test.marker")?,
        [crate::file::bstring("found"), crate::file::bstring("found")],
        "Windows recovers the on-disk casing and Git can still match the supplied spelling"
    );
    Ok(())
}

#[test]
fn case_insensitive_matches_any_case() -> TestResult {
    assert_section_value(Condition::new("gitdir/i:WORKTREE/"), GitEnv::repo_name("worktree")?)?;
    Ok(assert_section_value(
        Condition::new("gitdir:WORKTREE/").expect_original_value(),
        GitEnv::repo_name("worktree")?,
    )?)
}

#[test]
fn pattern_with_escaped_backslash() -> TestResult {
    Ok(assert_section_value(
        original_value_on_windows(Condition::new(r"gitdir:\\work\\tree\\/")),
        GitEnv::repo_name("worktree")?,
    )?)
}

#[test]
fn pattern_with_backslash() -> TestResult {
    assert_section_value(Condition::new(r"gitdir:work\tree/"), GitEnv::repo_name("worktree")?).map_err(Into::into)
}

#[test]
fn star_star_in_the_middle() -> TestResult {
    Ok(assert_section_value(
        Condition::new("gitdir:**/dir/**/worktree/**"),
        GitEnv::repo_name("dir/worktree")?,
    )?)
}

#[test]
#[cfg(not(windows))]
fn tilde_expansion_with_symlink() -> TestResult {
    let env = util::git_env_with_symlinked_repo()?;
    assert_section_value(Condition::new("gitdir:~/worktree/"), env).map_err(Into::into)
}

#[test]
#[cfg(not(windows))]
fn dot_path_with_symlink() -> TestResult {
    let env = util::git_env_with_symlinked_repo()?;
    Ok(assert_section_value(
        Condition::new("gitdir:./symlink-worktree/.git").set_user_config_instead_of_repo_config(),
        env,
    )?)
}

#[test]
#[cfg(not(windows))]
fn relative_path_matching_symlink() -> TestResult {
    let env = util::git_env_with_symlinked_repo()?;
    Ok(assert_section_value(
        Condition::new("gitdir:symlink-worktree/").set_user_config_instead_of_repo_config(),
        env,
    )?)
}

#[test]
#[cfg(not(windows))]
fn dot_path_matching_symlink_with_icase() -> TestResult {
    let env = util::git_env_with_symlinked_repo()?;
    Ok(assert_section_value(
        Condition::new("gitdir/i:SYMLINK-WORKTREE/").set_user_config_instead_of_repo_config(),
        env,
    )?)
}

fn original_value_on_windows(c: Condition) -> Condition {
    if cfg!(windows) { c.expect_original_value() } else { c }
}
