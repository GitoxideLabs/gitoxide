#[cfg(any(
    feature = "blocking-http-transport-curl",
    feature = "blocking-http-transport-reqwest"
))]
mod http_authentication {
    use gix_error::ErrorExt;
    use gix_testtools::TestResult;
    use std::io::{BufRead, Write};

    #[test]
    fn invalid_transport_configuration_keeps_url_passwords_private() -> TestResult {
        let mut repo = crate::remote::repo("base");
        repo.config_snapshot_mut().set_raw_value("http.version", "invalid")?;
        let remote = repo.remote_at("https://user:password-sentinel@example.com/repository")?;
        for direction in [gix::remote::Direction::Fetch, gix::remote::Direction::Push] {
            let connection = remote.connect(direction)?;
            let error = match direction {
                gix::remote::Direction::Fetch => connection
                    .ref_map(gix::progress::Discard, Default::default())
                    .expect_err("invalid HTTP configuration prevents connecting"),
                gix::remote::Direction::Push => connection
                    .push(
                        [],
                        Default::default(),
                        gix::progress::Discard,
                        |_, _| Ok(()),
                        &std::sync::atomic::AtomicBool::new(false),
                    )
                    .expect_err("invalid HTTP configuration prevents connecting"),
            };
            for diagnostic in [format!("{error}"), format!("{error:?}")] {
                assert!(
                    !diagnostic.contains("password-sentinel"),
                    "{direction:?} errors must not expose URL passwords: {diagnostic}"
                );
            }
            assert!(
                format!("{error:?}").contains("http.version"),
                "the error chain retains the invalid setting"
            );
        }
        Ok(())
    }

    #[test]
    fn cached_credentials_are_selected_without_prompting() -> TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        check_cached_credentials(Some("Basic realm=\"GitHub\" domain_hint=\"example\""), false)
    }

    #[test]
    fn authtype_credentials_are_selected_with_or_without_a_challenge() -> TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        for challenge in [Some("Bearer"), None] {
            check_cached_credentials(challenge, true)?;
        }
        Ok(())
    }

    fn check_cached_credentials(challenge: Option<&str>, authtype: bool) -> TestResult {
        let _environment = gix_testtools::Env::new()
            .set("GIT_TERMINAL_PROMPT", "0")
            .set("GCM_INTERACTIVE", "never")
            .set("NO_PROXY", "*")
            .set("no_proxy", "*");
        let directory = gix_testtools::tempfile::tempdir()?;
        let _cwd = gix_testtools::set_current_dir(directory.path())?;
        let mut repo = crate::init_repo_isolated(directory.path(), gix::create::Kind::Bare)?.to_thread_local();

        // Like GCM, this helper needs the server's account hint to choose a cached credential.
        // The credentials are fictitious, and both the helper and gix must keep prompting disabled.
        repo.config_snapshot_mut().set_raw_value(
            "credential.helper",
            if authtype {
                r#"!f() {
                    announced=no
                    while IFS= read -r line; do
                        test "$line" != 'capability[]=authtype' || announced=yes
                    done
                    test "$announced" = yes || exit 1
                    printf 'capability[]=authtype\nauthtype=Bearer\ncredential=cached-token\nephemeral=1\n'
                }; f"#
            } else {
                r#"!f() {
                test "$GIT_TERMINAL_PROMPT" = 0 && test "$GCM_INTERACTIVE" = never || exit 1
                hint=missing
                while IFS= read -r line; do
                    case "$line" in
                        'wwwauth[]=Basic realm="GitHub" domain_hint="example"') hint=present ;;
                    esac
                done
                test "$hint" = present || exit 1
                printf 'username=cached-user\npassword=cached-password\n'
            }; f"#
            },
        )?;
        repo.config_snapshot_mut()
            .set_raw_value("gitoxide.credentials.terminalPrompt", "false")?;

        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        let url = format!("http://{}/repo", listener.local_addr()?);
        let remote = repo.remote_at(url)?;
        let connection = remote.connect(gix::remote::Direction::Fetch)?;
        let mut authenticate = connection.configured_credentials_for_current_url();
        let challenge = challenge
            .map(|value| format!("WWW-Authenticate: {value}\r\n"))
            .unwrap_or_default();
        let server = std::thread::spawn(move || -> std::io::Result<()> {
            let (stream, _) = listener.accept()?;
            stream.set_read_timeout(Some(std::time::Duration::from_secs(5)))?;
            let mut stream = std::io::BufReader::new(stream);
            let mut line = String::new();
            while stream.read_line(&mut line)? != 0 && line != "\r\n" {
                line.clear();
            }
            write!(
                stream.get_mut(),
                "HTTP/1.1 401 Unauthorized\r\n{challenge}Content-Length: 0\r\nConnection: close\r\n\r\n"
            )
        });

        let mut obtained = None;
        let result = connection
            .with_credentials(|action| {
                obtained = Some(authenticate(action));
                // Stop after credential lookup, before the transport sends these dummy credentials.
                Err(gix_error::message("The handler asked to stop trying to obtain credentials").raise())
            })
            .ref_map(gix::progress::Discard, Default::default());
        server.join().expect("the HTTP fixture thread does not panic")?;
        assert!(
            result.is_err(),
            "the callback stops the handshake after credential lookup"
        );
        let outcome = obtained
            .expect("the 401 response invokes the credential callback")?
            .expect("the cached credential is complete");
        assert_eq!(
            outcome.credentials,
            if authtype {
                gix::sec::identity::Credentials::Encoded {
                    authtype: "Bearer".into(),
                    credential: "cached-token".into(),
                    oauth_refresh_token: None,
                }
            } else {
                gix::sec::identity::Credentials::UsernamePassword {
                    username: "cached-user".into(),
                    password: "cached-password".into(),
                    oauth_refresh_token: None,
                }
            },
            "the selected authentication method and cached secret reach the transport credentials"
        );
        Ok(())
    }
}

