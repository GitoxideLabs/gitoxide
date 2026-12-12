use std::{
    io::{self, Read, Write},
    net::TcpListener,
    time::{Duration, Instant},
};

#[cfg(feature = "http-client-reqwest")]
use gix_error::{ErrorExt, ResultExt};
use gix_transport::client::blocking_io::http::{self, Http, options::ProxyFallback};

use super::Remote;
use crate::http_helpers::read_request_lines;

fn proxy_environment() -> gix_testtools::Env<'static> {
    [
        "http_proxy",
        "HTTP_PROXY",
        "https_proxy",
        "HTTPS_PROXY",
        "all_proxy",
        "ALL_PROXY",
        "no_proxy",
        "NO_PROXY",
    ]
    .into_iter()
    .fold(gix_testtools::Env::new(), gix_testtools::Env::unset)
}

fn accept(listener: TcpListener) -> io::Result<std::net::TcpStream> {
    listener.set_nonblocking(true)?;
    let deadline = Instant::now() + Duration::from_secs(5);
    let stream = loop {
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(err) if err.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(err) => return Err(err),
        }
    };
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    Ok(stream)
}

fn serve(listener: TcpListener, status: Option<u16>) -> std::thread::JoinHandle<io::Result<Vec<String>>> {
    std::thread::spawn(move || {
        let stream = accept(listener)?;
        let mut reader = io::BufReader::new(stream);
        let lines = read_request_lines(&mut reader);
        let body_len = lines
            .iter()
            .find_map(|line| {
                line.to_ascii_lowercase()
                    .strip_prefix("content-length:")?
                    .trim()
                    .parse()
                    .ok()
            })
            .unwrap_or(0);
        reader.read_exact(&mut vec![0; body_len])?;
        if let Some(status) = status {
            write!(
                reader.get_mut(),
                "HTTP/1.1 {status} status\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok"
            )?;
        }
        Ok(lines)
    })
}

fn request<H: Http>(
    remote: &mut H,
    url: &str,
    listener: TcpListener,
    post: bool,
) -> gix_testtools::Result<Vec<String>> {
    let server = serve(listener, Some(200));
    let response = if post {
        let mut response = remote.post(
            url,
            url,
            ["Accept: */*"],
            http::PostBodyDataKind::BoundedAndFitsIntoMemory,
        )?;
        response.post_body.write_all(b"pack")?;
        drop(response.post_body);
        http::GetResponse {
            headers: response.headers,
            body: response.body,
        }
    } else {
        remote.get(url, url, ["Accept: */*"])?
    };
    let mut headers = response.headers;
    let mut body = response.body;
    io::copy(&mut headers, &mut io::sink())?;
    let mut received = String::new();
    body.read_to_string(&mut received)?;
    assert_eq!(received, "ok", "the request must reach the selected listener");
    Ok(server.join().expect("recording server must not panic")?)
}

#[test]
fn configured_proxy_is_used_for_get_and_post() -> gix_testtools::Result {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let _env = proxy_environment();
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let mut remote = Remote::default();
    remote.configure(&http::Options {
        // Also exercise curl's scheme-less proxy syntax.
        proxy: Some(listener.local_addr()?.to_string()),
        no_proxy: Some(String::new()),
        ..Default::default()
    })?;
    let url = "http://git.invalid/repo/info/refs?service=git-upload-pack";
    for (post, method) in [(false, "GET"), (true, "POST")] {
        let lines = request(&mut remote, url, listener.try_clone()?, post)?;
        assert_eq!(
            lines[0],
            format!("{method} {url} HTTP/1.1"),
            "the proxy receives an absolute URL"
        );
    }
    let proxy = listener.local_addr()?.to_string();
    let server = serve(listener, Some(200));
    let directory = gix_testtools::tempfile::tempdir()?;
    gix_testtools::git_command(directory.path())
        .args([
            "-c",
            &format!("http.proxy={proxy}"),
            "ls-remote",
            "http://git.invalid/repo",
        ])
        .output()?;
    let lines = server.join().expect("recording server must not panic")?;
    assert_eq!(
        lines[0],
        format!("GET {url} HTTP/1.1"),
        "Git uses the same proxy request target"
    );
    Ok(())
}

#[test]
fn ambient_proxy_environment_is_ignored_by_default() -> gix_testtools::Result {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let proxy = format!("http://{}", listener.local_addr()?);
    let environment = proxy_environment().set("http_proxy", proxy.clone());
    let url = format!("{proxy}/repo");
    let lines = request(&mut Remote::default(), &url, listener.try_clone()?, false)?;
    assert_eq!(
        lines[0], "GET /repo HTTP/1.1",
        "the default transport goes directly to the origin despite ambient http_proxy"
    );

    let _env = environment.set("NO_PROXY", "*");
    let mut remote = Remote::default();
    remote.configure(&http::Options {
        proxy: Some(proxy),
        ..Default::default()
    })?;
    let lines = request(&mut remote, &url, listener, false)?;
    assert_eq!(
        lines[0],
        format!("GET {url} HTTP/1.1"),
        "ambient NO_PROXY cannot bypass an explicitly configured proxy"
    );
    Ok(())
}

#[test]
fn standalone_connector_can_opt_into_the_proxy_environment() -> gix_testtools::Result {
    use gix_transport::{Service, client::blocking_io::connect};

    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let proxy = format!("http://{}", listener.local_addr()?);
    let url = format!("{proxy}/repo");
    let environment = proxy_environment().set("http_proxy", proxy);
    let mut transport = connect::connect(
        url.as_str(),
        connect::Options {
            use_proxy_environment: true,
            ..Default::default()
        },
    )?;
    let _environment = environment.set("no_proxy", "*");
    let server = serve(listener, Some(403));
    assert!(
        transport.handshake(Service::UploadPack, &[]).is_err(),
        "the recording proxy stops the handshake"
    );
    let lines = server.join().expect("recording server must not panic")?;
    assert_eq!(
        lines[0],
        format!("GET {url}/info/refs?service=git-upload-pack HTTP/1.1"),
        "standalone connections use the snapshot taken before the bypass was set"
    );
    Ok(())
}

#[test]
fn configured_proxy_and_empty_bypass_override_environment_snapshot() -> gix_testtools::Result {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let fallback = TcpListener::bind("127.0.0.1:0")?;
    let configured = TcpListener::bind("127.0.0.1:0")?;
    let _env = proxy_environment()
        .set("http_proxy", format!("http://{}", fallback.local_addr()?))
        .set("no_proxy", "*");
    let mut options = http::Options {
        proxy_fallback: ProxyFallback::from_environment(),
        ..Default::default()
    };
    let mut remote = Remote::default();
    let url = format!("http://{}/repo", fallback.local_addr()?);
    remote.configure(&options)?;
    let lines = request(&mut remote, &url, fallback.try_clone()?, false)?;
    assert_eq!(lines[0], "GET /repo HTTP/1.1", "the captured bypass applies");

    options.no_proxy = Some(String::new());
    remote.configure(&options)?;
    let lines = request(&mut remote, &url, fallback, false)?;
    assert_eq!(
        lines[0],
        format!("GET {url} HTTP/1.1"),
        "an empty bypass overrides the captured bypass"
    );

    options.proxy = Some(format!("http://{}", configured.local_addr()?));
    remote.configure(&options)?;
    let lines = request(&mut remote, &url, configured, false)?;
    assert_eq!(
        lines[0],
        format!("GET {url} HTTP/1.1"),
        "the configured proxy overrides the captured proxy"
    );
    Ok(())
}

#[test]
fn bypass_and_empty_proxy_use_direct_connection() -> gix_testtools::Result {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let unused = TcpListener::bind("127.0.0.1:0")?;
    let proxy_url = format!("http://{}", unused.local_addr()?);
    drop(unused);
    for (proxy, no_proxy) in [
        (proxy_url.clone(), "*"),
        ("htpp://proxy.invalid".into(), "*"),
        (proxy_url.clone(), "example.com,127.0.0.1"),
        (proxy_url.clone(), "127.0.0.0/8"),
        (String::new(), ""),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let url = format!("http://{}/repo", listener.local_addr()?);
        let mut remote = Remote::default();
        remote.configure(&http::Options {
            proxy: Some(proxy),
            no_proxy: Some(no_proxy.into()),
            proxy_fallback: ProxyFallback {
                http: Some(proxy_url.clone()),
                ..Default::default()
            },
            ..Default::default()
        })?;
        let lines = request(&mut remote, &url, listener, false)?;
        assert_eq!(
            lines[0], "GET /repo HTTP/1.1",
            "bypassed requests go directly to the origin"
        );
    }
    Ok(())
}

