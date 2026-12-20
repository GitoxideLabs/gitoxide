//! HTTPS through the statically linked `libcurl` that `http-client-curl-rust-tls` builds with `rustls`.
//!
//! # Regenerating TLS fixtures
//!
//! From the repository root, run:
//!
//! ```sh
//! bash gix-transport/tests/fixtures/tls/generate.sh
//! ```
//!
//! The script requires OpenSSL with `req -addext` support. It replaces `ca.pem`, `server.pem`,
//! `server.key`, and `unrelated-ca.pem` in `gix-transport/tests/fixtures/tls/`. Keep the regenerated
//! files together so the server certificate, private key, and signing CA match.

use std::{
    error::Error as _,
    io::{Read, Write},
    net::TcpListener,
    path::PathBuf,
    sync::Arc,
    thread::JoinHandle,
};

use gix_testtools::TestResult;
use gix_transport::{
    Protocol, Service,
    client::{
        TransportWithoutIO,
        blocking_io::{Transport, http},
    },
};

fn fixture(name: &str) -> PathBuf {
    gix_testtools::fixture_path("tls").join(name)
}

fn platform_store_with_unrelated_root() -> gix_testtools::Env<'static> {
    gix_testtools::Env::new()
        .set("SSL_CERT_FILE", fixture("unrelated-ca.pem").display().to_string())
        .unset("SSL_CERT_DIR")
}

#[derive(Debug, PartialEq)]
struct HandshakeObservation {
    offered_groups: Vec<rustls::NamedGroup>,
    protocol_version: Option<rustls::ProtocolVersion>,
    negotiated_group: Option<rustls::NamedGroup>,
    handshake_kind: Option<rustls::HandshakeKind>,
}

/// Serve one HTTPS connection with a certificate from a CA no platform trusts, answer any request
/// with `404`, and return the observed handshake details if the request was served.
fn serve_once() -> TestResult<(String, JoinHandle<Option<HandshakeObservation>>)> {
    serve_once_with_provider(rustls::crypto::aws_lc_rs::default_provider())
}

fn serve_once_with_provider(
    provider: rustls::crypto::CryptoProvider,
) -> TestResult<(String, JoinHandle<Option<HandshakeObservation>>)> {
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};

    let config = rustls::ServerConfig::builder_with_provider(Arc::new(provider))
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from_pem_file(fixture("server.pem"))?],
            PrivateKeyDer::from_pem_file(fixture("server.key"))?,
        )?;
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let url = format!("https://127.0.0.1:{}/repo", listener.local_addr()?.port());
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().ok()?;
        let mut acceptor = rustls::server::Acceptor::default();
        let accepted = loop {
            if acceptor.read_tls(&mut socket).ok()? == 0 {
                return None;
            }
            if let Some(accepted) = acceptor.accept().ok()? {
                break accepted;
            }
        };
        let offered_groups = accepted
            .client_hello()
            .named_groups()
            .map(<[rustls::NamedGroup]>::to_vec)
            .unwrap_or_default();
        let conn = accepted.into_connection(Arc::new(config)).ok()?;
        let mut tls = rustls::StreamOwned::new(conn, socket);
        let mut head = Vec::new();
        let mut byte = [0];
        while !head.ends_with(b"\r\n\r\n") {
            tls.read_exact(&mut byte).ok()?;
            head.push(byte[0]);
        }
        tls.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .ok()?;
        tls.conn.send_close_notify();
        tls.flush().ok()?;
        let protocol_version = tls.conn.protocol_version();
        let negotiated_group = tls
            .conn
            .negotiated_key_exchange_group()
            .map(rustls::crypto::SupportedKxGroup::name);
        let handshake_kind = tls.conn.handshake_kind();
        Some(HandshakeObservation {
            offered_groups,
            protocol_version,
            negotiated_group,
            handshake_kind,
        })
    });
    Ok((url, server))
}

fn io_error(error: &gix_transport::client::Error) -> &std::io::Error {
    error
        .source()
        .and_then(|source| source.downcast_ref::<std::io::Error>())
        .unwrap_or_else(|| panic!("an I/O error is the source of {error:?}"))
}

fn assert_peer_failed_verification(error: &gix_transport::client::Error) {
    let curl_error = io_error(error)
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<curl::Error>())
        .unwrap_or_else(|| panic!("curl reports the failure: {error:?}"));
    assert!(
        curl_error.is_peer_failed_verification(),
        "the platform's certificate store rejects the test CA, \
         rather than verification failing because no certificate store is configured: {curl_error:?}"
    );
}

