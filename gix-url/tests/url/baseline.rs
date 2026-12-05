use bstr::ByteSlice;

#[test]
fn parse_remote_helpers_like_git() -> gix_testtools::TestResult {
    let base = gix_testtools::scripted_fixture_read_only("make_baseline.sh")?;
    let baseline = std::fs::read(base.join("git-baseline.remote-helper"))?;
    let mut count = 0;
    for line in baseline.lines() {
        let mut fields = line.split(|b| b == &b'\t');
        let helper = fields.next().expect("helper name is recorded");
        let input = fields.next().expect("original URL is recorded");
        let address = fields.next().expect("remote-helper address is recorded");
        assert!(fields.next().is_none(), "the helper receives exactly two arguments");

        let actual = gix_url::parse(input)?;
        let helper = helper.to_str()?.to_owned();
        assert_eq!(
            actual.scheme,
            if input.starts_with_str("ext::") {
                gix_url::Scheme::Ext
            } else if input.contains_str("::") {
                gix_url::Scheme::Helper(helper)
            } else {
                gix_url::Scheme::HelperUrl(helper)
            }
        );
        if input.contains_str("::") {
            assert_eq!(actual.path, address);
            assert_eq!(actual.to_bstring(), input, "remote-helper form roundtrips exactly");
        } else {
            assert_eq!(
                gix_url::parse(actual.to_bstring())?.scheme,
                actual.scheme,
                "Git's case-sensitive helper name survives serialization"
            );
        }
        count += 1;
    }
    assert_eq!(count, 28, "all helper, address and syntax combinations ran");
    Ok(())
}

