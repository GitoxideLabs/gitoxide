use std::time::Instant;

use gix::{
    error::{ErrorExt, message},
    notify::{CoverageStatus, Options, WorktreeCoverage},
};
use gix_error::TestResult;

#[test]
fn coverage_status_distinguishes_inactivity_retry_and_verification() -> TestResult {
    let repo = crate::basic_repo()?;
    let open = || gix::open_opts(repo.git_dir(), crate::restricted());
    let mut inactive = repo.monitor(Options {
        metadata: false,
        worktree_coverage: None,
        ..Options::default()
    })?;
    assert_eq!(
        inactive.coverage_status(),
        CoverageStatus::Inactive,
        "disabled subscriptions do not need initialization"
    );
    assert_eq!(
        inactive
            .service(Instant::now(), || panic!("inactive coverage does not reopen"))
            .coverage,
        CoverageStatus::Inactive,
        "the inactive outcome agrees with the monitor"
    );

    let mut monitor = repo.monitor(Options {
        worktree_coverage: Some(WorktreeCoverage::All),
        ..Options::default()
    })?;
    assert_eq!(
        monitor.coverage_status(),
        CoverageStatus::Updating,
        "initial installation is not recovery from a failure"
    );
    let now = Instant::now();
    let initial = monitor.service(now, open);
    assert!(
        initial.errors.is_empty(),
        "initial registration succeeds: {:?}",
        initial.errors
    );
    assert_eq!(
        initial.coverage,
        CoverageStatus::Updating,
        "new registrations need verification"
    );
    let verified = monitor.service(now, open);
    assert!(
        verified.errors.is_empty(),
        "verification succeeds: {:?}",
        verified.errors
    );
    assert_eq!(
        verified.coverage,
        CoverageStatus::Healthy,
        "verified coverage is healthy"
    );

    monitor.rescan();
    let now = Instant::now();
    let failed = monitor.service(now, || Err(message("deliberate discovery failure").raise()));
    assert_eq!(failed.errors.len(), 1, "the discovery failure is reported");
    assert!(
        !monitor.is_primary_missing(),
        "a failed opener alone does not establish that the Git directory disappeared"
    );
    let retry = now + monitor.options().retry_interval;
    let recovering = CoverageStatus::Recovering { retry_at: Some(retry) };
    assert_eq!(failed.coverage, recovering, "failure exposes its retry deadline");

    let quiet = monitor.service(now, || panic!("retry is not due"));
    assert!(quiet.errors.is_empty(), "backoff does not repeat the error");
    assert_eq!(quiet.coverage, recovering, "quiet backoff retains recovery status");

    let repaired = monitor.service(retry, open);
    assert!(repaired.errors.is_empty(), "repair succeeds: {:?}", repaired.errors);
    assert_eq!(
        repaired.coverage,
        CoverageStatus::Updating,
        "repair still requires verification"
    );

    let verified = monitor.service(retry, open);
    assert!(
        verified.errors.is_empty(),
        "repair verification succeeds: {:?}",
        verified.errors
    );
    assert_eq!(
        verified.coverage,
        CoverageStatus::Healthy,
        "verification certifies recovery"
    );
    assert_eq!(
        monitor.coverage_status(),
        verified.coverage,
        "the getter agrees with the outcome"
    );
    Ok(())
}

