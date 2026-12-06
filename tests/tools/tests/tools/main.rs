#[cfg(all(feature = "worktree-exclusions", not(windows)))]
mod archive_regeneration;

mod fixture_cache;

mod isolation {
    use gix_testtools::{Creation, TestResult, redact_debug_snapshot, redact_display_snapshot};

    #[test]
    fn bash_inherits_only_allowed_environment() -> TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let _env = gix_testtools::Env::new()
            .set("GIX_TEST_UNLISTED_VARIABLE", "fixture-mode")
            .set("INSTA_UNLISTED_VARIABLE", "snapshot-mode")
            .set("GIX_PARSE_PRECIOUS", "1")
            .set("GIX_TESTTOOLS_CHILD_UMASK", "022")
            .set("GITHUB_TOKEN", "dummy-secret");
        let dir = tempfile::tempdir()?;
        gix_testtools::invoke_bash(
            dir.path(),
            r#"printf '%s:%s:%s:%s:%s' \
                "${GIX_TEST_UNLISTED_VARIABLE-unset}" "${INSTA_UNLISTED_VARIABLE-unset}" \
                "${GIX_PARSE_PRECIOUS+present}" "${GIX_TESTTOOLS_CHILD_UMASK+present}" \
                "${GITHUB_TOKEN+present}" > environment"#,
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("environment"))?,
            "fixture-mode:snapshot-mode:::",
            "Bash inherits test settings but not Gitoxide configuration, child markers, or credentials"
        );
        Ok(())
    }

    #[test]
    fn git_failure_omits_the_command_environment() -> TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let _env = gix_testtools::Env::new().set("GIX_TEST_IGNORE_ARCHIVES", "diagnostic-test-value");
        let dir = tempfile::tempdir()?;
        let error = gix_testtools::git(dir.path(), "gix-testtools-no-such-command")
            .expect_err("Git rejects an unknown subcommand")
            .to_string();
        assert!(
            error.contains("gix-testtools-no-such-command"),
            "keep the command arguments in diagnostics"
        );
        assert!(error.contains("failed with status"), "report the process status");
        assert!(
            !error.contains("GIX_TEST_IGNORE_ARCHIVES") && !error.contains("diagnostic-test-value"),
            "failure diagnostics must omit the names and values of the command environment"
        );
        Ok(())
    }

    #[test]
    fn script_configuration_adds_to_the_isolation() -> TestResult {
        let dir = gix_testtools::scripted_fixture_writable_with_args(
            "make_config_isolation.sh",
            None::<String>,
            Creation::Execute,
        )?;

        assert_eq!(
            std::fs::read_to_string(dir.path().join("maintenance-auto"))?.trim(),
            "false",
            "the isolation survives a script setting GIT_CONFIG_COUNT for itself"
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("head"))?.trim(),
            "refs/heads/main",
            "isolation takes precedence over GIT_CONFIG_COUNT for shared keys"
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("custom"))?.trim(),
            "present",
            "the script's own configuration still applies"
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("override-head"))?.trim(),
            "refs/heads/other",
            "explicit git -c options can override isolation"
        );
        assert_eq!(
            gix_testtools::git(dir.path().join("repo"), "config --get maintenance.auto")?.trim(),
            "false",
            "`git()` runs with the same isolation"
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("longpaths"))?.trim(),
            "true",
            "fixture Git supports long Windows paths without system or global configuration"
        );
        assert_eq!(
            gix_testtools::git(dir.path().join("repo"), "config --bool --get core.longpaths")?.trim(),
            "true",
            "direct Git commands share the fixture's long-path setting"
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("override-longpaths"))?.trim(),
            "false",
            "tests can explicitly override long-path support with git -c"
        );
        Ok(())
    }

    #[test]
    fn redact_display_snapshot_uses_display_and_owns_its_output() -> TestResult {
        struct DisplayOnly(String);

        impl std::fmt::Display for DisplayOnly {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(&self.0)
            }
        }

        let snapshot = {
            let input = DisplayOnly(
                r#"path: "C:\Temp\repo\config"
input: "a\b""#
                    .to_owned(),
            );
            let prefix = r"C:\Temp\repo".to_owned();
            redact_display_snapshot(&input, &[(&prefix, "<repo>")])
        };
        insta::assert_snapshot!(snapshot, "display-only inputs and temporary replacements produce an owned, unescaped snapshot", @r#"
        path: "<repo>/config"
        input: "a\b"
        "#);
        assert_eq!(
            format!("{snapshot:?}"),
            snapshot.to_string(),
            "Debug output renders the same text as Display without adding quotes or escaping newlines"
        );
        Ok(())
    }

    #[test]
    fn redact_debug_snapshot_preserves_diagnostics_and_object_identity() {
        for error in [
            u8::try_from(-1).expect_err("negative values cannot fit in u8"),
            i8::try_from(128).expect_err("128 exceeds i8::MAX"),
        ] {
            assert_eq!(
                format!("{:?}", redact_debug_snapshot(&format_args!("{error}"), &[])),
                "out of range integral type conversion attempted",
                "integer conversion diagnostics remain stable across Rust versions"
            );
        }
        for (input, replacements, expected) in [
            (
                "read /tmp/random/repo/objects/pack failed: NotFound
source: /tmp/random/repo/config",
                &[("/tmp/random/repo", "<repo>")][..],
                "read <repo>/objects/pack failed: NotFound
source: <repo>/config",
            ),
            (
                r#"path: "C:\\Temp\\random\\repo\\config", input: "a\\b""#,
                &[(r"C:\Temp\random\repo\config", "<repo>/config")][..],
                r#"path: "<repo>/config", input: "a\\b""#,
            ),
            (
                r#"path: "C:\\Temp\\random\\repo\\dir with spaces\\config", input: "a\\b""#,
                &[(r"C:\Temp\random\repo", "<repo>")][..],
                r#"path: "<repo>/dir with spaces/config", input: "a\\b""#,
            ),
            (
                r"Alternates form a cycle -> C:\Temp\repo\a -> C:\Temp\repo\b",
                &[(r"C:\Temp\repo", "<repo>")][..],
                "Alternates form a cycle -> <repo>/a -> <repo>/b",
            ),
            (
                r"error: C:/Temp/repo/base did not send all necessary objects",
                &[(r"C:\Temp\repo", "<repo>")][..],
                "error: <repo>/base did not send all necessary objects",
            ),
            (
                r"Alternates form a cycle -> C:\Temp\repo\a -> C:\Temp\repo\b",
                &[(r"\\?\C:\Temp\repo", "<repo>")][..],
                "Alternates form a cycle -> <repo>/a -> <repo>/b",
            ),
            (
                r#"path: "tests/fixtures\\repo\\sub\\config", input: "a\\b""#,
                &[(r"tests/fixtures\repo", "<repo>")][..],
                r#"path: "<repo>/sub/config", input: "a\\b""#,
            ),
            (
                r#"message: "Could not read \"C:\\Temp\\repo\\config\"", input: "a\\b""#,
                &[(r"C:\Temp\repo", "<repo>")][..],
                r#"message: "Could not read \"<repo>/config\"", input: "a\\b""#,
            ),
            (
                r#"Filter process "\'C:/Temp/filter.exe\' process fail-on-shutdown" failed"#,
                &[(r"C:\Temp\filter.exe", "<filter-driver>")][..],
                r#"Filter process "\'<filter-driver>\' process fail-on-shutdown" failed"#,
            ),
            (
                "connect 127.0.0.1:49152: ConnectionRefused; expected port 443",
                &[("127.0.0.1:49152", "127.0.0.1:<port>")][..],
                "connect 127.0.0.1:<port>: ConnectionRefused; expected port 443",
            ),
        ] {
            let debug = redact_debug_snapshot(&format_args!("{input}"), replacements);
            let display = redact_display_snapshot(&input, replacements);
            for rendered in [
                format!("{debug:#?}"),
                format!("{debug}"),
                format!("{display:#?}"),
                format!("{display}"),
            ] {
                assert_eq!(
                    rendered, expected,
                    "both input formats and output traits preserve redactions without extra quoting"
                );
            }
        }
        let os_error = std::io::Error::from_raw_os_error(2);
        let snapshot = redact_display_snapshot(&format_args!("read failed: {os_error}"), &[]);
        assert_eq!(
            format!("{snapshot:#?}"),
            format!("read failed: {:?}", os_error.kind()),
            "platform-dependent OS text is reduced to its portable error kind"
        );
        let snapshot = redact_debug_snapshot(&vec![os_error], &[]);
        insta::assert_debug_snapshot!(snapshot, "nested pretty-debug OS errors omit platform-specific codes and messages", @"
        [
            NotFound,
        ]
        ");

        #[cfg(all(feature = "sha1", feature = "sha256"))]
        {
            let input = "expected e69de29bb2d1d6434b8b29ae775ad8c2e48c5391, actual 473a0f4c3be8a93681a267e3b1e9a7dcda1185436fe141f7749120a303721813; expected e69de29bb2d1d6434b8b29ae775ad8c2e48c5391";
            let snapshot = redact_display_snapshot(&input, &[]);
            assert_eq!(
                format!("{snapshot:#?}"),
                "expected Oid(1), actual Oid(2); expected Oid(1)",
                "display input preserves object identity across both hash kinds"
            );
        }
    }
}
mod repository;
mod rust_fixture;
mod scripted_fixture_with_git_version;
mod scripted_fixture_with_post;
mod symlink_preflight;
