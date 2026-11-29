use gix_testtools::TestResult;
use std::path::Path;

use gix_discover::parse;

#[test]
fn valid() -> TestResult {
    assert_eq!(parse::gitdir(b"gitdir: a")?, Path::new("a"));
    assert_eq!(parse::gitdir(b"gitdir: relative/path")?, Path::new("relative/path"));
    assert_eq!(parse::gitdir(b"gitdir: ./relative/path")?, Path::new("./relative/path"));
    assert_eq!(parse::gitdir(b"gitdir: /absolute/path\n")?, Path::new("/absolute/path"));
    assert_eq!(
        parse::gitdir(b"gitdir: C:/hello/there\r\n")?,
        Path::new("C:/hello/there")
    );
    for name in ["relative/space ", "relative/nbsp\u{a0}", "relative/tab\t", " "] {
        let contents = format!("gitdir: {name}\r\n\r");
        assert_eq!(
            parse::gitdir(contents.as_bytes())?,
            Path::new(name),
            "a gitfile removes only trailing CR and LF"
        );
    }

    Ok(())
}

#[test]
fn invalid() {
    let mut error_snapshots = Vec::new();
    for (input, reason) in [
        (b"gitdir:".as_slice(), "missing prefix"),
        (b"bogus: foo".as_slice(), "invalid prefix"),
        (b"gitdir: ".as_slice(), "empty path"),
        (b"gitdir: \r\n".as_slice(), "empty path after removing CR and LF"),
    ] {
        let err = parse::gitdir(input).expect_err(reason);
        assert_eq!(
            err.metadata().find_map(|values| values.get("input")),
            Some(&gix_error::MetadataValue::Bytes(input.into())),
            "{reason}"
        );
        error_snapshots.push(gix_testtools::redact_debug_snapshot(&(err), &[]));
    }
    insta::assert_debug_snapshot!(error_snapshots, "invalid", @r#"
    [
        Format should be 'gitdir: <path>', but got, input="gitdir:",
        Format should be 'gitdir: <path>', but got, input="bogus: foo",
        Format should be 'gitdir: <path>', but got, input="gitdir: ",
        Format should be 'gitdir: <path>', but got, input="gitdir: \r\n",
    ]
    "#);
}
