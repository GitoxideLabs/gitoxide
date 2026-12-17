use gix_testtools::TestResult;

fn paths(repo: &gix::Repository) -> gix::Result<Vec<String>> {
    let mut paths = repo
        .status(gix::progress::Discard, None)?
        .into_index_worktree_iter(None)?
        .map(|item| item.map(|item| item.rela_path().to_string()))
        .collect::<gix::Result<Vec<_>>>()?;
    paths.sort();
    Ok(paths)
}

fn status_outcome(repo: &gix::Repository) -> gix::Result<gix::status::Outcome> {
    let mut iter = repo
        .status(gix::progress::Discard, None)?
        .into_index_worktree_iter(None)?;
    iter.by_ref().collect::<gix::Result<Vec<_>>>()?;
    Ok(iter.into_outcome().expect("fully consumed status has an outcome"))
}

fn set_hook_token(root: &std::path::Path, token: &str) -> TestResult {
    std::fs::write(
        root.join(".git/fsmonitor-hook"),
        "#!/bin/sh
cat .git/fsmonitor-token
printf '\\000'
cat .git/fsmonitor-paths
",
    )?;
    std::fs::write(root.join(".git/fsmonitor-token"), token)?;
    Ok(())
}

#[test]
fn hook_skips_unreported_files_but_keeps_dirty_entries_and_untracked_files() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let root = gix_testtools::scripted_fixture_read_only("make_status_fsmonitor.sh")?;
    let repo = gix::open_opts(&root, gix::open::Options::isolated())?;
    let mut expected: Vec<_> = std::fs::read_to_string(root.join(".git/expected-status"))?
        .lines()
        .map(|line| line[3..].to_owned())
        .collect();
    expected.sort();
    assert_eq!(expected, ["dir/a", "dirty", "reported", "untracked"]);
    assert_eq!(
        paths(&repo)?,
        expected,
        "a successful query permits Git's scan omissions"
    );
    assert_eq!(paths(&repo)?, expected, "each call refreshes its own index snapshot");
    Ok(())
}

#[test]
fn external_commands_can_be_disabled_for_status() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let root = gix_testtools::scripted_fixture_read_only("make_status_fsmonitor.sh")?;
    let repo = gix::open_opts(
        &root,
        gix::open::Options::isolated().config_overrides(["gitoxide.fsmonitor.allowExternalCommands=false"]),
    )?;
    assert_eq!(
        paths(&repo)?,
        ["dir/a", "directory", "dirty", "reported", "unreported", "untracked"],
        "a hook present in the repository configuration must not prune the scan"
    );
    Ok(())
}

#[test]
fn explicitly_disabled_monitor_preserves_only_the_token_on_stat_writeback() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let fixture = gix_testtools::scripted_fixture_writable("make_status_fsmonitor.sh")?;
    let root = fixture.path();
    let repo = gix::open_opts(
        root,
        gix::open::Options::isolated().config_overrides(["core.fsmonitor=false"]),
    )?;
    let original = repo.open_index()?;
    let checkpoint = original.fs_monitor().expect("Git primed the monitor").token();
    std::fs::File::options()
        .write(true)
        .open(root.join("dir/b"))?
        .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1))?;
    assert!(
        paths(&repo)?.iter().any(|path| path == "unreported"),
        "the bitmap cannot prune the scan"
    );
    let mut outcome = status_outcome(&repo)?;
    outcome.write_changes().expect("the clean file needs a stat update")?;
    let written = repo.open_index()?;
    let monitor = written
        .fs_monitor()
        .expect("an unrelated stat update keeps the checkpoint");
    assert_eq!(
        monitor.token(),
        checkpoint,
        "the disabled monitor cannot advance its token"
    );
    assert_eq!(
        monitor.valid_entries(written.entries().len()),
        Some(vec![false; written.entries().len()]),
        "no entry is vouched for without a query"
    );
    assert!(
        !status_outcome(&repo)?.has_changes(),
        "a retained token alone does not request a write"
    );
    Ok(())
}