#[test]
fn shared_metadata_does_not_prevent_linked_coverage_from_becoming_healthy() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only("make_notify_worktrees.sh")?;
    let repo = gix::open_opts(fixture.join("main"), crate::restricted())?;
    let mut monitor = repo.monitor(Options {
        all_worktrees: true,
        worktree_coverage: Some(WorktreeCoverage::All),
        ..Options::default()
    })?;
    let now = Instant::now();
    let mut coverage = CoverageStatus::Updating;
    for _ in 0..3 {
        let outcome = monitor.service(now, || gix::open_opts(repo.git_dir(), crate::restricted()));
        assert!(
            outcome.errors.is_empty(),
            "linked registration succeeds: {:?}",
            outcome.errors
        );
        coverage = outcome.coverage;
    }
    assert_eq!(
        monitor.other_worktrees().count(),
        2,
        "both linked checkouts receive coverage"
    );
    assert_eq!(
        coverage,
        CoverageStatus::Healthy,
        "child metadata coverage is supplied by the parent"
    );
    assert_eq!(
        monitor.coverage_status(),
        coverage,
        "the getter agrees with the outcome for linked coverage"
    );
    Ok(())
}

#[cfg(feature = "status-monitor")]
#[test]
fn primary_git_directory_changes_retire_status_handles() -> TestResult {
    use std::{fs, path::Path, time::Duration};

    use gix::{
        notify::{Outcome, PrimaryChange, RepositoryMonitor},
        status::WorktreeStatusHandle,
    };

    fn service_until(
        monitor: &mut RepositoryMonitor,
        status: &mut WorktreeStatusHandle,
        checkout: &Path,
        done: impl Fn(&Outcome) -> bool,
    ) -> Outcome {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let outcome = monitor.service_with_status(
                Instant::now(),
                || gix::open_opts(checkout, crate::restricted()),
                [&mut *status],
            );
            if done(&outcome) {
                return outcome;
            }
            assert!(
                Instant::now() < deadline,
                "expected a primary repository transition, last error: {:?}",
                outcome.errors
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    let fixture = gix_testtools::tempfile::tempdir()?;
    let root = fixture.path().canonicalize()?;
    let checkout = root.join("checkout");
    fs::create_dir(&checkout)?;
    gix::init(&checkout)?;
    let open = || gix::open_opts(&checkout, crate::restricted());
    let repo = open()?;
    let dot_git = repo.git_dir().to_owned();
    let relocated = root.join("moved.git");
    let mut monitor = repo.monitor(Options {
        all_worktrees: true,
        retry_interval: Duration::from_millis(75),
        ..Options::default()
    })?;
    let mut status = monitor.worktree_status(&repo, Default::default())?;
    service_until(&mut monitor, &mut status, &checkout, |_| true);
    status.refresh(&repo, || false)?;
    assert!(status.snapshot().is_some(), "a live checkout has a baseline");

    fs::rename(&dot_git, &relocated)?;
    let outcome = service_until(&mut monitor, &mut status, &checkout, |out| {
        out.primary == Some(PrimaryChange::Missing)
    });
    assert!(outcome.changes.layout, "clients can invalidate the old layout");
    let next = monitor.service_with_status(Instant::now(), open, [&mut status]);
    assert_eq!(next.primary, None, "the disappearance is reported only once");
    assert!(
        monitor.is_primary_missing(),
        "later service calls still know not to reacquire status for the missing checkout"
    );
    assert!(
        status.is_closed() && status.snapshot().is_none(),
        "a missing checkout retires the old baseline"
    );

    fs::rename(&relocated, &dot_git)?;
    service_until(&mut monitor, &mut status, &checkout, |out| {
        out.primary == Some(PrimaryChange::Restored)
    });
    assert!(!monitor.is_primary_missing(), "restoration permits a new subscription");
    assert!(status.is_closed(), "restoration cannot revive the previous baseline");
    assert_eq!(
        status.coverage_status(),
        CoverageStatus::Inactive,
        "a retired handle has no watches even after the repository returns"
    );
    let repo = open()?;
    let mut status = monitor.worktree_status(&repo, Default::default())?;
    status.refresh(&repo, || false)?;
    assert!(status.snapshot().is_some(), "a restored checkout gets a fresh baseline");

    fs::rename(&dot_git, &relocated)?;
    fs::write(&dot_git, format!("gitdir: {}\n", relocated.display()))?;
    service_until(&mut monitor, &mut status, &checkout, |out| {
        matches!(out.primary, Some(PrimaryChange::Relocated { .. }))
    });
    assert_eq!(
        monitor.layout().git_dir,
        relocated,
        "all-worktree monitoring follows the same checkout"
    );
    assert!(
        status.is_closed(),
        "a retargeted checkout retires the old status handle"
    );

    let repo = open()?;
    let mut status = monitor.worktree_status(&repo, Default::default())?;
    status.refresh(&repo, || false)?;
    fs::remove_dir_all(&relocated)?;
    service_until(&mut monitor, &mut status, &checkout, |out| {
        out.primary == Some(PrimaryChange::Missing)
    });
    assert!(status.is_closed(), "deleting the gitfile target retires status");
    fs::remove_file(&dot_git)?;
    gix::init(&checkout)?;
    service_until(&mut monitor, &mut status, &checkout, |out| {
        matches!(out.primary, Some(PrimaryChange::Relocated { .. }))
    });
    assert!(
        !monitor.is_primary_missing(),
        "rediscovery at a different Git directory clears the missing state without a Restored event"
    );
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn directories_without_permission_do_not_prevent_coverage_of_their_siblings() -> TestResult {
    use std::{fs, io::Write, os::unix::fs::PermissionsExt};

    use super::topology::{wait_for, wait_for_file_change};

    let denied = [("closed", 0o000), ("unsearchable", 0o444)];
    for pooled in [false, true] {
        let fixture = gix_testtools::tempfile::tempdir()?;
        let root = fixture.path().canonicalize()?;
        crate::init_repo_isolated(&root, gix::create::Kind::WithWorktree)?;
        fs::write(root.join(".gitignore"), "ignored/\n")?;
        fs::create_dir_all(root.join("parent/ignored/deep"))?;
        fs::create_dir(root.join("parent/unsearchable"))?;
        let mut log = fs::File::create(root.join("parent/unsearchable/log"))?;
        for (name, mode) in denied {
            let directory = root.join("parent").join(name);
            fs::create_dir_all(directory.join("deep"))?;
            fs::set_permissions(directory, fs::Permissions::from_mode(mode))?;
        }
        if fs::read_dir(root.join("parent/closed")).is_ok() {
            return Ok(()); // Privileged users can list mode-000 directories.
        }

        let repo = gix::open_opts(&root, crate::restricted())?;
        let mut monitor = repo.monitor(Options {
            watch_pool: pooled.then(Default::default),
            ..Options::default()
        })?;
        wait_for(&mut monitor, &repo, "coverage despite denied directories", |out| {
            out.coverage == CoverageStatus::Healthy
        });
        if cfg!(target_os = "linux") {
            // Its ignore rules are inaccessible, so an event from this directory would fail coverage.
            log.write_all(b"written by a process with access")?;
        }
        wait_for_file_change(&mut monitor, &repo, "parent/file")?;

        // Discovering a sibling reuses what is known about the remaining directories.
        fs::write(root.join(".gitignore"), "")?;
        wait_for_file_change(&mut monitor, &repo, "parent/ignored/deep/file")?;

        for (name, _) in denied {
            let directory = root.join("parent").join(name);
            fs::set_permissions(directory, fs::Permissions::from_mode(0o755))?;
            wait_for_file_change(&mut monitor, &repo, &format!("parent/{name}/deep/file"))?;
        }

        // Status sees tracked files in or beside these, so leaving them out would hide changes.
        #[cfg(target_os = "linux")]
        for (name, mode) in [("parent/closed", 0o111), (".gitignore", 0o000)] {
            let path = root.join(name);
            let permissions = fs::metadata(&path)?.permissions();
            fs::set_permissions(&path, fs::Permissions::from_mode(mode))?;
            monitor.rescan();
            let out = monitor.service(Instant::now(), || gix::open_opts(&root, crate::restricted()));
            assert_eq!(out.errors.len(), 1, "lost coverage of {name} is reported");
            fs::set_permissions(&path, permissions)?;
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn failed_registrations_in_a_shared_pool_wait_for_their_retry() -> TestResult {
    use std::{fs, os::unix::fs::PermissionsExt};

    for checkout in ["main", "linked-a"] {
        for projects in [1, 2] {
            let fixture = gix_testtools::scripted_fixture_writable("make_notify_worktrees.sh")?;
            let root = fixture.path().canonicalize()?;
            // Discovery stops at a nested repository, so only registration finds that it can't be listed.
            let nested = root.join(checkout).join("nested");
            crate::init_repo_isolated(&nested, gix::create::Kind::WithWorktree)?;
            fs::set_permissions(&nested, fs::Permissions::from_mode(0o311))?;
            if fs::read_dir(&nested).is_ok() {
                return Ok(()); // Privileged users can list any directory.
            }

            let open = || gix::open_opts(root.join("main"), crate::restricted());
            let options = Options {
                all_worktrees: true,
                watch_pool: Some(Default::default()),
                ..Options::default()
            };
            let mut monitors = (0..projects)
                .map(|_| open()?.monitor(options.clone()))
                .collect::<gix::Result<Vec<_>>>()?;
            let now = Instant::now();
            for _ in 0..5 {
                for monitor in &mut monitors {
                    monitor.service(now, open);
                }
            }
            let retry_at = now + options.retry_interval;
            for attempt in [now, retry_at] {
                let mut failures = 0;
                for _ in 0..5 {
                    for monitor in &mut monitors {
                        failures += monitor.service(attempt, open).errors.len();
                    }
                }
                let expected = if attempt == now { 0 } else { projects };
                assert_eq!(
                    failures, expected,
                    "{projects} project(s) with an unwatchable {checkout} only retry when due"
                );
            }
            for monitor in &monitors {
                assert_eq!(
                    monitor.next_timeout(retry_at),
                    Some(options.poll_interval),
                    "the failed {checkout} doesn't keep the event loop awake"
                );
            }
            fs::set_permissions(&nested, fs::Permissions::from_mode(0o755))?;
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn failed_main_checkouts_do_not_delay_directories_in_linked_worktrees() -> TestResult {
    use std::{fs, os::unix::fs::PermissionsExt, time::Duration};

    let fixture = gix_testtools::scripted_fixture_writable("make_notify_worktrees.sh")?;
    let root = fixture.path().canonicalize()?;
    let open = || gix::open_opts(root.join("main"), crate::restricted());
    let options = Options {
        all_worktrees: true,
        watch_pool: Some(Default::default()),
        retry_interval: Duration::from_secs(60),
        ..Options::default()
    };
    let mut monitor = open()?.monitor(options)?;
    let mut service_until = |goal: &str, done: &dyn Fn(&gix::notify::Outcome) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done(&monitor.service(Instant::now(), open)) {
            assert!(Instant::now() < deadline, "timed out waiting for {goal}");
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    service_until("initial coverage", &|out| out.coverage == CoverageStatus::Healthy);

    let ignores = root.join("main/.gitignore");
    fs::write(&ignores, "")?;
    fs::set_permissions(&ignores, fs::Permissions::from_mode(0o000))?;
    if fs::read(&ignores).is_ok() {
        return Ok(()); // Privileged users can read any file.
    }
    service_until("the main checkout to fail", &|out| !out.errors.is_empty());

    let directory = root.join("linked-a/new");
    fs::create_dir(&directory)?;
    service_until("the new directory", &|out| !out.other_worktrees.is_empty());
    std::thread::sleep(Duration::from_millis(50));
    service_until("a pass without changes", &|out| out.other_worktrees.is_empty());
    fs::write(directory.join("file"), "content")?;
    service_until("a file in the new directory", &|out| !out.other_worktrees.is_empty());
    Ok(())
}
