use super::*;

#[test]
fn parse_version() -> TestResult {
    assert_eq!(git_version_from_bytes(b"git version 2.37.2")?, (2, 37, 2));
    assert_eq!(
        git_version_from_bytes(b"git version 2.32.1 (Apple Git-133)")?,
        (2, 32, 1)
    );
    assert_eq!(
        git_version_from_bytes(b"git version 2.50.1.windows.1\r\n")?,
        (2, 50, 1),
        "Git for Windows suffixes do not affect the version gate"
    );
    Ok(())
}

#[test]
fn parse_version_development() -> TestResult {
    for version in [
        b"git version 2.56.GIT\n".as_slice(),
        b"git version 2.56.GIT\r\n".as_slice(),
        b"git version 2.56.GIT.12.gabcdef".as_slice(),
    ] {
        let parsed = git_version_from_bytes(version)?;
        assert_eq!(parsed, (2, 56, 0), "development builds use patch level zero");
    }
    for version in [
        b"git version 2.56.0.rc1".as_slice(),
        b"git version 2.56.0.12.gabcdef".as_slice(),
    ] {
        assert_eq!(
            git_version_from_bytes(version)?,
            (2, 56, 0),
            "numeric release-candidate and commit suffixes retain their version"
        );
    }
    assert!(
        git_version_from_bytes(b"git version 2.56.invalid").is_err(),
        "unknown patch spellings remain errors"
    );
    Ok(())
}

#[test]
fn parse_version_with_trailing_newline() -> TestResult {
    assert_eq!(git_version_from_bytes(b"git version 2.37.2\n")?, (2, 37, 2));
    Ok(())
}

const SCOPE_ENV_VALUE: &str = "gitconfig";

fn populate_ad_hoc_config_files(dir: &Path) {
    const CONFIG_DATA: &[u8] = b"[foo]\n\tbar = baz\n";

    let paths: &[PathBuf] = if cfg!(windows) {
        let unc_literal_nul = dir.canonicalize().expect("directory exists").join("nul");
        &[dir.join(SCOPE_ENV_VALUE), dir.join("-"), unc_literal_nul]
    } else {
        &[dir.join(SCOPE_ENV_VALUE), dir.join("-"), dir.join(":")]
    };
    // Create the files.
    for path in paths {
        std::fs::write(path, CONFIG_DATA).expect("can write contents");
    }
    // Verify the files. This is mostly to show we really made a `\\?\...\nul` on Windows.
    for path in paths {
        let buf = std::fs::read(path).expect("the file really exists");
        assert_eq!(buf, CONFIG_DATA, "{path:?} should be a config file");
    }
}

#[test]
fn configure_command_clears_external_config() -> TestResult {
    let temp = tempfile::TempDir::new()?;
    populate_ad_hoc_config_files(temp.path());

    for (count, parameters) in [
        ("1", "'foo.bar=inherited'"),
        ("invalid ambient count", "invalid ambient parameters"),
    ] {
        let mut cmd = std::process::Command::new(gix_path::env::exe_invocation());
        cmd.env("GIT_CONFIG_SYSTEM", SCOPE_ENV_VALUE);
        cmd.env("GIT_CONFIG_GLOBAL", SCOPE_ENV_VALUE);
        cmd.env("GIT_CONFIG", SCOPE_ENV_VALUE);
        cmd.env("GIT_CONFIG_PARAMETERS", parameters);
        cmd.env("GIT_CONFIG_COUNT", count);
        cmd.env("GIT_CONFIG_KEY_0", "foo.bar");
        cmd.env("GIT_CONFIG_VALUE_0", "inherited");
        configure_command(
            &mut cmd,
            gix_hash::Kind::default(),
            ["config", "-l", "--show-origin"],
            temp.path(),
        );

        let output = cmd.output()?;
        let lines: Vec<_> = output
            .stdout
            .to_str()?
            .lines()
            .filter(|line| !line.starts_with("command line:\t"))
            .collect();
        let status = output.status.code().expect("terminated normally");
        assert_eq!(lines, Vec::<&str>::new(), "should be no config variables from files");
        assert_eq!(status, 0, "reading the config should succeed");
        assert!(
            !output.stdout.as_bstr().contains_str("foo.bar"),
            "inherited command-scope configuration must also be discarded"
        );
    }
    Ok(())
}