#[test]
fn disabled_failed_and_malformed_hooks_fall_back_to_full_status() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let root = gix_testtools::scripted_fixture_read_only("make_status_fsmonitor.sh")?;
    for value in [
        "false",
        ".git/fsmonitor-fail",
        ".git/fsmonitor-malformed",
        "missing-fsmonitor-hook",
    ] {
        let repo = gix::open_opts(
            &root,
            gix::open::Options::isolated().config_overrides([
                format!("core.fsmonitor={value}"),
                "gitoxide.core.externalCommandStderr=false".into(),
            ]),
        )?;
        assert_eq!(
            paths(&repo)?,
            ["dir/a", "directory", "dirty", "reported", "unreported", "untracked"],
            "{value}"
        );
    }
    for (version, events) in [
        (5, b"\0".as_slice()),
        (6, b"\0reported\0".as_slice()),
        (7, b"reported\0\0dir\0".as_slice()),
        (8, b"reported\0\0".as_slice()),
    ] {
        let (root, ()) =
            gix_testtools::scripted_fixture_read_only_with_post("make_status_fsmonitor.sh", version, |fixture| {
                if let gix_testtools::FixtureState::Uninitialized(path) = fixture {
                    std::fs::write(path.join(".git/fsmonitor-paths"), events)?;
                }
                Ok(())
            })?;
        for protocol in [1, 2] {
            let repo = gix::open_opts(
                &root,
                gix::open::Options::isolated().config_overrides([format!("core.fsmonitorHookVersion={protocol}")]),
            )?;
            assert_eq!(
                paths(&repo)?,
                ["dir/a", "directory", "dirty", "reported", "unreported", "untracked"],
                "empty path records invalidate the full checkpoint with protocol {protocol}"
            );
        }
    }
    Ok(())
}

#[test]
fn hook_protocol_selection_and_shell_commands() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let root = gix_testtools::scripted_fixture_read_only("make_status_fsmonitor.sh")?;
    for command in [
        ".git/fsmonitor-hook",
        ".git/fsmonitor-v1",
        "sh .git/fsmonitor-hook",
        "GIX_FSMONITOR_TEST=1 .git/fsmonitor-hook",
    ] {
        for version in [None, Some(1), Some(2), Some(3)] {
            let mut overrides = vec![format!("core.fsmonitor={command}")];
            if let Some(version) = version {
                overrides.push(format!("core.fsmonitorHookVersion={version}"));
            }
            let repo = gix::open_opts(&root, gix::open::Options::isolated().config_overrides(overrides))?;
            let expected: &[&str] = if command == ".git/fsmonitor-v1" && version == Some(2) {
                &["dir/a", "directory", "dirty", "reported", "unreported", "untracked"]
            } else {
                &["dir/a", "dirty", "reported", "untracked"]
            };
            assert_eq!(paths(&repo)?, expected, "{command}, version {version:?}");
        }
    }
    Ok(())
}

