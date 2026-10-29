use crate::remote;
use gix_testtools::TestResult;

#[cfg(unix)]
#[test]
fn native_cache_launcher_from_open_options() -> TestResult {
    use gix::credentials::program::cache::DaemonCommand;

    let command = DaemonCommand {
        executable: "/explicit/helper with spaces".into(),
        args: vec!["credential-cache--daemon".into()],
    };
    let repo = gix::open_opts(
        remote::repo_path("empty-core-askpass"),
        gix::open::Options::isolated()
            .config_overrides(["credential.helper=cache"])
            .credential_cache_daemon(command.clone()),
    )?;
    assert_native_cache_launcher(&repo.clone(), &command)?;
    assert_native_cache_launcher(&repo, &command)
}

#[cfg(unix)]
#[test]
fn native_cache_launcher_survives_clone_preparation() -> TestResult {
    let command = gix::credentials::program::cache::DaemonCommand {
        executable: "/explicit/helper with spaces".into(),
        args: vec!["credential-cache--daemon".into()],
    };
    let tmp = gix_testtools::tempfile::tempdir()?;
    let repo = gix::clone::PrepareFetch::new(
        "https://example.com/repository",
        tmp.path().join("clone"),
        gix::create::Kind::Bare,
        gix::create::Options::default(),
        gix::open::Options::isolated()
            .config_overrides(["credential.helper=cache"])
            .credential_cache_daemon(command.clone()),
    )?
    .persist();
    assert_native_cache_launcher(&repo, &command)
}

#[cfg(unix)]
fn assert_native_cache_launcher(
    repo: &gix::Repository,
    command: &gix::credentials::program::cache::DaemonCommand,
) -> TestResult {
    let (cascade, _, _) = repo
        .config_snapshot()
        .credential_helpers("https://example.com".into())?;
    let actual = cascade.programs[0]
        .cache_daemon
        .as_ref()
        .expect("opening and clone preparation preserve the explicit launcher");
    assert_eq!(actual.executable, command.executable, "the executable is not inferred");
    assert_eq!(
        actual.args, command.args,
        "daemon arguments remain separate from the executable"
    );
    Ok(())
}

#[test]
fn legacy_credential_paths_are_canonical() -> TestResult {
    let path = gix_testtools::scripted_fixture_read_only("make_legacy_config_consumers.sh")?;
    let repo = gix::open_opts(path, gix::open::Options::isolated())?;
    for (url, expected) in [("local", "legacy-helper"), ("LOCAL", "quoted-helper")] {
        let (cascade, _, _) = repo.config_snapshot().credential_helpers(url.into())?;
        assert_eq!(
            cascade.programs.len(),
            1,
            "local credential paths select exactly one helper"
        );
        let gix_credentials::program::Kind::ExternalName { name_and_args } = &cascade.programs[0].kind else {
            panic!("the fixture supplies a named helper");
        };
        assert_eq!(
            name_and_args, expected,
            "legacy paths are canonical while quoted paths retain their case"
        );
    }
    Ok(())
}

mod baseline {
    use crate::Result;
    use gix_testtools::TestResult;
    use std::collections::HashMap;

    use gix_object::bstr::BString;
    use std::sync::LazyLock;

    use crate::remote;

    #[derive(Debug, Eq, PartialEq)]
    struct Helpers {
        pub prompt_url: String,
        pub helpers: Vec<BString>,
    }

    static BASELINE: LazyLock<HashMap<String, Helpers>> = LazyLock::new(|| {
        let base = remote::repo_path("credential-helpers");

        (|| -> Result<_> {
            use std::io::BufRead;
            let mut map = HashMap::new();
            let baseline = std::fs::read(base.join("baseline.git"))?;
            let mut lines = baseline.lines().map(std::result::Result::unwrap).peekable();
            while let Some(url) = lines.next() {
                let mut helpers = Vec::new();
                while let Some(helper) = lines
                    .peek()
                    .and_then(|line| line.strip_prefix("git: '"))
                    .map(|h| &h[..h.find('\'').expect("closing")])
                {
                    helpers.push(
                        helper
                            .strip_prefix("credential-")
                            .expect("helpers start with 'credential-'")
                            .to_owned()
                            .into(),
                    );
                    lines.next();
                }
                let line = lines.next().expect("fatal:");
                let prompt_url = line
                    .strip_prefix("fatal: could not read Username for '")
                    .or_else(|| line.strip_prefix("fatal: could not read Password for '"))
                    .map(|url| &url[..url.find('\'').expect("closing")])
                    .unwrap()
                    .to_owned();
                map.insert(url, Helpers { prompt_url, helpers });
            }
            Ok(map)
        })()
        .unwrap()
    });

