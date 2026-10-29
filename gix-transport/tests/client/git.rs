use crate::TestResult;
#[cfg(feature = "blocking-client")]
use std::io::{BufRead, Write};
use std::{ops::Deref, sync::Arc};

use bstr::ByteSlice;
#[cfg(all(feature = "async-client", not(feature = "blocking-client")))]
use futures_lite::{AsyncBufReadExt, AsyncWriteExt, StreamExt};
#[cfg(all(feature = "async-client", not(feature = "blocking-client")))]
use gix_transport::client::{
    async_io::{Transport, TransportV2Ext},
    git::async_io::Connection,
};
#[cfg(feature = "blocking-client")]
use gix_transport::client::{
    blocking_io::{Transport, TransportV2Ext},
    git::blocking_io::Connection,
};
use gix_transport::{
    Protocol, Service, client,
    client::{TransportWithoutIO, git},
};
use parking_lot::Mutex;

use crate::fixture_bytes;

#[cfg(any(feature = "blocking-client", feature = "async-std"))]
mod connect {
    use gix_testtools::TestResult;
    #[cfg(all(feature = "async-client", not(feature = "blocking-client")))]
    use gix_transport::client::async_io::connect::connect;
    #[cfg(feature = "blocking-client")]
    use gix_transport::client::blocking_io::connect::connect;

    #[crate::bisync::bisync]
    #[cfg_attr(feature = "blocking-client", test)]
    #[cfg_attr(all(feature = "async-client", not(feature = "blocking-client")), async_std::test)]
    async fn unused_url_components_are_validation_failures() -> TestResult {
        let urls = [
            gix_url::parse("git://user:password-sentinel@host/repo")?,
            #[cfg(feature = "blocking-client")]
            {
                let mut url = gix_url::parse("file:///repo")?;
                url.host = Some("host".into());
                url.user = Some("user".into());
                url.password = Some("password-sentinel".into());
                url.port = Some(123);
                url
            },
        ];
        for url in urls {
            let expected = format!(
                "The URL contains authority information that would not be used by the {} protocol",
                url.scheme
            );
            let err = connect(url, Default::default())
                .await
                .err()
                .expect("unused URL fields must be rejected before connecting");
            assert!(err.is_validation(), "the caller supplied unusable URL fields");
            for diagnostic in [format!("{err}"), format!("{err:?}")] {
                assert!(
                    !diagnostic.contains("password-sentinel"),
                    "unused URL fields must not expose passwords: {diagnostic}"
                );
            }

            assert_eq!(
                err.to_string(),
                expected,
                "the diagnostic identifies the unusable authority information"
            );
        }
        Ok(())
    }

    #[cfg(feature = "blocking-client")]
    #[test]
    fn unsupported_ssh_schemes_keep_url_passwords_private() -> TestResult {
        let url = gix_url::parse("https://user:password-sentinel@example.com/repository")?;
        let err = gix_transport::client::blocking_io::ssh::connect(
            url,
            gix_transport::Protocol::V1,
            Default::default(),
            false,
        )
        .err()
        .expect("SSH rejects an HTTPS URL before starting a process");
        for diagnostic in [format!("{err}"), format!("{err:?}")] {
            assert!(
                !diagnostic.contains("password-sentinel"),
                "SSH errors must not expose URL passwords: {diagnostic}"
            );
        }
        assert!(gix_error::Error::from_error(err).is_unsupported());
        Ok(())
    }

