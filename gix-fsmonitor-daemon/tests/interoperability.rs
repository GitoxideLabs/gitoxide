use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    time::{Duration, Instant},
};

use gix_testtools::tempfile::{TempDir, tempdir};

use gix_testtools::Result as TestResult;

fn command(repo: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_gix-fsmonitor"));
    gix_testtools::configure_git_environment(&mut command, repo);
    command.current_dir(repo);
    command
}

fn successful(output: Output) -> TestResult<Vec<u8>> {
    if !output.status.success() {
        return Err(format!(
            "subprocess failed: {}\n{}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        )
        .into());
    }
    Ok(output.stdout)
}

struct RepositoryFixture {
    _parent: TempDir,
    root: PathBuf,
}

impl RepositoryFixture {
    fn path(&self) -> &Path {
        &self.root
    }
}

fn fixture() -> TestResult<RepositoryFixture> {
    fixture_named("repository")
}

fn fixture_named(name: &str) -> TestResult<RepositoryFixture> {
    // Root replacement watches the repository's parent; keep it private to this fixture.
    let parent = tempdir()?;
    let dir = RepositoryFixture {
        root: parent.path().join(name),
        _parent: parent,
    };
    std::fs::create_dir(dir.path())?;
    gix_testtools::git(dir.path(), "init --initial-branch=main")?;
    std::fs::write(dir.path().join(".gitignore"), "ignored/\n")?;
    std::fs::write(dir.path().join("tracked"), "before\n")?;
    std::fs::create_dir(dir.path().join("directory"))?;
    std::fs::write(dir.path().join("directory/nested"), "before\n")?;
    std::fs::create_dir(dir.path().join("ignored"))?;
    std::fs::write(dir.path().join("ignored/forced"), "before\n")?;
    gix_testtools::git(dir.path(), "add .")?;
    gix_testtools::git(dir.path(), "add -f ignored/forced")?;
    successful(
        gix_testtools::git_command(dir.path())
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "commit",
                "-m",
                "baseline",
            ])
            .output()?,
    )?;
    Ok(dir)
}

struct Daemon {
    root: PathBuf,
    child: Option<Child>,
}
impl Daemon {
    fn start(root: &Path) -> TestResult<Self> {
        Self::start_with_args(root, &[])
    }

