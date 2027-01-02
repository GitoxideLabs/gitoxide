use bstr::ByteSlice;
use gix_url::Scheme;

use crate::parse::{assert_url_roundtrip, url, url_alternate};

#[test]
fn file_path_with_protocol() -> gix_testtools::TestResult {
    Ok(assert_url_roundtrip(
        "file:///path/to/git",
        url(Scheme::File, None, None, None, b"/path/to/git"),
    )?)
}

#[test]
fn file_to_root() -> gix_testtools::TestResult {
    Ok(assert_url_roundtrip(
        "file:///",
        url(Scheme::File, None, None, None, b"/"),
    )?)
}

#[test]
fn file_path_without_protocol() -> gix_testtools::TestResult {
    Ok(assert_url_roundtrip(
        "/path/to/git",
        url_alternate(Scheme::File, None, None, None, b"/path/to/git"),
    )?)
}

#[test]
fn file_path_with_whitespace() -> gix_testtools::TestResult {
    Ok(assert_url_roundtrip(
        "/path/to/git with spaces ",
        url_alternate(Scheme::File, None, None, None, b"/path/to/git with spaces "),
    )?)
}

#[test]
fn percent_escapes_are_decoded_with_protocol_only() -> gix_testtools::TestResult {
    for (input, path) in [
        ("file:///a%20b", &b"/a b"[..]),
        ("file:///a%2520b", b"/a%20b"),
        ("file:///caf%C3%A9", "/café".as_bytes()),
        ("file:///not-utf8-%FF", b"/not-utf8-\xff"),
        ("file:///100%/%zz/%00", b"/100%/%zz/%00"),
    ] {
        let url = gix_url::parse(input)?;
        assert_eq!(url.path, path, "{input}: Git decodes well-formed, non-NUL escapes");
        assert_eq!(url.to_bstring(), input, "the original spelling is retained");
    }
    Ok(assert_url_roundtrip(
        "/a%20b",
        url_alternate(Scheme::File, None, None, None, b"/a%20b"),
    )?)
}

#[test]
fn literal_percent_signs_survive_serialization_with_protocol() -> gix_testtools::TestResult {
    let local = gix_url::parse("/a%20b")?.with_request_alternate_form(false);
    assert_eq!(local.to_bstring(), "file:///a%2520b");
    assert_eq!(gix_url::parse(local.to_bstring())?.path, local.path);

    let mut changed = gix_url::parse("file:///a%20b")?;
    changed.path = "/c%20d".into();
    assert_eq!(changed.to_bstring(), "file:///c%2520d");

    for (path, expected) in [
        (&b"/not-utf8-\xff"[..], "file:///not-utf8-%FF"),
        (b"/%\xff%4\xff", "file:///%%FF%4%FF"),
        (b"/100%/%zz/%%20", "file:///100%/%zz/%%2520"),
        ("/café".as_bytes(), "file:///café"),
    ] {
        changed.path = path.into();
        assert_eq!(changed.to_bstring(), expected, "only what is needed is encoded");
        assert_eq!(gix_url::parse(changed.to_bstring())?.path, path);
    }

    let from_parts = gix_url::Url::from_parts(Scheme::File, None, None, None, None, "/a%20b".into(), false)?;
    assert_eq!(from_parts.path, "/a%20b", "the path is data, not URL text");
    Ok(())
}

#[cfg(windows)]
#[test]
fn percent_sign_as_windows_drive_survives_serialization_with_protocol() -> gix_testtools::TestResult {
    let url = gix_url::Url::from_parts(Scheme::File, None, None, None, None, "%:/repo".into(), false)?;
    assert_eq!(url.host(), None);
    assert_eq!(url.path, "%:/repo");
    assert_eq!(gix_url::parse(url.to_bstring())?.path, "%:/repo");
    Ok(())
}

#[test]
fn no_username_expansion_for_file_paths_without_protocol() -> gix_testtools::TestResult {
    Ok(assert_url_roundtrip(
        "~/path/to/git",
        url_alternate(Scheme::File, None, None, None, b"~/path/to/git"),
    )?)
}

#[test]
fn no_username_expansion_for_file_paths_with_protocol() -> gix_testtools::TestResult {
    assert_url_roundtrip(
        "file:///~username/path/to/git",
        url(Scheme::File, None, None, None, b"/~username/path/to/git"),
    )?;
    Ok(assert_url_roundtrip(
        "file://~username/path/to/git",
        url(Scheme::File, None, "~username", None, b"/path/to/git"),
    )?)
}

