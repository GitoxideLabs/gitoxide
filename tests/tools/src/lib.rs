//! Utilities for testing `gitoxide` crates, many of which might be useful for testing programs that use `git` in general.
//!
//! ## Environment Variables
//!
//! ### `GIX_TEST_FIXTURE_HASH`
//!
//! Set this variable to control which hash function is used when creating or loading test fixtures.
//! Valid values are the names of hash functions supported by `gix_hash::Kind` (e.g., `sha1`, `sha256`).
//! If not set, the default hash function via `gix_hash::Kind::default()` is used.
//!
//! ### `GIX_TEST_FIXTURE_CACHE` and `GIX_TEST_FIXTURE_SOURCE_ROOT`
//!
//! Set both to absolute paths to share generated read-only scripted fixtures across equivalent source
//! snapshots within one owned test run.
//!
//! A source snapshot is a source tree kept at a fixed revision or working-tree state for testing, such
//! as a checkout or an exported copy of the workspace. It contains the crates, fixture scripts and their
//! inputs, not the generated fixtures. Equivalent snapshots can live at different absolute paths.
//!
//! - `GIX_TEST_FIXTURE_SOURCE_ROOT` names the current snapshot's workspace root, for example
//!   `/tmp/qa-run-123/snapshot-a`, not a crate directory or its `tests/fixtures` directory.
//!   An example fixture script would be at
//!   `/tmp/qa-run-123/snapshot-a/gix-discover/tests/fixtures/make_nested_repos.sh`.
//! - `GIX_TEST_FIXTURE_CACHE` names the shared output directory, for example
//!   `/tmp/qa-run-123/fixture-cache`. Use a fresh cache namespace for each owned test run.
//!   When shared caching applies, that script's generated test files are under
//!   `/tmp/qa-run-123/fixture-cache/<key>/fixture-<suffix>/`, including `.git/HEAD` and
//!   `inner/.git/HEAD`. Here `<key>` is the fixture-identity hash and `<suffix>` is a random directory suffix.
//!
//! Tests in a second equivalent snapshot at `/tmp/qa-run-123/snapshot-b` use that path for
//! `GIX_TEST_FIXTURE_SOURCE_ROOT` but keep `GIX_TEST_FIXTURE_CACHE` pointing to the same
//! `/tmp/qa-run-123/fixture-cache`. Crate and script paths are keyed relative to the source root, allowing
//! equivalent requests from both snapshots to reuse a generated fixture despite their different roots.
//!
//! ## Script Isolation
//!
//! Fixture scripts, [`git_command()`], and isolated test subprocesses inherit selected runtime
//! variables and the `GIX_TEST_` and `INSTA_` namespaces. Reserve those prefixes for test settings,
//! not secrets or child-only state. Set child-only variables explicitly on their command, using
//! names outside those prefixes. Pass inputs that affect fixture contents as script arguments
//! so they are included in the fixture cache key.
//!
//! Fixture scripts and [`git()`] use `GIT_CONFIG_PARAMETERS` to disable signing and automatic maintenance
//! and set `init.defaultBranch=main` and `core.longpaths=true`. The latter lets Git for Windows use long paths
//! without depending on external configuration. A script's own `GIT_CONFIG_COUNT` entries coexist with this
//! configuration, with isolation taking precedence for shared keys. Explicit `git -c` options can override isolation.
//! Fixture scripts stop Git's upward repository discovery at the fixture root.
//! Bash fixtures trace commands to a separate descriptor so redirected stderr baselines remain unchanged.
//! Bash older than 4.1 reports failed commands instead. Captured diagnostics are printed only on failure.
//!

//! ## Feature Flags
#![cfg_attr(
    all(doc, feature = "document-features"),
    doc = ::document_features::document_features!()
)]
#![cfg_attr(all(doc, feature = "document-features"), feature(doc_cfg))]
#![deny(missing_docs)]

use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap},
    env,
    ffi::{OsStr, OsString},
    io::Read,
    path::{Path, PathBuf},
    str::FromStr,
    time::Duration,
};

pub use bstr;
use bstr::ByteSlice;
use io_close::Close;

pub use is_ci;
use parking_lot::Mutex;
use std::sync::LazyLock;

pub use tempfile;

/// Shared setup for tests involving Git-compatible signatures.
pub mod signature;

/// Capture complete, stable repository state for integration-test assertions.
pub mod repository;

mod fixture_cache;

const ARCHIVE_DIR_NAME: &str = "generated-archives";
const BASH_FIXTURE_PRELUDE: &str = include_str!("scripted_fixture_prelude.sh");

/// A result type to allow using the try operator `?` in unit tests.
///
/// Use it like so:
///
/// ```no_run
/// use gix_testtools::TestResult;
///
/// #[test]
/// fn this() -> TestResult {
///     let x: usize = "42".parse()?;
///     Ok(())
///
/// }
/// ```
pub use gix_error::TestResult;

/// A result type for reusable test helpers.
pub type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// A result type for post-processing closures in `*_with_post` fixture functions.
///
/// The closure can return any value `T`, which will be returned alongside the fixture path.
/// This is useful for computing values based on the fixture contents.
pub type PostResult<T = ()> = Result<T>;

/// Rename `from` to `to`, replacing an existing file even if it is read-only.
///
/// On Windows, retry a permission-denied rename after clearing the destination's read-only flag.
/// On other platforms, this is equivalent to [`std::fs::rename()`], which can replace read-only files.
/// The replacement retains the source's permissions. If the retry fails, the destination's read-only
/// flag is not restored. Only use this on writable fixtures or during fixture initialization, and drop
/// any memory mappings before replacing their backing file.
pub fn rename(from: impl AsRef<Path>, to: impl AsRef<Path>) -> std::io::Result<()> {
    let (from, to) = (from.as_ref(), to.as_ref());
    let result = std::fs::rename(from, to);
    #[cfg(windows)]
    if result
        .as_ref()
        .is_err_and(|err| err.kind() == std::io::ErrorKind::PermissionDenied)
    {
        let mut permissions = std::fs::metadata(to)?.permissions();
        if permissions.readonly() {
            #[expect(clippy::permissions_set_readonly_false, reason = "this block only runs on Windows")]
            permissions.set_readonly(false);
            std::fs::set_permissions(to, permissions)?;
        }
        return std::fs::rename(from, to);
    }
    result
}

/// Build `example` from `package` and copy the executable to this test process' temporary target directory.
///
/// The returned executable path is stable for the lifetime of the test process and avoids races with other
/// concurrently running tests that may cause Cargo to update the shared example binary in `target/debug/examples`.
/// Build in the original workspace so relocated nextest runs reuse that same target directory.
pub fn build_example_for_test(package: &str, example: &str, target_tmpdir: impl Into<PathBuf>) -> PathBuf {
    let mut cargo = std::process::Command::new(env::var_os("CARGO").unwrap_or_else(|| OsString::from(env!("CARGO"))));
    let res = cargo
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["build", "-p", package, "--example", example])
        .status()
        .expect("cargo should run fine");
    assert!(res.success(), "cargo invocation should be successful");

    let target_tmpdir = target_tmpdir.into();
    let shared_path = target_tmpdir
        .ancestors()
        .nth(1)
        .expect("first parent in target dir")
        .join("debug")
        .join("examples")
        .join(format!("{example}{}", std::env::consts::EXE_SUFFIX));

    let stable_path = target_tmpdir.join(format!(
        "{example}-{}{}",
        std::process::id(),
        std::env::consts::EXE_SUFFIX
    ));
    let mut last_err = None;
    for _ in 0..10 {
        match std::fs::copy(&shared_path, &stable_path) {
            Ok(_) => return stable_path,
            Err(err) => {
                last_err = Some(err);
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
    panic!(
        "driver at \"{}\" could be copied for stable test execution: {last_err:?}",
        shared_path.display()
    );
}

/// Indicates the state of a fixture when a closure is called.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FixtureState<'a> {
    /// The fixture is newly created and needs post-processing.
    ///
    /// The closure should perform any necessary modifications to the fixture
    /// directory and compute its return value.
    Uninitialized(&'a Path),
    /// The fixture was already created (cached) and only needs to produce a return value.
    ///
    /// The closure should NOT modify the fixture directory, but only compute
    /// and return a value based on the existing contents.
    Fresh(&'a Path),
}

impl FixtureState<'_> {
    /// Returns the path of the fixture, which is always a directory.
    pub fn path(&self) -> &Path {
        match self {
            FixtureState::Uninitialized(path) | FixtureState::Fresh(path) => path,
        }
    }

    /// Returns true if the fixture is uninitialized and needs to be modified.
    pub fn is_uninitialized(&self) -> bool {
        matches!(self, FixtureState::Uninitialized(_))
    }
}

/// Determines whether fixture generation should skip creating, updating, or overwriting a cached fixture archive.
///
/// In this module, an archive is the tar file under [`ARCHIVE_DIR_NAME`] that stores the output of a fixture
/// script or Rust fixture closure. The read-only fixture helpers unpack that archive when it already exists, and
/// [`create_archive_if_we_should()`] consults this trait before writing a new archive from the generated fixture
/// directory.
trait IsExcluded {
    /// Return true if `archive` matches the configured exclusion source.
    fn is_excluded(&self, archive: &Path) -> bool;
}

/// Checks whether `archive` matches `.gitignore`-style lines read by [`GitignoreExclusions`].
///
/// This is the fallback used when the `worktree-exclusions` feature is disabled, so the full `gix-worktree`
/// exclusion stack is not available. In that configuration, [`GitignoreExclusions::is_excluded()`] reads the
/// `.gitignore` next to the generated archive and delegates the line matching to this function.
#[cfg(not(feature = "worktree-exclusions"))]
fn is_excluded_by_lines(lines: &str, archive: &Path) -> bool {
    let archive = archive.to_string_lossy().replace('\\', "/");
    let filename = archive.rsplit('/').next().unwrap_or(&archive);
    lines.lines().any(|line| {
        let pattern = line.trim();
        if pattern.is_empty() || pattern.starts_with('#') {
            return false;
        }
        let pattern = pattern.trim_start_matches('/');
        let candidate = if pattern.contains('/') {
            archive.as_str()
        } else {
            filename
        };
        wildcard_match(pattern, candidate)
    })
}

/// Matches `text` against the fallback exclusion pattern syntax.
///
/// The matcher understands literal characters and `*`, where `*` matches any byte sequence, including path
/// separators. Patterns are anchored to the full `text`; other `.gitignore` features such as `?`, character
/// classes, directory-only matches, and negation are not supported here.
///
/// For example, `*.tar` matches `fixture.tar`, `generated-archives/*.tar` matches
/// `generated-archives/fixture.tar`, and `generated-*/*.tar` matches `generated-archives/fixture.tar`.
#[cfg(not(feature = "worktree-exclusions"))]
fn wildcard_match(pattern: &str, text: &str) -> bool {
    if !pattern.contains('*') {
        return pattern == text;
    }

    let mut remainder = text;
    let mut parts = pattern.split('*').peekable();
    let first = parts.next().expect("split yields at least one item");
    if !first.is_empty() {
        let Some(stripped) = remainder.strip_prefix(first) else {
            return false;
        };
        remainder = stripped;
    }

    while let Some(part) = parts.next() {
        if part.is_empty() {
            continue;
        }
        let Some(pos) = remainder.find(part) else {
            return false;
        };
        remainder = &remainder[pos + part.len()..];
        if parts.peek().is_none() && !pattern.ends_with('*') {
            return remainder.is_empty();
        }
    }
    pattern.ends_with('*') || remainder.is_empty()
}

/// A wrapper for a running git-daemon which is stopped automatically on drop.
///
/// Note that we will swallow any errors, assuming that the test would have failed if the daemon crashed.
pub struct GitDaemon {
    process: GitDaemonProcess,
    /// The base url under which all repositories are hosted, typically `git://127.0.0.1:port`.
    pub url: String,
}

enum GitDaemonProcess {
    #[cfg(not(unix))]
    Child(std::process::Child),
    #[cfg(unix)]
    Inetd {
        shutdown: std::sync::Arc<std::sync::atomic::AtomicBool>,
        server_addr: std::net::SocketAddr,
        listener_thread: Option<std::thread::JoinHandle<()>>,
    },
}

impl Drop for GitDaemon {
    fn drop(&mut self) {
        match &mut self.process {
            #[cfg(not(unix))]
            GitDaemonProcess::Child(child) => {
                child.kill().ok();
            }
            #[cfg(unix)]
            GitDaemonProcess::Inetd {
                shutdown,
                server_addr,
                listener_thread,
            } => {
                shutdown.store(true, std::sync::atomic::Ordering::SeqCst);
                std::net::TcpStream::connect(*server_addr).ok();
                if let Some(listener_thread) = listener_thread.take() {
                    listener_thread.join().ok();
                }
            }
        }
    }
}

static SCRIPT_IDENTITY: LazyLock<Mutex<BTreeMap<PathBuf, u32>>> = LazyLock::new(|| Mutex::new(BTreeMap::new()));

#[cfg(feature = "worktree-exclusions")]
type ExcludeCache = (gix_worktree::Stack, Option<gix_worktree::index::File>);

#[cfg(feature = "worktree-exclusions")]
static EXCLUDE_LUT: LazyLock<Mutex<Option<ExcludeCache>>> = LazyLock::new(|| {
    let cache = (|| {
        let (repo_path, _) = gix_discover::upwards(Path::new(".")).ok()?;
        let (gix_dir, work_tree) = repo_path.into_repository_and_work_tree_directories();
        let work_tree = work_tree?.canonicalize().ok()?;

        let mut buf = Vec::with_capacity(512);
        // Read the repository's case policy instead of creating filesystem probes in the source checkout.
        let common_dir = gix_discover::path::from_plain_file_relative_to_file(&gix_dir.join("commondir"))
            .transpose()
            .ok()?
            .unwrap_or_else(|| gix_dir.clone());
        let mut config =
            gix_config::File::from_path_no_includes(common_dir.join("config"), gix_config::Source::Local).ok()?;
        if config
            .boolean_by("extensions", None, "worktreeConfig")
            .ok()?
            .unwrap_or(false)
            && let Ok(worktree_config) =
                gix_config::File::from_path_no_includes(gix_dir.join("config.worktree"), gix_config::Source::Worktree)
        {
            config.append(worktree_config).ok()?;
        }
        let ignore_case = config.boolean_by("core", None, "ignoreCase").ok()?.unwrap_or(false);
        let object_hash = match config.string_by("extensions", None, "objectFormat") {
            Some(format) => gix_hash::Kind::from_str(format.to_str().ok()?).ok()?,
            None => gix_hash::Kind::from_str("sha1").ok()?,
        };
        let index =
            gix_worktree::index::File::at_or_default(gix_dir.join("index"), object_hash, true, Default::default()).ok();
        let case = if ignore_case {
            gix_worktree::ignore::glob::pattern::Case::Fold
        } else {
            Default::default()
        };
        let state = gix_worktree::stack::State::IgnoreStack(gix_worktree::stack::state::Ignore::new(
            Default::default(),
            gix_worktree::ignore::Search::from_git_dir(
                &gix_dir,
                None,
                &mut buf,
                gix_worktree::stack::state::ignore::ParseIgnore {
                    support_precious: false,
                },
            )
            .ok()?,
            None,
            gix_worktree::stack::state::ignore::Source::WorktreeThenIdMappingIfNotSkipped,
            Default::default(),
        ));
        let stack = gix_worktree::Stack::new(work_tree, state, case, buf, Default::default());
        Some((stack, index))
    })();
    Mutex::new(cache)
});

#[cfg(feature = "worktree-exclusions")]
struct WorktreeExclusions;

#[cfg(feature = "worktree-exclusions")]
impl IsExcluded for WorktreeExclusions {
    fn is_excluded(&self, archive: &Path) -> bool {
        let mut lut = EXCLUDE_LUT.lock();
        lut.as_mut()
            .and_then(|(cache, index)| {
                let archive = env::current_dir().ok()?.join(archive);
                let relative_path = archive.strip_prefix(cache.base()).ok()?;
                let git_path = gix_path::to_unix_separators_on_windows(gix_path::into_bstr(relative_path).ok()?);
                if index
                    .as_ref()
                    .is_some_and(|index| index.entry_index_by_path(git_path.as_bstr()).is_ok())
                {
                    return Some(false);
                }
                cache
                    .at_path(
                        relative_path,
                        Some(gix_worktree::index::entry::Mode::FILE),
                        &gix_worktree::object::find::Never,
                    )
                    .ok()?
                    .is_excluded()
                    .into()
            })
            .unwrap_or(false)
    }
}

#[cfg(feature = "worktree-exclusions")]
fn default_excludes() -> &'static dyn IsExcluded {
    static WORKTREE_EXCLUSIONS: WorktreeExclusions = WorktreeExclusions;
    &WORKTREE_EXCLUSIONS
}

#[cfg(not(feature = "worktree-exclusions"))]
struct GitignoreExclusions;

#[cfg(not(feature = "worktree-exclusions"))]
impl IsExcluded for GitignoreExclusions {
    fn is_excluded(&self, archive: &Path) -> bool {
        let Some(parent) = archive.parent() else {
            return false;
        };
        std::fs::read_to_string(parent.join(".gitignore")).is_ok_and(|lines| is_excluded_by_lines(&lines, archive))
    }
}

#[cfg(not(feature = "worktree-exclusions"))]
fn default_excludes() -> &'static dyn IsExcluded {
    static GITIGNORE_EXCLUSIONS: GitignoreExclusions = GitignoreExclusions;
    &GITIGNORE_EXCLUSIONS
}

