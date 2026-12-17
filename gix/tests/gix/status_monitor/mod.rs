use std::path::Path;

use gix::{
    notify::{Changes, PathChange, Scope},
    status::{
        Item, WorktreeStatusHandle,
        index_worktree::Item as WorktreeItem,
        monitor::{Options, Refresh, Snapshot},
    },
};
use gix_error::TestResult;

mod delta;
mod rules;
mod subscriptions;

fn fixture() -> TestResult<gix_testtools::tempfile::TempDir> {
    Ok(gix_testtools::scripted_fixture_writable(
        "make_status_monitor_index.sh",
    )?)
}

fn open(root: &Path) -> gix::Result<gix::Repository> {
    gix::open_opts(root, gix::open::Options::isolated())
}

fn monitor(root: &Path) -> TestResult<(gix::notify::RepositoryMonitor, WorktreeStatusHandle)> {
    let repo = open(root)?;
    let project = repo.monitor(Default::default())?;
    let status = project.worktree_status(&repo, Default::default())?;
    Ok((project, status))
}

fn refresh(monitor: &mut WorktreeStatusHandle, root: &Path) -> TestResult<Refresh> {
    Ok(monitor.refresh(&open(root)?, || false)?)
}

fn git(root: &Path, args: &[&str]) -> TestResult {
    let output = gix_testtools::git_command(root).args(args).output()?;
    assert!(
        output.status.success(),
        "Git changes the disposable fixture with {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

fn invalidate_index(monitor: &mut WorktreeStatusHandle) {
    monitor.invalidate_changes(&Changes {
        index: true,
        ..Default::default()
    });
}

fn scope(path: &str) -> Option<Scope> {
    Some(Scope::Paths(vec![PathChange {
        path: path.into(),
        kind: gix::notify::plumbing::EventKind::Any,
        path_kind: gix::notify::plumbing::PathKind::Any,
    }]))
}

fn snapshot_items(snapshot: &Snapshot) -> Vec<Item> {
    snapshot
        .iter()
        .map(|row| row.as_ref().cloned())
        .collect::<Result<_, _>>()
        .expect("every status entry should have been collected successfully")
}

fn cached_items(monitor: &WorktreeStatusHandle) -> Vec<Item> {
    snapshot_items(monitor.snapshot().expect("a successful refresh published a snapshot"))
}

pub(crate) fn assert_matches_fresh_status(monitor: &WorktreeStatusHandle, root: &Path) -> TestResult {
    let mut fresh = open(root)?
        .status(gix::progress::Discard, None)?
        .index_worktree_options_mut(|options| {
            options.sorting = Some(gix::status::plumbing::index_as_worktree_with_renames::Sorting::ByPathCaseSensitive);
        })
        .into_vec(None)?;
    let rank = |item: &Item| match item {
        Item::TreeIndex(_) => 0,
        Item::IndexWorktree(_) => 1,
    };
    fresh.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| a.location().cmp(b.location())));
    assert_eq!(
        cached_items(monitor),
        fresh,
        "the cached snapshot includes the current index positions and entry backing"
    );
    Ok(())
}

#[test]
fn refresh_owns_the_published_snapshot_even_after_closure() -> TestResult {
    let root = gix_testtools::scripted_fixture_read_only("make_status_monitor_index.sh")?;
    let (project, mut handle) = monitor(&root)?;
    let initial = refresh(&mut handle, &root)?;
    let cached = refresh(&mut handle, &root)?;
    drop(project);
    assert!(handle.snapshot().is_none(), "the closed subscription hides its cache");
    assert!(
        initial.changed()
            && initial.snapshot().is_empty()
            && initial.snapshot().is_clean()
            && initial.snapshot().is_complete(),
        "even a clean first baseline is new"
    );
    assert!(
        !cached.changed() && cached.snapshot().is_clean(),
        "the cached reply also owns its baseline"
    );
    assert!(
        initial.coverage().covers_worktree_path("a".into()),
        "the initial scan covers tracked files even when they are clean"
    );
    assert!(
        !cached.coverage().covers_worktree_path("a".into()),
        "reusing a snapshot does not mean its paths were checked again"
    );
    Ok(())
}

#[test]
fn pending_refreshes_obey_notification_scope_limits() -> TestResult {
    let root = gix_testtools::scripted_fixture_read_only("make_status_monitor_index.sh")?;
    let repo = open(&root)?;
    let project = repo.monitor(gix::notify::Options {
        max_scopes: 1,
        max_scope_bytes: 3,
        ..Default::default()
    })?;
    let mut handle = project.worktree_status(&repo, Default::default())?;
    handle.refresh(&repo, || false)?;
    for (paths, expected) in [
        (&["src", "src"][..], scope("src")),
        (&["a", "b"][..], Some(Scope::All)),
        (&["long"][..], Some(Scope::All)),
    ] {
        for path in paths {
            handle.invalidate_changes(&Changes::worktree_paths([*path]));
        }
        let update = handle.refresh(&repo, || false)?;
        assert_eq!(
            update.coverage().unstaged(),
            expected.as_ref(),
            "only distinct paths count toward the pending refresh limits for {paths:?}"
        );
    }
    Ok(())
}

#[test]
fn refresh_coverage_remembers_case_and_directory_boundaries() -> TestResult {
    let root = gix_testtools::scripted_fixture_read_only("make_status_monitor_index.sh")?;
    for ignore_case in [true, false] {
        let repo = gix::open_opts(
            &root,
            gix::open::Options::isolated().config_overrides([format!("core.ignoreCase={ignore_case}")]),
        )?;
        let project = repo.monitor(Default::default())?;
        let mut handle = project.worktree_status(&repo, Default::default())?;
        handle.refresh(&repo, || false)?;
        handle.invalidate_changes(&Changes::worktree_paths(["src"]));
        let refresh = handle.refresh(&repo, || false)?;
        let coverage = refresh.coverage();
        assert!(
            coverage.covers_worktree_path("src/file".into()),
            "invalidating a directory covers its descendants"
        );
        assert_eq!(
            coverage.covers_worktree_path("SRC/file".into()),
            ignore_case,
            "directory matching must respect core.ignoreCase={ignore_case}"
        );
        assert!(
            !coverage.covers_worktree_path("src2/file".into()),
            "a shared prefix does not make src2 a descendant of src"
        );
    }
    Ok(())
}

#[test]
#[cfg(unix)]
fn partial_snapshots_keep_readable_siblings_and_entry_errors() -> TestResult {
    let root = gix_testtools::scripted_fixture_read_only("status-inaccessible.sh")?;
    if std::fs::File::open(root.join("same")).is_ok() {
        return Ok(()); // Privileged users can read mode-000 files.
    }
    let (_project, mut handle) = monitor(&root)?;
    let initial = refresh(&mut handle, &root)?;
    let snapshot = initial.snapshot();
    assert!(
        !snapshot.is_complete() && !snapshot.is_clean(),
        "an unreadable tracked file prevents the snapshot from certifying a clean worktree"
    );
    assert!(
        snapshot
            .iter()
            .any(|row| matches!(row, Ok(item) if item.location() == "top")),
        "a modified sibling remains visible"
    );
    let error = snapshot
        .entry_errors()
        .find(|err| err.path == root.join("same"))
        .expect("the unreadable tracked file has a diagnostic");
    assert_eq!(
        error
            .probable_cause()
            .downcast_ref::<std::io::Error>()
            .map(std::io::Error::kind),
        Some(std::io::ErrorKind::PermissionDenied),
        "the native permission error survives publication"
    );
    assert_eq!(
        initial.changes().count(),
        snapshot.iter().filter(|row| row.is_ok()).count(),
        "only successful rows are added to the initial delta"
    );
    assert!(
        !handle.needs_refresh() && handle.refresh_failure().is_none(),
        "an entry error does not schedule a retry"
    );
    handle.invalidate_changes(&Changes {
        worktree: scope("top"),
        ..Default::default()
    });
    let update = refresh(&mut handle, &root)?;
    assert_eq!(
        update.coverage().unstaged().cloned(),
        scope("top"),
        "an unreadable sibling must not widen a path-scoped refresh"
    );
    assert!(
        update.snapshot().entry_errors().any(|err| std::ptr::eq(err, error)),
        "refreshing a sibling retains the original exception without rechecking its path"
    );
    Ok(())
}

#[test]
#[cfg(all(unix, feature = "parallel"))]
fn publication_respects_project_changes_during_collection() -> TestResult {
    use std::{
        thread,
        time::{Duration, Instant},
    };

    for close in [false, true] {
        let fixture = gix_testtools::scripted_fixture_writable("status-clean-filter-mode.sh")?;
        // Pause collection until the project has invalidated or closed the subscription.
        let repo = gix::open_opts(
            fixture.path(),
            gix::open::Options::isolated().config_overrides([
                "filter.demo.clean=touch .git/started && for i in $(seq 1 500); do
                    if test -e .git/released; then cat; exit 0; fi
                    sleep 0.02
                done; exit 1",
            ]),
        )?;
        let mut project = repo.monitor(Default::default())?;
        let mut handle = project.worktree_status(&repo, Default::default())?;
        let root = fixture.path().to_owned();
        let worker = thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            while !root.join(".git/started").exists() {
                assert!(Instant::now() < deadline, "the filter starts during collection");
                thread::sleep(Duration::from_millis(5));
            }
            let project = if close {
                drop(project);
                None
            } else {
                project.rescan();
                let outcome = project.service(Instant::now(), || open(&root));
                assert!(outcome.changes.references, "the rescan publishes fresh input");
                Some(project)
            };
            std::fs::write(root.join(".git/released"), "").expect("release the filter in the writable fixture");
            project
        });
        let result = handle.refresh(&repo, || false);
        let _project = worker.join().expect("project worker finishes");
        if close {
            assert!(
                result.expect_err("closure wins before publication").is_validation(),
                "a closed subscription invalidates the refresh target rather than failing collection"
            );
            assert!(
                handle.is_closed() && handle.snapshot().cloned().is_none(),
                "an in-flight refresh cannot publish a snapshot after project shutdown"
            );
            assert!(handle.refresh_failure().is_none(), "a closed handle cannot retry");
        } else {
            result?;
            assert!(handle.snapshot().cloned().is_some(), "the in-flight refresh completed");
            assert!(handle.needs_refresh(), "publication preserves later invalidations");
        }
    }
    Ok(())
}