#[test]
fn non_utf8_file_path_without_protocol() -> gix_testtools::TestResult {
    let url = gix_url::parse(b"/path/to\xff/git".as_bstr())?;
    assert_eq!(url, url_alternate(Scheme::File, None, None, None, b"/path/to\xff/git"));
    let url_lossless = url.to_bstring();
    assert_eq!(
        url_lossless.to_string(),
        "/path/to�/git",
        "non-unicode is made unicode safe after conversion"
    );
    assert_eq!(url_lossless, &b"/path/to\xff/git"[..], "otherwise it's lossless");
    Ok(())
}

#[test]
fn relative_file_path_without_protocol() -> gix_testtools::TestResult {
    assert_url_roundtrip(
        "../../path/to/git",
        url_alternate(Scheme::File, None, None, None, b"../../path/to/git"),
    )?;
    Ok(assert_url_roundtrip(
        "path/to/git",
        url_alternate(Scheme::File, None, None, None, b"path/to/git"),
    )?)
}

#[test]
fn shortest_possible_absolute_path() -> gix_testtools::TestResult {
    assert_url_roundtrip("/", url_alternate(Scheme::File, None, None, None, b"/"))?;
    Ok(assert_url_roundtrip(
        "file:///",
        url(Scheme::File, None, None, None, b"/"),
    )?)
}

