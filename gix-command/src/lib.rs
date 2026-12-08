//! Launch commands very similarly to `Command`, but with `git` specific capabilities and adjustments.
//!
//! ## Examples
//!
//! ```
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let output = gix_command::prepare("git")
//!     .arg("--version")
//!     .spawn()?
//!     .wait_with_output()?;
//!
//! assert!(output.status.success());
//! assert!(String::from_utf8(output.stdout)?.starts_with("git version "));
//! # Ok(()) }
//! ```
#![deny(missing_docs)]
#![forbid(unsafe_code)]

use std::{
    ffi::{OsStr, OsString},
    io::Read,
    path::{Path, PathBuf},
};

use bstr::{BString, ByteSlice};
use gix_error::Result;

///
pub mod parse;

mod prepare;
#[cfg(windows)]
mod windows;

///
pub mod shebang {
    use std::{ffi::OsString, path::PathBuf};

    use bstr::{BStr, ByteSlice};

    /// Parse `buf` to extract all shebang information.
    pub fn parse(buf: &BStr) -> Option<Data> {
        let mut line = buf.lines().next()?;
        line = line.strip_prefix(b"#!")?;

        let slash_idx = line.rfind_byteset(br"/\")?;
        let space_idx = line[slash_idx..]
            .find_byte(b' ')
            .map_or(line.len(), |space_idx| slash_idx + space_idx);
        let (interpreter, args) = line.split_at(space_idx);
        Some(Data {
            interpreter: gix_path::from_byte_slice(interpreter.trim()).ok()?.to_owned(),
            args: crate::parse::arguments(args.trim().as_bstr()).unwrap_or_default(),
        })
    }

    /// Shebang information as [parsed](parse()) from a buffer that should contain at least one line.
    #[derive(Debug, Clone, PartialEq, Eq, Ord, PartialOrd, Hash)]
    pub struct Data {
        /// The interpreter to run.
        pub interpreter: PathBuf,
        /// Arguments following the interpreter, split like [`crate::parse::command_line()`], or empty if malformed.
        pub args: Vec<OsString>,
    }
}

/// A structure to keep settings to use when invoking a command via [`spawn()`][Prepare::spawn()],
/// after creating it with [`prepare()`].
///
/// Convert it to [`std::process::Command`] with [`TryFrom::try_from()`] to finish preparation
/// without spawning. Preparation reports an error when argument quoting or namespace conversion
/// requires an encoding the selected parser or platform cannot represent.
/// On Windows, arguments to the bundled Git shell can use `CommandExt::raw_arg`, so
/// `Command::get_args()` can include command-line quoting rather than only the decoded contents.
pub struct Prepare {
    /// The command to invoke, either directly or with a shell depending on `use_shell`.
    pub command: OsString,
    /// Additional information to be passed to the spawned command.
    pub context: Option<Context>,
    /// The child process's working directory, resolved to an absolute path when preparation finishes.
    /// On Windows this also anchors relative executable paths, PATH entries, and shebang discovery.
    pub current_dir: Option<PathBuf>,
    /// The way standard input is configured.
    pub stdin: std::process::Stdio,
    /// The way standard output is configured.
    pub stdout: std::process::Stdio,
    /// The way standard error is configured.
    pub stderr: std::process::Stdio,
    /// The arguments to pass to the process being spawned.
    pub args: Vec<OsString>,
    /// Environment variables to set for the spawned process.
    pub env: Vec<(OsString, OsString)>,
    /// If `true`, we will use `shell_program` or `sh` to execute the `command`.
    pub use_shell: bool,
    /// If `true`, `command` is assumed to be a command or path to the program to execute, and it
    /// will be shell-quoted to assure it will be executed as is and without splitting across
    /// whitespace.
    pub quote_command: bool,
    /// The name or path to the shell program to use instead of `sh`.
    pub shell_program: Option<OsString>,
    /// If `true` (default `true` on Windows and `false` everywhere else) we will see if it's safe
    /// to manually invoke `command` after splitting its arguments as a shell would do.
    ///
    /// Note that outside of Windows, it's generally not advisable as this removes support for
    /// literal shell scripts with shell-builtins.
    ///
    /// This mimics the behaviour we see with `git` on Windows, which also won't invoke the shell
    /// there at all.
    ///
    /// Only effective if `use_shell` is `true` as well, as the shell will be used as a fallback if
    /// it's not possible to split arguments as the command-line contains 'scripting'.
    pub allow_manual_arg_splitting: bool,
}

/// Additional information that is relevant to spawned processes, which typically receive
/// a wealth of contextual information when spawned from `git`.
///
/// Repository paths must be absolute, resolved against the caller's captured working directory.
/// Consumers may change the child process's working directory, so relative paths are not reliable.
///
/// See [the git source code](https://github.com/git/git/blob/cfb8a6e9a93adbe81efca66e6110c9b4d2e57169/git.c#L191)
/// for details.
#[derive(Debug, Default, Clone)]
pub struct Context {
    /// The absolute path to the `.git` directory that contains the repository.
    ///
    /// If set, it will be used to set the `GIT_DIR` environment variable.
    pub git_dir: Option<PathBuf>,
    /// Set the `GIT_WORK_TREE` environment variable with the given absolute path.
    pub worktree_dir: Option<PathBuf>,
    /// If `true`, set `GIT_NO_REPLACE_OBJECTS` to `1`, which turns off object replacements, or `0` otherwise.
    /// If `None`, the variable won't be set.
    pub no_replace_objects: Option<bool>,
    /// Set the `GIT_NAMESPACE` variable with the given value, effectively namespacing all
    /// operations on references.
    pub ref_namespace: Option<BString>,
    /// If `true`, set `GIT_LITERAL_PATHSPECS` to `1`, which makes globs literal and prefixes as well, or `0` otherwise.
    /// If `None`, the variable won't be set.
    pub literal_pathspecs: Option<bool>,
    /// If `true`, set `GIT_GLOB_PATHSPECS` to `1`, which lets wildcards not match the `/` character, and equals the `:(glob)` prefix.
    /// If `false`, set `GIT_NOGLOB_PATHSPECS` to `1` which lets globs match only themselves.
    /// If `None`, the variable won't be set.
    pub glob_pathspecs: Option<bool>,
    /// If `true`, set `GIT_ICASE_PATHSPECS` to `1`, to let patterns match case-insensitively, or `0` otherwise.
    /// If `None`, the variable won't be set.
    pub icase_pathspecs: Option<bool>,
    /// If `true`, inherit `stderr` just like it's the default when spawning processes.
    /// If `false`, suppress all stderr output.
    /// If not `None`, this will override any value set with [`Prepare::stderr()`].
    pub stderr: Option<bool>,
}

#[cfg(windows)]
fn is_exe(executable: &Path) -> bool {
    executable.extension() == Some(std::ffi::OsStr::new("exe"))
}

/// Split a joined `PATH` value according to platform conventions, omitting empty entries.
///
/// Git's Windows lookup skips empty entries instead of treating them as the current directory. This also prevents an
/// explicitly empty `PATH` from finding a command there.
fn split_paths(joined_paths: &OsStr) -> impl Iterator<Item = PathBuf> + '_ {
    std::env::split_paths(joined_paths).filter(|path| !path.as_os_str().is_empty())
}

