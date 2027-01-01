use std::time::{Duration, Instant};

use gix::notify::{
    Changes, CoverageStatus, DependencyKind, InvalidationId, InvalidationPath, Layout, Options, Outcome,
    RepositoryMonitor, Scope, WorktreeChange, WorktreeCoverage,
};
use gix_error::TestResult;

#[cfg(feature = "async-notify")]
mod processing;
mod recovery;
mod subscriptions;

fn wait_for_external_files(
    monitor: &mut RepositoryMonitor,
    mut open: impl FnMut() -> gix::Result<gix::Repository>,
    description: &str,
    done: impl Fn(&Changes) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut changes = Changes::default();
    loop {
        let outcome = monitor.service(Instant::now(), &mut open);
        assert!(outcome.errors.is_empty(), "{description}: {:?}", outcome.errors);
        changes.merge(outcome.changes);
        // Finish verification before the next edit so reopening during startup cannot mask a missed event.
        if outcome.coverage == CoverageStatus::Healthy && done(&changes) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {description}: {changes:?}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn observes_external_configuration_replacements_and_new_includes() -> TestResult {
    let fixture = crate::basic_repo()?;
    let external = gix_testtools::tempfile::tempdir()?;
    let directory = external.path().canonicalize()?;
    let config = directory.join("gitconfig");
    let include = directory.join("included");
    let replacement = directory.join("replacement");
    std::fs::write(
        &config,
        "[monitor]
        value = before
        ",
    )?;
    let open = || {
        let mut options = crate::restricted().system_config_path(&config);
        options.permissions.config.system = true;
        options.permissions.config.includes = true;
        gix::open_opts(fixture.git_dir(), options)
    };
    let mut monitor = open()?.monitor(Options {
        worktree_coverage: None,
        metadata_debounce: Duration::ZERO,
        ..Default::default()
    })?;
    wait_for_external_files(&mut monitor, open, "initial configuration coverage", |_| true);
    assert!(
        has_dependency(monitor.layout(), &config, DependencyKind::Configuration),
        "metadata coverage includes external config"
    );

    for (path, contents) in [
        (
            &config,
            "[include]
            path = included
            ",
        ),
        (
            &include,
            "[monitor]
            value = after
            ",
        ),
    ] {
        std::fs::write(&replacement, contents)?;
        std::fs::rename(&replacement, path)?;
        wait_for_external_files(&mut monitor, open, &path.display().to_string(), |changes| {
            changes.configuration
        });
        assert!(
            has_dependency(monitor.layout(), &include, DependencyKind::Configuration),
            "a newly referenced include is watched before it exists"
        );
    }
    let value = open()?
        .config_snapshot()
        .string("monitor.value")
        .expect("reopening loads the new include");
    assert_eq!(
        value, "after",
        "reopening after the notification reads the included value"
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn external_configuration_and_excludes_follow_retargeted_parent_directories() -> TestResult {
    use std::{fs, os::unix::fs::symlink};

    use gix::notify::plumbing;

    let fixture = crate::basic_repo()?;
    let external = gix_testtools::tempfile::tempdir()?;
    let root = external.path().canonicalize()?;
    let config = root.join("config-dir");
    let excludes = root.join("excludes-dir");
    for (name, pattern) in [("old", "generated\n"), ("new", "other\n")] {
        let directory = root.join(name);
        fs::create_dir(&directory)?;
        fs::write(directory.join("config"), format!("[monitor] value = {name}\n"))?;
        fs::write(directory.join("ignore"), pattern)?;
    }
    symlink("old", &config)?;
    symlink("old", &excludes)?;
    let open = || {
        let mut options = crate::restricted()
            .system_config_path(config.join("config"))
            .config_overrides([format!("core.excludesFile={}", excludes.join("ignore").display())]);
        options.permissions.config.system = true;
        gix::open_opts(fixture.git_dir(), options)
    };
    let mut monitor = open()?.monitor(Options {
        watch_pool: Some(plumbing::WatchPool::new(plumbing::Options {
            root_check_interval: Some(Duration::from_millis(50)),
            ..Default::default()
        })?),
        metadata_debounce: Duration::ZERO,
        ..Default::default()
    })?;
    let git_dir = monitor.layout().git_dir.clone();
    wait_for_external_files(&mut monitor, open, "initial coverage", |_| true);
    assert_eq!(
        monitor.is_excluded(&git_dir, "generated".into(), false)?,
        Some(true),
        "the original directory supplies the exclude rules"
    );

    // Switch separately so refreshing one dependency cannot mask a missed event on the other.
    symlink("new", root.join("next"))?;
    fs::rename(root.join("next"), &config)?;
    wait_for_external_files(&mut monitor, open, "retargeted config directory", |changes| {
        changes.configuration
    });
    fs::write(root.join("new/config"), "[monitor] value = edited\n")?;
    wait_for_external_files(&mut monitor, open, "new config target edit", |changes| {
        changes.configuration
    });

    symlink("new", root.join("next"))?;
    fs::rename(root.join("next"), &excludes)?;
    wait_for_external_files(&mut monitor, open, "retargeted excludes directory", |changes| {
        changes.ignores
    });
    assert_eq!(
        monitor.is_excluded(&git_dir, "generated".into(), false)?,
        Some(false),
        "retargeting refreshes cached exclude rules"
    );
    fs::write(root.join("new/ignore"), "generated\n")?;
    wait_for_external_files(&mut monitor, open, "new exclude target edit", |changes| changes.ignores);
    assert_eq!(
        monitor.is_excluded(&git_dir, "generated".into(), false)?,
        Some(true),
        "edits to the new target refresh cached exclude rules"
    );
    Ok(())
}

#[test]
fn application_writes_classify_rules_and_coalesce_literal_paths() {
    let mut changes = Changes::index();
    changes.merge(Changes::worktree_paths([
        "a/*",
        "a/.GitIgnore",
        "a/*",
        "b/.gitattributes",
    ]));
    assert!(changes.index && changes.ignores && changes.attributes);
    assert!(matches!(changes.worktree, Some(Scope::Paths(ref paths))
        if paths.len() == 3 && paths[0].path == "a/*" && paths[0].kind == gix::notify::plumbing::EventKind::Any));
    assert!(Changes::worktree_paths(std::iter::empty::<&str>()).is_empty());
    assert_eq!(Changes::worktree_paths([""]), Changes::all_worktree());
    let modules = Changes::worktree_paths([".gitmodules"]);
    assert!(modules.attributes && modules.worktree == Some(Scope::All));
}

#[test]
fn standalone_changes_use_the_default_scope_limits() {
    let options = Options::default();
    assert_eq!(
        (options.max_scopes, options.max_scope_bytes),
        (4096, 4 * 1024 * 1024),
        "the default budgets retain 4096 distinct paths or 4 MiB of path bytes"
    );
    let mut changes = Changes::worktree_paths([vec![b'x'; options.max_scope_bytes]]);
    assert!(
        matches!(changes.worktree, Some(Scope::Paths(_))),
        "the exact byte limit fits"
    );
    changes.merge(Changes::worktree_paths(["y"]));
    assert_eq!(
        changes.worktree,
        Some(Scope::All),
        "one extra byte widens the merged scope"
    );
}

#[test]
fn merging_paths_cannot_narrow_an_unscoped_rule_change() {
    let local = Changes::worktree_paths(["src/file"]);
    for attributes in [false, true] {
        let global = Changes {
            attributes,
            ignores: !attributes,
            ..Default::default()
        };
        for (mut first, second) in [(local.clone(), global.clone()), (global, local.clone())] {
            first.merge(second);
            assert_eq!(first.worktree, Some(Scope::All), "global rules still affect siblings");
        }
    }
}

#[test]
fn overflowing_scheduling_durations_are_rejected() -> TestResult {
    let repo = crate::basic_repo()?;
    for (name, options) in [
        (
            "poll interval",
            Options {
                poll_interval: Duration::MAX,
                ..Options::default()
            },
        ),
        (
            "metadata debounce",
            Options {
                metadata_debounce: Duration::MAX,
                ..Options::default()
            },
        ),
        (
            "maximum latency",
            Options {
                max_latency: Duration::MAX,
                ..Options::default()
            },
        ),
        (
            "worktree batch interval",
            Options {
                worktree_batch_interval: Duration::MAX,
                ..Options::default()
            },
        ),
        (
            "retry interval",
            Options {
                retry_interval: Duration::MAX,
                ..Options::default()
            },
        ),
    ] {
        let error = repo
            .monitor(options)
            .err()
            .expect("overflowing scheduling durations must fail construction");
        assert!(
            error.to_string().contains(name),
            "validation identifies the invalid option: {error}"
        );
    }
    repo.monitor(Options {
        metadata_debounce: Duration::ZERO,
        max_latency: Duration::ZERO,
        ..Options::default()
    })?;
    Ok(())
}

fn worktree_only(coverage: WorktreeCoverage) -> Options {
    Options {
        metadata: false,
        worktree_coverage: Some(coverage),
        metadata_debounce: Duration::ZERO,
        ..Options::default()
    }
}

#[cfg(feature = "async-notify")]
#[tokio::test(flavor = "current_thread")]
async fn async_service_readiness_and_shutdown_keep_the_shared_repository_behavior() -> TestResult {
    let (repo, _fixture) = crate::basic_rw_repo()?;
    let root = repo.workdir().expect("the fixture has a worktree").to_owned();
    let git_dir = repo.git_dir().to_owned();
    let service = |monitor: &mut RepositoryMonitor, git_dir: &mut std::path::PathBuf| {
        monitor.service(Instant::now(), || gix::open_opts(&*git_dir, crate::restricted()))
    };
    let (owner, baseline) = repo
        .monitor(worktree_only(WorktreeCoverage::All))?
        .into_async(git_dir)
        .with_blocking(service)
        .await?;
    assert!(
        baseline.errors.is_empty(),
        "async inventory and native registration succeed: {:?}",
        baseline.errors
    );
    assert_worktree_only(&baseline.changes);
    let (owner, baseline) = owner
        .with_blocking(move |monitor, git_dir| {
            monitor.rescan();
            service(monitor, git_dir)
        })
        .await?;
    assert!(
        baseline.errors.is_empty(),
        "blocking service preserves async readiness after rebuilding coverage"
    );
    let (mut owner, verified) = owner.with_blocking(service).await?;
    assert!(
        verified.errors.is_empty(),
        "rebuilt coverage completes its startup verification"
    );
    std::fs::write(root.join("async-change"), b"data")?;
    let owner = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            owner.monitor().ready_async().await;
            let (next, outcome) = owner.with_blocking(service).await?;
            owner = next;
            assert!(
                outcome.errors.is_empty(),
                "async service preserves monitor diagnostics: {:?}",
                outcome.errors
            );
            assert_worktree_only(&outcome.changes);
            if outcome.changes.worktree.as_ref().is_some_and(|scope| match scope {
                Scope::All => true,
                Scope::Paths(paths) => paths.iter().any(|path| path.path == b"async-change".as_slice()),
            }) {
                break;
            }
        }
        Ok::<_, gix::Error>(owner)
    })
    .await??;
    owner.shutdown().await?;
    Ok(())
}

fn subtree_watch_count() -> usize {
    // These fixtures expose a subtree with its root and one subdirectory.
    if gix_notify::Watcher::supports_native_recursive_watches() {
        1
    } else {
        2
    }
}

fn assert_worktree_only(changes: &Changes) {
    assert!(
        !changes.references
            && !changes.index
            && !changes.configuration
            && !changes.ignores
            && !changes.attributes
            && !changes.operations
            && !changes.layout,
        "metadata=false must suppress every metadata flag, including on refresh or loss: {changes:?}"
    );
}

fn service(monitor: &mut RepositoryMonitor, repo: &gix::Repository) -> Outcome {
    let out = monitor.service(Instant::now(), || gix::open_opts(repo.git_dir(), crate::restricted()));
    assert!(
        out.errors.is_empty(),
        "watch inventory maintenance succeeds: {:?}",
        out.errors
    );
    if !monitor.options().metadata {
        assert_worktree_only(&out.changes);
    }
    out
}

#[test]
fn manual_monitor_refresh_invalidates_every_enabled_cache() -> TestResult {
    use gix::error::{ErrorExt, message};

    let repo = crate::basic_repo()?;
    let root = repo.workdir().expect("the read-only fixture has a worktree");
    let opener = || gix::open_opts(root, crate::restricted());
    for worktree_coverage in [
        None,
        Some(WorktreeCoverage::All),
        Some(WorktreeCoverage::ExcludeIgnoredFiles),
    ] {
        let mut monitor = repo.monitor(Options {
            worktree_coverage,
            ..Options::default()
        })?;
        for _ in 0..2 {
            let outcome = monitor.service(Instant::now(), opener);
            assert!(outcome.errors.is_empty(), "startup succeeds: {:?}", outcome.errors);
        }
        monitor.rescan();
        let mut opens = 0;
        let refreshed = monitor.service(Instant::now(), || {
            opens += 1;
            opener()
        });
        assert!(
            refreshed.errors.is_empty(),
            "manual refresh succeeds: {:?}",
            refreshed.errors
        );
        assert_eq!(
            opens, 1,
            "manual refresh rediscovers the inventory using a fresh repository"
        );
        assert_eq!(
            refreshed.changes,
            Changes {
                references: true,
                index: worktree_coverage.is_some(),
                configuration: true,
                ignores: true,
                attributes: true,
                operations: true,
                layout: true,
                worktree: worktree_coverage.map(|_| Scope::All),
            },
            "an explicit refresh invalidates every enabled cache even when the watch set is unchanged"
        );
        let verified = monitor.service(Instant::now(), opener);
        assert!(
            verified.errors.is_empty(),
            "refreshed watches are verified successfully"
        );
        assert_eq!(
            (verified.statistics.added, verified.statistics.removed),
            (0, 0),
            "verification retains the established subscriptions despite asynchronous notifications"
        );

        monitor.rescan();
        let failed = monitor.service(Instant::now(), || Err(message("deliberate refresh failure").raise()));
        assert_eq!(
            failed.errors.len(),
            1,
            "failed rediscovery remains visible to the caller"
        );
        assert_eq!(
            failed.changes, refreshed.changes,
            "manual refresh invalidates every enabled cache even when rediscovery fails"
        );
    }
    Ok(())
}

fn assert_options(actual: &Options, expected: &Options) {
    assert_eq!(
        actual.worktree_batch_interval, expected.worktree_batch_interval,
        "the options accessor reports the worktree batch interval"
    );
    assert_eq!(
        (
            actual.metadata,
            actual.all_worktrees,
            &actual.worktree_filter,
            &actual.checkout_filter,
            &actual.additional_paths,
            actual.worktree_coverage,
            actual.max_scopes,
            actual.max_scope_bytes,
            actual.poll_interval,
            actual.metadata_debounce,
            actual.max_latency,
            actual.retry_interval,
        ),
        (
            expected.metadata,
            expected.all_worktrees,
            &expected.worktree_filter,
            &expected.checkout_filter,
            &expected.additional_paths,
            expected.worktree_coverage,
            expected.max_scopes,
            expected.max_scope_bytes,
            expected.poll_interval,
            expected.metadata_debounce,
            expected.max_latency,
            expected.retry_interval,
        ),
        "the options accessor reports every effective coverage and scheduling choice"
    );
}

#[test]
fn monitor_reports_recovery_during_quiet_backoff_until_coverage_is_repaired() -> TestResult {
    use gix::error::{ErrorExt, message};

    let fixture = gix_testtools::scripted_fixture_read_only("make_notify_repo.sh")?;
    let repo = gix::open_opts(fixture.join("unignored"), crate::restricted())?;
    for worktree_coverage in [
        None,
        Some(WorktreeCoverage::All),
        Some(WorktreeCoverage::ExcludeIgnoredFiles),
    ] {
        let mut monitor = repo.monitor(Options {
            worktree_coverage,
            ..Options::default()
        })?;
        for _ in 0..2 {
            let out = monitor.service(Instant::now(), || gix::open_opts(repo.git_dir(), crate::restricted()));
            assert!(out.errors.is_empty(), "initial coverage succeeds: {:?}", out.errors);
            assert!(
                matches!(out.coverage, CoverageStatus::Updating | CoverageStatus::Healthy),
                "initial verification does not imply failed coverage"
            );
        }
        monitor.rescan();
        let now = Instant::now();
        let failed = monitor.service(now, || Err(message("deliberate recovery failure").raise()));
        assert_eq!(failed.errors.len(), 1, "the initial failure is reported");
        let retry_at = now + monitor.options().retry_interval;
        assert_eq!(
            failed.coverage,
            CoverageStatus::Recovering {
                retry_at: Some(retry_at),
            },
            "failed discovery leaves coverage degraded"
        );
        let quiet = monitor.service(now, || panic!("retry backoff must not reopen the repository"));
        assert!(quiet.errors.is_empty(), "quiet backoff does not repeat the diagnostic");
        assert_eq!(
            quiet.coverage, failed.coverage,
            "an empty error list cannot certify repaired coverage"
        );
        let repaired = monitor.service(retry_at, || gix::open_opts(repo.git_dir(), crate::restricted()));
        assert!(
            repaired.errors.is_empty(),
            "the due retry repairs coverage: {:?}",
            repaired.errors
        );
        assert!(
            matches!(repaired.coverage, CoverageStatus::Updating | CoverageStatus::Healthy),
            "successful registration clears the recovery state"
        );
    }
    Ok(())
}

#[test]
fn nested_repositories_are_discovered_during_ignore_aware_service() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only_with_args("make_notify_repo.sh", ["raw-stream"])?;
    let repo = gix::open_opts(fixture.join("main"), crate::restricted())?;
    let mut monitor = repo.monitor(Options::default())?;
    assert_eq!(monitor.nested_repositories().count(), 0, "discovery is lazy");
    let out = monitor.service(Instant::now(), || Ok(repo.clone()));
    assert!(out.errors.is_empty(), "discovery succeeds: {:?}", out.errors);
    assert_eq!(
        monitor.nested_repositories().collect::<Vec<_>>(),
        [fixture.join("main/repo.git").canonicalize()?],
        "the inventory exposes the nested checkout root"
    );
    Ok(())
}