    #[crate::bisync::bisync]
    #[cfg_attr(feature = "blocking-client", test)]
    #[cfg_attr(all(feature = "async-client", not(feature = "blocking-client")), async_std::test)]
    async fn unsupported_schemes_are_classified() -> TestResult {
        for url in [
            "ext::helper",
            "custom::repo",
            "custom://host/repo",
            #[cfg(not(feature = "blocking-client"))]
            "file:///repo",
            #[cfg(not(feature = "blocking-client"))]
            "ssh://host/repo",
            #[cfg(not(feature = "blocking-client"))]
            "http://host/repo",
            #[cfg(not(feature = "blocking-client"))]
            "https://host/repo",
        ] {
            let url = gix_url::parse(url)?;
            let expected = format!("The '{}' protocol is currently unsupported", url.scheme);
            let err = connect(url, Default::default())
                .await
                .err()
                .expect("the URL uses an unsupported but valid protocol");
            assert!(
                err.is_unsupported(),
                "an unsupported transport is neither malformed peer data nor invalid caller input"
            );
            assert_eq!(
                err.to_string(),
                expected,
                "the unsupported-protocol diagnostic is retained"
            );
        }
        Ok(())
    }

    #[cfg(all(
        feature = "blocking-client",
        not(any(feature = "http-client-curl", feature = "http-client-reqwest"))
    ))]
    #[test]
    fn unavailable_http_backends_are_unsupported() -> TestResult {
        for scheme in ["http", "https"] {
            let url = format!("{scheme}://host/repo");
            let err = connect(url.as_str(), Default::default())
                .err()
                .expect("no HTTP backend was compiled in");
            assert!(
                err.is_unsupported(),
                "a missing build feature does not invalidate the URL"
            );
            assert_eq!(
                err.to_string(),
                format!(
                    "'{scheme}' is not compiled in. Compile with the 'http-client-curl' or 'http-client-reqwest' cargo feature"
                ),
                "the missing-feature diagnostic is retained"
            );
        }
        Ok(())
    }
}

