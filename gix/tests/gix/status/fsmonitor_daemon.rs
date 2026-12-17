use std::path::{Path, PathBuf};

use gix_testtools::TestResult;

fn paths(repo: &gix::Repository, write_back: bool) -> TestResult<Vec<String>> {
    let mut iter = repo
        .status(gix::progress::Discard, None)?
        .into_index_worktree_iter(None)?;
    let mut paths = iter
        .by_ref()
        .map(|item| item.map(|item| item.rela_path().to_string()))
        .collect::<gix::Result<Vec<_>>>()?;
    if write_back {
        iter.into_outcome()
            .expect("a fully consumed iterator has an outcome")
            .write_changes()
            .transpose()?;
    }
    paths.sort();
    Ok(paths)
}

fn repository(root: &Path) -> gix::Result<gix::Repository> {
    gix::open_opts(
        root,
        gix::open::Options::isolated()
            .config_overrides(["core.fsmonitor=true", "gitoxide.core.externalCommandStderr=false"]),
    )
}

fn move_into_deep_directory(root: &Path) -> TestResult<PathBuf> {
    let entries = std::fs::read_dir(root)?.collect::<std::io::Result<Vec<_>>>()?;
    let nested = root.join("long-parent-directory-name-".repeat(4)).join("repo");
    std::fs::create_dir_all(&nested)?;
    for entry in entries {
        std::fs::rename(entry.path(), nested.join(entry.file_name()))?;
    }
    Ok(nested)
}

#[test]
#[cfg(all(windows, feature = "fsmonitor-server"))]
fn windows_status_discovers_an_unconfigured_named_pipe() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let fixture = gix_testtools::scripted_fixture_writable("make_status_fsmonitor.sh")?;
    let root = fixture.path();
    gix_testtools::git(root, "config --unset core.fsmonitor")?;
    let repo = gix::open_opts(root, gix::open::Options::isolated())?;
    let full_scan = ["dir/a", "directory", "dirty", "reported", "unreported", "untracked"];
    assert_eq!(paths(&repo, false)?, full_scan, "an absent pipe leaves status usable");

    let server = gix::fsmonitor::server::spawn(repo.fsmonitor_server_context()?, Default::default())?;
    let untrusted = gix::open_opts(
        root,
        gix::open::Options::isolated().with_enforced_trust(gix_sec::Trust::Reduced),
    )?;
    assert_eq!(paths(&untrusted, true)?, full_scan, "discovery requires full trust");
    assert!(
        untrusted.open_index()?.fs_monitor().is_none(),
        "an untrusted repository does not save the running daemon's checkpoint"
    );

    assert_eq!(paths(&repo, true)?, full_scan, "discovery checks the initial baseline");
    let index = repo.open_index()?;
    assert!(
        matches!(index.fs_monitor().map(gix::index::extension::FsMonitor::token),
            Some(gix::index::extension::fs_monitor::Token::V2 { token }) if token.starts_with(b"gix:")),
        "discovery saves the running daemon's checkpoint"
    );
    let monitor = index.fs_monitor().expect("discovery wrote a checkpoint");
    let valid = monitor
        .valid_entries(index.entries().len())
        .expect("checkpoint matches the index");
    assert!(
        valid.iter().any(|valid| *valid),
        "the baseline records clean entries: {valid:?}"
    );
    let disabled = gix::open_opts(
        root,
        gix::open::Options::isolated().config_overrides(["core.fsmonitor=false"]),
    )?;
    assert_eq!(
        paths(&disabled, true)?,
        full_scan,
        "explicit opt-out scans the worktree"
    );
    let disabled_index = disabled.open_index()?;
    assert_eq!(
        disabled_index.fs_monitor().map(gix::index::extension::FsMonitor::token),
        Some(monitor.token()),
        "explicit opt-out preserves the saved daemon checkpoint"
    );
    server.shutdown()?;
    std::fs::write(root.join("dir/b"), "changed after stopping the daemon\n")?;
    assert!(
        paths(&repo, false)?.iter().any(|path| path == "dir/b"),
        "status checks files after shutdown"
    );
    Ok(())
}