#[test]
fn monitor_defers_worktree_discovery_until_service() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only("make_notify_worktrees.sh")?;
    let repo = gix::open_opts(fixture.join("main"), crate::restricted())?;
    let options = Options {
        metadata: true,
        all_worktrees: true,
        worktree_coverage: Some(WorktreeCoverage::ExcludeIgnoredFiles),
        max_scopes: 23,
        max_scope_bytes: 128,
        metadata_debounce: Duration::from_millis(19),
        max_latency: Duration::from_millis(43),
        retry_interval: Duration::from_millis(89),
        ..Options::default()
    };
    let mut monitor = repo.monitor(options.clone())?;
    assert_options(monitor.options(), &options);
    assert_eq!(
        monitor.other_worktrees().count(),
        0,
        "construction leaves discovery to the first service call"
    );
    let mut opens = 0;
    let out = monitor.service(Instant::now(), || {
        opens += 1;
        gix::open_opts(repo.git_dir(), crate::restricted())
    });
    assert!(out.errors.is_empty(), "initial discovery succeeds: {:?}", out.errors);
    assert_eq!(opens, 1, "the first service opens the repository for discovery");
    assert_eq!(
        out.other_worktrees.len(),
        2,
        "enabling all_worktrees discovers the fixture's two linked checkouts"
    );
    assert!(
        out.other_worktrees
            .iter()
            .all(|change| change.kind == WorktreeChange::Added),
        "newly enabled checkouts receive initial baselines rather than incremental invalidations"
    );
    Ok(())
}

#[test]
fn monitor_rejects_invalid_options() -> TestResult {
    let repo = crate::basic_repo()?;
    for (invalid, diagnostic) in [
        (
            Options {
                poll_interval: Duration::ZERO,
                ..Options::default()
            },
            "poll interval must be positive",
        ),
        (
            Options {
                all_worktrees: true,
                ..worktree_only(WorktreeCoverage::All)
            },
            "all-worktree monitoring requires metadata",
        ),
        (
            Options {
                retry_interval: Duration::ZERO,
                ..worktree_only(WorktreeCoverage::All)
            },
            "retry interval must be positive",
        ),
    ] {
        let error = repo
            .monitor(invalid)
            .err()
            .expect("invalid options must be rejected during construction");
        assert!(
            format!("{error:?}").contains(diagnostic),
            "construction identifies the invalid option: {error:?}"
        );
    }
    Ok(())
}

fn pattern_options() -> gix::open::Options {
    let mut options = crate::restricted();
    options.permissions.env.xdg_config_home = gix::sec::Permission::Allow;
    options.permissions.attributes.git = true;
    options
}

fn has_dependency(layout: &Layout, path: &std::path::Path, kind: DependencyKind) -> bool {
    layout
        .dependencies
        .iter()
        .any(|dependency| dependency.path == path && dependency.kind == kind)
}

#[test]
fn pattern_dependencies_include_optional_candidates_and_selected_fallbacks() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let root = gix_testtools::scripted_fixture_read_only_with_args("make_notify_repo.sh", ["pattern-dependencies"])?
        .canonicalize()?;
    let _cwd = gix_testtools::set_current_dir(root.join("ignored"))?;
    let _env = gix_testtools::Env::new().set("XDG_CONFIG_HOME", "xdg");
    let mut repo = gix::open_opts(&root, pattern_options())?;
    let _elsewhere = gix_testtools::set_current_dir(root.join("xdg"))?;
    assert!(
        !root.join(".git/patterns").exists(),
        "even the optional candidates' ancestor is missing"
    );
    for (metadata, worktree_coverage) in [
        (true, None),
        (true, Some(WorktreeCoverage::All)),
        (false, Some(WorktreeCoverage::ExcludeIgnoredFiles)),
        (false, Some(WorktreeCoverage::All)),
        (false, None),
    ] {
        let monitor = repo.monitor(Options {
            metadata,
            worktree_coverage,
            ..Options::default()
        })?;
        for (name, kind) in [
            ("ignore", DependencyKind::Ignore),
            ("attributes", DependencyKind::Attributes),
        ] {
            for path in [
                root.join(".git/patterns/nested").join(name),
                root.join("xdg/git").join(name),
            ] {
                assert_eq!(
                    has_dependency(monitor.layout(), &path, kind),
                    metadata
                        || kind == DependencyKind::Ignore
                            && worktree_coverage == Some(WorktreeCoverage::ExcludeIgnoredFiles),
                    "missing optional candidates and selected fallbacks are dependencies only when needed: {} ({kind:?})",
                    path.display()
                );
            }
        }
    }

    assert_eq!(
        repo.attribute_global_paths()?,
        [root.join("xdg/git/attributes")],
        "attribute path reporting selects the same worktree-relative fallback as monitoring"
    );
    let index = repo.index_or_empty()?;
    let mut attributes = repo.attributes_only(&index, gix_worktree::stack::state::attributes::Source::IdMapping)?;
    let mut matches = attributes.selected_attribute_matches(["fallback"]);
    assert!(
        attributes
            .at_entry("this", Some(gix_index::entry::Mode::FILE))?
            .matching_attributes(&mut matches),
        "attribute loading reads the same fallback that monitoring observes"
    );
    repo.config_snapshot_mut()
        .set_raw_value("core.excludesFile", "xdg/git/ignore")?;
    assert!(
        repo.excludes(
            &index,
            None,
            gix_worktree::stack::state::ignore::Source::WorktreeThenIdMappingIfNotSkipped,
        )?
        .at_entry("ignored/deep/file", Some(gix_index::entry::Mode::FILE))?
        .is_excluded(),
        "pattern loading uses the same captured path base as monitoring after the process CWD changes"
    );
    for key in ["core.excludesFile", "core.attributesFile"] {
        repo.config_snapshot_mut().set_raw_value(key, ":(optional)this")?;
    }
    let monitor = repo.monitor(Options::default())?;
    for (name, kind) in [
        ("ignore", DependencyKind::Ignore),
        ("attributes", DependencyKind::Attributes),
    ] {
        assert!(
            has_dependency(monitor.layout(), &root.join("this"), kind)
                && !has_dependency(monitor.layout(), &root.join("xdg/git").join(name), kind),
            "existing optional candidates use the worktree root and suppress fallback selection: {kind:?}"
        );
    }
    Ok(())
}

#[test]
fn pattern_dependencies_respect_permissions_and_watch_boundaries() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let root = gix_testtools::scripted_fixture_read_only_with_args("make_notify_repo.sh", ["pattern-dependencies"])?
        .canonicalize()?;
    let _cwd = gix_testtools::set_current_dir(&root)?;
    let _env = gix_testtools::Env::new().set(
        "XDG_CONFIG_HOME",
        root.join("xdg").to_str().expect("UTF-8 fixture path"),
    );
    for allow_xdg in [false, true] {
        let mut options = pattern_options();
        options.permissions.attributes.git = false;
        if !allow_xdg {
            options.permissions.env.xdg_config_home = gix::sec::Permission::Deny;
        }
        let repo = gix::open_opts(&root, options)?;
        let monitor = repo.monitor(Options::default())?;
        assert_eq!(
            has_dependency(monitor.layout(), &root.join("xdg/git/ignore"), DependencyKind::Ignore),
            allow_xdg,
            "ignore fallback selection honors XDG permission"
        );
        assert!(
            !has_dependency(
                monitor.layout(),
                &root.join("xdg/git/attributes"),
                DependencyKind::Attributes
            ) && has_dependency(
                monitor.layout(),
                &root.join(".git/patterns/nested/attributes"),
                DependencyKind::Attributes
            ),
            "disabling Git's default attributes does not disable explicitly configured candidates"
        );
    }

    let mut options = pattern_options();
    options.permissions.env.xdg_config_home = gix::sec::Permission::Forbid;
    let mut repo = gix::open_opts(&root, options)?;
    for options in [Options::default(), worktree_only(WorktreeCoverage::ExcludeIgnoredFiles)] {
        assert!(
            repo.monitor(options).is_err(),
            "forbidden ignore fallback access remains an error when ignore dependencies are needed"
        );
    }
    repo.config_snapshot_mut().set_raw_value("core.excludesFile", "this")?;
    let monitor = repo.monitor(Options::default())?;
    assert!(
        !has_dependency(
            monitor.layout(),
            &root.join("xdg/git/attributes"),
            DependencyKind::Attributes
        ),
        "unlike ignores, attribute fallback lookup tolerates forbidden XDG access"
    );

    let outside = root.parent().expect("the fixture has a parent").join("outside-xdg");
    let _outside = gix_testtools::Env::new().set("XDG_CONFIG_HOME", outside.to_str().expect("UTF-8 fixture path"));
    let repo = gix::open_opts(&root, pattern_options())?;
    let dependencies = repo.notification_dependencies()?;
    let attributes = dependencies
        .into_iter()
        .find(|dependency| {
            dependency.kind == DependencyKind::Attributes && dependency.path == outside.join("git/attributes")
        })
        .expect("callers can select external candidates even when the file is missing");
    let additional = InvalidationPath::from_dependency(InvalidationId(7), attributes);
    assert_eq!(additional.id, InvalidationId(7));
    assert!(additional.changes.attributes && !additional.changes.ignores);
    let monitor = repo.monitor(Options::default())?;
    assert!(
        monitor
            .layout()
            .dependencies
            .iter()
            .all(|dependency| dependency.path.starts_with(&root) || dependency.kind == DependencyKind::Ignore),
        "only external ignore fallbacks extend coverage: {:?}",
        monitor.layout().dependencies
    );
    Ok(())
}

#[test]
fn pattern_dependencies_report_only_errors_relevant_to_the_selected_coverage() -> TestResult {
    let root = gix_testtools::scripted_fixture_read_only_with_args("make_notify_repo.sh", ["pattern-dependencies"])?;
    for key in ["core.attributesFile", "core.excludesFile"] {
        let repo = gix::open_opts(
            &root,
            crate::restricted()
                .strict_config(true)
                .config_overrides([format!("{key}=")]),
        )?;
        for coverage in [
            None,
            Some(WorktreeCoverage::All),
            Some(WorktreeCoverage::ExcludeIgnoredFiles),
        ] {
            let result = repo.monitor(Options {
                worktree_coverage: coverage,
                ..worktree_only(WorktreeCoverage::All)
            });
            if key == "core.excludesFile" && coverage == Some(WorktreeCoverage::ExcludeIgnoredFiles) {
                assert!(
                    result.is_err(),
                    "ExcludeIgnoredFiles must validate its global ignore configuration"
                );
            } else {
                let monitor = result?;
                assert!(
                    monitor
                        .layout()
                        .dependencies
                        .iter()
                        .all(|dependency| dependency.kind != DependencyKind::Attributes),
                    "worktree-only coverage never selects attribute dependencies"
                );
            }
        }
        let error = repo
            .monitor(Options::default())
            .err()
            .expect("metadata requires valid pattern paths");
        assert!(
            format!("{error:?}").contains(key),
            "the invalid pattern setting remains identifiable: {error:?}"
        );
    }
    Ok(())
}

#[cfg(windows)]
#[test]
fn metadata_layout_uses_native_windows_paths_including_missing_dependencies() -> TestResult {
    let repo = crate::basic_repo()?;
    let monitor = repo.monitor(Options::default())?;
    let layout = monitor.layout();
    let git_dir = repo.git_dir().canonicalize()?;
    let common_dir = repo.common_dir().canonicalize()?;
    assert_eq!(
        layout.git_dir, git_dir,
        "metadata paths match native notification prefixes"
    );
    assert_eq!(
        layout.common_dir, common_dir,
        "shared metadata uses the same native spelling"
    );
    assert!(
        layout
            .dependencies
            .iter()
            .any(|dependency| dependency.path == common_dir.join("info/attributes")),
        "missing dependencies retain their suffix beneath the canonical native root"
    );
    Ok(())
}

#[test]
fn ignore_aware_worktree_only_coverage_skips_ignored_subtrees() -> TestResult {
    assert_eq!(
        Options::default().worktree_coverage,
        Some(WorktreeCoverage::ExcludeIgnoredFiles),
        "Git-aware directory selection remains the default"
    );
    let registrations = |name| -> TestResult<usize> {
        let repo = crate::named_subrepo_opts("make_notify_repo.sh", name, crate::restricted())?;
        let mut monitor = repo.monitor(worktree_only(WorktreeCoverage::ExcludeIgnoredFiles))?;
        let out = service(&mut monitor, &repo);
        assert_eq!(
            out.changes.worktree,
            Some(Scope::All),
            "initial registration requests a worktree baseline"
        );
        assert!(
            out.statistics.added > 0,
            "worktree and dependency watches were installed"
        );
        Ok(out.statistics.added)
    };
    let ignored = registrations("ignored")?;
    let unignored = registrations("unignored")?;
    assert_eq!(
        unignored,
        ignored + subtree_watch_count(),
        "the unignored fixture adds coverage for ignored/ and its descendants"
    );
    Ok(())
}