#[test]
fn reconfiguration_changes_proxy() -> gix_testtools::Result {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let _env = proxy_environment();
    let mut remote = Remote::default();
    for _ in 0..2 {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        remote.configure(&http::Options {
            proxy: Some(format!("http://{}", listener.local_addr()?)),
            no_proxy: Some(String::new()),
            ..Default::default()
        })?;
        request(&mut remote, "http://git.invalid/repo", listener, false)?;
    }

    // The same listener can act as proxy or origin; the request target identifies the route.
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let proxy_url = format!("http://{}", listener.local_addr()?);
    let url = format!("{proxy_url}/repo");
    let mut options = http::Options {
        proxy: Some(proxy_url),
        no_proxy: Some("*".into()),
        ..Default::default()
    };
    remote.configure(&options)?;
    let lines = request(&mut remote, &url, listener.try_clone()?, false)?;
    assert_eq!(lines[0], "GET /repo HTTP/1.1", "the bypass routes directly");

    options.no_proxy = None;
    remote.configure(&options)?;
    let lines = request(&mut remote, &url, listener.try_clone()?, false)?;
    assert_eq!(
        lines[0],
        format!("GET {url} HTTP/1.1"),
        "removing the bypass restores proxy routing"
    );

    remote.configure(&http::Options::default())?;
    let lines = request(&mut remote, &url, listener, false)?;
    assert_eq!(
        lines[0], "GET /repo HTTP/1.1",
        "removing the proxy restores the direct route"
    );
    Ok(())
}

fn check_proxy_credentials<H: Http + Default>(
    use_helper: bool,
    bypass: bool,
    status: Option<u16>,
    https: bool,
    use_fallback: bool,
) -> gix_testtools::Result {
    use std::sync::{Arc, Mutex};

    use gix_credentials::{helper::Action, protocol::Context};

    let listener = TcpListener::bind("127.0.0.1:0")?;
    let address = listener.local_addr()?;
    let mut options = http::Options {
        proxy: Some(format!(
            "http://user{}@{address}",
            if use_helper { "" } else { ":p%3Aass" }
        )),
        proxy_auth_method: http::options::ProxyAuthMethod::Basic,
        no_proxy: Some(if bypass { "127.0.0.1" } else { "" }.into()),
        ..Default::default()
    };
    let actions = Arc::new(Mutex::new(Vec::new()));
    if use_helper {
        let actions = actions.clone();
        options.proxy_authenticate = Some((
            Action::get_for_url(options.proxy.as_deref().expect("proxy is set")),
            Arc::new(Mutex::new(move |action: Action| {
                actions.lock().expect("no panics").push(action.as_arg(true).to_owned());
                if bypass {
                    return Ok(None);
                }
                Ok(if let Action::Get(_) = action {
                    Some(gix_credentials::protocol::Outcome {
                        credentials: gix_sec::identity::Credentials::UsernamePassword {
                            username: "user".into(),
                            password: "p:ass".into(),
                            oauth_refresh_token: None,
                        },
                        next: Context {
                            username: Some("user".into()),
                            password: Some("p:ass".into()),
                            ..Default::default()
                        }
                        .into(),
                    })
                } else {
                    None
                })
            })),
        ));
    }
    if use_fallback {
        if https {
            options.proxy_fallback.https = options.proxy.take();
        } else {
            options.proxy_fallback.http = options.proxy.take();
        }
    }
    let mut remote = H::default();
    remote.configure(&options)?;
    let url = if bypass {
        format!("http://{address}/repo")
    } else if https {
        "https://git.invalid/repo".into()
    } else {
        "http://git.invalid/repo".into()
    };
    let server = serve(listener, status);
    let mut response = remote.get(&url, &url, ["Accept: */*"])?;
    let result = io::copy(&mut response.headers, &mut io::sink());
    assert_eq!(
        result.is_ok(),
        !https && status.is_some_and(|status| status < 400),
        "HTTP errors and dropped connections are reported: {status:?}"
    );
    io::copy(&mut response.body, &mut io::sink())?;
    let lines = server.join().expect("recording server must not panic")?;
    if https {
        assert_eq!(
            lines[0], "CONNECT git.invalid:443 HTTP/1.1",
            "HTTPS authenticates the proxy tunnel"
        );
    }
    let proxy_auth = lines
        .iter()
        .find(|line| line.to_ascii_lowercase().starts_with("proxy-authorization:"));
    assert_eq!(
        proxy_auth.and_then(|line| line.split_once(':').map(|(_, value)| value.trim())),
        (!bypass).then_some("Basic dXNlcjpwOmFzcw=="),
        "decoded credentials authenticate only requests that use the proxy: helper={use_helper}, bypass={bypass}"
    );
    assert!(
        !lines
            .iter()
            .any(|line| line.to_ascii_lowercase().starts_with("authorization:")),
        "proxy credentials must never become origin credentials"
    );
    if use_helper {
        let expected = match status {
            _ if bypass => Vec::new(),
            Some(407) => vec!["get", "erase"],
            Some(_) if !https => vec!["get", "store"],
            _ => vec!["get"],
        };
        assert_eq!(
            *actions.lock().expect("no panics"),
            expected,
            "only proxy authentication rejection invalidates credentials: status={status:?}, https={https}, response={result:?}"
        );
    }
    Ok(())
}

#[test]
fn basic_proxy_credentials_do_not_authenticate_the_origin() -> gix_testtools::Result {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let _env = proxy_environment();
    for bypass in [false, true] {
        check_proxy_credentials::<Remote>(false, bypass, Some(200), false, false)?;
    }
    check_proxy_credentials::<Remote>(true, false, Some(200), false, false)?;
    Ok(())
}