#[test]
#[cfg(unix)]
fn failed_clean_filter_recovers_on_a_scoped_refresh() -> TestResult {
    use gix::{filter::plumbing::driver::apply::CleanFilterError, status::monitor::Change};

    let root = gix_testtools::scripted_fixture_read_only("status-clean-filter-mode.sh")?;
    let (_project, mut handle) = monitor(&root)?;
    let initial = refresh(&mut handle, &root)?;
    let first = initial.snapshot();
    let [Err(error)] = &first[..] else {
        panic!("the failed filter should be the only status row: {first:?}");
    };
    assert!(
        !first.is_clean() && !first.is_complete(),
        "an error alone makes status non-clean and incomplete"
    );
    let entry = error.error();
    assert_eq!(
        entry.path,
        root.join("file"),
        "the filter diagnostic identifies the worktree file that failed"
    );
    assert_eq!(
        entry.relative_path.as_ref().map(|path| path.as_slice()),
        Some(b"file".as_slice()),
        "the relative path ties the error row to subsequent worktree invalidations"
    );
    assert_eq!(
        error
            .downcast_any_ref::<CleanFilterError>()
            .map(|cause| cause.name.as_slice()),
        Some(b"demo".as_slice()),
        "the entry exception retains the failing filter"
    );
    assert!(
        first
            .entry_errors()
            .next()
            .is_some_and(|err| std::ptr::eq(err, error.as_ref())),
        "the error iterator borrows the exception from the snapshot row"
    );
    assert!(initial.changes().next().is_none(), "errors are not item additions");
    let repaired = gix::open_opts(
        &root,
        gix::open::Options::isolated().config_overrides(["filter.demo.clean=cat"]),
    )?;
    invalidate_index(&mut handle);
    let unrelated = handle.refresh(&repaired, || false)?;
    assert_eq!(
        unrelated.coverage().unstaged(),
        None,
        "index-only work stays index-only"
    );
    assert!(
        matches!(&unrelated.snapshot()[..], [Err(retained)] if gix::parallel::OwnShared::ptr_eq(retained, error)),
        "the original filter exception survives until its path is invalidated"
    );
    handle.invalidate_changes(&Changes::worktree_paths(["file"]));
    let update = handle.refresh(&repaired, || false)?;
    assert_eq!(
        update.coverage().unstaged().cloned(),
        scope("file"),
        "recovering from a filter failure only requires rechecking the affected file"
    );
    let current = update.snapshot();
    assert!(
        current.is_complete() && !current.is_clean(),
        "a successful recheck clears the error and retains the edit"
    );
    assert!(
        matches!(&current[..], [Ok(item)] if item.location() == "file"),
        "the mode change replaces the error row"
    );
    assert_eq!(
        first.entry_errors().len(),
        1,
        "previous snapshots retain their diagnostics"
    );
    assert!(
        matches!(update.changes().collect::<Vec<_>>().as_slice(), [Change::Addition(item)] if item.location() == "file"),
        "recovery adds the successful item without deleting a diagnostic"
    );

    handle.invalidate_changes(&Changes::worktree_paths(["file"]));
    let failed_again = refresh(&mut handle, &root)?;
    assert!(
        matches!(&failed_again.snapshot()[..], [Err(_)]),
        "when the filter fails again its error replaces the previously readable change"
    );
    assert!(
        matches!(failed_again.changes().collect::<Vec<_>>().as_slice(), [Change::Deletion(item)] if item.location() == "file"),
        "a new failure removes the previous item without adding a diagnostic to the delta"
    );
    Ok(())
}

#[test]
fn partial_snapshots_replace_projection_errors_when_rehashing_candidates() -> TestResult {
    let root = gix_testtools::scripted_fixture_read_only("status-clean-filter.sh")?;
    let repo = gix::open_opts(
        &root,
        gix::open::Options::isolated().config_overrides(["filter.demo.clean="]),
    )?;
    let project = repo.monitor(Default::default())?;
    let mut handle = project.worktree_status(
        &repo,
        gix::status::monitor::Options {
            worktree_rewrites: Some(gix::diff::Rewrites {
                copies: Some(gix::diff::rewrites::Copies::default()),
                ..Default::default()
            }),
            ..Default::default()
        },
    )?;
    for _ in 0..2 {
        handle.refresh(&repo, || false)?;
        let snapshot = handle.snapshot().cloned().expect("partial snapshot");
        let candidates = snapshot
            .entry_errors()
            .filter(|err| err.path.ends_with("candidate.filtered"))
            .count();
        assert_eq!(
            candidates, 1,
            "reprojecting a retained candidate replaces its diagnostic"
        );
        handle.invalidate_changes(&Changes {
            worktree: scope("sibling"),
            ..Default::default()
        });
    }
    Ok(())
}

#[test]
fn status_retries_without_new_input_and_preserves_the_last_snapshot() -> TestResult {
    use std::time::{Duration, Instant};
    let fixture = fixture()?;
    let root = fixture.path();
    let repo = open(root)?;
    let retry_interval = Duration::from_millis(750);
    let project = repo.monitor(gix::notify::Options {
        retry_interval,
        ..Default::default()
    })?;
    let mut handle = project.worktree_status(&repo, Default::default())?;
    std::fs::write(root.join("tracked"), "changed\n")?;
    let initial = refresh(&mut handle, root)?;
    let index = root.join(".git/index");
    let original = std::fs::read(&index)?;
    std::fs::write(&index, "invalid")?;
    invalidate_index(&mut handle);
    for attempt in 1..=5 {
        let before = Instant::now();
        assert!(
            refresh(&mut handle, root).is_err(),
            "an invalid index fails the entire refresh"
        );
        let failure = handle.refresh_failure().expect("the last failure remains observable");
        assert_eq!(
            failure.attempts, attempt,
            "consecutive failures accumulate even without new invalidations"
        );
        assert!(
            failure.message.contains("index"),
            "the diagnostic identifies the problem"
        );
        let retry_at = failure.retry_at;
        assert!(
            (before + retry_interval..=Instant::now() + retry_interval).contains(&retry_at),
            "every failure schedules another attempt at the configured interval"
        );
        assert!(!handle.refresh_due(before), "a failed refresh backs off");
        assert_eq!(
            handle.next_timeout(before),
            Some(retry_at - before),
            "the event loop must wake for the retry even if no notifications arrive"
        );
        assert!(handle.refresh_due(retry_at), "no new invalidation is required");
        assert_eq!(
            handle.next_timeout(retry_at),
            Some(Duration::ZERO),
            "the event loop must not sleep past a due retry"
        );
    }
    assert!(handle.needs_refresh(), "the cached snapshot remains stale");
    assert_eq!(
        cached_items(&handle),
        snapshot_items(initial.snapshot()),
        "whole-refresh failures preserve the last successful items without publishing an error row"
    );
    std::fs::write(index, original)?;
    refresh(&mut handle, root)?;
    assert!(handle.refresh_failure().is_none(), "success clears the diagnostic");
    Ok(())
}

#[test]
fn bare_status_monitor_collects_staged_changes() -> TestResult {
    let (root, ()) = gix_testtools::scripted_fixture_read_only_with_post("make_status_monitor_index.sh", 1, |state| {
        if let gix_testtools::FixtureState::Uninitialized(path) = state {
            gix_testtools::git(path, "update-index --force-remove -- a")?;
            gix_testtools::git(path, "config core.bare true")?;
        }
        Ok(())
    })?;
    let repo = open(&root.join(".git"))?;
    assert!(repo.is_bare(), "the staged index belongs to a bare repository");
    let project = repo.monitor(Default::default())?;
    let mut monitor = project.worktree_status(&repo, Default::default())?;
    let update = monitor.refresh(&repo, || false)?;
    assert!(
        matches!(monitor.snapshot().map(|snapshot| &snapshot[..]), Some([Ok(item @ Item::TreeIndex(_))]) if item.location() == "a"),
        "the staged deletion is visible without a worktree"
    );
    assert!(
        update.coverage().staged() && update.coverage().unstaged().is_none(),
        "only the staged domain was refreshed"
    );
    Ok(())
}

#[test]
fn full_status_monitor_requires_metadata_notifications() -> TestResult {
    let root = gix_testtools::scripted_fixture_read_only("make_status_monitor_index.sh")?;
    let repo = open(&root)?;
    for worktree_coverage in [
        None,
        Some(gix::notify::WorktreeCoverage::ExcludeIgnoredFiles),
        Some(gix::notify::WorktreeCoverage::All),
    ] {
        let project = repo.monitor(gix::notify::Options {
            metadata: false,
            worktree_coverage,
            ..Default::default()
        })?;
        let error = project
            .worktree_status(&repo, Default::default())
            .err()
            .expect("a full status snapshot needs index and reference notifications");
        assert!(
            error.to_string().contains("metadata"),
            "the error identifies the unsupported notification setting"
        );
    }
    Ok(())
}

#[test]
fn matching_unicode_paths_keep_incremental_coverage() -> TestResult {
    let fixture = fixture()?;
    let root = fixture.path();
    let path = "東京.txt";
    std::fs::write(root.join(path), "initial\n")?;
    git(root, &["add", "--", path])?;
    let (_project, mut monitor) = monitor(root)?;
    refresh(&mut monitor, root)?;

    std::fs::write(root.join(path), "changed\n")?;
    monitor.invalidate_changes(&Changes::worktree_paths([path]));
    assert_eq!(
        refresh(&mut monitor, root)?.coverage().unstaged().cloned(),
        scope(path),
        "a non-ASCII path with matching spelling only refreshes that file"
    );
    assert_matches_fresh_status(&monitor, root)
}