#[test]
fn all_coverage_services_a_malformed_index_without_opening_a_repository() -> TestResult {
    let dir = gix_testtools::scripted_fixture_read_only_with_args("make_notify_repo.sh", ["malformed-index"])?;
    let repo = gix::open_opts(dir, crate::restricted())?;
    let enabled_options = Options {
        poll_interval: Duration::from_millis(800),
        metadata_debounce: Duration::from_millis(17),
        max_latency: Duration::from_millis(41),
        worktree_batch_interval: Duration::from_millis(60),
        retry_interval: Duration::from_millis(83),
        ..worktree_only(WorktreeCoverage::All)
    };
    let mut monitor = repo.monitor(enabled_options.clone())?;
    assert_options(monitor.options(), &enabled_options);
    let mut service_all = || {
        let out = monitor.service(Instant::now(), || {
            panic!("All worktree-only coverage must not inspect repository data")
        });
        assert!(
            out.errors.is_empty(),
            "a malformed index is irrelevant to recursive coverage: {:?}",
            out.errors
        );
        assert_worktree_only(&out.changes);
        out
    };
    let out = service_all();
    assert_eq!(
        out.statistics.added, 1,
        "All needs only one recursive worktree registration"
    );
    assert_eq!(
        out.changes.worktree,
        Some(Scope::All),
        "registration still requests a baseline"
    );
    service_all();
    assert_eq!(
        monitor.next_timeout(Instant::now()),
        Some(enabled_options.poll_interval),
        "settled coverage honors idle waits longer than the default"
    );
    monitor.rescan();
    let out = monitor.service(Instant::now(), || {
        panic!("explicit rescans also avoid opening a repository")
    });
    assert!(
        out.errors.is_empty(),
        "rescan also ignores the malformed index: {:?}",
        out.errors
    );
    assert_worktree_only(&out.changes);

    let disabled_options = Options {
        worktree_coverage: None,
        ..monitor.options().clone()
    };
    drop(monitor);
    let mut monitor = repo.monitor(disabled_options)?;
    assert_options(
        monitor.options(),
        &Options {
            worktree_coverage: None,
            ..enabled_options.clone()
        },
    );
    let out = monitor.service(Instant::now(), || {
        panic!("disabling coverage must not open the malformed index")
    });
    assert!(out.errors.is_empty(), "disabling coverage succeeds: {:?}", out.errors);
    assert_worktree_only(&out.changes);
    assert_eq!(out.changes.worktree, None, "disabled coverage publishes no scope");
    assert_eq!(out.statistics.added, 0, "disabled coverage installs no subscriptions");
    assert_eq!(
        monitor.next_timeout(Instant::now()),
        None,
        "a fully disabled replacement schedules no service"
    );

    let options = Options {
        worktree_coverage: Some(WorktreeCoverage::All),
        ..monitor.options().clone()
    };
    drop(monitor);
    let mut monitor = repo.monitor(options)?;
    assert_options(monitor.options(), &enabled_options);
    let out = monitor.service(Instant::now(), || {
        panic!("restoring unfiltered coverage must not open the malformed index")
    });
    assert!(out.errors.is_empty(), "restoring coverage succeeds: {:?}", out.errors);
    assert_worktree_only(&out.changes);
    assert_eq!(
        out.changes.worktree,
        Some(Scope::All),
        "restoring coverage requests a fresh baseline"
    );
    assert_eq!(
        out.statistics.added, 1,
        "restoring coverage reinstalls the recursive root"
    );

    drop(monitor);
    let mut ignore_aware = repo.monitor(Options {
        metadata: false,
        ..Options::default()
    })?;
    let mut opened = false;
    let out = ignore_aware.service(Instant::now(), || {
        opened = true;
        gix::open_opts(repo.git_dir(), crate::restricted())
    });
    assert!(
        opened,
        "default ExcludeIgnoredFiles coverage needs fresh repository data"
    );
    assert!(
        !out.errors.is_empty(),
        "ExcludeIgnoredFiles cannot select directories from a malformed index"
    );
    assert!(
        out.errors
            .iter()
            .any(|error| format!("{error:?}").contains("could not load index")),
        "the failure identifies the index dependency: {:?}",
        out.errors
    );
    assert_eq!(
        out.changes.worktree,
        Some(Scope::All),
        "failed coverage requires worktree reconciliation"
    );
    assert_worktree_only(&out.changes);
    Ok(())
}

#[cfg(unix)]
#[test]
fn all_coverage_services_an_index_symlink_loop_without_opening_a_repository() -> TestResult {
    let dir = gix_testtools::scripted_fixture_read_only_with_args("make_notify_repo.sh", ["index-symlink-loop"])?;
    if !gix_testtools::fixture_has_symlinks(&dir)? {
        return Ok(());
    }
    let repo = gix::open_opts(dir, crate::restricted())?;
    for coverage in [Some(WorktreeCoverage::All), None] {
        let options = Options {
            worktree_coverage: coverage,
            ..worktree_only(WorktreeCoverage::All)
        };
        let mut monitor = repo.monitor(options)?;
        let out = monitor.service(Instant::now(), || {
            panic!("unfiltered or disabled monitoring must not open an index dependency")
        });
        assert!(
            out.errors.is_empty(),
            "an index symlink loop does not prevent unfiltered or disabled monitoring: {:?}",
            out.errors
        );
        assert_worktree_only(&out.changes);
        assert_eq!(
            out.changes.worktree,
            if coverage.is_some() { Some(Scope::All) } else { None },
            "only active coverage requires a baseline despite the unreadable index path"
        );
        assert_eq!(
            out.statistics.added,
            usize::from(coverage.is_some()),
            "only active coverage installs its recursive root"
        );
    }
    let error = match repo.monitor(worktree_only(WorktreeCoverage::ExcludeIgnoredFiles)) {
        Err(error) => error,
        Ok(mut monitor) => {
            let mut out = monitor.service(Instant::now(), || gix::open_opts(repo.git_dir(), crate::restricted()));
            assert_worktree_only(&out.changes);
            assert!(
                !out.errors.is_empty(),
                "ExcludeIgnoredFiles must reject the index symlink loop when loading its inventory"
            );
            out.errors.remove(0)
        }
    };
    let diagnostic = format!("{error:?}");
    assert!(
        diagnostic.contains("symlinks") || diagnostic.contains("could not load index"),
        "ExcludeIgnoredFiles reports the symlink limit or its unreadable index dependency: {diagnostic}"
    );
    Ok(())
}

#[cfg(any(target_os = "macos", target_os = "linux", windows))]
mod topology {
    use super::*;

    pub(super) const TIMEOUT: Duration = Duration::from_secs(5);

    #[cfg(feature = "status-monitor")]
    #[test]
    fn removing_and_restoring_an_untracked_directory_keeps_status_incremental() -> TestResult {
        use gix::notify::plumbing::Watch;

        for (shared, recursive_subscriber) in [(false, false), (true, false), (true, true)] {
            let fixture = gix_testtools::scripted_fixture_writable("make_status_monitor_index.sh")?;
            let root = fixture.path();
            std::fs::create_dir_all(root.join("dir/nested"))?;
            std::fs::write(root.join("dir/nested/file"), "untracked")?;
            std::fs::create_dir(root.join("sibling"))?;
            let repo = gix::open_opts(root, crate::restricted())?;
            let watch_pool = shared.then(gix::notify::plumbing::WatchPool::default);
            let mut raw = watch_pool
                .as_ref()
                .filter(|_| recursive_subscriber)
                .map(gix::notify::plumbing::WatchPool::watcher);
            if let Some(watcher) = raw.as_mut() {
                watcher.replace([Watch {
                    path: root.to_owned(),
                    recursive: true,
                }])?;
            }
            let mut project = repo.monitor(Options {
                watch_pool,
                ..Options::default()
            })?;
            let mut handle = project.worktree_status(&repo, Default::default())?;
            let mut quiet = Instant::now();
            wait_for(&mut project, &repo, "initial coverage to settle", |out| {
                if out.coverage != CoverageStatus::Healthy || !out.changes.is_empty() || out.statistics.received != 0 {
                    quiet = Instant::now();
                }
                quiet.elapsed() >= Duration::from_millis(500)
            });
            let initial = handle.refresh(&repo, || false)?;
            assert!(
                matches!(&initial.snapshot()[..], [Ok(item)] if item.location() == "dir"),
                "untracked files collapse to their directory"
            );

            let outside = gix_testtools::tempfile::tempdir()?;
            let moved = outside.path().join("dir");
            std::fs::rename(root.join("dir"), &moved)?;
            std::fs::write(root.join("sibling/long-filename"), "also untracked")?;
            let (mut removed, mut sibling) = (false, false);
            wait_for(&mut project, &repo, "directory removal and sibling write", |out| {
                assert!(
                    !out.changes.index,
                    "retiring a nested watch doesn't invalidate the index"
                );
                if let Some(scope) = &out.changes.worktree {
                    let Scope::Paths(paths) = scope else {
                        panic!(
                            "removal lost incremental coverage: shared={shared}, recursive subscriber={recursive_subscriber}"
                        )
                    };
                    sibling |= paths.iter().any(|change| change.path == "sibling/long-filename");
                }
                removed |= out.statistics.removed != 0;
                removed && sibling
            });
            let update = handle.refresh(&repo, || false)?;
            assert!(
                matches!(update.coverage().unstaged(), Some(Scope::Paths(_))) && !update.coverage().staged(),
                "only the affected worktree paths need status"
            );
            assert!(
                matches!(&update.snapshot()[..], [Ok(item)] if item.location() == "sibling"),
                "the deletion and the concurrent sibling write both reach the snapshot"
            );

            std::fs::rename(&moved, root.join("dir"))?;
            std::fs::remove_file(root.join("sibling/long-filename"))?;
            let (mut added, mut restored, mut sibling) = (false, false, false);
            wait_for(
                &mut project,
                &repo,
                "directory restoration and sibling removal",
                |out| {
                    assert!(!out.changes.index, "adding a nested watch doesn't invalidate the index");
                    if let Some(scope) = &out.changes.worktree {
                        let Scope::Paths(paths) = scope else {
                            panic!(
                                "restoration lost incremental coverage: shared={shared}, recursive subscriber={recursive_subscriber}"
                            )
                        };
                        restored |= paths.iter().any(|change| change.path == "dir");
                        sibling |= paths.iter().any(|change| change.path == "sibling/long-filename");
                    }
                    added |= out.statistics.added != 0;
                    added && restored && sibling
                },
            );
            let update = handle.refresh(&repo, || false)?;
            assert!(
                matches!(update.coverage().unstaged(), Some(Scope::Paths(_))) && !update.coverage().staged(),
                "restoring a directory only needs a scoped status refresh"
            );
            assert!(
                matches!(&update.snapshot()[..], [Ok(item)] if item.location() == "dir"),
                "existing contents of the restored directory and the sibling removal reach the snapshot"
            );
            crate::status_monitor::assert_matches_fresh_status(&handle, root)?;
            wait_for_file_change(&mut project, &repo, "dir/nested/file")?;
            handle.refresh(&repo, || false)?;

            // A move must invalidate both endpoints. Replacing the moved directory before
            // servicing the next batch must cover the new object, even at the same path.
            let renamed = root.join("renamed");
            for operation in ["rename", "replace", "delete", "empty"] {
                match operation {
                    "rename" => std::fs::rename(root.join("dir"), &renamed)?,
                    "replace" => {
                        std::fs::rename(&renamed, &moved)?;
                        std::fs::create_dir_all(renamed.join("nested"))?;
                        std::fs::write(renamed.join("nested/file"), "new contents")?;
                    }
                    "delete" => std::fs::remove_dir_all(&renamed)?,
                    _ => std::fs::create_dir(&renamed)?,
                }
                let (mut source, mut destination) = (false, false);
                wait_for(&mut project, &repo, operation, |out| {
                    assert!(!out.changes.index, "{operation} preserves the index");
                    assert!(
                        !matches!(out.coverage, CoverageStatus::Recovering { .. }),
                        "{operation} retains coverage"
                    );
                    if let Some(scope) = &out.changes.worktree {
                        let Scope::Paths(paths) = scope else {
                            panic!("{operation} required a full scan")
                        };
                        source |= paths.iter().any(|change| change.path == "dir");
                        destination |= paths.iter().any(|change| change.path == "renamed");
                    }
                    (operation != "rename" || source) && destination && out.coverage == CoverageStatus::Healthy
                });
                let update = handle.refresh(&repo, || false)?;
                assert!(
                    matches!(update.coverage().unstaged(), Some(Scope::Paths(_))) && !update.coverage().staged(),
                    "{operation} only refreshes worktree paths"
                );
                crate::status_monitor::assert_matches_fresh_status(&handle, root)?;
                if matches!(operation, "rename" | "replace") {
                    wait_for_file_change(&mut project, &repo, "renamed/nested/file")?;
                    handle.refresh(&repo, || false)?;
                }
            }
        }
        Ok(())
    }

    #[test]
    fn additional_paths_ignore_changes_to_neighbouring_files() -> TestResult {
        let (repo, _keep) = crate::util::basic_rw_repo()?;
        let directory = repo.git_dir().join("application");
        std::fs::create_dir(&directory)?;
        let [state, neighbour] = ["database.sqlite", "database.sqlite-wal"].map(|name| directory.join(name));
        std::fs::write(&state, "before")?;
        let ids = [InvalidationId(1), InvalidationId(2)];
        let mut monitor = repo.monitor(Options {
            worktree_coverage: None,
            additional_paths: [&state, &neighbour]
                .into_iter()
                .zip(ids)
                .map(|(path, id)| InvalidationPath {
                    id,
                    path: path.clone(),
                    changes: Changes::default(),
                })
                .collect(),
            ..Options::default()
        })?;
        let mut reported_until_quiet = |description: &str| {
            let (mut reported, mut quiet_since) = (Vec::new(), Instant::now());
            wait_for(&mut monitor, &repo, description, |out| {
                reported.extend_from_slice(&out.additional_invalidations);
                if out.statistics.received != 0 || !out.additional_invalidations.is_empty() {
                    quiet_since = Instant::now();
                }
                !reported.is_empty() && quiet_since.elapsed() >= Duration::from_millis(500)
            });
            reported.sort();
            reported.dedup();
            reported
        };
        assert_eq!(
            reported_until_quiet("the baseline"),
            ids,
            "registration reports all paths"
        );
        std::fs::write(&neighbour, "created")?;
        assert_eq!(
            reported_until_quiet("the creation"),
            ids[1..],
            "creating a file only affects that file"
        );
        std::fs::remove_file(&neighbour)?;
        assert_eq!(
            reported_until_quiet("the removal"),
            ids[1..],
            "removing a file only affects that file"
        );
        std::fs::write(&state, "after")?;
        assert_eq!(
            reported_until_quiet("the write"),
            ids[..1],
            "changes to the other file are still reported"
        );
        Ok(())
    }