#[test]
fn configure_command_limits_repository_discovery_to_the_fixture() -> TestResult {
    let parent = tempfile::tempdir()?;
    git(parent.path(), "init")?;
    git(parent.path(), "config fixture.scope parent")?;
    let fixture = parent.path().join("fixture");
    let nested = fixture.join("nested");
    std::fs::create_dir_all(&nested)?;

    let mut cmd = git_command(&fixture);
    let result = configure_command(&mut cmd, object_hash(), ["config", "--get", "fixture.scope"], &fixture).output()?;
    assert_eq!(result.status.code(), Some(1), "Git must skip the parent config");

    git(&fixture, "init")?;
    git(&fixture, "config fixture.scope fixture")?;
    let mut cmd = git_command(&fixture);
    let result = configure_command(&mut cmd, object_hash(), ["config", "--get", "fixture.scope"], &fixture)
        .current_dir(nested)
        .output()?;
    assert!(
        result.status.success(),
        "Git can discover a repository inside the fixture"
    );
    assert_eq!(result.stdout.to_str()?.trim(), "fixture");
    Ok(())
}

#[test]
fn configure_command_keeps_destructive_git_operations_in_the_fixture() -> TestResult {
    let fixture = tempfile::TempDir::new()?;
    let outside = tempfile::TempDir::new()?;
    for dir in [fixture.path(), outside.path()] {
        git(dir, "init")?;
        std::fs::write(dir.join("tracked"), "committed\n")?;
        git(dir, "add tracked")?;
        git(dir, "commit -m initial")?;
        std::fs::write(dir.join("tracked"), "uncommitted work\n")?;
    }
    let outside_index = std::fs::read(outside.path().join(".git/index"))?;
    let outside_head = git(outside.path(), "rev-parse HEAD")?;

    let mut cmd = std::process::Command::new(gix_path::env::exe_invocation());
    cmd.env("GIT_DIR", outside.path().join(".git"))
        .env("GIT_WORK_TREE", outside.path())
        .env("GIT_COMMON_DIR", outside.path().join(".git"))
        .env("GIT_INDEX_FILE", outside.path().join(".git/index"))
        .env("GIT_OBJECT_DIRECTORY", outside.path().join(".git/objects"))
        .env("GIT_ALTERNATE_OBJECT_DIRECTORIES", outside.path().join(".git/objects"))
        .env("GIT_NAMESPACE", "outside")
        .env("GIT_SHALLOW_FILE", outside.path().join("shallow"));
    let output = configure_command(&mut cmd, object_hash(), ["reset", "--hard", "HEAD"], fixture.path()).output()?;
    assert!(output.status.success(), "reset must use the fixture: {output:?}");
    assert_eq!(std::fs::read(fixture.path().join("tracked"))?, b"committed\n");
    assert_eq!(
        std::fs::read(outside.path().join("tracked"))?,
        b"uncommitted work\n",
        "a reset must not overwrite another repository's worktree"
    );
    assert_eq!(
        std::fs::read(outside.path().join(".git/index"))?,
        outside_index,
        "a reset must not touch another repository's index"
    );
    assert_eq!(git(outside.path(), "rev-parse HEAD")?, outside_head);
    Ok(())
}

#[test]
fn isolated_process_runs_the_test_with_fixture_defaults() -> TestResult {
    // Exercise sanitization in the child process itself, rather than changing this test runner's environment.
    if run_in_isolated_process()? {
        return Ok(());
    }
    assert_eq!(env::var("GIT_CONFIG_GLOBAL")?, NULL_DEVICE);
    assert_eq!(env::var("GIT_AUTHOR_NAME")?, "author");
    assert!(
        env::var_os("GIT_DIR").is_none(),
        "repository selectors are not inherited"
    );
    Ok(())
}