#[test]
fn shortest_possible_relative_path() -> gix_testtools::TestResult {
    assert_url_roundtrip("a", url_alternate(Scheme::File, None, None, None, b"a"))?;
    assert_url_roundtrip("../", url_alternate(Scheme::File, None, None, None, b"../"))?;
    assert_url_roundtrip(r"..\", url_alternate(Scheme::File, None, None, None, br"..\"))?;
    assert_url_roundtrip("./", url_alternate(Scheme::File, None, None, None, b"./"))?;
    assert_url_roundtrip(".", url_alternate(Scheme::File, None, None, None, b"."))?;
    assert_url_roundtrip("..", url_alternate(Scheme::File, None, None, None, b".."))?;
    Ok(())
}

#[test]
fn no_relative_paths_if_protocol() -> gix_testtools::TestResult {
    assert_url_roundtrip("file://../", url(Scheme::File, None, "..", None, b"/"))?;
    assert_url_roundtrip("file://./", url(Scheme::File, None, ".", None, b"/"))?;
    assert_url_roundtrip("file://a/", url(Scheme::File, None, "a", None, b"/"))?;
    if cfg!(windows) {
        assert_eq!(
            gix_url::parse(r"file://.\")?,
            url(Scheme::File, None, ".", None, br"\"),
            "we are just as none-sensical as git here due to special handling."
        );
    } else {
        let err = gix_url::parse(r"file://.\").expect_err("the input must be rejected");
        insta::assert_debug_snapshot!(err, "Unix requires a forward slash after the host", @r#"URL does not specify a path to a repository, input="file://.\\""#);
    }
    Ok(())
}

#[test]
fn interior_relative_file_path_without_protocol() -> gix_testtools::TestResult {
    Ok(assert_url_roundtrip(
        "/abs/path/../../path/to/git",
        url_alternate(Scheme::File, None, None, None, b"/abs/path/../../path/to/git"),
    )?)
}

#[test]
fn url_from_relative_path_with_colon_in_name() -> gix_testtools::TestResult {
    for path in ["./weird/directory/na:me", "./user@[::1]", "[::1]"] {
        assert_url_roundtrip(path, url_alternate(Scheme::File, None, None, None, path.as_bytes()))?;
    }
    Ok(())
}

#[test]
fn virtual_drive_paths() -> gix_testtools::TestResult {
    for drive in ["1", "ä", "֍", "😀"] {
        for path in ["/repos/sub", r"\repos\sub", "repos/sub"] {
            let input = format!("{drive}:{path}");
            let expected = if cfg!(windows) {
                url_alternate(Scheme::File, None, None, None, input.as_bytes())
            } else {
                url_alternate(Scheme::Ssh, None, drive, None, path.as_bytes())
            };
            assert_url_roundtrip(&input, expected)?;
        }
    }
    Ok(())
}

#[cfg(windows)]
mod windows {
    use gix_url::Scheme;

    use crate::parse::{assert_url, assert_url_roundtrip, url, url_alternate};

    #[test]
    fn virtual_drives_with_protocol() -> gix_testtools::TestResult {
        for drive in ["1", "ä", "֍", "😀"] {
            let path = format!("{drive}:/repos/sub");
            assert_url_roundtrip(
                &format!("file://{path}"),
                url(Scheme::File, None, None, None, path.as_bytes()),
            )?;
            let actual = assert_url(
                &format!("file:///{path}"),
                url(Scheme::File, None, None, None, path.as_bytes()),
            )?;
            assert_eq!(
                actual.to_bstring(),
                format!("file://{path}"),
                "the extra slash is removed"
            );
        }
        Ok(())
    }

    #[test]
    fn reproduce_1063() -> gix_testtools::TestResult {
        let input = r"C:\Users\RUNNER~1\AppData\Local\Temp\tmp.vIa4tyjv17";
        let url_input = r"file://C:\Users\RUNNER~1\AppData\Local\Temp\tmp.vIa4tyjv17";
        assert_url(url_input, url(Scheme::File, None, None, None, input.as_bytes()))?;
        assert_url(input, url_alternate(Scheme::File, None, None, None, input.as_bytes()))?;
        Ok(())
    }

    #[test]
    fn url_from_absolute_path() -> gix_testtools::TestResult {
        // Test with a Windows path directly instead of using url::Url::from_directory_path
        assert_url(
            r"C:\users\1\",
            url_alternate(Scheme::File, None, None, None, br"C:\users\1\"),
        )?;
        // A special hack to support URLs on windows that are prefixed with `/` even though absolute.
        let url = assert_url("file:///c:/users/2", url(Scheme::File, None, None, None, b"c:/users/2"))?;
        assert_eq!(url.to_bstring(), "file://c:/users/2");
        Ok(())
    }

    #[test]
    fn file_path_without_protocol() -> gix_testtools::TestResult {
        Ok(assert_url_roundtrip(
            "x:/path/to/git",
            url_alternate(Scheme::File, None, None, None, b"x:/path/to/git"),
        )?)
    }

    #[test]
    fn drive_paths_with_bracketed_directory_names_stay_local() -> gix_testtools::TestResult {
        for path in [
            "C:/repos/team@[archive]/repo.git",
            r"C:\repos\team@[archive]\repo.git",
            "C:repos/team@[archive]/repo.git",
        ] {
            let bare = url_alternate(Scheme::File, None, None, None, path.as_bytes());
            assert_url_roundtrip(path, bare.clone())?;
            let file_url = assert_url(
                &format!("file://{path}"),
                url(Scheme::File, None, None, None, path.as_bytes()),
            )?;
            assert_eq!(
                gix_url::Url::from_parts(Scheme::File, None, None, None, None, file_url.path, true)?,
                bare,
                "the local transport must be able to reparse the file URL's path"
            );
        }
        Ok(())
    }

    #[test]
    fn file_path_with_backslashes_without_protocol() -> gix_testtools::TestResult {
        Ok(assert_url_roundtrip(
            r"x:\path\to\git",
            url_alternate(Scheme::File, None, None, None, br"x:\path\to\git"),
        )?)
    }

    #[test]
    fn file_path_with_protocol() -> gix_testtools::TestResult {
        Ok(assert_url_roundtrip(
            "file://x:/path/to/git",
            url(Scheme::File, None, None, None, b"x:/path/to/git"),
        )?)
    }
}

#[cfg(not(windows))]
mod unix {
    use gix_url::Scheme;

    use crate::parse::{assert_url_roundtrip, url, url_alternate};

    #[test]
    fn url_from_absolute_path() -> gix_testtools::TestResult {
        // Test with a simple file path instead of using url::Url::from_directory_path
        Ok(assert_url_roundtrip(
            "/users/foo/",
            url_alternate(Scheme::File, None, None, None, b"/users/foo/"),
        )?)
    }

    #[test]
    fn file_path_without_protocol() -> gix_testtools::TestResult {
        Ok(assert_url_roundtrip(
            "x:/path/to/git",
            url_alternate(Scheme::Ssh, None, "x", None, b"/path/to/git"),
        )?)
    }

    #[test]
    fn file_path_with_backslashes_without_protocol() -> gix_testtools::TestResult {
        Ok(assert_url_roundtrip(
            r"x:\path\to\git",
            url_alternate(Scheme::Ssh, None, "x", None, br"\path\to\git"),
        )?)
    }

    #[test]
    fn file_path_with_protocol() -> gix_testtools::TestResult {
        Ok(assert_url_roundtrip(
            "file://x:/path/to/git",
            url(Scheme::File, None, "x:", None, b"/path/to/git"),
        )?)
    }

    #[test]
    fn file_url_with_ipv6_and_user() -> gix_testtools::TestResult {
        Ok(assert_url_roundtrip(
            "file://User@[::1]/repo",
            gix_url::Url::from_parts(
                Scheme::File,
                Some("User".into()),
                None,
                Some("[::1]".into()),
                None,
                b"/repo".into(),
                false,
            )?,
        )?)
    }

    #[test]
    fn file_url_with_ipv6() -> gix_testtools::TestResult {
        Ok(assert_url_roundtrip(
            "file://[::1]/repo",
            url(Scheme::File, None, "[::1]", None, b"/repo"),
        )?)
    }
}
