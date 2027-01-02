#[cfg(any(feature = "http-client-curl", feature = "http-client-reqwest"))]
mod http;

#[test]
fn ssh_username_password_credentials_update_or_clear_username() -> gix_error::TestResult {
    use gix_transport::{
        Protocol,
        client::{Credentials, TransportWithoutIO, blocking_io::ssh},
    };

    let mut transport = ssh::connect(
        "ssh://original@example.com/repo".try_into()?,
        Protocol::V2,
        ssh::connect::Options {
            kind: Some(ssh::ProgramKind::Ssh),
            ..Default::default()
        },
        false,
    )?;
    for (username, expected_url) in [
        ("updated", "ssh://updated@example.com/repo"),
        ("", "ssh://example.com/repo"),
    ] {
        transport.set_credentials(Credentials::UsernamePassword {
            username: username.into(),
            password: "unused-password".into(),
            oauth_refresh_token: None,
        })?;
        assert_eq!(
            transport.to_url().as_ref(),
            expected_url,
            "SSH uses only the username and clears it when empty"
        );
    }
    Ok(())
}

#[test]
fn ssh_rejects_encoded_credentials_without_mutating_url() -> gix_error::TestResult {
    use gix_transport::{
        Protocol,
        client::{Credentials, Error, TransportWithoutIO, blocking_io::ssh},
    };

    for url in ["ssh://original@example.com/repo", "ssh://example.com/repo"] {
        let mut transport = ssh::connect(
            url.try_into()?,
            Protocol::V2,
            ssh::connect::Options {
                kind: Some(ssh::ProgramKind::Ssh),
                ..Default::default()
            },
            false,
        )?;
        let err = transport
            .set_credentials(Credentials::Encoded {
                authtype: "Bearer".into(),
                credential: "secret-token".into(),
                oauth_refresh_token: None,
            })
            .expect_err("SSH cannot use pre-encoded HTTP credentials");
        assert!(
            matches!(err, Error::AuthenticationUnsupported),
            "encoded credentials are explicitly unsupported by SSH"
        );
        assert_eq!(
            transport.to_url().as_ref(),
            url,
            "rejecting encoded credentials must not change the existing SSH URL"
        );
    }
    Ok(())
}

/// Run the shell script `ssh` in place of the `ssh` program, and return the error of the handshake with it.
fn handshake_error_with_ssh_script(ssh: &str) -> gix_error::TestResult<std::io::Error> {
    use gix_transport::{
        Protocol, Service,
        client::{
            Error,
            blocking_io::{Transport, ssh},
        },
    };

    let mut transport = ssh::connect(
        "ssh://git@example.com/repo".try_into()?,
        Protocol::V2,
        ssh::connect::Options {
            command: Some(ssh.into()),
            kind: Some(ssh::ProgramKind::Ssh),
            ..Default::default()
        },
        false,
    )?;
    let err = transport
        .handshake(Service::UploadPack, &[])
        .err()
        .expect("the script never answers");
    match err {
        Error::Io(err) => Ok(err),
        err => panic!("unexpected kind of error: {err:?}"),
    }
}

#[test]
fn ssh_error_written_after_stdout_ended_is_returned() -> gix_error::TestResult {
    let err = handshake_error_with_ssh_script(
        "exec >&-; sleep 0.2; echo 'git@example.com: Permission denied (publickey).' >&2; false",
    )?;
    assert_eq!(
        (err.kind(), err.to_string().as_str()),
        (
            std::io::ErrorKind::PermissionDenied,
            "git@example.com: Permission denied (publickey)."
        ),
        "the reason for the end of stdout is returned instead of the end itself"
    );
    Ok(())
}

#[test]
fn ssh_stderr_kept_open_by_another_process_does_not_block() -> gix_error::TestResult {
    for (message, expected) in [
        (
            "printf 'git@example.com: Permission denied (publickey).' >&2",
            std::io::ErrorKind::PermissionDenied,
        ),
        ("true", std::io::ErrorKind::UnexpectedEof),
    ] {
        // Like the master process of a shared connection, `sleep` outlives `ssh` and inherits its stderr.
        let start = std::time::Instant::now();
        let err = handshake_error_with_ssh_script(&format!("sleep 5 >/dev/null & {message}; false"))?;
        assert_eq!(err.kind(), expected, "stderr is read up to the exit of ssh: {message}");
        assert!(
            start.elapsed() < std::time::Duration::from_secs(5),
            "it doesn't wait for the other process to close stderr: {message}"
        );
    }
    Ok(())
}

#[test]
fn ssh_output_that_cannot_be_passed_on_does_not_block_forever() -> gix_error::TestResult {
    let (send, recv) = std::sync::mpsc::channel();
    // While the lock is held, the line that isn't an error can't be passed on to our own stderr.
    let stderr = std::io::stderr().lock();
    let handshake = std::thread::spawn(move || {
        let err = handshake_error_with_ssh_script("echo 'Warning: Permanently added the host.' >&2; false")
            .expect("the script starts");
        send.send(err.kind()).ok();
    });
    let kind = recv.recv_timeout(std::time::Duration::from_secs(30));
    drop(stderr);
    assert_eq!(
        kind.expect("the handshake returns while our stderr is locked"),
        std::io::ErrorKind::UnexpectedEof,
        "the end of stdout is returned as `ssh` gave no reason"
    );
    handshake.join().expect("no panic");
    Ok(())
}