/// Record each request until a `DONE` request, answering each on its own connection with a `407` offering
/// `challenge`, or with `answer` as status and body if it carries `Proxy-Authorization`.
/// If `final_trailer` is set, the authorized response ends with a chunked trailer and has no body.
#[cfg(feature = "http-client-curl")]
fn serve_proxy_challenge(
    listener: TcpListener,
    challenge: &'static str,
    answer: (u16, &'static str),
    final_trailer: Option<&'static str>,
) -> std::thread::JoinHandle<io::Result<Vec<Vec<String>>>> {
    std::thread::spawn(move || {
        let mut requests = Vec::new();
        loop {
            let mut reader = io::BufReader::new(accept(listener.try_clone()?)?);
            let mut lines = read_request_lines(&mut reader);
            if lines.first().is_some_and(|line| line == "DONE") {
                return Ok(requests);
            }
            let body_len = lines
                .iter()
                .find_map(|line| {
                    line.to_ascii_lowercase()
                        .strip_prefix("content-length:")?
                        .trim()
                        .parse()
                        .ok()
                })
                .unwrap_or(0);
            if body_len > 0 {
                let mut body = vec![0; body_len];
                reader.read_exact(&mut body)?;
                lines.push(String::from_utf8_lossy(&body).into_owned());
            }
            let authorized = lines
                .iter()
                .any(|line| line.to_ascii_lowercase().starts_with("proxy-authorization:"));
            requests.push(lines);
            let (status, body) = if authorized { answer } else { (407, "denied") };
            let challenge = if status == 407 {
                format!("Proxy-Authenticate: {challenge}\r\n")
            } else {
                String::new()
            };
            if authorized && let Some(trailer) = final_trailer {
                write!(
                    reader.get_mut(),
                    "HTTP/1.1 {status} Status\r\n{challenge}Transfer-Encoding: chunked\r\n\
                     Trailer: X-Proxy-Result\r\nConnection: close\r\n\r\n0\r\n{trailer}\r\n\r\n"
                )?;
                continue;
            }
            write!(
                reader.get_mut(),
                "HTTP/1.1 {status} Status\r\n{challenge}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )?;
        }
    })
}

/// Request with proxy credentials through a proxy that answers every request with `407` and `challenge`,
/// and return the `Proxy-Authorization` headers it received.
#[cfg(feature = "http-client-curl")]
fn curl_proxy_authorization_headers(
    method: http::options::ProxyAuthMethod,
    challenge: &'static str,
) -> gix_testtools::TestResult<Vec<String>> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let address = listener.local_addr()?;
    let proxy = serve_proxy_challenge(listener, challenge, (407, ""), None);
    let mut remote = http::curl::Curl::default();
    remote.configure(&http::Options {
        proxy: Some(format!("http://user:secret@{address}")),
        proxy_auth_method: method,
        ..Default::default()
    })?;
    let url = "http://git.invalid/repo";
    // Errors are expected, as the proxy rejects every request.
    // Read headers to EOF so curl, which writes them into a one-message pipe, can finish.
    if let Ok(mut response) = remote.get(url, url, ["Accept: */*"]) {
        while !matches!(response.headers.read(&mut [0; 64]), Ok(0)) {}
        io::copy(&mut response.body, &mut io::sink()).ok();
    }
    std::net::TcpStream::connect(address)?.write_all(b"DONE\r\n\r\n")?;
    let lines = proxy.join().expect("recording proxy must not panic")?.concat();
    assert_eq!(
        lines.first(),
        Some(&format!("GET {url} HTTP/1.1")),
        "the recording proxy must see the GET for {method:?}"
    );
    Ok(lines
        .into_iter()
        .filter(|line| line.to_ascii_lowercase().starts_with("proxy-authorization:"))
        .collect())
}

#[cfg(feature = "http-client-curl")]
#[test]
fn curl_answers_proxy_challenges_with_credentials() -> gix_testtools::Result {
    use std::sync::{Arc, Mutex};

    use gix_credentials::{helper::Action, protocol::Context};
    use http::options::ProxyAuthMethod;

    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let _env = proxy_environment();
    let basic = r#"Basic realm="gix""#;
    let digest = r#"Digest realm="gix", nonce="gix-nonce", qop="auth""#;
    for (method, challenge, answer, trailer) in [
        (ProxyAuthMethod::AnyAuth, basic, (200, "ok"), None),
        (ProxyAuthMethod::AnyAuth, digest, (200, "ok"), None),
        (ProxyAuthMethod::Digest, digest, (200, "ok"), None),
        // A final 407 is reported whether or not it has a body.
        (ProxyAuthMethod::AnyAuth, basic, (407, "denied"), None),
        (ProxyAuthMethod::Digest, digest, (407, ""), None),
        // A numeric trailer value cannot start a new response.
        (ProxyAuthMethod::Digest, digest, (407, ""), Some("X-Proxy-Result: 200")),
        // Some libcurl versions deliver a malformed trailer that looks like a status line.
        (
            ProxyAuthMethod::Digest,
            digest,
            (407, ""),
            Some("HTTP/1.1 200 X-Proxy-Result: denied"),
        ),
    ] {
        let accepted = answer.0 == 200;
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let address = listener.local_addr()?;
        let proxy = format!("http://user@{address}");
        let actions = Arc::new(Mutex::new(Vec::new()));
        let recorded = actions.clone();
        let mut remote = http::curl::Curl::default();
        remote.configure(&http::Options {
            proxy_authenticate: Some((
                Action::get_for_url(proxy.as_str()),
                Arc::new(Mutex::new(move |action: Action| {
                    recorded.lock().expect("no panics").push(action.as_arg(true).to_owned());
                    Ok(
                        matches!(action, Action::Get(_)).then(|| gix_credentials::protocol::Outcome {
                            credentials: gix_sec::identity::Credentials::UsernamePassword {
                                username: "user".into(),
                                password: "pass".into(),
                                oauth_refresh_token: None,
                            },
                            next: Context {
                                username: Some("user".into()),
                                password: Some("pass".into()),
                                ..Default::default()
                            }
                            .into(),
                        }),
                    )
                })),
            )),
            proxy: Some(proxy),
            proxy_auth_method: method,
            no_proxy: Some(String::new()),
            ..Default::default()
        })?;
        let server = serve_proxy_challenge(listener, challenge, answer, trailer);
        let url = "http://git.invalid/repo";
        let mut response = remote.get(url, url, ["Accept: */*"])?;
        let mut header_text = String::new();
        let headers = response.headers.read_to_string(&mut header_text);
        // Like real callers, stop reading headers after an error, so curl can't block on the header pipe.
        drop(response.headers);
        let mut body = String::new();
        response.body.read_to_string(&mut body)?;
        std::net::TcpStream::connect(address)?.write_all(b"DONE\r\n\r\n")?;
        let requests = server.join().expect("recording proxy must not panic")?;

        let scheme = challenge.split(' ').next().expect("challenges start with a scheme");
        let proxy_auth = requests
            .iter()
            .map(|lines| {
                lines.iter().find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("proxy-authorization").then_some(())?;
                    value.split_whitespace().next()
                })
            })
            .collect::<Vec<_>>();
        assert_eq!(
            proxy_auth,
            [None, Some(scheme)],
            "curl answers the challenge with credentials for the offered scheme: {method:?}"
        );
        if accepted {
            headers?;
            assert_eq!(
                header_text, "Content-Length: 2\r\nConnection: close\r\n\r\n",
                "only the final response's headers reach the caller: {method:?}"
            );
            assert_eq!(body, "ok", "the response after the challenge is the result: {method:?}");
        } else {
            let err = headers.expect_err("a 407 to credentials is final");
            assert!(
                err.to_string().contains("407"),
                "the final 407 is reported: {method:?}: {err}"
            );
        }
        assert_eq!(
            *actions.lock().expect("no panics"),
            ["get", if accepted { "store" } else { "erase" }],
            "only credentials that the proxy rejected are erased: {method:?}"
        );
    }
    Ok(())
}

