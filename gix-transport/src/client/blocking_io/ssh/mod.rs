use std::{
    ffi::OsStr,
    process::{Command, Stdio},
};

use gix_url::{ArgumentSafety::*, Url};

use crate::{Protocol, client::blocking_io::file::SpawnProcessOnDemand};

/// The error used in [`connect()`].
#[expect(missing_docs)]
pub enum Error {
    UnsupportedScheme(gix_url::Url),
    AmbiguousHostName { host: String },
    PrepareCommand(gix_error::Error),
}

impl std::fmt::Debug for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::UnsupportedScheme(url) => f.debug_tuple("UnsupportedScheme").field(&url.scheme).finish(),
            Error::AmbiguousHostName { host } => f.debug_struct("AmbiguousHostName").field("host", host).finish(),
            Error::PrepareCommand(err) => f.debug_tuple("PrepareCommand").field(err).finish(),
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::UnsupportedScheme(url) => write!(f, "The scheme {} is not usable for an ssh connection", url.scheme),
            Error::AmbiguousHostName { host } => {
                write!(f, "Host name '{host}' could be mistaken for a command-line argument")
            }
            Error::PrepareCommand(_) => f.write_str("Could not prepare the ssh command"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::AmbiguousHostName { .. } => Some(const { &gix_error::ClassificationMarker::VALIDATION }),
            Error::UnsupportedScheme(_) => Some(const { &gix_error::ClassificationMarker::UNSUPPORTED }),
            Error::PrepareCommand(err) => Some(err),
        }
    }
}

/// The kind of SSH programs we have built-in support for.
///
/// Various different programs exists with different capabilities, and we have a few built in.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub enum ProgramKind {
    /// The standard linux ssh program
    Ssh,
    /// The `(plink|putty).exe` binaries, typically only on windows.
    Plink,
    /// The `putty.exe` binary, typically only on windows.
    Putty,
    /// The `tortoiseplink.exe` binary, only on windows.
    TortoisePlink,
    /// A minimal ssh client that supports on options.
    Simple,
}

mod program_kind;

///
pub mod invocation {
    use std::ffi::OsString;

    /// The error returned when producing ssh invocation arguments based on a selected invocation kind.
    #[derive(Debug)]
    #[expect(missing_docs)]
    pub enum Error {
        AmbiguousUserName {
            user: String,
        },
        AmbiguousHostName {
            host: String,
        },
        Unsupported {
            /// The simple command that should have been invoked.
            command: OsString,
            /// The function that was unsupported
            function: &'static str,
        },
    }

    impl std::fmt::Display for Error {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            match self {
                Error::AmbiguousUserName { user } => {
                    write!(f, "Username '{user}' could be mistaken for a command-line argument")
                }
                Error::AmbiguousHostName { host } => {
                    write!(f, "Host name '{host}' could be mistaken for a command-line argument")
                }
                Error::Unsupported { function, .. } => {
                    write!(f, "The 'Simple' ssh variant doesn't support {function}")
                }
            }
        }
    }

    impl std::error::Error for Error {
        fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
            match self {
                Error::AmbiguousUserName { .. } | Error::AmbiguousHostName { .. } => {
                    Some(const { &gix_error::ClassificationMarker::VALIDATION })
                }
                Error::Unsupported { .. } => Some(const { &gix_error::ClassificationMarker::UNSUPPORTED }),
            }
        }
    }
}

///
pub mod connect {
    use std::ffi::{OsStr, OsString};

    use crate::client::blocking_io::ssh::ProgramKind;

    /// The options for use when [connecting][super::connect()] via the `ssh` protocol.
    #[derive(Debug, Clone, Default)]
    pub struct Options {
        /// The program or script to use.
        /// If unset, it defaults to `ssh` or `ssh.exe`, or the program implied by `kind` if that one is set.
        pub command: Option<OsString>,
        /// If `true`, a shell must not be used to execute `command`.
        /// This defaults to `false`, and a shell can then be used if `command` seems to require it, but won't be
        /// used unnecessarily.
        pub disallow_shell: bool,
        /// The ssh variant further identifying `program`. This determines which arguments will be used
        /// when invoking the program.
        /// If unset, the `program` basename determines the variant, or an invocation of the `command` itself.
        pub kind: Option<ProgramKind>,
    }

    impl Options {
        /// Return the configured ssh command, defaulting to `ssh` if neither the `command` nor the `kind` fields are set.
        pub fn ssh_command(&self) -> &OsStr {
            self.command
                .as_deref()
                .or_else(|| self.kind.and_then(|kind| kind.exe()))
                .unwrap_or_else(|| OsStr::new("ssh"))
        }
    }
}

