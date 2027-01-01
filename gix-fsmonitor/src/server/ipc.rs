use std::{io, path::Path, time::Duration};

use gix_error::{OptionExt, Result, ResultExt, message};

use super::{protocol, transport};

pub(crate) const REFRESH_STATUS: &[u8] = b"gix:refresh-status";
pub(crate) const STATUS_REFRESH_QUEUED: &[u8] = b"gix:status-refresh-queued";

/// Probe the absolute `endpoint` without requesting filesystem changes or starting a server.
/// Missing endpoints and refused connections return `false`; other connection errors are reported.
/// On Windows, a busy named pipe is considered running without waiting for it to become available.
/// Windows resolves the endpoint's parent directory before deriving Git's named-pipe name.
pub fn is_running(endpoint: &Path) -> Result<bool> {
    #[cfg(windows)]
    let probe = transport::probe(endpoint);
    #[cfg(unix)]
    let probe = transport::connect(endpoint, Duration::from_secs(5)).map(drop);
    match probe {
        Ok(()) => Ok(true),
        Err(err) if matches!(err.kind(), io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused) => Ok(false),
        Err(err) => Err(err).or_raise(|| message("probing the filesystem monitor endpoint")),
    }
}

/// A native filesystem monitor control command or arbitrary IPC message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Request<'a> {
    /// Stop the service at the endpoint, receiving an empty acknowledgment.
    Quit,
    /// Invalidate the service's token history and request a fresh baseline response.
    Flush,
    /// Send arbitrary bytes, typically interpreted as an opaque filesystem monitor checkpoint token.
    ///
    /// Empty or unknown tokens request a full baseline. The payload is sent unchanged, so literal
    /// `quit` and `flush` messages still invoke the corresponding native control commands.
    Message(&'a [u8]),
}

/// Send `request` to the absolute `endpoint` and return the server's raw response.
///
/// [`Request::Quit`] stops the service at this endpoint, and [`Request::Flush`] invalidates its token history.
/// Use [`Handle::shutdown()`](super::Handle::shutdown) to stop only an application-owned instance.
/// One five-second I/O deadline covers connection, request, and response, with at most 32 MiB of response data.
/// No daemon is started if the endpoint is unavailable.
pub fn query(endpoint: &Path, request: Request<'_>) -> Result<Vec<u8>> {
    let request = match request {
        Request::Quit => b"quit".as_slice(),
        Request::Flush => b"flush".as_slice(),
        Request::Message(message) => message,
    };
    query_with_timeout(endpoint, request, Duration::from_secs(5), 32 * 1024 * 1024)
}

pub(crate) fn query_with_timeout(
    endpoint: &Path,
    request: &[u8],
    timeout: Duration,
    response_limit: usize,
) -> Result<Vec<u8>> {
    let mut stream =
        transport::connect(endpoint, timeout).or_raise(|| message("connecting to the filesystem monitor"))?;
    protocol::write_message(&mut stream, request).or_raise(|| message("sending an IPC query"))?;
    protocol::read_message(&mut stream, response_limit)
        .or_raise(|| message("reading the filesystem monitor response"))?
        .ok_or_raise(|| message("filesystem monitor closed without a response"))
}

/// Probe the absolute `endpoint` with Tokio I/O, without starting a daemon. The connection has a five-second deadline.
/// Busy Windows pipe instances are retried within that deadline.
#[cfg(feature = "async-tokio")]
pub async fn is_running_async(endpoint: &Path) -> Result<bool> {
    let connect = tokio::time::timeout(std::time::Duration::from_secs(5), connect_async(endpoint))
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "filesystem monitor connection timed out"))
        .or_error()?;
    match connect {
        Ok(_) => Ok(true),
        Err(error) if matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused) => Ok(false),
        Err(error) => Err(error).or_raise(|| message("probing the filesystem monitor endpoint")),
    }
}

/// Send `request` to the absolute `endpoint` using Tokio. Like [`query()`], one five-second I/O deadline
/// bounds connecting and the entire exchange.
/// Busy Windows pipe instances are retried within that deadline.
/// Dropping the future closes its connection; a sent control request may still execute on the server.
#[cfg(feature = "async-tokio")]
pub async fn query_async(endpoint: &Path, request: Request<'_>) -> Result<Vec<u8>> {
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        let mut stream = connect_async(endpoint)
            .await
            .or_raise(|| message("connecting to the filesystem monitor"))?;
        let request = match request {
            Request::Quit => b"quit".as_slice(),
            Request::Flush => b"flush".as_slice(),
            Request::Message(message) => message,
        };
        crate::asynchronous::exchange(&mut stream, request, 32 * 1024 * 1024, None)
            .await
            .or_raise(|| message("querying the filesystem monitor"))
    })
    .await
    .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "filesystem monitor exchange timed out"))
    .or_error()?
}

#[cfg(feature = "async-tokio")]
async fn connect_async(endpoint: &Path) -> io::Result<crate::asynchronous::Stream> {
    loop {
        match crate::asynchronous::connect(endpoint).await {
            // ERROR_PIPE_BUSY: another client holds the server's single pipe instance.
            Err(error) if cfg!(windows) && error.raw_os_error() == Some(231) => {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            result => return result,
        }
    }
}