#[cfg(any(
    feature = "blocking-http-transport-curl",
    feature = "blocking-http-transport-reqwest"
))]
mod http_proxy {
    use std::{
        io::{self, BufRead, Write},
        net::{SocketAddr, TcpListener},
        time::{Duration, Instant},
    };

    use gix::remote::Direction::Fetch;
    use gix_testtools::TestResult;

    #[test]
    fn denied_http_environment_cannot_change_proxy_routing() -> TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let fixture = gix_testtools::scripted_fixture_read_only("make_remote_repos.sh")?.join("base");
        const DISCOVERY_PATH: &str = "/repo/info/refs?service=git-upload-pack";

        for configured_proxy in [false, true] {
            let origin = TcpListener::bind("127.0.0.1:0")?;
            let proxy = TcpListener::bind("127.0.0.1:0")?;
            let origin_addr = origin.local_addr()?;
            let proxy_addr = proxy.local_addr()?;
            let proxy_url = format!("http://{proxy_addr}");
            let (http_proxy, no_proxy) = if configured_proxy {
                ("", "*")
            } else {
                (proxy_url.as_str(), "")
            };
            let _environment = gix_testtools::Env::new()
                .unset("ALL_PROXY")
                .unset("all_proxy")
                .unset("HTTP_PROXY")
                .set("http_proxy", http_proxy)
                .set("NO_PROXY", no_proxy)
                .set("no_proxy", no_proxy);
            let repo = gix::open_opts(
                &fixture,
                gix::open::Options::isolated().config_overrides(
                    ["gitoxide.http.connectTimeout=5000".to_owned()]
                        .into_iter()
                        .chain(configured_proxy.then(|| format!("http.proxy={proxy_url}"))),
                ),
            )?;
            let remote = repo.remote_at(format!("http://{origin_addr}/repo"))?;
            let connection = remote.connect(Fetch)?;
            let server = std::thread::spawn(move || serve_first_request([origin, proxy]));
            let result = connection.ref_map(gix::progress::Discard, Default::default());
            let (receiver, request) = server.join().expect("the HTTP fixture thread does not panic")?;
            let (expected_receiver, expected_target, reason) = if configured_proxy {
                (
                    proxy_addr,
                    format!("http://{origin_addr}{DISCOVERY_PATH}"),
                    "ambient no_proxy cannot bypass a configured proxy",
                )
            } else {
                (
                    origin_addr,
                    DISCOVERY_PATH.to_owned(),
                    "ambient http_proxy cannot reroute an unproxied request",
                )
            };
            assert_eq!(
                (receiver, request.split_ascii_whitespace().nth(1)),
                (expected_receiver, Some(expected_target.as_str())),
                "{reason}: {request:?}"
            );
            assert!(result.is_err(), "the fixture's 403 stops the handshake");
        }
        Ok(())
    }

    fn serve_first_request(listeners: [TcpListener; 2]) -> io::Result<(SocketAddr, String)> {
        let timeout = Duration::from_secs(5);
        for listener in &listeners {
            listener.set_nonblocking(true)?;
        }
        // Respond on either socket so a misrouted request is reported rather than left waiting.
        let deadline = Instant::now() + timeout;
        let stream = 'accept: loop {
            for listener in &listeners {
                match listener.accept() {
                    Ok((stream, _)) => break 'accept stream,
                    Err(err) if err.kind() == io::ErrorKind::WouldBlock => continue,
                    Err(err) => return Err(err),
                }
            }
            if Instant::now() >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "no HTTP request reached either listener",
                ));
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        let receiver = stream.local_addr()?;
        stream.set_nonblocking(false)?;
        stream.set_read_timeout(Some(timeout))?;
        stream.set_write_timeout(Some(timeout))?;
        let mut stream = io::BufReader::new(stream);
        let mut request = String::new();
        stream.read_line(&mut request)?;
        let mut header = String::new();
        while stream.read_line(&mut header)? != 0 && header != "\r\n" {
            header.clear();
        }
        stream
            .get_mut()
            .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?;
        Ok((receiver, request))
    }
}

