//! Blocking control of foreground and detached filesystem monitor daemons from caller-resolved server contexts.
//!
//! This supports Git's hook v2 and native Simple IPC protocols. It is available with the `daemon` feature,
//! which also enables `server`.
//!
//! [`server::endpoint()`](crate::server::endpoint) selects a native IPC endpoint from caller-resolved repository paths.
//! [`execute()`](crate::daemon::execute) runs foreground serving, detached startup, and client commands from a server context.
//! Detached children run the current executable with the foreground argument prefix supplied by the
//! caller; they do not require the standalone `gix-fsmonitor` binary to be installed.

use std::{
    ffi::OsString,
    io::Write,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use bstr::BString;
use gix_error::{ErrorExt, Result, ResultExt, bail, message, validation};

use crate::server::{self, ipc};

mod launch;

/// Compatibility re-export of shared server endpoint selection.
pub use crate::server::{endpoint, endpoint_for_canonical_paths};

/// A foreground, detached-startup, or client command for a repository's filesystem monitor.
pub enum Command {
    /// Serve the worktree until interruption, idle shutdown, or endpoint/root loss.
    Run {
        /// Seconds without a client connection before shutdown; zero disables idle shutdown.
        idle_timeout: u64,
        /// Absolute path to an internal startup channel receiving the PID once native registration is complete.
        ready_file: Option<PathBuf>,
    },
    /// Start a detached child and wait for its native registration to complete.
    Start {
        /// The idle timeout passed to the child, in seconds; zero disables idle shutdown.
        idle_timeout: u64,
    },
    /// Request shutdown and wait for endpoint release.
    Stop,
    /// Succeed if a compatible daemon owns the endpoint.
    Status,
    /// Reset token history and write a fresh baseline response.
    Flush,
    /// Write the binary response for a token without starting a daemon.
    Query {
        /// The client's previous token; an empty or unknown token requests a full baseline.
        token: BString,
    },
    /// Write a hook response, starting a daemon if needed.
    Hook {
        /// The hook protocol version; only version 2 is supported.
        version: u8,
        /// The client's previous token.
        token: BString,
        /// The idle timeout passed to a new child, in seconds; zero disables idle shutdown.
        idle_timeout: u64,
    },
    /// Print the native endpoint followed by a newline.
    Path,
}

/// Configure remote-worktree permission and detached startup readiness.
#[derive(Debug, Clone, Copy)]
pub struct Options {
    /// Permit monitoring remote worktrees. Defaults to false, like `fsmonitor.allowRemote`.
    /// Applies to all daemon commands except endpoint lookup; filesystem-probe errors remain failures.
    pub allow_remote: bool,
    /// Maximum wait for a detached child's readiness notification. Defaults to 60 seconds.
    /// Zero checks readiness once without waiting, like `fsmonitor.startTimeout=0`.
    pub start_timeout: Duration,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            allow_remote: false,
            start_timeout: Duration::from_secs(60),
        }
    }
}