#[test]
fn persisted_tokens_and_partial_status_keep_unvisited_dirty_entries() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let fixture = gix_testtools::scripted_fixture_writable("make_status_fsmonitor.sh")?;
    let root = fixture.path();
    let repo = gix::open_opts(root, gix::open::Options::isolated())?;
    let tree = repo.index()?.tree().cloned().expect("the fixture has a cache-tree");
    set_hook_token(root, "after-partial-status")?;
    std::fs::write(root.join(".git/fsmonitor-paths"), b"reported\0dir\0unreported\0")?;
    let mut iter = repo
        .status(gix::progress::Discard, None)?
        .into_index_worktree_iter(["reported".into(), "dir/b".into()])?;
    assert_eq!(iter.by_ref().collect::<gix::Result<Vec<_>>>()?.len(), 1);
    let mut outcome = iter.into_outcome().expect("fully consumed iterator has an outcome");
    assert!(outcome.has_changes(), "revalidating clean dir/b requests writeback");
    outcome.write_changes().expect("monitor state is pending")?;
    assert!(!outcome.has_changes(), "writeback consumes all pending state");
    assert!(outcome.write_changes().is_none(), "writeback happens once");
    let index = gix::index::File::at(root.join(".git/index"), repo.object_hash(), false, Default::default())?;
    assert_eq!(
        index.tree(),
        Some(&tree),
        "stat and monitor updates preserve the cache-tree"
    );
    let monitor = index.fs_monitor().expect("writeback retains FSMN");
    assert_eq!(
        monitor.token(),
        &gix::index::extension::fs_monitor::Token::V2 {
            token: "after-partial-status".into()
        }
    );
    std::fs::write(root.join(".git/fsmonitor-paths"), b"")?;
    assert_eq!(
        paths(&repo)?,
        ["dir/a", "dirty", "reported", "unreported", "untracked"],
        "unvisited reported changes survive token advancement"
    );
    let git = gix_testtools::git_command(root)
        .args(["status", "--porcelain"])
        .output()?;
    assert!(git.status.success(), "Git accepts the written FSMN extension");
    let mut expected: Vec<_> = std::str::from_utf8(&git.stdout)?
        .lines()
        .map(|line| line[3..].to_owned())
        .collect();
    expected.sort();
    assert_eq!(
        paths(&repo)?,
        expected,
        "Git and gix read the refreshed bitmap identically"
    );
    Ok(())
}

#[test]
fn optional_writeback_preserves_a_busy_or_newer_index() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let fixture = gix_testtools::scripted_fixture_writable("make_status_fsmonitor.sh")?;
    let root = fixture.path();
    let repo = gix::open_opts(root, gix::open::Options::isolated())?;
    let index = repo.index_path();
    let original = std::fs::read(&index)?;
    let mut busy = status_outcome(&repo)?;
    assert!(busy.has_changes(), "this scan would normally refresh the index");

    let disabled = gix::open_opts(
        root,
        gix::open::Options::isolated().config_overrides(["gitoxide.core.optionalLocks=false"]),
    )?;
    let mut outcome = status_outcome(&disabled)?;
    assert!(
        !outcome.has_changes() && outcome.write_changes().is_none(),
        "disabled optional locks suppress refresh"
    );
    assert_eq!(std::fs::read(&index)?, original, "the index stays byte-for-byte intact");

    let lock = index.with_extension("lock");
    std::fs::write(&lock, "busy")?;
    assert!(
        busy.write_changes().is_none(),
        "status succeeds while another writer holds the lock"
    );
    assert_eq!(
        std::fs::read(&lock)?,
        b"busy",
        "status preserves the other writer's lock"
    );
    std::fs::remove_file(lock)?;

    let mut stale = status_outcome(&repo)?;
    gix_testtools::git(root, "add untracked")?;
    let staged = std::fs::read(&index)?;
    assert_ne!(staged, original, "staging replaced the scanned index");
    assert!(
        stale.write_changes().is_none(),
        "the pending refresh skips a newer index"
    );
    assert_eq!(
        std::fs::read(index)?,
        staged,
        "the newer staging survives status writeback"
    );
    Ok(())
}