#[cfg(target_os = "macos")]
#[test]
fn explicit_unicode_spellings_cover_new_and_removed_untracked_files() -> TestResult {
    let fixture = fixture()?;
    let root = fixture.path();
    git(root, &["config", "core.precomposeUnicode", "false"])?;
    let (_project, mut monitor) = monitor(root)?;
    refresh(&mut monitor, root)?;

    std::fs::create_dir(root.join("nested"))?;
    for prefix in ["nested/", ""] {
        let native = format!("{prefix}Cafe\u{301}");
        let path = root.join(&native);
        let changes = Changes::worktree_paths([native, format!("{prefix}Café")]);
        std::fs::write(&path, "new\n")?;
        monitor.invalidate_changes(&changes);
        assert!(
            matches!(
                refresh(&mut monitor, root)?.coverage().unstaged(),
                Some(Scope::Paths(_))
            ),
            "an untracked Unicode name does not require a full scan"
        );
        assert_matches_fresh_status(&monitor, root)?;

        std::fs::remove_file(path)?;
        monitor.invalidate_changes(&changes);
        refresh(&mut monitor, root)?;
        assert_matches_fresh_status(&monitor, root)?;
    }
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn reporting_both_unicode_spellings_retires_the_untracked_row_after_staging() -> TestResult {
    let fixture = fixture()?;
    let root = fixture.path();
    git(root, &["config", "core.precomposeUnicode", "false"])?;
    std::fs::write(root.join("Cafe\u{301}"), "untracked\n")?;
    let (_project, mut monitor) = monitor(root)?;
    refresh(&mut monitor, root)?;
    std::fs::rename(root.join("Cafe\u{301}"), root.join("temporary"))?;
    std::fs::rename(root.join("temporary"), root.join("Café"))?;
    git(root, &["-c", "core.precomposeUnicode=true", "add", "--", "Café"])?;
    monitor.invalidate_changes(&Changes::worktree_paths(["Cafe\u{301}", "Café"]));
    invalidate_index(&mut monitor);
    refresh(&mut monitor, root)?;
    assert_matches_fresh_status(&monitor, root)
}

#[cfg(target_os = "macos")]
#[test]
fn unicode_worktree_aliases_refresh_tracked_files_and_parent_directories() -> TestResult {
    for (indexed_directory, native_directory, precompose) in
        [("Café", "Cafe\u{301}", "true"), ("Cafe\u{301}", "Café", "false")]
    {
        let fixture = fixture()?;
        let root = fixture.path();
        let indexed_path = format!("{indexed_directory}/file");
        let native_path = format!("{native_directory}/file");
        git(root, &["config", "core.precomposeUnicode", precompose])?;
        std::fs::create_dir(root.join(indexed_directory))?;
        std::fs::write(root.join(&indexed_path), "initial\n")?;
        git(root, &["add", "--", &indexed_path])?;
        git(root, &["commit", "-qm", "add Unicode path"])?;
        // Rename before installing watches to make the disk spelling differ from the index.
        std::fs::rename(root.join(indexed_directory), root.join("temporary-directory"))?;
        std::fs::rename(root.join("temporary-directory"), root.join(native_directory))?;
        git(root, &["config", "core.precomposeUnicode", "false"])?;
        assert!(
            open(root)?
                .index()?
                .entry_by_path(indexed_path.as_str().into())
                .is_some(),
            "the fixture retains the requested index spelling"
        );

        let has_tracked_change = |monitor: &WorktreeStatusHandle| {
            cached_items(monitor).iter().any(|item| {
                matches!(
                    item,
                    Item::IndexWorktree(WorktreeItem::Modification { rela_path, .. })
                        if rela_path.as_slice() == indexed_path.as_bytes()
                )
            })
        };
        let (_project, mut monitor) = monitor(root)?;
        refresh(&mut monitor, root)?;
        assert!(!has_tracked_change(&monitor), "the indexed Unicode file starts clean");

        std::fs::write(root.join(&native_path), "changed\n")?;
        monitor.invalidate_changes(&Changes::worktree_paths([native_path.as_str(), indexed_path.as_str()]));
        let update = refresh(&mut monitor, root)?;
        assert!(
            has_tracked_change(&monitor),
            "including the index spelling refreshes the tracked row"
        );
        assert!(
            matches!(update.coverage().unstaged(), Some(Scope::Paths(_))),
            "both literal spellings can be refreshed incrementally"
        );
        assert!(
            !update.coverage().staged(),
            "native file edits do not change staged status"
        );
        assert_matches_fresh_status(&monitor, root)?;

        std::fs::write(root.join(&native_path), "initial\n")?;
        monitor.invalidate_changes(&Changes::worktree_paths([native_directory, indexed_directory]));
        let update = refresh(&mut monitor, root)?;
        assert!(
            !has_tracked_change(&monitor),
            "reporting both parent spellings removes the restored file's cached modification"
        );
        assert!(
            matches!(update.coverage().unstaged(), Some(Scope::Paths(_))),
            "explicit parent spellings keep the refresh scoped"
        );
        assert_matches_fresh_status(&monitor, root)?;

        std::fs::write(root.join("tracked"), "changed\n")?;
        monitor.invalidate_changes(&Changes {
            worktree: scope("tracked"),
            ..Default::default()
        });
        assert_eq!(
            refresh(&mut monitor, root)?.coverage().unstaged().cloned(),
            scope("tracked"),
            "ASCII invalidations retain incremental coverage beside Unicode paths"
        );
        assert_matches_fresh_status(&monitor, root)?;
    }
    Ok(())
}

#[test]
fn staging_one_path_keeps_unrelated_worktree_rows() -> TestResult {
    let fixture = fixture()?;
    let root = fixture.path();
    std::fs::write(root.join("tracked"), "changed\n")?;
    std::fs::write(root.join("z"), "still changed\n")?;
    let (_project, mut monitor) = monitor(root)?;
    refresh(&mut monitor, root)?;

    git(root, &["add", "tracked"])?;
    invalidate_index(&mut monitor);
    let update = refresh(&mut monitor, root)?;
    assert!(update.coverage().staged(), "staging changes the comparison with HEAD");
    assert_eq!(
        update.coverage().unstaged().cloned(),
        scope("tracked"),
        "only the staged path needs a worktree recheck"
    );
    assert_matches_fresh_status(&monitor, root)
}

#[test]
fn earlier_index_insertions_and_removals_rebind_retained_rows() -> TestResult {
    let fixture = fixture()?;
    let root = fixture.path();
    std::fs::write(root.join("z"), "changed\n")?;
    let (_project, mut monitor) = monitor(root)?;
    refresh(&mut monitor, root)?;

    std::fs::write(root.join("0"), "earlier\n")?;
    git(root, &["add", "0"])?;
    invalidate_index(&mut monitor);
    assert_eq!(
        refresh(&mut monitor, root)?.coverage().unstaged().cloned(),
        scope("0"),
        "an earlier insertion does not recheck the retained dirty path"
    );
    assert_matches_fresh_status(&monitor, root)?;

    git(root, &["rm", "--quiet", "--force", "0"])?;
    invalidate_index(&mut monitor);
    assert_eq!(
        refresh(&mut monitor, root)?.coverage().unstaged().cloned(),
        scope("0"),
        "an earlier removal also keeps the worktree scan local"
    );
    assert_matches_fresh_status(&monitor, root)
}

#[test]
fn trackedness_changes_replace_collapsed_untracked_directories() -> TestResult {
    let fixture = fixture()?;
    let root = fixture.path();
    std::fs::create_dir(root.join("dir"))?;
    std::fs::write(root.join("dir/file"), "new\n")?;
    std::fs::write(root.join("dir/other"), "also new\n")?;
    let (_project, mut monitor) = monitor(root)?;
    refresh(&mut monitor, root)?;
    assert_eq!(
        cached_items(&monitor)[0].location(),
        "dir",
        "the untracked subtree initially collapses into one directory row"
    );

    git(root, &["add", "dir/file"])?;
    invalidate_index(&mut monitor);
    assert_eq!(
        refresh(&mut monitor, root)?.coverage().unstaged().cloned(),
        scope("dir"),
        "staging a descendant refreshes the collapsed ancestor"
    );
    assert_matches_fresh_status(&monitor, root)?;

    git(root, &["rm", "--cached", "--quiet", "dir/file"])?;
    invalidate_index(&mut monitor);
    assert_eq!(
        refresh(&mut monitor, root)?.coverage().unstaged().cloned(),
        scope("dir"),
        "removing the tracked descendant can collapse the ancestor again"
    );
    assert_eq!(
        cached_items(&monitor)[0].location(),
        "dir",
        "both retained worktree files collapse back into one untracked directory"
    );
    assert_matches_fresh_status(&monitor, root)?;

    monitor.set_options(Options {
        untracked_files: gix::status::UntrackedFiles::Files,
        ..*monitor.options()
    });
    let update = refresh(&mut monitor, root)?;
    assert!(
        !update.coverage().staged(),
        "untracked file display does not affect the comparison between HEAD and the index"
    );
    assert_eq!(
        update.coverage().unstaged(),
        Some(&Scope::All),
        "switching to individual files can expand collapsed directories anywhere in the worktree"
    );
    let items = cached_items(&monitor);
    assert_eq!(
        items.iter().map(Item::location).collect::<Vec<_>>(),
        ["dir/file", "dir/other"],
        "switching to individual files replaces the collapsed directory without a filesystem event"
    );
    Ok(())
}

#[test]
fn status_flags_refresh_the_affected_path() -> TestResult {
    let fixture = fixture()?;
    let root = fixture.path();
    std::fs::write(root.join("tracked"), "changed\n")?;
    let (_project, mut monitor) = monitor(root)?;
    refresh(&mut monitor, root)?;

    for flag in [
        "--assume-unchanged",
        "--no-assume-unchanged",
        "--skip-worktree",
        "--no-skip-worktree",
    ] {
        git(root, &["update-index", flag, "tracked"])?;
        invalidate_index(&mut monitor);
        assert_eq!(
            refresh(&mut monitor, root)?.coverage().unstaged().cloned(),
            scope("tracked"),
            "{flag} affects status without changing unrelated file contents"
        );
        assert_matches_fresh_status(&monitor, root)?;
    }
    Ok(())
}

#[test]
fn intent_to_add_transitions_refresh_the_affected_path() -> TestResult {
    let fixture = fixture()?;
    let root = fixture.path();
    std::fs::write(root.join("intent"), "new\n")?;
    let (_project, mut monitor) = monitor(root)?;
    refresh(&mut monitor, root)?;

    git(root, &["add", "--intent-to-add", "intent"])?;
    invalidate_index(&mut monitor);
    assert_eq!(
        refresh(&mut monitor, root)?.coverage().unstaged().cloned(),
        scope("intent"),
        "intent-to-add replaces the untracked row"
    );
    assert!(
        cached_items(&monitor).iter().any(|item| matches!(
            item,
            Item::IndexWorktree(WorktreeItem::Modification {
                status: gix::status::plumbing::index_as_worktree::EntryStatus::IntentToAdd,
                ..
            })
        )),
        "the intent-to-add entry remains visible in worktree status"
    );
    assert_matches_fresh_status(&monitor, root)?;

    git(root, &["add", "intent"])?;
    invalidate_index(&mut monitor);
    assert_eq!(
        refresh(&mut monitor, root)?.coverage().unstaged().cloned(),
        scope("intent"),
        "fully staging the path replaces its intent-to-add row"
    );
    assert_matches_fresh_status(&monitor, root)
}

#[test]
fn conflict_stage_changes_preserve_current_entries() -> TestResult {
    use gix::index::entry::{Flags, Mode, Stage};

    let fixture = fixture()?;
    let root = fixture.path();
    std::fs::write(root.join("z"), "changed\n")?;
    let (_project, mut monitor) = monitor(root)?;
    refresh(&mut monitor, root)?;

    let repo = open(root)?;
    let mut index = repo.open_index()?;
    index.remove_entries(|_, path, _| path == "tracked");
    for (stage, content) in [
        (Stage::Base, "base\n"),
        (Stage::Ours, "ours\n"),
        (Stage::Theirs, "theirs\n"),
    ] {
        let blob_id = repo.write_blob(content)?;
        index.dangerously_push_entry(
            Default::default(),
            blob_id.detach(),
            Flags::from_stage(stage),
            Mode::FILE,
            "tracked".into(),
        );
    }
    index.sort_entries();
    index.write(Default::default(), repo.refs.shared_repository_permissions, None)?;
    invalidate_index(&mut monitor);
    assert_eq!(
        refresh(&mut monitor, root)?.coverage().unstaged().cloned(),
        scope("tracked"),
        "conflict stages form one affected path"
    );
    assert_matches_fresh_status(&monitor, root)?;

    let mut index = repo.open_index()?;
    index
        .entry_mut_by_path_and_stage("tracked".into(), Stage::Ours)
        .expect("the fixture has an ours stage")
        .flags |= Flags::EXTENDED;
    index.write(Default::default(), repo.refs.shared_repository_permissions, None)?;
    invalidate_index(&mut monitor);
    let update = refresh(&mut monitor, root)?;
    assert!(
        !update.coverage().staged() && update.coverage().unstaged().is_none(),
        "conflict storage flags do not require status scans"
    );
    assert!(
        update.changed(),
        "embedded conflict metadata follows the rewritten index"
    );
    assert_matches_fresh_status(&monitor, root)?;

    let mut index = repo.open_index()?;
    index.remove_entries(|_, path, entry| path == "tracked" && entry.stage() == Stage::Base);
    index.write(Default::default(), repo.refs.shared_repository_permissions, None)?;
    invalidate_index(&mut monitor);
    assert_eq!(
        refresh(&mut monitor, root)?.coverage().unstaged().cloned(),
        scope("tracked"),
        "removing one stage changes the same conflict row"
    );
    assert_matches_fresh_status(&monitor, root)
}

#[test]
fn stat_only_index_changes_do_not_recompute_staged_status() -> TestResult {
    let fixture = fixture()?;
    let root = fixture.path();
    std::fs::write(root.join("tracked"), "changed\n")?;
    let (_project, mut monitor) = monitor(root)?;
    refresh(&mut monitor, root)?;

    let repo = open(root)?;
    let mut index = repo.open_index()?;
    index
        .entry_mut_by_path_and_stage("tracked".into(), gix::index::entry::Stage::Unconflicted)
        .expect("the fixture tracks this path")
        .stat
        .ctime
        .secs ^= 1;
    index.write(Default::default(), repo.refs.shared_repository_permissions, None)?;
    invalidate_index(&mut monitor);
    let update = refresh(&mut monitor, root)?;
    assert!(!update.coverage().staged(), "stat caches do not change staged contents");
    assert_eq!(
        update.coverage().unstaged().cloned(),
        scope("tracked"),
        "only the entry with changed stat data is rechecked"
    );
    assert_matches_fresh_status(&monitor, root)
}

#[test]
fn unchanged_index_invalidations_do_not_recompute_status() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only("make_status_monitor_index.sh")?;
    let root = fixture.as_path();
    let (_project, mut monitor) = monitor(root)?;
    refresh(&mut monitor, root)?;

    invalidate_index(&mut monitor);
    let update = refresh(&mut monitor, root)?;
    assert!(
        !update.changed() && !update.coverage().staged() && update.coverage().unstaged().is_none(),
        "an unchanged index leaves both status domains and the snapshot unchanged"
    );
    assert!(
        !monitor.needs_refresh(),
        "the verified index invalidation is consumed without a status scan"
    );
    assert_matches_fresh_status(&monitor, root)
}