/// Execute `command`, writing only its requested output to `out`.
///
/// The caller resolves `context` and releases repository handles before serving or starting a child.
/// `reopen_git_dir` is the absolute Git-directory spelling to preserve when reopening in a child,
/// including symlink aliases used by conditional configuration. Poll `should_interrupt` during
/// foreground serving and startup so callers can supply their own cancellation or signal handling.
///
/// `child_arguments` is called at most once, only when detached startup is needed. It receives the
/// resolved context and must return arguments invoking the **current executable's** foreground
/// `run` command, including any repository/configuration options needed by that executable.
/// The shared launcher appends `--idle-timeout` and `--ready-file`; the foreground entrypoint must
/// accept both and pass them back through [`Command::Run`]. Repository redirection variables are
/// replaced with this repository's layout while other environment variables are inherited.
/// Resolved `allow_remote` and `start_timeout` options are appended through `GIT_CONFIG_COUNT`
/// entries; the foreground entrypoint must honor Git's configuration environment. Other in-memory
/// repository configuration overrides remain the caller's responsibility.
///
/// `options` control remote-worktree permission and startup readiness timing. Like Git's explicit
/// daemon commands, serving and client commands check the worktree filesystem; [`Command::Path`]
/// only reports the endpoint. Permission does not change endpoint placement or notification guarantees.
///
/// Startup waits for the child's PID readiness notification and kills and reaps an unsuccessful
/// child. An occupied endpoint is an error for explicit startup; hook autostart can query a daemon
/// that wins a concurrent startup race.
pub fn execute(
    context: server::Context,
    reopen_git_dir: &Path,
    command: Command,
    options: Options,
    mut out: impl Write,
    mut should_interrupt: impl FnMut() -> bool,
    child_arguments: impl FnOnce(&server::Context) -> Result<Vec<OsString>>,
) -> Result<()> {
    if matches!(command, Command::Hook { version, .. } if version != 2) {
        bail!(validation("filesystem monitor hooks support only protocol version 2"));
    }

    context.validate_paths()?;
    crate::require_absolute(reopen_git_dir).or_error()?;
    if let Command::Run {
        ready_file: Some(path), ..
    } = &command
    {
        crate::require_absolute(path).or_error()?;
    }
    if !matches!(command, Command::Path) {
        context.check_worktree(options.allow_remote)?;
    }

    match command {
        Command::Run {
            idle_timeout,
            ready_file,
        } => serve(
            context,
            server::Options {
                allow_remote: options.allow_remote,
                idle_timeout: (idle_timeout != 0).then(|| Duration::from_secs(idle_timeout)),
                ..Default::default()
            },
            ready_file.as_deref(),
            should_interrupt,
            None,
        ),
        Command::Start { idle_timeout } => start(
            &context,
            reopen_git_dir,
            child_arguments,
            idle_timeout,
            options,
            &mut should_interrupt,
        ),
        Command::Status => {
            if !ipc::is_running(&context.endpoint)? {
                bail!("filesystem monitor is not running".conflict());
            }
            Ok(())
        }
        Command::Path => writeln!(out, "{}", context.endpoint.display()).or_error(),
        Command::Stop => {
            ipc::query(&context.endpoint, ipc::Request::Quit)?;
            let deadline = Instant::now() + Duration::from_secs(5);
            while ipc::is_running(&context.endpoint)? {
                if Instant::now() >= deadline {
                    bail!("filesystem monitor did not stop before the shutdown deadline".conflict());
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Ok(())
        }
        Command::Flush => out
            .write_all(&ipc::query(&context.endpoint, ipc::Request::Flush)?)
            .or_error(),
        Command::Query { token } => out.write_all(&query(&context.endpoint, &token)?).or_error(),
        Command::Hook {
            token, idle_timeout, ..
        } => {
            let response = match query(&context.endpoint, &token) {
                Ok(response) => response,
                Err(_) => {
                    let started = start(
                        &context,
                        reopen_git_dir,
                        child_arguments,
                        idle_timeout,
                        options,
                        &mut should_interrupt,
                    );
                    // A compatible daemon can win an autostart race; query that winner.
                    query(&context.endpoint, &token).map_err(|query_error| match started {
                        Ok(()) => query_error.and_raise(message("querying the filesystem monitor after startup")),
                        Err(start_error) => query_error
                            .and_raise(start_error)
                            .and_raise(message("starting and querying the filesystem monitor")),
                    })?
                }
            };
            out.write_all(&response).or_error()
        }
    }
}

/// Serve a worktree with application-selected server options until shutdown.
///
/// Write the PID to `ready_file` after native watches and IPC registration are ready,
/// as required by the detached launcher. If `refresh_status` is supplied, the daemon
/// accepts [status refresh requests][request_status_refresh] for this worktree.
/// Pending requests coalesce before the callback runs. The callback runs on the
/// calling thread and should schedule work and return promptly. The embedder
/// controls the lifetime of that work and deduplicates requests while it is running.
pub fn serve(
    context: server::Context,
    options: server::Options,
    ready_file: Option<&Path>,
    mut should_interrupt: impl FnMut() -> bool,
    mut refresh_status: Option<&mut dyn FnMut()>,
) -> Result<()> {
    let handle = server::spawn_with_status_refresh(context, options, refresh_status.is_some())?;
    if let Some(path) = ready_file {
        std::fs::write(path, format!("{}\n", std::process::id()))
            .or_raise(|| message("reporting filesystem monitor startup to the parent"))?;
    }
    while !handle.is_finished() {
        if should_interrupt() {
            return handle.shutdown();
        }
        if let Some(refresh_status) = refresh_status.as_deref_mut()
            && handle.take_status_refresh_request()
        {
            refresh_status();
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    handle.wait()
}

/// Ask a running embedded daemon to refresh its own repository status in the background.
///
/// `timeout` bounds connecting and receiving the acknowledgment together, including waiting for a busy Windows pipe.
/// Acknowledgment queues the work without waiting for it to finish. A daemon that
/// does not accept requests returns `false`; this never starts a daemon or changes its journal.
pub fn request_status_refresh(endpoint: &Path, timeout: Duration) -> Result<bool> {
    let response = ipc::query_with_timeout(endpoint, ipc::REFRESH_STATUS, timeout, 256)?;
    Ok(response == ipc::STATUS_REFRESH_QUEUED)
}

fn query(endpoint: &Path, token: &[u8]) -> Result<Vec<u8>> {
    ipc::query(endpoint, ipc::Request::Message(token))
}

fn start(
    context: &server::Context,
    reopen_git_dir: &Path,
    child_arguments: impl FnOnce(&server::Context) -> Result<Vec<OsString>>,
    idle_timeout: u64,
    options: Options,
    should_interrupt: &mut impl FnMut() -> bool,
) -> Result<()> {
    if ipc::is_running(&context.endpoint)? {
        bail!("a daemon already owns the native IPC endpoint".conflict());
    }
    let arguments = child_arguments(context)?;
    let notification = tempfile::Builder::new()
        .prefix("gix-fsmonitor-start-")
        .tempdir()
        .or_raise(|| message("creating a private filesystem monitor startup channel"))?;
    let ready_file = notification.path().join("ready");
    let mut child = launch::spawn(context, reopen_git_dir, &arguments, idle_timeout, &ready_file, options)?;
    let expected = format!("{}\n", child.id()).into_bytes();
    let result = wait_for_ready(
        options.start_timeout,
        || {
            if let Some(status) = child
                .try_wait()
                .or_raise(|| message("checking filesystem monitor startup"))?
            {
                bail!(message!("filesystem monitor exited during startup: {status}"));
            }
            match std::fs::read(&ready_file) {
                Ok(notification) => Ok(notification == expected),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
                Err(error) => Err(error).or_raise(|| message("reading filesystem monitor startup notification")),
            }
        },
        should_interrupt,
    );
    if result.is_err() {
        if let Err(error) = child.kill()
            && child
                .try_wait()
                .or_raise(|| message("checking the failed daemon child"))?
                .is_none()
        {
            return Err(error).or_raise(|| message("stopping the daemon after unsuccessful startup"));
        }
        child
            .wait()
            .or_raise(|| message("reaping the daemon after unsuccessful startup"))?;
    }
    result
}

fn wait_for_ready(
    timeout: Duration,
    mut is_ready: impl FnMut() -> Result<bool>,
    should_interrupt: &mut impl FnMut() -> bool,
) -> Result<()> {
    let started = Instant::now();
    loop {
        if is_ready()? {
            return Ok(());
        }
        if should_interrupt() {
            bail!("filesystem monitor startup interrupted".conflict());
        }
        if started.elapsed() >= timeout {
            bail!("filesystem monitor did not become ready before the startup deadline".conflict());
        }
        std::thread::sleep(Duration::from_millis(20).min(timeout.saturating_sub(started.elapsed())));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_start_timeout_checks_readiness_once() -> gix_error::TestResult {
        wait_for_ready(Duration::ZERO, || Ok(true), &mut || {
            panic!("readiness wins before cancellation")
        })?;
        let mut checks = 0;
        let error = wait_for_ready(
            Duration::ZERO,
            || {
                checks += 1;
                Ok(false)
            },
            &mut || false,
        )
        .expect_err("zero is a nonblocking check, not an unlimited timeout");
        assert_eq!(checks, 1, "zero checks readiness once without retrying");
        assert!(
            error.to_string().contains("startup deadline"),
            "timeout errors describe readiness: {error}"
        );
        Ok(())
    }

    #[test]
    fn startup_wait_observes_readiness_timeout_and_cancellation() -> gix_error::TestResult {
        let mut checks = 0;
        wait_for_ready(
            Duration::from_secs(2),
            || {
                checks += 1;
                Ok(checks == 2)
            },
            &mut || false,
        )?;
        assert_eq!(
            checks, 2,
            "positive timeouts allow readiness to arrive after an initial probe"
        );
        let error = wait_for_ready(Duration::from_millis(1), || Ok(false), &mut || false)
            .expect_err("a configured short timeout ends startup waiting");
        assert!(
            error.to_string().contains("startup deadline"),
            "the configured timeout is respected: {error}"
        );
        let error = wait_for_ready(Duration::from_secs(60), || Ok(false), &mut || true)
            .expect_err("cancellation does not wait for the configured timeout");
        assert!(
            error.to_string().contains("interrupted"),
            "startup preserves cancellation: {error}"
        );
        Ok(())
    }
}