#[cfg(any(feature = "blocking-client", feature = "async-std"))]
#[crate::bisync::bisync]
#[cfg_attr(feature = "blocking-client", test)]
#[cfg_attr(all(feature = "async-client", not(feature = "blocking-client")), async_std::test)]
async fn ipv6_address_in_brackets_is_connected_to() -> TestResult {
    #[cfg(all(feature = "async-client", not(feature = "blocking-client")))]
    use client::async_io::connect::connect;
    #[cfg(feature = "blocking-client")]
    use client::blocking_io::connect::connect;

    #[cfg(feature = "blocking-client")]
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let Ok(listener) = std::net::TcpListener::bind(("::1", 0)) else {
        // This host has no IPv6 loopback address to test with.
        return Ok(());
    };
    let port = listener.local_addr()?.port();
    let url = format!("git://[::1]:{port}/repo.git");
    connect(url.as_str(), Default::default()).await?;
    assert!(
        listener.accept().is_ok(),
        "the IPv6 address is resolved without its brackets, like Git does"
    );

    #[cfg(feature = "blocking-client")]
    git::blocking_io::connect("::1", "/repo.git".into(), Protocol::V1, Some(port), false)?;
    #[cfg(all(feature = "async-client", not(feature = "blocking-client")))]
    Connection::new_tcp("::1", Some(port), "/repo.git".into(), Protocol::V1, false).await?;
    assert!(
        listener.accept().is_ok(),
        "raw connectors continue to accept a bare IPv6 address with a separate port"
    );
    Ok(())
}
#[cfg(any(feature = "blocking-client", feature = "async-std"))]
#[crate::bisync::bisync]
#[cfg_attr(feature = "blocking-client", test)]
#[cfg_attr(all(feature = "async-client", not(feature = "blocking-client")), async_std::test)]
async fn refused_connections_remain_retryable() -> TestResult {
    #[cfg(all(feature = "async-client", not(feature = "blocking-client")))]
    use client::async_io::connect::connect;
    #[cfg(feature = "blocking-client")]
    use client::blocking_io::connect::connect;

    let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
    let port = listener.local_addr()?.port();
    drop(listener);
    let url = format!("git://127.0.0.1:{port}/repo.git");
    let err = connect(url.as_str(), Default::default())
        .await
        .err()
        .expect("the local port has no listener");
    if cfg!(feature = "blocking-client") {
        insta::assert_debug_snapshot!(gix_testtools::redact_debug_snapshot(&err, &[(&port.to_string(), "<port>")]), "a refused connection retains the endpoint and I/O cause", @"
        connection failed

        Caused by:
            0: Could not connect to git server
            1: ConnectionRefused
        ");
    } else {
        insta::assert_debug_snapshot!(gix_testtools::redact_debug_snapshot(&err, &[(&port.to_string(), "<port>")]), "a refused connection retains the endpoint and I/O cause", @"
        connection failed

        Caused by:
            0: An IO error occurred when talking to the server
            1: ConnectionRefused
        ");
    }
    assert_eq!(
        err.downcast_any_ref::<std::io::Error>()
            .expect("retain the connection failure")
            .kind(),
        std::io::ErrorKind::ConnectionRefused,
        "the test must exercise a refused connection"
    );
    assert!(err.can_retry_lenient(), "a refused connection can succeed on retry");
    assert!(
        !err.is_corrupted() && !err.is_validation(),
        "connection errors retain their native I/O meaning"
    );
    Ok(())
}

#[crate::bisync::bisync]
#[cfg_attr(feature = "blocking-client", test)]
#[cfg_attr(all(feature = "async-client", not(feature = "blocking-client")), async_std::test)]
async fn handshake_v1_and_request() -> TestResult {
    let baseline = super::transport_baseline::v1()?;
    let hash_name = baseline.hash.to_string();
    assert_eq!(
        baseline.commit_id_hex.len(),
        baseline.hash.len_in_hex(),
        "Git generated an ID in the selected object format"
    );
    let mut out = Vec::new();
    let server_response = &baseline.response;
    let c = Connection::new(
        server_response.as_slice(),
        &mut out,
        Protocol::V1,
        "/foo.git",
        Some(("example.org", None)),
        git::ConnectMode::Daemon,
        false,
    );
    assert!(
        c.connection_persists_across_multiple_requests(),
        "tcp connections are stateful"
    );
    let c = c.custom_url(Some("anything".into()));
    assert_eq!(c.to_url().as_ref(), "anything");
    let mut c = c.custom_url(None);
    assert_eq!(c.to_url().as_ref(), "file:///foo.git");
    let mut res = c.handshake(Service::UploadPack, &[]).await?;
    assert_eq!(res.actual_protocol, Protocol::V1);
    for capability in [
        "multi_ack",
        "thin-pack",
        "side-band",
        "side-band-64k",
        "ofs-delta",
        "shallow",
        "deepen-since",
        "deepen-not",
        "deepen-relative",
        "no-progress",
        "include-tag",
        "multi_ack_detailed",
        "agent",
    ] {
        assert!(res.capabilities.contains(capability), "Git advertises {capability}");
    }
    assert!(
        res.capabilities
            .capability("object-format")
            .expect("Git advertises its object format")
            .supports(&hash_name)
            .expect("object-format has a value"),
        "the handshake surfaces the selected object format"
    );
    assert!(
        res.capabilities
            .capability("symref")
            .expect("Git advertises the HEAD symref")
            .supports("HEAD:refs/heads/main")
            .expect("symref has a value"),
        "HEAD refers to the fixture's main branch"
    );
    let mut lines = res.refs.as_mut().expect("v1 protocol provides refs").lines();
    let mut refs = Vec::new();
    // needed in async version of test
    while let Some(line) = lines.next().await {
        refs.push(line?);
    }
    // needed for non-async version
    drop(lines);

    assert_eq!(
        refs,
        vec![
            format!("{} HEAD", baseline.commit_id_hex),
            format!("{} refs/heads/main", baseline.commit_id_hex)
        ],
        "the advertised refs match the independently recorded Git commit"
    );
    drop(res);

    let want = format!(
        "want {} side-band-64k ofs-delta object-format={hash_name}",
        baseline.commit_id_hex
    );
    let mut want_packet = Vec::new();
    super::transport_baseline::packet(&mut want_packet, &want);
    let mut writer = c.request(client::WriteMode::Binary, client::MessageKind::Flush, false)?;
    writer.write_all(format!("{want}\n").as_bytes()).await?;
    // Calling `into_read()` causes the connection to send the configured flush packet. In this
    // exchange, the `want` request does not produce a response we can consume.
    drop(writer.into_read().await?);

    let writer = c.request(
        client::WriteMode::OneLfTerminatedLinePerWriteCall,
        client::MessageKind::Text(b"done"),
        false,
    )?;

    // Calling `into_read()` causes the connection to send the configured LF-terminated done
    // packet. Git responds with `NAK`, followed by the sideband pack.
    let mut reader = writer.into_read().await?;
    let mut nak_line = String::new();
    reader.read_line(&mut nak_line).await?;
    assert_eq!(nak_line, "NAK\n", "Git has no common objects to acknowledge");
    let messages = Arc::new(Mutex::new(Vec::<String>::new()));
    reader.set_progress_handler(Some(Box::new({
        let sb = messages.clone();
        move |is_err, data| {
            assert!(!is_err);
            sb.deref()
                .lock()
                .push(std::str::from_utf8(data).expect("valid utf8").to_owned());
            std::ops::ControlFlow::Continue(())
        }
    })));

    #[cfg(all(feature = "async-client", not(feature = "blocking-client")))]
    let reader = futures_lite::io::BlockOn::new(reader);
    use gix_pack::data::input;
    let entries = gix_pack::data::input::BytesToEntriesIter::new_from_header(
        reader,
        input::Mode::Verify,
        input::EntryDataMode::Crc32,
        baseline.hash,
    )?;
    let mut object_count = 0;
    for entry in entries {
        entry?;
        object_count += 1;
    }
    assert_eq!(
        object_count, baseline.object_count,
        "all fetched objects and the pack checksum verify"
    );

    let sidebands = Arc::try_unwrap(messages).expect("no other handle").into_inner();
    assert!(
        !sidebands.is_empty(),
        "Git sends progress alongside the pack (but it's not deterministic enough)"
    );

    let mut expected = b"002egit-upload-pack /foo.git\x00host=example.org\x00".to_vec();
    expected.extend(&want_packet);
    expected.extend(b"00000009done\n");
    assert_eq!(
        out.as_slice().as_bstr(),
        expected.as_bstr(),
        "it sends the correct request"
    );
    Ok(())
}

#[crate::bisync::bisync]
#[cfg_attr(feature = "blocking-client", test)]
#[cfg_attr(all(feature = "async-client", not(feature = "blocking-client")), async_std::test)]
async fn git_daemon_request_rejects_nul_and_lf() -> TestResult {
    let mut error_snapshots = Vec::new();
    for (control, name) in [(b'\0', "NUL"), (b'\n', "newline")] {
        let mut invalid_path = b"/foo.git".to_vec();
        invalid_path.push(control);
        let mut invalid_host = b"example.org".to_vec();
        invalid_host.push(control);
        let cases: [(bstr::BString, String, &str); 2] = [
            (invalid_path.into(), "example.org".into(), "path"),
            (
                "/foo.git".into(),
                String::from_utf8(invalid_host).expect("the test host remains UTF-8"),
                "host",
            ),
        ];

        for (path, host, component) in cases {
            let mut out = Vec::new();
            let server_response = fixture_bytes("v1/clone.response");
            let mut connection = Connection::new(
                server_response.as_slice(),
                &mut out,
                Protocol::V1,
                path,
                Some((host, None)),
                git::ConnectMode::Daemon,
                false,
            );
            let error = connection
                .handshake(Service::UploadPack, &[])
                .await
                .err()
                .expect("an invalid request must fail");
            error_snapshots.push((name, component, gix_testtools::redact_debug_snapshot(&error, &[])));
            drop(connection);
            assert!(
                out.is_empty(),
                "a {component} containing {name} is rejected before writing"
            );
        }
    }
    insta::assert_debug_snapshot!(error_snapshots, "git daemon request rejects nul and lf", @r#"
    [
        (
            "NUL",
            "path",
            Io(
                Custom {
                    kind: InvalidInput,
                    error: "git daemon repository paths must not contain NUL or LF",
                },
            ),
        ),
        (
            "NUL",
            "host",
            Io(
                Custom {
                    kind: InvalidInput,
                    error: "git daemon virtual hosts must not contain NUL or LF",
                },
            ),
        ),
        (
            "newline",
            "path",
            Io(
                Custom {
                    kind: InvalidInput,
                    error: "git daemon repository paths must not contain NUL or LF",
                },
            ),
        ),
        (
            "newline",
            "host",
            Io(
                Custom {
                    kind: InvalidInput,
                    error: "git daemon virtual hosts must not contain NUL or LF",
                },
            ),
        ),
    ]
    "#);
    Ok(())
}

#[crate::bisync::bisync]
#[cfg_attr(feature = "blocking-client", test)]
#[cfg_attr(all(feature = "async-client", not(feature = "blocking-client")), async_std::test)]
async fn push_v1_simulated() -> TestResult {
    let mut out = Vec::new();
    let server_response = fixture_bytes("v1/push.response");
    let mut c = Connection::new(
        server_response.as_slice(),
        &mut out,
        Protocol::V1,
        "/foo.git",
        Some(("example.org", None)),
        git::ConnectMode::Process,
        false,
    );

    let mut writer = c.request(client::WriteMode::Binary, client::MessageKind::Flush, false)?;
    let expected = fixture_bytes("v1/push.request");
    writer
        .write_all(
            b"7c09ba0c4c3680af369bda4fc8e3c58d3fccdc76 \
              32690d87d3943c7c0dda81246d0cde344ca7e633 \
              refs/heads/main\0 \
              report-status-v2 side-band-64k \
              object-format=sha1 \
              agent=git/2.37.1.(Apple.Git-137.1)",
        )
        .await?;
    writer.write_message(client::MessageKind::Flush).await?;
    {
        let (mut write, mut read) = writer.into_parts();
        write.write_all(&expected[191..]).await?;

        let messages = Arc::new(Mutex::new(Vec::<String>::new()));
        read.set_progress_handler(Some(Box::new({
            let sb = messages.clone();
            move |is_err, data| {
                assert!(!is_err);
                sb.deref()
                    .lock()
                    .push(std::str::from_utf8(data).expect("valid utf8").to_owned());
                std::ops::ControlFlow::Continue(())
            }
        })));
        let mut lines = read.lines();
        let mut info = Vec::new();
        // needed in async version of test
        while let Some(line) = lines.next().await {
            info.push(line?);
        }
        assert_eq!(
            info,
            &["000eunpack ok", "0017ok refs/heads/main", "0000"],
            "this seems to be a packetline encoding within a packetline encoding! Including a flush package. Strange, but it's the real deal."
        );
        let expected_progress = &[
            "Resolving deltas:   0% (0/2)\r",
            "Resolving deltas:  50% (1/2)\r",
            "Resolving deltas: 100% (2/2)\r",
            "Resolving deltas: 100% (2/2), completed with 2 local objects.",
            "\nGitHub found 1 vulnerability on the-lean-crate/criner's default branch (1 high). To find out more, visit:\n     https://github.com/the-lean-crate/criner/security/dependabot/1\n",
        ];
        assert_eq!(
            messages.lock().as_slice(),
            expected_progress,
            "these look like they are created once the whole pack has been received"
        );
    }

    assert_eq!(
        out.as_slice().as_bstr(),
        expected.as_bstr(),
        "we are able to reproduce a typical push request by hand with a little bit of juggling"
    );
    Ok(())
}

#[crate::bisync::bisync]
#[cfg_attr(feature = "blocking-client", test)]
#[cfg_attr(all(feature = "async-client", not(feature = "blocking-client")), async_std::test)]
async fn handshake_v1_process_mode() -> TestResult {
    let mut out = Vec::new();
    let server_response = fixture_bytes("v1/clone.response");
    let mut c = Connection::new(
        server_response.as_slice(),
        &mut out,
        Protocol::V1,
        "/foo.git",
        Some(("example.org", None)),
        git::ConnectMode::Process,
        false,
    );
    c.handshake(Service::UploadPack, &[]).await?;

    assert_eq!(
        out.as_slice().as_bstr(),
        b"".as_bstr(),
        "it sends no introductory line to help the daemon start the right thing"
    );
    Ok(())
}

#[crate::bisync::bisync]
#[cfg_attr(feature = "blocking-client", test)]
#[cfg_attr(all(feature = "async-client", not(feature = "blocking-client")), async_std::test)]
async fn handshake_v2_downgrade_to_v1() -> TestResult {
    let mut out = Vec::new();
    let input = fixture_bytes("v1/clone.response");
    let mut c = Connection::new(
        input.as_slice(),
        &mut out,
        Protocol::V2,
        "/bar.git",
        Some(("example.org", None)),
        git::ConnectMode::Daemon,
        false,
    );
    let res = c.handshake(Service::UploadPack, &[]).await?;
    assert_eq!(res.actual_protocol, Protocol::V1);
    assert!(
        res.refs.is_some(),
        "V1 downgrades 'just happen', so we should have refs as part of the handshake"
    );
    drop(res);

    assert_eq!(
        c.supported_protocol_versions(),
        [],
        "it doesn't care and can handle all of them"
    );
    Ok(())
}

#[crate::bisync::bisync]
#[cfg_attr(feature = "blocking-client", test)]
#[cfg_attr(all(feature = "async-client", not(feature = "blocking-client")), async_std::test)]
async fn handshake_v2_and_request() -> TestResult {
    #[crate::bisync::only_sync]
    fn run() -> TestResult {
        handshake_v2_and_request_inner()
    }

    #[crate::bisync::only_async]
    async fn run() -> TestResult {
        // This simulates processing a pack received with async I/O as blocking `BufRead` without blocking the executor.
        blocking::unblock(|| futures_lite::future::block_on(handshake_v2_and_request_inner())).await
    }

    run().await
}

#[crate::bisync::bisync]
async fn handshake_v2_and_request_inner() -> TestResult {
    let baseline = super::transport_baseline::v2()?;
    let hash_name = baseline.hash.to_string();
    assert_eq!(
        baseline.commit_id_hex.len(),
        baseline.hash.len_in_hex(),
        "Git generated an ID in the selected object format"
    );
    let mut out = Vec::new();
    let input = &baseline.response;
    let mut c = Connection::new(
        input.as_slice(),
        &mut out,
        Protocol::V2,
        "/bar.git",
        Some(("example.org", None)),
        git::ConnectMode::Daemon,
        false,
    );
    assert!(
        c.connection_persists_across_multiple_requests(),
        "tcp connections are stateful despite the protocol version"
    );
    let res = c.handshake(Service::UploadPack, &[]).await?;
    assert_eq!(res.actual_protocol, Protocol::V2);
    assert!(
        res.refs.is_none(),
        "V2 needs a separate trip for getting refs (with additional capabilities)"
    );
    assert!(res.capabilities.contains("ls-refs"), "Git advertises ref discovery");
    assert!(res.capabilities.contains("fetch"), "Git advertises pack transfer");
    assert!(
        res.capabilities
            .capability("object-format")
            .expect("Git advertises its object format")
            .supports(&hash_name)
            .expect("object-format has a value"),
        "the handshake surfaces the selected object format"
    );
    drop(res);

    let reader = c
        .invoke(
            "ls-refs",
            [
                ("agent", Some("git/transport-test")),
                ("object-format", Some(hash_name.as_str())),
            ]
            .iter()
            .copied(),
            Some(
                [
                    "peel",
                    "symrefs",
                    "ref-prefix HEAD",
                    "ref-prefix refs/heads/",
                    "ref-prefix refs/tags",
                ]
                .iter()
                .map(|s| s.as_bytes().as_bstr().to_owned()),
            ),
            false,
        )
        .await?;

    let mut lines = reader.lines();
    let mut refs = Vec::new();
    // needed in async version of test
    while let Some(line) = lines.next().await {
        refs.push(line?);
    }
    assert_eq!(
        refs,
        vec![
            format!("{} HEAD symref-target:refs/heads/main", baseline.commit_id_hex),
            format!("{} refs/heads/main", baseline.commit_id_hex)
        ],
        "ref discovery returns the independently recorded Git commit ID"
    );
    drop(lines);

    let want = format!("want {}", baseline.commit_id_hex);
    let mut reader = c
        .invoke(
            "fetch",
            [
                ("agent", Some("git/transport-test")),
                ("object-format", Some(hash_name.as_str())),
            ]
            .iter()
            .copied(),
            Some(
                ["thin-pack", "ofs-delta", want.as_str(), "done"]
                    .iter()
                    .map(|s| s.as_bytes().as_bstr().to_owned()),
            ),
            false,
        )
        .await?;

    let mut line = String::new();
    reader.read_line(&mut line).await?;
    assert_eq!(line, "packfile\n");

    let messages = Arc::new(Mutex::new(Vec::<String>::new()));
    reader.set_progress_handler(Some(Box::new({
        let sb = messages.clone();
        move |is_err, data| {
            assert!(!is_err);
            sb.deref()
                .lock()
                .push(std::str::from_utf8(data).expect("valid utf8").to_owned());
            std::ops::ControlFlow::Continue(())
        }
    })));

    #[cfg(all(feature = "async-client", not(feature = "blocking-client")))]
    let reader = futures_lite::io::BlockOn::new(reader);

    use gix_pack::data::input;
    let entries = gix_pack::data::input::BytesToEntriesIter::new_from_header(
        reader,
        input::Mode::Verify,
        input::EntryDataMode::Crc32,
        baseline.hash,
    )?;
    let mut object_count = 0;
    for entry in entries {
        entry?;
        object_count += 1;
    }
    assert_eq!(
        object_count, baseline.object_count,
        "all received pack entries verify with the selected hash"
    );

    let messages = Arc::try_unwrap(messages).expect("no other handle").into_inner();
    assert!(!messages.is_empty(), "Git sends progress alongside the pack");

    let mut expected = b"0039git-upload-pack /bar.git\x00\
                         host=example.org\x00\
                         \x00\
                         version=2\x00"
        .to_vec();
    expected.extend(&baseline.ls_refs_request);
    expected.extend(&baseline.fetch_request);
    assert_eq!(
        out.as_slice().as_bstr(),
        expected.as_bstr(),
        "it sends the correct request, including the adjusted version"
    );
    Ok(())
}

#[crate::bisync::bisync]
#[cfg_attr(feature = "blocking-client", test)]
#[cfg_attr(all(feature = "async-client", not(feature = "blocking-client")), async_std::test)]
async fn handshake_v2_with_sha256_object_format() -> TestResult {
    let mut out = Vec::new();
    let input = fixture_bytes("v2/handshake-sha256.response");
    let mut c = Connection::new(
        input.as_slice(),
        &mut out,
        Protocol::V2,
        "/bar.git",
        Some(("example.org", None)),
        git::ConnectMode::Daemon,
        false,
    );
    let res = c.handshake(Service::UploadPack, &[]).await?;
    assert_eq!(res.actual_protocol, Protocol::V2);
    assert!(
        res.refs.is_none(),
        "V2 needs a separate trip for getting refs (with additional capabilities)"
    );
    assert_eq!(
        res.capabilities
            .iter()
            .map(|c| (c.name().to_owned(), c.value().map(ToOwned::to_owned)))
            .collect::<Vec<_>>(),
        [
            ("agent", Some("git/2.40.0")),
            ("ls-refs", None),
            ("fetch", Some("shallow")),
            ("server-option", None),
            ("object-format", Some("sha256")),
        ]
        .iter()
        .map(|(k, v)| (k.as_bytes().into(), v.map(|v| v.as_bytes().into())))
        .collect::<Vec<_>>(),
        "the sha256 object-format advertised by the server is surfaced from the V2 handshake"
    );
    Ok(())
}