#[test]
fn cancellation_preserves_the_previous_index_baseline_for_retry() -> TestResult {
    let fixture = fixture()?;
    let root = fixture.path();
    std::fs::write(root.join("tracked"), "changed\n")?;
    let (_project, mut monitor) = monitor(root)?;
    refresh(&mut monitor, root)?;
    let previous = cached_items(&monitor);

    git(root, &["add", "tracked"])?;
    invalidate_index(&mut monitor);
    assert!(
        monitor.refresh(&open(root)?, || true).is_err(),
        "cancelled index refreshes cannot publish partial state"
    );
    assert_eq!(
        cached_items(&monitor),
        previous,
        "cancellation retains the previous status snapshot"
    );
    assert!(monitor.needs_refresh(), "the cancelled index change remains pending");
    assert_eq!(
        refresh(&mut monitor, root)?.coverage().unstaged().cloned(),
        scope("tracked"),
        "retry still compares against the old index baseline"
    );
    assert_matches_fresh_status(&monitor, root)
}

#[test]
fn staged_rename_tracking_recomputes_cross_path_pairs() -> TestResult {
    let fixture = fixture()?;
    let root = fixture.path();
    git(root, &["rm", "--quiet", "a"])?;
    let (_project, mut monitor) = monitor(root)?;
    refresh(&mut monitor, root)?;

    std::fs::write(root.join("renamed"), "early\n")?;
    git(root, &["add", "renamed"])?;
    invalidate_index(&mut monitor);
    let update = refresh(&mut monitor, root)?;
    assert!(
        update.coverage().staged(),
        "the new staged path can pair with an existing deletion elsewhere"
    );
    assert_eq!(
        update.coverage().unstaged().cloned(),
        scope("renamed"),
        "staged rename tracking does not broaden worktree checking"
    );
    assert!(
        cached_items(&monitor).iter().any(|item| matches!(
            item,
            Item::TreeIndex(gix::diff::index::Change::Rewrite { source_location, location, .. })
                if source_location.as_ref() == "a" && location.as_ref() == "renamed"
        )),
        "the previous deletion becomes a staged rename"
    );
    assert_matches_fresh_status(&monitor, root)
}

#[test]
fn staged_rename_tracking_can_override_repository_configuration() -> TestResult {
    let fixture = fixture()?;
    let root = fixture.path();
    git(root, &["config", "status.renames", "false"])?;
    git(root, &["mv", "a", "renamed"])?;
    let (_project, mut monitor) = monitor(root)?;
    let initial = refresh(&mut monitor, root)?;
    assert_eq!(initial.snapshot().len(), 2, "rename detection is initially disabled");
    monitor.set_options(Options {
        tree_index_track_renames: gix::status::tree_index::TrackRenames::Given(Default::default()),
        ..*monitor.options()
    });
    let update = refresh(&mut monitor, root)?;
    assert!(
        update.coverage().staged(),
        "enabling rename detection must reconsider the staged deletion and addition as a pair"
    );
    assert_eq!(
        update.coverage().unstaged(),
        None,
        "only staged status needs recomputing"
    );
    assert!(
        cached_items(&monitor).iter().any(|item| matches!(
            item,
            Item::TreeIndex(gix::diff::index::Change::Rewrite { source_location, location, .. })
                if source_location.as_ref() == "a" && location.as_ref() == "renamed"
        )),
        "the explicit staged rename policy overrides status.renames=false"
    );
    Ok(())
}

#[test]
fn submodule_verification_keeps_the_checkout_inferred_from_its_gitfile() -> TestResult {
    use std::time::{Duration, Instant};

    use gix::notify::{CoverageStatus, plumbing};

    // The gitfile in d points at .git/target/.git, whose parent is a different, clean checkout.
    let root = gix_testtools::scripted_fixture_read_only("make_unlisted_gitlinks.sh")?
        .join("listed-gitfile-worktree-inference");
    let repo = open(&root)?;
    let mut project = repo.monitor(gix::notify::Options {
        watch_pool: Some(plumbing::WatchPool::new(plumbing::Options {
            backend: plumbing::BackendMode::Poll,
            poll_interval: Duration::from_secs(60),
            ..Default::default()
        })?),
        ..Default::default()
    })?;
    let mut handle = project.worktree_status(&repo, Default::default())?;
    for _ in 0..6 {
        let out = project.service_with_status(Instant::now(), || open(&root), [&mut handle]);
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        if handle.refresh_due(Instant::now()) {
            assert!(!refresh(&mut handle, &root)?.snapshot().is_clean(), "d is modified");
        }
    }
    assert_eq!(
        project.next_timeout_with_status(Instant::now(), [&handle]),
        Some(project.options().poll_interval),
        "verification must settle instead of alternating between the two checkouts"
    );
    assert_eq!(project.coverage_with_status([&handle]), CoverageStatus::Healthy);
    Ok(())
}

#[test]
fn pooled_worktree_subscription_changes_refresh_status_without_recovery_backoff() -> TestResult {
    use std::time::{Duration, Instant};

    use gix::notify::{CoverageStatus, plumbing};

    let fixture = gix_testtools::scripted_fixture_writable("make_notify_worktrees.sh")?;
    let root = fixture.path().canonicalize()?.join("main");
    let repo = open(&root)?;
    let linked = vec![repo.git_dir().join("worktrees/linked-a")];
    // Only the pool's synchronous registration changes should trigger a scan during this test.
    let pool = plumbing::WatchPool::new(plumbing::Options {
        backend: plumbing::BackendMode::Poll,
        poll_interval: Duration::from_secs(60),
        ..Default::default()
    })?;
    let mut project = repo.monitor(gix::notify::Options {
        all_worktrees: true,
        worktree_filter: Some(linked.clone()),
        watch_pool: Some(pool.clone()),
        ..Default::default()
    })?;
    let mut status = project.worktree_status(&repo, Options::default())?;
    for selection in [linked.clone(), vec![], linked] {
        project.update_subscriptions(Some(selection), vec![])?;
        for _ in 0..3 {
            let _guard = pool.defer_removals();
            let out = project.service_with_status(Instant::now(), || open(&root), [&mut status]);
            assert!(out.errors.is_empty(), "{:?}", out.errors);
            assert!(
                !matches!(out.coverage, CoverageStatus::Recovering { .. }),
                "changing a sibling subscription must not delay the next edit: {:?}",
                out.coverage
            );
        }
        assert!(refresh(&mut status, &root)?.snapshot().is_clean());
    }
    let mut other = pool.watcher();
    let independent = plumbing::Watch {
        path: fixture.path().join("bare.git"),
        recursive: false,
    };
    for subscription in [Some(independent), None] {
        other.replace(subscription)?;
        let out = project.service_with_status(Instant::now(), || open(&root), [&mut status]);
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert_eq!(out.changes.worktree, None, "independent roots preserve coverage");
        assert!(
            !status.refresh_due(Instant::now()),
            "the cached status is still current"
        );
    }
    // A recursive ancestor takes over the checkout watches. Both transitions need a
    // fresh snapshot even if no file event arrives across the registration gap.
    let ancestor = plumbing::Watch {
        path: fixture.path().to_owned(),
        recursive: true,
    };
    for (subscription, contents, clean) in [(Some(ancestor), "changed\n", false), (None, "tracked\n", true)] {
        other.replace(subscription)?;
        std::fs::write(root.join("tracked/file"), contents)?;
        let out = project.service_with_status(Instant::now(), || open(&root), [&mut status]);
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert_eq!(out.changes.worktree, Some(Scope::All), "cover the registration gap");
        assert_eq!(refresh(&mut status, &root)?.snapshot().is_clean(), clean);
    }
    Ok(())
}

#[test]
fn live_subscriptions_preserve_snapshots_pending_refresh_and_failed_updates() -> TestResult {
    let fixture = fixture()?;
    let root = fixture.path();
    std::fs::write(root.join("tracked"), "modified\n")?;
    let (mut project, mut monitor) = monitor(root)?;
    refresh(&mut monitor, root)?;
    let previous = cached_items(&monitor);
    invalidate_index(&mut monitor);
    assert!(
        monitor.refresh(&open(root)?, || true).is_err(),
        "interruption leaves pending status and a retry deadline"
    );
    let now = std::time::Instant::now();
    assert!(!monitor.refresh_due(now), "the interrupted refresh is in backoff");
    project.update_subscriptions(
        Some(vec![]),
        vec![gix::notify::InvalidationPath {
            id: gix::notify::InvalidationId(1),
            path: root.join("application-state"),
            changes: Changes {
                operations: true,
                ..Default::default()
            },
        }],
    )?;
    assert_eq!(
        cached_items(&monitor),
        previous,
        "subscription changes retain owned status"
    );
    assert!(
        !monitor.refresh_due(now),
        "subscription changes retain the pending retry"
    );
    let before = project.options().clone();
    assert!(
        project
            .update_subscriptions(
                None,
                vec![gix::notify::InvalidationPath {
                    id: gix::notify::InvalidationId(2),
                    path: std::path::PathBuf::new(),
                    changes: Changes::default(),
                }]
            )
            .is_err(),
        "an invalid dependency rejects the entire update"
    );
    assert_eq!(
        project.options().worktree_filter,
        before.worktree_filter,
        "failed updates retain selection"
    );
    assert_eq!(
        project.options().additional_paths,
        before.additional_paths,
        "failed updates retain dependencies"
    );
    assert_eq!(cached_items(&monitor), previous, "failed updates retain status");
    let outcome = project.service(std::time::Instant::now(), || open(root));
    assert!(
        outcome.changes.operations,
        "the next service publishes the application invalidation"
    );
    Ok(())
}

#[cfg(feature = "async-notify")]
mod asynchronous {
    use std::time::{Duration, Instant};

    use super::*;

    #[tokio::test(flavor = "current_thread")]
    async fn handle_waits_for_its_project_and_processes_status_on_a_worker() -> TestResult {
        let root = gix_testtools::scripted_fixture_read_only("make_status_monitor_index.sh")?;
        let (mut project, mut status) = monitor(&root)?;
        let repo = open(&root)?;
        for _ in 0..3 {
            project.service(Instant::now(), || Ok(repo.clone()));
        }
        status.service(Instant::now());
        tokio::time::timeout(Duration::from_secs(1), status.ready_async()).await?;
        let (status, baseline) = status.process_async(move |status| refresh(status, &root)).await?;
        baseline?;
        let executor = std::thread::current().id();
        let mut waiting = Box::pin(async { tokio::join!(status.ready_service_async(), status.ready_service_async()) });
        assert!(
            tokio::time::timeout(Duration::from_millis(50), &mut waiting)
                .await
                .is_err(),
            "all waiters on a clean handle sleep until the project delivers an invalidation"
        );
        project.rescan();
        project.service(Instant::now(), || Ok(repo.clone()));
        tokio::time::timeout(Duration::from_secs(1), waiting).await?;
        let (status, outcome) = status
            .service_async_with(Instant::now(), move |_, outcome| {
                assert_ne!(
                    std::thread::current().id(),
                    executor,
                    "submodule service and processing run on a worker"
                );
                outcome
            })
            .await?;
        assert!(outcome.changes.references, "the handle received the shared rescan");
        drop(project);
        tokio::time::timeout(Duration::from_secs(1), status.ready_async()).await?;
        assert!(status.is_closed(), "project shutdown wakes and closes its handles");
        status.shutdown_async().await?;
        Ok(())
    }