#[cfg(feature = "http-client-curl")]
#[test]
fn curl_keeps_authenticated_connect_headers_out_of_the_origin_response() -> gix_testtools::Result {
    if !curl::Version::get().feature_ssl() || gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let _env = proxy_environment();
    for status in [200, 407] {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let address = listener.local_addr()?;
        let proxy = serve_proxy_challenge(listener, r#"Basic realm="gix""#, (status, ""), None);
        let mut remote = http::curl::Curl::default();
        remote.configure(&http::Options {
            proxy: Some(format!("http://user:secret@{address}")),
            no_proxy: Some(String::new()),
            ..Default::default()
        })?;
        let url = "https://git.invalid/repo";
        let mut response = remote.get(url, url, ["Accept: */*"])?;
        let mut headers = Vec::new();
        let error = response.headers.read_to_end(&mut headers);
        drop(response);
        std::net::TcpStream::connect(address)?.write_all(b"DONE\r\n\r\n")?;
        let requests = proxy.join().expect("recording proxy must not panic")?;
        assert_eq!(requests.len(), 2, "curl retries CONNECT after the proxy challenge");
        assert!(
            requests
                .iter()
                .all(|lines| lines[0].starts_with("CONNECT git.invalid:443 ")),
            "both requests negotiate the tunnel"
        );
        assert!(
            headers.is_empty(),
            "CONNECT headers must stay out of the origin header stream"
        );
        let error = error.expect_err("the fixture closes before the origin can respond");
        assert_eq!(
            error.to_string().contains("HTTP status 407"),
            status == 407,
            "only a final proxy rejection is reported as a 407: {error}"
        );
    }
    Ok(())
}

/// Smart HTTP fetches `POST` after the initial `GET`, so curl must resend the body after a `407`.
#[cfg(feature = "http-client-curl")]
#[test]
fn curl_resends_post_bodies_after_proxy_challenges() -> gix_testtools::Result {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let _env = proxy_environment();
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let address = listener.local_addr()?;
    let server = serve_proxy_challenge(listener, r#"Basic realm="gix""#, (200, "ok"), None);
    let mut remote = http::curl::Curl::default();
    remote.configure(&http::Options {
        proxy: Some(format!("http://user:secret@{address}")),
        no_proxy: Some(String::new()),
        ..Default::default()
    })?;
    let url = "http://git.invalid/repo/git-upload-pack";
    let mut response = remote.post(
        url,
        url,
        ["Accept: */*"],
        http::PostBodyDataKind::BoundedAndFitsIntoMemory,
    )?;
    response.post_body.write_all(b"pack")?;
    drop(response.post_body);
    let headers = io::copy(&mut response.headers, &mut io::sink());
    drop(response.headers);
    let mut body = String::new();
    let body_result = response.body.read_to_string(&mut body);
    std::net::TcpStream::connect(address)?.write_all(b"DONE\r\n\r\n")?;
    let requests = server.join().expect("recording proxy must not panic")?;
    headers?;
    body_result?;
    assert_eq!(body, "ok", "the response after the challenge is the result");
    assert_eq!(
        requests.iter().map(|lines| lines.last().cloned()).collect::<Vec<_>>(),
        [Some("pack".into()), Some("pack".into())],
        "the retry carries the whole body again"
    );
    Ok(())
}

#[cfg(feature = "http-client-curl")]
#[test]
fn curl_does_not_replay_a_post_to_a_redirect_after_proxy_authentication() -> gix_testtools::Result {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let _env = proxy_environment();
    let proxy = TcpListener::bind("127.0.0.1:0")?;
    let proxy_address = proxy.local_addr()?;
    let destination = TcpListener::bind("127.0.0.1:0")?;
    let destination_address = destination.local_addr()?;
    let proxy = std::thread::spawn(move || -> io::Result<()> {
        let mut first = io::BufReader::new(accept(proxy.try_clone()?)?);
        read_request_lines(&mut first);
        let mut body = [0; 4];
        first.read_exact(&mut body)?;
        first.get_mut().write_all(
            b"HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"gix\"\r\n\
              Content-Length: 0\r\nConnection: close\r\n\r\n",
        )?;
        drop(first);

        let mut retry = io::BufReader::new(accept(proxy)?);
        let headers = read_request_lines(&mut retry);
        assert!(
            headers
                .iter()
                .any(|line| line.to_ascii_lowercase().starts_with("proxy-authorization:")),
            "curl should answer the proxy challenge"
        );
        retry.read_exact(&mut body)?;
        assert_eq!(&body, b"pack", "the auth retry may replay the body to the proxy");
        write!(
            retry.get_mut(),
            "HTTP/1.1 307 Temporary Redirect\r\nLocation: http://{destination_address}/repo\r\n\
             Content-Length: 0\r\nConnection: close\r\n\r\n"
        )
    });
    let destination = std::thread::spawn(move || -> io::Result<usize> {
        let stream = match accept(destination) {
            Ok(stream) => stream,
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => return Ok(0),
            Err(err) => return Err(err),
        };
        let mut reader = io::BufReader::new(stream);
        read_request_lines(&mut reader);
        let len = reader.read(&mut [0; 4])?;
        if len > 0 {
            reader
                .get_mut()
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?;
        }
        Ok(len)
    });
    let mut remote = http::curl::Curl::default();
    remote.configure(&http::Options {
        proxy: Some(format!("http://user:secret@{proxy_address}")),
        no_proxy: Some("127.0.0.1".into()),
        follow_redirects: http::options::FollowRedirects::All,
        ..Default::default()
    })?;
    let url = "http://git.invalid/repo";
    let mut response = remote.post(
        url,
        url,
        ["Accept: */*"],
        http::PostBodyDataKind::BoundedAndFitsIntoMemory,
    )?;
    response.post_body.write_all(b"pack")?;
    drop(response.post_body);
    let headers = io::copy(&mut response.headers, &mut io::sink());
    drop(response.headers);
    let body = io::copy(&mut response.body, &mut io::sink());
    proxy.join().expect("proxy worker must not panic")?;
    assert_eq!(
        destination.join().expect("destination worker must not panic")?,
        0,
        "the redirect target must not receive the POST body"
    );
    assert!(headers.is_err() || body.is_err(), "curl must report the refused rewind");
    Ok(())
}

/// Keep direct requests working when `libcurl` rejects the configured
/// proxy auth method. Avoid a Basic fallback because it could send a
/// password using a method the user did not select.
#[cfg(feature = "http-client-curl")]
#[test]
fn curl_proxy_auth_method_missing_from_libcurl_is_tolerated() -> gix_testtools::TestResult {
    use http::options::ProxyAuthMethod;

    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let _env = proxy_environment();
    for method in [ProxyAuthMethod::Negotiate, ProxyAuthMethod::Ntlm] {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let url = format!("http://{}/repo", listener.local_addr()?);
        let mut remote = http::curl::Curl::default();
        remote.configure(&http::Options {
            proxy_auth_method: method,
            ..Default::default()
        })?;
        request(&mut remote, &url, listener, false)?;

        let headers = curl_proxy_authorization_headers(method, "Basic realm=\"proxy\"")?;
        assert!(
            !headers
                .iter()
                .any(|line| line.to_ascii_lowercase().starts_with("proxy-authorization: basic")),
            "a Basic challenge must not get Basic credentials: method={method:?}, headers={headers:?}"
        );
    }
    Ok(())
}

#[cfg(feature = "http-client-curl")]
#[test]
fn curl_unavailable_http_proxy_auth_does_not_update_credentials() -> gix_testtools::TestResult {
    use std::sync::{Arc, Mutex};

    use gix_credentials::{helper::Action, protocol::Context};

    if curl::Version::get().feature_ntlm() || gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let _env = proxy_environment();
    for status in [407, 200] {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let proxy = format!("http://user@{}", listener.local_addr()?);
        let actions = Arc::new(Mutex::new(Vec::new()));
        let record = Arc::clone(&actions);
        let mut remote = http::curl::Curl::default();
        remote.configure(&http::Options {
            proxy_authenticate: Some((
                Action::get_for_url(proxy.as_str()),
                Arc::new(Mutex::new(move |action: Action| {
                    record.lock().expect("no panics").push(action.as_arg(true).to_owned());
                    Ok(
                        matches!(action, Action::Get(_)).then(|| gix_credentials::protocol::Outcome {
                            credentials: gix_sec::identity::Credentials::UsernamePassword {
                                username: "user".into(),
                                password: "secret".into(),
                                oauth_refresh_token: None,
                            },
                            next: Context::default().into(),
                        }),
                    )
                })),
            )),
            proxy: Some(proxy),
            proxy_auth_method: http::options::ProxyAuthMethod::Ntlm,
            ..Default::default()
        })?;
        let server = serve(listener, Some(status));
        let url = "http://git.invalid/repo";
        let mut response = remote.get(url, url, ["Accept: */*"])?;
        let headers = io::copy(&mut response.headers, &mut io::sink());
        assert_eq!(headers.is_ok(), status == 200, "the request reports the proxy's status");
        // After a 407 error, drain the rest of the headers so the worker can finish.
        while !matches!(response.headers.read(&mut [0; 64]), Ok(0)) {}
        io::copy(&mut response.body, &mut io::sink())?;
        let lines = server.join().expect("recording proxy must not panic")?;
        assert_eq!(lines[0], format!("GET {url} HTTP/1.1"), "the proxy received the GET");
        assert!(
            !lines
                .iter()
                .any(|line| line.to_ascii_lowercase().starts_with("proxy-authorization:")),
            "the unavailable method must not send credentials"
        );
        assert_eq!(
            *actions.lock().expect("no panics"),
            ["get"],
            "HTTP {status} must not update credentials that were never used"
        );
    }
    Ok(())
}

/// Like Git, map `negotiate` to `CURLAUTH_GSSNEGOTIATE`, so it never answers a Digest-only proxy challenge.
#[cfg(feature = "http-client-curl")]
#[test]
fn curl_negotiate_proxy_auth_does_not_answer_digest() -> gix_testtools::TestResult {
    use http::options::ProxyAuthMethod;

    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let _env = proxy_environment();
    for (method, expect_digest) in [(ProxyAuthMethod::Digest, true), (ProxyAuthMethod::Negotiate, false)] {
        let headers =
            curl_proxy_authorization_headers(method, "Digest realm=\"proxy\", nonce=\"nonce\", qop=\"auth\"")?;
        assert_eq!(
            headers
                .iter()
                .any(|line| line.to_ascii_lowercase().starts_with("proxy-authorization: digest")),
            expect_digest,
            "`digest` answers a Digest challenge and `negotiate` does not: method={method:?}, headers={headers:?}"
        );
    }
    Ok(())
}

#[test]
fn proxy_authentication_survives_http_redirects_without_leaking_to_bypassed_origins() -> gix_testtools::Result {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let _env = proxy_environment();
    for bypass in [false, true] {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let proxy_address = listener.local_addr()?;
        let target = if bypass {
            TcpListener::bind("127.0.0.1:0")?
        } else {
            listener.try_clone()?
        };
        let target_url = if bypass {
            format!("http://{}/repo", target.local_addr()?)
        } else {
            "http://redirected.invalid/repo".into()
        };
        let server = std::thread::spawn(move || -> io::Result<_> {
            let mut reader = io::BufReader::new(accept(listener)?);
            let first = read_request_lines(&mut reader);
            write!(
                reader.get_mut(),
                "HTTP/1.1 302 Found\r\nLocation: {target_url}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )?;
            drop(reader);
            let mut reader = io::BufReader::new(accept(target)?);
            let second = read_request_lines(&mut reader);
            reader
                .get_mut()
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")?;
            Ok([first, second])
        });
        let mut remote = Remote::default();
        remote.configure(&http::Options {
            proxy: Some(format!("http://user:pass@{proxy_address}")),
            proxy_auth_method: http::options::ProxyAuthMethod::Basic,
            no_proxy: Some(if bypass { "127.0.0.1" } else { "" }.into()),
            ..Default::default()
        })?;
        let mut response = remote.get(
            "http://git.invalid/repo",
            "http://git.invalid/repo",
            ["Authorization: Basic b3JpZ2luOnNlY3JldA=="],
        )?;
        io::copy(&mut response.headers, &mut io::sink())?;
        io::copy(&mut response.body, &mut io::sink())?;
        let [first, second] = server.join().expect("redirect proxy must not panic")?;
        for (lines, uses_proxy) in [(&first, true), (&second, !bypass)] {
            let auth = lines.iter().find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("proxy-authorization").then(|| value.trim())
            });
            assert_eq!(
                auth,
                uses_proxy.then_some("Basic dXNlcjpwYXNz"),
                "each proxied request is authenticated"
            );
        }
        assert!(
            !second
                .iter()
                .any(|line| line.to_ascii_lowercase().starts_with("authorization:")),
            "origin credentials do not cross authorities"
        );
    }
    Ok(())
}

#[cfg(feature = "http-client-reqwest")]
#[test]
fn reqwest_retires_connections_after_redirects_change_proxy() -> gix_testtools::TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let _env = proxy_environment();
    let origin = TcpListener::bind("127.0.0.1:0")?;
    let proxy = TcpListener::bind("127.0.0.1:0")?;
    let url = format!("http://{}/repo", origin.local_addr()?);
    let proxy_address = proxy.local_addr()?;
    let origin = std::thread::spawn(move || -> io::Result<()> {
        let mut reader = io::BufReader::new(accept(origin)?);
        read_request_lines(&mut reader);
        reader.get_mut().write_all(b"HTTP/1.1 302 Found\r\nLocation: http://git.invalid/repo\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
    });
    let proxy = std::thread::spawn(move || -> io::Result<Vec<String>> {
        let mut reader = io::BufReader::new(accept(proxy)?);
        let request = read_request_lines(&mut reader);
        reader
            .get_mut()
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")?;
        // A changed route must retire the entire pool, including CONNECT tunnels with old credentials.
        let read = reader.get_mut().read(&mut [0])?;
        assert_eq!(
            read, 0,
            "the pool closes after delivering a proxy-changing redirect chain"
        );
        Ok(request)
    });
    let mut remote = http::reqwest::Remote::default();
    remote.configure(&http::Options {
        proxy: Some(format!("http://user:pass@{proxy_address}")),
        no_proxy: Some("127.0.0.1".into()),
        ..Default::default()
    })?;
    let mut response = remote.get(&url, &url, ["Accept: */*"])?;
    io::copy(&mut response.headers, &mut io::sink())?;
    io::copy(&mut response.body, &mut io::sink())?;
    origin.join().expect("origin server does not panic")?;
    let request = proxy.join().expect("proxy server does not panic")?;
    assert!(
        request
            .iter()
            .any(|line| line.eq_ignore_ascii_case("proxy-authorization: Basic dXNlcjpwYXNz")),
        "the redirected request authenticates its selected forward proxy"
    );
    Ok(())
}

#[cfg(any(
    feature = "http-client-reqwest-rust-tls",
    feature = "http-client-reqwest-rust-tls-trust-dns",
    feature = "http-client-reqwest-native-tls"
))]
#[test]
fn reqwest_reports_failed_proxy_erase_after_connect_rejection() -> gix_testtools::TestResult {
    use std::sync::{Arc, Mutex};

    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let _env = proxy_environment();
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let proxy_url = format!("http://user@{}", listener.local_addr()?);
    let proxy = serve(listener, Some(407));
    let (send, receive) = std::sync::mpsc::channel();
    let client = std::thread::spawn(move || {
        let result = (|| -> gix_error::Result {
            let mut remote = http::reqwest::Remote::default();
            remote.configure(&http::Options {
                proxy: Some(proxy_url.clone()),
                no_proxy: Some(String::new()),
                proxy_authenticate: Some((
                    gix_credentials::helper::Action::get_for_url(proxy_url),
                    Arc::new(Mutex::new(|action: gix_credentials::helper::Action| {
                        if action.expects_output() {
                            Ok(Some(gix_credentials::protocol::Outcome {
                                credentials: gix_sec::identity::Credentials::UsernamePassword {
                                    username: "user".into(),
                                    password: "pass".into(),
                                    oauth_refresh_token: None,
                                },
                                next: gix_credentials::protocol::Context::default().into(),
                            }))
                        } else {
                            Err(gix_error::message("proxy erase failed").raise())
                        }
                    })),
                )),
                ..Default::default()
            })?;
            let mut response = remote.get("https://git.invalid/repo", "https://git.invalid/repo", ["Accept: */*"])?;
            io::copy(&mut response.headers, &mut io::sink()).or_error()?;
            Ok(())
        })();
        send.send(result)
            .expect("the test is waiting for the credential failure");
    });
    let result = receive
        .recv_timeout(Duration::from_secs(3))
        .expect("a failed proxy erase must report its error without deadlocking");
    client.join().expect("HTTP client does not panic");
    proxy.join().expect("proxy server does not panic")?;
    let error = result.expect_err("the credential follow-up failed");
    assert!(
        format!("{error:?}").contains("proxy erase failed"),
        "the original helper error is preserved"
    );
    Ok(())
}

