use std::{
    io::{self, Read, Write},
    path::Path,
    process::Stdio,
    time::Duration,
};

use bstr::BStr;
use gix_error::{ErrorExt, Result, ResultExt, bail, message, unsupported};

/// Limits for native filesystem monitor connections and responses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Options {
    /// Retries after startup, and retries while a Windows named pipe is busy. Defaults to 100.
    pub connect_retries: usize,
    /// Delay between connection retries. Defaults to 50 milliseconds.
    pub connect_retry_delay: Duration,
    /// I/O deadline for each connection attempt and, separately, the complete request/response exchange.
    /// Applies to blocking and async clients on Unix and Windows. Defaults to 30 seconds;
    /// `None` disables the deadline and zero expires immediately. Startup and retry delays are excluded.
    pub socket_timeout: Option<Duration>,
    /// Maximum combined response payload in bytes. Zero accepts only empty payloads. Defaults to 64 MiB.
    pub max_response_size: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            connect_retries: 100,
            connect_retry_delay: Duration::from_millis(50),
            socket_timeout: Some(Duration::from_secs(30)),
            max_response_size: 64 * 1024 * 1024,
        }
    }
}

/// Query a Git-compatible filesystem monitor at the absolute `socket_path` with an opaque `token`.
///
/// If the endpoint is missing or refuses connections, invoke `start` once. Returning `Ok(Ok(()))`
/// indicates custom startup; `Ok(Err(context))` requests Git's default startup on macOS and Windows,
/// which is unsupported elsewhere. The context must provide absolute repository and worktree paths.
/// An outer callback error is returned without falling back to Git.
/// Custom startup must keep the server alive through the query.
/// Windows resolves the endpoint's parent directory before deriving Git's named-pipe name.
/// `options` bound connection retries, I/O, and response payloads. `socket_timeout` bounds each
/// connection attempt and, separately, the entire exchange on Unix and Windows. Startup and retry
/// delays are not included. No async runtime is required.
pub fn query(
    socket_path: &Path,
    token: &BStr,
    start: impl FnOnce() -> Result<std::result::Result<(), gix_command::Context>>,
    options: Options,
) -> Result<Vec<u8>> {
    query_inner(socket_path, token, Some(start), options)
}

/// Query an already-running filesystem monitor at the absolute `socket_path` with an opaque `token`.
/// The connection and exchange use the same `options` as [`query()`].
/// Missing endpoints and refused connections return an error and leave startup to the caller.
pub fn query_running(socket_path: &Path, token: &BStr, options: Options) -> Result<Vec<u8>> {
    query_inner(
        socket_path,
        token,
        None::<fn() -> Result<std::result::Result<(), gix_command::Context>>>,
        options,
    )
}

/// Query a running Windows daemon after checking the ownership of the connected pipe.
///
/// Return `None` if the pipe is absent, busy, or has a different owner.
/// This discovery request makes a single connection attempt, never starts a daemon, and resolves
/// `options` only after verifying the pipe. The exchange honors the timeout and response limit.
#[cfg(windows)]
pub fn query_running_owned(
    socket_path: &Path,
    token: &BStr,
    options: impl FnOnce() -> Result<Options>,
) -> Result<Option<Vec<u8>>> {
    use windows_sys::Win32::Foundation::ERROR_PIPE_BUSY;

    let _span = gix_trace::coarse!("gix_fsmonitor::client::daemon::query_running_owned", protocol = 2);
    let pipe = crate::normalize_endpoint(socket_path)
        .and_then(|path| crate::pipe::name(&path))
        .or_raise(|| message("Could not resolve the filesystem monitor pipe"))?;
    let mut stream = match crate::named_pipe::Stream::connect(&pipe, None) {
        Ok(stream) => stream,
        Err(err)
            if matches!(err.kind(), io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused)
                || err.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) =>
        {
            return Ok(None);
        }
        Err(err) => return Err(err.and_raise(message("Could not connect to the filesystem monitor"))),
    };
    if !stream
        .is_owned_by_current_user(socket_path)
        .or_raise(|| message("Could not verify the filesystem monitor pipe owner"))?
    {
        return Ok(None);
    }
    let options = options()?;
    stream
        .set_timeout(options.socket_timeout)
        .or_raise(|| message("Could not configure the filesystem monitor exchange deadline"))?;
    exchange(&mut stream, token, options.max_response_size)
        .map(Some)
        .or_raise(|| message("Could not query the filesystem monitor"))
}