#[test]
fn partial_status_keeps_a_same_size_edit_outside_the_pathspec_visible() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let fixture = gix_testtools::scripted_fixture_writable("make_status_fsmonitor.sh")?;
    let root = fixture.path();
    gix_testtools::git(root, "config core.trustctime false")?;
    gix_testtools::git(root, "config core.checkStat minimal")?;
    // Model two edits within one filesystem clock tick. The later index write advances past that tick.
    let tick = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
    let racy = root.join("racy");
    std::fs::write(&racy, "old")?;
    std::fs::File::options().write(true).open(&racy)?.set_modified(tick)?;
    gix_testtools::git(root, "add racy")?;
    std::fs::File::options()
        .write(true)
        .open(root.join(".git/index"))?
        .set_modified(tick)?;
    std::fs::write(&racy, "new")?;
    std::fs::File::options().write(true).open(&racy)?.set_modified(tick)?;
    std::fs::write(root.join(".git/fsmonitor-paths"), b"dir/b\0racy\0")?;
    let repo = gix::open_opts(root, gix::open::Options::isolated())?;
    assert!(
        paths(&repo)?.iter().any(|p| p == "racy"),
        "the same-size edit is visible initially"
    );
    let mut iter = repo
        .status(gix::progress::Discard, None)?
        .into_index_worktree_iter(["dir/b".into()])?;
    iter.by_ref().collect::<gix::Result<Vec<_>>>()?;
    iter.into_outcome()
        .expect("status completed")
        .write_changes()
        .expect("dir/b was revalidated")?;
    std::fs::write(root.join(".git/fsmonitor-paths"), b"")?;
    assert!(
        paths(&repo)?.iter().any(|p| p == "racy"),
        "gix still sees the unvisited edit"
    );
    let git = gix_testtools::git_command(root)
        .args(["diff-files", "--name-only", "--", "racy"])
        .output()?;
    assert!(git.status.success());
    assert_eq!(
        git.stdout, b"racy\n",
        "Git also sees the edit after checkpoint writeback"
    );
    Ok(())
}

#[test]
fn directory_events_ignore_case_and_full_invalidation() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    for (version, events, ignore_case, expected) in [
        (1, b"DIR/\0".as_slice(), true, vec!["dir/a", "dirty", "untracked"]),
        (2, b"dir/\0".as_slice(), false, vec!["dir/a", "dirty", "untracked"]),
        (4, b"reported".as_slice(), false, vec!["dirty", "reported", "untracked"]),
        (
            3,
            b"/\0".as_slice(),
            false,
            vec!["dir/a", "directory", "dirty", "reported", "unreported", "untracked"],
        ),
    ] {
        let (root, ()) =
            gix_testtools::scripted_fixture_read_only_with_post("make_status_fsmonitor.sh", version, |fixture| {
                if let gix_testtools::FixtureState::Uninitialized(path) = fixture {
                    std::fs::write(path.join(".git/fsmonitor-paths"), events)?;
                }
                Ok(())
            })?;
        let repo = gix::open_opts(
            &root,
            gix::open::Options::isolated().config_overrides([format!("core.ignoreCase={ignore_case}")]),
        )?;
        let git = gix_testtools::git_command(&root)
            .args(["-c", &format!("core.ignoreCase={ignore_case}"), "status", "--porcelain"])
            .env("GIT_OPTIONAL_LOCKS", "0")
            .output()?;
        assert!(
            git.status.success(),
            "Git supplies the framing and directory-event reference"
        );
        let mut git_paths: Vec<_> = std::str::from_utf8(&git.stdout)?
            .lines()
            .map(|line| &line[3..])
            .collect();
        git_paths.sort();
        assert_eq!(
            git_paths, expected,
            "Git also accepts the final path without a NUL terminator"
        );
        assert_eq!(
            paths(&repo)?,
            expected,
            "directory boundaries and full invalidation are preserved"
        );
    }
    Ok(())
}

#[test]
fn untrusted_configuration_cannot_enable_a_monitor() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    // Rejecting core.symlinks can trigger a temporary symlink probe in the worktree.
    let fixture = gix_testtools::scripted_fixture_writable("make_status_fsmonitor.sh")?;
    let repo = gix::open_opts(
        fixture.path(),
        gix::open::Options::isolated().filter_config_section(|_| false),
    )?;
    assert_eq!(
        paths(&repo)?.len(),
        6,
        "a filtered hook must not authorize scan omissions"
    );
    Ok(())
}

