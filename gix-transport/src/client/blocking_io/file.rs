use gix_error::Result;
use std::{
    any::Any,
    borrow::Cow,
    ffi::OsString,
    hash::{BuildHasher, Hasher, RandomState},
    io::Write,
    process::{self, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use bstr::{BStr, BString, ByteSlice, io::BufReadExt};

use crate::{
    Protocol, Service,
    client::{
        self, MessageKind, WriteMode,
        blocking_io::{RequestWriter, SetServiceResponse, ssh},
        git::blocking_io::Connection,
    },
};

// from https://github.com/git/git/blob/20de7e7e4f4e9ae52e6cc7cfaa6469f186ddb0fa/environment.c#L115:L115
const ENV_VARS_TO_REMOVE: &[&str] = &[
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_CONFIG",
    "GIT_CONFIG_PARAMETERS",
    "GIT_OBJECT_DIRECTORY",
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_GRAFT_FILE",
    "GIT_INDEX_FILE",
    "GIT_NO_REPLACE_OBJECTS",
    "GIT_REPLACE_REF_BASE",
    "GIT_PREFIX",
    "GIT_INTERNAL_SUPER_PREFIX",
    "GIT_SHALLOW_FILE",
    "GIT_COMMON_DIR",
    "GIT_CONFIG_COUNT",
];

/// A utility to spawn a helper process to actually transmit data, possibly over `ssh`.
///
/// It can only be instantiated using the local [`connect()`] or [ssh connect][super::ssh::connect()].
pub struct SpawnProcessOnDemand {
    desired_version: Protocol,
    url: gix_url::Url,
    path: BString,
    ssh_cmd: Option<(OsString, ssh::ProgramKind)>,
    /// The environment variables to set in the invoked command.
    envs: Vec<(&'static str, String)>,
    ssh_disallow_shell: bool,
    connection: Option<Connection<Box<dyn std::io::Read + Send>, process::ChildStdin>>,
    child: Option<Arc<Mutex<process::Child>>>,
    trace: bool,
}

impl SpawnProcessOnDemand {
    pub(crate) fn new_ssh(
        url: gix_url::Url,
        program: impl Into<OsString>,
        path: BString,
        ssh_kind: ssh::ProgramKind,
        ssh_disallow_shell: bool,
        version: Protocol,
        trace: bool,
    ) -> SpawnProcessOnDemand {
        SpawnProcessOnDemand {
            url,
            path,
            ssh_cmd: Some((program.into(), ssh_kind)),
            envs: Default::default(),
            ssh_disallow_shell,
            child: None,
            connection: None,
            desired_version: version,
            trace,
        }
    }

    fn new_local(path: BString, version: Protocol, trace: bool) -> SpawnProcessOnDemand {
        SpawnProcessOnDemand {
            url: gix_url::Url::from_parts(gix_url::Scheme::File, None, None, None, None, path.clone(), true)
                .expect("valid url"),
            path,
            ssh_cmd: None,
            envs: if version != Protocol::V1 {
                vec![("GIT_PROTOCOL", format!("version={}", version as usize))]
            } else {
                Default::default()
            },
            ssh_disallow_shell: false,
            child: None,
            connection: None,
            desired_version: version,
            trace,
        }
    }

    fn prepare_command(
        &self,
        service: Service,
    ) -> std::result::Result<(gix_command::Prepare, Option<ssh::ProgramKind>, OsString), client::Error> {
        let (mut cmd, ssh_kind, cmd_name) = match &self.ssh_cmd {
            Some((command, kind)) => (
                kind.prepare_invocation(command, &self.url, self.desired_version, self.ssh_disallow_shell)
                    .map_err(client::Error::SshInvocation)?,
                Some(*kind),
                command.to_owned(),
            ),
            None => (
                gix_command::prepare(service.as_str()).stderr(Stdio::null()),
                None,
                OsString::from(service.as_str()),
            ),
        };
        if self.path.trim().first() == Some(&b'-') {
            return Err(client::Error::AmbiguousPath {
                path: self.path.clone(),
            });
        }
        let repo_path = if self.ssh_cmd.is_some() {
            // SSH forwards a shell command, including the path's quotes, to the remote host.
            let mut command = OsString::from(service.as_str());
            command.push(" ");
            command.push(&*gix_quote::single(self.path.as_ref()).to_os_str_lossy());
            command
        } else {
            self.path.to_os_str_lossy().into_owned()
        };
        cmd.args.push(repo_path);
        Ok((cmd, ssh_kind, cmd_name))
    }

    /// Prepare an invocation for when the program of `service`, e.g. `git-upload-pack`, isn't present in `PATH`,
    /// which can happen on Windows in particular, where `git` may be installed without its subcommands
    /// being directly available (#2313).
    ///
    /// Prefer the same program from git's own `--exec-path`, which is where `git` itself finds it, and
    /// otherwise let the `git` itself run it as subcommand.
    /// This is only used for local repositories - remote shells keep the standard invocation.
    fn prepare_fallback_command(&self, service: Service) -> (gix_command::Prepare, OsString) {
        let (mut cmd, cmd_name) = match gix_path::env::core_dir_program(service.as_str()) {
            Some(program) => {
                let cmd_name = program.clone().into_os_string();
                (gix_command::prepare(program).stderr(Stdio::null()), cmd_name)
            }
            None => {
                let subcommand = service.as_git_subcommand();
                let git = gix_path::env::exe_invocation();
                let cmd = gix_command::prepare(git).stderr(Stdio::null()).arg(subcommand);

                let mut cmd_name: OsString = git.into();
                cmd_name.push(" ");
                cmd_name.push(subcommand);
                (cmd, cmd_name)
            }
        };
        cmd.args.push(self.path.to_os_str_lossy().into_owned());
        (cmd, cmd_name)
    }
}

impl client::TransportWithoutIO for SpawnProcessOnDemand {
    fn set_credentials(
        &mut self,
        credentials: gix_sec::identity::Credentials,
    ) -> std::result::Result<(), client::Error> {
        if self.url.scheme == gix_url::Scheme::Ssh
            && let gix_sec::identity::Credentials::UsernamePassword { username, .. } = credentials
        {
            self.url.set_user((!username.is_empty()).then_some(username));
            Ok(())
        } else {
            Err(client::Error::AuthenticationUnsupported)
        }
    }

    fn to_url(&self) -> Cow<'_, BStr> {
        Cow::Owned(self.url.to_bstring())
    }

    fn connection_persists_across_multiple_requests(&self) -> bool {
        true
    }

    fn configure(&mut self, _config: &dyn Any) -> Result {
        Ok(())
    }
}

impl Drop for SpawnProcessOnDemand {
    fn drop(&mut self) {
        if let Some(child) = self.child.take() {
            let mut child = child.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            // The child process (e.g. `ssh`) may still be running at this point, so kill it before joining/waiting.
            // In the happy-path case, it should have already exited gracefully, but in error cases or if the user
            // interrupted the operation, it will likely still be running.
            child.kill().ok();
            child.wait().ok();
        }
    }
}

/// How long to wait for `ssh` to exit after its stdout ended.
///
/// `ssh` exits right away, so this only limits programs that close stdout and keep running.
const MAX_WAIT_FOR_EXIT: Duration = Duration::from_secs(1);

/// How long to wait for the thread that reads stderr to see all that `ssh` wrote.
///
/// This takes no time unless the machine is very busy, or the thread is stuck as it passes on a line to our own stderr
/// while that is locked, or is a pipe that nobody reads.
const MAX_WAIT_FOR_STDERR: Duration = Duration::from_secs(5);

struct ReadStdoutFailOnError {
    /// Receives errors found in stderr, or `None` once the thread reading it encountered `end_of_stderr`.
    recv: std::sync::mpsc::Receiver<Option<std::io::Error>>,
    read: std::process::ChildStdout,
    /// Our own handle to the pipe that `child` uses as stderr, or `None` if `end_of_stderr` was already sent.
    stderr: Option<std::io::PipeWriter>,
    /// Written to `stderr` once stdout ended. Everything that `ssh` wrote precedes it.
    end_of_stderr: String,
    child: Arc<Mutex<process::Child>>,
}

impl std::io::Read for ReadStdoutFailOnError {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let res = self.read.read(buf);
        self.swap_err_if_present_in_stderr(buf.len(), res)
    }
}

impl ReadStdoutFailOnError {
    fn swap_err_if_present_in_stderr(&mut self, wanted: usize, res: std::io::Result<usize>) -> std::io::Result<usize> {
        match self.recv.try_recv().ok().flatten() {
            Some(err) => Err(err),
            None => match res {
                Ok(n) if n == wanted => Ok(n),
                Ok(0) => self.last_err_in_stderr().map_or(Ok(0), Err),
                Ok(n) => {
                    // TODO: fix this
                    // When parsing refs this seems to happen legitimately
                    // (even though we read packet lines only and should always know exactly how much to read)
                    // Maybe this still happens in `read_exact()` as sometimes we just don't get enough bytes
                    // despite knowing how many.
                    // To prevent deadlock, we have to set a timeout which slows down legitimate parts of the protocol.
                    // This code was specifically written to make the `cargo` test-suite pass, and we can reduce
                    // the timeouts even more once there is a native ssh transport that is used by `cargo`, it will
                    // be able to handle these properly.
                    // Alternatively, one could implement something like `read2` to avoid blocking on stderr entirely.
                    self.recv
                        .recv_timeout(Duration::from_millis(5))
                        .ok()
                        .flatten()
                        .map_or(Ok(n), Err)
                }
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => Err(err),
                Err(err) => Err(self.last_err_in_stderr().unwrap_or(err)),
            },
        }
    }

    /// Return the error in what `ssh` wrote to stderr until it exited, to be called when stdout ended.
    ///
    /// It doesn't wait for stderr to be closed as processes that outlive `ssh` may keep it open, like the master
    /// process of a shared connection.
    fn last_err_in_stderr(&mut self) -> Option<std::io::Error> {
        let mut stderr = self.stderr.take()?;
        self.wait_for_exit();
        // The thread reads the pipe in order, so once it sees this line it has seen everything `ssh` wrote.
        let line = format!("{}\n", self.end_of_stderr);
        // Writing blocks while the pipe is full, which lasts for as long as the reading thread is stuck.
        // Without this thread, `stderr` is closed instead, which ends the wait as well unless others keep it open.
        std::thread::Builder::new()
            .name("signal end of ssh stderr".into())
            .stack_size(128 * 1024)
            .spawn(move || stderr.write_all(line.as_bytes()))
            .ok();
        self.recv.recv_timeout(MAX_WAIT_FOR_STDERR).ok().flatten()
    }

    /// Wait for the child as it may close stdout before it writes to stderr, but only for so long as it may not exit at all.
    fn wait_for_exit(&self) {
        let start = Instant::now();
        let mut pause = Duration::from_millis(1);
        loop {
            let status = self
                .child
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .try_wait();
            if !matches!(status, Ok(None)) || start.elapsed() >= MAX_WAIT_FOR_EXIT {
                break;
            }
            std::thread::sleep(pause);
            pause = (pause * 2).min(Duration::from_millis(20));
        }
    }
}

/// Watch `stderr_reader` for lines that `ssh_kind` knows as errors, and return them when reading `stdout`. Other lines
/// are passed on to our own stderr.
/// `stderr_writer` is another handle to what `child` uses as stderr, to tell when all it wrote was read once it exited.
fn supervise_stderr(
    ssh_kind: ssh::ProgramKind,
    stderr_reader: std::io::PipeReader,
    stderr_writer: std::io::PipeWriter,
    stdout: std::process::ChildStdout,
    child: Arc<Mutex<process::Child>>,
) -> ReadStdoutFailOnError {
    // While an error waits to be received, further ones are dropped, so the thread doesn't wait for a receiver and a
    // server that causes them without end doesn't fill the memory. `None` can be dropped too, as the error is enough.
    let (send, recv) = std::sync::mpsc::sync_channel(1);
    // Random, so the server can't send it to hide an error, and with null bytes to be unlike text.
    let end_of_stderr = format!("\0end of stderr {:016x}\0", RandomState::new().build_hasher().finish());
    let marker = end_of_stderr.clone();
    std::thread::Builder::new()
        .name("supervise ssh stderr".into())
        .stack_size(128 * 1024)
        .spawn(gix_trace::in_thread(move || -> std::io::Result<()> {
            let mut process_stderr = std::io::stderr();
            for line in std::io::BufReader::new(stderr_reader).byte_lines() {
                let mut line = line?;
                // A line without newline may precede the marker.
                let is_end = line.ends_with(marker.as_bytes());
                if is_end {
                    line.truncate(line.len() - marker.len());
                }
                if !(is_end && line.is_empty()) {
                    match ssh_kind.line_to_err(line.into()) {
                        Ok(err) => {
                            send.try_send(Some(err)).ok();
                        }
                        Err(line) => {
                            process_stderr.write_all(&line).ok();
                            writeln!(&process_stderr).ok();
                        }
                    }
                }
                if is_end {
                    send.try_send(None).ok();
                }
            }
            Ok(())
        }))
        .expect("named threads with small stack work on all platforms");
    ReadStdoutFailOnError {
        recv,
        read: stdout,
        stderr: Some(stderr_writer),
        end_of_stderr,
        child,
    }
}

impl client::blocking_io::Transport for SpawnProcessOnDemand {
    fn handshake<'a>(
        &mut self,
        service: Service,
        extra_parameters: &'a [(&'a str, Option<&'a str>)],
    ) -> std::result::Result<SetServiceResponse<'_>, client::Error> {
        let (mut cmd, ssh_kind, cmd_name) = self.prepare_command(service)?;
        let ssh = match ssh_kind {
            Some(ssh_kind) => {
                let (reader, writer) = std::io::pipe()?;
                cmd = cmd.stderr(writer.try_clone()?.into());
                Some((ssh_kind, reader, writer))
            }
            None => None,
        };
        let envs = std::mem::take(&mut self.envs);
        let into_std_command = |mut cmd: gix_command::Prepare, command: &std::ffi::OsStr| {
            cmd.stdin = Stdio::piped();
            cmd.stdout = Stdio::piped();

            let prepared = if ssh_kind.is_some() {
                cmd.into_command_with_git_quoting()
            } else {
                cmd.try_into()
            };
            let mut cmd = prepared.map_err(|err| client::Error::InvokeProgram {
                source: std::io::Error::new(std::io::ErrorKind::InvalidInput, err),
                command: command.to_owned(),
            })?;
            for env_to_remove in ENV_VARS_TO_REMOVE {
                cmd.env_remove(env_to_remove);
            }
            cmd.envs(envs.iter().map(|(k, v)| (k, v)));
            Ok::<_, client::Error>(cmd)
        };

        let mut cmd = into_std_command(cmd, &cmd_name)?;
        gix_trace::debug_command!(cmd, "gix_transport::SpawnProcessOnDemand");
        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(err) if ssh_kind.is_none() && err.kind() == std::io::ErrorKind::NotFound => {
                // The service program wasn't found in `PATH`, but as `git` itself can be found,
                // the service can still be run through it (#2313).
                let (cmd, cmd_name) = self.prepare_fallback_command(service);
                let mut cmd = into_std_command(cmd, &cmd_name)?;
                gix_trace::debug_command!(cmd, "gix_transport::SpawnProcessOnDemand (fallback)");
                cmd.spawn().map_err(|err| client::Error::InvokeProgram {
                    source: err,
                    command: cmd_name,
                })?
            }
            Err(err) => {
                return Err(client::Error::InvokeProgram {
                    source: err,
                    command: cmd_name,
                });
            }
        };
        let stdin = child.stdin.take().expect("stdin configured");
        let stdout = child.stdout.take().expect("stdout configured");
        let child = Arc::new(Mutex::new(child));
        let stdout: Box<dyn std::io::Read + Send> = match ssh {
            Some((ssh_kind, stderr_reader, stderr_writer)) => Box::new(supervise_stderr(
                ssh_kind,
                stderr_reader,
                stderr_writer,
                stdout,
                Arc::clone(&child),
            )),
            None => Box::new(stdout),
        };
        self.connection = Some(Connection::new_for_spawned_process(
            stdout,
            stdin,
            self.desired_version,
            self.path.clone(),
            self.trace,
        ));
        self.child = Some(child);
        self.connection
            .as_mut()
            .expect("connection to be there right after setting it")
            .handshake(service, extra_parameters)
    }

    fn request(
        &mut self,
        write_mode: WriteMode,
        on_into_read: MessageKind,
        trace: bool,
    ) -> std::result::Result<RequestWriter<'_>, client::Error> {
        self.connection
            .as_mut()
            .ok_or(client::Error::MissingHandshake)?
            .request(write_mode, on_into_read, trace)
    }
}