#[test]
#[cfg(all(any(unix, windows), feature = "fsmonitor-server"))]
fn status_saves_discovered_monitor_checkpoints_in_nested_submodules() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let fixture = gix_testtools::scripted_fixture_writable("make_status_monitor_submodules.sh")?;
    let root = fixture.path().join("root");
    let repo = gix::open_opts(&root, gix::open::Options::isolated())?;
    let mut root_status = repo
        .status(gix::progress::Discard, None)?
        .index_worktree_submodules(gix::status::Submodule::Given {
            ignore: gix::submodule::config::Ignore::All,
            check_dirty: false,
        })
        .into_index_worktree_iter(None)?;
    assert!(root_status.next().is_none(), "the superproject itself is clean");
    root_status
        .into_outcome()
        .expect("consuming status produces an outcome")
        .write_changes()
        .transpose()?;
    let root_index = std::fs::read(repo.index_path())?;
    let mut submodules = Vec::new();
    let mut servers = Vec::new();
    gix_testtools::git(root.join("outer/inner"), "config core.untrackedCache true")?;
    for path in [root.join("outer"), root.join("outer/inner")] {
        let submodule = gix::open_opts(&path, gix::open::Options::isolated())?;
        assert!(
            submodule.open_index()?.fs_monitor().is_none(),
            "the submodule starts cold"
        );
        servers.push(gix::fsmonitor::server::spawn(
            submodule.fsmonitor_server_context()?,
            Default::default(),
        )?);
        submodules.push(submodule);
    }

    let locked = gix::open_opts(
        &root,
        gix::open::Options::isolated().config_overrides(["gitoxide.core.optionalLocks=false"]),
    )?;
    assert_eq!(
        paths(&locked, true)?,
        ["outer"],
        "status reports the dirty nested submodule"
    );
    let mut status = repo
        .status(gix::progress::Discard, None)?
        .into_index_worktree_iter(None)?;
    assert_eq!(
        status
            .by_ref()
            .map(|item| item.map(|item| item.rela_path().to_string()))
            .collect::<gix::Result<Vec<_>>>()?,
        ["outer"],
        "only the submodule is dirty"
    );
    for submodule in &submodules {
        assert!(
            submodule.open_index()?.fs_monitor().is_none(),
            "status leaves the submodule index alone until the caller permits writeback"
        );
    }
    let mut outcome = status.into_outcome().expect("consuming status produces an outcome");
    assert!(outcome.has_changes(), "submodule refreshes warrant an index write");
    outcome.write_changes().expect("a submodule index can be written")?;
    assert_eq!(
        std::fs::read(repo.index_path())?,
        root_index,
        "writing submodule changes does not require a superproject index write"
    );
    for submodule in &submodules {
        let index = submodule.open_index()?;
        assert!(
            matches!(index.fs_monitor().map(gix::index::extension::FsMonitor::token),
                Some(gix::index::extension::fs_monitor::Token::V2 { token }) if token.starts_with(b"gix:")),
            "the same writeback saves the detected daemon's checkpoint in every submodule"
        );
    }
    assert!(
        submodules[1].open_index()?.untracked().is_some(),
        "writeback also saves the innermost submodule's untracked cache"
    );
    for server in servers {
        server.shutdown()?;
    }
    Ok(())
}

#[test]
#[cfg(any(target_os = "macos", windows))]
fn git_daemon_starts_in_deep_repositories_and_observes_changes_after_writeback() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let fixture = gix_testtools::scripted_fixture_writable("make_status_fsmonitor.sh")?;
    let root = move_into_deep_directory(fixture.path())?;
    let root = root.as_path();
    let current_dir = std::env::current_dir()?;
    let probe = gix_testtools::git_command(root)
        .args(["fsmonitor--daemon", "status"])
        .output()?;
    if String::from_utf8_lossy(&probe.stderr).contains("not supported") {
        return Ok(());
    }

    struct StopDaemon<'a>(&'a Path);
    impl Drop for StopDaemon<'_> {
        fn drop(&mut self) {
            if let Err(err) = gix_testtools::git_command(self.0)
                .args(["fsmonitor--daemon", "stop"])
                .output()
            {
                eprintln!("Could not stop the fixture's filesystem monitor: {err}");
            }
        }
    }
    let _stop = StopDaemon(root);
    gix_testtools::git(root, "config core.fsmonitor true")?;
    let repo = repository(root)?;
    assert_eq!(
        paths(&repo, true)?,
        ["dir/a", "directory", "dirty", "reported", "unreported", "untracked"],
        "the first daemon query invalidates the old hook token"
    );
    assert!(
        gix_testtools::git_command(root)
            .args(["fsmonitor--daemon", "status"])
            .output()?
            .status
            .success(),
        "status starts the daemon when it is not already running"
    );
    let index = gix::index::File::at(root.join(".git/index"), repo.object_hash(), false, Default::default())?;
    assert!(
        matches!(index.fs_monitor().map(gix::index::extension::FsMonitor::token), Some(
            gix::index::extension::fs_monitor::Token::V2 { token }
        ) if token.starts_with(b"builtin:")),
        "writeback saves the daemon's token in a Git-readable extension"
    );

    #[cfg(unix)]
    let repo = {
        gix_testtools::git(root, "config --unset core.fsmonitor")?;
        gix::open_opts(root, gix::open::Options::isolated())?
    };

    std::fs::write(root.join("dir/b"), "changed after the daemon's first query\n")?;
    std::fs::remove_file(root.join("reported"))?;
    std::fs::write(root.join("new-untracked"), "new file\n")?;
    let baseline = gix_testtools::git_command(root)
        .args(["-c", "core.fsmonitor=false", "status", "--porcelain"])
        .env("GIT_OPTIONAL_LOCKS", "0")
        .output()?;
    assert!(
        baseline.status.success(),
        "Git's full scan supplies the reference status"
    );
    let mut expected: Vec<_> = std::str::from_utf8(&baseline.stdout)?
        .lines()
        .map(|line| line[3..].to_owned())
        .collect();
    expected.sort();
    assert_eq!(
        paths(&repo, true)?,
        expected,
        "daemon events expose tracked modifications and deletions alongside untracked files"
    );
    assert!(
        repo.open_index()?.fs_monitor().is_some(),
        "status keeps the running daemon's checkpoint"
    );
    gix_testtools::git(root, "fsmonitor--daemon stop")?;
    assert!(
        !gix_testtools::git_command(root)
            .args(["fsmonitor--daemon", "status"])
            .output()?
            .status
            .success(),
        "the fixture's daemon is stopped before cleanup"
    );
    assert_eq!(
        std::env::current_dir()?,
        current_dir,
        "status must preserve the process working directory"
    );
    Ok(())
}