#[test]
fn isolated_process_waits_for_serial_environment_changes() -> TestResult {
    #[serial_test::serial]
    fn launch_while_locked() -> Result<std::thread::JoinHandle<Result<bool>>> {
        let name = "tests::isolated_process_runs_the_test_with_fixture_defaults";
        // An unsynchronized reader would mistake this temporary marker for its own child process.
        let _environment = Env::new().set("GIX_TESTTOOLS_ISOLATED_TEST_NAME", name);
        let (started, receiver) = std::sync::mpsc::sync_channel(0);
        let child = std::thread::Builder::new().name(name.into()).spawn(move || {
            started.send(())?;
            run_in_isolated_process()
        })?;
        receiver.recv()?;
        std::thread::sleep(Duration::from_millis(100));
        assert!(
            !child.is_finished(),
            "the parent must wait for the serial environment guard before inspecting or copying variables"
        );
        Ok(child)
    }

    let child = launch_while_locked()?;
    assert!(
        child.join().expect("the isolated test launcher does not panic")?,
        "after restoration, the launcher starts a child instead of inheriting the temporary marker"
    );
    Ok(())
}

#[test]
fn configure_command_clears_external_git_templates() -> TestResult {
    let temp = tempfile::TempDir::new()?;
    let template = temp.path().join("template");
    std::fs::create_dir(&template)?;
    std::fs::write(template.join("template-marker"), "external template")?;

    let mut cmd = std::process::Command::new(gix_path::env::exe_invocation());
    cmd.env("GIT_TEMPLATE_DIR", &template);
    let output =
        configure_command(&mut cmd, gix_hash::Kind::default(), ["init", "-q", "repo"], temp.path()).output()?;
    assert!(output.status.success(), "git init succeeds: {output:?}");
    assert!(
        !temp.path().join("repo/.git/template-marker").exists(),
        "external templates must not contribute files to fixture repositories"
    );
    Ok(())
}

#[test]
fn an_absolute_selected_git_is_preferred_in_path() -> TestResult {
    let temp = tempfile::TempDir::new()?;
    let git = temp.path().join("bin").join("git");
    let mut command = std::process::Command::new("fixture-script");

    prefer_git_in_path(&mut command, &git);

    let path = command
        .get_envs()
        .find_map(|(key, value)| (key == "PATH").then_some(value))
        .flatten()
        .expect("an absolute Git executable overrides PATH");
    assert_eq!(
        std::env::split_paths(path).next().as_deref(),
        git.parent(),
        "the selected Git executable's directory is searched first"
    );
    Ok(())
}

#[test]
fn a_path_resolved_selected_git_does_not_override_path() {
    let mut command = std::process::Command::new("fixture-script");
    command.env("PATH", "existing-path");

    prefer_git_in_path(&mut command, Path::new("git"));

    let path = command
        .get_envs()
        .find_map(|(key, value)| (key == "PATH").then_some(value))
        .flatten();
    assert_eq!(path, Some(std::ffi::OsStr::new("existing-path")));
}

#[test]
fn configure_command_overrides_xdg_config_home() -> TestResult {
    let current_dir = env::current_dir()?;
    let temp = tempfile::tempdir_in(&current_dir)?;
    let config_dir = temp.path().join(".gix-testtools-xdg-config/git");
    std::fs::create_dir_all(&config_dir)?;
    std::fs::write(config_dir.join("attributes"), "*.txt fixture-isolated\n")?;

    for fixture_dir in [temp.path(), temp.path().strip_prefix(&current_dir)?] {
        let mut cmd = std::process::Command::new(bash_program());
        cmd.env("XDG_CONFIG_HOME", temp.path().join("external-config"));
        let output = configure_command(
            &mut cmd,
            gix_hash::Kind::default(),
            [
                "-c",
                "git init -q repo && cd repo && git check-attr fixture-isolated -- file.txt",
            ],
            fixture_dir,
        )
        .output()?;
        assert!(output.status.success(), "the fixture command succeeds: {output:?}");
        assert_eq!(
            output.stdout.as_bstr(),
            "file.txt: fixture-isolated: set\n",
            "the isolated XDG directory stays anchored after changing directories, even with a relative fixture path"
        );
        assert!(output.stderr.is_empty(), "XDG paths produce no warnings: {output:?}");
    }
    Ok(())
}