fn query_inner(
    socket_path: &Path,
    token: &BStr,
    start: Option<impl FnOnce() -> Result<std::result::Result<(), gix_command::Context>>>,
    options: Options,
) -> Result<Vec<u8>> {
    let _span = gix_trace::coarse!("gix_fsmonitor::client::daemon::query", protocol = 2);
    crate::require_absolute(socket_path).or_error()?;
    let mut stream = match (connect(socket_path, &options), start) {
        (Ok(stream), _) => stream,
        (Err(err), Some(start)) if matches!(err.kind(), io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused) => {
            gix_trace::debug!(error_kind = ?err.kind(), "filesystem monitor daemon is not listening");
            gix_trace::debug!("invoking filesystem monitor daemon startup callback");
            if let Err(context) = start()
                .inspect_err(|_err| {
                    gix_trace::debug!(error = %_err, "filesystem monitor daemon startup callback failed");
                })
                .or_raise(|| message("Could not start the filesystem monitor"))?
            {
                if !cfg!(any(target_os = "macos", windows)) {
                    gix_trace::debug!("filesystem monitor daemon cannot be started on this platform");
                    return Err(err.and_raise(unsupported(
                        "Git's filesystem monitor daemon is unavailable on this platform",
                    )));
                }

                let Some(workdir) = context.worktree_dir.clone() else {
                    bail!(message("Cannot start a filesystem monitor without a worktree"));
                };
                validate_startup_paths(&workdir, &context)?;
                let mut command = std::process::Command::try_from(
                    gix_command::prepare("git")
                        .args(["fsmonitor--daemon", "start"])
                        .with_context(context)
                        .stdout(Stdio::null()),
                )?;
                gix_trace::debug!("starting filesystem monitor daemon");
                let status = command
                    .current_dir(workdir)
                    .status()
                    .inspect_err(|_err| {
                        gix_trace::debug!(error_kind = ?_err.kind(), "filesystem monitor daemon could not be launched");
                    })
                    .or_raise(|| message("Could not start Git's filesystem monitor"))?;
                if !status.success() {
                    gix_trace::debug!(exit_code = ?status.code(), "filesystem monitor daemon startup failed");
                    bail!(message("Git's filesystem monitor could not be started"));
                }
            }
            let mut result = connect(socket_path, &options);
            for _ in 0..options.connect_retries {
                if !result
                    .as_ref()
                    .is_err_and(|err| matches!(err.kind(), io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused))
                {
                    break;
                }
                std::thread::sleep(options.connect_retry_delay);
                result = connect(socket_path, &options);
            }
            result
                .inspect_err(|_err| {
                    gix_trace::debug!(error_kind = ?_err.kind(), "filesystem monitor daemon did not become available after startup");
                })
                .or_raise(|| message("Could not connect to the filesystem monitor after starting it"))?
        }
        (Err(err), _) => {
            gix_trace::debug!(error_kind = ?err.kind(), "filesystem monitor daemon connection failed");
            return Err(err).or_raise(|| message("Could not connect to the filesystem monitor"));
        }
    };
    #[cfg(any(unix, windows))]
    stream
        .set_timeout(options.socket_timeout)
        .or_raise(|| message("Could not configure the filesystem monitor exchange deadline"))?;
    let response = exchange(&mut stream, token, options.max_response_size)
        .inspect_err(|_err| {
            gix_trace::debug!(error_kind = ?_err.kind(), error = %_err, "filesystem monitor daemon exchange failed");
        })
        .or_raise(|| message("Could not query the filesystem monitor"))?;
    gix_trace::debug!(
        response_bytes = response.len(),
        "filesystem monitor daemon query finished"
    );
    Ok(response)
}