#[test]
#[cfg(unix)]
fn long_socket_paths_preserve_monitor_acceleration_and_the_working_directory() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let fixture = gix_testtools::scripted_fixture_writable("make_status_fsmonitor.sh")?;
    let root = move_into_deep_directory(fixture.path())?;
    let repo = repository(&root)?;
    let current_dir = std::env::current_dir()?;
    assert_eq!(
        mock_status(&repo, &root, b"next-token", b"000dmock-two\x000000", false)?,
        ["dirty", "untracked"],
        "a long canonical repository path must still query the daemon and skip valid entries"
    );
    assert_eq!(
        std::env::current_dir()?,
        current_dir,
        "status must preserve the process working directory"
    );
    Ok(())
}

#[test]
#[cfg(unix)]
fn mock_daemon_refreshes_tokens_skips_unreported_paths_and_falls_back_on_failure() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let fixture = gix_testtools::scripted_fixture_writable("make_status_fsmonitor.sh")?;
    let root = fixture.path();
    let repo = repository(root)?;
    let expected = ["dir/a", "dirty", "reported", "untracked"];
    assert_eq!(
        mock_status(
            &repo,
            root,
            b"next-token",
            b"000cmock-one000e\x00reported\x000009dir/\x000000",
            true,
        )?,
        expected,
        "packet boundaries can split a response token or path without affecting status"
    );
    std::fs::write(root.join("dir/b"), "unreported change after the first query\n")?;
    assert_eq!(
        mock_status(&repo, root, b"mock-one", b"000dmock-two\x000000", true)?,
        expected,
        "a token-only response skips valid files but retains previously dirty entries"
    );
    assert_eq!(
        mock_status(&repo, root, b"mock-one", b"0008x", false)?,
        [
            "dir/a",
            "dir/b",
            "directory",
            "dirty",
            "reported",
            "unreported",
            "untracked"
        ],
        "a truncated daemon response triggers a complete scan"
    );
    Ok(())
}

#[cfg(unix)]
fn mock_listener(root: &Path) -> TestResult<(gix_testtools::tempfile::TempDir, std::os::unix::net::UnixListener)> {
    // Bind through a short parent alias so the server also supports deep repository paths.
    let alias = gix_testtools::tempfile::tempdir_in("/tmp")?;
    std::os::unix::fs::symlink(root.join(".git"), alias.path().join("git"))?;
    let listener = std::os::unix::net::UnixListener::bind(alias.path().join("git/fsmonitor--daemon.ipc"))?;
    listener.set_nonblocking(true)?;
    Ok((alias, listener))
}