#[test]
fn checkpoint_threshold_respects_config_leniency_and_trust() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let (root, ()) = gix_testtools::scripted_fixture_read_only_with_post("make_status_fsmonitor.sh", 9, |fixture| {
        if let gix_testtools::FixtureState::Uninitialized(path) = fixture {
            std::fs::write(path.join(".git/fsmonitor-paths"), b"not-tracked\0")?;
        }
        Ok(())
    })?;
    for (value, strict, trusted, expected_changes) in [
        ("-1", true, true, None),
        ("invalid", true, true, None),
        ("-1", false, true, Some(false)),
        ("invalid", false, true, Some(false)),
        ("0", true, true, Some(true)),
        ("0", true, false, Some(false)),
        ("invalid", true, false, Some(false)),
    ] {
        let mut options = gix::open::Options::isolated()
            .strict_config(strict)
            .config_overrides([format!("gitoxide.fsmonitor.forceUpdateThreshold={value}")]);
        if !trusted {
            options = options.filter_config_section(|metadata| metadata.source != gix::config::Source::Api);
        }
        let repo = gix::open_opts(&root, options)?;
        let outcome = status_outcome(&repo);
        if let Some(expected_changes) = expected_changes {
            assert_eq!(
                outcome?.has_changes(),
                expected_changes,
                "threshold {value}, strict={strict}, trusted={trusted}"
            );
        } else {
            assert!(outcome.is_err(), "strict configuration rejects threshold {value}");
        }
    }
    Ok(())
}

#[test]
fn first_query_primes_clean_entries_and_persists_checkpoint() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let fixture = gix_testtools::scripted_fixture_writable("make_status_fsmonitor.sh")?;
    let root = fixture.path();
    let repo = gix::open_opts(root, gix::open::Options::isolated())?;
    let mut index = (**repo.index()?).clone();
    index.set_fs_monitor_token(None);
    index.write(Default::default(), Default::default(), None)?;
    let mut iter = repo
        .status(gix::progress::Discard, None)?
        .into_index_worktree_iter(["dir/b".into()])?;
    assert!(iter.by_ref().collect::<gix::Result<Vec<_>>>()?.is_empty());
    let mut outcome = iter.into_outcome().expect("fully consumed status has an outcome");
    assert!(
        outcome.has_changes(),
        "a clean status still persists its first monitor checkpoint"
    );
    outcome.write_changes().expect("the monitor checkpoint is new")?;
    let index = repo.index()?;
    let validity = index
        .fs_monitor()
        .expect("checkpoint was written")
        .valid_entries(index.entries().len())
        .expect("valid bitmap");
    let clean = index.entry_index_by_path("dir/b".into()).expect("fixture entry exists");
    assert!(validity[clean], "the checked clean file becomes valid");
    assert_eq!(
        validity.iter().filter(|valid| **valid).count(),
        1,
        "unvisited files stay dirty after the initial scan"
    );
    Ok(())
}

#[test]
fn repeated_queries_only_write_for_revalidated_clean_entries() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    for hook in [".git/fsmonitor-hook", ".git/fsmonitor-fail"] {
        let fixture = gix_testtools::scripted_fixture_writable("make_status_fsmonitor.sh")?;
        let root = fixture.path();
        // Keep the only clean file non-racy so stat refreshes cannot request another write.
        std::fs::File::options()
            .write(true)
            .open(root.join("dir/b"))?
            .set_modified(std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1))?;
        let repo = gix::open_opts(
            root,
            gix::open::Options::isolated().config_overrides([format!("core.fsmonitor={hook}")]),
        )?;
        let mut outcome = status_outcome(&repo)?;
        assert!(outcome.has_changes(), "the first {hook} query changes monitor state");
        outcome.write_changes().expect("the monitor state changed")?;
        assert_eq!(
            repo.index()?.fs_monitor().is_some(),
            hook == ".git/fsmonitor-hook",
            "only a successful hook retains the monitor checkpoint"
        );

        let mut repeated = status_outcome(&repo)?;
        assert_eq!(
            repeated.has_changes(),
            hook == ".git/fsmonitor-hook",
            "only a successful repeated directory event revalidates clean dir/b"
        );
        if let Some(write) = repeated.write_changes() {
            write?;
        }
        std::fs::write(root.join(".git/fsmonitor-paths"), b"")?;
        let mut unchanged = status_outcome(&repo)?;
        assert!(
            !unchanged.has_changes(),
            "an empty repeated response does not request writeback"
        );
        assert!(unchanged.write_changes().is_none(), "there is no pending index write");
    }
    Ok(())
}