    #[tokio::test(flavor = "current_thread")]
    async fn settled_submodules_wake_on_native_events_without_periodic_polling() -> TestResult {
        let fixture = gix_testtools::scripted_fixture_writable("make_status_monitor_submodules.sh")?;
        let root = fixture.path().join("root");
        let repo = open(&root)?;
        let poll_interval = Duration::from_millis(40);
        let mut project = repo.monitor(gix::notify::Options {
            poll_interval,
            retry_interval: Duration::from_millis(75),
            ..Default::default()
        })?;
        let mut handle = project.worktree_status(&repo, Default::default())?;
        let end = Instant::now() + Duration::from_secs(8);
        loop {
            let outcome = project.service_with_status(Instant::now(), || open(&root), [&mut handle]);
            assert!(
                outcome.errors.is_empty(),
                "the project and its submodules are watchable"
            );
            refresh(&mut handle, &root)?;
            if outcome.coverage == gix::notify::CoverageStatus::Healthy
                && tokio::time::timeout(Duration::from_millis(400), project.ready_with_status_async([&handle]))
                    .await
                    .is_err()
            {
                break;
            }
            assert!(
                Instant::now() < end,
                "a hidden view waits past the blocking polling interval"
            );
        }
        let now = Instant::now();
        assert_eq!(
            handle.next_service_timeout(now),
            Some(poll_interval),
            "blocking submodule service inherits the project's idle wait"
        );
        assert_eq!(
            project.next_timeout_with_status(now, [&handle]),
            Some(poll_interval),
            "the combined blocking deadline honors the same interval"
        );
        handle.invalidate();
        handle
            .refresh(&repo, || true)
            .expect_err("interrupting the scan schedules a retry without touching the filesystem");
        let (visible, hidden, project_wait) = tokio::join!(
            tokio::time::timeout_at(end.into(), handle.ready_async()),
            tokio::time::timeout(Duration::from_millis(350), handle.ready_service_async()),
            tokio::time::timeout(Duration::from_millis(350), project.ready_with_status_async([&handle])),
        );
        visible?;
        assert!(handle.refresh_due(Instant::now()), "a visible view wakes for its retry");
        assert!(
            hidden.is_err(),
            "a deferred snapshot does not wake a hidden status view"
        );
        assert!(
            project_wait.is_err(),
            "the project waits for notification service, not for a handle's refresh retry"
        );
        let (local, combined, commit) = tokio::join!(
            biased;
            tokio::time::timeout_at(end.into(), handle.ready_service_async()),
            tokio::time::timeout_at(end.into(), project.ready_with_status_async([&handle])),
            async { git(&root.join("outer/inner"), &["commit", "--allow-empty", "-qm", "advance a nested HEAD"]) },
        );
        commit?;
        local?;
        combined?;
        drop(handle);
        loop {
            tokio::time::timeout_at(end.into(), project.ready_async()).await?;
            let out = project.service(Instant::now(), || open(&root));
            assert!(out.errors.is_empty(), "retained native registrations can be serviced");
            if matches!(out.changes.worktree, Some(Scope::Paths(paths)) if paths.iter().any(|p| p.path == "outer")) {
                break;
            }
        }
        Ok(())
    }

    #[tokio::test(flavor = "current_thread")]
    async fn cancelled_processing_tears_down_unclaimed_results_on_workers() -> TestResult {
        struct RecordDrop(Option<tokio::sync::oneshot::Sender<std::thread::ThreadId>>);
        impl Drop for RecordDrop {
            fn drop(&mut self) {
                if let Some(record) = self.0.take() {
                    let _ = record.send(std::thread::current().id());
                }
            }
        }
        let root = gix_testtools::scripted_fixture_read_only("make_status_monitor_index.sh")?;
        let (_project, monitor) = monitor(&root)?;
        let executor = std::thread::current().id();
        let (started, processing) = tokio::sync::oneshot::channel();
        let (release, released) = std::sync::mpsc::channel();
        let (record, dropped) = tokio::sync::oneshot::channel();
        let reply = monitor.process_async(move |_| {
            let _ = started.send(());
            released.recv().expect("the test releases the active processor");
            RecordDrop(Some(record))
        });
        tokio::time::timeout(Duration::from_secs(2), processing).await??;
        drop(reply);
        release.send(())?;
        assert_ne!(
            tokio::time::timeout(Duration::from_secs(2), dropped).await??,
            executor,
            "cancelled processing leaves result teardown on a worker"
        );
        Ok(())
    }
}

#[test]
fn cached_snapshot_retains_its_committed_head_until_successful_refresh() -> TestResult {
    let fixture = fixture()?;
    let root = fixture.path();
    let (_project, mut monitor) = monitor(root)?;
    assert_eq!(
        monitor.snapshot().and_then(Snapshot::head_id),
        None,
        "an unread snapshot has no committed HEAD baseline"
    );
    refresh(&mut monitor, root)?;
    let previous_head = open(root)?.head_id()?.detach();
    let previous = monitor
        .snapshot()
        .cloned()
        .expect("a successful refresh can be handed to another worker");
    assert!(
        previous.matches_repository(&open(root)?)?,
        "reopening the same checkout at the same HEAD keeps the snapshot valid"
    );
    assert_eq!(
        previous.git_dir(),
        monitor.layout().git_dir,
        "the snapshot identifies the checkout whose index was scanned"
    );
    assert_eq!(
        previous.head_id(),
        Some(previous_head),
        "a cloned snapshot retains the commit used for staged status"
    );
    assert_eq!(
        previous.as_ptr(),
        monitor.snapshot().expect("the same snapshot").as_ptr(),
        "cloning a snapshot shares the cached rows instead of copying them"
    );
    #[cfg(feature = "parallel")]
    {
        let copy = previous.clone();
        std::thread::spawn(move || {
            assert_eq!(
                copy.head_id(),
                Some(previous_head),
                "another worker can read the snapshot's baseline without reopening the repository"
            );
        })
        .join()
        .expect("the snapshot crosses threads");
    }
    assert_eq!(
        monitor.snapshot().and_then(Snapshot::head_id),
        Some(previous_head),
        "the successful snapshot records its HEAD baseline"
    );

    std::fs::write(root.join("tracked"), "new HEAD contents\n")?;
    git(root, &["add", "tracked"])?;
    git(root, &["commit", "-qm", "new HEAD"])?;
    let current_head = open(root)?.head_id()?.detach();
    assert_ne!(current_head, previous_head, "the external commit moved HEAD");
    assert!(
        !previous.matches_repository(&open(root)?)?,
        "a moved HEAD makes the snapshot incompatible"
    );
    assert!(
        !monitor.needs_refresh(),
        "native notifications have not yet been serviced"
    );
    let update = refresh(&mut monitor, root)?;
    assert!(
        !update.changed() && !update.coverage().staged() && update.coverage().unstaged().is_none(),
        "a cached refresh leaves the old baseline untouched"
    );
    assert_eq!(
        monitor.snapshot().and_then(Snapshot::head_id),
        Some(previous_head),
        "cached status cannot be relabeled with the current repository HEAD"
    );

    monitor.invalidate();
    assert!(
        monitor.refresh(&open(root)?, || true).is_err(),
        "a failed refresh preserves the committed baseline"
    );
    assert_eq!(
        monitor.snapshot().and_then(Snapshot::head_id),
        Some(previous_head),
        "dirty and failed snapshots retain their original HEAD"
    );
    refresh(&mut monitor, root)?;
    assert_eq!(
        monitor.snapshot().and_then(Snapshot::head_id),
        Some(current_head),
        "a successful refresh commits the new HEAD baseline"
    );
    drop(monitor);
    assert_eq!(
        previous.head_id(),
        Some(previous_head),
        "retained items keep their original commit"
    );
    Ok(())
}

#[test]
fn cached_refresh_rejects_a_different_worktree() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only("make_notify_worktrees.sh")?;
    let main = fixture.join("main");
    let other = fixture.join("linked-a");
    let (project, mut monitor) = monitor(&main)?;
    refresh(&mut monitor, &main)?;
    let before = cached_items(&monitor);
    let error = monitor
        .refresh(&open(&other)?, || false)
        .expect_err("even a clean cached refresh must reject another checkout");
    assert!(
        error.is_validation(),
        "target mismatch is a validation error: {error:?}"
    );
    assert_eq!(
        cached_items(&monitor),
        before,
        "a mismatched refresh leaves cached status intact"
    );
    assert_eq!(
        project.layout().git_dir,
        open(&main)?.git_dir().canonicalize()?,
        "refresh cannot silently switch the notification coordinator"
    );
    monitor.invalidate();
    assert!(
        monitor.refresh(&open(&other)?, || false).is_err(),
        "a dirty foreign refresh also fails"
    );
    assert!(
        monitor.refresh_due(std::time::Instant::now()),
        "foreign requests cannot postpone a valid target's pending refresh"
    );
    Ok(())
}