#[test]
#[cfg(windows)]
fn bash_program_ok_for_platform() -> TestResult {
    let path = bash_program();
    assert!(path.is_absolute());

    let for_version = std::process::Command::new(path).arg("--version").output()?;
    assert!(for_version.status.success(), "passing `--version` succeeds");
    for_version
        .stdout
        .lines()
        .next()
        .expect("`--version` output has first line");

    let for_uname_os = std::process::Command::new(path).args(["-c", "uname -o"]).output()?;
    assert!(for_uname_os.status.success(), "telling it to run `uname -o` succeeds");
    assert_eq!(
        for_uname_os.stdout.trim_end(),
        b"Msys",
        "it runs commands in an MSYS environment"
    );
    Ok(())
}

#[test]
#[cfg(not(windows))]
fn bash_program_ok_for_platform() {
    assert_eq!(bash_program(), Path::new("bash"));
}

#[test]
fn bash_program_unix_path() {
    let path = bash_program()
        .to_str()
        .expect("This test depends on the bash path being valid Unicode");
    assert!(
        !path.contains('\\'),
        "The path to bash should have no backslashes, barring very unusual environments"
    );
}

fn is_rooted_relative(path: impl AsRef<Path>) -> bool {
    let p = path.as_ref();
    p.is_relative() && p.has_root()
}

#[test]
#[cfg(windows)]
fn unix_style_absolute_is_rooted_relative() {
    assert!(is_rooted_relative("/bin/bash"), "can detect paths like /bin/bash");
}

#[test]
fn bash_program_absolute_or_unrooted() {
    let bash = bash_program();
    assert!(!is_rooted_relative(bash), "{bash:?}");
}

#[test]
fn invoke_bash_runs_in_given_working_directory() -> TestResult {
    let dir = tempfile::TempDir::new()?;
    invoke_bash(dir.path(), "printf '%s' hello > out");
    assert_eq!(std::fs::read(dir.path().join("out"))?, b"hello");
    Ok(())
}

#[test]
fn fixture_diagnostics_report_silent_failures_without_changing_stderr_baselines() -> TestResult {
    let dir = tempfile::tempdir()?;
    let mut cmd = command_with_environment_snapshot(bash_program());
    let output = configure_git_environment(&mut cmd, dir.path())
        .current_dir(dir.path())
        .arg("-c")
        .arg(format!(
            "{BASH_FIXTURE_PRELUDE}\nset -e\n(printf 'baseline\\n' >&2) 2>baseline\ncommand -v __gix_testtools_missing_command__"
        ))
        .output()?;

    assert_eq!(output.status.code(), Some(1), "the silent lookup failure is preserved");
    let diagnostic = output.stderr.as_bstr();
    assert!(
        diagnostic.contains_str("command -v __gix_testtools_missing_command__"),
        "diagnostics identify the failed command: {diagnostic}"
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("baseline"))?,
        "baseline\n",
        "diagnostics stay outside redirected fixture stderr"
    );
    Ok(())
}

#[test]
fn invoke_bash_disables_auto_maintenance_for_git_commands() -> TestResult {
    let dir = tempfile::TempDir::new()?;
    invoke_bash(
        dir.path(),
        "git config --get maintenance.auto > out && git config --get gc.auto >> out",
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("out"))?,
        "false\n0\n",
        "Git commands run from the shell should not run automatic maintenance"
    );
    Ok(())
}