#[test]
fn ca_bundle_verifies_the_server_and_key_exchange_is_post_quantum() -> TestResult {
    let (url, server) = serve_once()?;
    let mut client = http::connect::<http::curl::Curl>(url.as_str().try_into()?, Protocol::V2, false);
    client.configure(&http::Options {
        ssl_ca_info: Some(fixture("ca.pem")),
        ..Default::default()
    })?;

    let error = client
        .handshake(Service::UploadPack, &[])
        .err()
        .expect("the server answers every request with 404");
    assert!(
        io_error(&error).to_string().contains("HTTP status 404"),
        "the TLS connection is verified with the CA bundle, so the HTTP status is reported: {error:?}"
    );
    let observed = server
        .join()
        .expect("the server thread doesn't panic")
        .expect("the handshake completed");
    assert_eq!(
        observed.protocol_version,
        Some(rustls::ProtocolVersion::TLSv1_3),
        "post-quantum key exchange requires TLS 1.3"
    );
    assert_eq!(
        observed.offered_groups.get(..2),
        Some(&[rustls::NamedGroup::X25519MLKEM768, rustls::NamedGroup::secp384r1][..]),
        "curl's rustls backend offers X25519MLKEM768 first and P-384 ahead of 256-bit curves"
    );
    assert_eq!(
        observed.negotiated_group,
        Some(rustls::NamedGroup::X25519MLKEM768),
        "curl's rustls backend negotiates hybrid post-quantum key exchange when the server supports it"
    );
    assert_eq!(
        observed.handshake_kind,
        Some(rustls::HandshakeKind::Full),
        "the initial ClientHello includes a key share for X25519MLKEM768 without HelloRetryRequest"
    );
    Ok(())
}

#[test]
fn classical_only_server_negotiates_secp384r1_without_hello_retry_request() -> TestResult {
    use rustls::crypto::aws_lc_rs::kx_group;

    let mut provider = rustls::crypto::aws_lc_rs::default_provider();
    provider.kx_groups = vec![kx_group::SECP384R1, kx_group::X25519, kx_group::SECP256R1];
    let (url, server) = serve_once_with_provider(provider)?;
    let mut client = http::connect::<http::curl::Curl>(url.as_str().try_into()?, Protocol::V2, false);
    client.configure(&http::Options {
        ssl_ca_info: Some(fixture("ca.pem")),
        ..Default::default()
    })?;

    let error = client
        .handshake(Service::UploadPack, &[])
        .err()
        .expect("the server answers every request with 404");
    assert!(
        io_error(&error).to_string().contains("HTTP status 404"),
        "the TLS connection is verified with the CA bundle, so the HTTP status is reported: {error:?}"
    );
    let observed = server
        .join()
        .expect("the server thread doesn't panic")
        .expect("the handshake completed");
    assert_eq!(
        observed.protocol_version,
        Some(rustls::ProtocolVersion::TLSv1_3),
        "key-share fallback verification requires TLS 1.3"
    );
    assert_eq!(
        observed.negotiated_group,
        Some(rustls::NamedGroup::secp384r1),
        "against a classical-only server, curl's rustls backend negotiates P-384 rather than a 256-bit curve"
    );
    assert_eq!(
        observed.handshake_kind,
        Some(rustls::HandshakeKind::Full),
        "the initial ClientHello includes a P-384 key share so classical fallback avoids HelloRetryRequest"
    );
    Ok(())
}

#[test]
fn without_ca_bundle_the_platform_store_rejects_an_untrusted_server() -> TestResult {
    // Run in a subprocess so changes to `SSL_CERT_FILE` and `SSL_CERT_DIR` can't affect parallel tests.
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let _trust_store = platform_store_with_unrelated_root();

    let (url, server) = serve_once()?;
    let mut client = http::connect::<http::curl::Curl>(url.as_str().try_into()?, Protocol::V2, false);

    let error = client
        .handshake(Service::UploadPack, &[])
        .err()
        .expect("no platform trusts the test CA");
    assert_peer_failed_verification(&error);
    assert_eq!(
        server.join().expect("the server thread doesn't panic"),
        None,
        "the client aborts the handshake"
    );
    Ok(())
}

#[test]
fn the_platform_store_rejects_an_untrusted_https_proxy_even_with_a_ca_bundle() -> TestResult {
    // Run in a subprocess so changes to `SSL_CERT_FILE` and `SSL_CERT_DIR` can't affect parallel tests.
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let _trust_store = platform_store_with_unrelated_root();

    let (proxy_url, proxy) = serve_once()?;
    let mut client = http::connect::<http::curl::Curl>("http://example.invalid/repo".try_into()?, Protocol::V2, false);
    client.configure(&http::Options {
        proxy: Some(proxy_url),
        ssl_ca_info: Some(fixture("ca.pem")),
        ..Default::default()
    })?;

    let error = client
        .handshake(Service::UploadPack, &[])
        .err()
        .expect("no platform trusts the test CA");
    assert_peer_failed_verification(&error);
    assert_eq!(
        proxy.join().expect("the proxy thread doesn't panic"),
        None,
        "the client aborts the handshake with the proxy"
    );
    Ok(())
}