#[cfg(feature = "blocking-network-client")]
mod blocking_io {
    mod protocol_allow {
        use gix::remote::Direction::Fetch;
        use gix_testtools::TestResult;
        use serial_test::serial;

        use crate::remote;

        #[test]
        #[serial]
        fn deny() {
            let mut error_snapshots = Vec::new();
            for name in ["protocol_denied", "protocol_file_denied"] {
                let repo = remote::repo(name);
                let remote = repo.find_remote("origin").unwrap();
                let err = remote.connect(Fetch).err().expect("protocol is denied");
                error_snapshots.push(gix_testtools::redact_debug_snapshot(&err, &[]));
                assert!(err.is_permission_denied(), "protocol policy requires authorization");
                assert!(!err.is_validation(), "a policy denial is not malformed URL input");
                let denial = err
                    .classify()
                    .filter(|classification| classification.class() == gix_error::Class::PermissionDenied)
                    .find_map(|classification| classification.error().downcast_ref::<gix::error::Message>())
                    .expect("protocol denial retains its policy details");
                assert!(
                    !denial.values.contains_key("input"),
                    "the denied URL is omitted because it can contain credentials"
                );
            }
            insta::assert_debug_snapshot!(error_snapshots, "deny", @r#"
            [
                Protocol File is denied per configuration,
                Protocol File is denied per configuration,
            ]
            "#);
        }

        #[test]
        fn denied_protocols_keep_url_passwords_private() -> TestResult {
            let mut repo = remote::repo("base");
            repo.config_snapshot_mut().set_raw_value("protocol.allow", "never")?;
            for url in [
                "http://user:password-sentinel@example.com/repository",
                "https://user:password-sentinel@example.com/repository",
                "file://user:password-sentinel@example.com/repository",
            ] {
                let remote = repo.remote_at(url)?;
                let error = remote.connect(Fetch).err().expect("all protocols are denied");
                for diagnostic in [format!("{error}"), format!("{error:?}")] {
                    assert!(
                        !diagnostic.contains("password-sentinel"),
                        "protocol policy diagnostics must not expose URL passwords: {diagnostic}"
                    );
                }
                assert!(
                    error.is_permission_denied(),
                    "omitting the URL preserves the protocol policy classification"
                );
            }
            Ok(())
        }

        #[test]
        #[serial]
        fn user() -> TestResult {
            let _environment = gix_testtools::isolate_git_environment()?;
            for (env_value, should_allow) in [
                (None, Some(true)),
                (Some("0"), Some(false)),
                (Some("false"), Some(false)),
                (Some("1"), Some(true)),
                (Some("true"), Some(true)),
                (Some("invalid"), None),
            ] {
                let _env = env_value.map(|value| gix_testtools::Env::new().set("GIT_PROTOCOL_FROM_USER", value));
                // `clone` has no protocol configuration, so its default must match `protocol.file.allow=user`.
                for name in ["protocol_file_user", "clone"] {
                    let repo = gix::open_opts(
                        remote::repo(name).git_dir(),
                        gix::open::Options::isolated().permissions(gix::open::Permissions {
                            env: gix::open::permissions::Environment {
                                git_prefix: gix_sec::Permission::Allow,
                                http_transport: gix_sec::Permission::Deny,
                                ..gix::open::permissions::Environment::all()
                            },
                            ..gix::open::Permissions::isolated()
                        }),
                    )?;
                    let remote = repo.find_remote("origin")?;
                    let result = remote.connect(Fetch);
                    match should_allow {
                        Some(true) => assert!(result.is_ok(), "{name}: expected access for {env_value:?}"),
                        Some(false) => assert!(
                            result.is_err_and(|err| err.is_permission_denied()),
                            "{name}: expected a policy denial for {env_value:?}"
                        ),
                        None => assert!(result.is_err(), "{name}: invalid booleans must be reported"),
                    }
                }
            }
            Ok(())
        }
    }
}