    #[test]
    fn additional_paths_use_polled_parent_changes_for_timestamp_preserving_replacements() -> TestResult {
        use gix::notify::plumbing::{self, BackendMode, WatchPool};

        let repo = crate::basic_repo()?;
        let fixture = gix_testtools::tempfile::tempdir()?;
        let directory = fixture.path().join("application");
        std::fs::create_dir(&directory)?;
        let state = directory.join("state");
        let replacement = fixture.path().join("replacement");
        std::fs::write(&state, "before")?;
        std::fs::write(&replacement, "change")?;
        std::fs::File::options()
            .write(true)
            .open(&replacement)?
            .set_modified(state.metadata()?.modified()?)?;
        let id = InvalidationId(1);
        let mut monitor = repo.monitor(Options {
            watch_pool: Some(WatchPool::new(plumbing::Options {
                backend: BackendMode::Poll,
                poll_interval: Duration::from_millis(50),
                ..Default::default()
            })?),
            worktree_coverage: None,
            metadata: false,
            additional_paths: vec![InvalidationPath {
                id,
                path: state.clone(),
                changes: Changes::default(),
            }],
            ..Options::default()
        })?;
        let mut baseline = false;
        wait_for(&mut monitor, &repo, "the polling baseline", |out| {
            baseline |= out.additional_invalidations == [id];
            baseline && out.coverage == CoverageStatus::Healthy
        });
        // PollWatcher compares directory timestamps at whole-second precision. Only the
        // directory changes between snapshots, not the file's name, size or timestamp.
        std::thread::sleep(Duration::from_secs(1));
        std::fs::rename(replacement, state)?;
        wait_for(&mut monitor, &repo, "the polled parent modification", |out| {
            out.additional_invalidations == [id]
        });
        Ok(())
    }