#[test]
fn amending_a_detached_head_does_not_rescan_checkouts() -> TestResult {
    use std::time::{Duration, Instant};

    let fixture = gix_testtools::scripted_fixture_writable("make_notify_worktrees.sh")?;
    let root = fixture.path();
    let amended = root.join("linked-b");
    let tracked = amended.join("tracked/file");
    let head = open(&amended)?.git_dir().join("HEAD");
    let previous_head = std::fs::read(&head)?;
    let previous_contents = std::fs::read(&tracked)?;
    // Prepare the amend before watching to observe only the changes to `HEAD` and the tracked file.
    std::fs::write(&tracked, "amended\n")?;
    git(&amended, &["commit", "--amend", "-am", "amended"])?;
    let commit_id = open(&amended)?.head_id()?.detach();
    let amended_head = std::fs::read(&head)?;
    std::fs::write(&head, previous_head)?;
    std::fs::write(&tracked, previous_contents)?;

    let primary = || open(&root.join("linked-a"));
    let mut project = primary()?.monitor(gix::notify::Options {
        all_worktrees: true,
        metadata_debounce: Duration::ZERO,
        ..Default::default()
    })?;
    // FSEvents can deliver events from copying the fixture after registration.
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut quiet = Instant::now();
    while quiet.elapsed() < Duration::from_millis(350) {
        let out = project.service(Instant::now(), primary);
        assert!(out.errors.is_empty(), "startup succeeds: {:?}", out.errors);
        if !out.changes.is_empty() || !out.other_worktrees.is_empty() {
            quiet = Instant::now();
        }
        assert!(Instant::now() < deadline, "fixture notifications settle");
        std::thread::sleep(Duration::from_millis(10));
    }
    let mut checkouts = Vec::new();
    for name in ["linked-a", "main", "linked-b"] {
        let path = root.join(name);
        let mut handle = project.worktree_status(&open(&path)?, Default::default())?;
        refresh(&mut handle, &path)?;
        checkouts.push((path, handle));
    }

    std::fs::write(&tracked, "amended\n")?;
    std::fs::write(&head, amended_head)?;
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut observed = false;
    let mut file_observed = false;
    let mut references = false;
    loop {
        let outcome = project.service(Instant::now(), primary);
        references |= outcome.changes.references;
        assert!(
            outcome.errors.is_empty(),
            "servicing the amend succeeds: {:?}",
            outcome.errors
        );
        for (path, handle) in &mut checkouts {
            let update = refresh(handle, path)?;
            if *path != amended {
                assert_eq!(
                    update.coverage().unstaged().cloned(),
                    None,
                    "the checkout at {path:?} is unaffected"
                );
                continue;
            }
            assert_ne!(
                update.coverage().unstaged().cloned(),
                Some(Scope::All),
                "amending a file keeps its path scope"
            );
            file_observed |= matches!(update.coverage().unstaged(), Some(Scope::Paths(paths))
                if paths.iter().any(|change| change.path == "tracked/file"));
            if !observed && handle.snapshot().and_then(Snapshot::head_id) == Some(commit_id) {
                assert!(
                    update.coverage().staged(),
                    "the amended checkout compares its index to the new HEAD"
                );
                observed = true;
            }
        }
        if observed && references && file_observed {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the amended HEAD and file reach their status handle (HEAD: {observed}, refs: {references}, file: {file_observed})"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

#[test]
fn handles_track_linked_checkouts_independently_and_release_their_snapshots() -> TestResult {
    use std::time::{Duration, Instant};

    let fixture = gix_testtools::scripted_fixture_writable("make_notify_worktrees.sh")?;
    let main = open(&fixture.path().join("main"))?;
    let mut project = main.monitor(gix::notify::Options {
        all_worktrees: true,
        metadata_debounce: Duration::ZERO,
        ..Default::default()
    })?;
    let outcome = project.service(Instant::now(), || Ok(main.clone()));
    assert!(outcome.errors.is_empty(), "the worktree inventory was installed");
    let mut repos = outcome
        .other_worktrees
        .iter()
        .map(|change| project.open_worktree(&change.git_dir));
    let a = repos.next().expect("first linked checkout")?;
    let b = repos.next().expect("second linked checkout")?;
    let mut a_status = project.worktree_status(&a, Default::default())?;
    let mut b_status = project.worktree_status(&b, Default::default())?;
    let first = a_status.refresh(&a, || false)?;
    assert!(first.snapshot().is_clean(), "A starts clean");
    assert!(
        !first.snapshot().matches_repository(&b)?,
        "linked checkouts have independent snapshots"
    );
    assert!(b_status.refresh(&b, || false)?.snapshot().is_clean(), "B starts clean");
    drop(b_status);

    let tracked = a.workdir().expect("A has a checkout").join("tracked/file");
    std::fs::write(&tracked, "dirty\n")?;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let outcome = project.service(Instant::now(), || Ok(main.clone()));
        assert!(outcome.errors.is_empty(), "servicing the shared watches succeeds");
        if a_status.refresh_due(Instant::now()) {
            a_status.refresh(&a, || false)?;
            if a_status.snapshot().is_some_and(|items| !items.is_empty()) {
                break;
            }
        }
        assert!(Instant::now() < deadline, "A receives its checkout notification");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_matches_fresh_status(&a_status, a.workdir().expect("A has a checkout"))?;
    let mut b_status = project.worktree_status(&b, Default::default())?;
    assert!(b_status.snapshot().is_none(), "a new handle has no previous baseline");
    b_status.refresh(&b, || false)?;
    assert!(
        b_status.snapshot().is_some_and(Snapshot::is_clean),
        "A's changes do not dirty B"
    );

    std::fs::write(tracked, "tracked\n")?;
    let deadline = Instant::now() + Duration::from_secs(10);
    while a_status.snapshot().is_some_and(|items| !items.is_empty()) {
        project.service(Instant::now(), || Ok(main.clone()));
        a_status.refresh(&a, || false)?;
        assert!(
            Instant::now() < deadline,
            "the retained dirty checkout returns to clean"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    drop(a_status);
    assert_eq!(
        project.other_worktrees().count(),
        2,
        "dropping status preserves discovery"
    );
    assert!(
        b_status.snapshot().is_some_and(Snapshot::is_clean),
        "B retains its independent baseline"
    );
    let foreign = gix_testtools::scripted_fixture_read_only("make_status_monitor_index.sh")?;
    assert!(
        project.worktree_status(&open(&foreign)?, Default::default()).is_err(),
        "a foreign repository cannot subscribe to this project"
    );
    Ok(())
}

#[test]
fn dropping_a_clean_status_handle_keeps_submodule_head_changes_observable() -> TestResult {
    use gix::notify::CoverageStatus;
    use std::time::{Duration, Instant};

    let fixture = gix_testtools::scripted_fixture_writable("make_status_monitor_submodules.sh")?;
    let root = fixture.path().join("root");
    let child = root.join("outer");
    git(&child.join("inner"), &["restore", "file"])?;
    let repo = open(&root)?;
    let mut project = repo.monitor(Default::default())?;
    let mut status = project.worktree_status(&repo, Default::default())?;
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut quiet = Instant::now();
    loop {
        let out = project.service_with_status(Instant::now(), || open(&root), [&mut status]);
        assert!(out.errors.is_empty(), "registration succeeds: {:?}", out.errors);
        status.refresh(&repo, || false)?;
        if out.coverage != CoverageStatus::Healthy || !out.changes.is_empty() {
            quiet = Instant::now();
        }
        if quiet.elapsed() > Duration::from_millis(350) {
            break;
        }
        assert!(Instant::now() < deadline, "initial registrations settle");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        status.snapshot().expect("successful snapshot").is_empty(),
        "the superproject starts clean"
    );
    drop(status);
    git(
        &child,
        &["commit", "--allow-empty", "-qm", "advance only the submodule HEAD"],
    )?;
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        let out = project.service(Instant::now(), || open(&root));
        assert!(out.errors.is_empty(), "submodule service succeeds: {:?}", out.errors);
        if matches!(out.changes.worktree, Some(Scope::Paths(paths)) if paths.iter().any(|change| change.path == "outer"))
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the project reports the changed gitlink after its clean handle was dropped"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let mut status = project.worktree_status(&repo, Default::default())?;
    assert!(
        status.snapshot().is_none(),
        "reacquiring status starts without a cached baseline"
    );
    status.refresh(&repo, || false)?;
    assert_eq!(
        cached_items(&status)[0].location(),
        "outer",
        "the new handle reports the submodule HEAD advance at the superproject's gitlink"
    );
    Ok(())
}

#[test]
fn combined_service_reports_a_linked_checkouts_submodule_at_its_gitlink() -> TestResult {
    use gix::notify::{CoverageStatus, WorktreeChange};
    use std::time::{Duration, Instant};

    let fixture = gix_testtools::scripted_fixture_writable("make_status_monitor_submodules.sh")?;
    let root = fixture.path().join("root");
    git(&root, &["worktree", "add", "-q", "--detach", "../primary"])?;
    let primary = open(&fixture.path().join("primary"))?;
    let repo = open(&root)?;
    let mut project = primary.monitor(gix::notify::Options {
        all_worktrees: true,
        ..Default::default()
    })?;
    let mut handle = project.worktree_status(&repo, Default::default())?;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let outcome = project.service_with_status(Instant::now(), || Ok(primary.clone()), [&mut handle]);
        assert!(outcome.errors.is_empty(), "registration succeeds: {:?}", outcome.errors);
        handle.refresh(&repo, || false)?;
        if project.coverage_with_status([&handle]) == CoverageStatus::Healthy {
            break;
        }
        assert!(Instant::now() < deadline, "project and submodule coverage settles");
        std::thread::sleep(Duration::from_millis(10));
    }
    let git_dir = handle.layout().git_dir.clone();
    let mut status = Some(handle);
    for with_handle in [true, false] {
        if with_handle {
            std::fs::write(root.join("outer/inner/file"), "another deep edit\n")?;
        } else {
            drop(status.take());
            git(
                &root.join("outer/inner"),
                &["commit", "--allow-empty", "-qm", "nested HEAD"],
            )?;
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let outcome = project.service_with_status(Instant::now(), || Ok(primary.clone()), &mut status);
            assert!(outcome.errors.is_empty(), "servicing nested watches succeeds");
            assert!(outcome.changes.worktree.is_none(), "the primary checkout is untouched");
            if outcome.other_worktrees.iter().any(|other| {
                other.git_dir == git_dir && matches!(&other.kind, WorktreeChange::Changed(changes)
                    if matches!(&changes.worktree, Some(Scope::Paths(paths)) if paths.iter().any(|entry| entry.path == "outer")))
            }) {
                if let Some(handle) = &status {
                    assert!(handle.needs_refresh(), "servicing notifications leaves status demand-driven");
                }
                break;
            }
            assert!(
                Instant::now() < deadline,
                "the project reports the linked gitlink with or without its handle"
            );
            let timeout = project
                .next_timeout_with_status(Instant::now(), &status)
                .expect("active coverage");
            std::thread::sleep(timeout.min(Duration::from_millis(20)));
        }
    }
    Ok(())
}

#[test]
fn bare_project_coordinator_can_select_a_linked_checkout() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only("make_notify_worktrees.sh")?;
    let bare = open(&fixture.join("bare.git"))?;
    let target = open(&fixture.join("bare-a"))?;
    let pool = bare.status_thread_pool(Some(2), None)?;
    let mut project = bare.monitor(gix::notify::Options {
        all_worktrees: true,
        thread_pool: Some(pool),
        ..Default::default()
    })?;
    let outcome = project.service(std::time::Instant::now(), || Ok(bare.clone()));
    assert!(
        outcome.errors.is_empty(),
        "pooled discovery succeeds: {:?}",
        outcome.errors
    );
    assert!(
        project.other_worktrees().count() >= 2,
        "both linked checkout inventories were installed"
    );
    let mut monitor = project.worktree_status(&target, Default::default())?;
    assert!(
        monitor.refresh_due(std::time::Instant::now()),
        "a selected checkout schedules status even with a bare coordinator"
    );
    monitor.refresh(&target, || false)?;
    assert!(monitor.snapshot().is_some(), "the linked checkout obtains a baseline");
    assert!(project.layout().worktree.is_none(), "the stable project remains bare");
    Ok(())
}

#[test]
fn live_submodule_policy_updates_invalidate_the_same_target() -> TestResult {
    let root = gix_testtools::scripted_fixture_read_only("make_status_monitor_submodules.sh")?.join("root");
    let (_project, mut monitor) = monitor(&root)?;
    let initial = refresh(&mut monitor, &root)?;
    assert!(!initial.snapshot().is_clean(), "the nested checkout is dirty");
    monitor.set_options(Options {
        submodules: gix::status::Submodule::Given {
            ignore: gix::submodule::config::Ignore::All,
            check_dirty: true,
        },
        ..*monitor.options()
    });
    assert!(
        monitor.needs_refresh(),
        "changing submodule policy can invalidate cached changes without a filesystem event"
    );
    assert_eq!(
        cached_items(&monitor),
        snapshot_items(initial.snapshot()),
        "the previous snapshot is still available"
    );
    let update = refresh(&mut monitor, &root)?;
    assert!(
        !update.coverage().staged(),
        "ignoring submodule dirtiness does not change staged gitlinks"
    );
    assert_eq!(
        update.coverage().unstaged(),
        Some(&Scope::All),
        "the new policy applies to every submodule in the checkout"
    );
    assert!(
        update.snapshot().is_clean(),
        "the new policy ignores the dirty submodule"
    );
    Ok(())
}

#[test]
fn live_options_preserve_pending_work_and_only_reset_retries_for_status_changes() -> TestResult {
    let root = gix_testtools::scripted_fixture_read_only("make_status_monitor_index.sh")?;
    let (_project, mut monitor) = monitor(&root)?;
    refresh(&mut monitor, &root)?;
    let mut options = *monitor.options();
    assert_eq!(
        (options.submodules_per_service, options.max_submodule_errors),
        (8, 8),
        "each handle defaults to eight submodules and eight diagnostics per pass"
    );
    options.submodules_per_service = 2;
    options.max_submodule_errors = 1;
    monitor.set_options(options);
    assert_eq!(
        *monitor.options(),
        options,
        "the handle remembers submodule limits for future passes"
    );
    assert!(!monitor.needs_refresh(), "resource limits do not affect the snapshot");

    monitor.invalidate_changes(&Changes::worktree_paths(["tracked"]));
    assert!(
        monitor.refresh(&open(&root)?, || true).is_err(),
        "interrupting the path refresh puts the handle in backoff before options change"
    );
    let retry_at = monitor.refresh_failure().expect("interrupted refresh").retry_at;
    monitor.set_options(options);
    options.submodules_per_service = 1;
    options.max_submodule_errors = 0;
    monitor.set_options(options);
    assert_eq!(
        monitor.refresh_failure().map(|failure| failure.retry_at),
        Some(retry_at),
        "equal options and resource limit changes preserve the retry deadline"
    );

    options.tree_index_track_renames = gix::status::tree_index::TrackRenames::Disabled;
    monitor.set_options(options);
    assert!(
        monitor.refresh_failure().is_none(),
        "the previous failure belongs to the old status policy"
    );
    assert!(
        monitor.refresh_due(std::time::Instant::now()),
        "the new policy must take effect without waiting for the old retry deadline"
    );
    let update = refresh(&mut monitor, &root)?;
    assert!(
        update.coverage().staged(),
        "disabling rename detection invalidates staged status in addition to the pending worktree path"
    );
    assert_eq!(
        update.coverage().unstaged().cloned(),
        scope("tracked"),
        "pending work survives the policy change"
    );
    monitor.set_options(options);
    assert!(!monitor.needs_refresh(), "identical options are a no-op");
    Ok(())
}

#[test]
fn the_same_checkout_has_independent_baselines_in_different_namespaces() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only("make_status_monitor_namespaced_worktrees.sh")?;
    let mut coordinator = gix::open_opts(
        fixture.join("linked-b"),
        gix::open::Options::isolated().configure_related_repository(|_, options| {
            Ok(std::ops::ControlFlow::Continue(
                options.config_overrides(["test.worktreeOpen=related"]),
            ))
        }),
    )?;
    coordinator.set_namespace("status")?;
    let ordinary = open(&fixture.join("main"))?;
    let mut namespaced = ordinary.clone();
    namespaced.set_namespace("status")?;
    let mut project = coordinator.monitor(gix::notify::Options {
        all_worktrees: true,
        ..Default::default()
    })?;
    let outcome = project.service(std::time::Instant::now(), || Ok(coordinator.clone()));
    assert!(
        outcome.errors.is_empty(),
        "the namespaced project discovers its checkouts"
    );
    assert_eq!(
        outcome.other_worktrees.len(),
        2,
        "both additional checkouts were discovered"
    );
    for change in outcome.other_worktrees {
        let reopened = project.open_worktree(&change.git_dir)?;
        assert_eq!(
            reopened.namespace(),
            coordinator.namespace(),
            "reopening inherits the project's reference namespace"
        );
        assert_eq!(
            reopened
                .workdir()
                .expect("the reported checkout has a worktree")
                .canonicalize()?,
            change.worktree,
            "both main and linked checkouts resolve"
        );
        assert_eq!(
            reopened.config_snapshot().string("test.worktreeOpen"),
            Some("related".into()),
            "related repository opening policy is applied"
        );
    }
    let mut monitor = project.worktree_status(&ordinary, Default::default())?;
    let ordinary_refresh = monitor.refresh(&ordinary, || false)?;
    assert!(
        !ordinary_refresh.snapshot().matches_repository(&namespaced)?,
        "the namespace belongs to the snapshot"
    );
    assert!(
        monitor.snapshot().expect("ordinary status exists").is_empty(),
        "the ordinary checkout is clean"
    );
    assert!(
        monitor.refresh(&namespaced, || false).is_err(),
        "each handle validates its own namespace"
    );
    let mut namespaced_status = project.worktree_status(&namespaced, Default::default())?;
    assert!(
        namespaced_status.snapshot().is_none(),
        "a new namespace handle starts without a baseline"
    );
    namespaced_status.refresh(&namespaced, || false)?;
    assert_eq!(
        namespaced_status.snapshot().and_then(Snapshot::head_id),
        Some(namespaced.head_id()?.detach()),
        "the selected namespace owns the committed HEAD baseline"
    );
    assert_ne!(
        namespaced_status.snapshot().and_then(Snapshot::head_id),
        Some(ordinary.head_id()?.detach()),
        "the namespace has a distinct HEAD"
    );
    assert!(
        cached_items(&namespaced_status)
            .iter()
            .any(|item| matches!(item, Item::TreeIndex(_))),
        "the namespaced tree comparison detects the differing tracked file"
    );
    assert_eq!(
        project.layout().git_dir,
        coordinator.git_dir().canonicalize()?,
        "namespace selection does not reroot project metadata"
    );
    let ordinary_refresh = monitor.refresh(&ordinary, || false)?;
    assert!(
        !ordinary_refresh.snapshot().matches_repository(&namespaced)?,
        "the namespace belongs to the snapshot"
    );
    assert!(
        monitor.snapshot().expect("ordinary status is cached").is_empty(),
        "reading the namespaced status left the ordinary snapshot intact"
    );
    Ok(())
}

fn rewrite_monitor(
    root: &Path,
    rewrites: gix::diff::Rewrites,
) -> TestResult<(gix::notify::RepositoryMonitor, WorktreeStatusHandle)> {
    let repo = open(root)?;
    let project = repo.monitor(Default::default())?;
    let status = project.worktree_status(
        &repo,
        gix::status::monitor::Options {
            untracked_files: gix::status::UntrackedFiles::Files,
            tree_index_track_renames: gix::status::tree_index::TrackRenames::Given(Default::default()),
            worktree_rewrites: Some(rewrites),
            ..Default::default()
        },
    )?;
    Ok((project, status))
}

fn assert_rewrite_status_matches_full(monitor: &WorktreeStatusHandle, root: &Path) -> TestResult {
    let options = monitor.options();
    let mut fresh = open(root)?
        .status(gix::progress::Discard, None)?
        .untracked_files(options.untracked_files)
        .tree_index_track_renames(options.tree_index_track_renames)
        .index_worktree_submodules(options.submodules)
        .index_worktree_rewrites(options.worktree_rewrites)
        .index_worktree_options_mut(|status| {
            status.sorting = Some(gix::status::plumbing::index_as_worktree_with_renames::Sorting::ByPathCaseSensitive);
        })
        .into_vec(None)?;
    let mut cached = cached_items(monitor);
    let rank = |item: &Item| match item {
        Item::TreeIndex(_) => 0,
        Item::IndexWorktree(_) => 1,
    };
    let order = |a: &Item, b: &Item| {
        rank(a)
            .cmp(&rank(b))
            .then_with(|| a.location().cmp(b.location()))
            .then_with(|| a.source_location().cmp(&b.source_location()))
    };
    fresh.sort_by(order);
    cached.sort_by(order);
    assert_eq!(
        cached, fresh,
        "cached rename detection equals a full scan with identical settings"
    );
    Ok(())
}

fn refresh_rewrite_path(monitor: &mut WorktreeStatusHandle, root: &Path, path: &str) -> TestResult<Refresh> {
    monitor.invalidate_changes(&Changes {
        worktree: scope(path),
        ..Default::default()
    });
    let update = refresh(monitor, root)?;
    assert!(
        matches!(update.coverage().unstaged(), Some(Scope::Paths(_)))
            && update.coverage().covers_worktree_path(path.into()),
        "rename recomputation covers the invalidated path and retained candidates for {path}"
    );
    assert_rewrite_status_matches_full(monitor, root)?;
    Ok(update)
}

#[test]
fn worktree_rewrites_keep_new_file_creation_and_removal_path_scoped() -> TestResult {
    let fixture = fixture()?;
    let root = fixture.path();
    let (_project, mut monitor) = rewrite_monitor(root, Default::default())?;
    refresh(&mut monitor, root)?;
    assert_rewrite_status_matches_full(&monitor, root)?;

    std::fs::write(root.join("hi"), "hello\n")?;
    let created = refresh_rewrite_path(&mut monitor, root, "hi")?;
    assert_eq!(
        created.coverage().unstaged().cloned(),
        scope("hi"),
        "creating a lone candidate scans no unrelated paths"
    );
    assert!(
        !created.coverage().staged(),
        "creating an untracked path does not recompute staged status"
    );
    std::fs::remove_file(root.join("hi"))?;
    let removed = refresh_rewrite_path(&mut monitor, root, "hi")?;
    assert_eq!(
        removed.coverage().unstaged().cloned(),
        scope("hi"),
        "removing the only candidate also scans no unrelated paths"
    );
    assert!(
        !removed.coverage().staged(),
        "removing the untracked path also retains staged status"
    );
    assert!(
        monitor.snapshot().expect("the clean snapshot exists").is_empty(),
        "removal restores clean status"
    );
    Ok(())
}

fn prepare_rewrite_source(root: &Path) -> TestResult<String> {
    std::fs::create_dir(root.join("from"))?;
    std::fs::create_dir(root.join("to"))?;
    git(root, &["mv", "a", "from/source"])?;
    let contents = "line 0: content shared by rename candidates
line 1: content shared by rename candidates
line 2: content shared by rename candidates
line 3: content shared by rename candidates
line 4: content shared by rename candidates
line 5: content shared by rename candidates
line 6: content shared by rename candidates
line 7: content shared by rename candidates
line 8: content shared by rename candidates
line 9: content shared by rename candidates
line 10: content shared by rename candidates
line 11: content shared by rename candidates
";
    std::fs::write(root.join("from/source"), contents)?;
    git(root, &["add", "from/source"])?;
    git(root, &["commit", "-qm", "add cross-directory rename source"])?;
    Ok(contents.to_owned())
}

fn has_worktree_rewrite(monitor: &WorktreeStatusHandle, source: &str, destination: &str, copied: bool) -> bool {
    cached_items(monitor).iter().any(|item| {
        matches!(item, Item::IndexWorktree(WorktreeItem::Rewrite { copy, .. }) if *copy == copied)
            && item.source_location() == Some(gix::bstr::BStr::new(source))
            && item.location() == gix::bstr::BStr::new(destination)
    })
}

fn refresh_rewrite_index(monitor: &mut WorktreeStatusHandle, root: &Path) -> TestResult<Refresh> {
    invalidate_index(monitor);
    let update = refresh(monitor, root)?;
    assert!(
        matches!(update.coverage().unstaged(), Some(Scope::Paths(_))),
        "index changes with rename tracking retain path-scoped worktree checking: {update:?}"
    );
    assert_rewrite_status_matches_full(monitor, root)?;
    Ok(update)
}

#[test]
fn worktree_rewrites_recompute_cross_directory_pairs_from_retained_entries() -> TestResult {
    let fixture = fixture()?;
    let root = fixture.path();
    let contents = prepare_rewrite_source(root)?;
    let (_project, mut monitor) = rewrite_monitor(root, Default::default())?;
    refresh(&mut monitor, root)?;

    // The deletion arrives before the destination's event, in a different directory.
    std::fs::remove_file(root.join("from/source"))?;
    refresh_rewrite_path(&mut monitor, root, "from/source")?;
    std::fs::write(root.join("to/renamed"), &contents)?;
    refresh_rewrite_path(&mut monitor, root, "to/renamed")?;
    assert!(
        has_worktree_rewrite(&monitor, "from/source", "to/renamed", false),
        "the cached source deletion pairs with the newly discovered destination"
    );

    let modified = contents.replacen("line 0:", "changed line 0:", 1);
    std::fs::write(root.join("to/renamed"), &modified)?;
    let edited = refresh_rewrite_path(&mut monitor, root, "to/renamed")?;
    assert!(
        edited
            .changes()
            .any(|change| change.locations().eq(["to/renamed", "from/source"])),
        "a change in similarity reports the shared source only once"
    );
    assert!(
        has_worktree_rewrite(&monitor, "from/source", "to/renamed", false),
        "a destination modification recomputes similarity against the retained source"
    );
    std::fs::write(root.join("to/renamed"), "unrelated contents\n")?;
    refresh_rewrite_path(&mut monitor, root, "to/renamed")?;
    assert!(
        !has_worktree_rewrite(&monitor, "from/source", "to/renamed", false),
        "an unrelated replacement dissolves the old rename pair"
    );

    std::fs::write(root.join("to/renamed"), &contents)?;
    refresh_rewrite_path(&mut monitor, root, "to/renamed")?;
    std::fs::remove_file(root.join("to/renamed"))?;
    refresh_rewrite_path(&mut monitor, root, "to/renamed")?;
    assert!(
        !has_worktree_rewrite(&monitor, "from/source", "to/renamed", false),
        "removing the destination restores the retained deletion"
    );
    std::fs::write(root.join("to/renamed"), &contents)?;
    refresh_rewrite_path(&mut monitor, root, "to/renamed")?;

    std::fs::write(root.join("from/source"), &contents)?;
    refresh_rewrite_path(&mut monitor, root, "from/source")?;
    assert!(
        !has_worktree_rewrite(&monitor, "from/source", "to/renamed", false),
        "recreating the source leaves an ordinary untracked destination"
    );
    std::fs::remove_file(root.join("from/source"))?;
    refresh_rewrite_path(&mut monitor, root, "from/source")?;
    assert!(
        has_worktree_rewrite(&monitor, "from/source", "to/renamed", false),
        "the retained destination pairs again when the source disappears"
    );

    // Global candidate ordering must match a fresh scan even when only the competitor changes.
    std::fs::write(root.join("to/aaa-candidate"), &contents)?;
    refresh_rewrite_path(&mut monitor, root, "to/aaa-candidate")?;
    std::fs::remove_file(root.join("to/aaa-candidate"))?;
    refresh_rewrite_path(&mut monitor, root, "to/aaa-candidate")?;
    assert!(
        has_worktree_rewrite(&monitor, "from/source", "to/renamed", false),
        "removing an alternative candidate restores the surviving rename"
    );
    Ok(())
}

#[test]
fn worktree_rewrites_follow_source_and_destination_index_transitions() -> TestResult {
    let fixture = fixture()?;
    let root = fixture.path();
    let contents = prepare_rewrite_source(root)?;
    std::fs::rename(root.join("from/source"), root.join("to/renamed"))?;
    let (_project, mut monitor) = rewrite_monitor(root, Default::default())?;
    refresh(&mut monitor, root)?;
    assert_rewrite_status_matches_full(&monitor, root)?;
    assert!(
        has_worktree_rewrite(&monitor, "from/source", "to/renamed", false),
        "the initial pair exists"
    );

    git(root, &["add", "to/renamed"])?;
    refresh_rewrite_index(&mut monitor, root)?;
    assert!(
        !has_worktree_rewrite(&monitor, "from/source", "to/renamed", false),
        "a staged destination is no longer an untracked rename candidate"
    );
    git(root, &["add", "--all"])?;
    let staged = refresh_rewrite_index(&mut monitor, root)?;
    assert!(
        staged.coverage().staged(),
        "staging the source removal updates the comparison with HEAD"
    );
    assert!(
        cached_items(&monitor).iter().any(|item| matches!(
            item,
            Item::TreeIndex(gix::diff::index::Change::Rewrite { source_location, location, .. })
                if source_location.as_ref() == "from/source" && location.as_ref() == "to/renamed"
        )),
        "the pair moved from worktree status to staged status"
    );

    std::fs::write(root.join("to/renamed"), format!("{contents}extra line\n"))?;
    refresh_rewrite_path(&mut monitor, root, "to/renamed")?;
    std::fs::write(root.join("from/source"), &contents)?;
    refresh_rewrite_path(&mut monitor, root, "from/source")?;
    git(root, &["reset", "--mixed", "HEAD"])?;
    refresh_rewrite_index(&mut monitor, root)?;
    std::fs::remove_file(root.join("from/source"))?;
    refresh_rewrite_path(&mut monitor, root, "from/source")?;
    assert!(
        has_worktree_rewrite(&monitor, "from/source", "to/renamed", false),
        "reset index entries and retained destination contents form the worktree rename again"
    );
    Ok(())
}

#[test]
fn worktree_rewrites_recompute_copies_from_retained_modified_sources() -> TestResult {
    let fixture = fixture()?;
    let root = fixture.path();
    let contents = prepare_rewrite_source(root)?;
    let (_project, mut monitor) = rewrite_monitor(
        root,
        gix::diff::Rewrites {
            copies: Some(gix::diff::rewrites::Copies::default()),
            ..Default::default()
        },
    )?;
    refresh(&mut monitor, root)?;
    std::fs::write(root.join("from/source"), format!("{contents}modified source\n"))?;
    refresh_rewrite_path(&mut monitor, root, "from/source")?;
    std::fs::write(root.join("to/copied"), &contents)?;
    let copied = refresh_rewrite_path(&mut monitor, root, "to/copied")?;
    assert!(
        copied.coverage().covers_worktree_path("from/source".into()),
        "copy detection reconsiders the retained modified source"
    );
    assert!(
        copied
            .changes()
            .any(|change| change.locations().eq(["to/copied", "from/source"])),
        "the copy change identifies both paths"
    );
    assert!(
        has_worktree_rewrite(&monitor, "from/source", "to/copied", true),
        "a newly added destination uses the retained modified source's index contents"
    );
    std::fs::write(root.join("to/another-copy"), &contents)?;
    refresh_rewrite_path(&mut monitor, root, "to/another-copy")?;
    std::fs::remove_file(root.join("to/copied"))?;
    refresh_rewrite_path(&mut monitor, root, "to/copied")?;
    std::fs::write(root.join("from/source"), &contents)?;
    refresh_rewrite_path(&mut monitor, root, "from/source")?;
    assert!(
        has_worktree_rewrite(&monitor, "from/source", "to/another-copy", true),
        "restored contents still participate while their indexed stat information needs updating"
    );
    refresh_clean_rewrite_source_stat(root)?;
    refresh_rewrite_index(&mut monitor, root)?;
    assert!(
        !has_worktree_rewrite(&monitor, "from/source", "to/another-copy", true),
        "refreshing the clean source's index stat removes it from the configured copy candidates"
    );
    Ok(())
}

#[test]
fn worktree_rewrites_preserve_retained_candidates_after_cancelled_and_failed_refreshes() -> TestResult {
    let fixture = fixture()?;
    let root = fixture.path();
    let contents = prepare_rewrite_source(root)?;
    std::fs::rename(root.join("from/source"), root.join("to/renamed"))?;
    let (_project, mut monitor) = rewrite_monitor(root, Default::default())?;
    refresh(&mut monitor, root)?;
    let previous = cached_items(&monitor);

    std::fs::write(root.join("to/renamed"), format!("{contents}destination changed\n"))?;
    monitor.invalidate_changes(&Changes {
        worktree: scope("to/renamed"),
        ..Default::default()
    });
    assert!(
        monitor.refresh(&open(root)?, || true).is_err(),
        "cancellation cannot publish partially recomputed rename state"
    );
    assert_eq!(
        cached_items(&monitor),
        previous,
        "cancellation preserves the public cache"
    );
    refresh_rewrite_path(&mut monitor, root, "to/renamed")?;
    assert!(
        has_worktree_rewrite(&monitor, "from/source", "to/renamed", false),
        "retry retains the source candidate outside the cancelled scope"
    );

    let previous = cached_items(&monitor);
    let index_path = open(root)?.index_path().to_owned();
    let index = std::fs::read(&index_path)?;
    std::fs::write(root.join("to/renamed"), &contents)?;
    std::fs::write(&index_path, "broken index")?;
    monitor.invalidate_changes(&Changes {
        worktree: scope("to/renamed"),
        ..Default::default()
    });
    assert!(
        monitor.refresh(&open(root)?, || false).is_err(),
        "an index read failure cannot replace either cache"
    );
    assert_eq!(cached_items(&monitor), previous, "failure preserves the public cache");
    std::fs::write(&index_path, index)?;
    refresh_rewrite_path(&mut monitor, root, "to/renamed")?;
    assert!(
        has_worktree_rewrite(&monitor, "from/source", "to/renamed", false),
        "retry still uses the retained source outside the failed scope"
    );
    Ok(())
}

#[test]
fn worktree_rewrites_keep_stat_only_copy_sources_in_the_raw_cache() -> TestResult {
    let fixture = fixture()?;
    let root = fixture.path();
    let contents = prepare_rewrite_source(root)?;
    let blob_id = open(root)?
        .index()?
        .entry_by_path(gix::bstr::BStr::new("from/source"))
        .expect("the source is indexed")
        .id
        .to_string();
    // Cache-info preserves content identity but clears recorded stat information. The
    // working file therefore needs a stat update while remaining clean to the user.
    git(
        root,
        &["update-index", "--cacheinfo", "100644", &blob_id, "from/source"],
    )?;
    std::fs::write(root.join("to/copied"), &contents)?;
    let (_project, mut monitor) = rewrite_monitor(root, Default::default())?;
    refresh(&mut monitor, root)?;
    assert!(
        !has_worktree_rewrite(&monitor, "from/source", "to/copied", true),
        "identical contents alone do not produce a copy when only rename detection is enabled"
    );
    monitor.set_options(Options {
        worktree_rewrites: Some(gix::diff::Rewrites {
            copies: Some(gix::diff::rewrites::Copies::default()),
            ..Default::default()
        }),
        ..*monitor.options()
    });
    let update = refresh(&mut monitor, root)?;
    assert!(
        !update.coverage().staged(),
        "enabling worktree copy detection leaves staged rewrite detection unchanged"
    );
    assert_eq!(
        update.coverage().unstaged(),
        Some(&Scope::All),
        "copy detection needs a full scan to recover stat-only sources omitted by rename detection"
    );
    assert_rewrite_status_matches_full(&monitor, root)?;
    assert!(
        has_worktree_rewrite(&monitor, "from/source", "to/copied", true),
        "enabling copy detection recovers the previously discarded stat-only source"
    );

    std::fs::remove_file(root.join("to/copied"))?;
    refresh_rewrite_path(&mut monitor, root, "to/copied")?;
    std::fs::write(root.join("to/another-copy"), &contents)?;
    refresh_rewrite_path(&mut monitor, root, "to/another-copy")?;
    assert!(
        has_worktree_rewrite(&monitor, "from/source", "to/another-copy", true),
        "the off-scope stat-only source remains available for the next candidate"
    );
    refresh_clean_rewrite_source_stat(root)?;
    refresh_rewrite_index(&mut monitor, root)?;
    assert!(
        !has_worktree_rewrite(&monitor, "from/source", "to/another-copy", true),
        "index stat refresh drops the hidden source and recomputes the surviving destination"
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn worktree_rewrites_publish_and_recover_from_retained_candidate_projection_errors() -> TestResult {
    let fixture = fixture()?;
    let root = fixture.path();
    std::os::unix::fs::symlink("tracked", root.join("source-link"))?;
    git(root, &["add", "source-link"])?;
    git(root, &["commit", "-qm", "add symbolic link rename source"])?;
    std::fs::remove_file(root.join("source-link"))?;
    std::os::unix::fs::symlink("tracked", root.join("destination-link"))?;
    let (_project, mut monitor) = rewrite_monitor(root, Default::default())?;
    refresh(&mut monitor, root)?;
    assert_rewrite_status_matches_full(&monitor, root)?;
    assert!(
        has_worktree_rewrite(&monitor, "source-link", "destination-link", false),
        "the baseline retains a symbolic-link rename candidate"
    );

    // The destination's own event is late: collecting hi succeeds, but rehashing the
    // retained symbolic-link candidate fails after its file kind changed on disk.
    std::fs::remove_file(root.join("destination-link"))?;
    std::fs::write(root.join("destination-link"), "now a regular file\n")?;
    std::fs::write(root.join("hi"), "new candidate\n")?;
    monitor.invalidate_changes(&Changes {
        worktree: scope("hi"),
        ..Default::default()
    });
    let update = refresh(&mut monitor, root)?;
    assert!(
        update.coverage().covers_worktree_path("destination-link".into()),
        "a failed candidate read still invalidates cached contents"
    );
    assert!(
        update
            .changes()
            .any(|change| change.current().is_none() && change.locations().eq(["destination-link", "source-link"])),
        "the removed rewrite identifies both paths even when the destination is unreadable"
    );
    let snapshot = update.snapshot();
    assert!(
        snapshot
            .entry_errors()
            .any(|err| err.path == root.join("destination-link")),
        "rehashing the stale link reports its path without failing the refresh"
    );
    assert!(
        snapshot
            .iter()
            .any(|row| matches!(row, Ok(item) if item.location() == "hi")),
        "the scoped change is published alongside the projection error"
    );
    let recovered = refresh_rewrite_path(&mut monitor, root, "destination-link")?;
    assert!(
        recovered.snapshot().is_complete(),
        "rechecking the destination clears its diagnostic"
    );
    assert!(
        cached_items(&monitor).iter().any(|item| item.location() == "hi"),
        "rechecking the destination retains the off-scope addition"
    );
    Ok(())
}

fn refresh_clean_rewrite_source_stat(root: &Path) -> TestResult {
    // An old mtime prevents a refreshed index entry from remaining racy-clean and
    // therefore still qualifying as a NeedsUpdate copy source.
    std::fs::File::options()
        .write(true)
        .open(root.join("from/source"))?
        .set_times(
            std::fs::FileTimes::new()
                .set_modified(std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_hours(262_968)),
        )?;
    git(root, &["update-index", "--refresh"])
}
