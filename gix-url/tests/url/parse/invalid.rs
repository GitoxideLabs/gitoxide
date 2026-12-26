use crate::parse::parse;

fn assert_validation(input: &str, has_cause: bool) -> gix_error::Error {
    assert_validation_with_input(input, input, has_cause)
}

fn assert_validation_with_input(input: &str, diagnostic_input: &str, has_cause: bool) -> gix_error::Error {
    let err = parse(input).expect_err("the URL must be rejected");
    assert_eq!(
        err.metadata()
            .next()
            .expect("diagnostic metadata is retained")
            .get("input"),
        Some(&gix_error::MetadataValue::from(diagnostic_input.as_bytes())),
        "the rejected URL is retained unless it could contain credentials"
    );
    assert_eq!(
        err.iter_errors().count() > 1,
        has_cause,
        "cause expectation for {input:?}"
    );
    err
}

#[test]
fn malformed_urls_keep_credentials_out_of_diagnostics() {
    let mut invalid_utf8 = b"https://user:password-sentinel@example.com/".to_vec();
    invalid_utf8.push(0xff);
    for input in [
        b"https://user:password-sentinel@example.com:bad/repository".to_vec(),
        b"https://user:password-sentinel@example.com/invalid path".to_vec(),
        b"ssh://user:password-sentinel@example.com".to_vec(),
        b"file://user:password-sentinel@example.com".to_vec(),
        format!(
            "https://user:password-sentinel{}@example.com/repository",
            "x".repeat(1024)
        )
        .into_bytes(),
        invalid_utf8,
    ] {
        let error = gix_url::parse(input.as_slice()).expect_err("the URL is malformed");
        for diagnostic in [format!("{error}"), format!("{error:?}")] {
            assert!(
                !diagnostic.contains("password-sentinel"),
                "malformed URL diagnostics must not retain credentials: {diagnostic}"
            );
        }
        assert!(
            error.is_validation(),
            "redaction preserves the input-error classification"
        );
    }
}