/// Connect to a locally readable repository at `path` using the given `desired_version`.
/// If `trace` is `true`, all packetlines received or sent will be passed to the facilities of the `gix-trace` crate.
///
/// This will spawn a `git` process locally.
pub fn connect(
    path: impl Into<BString>,
    desired_version: Protocol,
    trace: bool,
) -> std::result::Result<SpawnProcessOnDemand, std::convert::Infallible> {
    Ok(SpawnProcessOnDemand::new_local(path.into(), desired_version, trace))
}

#[cfg(test)]
mod tests {
    mod local {
        use crate::{Protocol, Service, client::blocking_io::file::SpawnProcessOnDemand};

        #[test]
        fn fallback_command_prefers_the_core_dir_program_and_can_always_run_git_itself() {
            let transport = SpawnProcessOnDemand::new_local("/repo/path".into(), Protocol::V2, false);
            let (cmd, name) = transport.prepare_fallback_command(Service::UploadPack);

            assert!(!cmd.use_shell, "a shell is never used to run the local service program");
            assert_eq!(
                cmd.args.last().map(std::path::Path::new),
                Some(std::path::Path::new("/repo/path")),
                "the repository path is the final argument"
            );
            match gix_path::env::core_dir_program(Service::UploadPack.as_str()) {
                Some(program) => {
                    assert_eq!(
                        std::path::Path::new(&cmd.command),
                        program,
                        "the program shipped with Git in its `--exec-path` is used directly"
                    );
                    assert!(
                        std::path::Path::new(&cmd.command).is_absolute(),
                        "which also means it's an absolute path"
                    );
                    assert_eq!(cmd.args.len(), 1, "there is no sub-command, just the repo path");
                    assert_eq!(name, program.into_os_string());
                }
                None => {
                    assert_eq!(
                        std::path::Path::new(&cmd.command),
                        gix_path::env::exe_invocation(),
                        "without it, `git` itself runs the service as subcommand"
                    );
                    assert_eq!(
                        cmd.args.first().and_then(|arg| arg.to_str()),
                        Some("upload-pack"),
                        "the sub-command is passed as separate argument, without the 'git-' prefix"
                    );
                    assert_eq!(cmd.args.len(), 2, "sub-command and repo path");
                }
            }
        }
    }

