use crate::TestResult;
use std::{
    cell::RefCell,
    collections::HashSet,
    error::Error,
    io::{self, BufRead, Read, Write},
    ops::Deref,
    rc::Rc,
    vec::IntoIter,
};

use bstr::ByteSlice;
use gix_transport::{
    Protocol, Service,
    client::{
        self, TransportWithoutIO,
        blocking_io::{SetServiceResponse, Transport, TransportV2Ext, http},
    },
};

use crate::{
    fixture_bytes,
    http_helpers::{observe_connection_within_deadline, read_request_lines, response_with_connection_close},
};

mod mock;
mod proxy;

#[cfg(feature = "http-client-curl")]
type Remote = http::curl::Curl;
#[cfg(all(feature = "http-client-reqwest", not(feature = "http-client-curl")))]
type Remote = http::reqwest::Remote;

#[test]
fn next_request_rejects_an_unread_response_body() -> gix_testtools::TestResult {
    use gix_transport::client::{MessageKind, WriteMode};

    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let url = format!("http://{}/repo", listener.local_addr()?);
    let server = std::thread::spawn(move || -> std::io::Result<()> {
        let mut response = b"0008NAK\n".to_vec();
        // More than one copy buffer keeps the worker blocked after the protocol stops at NAK.
        response.resize(32 * 1024, b'x');
        for (content_type, body) in [
            ("advertisement", b"000eversion 2\n000cls-refs\n000afetch\n0000".to_vec()),
            ("result", response),
        ] {
            let (stream, _) = listener.accept()?;
            stream.set_read_timeout(Some(std::time::Duration::from_secs(5)))?;
            let mut reader = std::io::BufReader::new(stream);
            read_request_lines(&mut reader);
            if content_type == "result" {
                let mut request = [0; 4];
                reader.read_exact(&mut request)?;
                assert_eq!(&request, b"0000", "the request contains only a flush packet");
            }
            write!(
                reader.get_mut(),
                "HTTP/1.1 200 OK\r\n\
                 Content-Type: application/x-git-upload-pack-{content_type}\r\n\
                 Content-Length: {}\r\n\
                 Connection: close\r\n\
                 \r\n",
                body.len()
            )?;
            reader.get_mut().write_all(&body)?;
        }
        Ok(())
    });

    let mut client = http::connect::<Remote>(url.as_str().try_into()?, Protocol::V2, false);
    client.handshake(Service::UploadPack, &[])?;
    let mut response = client
        .request(WriteMode::OneLfTerminatedLinePerWriteCall, MessageKind::Flush, false)?
        .into_read()?;
    let mut line = String::new();
    response.read_line(&mut line)?;
    assert_eq!(line, "NAK\n", "the protocol stops before the remaining response body");
    drop(response);
    server.join().expect("HTTP server thread completed")?;

    let (send, receive) = std::sync::mpsc::channel();
    let request = std::thread::spawn(move || {
        let result = client
            .request(WriteMode::OneLfTerminatedLinePerWriteCall, MessageKind::Flush, false)
            .map(|_| ())
            .map_err(|err| format!("{err:?}"));
        send.send(result).expect("the test is waiting for the request result");
    });
    let error = receive
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("an unread response must cause an error instead of a deadlock")
        .expect_err("the next request must reject the unread response");
    request.join().expect("request thread completed");
    assert!(
        error.contains("previous HTTP response body was not fully consumed"),
        "the error explains why the next request cannot start: {error}"
    );
    Ok(())
}

fn assert_error_status(
    status: usize,
    kind: std::io::ErrorKind,
) -> std::result::Result<(mock::Server, http::Transport<Remote>, impl std::fmt::Debug), crate::Error> {
    let (server, mut client) =
        mock::serve_and_connect(&format!("http-{status}.response"), "path/not-important", Protocol::V1)?;
    let error = client
        .handshake(Service::UploadPack, &[])
        .err()
        .expect("non-200 status causes error");
    let io_error = error
        .source()
        .unwrap_or_else(|| panic!("no source() in: {error:?} "))
        .downcast_ref::<std::io::Error>()
        .expect("io error as source");
    assert_eq!(io_error.kind(), kind);
    let diagnostic = gix_testtools::redact_debug_snapshot(
        &gix_error::TestError::from(error),
        &[(&server.addr.to_string(), "127.0.0.1:<port>")],
    );
    drop(server.received());
    Ok((server, client, diagnostic))
}

#[test]
fn http_statuses_distinguish_authentication_authorization_and_capabilities() -> gix_testtools::TestResult {
    use gix_error::Class;
    for (status, expected) in [
        (401, Some(Class::Unauthenticated)),
        (403, Some(Class::PermissionDenied)),
        (409, Some(Class::Conflict)),
        (501, Some(Class::Unsupported)),
        (400, None),
    ] {
        let server = mock::Server::new(
            format!("HTTP/1.1 {status} Response\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").into_bytes(),
        );
        let mut transport = http::connect::<Remote>(
            format!("http://{}/repo", server.addr).as_str().try_into()?,
            Protocol::V1,
            false,
        );
        let err = transport
            .handshake(Service::UploadPack, &[])
            .err()
            .expect("the HTTP response reports failure");
        let err = gix_error::Error::from(err);
        let classes = err.classify().map(|class| class.class()).collect::<Vec<_>>();
        if status == 401 {
            assert_eq!(
                classes,
                [Class::Unauthenticated],
                "the authentication challenge suppresses the legacy I/O permission classification"
            );
            assert!(err.is_unauthenticated(), "401 requests credentials");
        } else {
            assert_eq!(
                classes,
                expected.into_iter().collect::<Vec<_>>(),
                "HTTP status {status} must expose only its known recovery classification"
            );
        }
        if status == 501 {
            assert!(
                !err.can_retry_lenient(),
                "unsupported operations must not be retried as server outages"
            );
        }
        if status == 403 {
            assert!(
                !err.is_unauthenticated(),
                "forbidden responses do not request fresh credentials"
            );
        }
        drop(server.received());
    }
    Ok(())
}