/// Return whether `command` is a single path component eligible for `PATH` lookup.
fn is_bare_command(command: &Path) -> bool {
    let mut components = command.components();
    matches!(components.next(), Some(std::path::Component::Normal(_)))
        && components.next().is_none()
        && command.as_os_str().as_encoded_bytes().find_byteset(br"/\").is_none()
}

/// Return `Some(path)` if appending `.exe` to `command` yields a path to a file, as in Rust's
/// Windows process launcher for explicit paths. For example, `bin/ssh` returns `Some(bin/ssh.exe)`
/// if `bin/ssh.exe` is a file, even if `bin/ssh` also exists.
///
/// Return `None` if there is no such file, if `command` already has an `.exe` extension (ignoring
/// ASCII case), or if it ends in a [Windows path separator](prepare::has_trailing_windows_separator).
fn win_exe_suffix_lookup(command: &Path) -> Option<PathBuf> {
    if prepare::has_trailing_windows_separator(command)
        || command
            .extension()
            .is_some_and(|ext| ext.as_encoded_bytes().eq_ignore_ascii_case(b"exe"))
    {
        return None;
    }
    let mut executable = command.as_os_str().to_owned();
    executable.push(".exe");
    let executable = PathBuf::from(executable);
    executable.is_file().then_some(executable)
}

/// Try to find `command` in `joined_paths` using [`split_paths()`].
/// Commands with an explicit extension are matched verbatim. Otherwise, `.exe` is preferred over an extensionless file.
/// Note that just like Git, no lookup is performed if a slash or backslash is in `command`.
fn win_path_lookup(
    command: &Path,
    joined_paths: &std::ffi::OsStr,
    current_dir: Option<&Path>,
) -> Result<Option<PathBuf>> {
    fn lookup(root: &Path, command: &Path, has_extension: bool) -> Option<PathBuf> {
        let path = root.join(command);
        if has_extension {
            return path.is_file().then_some(path);
        }

        if let Some(executable) = win_exe_suffix_lookup(&path) {
            return Some(executable);
        }
        path.is_file().then_some(path)
    }
    if !is_bare_command(command) {
        return Ok(None);
    }
    let has_extension = command.extension().is_some();

    for root in split_paths(joined_paths) {
        let root = anchor_path(&root, current_dir)?;
        if let Some(executable) = lookup(&root, command, has_extension) {
            return Ok(Some(executable));
        }
    }
    Ok(None)
}

/// Anchor a path to the child's absolute working directory without resolving symlinks.
fn anchor_path(path: &Path, current_dir: Option<&Path>) -> Result<PathBuf> {
    let Some(current_dir) = current_dir else {
        return Ok(path.to_owned());
    };
    #[cfg(windows)]
    {
        use std::path::{Component::Prefix, Prefix as PathPrefix};

        use gix_error::{ResultExt, message};

        let mut components = path.components();
        if let Some(Prefix(prefix)) = components.next()
            && let PathPrefix::Disk(drive) = prefix.kind()
            && !path.has_root()
        {
            let same_drive = matches!(current_dir.components().next(), Some(Prefix(base))
                if matches!(base.kind(), PathPrefix::Disk(base_drive) | PathPrefix::VerbatimDisk(base_drive)
                    if drive.eq_ignore_ascii_case(&base_drive)));
            if !same_drive {
                return std::path::absolute(path)
                    .or_raise(|| message("Could not resolve a command path on another drive"));
            }
            let mut anchored = current_dir.join(components.as_path());
            if path
                .as_os_str()
                .as_encoded_bytes()
                .last()
                .is_some_and(|b| matches!(b, b'/' | b'\\'))
            {
                anchored.push("");
            }
            return Ok(anchored);
        }
    }
    Ok(current_dir.join(path))
}

/// Parse the shebang (`#!<path>`) from the first line of `executable`, and return the shebang
/// data when available.
pub fn extract_interpreter(executable: &Path) -> Option<shebang::Data> {
    #[cfg(windows)]
    if is_exe(executable) {
        return None;
    }
    let mut buf = [0; 100]; // Note: just like Git
    let mut file = std::fs::File::open(executable).ok()?;
    let n = file.read(&mut buf).ok()?;
    shebang::parse(buf[..n].as_bstr())
}

/// Prepare `cmd` for [spawning][std::process::Command::spawn()] by configuring it with various builder methods.
///
/// Note that the default IO is configured for typical API usage, that is
///
/// - `stdin` is null to prevent blocking unexpectedly on consumption of stdin
/// - `stdout` is captured for consumption by the caller
/// - `stderr` is inherited to allow the command to provide context to the user
///
/// On Windows, terminal Windows will be suppressed automatically.
/// Explicit program paths also prefer an existing `.exe` sibling, matching Rust's process launcher.
/// The bundled Git shell receives MSYS2 quoting. For external Git transports use
/// [`Prepare::into_command_with_git_quoting()`] to enable Git's additional Windows quoting.
///
/// ### Warning
///
/// When using this method, be sure that the invoked program doesn't rely on the current working dir and/or
/// environment variables to know its context. If so, call instead [`Prepare::with_context()`] to provide
/// additional information.
pub fn prepare(cmd: impl Into<OsString>) -> Prepare {
    Prepare {
        command: cmd.into(),
        shell_program: None,
        context: None,
        current_dir: None,
        stdin: std::process::Stdio::null(),
        stdout: std::process::Stdio::piped(),
        stderr: std::process::Stdio::inherit(),
        args: Vec::new(),
        env: Vec::new(),
        use_shell: false,
        quote_command: false,
        allow_manual_arg_splitting: cfg!(windows),
    }
}

#[cfg(test)]
mod tests;