    mod ssh {
        mod connect {
            use crate::{Protocol, client::blocking_io::ssh};

            #[test]
            fn path() {
                for (url, expected) in [
                    ("ssh://host.xy/~/repo", "~/repo"),
                    ("ssh://host.xy/~username/repo", "~username/repo"),
                    ("user@host.xy:/username/repo", "/username/repo"),
                    ("user@host.xy:username/repo", "username/repo"),
                    ("user@host.xy:../username/repo", "../username/repo"),
                    ("user@host.xy:~/repo", "~/repo"),
                ] {
                    let url = gix_url::parse(url).expect("valid url");
                    let cmd = ssh::connect(url, Protocol::V1, Default::default(), false).expect("parse success");
                    assert_eq!(cmd.path, expected, "the path will be substituted by the remote shell");
                }
            }

            #[test]
            fn upload_pack_invocation_preserves_scp_like_path_distinction() -> gix_testtools::TestResult {
                for (url, expected) in [
                    (
                        "git@forge.com:/path/repo",
                        &["ssh", "git@forge.com", "git-upload-pack '/path/repo'"][..],
                    ),
                    (
                        "git@forge.com:path/repo",
                        &["ssh", "git@forge.com", "git-upload-pack 'path/repo'"][..],
                    ),
                    (
                        "ssh://git@forge.com/path/repo",
                        &["ssh", "git@forge.com", "git-upload-pack '/path/repo'"][..],
                    ),
                ] {
                    let url = gix_url::parse(url)?;
                    let cmd = ssh::connect(url, Protocol::V1, Default::default(), false)?;
                    assert_eq!(
                        command_and_args(cmd.prepare_command(crate::Service::UploadPack)?.0),
                        expected,
                        "the remote shell command must match Git's parsed repository path"
                    );
                }
                Ok(())
            }