#[cfg(feature = "http-client-reqwest")]
#[test]
fn reqwest_rebuilds_pooled_redirect_routes_when_bypass_changes() -> gix_testtools::TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let _env = proxy_environment();
    let proxy = TcpListener::bind("127.0.0.1:0")?;
    let target = TcpListener::bind("127.0.0.1:0")?;
    let proxy_address = proxy.local_addr()?;
    let url = format!("http://{}/repo", target.local_addr()?);
    let redirect_url = url.clone();
    let direct = serve(target, Some(200));
    let server = std::thread::spawn(move || -> io::Result<bool> {
        let mut pooled = io::BufReader::new(accept(proxy.try_clone()?)?);
        read_request_lines(&mut pooled);
        // Keep the original destination's proxy connection alive in reqwest's pool.
        pooled
            .get_mut()
            .write_all(b"HTTP/1.1 302 Found\r\nLocation: http://git.invalid/repo\r\nContent-Length: 0\r\n\r\n")?;
        let mut reader = io::BufReader::new(accept(proxy.try_clone()?)?);
        read_request_lines(&mut reader);
        reader
            .get_mut()
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?;
        drop(reader);

        // The cached base URL starts the next request at git.invalid, whose proxy route is unchanged.
        let mut reader = io::BufReader::new(accept(proxy)?);
        read_request_lines(&mut reader);
        write!(
            reader.get_mut(),
            "HTTP/1.1 302 Found\r\nLocation: {redirect_url}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )?;
        drop(reader);
        let stale_request = read_request_lines(&mut pooled);
        if !stale_request.is_empty() {
            pooled
                .get_mut()
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?;
        }
        Ok(!stale_request.is_empty())
    });
    let mut remote = http::reqwest::Remote::default();
    let mut options = http::Options {
        proxy: Some(format!("http://user:pass@{proxy_address}")),
        no_proxy: Some(String::new()),
        follow_redirects: http::options::FollowRedirects::All,
        ..Default::default()
    };
    for bypass in ["", "127.0.0.1"] {
        options.no_proxy = Some(bypass.into());
        remote.configure(&options)?;
        let mut response = remote.get(&url, &url, ["Accept: */*"])?;
        io::copy(&mut response.headers, &mut io::sink())?;
        io::copy(&mut response.body, &mut io::sink())?;
    }
    assert!(
        !server.join().expect("proxy server does not panic")?,
        "a changed bypass list retires pooled routes even when the initial proxy is unchanged"
    );
    let lines = direct.join().expect("direct server does not panic")?;
    assert_eq!(
        lines[0], "GET /repo HTTP/1.1",
        "the redirected request reaches the newly bypassed origin directly"
    );
    assert!(
        !lines
            .iter()
            .any(|line| line.to_ascii_lowercase().starts_with("proxy-authorization:")),
        "the direct origin receives no proxy credentials"
    );
    Ok(())
}