/// Query the daemon at absolute `socket_path` with `token` using Tokio I/O and timers.
///
/// Like [`query()`], missing endpoints invoke `start` once; returning a command context requests
/// Git startup on macOS or Windows. In `options`, `socket_timeout` bounds each connection
/// attempt and, separately, the entire exchange; startup and retry delays are excluded.
/// Dropping the future closes its connection; a started daemon is not stopped.
/// Requires a Tokio runtime with I/O, timers, and process support enabled.
#[cfg(feature = "async-tokio")]
pub async fn query_async(
    socket_path: &Path,
    token: &BStr,
    start: impl AsyncFnOnce() -> Result<std::result::Result<(), gix_command::Context>>,
    options: Options,
) -> Result<Vec<u8>> {
    async fn connect(path: &Path, options: &Options) -> io::Result<crate::asynchronous::Stream> {
        if options.socket_timeout == Some(Duration::ZERO) {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "filesystem monitor connection timed out",
            ));
        }
        for attempt in 0..=options.connect_retries {
            let result = match options.socket_timeout {
                Some(timeout) => tokio::time::timeout(timeout, crate::asynchronous::connect(path))
                    .await
                    .unwrap_or_else(|_| {
                        Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "filesystem monitor connection timed out",
                        ))
                    }),
                None => crate::asynchronous::connect(path).await,
            };
            if cfg!(windows)
                && result.as_ref().is_err_and(|err| err.raw_os_error() == Some(231))
                && attempt < options.connect_retries
            {
                tokio::time::sleep(options.connect_retry_delay).await;
            } else {
                return result;
            }
        }
        unreachable!("the last connection attempt returns")
    }
    let mut stream = match connect(socket_path, &options).await {
        Ok(stream) => stream,
        Err(error) if matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused) => {
            if let Err(context) = start()
                .await
                .or_raise(|| message("Could not start the filesystem monitor"))?
            {
                if !cfg!(any(target_os = "macos", windows)) {
                    return Err(error.and_raise(unsupported(
                        "Git's filesystem monitor daemon is unavailable on this platform",
                    )));
                }
                let Some(workdir) = context.worktree_dir.clone() else {
                    bail!(message("Cannot start a filesystem monitor without a worktree"));
                };
                validate_startup_paths(&workdir, &context)?;
                let command = std::process::Command::try_from(
                    gix_command::prepare("git")
                        .args(["fsmonitor--daemon", "start"])
                        .with_context(context)
                        .stdout(Stdio::null()),
                )?;
                let status = tokio::process::Command::from(command)
                    .current_dir(workdir)
                    .status()
                    .await
                    .or_raise(|| message("Could not start Git's filesystem monitor"))?;
                if !status.success() {
                    bail!(message("Git's filesystem monitor could not be started"));
                }
            }
            let mut result = connect(socket_path, &options).await;
            for _ in 0..options.connect_retries {
                if !result
                    .as_ref()
                    .is_err_and(|err| matches!(err.kind(), io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused))
                {
                    break;
                }
                tokio::time::sleep(options.connect_retry_delay).await;
                result = connect(socket_path, &options).await;
            }
            result.or_raise(|| message("Could not connect to the filesystem monitor after starting it"))?
        }
        Err(error) => return Err(error).or_raise(|| message("Could not connect to the filesystem monitor")),
    };
    crate::asynchronous::exchange(&mut stream, token, options.max_response_size, options.socket_timeout)
        .await
        .or_raise(|| message("Could not query the filesystem monitor"))
}

fn validate_startup_paths(workdir: &Path, context: &gix_command::Context) -> Result<()> {
    crate::require_absolute(workdir).or_error()?;
    if let Some(git_dir) = &context.git_dir {
        crate::require_absolute(git_dir).or_error()?;
    }
    Ok(())
}

#[cfg(unix)]
fn connect(path: &Path, options: &Options) -> io::Result<super::transport::Stream> {
    super::transport::Stream::connect(path, options.socket_timeout)
}

#[cfg(windows)]
fn connect(path: &Path, options: &Options) -> io::Result<crate::named_pipe::Stream> {
    let pipe = crate::pipe::name(&crate::normalize_endpoint(path)?)?;
    for attempt in 0..=options.connect_retries {
        match crate::named_pipe::Stream::connect(&pipe, options.socket_timeout) {
            Err(err) if err.raw_os_error() == Some(231) && attempt < options.connect_retries => {
                std::thread::sleep(options.connect_retry_delay);
            }
            result => return result,
        }
    }
    unreachable!("the final connection attempt returns its result")
}

#[cfg(not(any(unix, windows)))]
fn connect(_path: &Path, _options: &Options) -> io::Result<io::Cursor<Vec<u8>>> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Filesystem monitor IPC is unavailable",
    ))
}

fn exchange(stream: &mut (impl Read + Write + Unpin), token: &[u8], max_response_size: usize) -> io::Result<Vec<u8>> {
    crate::protocol::write_message(stream, token)?;
    crate::protocol::read_message(stream, max_response_size)?.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "filesystem monitor closed without a response",
        )
    })
}

#[cfg(test)]
mod tests {
    use std::io::{self, Cursor, Read, Write};

    use super::*;

    const MAX_PACKET_SIZE: usize = 65_520;

    struct Connection {
        input: Cursor<Vec<u8>>,
        written: Vec<u8>,
        read_error: Option<io::ErrorKind>,
    }

