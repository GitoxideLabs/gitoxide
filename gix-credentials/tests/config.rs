use bstr::ByteSlice;
use gix_credentials::config::UrlMatcher;
use gix_testtools::TestResult;

#[test]
fn matches_credential_sections_like_git() -> TestResult {
    // Use a Git release that includes host escaping in credential_format().
    let Some(base) =
        gix_testtools::scripted_fixture_read_only_with_git_version("make_config_baseline.sh", |version| {
            version >= (2, 48, 0)
        })?
    else {
        return Ok(());
    };
    let baseline = std::fs::read(base.join("baseline.git"))?;
    assert!(!baseline.is_empty(), "Git recorded credential match results");
    for line in baseline.lines() {
        let mut fields = line.split(|&b| b == b'\t');
        let mode = fields.next().expect("lookup mode");
        let input = fields.next().expect("lookup URL").as_bstr();
        let pattern = fields.next().expect("credential pattern").as_bstr();
        let expected = match fields.next() {
            Some(b"matched") => true,
            Some(b"missed") => false,
            other => panic!("unexpected Git result {other:?} for {pattern:?} against {input:?}"),
        };
        assert!(matches!(mode, b"both" | b"raw"), "unexpected lookup mode {mode:?}");
        assert_eq!(
            UrlMatcher::from_url(input)?.matches(pattern),
            expected,
            "raw: {pattern:?} against {input:?}"
        );
        if mode == b"both" {
            let lookup = UrlMatcher::new(&gix_url::parse(input)?)?;
            assert_eq!(
                lookup.matches(pattern),
                expected,
                "transport: {pattern:?} against {input:?}"
            );
        }
    }
    Ok(())
}

#[test]
fn configured_username_only_changes_literal_matches() -> TestResult {
    let mut lookup = UrlMatcher::from_url(b"ssh://example.com/repo".as_bstr())?;
    let normal = b"SSH://configured@EXAMPLE.COM/repo".as_bstr();
    let literal = b"ssh://configured@%65xample.com/repo".as_bstr();
    assert!(!lookup.matches(normal), "there was no username in the original lookup");
    assert!(!lookup.matches(literal), "the literal fallback has no username yet");

    lookup.set_username("configured");
    assert!(!lookup.matches(normal), "the normalized lookup still has no username");
    assert!(
        lookup.matches(literal),
        "the literal fallback uses the configured username"
    );

    Ok(())
}