#[cfg(feature = "http-client-reqwest")]
#[test]
fn reqwest_preserves_explicit_origin_authorization_with_url_credentials() -> gix_testtools::Result {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let _env = proxy_environment();
    for explicit in [false, true] {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let url = format!("http://user:pass@{}/repo", listener.local_addr()?);
        let mut remote = http::reqwest::Remote::default();
        remote.configure(&http::Options {
            proxy: Some(String::new()),
            extra_headers: if explicit {
                vec!["Authorization: Bearer explicit-token".into()]
            } else {
                Vec::new()
            },
            ..Default::default()
        })?;
        let lines = request(&mut remote, &url, listener, false)?;
        let authorization = lines.iter().find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("authorization").then(|| value.trim())
        });
        assert_eq!(
            authorization,
            Some(if explicit {
                "Bearer explicit-token"
            } else {
                "Basic dXNlcjpwYXNz"
            }),
            "explicit authentication takes precedence over URL credentials"
        );
    }
    Ok(())
}

#[cfg(feature = "http-client-reqwest")]
#[test]
fn reqwest_proxy_setup_errors_release_streamed_uploads() -> gix_testtools::Result {
    use std::sync::{Arc, Mutex, mpsc};

    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    for helper_error in [false, true] {
        let (send, receive) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let mut remote = http::reqwest::Remote::default();
            let mut options = http::Options {
                proxy_fallback: ProxyFallback {
                    http: Some("http://invalid:port".into()),
                    ..Default::default()
                },
                ..Default::default()
            };
            if helper_error {
                let proxy = "http://user@127.0.0.1:9";
                options.proxy = Some(proxy.into());
                options.proxy_authenticate = Some((
                    gix_credentials::helper::Action::get_for_url(proxy),
                    Arc::new(Mutex::new(|_| {
                        Err(gix_error::message("The handler asked to stop trying to obtain credentials").raise())
                    })),
                ));
            }
            remote.configure(&options).expect("options can be configured");
            let mut response = remote
                .post(
                    "http://git.invalid/repo",
                    "http://git.invalid/repo",
                    ["Accept: */*"],
                    http::PostBodyDataKind::Unbounded,
                )
                .expect("streamed requests return their pipes before sending the body");
            let write_error = response
                .post_body
                .write_all(b"pack")
                .expect_err("failed setup releases the upload writer");
            drop(response.post_body);
            let header_error =
                io::copy(&mut response.headers, &mut io::sink()).expect_err("the setup error is reported");
            send.send((write_error.kind(), format!("{header_error:?}")))
                .expect("test receives the result");
        });
        let (kind, error) = receive.recv_timeout(Duration::from_secs(5))?;
        worker.join().expect("upload worker must not panic");
        assert_eq!(
            kind,
            io::ErrorKind::BrokenPipe,
            "the failed request closes its upload pipe"
        );
        assert!(
            error.contains(if helper_error {
                "Could not obtain proxy credentials"
            } else {
                "Invalid proxy URL"
            }),
            "the original proxy setup error remains available: {error}"
        );
    }
    Ok(())
}

#[cfg(feature = "http-client-reqwest")]
#[test]
fn reqwest_proxy_redirects_preserve_post_body_rules() -> gix_testtools::Result {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let _env = proxy_environment();
    for streaming in [false, true] {
        for status in [301, 302, 303, 307, 308] {
            let listener = TcpListener::bind("127.0.0.1:0")?;
            let address = listener.local_addr()?;
            let keeps_body = status >= 307;
            let follows = !streaming || !keeps_body;
            let server = std::thread::spawn(move || -> io::Result<_> {
                let mut reader = io::BufReader::new(accept(listener.try_clone()?)?);
                read_request_lines(&mut reader);
                let mut body = [0; 4];
                reader.read_exact(&mut body)?;
                assert_eq!(&body, b"pack", "the first POST contains the upload");
                write!(
                    reader.get_mut(),
                    "HTTP/1.1 {status} Redirect\r\nLocation: http://redirected.invalid/repo\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                )?;
                drop(reader);
                if !follows {
                    return Ok(None);
                }
                let mut reader = io::BufReader::new(accept(listener)?);
                let lines = read_request_lines(&mut reader);
                let mut body = if keeps_body { vec![0; 4] } else { Vec::new() };
                reader.read_exact(&mut body)?;
                reader
                    .get_mut()
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?;
                Ok(Some((lines, body)))
            });
            let mut remote = http::reqwest::Remote::default();
            remote.configure(&http::Options {
                proxy: Some(format!("http://{address}")),
                no_proxy: Some(String::new()),
                ..Default::default()
            })?;
            let mut response = remote.post(
                "http://git.invalid/repo",
                "http://git.invalid/repo",
                [
                    "Content-Length: 4",
                    "Content-Type: application/x-git-upload-pack-request",
                ],
                if streaming {
                    http::PostBodyDataKind::Unbounded
                } else {
                    http::PostBodyDataKind::BoundedAndFitsIntoMemory
                },
            )?;
            response.post_body.write_all(b"pack")?;
            drop(response.post_body);
            io::copy(&mut response.headers, &mut io::sink())?;
            io::copy(&mut response.body, &mut io::sink())?;
            let redirected = server.join().expect("redirect server must not panic")?;
            assert_eq!(
                redirected.is_some(),
                follows,
                "streamed uploads cannot be replayed for {status}"
            );
            if let Some((lines, body)) = redirected {
                let method = if keeps_body { "POST" } else { "GET" };
                assert_eq!(
                    lines[0],
                    format!("{method} http://redirected.invalid/repo HTTP/1.1"),
                    "redirect method for {status}"
                );
                assert_eq!(
                    body.as_slice(),
                    if keeps_body { b"pack".as_slice() } else { b"" },
                    "redirect body for {status}"
                );
                assert_eq!(
                    lines
                        .iter()
                        .any(|line| line.to_ascii_lowercase().starts_with("content-type:")),
                    keeps_body,
                    "redirects to GET drop the upload headers"
                );
            }
        }
    }
    Ok(())
}

#[cfg(feature = "http-client-reqwest")]
#[test]
fn reqwest_proxy_credentials_come_from_helpers() -> gix_testtools::Result {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let _env = proxy_environment();
    for status in [Some(200), Some(201), Some(401), Some(404), Some(500), Some(407), None] {
        check_proxy_credentials::<http::reqwest::Remote>(true, false, status, false, false)?;
    }
    check_proxy_credentials::<http::reqwest::Remote>(true, true, Some(200), false, false)?;
    for status in [Some(200), Some(407)] {
        check_proxy_credentials::<http::reqwest::Remote>(true, false, status, false, true)?;
    }
    #[cfg(any(
        feature = "http-client-reqwest-rust-tls",
        feature = "http-client-reqwest-rust-tls-trust-dns",
        feature = "http-client-reqwest-native-tls"
    ))]
    for status in [Some(407), Some(403), None] {
        check_proxy_credentials::<http::reqwest::Remote>(true, false, status, true, false)?;
        check_proxy_credentials::<http::reqwest::Remote>(true, false, status, true, true)?;
    }
    Ok(())
}