    pub fn works_but_we_dont_parse_invalid_url(url: &str) {
        let repo = remote::repo("credential-helpers");
        assert!(
            repo.config_snapshot().credential_helpers(url.into()).is_err(),
            "{url} is rejected if the transport URL parser cannot parse it"
        );
        assert!(
            BASELINE.get(url).is_some(),
            "Url {url} must be in baseline, whether it's valid or not"
        );
    }

    fn agrees_with_inner(url: &str, ignore_expected_prompt_port: bool, lowercase_prompt_host: bool) {
        let repo = remote::repo("credential-helpers");
        let (cascade, mut action, prompt_options) = repo
            .config_snapshot()
            .credential_helpers(url.into())
            .expect("the fixture URL and helper configuration are valid");

        assert_ne!(
            prompt_options.mode,
            gix_prompt::Mode::Disable,
            "isolated repos may show prompts"
        );
        assert!(
            prompt_options.askpass.is_none(),
            "isolation does not allow environment variables to be read"
        );
        let expected = assert_matching_helpers(url, &cascade);
        let ctx = action.context_mut().expect("get/fill");
        ctx.destructure_url_in_place(cascade.use_http_path).unwrap();
        let expected_prompt = if lowercase_prompt_host {
            expected.prompt_url.to_ascii_lowercase()
        } else {
            expected.prompt_url.to_owned()
        };
        if ignore_expected_prompt_port {
            assert_eq!(
                ctx.to_url().expect("parts complete"),
                expected_prompt.trim_end_matches(|b: char| b == ':' || b.is_numeric()),
                "{url}: the action still drops the explicit default port from the prompt"
            );
        } else {
            assert_eq!(
                ctx.to_url().expect("parts complete"),
                expected_prompt,
                "{url}: the prompt uses the expected transport URL spelling"
            );
        }
    }

    fn assert_matching_helpers(url: &str, cascade: &gix_credentials::helper::Cascade) -> &'static Helpers {
        let actual_helpers: Vec<BString> = cascade
            .programs
            .iter()
            .map(|p| match &p.kind {
                gix_credentials::program::Kind::ExternalName { name_and_args } => name_and_args.to_owned(),
                _ => panic!("need name helper"),
            })
            .collect();

        let expected = BASELINE
            .get(url)
            .unwrap_or_else(|| panic!("Url {url} must be in baseline."));
        assert_eq!(
            actual_helpers, expected.helpers,
            "{url}: all applicable helpers are selected in Git's configuration order"
        );

        expected
    }

    pub fn agrees_with(url: &str) {
        agrees_with_inner(url, false, false);
    }

    pub fn agrees_with_but_drops_default_port_in_prompt(url: &str) {
        agrees_with_inner(url, true, false);
    }
    pub fn agrees_with_but_lowercases_scheme_and_host(url: &str) {
        agrees_with_inner(url, false, true);
    }

    #[test]
    fn partial_credential_patterns_use_original_url_spelling() {
        agrees_with_inner("https://Spelling.INVALID:443/repo", true, true);
        agrees_with_but_lowercases_scheme_and_host("https://Spelling.INVALID/repo");
        agrees_with_but_drops_default_port_in_prompt("https://spelling.invalid:443/repo");
        agrees_with_but_drops_default_port_in_prompt("https://spelling.invalid:0443/repo");
    }

    #[test]
    fn ext_credential_matching_distinguishes_url_and_helper_spelling() -> TestResult {
        let repo = remote::repo("credential-helpers");
        let config = repo.config_snapshot();
        for (url, expected_helpers) in [
            ("ext://host/repo", &["global", "ext-url"][..]),
            ("ext::ext://host/repo", &["global"][..]),
        ] {
            let (cascade, _, _) = config.credential_helpers(url.into())?;
            let expected = assert_matching_helpers(url, &cascade);
            assert_eq!(
                expected.helpers, expected_helpers,
                "{url}: Git selects the scoped helper only for the URL spelling"
            );
        }
        Ok(())
    }
}