const ISOLATED_GIT_CONFIG: &[(&str, &str)] = &[
    ("commit.gpgsign", "false"),
    ("tag.gpgsign", "false"),
    ("init.defaultBranch", "main"),
    ("core.longpaths", "true"),
    ("protocol.file.allow", "always"),
    ("maintenance.auto", "false"),
    ("gc.auto", "0"),
];

static GIT_CORE_DIR: LazyLock<PathBuf> = LazyLock::new(|| {
    let output = git_command(".")
        .arg("--exec-path")
        .output()
        .expect("can execute `git --exec-path`");

    assert!(output.status.success(), "`git --exec-path` failed");

    output
        .stdout
        .strip_suffix(b"\n")
        .expect("`git --exec-path` output to be well-formed")
        .to_os_str()
        .expect("no invalid UTF-8 in `--exec-path` except as OS allows")
        .into()
});

/// The major, minor and patch level of the git version on the system.
pub static GIT_VERSION: LazyLock<(u8, u8, u8)> =
    LazyLock::new(|| parse_git_version().expect("git version to be parsable"));

/// The major, minor and patch level of Git resolved inside [`bash_program()`], with fixture-script isolation.
///
/// Unlike [`GIT_VERSION`], this accounts for Git Bash adjusting `PATH` on Windows. Scripted fixture version gates
/// use this value. It assumes fixture scripts do not select a different Git themselves.
///
/// # Panics
///
/// If Bash or Git cannot be executed, or Git's version output cannot be parsed.
pub static GIT_BASH_VERSION: LazyLock<(u8, u8, u8)> =
    LazyLock::new(|| parse_git_bash_version().expect("Git version inside fixture Bash to be parsable"));

/// Define how [`scripted_fixture_writable_with_args()`],
/// [`scripted_fixture_writable_with_args_with_git_version()`], and [`rust_fixture_writable()`]
/// produce the writable fixture.
pub enum Creation {
    /// Run the code once and copy the data from its output to the writable location.
    /// This is fast but won't work if absolute paths are produced by the script.
    ///
    /// ### Limitation
    ///
    /// Cannot handle symlinks currently. Waiting for [this PR](https://github.com/webdesus/fs_extra/pull/70).
    CopyFromReadOnly,
    /// Run the code in the writable location. That way, absolute paths match the location.
    Execute,
}

/// Returns true if the given `major`, `minor` and `patch` is smaller than the actual git version on the system
/// to facilitate skipping a test on the caller.
/// Will never return true on CI which is expected to have a recent enough git version.
///
/// # Panics
///
/// If `git` cannot be executed or if its version output cannot be parsed.
pub fn should_skip_as_git_version_is_smaller_than(major: u8, minor: u8, patch: u8) -> bool {
    if is_ci::cached() {
        return false; // CI should be made to use a recent git version, it should run there.
    }
    *GIT_VERSION < (major, minor, patch)
}

fn parse_git_version() -> Result<(u8, u8, u8)> {
    let output = git_command(".").arg("--version").output()?;
    git_version_from_bytes(&output.stdout)
}

fn parse_git_bash_version() -> Result<(u8, u8, u8)> {
    let mut cmd = command_with_environment_snapshot(bash_program());
    let output = configure_git_environment(&mut cmd, ".")
        .args(["-c", "git --version"])
        .output()?;
    if !output.status.success() {
        return Err(format!(
            "Failed to query Git version inside fixture Bash: {}: {}",
            output.status,
            output.stderr.as_bstr()
        )
        .into());
    }
    git_version_from_bytes(&output.stdout)
}

fn git_version_from_bytes(bytes: &[u8]) -> Result<(u8, u8, u8)> {
    let mut numbers = bytes
        .split(u8::is_ascii_whitespace)
        .nth(2)
        .expect("git version <version>")
        .split(|b| *b == b'.')
        .take(3)
        .map(|n| std::str::from_utf8(n).expect("valid utf8 in version number"))
        .enumerate()
        .map(|(index, number)| {
            if index == 2 && number == "GIT" {
                Ok(0)
            } else {
                u8::from_str(number)
            }
        });

    Ok((|| -> Result<_> {
        Ok((
            numbers.next().expect("major")?,
            numbers.next().expect("minor")?,
            numbers.next().expect("patch")?,
        ))
    })()
    .map_err(|err| {
        format!(
            "Could not parse version from output of 'git --version' ({:?}) with error: {}",
            bytes.to_str_lossy(),
            err
        )
    })?)
}

/// Set the current working dir to `new_cwd` and return a type that returns to the previous working dir on drop.
pub fn set_current_dir(new_cwd: impl AsRef<Path>) -> std::io::Result<AutoRevertToPreviousCWD> {
    let cwd = env::current_dir()?;
    env::set_current_dir(new_cwd)?;
    Ok(AutoRevertToPreviousCWD(cwd))
}

/// A utility to set the current working dir to the given value, on drop.
///
/// # Panics
///
/// Note that this will panic if the CWD cannot be set on drop.
#[derive(Debug)]
#[must_use]
pub struct AutoRevertToPreviousCWD(PathBuf);

impl Drop for AutoRevertToPreviousCWD {
    fn drop(&mut self) {
        env::set_current_dir(&self.0).unwrap();
    }
}

/// Run isolated `git` in `working_dir` with all provided `args`.
pub fn run_git(working_dir: &Path, args: &[&str]) -> std::io::Result<std::process::ExitStatus> {
    git_command(working_dir).args(args).status()
}

/// Run `script` with [`bash_program()`] in `cwd`, with the same isolation as [`git_command()`].
///
/// Standard input is disconnected while standard output and error stay attached to the inherited
/// handles.
///
/// # Panics
///
/// This function expects the script to succeed and will panic otherwise.
pub fn invoke_bash(cwd: impl AsRef<Path>, script: &str) {
    let mut cmd = command_with_environment_snapshot(bash_program());
    let status = configure_git_environment(&mut cmd, cwd.as_ref())
        .current_dir(cwd)
        .arg("-c")
        .arg(script)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::inherit())
        .stderr(std::process::Stdio::inherit())
        .status()
        .expect("can run bash script");
    assert!(status.success(), "bash script failed with {status}");
}

/// Spawn a git daemon to host all repositories at or below `working_dir`.
///
/// It runs in the background until the [`GitDaemon`] is dropped.
pub fn spawn_git_daemon(working_dir: impl AsRef<Path>) -> std::io::Result<GitDaemon> {
    #[cfg(unix)]
    {
        spawn_git_daemon_inetd(working_dir)
    }
    #[cfg(not(unix))]
    {
        spawn_git_daemon_process(working_dir)
    }
}

#[cfg(not(unix))]
fn spawn_git_daemon_process(working_dir: impl AsRef<Path>) -> std::io::Result<GitDaemon> {
    let mut ports: Vec<_> = (9419u16..9419 + 100).collect();
    fastrand::shuffle(&mut ports);
    let addr_at = |port| std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let free_port = {
        let listener = std::net::TcpListener::bind(ports.into_iter().map(addr_at).collect::<Vec<_>>().as_slice())?;
        listener.local_addr().expect("listener address is available").port()
    };

    let child = {
        let mut cmd = command_with_environment_snapshot(GIT_CORE_DIR.join(if cfg!(windows) {
            "git-daemon.exe"
        } else {
            "git-daemon"
        }));
        configure_git_environment(&mut cmd, working_dir.as_ref())
            .current_dir(working_dir)
            .args(["--verbose", "--base-path=.", "--export-all", "--user-path"])
            .arg(format!("--port={free_port}"))
            .spawn()?
    };

    let server_addr = addr_at(free_port);
    for time in gix_lock::backoff::Quadratic::default_with_random() {
        std::thread::sleep(time);
        if std::net::TcpStream::connect(server_addr).is_ok() {
            break;
        }
    }
    Ok(GitDaemon {
        process: GitDaemonProcess::Child(child),
        url: format!("git://{server_addr}"),
    })
}

#[cfg(unix)]
fn spawn_git_daemon_inetd(working_dir: impl AsRef<Path>) -> std::io::Result<GitDaemon> {
    use std::{
        net::{TcpListener, TcpStream},
        os::fd::{FromRawFd, IntoRawFd},
        process::Stdio,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
    };

    fn stream_to_stdio(stream: TcpStream) -> Stdio {
        // SAFETY: `into_raw_fd()` transfers ownership of the socket fd, and `Stdio`
        // takes over closing it in the spawned child.
        unsafe { Stdio::from_raw_fd(stream.into_raw_fd()) }
    }

    let working_dir = working_dir.as_ref().to_owned();
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let server_addr = listener.local_addr()?;
    let shutdown = Arc::new(AtomicBool::new(false));
    let listener_thread = std::thread::spawn({
        let shutdown = shutdown.clone();
        move || {
            for incoming in listener.incoming() {
                let stream = match incoming {
                    Ok(stream) => stream,
                    Err(_) => break,
                };
                if shutdown.load(Ordering::SeqCst) {
                    break;
                }

                let peer_addr = stream.peer_addr().ok();
                let stdin = match stream.try_clone() {
                    Ok(stream) => stream_to_stdio(stream),
                    Err(_) => continue,
                };
                let stdout = stream_to_stdio(stream);
                let Ok(mut child) = git_command(&working_dir)
                    .args([
                        "-c",
                        "uploadpack.allowrefinwant",
                        "daemon",
                        "--inetd",
                        "--verbose",
                        "--base-path=.",
                        "--export-all",
                        "--user-path",
                    ])
                    .current_dir(&working_dir)
                    .stdin(stdin)
                    .stdout(stdout)
                    .stderr(Stdio::null())
                    .envs(remote_env(peer_addr))
                    .spawn()
                else {
                    continue;
                };

                std::thread::spawn(move || {
                    let _ = child.wait();
                });
            }
        }
    });

    Ok(GitDaemon {
        process: GitDaemonProcess::Inetd {
            shutdown,
            server_addr,
            listener_thread: Some(listener_thread),
        },
        url: format!("git://{server_addr}"),
    })
}

#[cfg(unix)]
fn remote_env(peer_addr: Option<std::net::SocketAddr>) -> Vec<(&'static str, String)> {
    peer_addr
        .map(|addr| {
            vec![
                ("REMOTE_ADDR", addr.ip().to_string()),
                ("REMOTE_PORT", addr.port().to_string()),
            ]
        })
        .unwrap_or_default()
}

/// Don't add a suffix to the archive name as `args` are platform dependent, non-deterministic,
/// or otherwise don't influence the content of the archive.
/// Note that this also means that `args` won't be used to control the hash of the archive itself.
#[derive(Copy, Clone)]
enum ArgsInHash {
    Yes,
    No,
}

/// Controls whether a scripted fixture may use or must use its archive.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum ArchivePolicy {
    /// Honor `GIX_TEST_IGNORE_ARCHIVES` and generate the fixture if no archive is used.
    Normal,
    /// Ignore `GIX_TEST_IGNORE_ARCHIVES`, preferring the archive but falling back to generation.
    Prefer,
    /// Ignore `GIX_TEST_IGNORE_ARCHIVES` and return no fixture if the archive is unavailable.
    Require,
}

fn archive_policy_for_git_version(is_git_version_compatible: impl FnOnce((u8, u8, u8)) -> bool) -> ArchivePolicy {
    if is_git_version_compatible(*GIT_BASH_VERSION) {
        ArchivePolicy::Normal
    } else {
        ArchivePolicy::Require
    }
}

impl ArchivePolicy {
    /// Return the subdirectory used to keep this policy's extracted fixture separate.
    /// This way fixtures extracted from a test that has a stricter policy will not accidentally
    /// be reused by a test that has a weaker policy.
    fn cache_variant(self) -> Option<&'static str> {
        match self {
            ArchivePolicy::Normal => None,
            ArchivePolicy::Prefer => Some("archive"),
            ArchivePolicy::Require => Some("required-archive"),
        }
    }

    /// Return whether `GIX_TEST_IGNORE_ARCHIVES` must be ignored when extracting the fixture.
    ///
    /// Preferred archives freeze otherwise unstable generated contents, while required archives
    /// are the only valid source when the installed Git is incompatible. Allowing the environment
    /// override in either case would defeat that guarantee.
    fn ignores_archive_override(self) -> bool {
        !matches!(self, ArchivePolicy::Normal)
    }

    /// Return whether the fixture script may run when no usable archive is available.
    ///
    /// Generation is forbidden for [`ArchivePolicy::Require`] because that policy is selected when
    /// the installed Git is incompatible; running the script would produce an unsupported fixture.
    fn allows_generation(self) -> bool {
        !matches!(self, ArchivePolicy::Require)
    }
}