#[cfg(feature = "http-client-reqwest")]
#[test]
fn reqwest_rejects_unsupported_proxy_configuration_on_every_attempt() -> gix_testtools::Result {
    use http::options::ProxyAuthMethod;

    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let _env = proxy_environment();
    for (proxy, method, message) in [
        (
            "htpp://proxy.invalid",
            ProxyAuthMethod::AnyAuth,
            "Unsupported proxy scheme",
        ),
        (
            "http://proxy.invalid:invalid",
            ProxyAuthMethod::AnyAuth,
            "Invalid proxy URL",
        ),
        (
            "socks5://localhost/proxy.sock",
            ProxyAuthMethod::AnyAuth,
            "Unix socket proxy paths",
        ),
        (
            "socks4://alice@proxy.invalid",
            ProxyAuthMethod::AnyAuth,
            "SOCKS4 proxy user IDs",
        ),
        (
            "socks://alice@proxy.invalid",
            ProxyAuthMethod::AnyAuth,
            "SOCKS4 proxy user IDs",
        ),
        (
            "socks4a://alice@proxy.invalid",
            ProxyAuthMethod::AnyAuth,
            "SOCKS4 proxy user IDs",
        ),
        (
            "http://user:secret@proxy.invalid",
            ProxyAuthMethod::Digest,
            "only supports Basic",
        ),
        (
            "http://user:secret@proxy.invalid",
            ProxyAuthMethod::Negotiate,
            "only supports Basic",
        ),
        (
            "http://user:secret@proxy.invalid",
            ProxyAuthMethod::Ntlm,
            "only supports Basic",
        ),
    ] {
        let mut remote = http::reqwest::Remote::default();
        remote.configure(&http::Options {
            proxy: Some(proxy.into()),
            proxy_auth_method: method,
            ..Default::default()
        })?;
        for _ in 0..2 {
            let error = match remote.get("http://127.0.0.1:9/repo", "http://127.0.0.1:9/repo", ["Accept: */*"]) {
                Ok(mut response) => format!(
                    "{:?}",
                    io::copy(&mut response.headers, &mut io::sink())
                        .expect_err("invalid proxy settings must fail on every request")
                ),
                Err(error) => format!("{error:?}"),
            };
            assert!(
                format!("{error:?}").contains(message),
                "expected {message:?}, got {error:?}"
            );
        }
    }
    Ok(())
}

#[test]
fn environment_proxy_fallback_and_precedence() -> gix_testtools::Result {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    for variable in ["http_proxy", "all_proxy", "ALL_PROXY"] {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let environment = proxy_environment().set(variable, format!("http://{}", listener.local_addr()?));
        let environment = if variable != "http_proxy" {
            environment.set("http_proxy", "")
        } else {
            environment
        };
        #[cfg(not(windows))]
        let environment = if variable == "ALL_PROXY" {
            environment.set("all_proxy", "")
        } else {
            environment
        };
        // Windows environment variable names are case-insensitive.
        #[cfg(not(windows))]
        let environment = environment
            .set("HTTP_PROXY", "http://127.0.0.1:9")
            .set("no_proxy", "example.invalid")
            .set("NO_PROXY", "*");
        let proxy_fallback = ProxyFallback::from_environment();
        drop(environment);
        let _env = proxy_environment().set("NO_PROXY", "*");
        let mut remote = Remote::default();
        remote.configure(&http::Options {
            proxy_fallback,
            ..Default::default()
        })?;
        request(&mut remote, "http://git.invalid/repo", listener, false)?;
    }
    Ok(())
}

#[cfg(any(feature = "http-client-curl", feature = "http-client-reqwest"))]
#[test]
fn socks_alias_uses_socks4() -> gix_testtools::TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let _env = proxy_environment();
    for scheme in ["socks4", "socks"] {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let mut remote = Remote::default();
        remote.configure(&http::Options {
            proxy: Some(format!("{scheme}://{}", listener.local_addr()?)),
            no_proxy: Some(String::new()),
            ..Default::default()
        })?;
        let server = std::thread::spawn(move || -> gix_testtools::TestResult {
            let mut stream = accept(listener)?;
            let mut connect = [0; 9];
            stream.read_exact(&mut connect)?;
            assert_eq!(
                connect,
                [4, 1, 0, 80, 127, 0, 0, 2, 0],
                "SOCKS4 sends the destination IP and an empty user ID"
            );
            // Reject after recording the request; no destination server is needed.
            stream.write_all(&[0, 91, 0, 0, 0, 0, 0, 0])?;
            Ok(())
        });
        let mut response = remote.get("http://127.0.0.2/repo", "http://127.0.0.2/repo", ["Accept: */*"])?;
        let error = io::copy(&mut response.headers, &mut io::sink()).expect_err("the proxy rejection is reported");
        server
            .join()
            .expect("SOCKS server must not panic")
            .map_err(|server_error| format!("{scheme} proxy failed: {server_error:?}; client error: {error:?}"))?;
    }
    Ok(())
}

#[cfg(any(feature = "http-client-curl", feature = "http-client-reqwest"))]
#[test]
fn socks5h_resolves_the_destination_at_the_proxy() -> gix_testtools::Result {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let _env = proxy_environment();
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let mut remote = Remote::default();
    remote.configure(&http::Options {
        proxy: Some(format!("socks5h://{}", listener.local_addr()?)),
        no_proxy: Some(String::new()),
        ..Default::default()
    })?;
    let server = std::thread::spawn(move || -> gix_testtools::Result {
        let mut stream = accept(listener)?;
        let mut greeting = [0; 2];
        stream.read_exact(&mut greeting)?;
        assert_eq!(greeting[0], 5, "SOCKS5 negotiation");
        let mut methods = vec![0; usize::from(greeting[1])];
        stream.read_exact(&mut methods)?;
        assert!(methods.contains(&0), "the proxy can select unauthenticated access");
        stream.write_all(&[5, 0])?;
        let mut connect = [0; 5];
        stream.read_exact(&mut connect)?;
        assert_eq!(&connect[..4], [5, 1, 0, 3], "SOCKS5h sends a domain, without local DNS");
        let mut host = vec![0; usize::from(connect[4])];
        stream.read_exact(&mut host)?;
        assert_eq!(host, b"git.invalid", "the proxy receives the original hostname");
        let mut port = [0; 2];
        stream.read_exact(&mut port)?;
        assert_eq!(
            u16::from_be_bytes(port),
            80,
            "the proxy connects to the destination port"
        );
        // Reject after recording the request; no external server is needed.
        stream.write_all(&[5, 4, 0, 1, 0, 0, 0, 0, 0, 0])?;
        Ok(())
    });
    let mut response = remote.get("http://git.invalid/repo", "http://git.invalid/repo", ["Accept: */*"])?;
    let error = io::copy(&mut response.headers, &mut io::sink()).expect_err("the proxy rejection is reported");
    server
        .join()
        .expect("SOCKS server must not panic")
        .map_err(|server_error| format!("SOCKS server failed: {server_error}; client error: {error:?}"))?;
    Ok(())
}

#[cfg(any(feature = "http-client-curl", feature = "http-client-reqwest"))]
#[test]
fn socks_credentials_do_not_become_http_headers_after_redirects() -> gix_testtools::TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let _env = proxy_environment();
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let mut remote = Remote::default();
    remote.configure(&http::Options {
        proxy: Some(format!("socks5h://user:pass@{}", listener.local_addr()?)),
        no_proxy: Some(String::new()),
        ..Default::default()
    })?;
    let server = std::thread::spawn(move || -> gix_testtools::TestResult<Vec<Vec<String>>> {
        let mut requests = Vec::new();
        for host in ["git.invalid", "redirected.invalid"] {
            let mut stream = accept(listener.try_clone()?)?;
            let mut greeting = [0; 2];
            stream.read_exact(&mut greeting)?;
            assert_eq!(greeting[0], 5, "SOCKS5 negotiation");
            let mut methods = vec![0; usize::from(greeting[1])];
            stream.read_exact(&mut methods)?;
            assert!(methods.contains(&2), "the proxy can select password authentication");
            stream.write_all(&[5, 2])?;
            let mut credentials = [0; 11];
            stream.read_exact(&mut credentials)?;
            assert_eq!(
                &credentials, b"\x01\x04user\x04pass",
                "credentials authenticate the SOCKS connection"
            );
            stream.write_all(&[1, 0])?;
            let mut connect = [0; 5];
            stream.read_exact(&mut connect)?;
            assert_eq!(&connect[..4], [5, 1, 0, 3], "SOCKS5h connects by hostname");
            let mut destination = vec![0; usize::from(connect[4])];
            stream.read_exact(&mut destination)?;
            assert_eq!(destination, host.as_bytes(), "the redirect selects its own destination");
            let mut port = [0; 2];
            stream.read_exact(&mut port)?;
            assert_eq!(port, [0, 80], "both origins use the HTTP port");
            stream.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0])?;
            let mut reader = io::BufReader::new(stream);
            requests.push(read_request_lines(&mut reader));
            reader.get_mut().write_all(if host == "git.invalid" {
                b"HTTP/1.1 302 Found\r\nLocation: http://redirected.invalid/repo\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            } else {
                b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok"
            })?;
        }
        Ok(requests)
    });
    let mut response = remote.get("http://git.invalid/repo", "http://git.invalid/repo", ["Accept: */*"])?;
    io::copy(&mut response.headers, &mut io::sink())?;
    io::copy(&mut response.body, &mut io::sink())?;
    let requests = server.join().expect("SOCKS redirect server must not panic")?;
    assert!(
        requests.iter().all(|lines| lines.iter().all(|line| {
            line.split_once(':').is_none_or(|(name, value)| {
                !(name.eq_ignore_ascii_case("authorization") || name.eq_ignore_ascii_case("proxy-authorization"))
                    || value.trim().is_empty()
            })
        })),
        "SOCKS credentials must not be sent as HTTP credentials: {requests:?}"
    );
    Ok(())
}