    pub(super) fn wait_for(
        monitor: &mut RepositoryMonitor,
        repo: &gix::Repository,
        description: &str,
        mut done: impl FnMut(&Outcome) -> bool,
    ) {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let out = service(monitor, repo);
            if done(&out) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {description}; last changes: {:?}",
                out.changes
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux", feature = "status-monitor"))]
    pub(super) fn wait_for_file_change(
        monitor: &mut RepositoryMonitor,
        repo: &gix::Repository,
        relative: &str,
    ) -> TestResult {
        let path = repo.workdir().expect("the fixture has a worktree").join(relative);
        let deadline = Instant::now() + TIMEOUT;
        let mut next_write = Instant::now();
        loop {
            // Coverage refresh can absorb a write into All; a later write must retain its path.
            if Instant::now() >= next_write {
                std::fs::write(&path, "changed after coverage expanded\n")?;
                next_write = Instant::now() + Duration::from_millis(100);
            }
            let out = service(monitor, repo);
            if matches!(&out.changes.worktree, Some(Scope::Paths(paths))
                if paths.iter().any(|change| change.path == relative))
            {
                return Ok(());
            }
            assert!(
                Instant::now() < deadline,
                "expected {relative} in the newly covered subtree; last changes: {:?}",
                out.changes
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod native {
    use std::{path::Path, sync::mpsc};

    use gix::notify::plumbing::{Budget, Event, EventKind, Fence, Loss, PathKind, SynchronizeError, Watch, Watcher};

    use super::*;

    use super::topology::{TIMEOUT, wait_for, wait_for_file_change};

    fn writable_fixture(name: &str) -> TestResult<gix_testtools::tempfile::TempDir> {
        Ok(gix_testtools::scripted_fixture_writable_with_args(
            "make_notify_repo.sh",
            [name],
            gix_testtools::Creation::CopyFromReadOnly,
        )?)
    }

    #[test]
    fn linked_worktree_inside_common_directory_publishes_classified_file_changes() -> TestResult {
        let fixture = writable_fixture("linked-in-common")?;
        let linked = fixture.path().join("bare.git/checkouts/root");
        let repo = gix::open_opts(&linked, crate::restricted())?;

        assert!(
            linked.canonicalize()?.starts_with(repo.common_dir().canonicalize()?),
            "the worktree is genuinely beneath its shared administrative directory"
        );
        for coverage in [WorktreeCoverage::All, WorktreeCoverage::ExcludeIgnoredFiles] {
            let mut monitor = repo.monitor(worktree_only(coverage))?;
            service(&mut monitor, &repo);
            service(&mut monitor, &repo);
            // Startup invalidations may absorb a write into All, but later writes must remain path-scoped.
            let deadline = Instant::now() + TIMEOUT;
            let mut next_write = Instant::now();
            let mut writes = 0;
            let mut last_observation = None;
            loop {
                if Instant::now() >= next_write {
                    writes += 1;
                    std::fs::write(
                        linked.join("this"),
                        format!("change {writes} with {coverage:?} coverage\n"),
                    )?;
                    next_write = Instant::now() + Duration::from_millis(100);
                }
                let out = service(&mut monitor, &repo);
                if matches!(&out.changes.worktree, Some(Scope::Paths(paths)) if paths.iter().any(|change| change.path == "this"))
                {
                    break;
                }
                if !out.changes.is_empty() || out.statistics.received != 0 {
                    last_observation = Some((out.changes.worktree, out.statistics));
                }
                assert!(
                    Instant::now() < deadline,
                    "{coverage:?} must publish the literal tracked-file scope beneath common_dir after {writes} writes; last observation: {last_observation:?}"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        Ok(())
    }

    #[test]
    fn external_ignore_edits_refresh_directory_coverage() -> TestResult {
        let fixture = writable_fixture("ignore-sources")?;
        let ignore = fixture.path().join("outside/ignore");
        let root = fixture.path().join("external-ignore");
        // Relative excludes paths resolve against the process CWD, not the repository.
        let config_path = root.join(".git/config");
        let mut config = gix::config::File::from_path_no_includes(config_path.clone(), gix::config::Source::Local)?;
        config.set_raw_value("core.excludesFile", gix::path::into_bstr(ignore.as_path())?)?;
        std::fs::write(config_path, config.to_bstring())?;
        let repo = gix::open_opts(&root, crate::restricted())?;
        let mut monitor = repo.monitor(worktree_only(WorktreeCoverage::ExcludeIgnoredFiles))?;
        check_generated_file_is_filtered(&mut monitor, &repo)?;
        assert!(
            has_dependency(monitor.layout(), &ignore.canonicalize()?, DependencyKind::Ignore),
            "global ignores are monitored outside repository roots"
        );
        let replacement = ignore.with_extension("replacement");
        std::fs::write(&replacement, "# Expose the ignored subtree.\n")?;
        std::fs::rename(&replacement, &ignore)?;
        let mut added = 0;
        wait_for(
            &mut monitor,
            &repo,
            "atomic replacement of the global ignore file",
            |out| {
                added += out.statistics.added;
                added == subtree_watch_count()
            },
        );
        wait_for_file_change(&mut monitor, &repo, "ignored/deep/file")?;
        wait_for_file_change(&mut monitor, &repo, "sample.generated")?;
        Ok(())
    }

    #[test]
    fn pooled_external_ignore_symlink_target_edits_refresh_the_cache() -> TestResult {
        let fixture = writable_fixture("ignore-sources")?;
        let root = fixture.path().join("external-ignore");
        let target = fixture.path().join("outside/ignore").canonicalize()?;
        let links = fixture.path().join("links");
        std::fs::create_dir(&links)?;
        let link = links.canonicalize()?.join("ignore");
        std::os::unix::fs::symlink("../outside/ignore", &link)?;
        let config_path = root.join(".git/config");
        let mut config = gix::config::File::from_path_no_includes(config_path.clone(), gix::config::Source::Local)?;
        config.set_raw_value("core.excludesFile", gix::path::into_bstr(link.as_path())?)?;
        std::fs::write(config_path, config.to_bstring())?;

        let repo = gix::open_opts(&root, crate::restricted())?;
        let mut monitor = repo.monitor(Options {
            watch_pool: Some(gix::notify::plumbing::WatchPool::default()),
            ..worktree_only(WorktreeCoverage::ExcludeIgnoredFiles)
        })?;
        wait_for(&mut monitor, &repo, "healthy pooled ignore coverage", |out| {
            out.coverage == CoverageStatus::Healthy
        });
        let git_dir = monitor.layout().git_dir.clone();
        assert_eq!(
            monitor.is_excluded(&git_dir, "sample.generated".into(), false)?,
            Some(true),
            "the initial cache uses the ignore rules through the link"
        );

        std::fs::write(&target, "# Generated files are now visible.\n")?;
        wait_for(&mut monitor, &repo, "the target edit", |out| {
            out.changes.worktree == Some(Scope::All)
        });
        assert_eq!(
            monitor.is_excluded(&git_dir, "sample.generated".into(), false)?,
            Some(false),
            "the target edit updates the cached exclude rules"
        );
        assert!(
            has_dependency(monitor.layout(), &link, DependencyKind::Ignore)
                && !has_dependency(monitor.layout(), &target, DependencyKind::Ignore),
            "the file watcher follows the target from the configured link"
        );
        Ok(())
    }

    #[test]
    fn staging_an_ordinary_file_only_invalidates_the_index() -> TestResult {
        let fixture = writable_fixture("ignore-refresh")?;
        let repo = gix::open_opts(fixture.path(), crate::restricted())?;
        let root = repo.workdir().expect("the fixture has a worktree");
        std::fs::write(root.join("new"), "prepared before monitoring\n")?;
        std::fs::write(root.join("other"), "prepared before monitoring\n")?;
        let interval = Duration::from_millis(60);
        let mut monitor = repo.monitor(Options {
            metadata_debounce: Duration::ZERO,
            worktree_batch_interval: interval,
            ..Options::default()
        })?;
        let mut quiet_since = Instant::now();
        wait_for(&mut monitor, &repo, "startup to settle", |out| {
            if !out.changes.is_empty() || out.statistics.received != 0 {
                quiet_since = Instant::now();
            }
            quiet_since.elapsed() >= Duration::from_millis(500)
        });
        std::fs::write(root.join("new"), "first edit after startup\n")?;
        let deadline = Instant::now() + TIMEOUT;
        let now = loop {
            let now = Instant::now();
            let out = monitor.service(now, || gix::open_opts(root, crate::restricted()));
            assert!(
                out.errors.is_empty(),
                "processing the first edit succeeds: {:?}",
                out.errors
            );
            if matches!(out.changes.worktree, Some(Scope::Paths(paths)) if paths.iter().any(|path| path.path == "new"))
            {
                break now;
            }
            assert!(Instant::now() < deadline, "the first edit must publish");
            std::thread::sleep(Duration::from_millis(10));
        };

        // Hold the monitor's clock in the batching window while waiting for native delivery.
        std::fs::write(root.join("other"), "edited inside the window\n")?;
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let out = monitor.service(now, || gix::open_opts(root, crate::restricted()));
            assert!(out.errors.is_empty(), "processing the edit succeeds: {:?}", out.errors);
            assert_eq!(out.changes.worktree, None, "the edit waits for the batch deadline");
            if monitor
                .next_timeout(now)
                .is_some_and(|wait| !wait.is_zero() && wait <= interval)
            {
                break;
            }
            assert!(Instant::now() < deadline, "an edit must be queued before staging");
            std::thread::sleep(Duration::from_millis(10));
        }
        gix_testtools::git(root, "add -- new")?;
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let out = monitor.service(now, || gix::open_opts(root, crate::restricted()));
            assert!(out.errors.is_empty(), "index refresh succeeds: {:?}", out.errors);
            assert_eq!(
                out.changes.worktree, None,
                "staging leaves the queued worktree edit on its deadline"
            );
            assert_eq!(
                (out.statistics.added, out.statistics.removed),
                (0, 0),
                "ordinary staging leaves every native watch intact"
            );
            if out.changes.index {
                break;
            }
            assert!(Instant::now() < deadline, "the index change must be reported");
            std::thread::sleep(Duration::from_millis(10));
        }
        let out = monitor.service(now + interval, || gix::open_opts(root, crate::restricted()));
        assert!(out.errors.is_empty(), "publishing the batch succeeds: {:?}", out.errors);
        assert!(
            matches!(out.changes.worktree, Some(Scope::Paths(paths)) if paths.iter().any(|path| path.path == "other")),
            "the queued edit to other publishes after staging"
        );
        Ok(())
    }

    #[test]
    fn ignore_and_index_events_refresh_coverage_without_publishing_metadata() -> TestResult {
        let fixture = writable_fixture("ignore-refresh")?;
        let repo = gix::open_opts(fixture.path(), crate::restricted())?;
        let root = repo.workdir().expect("the fixture has a worktree");
        let mut monitor = repo.monitor(worktree_only(WorktreeCoverage::ExcludeIgnoredFiles))?;
        service(&mut monitor, &repo);
        service(&mut monitor, &repo);

        std::fs::write(root.join(".gitignore"), "index-refresh/\n")?;
        let mut added = 0;
        wait_for(
            &mut monitor,
            &repo,
            "the .gitignore event to expand directory coverage",
            |out| {
                added += out.statistics.added;
                added >= subtree_watch_count()
            },
        );
        assert_eq!(
            added,
            subtree_watch_count(),
            "unignoring adds subtree coverage without an explicit rescan"
        );

        gix_testtools::git(root, "add -f -- index-refresh/deep/file")?;
        let mut added = 0;
        wait_for(
            &mut monitor,
            &repo,
            "the index event to cover the newly tracked ignored path",
            |out| {
                added += out.statistics.added;
                added >= subtree_watch_count()
            },
        );
        assert_eq!(
            added,
            subtree_watch_count(),
            "the refreshed index adds subtree coverage despite the ignore rule"
        );

        for path in ["ignore-refresh/deep/file", "index-refresh/deep/file"] {
            wait_for_file_change(&mut monitor, &repo, path)?;
        }
        Ok(())
    }

    #[test]
    fn shared_repository_and_raw_watches_keep_independent_ignore_semantics() -> TestResult {
        use gix::notify::plumbing::{Budget, Watch, WatchPool};

        let fixture = writable_fixture("event-filter")?;
        let repo = gix::open_opts(fixture.path(), crate::restricted())?;
        let root = repo.workdir().expect("fixture is a checkout").canonicalize()?;
        let pool = WatchPool::default();
        let mut raw = pool.watcher();
        raw.replace([Watch {
            path: root.clone(),
            recursive: true,
        }])?;
        let baseline = raw.drain(Budget::default());
        let mut monitor = repo.monitor(Options {
            watch_pool: Some(pool),
            ..worktree_only(WorktreeCoverage::ExcludeIgnoredFiles)
        })?;
        wait_for(&mut monitor, &repo, "shared ignore-aware coverage", |out| {
            out.coverage == CoverageStatus::Healthy
        });
        assert_eq!(
            raw.drain(Budget::default()).generation,
            baseline.generation,
            "the recursive checkout watch covers the repository's registrations"
        );

        let ignored = root.join("drop.ignored");
        std::fs::write(
            &ignored,
            "ignored by Git
",
        )?;
        std::fs::write(
            root.join("keep.ignored"),
            "visible to both consumers
",
        )?;
        let mut raw_saw_ignored = false;
        let mut monitor_saw_kept = false;
        wait_for(&mut monitor, &repo, "raw and filtered notifications", |out| {
            raw_saw_ignored |= raw
                .drain(Budget::default())
                .events
                .iter()
                .any(|event| event.paths.contains(&ignored));
            if let Some(Scope::Paths(paths)) = &out.changes.worktree {
                assert!(
                    paths.iter().all(|path| path.path != "drop.ignored"),
                    "Git consumers skip ignored, untracked files"
                );
                monitor_saw_kept |= paths.iter().any(|path| path.path == "keep.ignored");
            }
            monitor_saw_kept && raw_saw_ignored
        });
        Ok(())
    }

    #[test]
    fn default_file_exclusions_preserve_tracked_files_and_negations() -> TestResult {
        let interesting = [
            "this",
            "keep.ignored",
            "tracked.ignored",
            "missing.ignored",
            "only-dir",
            "sub/keep.blocked",
        ];
        let ignored = ["drop.ignored", "sub/drop.blocked", "info.local"];
        let default_coverage = Options {
            metadata: false,
            ..Options::default()
        };
        for (options, filter_files) in [(default_coverage, true), (worktree_only(WorktreeCoverage::All), false)] {
            let coverage = options.worktree_coverage;
            let fixture = writable_fixture("event-filter")?;
            let repo = gix::open_opts(fixture.path(), crate::restricted())?;
            let root = repo.workdir().expect("the fixture has a worktree");
            let mut monitor = repo.monitor(options)?;
            let mut quiet_since = Instant::now();
            wait_for(&mut monitor, &repo, "initial coverage to settle", |out| {
                if !out.changes.is_empty() || out.statistics.received != 0 || out.statistics.added != 0 {
                    quiet_since = Instant::now();
                }
                quiet_since.elapsed() >= Duration::from_millis(500)
            });

            let git_dir = monitor.layout().git_dir.clone();
            for (path, is_directory, excluded) in [
                ("drop.ignored", false, true),
                ("keep.ignored", false, false),
                ("tracked.ignored", false, true),
                ("only-dir", false, false),
                ("only-dir", true, true),
            ] {
                assert_eq!(
                    monitor.is_excluded(&git_dir, gix::bstr::BStr::new(path), is_directory)?,
                    filter_files.then_some(excluded),
                    "the optional exclude cache checks Git rules for {path}"
                );
            }

            for path in ignored.iter().chain(&interesting) {
                std::fs::write(root.join(path), "changed after startup\n")?;
            }
            let mut seen = std::collections::BTreeSet::<gix::bstr::BString>::new();
            wait_for(&mut monitor, &repo, "file invalidations", |out| {
                if let Some(scope) = &out.changes.worktree {
                    let Scope::Paths(paths) = scope else {
                        panic!("settled file writes must retain incremental scopes: {coverage:?}");
                    };
                    seen.extend(paths.iter().map(|change| change.path.clone()));
                }
                let contains = |path: &str| seen.contains(gix::bstr::BStr::new(path));
                interesting.iter().all(|path| contains(path))
                    && (filter_files || ignored.iter().all(|path| contains(path)))
            });
            for path in ignored {
                assert_eq!(
                    seen.contains(gix::bstr::BStr::new(path)),
                    !filter_files,
                    "{coverage:?} applies its file exclusion policy to {path}"
                );
            }

            let removed = ["tracked.ignored", "missing.ignored"];
            for path in removed {
                std::fs::remove_file(root.join(path))?;
            }
            let mut seen_removed = [false; 2];
            wait_for(&mut monitor, &repo, "tracked ignored file deletions", |out| {
                if let Some(Scope::Paths(paths)) = &out.changes.worktree {
                    for (path, seen) in removed.iter().zip(&mut seen_removed) {
                        *seen |= paths.iter().any(|change| {
                            change.path == *path && matches!(change.kind, EventKind::Remove | EventKind::Any)
                        });
                    }
                }
                seen_removed.iter().all(|seen| *seen)
            });
            if filter_files {
                gix_testtools::git(root, "add -f -- sub/drop.blocked")?;
                wait_for(&mut monitor, &repo, "the force-added path to enter coverage", |out| {
                    out.changes.worktree == Some(Scope::All)
                });
                wait_for_file_change(&mut monitor, &repo, "sub/drop.blocked")?;

                std::fs::write(root.join(".gitignore"), "*.ignored\n!drop.ignored\n")?;
                wait_for(&mut monitor, &repo, "changed file-only ignore rules", |out| {
                    out.changes.worktree == Some(Scope::All)
                });
                std::fs::write(root.join("drop.ignored"), "newly visible\n")?;
                wait_for(&mut monitor, &repo, "the newly unignored file", |out| {
                    matches!(&out.changes.worktree, Some(Scope::Paths(paths))
                        if paths.iter().any(|change| change.path == "drop.ignored"))
                });
            }
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn tracked_ignored_file_events_survive_unicode_aliases() -> TestResult {
        let fixture = writable_fixture("event-filter")?;
        let root = fixture.path();
        let native_path = "ta\u{308}.ignored";
        std::fs::write(root.join(native_path), "initial\n")?;
        gix_testtools::git(root, &format!("-c core.precomposeUnicode=true add -f -- {native_path}"))?;
        gix_testtools::git(root, "config core.precomposeUnicode false")?;
        gix_testtools::git(root, "config core.ignoreCase false")?;
        let repo = gix::open_opts(root, crate::restricted())?;
        assert!(
            repo.index()?.entry_by_path("tä.ignored".into()).is_some(),
            "the index holds the composed spelling of the ignored file"
        );

        let mut monitor = repo.monitor(worktree_only(WorktreeCoverage::ExcludeIgnoredFiles))?;
        wait_for_file_change(&mut monitor, &repo, native_path)
    }

    #[test]
    fn index_backed_ignore_blob_changes_refresh_coverage() -> TestResult {
        let fixture = writable_fixture("ignore-sources")?;
        let repo = gix::open_opts(fixture.path().join("index-backed-ignore"), crate::restricted())?;
        let mut index = repo.open_index()?;
        let ignore_entry = index
            .entry_index_by_path(".gitignore".into())
            .expect("the missing ignore file remains tracked");
        assert!(
            index.entries()[ignore_entry]
                .flags
                .contains(gix::index::entry::Flags::SKIP_WORKTREE),
            "the ignore rules come from the index when the worktree file is missing"
        );
        index.entries_mut()[ignore_entry].id = repo.write_blob(b"")?.detach();
        index.remove_tree();
        let mut updated_index = Vec::new();
        index.write_to(&mut updated_index, Default::default())?;

        let mut monitor = repo.monitor(worktree_only(WorktreeCoverage::ExcludeIgnoredFiles))?;
        check_generated_file_is_filtered(&mut monitor, &repo)?;

        std::fs::write(repo.git_dir().join("index"), updated_index)?;
        let mut added = 0;
        wait_for(
            &mut monitor,
            &repo,
            "the index-backed ignore blob change to expand coverage",
            |out| {
                added += out.statistics.added;
                added >= subtree_watch_count()
            },
        );
        assert_eq!(
            added,
            subtree_watch_count(),
            "changing only the ignore blob adds subtree coverage without an explicit rescan"
        );
        wait_for_file_change(&mut monitor, &repo, "sample.generated")?;
        Ok(())
    }

    fn check_generated_file_is_filtered(monitor: &mut RepositoryMonitor, repo: &gix::Repository) -> TestResult {
        let root = repo.workdir().expect("the fixture has a checkout");
        let mut quiet_since = Instant::now();
        wait_for(monitor, repo, "initial coverage to settle", |out| {
            if !out.changes.is_empty() || out.statistics.received != 0 || out.statistics.added != 0 {
                quiet_since = Instant::now();
            }
            quiet_since.elapsed() >= Duration::from_millis(500)
        });
        std::fs::write(root.join("sample.generated"), "ignored\n")?;
        std::fs::write(root.join("this"), "still tracked\n")?;
        wait_for(monitor, repo, "the tracked file alongside the ignored file", |out| {
            let Some(scope) = &out.changes.worktree else {
                return false;
            };
            let Scope::Paths(paths) = scope else {
                panic!("ordinary writes have incremental scopes")
            };
            assert!(
                paths.iter().all(|change| change.path != "sample.generated"),
                "the current source excludes generated files"
            );
            paths.iter().any(|change| change.path == "this")
        });
        Ok(())
    }

    fn wait_for_pattern_change(
        monitor: &mut RepositoryMonitor,
        repo: &gix::Repository,
        metadata: bool,
        description: &str,
        mut done: impl FnMut(&Layout, &Outcome) -> bool,
    ) {
        let deadline = Instant::now() + TIMEOUT;
        let mut observed = false;
        loop {
            let out = monitor.service(Instant::now(), || gix::open_opts(repo.git_dir(), pattern_options()));
            assert!(
                out.errors.is_empty(),
                "pattern dependency maintenance succeeds: {:?}",
                out.errors
            );
            if !metadata {
                assert_worktree_only(&out.changes);
            }
            observed |= done(monitor.layout(), &out);
            // Finish queued delivery and watch verification before the next mutation,
            // without imposing a quiet interval after every positively observed change.
            if observed && monitor.next_timeout(Instant::now()) != Some(Duration::ZERO) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {description}; observed={observed}, changes={:?}, statistics={:?}, dependencies={:?}",
                out.changes,
                out.statistics,
                monitor.layout().dependencies
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn pattern_dependencies_detect_creation_and_refresh_ignore_aware_coverage() -> TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        for metadata in [false, true] {
            let fixture = writable_fixture("pattern-dependencies")?;
            let root = fixture.path().canonicalize()?;
            let _cwd = gix_testtools::set_current_dir(&root)?;
            let _env = gix_testtools::Env::new().set(
                "XDG_CONFIG_HOME",
                root.join("xdg").to_str().expect("UTF-8 fixture path"),
            );
            let repo = gix::open_opts(&root, pattern_options())?;
            let mut monitor = repo.monitor(Options {
                metadata,
                metadata_debounce: Duration::ZERO,
                ..Options::default()
            })?;
            let ignore = root.join(".git/patterns/nested/ignore");
            let attributes = root.join(".git/patterns/nested/attributes");
            let fallback_ignore = root.join("xdg/git/ignore");
            let fallback_attributes = root.join("xdg/git/attributes");
            assert!(
                !root.join(".git/patterns").exists()
                    && has_dependency(monitor.layout(), &fallback_ignore, DependencyKind::Ignore),
                "the fallback is initially selected while even the candidate's ancestor is absent"
            );
            let mut registered = false;
            let mut quiet_since = Instant::now();
            wait_for_pattern_change(&mut monitor, &repo, metadata, "initial registration", |_, out| {
                registered |= out.statistics.added != 0;
                if !out.changes.is_empty() || out.statistics.received != 0 {
                    quiet_since = Instant::now();
                }
                registered && quiet_since.elapsed() >= Duration::from_millis(500)
            });

            // Force the intermediate watch which slower, separately delivered directory
            // creation events can install. It must not inflate the final coverage count.
            std::fs::create_dir(root.join(".git/patterns"))?;
            let (mut added, mut removed) = (0, 0);
            wait_for_pattern_change(
                &mut monitor,
                &repo,
                metadata,
                "the intermediate candidate ancestor",
                |_, out| {
                    added += out.statistics.added;
                    removed += out.statistics.removed;
                    added == removed + 1
                },
            );
            std::fs::create_dir(root.join(".git/patterns/nested"))?;
            std::fs::write(&ignore, "# No ignored directories.\n")?;
            std::fs::write(&attributes, "* configured\n")?;
            wait_for_pattern_change(
                &mut monitor,
                &repo,
                metadata,
                "optional dependency selection and expanded coverage",
                |layout, out| {
                    added += out.statistics.added;
                    removed += out.statistics.removed;
                    added == removed + subtree_watch_count()
                        && has_dependency(layout, &ignore, DependencyKind::Ignore)
                        && !has_dependency(layout, &fallback_ignore, DependencyKind::Ignore)
                        && (!metadata
                            || (has_dependency(layout, &attributes, DependencyKind::Attributes)
                                && !has_dependency(layout, &fallback_attributes, DependencyKind::Attributes)))
                },
            );
            assert_eq!(
                added,
                removed + subtree_watch_count(),
                "replacing fallback and intermediate watches adds only ignored/ and ignored/deep/ to net coverage"
            );

            if metadata {
                std::fs::write(&attributes, "* updated\n")?;
                wait_for_pattern_change(
                    &mut monitor,
                    &repo,
                    metadata,
                    "classified configured attribute edit",
                    |_, out| out.changes.attributes,
                );
            }

            std::fs::write(&ignore, "ignored/\n")?;
            let (mut added, mut removed) = (0, 0);
            wait_for_pattern_change(
                &mut monitor,
                &repo,
                metadata,
                "ignoring an existing subtree",
                |_, out| {
                    added += out.statistics.added;
                    removed += out.statistics.removed;
                    removed == added + subtree_watch_count()
                },
            );
            assert_eq!(
                removed,
                added + subtree_watch_count(),
                "editing the selected ignore dependency removes the subtree subscriptions"
            );

            std::fs::write(&ignore, "# No ignored directories.\n")?;
            let (mut added, mut removed) = (0, 0);
            wait_for_pattern_change(
                &mut monitor,
                &repo,
                metadata,
                "unignoring an existing subtree",
                |_, out| {
                    added += out.statistics.added;
                    removed += out.statistics.removed;
                    added == removed + subtree_watch_count()
                },
            );
            assert_eq!(
                added,
                removed + subtree_watch_count(),
                "unignoring restores subtree coverage without changing the directory tree"
            );
            let file = root.join("ignored/deep/file");
            std::fs::write(&file, "covered after unignoring\n")?;
            let mut next_write = Instant::now() + Duration::from_millis(100);
            wait_for_pattern_change(
                &mut monitor,
                &repo,
                metadata,
                "a file event in the newly covered subtree",
                |_, out| {
                    if Instant::now() >= next_write {
                        std::fs::write(&file, "covered after unignoring\n")
                            .expect("the newly covered fixture file remains writable");
                        next_write = Instant::now() + Duration::from_millis(100);
                    }
                    matches!(&out.changes.worktree, Some(Scope::Paths(paths))
                        if paths.iter().any(|change| change.path == "ignored/deep/file"))
                },
            );

            std::fs::remove_file(&ignore)?;
            std::fs::remove_file(&attributes)?;
            let (mut added, mut removed) = (0, 0);
            wait_for_pattern_change(
                &mut monitor,
                &repo,
                metadata,
                "candidate removal restoring fallback dependencies and ignore rules",
                |layout, out| {
                    added += out.statistics.added;
                    removed += out.statistics.removed;
                    // Retain the candidate watch, add the fallback watch, and hide the subtree.
                    removed + 1 == added + subtree_watch_count()
                        && has_dependency(layout, &ignore, DependencyKind::Ignore)
                        && has_dependency(layout, &fallback_ignore, DependencyKind::Ignore)
                        && (!metadata
                            || (has_dependency(layout, &attributes, DependencyKind::Attributes)
                                && has_dependency(layout, &fallback_attributes, DependencyKind::Attributes)))
                },
            );
            assert_eq!(
                removed + 1,
                added + subtree_watch_count(),
                "fallback ignore rules hide the subtree again"
            );
            if metadata {
                std::fs::write(&fallback_attributes, "* resumed\n")?;
                wait_for_pattern_change(
                    &mut monitor,
                    &repo,
                    metadata,
                    "classified attribute edit after fallback resumption",
                    |_, out| out.changes.attributes,
                );
            }
        }
        Ok(())
    }

    fn drain_through(stream: &mut Watcher, fence: Fence) -> Vec<Event> {
        let mut events = Vec::new();
        loop {
            let batch = stream.drain(Budget {
                max_events: 1,
                max_bytes: 1,
            });
            assert!(
                batch.loss.is_none() && batch.error.is_none(),
                "covered writes preserve native delivery: {batch:?}"
            );
            assert_eq!(
                batch.generation, fence.generation,
                "the fence is consumed in its original coverage generation"
            );
            assert!(
                batch.events.len() <= 1,
                "the event budget is honored even through a fence"
            );
            events.extend(batch.events);
            if batch.sequence >= fence.sequence {
                return events;
            }
            assert!(
                batch.more,
                "all publications preceding the completed fence are ready to drain"
            );
        }
    }

    fn assert_file_event(events: &[Event], path: &Path) {
        assert!(
            events
                .iter()
                .any(|event| event.paths.iter().any(|candidate| candidate == path)
                    && matches!(event.path_kind, PathKind::File | PathKind::Any)
                    && matches!(event.kind, EventKind::Create | EventKind::Modify)),
            "the raw API exposes {}, preserving file or unknown native type hints: {events:?}",
            path.display()
        );
    }

    #[test]
    fn raw_watcher_fences_unfiltered_events_and_replaces_registration() -> TestResult {
        let fixture = writable_fixture("raw-stream")?;
        let repo = gix::open_opts(fixture.path().join("main"), crate::restricted())?;
        let root = repo.workdir().expect("the fixture has a worktree").canonicalize()?;
        let cookies = fixture.path().join("cookies").canonicalize()?;
        let replacement_path = fixture.path().join("replacement").canonicalize()?;
        let auxiliary = Watch {
            path: cookies.clone(),
            recursive: false,
        };
        let root_watch = Watch {
            path: root.clone(),
            recursive: true,
        };
        drop(repo);
        let mut stream = Watcher::new(Default::default())?;
        let batch = stream.drain(Budget::default());
        assert!(
            batch.events.is_empty() && batch.loss.is_none() && batch.error.is_none(),
            "construction and drain install no subscriptions: {batch:?}"
        );
        assert_eq!(
            stream.synchronize_at(&cookies, Instant::now() + TIMEOUT),
            Err(SynchronizeError::Unsupported),
            "a fence does not implicitly register the worktree or auxiliary paths"
        );
        stream.replace([root_watch.clone(), auxiliary.clone()])?;
        let initial = stream.drain(Budget {
            max_events: 0,
            max_bytes: 0,
        });
        assert_eq!(
            initial.loss,
            Some(Loss::WatchSetChanged),
            "even a zero budget reports the initial baseline requirement"
        );
        assert!(
            initial.error.is_none() && initial.events.is_empty(),
            "registration succeeds without draining events: {initial:?}"
        );
        let fence = match stream.synchronize_at(&cookies, Instant::now() + TIMEOUT) {
            Ok(fence) => fence,
            Err(SynchronizeError::Unsupported) => {
                eprintln!("skipping native fence assertions on a filesystem without synchronization support");
                return Ok(());
            }
            Err(error) => return Err(error.into()),
        };
        assert_eq!(
            fence.generation, initial.generation,
            "an external cookie fences this stream's existing generation"
        );
        drain_through(&mut stream, fence);

        let (send, wake) = mpsc::sync_channel(1);
        stream.set_waker(move || {
            let _ = send.try_send(());
        });
        while wake.try_recv().is_ok() {}
        let paths = [
            root.join("this"),
            root.join("untracked"),
            root.join("ignored/deep/file"),
            root.join("repo.git/this"),
            root.join("repo.git/.git/raw-notify"),
            root.join(".git/raw-notify"),
            cookies.join("auxiliary"),
        ];
        for path in &paths {
            std::fs::write(path, "raw change\n")?;
        }
        let directory = root.join("new-directory");
        std::fs::create_dir(&directory)?;
        wake.recv_timeout(TIMEOUT)
            .expect("native events wake the caller's event loop within the deadline");
        let fence = stream.synchronize_at(&cookies, Instant::now() + TIMEOUT)?;
        stream.replace([
            root_watch.clone(),
            auxiliary.clone(),
            auxiliary,
            Watch {
                path: root.clone(),
                recursive: false,
            },
        ])?;
        let repeated = stream.drain(Budget {
            max_events: 0,
            max_bytes: 0,
        });
        assert_eq!(
            repeated.generation, initial.generation,
            "repeating an equivalent watch set preserves generation"
        );
        assert!(
            repeated.loss.is_none() && repeated.error.is_none(),
            "duplicate and redundant registration does not report loss: {repeated:?}"
        );
        assert!(
            repeated.events.is_empty() && repeated.more,
            "a zero budget retains the fenced notifications for later draining"
        );
        let events = drain_through(&mut stream, fence);
        for path in &paths {
            assert_file_event(&events, path);
        }
        assert!(
            events
                .iter()
                .any(|event| event.paths.contains(&directory) && event.path_kind == PathKind::Directory),
            "raw events distinguish directory changes: {events:?}"
        );

        stream.replace([
            root_watch.clone(),
            Watch {
                path: replacement_path.clone(),
                recursive: false,
            },
        ])?;
        let changed = stream.drain(Budget::default());
        assert_eq!(
            changed.loss,
            Some(Loss::WatchSetChanged),
            "replacing the auxiliary set requests a new baseline"
        );
        assert!(
            changed.generation > fence.generation && changed.error.is_none(),
            "replacement advances generation without restarting history: {changed:?}"
        );
        assert_eq!(
            stream.synchronize_at(&cookies, Instant::now() + TIMEOUT),
            Err(SynchronizeError::Unsupported),
            "the previous auxiliary directory is no longer covered"
        );
        let auxiliary_file = replacement_path.join("replacement");
        std::fs::write(&auxiliary_file, "replacement coverage\n")?;
        std::fs::write(&paths[0], "worktree coverage retained\n")?;
        let fence = stream.synchronize_at(&replacement_path, Instant::now() + TIMEOUT)?;
        let events = drain_through(&mut stream, fence);
        assert_file_event(&events, &auxiliary_file);
        assert_file_event(&events, &paths[0]);

        stream.replace([root_watch])?;
        let removed = stream.drain(Budget::default());
        assert_eq!(
            removed.loss,
            Some(Loss::WatchSetChanged),
            "retaining only the root removes the last additional watch"
        );
        assert!(
            removed.generation > fence.generation && removed.error.is_none(),
            "removing coverage also advances generation: {removed:?}"
        );
        assert_eq!(
            stream.synchronize_at(&replacement_path, Instant::now() + TIMEOUT),
            Err(SynchronizeError::Unsupported),
            "removed auxiliary coverage cannot certify delivery"
        );
        let fence = stream.synchronize_at(&root, Instant::now() + TIMEOUT)?;
        drain_through(&mut stream, fence);
        Ok(())
    }
}

mod all_worktrees {
    use super::*;

    const FIXTURE: &str = "make_notify_worktrees.sh";

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn writable_fixture(ref_format: &str) -> TestResult<Option<gix_testtools::tempfile::TempDir>> {
        if ref_format == "files" {
            return Ok(Some(gix_testtools::scripted_fixture_writable(FIXTURE)?));
        }
        // Git introduced the reftable backend in 2.45; older versions still run the files cases.
        Ok(gix_testtools::scripted_fixture_writable_with_args_with_git_version(
            FIXTURE,
            [ref_format],
            gix_testtools::Creation::CopyFromReadOnly,
            |version| version >= (2, 45, 0),
        )?)
    }

    fn options(coverage: WorktreeCoverage) -> Options {
        Options {
            all_worktrees: true,
            worktree_coverage: Some(coverage),
            metadata_debounce: Duration::ZERO,
            retry_interval: Duration::from_millis(100),
            ..Options::default()
        }
    }

    fn service(monitor: &mut RepositoryMonitor, repo: &gix::Repository) -> Outcome {
        let out = monitor.service(Instant::now(), || gix::open_opts(repo.git_dir(), crate::restricted()));
        assert!(
            out.errors
                .iter()
                .all(|error| out.statistics.rescans != 0 && (error.is_conflict() || error.is_not_found())),
            "moved or removed roots may lose native coverage, but unrelated failures remain errors: {:?}",
            out.errors
        );
        out
    }

    #[test]
    fn manual_refresh_invalidates_every_checkout() -> TestResult {
        use gix::error::{ErrorExt, message};

        let fixture = gix_testtools::scripted_fixture_read_only(FIXTURE)?;
        let repo = gix::open_opts(fixture.join("main"), crate::restricted())?;
        let expected = Changes {
            references: true,
            index: true,
            configuration: true,
            ignores: true,
            attributes: true,
            operations: true,
            layout: true,
            worktree: Some(Scope::All),
        };
        for coverage in [WorktreeCoverage::All, WorktreeCoverage::ExcludeIgnoredFiles] {
            let mut monitor = repo.monitor(options(coverage))?;
            for _ in 0..2 {
                service(&mut monitor, &repo);
            }
            let layouts: Vec<_> = monitor.other_worktrees().cloned().collect();
            assert_eq!(layouts.len(), 2, "both additional checkouts are monitored");
            for fail in [false, true, true] {
                monitor.rescan();
                let out = monitor.service(Instant::now(), || {
                    if fail {
                        Err(message("deliberate all-worktree refresh failure").raise())
                    } else {
                        gix::open_opts(repo.git_dir(), crate::restricted())
                    }
                });
                assert_eq!(
                    out.errors.len(),
                    usize::from(fail),
                    "only failed rediscovery reports an error: {:?}",
                    out.errors
                );
                assert_eq!(
                    out.changes, expected,
                    "manual refresh invalidates the selected checkout"
                );
                assert_eq!(
                    out.other_worktrees.len(),
                    layouts.len(),
                    "every manual refresh invalidates all children, even after a previous maintenance failure"
                );
                for layout in &layouts {
                    let change = out
                        .other_worktrees
                        .iter()
                        .find(|change| change.git_dir == layout.git_dir)
                        .expect("each additional checkout receives a refresh invalidation");
                    assert_eq!(
                        Some(&change.worktree),
                        layout.worktree.as_ref(),
                        "refresh retains each checkout's identity"
                    );
                    assert_eq!(
                        change.kind,
                        WorktreeChange::Changed(expected.clone()),
                        "refresh invalidates all child caches without inventing lifecycle events"
                    );
                }
            }
        }
        Ok(())
    }

    #[test]
    fn deferred_registration_verifies_changes_between_discovery_and_installation() -> TestResult {
        use gix::notify::plumbing;

        let fixture = gix_testtools::scripted_fixture_writable(FIXTURE)?;
        let root = fixture.path().canonicalize()?;
        let repo = gix::open_opts(root.join("main"), crate::restricted())?;
        let nested = root.join("linked-b/ignored/deep");
        std::fs::write(nested.join(".git"), "gitdir: ../../../bare.git\n")?;
        let pool = plumbing::WatchPool::new(plumbing::Options {
            backend: plumbing::BackendMode::Poll,
            poll_interval: Duration::from_secs(60),
            ..Default::default()
        })?;
        let batch = pool.defer_registrations();
        let mut monitor = repo.monitor(Options {
            watch_pool: Some(batch.pool()),
            ..options(WorktreeCoverage::ExcludeIgnoredFiles)
        })?;
        let initial = service(&mut monitor, &repo);
        assert!(initial.errors.is_empty(), "{:?}", initial.errors);
        assert_eq!(initial.other_worktrees.len(), 2, "discovery precedes installation");
        assert!(
            !monitor.nested_repositories().any(|path| path == nested),
            "initially ignored"
        );
        std::fs::write(root.join("linked-b/.gitignore"), "")?;
        batch.finish()?;
        let verified = service(&mut monitor, &repo);
        assert!(verified.errors.is_empty(), "{:?}", verified.errors);
        assert!(
            monitor.nested_repositories().any(|path| path == nested),
            "verification discovers the newly visible checkout without a filesystem event"
        );
        Ok(())
    }

    #[test]
    fn pooled_worktrees_verify_the_initial_inventory_without_invalidating_the_baseline() -> TestResult {
        // Keep the native event stream isolated from concurrent writable copies of the fixture.
        let (fixture, ()) = gix_testtools::scripted_fixture_read_only_with_post(FIXTURE, 4, |_| Ok(()))?;
        for selected in ["linked-a", "main", "bare.git"] {
            let repo = gix::open_opts(fixture.join(selected), crate::restricted())?;
            let mut monitor = repo.monitor(Options {
                watch_pool: Some(gix::notify::plumbing::WatchPool::default()),
                ..options(WorktreeCoverage::ExcludeIgnoredFiles)
            })?;
            let initial = service(&mut monitor, &repo);
            assert!(initial.errors.is_empty(), "{:?}", initial.errors);
            assert_eq!(initial.other_worktrees.len(), 2, "both other checkouts get a baseline");
            assert_eq!(
                monitor.next_timeout(Instant::now()),
                Some(Duration::ZERO),
                "verify registration races"
            );
            let verified = service(&mut monitor, &repo);
            assert!(verified.errors.is_empty(), "{:?}", verified.errors);
            assert!(verified.changes.is_empty(), "{selected}: {:?}", verified.changes);
            assert!(
                verified.other_worktrees.is_empty(),
                "{selected}: {:?}",
                verified.other_worktrees
            );
            assert_eq!(monitor.coverage_status(), CoverageStatus::Healthy);
        }
        Ok(())
    }

    #[test]
    fn startup_is_selected_only_by_default_and_all_worktrees_requires_metadata() -> TestResult {
        assert!(
            !Options::default().all_worktrees,
            "monitoring other checkouts is opt-in"
        );
        for ref_format in ["files", "reftable"] {
            startup_with_ref_format(ref_format)?;
        }
        Ok(())
    }

    fn startup_with_ref_format(ref_format: &str) -> TestResult {
        let fixture = if ref_format == "files" {
            Some(gix_testtools::scripted_fixture_read_only(FIXTURE)?)
        } else {
            gix_testtools::scripted_fixture_read_only_with_args_with_git_version(FIXTURE, [ref_format], |version| {
                version >= (2, 45, 0)
            })?
        };
        let Some(fixture) = fixture else {
            return Ok(());
        };
        for (selected, others) in [
            ("main", &["linked-a", "linked-b"][..]),
            ("linked-a", &["main", "linked-b"][..]),
            ("bare.git", &["bare-a", "bare-b"][..]),
        ] {
            let repo = gix::open_opts(fixture.join(selected), crate::restricted())?;
            let mut monitor = repo.monitor(Options {
                metadata_debounce: Duration::ZERO,
                ..Options::default()
            })?;
            let primary = repo.worktree();
            let primary_id = primary.as_ref().map(gix::Worktree::id).transpose()?.flatten();
            assert_eq!(
                monitor.layout().worktree_id()?,
                primary_id,
                "the primary can be a linked checkout, the main checkout or a bare repository"
            );
            assert_eq!(
                monitor.worktree_by_id(primary_id)?,
                Some(monitor.layout()),
                "the primary layout is known before discovery"
            );
            let baseline = service(&mut monitor, &repo);
            assert!(
                baseline.other_worktrees.is_empty(),
                "default startup includes only {selected}"
            );
            assert_eq!(
                baseline.changes.worktree,
                if repo.is_bare() { None } else { Some(Scope::All) },
                "default startup requests a baseline only for the selected checkout"
            );

            let mut monitor = repo.monitor(options(WorktreeCoverage::ExcludeIgnoredFiles))?;
            let out = service(&mut monitor, &repo);
            assert_eq!(
                out.changes, baseline.changes,
                "the selected repository's baseline is unchanged"
            );
            assert_eq!(
                out.other_worktrees.len(),
                others.len(),
                "each other checkout gets one baseline"
            );
            for name in others {
                let other = gix::open_opts(fixture.join(name), crate::restricted())?;
                let git_dir = other.git_dir().canonicalize()?;
                let worktree = other
                    .workdir()
                    .expect("linked and main checkouts are non-bare")
                    .canonicalize()?;
                let change = out
                    .other_worktrees
                    .iter()
                    .find(|change| change.git_dir == git_dir)
                    .expect("the other checkout is identified by its private Git directory");
                let checkout = other.worktree().expect("additional layouts have a checkout");
                let id = checkout.id()?;
                assert_eq!(
                    change.worktree_id()?,
                    id,
                    "an additional checkout can be the main worktree when {selected} is linked"
                );
                let layout = monitor
                    .worktree_by_id(id)?
                    .expect("discovery installed this registration");
                assert_eq!(
                    layout.git_dir, git_dir,
                    "the ID resolves to the announced private Git directory"
                );
                assert_eq!(layout.worktree_id()?, id, "lookup round-trips the Git registration ID");
                assert_eq!(change.worktree, worktree, "the baseline identifies the checkout root");
                assert_eq!(
                    change.kind,
                    WorktreeChange::Added,
                    "initial discovery requests a full baseline, not an incremental invalidation"
                );
            }
            drop(monitor);
            for filter in [vec![], vec![repo.git_dir().to_owned()]] {
                let mut monitor = repo.monitor(Options {
                    worktree_filter: Some(filter),
                    ..options(WorktreeCoverage::ExcludeIgnoredFiles)
                })?;
                let filtered = service(&mut monitor, &repo);
                assert!(filtered.errors.is_empty(), "selected-only filtering succeeds");
                assert!(
                    filtered.other_worktrees.is_empty(),
                    "an empty filter or the primary Git directory selects no other checkouts"
                );
                assert_eq!(
                    monitor.other_worktrees().count(),
                    0,
                    "excluded checkouts have no monitor inventory"
                );
                assert_eq!(
                    filtered.changes, baseline.changes,
                    "the primary baseline is independent of the filter"
                );
            }
            let error = repo
                .monitor(Options {
                    metadata: false,
                    ..options(WorktreeCoverage::All)
                })
                .err()
                .expect("all-worktree discovery requires metadata monitoring");
            assert!(
                error.is_validation(),
                "incompatible options produce a validation error: {error:?}"
            );
        }
        Ok(())
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    mod native {
        use super::*;

        const TIMEOUT: Duration = Duration::from_secs(5);

        #[test]
        fn additional_paths_cover_missing_files_and_external_directory_descendants() -> TestResult {
            let Some(fixture) = writable_fixture("files")? else {
                return Ok(());
            };
            let repo = gix::open_opts(fixture.path().join("main"), crate::restricted())?;
            let missing = fixture.path().join("application/missing/state.lock");
            let directory = fixture.path().join("events");
            std::fs::create_dir_all(directory.join("nested"))?;
            let mut monitor = repo.monitor(Options {
                additional_paths: vec![
                    InvalidationPath {
                        id: InvalidationId(1),
                        path: missing.clone(),
                        changes: Changes {
                            operations: true,
                            ..Changes::default()
                        },
                    },
                    InvalidationPath {
                        id: InvalidationId(2),
                        path: directory.clone(),
                        changes: Changes {
                            attributes: true,
                            ..Changes::default()
                        },
                    },
                ],
                worktree_coverage: None,
                metadata_debounce: Duration::ZERO,
                ..Options::default()
            })?;
            wait_for_quiet(&mut monitor, &repo, "additional-path startup", |_| true);
            std::fs::create_dir_all(missing.parent().expect("the missing file has parents"))?;
            wait_for_quiet(&mut monitor, &repo, "missing-parent discovery", |out| {
                out.changes.operations && out.additional_invalidations.contains(&InvalidationId(1))
            });
            std::fs::write(&missing, b"application state")?;
            wait_for_quiet(&mut monitor, &repo, "additional lock-file creation", |out| {
                out.changes.operations && out.additional_invalidations.contains(&InvalidationId(1))
            });
            let replacement = missing.with_extension("replacement");
            std::fs::write(&replacement, b"replacement state")?;
            std::fs::rename(&replacement, &missing)?;
            wait_for_quiet(&mut monitor, &repo, "atomic application-state replacement", |out| {
                out.changes.operations && out.additional_invalidations.contains(&InvalidationId(1))
            });
            std::fs::write(directory.join("nested/event"), b"event")?;
            wait_for(&mut monitor, &repo, "external directory descendant", |out| {
                out.changes.attributes && out.additional_invalidations.contains(&InvalidationId(2))
            });
            Ok(())
        }

        #[test]
        fn application_only_write_reports_its_id_and_statistics_without_git_changes() -> TestResult {
            let Some(fixture) = writable_fixture("files")? else {
                return Ok(());
            };
            let repo = gix::open_opts(fixture.path().join("main"), crate::restricted())?;
            let path = fixture.path().join("application-state.lock");
            let mut monitor = repo.monitor(Options {
                metadata: false,
                worktree_coverage: None,
                additional_paths: vec![InvalidationPath {
                    id: InvalidationId(0),
                    path: path.clone(),
                    changes: Changes::default(),
                }],
                ..Options::default()
            })?;
            wait_for_quiet(&mut monitor, &repo, "application startup", |_| true);
            std::fs::write(path, b"state")?;
            let out = wait_for(&mut monitor, &repo, "ID-only write", |out| {
                out.additional_invalidations == [InvalidationId(0)]
            });
            assert!(out.changes.is_empty(), "the write only invalidates application state");
            assert!(out.statistics.received > 0, "the ID releases accumulated event counts");
            Ok(())
        }

        #[test]
        fn additional_paths_work_without_builtin_coverage_and_survive_rescan() -> TestResult {
            let Some(fixture) = writable_fixture("files")? else {
                return Ok(());
            };
            let repo = gix::open_opts(fixture.path().join("main"), crate::restricted())?;
            let path = fixture.path().join("application-state");
            let mut monitor = repo.monitor(Options {
                metadata: false,
                worktree_coverage: None,
                additional_paths: vec![InvalidationPath {
                    id: InvalidationId(1),
                    path: path.clone(),
                    changes: Changes {
                        operations: true,
                        worktree: Some(Scope::All),
                        ..Changes::default()
                    },
                }],
                metadata_debounce: Duration::ZERO,
                ..Options::default()
            })?;
            for rescan in [false, true] {
                if rescan {
                    monitor.rescan();
                }
                let out = monitor.service(Instant::now(), || {
                    panic!("additional paths do not need a repository opener")
                });
                assert!(
                    out.errors.is_empty(),
                    "additional-path coverage succeeds: {:?}",
                    out.errors
                );
                assert_eq!(out.additional_invalidations, [InvalidationId(1)]);
                assert_worktree_only(&out.changes);
                assert_eq!(
                    out.changes.worktree,
                    Some(Scope::All),
                    "startup and rescan preserve custom invalidations"
                );
            }
            wait_for_quiet(&mut monitor, &repo, "additional-only startup", |_| true);
            std::fs::write(path, b"state")?;
            let out = wait_for(&mut monitor, &repo, "additional-only write", |out| {
                out.changes.worktree.is_some() && out.additional_invalidations == [InvalidationId(1)]
            });
            assert_worktree_only(&out.changes);
            Ok(())
        }

        #[test]
        fn worktree_filter_reduces_native_coverage_and_skips_excluded_indexes() -> TestResult {
            let Some(fixture) = writable_fixture("files")? else {
                return Ok(());
            };
            for (selected, included_name, excluded) in [
                ("main", "linked-a", "linked-b"),
                ("linked-b", "linked-a", "main"),
                ("linked-b", "main", "linked-a"),
                ("bare.git", "bare-a", "bare-b"),
            ] {
                let repo = gix::open_opts(fixture.path().join(selected), crate::restricted())?;
                let included = gix::open_opts(fixture.path().join(included_name), crate::restricted())?;
                let excluded = gix::open_opts(fixture.path().join(excluded), crate::restricted())?;
                let filter_key = if included_name == "main" {
                    repo.common_dir()
                } else {
                    included.git_dir()
                };
                let mut all = repo.monitor(options(WorktreeCoverage::ExcludeIgnoredFiles))?;
                let all_baseline = service(&mut all, &repo);
                assert!(all_baseline.errors.is_empty(), "unfiltered coverage succeeds");
                drop(all);
                let filtered_options = Options {
                    worktree_filter: Some(vec![filter_key.to_owned()]),
                    ..options(WorktreeCoverage::ExcludeIgnoredFiles)
                };
                let mut filtered = repo.monitor(filtered_options.clone())?;
                let baseline = service(&mut filtered, &repo);
                assert!(baseline.errors.is_empty(), "filtered coverage succeeds");
                assert_eq!(
                    baseline.other_worktrees.len(),
                    1,
                    "only the included checkout gets a baseline"
                );
                assert_eq!(
                    baseline.other_worktrees[0].git_dir,
                    included.git_dir().canonicalize()?,
                    "each checkout's Git directory selects it, including the common directory for main"
                );
                assert!(
                    baseline.statistics.added < all_baseline.statistics.added,
                    "filtering reduces native registration, rather than filtering outcomes"
                );
                if included_name == "main" {
                    file_change(&mut filtered, &repo, &included, "tracked/file")?;
                }
                drop(filtered);

                let index = excluded.index_path();
                let contents = std::fs::read(&index)?;
                std::fs::write(&index, b"invalid index")?;
                let mut filtered = repo.monitor(filtered_options)?;
                assert!(
                    service(&mut filtered, &repo).errors.is_empty(),
                    "excluded indexes are never processed"
                );
                std::fs::write(index, contents)?;
            }
            Ok(())
        }

        fn wait_for(
            monitor: &mut RepositoryMonitor,
            repo: &gix::Repository,
            description: &str,
            mut done: impl FnMut(&Outcome) -> bool,
        ) -> Outcome {
            let deadline = Instant::now() + TIMEOUT;
            loop {
                let out = service(monitor, repo);
                if done(&out) {
                    return out;
                }
                assert!(
                    Instant::now() < deadline,
                    "timed out waiting for {description}; selected: {:?}, others: {:?}, statistics: {:?}",
                    out.changes,
                    out.other_worktrees,
                    out.statistics
                );
                std::thread::sleep(Duration::from_millis(10));
            }
        }

        fn wait_for_quiet(
            monitor: &mut RepositoryMonitor,
            repo: &gix::Repository,
            description: &str,
            mut done: impl FnMut(&Outcome) -> bool,
        ) {
            let deadline = Instant::now() + TIMEOUT;
            let mut quiet_since = Instant::now();
            let mut observed = false;
            loop {
                let out = service(monitor, repo);
                observed |= done(&out);
                if !out.changes.is_empty()
                    || !out.additional_invalidations.is_empty()
                    || !out.other_worktrees.is_empty()
                    || out.statistics.received != 0
                    || out.statistics.rescans != 0
                    || out.statistics.added != 0
                    || out.statistics.removed != 0
                {
                    quiet_since = Instant::now();
                }
                if observed && quiet_since.elapsed() >= Duration::from_millis(500) {
                    return;
                }
                assert!(
                    Instant::now() < deadline,
                    "timed out waiting for {description} and quiet delivery (observed={observed}); selected: {:?}, others: {:?}, statistics: {:?}",
                    out.changes,
                    out.other_worktrees,
                    out.statistics
                );
                std::thread::sleep(Duration::from_millis(10));
            }
        }

        fn changed(change: &gix::notify::WorktreeChanges) -> &Changes {
            let WorktreeChange::Changed(changes) = &change.kind else {
                panic!("ordinary invalidations must not publish a lifecycle transition: {change:?}");
            };
            changes
        }

        fn file_change(
            monitor: &mut RepositoryMonitor,
            repo: &gix::Repository,
            other: &gix::Repository,
            relative: &str,
        ) -> TestResult {
            let git_dir = other.git_dir().canonicalize()?;
            let worktree = other
                .workdir()
                .expect("the observed repository has a checkout")
                .canonicalize()?;
            wait_for_quiet(monitor, repo, "previous startup and metadata delivery", |_| true);
            let deadline = Instant::now() + TIMEOUT;
            let mut next_write = Instant::now();
            let mut writes = 0;
            loop {
                // Startup or inventory replacement may initially broaden a file event to All.
                // Repeat the write until native delivery proves the literal checkout-relative scope.
                if Instant::now() >= next_write {
                    writes += 1;
                    std::fs::write(
                        worktree.join(relative),
                        format!("{}: write {writes}\n", repo.git_dir().display()),
                    )?;
                    next_write = Instant::now() + Duration::from_millis(100);
                }
                let out = service(monitor, repo);
                if out.other_worktrees.iter().any(|change| change.git_dir == git_dir
                    && change.worktree == worktree
                    && matches!(&changed(change).worktree, Some(Scope::Paths(paths)) if paths.iter().any(|change| change.path == relative))) {
                    assert_eq!(out.changes.worktree, None, "another checkout's file does not invalidate the selected checkout");
                    return Ok(());
                }
                assert!(
                    Instant::now() < deadline,
                    "expected {relative} relative to {} after {writes} writes; others: {:?}",
                    worktree.display(),
                    out.other_worktrees
                );
                std::thread::sleep(Duration::from_millis(10));
            }
        }

        #[test]
        fn reftable_metadata_only_shared_references_notify_through_native_events() -> TestResult {
            let Some(fixture) = writable_fixture("reftable")? else {
                return Ok(());
            };
            for selected in ["main", "linked-a", "bare.git"] {
                let root = fixture.path().join(selected);
                let repo = gix::open_opts(&root, crate::restricted())?;
                assert!(
                    repo.common_dir().join("reftable/tables.list").is_file(),
                    "the selected repository, including the bare clone, uses a real reftable stack"
                );
                let mut monitor = repo.monitor(Options {
                    worktree_coverage: None,
                    all_worktrees: false,
                    ..options(WorktreeCoverage::All)
                })?;
                wait_for_quiet(&mut monitor, &repo, "metadata-only startup", |_| true);

                // Resolve and mutate references through Git: gix can open reftable repositories,
                // but does not yet implement reading their HEAD or editing their reference store.
                gix_testtools::git(&root, &format!("update-ref refs/heads/notify-{selected} HEAD"))?;
                wait_for_quiet(&mut monitor, &repo, "a shared reftable reference change", |out| {
                    assert_eq!(out.changes.worktree, None, "metadata-only means no checkout scope");
                    assert!(
                        !out.changes.index,
                        "metadata-only does not invalidate an unwatched index"
                    );
                    assert!(out.other_worktrees.is_empty(), "other checkouts were not requested");
                    out.changes.references
                });
            }
            Ok(())
        }

        #[test]
        fn reftable_private_heads_and_shared_references_are_routed_through_native_events() -> TestResult {
            for selected in ["main", "linked-a"] {
                let Some(fixture) = writable_fixture("reftable")? else {
                    return Ok(());
                };
                let repo = gix::open_opts(fixture.path().join(selected), crate::restricted())?;
                let main_git_dir = repo.common_dir().canonicalize()?;
                let mut monitor = repo.monitor(options(WorktreeCoverage::ExcludeIgnoredFiles))?;
                wait_for_quiet(&mut monitor, &repo, "all-worktree startup", |_| true);

                for name in ["main", "linked-a", "linked-b"] {
                    let root = fixture.path().join(name);
                    let other = gix::open_opts(&root, crate::restricted())?;
                    let git_dir = other.git_dir().canonicalize()?;
                    assert!(
                        git_dir.join("reftable/tables.list").is_file(),
                        "each checkout has a native stack for its private HEAD"
                    );
                    gix_testtools::git(&root, "symbolic-ref HEAD refs/heads/notify-head")?;
                    let mut private = (false, false, false);
                    let mut shared = false;
                    wait_for_quiet(&mut monitor, &repo, &format!("{name}'s private reftable HEAD"), |out| {
                        shared |= out.changes.references;
                        if name != selected {
                            assert!(
                                !out.changes.operations,
                                "another checkout's HEAD is not selected operation state"
                            );
                            // Foreign HEAD changes may also invalidate aggregate reference/layout
                            // views; those hints do not claim that selected private state changed.
                        } else {
                            private.0 |= out.changes.references;
                            private.1 |= out.changes.configuration;
                            private.2 |= out.changes.operations;
                        }
                        for change in &out.other_worktrees {
                            let changes = changed(change);
                            if change.git_dir == git_dir {
                                private.0 |= changes.references;
                                private.1 |= changes.configuration;
                                private.2 |= changes.operations;
                            } else {
                                assert!(
                                    !changes.operations,
                                    "private operation flags are not broadcast to sibling checkouts: {change:?}"
                                );
                            }
                        }
                        private == (true, true, true) && (name != "main" || shared)
                    });
                }

                // A linked writer still stores shared refs in COMMON/reftable, which also holds
                // the main checkout's private refs. Only the main may gain operation flags.
                gix_testtools::git(
                    fixture.path().join("linked-b"),
                    "update-ref refs/heads/notify-shared HEAD",
                )?;
                let mut shared = false;
                let mut main_private = (false, false, false);
                wait_for_quiet(&mut monitor, &repo, "shared refs in the main reftable stack", |out| {
                    shared |= out.changes.references;
                    if selected == "main" {
                        main_private.0 |= out.changes.references;
                        main_private.1 |= out.changes.configuration;
                        main_private.2 |= out.changes.operations;
                    } else {
                        assert!(
                            !out.changes.operations,
                            "a shared ref is not linked private operation state"
                        );
                    }
                    for change in &out.other_worktrees {
                        let changes = changed(change);
                        if change.git_dir == main_git_dir {
                            main_private.0 |= changes.references;
                            main_private.1 |= changes.configuration;
                            main_private.2 |= changes.operations;
                        } else {
                            assert!(
                                !changes.operations,
                                "shared reftable events do not broadcast private operation flags: {change:?}"
                            );
                        }
                    }
                    shared && main_private == (true, true, true)
                });
            }
            Ok(())
        }

        #[test]
        fn metadata_only_mode_keeps_private_operations_and_membership_live() -> TestResult {
            for coverage in [None, Some(WorktreeCoverage::ExcludeIgnoredFiles)] {
                let Some(fixture) = writable_fixture("files")? else {
                    return Ok(());
                };
                let repo = gix::open_opts(fixture.path().join("linked-a"), crate::restricted())?;
                let mut monitor = repo.monitor(Options {
                    worktree_coverage: coverage,
                    checkout_filter: Some(vec![]),
                    ..options(WorktreeCoverage::ExcludeIgnoredFiles)
                })?;
                wait_for_quiet(&mut monitor, &repo, "metadata-only startup", |_| true);
                for name in ["main", "linked-b"] {
                    let other = gix::open_opts(fixture.path().join(name), crate::restricted())?;
                    let git_dir = other.git_dir().canonicalize()?;
                    std::fs::write(
                        git_dir.join("MERGE_MSG"),
                        "metadata-only operation state
",
                    )?;
                    wait_for_quiet(
                        &mut monitor,
                        &repo,
                        "private metadata without checkout coverage",
                        |out| {
                            assert!(
                                !out.changes.operations,
                                "other operation state is not assigned to the coordinator"
                            );
                            out.other_worktrees
                                .iter()
                                .any(|change| change.git_dir == git_dir && changed(change).operations)
                        },
                    );
                }
                let output = gix_testtools::git_command(repo.workdir().expect("linked checkout"))
                    .args(["worktree", "add", "--detach", "../metadata-new", "HEAD"])
                    .output()?;
                assert!(
                    output.status.success(),
                    "Git adds a checkout while status coverage is suspended: {output:?}"
                );
                wait_for(&mut monitor, &repo, "new metadata-only checkout membership", |out| {
                    out.other_worktrees.iter().any(|change| {
                        change.worktree.ends_with("metadata-new") && matches!(change.kind, WorktreeChange::Added)
                    })
                });
                assert_eq!(
                    monitor.other_worktrees().count(),
                    3,
                    "metadata-only membership discovers new checkouts"
                );
            }
            Ok(())
        }

        #[test]
        fn linked_checkouts_filter_the_same_filename_with_their_own_rules() -> TestResult {
            let Some(fixture) = writable_fixture("files")? else {
                return Ok(());
            };
            let main = gix::open_opts(fixture.path().join("main"), crate::restricted())?;
            let a = fixture.path().join("linked-a");
            let b = fixture.path().join("linked-b");
            std::fs::write(a.join(".gitignore"), "output.log\n")?;
            let mut monitor = main.monitor(options(WorktreeCoverage::ExcludeIgnoredFiles))?;
            wait_for_quiet(&mut monitor, &main, "checkout registration", |_| true);
            std::fs::write(a.join("output.log"), "ignored in A\n")?;
            std::fs::write(b.join("output.log"), "visible in B\n")?;
            let visible = b.canonicalize()?;
            wait_for_quiet(&mut monitor, &main, "B's visible file", |out| {
                let mut seen = false;
                for other in &out.other_worktrees {
                    if let Some(scope) = &changed(other).worktree {
                        assert_eq!(
                            other.worktree, visible,
                            "the ignored file in A never invalidates its checkout"
                        );
                        seen |= matches!(scope, Scope::Paths(paths) if paths.iter().any(|change| change.path == "output.log"));
                    }
                }
                seen
            });
            Ok(())
        }

        #[test]
        fn files_and_private_metadata_are_routed_from_main_and_linked_checkouts() -> TestResult {
            for ref_format in ["files", "reftable"] {
                files_and_private_metadata_with_ref_format(ref_format)?;
            }
            Ok(())
        }

        fn files_and_private_metadata_with_ref_format(ref_format: &str) -> TestResult {
            let Some(fixture) = writable_fixture(ref_format)? else {
                return Ok(());
            };
            for selected in ["main", "linked-a"] {
                let repo = gix::open_opts(fixture.path().join(selected), crate::restricted())?;
                let mut monitor = repo.monitor(options(WorktreeCoverage::ExcludeIgnoredFiles))?;
                service(&mut monitor, &repo);
                service(&mut monitor, &repo);
                for name in ["main", "linked-a", "linked-b"]
                    .into_iter()
                    .filter(|name| *name != selected)
                {
                    let other = gix::open_opts(fixture.path().join(name), crate::restricted())?;
                    let git_dir = other.git_dir().canonicalize()?;
                    file_change(&mut monitor, &repo, &other, "tracked/file")?;

                    let output = gix_testtools::git_command(other.workdir().expect("fixture checkout"))
                        .args(["add", "--", "tracked/file"])
                        .output()?;
                    assert!(
                        output.status.success(),
                        "Git updates only {name}'s private index: {output:?}"
                    );
                    let out = wait_for(&mut monitor, &repo, "the other checkout's index", |out| {
                        out.other_worktrees
                            .iter()
                            .any(|change| change.git_dir == git_dir && changed(change).index)
                    });
                    assert!(!out.changes.index, "the selected index is not another checkout's index");
                    assert!(
                        out.other_worktrees
                            .iter()
                            .filter(|change| change.git_dir != git_dir)
                            .all(|change| !changed(change).index),
                        "index invalidation is not broadcast to sibling checkouts"
                    );

                    std::fs::write(git_dir.join("MERGE_MSG"), "operation state in one checkout\n")?;
                    let out = wait_for(&mut monitor, &repo, "the other checkout's operation state", |out| {
                        out.other_worktrees
                            .iter()
                            .any(|change| change.git_dir == git_dir && changed(change).operations)
                    });
                    assert!(
                        !out.changes.operations,
                        "private operation state does not belong to the selected checkout"
                    );
                    assert!(
                        out.other_worktrees
                            .iter()
                            .filter(|change| change.git_dir != git_dir)
                            .all(|change| !changed(change).operations),
                        "operation invalidation is not broadcast to sibling checkouts"
                    );
                }
            }
            Ok(())
        }

        #[test]
        fn added_moved_and_removed_worktrees_reconcile_through_native_events() -> TestResult {
            for ref_format in ["files", "reftable"] {
                added_moved_and_removed_with_ref_format(ref_format)?;
            }
            Ok(())
        }

        fn added_moved_and_removed_with_ref_format(ref_format: &str) -> TestResult {
            let Some(fixture) = writable_fixture(ref_format)? else {
                return Ok(());
            };
            let main = fixture.path().join("main");
            let repo = gix::open_opts(&main, crate::restricted())?;
            let mut monitor = repo.monitor(options(WorktreeCoverage::All))?;
            service(&mut monitor, &repo);
            service(&mut monitor, &repo);

            let added = fixture.path().join("added");
            let output = gix_testtools::git_command(&main)
                .args(["worktree", "add", "--detach"])
                .arg(&added)
                .arg("HEAD")
                .output()?;
            assert!(
                output.status.success(),
                "Git registers a new sibling checkout: {output:?}"
            );
            let other = gix::open_opts(&added, crate::restricted())?;
            let git_dir = other.git_dir().canonicalize()?;
            let added = added.canonicalize()?;
            let checkout = other.worktree().expect("Git created a linked checkout");
            let id = checkout.id()?.expect("a linked checkout has a registration ID");
            wait_for(&mut monitor, &repo, "a new checkout baseline", |out| {
                out.other_worktrees.iter().any(|change| {
                    change.git_dir == git_dir && change.worktree == added && change.kind == WorktreeChange::Added
                })
            });
            file_change(&mut monitor, &repo, &other, "tracked/file")?;

            let moved = fixture.path().join("moved");
            let output = gix_testtools::git_command(&main)
                .args(["worktree", "move"])
                .arg(&added)
                .arg(&moved)
                .output()?;
            assert!(
                output.status.success(),
                "Git moves the checkout without changing its private Git directory: {output:?}"
            );
            let moved = moved.canonicalize()?;
            wait_for(&mut monitor, &repo, "the moved checkout baseline", |out| {
                let mut observed = false;
                for change in out.other_worktrees.iter().filter(|change| change.git_dir == git_dir) {
                    match &change.kind {
                        WorktreeChange::Moved { previous_worktree } => {
                            assert_eq!(
                                previous_worktree, &added,
                                "movement explicitly retires the previous checkout path"
                            );
                            assert_eq!(
                                change.worktree, moved,
                                "movement requires a full baseline at the new checkout path"
                            );
                            assert_eq!(
                                change.worktree_id().expect("the fixture ID is representable"),
                                Some(id),
                                "moving a checkout preserves its registration ID"
                            );
                            observed = true;
                        }
                        WorktreeChange::Changed(_) => {}
                        _ => panic!("moving one registration must not appear as removal or new discovery: {change:?}"),
                    }
                }
                observed
            });
            assert_eq!(
                monitor
                    .worktree_by_id(Some(id))?
                    .and_then(|layout| layout.worktree.as_ref()),
                Some(&moved),
                "the original ID resolves to the new checkout location"
            );
            let other = gix::open_opts(&moved, crate::restricted())?;
            file_change(&mut monitor, &repo, &other, "tracked/file")?;

            let output = gix_testtools::git_command(&main)
                .args(["worktree", "remove", "--force"])
                .arg(&moved)
                .output()?;
            assert!(
                output.status.success(),
                "Git removes the deliberately modified disposable checkout: {output:?}"
            );
            let mut removed = 0;
            let mut tombstone = false;
            wait_for(
                &mut monitor,
                &repo,
                "the removed checkout and its registrations",
                |out| {
                    removed += out.statistics.removed;
                    tombstone |= out.other_worktrees.iter().any(|change| {
                        change.git_dir == git_dir
                            && change.worktree == moved
                            && change.kind == WorktreeChange::Removed
                            && change
                                .worktree_id()
                                .expect("removal retains the ID without filesystem access")
                                == Some(id)
                    });
                    tombstone && removed > 0
                },
            );
            assert!(
                !moved.exists() && !git_dir.exists(),
                "both checkout and private metadata were removed"
            );
            assert!(
                monitor.worktree_by_id(Some(id))?.is_none(),
                "the removal event outlives its registration in the monitor inventory"
            );
            Ok(())
        }

        #[test]
        fn bare_main_covers_other_checkouts_with_all_and_ignore_aware_coverage() -> TestResult {
            for ref_format in ["files", "reftable"] {
                bare_main_with_ref_format(ref_format)?;
            }
            Ok(())
        }

        fn bare_main_with_ref_format(ref_format: &str) -> TestResult {
            let Some(fixture) = writable_fixture(ref_format)? else {
                return Ok(());
            };
            let repo = gix::open_opts(fixture.path().join("bare.git"), crate::restricted())?;
            let other = gix::open_opts(fixture.path().join("bare-a"), crate::restricted())?;
            let git_dir = other.git_dir().canonicalize()?;
            let worktree = other.workdir().expect("the bare main has a linked checkout");
            for coverage in [WorktreeCoverage::All, WorktreeCoverage::ExcludeIgnoredFiles] {
                let mut monitor = repo.monitor(options(coverage))?;
                let baseline = service(&mut monitor, &repo);
                assert_eq!(
                    baseline.changes.worktree, None,
                    "the bare main has no checkout to invalidate"
                );
                assert_eq!(
                    baseline.other_worktrees.len(),
                    2,
                    "both linked checkouts receive coverage"
                );
                service(&mut monitor, &repo);
                if coverage == WorktreeCoverage::ExcludeIgnoredFiles {
                    std::fs::write(worktree.join(".gitignore"), "# Expose the existing ignored subtree.\n")?;
                    let mut added = 0;
                    let mut ignores = false;
                    wait_for(
                        &mut monitor,
                        &repo,
                        "the other checkout's expanded ignore-aware inventory",
                        |out| {
                            added += out.statistics.added;
                            ignores |= out
                                .other_worktrees
                                .iter()
                                .any(|change| change.git_dir == git_dir && changed(change).ignores);
                            ignores && added >= subtree_watch_count()
                        },
                    );
                    assert_eq!(
                        added,
                        subtree_watch_count(),
                        "only this checkout gains subtree coverage for ignored/"
                    );
                }
                // All observes this still-ignored path; ExcludeIgnoredFiles observes it after inventory growth.
                file_change(&mut monitor, &repo, &other, "ignored/deep/file")?;
            }
            Ok(())
        }
    }
}