#[test]
fn run_git_disables_auto_maintenance() -> TestResult {
    let dir = tempfile::TempDir::new()?;
    let status = run_git(dir.path(), &["config", "--get", "maintenance.auto"])?;
    assert!(status.success(), "command-scope maintenance.auto should be visible");
    let status = run_git(dir.path(), &["config", "--get", "gc.auto"])?;
    assert!(status.success(), "command-scope gc.auto should be visible");
    Ok(())
}

#[test]
fn git_helper_disables_auto_maintenance() -> TestResult {
    let dir = tempfile::TempDir::new()?;
    assert_eq!(
        git(dir.path(), "config --get maintenance.auto")?,
        "false\n",
        "Git commands run through gix-testtools should not run automatic maintenance"
    );
    assert_eq!(
        git(dir.path(), "config --get gc.auto")?,
        "0\n",
        "Auto-gc should be disabled for Git commands run through gix-testtools"
    );
    Ok(())
}

#[test]
fn split_git_arguments_handles_multiline_whitespace() -> TestResult {
    assert_eq!(
        split_git_arguments(
            "log
             --graph
             --oneline",
        )?,
        ["log", "--graph", "--oneline"]
    );
    Ok(())
}

#[test]
fn split_git_arguments_handles_quoted_arguments() -> TestResult {
    assert_eq!(
        split_git_arguments(
            "commit
             -m 'subject with spaces'
             --author=\"A U Thor <author@example.com>\"",
        )?,
        [
            "commit",
            "-m",
            "subject with spaces",
            "--author=A U Thor <author@example.com>"
        ]
    );
    Ok(())
}

#[test]
fn split_git_arguments_handles_empty_quoted_arguments() -> TestResult {
    assert_eq!(split_git_arguments("diff -- pathspec:''")?, ["diff", "--", "pathspec:"]);
    assert_eq!(split_git_arguments("diff -- ''")?, ["diff", "--", ""]);
    Ok(())
}

#[test]
fn split_git_arguments_handles_escaped_whitespace() -> TestResult {
    assert_eq!(
        split_git_arguments(r"add path\ with\ spaces")?,
        ["add", "path with spaces"]
    );
    Ok(())
}

#[test]
fn split_git_arguments_concatenates_quoted_and_unquoted_parts() -> TestResult {
    assert_eq!(
        split_git_arguments(r#"commit -m prefix" quoted "suffix"#)?,
        ["commit", "-m", "prefix quoted suffix"]
    );
    Ok(())
}

#[test]
fn split_git_arguments_rejects_unterminated_quotes() {
    assert!(split_git_arguments("commit -m 'unterminated").is_err());
    assert!(split_git_arguments("commit -m \"unterminated").is_err());
}

#[test]
#[cfg(feature = "sha1")]
fn normalize_debug_snapshot_returns_replaced_ids_by_placeholder_index() -> TestResult {
    let first = gix_hash::ObjectId::from_hex(b"e69de29bb2d1d6434b8b29ae775ad8c2e48c5391")?;
    let second = gix_hash::ObjectId::from_hex(b"496d6428b9cf92981dc9495211e6e1120fb6f2ba")?;
    let (snapshot, ids) = normalize_debug_snapshot(&vec![first, first, second, first]);

    assert_eq!(ids, vec![first, second]);
    assert_eq!(
        snapshot,
        r#"[
    Oid(1),
    Oid(1),
    Oid(2),
    Oid(1),
]"#
    );
    Ok(())
}

#[test]
#[cfg(all(feature = "sha1", feature = "sha256"))]
fn normalize_hashes_replaces_raw_object_ids() -> TestResult {
    let sha1 = gix_hash::ObjectId::from_hex(b"e69de29bb2d1d6434b8b29ae775ad8c2e48c5391")?;
    let sha256 = gix_hash::ObjectId::from_hex(b"473a0f4c3be8a93681a267e3b1e9a7dcda1185436fe141f7749120a303721813")?;

    let (snapshot, ids) = normalize_hashes(
        "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391 \
         473a0f4c3be8a93681a267e3b1e9a7dcda1185436fe141f7749120a303721813 \
         e69de29bb2d1d6434b8b29ae775ad8c2e48c5391",
    );

    assert_eq!(ids, vec![sha1, sha256]);
    assert_eq!(snapshot, "Oid(1) Oid(2) Oid(1)");
    Ok(())
}