#[test]
fn checkpoint_writes_follow_the_reported_path_threshold() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    for (threshold, path, count, terminated, should_write) in [
        (None, "not-tracked", 0, true, false),
        (None, "reported", 1, true, false),
        (None, "not-tracked", 100, true, false),
        (None, "not-tracked", 101, true, true),
        (None, "not-tracked", 101, false, true),
        (Some(2), "not-tracked", 2, false, false),
        (Some(2), "not-tracked", 3, false, true),
        (Some(0), "not-tracked", 0, true, false),
        (Some(0), "not-tracked", 1, false, true),
    ] {
        let fixture = gix_testtools::scripted_fixture_writable("make_status_fsmonitor.sh")?;
        let root = fixture.path();
        set_hook_token(root, "advanced-token")?;
        // Duplicate unmatched paths still count, including a final record without a terminator.
        let mut events = format!("{path}\0").into_bytes().repeat(count);
        if !terminated {
            events.pop();
        }
        std::fs::write(root.join(".git/fsmonitor-paths"), events)?;
        let repo = gix::open_opts(
            root,
            gix::open::Options::isolated()
                .config_overrides(threshold.map(|value| format!("gitoxide.fsmonitor.forceUpdateThreshold={value}"))),
        )?;
        let previous_token = repo.index()?.fs_monitor().expect("fixture has FSMN").token().clone();
        let new_token = gix::index::extension::fs_monitor::Token::V2 {
            token: "advanced-token".into(),
        };
        let expected_token = if should_write { &new_token } else { &previous_token };
        let before = std::fs::read(root.join(".git/index"))?;
        let mut outcome = status_outcome(&repo)?;
        assert_eq!(
            outcome.has_changes(),
            should_write,
            "{count} records for {path} at threshold {threshold:?}, terminated={terminated}"
        );
        if threshold.is_none() {
            // Git also writes racy indexes, independently of filesystem monitor changes.
            let newest_entry = repo
                .index()?
                .entries()
                .iter()
                .map(|entry| entry.stat.mtime.secs)
                .max()
                .expect("fixture has tracked entries");
            std::fs::File::options()
                .write(true)
                .open(root.join(".git/index"))?
                .set_modified(
                    std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(u64::from(newest_entry) + 1),
                )?;
            let git = gix_testtools::git_command(root)
                .args(["status", "--porcelain"])
                .output()?;
            assert!(git.status.success(), "Git status succeeds: {:?}", git.stderr);
            let index = gix::index::File::at(root.join(".git/index"), repo.object_hash(), false, Default::default())?;
            assert_eq!(
                index.fs_monitor().expect("Git retains FSMN").token(),
                expected_token,
                "Git: {count} records for {path}, terminated={terminated}"
            );
            std::fs::write(root.join(".git/index"), &before)?;
        }
        let write = outcome.write_changes();
        assert_eq!(write.is_some(), should_write, "only requested writes are performed");
        write.transpose()?;
        let index = gix::index::File::at(root.join(".git/index"), repo.object_hash(), false, Default::default())?;
        assert_eq!(
            index.fs_monitor().expect("write policy retains FSMN").token(),
            expected_token
        );
        if !should_write {
            assert_eq!(
                std::fs::read(root.join(".git/index"))?,
                before,
                "skipped writes leave the old checkpoint intact"
            );
            assert!(
                !status_outcome(&repo)?.has_changes(),
                "querying the old checkpoint again still avoids a write"
            );
        }
    }
    Ok(())
}