#[test]
fn any_url_calls_global() {
    baseline::agrees_with("https://hit-global.helper");
}

#[test]
fn protect_protocol_defaults_to_true_and_can_be_overridden_per_url() -> TestResult {
    let mut repo = remote::repo("credential-helpers");
    let url = "https://example.com".into();
    let (cascade, action, _) = repo.config_snapshot().credential_helpers(url)?;
    assert!(
        cascade.context_options.protect_protocol,
        "protocol protection is enabled by default"
    );
    assert_eq!(action.context().expect("get action").options, cascade.context_options);

    repo.config_snapshot_mut()
        .set_raw_value("credential.protectProtocol", "false")?;
    let (cascade, action, _) = repo.config_snapshot().credential_helpers(url)?;
    assert!(
        !cascade.context_options.protect_protocol,
        "global configuration is honored"
    );
    assert_eq!(action.context().expect("get action").options, cascade.context_options);

    repo.config_snapshot_mut()
        .set_raw_value("credential.https://example.com.protectProtocol", "true")?;
    let (cascade, action, _) = repo.config_snapshot().credential_helpers(url)?;
    assert!(
        cascade.context_options.protect_protocol,
        "URL-specific configuration wins"
    );
    assert_eq!(action.context().expect("get action").options, cascade.context_options);
    Ok(())
}

#[test]
fn http_port_defaulting() {
    baseline::agrees_with("https://example.com");
    baseline::agrees_with("https://example.com/");
    baseline::agrees_with_but_drops_default_port_in_prompt("https://example.com:443");
    baseline::agrees_with_but_drops_default_port_in_prompt("https://example.com:443/");
}

#[test]
fn https_urls_match_the_host_without_path_as_well() {
    baseline::agrees_with("https://example.com:8080/other/path");
    baseline::agrees_with("https://example.com:8080/path");
    baseline::agrees_with("https://example.com:8080/PATH");
    baseline::agrees_with("https://example.com:8080/path/");
}

#[test]
fn empty_helper_clears_helper_list() -> TestResult {
    baseline::agrees_with("https://example.com:8080/clear");

    let mut repo = remote::repo("credential-helpers");
    let config = "[credential \"https://example.invalid\"]
        helper =
        helper = first
        helper = \u{a0}
        helper = \" \"
        ";
    repo.config_snapshot_mut()
        .append(gix_config::File::from_bytes_no_includes(
            config.as_bytes(),
            gix_config::file::Metadata::from(gix_config::Source::Api),
            Default::default(),
        )?)?;
    let (cascade, _, _) = repo
        .config_snapshot()
        .credential_helpers("https://example.invalid".into())?;
    assert_eq!(cascade.programs.len(), 3, "nonempty whitespace does not reset helpers");
    for (program, expected) in cascade.programs.iter().zip(["first", "\u{a0}", " "]) {
        let gix_credentials::program::Kind::ExternalName { name_and_args } = &program.kind else {
            panic!("expected a named helper for {expected:?}");
        };
        assert_eq!(name_and_args, expected, "the helper is preserved verbatim");
    }
    Ok(())
}