/// Return the path to the `<crate-root>/tests/fixtures/<path>` directory.
pub fn fixture_path(path: impl AsRef<Path>) -> PathBuf {
    fixture_base().join(path.as_ref())
}

fn fixture_base() -> PathBuf {
    PathBuf::from("tests").join("fixtures")
}

/// Load the fixture from `<crate-root>/tests/fixtures/<path>` and return its data, or _panic_.
pub fn fixture_bytes(path: impl AsRef<Path>) -> Vec<u8> {
    match std::fs::read(fixture_path(path.as_ref())) {
        Ok(res) => res,
        Err(_) => panic!("File at \"{}\" not found", path.as_ref().display()),
    }
}

/// Run the executable at `script_name`, like `make_repo.sh` or `my_setup.py` to produce a read-only directory to which
/// an absolute path is returned, regardless of whether it is generated, cached, or extracted from an archive.
/// Paths passed to post-processing closures are absolute as well. Making paths absolute does not resolve symlinks
/// or introduce Windows verbatim prefixes; callers needing canonical paths must opt into that separately.
///
/// Note that it persists and the script at `script_name` will only be executed once if it ran without error.
/// Inherited `GIT_TEMPLATE_DIR` is cleared; Git's installed templates remain available.
///
/// ### Automatic Archive Creation
///
/// In order to speed up CI and even local runs should the cache get purged, the result of each script run
/// is automatically placed into a compressed _tar_ archive.
/// If a script result doesn't exist, these will be checked first and extracted if present, which they are by default.
/// This behaviour can be prohibited by setting the `GIX_TEST_IGNORE_ARCHIVES` to any value.
///
/// To speed CI up, one can add these archives to the repository. Since LFS is not currently being used, it is
/// important to check their size first, though in most cases generated archives will not be very large.
///
/// #### Disable Archive Creation
///
/// If archives aren't useful, they can be disabled by using `.gitignore` specifications.
/// That way it's trivial to prevent creation of all archives with `generated-archives/*.tar{.xz}` in the root
/// or more specific `.gitignore` configurations in lower levels of the work tree.
///
/// The latter is useful if the script's output is platform specific.
/// With the `worktree-exclusions` feature, archives tracked in the source worktree's index remain eligible for
/// regeneration even when ignored or missing from disk.
///
/// ### Bash Symlink Preflight
///
/// Scripts with the `.sh` extension run in Bash with an injected `gix_testtools_require_symlinks`
/// function. Call it before creating fixture contents: it probes a link to an existing file in the
/// fixture filesystem, records the result, and exits the script successfully if symlink creation is
/// unavailable. Other setup errors still fail the script. Tests must call [`fixture_has_symlinks()`]
/// before accessing the resulting fixture, which may be incomplete when the preflight fails.
///
/// Ignore archives for these fixtures, as the preflight result is host-dependent. Prefer read-only
/// fixtures when tests only inspect their contents; record Git baselines in the script instead of
/// invoking Git again in Rust. Use [`Creation::Execute`] when tests must mutate the fixture:
/// [`Creation::CopyFromReadOnly`] does not preserve links.
/// The prelude is injected only into the Bash instance running the script, not into child shells
/// or non-shell fixture programs.
pub fn scripted_fixture_read_only(script_name: impl AsRef<Path>) -> Result<PathBuf> {
    scripted_fixture_read_only_with_args(script_name, None::<String>)
}

/// Return whether a Bash fixture's `gix_testtools_require_symlinks` preflight succeeded.
///
/// Pass the fixture root, even if the script changed directories before running the preflight.
/// An unavailable preflight prints its diagnostic and returns `Ok(false)` so the test can return
/// early. Missing, malformed, or unreadable results are errors, not reasons to skip a test.
/// A missing result explains that the Bash script must call `gix_testtools_require_symlinks`.
/// A successful preflight is not a substitute for asserting that the fixture's actual links exist.
pub fn fixture_has_symlinks(fixture_root: impl AsRef<Path>) -> std::io::Result<bool> {
    let marker = fixture_root.as_ref().join("__gix_testtools_symlinks__");
    let result = std::fs::read_to_string(&marker).map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            std::io::Error::new(
                err.kind(),
                format!(
                    "Missing symlink preflight result at \"{}\": fixture_has_symlinks() requires the Bash fixture script to call gix_testtools_require_symlinks before creating fixture contents. Pass the fixture root, not a repository subdirectory.",
                    marker.display()
                ),
            )
        } else {
            err
        }
    })?;
    if result == "supported\n" {
        return Ok(true);
    }
    if let Some(diagnostic) = result.strip_prefix("unsupported\n") {
        eprintln!(
            "Skipping fixture at \"{}\": symlink creation is unavailable: {}",
            fixture_root.as_ref().display(),
            diagnostic.trim()
        );
        return Ok(false);
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        format!("Invalid symlink preflight result at \"{}\"", marker.display()),
    ))
}

/// Like [`scripted_fixture_read_only()`], but uses a matching existing archive even if
/// `GIX_TEST_IGNORE_ARCHIVES` is set.
///
/// Use this only for fixtures whose generated contents are not stable across
/// platforms or filesystems and must therefore be frozen by the checked-in
/// archive.
///
/// CI normally sets `GIX_TEST_IGNORE_ARCHIVES` so fixture scripts are rerun and
/// tracked archives are proven reproducible. This helper is the opt-out for
/// fixtures where rerunning the producer can legitimately change
/// without changing semantics, for example when Git writes entries in filesystem
/// traversal order.
/// For fixtures requiring a particular Git version, use [`scripted_fixture_read_only_with_git_version()`] instead.
pub fn scripted_fixture_read_only_needs_archive(script_name: impl AsRef<Path>) -> Result<PathBuf> {
    scripted_fixture_read_only_with_args_inner::<fn(FixtureState<'_>) -> PostResult, ()>(
        script_name,
        None::<String>,
        None,
        ArgsInHash::Yes,
        default_excludes(),
        None::<(u32, _)>,
        ArchivePolicy::Prefer,
    )
    .map(|fixture| fixture.expect("preferred archives fall back to generation").0)
}

/// Produce a read-only scripted fixture when the installed Git version is compatible, or extract it from a matching
/// archive otherwise.
///
/// `is_git_version_compatible` receives [`GIT_BASH_VERSION`]. If it returns `true`, this behaves like
/// [`scripted_fixture_read_only()`]. Otherwise, `GIX_TEST_IGNORE_ARCHIVES` is ignored and the fixture is only made
/// available by extracting an archive whose identity matches the fixture script. The script is never run with an
/// incompatible Git version, and `None` is returned if no matching archive is available.
pub fn scripted_fixture_read_only_with_git_version(
    script_name: impl AsRef<Path>,
    is_git_version_compatible: impl FnOnce((u8, u8, u8)) -> bool,
) -> Result<Option<PathBuf>> {
    scripted_fixture_read_only_with_args_with_git_version(script_name, None::<String>, is_git_version_compatible)
}

/// Run the executable at `script_name`, like `make_repo.sh` to produce a writable directory to which
/// the tempdir is returned. It will be removed automatically, courtesy of [`tempfile::TempDir`].
///
/// Note that `script_name` is only executed once, so the data can be copied from its read-only location.
pub fn scripted_fixture_writable(script_name: impl AsRef<Path>) -> Result<tempfile::TempDir> {
    scripted_fixture_writable_with_args(script_name, None::<String>, Creation::CopyFromReadOnly)
}

/// Produce a writable scripted fixture when the installed Git version is compatible, or extract it from a matching
/// archive otherwise.
///
/// This is the writable equivalent of [`scripted_fixture_read_only_with_git_version()`]. It returns `None` when Git is
/// incompatible and no matching archive is available.
pub fn scripted_fixture_writable_with_git_version(
    script_name: impl AsRef<Path>,
    is_git_version_compatible: impl FnOnce((u8, u8, u8)) -> bool,
) -> Result<Option<tempfile::TempDir>> {
    scripted_fixture_writable_with_args_with_git_version(
        script_name,
        None::<String>,
        Creation::CopyFromReadOnly,
        is_git_version_compatible,
    )
}

/// Like [`scripted_fixture_writable()`], but passes `args` to `script_name` while providing control over
/// the way files are created with `mode`.
pub fn scripted_fixture_writable_with_args(
    script_name: impl AsRef<Path>,
    args: impl IntoIterator<Item = impl Into<String>>,
    mode: Creation,
) -> Result<tempfile::TempDir> {
    scripted_fixture_writable_with_args_inner::<fn(FixtureState<'_>) -> PostResult, ()>(
        script_name,
        args,
        mode,
        ArgsInHash::Yes,
        default_excludes(),
        None::<(u32, _)>,
        ArchivePolicy::Normal,
    )
    .map(|fixture| fixture.expect("normal fixtures fall back to generation").0)
}

/// Like [`scripted_fixture_writable_with_git_version()`], but passes `args` to `script_name` while providing control
/// over the way files are created with `mode`.
pub fn scripted_fixture_writable_with_args_with_git_version(
    script_name: impl AsRef<Path>,
    args: impl IntoIterator<Item = impl Into<String>>,
    mode: Creation,
    is_git_version_compatible: impl FnOnce((u8, u8, u8)) -> bool,
) -> Result<Option<tempfile::TempDir>> {
    scripted_fixture_writable_with_args_inner::<fn(FixtureState<'_>) -> PostResult, ()>(
        script_name,
        args,
        mode,
        ArgsInHash::Yes,
        default_excludes(),
        None::<(u32, _)>,
        archive_policy_for_git_version(is_git_version_compatible),
    )
    .map(|fixture| fixture.map(|(dir, _)| dir))
}

/// Like [`scripted_fixture_writable()`], but passes `args` to `script_name` while providing control over
/// the way files are created with `mode`.
///
/// See [`scripted_fixture_read_only_with_args_single_archive()`] for important details on what `single_archive` means.
pub fn scripted_fixture_writable_with_args_single_archive(
    script_name: impl AsRef<Path>,
    args: impl IntoIterator<Item = impl Into<String>>,
    mode: Creation,
) -> Result<tempfile::TempDir> {
    scripted_fixture_writable_with_args_inner::<fn(FixtureState<'_>) -> PostResult, ()>(
        script_name,
        args,
        mode,
        ArgsInHash::No,
        default_excludes(),
        None::<(u32, _)>,
        ArchivePolicy::Normal,
    )
    .map(|fixture| fixture.expect("normal fixtures fall back to generation").0)
}

/// Like [`scripted_fixture_writable_with_args_with_git_version()`], but uses a single archive for all argument sets.
pub fn scripted_fixture_writable_with_args_single_archive_with_git_version(
    script_name: impl AsRef<Path>,
    args: impl IntoIterator<Item = impl Into<String>>,
    mode: Creation,
    is_git_version_compatible: impl FnOnce((u8, u8, u8)) -> bool,
) -> Result<Option<tempfile::TempDir>> {
    scripted_fixture_writable_with_args_inner::<fn(FixtureState<'_>) -> PostResult, ()>(
        script_name,
        args,
        mode,
        ArgsInHash::No,
        default_excludes(),
        None::<(u32, _)>,
        archive_policy_for_git_version(is_git_version_compatible),
    )
    .map(|fixture| fixture.map(|(dir, _)| dir))
}