#[cfg(any(
    feature = "http-client-curl-rust-tls",
    feature = "http-client-curl-openssl",
    feature = "http-client-reqwest-rust-tls",
    feature = "http-client-reqwest-rust-tls-trust-dns",
    feature = "http-client-reqwest-native-tls"
))]
#[test]
fn redirects_use_the_backend_proxy_fallback_policy() -> gix_testtools::Result {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let _env = proxy_environment();
    for use_http_proxy in [false, true] {
        let http_listener = TcpListener::bind("127.0.0.1:0")?;
        let https_proxy = TcpListener::bind("127.0.0.1:0")?;
        let http_address = http_listener.local_addr()?;
        let proxy_fallback = ProxyFallback {
            http: use_http_proxy.then(|| format!("http://{http_address}")),
            https: Some(format!("http://{}", https_proxy.local_addr()?)),
            ..Default::default()
        };
        let keeps_initial_proxy = cfg!(feature = "http-client-curl");
        let direct_tls = keeps_initial_proxy && !use_http_proxy;
        let target_url = if direct_tls {
            format!("https://{http_address}/repo")
        } else {
            "https://git.invalid/repo".into()
        };
        let target = if keeps_initial_proxy {
            drop(https_proxy);
            http_listener.try_clone()?
        } else {
            https_proxy
        };
        let redirect = std::thread::spawn(move || -> io::Result<Vec<String>> {
            let mut reader = io::BufReader::new(accept(http_listener)?);
            let lines = read_request_lines(&mut reader);
            write!(
                reader.get_mut(),
                "HTTP/1.1 302 Found\r\nLocation: {target_url}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )?;
            drop(reader);

            let mut stream = accept(target)?;
            if direct_tls {
                let mut record_type = [0];
                stream.read_exact(&mut record_type)?;
                assert_eq!(
                    record_type,
                    [22],
                    "curl keeps the direct route and starts a TLS handshake"
                );
            } else {
                let mut reader = io::BufReader::new(stream);
                let lines = read_request_lines(&mut reader);
                reader
                    .get_mut()
                    .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?;
                assert_eq!(
                    lines[0], "CONNECT git.invalid:443 HTTP/1.1",
                    "curl tunnels through the initial HTTP proxy; reqwest selects the HTTPS fallback"
                );
            }
            Ok(lines)
        });
        let url = if use_http_proxy {
            "http://git.invalid/repo".into()
        } else {
            format!("http://{http_address}/repo")
        };
        let mut remote = Remote::default();
        remote.configure(&http::Options {
            proxy_fallback,
            ..Default::default()
        })?;
        let mut response = remote.get(&url, &url, ["Accept: */*"])?;
        let error = io::copy(&mut response.headers, &mut io::sink())
            .expect_err("the server rejects HTTPS after recording the selected route");
        let lines = redirect
            .join()
            .expect("redirect server must not panic")
            .map_err(|server_error| format!("redirect route was not used: {server_error}; client error: {error:?}"))?;
        assert_eq!(
            lines[0],
            if use_http_proxy {
                "GET http://git.invalid/repo HTTP/1.1"
            } else {
                "GET /repo HTTP/1.1"
            },
            "the initial request uses the HTTP proxy only when configured"
        );
    }
    Ok(())
}

#[cfg(any(
    feature = "http-client-curl-rust-tls",
    feature = "http-client-curl-openssl",
    feature = "http-client-reqwest-rust-tls",
    feature = "http-client-reqwest-rust-tls-trust-dns",
    feature = "http-client-reqwest-native-tls"
))]
#[test]
fn https_uses_connect_and_https_proxy_environment() -> gix_testtools::Result {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let _env = proxy_environment()
        .set("http_proxy", "http://proxy.invalid:invalid")
        .set("HTTPS_PROXY", format!("http://user:pass@{}", listener.local_addr()?));
    let server = std::thread::spawn(move || -> io::Result<Vec<String>> {
        let mut reader = io::BufReader::new(accept(listener)?);
        let lines = read_request_lines(&mut reader);
        reader
            .get_mut()
            .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?;
        Ok(lines)
    });
    let mut remote = Remote::default();
    remote.configure(&http::Options {
        proxy_auth_method: http::options::ProxyAuthMethod::Basic,
        no_proxy: Some(String::new()),
        proxy_fallback: ProxyFallback::from_environment(),
        ..Default::default()
    })?;
    let mut response = remote.get("https://git.invalid/repo", "https://git.invalid/repo", ["Accept: */*"])?;
    assert!(
        io::copy(&mut response.headers, &mut io::sink()).is_err(),
        "the proxy rejected the tunnel"
    );
    let lines = server.join().expect("CONNECT server must not panic")?;
    assert_eq!(
        lines[0], "CONNECT git.invalid:443 HTTP/1.1",
        "HTTPS uses a proxy tunnel"
    );
    assert!(
        lines.iter().any(|line| {
            line.split_once(':').is_some_and(|(name, value)| {
                name.eq_ignore_ascii_case("proxy-authorization") && value.trim() == "Basic dXNlcjpwYXNz"
            })
        }),
        "proxy credentials are attached to CONNECT: {lines:?}"
    );
    Ok(())
}

#[cfg(any(
    feature = "http-client-reqwest-rust-tls",
    feature = "http-client-reqwest-rust-tls-trust-dns",
    feature = "http-client-reqwest-native-tls"
))]
#[test]
fn reqwest_defers_invalid_https_proxy_until_redirect() -> gix_testtools::Result {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let url = format!("http://{}/repo", listener.local_addr()?);
    let mut remote = http::reqwest::Remote::default();
    remote.configure(&http::Options {
        follow_redirects: http::options::FollowRedirects::All,
        proxy_fallback: ProxyFallback {
            https: Some("socks5://localhost/proxy.sock".into()),
            ..Default::default()
        },
        ..Default::default()
    })?;
    request(&mut remote, &url, listener.try_clone()?, false)?;

    let redirect = std::thread::spawn(move || -> io::Result<()> {
        let mut reader = io::BufReader::new(accept(listener)?);
        read_request_lines(&mut reader);
        reader.get_mut().write_all(
            b"HTTP/1.1 302 Found\r\nLocation: https://git.invalid/repo\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        )
    });
    let mut response = remote.get(&url, &url, ["Accept: */*"])?;
    let error = io::copy(&mut response.headers, &mut io::sink()).expect_err("the HTTPS proxy is invalid");
    assert!(
        format!("{error:?}").contains("Unix socket proxy paths"),
        "the cached client rejects the redirect before sending an unproxied request: {error:?}"
    );
    redirect.join().expect("redirect server must not panic")?;
    Ok(())
}

#[cfg(feature = "http-client-reqwest")]
#[test]
fn reqwest_checks_proxy_errors_after_request_url_changes() -> gix_testtools::Result {
    use std::sync::{Arc, Mutex};

    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let mut remote = http::reqwest::Remote::default();
    remote.configure(&http::Options {
        proxy_fallback: ProxyFallback {
            https: Some("socks5://localhost/proxy.sock".into()),
            ..Default::default()
        },
        backend: Some(Arc::new(Mutex::new(http::reqwest::Options {
            configure_request: Some(Box::new(|request| {
                *request.url_mut() = "https://git.invalid/repo"
                    .parse::<gix_transport::gix_reqwest::Url>()
                    .or_error()?;
                Ok(())
            })),
            ..Default::default()
        }))),
        ..Default::default()
    })?;
    let mut response = remote.get("http://git.invalid/repo", "http://git.invalid/repo", ["Accept: */*"])?;
    let error = io::copy(&mut response.headers, &mut io::sink()).expect_err("the HTTPS proxy is invalid");
    assert!(
        format!("{error:?}").contains("Unix socket proxy paths"),
        "request URL changes must not bypass proxy validation: {error:?}"
    );
    Ok(())
}