#[test]
#[cfg(not(feature = "worktree-exclusions"))]
fn gitignore_fallback_matches_archive_basename_patterns() {
    let lines = "\n# generated fixture archives\nrust-*.tar\n";

    assert!(is_excluded_by_lines(
        lines,
        Path::new("tests/fixtures/generated-archives/rust-basic.tar")
    ));
    assert!(!is_excluded_by_lines(
        lines,
        Path::new("tests/fixtures/generated-archives/script-basic.tar")
    ));
}

#[test]
#[cfg(not(feature = "worktree-exclusions"))]
fn gitignore_fallback_matches_paths_relative_to_fixture_base() {
    let lines = "generated-archives/rust-*.tar\n";

    assert!(is_excluded_by_lines(
        lines,
        Path::new("generated-archives/rust-basic.tar")
    ));
    assert!(!is_excluded_by_lines(
        lines,
        Path::new("other-generated-archives/rust-basic.tar")
    ));
}

#[test]
#[cfg(not(feature = "worktree-exclusions"))]
fn gitignore_fallback_treats_leading_slash_as_rooted_pattern() {
    let lines = "/generated-archives/rust-*.tar\n";

    assert!(is_excluded_by_lines(
        lines,
        Path::new("generated-archives/rust-basic.tar")
    ));
}

#[test]
#[cfg(not(feature = "worktree-exclusions"))]
fn gitignore_fallback_ignores_blank_lines_and_comments() {
    let lines = "\n  \n# generated-archives/rust-*.tar\ngenerated-archives/script-*.tar\n";

    assert!(is_excluded_by_lines(
        lines,
        Path::new("generated-archives/script-basic.tar")
    ));
    assert!(!is_excluded_by_lines(
        lines,
        Path::new("generated-archives/rust-basic.tar")
    ));
}

#[test]
#[cfg(not(feature = "worktree-exclusions"))]
fn gitignore_fallback_normalizes_windows_path_separators() {
    let lines = "generated-archives/rust-*.tar\n";

    assert!(is_excluded_by_lines(
        lines,
        Path::new(r"generated-archives\rust-basic.tar")
    ));
}

#[test]
fn archive_required_fixtures_use_a_separate_cache_directory() -> TestResult {
    // Archive-required fixtures must not share the normal generated fixture
    // cache. Otherwise, a previous script run can leave platform-specific
    // output behind and make a later archive-required request skip extraction.
    // Using different paths makes sure they are actually from the archive if they exist.
    let fixture_base = Path::new("tests").join("fixtures");
    let (_, generated_dir) = force_and_dir(
        None,
        &fixture_base,
        "scripted",
        Some(gix_hash::Kind::default()),
        &1234,
        None,
    )?;
    let (_, archived_dir) = force_and_dir(
        None,
        &fixture_base,
        "scripted",
        Some(gix_hash::Kind::default()),
        &1234,
        Some("archive"),
    )?;

    assert_ne!(generated_dir, archived_dir);
    assert!(
        archived_dir
            .components()
            .any(|component| component.as_os_str() == "archive")
    );
    Ok(())
}

struct Included;

impl IsExcluded for Included {
    fn is_excluded(&self, _archive: &Path) -> bool {
        false
    }
}