#[test]
fn configured_username_preserves_whitespace_and_empty() -> TestResult {
    let mut repo = remote::repo("credential-helpers");
    for (url, expected) in [("https://empty.invalid", None), ("https://@empty.invalid", Some(""))] {
        let (cascade, mut action, _) = repo.config_snapshot().credential_helpers(url.into())?;
        let context = action.context_mut().expect("a credential lookup has a context");
        context.destructure_url_in_place(cascade.use_http_path)?;
        assert_eq!(
            context.username.as_deref(),
            expected,
            "userinfo from {url} is preserved"
        );
    }
    let config = "[credential]
        username = fallback
        [credential \"https://space.invalid\"]
        username = \" \"
        [credential \"https://nbsp.invalid\"]
        username = \u{a0}
        [credential \"https://empty.invalid\"]
        username =
        ";
    repo.config_snapshot_mut()
        .append(gix_config::File::from_bytes_no_includes(
            config.as_bytes(),
            gix_config::file::Metadata::from(gix_config::Source::Api),
            Default::default(),
        )?)?;
    for (url, expected) in [
        ("https://space.invalid", " "),
        ("https://nbsp.invalid", "\u{a0}"),
        ("https://empty.invalid", ""),
        ("https://@fallback.invalid", "fallback"),
        ("https://@empty.invalid", ""),
        ("https://url-user@empty.invalid", "url-user"),
    ] {
        let (cascade, mut action, _) = repo.config_snapshot().credential_helpers(url.into())?;
        let context = action.context_mut().expect("a credential lookup has a context");
        context.destructure_url_in_place(cascade.use_http_path)?;
        assert_eq!(
            context.username.as_deref(),
            Some(expected),
            "username decoded for {url}"
        );
        let mut helper_input = Vec::new();
        context.write_to(&mut helper_input)?;
        let expected = format!("username={expected}");
        assert!(
            helper_input
                .split(|&byte| byte == b'\n')
                .any(|line| line == expected.as_bytes()),
            "the helper protocol carries {expected:?} as a field for {url}"
        );
    }
    Ok(())
}

#[test]
fn host_globs_match_as_well() {
    baseline::agrees_with("http://host");
}

#[test]
fn case_sensitive_host_matching() {
    baseline::agrees_with_but_lowercases_scheme_and_host("https://EXAMPLE.com");
    baseline::agrees_with_but_lowercases_scheme_and_host("https://example.COM");
    baseline::agrees_with_but_lowercases_scheme_and_host("HTTPS://example.com");
}

#[test]
fn rejects_invalid_normalized_http_credential_urls() -> TestResult {
    let repo = remote::repo("credential-helpers");
    let config = repo.config_snapshot();
    for scheme in ["HTTPS", "HtTp"] {
        let input = format!("{scheme}://host.xz/a%zz");
        assert_eq!(
            gix::url::parse(&input)?.scheme,
            gix::url::Scheme::HelperUrl(scheme.into()),
            "transport dispatch remains case-sensitive"
        );
        assert!(
            config.credential_helpers(input.as_str().into()).is_err(),
            "{input}: credential setup must reject a malformed escape in the normalized URL"
        );
    }
    Ok(())
}

#[test]
fn ssh_credential_url_host_matching() -> TestResult {
    let mut repo = remote::repo("credential-helpers");
    let config = "[credential]
        helper =
        [credential \"ssh://mixed-pattern.invalid/repo\"]
        helper = lowercase-pattern
        [credential \"ssh://MIXED-PATTERN.INVALID/repo\"]
        helper = uppercase-pattern
        [credential \"ssh://prod+blue.invalid/repo\"]
        helper = literal-pattern
        [credential \"ssh://prod+*.invalid/repo\"]
        helper = literal-star-pattern
        [credential \"ssh://%50rodBlue.encoded.invalid/repo\"]
        helper = escaped-pattern
        [credential \"ssh://*.glob.invalid/repo\"]
        helper = glob-pattern
        ";
    repo.config_snapshot_mut()
        .append(gix_config::File::from_bytes_no_includes(
            config.as_bytes(),
            gix_config::file::Metadata::from(gix_config::Source::Api),
            Default::default(),
        )?)?;
    let folded: &[_] = &["lowercase-pattern", "uppercase-pattern"];
    for (url, expected) in [
        ("ssh://mixed-pattern.invalid/repo", folded),
        ("ssh://MIXED-PATTERN.INVALID/repo", folded),
        ("ssh://Mixed-Pattern.invalid/repo", folded),
        ("ssh://Prod+Blue.invalid/repo", &[]),
        ("ssh://prod+blue.invalid/repo", &["literal-pattern"]),
        ("ssh://ProdBlue.encoded.invalid/repo", &["escaped-pattern"]),
        ("ssh://prodblue.encoded.invalid/repo", &[]),
        ("ssh://Build.GLOB.invalid/repo", &["glob-pattern"]),
        ("ssh://build+blue.glob.invalid/repo", &[]),
    ] {
        let (cascade, _, _) = repo.config_snapshot().credential_helpers(url.into())?;
        let helpers: Vec<_> = cascade
            .programs
            .iter()
            .map(|program| match &program.kind {
                gix_credentials::program::Kind::ExternalName { name_and_args } => name_and_args.to_owned(),
                _ => panic!("need name helper"),
            })
            .collect();
        assert_eq!(
            helpers, expected,
            "{url}: credential sections fold host case during URL normalization and match literally in the fallback"
        );
    }
    Ok(())
}

#[test]
fn ssh_credential_url_paths_are_case_sensitive() -> TestResult {
    let mut repo = remote::repo("credential-helpers");
    let config = "[credential]
        helper =
        [credential \"ssh://case-pattern.invalid/PATH\"]
        helper = path-pattern
        ";
    repo.config_snapshot_mut()
        .append(gix_config::File::from_bytes_no_includes(
            config.as_bytes(),
            gix_config::file::Metadata::from(gix_config::Source::Api),
            Default::default(),
        )?)?;
    for url in ["ssh://case-pattern.invalid/path", "ssh://CASE-PATTERN.invalid/path"] {
        let (cascade, _, _) = repo.config_snapshot().credential_helpers(url.into())?;
        assert!(
            cascade.programs.is_empty(),
            "{url}: a credential section with a differently cased path does not match"
        );
    }
    Ok(())
}

#[test]
fn subdomain_globs_match_on_their_level() {
    baseline::agrees_with("http://a.example.com");
    baseline::agrees_with("http://b.example.com/path");
    baseline::agrees_with_but_drops_default_port_in_prompt("http://c.example.com:80/path");
    baseline::agrees_with_but_drops_default_port_in_prompt("http://a.a.example.com:80/path");
    baseline::agrees_with("http://a.b.example.com/path");
    baseline::agrees_with("http://b.a.example.com/path");
}

#[test]
#[serial_test::serial]
fn http_urls_match_the_host_without_path_as_well() -> TestResult {
    let _environment = gix_testtools::isolate_git_environment()?.set("GIT_ASKPASS", "foo");
    baseline::agrees_with("http://example.com:8080/other/path");
    baseline::agrees_with_but_drops_default_port_in_prompt("http://example.com:80/");
    baseline::agrees_with_but_drops_default_port_in_prompt("http://example.com:80");
    baseline::agrees_with("http://example.com");
    Ok(())
}

#[test]
#[serial_test::serial]
fn user_rules_only_match_urls_with_user() -> TestResult {
    let _environment = gix_testtools::isolate_git_environment()?.set("SSH_ASKPASS", "foo");
    baseline::agrees_with("https://user@example.com/with-user");
    baseline::agrees_with("https://example.com/with-user");
    baseline::agrees_with("ssh://user@host/with-user");
    baseline::agrees_with("ssh://host/with-user");
    Ok(())
}

#[test]
fn scp_like_locations_keep_ssh_credential_matching() -> TestResult {
    let repo = remote::repo("credential-helpers");
    let config = repo.config_snapshot();
    let (cascade, action, _) = config.credential_helpers("user@host:/with-user".into())?;
    let (ssh_cascade, _, _) = config.credential_helpers("ssh://user@host/with-user".into())?;
    assert!(
        cascade
            .programs
            .iter()
            .map(|p| &p.kind)
            .eq(ssh_cascade.programs.iter().map(|p| &p.kind)),
        "the SCP-like location matches the same helpers as its SSH URL"
    );
    assert!(
        cascade.query_user_only,
        "an SCP-like location uses the SSH credential policy"
    );
    assert_eq!(
        action
            .context()
            .and_then(|ctx| ctx.url.as_ref())
            .expect("a get action with a URL"),
        "user@host:/with-user",
        "the action retains the transport's SCP-like URL"
    );
    Ok(())
}

#[test]
fn ssh_credential_url_scheme_matching_is_case_insensitive() {
    baseline::agrees_with("ssh://host/scheme");
}

#[test]
fn ssh_host_with_path_via_url_match() {
    baseline::agrees_with("ssh://host/path");
    baseline::agrees_with("ssh://host/PATH");
    baseline::agrees_with("ssh://host/repo");
    baseline::agrees_with("ssh://host/repo/sub");
    baseline::agrees_with("ssh://host/repository");
}

#[test]
fn ssh_credential_url_wildcards_match_whole_host_labels() {
    baseline::agrees_with("ssh://builder.wildcard.invalid/repo");
}

#[test]
fn ssh_host_and_port_with_path_via_url_match() {
    baseline::agrees_with("ssh://host:21/path");
}

#[test]
fn invalid_urls_are_rejected_early() {
    baseline::works_but_we_dont_parse_invalid_url("ssh://host");
    baseline::works_but_we_dont_parse_invalid_url("ssh://host:21");
    baseline::works_but_we_dont_parse_invalid_url("git://host.org");
}

#[test]
fn empty_core_askpass_is_ignored() -> TestResult {
    for strict in [false, true] {
        let repo = gix::open_opts(
            remote::repo_path("empty-core-askpass"),
            gix::open::Options::isolated().strict_config(strict),
        )?;
        let (_, _, prompt) = repo.config_snapshot().credential_helpers("does-not-matter".into())?;
        assert!(prompt.askpass.is_none(), "an empty askpass path is always ignored");
    }
    Ok(())
}

#[test]
fn core_askpass_preserves_command_lookup() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let repo_path = remote::repo_path("empty-core-askpass");
    let dir = gix_testtools::tempfile::tempdir()?;
    let _cwd = gix_testtools::set_current_dir(dir.path())?;
    for (command, expected) in [
        ("askpass", Some("askpass")),
        ("bin/askpass", Some("bin/askpass")),
        (":(optional)bin/askpass", None),
    ] {
        let repo = gix::open_opts(
            &repo_path,
            gix::open::Options::isolated().config_overrides([format!("core.askpass={command}")]),
        )?;
        let (_, _, prompt) = repo.config_snapshot().credential_helpers("does-not-matter".into())?;
        assert_eq!(
            prompt.askpass.as_deref(),
            expected.map(std::path::Path::new),
            "{command} uses process command lookup, not a repository base"
        );
    }
    Ok(())
}

#[test]
fn core_askpass_interpolation_errors_are_not_ignored() -> TestResult {
    let mut error_snapshots = Vec::new();
    for strict in [false, true] {
        let repo = gix::open_opts(
            remote::repo_path("empty-core-askpass"),
            gix::open::Options::isolated()
                .strict_config(strict)
                .config_overrides(["core.askpass=~/askpass"]),
        )?;
        let err = repo
            .config_snapshot()
            .credential_helpers("does-not-matter".into())
            .err()
            .expect("the isolated repository cannot resolve the home directory");
        error_snapshots.push(gix_testtools::redact_debug_snapshot(&(err), &[]));
        assert!(
            err.is_not_found(),
            "the missing interpolation input remains available in the error chain"
        );
    }
    insta::assert_debug_snapshot!(error_snapshots, "core askpass interpolation errors are not ignored", @"
    [
        core.askpass could not be read
        
        Caused by:
            0: home dir is missing,
        core.askpass could not be read
        
        Caused by:
            0: home dir is missing,
    ]
    ");
    Ok(())
}

#[test]
fn native_store_uses_the_configured_lock_timeout() -> TestResult {
    use gix_lock::acquire::Fail;
    use std::time::Duration;

    for (value, expected) in [
        (None, Fail::AfterDurationWithBackoff(Duration::from_secs(1))),
        (Some("0"), Fail::Immediately),
        (Some("25"), Fail::AfterDurationWithBackoff(Duration::from_millis(25))),
        (
            Some("-1"),
            Fail::AfterDurationWithBackoff(Duration::from_secs(u64::MAX)),
        ),
    ] {
        let mut overrides = vec!["credential.helper=store".to_owned()];
        if let Some(value) = value {
            overrides.push(format!("credentialStore.lockTimeoutMS={value}"));
        }
        let repo = gix::open_opts(
            remote::repo_path("empty-core-askpass"),
            gix::open::Options::isolated().config_overrides(overrides),
        )?;
        let (cascade, _, _) = repo
            .config_snapshot()
            .credential_helpers("https://example.com".into())?;
        assert_eq!(
            cascade.programs[0].store_lock_timeout, expected,
            "native storage receives Git's configured locking policy"
        );
    }
    Ok(())
}
