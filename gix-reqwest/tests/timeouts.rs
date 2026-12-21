#![cfg(not(target_arch = "wasm32"))]
#![cfg(not(feature = "rustls-no-provider"))]
mod support;
use std::sync::Arc;
use std::time::Duration;

use gix_error::TestResult;
use support::{server, PendingResolver};
use tokio::net::TcpSocket;

#[tokio::test]
async fn client_timeout() {
    let _ = env_logger::try_init();

    let server = server::http(move |_req| {
        async {
            // delay returning the response
            tokio::time::sleep(Duration::from_millis(300)).await;
            http::Response::default()
        }
    });

    let client = gix_reqwest::Client::builder()
        .timeout(Duration::from_millis(100))
        .no_proxy()
        .build()
        .unwrap();

    let url = format!("http://{}/slow", server.addr());

    let res = client.get(&url).send().await;

    let err = res.unwrap_err();

    assert!(err.is_timeout());
    assert_eq!(err.url().map(|u| u.as_str()), Some(url.as_str()));
}

#[tokio::test]
async fn request_timeout() {
    let _ = env_logger::try_init();

    let server = server::http(move |_req| {
        async {
            // delay returning the response
            tokio::time::sleep(Duration::from_millis(300)).await;
            http::Response::default()
        }
    });

    let client = gix_reqwest::Client::builder().no_proxy().build().unwrap();

    let url = format!("http://{}/slow", server.addr());

    let res = client
        .get(&url)
        .timeout(Duration::from_millis(100))
        .send()
        .await;

    let err = res.unwrap_err();

    if cfg!(not(target_arch = "wasm32")) {
        assert!(err.is_timeout() && !err.is_connect());
    } else {
        assert!(err.is_timeout());
    }
    assert_eq!(err.url().map(|u| u.as_str()), Some(url.as_str()));
}

#[tokio::test]
async fn connect_timeout() -> TestResult {
    let _ = env_logger::try_init();

    let client = gix_reqwest::Client::builder()
        .connect_timeout(Duration::from_millis(100))
        .dns_resolver(Arc::new(PendingResolver))
        .no_proxy()
        .build()?;

    let err = client
        .get("http://pending.invalid/")
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .expect_err("DNS resolution remains pending");

    assert!(
        err.is_connect() && err.is_timeout(),
        "expected a connect timeout, got {err:?}"
    );
    Ok(())
}