/// Connect to `host` using the ssh program to obtain data from the repository at `path` on the remote.
///
/// The optional `user` identifies the user's account to which to connect, while `port` allows to specify non-standard
/// ssh ports.
///
/// The `desired_version` is the preferred protocol version when establishing the connection, but note that it can be
/// downgraded by servers not supporting it.
/// If `trace` is `true`, all packetlines received or sent will be passed to the facilities of the `gix-trace` crate.
#[expect(
    clippy::result_large_err,
    reason = "will be removed once `gix-error` is used consistently"
)]
pub fn connect(
    url: Url,
    desired_version: Protocol,
    options: connect::Options,
    trace: bool,
) -> Result<SpawnProcessOnDemand, Error> {
    connect_with_environment(url, desired_version, options, trace, &[])
}

/// Connect like [`connect()`], passing `environment` to SSH feature detection and transport commands.
///
/// Values affect only child processes. Internally required protocol and locale settings take
/// precedence, and repository-local environment variables are removed before transport startup.
#[expect(
    clippy::result_large_err,
    reason = "will be removed once gix-error is used consistently"
)]
pub fn connect_with_environment(
    url: Url,
    desired_version: Protocol,
    options: connect::Options,
    trace: bool,
    environment: &[(std::ffi::OsString, std::ffi::OsString)],
) -> Result<SpawnProcessOnDemand, Error> {
    connect_with_environment_and_working_dir(url, desired_version, options, trace, environment, None)
}

#[expect(
    clippy::result_large_err,
    reason = "will be removed once gix-error is used consistently"
)]
pub(crate) fn connect_with_environment_and_working_dir(
    url: Url,
    desired_version: Protocol,
    options: connect::Options,
    trace: bool,
    environment: &[(std::ffi::OsString, std::ffi::OsString)],
    working_dir: Option<&std::path::Path>,
) -> Result<SpawnProcessOnDemand, Error> {
    if url.scheme != gix_url::Scheme::Ssh || url.host().is_none() {
        return Err(Error::UnsupportedScheme(url));
    }
    let ssh_cmd = options.ssh_command();
    let kind = determine_client_kind(
        options.kind,
        ssh_cmd,
        &url,
        options.disallow_shell,
        environment,
        working_dir,
    )?;
    let path = gix_url::expand_path::for_shell(url.path.clone());
    Ok(
        SpawnProcessOnDemand::new_ssh(url, ssh_cmd, path, kind, options.disallow_shell, desired_version, trace)
            .with_environment(environment)
            .with_working_dir(working_dir.map(std::path::Path::to_owned)),
    )
}

#[expect(
    clippy::result_large_err,
    reason = "will be removed once `gix-error` is used consistently"
)]
fn determine_client_kind(
    known_kind: Option<ProgramKind>,
    ssh_cmd: &OsStr,
    url: &Url,
    disallow_shell: bool,
    environment: &[(std::ffi::OsString, std::ffi::OsString)],
    working_dir: Option<&std::path::Path>,
) -> Result<ProgramKind, Error> {
    let mut kind = known_kind.unwrap_or_else(|| ProgramKind::from(ssh_cmd));
    if known_kind.is_none() && kind == ProgramKind::Simple {
        let mut cmd = build_client_feature_check_command(ssh_cmd, url, disallow_shell, environment, working_dir)?;
        gix_trace::debug!(program = ?cmd.get_program(), "invoking `ssh` for feature check");
        kind = if cmd.status().ok().is_some_and(|status| status.success()) {
            ProgramKind::Ssh
        } else {
            ProgramKind::Simple
        };
    }
    Ok(kind)
}

#[expect(
    clippy::result_large_err,
    reason = "will be removed once `gix-error` is used consistently"
)]
fn build_client_feature_check_command(
    ssh_cmd: &OsStr,
    url: &Url,
    disallow_shell: bool,
    environment: &[(std::ffi::OsString, std::ffi::OsString)],
    working_dir: Option<&std::path::Path>,
) -> Result<Command, Error> {
    let mut prepare = gix_command::prepare(ssh_cmd)
        .stderr(Stdio::null())
        .stdout(Stdio::null())
        .stdin(Stdio::null())
        .command_may_be_shell_script()
        .arg("-G")
        .arg(match url.host_as_argument() {
            Usable(host) => host,
            Dangerous(host) => Err(Error::AmbiguousHostName { host: host.into() })?,
            Absent => panic!("BUG: host should always be present in SSH URLs"),
        });
    if disallow_shell {
        prepare.use_shell = false;
    }
    prepare.env.extend_from_slice(environment);
    prepare.current_dir = working_dir.map(std::path::Path::to_owned);
    prepare.into_command_with_git_quoting().map_err(Error::PrepareCommand)
}

#[cfg(test)]
mod tests;