fn scripted_fixture_writable_with_args_inner<F, T>(
    script_name: impl AsRef<Path>,
    args: impl IntoIterator<Item = impl Into<String>>,
    mode: Creation,
    args_in_hash: ArgsInHash,
    excludes: &dyn IsExcluded,
    mut post_process: Option<(u32, F)>,
    archive_policy: ArchivePolicy,
) -> Result<Option<(tempfile::TempDir, Option<T>)>>
where
    F: FnMut(FixtureState<'_>) -> PostResult<T>,
{
    let dst = tempfile::TempDir::new()?;
    match mode {
        Creation::CopyFromReadOnly => {
            // Create the read-only fixture with post_process (modifications are cached)
            let Some((ro_dir, post_result)) = scripted_fixture_read_only_with_args_inner(
                script_name,
                args,
                None,
                args_in_hash,
                excludes,
                post_process.as_mut().map(|(v, f)| (*v, f)),
                archive_policy,
            )?
            else {
                return Ok(None);
            };
            copy_recursively_into_existing_dir(ro_dir, dst.path())?;
            Ok(Some((dst, post_result)))
        }
        Creation::Execute => {
            // Execute directly in the temp dir with post_process
            let Some((_, post_result)) = scripted_fixture_read_only_with_args_inner(
                script_name,
                args,
                dst.path().into(),
                args_in_hash,
                excludes,
                post_process.as_mut().map(|(v, f)| (*v, f)),
                archive_policy,
            )?
            else {
                return Ok(None);
            };
            Ok(Some((dst, post_result)))
        }
    }
}

/// A utility to copy the entire contents of `src_dir` into `dst_dir`.
pub fn copy_recursively_into_existing_dir(src_dir: impl AsRef<Path>, dst_dir: impl AsRef<Path>) -> std::io::Result<()> {
    fs_extra::copy_items(
        &std::fs::read_dir(src_dir)?
            .map(|e| e.map(|e| e.path()))
            .collect::<std::result::Result<Vec<_>, _>>()?,
        dst_dir,
        &fs_extra::dir::CopyOptions {
            overwrite: false,
            skip_exist: false,
            copy_inside: false,
            content_only: false,
            ..Default::default()
        },
    )
    .map_err(std::io::Error::other)?;
    Ok(())
}

/// Like [`scripted_fixture_read_only()`], but passes `args` to `script_name`.
pub fn scripted_fixture_read_only_with_args(
    script_name: impl AsRef<Path>,
    args: impl IntoIterator<Item = impl Into<String>>,
) -> Result<PathBuf> {
    scripted_fixture_read_only_with_args_inner::<fn(FixtureState<'_>) -> PostResult, ()>(
        script_name,
        args,
        None,
        ArgsInHash::Yes,
        default_excludes(),
        None::<(u32, _)>,
        ArchivePolicy::Normal,
    )
    .map(|fixture| fixture.expect("normal fixtures fall back to generation").0)
}

/// Like [`scripted_fixture_read_only_with_git_version()`], but passes `args` to `script_name`.
pub fn scripted_fixture_read_only_with_args_with_git_version(
    script_name: impl AsRef<Path>,
    args: impl IntoIterator<Item = impl Into<String>>,
    is_git_version_compatible: impl FnOnce((u8, u8, u8)) -> bool,
) -> Result<Option<PathBuf>> {
    scripted_fixture_read_only_with_args_inner::<fn(FixtureState<'_>) -> PostResult, ()>(
        script_name,
        args,
        None,
        ArgsInHash::Yes,
        default_excludes(),
        None::<(u32, _)>,
        archive_policy_for_git_version(is_git_version_compatible),
    )
    .map(|fixture| fixture.map(|(dir, _)| dir))
}

/// Like `scripted_fixture_read_only()`], but passes `args` to `script_name`.
///
/// Also, don't add a suffix to the archive name as `args` are platform dependent, none-deterministic,
/// or otherwise don't influence the content of the archive.
/// Note that this also means that `args` won't be used to control the hash of the archive itself.
///
/// Sometimes, this should be combined with adding the archive name to `.gitignore` to prevent its creation
/// in the first place.
///
/// Note that suffixing archives by default helps to learn what calls are made, and forces the author to
/// think about what should be done to get it right.
pub fn scripted_fixture_read_only_with_args_single_archive(
    script_name: impl AsRef<Path>,
    args: impl IntoIterator<Item = impl Into<String>>,
) -> Result<PathBuf> {
    scripted_fixture_read_only_with_args_inner::<fn(FixtureState<'_>) -> PostResult, ()>(
        script_name,
        args,
        None,
        ArgsInHash::No,
        default_excludes(),
        None::<(u32, _)>,
        ArchivePolicy::Normal,
    )
    .map(|fixture| fixture.expect("normal fixtures fall back to generation").0)
}

/// Like [`scripted_fixture_read_only_with_args_with_git_version()`], but uses a single archive for all argument sets.
pub fn scripted_fixture_read_only_with_args_single_archive_with_git_version(
    script_name: impl AsRef<Path>,
    args: impl IntoIterator<Item = impl Into<String>>,
    is_git_version_compatible: impl FnOnce((u8, u8, u8)) -> bool,
) -> Result<Option<PathBuf>> {
    scripted_fixture_read_only_with_args_inner::<fn(FixtureState<'_>) -> PostResult, ()>(
        script_name,
        args,
        None,
        ArgsInHash::No,
        default_excludes(),
        None::<(u32, _)>,
        archive_policy_for_git_version(is_git_version_compatible),
    )
    .map(|fixture| fixture.map(|(dir, _)| dir))
}

/// Like [`scripted_fixture_read_only`], but runs a Rust closure after the script completes.
///
/// - `version` should be incremented when the closure's behavior changes to invalidate the cache.
///   Each version has a separate archive with a `.post-v{version}` suffix, so plain and
///   post-processed fixtures can coexist. Use distinct versions for different post-processing
///   variants of the same script and arguments.
/// - The closure receives a [`FixtureState`] enum indicating whether the fixture is newly created
///   or was loaded from cache.
/// - For uninitialized fixtures, the closure can modify the directory and compute values.
/// - For fresh fixtures, the closure should only compute values without modifications.
/// - The closure always runs, ensuring the returned value is always available.
pub fn scripted_fixture_read_only_with_post<T>(
    script_name: impl AsRef<Path>,
    version: u32,
    post_process: impl FnMut(FixtureState<'_>) -> PostResult<T>,
) -> Result<(PathBuf, T)> {
    scripted_fixture_read_only_with_args_inner(
        script_name,
        None::<String>,
        None,
        ArgsInHash::Yes,
        default_excludes(),
        Some((version, post_process)),
        ArchivePolicy::Normal,
    )
    .map(|fixture| {
        let (path, opt) = fixture.expect("normal fixtures fall back to generation");
        (path, opt.expect("post_process was provided"))
    })
}

/// Like [`scripted_fixture_read_only_with_git_version()`], but runs a Rust closure after the script completes.
pub fn scripted_fixture_read_only_with_post_with_git_version<T>(
    script_name: impl AsRef<Path>,
    version: u32,
    post_process: impl FnMut(FixtureState<'_>) -> PostResult<T>,
    is_git_version_compatible: impl FnOnce((u8, u8, u8)) -> bool,
) -> Result<Option<(PathBuf, T)>> {
    scripted_fixture_read_only_with_args_with_post_with_git_version(
        script_name,
        None::<String>,
        version,
        post_process,
        is_git_version_compatible,
    )
}

/// Like [`scripted_fixture_read_only_with_args`], but runs a Rust closure after the script completes.
///
/// See [`scripted_fixture_read_only_with_post`] for details on the closure behavior.
pub fn scripted_fixture_read_only_with_args_with_post<T>(
    script_name: impl AsRef<Path>,
    args: impl IntoIterator<Item = impl Into<String>>,
    version: u32,
    post_process: impl FnMut(FixtureState<'_>) -> PostResult<T>,
) -> Result<(PathBuf, T)> {
    scripted_fixture_read_only_with_args_inner(
        script_name,
        args,
        None,
        ArgsInHash::Yes,
        default_excludes(),
        Some((version, post_process)),
        ArchivePolicy::Normal,
    )
    .map(|fixture| {
        let (path, opt) = fixture.expect("normal fixtures fall back to generation");
        (path, opt.expect("post_process was provided"))
    })
}

/// Like [`scripted_fixture_read_only_with_args_with_git_version()`], but runs a Rust closure after the script completes.
pub fn scripted_fixture_read_only_with_args_with_post_with_git_version<T>(
    script_name: impl AsRef<Path>,
    args: impl IntoIterator<Item = impl Into<String>>,
    version: u32,
    post_process: impl FnMut(FixtureState<'_>) -> PostResult<T>,
    is_git_version_compatible: impl FnOnce((u8, u8, u8)) -> bool,
) -> Result<Option<(PathBuf, T)>> {
    scripted_fixture_read_only_with_args_inner(
        script_name,
        args,
        None,
        ArgsInHash::Yes,
        default_excludes(),
        Some((version, post_process)),
        archive_policy_for_git_version(is_git_version_compatible),
    )
    .map(|fixture| fixture.map(|(path, opt)| (path, opt.expect("post_process was provided"))))
}

/// Like [`scripted_fixture_read_only_with_args_single_archive`], but runs a Rust closure after the script completes.
///
/// See [`scripted_fixture_read_only_with_post`] for details on the closure behavior.
pub fn scripted_fixture_read_only_with_args_single_archive_with_post<T>(
    script_name: impl AsRef<Path>,
    args: impl IntoIterator<Item = impl Into<String>>,
    version: u32,
    post_process: impl FnMut(FixtureState<'_>) -> PostResult<T>,
) -> Result<(PathBuf, T)> {
    scripted_fixture_read_only_with_args_inner(
        script_name,
        args,
        None,
        ArgsInHash::No,
        default_excludes(),
        Some((version, post_process)),
        ArchivePolicy::Normal,
    )
    .map(|fixture| {
        let (path, opt) = fixture.expect("normal fixtures fall back to generation");
        (path, opt.expect("post_process was provided"))
    })
}

/// Like [`scripted_fixture_read_only_with_args_single_archive_with_git_version()`], but runs a Rust closure after the
/// script completes.
pub fn scripted_fixture_read_only_with_args_single_archive_with_post_with_git_version<T>(
    script_name: impl AsRef<Path>,
    args: impl IntoIterator<Item = impl Into<String>>,
    version: u32,
    post_process: impl FnMut(FixtureState<'_>) -> PostResult<T>,
    is_git_version_compatible: impl FnOnce((u8, u8, u8)) -> bool,
) -> Result<Option<(PathBuf, T)>> {
    scripted_fixture_read_only_with_args_inner(
        script_name,
        args,
        None,
        ArgsInHash::No,
        default_excludes(),
        Some((version, post_process)),
        archive_policy_for_git_version(is_git_version_compatible),
    )
    .map(|fixture| fixture.map(|(path, opt)| (path, opt.expect("post_process was provided"))))
}

/// Like [`scripted_fixture_writable`], but runs a Rust closure after the script completes.
///
/// - `version` should be incremented when the closure's behavior changes to invalidate the cache.
/// - The closure receives a [`FixtureState`] enum indicating whether the fixture is newly created
///   (`Fresh`) or was loaded from cache (`Cached`). Both variants carry the fixture directory path.
/// - For `Fresh` fixtures, the closure can modify the directory and compute values.
/// - For `Cached` fixtures, the closure should only compute values without modifications.
/// - The closure always runs, ensuring the returned value is always available.
pub fn scripted_fixture_writable_with_post<T>(
    script_name: impl AsRef<Path>,
    version: u32,
    post_process: impl FnMut(FixtureState<'_>) -> PostResult<T>,
) -> Result<(tempfile::TempDir, T)> {
    scripted_fixture_writable_with_args_inner(
        script_name,
        None::<String>,
        Creation::CopyFromReadOnly,
        ArgsInHash::Yes,
        default_excludes(),
        Some((version, post_process)),
        ArchivePolicy::Normal,
    )
    .map(|fixture| {
        let (tmp, opt) = fixture.expect("normal fixtures fall back to generation");
        (tmp, opt.expect("post_process was provided"))
    })
}

/// Like [`scripted_fixture_writable_with_git_version()`], but runs a Rust closure after the script completes.
pub fn scripted_fixture_writable_with_post_with_git_version<T>(
    script_name: impl AsRef<Path>,
    version: u32,
    post_process: impl FnMut(FixtureState<'_>) -> PostResult<T>,
    is_git_version_compatible: impl FnOnce((u8, u8, u8)) -> bool,
) -> Result<Option<(tempfile::TempDir, T)>> {
    scripted_fixture_writable_with_args_with_post_with_git_version(
        script_name,
        None::<String>,
        Creation::CopyFromReadOnly,
        version,
        post_process,
        is_git_version_compatible,
    )
}

/// Like [`scripted_fixture_writable_with_args`], but runs a Rust closure after the script completes.
///
/// See [`scripted_fixture_writable_with_post`] for details on the closure behavior.
pub fn scripted_fixture_writable_with_args_with_post<T>(
    script_name: impl AsRef<Path>,
    args: impl IntoIterator<Item = impl Into<String>>,
    mode: Creation,
    version: u32,
    post_process: impl FnMut(FixtureState<'_>) -> PostResult<T>,
) -> Result<(tempfile::TempDir, T)> {
    scripted_fixture_writable_with_args_inner(
        script_name,
        args,
        mode,
        ArgsInHash::Yes,
        default_excludes(),
        Some((version, post_process)),
        ArchivePolicy::Normal,
    )
    .map(|fixture| {
        let (tmp, opt) = fixture.expect("normal fixtures fall back to generation");
        (tmp, opt.expect("post_process was provided"))
    })
}

/// Like [`scripted_fixture_writable_with_args_with_git_version()`], but runs a Rust closure after the script completes.
pub fn scripted_fixture_writable_with_args_with_post_with_git_version<T>(
    script_name: impl AsRef<Path>,
    args: impl IntoIterator<Item = impl Into<String>>,
    mode: Creation,
    version: u32,
    post_process: impl FnMut(FixtureState<'_>) -> PostResult<T>,
    is_git_version_compatible: impl FnOnce((u8, u8, u8)) -> bool,
) -> Result<Option<(tempfile::TempDir, T)>> {
    scripted_fixture_writable_with_args_inner(
        script_name,
        args,
        mode,
        ArgsInHash::Yes,
        default_excludes(),
        Some((version, post_process)),
        archive_policy_for_git_version(is_git_version_compatible),
    )
    .map(|fixture| fixture.map(|(tmp, opt)| (tmp, opt.expect("post_process was provided"))))
}

/// Like [`scripted_fixture_writable_with_args_single_archive`], but runs a Rust closure after the script completes.
///
/// See [`scripted_fixture_writable_with_post`] for details on the closure behavior.
pub fn scripted_fixture_writable_with_args_single_archive_with_post<T>(
    script_name: impl AsRef<Path>,
    args: impl IntoIterator<Item = impl Into<String>>,
    mode: Creation,
    version: u32,
    post_process: impl FnMut(FixtureState<'_>) -> PostResult<T>,
) -> Result<(tempfile::TempDir, T)> {
    scripted_fixture_writable_with_args_inner(
        script_name,
        args,
        mode,
        ArgsInHash::No,
        default_excludes(),
        Some((version, post_process)),
        ArchivePolicy::Normal,
    )
    .map(|fixture| {
        let (tmp, opt) = fixture.expect("normal fixtures fall back to generation");
        (tmp, opt.expect("post_process was provided"))
    })
}

/// Like [`scripted_fixture_writable_with_args_single_archive_with_git_version()`], but runs a Rust closure after the
/// script completes.
pub fn scripted_fixture_writable_with_args_single_archive_with_post_with_git_version<T>(
    script_name: impl AsRef<Path>,
    args: impl IntoIterator<Item = impl Into<String>>,
    mode: Creation,
    version: u32,
    post_process: impl FnMut(FixtureState<'_>) -> PostResult<T>,
    is_git_version_compatible: impl FnOnce((u8, u8, u8)) -> bool,
) -> Result<Option<(tempfile::TempDir, T)>> {
    scripted_fixture_writable_with_args_inner(
        script_name,
        args,
        mode,
        ArgsInHash::No,
        default_excludes(),
        Some((version, post_process)),
        archive_policy_for_git_version(is_git_version_compatible),
    )
    .map(|fixture| fixture.map(|(tmp, opt)| (tmp, opt.expect("post_process was provided"))))
}

/// Execute a Rust closure in a directory, returning an absolute read-only fixture path.
///
/// Like [`scripted_fixture_read_only()`], the returned path and the path passed to the closure are absolute,
/// without resolving symlinks or introducing Windows verbatim prefixes.
///
/// - `version` should be incremented when the closure's behavior changes to invalidate the cache.
/// - `name` is used to identify this fixture for caching purposes and should be unique within the crate.
/// - `make_fixture(fixture_state)` is the closure that creates the fixture, with the `fixture_state`,
///   indicating whether or not the fixture should be written to.
///
/// This is an alternative to script-based fixtures that allows creating fixtures in pure Rust,
/// while still benefiting from the caching system.
///
/// ### Archive Creation
///
/// Just like script-based fixtures, the result is cached and compressed archives can be created.
/// Increment the `version` number whenever the closure's behavior changes to force recreation.
///
/// #### Disable Archive Creation
///
/// Archives can be disabled by using `.gitignore` specifications,
/// for example `generated-archives/rust-*.tar` or `generated-archives/rust-*.tar.xz`
/// in the `tests/fixtures` directory.
/// With the `worktree-exclusions` feature, tracked archives are regenerated despite matching ignore rules.
///
/// ### Example
///
/// ```no_run
/// use gix_testtools::{TestResult, FixtureState};
///
/// #[test]
/// fn test_with_rust_fixture() -> TestResult {
///     let (dir, _) = gix_testtools::rust_fixture_read_only("my_fixture", 1, |state| {
///         if let FixtureState::Uninitialized(path) = state {
///             std::fs::write(path.join("file.txt"), "content")?;
///         }
///         Ok(())
///     })?;
///     assert!(dir.join("file.txt").exists());
///     Ok(())
/// }
/// ```
pub fn rust_fixture_read_only<T, F>(name: &str, version: u32, make_fixture: F) -> Result<(PathBuf, T)>
where
    F: FnOnce(FixtureState<'_>) -> PostResult<T>,
{
    rust_fixture_read_only_inner(name, version, None, make_fixture, None, default_excludes())
}

/// Execute a Rust closure in a directory, returning a writable temporary directory.
///
/// The closure is used to create a fixture in the given directory.
/// The resulting directory is writable and will be automatically cleaned up when the returned
/// [`tempfile::TempDir`] is dropped.
/// It may be called multiple times, and the returned `T` will be primed on the final, writable location.
///
/// `version` should be incremented when the closure's behavior changes to invalidate the cache.
/// `name` is used to identify this fixture for caching purposes and should be unique within the crate.
///
/// ### Example
///
/// ```no_run
/// use gix_testtools::{TestResult, Creation, FixtureState};
///
/// #[test]
/// fn test_with_writable_rust_fixture() -> TestResult {
///     let (dir, ()) = gix_testtools::rust_fixture_writable("my_fixture", 1, Creation::CopyFromReadOnly, |state| {
///         if let FixtureState::Uninitialized(path) = state {
///             std::fs::write(path.join("file.txt"), "content")?;
///         }
///         Ok(())
///     })?;
///     // Can modify files in dir
///     std::fs::write(dir.path().join("new_file.txt"), "new content")?;
///     Ok(())
/// }
/// ```
pub fn rust_fixture_writable<T, F>(
    name: &str,
    version: u32,
    mode: Creation,
    make_fixture: F,
) -> Result<(tempfile::TempDir, T)>
where
    F: FnMut(FixtureState<'_>) -> PostResult<T>,
{
    rust_fixture_writable_inner(name, version, None, make_fixture, mode, default_excludes())
}

fn rust_fixture_writable_inner<T, F>(
    name: &str,
    version: u32,
    object_hash: Option<gix_hash::Kind>,
    mut make_fixture: F,
    mode: Creation,
    excludes: &dyn IsExcluded,
) -> Result<(tempfile::TempDir, T)>
where
    F: FnMut(FixtureState<'_>) -> PostResult<T>,
{
    let dst = tempfile::TempDir::new()?;
    let res = match mode {
        Creation::CopyFromReadOnly => {
            let (ro_dir, _res_ignored) =
                rust_fixture_read_only_inner(name, version, object_hash, &mut make_fixture, None, excludes)?;
            copy_recursively_into_existing_dir(ro_dir, dst.path())?;
            make_fixture(FixtureState::Fresh(dst.path()))?
        }
        Creation::Execute => {
            let (_, res) =
                rust_fixture_read_only_inner(name, version, object_hash, make_fixture, Some(dst.path()), excludes)?;
            res
        }
    };
    Ok((dst, res))
}

fn rust_fixture_read_only_inner<T, F>(
    name: &str,
    version: u32,
    object_hash: Option<gix_hash::Kind>,
    make_fixture: F,
    destination_dir: Option<&Path>,
    excludes: &dyn IsExcluded,
) -> Result<(PathBuf, T)>
where
    F: FnOnce(FixtureState<'_>) -> PostResult<T>,
{
    // Assure tempfiles get removed when aborting the test.
    gix_tempfile::signal::setup(
        gix_tempfile::signal::handler::Mode::DeleteTempfilesOnTerminationAndRestoreDefaultBehaviour,
    );

    // For Rust fixtures, the identity is simply the provided version number.
    // Users must increment this manually when the closure behavior changes.
    let script_identity = version;
    let object_hash = object_hash.unwrap_or_else(self::object_hash);
    // Include both hashes to avoid reusing legacy archives or directories containing another hash's data.
    let archive_name = format!("rust-{name}_{object_hash}");
    let fixture_base = fixture_base();

    let archive_file_path = fixture_base
        .join(ARCHIVE_DIR_NAME)
        .join(format!("{archive_name}.{}", tar_extension()));
    let (force_run, script_result_directory) = force_and_dir(
        destination_dir,
        &fixture_base,
        &archive_name,
        Some(object_hash),
        &script_identity,
        None,
    )?;
    let _marker = marker_if_needed(destination_dir, archive_name)?;

    run_fixture_generator_with_marker_handling(
        &archive_file_path,
        &script_result_directory,
        script_identity,
        force_run,
        ArchivePolicy::Normal,
        excludes,
        &format!("using Rust closure '{name}'"),
        make_fixture,
    )
    .map(|res| {
        (
            script_result_directory,
            res.expect("normal fixtures fall back to generation"),
        )
    })
}

// We may assume that destination_dir is already unique (i.e. temp-dir) if present - thus there is no need for a lock,
// and we can execute closures in parallel. Otherwise, we need to acquire a lock to ensure that only one closure is running at a time.
fn marker_if_needed(
    destination_dir: Option<&Path>,
    archive_name: impl AsRef<Path>,
) -> Result<Option<gix_lock::Marker>> {
    Ok(destination_dir
        .is_none()
        .then(|| {
            gix_lock::Marker::acquire_to_hold_resource(
                archive_name,
                gix_lock::acquire::Fail::AfterDurationWithBackoff(Duration::from_mins(6)),
                None,
                Default::default(),
            )
        })
        .transpose()?)
}

fn force_and_dir(
    destination_dir: Option<&Path>,
    fixture_base: &Path,
    archive_name: impl AsRef<Path>,
    object_hash: Option<gix_hash::Kind>,
    script_identity: &dyn std::fmt::Display,
    cache_variant: Option<&str>,
) -> std::io::Result<(bool, PathBuf)> {
    let (force_run, dir) = destination_dir.map_or_else(
        || {
            let mut dir = fixture_base.join(
                Path::new("generated-do-not-edit")
                    .join(archive_name)
                    .join(object_hash.unwrap_or_else(self::object_hash).to_string()),
            );
            if let Some(cache_variant) = cache_variant {
                dir = dir.join(cache_variant);
            }
            let dir = dir.join(format!("{}-{}", script_identity, family_name()));
            (false, dir)
        },
        |d| (true, d.to_owned()),
    );
    Ok((force_run, std::path::absolute(dir)?))
}

#[expect(clippy::too_many_arguments)]
fn run_fixture_generator_with_marker_handling<T, F>(
    archive_file_path: &Path,
    script_result_directory: &Path,
    script_identity: u32,
    force_run: bool,
    archive_policy: ArchivePolicy,
    excludes: &dyn IsExcluded,
    description: &str,
    make_fixture: F,
) -> Result<Option<T>>
where
    F: FnOnce(FixtureState<'_>) -> PostResult<T>,
{
    let failure_marker = script_result_directory.join("_invalid_state_due_to_script_failure_");
    if force_run || !script_result_directory.is_dir() || failure_marker.is_file() {
        if failure_marker.is_file() {
            std::fs::remove_dir_all(script_result_directory).map_err(|err| {
                format!(
                    "Failed to remove \"{}\", please try to do that by hand. Original error: {err}",
                    script_result_directory.display()
                )
            })?;
        }
        std::fs::create_dir_all(script_result_directory)?;
        // An explicit destination requests execution in that exact location. Normal archives may contain absolute
        // paths (for example linked-worktree administration files), so extracting one would violate that contract.
        // Preferred and required archives remain authoritative even with an explicit destination.
        if !force_run || archive_policy != ArchivePolicy::Normal {
            match extract_archive(
                archive_file_path,
                script_result_directory,
                script_identity,
                archive_policy.ignores_archive_override(),
            ) {
                Ok((archive_id, platform)) => {
                    eprintln!(
                        "Extracted fixture from archive \"{}\" ({archive_id}, {platform:?})",
                        archive_file_path.display()
                    );
                    return make_fixture(FixtureState::Fresh(script_result_directory)).map(Some);
                }
                Err(err) => {
                    let archive_missing = err.kind() == std::io::ErrorKind::NotFound;
                    let generation_allowed = archive_policy.allows_generation();
                    if !generation_allowed || !archive_missing {
                        // Remove incomplete output, or an empty required-fixture directory that a later call could
                        // mistake for a valid cached fixture.
                        std::fs::remove_dir_all(script_result_directory).map_err(|cleanup_err| {
                            format!(
                                "Failed to remove incomplete fixture at \"{}\": {cleanup_err}",
                                script_result_directory.display()
                            )
                        })?;
                    }
                    if !generation_allowed {
                        if archive_missing {
                            return Ok(None);
                        }
                        return Err(err.into());
                    }
                    if !archive_missing {
                        eprintln!("failed to extract \"{}\": {err}", archive_file_path.display());
                        std::fs::create_dir_all(script_result_directory)?;
                    } else if !excludes.is_excluded(archive_file_path) {
                        eprintln!(
                            "Archive at \"{}\" not found, creating fixture {description}",
                            archive_file_path.display()
                        );
                    }
                }
            }
        }
        let res = match make_fixture(FixtureState::Uninitialized(script_result_directory)) {
            Ok(value) => value,
            Err(err) => {
                write_failure_marker(&failure_marker);
                return Err(err);
            }
        };
        if !force_run {
            create_archive_if_we_should(script_result_directory, archive_file_path, script_identity, excludes)
                .inspect_err(|_err| {
                    write_failure_marker(&failure_marker);
                })?;
        }
        Ok(Some(res))
    } else {
        make_fixture(FixtureState::Fresh(script_result_directory)).map(Some)
    }
}

fn scripted_fixture_read_only_with_args_inner<F, T>(
    script_name: impl AsRef<Path>,
    args: impl IntoIterator<Item = impl Into<String>>,
    destination_dir: Option<&Path>,
    args_in_hash: ArgsInHash,
    excludes: &dyn IsExcluded,
    post_process: Option<(u32, F)>,
    archive_policy: ArchivePolicy,
) -> Result<Option<(PathBuf, Option<T>)>>
where
    F: FnMut(FixtureState<'_>) -> PostResult<T>,
{
    // Assure tempfiles get removed when aborting the test.
    gix_tempfile::signal::setup(
        gix_tempfile::signal::handler::Mode::DeleteTempfilesOnTerminationAndRestoreDefaultBehaviour,
    );

    let object_hash = object_hash();

    let script_location = script_name.as_ref();
    let fixture_base = fixture_base();
    let script_path = fixture_path(script_location);
    let is_bash_fixture = script_location.extension().is_some_and(|ext| ext == "sh");

    // keep this lock to assure we don't return unfinished directories for threaded callers
    let args: Vec<String> = args.into_iter().map(Into::into).collect();
    let post_version = post_process.as_ref().map(|(v, _)| *v);
    let script_identity = {
        let mut map = SCRIPT_IDENTITY.lock();
        let init = if is_sha1(object_hash) {
            script_path.clone()
        } else {
            script_path.clone().join(object_hash.to_string())
        };
        let key = args.iter().fold(init, |p, a| p.join(a));
        // Include post_version in the key if present
        let key = if let Some(v) = post_version {
            key.join(format!("post-v{v}"))
        } else {
            key
        };
        map.entry(key)
            .or_insert_with(|| {
                let crc_value = crc::Crc::<u32>::new(&crc::CRC_32_CKSUM);
                let mut crc_digest = crc_value.digest();
                let script = std::fs::read(&script_path).unwrap_or_else(|err| {
                    panic!(
                        "file \"{}\" in CWD \"{}\" could not be read: {err}",
                        script_path.display(),
                        env::current_dir().expect("valid cwd").display(),
                    )
                });
                crc_digest.update(&script);
                // Only fixtures using the preflight need regeneration when its implementation changes.
                if is_bash_fixture && script.contains_str("gix_testtools_require_symlinks") {
                    crc_digest.update(BASH_FIXTURE_PRELUDE.as_bytes());
                }
                for arg in &args {
                    crc_digest.update(arg.as_bytes());
                }
                // Hash the post_process version if present
                if let Some(v) = post_version {
                    crc_digest.update(&v.to_le_bytes());
                }
                crc_digest.finalize()
            })
            .to_owned()
    };

    let script_basename = script_location.file_stem().unwrap_or(script_location.as_os_str());
    let archive_file_path = fixture_base.join(ARCHIVE_DIR_NAME).join({
        let suffix = match args_in_hash {
            ArgsInHash::Yes => {
                let mut suffix = args.join("_");
                if !suffix.is_empty() {
                    suffix.insert(0, '_');
                }
                suffix.replace(['\\', '/', ' ', '.'], "_")
            }
            ArgsInHash::No => "".into(),
        };
        // Dots are escaped in argument suffixes, keeping post-processing distinct from script arguments.
        let post_suffix = post_version.map_or_else(String::new, |version| format!(".post-v{version}"));
        let potential_hash_suffix = if is_sha1(object_hash) {
            "".into()
        } else {
            format!("_{object_hash}")
        };
        format!(
            "{}{suffix}{post_suffix}{potential_hash_suffix}.{}",
            script_basename.to_str().expect("valid UTF-8"),
            tar_extension()
        )
    });
    let (force_run, script_result_directory) = force_and_dir(
        destination_dir,
        &fixture_base,
        script_basename,
        Some(object_hash),
        &script_identity,
        archive_policy.cache_variant(),
    )?;
    let script_identity_for_archive = match args_in_hash {
        ArgsInHash::Yes => script_identity,
        ArgsInHash::No => 0,
    };
    let script_absolute_path = env::current_dir()?.join(&script_path);
    let shared_cache = if !force_run
        && archive_policy == ArchivePolicy::Normal
        && fixture_cache::Cache::is_requested_from_env()
        && (env::var_os("GIX_TEST_IGNORE_ARCHIVES").is_some() || !archive_file_path.try_exists()?)
        && (should_skip_all_archive_creation() || excludes.is_excluded(&archive_file_path))
    {
        fixture_cache::Cache::from_env(&script_path, &args, object_hash, script_identity, post_version)?
    } else {
        None
    };
    let post_process_closure = post_process.map(|(_, f)| f);
    let make_fixture = |fixture_state: FixtureState<'_>| {
        if let FixtureState::Uninitialized(dir) = fixture_state {
            // Bash 3.2 loses BASH_SOURCE after calling functions defined by `-c`. Sourcing a
            // temporary prelude file preserves script context without exporting functions.
            let prelude_file = if is_bash_fixture {
                let mut file = tempfile::NamedTempFile::new()?;
                std::io::Write::write_all(file.as_file_mut(), BASH_FIXTURE_PRELUDE.as_bytes())?;
                Some(file)
            } else {
                None
            };
            let mut cmd = if let Some(file) = prelude_file.as_ref() {
                let mut cmd = command_with_environment_snapshot(bash_program());
                let prelude_path = gix_path::from_bstring(
                    gix_path::to_unix_separators_on_windows(gix_path::into_bstr(file.path())?).into_owned(),
                )?;
                cmd.arg("-c")
                    .arg("source \"$1\" || exit; shift; source \"$0\" \"$@\"")
                    .arg(&script_absolute_path)
                    .arg(prelude_path);
                cmd
            } else {
                command_with_environment_snapshot(&script_absolute_path)
            };
            let output = match configure_command(&mut cmd, object_hash, &args, dir).output() {
                    Ok(out) => out,
                    Err(err)
                        if !is_bash_fixture
                            && (err.kind() == std::io::ErrorKind::PermissionDenied
                                || err.raw_os_error() == Some(193)) /* windows */ =>
                    {
                        cmd = command_with_environment_snapshot(bash_program());
                        configure_command(cmd.arg(&script_absolute_path), object_hash, &args, dir).output()?
                    }
                    Err(err) => return Err(err.into()),
                };
            if !output.status.success() {
                eprintln!("stdout: {}", output.stdout.as_bstr());
                eprintln!("stderr: {}", output.stderr.as_bstr());
                return Err(format!(
                    "fixture script {} failed with {}",
                    command_description(&cmd),
                    output.status
                )
                .into());
            }
        }
        if let Some(mut f) = post_process_closure {
            f(fixture_state).map(Some)
        } else {
            Ok(None)
        }
    };

    if let Some(cache) = shared_cache {
        return Ok(Some(cache.obtain(make_fixture)?));
    }
    let _marker = marker_if_needed(destination_dir, script_basename)?;
    let res = run_fixture_generator_with_marker_handling(
        &archive_file_path,
        &script_result_directory,
        script_identity_for_archive,
        force_run,
        archive_policy,
        excludes,
        &format!("using script \"{}\"", script_location.display()),
        make_fixture,
    )?;

    Ok(res.map(|res| (script_result_directory, res)))
}

/// Returns the hash function that is used when creating or loading test fixtures.
///
/// The value returned is derived from the environment variable `GIX_TEST_FIXTURE_HASH`.
/// Use this, e. g., when you need to run different assertions depending on the hash
/// function used in a specific fixture.
///
/// Returns `None` if the environment variable isn't set.
///
/// # Panics
///
/// If the value set in `GIX_TEST_FIXTURE_HASH` is not valid.
pub fn object_hash_from_env() -> Option<gix_hash::Kind> {
    static FIXTURE_HASH: LazyLock<Option<gix_hash::Kind>> = LazyLock::new(|| {
        env::var_os("GIX_TEST_FIXTURE_HASH").and_then(|value| value.into_string().ok()).map(|object_kind| {
        gix_hash::Kind::from_str(&object_kind).unwrap_or_else(|_| {
                    panic!(
                        "GIX_TEST_FIXTURE_HASH was set to {object_kind} which is an invalid value. Valid values are {}. Exiting.",
                        gix_hash::Kind::all().iter().map(std::string::ToString::to_string).collect::<Vec<_>>().join(", ")
                    )
                })
    })
    });
    *FIXTURE_HASH
}

/// Like [`object_hash_from_env()`], but returns the default hash if `GIX_TEST_FIXTURE_HASH` is not set.
pub fn object_hash() -> gix_hash::Kind {
    object_hash_from_env().unwrap_or_default()
}

fn is_sha1(kind: gix_hash::Kind) -> bool {
    kind.len_in_bytes() == 20
}

/// Run `git` in `current_dir` with shell-like whitespace-separated `arguments`, returning stdout as UTF-8.
///
/// Note that Git is run as isolated as possible, just like scripts.
///
/// Arguments may be split across multiple lines. Single and double quotes can be used to keep whitespace
/// within an argument, for example `commit -m 'a message with spaces'`.
pub fn git(current_dir: impl AsRef<Path>, arguments: &str) -> Result<String> {
    let args = split_git_arguments(arguments)?;
    let mut cmd = git_command(current_dir);
    let output = cmd.args(args).output()?;
    if !output.status.success() {
        return Err(format!(
            "{} failed with status {}\nstdout: {}\nstderr: {}",
            command_description(&cmd),
            output.status,
            output.stdout.as_bstr(),
            output.stderr.as_bstr()
        )
        .into());
    }
    Ok(String::from_utf8(output.stdout)?)
}

fn command_description(cmd: &std::process::Command) -> String {
    format!(
        "{:?} {:?} in {:?}",
        cmd.get_program(),
        cmd.get_args().collect::<Vec<_>>(),
        cmd.get_current_dir().unwrap_or_else(|| Path::new(".")),
    )
}

/// Prepare an isolated Git command in `current_dir`.
///
/// Repository discovery may walk above `current_dir`, which allows commands from fixture subdirectories.
///
/// Supported parent variables are captured at construction, so subsequent process-wide changes
/// cannot bypass the command's isolation before it is spawned.
/// Use this when [`git()`] cannot express the arguments, input, or expected exit status. Standard I/O
/// follows [`std::process::Command`] defaults. Add test-specific environment overrides only after
/// calling this helper, and point any repository or file overrides at disposable test data.
pub fn git_command(current_dir: impl AsRef<Path>) -> std::process::Command {
    let mut cmd = command_with_environment_snapshot(gix_path::env::exe_invocation());
    configure_git_environment(&mut cmd, current_dir.as_ref()).current_dir(current_dir);
    cmd
}

/// Snapshot the variables needed by fixture tools and isolated tests. Clearing inheritance also
/// prevents `GIT_*` variables added by a serial test after configuration from reaching the child.
fn command_with_environment_snapshot(program: impl AsRef<OsStr>) -> std::process::Command {
    const INHERITED: &[&str] = &[
        // Executable lookup, temporary paths, locale, and dynamic libraries.
        "PATH",
        "HOME",
        "TMPDIR",
        "TMP",
        "TEMP",
        "LANG",
        "LC_ALL",
        "LC_CTYPE",
        "LC_MESSAGES",
        "TZ",
        "LD_LIBRARY_PATH",
        "DYLD_LIBRARY_PATH",
        "DYLD_FALLBACK_LIBRARY_PATH",
        // The Apple Git shim uses the selected developer tools.
        "DEVELOPER_DIR",
        "SDKROOT",
        "TOOLCHAINS",
        // Windows and Git Bash runtime settings.
        "SystemRoot",
        "SystemDrive",
        "WINDIR",
        "COMSPEC",
        "PATHEXT",
        "USERPROFILE",
        "HOMEDRIVE",
        "HOMEPATH",
        "APPDATA",
        "LOCALAPPDATA",
        "ProgramData",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramW6432",
        "MSYSTEM",
        "MSYS2_PATH_TYPE",
        "MSYS2_ARG_CONV_EXCL",
        "MSYS2_ENV_CONV_EXCL",
        // Fixture generation and the test runner, including tests relaunched in a child.
        "CI",
        "GITHUB_ACTIONS",
        "DEBUG_FIXTURE",
        "LLVM_PROFILE_FILE",
        "RUST_BACKTRACE",
        "RUST_LIB_BACKTRACE",
    ];
    let mut cmd = std::process::Command::new(program);
    let inherited = INHERITED
        .iter()
        .filter_map(|&name| env::var_os(name).map(|value| (name, value)));
    let test_settings = env::vars_os().filter(|(name, _)| {
        let name = name.as_encoded_bytes();
        [b"GIX_TEST_".as_slice(), b"INSTA_"].into_iter().any(|prefix| {
            if cfg!(windows) {
                name.get(..prefix.len())
                    .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
            } else {
                name.starts_with(prefix)
            }
        })
    });
    cmd.env_clear().envs(inherited).envs(test_settings);
    cmd
}

/// Isolate Git's environment in the current process, restoring only the variables it alters on drop.
///
/// Uses the same settings as [`configure_git_environment()`], with a temporary XDG configuration
/// directory kept alive by the returned guard. No subprocess is started and the working directory
/// is not changed. Chain test-specific overrides onto the returned [`Env`], or use a separate
/// [`Env`] guard so those changes are restored too.
///
/// Use this in `#[serial]` tests instead of [`run_in_isolated_process()`]. The caller must serialize
/// all access to the process environment for the guard's entire lifetime, including its drop.
/// A serial test attribute only coordinates tests using the same serialization lock; it does not
/// protect against other tests or background threads accessing the environment. Use subprocess
/// isolation when this coordination is not possible.
///
/// Nested guards must be dropped in reverse creation order. Only variables set or unset through
/// the guard are restored, including when unwinding a panic; unrelated changes are left alone.
/// Working-directory changes still require a separate [`set_current_dir()`] guard.
pub fn isolate_git_environment() -> Result<Env<'static>> {
    let config_dir = tempfile::TempDir::new()?;
    let mut cmd = std::process::Command::new(gix_path::env::exe_invocation());
    configure_git_environment(&mut cmd, config_dir.path());
    let mut guard = Env {
        altered_vars: Vec::new(),
        _config_dir: Some(config_dir),
    };
    for (name, value) in cmd.get_envs() {
        guard.set_or_unset(Cow::Owned(name.to_owned()), value);
    }
    Ok(guard)
}

/// Rerun the current libtest test in an isolated subprocess, returning `true` in the parent.
///
/// Call this at the start of tests that must exercise APIs reading the process environment, and
/// return immediately when it returns `true`. In the child it returns `false`, allowing the test
/// body to run with Git configuration sanitized before any test threads start. Only this test is
/// run in the child, so process-wide environment or working-directory changes cannot race other tests.
/// Parent-side setup and spawning share the default `serial_test` lock with `#[serial]` tests, so
/// they cannot capture temporary environment values. The lock is released before waiting for the
/// child, allowing isolated tests to run concurrently. This must not run in a `#[parallel]` scope.
/// For serial tests that restore their process-wide changes, prefer [`isolate_git_environment()`].
pub fn run_in_isolated_process() -> Result<bool> {
    let Some((child, _config_dir)) = spawn_isolated_test()? else {
        return Ok(false);
    };
    let output = child.wait_with_output()?;
    if !output.status.success() {
        let thread = std::thread::current();
        let name = thread.name().expect("spawning validated the named libtest thread");
        return Err(format!(
            "isolated test {name} failed with {}\nstdout: {}\nstderr: {}",
            output.status,
            output.stdout.as_bstr(),
            output.stderr.as_bstr()
        )
        .into());
    }
    Ok(true)
}

const ISOLATED_TEST_NAME: &str = "GIX_TESTTOOLS_CHILD_TEST_NAME";

#[serial_test::serial]
fn spawn_isolated_test() -> Result<Option<(std::process::Child, tempfile::TempDir)>> {
    let thread = std::thread::current();
    let name = thread
        .name()
        .ok_or("isolation must be requested from a named libtest thread")?;
    if env::var_os(ISOLATED_TEST_NAME).as_deref() == Some(OsStr::new(name)) {
        return Ok(None);
    }
    Ok(Some(spawn_test(
        command_with_environment_snapshot(env::current_exe()?),
        name,
    )?))
}

/// Call under the default `serial_test` lock, including when capturing the command's environment.
fn spawn_test(mut cmd: std::process::Command, name: &str) -> std::io::Result<(std::process::Child, tempfile::TempDir)> {
    let config_dir = tempfile::TempDir::new()?;
    let child = configure_git_environment(&mut cmd, config_dir.path())
        .args(["--exact", name, "--nocapture", "--test-threads=1", "--include-ignored"])
        .env(ISOLATED_TEST_NAME, name)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()?;
    Ok((child, config_dir))
}

fn split_git_arguments(input: &str) -> Result<Vec<String>> {
    let mut args = Vec::new();
    let mut arg = String::new();
    let mut quote = None;
    let mut has_arg = false;
    let mut chars = input.chars();

    while let Some(ch) = chars.next() {
        match quote {
            Some('\'') => {
                if ch == '\'' {
                    quote = None;
                } else {
                    arg.push(ch);
                }
            }
            Some('"') => {
                if ch == '"' {
                    quote = None;
                } else if ch == '\\' {
                    if let Some(next) = chars.next() {
                        arg.push(next);
                    }
                } else {
                    arg.push(ch);
                }
            }
            Some(_) => unreachable!("only single and double quotes are set"),
            None => {
                if ch.is_whitespace() {
                    if has_arg {
                        args.push(std::mem::take(&mut arg));
                        has_arg = false;
                    }
                } else if matches!(ch, '\'' | '"') {
                    quote = Some(ch);
                    has_arg = true;
                } else if ch == '\\' {
                    if let Some(next) = chars.next() {
                        arg.push(next);
                    }
                    has_arg = true;
                } else {
                    arg.push(ch);
                    has_arg = true;
                }
            }
        }
    }

    if let Some(quote) = quote {
        return Err(format!("unterminated {quote:?} quote in git arguments").into());
    }
    if has_arg {
        args.push(arg);
    }
    Ok(args)
}

/// Normalize debug-formatted `value` so one snapshot can be reused for SHA-1 and SHA-256 fixtures.
///
/// The helper rewrites 40- and 64-character hexadecimal object IDs to stable `Oid(<n>)`
/// placeholders in first-seen order while leaving the surrounding pretty-debug formatting untouched.
/// Debug wrappers like `Sha1(<hex>)` and `Sha256(<hex>)` are collapsed to the same placeholder.
/// It also returns the replaced object IDs in first-seen order, so `Oid(n)` can be looked up as
/// `result.1[n - 1]`.
pub fn normalize_debug_snapshot(value: &dyn std::fmt::Debug) -> (String, Vec<gix_hash::ObjectId>) {
    normalize_hashes(&format!("{value:#?}"))
}

/// Prepare a pretty-debug diagnostic for an `insta::assert_debug_snapshot!` assertion.
///
/// Apply literal `replacements` (and their debug-escaped spellings) in the given order, then normalize
/// object IDs with [`normalize_hashes()`]. Supply unstable path prefixes or port numbers explicitly,
/// preserving meaningful path suffixes. Windows paths also match without their verbatim prefix or
/// with forward slashes. Windows path suffixes use forward slashes; backslashes in
/// other input remain unchanged. Use complete paths for unquoted paths containing whitespace.
/// Platform-specific I/O messages and pretty-debug OS errors are replaced by their [`std::io::ErrorKind`].
/// Integer conversion error messages are normalized across Rust versions.
///
/// The returned value owns its text and implements both [`std::fmt::Debug`] and [`std::fmt::Display`]
/// without adding quotes or escaping newlines, so either `insta` snapshot macro can be used.
/// Use [`redact_display_snapshot()`] to format the input with `Display` instead of pretty-debug.
pub fn redact_debug_snapshot(
    value: &dyn std::fmt::Debug,
    replacements: &[(&str, &str)],
) -> impl std::fmt::Debug + std::fmt::Display + use<> {
    redact_snapshot(format!("{value:#?}"), replacements)
}

/// Prepare a display-formatted value for an `insta::assert_snapshot!` assertion.
///
/// Apply the same redactions as [`redact_debug_snapshot()`], but format the input with
/// [`std::fmt::Display`]. This also accepts already-formatted strings without adding quotes or
/// escaping newlines. The returned value owns its text and implements both `Display` and `Debug`,
/// so either `insta` snapshot macro can be used without changing the rendered text.
///
/// ```
/// let snapshot = gix_testtools::redact_display_snapshot(
///     &"read /tmp/random/repo/config failed",
///     &[("/tmp/random/repo", "<repo>")],
/// );
/// assert_eq!(snapshot.to_string(), "read <repo>/config failed");
/// ```
pub fn redact_display_snapshot(
    value: &dyn std::fmt::Display,
    replacements: &[(&str, &str)],
) -> impl std::fmt::Debug + std::fmt::Display + use<> {
    redact_snapshot(format!("{value}"), replacements)
}

fn redact_snapshot(
    mut text: String,
    replacements: &[(&str, &str)],
) -> impl std::fmt::Debug + std::fmt::Display + use<> {
    /// Owned redacted text rendered verbatim by both snapshot macros, without `String`'s debug quoting or escaping.
    struct Diagnostic(String);

    impl std::fmt::Display for Diagnostic {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str(&self.0)
        }
    }

    impl std::fmt::Debug for Diagnostic {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            std::fmt::Display::fmt(self, f)
        }
    }
    for (from, to) in replacements {
        let windows_path = from.contains('\\') || (cfg!(windows) && from.contains('/'));
        let mut prefixes = vec![(*from).to_owned()];
        if windows_path {
            let plain = match from.strip_prefix(r"\\?\") {
                Some(path) => path
                    .strip_prefix(r"UNC\")
                    .map_or_else(|| path.to_owned(), |path| format!(r"\\{path}")),
                None => (*from).to_owned(),
            };
            prefixes.push(plain.replace('\\', "/"));
            prefixes.push(plain);
        }
        prefixes.extend(prefixes.clone().iter().map(|prefix| {
            let escaped = format!("{prefix:?}");
            escaped[1..escaped.len() - 1].to_owned()
        }));
        prefixes.sort();
        prefixes.dedup();
        prefixes.sort_by_key(|prefix| std::cmp::Reverse(prefix.len()));
        for prefix in &prefixes {
            if !windows_path {
                text = text.replace(prefix, to);
                continue;
            }
            let paths: Vec<_> = text
                .match_indices(prefix.as_str())
                .map(|(start, _)| {
                    let suffix_start = start + prefix.len();
                    let quote = text[..start].chars().next_back().filter(|ch| matches!(ch, '\'' | '"'));
                    // ponytail: whitespace delimits unquoted paths; supply a complete path if it contains spaces.
                    let suffix_len = match quote {
                        Some('"') if text[..start].ends_with(r#"\""#) => text[suffix_start..].find(r#"\""#),
                        Some('\'') if text[..start].ends_with(r"\'") => text[suffix_start..].find(r"\'"),
                        Some(quote) => text[suffix_start..].find(quote),
                        None => text[suffix_start..].find(|ch: char| ch.is_whitespace() || matches!(ch, '\'' | '"')),
                    }
                    .unwrap_or(text.len() - suffix_start);
                    let end = suffix_start + suffix_len;
                    let suffix = text[suffix_start..end].replace(r"\\", "/").replace('\\', "/");
                    (start, end, format!("{to}{suffix}"))
                })
                .collect();
            for (start, end, replacement) in paths.into_iter().rev() {
                text.replace_range(start..end, &replacement);
            }
        }
    }
    let os_errors: Vec<_> = text
        .split("(os error ")
        .skip(1)
        .filter_map(|tail| tail.split_once(')')?.0.parse::<i32>().ok())
        .map(std::io::Error::from_raw_os_error)
        .collect();
    for err in os_errors {
        text = text.replace(&err.to_string(), &format!("{:?}", err.kind()));
    }
    let os_debug: Vec<_> = text
        .match_indices("Os {\n")
        .filter_map(|(start, _)| {
            let line = text[start + "Os {\n".len()..].lines().next()?;
            let code = line.trim().strip_prefix("code: ")?.strip_suffix(',')?.parse().ok()?;
            let err = std::io::Error::from_raw_os_error(code);
            let indent = " ".repeat((line.len() - line.trim_start().len()).saturating_sub(4));
            Some((
                format!("{err:#?}").replace('\n', &format!("\n{indent}")),
                format!("{:?}", err.kind()),
            ))
        })
        .collect();
    for (from, to) in os_debug {
        text = text.replace(&from, &to);
    }
    for message in [
        "number too small to fit in target type",
        "number too large to fit in target type",
    ] {
        text = text.replace(message, "out of range integral type conversion attempted");
    }
    Diagnostic(normalize_hashes(&text).0)
}

/// Normalize 40- and 64-character hexadecimal object IDs in `input`.
///
/// This is like [`normalize_debug_snapshot()`], but operates on already-formatted text.
pub fn normalize_hashes(input: &str) -> (String, Vec<gix_hash::ObjectId>) {
    let mut out = String::with_capacity(input.len());
    let mut seen = HashMap::<gix_hash::ObjectId, usize>::new();
    let mut removed = Vec::<gix_hash::ObjectId>::new();
    let mut chars = input.chars().peekable();
    let mut hex = String::new();

    while let Some(ch) = chars.next() {
        if ch.is_ascii_hexdigit() {
            hex.clear();
            hex.push(ch);
            while let Some(ch) = chars.next_if(char::is_ascii_hexdigit) {
                hex.push(ch);
            }

            if let Some(oid) = raw_object_id(&hex) {
                strip_debug_hash_wrapper(&mut out, &mut chars);
                push_normalized_oid(oid, &mut seen, &mut removed, &mut out);
            } else {
                out.push_str(&hex);
            }
        } else {
            out.push(ch);
        }
    }
    (out, removed)
}

fn raw_object_id(input: &str) -> Option<gix_hash::ObjectId> {
    if !matches!(input.len(), 40 | 64) {
        return None;
    }
    gix_hash::ObjectId::from_hex(input.as_bytes()).ok()
}

fn strip_debug_hash_wrapper(out: &mut String, chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    if !matches!(chars.peek(), Some(')')) {
        return;
    }
    // The `Sha1(` / `Sha256(` prefix was already copied before the hex run was
    // recognized as an object ID. Remove it, then consume the matching `)`.
    let consume_closing_parenthesis = if out.ends_with("Sha1(") {
        out.truncate(out.len() - "Sha1(".len());
        true
    } else if out.ends_with("Sha256(") {
        out.truncate(out.len() - "Sha256(".len());
        true
    } else {
        false
    };
    if consume_closing_parenthesis {
        chars.next();
    }
}

fn push_normalized_oid(
    oid: gix_hash::ObjectId,
    seen: &mut HashMap<gix_hash::ObjectId, usize>,
    removed: &mut Vec<gix_hash::ObjectId>,
    out: &mut String,
) {
    let normalized = *seen.entry(oid).or_insert_with(|| {
        let current = removed.len();
        removed.push(oid);
        current
    });

    out.push_str("Oid(");
    out.push_str(&(normalized + 1).to_string());
    out.push(')');
}

#[cfg(windows)]
const NULL_DEVICE: &str = "nul"; // See `gix_path::env::git::NULL_DEVICE` on why this form is used.
#[cfg(not(windows))]
const NULL_DEVICE: &str = "/dev/null";

/// Ensure fixture scripts resolve `git` to the same executable used by direct helpers and version checks.
///
/// Scripts invoke `git` through `PATH`, whereas [`gix_path::env::exe_invocation()`] may select an absolute executable
/// outside the inherited `PATH`. Without preferring its directory, a version check can inspect a newer Git while the
/// fixture subsequently runs an older one which lacks the checked feature.
fn prefer_git_in_path(command: &mut std::process::Command, git: &Path) {
    let Some(parent) = git.is_absolute().then(|| git.parent()).flatten() else {
        return;
    };
    let inherited_path = env::var_os("PATH").unwrap_or_default();
    let paths = std::iter::once(parent.to_owned()).chain(env::split_paths(&inherited_path));
    if let Ok(path) = env::join_paths(paths) {
        command.env("PATH", path);
    }
}

fn configure_command<'a, I: IntoIterator<Item = S>, S: AsRef<OsStr>>(
    cmd: &'a mut std::process::Command,
    object_hash: gix_hash::Kind,
    args: I,
    script_result_directory: &Path,
) -> &'a mut std::process::Command {
    configure_git_environment(cmd, script_result_directory);
    if let Some(parent) = script_result_directory.parent() {
        // Git may discover a repository in the fixture itself, including from its subdirectories.
        cmd.env("GIT_CEILING_DIRECTORIES", parent);
    }
    cmd.args(args)
        .current_dir(script_result_directory)
        .env("GIT_DEFAULT_HASH", object_hash.to_string())
}

/// Isolate the Git environment of a test subprocess, including commands that invoke Git indirectly.
///
/// Removes inherited and previously configured `GIT_*` variables, disables external configuration,
/// and sets deterministic fixture defaults. `current_dir` scopes the replacement XDG configuration
/// directory, which is made absolute so scripts can change directories without relocating it.
/// This does not change the command's arguments, working directory, or standard I/O.
/// Add deliberate test-specific environment overrides after calling this function.
///
/// # Panics
///
/// If `current_dir` cannot be made absolute.
pub fn configure_git_environment(
    cmd: &mut std::process::Command,
    current_dir: impl AsRef<Path>,
) -> &mut std::process::Command {
    let git_vars: Vec<_> = env::vars_os()
        .map(|(name, _)| name)
        .chain(cmd.get_envs().map(|(name, _)| name.to_owned()))
        .filter(|name| name.to_string_lossy().to_ascii_uppercase().starts_with("GIT_"))
        .collect();
    for name in git_vars {
        cmd.env_remove(name);
    }
    // For simplicity, we extend the `MSYS` variable from our own environment. This disregards
    // state from any prior `cmd.env("MSYS")` or `cmd.env_remove("MSYS")` calls. Such calls should
    // either be avoided, or made after this function returns (but before spawning the command).
    let mut msys_for_git_bash_on_windows = env::var_os("MSYS").unwrap_or_default();
    msys_for_git_bash_on_windows.push(" winsymlinks:nativestrict");
    prefer_git_in_path(cmd, gix_path::env::exe_invocation());
    cmd.env_remove("SSH_ASKPASS")
        .env_remove("BASH_ENV")
        .env_remove("ENV")
        .env_remove("CDPATH")
        .env("MSYS", msys_for_git_bash_on_windows)
        .env(
            "XDG_CONFIG_HOME",
            std::path::absolute(current_dir)
                .expect("the test working directory can be made absolute")
                .join(".gix-testtools-xdg-config"),
        )
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", NULL_DEVICE)
        .env(
            "GIT_CONFIG_PARAMETERS",
            ISOLATED_GIT_CONFIG
                .iter()
                .map(|(key, value)| format!("'{key}={value}'"))
                .collect::<Vec<_>>()
                .join(" "),
        )
        .env("GIT_ATTR_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "false")
        .env("GIT_AUTHOR_DATE", "2000-01-01 00:00:00 +0000")
        .env("GIT_AUTHOR_EMAIL", "author@example.com")
        .env("GIT_AUTHOR_NAME", "author")
        .env("GIT_COMMITTER_DATE", "2000-01-02 00:00:00 +0000")
        .env("GIT_COMMITTER_EMAIL", "committer@example.com")
        .env("GIT_COMMITTER_NAME", "committer")
        .env("GIT_DEFAULT_HASH", object_hash().to_string())
}

/// Apply command-scoped Git `config` to `cmd`, and return it.
///
/// This sets `GIT_CONFIG_COUNT` and matching `GIT_CONFIG_KEY_<n>` /
/// `GIT_CONFIG_VALUE_<n>` environment variables, which Git treats like
/// command-line `-c <key>=<value>` entries for the spawned process. Existing
/// values for these variables on `cmd` are overwritten for the configured
/// indices.
pub fn apply_git_config_by_environment<'a>(
    cmd: &'a mut std::process::Command,
    config: &[(&str, &str)],
) -> &'a mut std::process::Command {
    cmd.env("GIT_CONFIG_COUNT", config.len().to_string());
    for (idx, (key, value)) in config.iter().enumerate() {
        cmd.env(format!("GIT_CONFIG_KEY_{idx}"), key);
        cmd.env(format!("GIT_CONFIG_VALUE_{idx}"), value);
    }
    cmd
}

/// Get the path attempted as a `bash` interpreter, for fixture scripts having no `#!` we can use.
///
/// This is rarely called on Unix-like systems, provided that fixture scripts have usable shebang
/// (`#!`) lines and are marked executable. However, Windows does not recognize `#!` when executing
/// a file. If all fixture scripts that cannot be directly executed are `bash` scripts or can be
/// treated as such, fixture generation still works on Windows, as long as this function manages to
/// find or guess a suitable `bash` interpreter.
///
/// ### Search order
///
/// This function is used internally. It is public to facilitate diagnostic use. The following
/// details are subject to change without warning, and changes are treated as non-breaking.
///
/// The `bash.exe` found in a path search is not always suitable on Windows. This is mainly because
/// `bash.exe` in `System32`, which is associated with WSL, would often be found first. But even
/// where that is not the case, the best `bash.exe` to use to run fixture scripts to set up Git
/// repositories for testing is usually one associated with Git for Windows, even if some other
/// `bash.exe` would be found in a path search. Currently, the search order we use is as follows:
///
/// 1. The shim `bash.exe`, which sets environment variables when run and is, on some systems,
///    needed to find the POSIX utilities that scripts need (or correct versions of them).
///
/// 2. The non-shim `bash.exe`, which is sometimes available even when the shim is not available.
///    This is mainly because the Git for Windows SDK does not come with a `bash.exe` shim.
///
/// 3. As a fallback, the simple name `bash.exe`, which triggers a path search when run.
///
/// On non-Windows systems, the simple name `bash` is used, which triggers a path search when run.
pub fn bash_program() -> &'static Path {
    // TODO(deps): Unify with `gix_path::env::shell()` by having both call a more general function
    //             in `gix-path`. See https://github.com/GitoxideLabs/gitoxide/issues/1886.
    static GIT_BASH: LazyLock<PathBuf> = LazyLock::new(|| {
        if cfg!(windows) {
            GIT_CORE_DIR
                .ancestors()
                .nth(3)
                .map(OsStr::new)
                .iter()
                .flat_map(|prefix| {
                    // Go down to places `bash.exe` usually is. Keep using `/` separators, not `\`.
                    ["/bin/bash.exe", "/usr/bin/bash.exe"].into_iter().map(|suffix| {
                        let mut raw_path = (*prefix).to_owned();
                        raw_path.push(suffix);
                        raw_path
                    })
                })
                .map(PathBuf::from)
                .find(|bash| bash.is_file())
                .unwrap_or_else(|| "bash.exe".into())
        } else {
            "bash".into()
        }
    });
    GIT_BASH.as_ref()
}

fn write_failure_marker(failure_marker: &Path) {
    std::fs::write(failure_marker, []).ok();
}

fn should_skip_all_archive_creation() -> bool {
    // On Windows, we fail to remove the meta_dir and can't do anything about it, which means tests will see more
    // in the directory than they should which makes them fail. It's probably a bad idea to generate archives on Windows
    // anyway. Either Unix is portable OR no archive is created anywhere. This also means that Windows users can't create
    // archives, but that's not a deal-breaker.
    cfg!(windows) || (is_ci::cached() && env::var_os("GIX_TEST_CREATE_ARCHIVES_EVEN_ON_CI").is_none())
}

fn is_lfs_pointer_file(path: &Path) -> bool {
    const PREFIX: &[u8] = b"version https://git-lfs";
    let mut buf = [0_u8; PREFIX.len()];
    std::fs::OpenOptions::new()
        .read(true)
        .open(path)
        .is_ok_and(|mut f| f.read_exact(&mut buf).is_ok_and(|_| buf.starts_with(PREFIX)))
}

/// Write the contents of `source` as an uncompressed fixture tar with deterministic headers.
pub fn write_fixture_tar(source: &Path, output: impl std::io::Write) -> std::io::Result<()> {
    let mut archive = tar::Builder::new(output);
    archive.mode(tar::HeaderMode::Deterministic);
    archive.follow_symlinks(false);
    archive.append_dir_all(".", source)?;
    archive.finish()
}

/// The `script_identity` will be baked into the soon to be created `archive` as it identifies the script
/// that created the contents of `source_dir`.
fn create_archive_if_we_should(
    source_dir: &Path,
    archive: &Path,
    script_identity: u32,
    excludes: &dyn IsExcluded,
) -> std::io::Result<()> {
    if should_skip_all_archive_creation() || excludes.is_excluded(archive) {
        return Ok(());
    }
    if is_lfs_pointer_file(archive) {
        eprintln!(
            "Refusing to overwrite `gix-lfs` pointer file at \"{}\" - git lfs might not be properly installed.",
            archive.display()
        );
        return Ok(());
    }
    std::fs::create_dir_all(archive.parent().expect("archive is a file"))?;

    let meta_dir = populate_meta_dir(source_dir, script_identity)?;
    let res = (move || {
        let mut buf = Vec::<u8>::new();
        write_fixture_tar(source_dir, &mut buf)?;
        #[cfg_attr(feature = "xz", allow(unused_mut))]
        let mut archive = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(archive)?;
        #[cfg(feature = "xz")]
        {
            let mut xz_write = xz2::write::XzEncoder::new(archive, 3);
            std::io::copy(&mut &*buf, &mut xz_write)?;
            xz_write.finish()?.close()
        }
        #[cfg(not(feature = "xz"))]
        {
            use std::io::Write;
            archive.write_all(&buf)?;
            archive.close()
        }
    })();
    #[cfg(not(windows))]
    std::fs::remove_dir_all(meta_dir)?;
    #[cfg(windows)]
    std::fs::remove_dir_all(meta_dir).ok(); // it really can't delete these directories for some reason (even after 10 seconds)

    res
}

const META_DIR_NAME: &str = "__gitoxide_meta__";
const META_IDENTITY: &str = "identity";
const META_GIT_VERSION: &str = "git-version";

fn populate_meta_dir(destination_dir: &Path, script_identity: u32) -> std::io::Result<PathBuf> {
    let meta_dir = destination_dir.join(META_DIR_NAME);
    std::fs::create_dir_all(&meta_dir)?;
    std::fs::write(
        meta_dir.join(META_IDENTITY),
        format!("{}-{}", script_identity, family_name()).as_bytes(),
    )?;
    let (major, minor, patch) = *GIT_VERSION;
    std::fs::write(
        meta_dir.join(META_GIT_VERSION),
        format!("git version {major}.{minor}.{patch}\n"),
    )?;
    Ok(meta_dir)
}

/// `required_script_identity` is the identity of the script that generated the state that is contained in `archive`.
/// If this is not the case, the arvhive will be ignored.
fn extract_archive(
    archive: &Path,
    destination_dir: &Path,
    required_script_identity: u32,
    ignore_archive_override: bool,
) -> std::io::Result<(u32, Option<String>)> {
    let archive_buf: Vec<u8> = {
        let mut buf = Vec::new();
        #[cfg_attr(feature = "xz", allow(unused_mut))]
        let mut input_archive = std::fs::File::open(archive)?;
        if !ignore_archive_override && env::var_os("GIX_TEST_IGNORE_ARCHIVES").is_some() {
            return Err(std::io::Error::other(format!(
                "Ignoring archive at \"{}\" as GIX_TEST_IGNORE_ARCHIVES is set.",
                archive.display()
            )));
        }
        #[cfg(feature = "xz")]
        {
            let mut decoder = xz2::bufread::XzDecoder::new(std::io::BufReader::new(input_archive));
            std::io::copy(&mut decoder, &mut buf)?;
        }
        #[cfg(not(feature = "xz"))]
        {
            input_archive.read_to_end(&mut buf)?;
        }
        buf
    };

    let mut entry_buf = Vec::<u8>::new();
    let (archive_identity, platform): (u32, _) = tar::Archive::new(std::io::Cursor::new(&mut &*archive_buf))
        .entries_with_seek()?
        .filter_map(std::result::Result::ok)
        .find_map(|mut e: tar::Entry<'_, _>| {
            let path = e.path().ok()?;
            if path.parent()?.file_name()? == META_DIR_NAME && path.file_name()? == META_IDENTITY {
                entry_buf.clear();
                e.read_to_end(&mut entry_buf).ok()?;
                let mut tokens = entry_buf.to_str().ok()?.trim().splitn(2, '-');
                match (tokens.next(), tokens.next()) {
                    (Some(id), platform) => Some((id.parse().ok()?, platform.map(ToOwned::to_owned))),
                    _ => None,
                }
            } else {
                None
            }
        })
        .ok_or_else(|| std::io::Error::other("BUG: Could not find meta directory in our own archive"))
        .map_err(|err| {
            std::io::Error::other(format!("Could not extract archive at \"{}\": {err}", archive.display()))
        })?;
    if archive_identity != required_script_identity {
        eprintln!(
            "Ignoring archive at \"{}\" as its generating script changed",
            archive.display()
        );
        return Err(std::io::ErrorKind::NotFound.into());
    }

    unpack_fixture_tar_into(archive_buf.as_slice(), destination_dir)?;
    Ok((archive_identity, platform))
}

/// Unpack an uncompressed fixture tar into a temporary directory, skipping fixture cache metadata.
pub fn unpack_fixture_tar(input: impl Read) -> std::io::Result<tempfile::TempDir> {
    let destination = tempfile::tempdir()?;
    unpack_fixture_tar_into(input, destination.path())?;
    Ok(destination)
}

fn unpack_fixture_tar_into(input: impl Read, destination_dir: &Path) -> std::io::Result<()> {
    for entry in tar::Archive::new(input).entries()? {
        let mut entry = entry?;
        let path = entry.path()?;
        if path.to_str() == Some(META_DIR_NAME) || path.parent().and_then(Path::to_str) == Some(META_DIR_NAME) {
            continue;
        }
        entry.unpack_in(destination_dir)?;
    }
    Ok(())
}

fn family_name() -> &'static str {
    if cfg!(windows) { "windows" } else { "unix" }
}

/// A utility to set and unset environment variables, while restoring or removing them on drop.
///
/// Each variable's original value is recorded on its first alteration and restored on drop. The
/// caller must serialize environment access for the guard's entire lifetime, including its drop.
/// See [`isolate_git_environment()`] for a guard initialized with Git isolation settings.
#[derive(Default)]
#[must_use = "dropping the guard immediately restores its environment changes"]
pub struct Env<'a> {
    altered_vars: Vec<(Cow<'a, OsStr>, Option<OsString>)>,
    // Dropped after `Env::drop()` restores XDG_CONFIG_HOME, so it never points at a deleted directory.
    _config_dir: Option<tempfile::TempDir>,
}

fn set_var(var: impl AsRef<OsStr>, value: impl AsRef<OsStr>) {
    // SAFETY: Tests using this helper are responsible for serializing access to
    // process-wide environment variables they mutate.
    unsafe { env::set_var(var, value) };
}

fn remove_var(var: impl AsRef<OsStr>) {
    // SAFETY: Tests using this helper are responsible for serializing access to
    // process-wide environment variables they mutate.
    unsafe { env::remove_var(var) };
}

impl<'a> Env<'a> {
    /// Create a new instance.
    pub fn new() -> Self {
        Env::default()
    }

    /// Set `var` to `value`.
    pub fn set(mut self, var: &'a str, value: impl Into<String>) -> Self {
        self.set_or_unset(Cow::Borrowed(OsStr::new(var)), Some(OsStr::new(&value.into())));
        self
    }

    /// Unset `var`.
    pub fn unset(mut self, var: &'a str) -> Self {
        self.set_or_unset(Cow::Borrowed(OsStr::new(var)), None);
        self
    }

    fn set_or_unset(&mut self, var: Cow<'a, OsStr>, value: Option<&OsStr>) {
        if !self
            .altered_vars
            .iter()
            .any(|(altered, _)| environment_names_equal(altered, &var))
        {
            self.altered_vars.push((var.clone(), env::var_os(&var)));
        }
        match value {
            Some(value) => set_var(&var, value),
            None => remove_var(&var),
        }
    }
}

fn environment_names_equal(left: &OsStr, right: &OsStr) -> bool {
    if cfg!(windows) {
        left.as_encoded_bytes().eq_ignore_ascii_case(right.as_encoded_bytes())
    } else {
        left == right
    }
}

impl Drop for Env<'_> {
    fn drop(&mut self) {
        for (var, prev_value) in self.altered_vars.iter().rev() {
            match prev_value {
                Some(value) => set_var(var, value),
                None => remove_var(var),
            }
        }
    }
}

/// Check data structure size, comparing strictly on 64-bit targets.
///
/// - On 32-bit targets, checks if `actual_size` is at most `expected_64_bit_size`.
/// - On 64-bit targets, checks if `actual_size` is exactly `expected_64_bit_size`.
///
/// This is for assertions about the size of data structures, when the goal is to keep them from
/// growing too large even across breaking changes. Such assertions must always fail when data
/// structures grow larger than they have ever been, for which `<=` is enough. But it also helps to
/// know when they have shrunk unexpectedly. They may shrink, other changes may rely on the smaller
/// size for acceptable performance, and then they may grow again to their earlier size.
///
/// The problem with `==` is that data structures are often smaller on 32-bit targets. This could
/// be addressed by asserting separate exact 64-bit and 32-bit sizes. But sizes may also differ
/// across 32-bit targets, due to ABI and layout/packing details. That can happen across 64-bit
/// targets too, but it seems less common.
///
/// For those reasons, this function does a `==` on 64-bit targets, but a `<=` on 32-bit targets.
pub fn size_ok(actual_size: usize, expected_64_bit_size: usize) -> bool {
    #[cfg(target_pointer_width = "64")]
    return actual_size == expected_64_bit_size;
    #[cfg(target_pointer_width = "32")]
    return actual_size <= expected_64_bit_size;
}

/// Run the current test in a subprocess with `mask` and an isolated Git environment.
///
/// Like [`run_in_isolated_process()`], this leaves the parent environment untouched and uses the
/// default `serial_test` lock when spawning; do not call it in a `#[parallel]` scope. The parent's
/// umask is unchanged, too. There is no need to call [`run_in_isolated_process()`] separately.
///
/// Returns `true` only in the subprocess for this mask, where the test body should run. The parent
/// waits for the subprocess and returns `false`, or an error if the test failed. To test several
/// masks, call this in a loop and continue when it returns `false`.
#[cfg(unix)]
pub fn run_with_umask(mask: u32) -> std::io::Result<bool> {
    if let Some(child_mask) = env::var_os(TEST_UMASK) {
        return Ok(child_mask == format!("{mask:03o}").as_str());
    }

    let thread = std::thread::current();
    let name = thread
        .name()
        .ok_or_else(|| std::io::Error::other("expected a named libtest thread"))?;
    REQUESTED_UMASK.with(|requested| requested.set(Some(mask)));
    let (child, _config_dir) = spawn_test_with_umask()?;
    let output = child.wait_with_output()?;
    if !output.status.success() {
        return Err(std::io::Error::other(format!(
            "test {name} failed with umask {mask:03o}: {}\n{}\n{}",
            output.status,
            output.stdout.as_bstr(),
            output.stderr.as_bstr()
        )));
    }
    Ok(false)
}

#[cfg(unix)]
const TEST_UMASK: &str = "GIX_TESTTOOLS_CHILD_UMASK";

#[cfg(unix)]
thread_local! {
    // `#[serial]` only wraps zero-argument functions. Pass the mask without modifying the environment.
    static REQUESTED_UMASK: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}

#[cfg(unix)]
#[serial_test::serial]
fn spawn_test_with_umask() -> std::io::Result<(std::process::Child, tempfile::TempDir)> {
    let mask = REQUESTED_UMASK
        .with(std::cell::Cell::take)
        .expect("the spawning thread provided a mask");
    let mask = format!("{mask:03o}");
    let thread = std::thread::current();
    let name = thread.name().expect("the spawning thread has a libtest name");
    let mut cmd = command_with_environment_snapshot("/bin/sh");
    cmd.args([
            "-c",
            // macOS removes DYLD_* when launching the system shell. Restore Cargo's library paths
            // before executing the test binary, which may use dynamically linked dependencies.
            r#"umask "$1" || exit
shift
if [ -n "$GIX_TESTTOOLS_CHILD_DYLD_LIBRARY_PATH" ]; then export DYLD_LIBRARY_PATH="$GIX_TESTTOOLS_CHILD_DYLD_LIBRARY_PATH"; fi
if [ -n "$GIX_TESTTOOLS_CHILD_DYLD_FALLBACK_LIBRARY_PATH" ]; then export DYLD_FALLBACK_LIBRARY_PATH="$GIX_TESTTOOLS_CHILD_DYLD_FALLBACK_LIBRARY_PATH"; fi
exec "$@""#,
            "gix-test-umask",
            &mask,
        ])
        .arg(env::current_exe()?)
        .env(TEST_UMASK, &mask)
        .env(
            "GIX_TESTTOOLS_CHILD_DYLD_LIBRARY_PATH",
            env::var_os("DYLD_LIBRARY_PATH").unwrap_or_default(),
        )
        .env(
            "GIX_TESTTOOLS_CHILD_DYLD_FALLBACK_LIBRARY_PATH",
            env::var_os("DYLD_FALLBACK_LIBRARY_PATH").unwrap_or_default(),
        );
    spawn_test(cmd, name)
}

/// Get the umask in a way that is safe, but may be too slow for use outside of tests.
#[cfg(unix)]
pub fn umask() -> u32 {
    let output = std::process::Command::new("/bin/sh")
        .args(["-c", "umask"])
        .output()
        .expect("can execute `sh -c umask`");
    assert!(output.status.success(), "`sh -c umask` failed");
    assert_eq!(output.stderr.as_bstr(), "", "`sh -c umask` unexpected message");
    let text = output.stdout.to_str().expect("valid Unicode").trim();
    u32::from_str_radix(text, 8).expect("parses as octal number")
}

fn tar_extension() -> &'static str {
    if cfg!(feature = "xz") { "tar.xz" } else { "tar" }
}

#[cfg(test)]
mod tests;