#[cfg(unix)]
fn mock_status(
    repo: &gix::Repository,
    root: &Path,
    expected_token: &[u8],
    response: &[u8],
    write_back: bool,
) -> TestResult<Vec<String>> {
    use std::{
        io::{self, Read, Write},
        time::{Duration, Instant},
    };

    let socket = root.join(".git/fsmonitor--daemon.ipc");
    let (_alias, listener) = mock_listener(root)?;
    let mut expected = format!("{:04x}", expected_token.len() + 4).into_bytes();
    expected.extend_from_slice(expected_token);
    expected.extend_from_slice(b"0000");
    let response = response.to_owned();
    let server = std::thread::spawn(move || -> io::Result<()> {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(err) if err.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(err) => return Err(err),
            }
        };
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        let mut request = vec![0; expected.len()];
        stream.read_exact(&mut request)?;
        assert_eq!(request, expected, "each query uses the previously persisted token");
        stream.write_all(&response)?;
        Ok(())
    });
    let result = paths(repo, write_back);
    server.join().expect("the mock server must finish without panicking")?;
    std::fs::remove_file(socket)?;
    result
}

#[test]
#[cfg(unix)]
fn unconfigured_status_uses_a_running_daemon_and_falls_back_when_it_stops() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let fixture = gix_testtools::scripted_fixture_writable("make_status_fsmonitor.sh")?;
    let root = fixture.path();
    gix_testtools::git(root, "config --unset core.fsmonitor")?;
    let repo = gix::open_opts(root, gix::open::Options::isolated())?;
    let full_scan = ["dir/a", "directory", "dirty", "reported", "unreported", "untracked"];
    assert_eq!(
        mock_status(
            &repo,
            root,
            b"builtin:fake",
            b"002dgix:0123456789abcdef0123456789abcdef-0:1\x000000",
            true,
        )?,
        full_scan,
        "the first daemon query cannot use the old hook's checkpoint"
    );
    std::fs::write(root.join("dir/b"), "changed after the automatic query\n")?;
    assert_eq!(
        mock_status(
            &repo,
            root,
            b"gix:0123456789abcdef0123456789abcdef-0:1",
            b"002dgix:0123456789abcdef0123456789abcdef-0:2\x000000",
            false,
        )?,
        full_scan,
        "an unset core.fsmonitor can reuse a running daemon's checkpoint"
    );

    let running_only = gix::open_opts(
        root,
        gix::open::Options::isolated()
            .config_overrides(["core.fsmonitor=true", "gitoxide.fsmonitor.allowExternalCommands=false"]),
    )?;
    assert_eq!(
        mock_status(
            &running_only,
            root,
            b"gix:0123456789abcdef0123456789abcdef-0:1",
            b"002dgix:0123456789abcdef0123456789abcdef-0:2\x000000",
            false,
        )?,
        full_scan,
        "restricted status can still reuse a native daemon checkpoint"
    );

    let (_alias, listener) = mock_listener(root)?;
    for options in [
        gix::open::Options::isolated()
            .config_overrides(["core.fsmonitor=false", "gitoxide.fsmonitor.socketTimeout=100"]),
        gix::open::Options::isolated()
            .with_enforced_trust(gix_sec::Trust::Reduced)
            .config_overrides(["gitoxide.fsmonitor.socketTimeout=100"]),
    ] {
        let repo = gix::open_opts(root, options)?;
        assert!(paths(&repo, false)?.iter().any(|path| path == "dir/b"));
        assert_eq!(
            listener
                .accept()
                .expect_err("status bypasses the listening socket")
                .kind(),
            std::io::ErrorKind::WouldBlock,
            "disabled and reduced-trust repositories never connect implicitly"
        );
    }
    drop(listener);
    assert!(
        paths(&repo, true)?.iter().any(|path| path == "dir/b"),
        "a stale socket falls back to scanning without starting a daemon"
    );
    assert!(
        repo.open_index()?.fs_monitor().is_none(),
        "writeback removes the stale checkpoint"
    );
    Ok(())
}

#[test]
#[cfg(unix)]
fn configured_response_limit_controls_monitor_fallback() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let fixture = gix_testtools::scripted_fixture_writable("make_status_fsmonitor.sh")?;
    let root = fixture.path();
    for limit in [0, 8, 9] {
        let repo = gix::open_opts(
            root,
            gix::open::Options::isolated().config_overrides([
                "core.fsmonitor=true".to_owned(),
                format!("gitoxide.fsmonitor.maxResponseSize={limit}"),
            ]),
        )?;
        let actual = mock_status(&repo, root, b"next-token", b"000dmock-two\x000000", false)?;
        let expected: &[&str] = if limit == 9 {
            &["dirty", "untracked"]
        } else {
            &["dir/a", "directory", "dirty", "reported", "unreported", "untracked"]
        };
        assert_eq!(
            actual, expected,
            "the 9-byte payload must fit the configured limit {limit}"
        );
    }
    Ok(())
}