fn non_listening_socket() -> std::io::Result<TcpSocket> {
    let socket = TcpSocket::new_v4()?;
    // Keep the port reserved throughout the test so another listener cannot claim it.
    socket.bind(([127, 0, 0, 1], 0).into())?;
    Ok(socket)
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn connect_many_timeout_succeeds() -> TestResult {
    let _ = env_logger::try_init();

    let first = non_listening_socket()?;
    let server = server::http(move |_req| async { http::Response::default() });

    let client = gix_reqwest::Client::builder()
        .resolve_to_addrs("many-addrs.invalid", &[first.local_addr()?, server.addr()])
        // Some systems wait for the first attempt to time out before trying the next address.
        .connect_timeout(Duration::from_secs(2))
        .no_proxy()
        .build()?;

    // Without an explicit URL port, the connector uses each address's own port.
    let res = client
        .get("http://many-addrs.invalid/eventual")
        .timeout(Duration::from_secs(5))
        .send()
        .await?;
    assert_eq!(
        res.remote_addr(),
        Some(server.addr()),
        "the connector should fall back to the second resolved address"
    );
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn connect_many_unreachable() -> TestResult {
    let _ = env_logger::try_init();

    let first = non_listening_socket()?;
    let second = non_listening_socket()?;
    let client = gix_reqwest::Client::builder()
        .resolve_to_addrs(
            "many-addrs.invalid",
            &[first.local_addr()?, second.local_addr()?],
        )
        .connect_timeout(Duration::from_millis(100))
        .no_proxy()
        .build()?;

    let err = client
        .get("http://many-addrs.invalid/")
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .expect_err("neither resolved socket is listening");

    assert!(
        err.is_connect() && !err.is_dns(),
        "expected a connection failure from the non-listening sockets, got {err:?}"
    );
    Ok(())
}

#[cfg(feature = "stream")]
#[tokio::test]
async fn response_timeout() {
    let _ = env_logger::try_init();

    let server = server::http(move |_req| {
        async {
            // immediate response, but delayed body
            let body = gix_reqwest::Body::wrap_stream(futures_util::stream::once(async {
                tokio::time::sleep(Duration::from_secs(1)).await;
                Ok::<_, std::convert::Infallible>("Hello")
            }));

            http::Response::new(body)
        }
    });

    let client = gix_reqwest::Client::builder()
        .timeout(Duration::from_millis(500))
        .no_proxy()
        .build()
        .unwrap();

    let url = format!("http://{}/slow", server.addr());
    let res = client.get(&url).send().await.expect("Failed to get");
    let body = res.text().await;

    let err = body.unwrap_err();

    assert!(err.is_timeout());
}

#[tokio::test]
async fn read_timeout_applies_to_headers() {
    let _ = env_logger::try_init();

    let server = server::http(move |_req| {
        async {
            // delay returning the response
            tokio::time::sleep(Duration::from_millis(300)).await;
            http::Response::default()
        }
    });

    let client = gix_reqwest::Client::builder()
        .read_timeout(Duration::from_millis(100))
        .no_proxy()
        .build()
        .unwrap();

    let url = format!("http://{}/slow", server.addr());

    let res = client.get(&url).send().await;

    let err = res.unwrap_err();

    assert!(err.is_timeout());
    assert_eq!(err.url().map(|u| u.as_str()), Some(url.as_str()));
}

#[cfg(feature = "stream")]
#[tokio::test]
async fn read_timeout_applies_to_body() {
    let _ = env_logger::try_init();

    let server = server::http(move |_req| {
        async {
            // immediate response, but delayed body
            let body = gix_reqwest::Body::wrap_stream(futures_util::stream::once(async {
                tokio::time::sleep(Duration::from_millis(300)).await;
                Ok::<_, std::convert::Infallible>("Hello")
            }));

            http::Response::new(body)
        }
    });

    let client = gix_reqwest::Client::builder()
        .read_timeout(Duration::from_millis(100))
        .no_proxy()
        .build()
        .unwrap();

    let url = format!("http://{}/slow", server.addr());
    let res = client.get(&url).send().await.expect("Failed to get");
    let body = res.text().await;

    let err = body.unwrap_err();

    assert!(err.is_timeout());
}

#[cfg(feature = "stream")]
#[tokio::test]
async fn read_timeout_allows_slow_response_body() {
    let _ = env_logger::try_init();

    let server = server::http(move |_req| {
        async {
            // immediate response, but body that has slow chunks

            let slow = futures_util::stream::unfold(0, |state| async move {
                if state < 3 {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    Some((
                        Ok::<_, std::convert::Infallible>(state.to_string()),
                        state + 1,
                    ))
                } else {
                    None
                }
            });
            let body = gix_reqwest::Body::wrap_stream(slow);

            http::Response::new(body)
        }
    });

    let client = gix_reqwest::Client::builder()
        .read_timeout(Duration::from_millis(200))
        //.timeout(Duration::from_millis(200))
        .no_proxy()
        .build()
        .unwrap();

    let url = format!("http://{}/slow", server.addr());
    let res = client.get(&url).send().await.expect("Failed to get");
    let body = res.text().await.expect("body text");

    assert_eq!(body, "012");
}

#[tokio::test]
async fn read_timeout_ignores_time_between_reads() {
    let _ = env_logger::try_init();

    let server = server::http(move |_req| async { http::Response::new("Hello".into()) });

    let client = gix_reqwest::Client::builder()
        .read_timeout(Duration::from_millis(100))
        .no_proxy()
        .build()
        .unwrap();

    let url = format!("http://{}/pause", server.addr());
    let mut res = client.get(&url).send().await.expect("Failed to get");
    assert_eq!(res.chunk().await.unwrap().unwrap(), "Hello");

    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(res.chunk().await.expect("read after pause").is_none());
}

/// Tests that a big [`Duration`] does not overflow the system clock
/// and instead behaves as if no timeout was set (the request completes normally).
#[cfg(feature = "blocking")]
#[test]
fn big_timeout_duration_does_not_overflow() {
    let _ = env_logger::try_init();

    let client = gix_reqwest::blocking::Client::builder()
        .timeout(Duration::MAX)
        .build()
        .unwrap();

    let server = server::http(move |_req| async { http::Response::default() });

    let url = format!("http://{}/max-timeout", server.addr());
    let res = client.get(&url).send().expect("request should succeed");

    assert!(res.status().is_success());
}

/// Tests that internal client future cancels when the oneshot channel
/// is canceled.
#[cfg(feature = "blocking")]
#[test]
fn timeout_closes_connection() {
    let _ = env_logger::try_init();

    // Make Client drop *after* the Server, so the background doesn't
    // close too early.
    let client = gix_reqwest::blocking::Client::builder()
        .timeout(Duration::from_millis(500))
        .build()
        .unwrap();

    let server = server::http(move |_req| {
        async {
            // delay returning the response
            tokio::time::sleep(Duration::from_secs(2)).await;
            http::Response::default()
        }
    });

    let url = format!("http://{}/closes", server.addr());
    let err = client.get(&url).send().unwrap_err();

    assert!(err.is_timeout());
    assert_eq!(err.url().map(|u| u.as_str()), Some(url.as_str()));
}

#[cfg(feature = "blocking")]
#[test]
fn timeout_blocking_request() {
    let _ = env_logger::try_init();

    // Make Client drop *after* the Server, so the background doesn't
    // close too early.
    let client = gix_reqwest::blocking::Client::builder().build().unwrap();

    let server = server::http(move |_req| {
        async {
            // delay returning the response
            tokio::time::sleep(Duration::from_secs(2)).await;
            http::Response::default()
        }
    });

    let url = format!("http://{}/closes", server.addr());
    let err = client
        .get(&url)
        .timeout(Duration::from_millis(500))
        .send()
        .unwrap_err();

    assert!(err.is_timeout());
    assert_eq!(err.url().map(|u| u.as_str()), Some(url.as_str()));
}

#[cfg(feature = "blocking")]
#[test]
fn connect_timeout_blocking_request() -> TestResult {
    let _ = env_logger::try_init();

    let client = gix_reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_millis(100))
        .dns_resolver(Arc::new(PendingResolver))
        .no_proxy()
        .build()?;

    let err = client
        .get("http://pending.invalid/")
        .timeout(Duration::from_secs(5))
        .send()
        .expect_err("DNS resolution remains pending");
    assert!(
        err.is_connect() && err.is_timeout(),
        "expected a connect timeout, got {err:?}"
    );
    Ok(())
}

#[cfg(feature = "blocking")]
#[cfg(feature = "stream")]
#[test]
fn blocking_request_timeout_body() {
    let _ = env_logger::try_init();

    let client = gix_reqwest::blocking::Client::builder()
        // this should be overridden
        .connect_timeout(Duration::from_millis(200))
        // this should be overridden
        .timeout(Duration::from_millis(200))
        .build()
        .unwrap();

    let server = server::http(move |_req| {
        async {
            // immediate response, but delayed body
            let body = gix_reqwest::Body::wrap_stream(futures_util::stream::once(async {
                tokio::time::sleep(Duration::from_secs(1)).await;
                Ok::<_, std::convert::Infallible>("Hello")
            }));

            http::Response::new(body)
        }
    });

    let url = format!("http://{}/closes", server.addr());
    let res = client
        .get(&url)
        // longer than client timeout
        .timeout(Duration::from_secs(5))
        .send()
        .expect("get response");

    let text = res.text().unwrap();
    assert_eq!(text, "Hello");
}

#[cfg(feature = "blocking")]
#[test]
fn write_timeout_large_body() {
    let _ = env_logger::try_init();
    let body = vec![b'x'; 20_000];
    let len = 8192;

    // Make Client drop *after* the Server, so the background doesn't
    // close too early.
    let client = gix_reqwest::blocking::Client::builder()
        .timeout(Duration::from_millis(500))
        .build()
        .unwrap();

    let server = server::http(move |_req| {
        async {
            // delay returning the response
            tokio::time::sleep(Duration::from_secs(2)).await;
            http::Response::default()
        }
    });

    let cursor = std::io::Cursor::new(body);
    let url = format!("http://{}/write-timeout", server.addr());
    let err = client
        .post(&url)
        .body(gix_reqwest::blocking::Body::sized(cursor, len as u64))
        .send()
        .unwrap_err();

    assert!(err.is_timeout());
    assert_eq!(err.url().map(|u| u.as_str()), Some(url.as_str()));
}

#[tokio::test]
async fn response_body_timeout_forwards_size_hint() {
    let _ = env_logger::try_init();

    let server = server::http(move |_req| async { http::Response::new(b"hello".to_vec().into()) });

    let client = gix_reqwest::Client::builder().no_proxy().build().unwrap();

    let url = format!("http://{}/slow", server.addr());

    let res = client
        .get(&url)
        .timeout(Duration::from_secs(1))
        .send()
        .await
        .expect("response");

    assert_eq!(res.content_length(), Some(5));
}
