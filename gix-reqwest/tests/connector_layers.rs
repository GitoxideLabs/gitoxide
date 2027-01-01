#![cfg(not(target_arch = "wasm32"))]
#![cfg(not(feature = "rustls-no-provider"))]
mod support;

use std::{sync::Arc, time::Duration};

use futures_util::future::join_all;
use gix_error::TestResult;
use tokio::sync::Semaphore;
use tower::layer::util::Identity;
use tower::limit::{ConcurrencyLimitLayer, GlobalConcurrencyLimitLayer};
use tower::timeout::TimeoutLayer;

use support::{delay_layer::DelayLayer, server, PendingResolver};

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn non_op_layer() {
    let _ = env_logger::try_init();

    let server = server::http(move |_req| async { http::Response::default() });

    let url = format!("http://{}", server.addr());

    let client = gix_reqwest::Client::builder()
        .connector_layer(Identity::new())
        .no_proxy()
        .build()
        .unwrap();

    let res = client.get(url).send().await;

    assert!(res.is_ok());
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn non_op_layer_with_timeout() -> TestResult {
    let _ = env_logger::try_init();

    let client = gix_reqwest::Client::builder()
        .connector_layer(Identity::new())
        .connect_timeout(Duration::from_millis(200))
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

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn with_connect_timeout_layer_never_returning() -> TestResult {
    let _ = env_logger::try_init();

    let client = gix_reqwest::Client::builder()
        .connector_layer(TimeoutLayer::new(Duration::from_millis(100)))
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

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn with_connect_timeout_layer_slow() {
    let _ = env_logger::try_init();

    let server = server::http(move |_req| async { http::Response::default() });

    let url = format!("http://{}", server.addr());

    let client = gix_reqwest::Client::builder()
        .connector_layer(DelayLayer::new(Duration::from_millis(200)))
        .connector_layer(TimeoutLayer::new(Duration::from_millis(100)))
        .no_proxy()
        .build()
        .unwrap();

    let res = client.get(url).send().await;

    let err = res.unwrap_err();

    assert!(err.is_connect() && err.is_timeout());
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn multiple_timeout_layers_under_threshold() {
    let _ = env_logger::try_init();

    let server = server::http(move |_req| async { http::Response::default() });

    let url = format!("http://{}", server.addr());

    let client = gix_reqwest::Client::builder()
        .connector_layer(DelayLayer::new(Duration::from_millis(100)))
        .connector_layer(TimeoutLayer::new(Duration::from_millis(200)))
        .connector_layer(TimeoutLayer::new(Duration::from_millis(300)))
        .connector_layer(TimeoutLayer::new(Duration::from_millis(500)))
        .connect_timeout(Duration::from_millis(200))
        .no_proxy()
        .build()
        .unwrap();

    let res = client.get(url).send().await;

    assert!(res.is_ok());
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn multiple_timeout_layers_over_threshold() {
    let _ = env_logger::try_init();

    let server = server::http(move |_req| async { http::Response::default() });

    let url = format!("http://{}", server.addr());

    let client = gix_reqwest::Client::builder()
        .connector_layer(DelayLayer::new(Duration::from_millis(100)))
        .connector_layer(TimeoutLayer::new(Duration::from_millis(50)))
        .connector_layer(TimeoutLayer::new(Duration::from_millis(50)))
        .connector_layer(TimeoutLayer::new(Duration::from_millis(50)))
        .connect_timeout(Duration::from_millis(50))
        .no_proxy()
        .build()
        .unwrap();

    let res = client.get(url).send().await;

    let err = res.unwrap_err();

    assert!(err.is_connect() && err.is_timeout());
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn with_concurrency_limit_layer_timeout() -> TestResult {
    let _ = env_logger::try_init();

    let server = server::http(move |_req| async { http::Response::default() });

    let url = format!("http://{}", server.addr());

    let semaphore = Arc::new(Semaphore::new(1));
    let permit = semaphore.try_acquire().expect("one permit is available");
    let client = gix_reqwest::Client::builder()
        .connector_layer(GlobalConcurrencyLimitLayer::with_semaphore(
            semaphore.clone(),
        ))
        .timeout(Duration::from_millis(200))
        .no_proxy()
        .build()?;

    let err = client
        .get(&url)
        .send()
        .await
        .expect_err("the connector has no available permits");
    assert!(
        err.is_timeout(),
        "waiting for a connector permit should time out: {err:?}"
    );

    drop(permit);
    client
        .get(url)
        .timeout(Duration::from_secs(5))
        .send()
        .await?;
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn with_concurrency_limit_layer_success() -> TestResult {
    let _ = env_logger::try_init();

    let server = server::http(move |_req| async { http::Response::default() });

    let url = format!("http://{}", server.addr());

    // The delay creates contention. The deadlines leave room for loopback I/O under load.
    let client = gix_reqwest::Client::builder()
        .connector_layer(DelayLayer::new(Duration::from_millis(100)))
        .connector_layer(TimeoutLayer::new(Duration::from_secs(5)))
        .connector_layer(ConcurrencyLimitLayer::new(1))
        .timeout(Duration::from_secs(15))
        .pool_max_idle_per_host(0) // Make every request go through the connector.
        .no_proxy()
        .build()?;

    client.get(&url).send().await?;

    for res in join_all((0..3).map(|_| client.get(&url).send())).await {
        res?;
    }
    Ok(())
}

#[cfg(feature = "blocking")]
#[test]
fn non_op_layer_blocking_client() {
    let _ = env_logger::try_init();

    let server = server::http(move |_req| async { http::Response::default() });

    let url = format!("http://{}", server.addr());

    let client = gix_reqwest::blocking::Client::builder()
        .connector_layer(Identity::new())
        .build()
        .unwrap();

    let res = client.get(url).send();

    assert!(res.is_ok());
}

#[cfg(feature = "blocking")]
#[test]
fn timeout_layer_blocking_client() {
    let _ = env_logger::try_init();

    let server = server::http(move |_req| async { http::Response::default() });

    let url = format!("http://{}", server.addr());

    let client = gix_reqwest::blocking::Client::builder()
        .connector_layer(DelayLayer::new(Duration::from_millis(100)))
        .connector_layer(TimeoutLayer::new(Duration::from_millis(50)))
        .no_proxy()
        .build()
        .unwrap();

    let res = client.get(url).send();
    let err = res.unwrap_err();

    assert!(err.is_connect() && err.is_timeout());
}

#[cfg(feature = "blocking")]
#[test]
fn concurrency_layer_blocking_client_timeout() {
    let _ = env_logger::try_init();
    let server = server::http(move |_req| async { http::Response::default() });
    let url = format!("http://{}", server.addr());

    let semaphore = Arc::new(Semaphore::new(1));
    // Occupy the only connector permit for the entire first request.
    let permit = semaphore.try_acquire().expect("one permit is available");
    let client = gix_reqwest::blocking::Client::builder()
        .connector_layer(GlobalConcurrencyLimitLayer::with_semaphore(
            semaphore.clone(),
        ))
        .timeout(Duration::from_millis(200))
        .no_proxy()
        .build()
        .expect("a connector layer can be installed");

    let err = client
        .get(&url)
        .send()
        .expect_err("the connector has no available permits");
    assert!(
        err.is_timeout(),
        "waiting for a connector permit should time out: {err:?}"
    );

    drop(permit);
    client
        .get(url)
        .timeout(Duration::from_secs(5))
        .send()
        .expect("a request can connect after the permit becomes available");
}

#[cfg(feature = "blocking")]
#[test]
fn concurrency_layer_blocking_client_success() -> TestResult {
    let _ = env_logger::try_init();

    let server = server::http(move |_req| async { http::Response::default() });

    let url = format!("http://{}", server.addr());

    let client = gix_reqwest::blocking::Client::builder()
        .connector_layer(DelayLayer::new(Duration::from_millis(100)))
        .connector_layer(TimeoutLayer::new(Duration::from_secs(5)))
        .connector_layer(ConcurrencyLimitLayer::new(1))
        .timeout(Duration::from_secs(15))
        .pool_max_idle_per_host(0) // Make every request go through the connector.
        .no_proxy()
        .build()?;

    client.get(&url).send()?;

    std::thread::scope(|scope| {
        let requests = (0..3)
            .map(|_| scope.spawn(|| client.get(&url).send()))
            .collect::<Vec<_>>();
        for request in requests {
            request.join().expect("request thread should not panic")?;
        }
        Ok(())
    })
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn no_generic_bounds_required_for_client_new() {
    let _ = env_logger::try_init();

    let server = server::http(move |_req| async { http::Response::default() });

    let url = format!("http://{}", server.addr());

    let client = gix_reqwest::Client::new();
    let res = client.get(url).send().await;

    assert!(res.is_ok());
}

#[cfg(feature = "blocking")]
#[test]
fn no_generic_bounds_required_for_client_new_blocking() {
    let _ = env_logger::try_init();

    let server = server::http(move |_req| async { http::Response::default() });

    let url = format!("http://{}", server.addr());

    let client = gix_reqwest::blocking::Client::new();
    let res = client.get(url).send();

    assert!(res.is_ok());
}