    fn start_with_args(root: &Path, arguments: &[&str]) -> TestResult<Self> {
        let child = command(root)
            .arg("run")
            .arg("--repo")
            .arg(root)
            .args(arguments)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()?;
        let mut daemon = Self {
            root: root.to_owned(),
            child: Some(child),
        };
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(status) = daemon
                .child
                .as_mut()
                .expect("foreground child is retained")
                .try_wait()?
            {
                let output = daemon
                    .child
                    .take()
                    .expect("exited foreground child is retained")
                    .wait_with_output()?;
                return Err(format!(
                    "daemon exited at startup: {status}: {}",
                    String::from_utf8_lossy(&output.stderr)
                )
                .into());
            }
            let query = command(root).arg("query").output()?;
            if query.status.success() {
                return Ok(daemon);
            }
            if Instant::now() >= deadline {
                return Err(format!("daemon did not start: {}", String::from_utf8_lossy(&query.stderr)).into());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = command(&self.root).arg("stop").output();
        if let Some(child) = &mut self.child {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn hook() -> String {
    format!(
        "'{}' hook",
        env!("CARGO_BIN_EXE_gix-fsmonitor")
            .replace('\\', "/")
            .replace('\'', "'\\''")
    )
}

fn status(root: &Path, provider: &str, index: Option<&Path>) -> TestResult<Vec<u8>> {
    let mut command = gix_testtools::git_command(root);
    command
        .args([
            "-c",
            &format!("core.fsmonitor={provider}"),
            "-c",
            "core.fsmonitorHookVersion=2",
            "-c",
            "core.untrackedCache=true",
            "status",
            "--porcelain=v2",
            "-z",
            "--untracked-files=all",
        ])
        .env("GIT_OPTIONAL_LOCKS", "1");
    if let Some(index) = index {
        command.env("GIT_INDEX_FILE", index);
    }
    successful(command.output()?)
}

fn token(payload: &[u8]) -> TestResult<&OsStr> {
    let end = payload
        .iter()
        .position(|byte| *byte == 0)
        .ok_or("response has no token separator")?;
    Ok(OsStr::new(std::str::from_utf8(&payload[..end])?))
}

fn client_query(root: &Path, token: &OsStr) -> TestResult<Vec<u8>> {
    let endpoint = root.join(".git").canonicalize()?.join("fsmonitor--daemon.ipc");
    client_query_endpoint(&endpoint, token)
}

fn client_query_endpoint(endpoint: &Path, token: &OsStr) -> TestResult<Vec<u8>> {
    Ok(gix::fsmonitor::client::daemon::query(
        endpoint,
        gix::bstr::BStr::new(token.as_encoded_bytes()),
        || panic!("a running daemon does not need startup context"),
        Default::default(),
    )?)
}

#[cfg(any(target_os = "macos", target_os = "linux", windows))]
fn first_incremental_reply(
    mut reply: Vec<u8>,
    mut query: impl FnMut(&OsStr) -> TestResult<Vec<u8>>,
) -> TestResult<Vec<u8>> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        reply = query(token(&reply)?)?;
        if !reply.ends_with(b"\0/\0") {
            return Ok(reply);
        }
        // FSEvents can report creation of the daemon's cookie directories after startup.
        assert!(
            Instant::now() < deadline,
            "native synchronization must produce an incremental reply after startup: {:?}",
            gix::bstr::BStr::new(&reply)
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn hook_v2_and_native_ipc_preserve_git_status_with_ignored_and_alternate_index_paths() -> TestResult {
    let dir = fixture()?;
    let _daemon = Daemon::start(dir.path())?;
    let hook = hook();
    for provider in [&hook, "true"] {
        #[cfg(not(any(target_os = "macos", windows)))]
        if provider == "true" {
            continue;
        }
        assert_eq!(
            status(dir.path(), provider, None)?,
            status(dir.path(), "false", None)?,
            "a new monitor baseline matches ordinary Git status"
        );
        let _ = status(dir.path(), provider, None)?;
        std::fs::write(dir.path().join("tracked"), "after\n")?;
        std::fs::write(dir.path().join("ignored/forced"), "after\n")?;
        std::fs::write(dir.path().join("ignored/untracked"), "hidden\n")?;
        std::fs::rename(dir.path().join("directory"), dir.path().join("renamed"))?;
        assert_eq!(
            status(dir.path(), provider, None)?,
            status(dir.path(), "false", None)?,
            "an immediate query after file and directory changes agrees with Git's full verification"
        );
        std::fs::rename(dir.path().join("renamed"), dir.path().join("directory"))?;
    }

    let alternate = dir.path().join(".git/alternate-index");
    std::fs::copy(dir.path().join(".git/index"), &alternate)?;
    std::fs::write(dir.path().join("ignored/alternate-only"), "first\n")?;
    successful(
        gix_testtools::git_command(dir.path())
            .env("GIT_INDEX_FILE", &alternate)
            .args(["add", "-f", "ignored/alternate-only"])
            .output()?,
    )?;
    let _ = status(dir.path(), &hook, Some(&alternate))?;
    std::fs::write(dir.path().join("ignored/alternate-only"), "second\n")?;
    assert_eq!(
        status(dir.path(), &hook, Some(&alternate))?,
        status(dir.path(), "false", Some(&alternate))?,
        "provider coverage is independent of the default index and ignore pruning"
    );
    Ok(())
}

#[test]
fn native_control_commands_and_daemon_replacement_keep_token_semantics() -> TestResult {
    let dir = fixture()?;
    let daemon = Daemon::start(dir.path())?;
    let initial = client_query(dir.path(), OsStr::new(""))?;
    assert!(initial.ends_with(b"\0/\0"), "a new client requests a full baseline");
    assert!(
        !command(dir.path()).arg("start").output()?.status.success(),
        "explicit start must not steal an occupied endpoint"
    );
    #[cfg(any(target_os = "macos", windows))]
    successful(
        gix_testtools::git_command(dir.path())
            .args(["fsmonitor--daemon", "status"])
            .output()?,
    )?;
    let flushed = successful(command(dir.path()).arg("flush").output()?)?;
    assert!(
        flushed.ends_with(b"\0/\0"),
        "flush creates a full invalidation response"
    );
    assert_ne!(token(&initial)?, token(&flushed)?, "flush changes the token generation");
    #[cfg(any(target_os = "macos", windows))]
    successful(
        gix_testtools::git_command(dir.path())
            .args(["fsmonitor--daemon", "stop"])
            .output()?,
    )?;
    #[cfg(not(any(target_os = "macos", windows)))]
    successful(command(dir.path()).arg("stop").output()?)?;
    drop(daemon);
    let _replacement = Daemon::start(dir.path())?;
    let replaced = successful(command(dir.path()).arg("query").arg(token(&initial)?).output()?)?;
    assert!(
        replaced.ends_with(b"\0/\0"),
        "a daemon restart cannot accept tokens from the previous instance"
    );
    let foreign = successful(command(dir.path()).arg("query").arg("builtin:foreign:1").output()?)?;
    assert!(
        foreign.ends_with(b"\0/\0"),
        "Git daemon tokens establish a fresh baseline"
    );
    Ok(())
}

#[test]
fn hook_autostarts_and_rejects_unsupported_versions() -> TestResult {
    let dir = fixture()?;
    let _daemon = Daemon {
        root: dir.path().to_owned(),
        child: None,
    };
    let first = successful(command(dir.path()).args(["hook", "2", ""]).output()?)?;
    assert!(
        first.ends_with(b"\0/\0"),
        "hook startup returns Git's full baseline marker"
    );
    assert!(
        !command(dir.path())
            .args(["hook", "1", "123"])
            .output()?
            .status
            .success(),
        "hook v1 is not silently interpreted as v2"
    );
    Ok(())
}

#[test]
fn idle_timeout_stops_foreground_daemons_and_releases_the_endpoint() -> gix_testtools::TestResult {
    let dir = fixture()?;
    let mut daemon = Daemon::start_with_args(dir.path(), &["--idle-timeout", "1"])?;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(status) = daemon.child.as_mut().expect("foreground daemon retained").try_wait()? {
            assert!(status.success(), "idle shutdown is a successful exit");
            break;
        }
        assert!(
            Instant::now() < deadline,
            "an unused daemon shuts down by its idle deadline"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        !command(dir.path()).arg("status").output()?.status.success(),
        "idle shutdown releases the endpoint"
    );
    let _replacement = Daemon::start(dir.path())?;
    Ok(())
}

#[test]
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn self_spawn_preserves_conditional_configuration_through_symlinks() -> gix_testtools::TestResult {
    let dir = fixture()?;
    let alias = dir._parent.path().join("symlink alias");
    std::os::unix::fs::symlink(dir.path(), &alias)?;
    gix_testtools::git(dir.path(), "config core.precomposeUnicode false")?;
    let included = dir._parent.path().join("conditional config");
    std::fs::write(
        &included,
        "[core]
        precomposeUnicode = true
    ",
    )?;
    successful(
        gix_testtools::git_command(dir.path())
            .args(["config", "--add"])
            .arg(format!("includeIf.gitdir:{}.path", alias.join(".git").display()))
            .arg(&included)
            .output()?,
    )?;
    // Only the logical Git directory matches the condition; canonicalizing it loses the setting.
    let _cleanup = Daemon {
        root: alias.clone(),
        child: None,
    };
    successful(
        command(&alias)
            .args(["start", "--idle-timeout", "30", "--repo"])
            .arg(&alias)
            .output()?,
    )?;
    let baseline = successful(command(&alias).args(["query", "--repo"]).arg(&alias).output()?)?;
    assert!(
        baseline.ends_with(b"\0/\0"),
        "an unknown token requests a full baseline"
    );
    let decomposed = dir.path().join("a\u{308}");
    let response = first_incremental_reply(baseline, |since| {
        std::fs::write(&decomposed, "conditionally configured path\n")?;
        successful(
            command(&alias)
                .arg("query")
                .arg(since)
                .arg("--repo")
                .arg(&alias)
                .output()?,
        )
    })?;
    assert!(
        response.split(|byte| *byte == 0).any(|path| path == "ä".as_bytes()),
        "the self-spawned daemon preserves symlink-sensitive conditional Unicode configuration: {:?}",
        gix::bstr::BStr::new(&response)
    );
    Ok(())
}

#[test]
fn detached_start_and_hook_autostart_preserve_the_idle_timeout() -> gix_testtools::TestResult {
    let dir = fixture()?;
    let _cleanup = Daemon {
        root: dir.path().to_owned(),
        child: None,
    };
    successful(command(dir.path()).args(["start", "--idle-timeout", "1"]).output()?)?;
    let mut previous = successful(command(dir.path()).arg("query").output()?)?;
    for _ in 0..2 {
        // Probing the endpoint is client activity, so leave it untouched during the idle interval.
        std::thread::sleep(Duration::from_secs(2));
        assert!(
            !command(dir.path()).arg("status").output()?.status.success(),
            "detached children receive the configured idle timeout"
        );
        let restarted = successful(
            command(dir.path())
                .args(["hook", "--idle-timeout", "1", "2"])
                .arg(token(&previous)?)
                .output()?,
        )?;
        assert!(restarted.ends_with(b"\0/\0"), "a restarted hook needs a fresh baseline");
        assert_ne!(
            token(&previous)?,
            token(&restarted)?,
            "idle shutdown ends the old token epoch"
        );
        previous = restarted;
    }
    Ok(())
}

#[test]
fn idle_timeout_is_disabled_by_default_and_by_zero() -> gix_testtools::TestResult {
    let dir = fixture()?;
    for arguments in [&[][..], &["--idle-timeout", "0"][..]] {
        let mut daemon = Daemon::start_with_args(dir.path(), arguments)?;
        std::thread::sleep(Duration::from_secs(2));
        assert!(
            daemon
                .child
                .as_mut()
                .expect("foreground daemon retained")
                .try_wait()?
                .is_none(),
            "disabled idle shutdown keeps the daemon running without clients"
        );
        successful(command(dir.path()).arg("status").output()?)?;
    }
    Ok(())
}

#[test]
fn idle_timeout_rejects_invalid_values_and_unrelated_commands() -> gix_testtools::TestResult {
    let dir = fixture()?;
    for arguments in [
        vec!["run", "--idle-timeout"],
        vec!["start", "--idle-timeout", "-1"],
        vec!["run", "--idle-timeout", "later"],
        vec!["hook", "--idle-timeout", "18446744073709551616", "2", ""],
        vec!["status", "--idle-timeout", "1"],
    ] {
        let output = command(dir.path()).args(&arguments).output()?;
        assert!(
            !output.status.success(),
            "invalid timeout arguments are rejected: {arguments:?}"
        );
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("--idle-timeout"),
            "the diagnostic identifies the invalid option: {arguments:?}"
        );
    }
    Ok(())
}

#[cfg(any(target_os = "macos", target_os = "linux", windows))]
#[test]
fn native_fence_gives_useful_empty_queries_and_immediate_write_coverage() -> TestResult {
    let dir = fixture()?;
    // A server supplies candidates for every client index; it must not load its own index.
    std::fs::write(dir.path().join(".git/index"), "not a Git index\n")?;
    let _daemon = Daemon::start(dir.path())?;
    let baseline = client_query(dir.path(), OsStr::new(""))?;
    let warmed = first_incremental_reply(baseline, |since| client_query(dir.path(), since))?;
    assert_eq!(
        warmed.splitn(2, |byte| *byte == 0).nth(1),
        Some(&b""[..]),
        "no filesystem writes yield an empty change list"
    );
    let mut previous = warmed;
    for iteration in 0..16 {
        std::fs::write(dir.path().join("tracked"), format!("immediate {iteration}\n"))?;
        std::fs::write(
            dir.path().join("ignored/untracked"),
            format!("also covered {iteration}\n"),
        )?;
        let changed = client_query(dir.path(), token(&previous)?)?;
        // A bounded delivery fence may time out; requesting a full scan still covers every write.
        for expected in [b"tracked".as_slice(), b"ignored/untracked"] {
            assert!(
                changed.ends_with(b"\0/\0") || changed.split(|byte| *byte == 0).any(|path| path == expected),
                "the reply covers {expected:?} or requests full verification, iteration {iteration}: {:?}",
                gix::bstr::BStr::new(&changed)
            );
        }
        assert!(
            changed.split(|byte| *byte == 0).all(|path| !path.starts_with(b".git/")),
            "synchronization cookies and administrative paths stay out of client replies"
        );
        previous = changed;
    }
    assert!(
        std::fs::read_dir(dir.path().join(".git/fsmonitor--daemon/cookies"))?
            .next()
            .transpose()?
            .is_none(),
        "completed queries remove their synchronization cookies"
    );
    Ok(())
}

#[test]
fn linked_worktree_uses_external_cookie_coverage() -> TestResult {
    let primary = fixture()?;
    let dir = tempdir()?;
    let linked = dir.path().join("linked");
    successful(
        gix_testtools::git_command(primary.path())
            .args([
                OsStr::new("worktree"),
                OsStr::new("add"),
                OsStr::new("-b"),
                OsStr::new("linked"),
                linked.as_os_str(),
            ])
            .output()?,
    )?;
    let _daemon = Daemon::start(&linked)?;
    let git_dir = primary.path().join(".git/worktrees/linked").canonicalize()?;
    let endpoint = git_dir.join("fsmonitor--daemon.ipc");
    let initial = client_query_endpoint(&endpoint, OsStr::new(""))?;
    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    let mut previous = first_incremental_reply(initial, |since| client_query_endpoint(&endpoint, since))?;
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    let mut previous = initial;
    for iteration in 0..16 {
        std::fs::write(linked.join("tracked"), format!("linked worktree write {iteration}\n"))?;
        let changed = client_query_endpoint(&endpoint, token(&previous)?)?;
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        assert!(
            changed.ends_with(b"\0/\0") || changed.split(|byte| *byte == 0).any(|path| path == b"tracked"),
            "the reply covers the external worktree write or requests full verification, iteration {iteration}: {:?}",
            gix::bstr::BStr::new(&changed)
        );
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        assert!(
            changed.ends_with(b"\0/\0"),
            "compatibility backends remain conservative"
        );
        previous = changed;
    }
    assert!(
        std::fs::read_dir(git_dir.join("fsmonitor--daemon/cookies"))?
            .next()
            .transpose()?
            .is_none(),
        "queries also clean up cookies in external Git directories"
    );
    assert_eq!(
        status(&linked, &hook(), None)?,
        status(&linked, "false", None)?,
        "linked worktree status remains identical to full Git verification"
    );
    Ok(())
}

#[cfg(any(target_os = "macos", windows))]
#[test]
fn hook_client_queries_and_stops_gits_native_daemon() -> TestResult {
    let dir = fixture()?;
    successful(
        gix_testtools::git_command(dir.path())
            .args(["fsmonitor--daemon", "start"])
            .output()?,
    )?;
    let _cleanup = Daemon {
        root: dir.path().to_owned(),
        child: None,
    };
    let initial = successful(command(dir.path()).args(["hook", "2", ""]).output()?)?;
    assert!(
        initial.ends_with(b"\0/\0"),
        "our hook accepts Git's full-baseline response"
    );
    std::fs::write(dir.path().join("tracked"), "native Git daemon\n")?;
    let response = successful(
        command(dir.path())
            .args([OsStr::new("hook"), OsStr::new("2"), token(&initial)?])
            .output()?,
    )?;
    assert!(
        response.split(|byte| *byte == 0).any(|path| path == b"tracked"),
        "our binary framing preserves native Git's incremental response"
    );
    successful(command(dir.path()).arg("stop").output()?)?;
    assert!(
        !gix_testtools::git_command(dir.path())
            .args(["fsmonitor--daemon", "status"])
            .output()?
            .status
            .success(),
        "our quit command stops the native Git daemon"
    );
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn native_queries_normalize_configured_unicode() -> TestResult {
    let dir = fixture()?;
    gix_testtools::git(dir.path(), "config core.precomposeUnicode true")?;
    let _daemon = Daemon::start(dir.path())?;
    let initial = successful(command(dir.path()).arg("query").output()?)?;
    let warmed = successful(command(dir.path()).arg("query").arg(token(&initial)?).output()?)?;
    std::fs::write(dir.path().join("a\u{308}"), "decomposed path\n")?;
    let changed = successful(command(dir.path()).arg("query").arg(token(&warmed)?).output()?)?;
    assert!(
        changed.ends_with(b"\0/\0") || changed.split(|byte| *byte == 0).any(|path| path == "ä".as_bytes()),
        "Unicode changes require full verification or use Git's configured index spelling"
    );
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn native_queries_preserve_coverage_through_unicode_and_case_root_aliases() -> gix_testtools::TestResult {
    let fixture = fixture_named("A\u{308}bc")?;
    gix_testtools::git(fixture.path(), "config core.precomposeUnicode true")?;
    let root = fixture.path();
    for alias in [root.with_file_name("Äbc"), root.with_file_name("äBC")] {
        if !alias.exists() {
            continue; // Case-sensitive volumes need not resolve case aliases.
        }
        let _daemon = Daemon::start(&alias)?;
        let mut since = std::ffi::OsString::new();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            std::fs::write(root.join("tracked"), "changed through the physical root\n")?;
            let changed = successful(command(&alias).arg("query").arg(&since).output()?)?;
            if !changed.ends_with(b"\0/\0") {
                assert!(
                    changed.split(|byte| *byte == 0).any(|path| path == b"tracked"),
                    "the native increment for {alias:?} must report the write relative to the worktree root: {:?}",
                    gix::bstr::BStr::new(&changed)
                );
                break;
            }
            // Full responses establish a new baseline after startup or a lost fence.
            assert!(
                Instant::now() < deadline,
                "native synchronization through {alias:?} must recover and produce an incremental reply"
            );
            since = token(&changed)?.to_os_string();
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    Ok(())
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn root_replacement_closes_the_obsolete_daemon() -> TestResult {
    let dir = fixture()?;
    let mut daemon = Daemon::start(dir.path())?;
    let original = dir.path().join(".git");
    let moved = dir.path().join(".git-moved");
    std::fs::rename(&original, &moved)?;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if daemon
            .child
            .as_mut()
            .expect("foreground daemon retained")
            .try_wait()?
            .is_some()
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "removing .git must stop an obsolete daemon even without client queries"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    std::fs::rename(moved, original)?;
    Ok(())
}

#[cfg(any(target_os = "macos", windows))]
#[test]
fn our_daemon_can_be_replaced_by_gits_native_daemon() -> TestResult {
    let dir = fixture()?;
    let daemon = Daemon::start(dir.path())?;
    let initial = successful(command(dir.path()).arg("query").output()?)?;
    drop(daemon);
    let _cleanup = Daemon {
        root: dir.path().to_owned(),
        child: None,
    };
    successful(
        gix_testtools::git_command(dir.path())
            .args(["fsmonitor--daemon", "start"])
            .output()?,
    )?;
    let replacement = successful(command(dir.path()).arg("query").arg(token(&initial)?).output()?)?;
    assert!(
        replacement.ends_with(b"\0/\0"),
        "Git can acquire the endpoint after our daemon exits and rejects its old tokens"
    );
    assert!(
        !command(dir.path()).arg("run").output()?.status.success(),
        "our daemon cannot take over an endpoint owned by native Git"
    );
    successful(
        gix_testtools::git_command(dir.path())
            .args(["fsmonitor--daemon", "status"])
            .output()?,
    )?;
    Ok(())
}