            #[test]
            fn remote_command_preserves_shell_quoting_in_one_argument() -> gix_testtools::TestResult {
                if gix_testtools::run_in_isolated_process()? {
                    return Ok(());
                }
                let root = gix_testtools::tempfile::tempdir()?;
                let _cwd = gix_testtools::set_current_dir(root.path())?;
                for kind in [
                    ssh::ProgramKind::Ssh,
                    ssh::ProgramKind::Plink,
                    ssh::ProgramKind::Putty,
                    ssh::ProgramKind::TortoisePlink,
                    ssh::ProgramKind::Simple,
                ] {
                    for service in [crate::Service::UploadPack, crate::Service::ReceivePack] {
                        let transport = ssh::connect(
                            "user@host:team/repo.git;echo harmless'!".try_into()?,
                            Protocol::V1,
                            ssh::connect::Options {
                                command: Some(r#"printf '<%s>\n' "$@""#.into()),
                                kind: Some(kind),
                                ..Default::default()
                            },
                            false,
                        )?;
                        let cmd = transport.prepare_command(service)?.0;
                        let remote_command = format!(r"{} 'team/repo.git;echo harmless'\'''\!''", service.as_str());
                        assert_eq!(
                            cmd.args.last().and_then(|arg| arg.to_str()),
                            Some(remote_command.as_str()),
                            "each SSH variant receives the entire quoted remote command in one argument"
                        );
                        let output = cmd.into_command_with_git_quoting()?.output()?;
                        assert!(output.status.success(), "the argument recorder completes successfully");
                        let expected = format!("<user@host>\n<{remote_command}>\n");
                        assert!(
                            output.stdout.ends_with(expected.as_bytes()),
                            "the local shell and runtime preserve the destination and remote shell quotes"
                        );
                    }
                }
                Ok(())
            }

            #[test]
            fn ambiguous_host_disallowed() {
                let mut matched_error_diagnostics = Vec::new();
                for url in [
                    "ssh://-oProxyCommand=open$IFS-aCalculator/foo",
                    "user@-oProxyCommand=open$IFS-aCalculator:username/repo",
                ] {
                    let url = gix_url::parse(url).expect("valid url");
                    let options = ssh::connect::Options {
                        command: Some("unrecognized".into()),
                        disallow_shell: false,
                        kind: None,
                    };
                    let failure = ssh::connect(url, Protocol::V1, options, false)
                        .err()
                        .expect("the operation must fail");
                    matched_error_diagnostics.push(gix_testtools::redact_debug_snapshot(&failure, &[]));
                    assert!(
                        matches!(failure, ssh::Error::AmbiguousHostName { host } if host == "-oProxyCommand=open$IFS-aCalculator"),
                        "ambiguous host disallowed"
                    );
                }
                insta::assert_debug_snapshot!(matched_error_diagnostics, "ambiguous host disallowed", @r#"
                [
                    AmbiguousHostName {
                        host: "-oProxyCommand=open$IFS-aCalculator",
                    },
                    AmbiguousHostName {
                        host: "-oProxyCommand=open$IFS-aCalculator",
                    },
                ]
                "#);
            }

            fn command_and_args(cmd: gix_command::Prepare) -> Vec<String> {
                std::iter::once(cmd.command.as_os_str())
                    .chain(cmd.args.iter().map(std::ffi::OsString::as_os_str))
                    .map(|arg| arg.to_string_lossy().into_owned())
                    .collect()
            }
        }
    }
}