#[test]
fn bracketed_scp_deviations_from_git() -> gix_testtools::TestResult {
    use std::fmt::Write;

    let base = gix_testtools::scripted_fixture_read_only("make_baseline.sh")?;
    let baseline = std::fs::read_to_string(base.join("git-baseline.scp-deviations"))?.replace("\r\n", "\n");
    let mut comparison = String::new();
    for record in baseline.trim_end().split("\n\n") {
        let (input, git) = record
            .split_once('\n')
            .expect("the fixture records the URL and Git's result");
        writeln!(comparison, "{input:?}\n{git}")?;
        match gix_url::parse(input) {
            Ok(url) => writeln!(comparison, "Gitoxide: {:?}, path={:?}\n", url.scheme, url.path)?,
            Err(err) => writeln!(comparison, "Gitoxide: {err:#?}\n")?,
        }
    }
    insta::assert_snapshot!(comparison.trim_end(), "Known differences in bracketed SCP and local paths", @r#"
    "./user@[::1]"
    Diag: url=./user@[::1]
    Diag: protocol=file
    Diag: hostandport=./user@[::1
    Diag: path=]
    Git exit: 0
    Gitoxide: File, path="./user@[::1]"

    "[::1]"
    fatal: no path specified; see 'git help pull' for valid url syntax
    Git exit: 128
    Gitoxide: File, path="[::1]"

    "user@[::1]:"
    Diag: url=user@[::1]:
    Diag: protocol=ssh
    Diag: userandhost=user@::1
    Diag: port=NONE
    Diag: path=
    Git exit: 0
    Gitoxide: SCP-like target does not specify a path to a repository, input="user@[::1]:"
    "#);
    Ok(())
}

#[test]
fn normalize_http_host_case_like_git_url_matching() -> gix_testtools::TestResult {
    let base = gix_testtools::scripted_fixture_read_only("make_baseline.sh")?;
    let baseline = std::fs::read(base.join("git-baseline.http-host-case"))?;
    assert_eq!(baseline.lines().count(), 4, "Git matched every mixed-case HTTP(S) URL");
    for line in baseline.lines() {
        let (input, matched_url) = line
            .split_once_str(b"\t")
            .expect("the fixture records the input and its matched canonical URL");
        assert_eq!(
            gix_url::parse(input)?.to_bstring(),
            matched_url,
            "the parsed URL serializes to the canonical URL matched by Git: {input:?}"
        );
    }
    Ok(())
}

#[test]
fn match_urls_like_git_config() -> gix_testtools::TestResult {
    use gix_url::matching::{Pattern, Url};

    let base = gix_testtools::scripted_fixture_read_only("make_baseline.sh")?;
    let baseline = std::fs::read(base.join("git-baseline.urlmatch"))?;
    assert!(!baseline.is_empty(), "Git recorded URL matching results");
    for line in baseline.lines() {
        let mut fields = line.split(|b| *b == b'\t');
        let pattern = fields.next().expect("the pattern is recorded").as_bstr();
        let input = fields.next().expect("the URL is recorded").as_bstr();
        let outcome = fields.next().expect("Git's result is recorded");
        assert!(fields.next().is_none(), "exactly three fields were recorded");

        let url = Url::parse(input)?;
        match outcome {
            b"matched" | b"no-match" => assert_eq!(
                Pattern::parse(pattern)?.matches(&url),
                outcome == b"matched",
                "matching {pattern:?} against {input:?} should agree with Git"
            ),
            b"fallback" => assert!(
                Pattern::parse(pattern).is_err(),
                "reject the non-normalizable pattern {pattern:?} so callers can apply their own fallback"
            ),
            _ => panic!("unrecognized Git result: {outcome:?}"),
        }
    }
    Ok(())
}

#[test]
fn rank_url_matches_like_git_config() -> gix_testtools::TestResult {
    use gix_url::matching::{Pattern, Url};

    let base = gix_testtools::scripted_fixture_read_only("make_baseline.sh")?;
    let baseline = std::fs::read(base.join("git-baseline.urlmatch-specificity"))?;
    assert!(!baseline.is_empty(), "Git recorded URL match winners");
    for line in baseline.lines() {
        let mut fields = line.split(|b| *b == b'\t').map(ByteSlice::as_bstr);
        let case = fields.next().expect("the case name is recorded");
        let input = fields.next().expect("the URL is recorded");
        let expected: usize = fields
            .next()
            .expect("Git's winning position is recorded")
            .to_str()?
            .parse()?;
        let url = Url::parse(input)?;
        let mut best = None;
        for (index, pattern) in fields.enumerate() {
            let score = if pattern == "-" {
                None // Unscoped entries apply, but rank below any scoped match.
            } else {
                let Some(score) = Pattern::parse(pattern)?.match_score(&url) else {
                    continue;
                };
                Some(score)
            };
            if best.is_none_or(|(_, previous)| score >= previous) {
                best = Some((index, score));
            }
        }
        assert_eq!(
            best.map(|(index, _)| index),
            Some(expected),
            "the best match for {input:?} in {case:?} should agree with Git"
        );
    }
    Ok(())
}

#[test]
fn matching_urls_require_literal_unescaped_hosts() {
    use gix_url::matching::Url;

    for input in [
        "https://ex%61mple.test/repo",
        "https://ex+ample.test/repo",
        "https://*.test/repo",
    ] {
        assert!(Url::parse(input).is_err(), "not a literal host: {input:?}");
    }
}

#[test]
fn parse_and_compare_baseline_urls() {
    let mut passed = 0;
    let mut failed = 0;
    let mut expected_failures = 0;
    let total = baseline::URLS.len();
    assert_ne!(
        total, 0,
        "baseline must contain expectations (431 on Unix at this time just FYI)"
    );

    for (url, expected) in baseline::URLS.iter() {
        if baseline::is_expected_failure_on_windows(url) {
            expected_failures += 1;
            continue;
        }

        let result = std::panic::catch_unwind(|| {
            let actual = gix_url::parse(url).expect("url should parse successfully");
            assert_urls_equal(expected, &actual);

            let url_serialized_again = actual.to_bstring();
            let roundtrip = gix_url::parse(&url_serialized_again).unwrap_or_else(|e| {
                panic!("roundtrip should work for original '{url}', serialized to '{url_serialized_again}': {e}")
            });
            assert_eq!(roundtrip, actual, "roundtrip failed for url: {url}");
        });

        match result {
            Ok(_) => passed += 1,
            Err(e) => {
                failed += 1;
                let msg = if let Some(&s) = e.downcast_ref::<&str>() {
                    s.to_string()
                } else if let Some(s) = e.downcast_ref::<String>() {
                    s.clone()
                } else {
                    format!("{e:?}")
                };
                println!("FAILED: {url}\n  {msg}");
            }
        }
    }

    println!(
        "\nBaseline tests: {passed}/{total} passed, {failed} failed, {expected_failures} expected failures (skipped)"
    );
    assert_eq!(failed, 0, "{failed} baseline test(s) failed");
}

fn assert_urls_equal(expected: &baseline::GitDiagUrl<'_>, actual: &gix_url::Url) {
    assert_eq!(
        actual.scheme,
        gix_url::Scheme::from(expected.protocol.to_str().unwrap()),
    );

    match expected.host {
        baseline::GitDiagHost::NonSsh { host_and_port } => match host_and_port {
            Some(expected_host_and_port) if !expected_host_and_port.is_empty() => {
                assert!(actual.host().is_some());

                let mut actual_host_and_port = String::new();
                if let Some(user) = actual.user() {
                    actual_host_and_port.push_str(user);
                    actual_host_and_port.push('@');
                }

                actual_host_and_port.push_str(actual.host().unwrap());

                if let Some(port) = actual.port {
                    actual_host_and_port.push(':');
                    actual_host_and_port.push_str(&port.to_string());
                }

                assert_eq!(actual_host_and_port, expected_host_and_port);
            }
            _ => {
                assert!(actual.host().is_none());
                assert!(actual.port.is_none());
            }
        },
        baseline::GitDiagHost::Ssh { user_and_host, port } => {
            match user_and_host {
                Some(expected_user_and_host) => {
                    assert!(actual.host().is_some());

                    let mut actual_user_and_host = String::new();
                    if let Some(user) = actual.user() {
                        actual_user_and_host.push_str(user);
                        actual_user_and_host.push('@');
                    }
                    // Git's --diag-url reports the SSH command destination without IPv6 brackets,
                    // whereas the stored URL host retains them for lossless serialization.
                    actual_user_and_host.push_str(
                        actual
                            .host_unbracketed()
                            .expect("SSH command destinations include a host"),
                    );

                    assert_eq!(
                        actual_user_and_host, expected_user_and_host,
                        "the bare SSH command destination matches Git's diagnostic"
                    );
                }
                None => {
                    assert!(actual.host().is_none());
                    assert!(actual.user().is_none());
                }
            }
            assert_eq!(actual.port.map(|p| p.to_string()), port.map(ToString::to_string));
        }
    }

    if matches!(actual.scheme, gix_url::Scheme::Http | gix_url::Scheme::Https) {
        let path = actual.path.strip_prefix(b"/").unwrap_or(&actual.path);
        let path = path.strip_suffix(b"/").unwrap_or(path);
        assert_eq!(path, expected.path.unwrap_or_default());
    } else {
        assert_eq!(actual.path, expected.path.unwrap_or_default());
    }
}

#[expect(clippy::module_inception)]
mod baseline {
    use bstr::{BStr, BString, ByteSlice};
    use std::sync::LazyLock;

    pub enum Kind {
        Unix,
        Windows,
    }

    impl Kind {
        pub const fn new() -> Self {
            if cfg!(windows) { Kind::Windows } else { Kind::Unix }
        }

        pub fn extension(&self) -> &'static str {
            match self {
                Kind::Unix => "unix",
                Kind::Windows => "windows",
            }
        }
    }

    static BASELINE: LazyLock<BString> = LazyLock::new(|| {
        let base = gix_testtools::scripted_fixture_read_only("make_baseline.sh").unwrap();
        std::fs::read(base.join(format!("git-baseline.{}", Kind::new().extension())))
            .expect("fixture file exists")
            .into()
    });

    pub static URLS: LazyLock<Vec<(&'static BStr, GitDiagUrl<'static>)>> = LazyLock::new(|| {
        let mut out = Vec::new();

        let blocks = BASELINE
            .split(|c| c == &b';')
            .filter(|block| !block.is_empty())
            .map(ByteSlice::trim);

        for block in blocks {
            let (url, diag_url) = GitDiagUrl::parse(block.as_bstr());
            out.push((url, diag_url));
        }
        out
    });

    /// Known failures caused by Windows-specific `file://` host and path interpretation.
    pub fn is_expected_failure_on_windows(url: &BStr) -> bool {
        #[cfg(windows)]
        {
            const EXPECTED_FAILURES: &[&str] = &[
                "file://host/repo",
                "file://localhost/repo",
                "file://[::1]/repo",
                "file://User@[::1]/repo",
                "file://User@[::1]/~repo",
                "file://User@[::1]/re:po",
                "file://User@[::1]/~re:po",
                "file://User@[::1]/re/po",
                "file://User@[::1]/~re/po",
            ];
            EXPECTED_FAILURES.iter().any(|&expected| url == expected)
        }
        #[cfg(not(windows))]
        {
            let _ = url;
            false
        }
    }

    #[derive(Debug)]
    pub struct GitDiagUrl<'a> {
        pub protocol: &'a BStr,
        pub host: GitDiagHost<'a>,
        pub path: Option<&'a BStr>,
    }

    impl GitDiagUrl<'_> {
        /// Parses the given string into a [GitDiagUrl] according to the format
        /// specified in [Git's `connect.c`][git_src].
        ///
        /// [git_src]: https://github.com/git/git/blob/bcb6cae2966cc407ca1afc77413b3ef11103c175/connect.c#L1415
        fn parse(diag_url: &BStr) -> (&'_ BStr, GitDiagUrl<'_>) {
            fn null_is_none(input: &BStr) -> Option<&BStr> {
                if input == "NULL" || input == "NONE" {
                    None
                } else {
                    Some(input)
                }
            }
            let mut lines = diag_url.lines().map(ByteSlice::trim);
            let mut next_attr = |name: &str| {
                lines
                    .next()
                    .expect("well-known format")
                    .strip_prefix(format!("Diag: {name}=").as_bytes())
                    .expect("attribute is at the correct location")
                    .as_bstr()
            };

            let url = next_attr("url");
            let protocol = next_attr("protocol");

            let host = if protocol == "ssh" {
                let user_and_host = next_attr("userandhost");
                let port = next_attr("port");
                GitDiagHost::Ssh {
                    user_and_host: null_is_none(user_and_host),
                    port: null_is_none(port),
                }
            } else {
                let host_and_port = next_attr("hostandport");
                GitDiagHost::NonSsh {
                    host_and_port: null_is_none(host_and_port),
                }
            };

            let path = next_attr("path");
            assert!(lines.next().is_none(), "we consume everything");
            (
                url,
                GitDiagUrl {
                    protocol,
                    host,
                    path: null_is_none(path),
                },
            )
        }
    }

    #[derive(Debug)]
    pub enum GitDiagHost<'a> {
        NonSsh {
            host_and_port: Option<&'a BStr>,
        },
        Ssh {
            user_and_host: Option<&'a BStr>,
            port: Option<&'a BStr>,
        },
    }
}