#[test]
fn relative_path_due_to_double_colon() {
    // Note that a non-empty name before the `::` makes this a remote-helper location instead,
    // as covered by `parse::remote_helper`.
    insta::assert_debug_snapshot!(assert_validation(":://host.xz/path/to/repo.git/", true), "relative path due to double colon", @r#"
    URL can not be parsed as valid URL, input=":://host.xz/path/to/repo.git/"

    Caused by:
        0: relative URL without a base
    "#);
}

#[test]
fn ssh_missing_path() {
    insta::assert_debug_snapshot!(assert_validation("ssh://host.xz", false), "ssh missing path", @r#"URL does not specify a path to a repository, input="ssh://host.xz""#);
}

#[test]
fn scp_like_target_cannot_produce_an_ssh_port() {
    let err = assert_validation("[@5:8/]:.", false);
    assert_eq!(
        err.to_string(),
        "SCP-like target cannot specify a port, input=\"[@5:8/]:.\"",
        "a host fragment must not turn into an unserializable SCP port"
    );
}

#[test]
fn scp_missing_path() -> gix_testtools::TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only("make_baseline.sh")?;
    let baseline = std::fs::read_to_string(fixture.join("git-baseline.scp-missing-path"))?;
    let mut baseline = baseline.lines();
    let input = baseline.next().expect("the fixture records the input URL");
    let diagnostic = baseline.next().expect("the fixture records Git's diagnostic");
    assert!(
        diagnostic.starts_with("fatal: no path specified"),
        "Git rejects {input:?} for a missing repository path: {diagnostic}"
    );

    let diagnostics = [input, "user@[::1]:"].map(|input| assert_validation(input, false));
    insta::assert_debug_snapshot!(diagnostics, "SCP-like targets require a repository path", @r#"
    [
        SCP-like target does not specify a path to a repository, input="user@[::1]",
        SCP-like target does not specify a path to a repository, input="user@[::1]:",
    ]
    "#);
    Ok(())
}

#[test]
fn git_missing_path() {
    insta::assert_debug_snapshot!(assert_validation("git://host.xz", false), "git missing path", @r#"URL does not specify a path to a repository, input="git://host.xz""#);
}

#[test]
fn file_missing_path() {
    insta::assert_debug_snapshot!(assert_validation("file://", false), "file missing path", @r#"URL does not specify a path to a repository, input="file://""#);
}

#[test]
fn empty_input() {
    insta::assert_debug_snapshot!(assert_validation("", false), "empty input", @r#"local path is empty and does not specify a path to a repository, input="""#);
}

#[test]
fn file_missing_host_path_separator() {
    let mut diagnostics = Vec::new();
    for input in ["file://..", "file://.", "file://a"] {
        diagnostics.push(assert_validation(input, false));
    }
    insta::assert_debug_snapshot!(diagnostics, "file missing host path separator", @r#"
    [
        URL does not specify a path to a repository, input="file://..",
        URL does not specify a path to a repository, input="file://.",
        URL does not specify a path to a repository, input="file://a",
    ]
    "#);
}

#[test]
fn missing_port_despite_indication() {
    insta::assert_debug_snapshot!(assert_validation("ssh://host.xz:", false), "missing port despite indication", @r#"URL does not specify a path to a repository, input="ssh://host.xz:""#);
}

#[test]
fn port_zero_is_accepted_for_git_compatibility() {
    for input in [
        "ssh://host.xz:0/path",
        "ssh://[::1]:0/path",
        "git://host.xz:0/path",
        "git://[::1]:0/path",
    ] {
        let url = parse(input).expect("Git accepts port zero");
        assert_eq!(url.port, Some(0), "port zero is retained: {input}");
    }
}

#[test]
fn textual_and_overflowing_ssh_and_git_ports_are_rejected_despite_git() {
    let mut diagnostics = Vec::new();
    for input in [
        "ssh://host.xz:abc/path",
        "git://host.xz:abc/path",
        "ssh://host.xz:65536/path",
        "ssh://host.xz:99999/path",
        "git://host.xz:65536/path",
    ] {
        diagnostics.push(assert_validation(input, true));
    }
    insta::assert_debug_snapshot!(diagnostics, "textual and overflowing ssh and git ports are rejected despite git", @r#"
    [
        URL can not be parsed as valid URL, input="ssh://host.xz:abc/path"
        
        Caused by:
            0: invalid port number - must be between 1-65535,
        URL can not be parsed as valid URL, input="git://host.xz:abc/path"
        
        Caused by:
            0: invalid port number - must be between 1-65535,
        URL can not be parsed as valid URL, input="ssh://host.xz:65536/path"
        
        Caused by:
            0: invalid port number - must be between 1-65535
            1: number too large to fit in target type,
        URL can not be parsed as valid URL, input="ssh://host.xz:99999/path"
        
        Caused by:
            0: invalid port number - must be between 1-65535
            1: number too large to fit in target type,
        URL can not be parsed as valid URL, input="git://host.xz:65536/path"
        
        Caused by:
            0: invalid port number - must be between 1-65535
            1: number too large to fit in target type,
    ]
    "#);
}

#[test]
fn host_with_space() {
    let mut diagnostics = Vec::new();
    for input in [
        "http://has a space",
        "http://has a space/path",
        "https://example.com with space/path",
    ] {
        diagnostics.push(assert_validation(input, true));
    }
    insta::assert_debug_snapshot!(diagnostics, "host with space", @r#"
    [
        URL can not be parsed as valid URL, input="http://has a space"
        
        Caused by:
            0: invalid domain character,
        URL can not be parsed as valid URL, input="http://has a space/path"
        
        Caused by:
            0: invalid domain character,
        URL can not be parsed as valid URL, input="https://example.com with space/path"
        
        Caused by:
            0: invalid domain character,
    ]
    "#);
}

#[test]
fn url_with_space_in_path() {
    // Spaces in path should be rejected for http URLs per RFC 3986
    insta::assert_debug_snapshot!(assert_validation("http://example.com/ path", true), "url with space in path", @r#"
    URL can not be parsed as valid URL, input="http://example.com/ path"

    Caused by:
        0: invalid domain character
    "#);
}

#[test]
fn url_with_space_in_username() {
    // Spaces in username should be rejected for http URLs per RFC 3986
    insta::assert_debug_snapshot!(assert_validation_with_input("http://user name@example.com/path", "<redacted URL>", true), "url with space in username", @r#"
    URL can not be parsed as valid URL, input="<redacted URL>"

    Caused by:
        0: invalid domain character
    "#);
}

#[test]
fn url_with_space_in_password() {
    // Spaces in password should be rejected for http URLs per RFC 3986
    insta::assert_debug_snapshot!(assert_validation_with_input("http://user:pass word@example.com/path", "<redacted URL>", true), "url with space in password", @r#"
    URL can not be parsed as valid URL, input="<redacted URL>"

    Caused by:
        0: invalid domain character
    "#);
}

#[test]
fn whitespace_in_ssh_and_git_hosts() {
    // A host never contains whitespace, whatever the scheme (#2355). Whitespace in the user name and
    // path of such URLs is kept like Git does, see `parse::ssh`.
    for input in ["ssh://host .xz/repo", "git://ho st/repo", "ssh://[fe80::1 %eth0]/repo"] {
        assert_validation(input, true);
    }
    assert_validation_with_input("ssh://user@ho st.xz/repo", "<redacted URL>", true);
}

#[test]
fn url_with_tab_in_path() {
    // Tabs in path should be rejected for http URLs per RFC 3986
    insta::assert_debug_snapshot!(assert_validation("http://example.com/\tpath", true), "url with tab in path", @r#"
    URL can not be parsed as valid URL, input="http://example.com/\tpath"

    Caused by:
        0: invalid domain character
    "#);
}

#[test]
fn url_with_newline_in_path() {
    // Newlines in path should be rejected for http URLs per RFC 3986
    insta::assert_debug_snapshot!(assert_validation("http://example.com/\npath", true), "url with newline in path", @r#"
    URL can not be parsed as valid URL, input="http://example.com/\npath"

    Caused by:
        0: invalid domain character
    "#);
}

#[test]
fn url_with_tab_in_username() {
    // Tabs in username should be rejected for http URLs per RFC 3986
    insta::assert_debug_snapshot!(assert_validation_with_input("http://user\tname@example.com/path", "<redacted URL>", true), "url with tab in username", @r#"
    URL can not be parsed as valid URL, input="<redacted URL>"

    Caused by:
        0: invalid domain character
    "#);
}

#[test]
fn url_with_tab_in_password() {
    // Tabs in password should be rejected for http URLs per RFC 3986
    insta::assert_debug_snapshot!(assert_validation_with_input("http://user:pass\tword@example.com/path", "<redacted URL>", true), "url with tab in password", @r#"
    URL can not be parsed as valid URL, input="<redacted URL>"

    Caused by:
        0: invalid domain character
    "#);
}
