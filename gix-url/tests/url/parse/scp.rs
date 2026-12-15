use gix_url::Scheme;

#[test]
fn bracketed_host_is_found_after_a_colon_in_the_user_name() -> gix_testtools::TestResult {
    // Like Git's `host_end()`, the first `@[` anywhere opens the bracketed host, so a `:` in the user
    // name does not end it:
    //   `git fetch-pack --diag-url 'user:name@[::1]:repo'` reports `userandhost=user:name@::1`, `path=repo`.
    // Before, the host was `user` and the path `name@[::1]:repo`.
    for (input, user, host, path) in [
        ("user:name@[::1]:repo", "user:name", "::1", "repo"),
        ("user:p@ss@[2001:db8::1]:repo", "user:p@ss", "2001:db8::1", "repo"),
        ("x@y:z@[::1]:repo", "x@y:z", "::1", "repo"),
        ("user:name@[v1.x]:22:repo", "user:name", "v1.x", "22:repo"),
        ("host:foo@[bar]:x", "host:foo", "bar", "x"),
        ("[::1]:a@[::2]:repo", "[::1]:a", "::2", "repo"),
        ("a:b@[fe80::1%Eth0]:/repo", "a:b", "fe80::1%Eth0", "/repo"),
        // A slash before the first colon makes it a path; one after it is part of the user name.
        ("a:b/c@[::1]:repo", "a:b/c", "::1", "repo"),
    ] {
        let url = gix_url::parse(input)?;
        assert_eq!(url.scheme, Scheme::Ssh, "{input}");
        assert_eq!(url.user(), Some(user), "{input}");
        assert_eq!(url.host_unbracketed(), Some(host), "{input}");
        assert_eq!(url.path, path, "{input}");
        assert_eq!(gix_url::parse(url.to_bstring())?, url, "roundtrip: {input}");
    }
    Ok(())
}

#[test]
fn bracketed_host_without_a_separator_needs_a_path() -> gix_testtools::TestResult {
    //   `git fetch-pack --diag-url 'foo:bar@[baz]'` fails with "no path specified".
    let err = gix_url::parse("foo:bar@[baz]").expect_err("Git rejects this target");
    assert_eq!(
        err.to_string(),
        "SCP-like target does not specify a path to a repository, input=\"foo:bar@[baz]\""
    );
    Ok(())
}

#[test]
fn bracketed_host_search_respects_local_paths() -> gix_testtools::TestResult {
    // A slash before the first colon selects a local path, whatever follows (`a/b:user@[::1]:repo`
    // and `./a:b@[::1]:repo` are paths for Git), and so does a bracket without any colon after it.
    for input in ["a/b:user@[::1]:repo", "./a:b@[::1]:repo", "./user@[::1]", "[::1]"] {
        let url = gix_url::parse(input)?;
        assert_eq!(url.scheme, Scheme::File, "{input}");
        assert_eq!(url.host, None, "{input}");
        assert_eq!(url.path, input, "{input}");
    }
    Ok(())
}