#[test]
fn http_status_500_is_communicated_via_special_io_error() -> TestResult {
    let (_, _, err) = assert_error_status(500, std::io::ErrorKind::ConnectionAborted)?;
    if cfg!(feature = "http-client-curl") {
        insta::assert_debug_snapshot!(err, "HTTP server errors report the status and retain the retryable I/O kind", @"
        An IO error occurred when talking to the server

        Caused by:
            0: I/O error (ConnectionAborted)
            1: Received HTTP status 500
        ");
    } else {
        insta::assert_debug_snapshot!(err, "HTTP server errors report the status and retain the retryable I/O kind", @"
        An IO error occurred when talking to the server

        Caused by:
            0: I/O error (ConnectionAborted)
            1: Received HTTP status 500
            2: HTTP status server error (500 Internal Server Error) for url (http://127.0.0.1:<port>/path/not-important/info/refs?service=git-upload-pack)
        ");
    }
    Ok(())
}

#[test]
fn http_credentials_are_picked_up_from_url() -> TestResult {
    let transport = gix_transport::client::blocking_io::http::connect::<Remote>(
        "https://user:pass@example.com/repo".try_into()?,
        Protocol::V2,
        false,
    );
    assert_eq!(transport.to_url().as_ref(), "https://user:pass@example.com/repo");
    assert_eq!(
        transport.credentials(),
        Some(&gix_sec::identity::Credentials::UsernamePassword {
            username: "user".into(),
            password: "pass".into(),
            oauth_refresh_token: None,
        })
    );
    Ok(())
}

// based on a test in cargo
#[test]
fn http_will_use_pipelining() {
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = server.local_addr().unwrap();

    fn headers(rdr: &mut dyn BufRead) -> HashSet<String> {
        let valid = ["GET", "Authorization", "Accept"];
        rdr.lines()
            .map(std::result::Result::unwrap)
            .take_while(|s| s.len() > 2)
            .map(|s| s.trim().to_string())
            .filter(|s| valid.iter().any(|prefix| s.starts_with(*prefix)))
            .collect()
    }

    let thread = std::thread::spawn({
        move || {
            let mut conn = std::io::BufReader::new(server.accept().unwrap().0);
            let req = headers(&mut conn);
            conn.get_mut()
                .write_all(
                    b"HTTP/1.1 401 Unauthorized\r\n\
              WWW-Authenticate: Basic realm=\"wheee\"\r\n\
              Content-Length: 0\r\n\
              Connection: close\r\n\
              \r\n",
                )
                .unwrap();
            conn.get_mut().flush().unwrap();
            conn.get_mut().shutdown(std::net::Shutdown::Both).ok();
            assert_eq!(
                req,
                vec![
                    "GET /reponame/info/refs?service=git-upload-pack HTTP/1.1",
                    "Accept: */*"
                ]
                .into_iter()
                .map(ToString::to_string)
                .collect()
            );

            let mut conn = std::io::BufReader::new(server.accept().unwrap().0);
            let req = headers(&mut conn);
            conn.get_mut()
                .write_all(
                    b"HTTP/1.1 401 Unauthorized\r\n\
              WWW-Authenticate: Basic realm=\"testenv\"\r\n\
              Content-Length: 0\r\n\
              Connection: close\r\n\
              \r\n",
                )
                .unwrap();
            conn.get_mut().flush().unwrap();
            conn.get_mut().shutdown(std::net::Shutdown::Both).ok();
            assert_eq!(
                req,
                vec![
                    "GET /reponame/info/refs?service=git-upload-pack HTTP/1.1",
                    "Authorization: Basic Zm9vOmJhcg==",
                    "Accept: */*",
                ]
                .into_iter()
                .map(ToString::to_string)
                .collect()
            );
        }
    });

    let url = format!("http://{}:{}/reponame", &addr.ip().to_string(), &addr.port());
    let mut client = gix_transport::client::blocking_io::http::connect::<Remote>(
        url.try_into().expect("valid url"),
        gix_transport::Protocol::V2,
        false,
    );
    match client.handshake(gix_transport::Service::UploadPack, &[]) {
        Ok(_) => unreachable!("expecting permission denied to be detected"),
        Err(gix_transport::client::Error::Io(err)) if err.kind() == std::io::ErrorKind::PermissionDenied => {
            insta::assert_debug_snapshot!(gix_testtools::redact_debug_snapshot(&err, &[(&addr.to_string(), "127.0.0.1:<port>")]), "HTTP authentication failures retain their status before and after setting credentials", @r#"
            Custom {
                kind: PermissionDenied,
                error: AuthenticationRequired {
                    www_authenticate: [
                        "Basic realm=\"wheee\"",
                    ],
                },
            }
            "#);
        }
        Err(err) => unreachable!("{err:?}"),
    }
    client
        .set_credentials(gix_sec::identity::Credentials::UsernamePassword {
            username: "foo".into(),
            password: "bar".into(),
            oauth_refresh_token: None,
        })
        .unwrap();
    match client.handshake(gix_transport::Service::UploadPack, &[]) {
        Ok(_) => unreachable!("expecting permission denied to be detected"),
        Err(gix_transport::client::Error::Io(err)) if err.kind() == std::io::ErrorKind::PermissionDenied => {
            insta::assert_debug_snapshot!(gix_testtools::redact_debug_snapshot(&err, &[(&addr.to_string(), "127.0.0.1:<port>")]), "HTTP authentication failures retain their status before and after setting credentials", @r#"
            Custom {
                kind: PermissionDenied,
                error: AuthenticationRequired {
                    www_authenticate: [
                        "Basic realm=\"testenv\"",
                    ],
                },
            }
            "#);
        }
        Err(err) => unreachable!("{err:?}"),
    }
    thread.join().unwrap();
}

#[test]
fn http_authentication_error_can_be_differentiated_and_credentials_are_transmitted() -> TestResult {
    let (server, mut client, err) = assert_error_status(401, std::io::ErrorKind::PermissionDenied)?;
    insta::assert_debug_snapshot!(err, "HTTP authentication failures retain the status and permission-denied cause", @"
    An IO error occurred when talking to the server

    Caused by:
        0: I/O error (PermissionDenied)
        1: Received HTTP status 401
    ");
    server.next_read_and_respond_with(fixture_bytes("v1/http-handshake.response"));
    client.set_credentials(gix_sec::identity::Credentials::UsernamePassword {
        username: "user".into(),
        password: "password".into(),
        oauth_refresh_token: None,
    })?;
    let SetServiceResponse { refs, .. } = client.handshake(Service::UploadPack, &[])?;
    io::copy(&mut refs.expect("refs in protocol V1"), &mut io::sink())?;

    assert_eq!(
        server
            .received_as_string()
            .lines()
            .map(str::to_lowercase)
            .filter(ignore_reqwest_content_length)
            .collect::<HashSet<_>>(),
        format!(
            "GET /path/not-important/info/refs?service=git-upload-pack HTTP/1.1
Host: 127.0.0.1:{}
Accept: */*
User-Agent: git/oxide-{}
Authorization: Basic dXNlcjpwYXNzd29yZA==

",
            server.addr.port(),
            env!("CARGO_PKG_VERSION")
        )
        .lines()
        .map(str::to_lowercase)
        .collect::<HashSet<_>>()
    );

    server.next_read_and_respond_with(
        b"HTTP/1.1 200 OK
Content-Type: application/x-git-upload-pack-result
Content-Length: 4

0000"
            .to_vec(),
    );
    // Finish the POST before inspecting it; dropping its unread response can cancel it.
    let (request, mut response) = client
        .request(client::WriteMode::Binary, client::MessageKind::Flush, false)?
        .into_parts();
    drop(request);
    io::copy(&mut response, &mut io::sink())?;

    assert_eq!(
        {
            let mut m = server
                .received_as_string()
                .lines()
                .map(str::to_lowercase)
                .filter(|l| !l.starts_with("expect: "))
                .filter(ignore_reqwest_content_length)
                .collect::<HashSet<_>>();
            // On linux on CI, for some reason, it won't have this chunk id here, but
            // it has it whenever and where-ever I run it.
            m.remove("0");
            m
        },
        format!(
            "POST /path/not-important/git-upload-pack HTTP/1.1
Host: 127.0.0.1:{}
Transfer-Encoding: chunked
User-Agent: git/oxide-{}
Content-Type: application/x-git-upload-pack-request
Accept: application/x-git-upload-pack-result
Authorization: Basic dXNlcjpwYXNzd29yZA==

",
            server.addr.port(),
            env!("CARGO_PKG_VERSION")
        )
        .lines()
        .map(str::to_lowercase)
        .collect::<HashSet<_>>(),
        "the authentication information is used in subsequent calls"
    );

    Ok(())
}

#[test]
fn http_authtype_credentials_are_transmitted_in_get_and_post() -> TestResult {
    let (server, mut client) = mock::serve_and_connect("v1/http-handshake.response", "repo", Protocol::V1)?;
    client.set_credentials(gix_sec::identity::Credentials::Encoded {
        authtype: "Bearer".into(),
        credential: "pre-encoded-token".into(),
        oauth_refresh_token: None,
    })?;
    let SetServiceResponse { refs, .. } = client.handshake(Service::UploadPack, &[])?;
    io::copy(&mut refs.expect("refs in protocol V1"), &mut io::sink())?;
    let get = server.received_as_string();

    server.next_read_and_respond_with(
        b"HTTP/1.1 200 OK
Content-Type: application/x-git-upload-pack-result
Content-Length: 4

0000"
            .to_vec(),
    );
    let (request, mut response) = client
        .request(client::WriteMode::Binary, client::MessageKind::Flush, false)?
        .into_parts();
    drop(request);
    io::copy(&mut response, &mut io::sink())?;
    for request in [get, server.received_as_string()] {
        assert_eq!(
            request
                .lines()
                .filter(|line| line.to_ascii_lowercase().starts_with("authorization:"))
                .collect::<Vec<_>>(),
            ["Authorization: Bearer pre-encoded-token"],
            "GET and POST use the supplied scheme and credential without Basic encoding"
        );
    }
    Ok(())
}

#[test]
fn http_authtype_rejects_invalid_header_values() -> TestResult {
    for (authtype, credential) in [
        ("", "secret"),
        ("Bearer token", "secret"),
        ("Bearer:", "secret"),
        ("Béarer", "secret"),
        ("Bearer\r\nInjected: yes", "secret"),
        ("Bearer", ""),
        ("Bearer", "secret\r\nInjected: yes"),
        ("Bearer", "secret\0"),
        ("Bearer", "secret\t"),
        ("Bearer", "secret\u{7f}"),
    ] {
        let mut client = http::connect::<Remote>("https://127.0.0.1:1/repo".try_into()?, Protocol::V1, false);
        client.set_credentials(gix_sec::identity::Credentials::Encoded {
            authtype: authtype.into(),
            credential: credential.into(),
            oauth_refresh_token: None,
        })?;
        let err = client
            .handshake(Service::UploadPack, &[])
            .err()
            .expect("invalid authorization is rejected before connecting");
        assert!(
            matches!(err, client::Error::AuthenticationRefused(_)),
            "invalid scheme or credential cannot reach either HTTP backend: {err}"
        );
        assert!(
            !err.to_string().contains("secret"),
            "authentication errors must not disclose the credential"
        );
    }
    Ok(())
}

#[test]
fn proxy_rejects_encoded_credentials() -> gix_error::TestResult {
    let mut client = http::connect::<Remote>("https://127.0.0.1:1/repo".try_into()?, Protocol::V1, false);
    client.configure(&http::Options {
        proxy: Some("http://user@127.0.0.1:1".into()),
        connect_timeout: Some(std::time::Duration::from_secs(1)),
        proxy_authenticate: Some((
            gix_credentials::helper::Action::get_for_url("http://user@127.0.0.1:1"),
            std::sync::Arc::new(std::sync::Mutex::new(|action| {
                assert!(
                    matches!(action, gix_credentials::helper::Action::Get(_)),
                    "unsupported proxy credentials must not be stored or erased"
                );
                Ok(Some(gix_credentials::protocol::Outcome {
                    credentials: gix_sec::identity::Credentials::Encoded {
                        authtype: "Bearer".into(),
                        credential: "secret-token".into(),
                        oauth_refresh_token: Some("secret-refresh-token".into()),
                    },
                    next: gix_credentials::protocol::Context::default().into(),
                }))
            })),
        )),
        ..Default::default()
    })?;
    let err = client
        .handshake(Service::UploadPack, &[])
        .err()
        .expect("proxies cannot use pre-encoded credentials");
    let err = gix_error::Error::from(err);
    assert!(err.is_unsupported(), "encoded proxy authentication is unsupported");
    let diagnostic = format!("{err:?}");
    assert!(
        diagnostic.contains("proxy") && !diagnostic.contains("secret"),
        "the rejection identifies proxy authentication without exposing secrets: {diagnostic}"
    );
    Ok(())
}

#[test]
fn authentication_challenges_are_preserved_per_response() -> TestResult {
    let mut error_snapshots = Vec::new();
    let server = mock::Server::new(
        b"HTTP/1.1 401 Unauthorized\r\n\
          WWW-Authenticate: Basic realm=\"GitHub\" domain_hint=\"example\"\r\n\
          wWw-AuThEnTiCaTe:\tBearer realm=\"example\" \t\r\n\
          Transfer-Encoding: chunked\r\n\
          Trailer: X-Request-Id\r\n\
          Connection: close\r\n\r\n\
          0\r\n\
          X-Request-Id: abc\r\n\r\n"
            .to_vec(),
    );
    let mut client = http::connect::<Remote>(format!("http://{}/repo", server.addr).try_into()?, Protocol::V1, false);
    for expected in [
        vec![
            bstr::BString::from(r#"Basic realm="GitHub" domain_hint="example""#),
            bstr::BString::from(r#"Bearer realm="example""#),
        ],
        Vec::new(),
    ] {
        let error = client
            .handshake(Service::UploadPack, &[])
            .err()
            .expect("the fixture requires authentication");
        let client::Error::Io(error) = error else {
            panic!("expected an I/O authentication error, got {error:?}");
        };
        error_snapshots.push(gix_testtools::redact_debug_snapshot(&(error), &[]));
        assert_eq!(
            error.kind(),
            io::ErrorKind::PermissionDenied,
            "401 retains its existing error kind"
        );
        let details = error
            .get_ref()
            .and_then(|err| err.downcast_ref::<client::AuthenticationRequired>())
            .expect("the error carries the server's authentication challenges");
        assert_eq!(
            details.www_authenticate, expected,
            "header names are case-insensitive, values retain server order, and later responses cannot reuse stale hints"
        );
        server.received();
        if !expected.is_empty() {
            server.next_read_and_respond_with(
                b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
            );
        }
    }
    insta::assert_debug_snapshot!(error_snapshots, "authentication challenges are preserved per response", @r#"
    [
        Custom {
            kind: PermissionDenied,
            error: AuthenticationRequired {
                www_authenticate: [
                    "Basic realm=\"GitHub\" domain_hint=\"example\"",
                    "Bearer realm=\"example\"",
                ],
            },
        },
        Custom {
            kind: PermissionDenied,
            error: AuthenticationRequired {
                www_authenticate: [],
            },
        },
    ]
    "#);
    Ok(())
}

/// Reproducer for GHSA-9857-6mw7-fq2m: after an initial cross-host redirect, neither the
/// redirected handshake nor any follow-up POST may forward `Authorization` derived from the
/// original URL or configured credentials to the redirected host, regardless of HTTP backend.
///
/// A minimal sketch of the vulnerable flow is:
///
/// ```text
/// [victim -> origin]
///   GET /repo/info/refs?service=git-upload-pack HTTP/1.1
///   Host: origin.example
///   Authorization: Basic <victim-credentials>
///
/// [origin -> victim]
///   HTTP/1.1 302 Found
///   Location: http://attacker.example/repo/info/refs?service=git-upload-pack
///
/// [victim -> attacker] redirected handshake GET
///   GET /repo/info/refs?service=git-upload-pack HTTP/1.1
///   Host: attacker.example
///   Accept: */*
///   User-Agent: git/oxide-0.55.0
///   Authorization: <must be absent>
///
/// [attacker -> victim]
///   HTTP/1.1 200 OK
///   Content-Type: application/x-git-upload-pack-advertisement
///
/// [victim -> attacker] follow-up POST
///   POST /repo/git-upload-pack HTTP/1.1
///   Host: attacker.example
///   Authorization: <must be absent>
///
/// Before the fix, the redirected POST still carried the original Basic credentials, e.g.
/// `Authorization: Basic dmljdGltLXVzZXI6c3VwZXItc2VjcmV0LXRva2Vu`, leaking them to the attacker.
/// ```
#[test]
fn redirected_post_does_not_forward_basic_auth_to_the_new_host() -> TestResult {
    fn has_authorization(lines: &[String]) -> bool {
        lines
            .iter()
            .any(|line| line.to_ascii_lowercase().starts_with("authorization: basic "))
    }

    fn accept_request(
        listener: &std::net::TcpListener,
        timeout: std::time::Duration,
    ) -> Option<std::io::BufReader<std::net::TcpStream>> {
        let deadline = std::time::Instant::now() + timeout;
        listener
            .set_nonblocking(true)
            .expect("nonblocking listener can be configured");
        loop {
            match listener.accept() {
                Ok((stream, _)) => {
                    stream.set_nonblocking(false).expect("accepted stream can be blocking");
                    return Some(std::io::BufReader::new(stream));
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    if std::time::Instant::now() >= deadline {
                        return None;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(err) => panic!("accept should work: {err}"),
            }
        }
    }

    let redirected_listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let redirected_addr = redirected_listener.local_addr()?;
    let redirected_port = redirected_addr.port();
    let redirect_listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let redirect_addr = redirect_listener.local_addr()?;

    let redirected = std::thread::spawn(move || -> (Vec<String>, Vec<String>) {
        let mut get = Vec::new();
        let mut post = Vec::new();

        if let Some(mut reader) = accept_request(&redirected_listener, std::time::Duration::from_secs(1)) {
            get = read_request_lines(&mut reader);
            reader
                .get_mut()
                .write_all(&response_with_connection_close(&fixture_bytes(
                    "v1/http-handshake.response",
                )))
                .expect("write handshake response");
            reader.get_mut().shutdown(std::net::Shutdown::Both).ok();
        }

        if let Some(mut reader) = accept_request(&redirected_listener, std::time::Duration::from_millis(250)) {
            post = read_request_lines(&mut reader);
            reader
                .get_mut()
                .write_all(
                    b"HTTP/1.1 200 OK\r\n\
                      Content-Type: application/x-git-upload-pack-result\r\n\
                      Content-Length: 4\r\n\
                      Connection: close\r\n\r\n\
                      0000",
                )
                .expect("write POST response");
            reader.get_mut().shutdown(std::net::Shutdown::Both).ok();
        }
        (get, post)
    });

    let redirect = std::thread::spawn(move || -> Vec<String> {
        let (stream, _) = redirect_listener.accept().expect("accept redirecting GET");
        let mut reader = std::io::BufReader::new(stream);
        let request = read_request_lines(&mut reader);
        reader
            .get_mut()
            .write_all(
                format!(
                    "HTTP/1.1 302 Found\r\n\
                     Location: http://127.0.0.1:{}/repo/info/refs?service=git-upload-pack\r\n\
                     Content-Length: 0\r\n\
                     Connection: close\r\n\r\n",
                    redirected_addr.port()
                )
                .as_bytes(),
            )
            .expect("write redirect response");
        reader.get_mut().shutdown(std::net::Shutdown::Both).ok();
        request
    });

    let mut client = gix_transport::client::blocking_io::http::connect::<Remote>(
        format!("http://127.0.0.1:{}/repo", redirect_addr.port()).try_into()?,
        Protocol::V1,
        false,
    );
    client.set_credentials(gix_sec::identity::Credentials::UsernamePassword {
        username: "user".into(),
        password: "password".into(),
        oauth_refresh_token: None,
    })?;

    let SetServiceResponse { refs, .. } = client.handshake(Service::UploadPack, &[])?;
    io::copy(&mut refs.expect("refs in protocol V1"), &mut io::sink())?;
    let url_after_handshake = client.to_url().as_ref().to_owned();
    let mut request = client.request(client::WriteMode::Binary, client::MessageKind::Flush, false)?;
    request.write_all(b"0000")?;
    request.into_read().map(drop)?;

    let original_get = redirect.join().expect("thread");
    let (redirected_get, redirected_post) = redirected.join().expect("thread");
    assert_eq!(
        url_after_handshake,
        format!("http://127.0.0.1:{redirected_port}/repo"),
        "the public transport URL should track the redirected base immediately after handshake"
    );
    assert!(
        has_authorization(&original_get),
        "the original host still receives the configured credentials"
    );
    assert!(
        !has_authorization(&redirected_get),
        "the redirected GET should not leak credentials to the new host"
    );
    assert!(
        !has_authorization(&redirected_post),
        "the redirected POST must not forward credentials to the new host, got {redirected_post:?}"
    );
    assert!(
        client.credentials().is_none(),
        "cross-host redirects must clear the original credentials"
    );
    assert!(
        !redirected_get.is_empty(),
        "the backend must follow the initial cross-host redirect"
    );
    assert!(
        !redirected_post.is_empty(),
        "the follow-up POST must target the redirected host"
    );
    Ok(())
}

#[test]
fn redirected_post_updates_credentials_before_retry() -> TestResult {
    use client::{MessageKind, WriteMode};

    let (origin, mut client) = mock::serve_and_connect("v2/http-handshake.response", "repo", Protocol::V2)?;
    client.configure(&http::Options {
        follow_redirects: http::options::FollowRedirects::All,
        ..Default::default()
    })?;
    let credentials = |token: &str| gix_sec::identity::Credentials::Encoded {
        authtype: "Bearer".into(),
        credential: token.into(),
        oauth_refresh_token: None,
    };
    client.set_credentials(credentials("original"))?;
    client.handshake(Service::UploadPack, &[])?;
    origin.received();

    // The 401's plain-text body must not count as unread Git packets on retry.
    let target = mock::serve_once("http-401.response");
    let base = format!("http://{}/moved", target.addr);
    origin.next_read_and_respond_with(
        format!(
            "HTTP/1.1 303 See Other
Location: {base}/git-upload-pack
Content-Length: 0

"
        )
        .into_bytes(),
    );
    let err = client
        .request(WriteMode::OneLfTerminatedLinePerWriteCall, MessageKind::Flush, false)?
        .into_read()?
        .fill_buf()
        .expect_err("the redirected POST requires authentication");
    assert!(
        gix_error::classify(&err).is_unauthenticated(),
        "the target returned a 401: {err}"
    );
    assert_eq!(
        client.to_url().as_ref(),
        base,
        "the caller selects credentials for the new URL"
    );
    assert!(
        client.credentials().is_none(),
        "the old authority's credentials are gone"
    );
    assert!(
        origin.received_as_string().starts_with("POST /repo/git-upload-pack "),
        "the POST, not the handshake, was redirected"
    );
    target.received();

    client.set_credentials(credentials("replacement"))?;
    target.next_read_and_respond_with(fixture_bytes("v2/http-lsrefs.response"));
    let mut response = client
        .request(WriteMode::OneLfTerminatedLinePerWriteCall, MessageKind::Flush, false)?
        .into_read()?;
    io::copy(&mut response, &mut io::sink())?;
    assert!(
        target
            .received_as_string()
            .lines()
            .any(|line| line.eq_ignore_ascii_case("Authorization: Bearer replacement")),
        "the retry retains credentials supplied for the new authority"
    );
    Ok(())
}

#[test]
fn redirected_unauthorized_handshake_updates_url_before_returning() -> TestResult {
    let redirected_listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let redirected_addr = redirected_listener.local_addr()?;
    let redirected_port = redirected_addr.port();
    let redirect_listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let redirect_addr = redirect_listener.local_addr()?;

    let redirected = std::thread::spawn(move || -> Vec<String> {
        let (stream, _) = redirected_listener.accept().expect("accept redirected GET");
        let mut reader = std::io::BufReader::new(stream);
        let request = read_request_lines(&mut reader);
        reader
            .get_mut()
            .write_all(
                b"HTTP/1.1 401 Unauthorized\r\n\
                  WWW-Authenticate: Basic realm=\"redirected\"\r\n\
                  Content-Length: 0\r\n\
                  Connection: close\r\n\r\n",
            )
            .expect("write unauthorized response");
        reader.get_mut().shutdown(std::net::Shutdown::Both).ok();
        request
    });

    let redirect = std::thread::spawn(move || -> Vec<String> {
        let (stream, _) = redirect_listener.accept().expect("accept redirecting GET");
        let mut reader = std::io::BufReader::new(stream);
        let request = read_request_lines(&mut reader);
        reader
            .get_mut()
            .write_all(
                format!(
                    "HTTP/1.1 302 Found\r\n\
                     Location: http://127.0.0.1:{redirected_port}/repo/info/refs?service=git-upload-pack\r\n\
                     WWW-Authenticate: Basic realm=\"original\"\r\n\
                     Content-Length: 0\r\n\
                     Connection: close\r\n\r\n"
                )
                .as_bytes(),
            )
            .expect("write redirect response");
        reader.get_mut().shutdown(std::net::Shutdown::Both).ok();
        request
    });

    let mut client = gix_transport::client::blocking_io::http::connect::<Remote>(
        format!("http://127.0.0.1:{}/repo", redirect_addr.port()).try_into()?,
        Protocol::V1,
        false,
    );
    let error = client
        .handshake(Service::UploadPack, &[])
        .err()
        .expect("401 should be reported as an error");
    let error = error
        .source()
        .unwrap_or_else(|| panic!("no source() in: {error:?} "))
        .downcast_ref::<std::io::Error>()
        .expect("io error as source");
    insta::assert_debug_snapshot!(error, "redirected unauthorized handshake updates url before returning", @r#"
    Custom {
        kind: PermissionDenied,
        error: AuthenticationRequired {
            www_authenticate: [
                "Basic realm=\"redirected\"",
            ],
        },
    }
    "#);
    assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
    assert_eq!(
        error
            .get_ref()
            .and_then(|err| err.downcast_ref::<client::AuthenticationRequired>())
            .expect("401 retains the redirected server's challenges")
            .www_authenticate,
        vec![bstr::BString::from(r#"Basic realm="redirected""#)],
        "only the final server's challenges select credentials after a redirect"
    );

    let original_get = redirect.join().expect("thread");
    let redirected_get = redirected.join().expect("thread");
    assert!(
        !original_get.is_empty(),
        "the original host should receive the initial request"
    );
    assert!(
        !redirected_get.is_empty(),
        "the redirected host should receive the unauthorized request"
    );
    assert_eq!(
        client.to_url().as_ref(),
        format!("http://127.0.0.1:{redirected_port}/repo"),
        "authentication retries should observe the redirected base URL"
    );
    Ok(())
}

#[test]
fn relative_redirected_handshake_updates_url_before_returning() -> TestResult {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let addr = listener.local_addr()?;
    let port = addr.port();

    let server = std::thread::spawn(move || -> (Vec<String>, Vec<String>) {
        let (stream, _) = listener.accept().expect("accept redirecting GET");
        let mut reader = std::io::BufReader::new(stream);
        let original_get = read_request_lines(&mut reader);
        reader
            .get_mut()
            .write_all(
                b"HTTP/1.1 302 Found\r\n\
                  Location: ../../../redirected/repo/info/refs?service=git-upload-pack\r\n\
                  Content-Length: 0\r\n\
                  Connection: close\r\n\r\n",
            )
            .expect("write non-root relative redirect response");
        reader.get_mut().shutdown(std::net::Shutdown::Both).ok();

        let (stream, _) = listener.accept().expect("accept redirected GET");
        let mut reader = std::io::BufReader::new(stream);
        let redirected_get = read_request_lines(&mut reader);
        reader
            .get_mut()
            .write_all(&response_with_connection_close(&fixture_bytes(
                "v1/http-handshake.response",
            )))
            .expect("write redirected handshake response");
        reader.get_mut().shutdown(std::net::Shutdown::Both).ok();
        (original_get, redirected_get)
    });

    let mut client = gix_transport::client::blocking_io::http::connect::<Remote>(
        format!("http://127.0.0.1:{port}/original/repo").try_into()?,
        Protocol::V1,
        false,
    );

    client.handshake(Service::UploadPack, &[]).map(drop)?;
    let (original_get, redirected_get) = server.join().expect("thread");

    assert!(
        !original_get.is_empty(),
        "the original host should receive the initial request"
    );
    assert!(
        !redirected_get.is_empty(),
        "the same host should receive the relative redirected request"
    );
    assert_eq!(
        client.to_url().as_ref(),
        format!("http://127.0.0.1:{port}/redirected/repo"),
        "relative redirects should resolve and remove ../../../ path components before updating the public transport URL"
    );
    Ok(())
}

#[test]
#[cfg(feature = "http-client-curl")]
fn redirected_base_is_final_before_the_body_is_consumed() -> TestResult {
    use http::Http;

    for (status, body_len) in [
        ("200 OK", 2),
        ("200 OK", 0),
        ("200 OK", 1),
        ("401 Unauthorized", 2),
        ("401 Unauthorized", 0),
        ("401 Unauthorized", 1),
    ] {
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        let origin = format!("http://{}", listener.local_addr()?);
        let (finish, wait) = std::sync::mpsc::channel();
        let server = std::thread::spawn(move || -> TestResult {
            for location in ["/moved/repo/info/refs", "../final/info/refs"] {
                let (mut stream, _) = listener.accept()?;
                read_request_lines(&mut io::BufReader::new(&stream));
                write!(
                    stream,
                    "HTTP/1.1 302 Found\r\n\
                     Location: {location}\r\n\
                     Connection: close\r\n\r\n"
                )?;
            }
            let (mut stream, _) = listener.accept()?;
            let request = read_request_lines(&mut io::BufReader::new(&stream));
            assert_eq!(
                request[0], "GET /moved/repo/final/info/refs HTTP/1.1",
                "curl resolves each hop"
            );
            write!(
                stream,
                "HTTP/1.1 {status}\r\n\
                 Content-Length: 2\r\n\
                 Connection: close\r\n\r\n"
            )?;
            if body_len != 0 {
                stream.write_all(b"a")?;
            }
            if body_len == 2 {
                wait.recv_timeout(std::time::Duration::from_secs(5))?;
                stream.write_all(b"b")?;
            }
            Ok(())
        });

        let mut remote = Remote::default();
        let base = format!("{origin}/repo");
        let mut response = remote.get(&format!("{base}/info/refs"), &base, ["Accept: */*"])?;
        let headers = response.headers.read_to_end(&mut Vec::new());
        let redirected = remote.redirected_base_url();
        if body_len == 2 {
            finish.send(())?;
        }
        server.join().expect("server completed")?;
        if status == "200 OK" {
            headers?;
        } else {
            assert_eq!(
                headers.expect_err("401 requires authentication").kind(),
                io::ErrorKind::PermissionDenied
            );
        }
        assert_eq!(
            redirected,
            Some(format!("{origin}/moved/repo/final")),
            "the {status} headers must identify the repository curl reached while the body is still streaming"
        );
        let mut body = vec![0; body_len];
        response.body.read_exact(&mut body)?;
        assert_eq!(body, &b"ab"[..body_len], "each chunk is delivered exactly once");
        let result = response.body.fill_buf();
        if body_len < 2 {
            result.expect_err("an incomplete body fails independently of the completed headers");
        } else {
            assert!(result?.is_empty(), "a complete response ends cleanly");
        }
    }
    Ok(())
}

#[test]
fn chained_relative_redirected_unauthorized_handshake_updates_url_from_previous_hop() -> TestResult {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let addr = listener.local_addr()?;
    let port = addr.port();

    let server = std::thread::spawn(move || -> (Vec<String>, Vec<String>, Vec<String>) {
        let (stream, _) = listener.accept().expect("accept initial GET");
        let mut reader = std::io::BufReader::new(stream);
        let initial_get = read_request_lines(&mut reader);
        reader
            .get_mut()
            .write_all(
                b"HTTP/1.1 302 Found\r\n\
                  Location: /redirected/repo/info/refs?service=git-upload-pack\r\n\
                  Content-Length: 0\r\n\
                  Connection: close\r\n\r\n",
            )
            .expect("write root-relative redirect response");
        reader.get_mut().shutdown(std::net::Shutdown::Both).ok();

        let (stream, _) = listener.accept().expect("accept second-hop GET");
        let mut reader = std::io::BufReader::new(stream);
        let second_get = read_request_lines(&mut reader);
        reader
            .get_mut()
            .write_all(
                b"HTTP/1.1 302 Found\r\n\
                  Location: ../final/repo/info/refs?service=git-upload-pack\r\n\
                  Content-Length: 0\r\n\
                  Connection: close\r\n\r\n",
            )
            .expect("write relative redirect response");
        reader.get_mut().shutdown(std::net::Shutdown::Both).ok();

        let (stream, _) = listener.accept().expect("accept final GET");
        let mut reader = std::io::BufReader::new(stream);
        let final_get = read_request_lines(&mut reader);
        reader
            .get_mut()
            .write_all(
                b"HTTP/1.1 401 Unauthorized\r\n\
                  Content-Length: 0\r\n\
                  Connection: close\r\n\r\n",
            )
            .expect("write unauthorized response");
        reader.get_mut().shutdown(std::net::Shutdown::Both).ok();
        (initial_get, second_get, final_get)
    });

    let mut client = gix_transport::client::blocking_io::http::connect::<Remote>(
        format!("http://127.0.0.1:{port}/original/repo").try_into()?,
        Protocol::V1,
        false,
    );
    client
        .configure(&http::Options {
            follow_redirects: http::options::FollowRedirects::All,
            ..Default::default()
        })
        .expect("test options configure");

    let error = client
        .handshake(Service::UploadPack, &[])
        .err()
        .expect("final 401 should be reported as an error");
    let error = error
        .source()
        .unwrap_or_else(|| panic!("no source() in: {error:?} "))
        .downcast_ref::<std::io::Error>()
        .expect("io error as source");
    insta::assert_debug_snapshot!(error, "chained relative redirected unauthorized handshake updates url from previous hop", @"
    Custom {
        kind: PermissionDenied,
        error: AuthenticationRequired {
            www_authenticate: [],
        },
    }
    ");
    assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);

    let (initial_get, second_get, final_get) = server.join().expect("thread");
    assert!(
        initial_get
            .iter()
            .any(|line| line == "GET /original/repo/info/refs?service=git-upload-pack HTTP/1.1"),
        "the first request should target the original repository, got {initial_get:?}"
    );
    assert!(
        second_get
            .iter()
            .any(|line| line == "GET /redirected/repo/info/refs?service=git-upload-pack HTTP/1.1"),
        "the first redirect should move to the redirected repository, got {second_get:?}"
    );
    assert!(
        final_get
            .iter()
            .any(|line| line == "GET /redirected/repo/final/repo/info/refs?service=git-upload-pack HTTP/1.1"),
        "the second redirect should resolve relative to the previous hop, got {final_get:?}"
    );
    assert_eq!(
        client.to_url().as_ref(),
        format!("http://127.0.0.1:{port}/redirected/repo/final/repo"),
        "authentication retries should use the base URL curl actually reached"
    );
    Ok(())
}

#[test]
fn redirects_are_not_followed_with_configured_extra_headers() -> TestResult {
    let redirected_listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let redirected_addr = redirected_listener.local_addr()?;
    let redirect_listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let redirect_addr = redirect_listener.local_addr()?;

    let redirected = observe_connection_within_deadline(redirected_listener);
    let redirect = std::thread::spawn(move || -> Vec<String> {
        let (stream, _) = redirect_listener.accept().expect("accept redirecting GET");
        let mut reader = std::io::BufReader::new(stream);
        let request = read_request_lines(&mut reader);
        reader
            .get_mut()
            .write_all(
                format!(
                    "HTTP/1.1 302 Found\r\n\
                     Location: http://127.0.0.1:{}/repo/info/refs?service=git-upload-pack\r\n\
                     Content-Length: 0\r\n\
                     Connection: close\r\n\r\n",
                    redirected_addr.port()
                )
                .as_bytes(),
            )
            .expect("write redirect response");
        reader.get_mut().shutdown(std::net::Shutdown::Both).ok();
        request
    });

    let mut client = gix_transport::client::blocking_io::http::connect::<Remote>(
        format!("http://127.0.0.1:{}/repo", redirect_addr.port()).try_into()?,
        Protocol::V1,
        false,
    );
    let options = http::Options {
        extra_headers: vec!["PRIVATE-TOKEN: original-secret".into()],
        ..Default::default()
    };
    client.configure(&options).expect("test options configure");

    let result = client.handshake(Service::UploadPack, &[]);
    let original_get = redirect.join().expect("thread");
    let redirected_was_contacted = redirected.join().expect("thread");

    let err = result.err().expect("the redirect must be rejected");
    if cfg!(feature = "http-client-curl") {
        insta::assert_debug_snapshot!(gix_testtools::redact_debug_snapshot(&gix_error::TestError::from(err), &[
            (&redirect_addr.to_string(), "127.0.0.1:<original-port>"),
            (&redirected_addr.to_string(), "127.0.0.1:<redirect-port>"),
        ]), "redirects are rejected after private request headers have been configured", @"
        An IO error occurred when talking to the server

        Caused by:
            0: I/O error (Other)
            1: refusing to follow redirect after request headers were configured
        ");
    } else {
        insta::assert_debug_snapshot!(gix_testtools::redact_debug_snapshot(&gix_error::TestError::from(err), &[
            (&redirect_addr.to_string(), "127.0.0.1:<original-port>"),
            (&redirected_addr.to_string(), "127.0.0.1:<redirect-port>"),
        ]), "redirects are rejected after private request headers have been configured", @"
        An IO error occurred when talking to the server

        Caused by:
            0: I/O error (Other)
            1: error following redirect for url (http://127.0.0.1:<original-port>/repo/info/refs?service=git-upload-pack)
            2: refusing to follow redirect after request headers were configured
        ");
    }
    assert!(
        original_get
            .iter()
            .any(|line| line.to_ascii_lowercase().starts_with("private-token:")),
        "the original request should still receive the configured extra header, got {original_get:?}"
    );
    assert!(
        !redirected_was_contacted,
        "configured extra headers must not be replayed to redirected hosts"
    );
    Ok(())
}

#[test]
fn http_error_results_in_observable_error() -> TestResult {
    let (_, _, err) = assert_error_status(404, std::io::ErrorKind::Other)?;
    if cfg!(feature = "http-client-curl") {
        insta::assert_debug_snapshot!(err, "HTTP not-found responses retain their status diagnostic", @"
        An IO error occurred when talking to the server

        Caused by:
            0: I/O error (Other)
            1: Received HTTP status 404
        ");
    } else {
        insta::assert_debug_snapshot!(err, "HTTP not-found responses retain their status diagnostic", @"
        An IO error occurred when talking to the server

        Caused by:
            0: I/O error (Other)
            1: Received HTTP status 404
            2: HTTP status client error (404 Not Found) for url (http://127.0.0.1:<port>/path/not-important/info/refs?service=git-upload-pack)
        ");
    }
    Ok(())
}

#[test]
fn handshake_v1() -> TestResult {
    let (server, mut c) = mock::serve_and_connect(
        "v1/http-handshake.response",
        "path/not/important/due/to/mock",
        Protocol::V1,
    )?;
    assert!(
        !c.connection_persists_across_multiple_requests(),
        "http connections are never stateful"
    );
    let SetServiceResponse {
        actual_protocol,
        capabilities,
        refs,
    } = c.handshake(Service::UploadPack, &[])?;
    assert_eq!(actual_protocol, Protocol::V1);
    assert_eq!(
        capabilities
            .iter()
            .map(|c| (c.name().to_owned(), c.value().map(ToOwned::to_owned)))
            .collect::<Vec<_>>(),
        [
            ("multi_ack", None),
            ("thin-pack", None),
            ("side-band", None),
            ("side-band-64k", None),
            ("ofs-delta", None),
            ("shallow", None),
            ("deepen-since", None),
            ("deepen-not", None),
            ("deepen-relative", None),
            ("no-progress", None),
            ("include-tag", None),
            ("multi_ack_detailed", None),
            ("allow-tip-sha1-in-want", None),
            ("allow-reachable-sha1-in-want", None),
            ("no-done", None),
            ("symref", Some("HEAD:refs/heads/main")),
            ("filter", None),
            ("agent", Some("git/github-gdf51a71f0236"))
        ]
        .iter()
        .map(|(n, v)| (
            n.as_bytes().as_bstr().to_owned(),
            v.map(|v| v.as_bytes().as_bstr().to_owned())
        ))
        .collect::<Vec<_>>()
    );
    let refs = refs
        .expect("v1 protocol provides refs")
        .lines()
        .map_while(std::result::Result::ok)
        .collect::<Vec<_>>();
    assert_eq!(
        refs,
        vec![
            "73a6868963993a3328e7d8fe94e5a6ac5078a944 HEAD",
            "73a6868963993a3328e7d8fe94e5a6ac5078a944 refs/heads/main",
            "8e472f9ccc7d745927426cbb2d9d077de545aa4e refs/pull/13/head",
            "1a33becbfa6aaf7661824ce40016acb8c179f13c refs/pull/14/head",
            "add2e3e8d155571154c8816cf57f473a6e4d8d31 refs/pull/2/head",
            "dce0ea858eef7ff61ad345cc5cdac62203fb3c10 refs/tags/gix-commitgraph-v0.0.0",
            "21c9b7500cb144b3169a6537961ec2b9e865be81 refs/tags/gix-commitgraph-v0.0.0^{}",
            "7ba6656568da186d153d66f26990b9b364ea9609 refs/tags/gix-features-v0.1.0",
            "5688a3427ff3673e1422d43106f4d685fa837aed refs/tags/gix-features-v0.1.0^{}",
            "92945a59059bf044744639673f1a0f5b314762ee refs/tags/gix-features-v0.2.0",
            "0bb831480d8657e1bb29ee7009aeac673471403e refs/tags/gix-features-v0.2.0^{}",
            "97e1d77270a8f9cbff19baf3803de8b4f5a339bf refs/tags/gix-features-v0.3.0",
            "4351e2871c9dcf342b8471fffa74cae338a53269 refs/tags/gix-features-v0.3.0^{}",
            "d5f78373a75de13ef3c08eedf03e616b2ec395f2 refs/tags/gix-features-v0.4.0",
            "9d6b8790e2edd7fa01b3239adff86a7cd2393f10 refs/tags/gix-features-v0.4.0^{}",
            "be64896ed543437b67e939c36ecd70945e100d6c refs/tags/gix-object-v0.1.0",
            "5688a3427ff3673e1422d43106f4d685fa837aed refs/tags/gix-object-v0.1.0^{}",
            "7b34dc75ac5010741c0675d8c3a9645adb9b2ee1 refs/tags/gix-object-v0.3.0",
            "e8df6c1ffb7afa27aff9abbe11c7e4b80d19b61e refs/tags/gix-object-v0.3.0^{}",
            "2249ae57005b7c5ff94409bbe0e3213cbfd1745f refs/tags/gix-odb-v0.1.0",
            "2b80181ad428a9bf267a9660886f347a850fc76f refs/tags/gix-odb-v0.1.0^{}",
            "a9bb4d08a8c159d2444615ce9f9bc68f40fe98b1 refs/tags/gix-odb-v0.3.0",
            "e8df6c1ffb7afa27aff9abbe11c7e4b80d19b61e refs/tags/gix-odb-v0.3.0^{}",
            "d5d9eabaa9f190e535771c8dcc9fd1bcf69b7947 refs/tags/gix-packetline-v0.1.0",
            "9d6b8790e2edd7fa01b3239adff86a7cd2393f10 refs/tags/gix-packetline-v0.1.0^{}",
            "defd2a7783ab4618f41c270477921aa2336693db refs/tags/gix-protocol-v0.0.0",
            "14615143dc170217ca4acc80191f4e6725dc460a refs/tags/gix-protocol-v0.0.0^{}",
            "7e168eef62b8ad6ddd49e4e50d500761b84cfb4f refs/tags/gix-ref-v0.1.0",
            "e66c9ed041c7ebede869e899ecd4398fee47028b refs/tags/gix-ref-v0.1.0^{}",
            "fde229329d5d4540d21a04dcaf8cfb13a1e8a8c5 refs/tags/gix-ref-v0.2.0",
            "d350a13784685ea82b84646b18736986aeb68146 refs/tags/gix-ref-v0.2.0^{}",
            "4f75945daf9e0a669b694b0652c5a7e8a6dd2246 refs/tags/gix-ref-v0.3.0",
            "e8df6c1ffb7afa27aff9abbe11c7e4b80d19b61e refs/tags/gix-ref-v0.3.0^{}",
            "058e7f3f554f37f05cc9aaf0c86b4bbe8bea9242 refs/tags/git-repository-v0.1.0",
            "2b80181ad428a9bf267a9660886f347a850fc76f refs/tags/git-repository-v0.1.0^{}",
            "74b85f2bc7a9bcdd59218ee54135d5dd3a8dbd72 refs/tags/git-repository-v0.3.0",
            "e8df6c1ffb7afa27aff9abbe11c7e4b80d19b61e refs/tags/git-repository-v0.3.0^{}",
            "40046d9f4ab51a8895e8de8a3ed4e213d87f042e refs/tags/gix-transport-v0.0.0",
            "19e7fec7deb5a6419f36a2732c90006377414181 refs/tags/gix-transport-v0.0.0^{}",
            "64bdbb4ef5415d4cfb088fbbdc8f5f6dca37aeca refs/tags/gix-tui-v0.0.0",
            "a0b73afdd1df9b1096f0c6fe388f795a6dfe7f33 refs/tags/gix-tui-v0.0.0^{}",
            "320c79b59068fc5f0fc11d331de7352bb1952f10 refs/tags/gix-url-v0.0.0",
            "fd2e5bab97f09666c983634fa89947a4bed1c92d refs/tags/gix-url-v0.0.0^{}",
            "58cbf2153987f6f4e91bd58074a1dd648f30f932 refs/tags/gitoxide-core-v0.1.0",
            "19e7fec7deb5a6419f36a2732c90006377414181 refs/tags/gitoxide-core-v0.1.0^{}",
            "640ce76991e36035af707ec4f9afc550cc33cb58 refs/tags/gitoxide-core-v0.3.0",
            "e8df6c1ffb7afa27aff9abbe11c7e4b80d19b61e refs/tags/gitoxide-core-v0.3.0^{}",
            "df1d23e4e6c489a74ab6c6845de49e54fe5a8f4d refs/tags/v0.1.0",
            "19e7fec7deb5a6419f36a2732c90006377414181 refs/tags/v0.1.0^{}",
            "7443892cb6b7925d98687903ab6d7ee0bdd1e9cf refs/tags/v0.3.0",
            "e8df6c1ffb7afa27aff9abbe11c7e4b80d19b61e refs/tags/v0.3.0^{}"
        ]
    );

    assert_eq!(
        server
            .received_as_string()
            .lines()
            .map(str::to_lowercase)
            .filter(ignore_reqwest_content_length)
            .collect::<HashSet<_>>(),
        format!(
            "GET /path/not/important/due/to/mock/info/refs?service=git-upload-pack HTTP/1.1
Host: 127.0.0.1:{}
Accept: */*
User-Agent: git/oxide-{}

",
            server.addr.port(),
            env!("CARGO_PKG_VERSION")
        )
        .lines()
        .map(str::to_lowercase)
        .collect::<HashSet<_>>()
    );
    Ok(())
}

#[test]
fn clone_v1() -> TestResult {
    let (server, mut c) = mock::serve_and_connect(
        "v1/http-handshake.response",
        "path/not/important/due/to/mock",
        Protocol::V1,
    )?;
    let SetServiceResponse { refs, .. } =
        c.handshake(Service::UploadPack, &[("key", Some("value")), ("value-only", None)])?;
    io::copy(&mut refs.expect("refs in protocol V1"), &mut io::sink())?;
    assert_eq!(
        server
            .received_as_string()
            .lines()
            .map(str::to_lowercase)
            .find(|l| l.starts_with("git-protocol"))
            .expect("git-protocol header"),
        "git-protocol: key=value:value-only",
        "it writes extra-parameters without the version"
    );

    server.next_read_and_respond_with(fixture_bytes("v1/http-clone.response"));
    let mut writer = c.request(
        client::WriteMode::OneLfTerminatedLinePerWriteCall,
        client::MessageKind::Text(b"done"),
        false,
    )?;
    writer.write_all(b"hello")?;
    writer.write_all(b"world")?;

    let mut reader = writer.into_read()?;
    let mut line = String::new();
    reader.read_line(&mut line)?;
    assert_eq!(line, "NAK\n", "we receive a NAK in text mode before the PACK is sent");

    let messages = Rc::new(RefCell::new(Vec::<String>::new()));
    reader.set_progress_handler(Some(Box::new({
        let sb = messages.clone();
        move |is_err, data| {
            assert!(!is_err);
            sb.deref()
                .borrow_mut()
                .push(std::str::from_utf8(data).expect("valid utf8").to_owned());
            std::ops::ControlFlow::Continue(())
        }
    })));
    let mut pack = Vec::new();
    reader.read_to_end(&mut pack)?;
    assert_eq!(pack.len(), 876, "we receive the whole pack…");
    drop(reader);

    let sidebands = Rc::try_unwrap(messages).expect("no other handle").into_inner();
    assert_eq!(sidebands.len(), 3);
    assert_eq!(
        server
            .received_as_string()
            .lines()
            .map(str::to_lowercase)
            .filter(|l| !l.starts_with("expect: "))
            .collect::<HashSet<_>>(),
        format!(
            "POST /path/not/important/due/to/mock/git-upload-pack HTTP/1.1
Host: 127.0.0.1:{}
User-Agent: git/oxide-{}
Content-Type: application/x-git-upload-pack-request
Content-Length: 29
Accept: application/x-git-upload-pack-result

000ahello
000aworld
0009done",
            server.addr.port(),
            env!("CARGO_PKG_VERSION")
        )
        .lines()
        .map(str::to_lowercase)
        .collect::<HashSet<_>>()
    );
    Ok(())
}

#[test]
fn handshake_and_lsrefs_and_fetch_v2() -> TestResult {
    handshake_and_lsrefs_and_fetch_v2_impl("v2/http-handshake.response")
}

#[test]
fn handshake_and_lsrefs_and_fetch_v2_googlesource() -> TestResult {
    let (_server, mut c) = mock::serve_and_connect(
        "v2/http-no-newlines-handshake.response",
        "path/not/important/due/to/mock",
        Protocol::V2,
    )?;
    assert!(
        !c.connection_persists_across_multiple_requests(),
        "http connections are never stateful"
    );
    let SetServiceResponse {
        actual_protocol,
        capabilities,
        refs,
    } = c.handshake(Service::UploadPack, &[("value-only", None), ("key", Some("value"))])?;
    assert_eq!(actual_protocol, Protocol::V2);
    assert!(
        refs.is_none(),
        "refs are only returned in V1, as V2 favors a separate command (with more options)"
    );
    assert_eq!(
        capabilities
            .iter()
            .map(|v| {
                (
                    v.name().to_owned(),
                    v.values().map(|v| v.map(ToOwned::to_owned).collect::<Vec<_>>()),
                )
            })
            .collect::<Vec<_>>(),
        [
            ("ls-refs", None),
            (
                "fetch",
                Some(
                    &[
                        "filter",
                        "ref-in-want",
                        "sideband-all",
                        "packfile-uris",
                        "wait-for-done",
                        "shallow"
                    ][..]
                )
            ),
            ("server-option", None),
            ("session-id", None),
        ]
        .iter()
        .map(|(k, v)| (
            k.as_bytes().into(),
            v.map(|v| v.iter().map(|v| v.as_bytes().into()).collect::<Vec<_>>())
        ))
        .collect::<Vec<_>>()
    );
    Ok(())
}

#[test]
fn handshake_and_lsrefs_and_fetch_v2_service_announced() -> TestResult {
    handshake_and_lsrefs_and_fetch_v2_impl("v2/http-handshake-service-announced.response")
}

#[test]
fn handshake_v2_surfaces_sha256_object_format() -> TestResult {
    let (_server, mut c) = mock::serve_and_connect(
        "v2/http-handshake-sha256.response",
        "path/not/important/due/to/mock",
        Protocol::V2,
    )?;
    let SetServiceResponse {
        actual_protocol,
        capabilities,
        refs,
    } = c.handshake(Service::UploadPack, &[])?;
    assert_eq!(actual_protocol, Protocol::V2);
    assert!(
        refs.is_none(),
        "refs are only returned in V1, as V2 favors a separate command (with more options)"
    );
    assert_eq!(
        capabilities
            .iter()
            .map(|v| (v.name().to_owned(), v.value().map(ToOwned::to_owned)))
            .collect::<Vec<_>>(),
        [
            ("agent", Some("git/github-gdf51a71f0236")),
            ("ls-refs", None),
            ("fetch", Some("shallow filter")),
            ("server-option", None),
            ("object-format", Some("sha256")),
        ]
        .iter()
        .map(|(k, v)| (k.as_bytes().into(), v.map(|v| v.as_bytes().into())))
        .collect::<Vec<_>>(),
        "the sha256 object-format advertised over http is surfaced from the V2 handshake"
    );
    Ok(())
}

fn handshake_and_lsrefs_and_fetch_v2_impl(handshake_fixture: &str) -> TestResult {
    let (server, mut c) = mock::serve_and_connect(handshake_fixture, "path/not/important/due/to/mock", Protocol::V2)?;
    assert!(
        !c.connection_persists_across_multiple_requests(),
        "http connections are never stateful"
    );
    let SetServiceResponse {
        actual_protocol,
        capabilities,
        refs,
    } = c.handshake(Service::UploadPack, &[("value-only", None), ("key", Some("value"))])?;
    assert_eq!(actual_protocol, Protocol::V2);
    assert!(
        refs.is_none(),
        "refs are only returned in V1, as V2 favors a separate command (with more options)"
    );
    assert_eq!(
        capabilities
            .iter()
            .map(|v| {
                (
                    v.name().to_owned(),
                    v.values().map(|v| v.map(ToOwned::to_owned).collect::<Vec<_>>()),
                )
            })
            .collect::<Vec<_>>(),
        [
            ("agent", Some(&["git/github-gdf51a71f0236"][..])),
            ("ls-refs", None),
            ("fetch", Some(&["shallow", "filter"])),
            ("server-option", None)
        ]
        .iter()
        .map(|(k, v)| (
            k.as_bytes().into(),
            v.map(|v| v.iter().map(|v| v.as_bytes().into()).collect::<Vec<_>>())
        ))
        .collect::<Vec<_>>()
    );

    assert_eq!(
        server
            .received_as_string()
            .lines()
            .map(str::to_lowercase)
            .filter(ignore_reqwest_content_length)
            .collect::<HashSet<_>>(),
        format!(
            "GET /path/not/important/due/to/mock/info/refs?service=git-upload-pack HTTP/1.1
Host: 127.0.0.1:{}
Accept: */*
User-Agent: git/oxide-{}
Git-Protocol: version=2:value-only:key=value

",
            server.addr.port(),
            env!("CARGO_PKG_VERSION")
        )
        .lines()
        .map(str::to_lowercase)
        .collect::<HashSet<_>>()
    );

    server.next_read_and_respond_with(fixture_bytes("v2/http-lsrefs.response"));
    drop(refs);
    let res = c.invoke(
        "ls-refs",
        [("without-value", None), ("with-value", Some("value"))].iter().copied(),
        Some(vec!["arg1".as_bytes().as_bstr().to_owned()].into_iter()),
        false,
    )?;
    assert_eq!(
        res.lines().collect::<std::result::Result<Vec<_>, _>>()?,
        vec![
            "808e50d724f604f69ab93c6da2919c014667bedb HEAD symref-target:refs/heads/master",
            "808e50d724f604f69ab93c6da2919c014667bedb refs/heads/master"
        ]
    );

    assert_eq!(
        server
            .received_as_string()
            .lines()
            .map(str::to_lowercase)
            .filter(|l| !l.starts_with("expect: "))
            .collect::<HashSet<_>>(),
        format!(
            "POST /path/not/important/due/to/mock/git-upload-pack HTTP/1.1
Host: 127.0.0.1:{}
User-Agent: git/oxide-{}
Content-Type: application/x-git-upload-pack-request
Content-Length: 76
Accept: application/x-git-upload-pack-result
Git-Protocol: version=2

0014command=ls-refs
0012without-value
0015with-value=value
00010009arg1
0000",
            server.addr.port(),
            env!("CARGO_PKG_VERSION")
        )
        .lines()
        .map(str::to_lowercase)
        .collect::<HashSet<_>>()
    );

    server.next_read_and_respond_with(fixture_bytes("v2/http-fetch.response"));
    let mut res = c.invoke(
        "fetch",
        Vec::<(_, Option<&str>)>::new().into_iter(),
        None::<IntoIter<bstr::BString>>,
        false,
    )?;
    let mut line = String::new();
    res.read_line(&mut line)?;
    assert_eq!(line, "packfile\n");

    let messages = Rc::new(RefCell::new(Vec::<String>::new()));
    res.set_progress_handler(Some(Box::new({
        let sb = messages.clone();
        move |is_err, data| {
            assert!(!is_err);
            sb.deref()
                .borrow_mut()
                .push(std::str::from_utf8(data).expect("valid utf8").to_owned());
            std::ops::ControlFlow::Continue(())
        }
    })));

    let mut pack = Vec::new();
    res.read_to_end(&mut pack)?;
    assert_eq!(pack.len(), 876);

    drop(res);
    let messages = Rc::try_unwrap(messages).expect("no other handle").into_inner();
    assert_eq!(messages.len(), 5);

    let actual = server.received_as_string();
    let expected = format!(
        "POST /path/not/important/due/to/mock/git-upload-pack HTTP/1.1
Host: 127.0.0.1:{}
User-Agent: git/oxide-{}
Content-Type: application/x-git-upload-pack-request
Accept: application/x-git-upload-pack-result
Git-Protocol: version=2
Content-Length: 22

0012command=fetch
0000",
        server.addr.port(),
        env!("CARGO_PKG_VERSION")
    );
    assert_eq!(
        actual
            .lines()
            .filter(|l| !l.starts_with("expect: "))
            .map(str::to_lowercase)
            .collect::<HashSet<_>>(),
        expected.lines().map(str::to_lowercase).collect::<HashSet<_>>()
    );
    Ok(())
}

#[test]
fn check_content_type_is_case_insensitive() -> TestResult {
    let (_server, mut client) = mock::serve_and_connect(
        "v2/http-handshake-lowercase-headers.response",
        "path/not/important/due/to/mock",
        Protocol::V2,
    )?;
    let result = client.handshake(Service::UploadPack, &[]);
    assert!(result.is_ok());
    Ok(())
}

fn ignore_reqwest_content_length(header_line: &String) -> bool {
    header_line != "content-length: 0"
}
