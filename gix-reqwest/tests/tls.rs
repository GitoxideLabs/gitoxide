#![cfg(all(
    not(target_arch = "wasm32"),
    not(feature = "rustls-no-provider"),
    any(feature = "__rustls-aws-lc-rs", feature = "__native-tls")
))]

mod support;

use std::{convert::Infallible, future::Future, io, sync::Arc, time::Duration};

use gix_reqwest::{Body, Certificate, Client, ClientBuilder};
use hyper_util::rt::TokioIo;
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::TcpListener,
};
use tokio_rustls::{rustls, TlsAcceptor};

// Test-only identity for localhost, signed by a CA that clients must trust explicitly.
// The leaf starts in 2019 before macOS's validity-length limit and expires in 2046.
const CERT: &[u8] = include_bytes!("support/loopback-cert.pem");
const KEY: &[u8] = include_bytes!("support/loopback-key.pem");
const RESPONSE: &str = "loopback TLS";

fn test_ca() -> Certificate {
    Certificate::from_pem(include_bytes!("support/loopback-ca.pem")).expect("test CA parses")
}

#[tokio::test]
async fn tls_certs_only_requires_a_trusted_root() {
    let body = get("localhost", Client::builder().tls_certs_only([test_ca()]))
        .await
        .expect("the supplied CA verifies the server certificate");
    assert_eq!(body, RESPONSE, "the trusted TLS server responds");

    let err = get("localhost", Client::builder().tls_certs_only([]))
        .await
        .expect_err("an empty trust store rejects the server certificate");
    assert!(
        err.is_connect(),
        "expected a TLS handshake error, got {err:?}"
    );
}

#[tokio::test]
async fn accepting_invalid_certs_allows_an_untrusted_server() {
    let body = get(
        "localhost",
        Client::builder().tls_danger_accept_invalid_certs(true),
    )
    .await
    .expect("the client accepts the server without trusting its CA");
    assert_eq!(body, RESPONSE, "the untrusted TLS server responds");
}

#[cfg(feature = "__native-tls")]
#[tokio::test]
async fn accepting_invalid_hostnames_still_checks_certificate_trust() {
    let client = || Client::builder().tls_backend_native();
    let err = get("wrong-host.invalid", client().tls_certs_only([test_ca()]))
        .await
        .expect_err("a trusted certificate for localhost cannot verify a different hostname");
    assert!(
        err.is_connect(),
        "expected a TLS handshake error, got {err:?}"
    );

    let client = || client().tls_danger_accept_invalid_hostnames(true);
    let body = get("wrong-host.invalid", client().tls_certs_only([test_ca()]))
        .await
        .expect("turning off hostname verification accepts the trusted certificate");
    assert_eq!(
        body, RESPONSE,
        "the TLS server responds through the mismatched hostname"
    );

    let err = get("wrong-host.invalid", client().tls_certs_only([]))
        .await
        .expect_err("turning off hostname verification still requires a trusted certificate");
    assert!(
        err.is_connect(),
        "expected a TLS handshake error, got {err:?}"
    );
}

// Upstream has this test in `redirect.rs`, but ignores it because the server it uses lacks TLS.
#[tokio::test]
async fn test_redirect_https_only_enforced_gh1312() {
    // `get_response` resolves this to its loopback address, even if the client wrongly follows it.
    const INSECURE: &str = "http://localhost/insecure";
    let client = Client::builder()
        .tls_certs_only([test_ca()])
        .https_only(true);
    let err = get_response("localhost", client, || {
        http::Response::builder()
            .status(302)
            .header("location", INSECURE)
            .body(Body::default())
            .expect("valid redirect response")
    })
    .await
    .expect_err("an HTTPS-only client refuses a redirect to HTTP");
    assert!(err.is_redirect(), "expected a redirect error, got {err:?}");
    assert_eq!(
        err.url().map(|url| url.as_str()),
        Some(INSECURE),
        "the error names the refused redirect target"
    );
}