    impl Connection {
        fn new(input: &[u8]) -> Self {
            Self {
                input: Cursor::new(input.to_owned()),
                written: Vec::new(),
                read_error: None,
            }
        }
    }

    impl Read for Connection {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if let Some(kind) = self.read_error.take() {
                return Err(kind.into());
            }
            let len = buf.len().min(1);
            self.input.read(&mut buf[..len])
        }
    }

    impl Write for Connection {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.written.write(buf)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    #[cfg(unix)]
    fn configured_socket_deadlines_can_be_reset() -> gix_testtools::TestResult {
        let directory = gix_testtools::tempfile::tempdir_in("/tmp")?;
        let path = directory.path().join("socket");
        let _listener = std::os::unix::net::UnixListener::bind(&path)?;
        for timeout in [None, Some(Duration::from_secs(1))] {
            let options = Options {
                connect_retries: 0,
                connect_retry_delay: Duration::ZERO,
                socket_timeout: timeout,
                max_response_size: 0,
            };
            let mut stream = connect(&path, &options)?;
            stream.set_timeout(Some(Duration::ZERO))?;
            assert_eq!(
                stream
                    .read(&mut [0])
                    .expect_err("an expired deadline prevents reads")
                    .kind(),
                io::ErrorKind::TimedOut,
                "reads check the cumulative deadline"
            );
            assert_eq!(
                stream
                    .write(b"x")
                    .expect_err("an expired deadline prevents writes")
                    .kind(),
                io::ErrorKind::TimedOut,
                "writes share the same deadline"
            );
            stream.set_timeout(timeout)?;
            assert_eq!(stream.write(b"")?, 0, "a fresh or disabled deadline permits I/O again");
        }
        Ok(())
    }

    #[test]
    fn response_limits_count_payload_across_packets() -> gix_testtools::TestResult {
        let input = b"0009token0008\x00a\x00b0000";
        assert_eq!(
            exchange(&mut Connection::new(input), b"old-token", 9)?,
            b"token\x00a\x00b"
        );
        for limit in [0, 8] {
            assert_eq!(
                exchange(&mut Connection::new(input), b"old-token", limit)
                    .expect_err("the entire payload must fit the response limit")
                    .kind(),
                io::ErrorKind::InvalidData
            );
        }
        assert!(exchange(&mut Connection::new(b"0000"), b"", 0)?.is_empty());
        for input in [b"000d".as_slice(), b"0005x000d"] {
            let mut connection = Connection::new(input);
            assert_eq!(
                exchange(&mut connection, b"old-token", 8)
                    .expect_err("response limits must be checked before reading the payload")
                    .kind(),
                io::ErrorKind::InvalidData,
                "initial and cumulative limits reject payloads even before their data arrives"
            );
            assert_eq!(
                connection.input.position(),
                input.len() as u64,
                "an oversized packet is rejected after its header without reading its payload"
            );
        }
        Ok(())
    }

    #[test]
    fn fragmented_packets_preserve_binary_response() -> gix_testtools::TestResult {
        let mut connection = Connection::new(b"0009token0008\x00a\x00b0000");
        connection.read_error = Some(io::ErrorKind::Interrupted);
        assert_eq!(
            exchange(&mut connection, b"old-token", Options::default().max_response_size)?,
            b"token\x00a\x00b"
        );
        assert_eq!(
            connection.written, b"000dold-token0000",
            "the request has a flush packet, without appending NUL to the token"
        );
        assert_eq!(
            exchange(
                &mut Connection::new(b"0010ERR \x00path\xff\n\x000000"),
                b"old-token",
                Options::default().max_response_size
            )?,
            b"ERR \x00path\xff\n\x00",
            "Simple IPC payloads are raw bytes, not error lines, UTF-8, or newline-terminated text"
        );
        Ok(())
    }

    #[test]
    #[cfg(unix)]
    fn unix_stream_exchanges_a_single_query() -> gix_testtools::TestResult {
        let (mut client, mut server) = std::os::unix::net::UnixStream::pair()?;
        let thread = std::thread::spawn(move || -> io::Result<()> {
            let mut request = [0; 17];
            server.read_exact(&mut request)?;
            assert_eq!(&request, b"000dold-token0000");
            for byte in b"000atoken\x000006/\x000000" {
                server.write_all(&[*byte])?;
            }
            Ok(())
        });
        assert_eq!(
            exchange(&mut client, b"old-token", Options::default().max_response_size)?,
            b"token\x00/\x00"
        );
        thread.join().expect("the mock server must finish without panicking")?;
        Ok(())
    }

    #[test]
    #[cfg(windows)]
    fn windows_pipe_names_follow_git() -> gix_testtools::TestResult {
        use std::os::windows::ffi::{OsStrExt, OsStringExt};

        let mut path: Vec<_> = r"C:/".encode_utf16().collect();
        path.extend([0xd800, u16::from(b'/'), 0xdc00]);
        let mut expected: Vec<_> = r"\\.\pipe\C_\".encode_utf16().collect();
        expected.extend([0xd800, u16::from(b'\\'), 0xdc00]);
        assert_eq!(
            crate::pipe::name(Path::new(&std::ffi::OsString::from_wide(&path)))?
                .encode_wide()
                .collect::<Vec<_>>(),
            expected,
            "native pipe names preserve unpaired surrogates without appending NUL"
        );
        for path in [
            r"C:\work\.git\fsmonitor--daemon.ipc",
            r"C:/work/.git/fsmonitor--daemon.ipc",
            r"\\?\C:\work\.git\fsmonitor--daemon.ipc",
        ] {
            assert_eq!(
                crate::pipe::name(Path::new(path))?,
                std::ffi::OsStr::new(r"\\.\pipe\C_\work\.git\fsmonitor--daemon.ipc")
            );
        }
        assert_eq!(
            crate::pipe::name(Path::new(r"\\?\UNC\server\share\fsmonitor--daemon.ipc"))?,
            crate::pipe::name(Path::new(r"\\server\share\fsmonitor--daemon.ipc"))?,
            "verbatim paths name the same pipe as regular UNC paths"
        );
        assert_eq!(
            crate::pipe::name(Path::new("C:/pipe\0suffix"))
                .expect_err("native pipe names cannot contain NUL")
                .kind(),
            io::ErrorKind::InvalidInput
        );
        Ok(())
    }

    #[test]
    fn requests_and_responses_obey_packet_size_boundaries() -> gix_testtools::TestResult {
        let mut connection = Connection::new(b"0000");
        assert!(exchange(&mut connection, b"", Options::default().max_response_size)?.is_empty());
        assert_eq!(connection.written, b"0000", "empty requests contain only a flush");

        let token = vec![b'x'; MAX_PACKET_SIZE - 3];
        let mut response = b"fff0".to_vec();
        response.extend_from_slice(&token[..MAX_PACKET_SIZE - 4]);
        response.extend_from_slice(b"000500000");
        let mut connection = Connection::new(&response);
        let output = exchange(&mut connection, &token, Options::default().max_response_size)?;
        assert_eq!(&output[..MAX_PACKET_SIZE - 4], &token[..MAX_PACKET_SIZE - 4]);
        assert_eq!(output[MAX_PACKET_SIZE - 4], b'0');
        let mut expected = b"fff0".to_vec();
        expected.extend_from_slice(&token[..MAX_PACKET_SIZE - 4]);
        expected.extend_from_slice(b"0005x0000");
        assert_eq!(connection.written, expected, "oversized tokens span multiple packets");
        Ok(())
    }

    #[test]
    fn exchange_preserves_read_errors() {
        for kind in [
            io::ErrorKind::TimedOut,
            io::ErrorKind::WouldBlock,
            io::ErrorKind::ConnectionReset,
        ] {
            let mut connection = Connection::new(b"0000");
            connection.read_error = Some(kind);
            assert_eq!(
                exchange(&mut connection, b"token", 0)
                    .expect_err("timeouts and connection errors must propagate without retrying")
                    .kind(),
                kind,
                "only interrupted reads may be retried"
            );
        }
    }

    #[test]
    fn malformed_control_and_truncated_packets_fail() {
        for input in [b"0001", b"0002", b"0003", b"0004", b"fff1", b"ffff", b"zzzz", b"+005"] {
            assert_eq!(
                exchange(
                    &mut Connection::new(input),
                    b"token",
                    Options::default().max_response_size
                )
                .expect_err("invalid packet lengths and controls must fail")
                .kind(),
                io::ErrorKind::InvalidData,
                "invalid framing must cause the caller to use a full status scan"
            );
        }
        for input in [b"".as_slice(), b"00", b"0006x", b"0005x"] {
            assert_eq!(
                exchange(
                    &mut Connection::new(input),
                    b"token",
                    Options::default().max_response_size
                )
                .expect_err("a complete response requires all data and the final flush")
                .kind(),
                io::ErrorKind::UnexpectedEof
            );
        }
    }
}