fn write_test_archive(source: &Path, archive: &Path, identity: u32) {
    let meta_dir = populate_meta_dir(source, identity).expect("archive metadata can be created");
    let mut archive_buf = Vec::new();
    {
        let mut builder = tar::Builder::new(&mut archive_buf);
        builder.append_dir_all(".", source).expect("fixture can be archived");
        builder.finish().expect("archive can be finished");
    }

    #[cfg(feature = "xz")]
    {
        use std::io::Write;

        let mut encoder = xz2::write::XzEncoder::new(Vec::new(), 3);
        encoder.write_all(&archive_buf).expect("archive can be compressed");
        std::fs::write(archive, encoder.finish().expect("compression can finish"))
            .expect("compressed archive can be written");
    }
    #[cfg(not(feature = "xz"))]
    std::fs::write(archive, archive_buf).expect("archive can be written");

    std::fs::remove_dir_all(meta_dir).expect("temporary metadata can be removed");
}

#[test]
fn required_archives_never_fall_back_to_fixture_generation() -> TestResult {
    let temp = tempfile::TempDir::new()?;
    let archive = temp.path().join("missing.tar");
    let destination = temp.path().join("fixture");
    let mut generator_was_called = false;

    let result = run_fixture_generator_with_marker_handling(
        &archive,
        &destination,
        42,
        false,
        ArchivePolicy::Require,
        &Included,
        "from a test generator",
        |_| {
            generator_was_called = true;
            Ok(())
        },
    )?;

    assert!(result.is_none(), "the unavailable fixture is reported to the caller");
    assert!(
        !generator_was_called,
        "an incompatible Git must never generate the fixture"
    );
    assert!(
        !destination.exists(),
        "an unavailable archive leaves no reusable cache directory"
    );
    Ok(())
}

#[test]
#[serial_test::serial]
fn required_archives_are_extracted_even_when_archives_are_ignored() -> TestResult {
    let temp = tempfile::TempDir::new()?;
    let source = temp.path().join("source");
    std::fs::create_dir(&source)?;
    std::fs::write(source.join("payload"), "from archive")?;
    let archive = temp.path().join(tar_extension());
    write_test_archive(&source, &archive, 42);
    let destination = temp.path().join("fixture");
    let _env = Env::new().set("GIX_TEST_IGNORE_ARCHIVES", "1");

    let result = run_fixture_generator_with_marker_handling(
        &archive,
        &destination,
        42,
        false,
        ArchivePolicy::Require,
        &Included,
        "from a test generator",
        |state| {
            assert!(matches!(state, FixtureState::Fresh(_)), "the generator is not invoked");
            std::fs::read_to_string(state.path().join("payload")).map_err(Into::into)
        },
    )?;

    assert_eq!(result.as_deref(), Some("from archive"));
    Ok(())
}

/// Verify that forced execution with normal archive policy honors the explicit destination instead of extracting a
/// cached fixture there. This matters for fixtures such as linked worktrees whose administration files contain
/// absolute paths: extracting an archive into a new location would leave those paths pointing at the archived
/// location. In-place execution must also leave the canonical archive unchanged.
#[test]
fn forced_normal_fixtures_execute_in_place_instead_of_extracting_archives() -> TestResult {
    let temp = tempfile::TempDir::new()?;
    let source = temp.path().join("source");
    std::fs::create_dir(&source)?;
    std::fs::write(source.join("payload"), "from archive")?;
    let archive = temp.path().join(tar_extension());
    write_test_archive(&source, &archive, 42);
    let archived_contents = std::fs::read(&archive)?;
    let destination = temp.path().join("fixture");

    let result = run_fixture_generator_with_marker_handling(
        &archive,
        &destination,
        42,
        true,
        ArchivePolicy::Normal,
        &Included,
        "from a test generator",
        |state| {
            assert!(
                matches!(state, FixtureState::Uninitialized(_)),
                "forced normal fixtures are generated rather than extracted"
            );
            assert!(
                !state.path().join("payload").exists(),
                "archived contents were not copied into the explicit destination"
            );
            std::fs::write(state.path().join("payload"), "from script")?;
            std::fs::read_to_string(state.path().join("payload")).map_err(Into::into)
        },
    )?;

    assert_eq!(result.as_deref(), Some("from script"));
    assert_eq!(
        std::fs::read(&archive)?,
        archived_contents,
        "executing in a writable location does not replace the canonical archive"
    );
    Ok(())
}