// Upstream has this test in `not_tcp.rs`, but ignores it because the server it uses lacks TLS.
#[cfg(unix)]
#[tokio::test]
async fn unix_socket_uses_tls() {
    let body = get_over_unix_socket(Client::builder().tls_certs_only([test_ca()]))
        .await
        .expect("the supplied CA verifies the server certificate");
    assert_eq!(body, RESPONSE, "the server responds to TLS on its socket");

    let err = get_over_unix_socket(Client::builder().tls_certs_only([]))
        .await
        .expect_err("an empty trust store rejects the server certificate");
    assert!(
        err.is_connect(),
        "expected a TLS handshake error, got {err:?}"
    );
}

#[cfg(unix)]
async fn get_over_unix_socket(client: ClientBuilder) -> Result<String, gix_reqwest::Error> {
    let path = support::not_tcp::random_tmp_path();
    let listener = tokio::net::UnixListener::bind(&path).expect("bind Unix socket TLS server");
    let result = exchange(
        "https://localhost",
        client.unix_socket(path.as_path()),
        async move { Ok(listener.accept().await?.0) },
        || http::Response::new(Body::from(RESPONSE)),
    )
    .await;
    std::fs::remove_file(path).expect("remove Unix socket");
    result
}

async fn get(host: &str, client: ClientBuilder) -> Result<String, gix_reqwest::Error> {
    get_response(host, client, || http::Response::new(Body::from(RESPONSE))).await
}

/// Serve `response` once over loopback TLS, and request it from `host` using `client`.
async fn get_response(
    host: &str,
    client: ClientBuilder,
    response: fn() -> http::Response<Body>,
) -> Result<String, gix_reqwest::Error> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind loopback TLS server");
    let addr = listener.local_addr().expect("bound loopback address");
    exchange(
        &format!("https://{host}:{}", addr.port()),
        client.resolve(host, addr),
        async move { Ok(listener.accept().await?.0) },
        response,
    )
    .await
}

/// Serve `response` once over TLS on the connection from `accept`, and request `url` using `client`.
async fn exchange<S>(
    url: &str,
    client: ClientBuilder,
    accept: impl Future<Output = io::Result<S>>,
    response: fn() -> http::Response<Body>,
) -> Result<String, gix_reqwest::Error>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let timeout = Duration::from_secs(30);
    let serve = async move {
        let tls = tls_acceptor()
            .accept(accept.await?)
            .await
            .map_err(io::Error::other)?;
        let service =
            hyper::service::service_fn(|_| async move { Ok::<_, Infallible>(response()) });
        hyper::server::conn::http1::Builder::new()
            .keep_alive(false)
            .serve_connection(TokioIo::new(tls), service)
            .await
            .map_err(io::Error::other)
    };
    let read = async {
        client
            .no_proxy()
            .timeout(timeout)
            .build()
            .expect("build TLS client")
            .get(url)
            .send()
            .await?
            .text()
            .await
    };
    let (text, served) = tokio::join!(read, tokio::time::timeout(timeout, serve));
    let served = served.expect("the client reaches the TLS server");
    if text.is_ok() {
        served.expect("the TLS server responds successfully");
    }
    text
}

fn tls_acceptor() -> TlsAcceptor {
    use rustls::pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer};

    let cert = CertificateDer::from_pem_slice(CERT).expect("test certificate parses");
    let key = PrivateKeyDer::from_pem_slice(KEY).expect("test key parses");
    // Schannel's PKCS#8 import uses key containers shared by parallel test processes.
    #[cfg(feature = "__rustls-aws-lc-rs")]
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    // Native-TLS-only targets (such as i686-pc-windows-gnu) don't build `aws-lc-sys`,
    // so the loopback server falls back to `ring` when `aws-lc-rs` isn't enabled.
    #[cfg(not(feature = "__rustls-aws-lc-rs"))]
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("TLS versions supported")
        .with_no_client_auth()
        .with_single_cert(vec![cert], key)
        .expect("test identity is valid");
    TlsAcceptor::from(Arc::new(config))
}