#[test]
#[serial_test::serial]
fn version_incompatible_writable_fixtures_use_required_archives_in_both_creation_modes() -> TestResult {
    let _environment = isolate_git_environment()?;
    let temp = tempfile::TempDir::new()?;
    let fixture_base = temp.path().join("tests/fixtures");
    let archive_dir = fixture_base.join(ARCHIVE_DIR_NAME);
    std::fs::create_dir_all(&archive_dir)?;
    let script = b"#!/bin/sh\nprintf from-script >payload\n";
    std::fs::write(fixture_base.join("make_required.sh"), script)?;

    let source = temp.path().join("archive-source");
    std::fs::create_dir(&source)?;
    std::fs::write(source.join("payload"), "from archive")?;
    let crc = crc::Crc::<u32>::new(&crc::CRC_32_CKSUM);
    let mut digest = crc.digest();
    digest.update(script);
    let object_hash = object_hash();
    let hash_suffix = if is_sha1(object_hash) {
        String::new()
    } else {
        format!("_{object_hash}")
    };
    write_test_archive(
        &source,
        &archive_dir.join(format!("make_required{hash_suffix}.{}", tar_extension())),
        digest.finalize(),
    );

    let _cwd = set_current_dir(temp.path())?;
    let _environment = _environment.set("GIX_TEST_IGNORE_ARCHIVES", "1");

    for mode in [Creation::CopyFromReadOnly, Creation::Execute] {
        let fixture =
            scripted_fixture_writable_with_args_with_git_version("make_required.sh", None::<String>, mode, |_| false)?
                .expect("matching required archive is available");
        assert_eq!(
            std::fs::read_to_string(fixture.path().join("payload"))?,
            "from archive",
            "the fixture comes from the archive instead of the incompatible script"
        );
    }
    Ok(())
}

#[test]
fn hash_kinds_are_classified_independently_of_gix_testtools_features() {
    for kind in gix_hash::Kind::all() {
        assert_eq!(is_sha1(*kind), kind.to_string() == "sha1");
    }
}

#[test]
fn stale_required_archives_are_unavailable_instead_of_generated() -> TestResult {
    let temp = tempfile::TempDir::new()?;
    let source = temp.path().join("source");
    std::fs::create_dir(&source)?;
    let archive = temp.path().join(tar_extension());
    write_test_archive(&source, &archive, 41);
    let destination = temp.path().join("fixture");
    let mut generator_was_called = false;

    let result = run_fixture_generator_with_marker_handling(
        &archive,
        &destination,
        42,
        false,
        ArchivePolicy::Require,
        &Included,
        "from a test generator",
        |_| {
            generator_was_called = true;
            Ok(())
        },
    )?;

    assert!(result.is_none(), "the stale fixture is reported to the caller");
    assert!(
        !generator_was_called,
        "a stale archive must not fall back to generation"
    );
    Ok(())
}

#[test]
fn required_archives_use_a_dedicated_cache_directory() -> TestResult {
    let fixture_base = Path::new("tests").join("fixtures");
    let (_, generated_dir) = force_and_dir(
        None,
        &fixture_base,
        "scripted",
        Some(gix_hash::Kind::default()),
        &1234,
        None,
    )?;
    let (_, preferred_archive_dir) = force_and_dir(
        None,
        &fixture_base,
        "scripted",
        Some(gix_hash::Kind::default()),
        &1234,
        Some("archive"),
    )?;
    let (_, required_archive_dir) = force_and_dir(
        None,
        &fixture_base,
        "scripted",
        Some(gix_hash::Kind::default()),
        &1234,
        Some("required-archive"),
    )?;

    assert_ne!(required_archive_dir, generated_dir);
    assert_ne!(required_archive_dir, preferred_archive_dir);
    assert!(
        required_archive_dir
            .components()
            .any(|component| component.as_os_str() == "required-archive")
    );
    Ok(())
}
