use gix_error::TestResult;

use super::*;

#[test]
fn dependency_classifier_ignores_unrelated_metadata() {
    let mut layout = layout();
    layout.dependencies.push(Dependency {
        path: "/repo/.git/includes/missing/config".into(),
        kind: DependencyKind::Configuration,
    });
    layout.dependencies.push(Dependency {
        path: "/repo/.git/info/exclude".into(),
        kind: DependencyKind::Ignore,
    });
    for path in [
        ".git/config",
        ".git/config.worktree",
        ".git/commondir",
        ".git/gitdir",
        ".git/includes",
        ".git/includes/missing/config",
        ".git/info/exclude",
        ".git",
    ] {
        let (changes, refresh) = classify_dependencies(&Path::new("/repo").join(path), &layout, false);
        assert!(refresh, "{path} can change ignore-aware directory coverage");
        assert_eq!(
            changes.worktree,
            Some(Scope::All),
            "{path} invalidates worktree selection"
        );
    }
    for path in [
        "HEAD",
        "refs",
        "refs/heads/main",
        "rebase-merge",
        "worktrees",
        "worktrees/other/HEAD",
        "info/attributes",
        "logs/HEAD",
        "FETCH_HEAD",
    ] {
        assert_eq!(
            classify_dependencies(&layout.git_dir.join(path), &layout, false),
            (Changes::default(), false),
            "{path} neither publishes metadata nor schedules an unrelated inventory refresh"
        );
    }
}

#[test]
fn all_coverage_classifies_literal_paths_without_inventory() {
    let mut monitor = monitor();
    monitor.options.metadata = false;
    monitor.options.worktree_coverage = Some(WorktreeCoverage::All);
    monitor.layout.common_dir = "/repo/admin".into();
    monitor.layout.index = "/repo/selected-index".into();
    let now = Instant::now();
    let paths = [
        "ignored/deep/file",
        "nested/inside/file",
        "src/.gitignore",
        "src/.gitattributes",
        ".gitmodules",
        "selected-index",
        "selected-index.lock",
    ];
    for path in paths {
        monitor.observe(&modified(Path::new("/repo").join(path)), true, now);
    }
    for path in [
        ".git/index",
        ".git/config",
        "nested/.git/HEAD",
        "nested/.git",
        "admin/refs/main",
    ] {
        monitor.observe(&modified(Path::new("/repo").join(path)), true, now);
    }
    monitor.observe(
        &event("/repo/new-directory", EventKind::Create, PathKind::Directory),
        true,
        now,
    );
    let mut expected: Vec<_> = paths
        .into_iter()
        .map(|path| path_change(path, EventKind::Modify, PathKind::File))
        .collect();
    expected.push(path_change("new-directory", EventKind::Create, PathKind::Directory));
    assert_eq!(
        monitor.pending_worktree.immediate,
        Changes {
            worktree: Some(Scope::Paths(expected)),
            ..Changes::default()
        },
        "all coverage includes ignored and nested content but excludes all administrative paths"
    );
    assert!(
        !monitor.inventory_dirty && !monitor.index_dirty && monitor.maintenance.is_none(),
        "recursive native coverage needs no index/ignore inventory for changed files or new directories"
    );
}

#[test]
fn all_coverage_reports_nested_git_topology_without_administrative_contents() {
    let now = Instant::now();
    for metadata in [false, true] {
        for (path, parent, ignore_case) in [
            ("nested/.git", "nested", false),
            ("project/nested/.git", "project/nested", false),
            ("nested/.GIT", "nested", true),
        ] {
            for kind in [EventKind::Create, EventKind::Remove, EventKind::Rename, EventKind::Any] {
                for path_kind in [PathKind::File, PathKind::Directory, PathKind::Any] {
                    let mut monitor = monitor();
                    monitor.options.metadata = metadata;
                    monitor.options.worktree_coverage = Some(WorktreeCoverage::All);
                    monitor.ignore_case = ignore_case;
                    monitor.observe(&event(Path::new("/repo").join(path), kind, path_kind), true, now);
                    assert_eq!(
                        monitor.take_changes(now).worktree,
                        Some(Scope::Paths(vec![path_change(
                            parent,
                            EventKind::Any,
                            PathKind::Directory
                        )])),
                        "{kind:?} of {path} changes the containing repository's topology"
                    );
                    assert!(
                        !monitor.inventory_dirty && !monitor.index_dirty && monitor.maintenance.is_none(),
                        "recursive coverage observes topology without rebuilding an ignore inventory"
                    );
                }
            }
        }
        for path in [".git", ".git/HEAD", "nested/.git/HEAD", "nested/.git/deeper/.git"] {
            for kind in [EventKind::Create, EventKind::Remove, EventKind::Rename] {
                let mut monitor = monitor();
                monitor.options.metadata = metadata;
                monitor.options.worktree_coverage = Some(WorktreeCoverage::All);
                monitor.observe(&event(Path::new("/repo").join(path), kind, PathKind::Any), true, now);
                assert!(
                    monitor.take_changes(now).is_empty(),
                    "administrative events inside {path} do not become worktree content"
                );
            }
        }
    }
}

#[test]
fn worktree_only_failures_and_manual_refresh_publish_no_metadata() {
    for manual_refresh in [false, true] {
        let now = Instant::now();
        let mut monitor = monitor();
        monitor.options.metadata = false;
        if manual_refresh {
            monitor.rescan();
        } else {
            monitor.coverage_lost(false, now);
            monitor.coverage_lost(true, now);
        }
        let outcome = monitor.service(Instant::now(), || Err(message("unavailable repository").raise()));
        assert_eq!(
            outcome.changes,
            Changes {
                worktree: Some(Scope::All),
                ..Changes::default()
            },
            "loss, manual refresh and recovery errors never publish metadata in worktree-only mode"
        );
        assert_eq!(
            outcome.errors.len(),
            1,
            "filtering metadata does not discard diagnostics"
        );
    }
}

#[test]
fn disabling_worktree_only_releases_dependency_state() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only("make_notify_repo.sh")?;
    let repo = open(&fixture.join("unignored"))?;
    let mut monitor = monitor();
    monitor.options.metadata = false;
    monitor.metadata.watcher = Some(plumbing::Watcher::new(plumbing::Options::default())?);
    monitor.worktree.watcher = Some(plumbing::Watcher::new(plumbing::Options::default())?);
    let options = Options {
        worktree_coverage: None,
        ..monitor.options().clone()
    };
    drop(monitor);
    let mut monitor = repo.monitor(options)?;
    monitor.rescan();
    let now = Instant::now();
    assert!(
        monitor
            .service(now, || panic!("disabled monitoring must not reopen"))
            .changes
            .is_empty(),
        "neither domain publishes when both selections are disabled"
    );
    assert!(
        monitor.metadata.watcher.is_none() && monitor.worktree.watcher.is_none(),
        "disabling worktree-only monitoring also releases internal dependencies"
    );
    assert_eq!(
        monitor.next_timeout(now),
        None,
        "disabled monitoring needs no maintenance wakeups"
    );
    Ok(())
}

#[test]
fn metadata_debounce_has_a_maximum_latency() {
    let now = Instant::now();
    let options = Options::default();
    let mut pending = Pending::default();
    let references = || Changes {
        references: true,
        ..Changes::default()
    };
    pending.add(references(), now, &options, false);
    pending.add(references(), now + Duration::from_millis(90), &options, false);
    pending.add(references(), now + Duration::from_millis(180), &options, false);
    assert!(
        pending.take_due(now + Duration::from_millis(249)).changes.is_empty(),
        "a continuing burst remains pending before its maximum age"
    );
    assert!(
        pending.take_due(now + Duration::from_millis(250)).changes.references,
        "continuous events cannot postpone publication indefinitely"
    );
}

#[test]
fn worktree_batches_publish_the_first_change_and_keep_a_fixed_deadline() {
    let mut monitor = monitor();
    let interval = Duration::from_millis(60);
    monitor.options.worktree_batch_interval = interval;
    monitor.options.metadata_debounce = Duration::ZERO;
    let now = Instant::now();
    let before_deadline = now + Duration::from_millis(59);
    let deadline = now + interval;
    let observe = |monitor: &mut RepositoryMonitor, path, at| monitor.observe(&modified(path), true, at);
    let file = |path| path_change(path, EventKind::Modify, PathKind::File);

    monitor.pending_worktree.invalidate_all();
    assert_eq!(
        monitor.take_changes(now),
        Changes::worktree_all(),
        "startup is immediate"
    );
    observe(&mut monitor, "/repo/src/first", now);
    assert_eq!(
        monitor.take_changes(now).worktree,
        Some(Scope::Paths(vec![file("src/first")])),
        "the first edit after startup publishes immediately"
    );
    assert_eq!(monitor.next_timeout(now), None, "an empty window needs no wakeup");

    let index_at = now + Duration::from_millis(1);
    monitor.observe_index(&modified("/repo/.git/index"), index_at);
    assert_eq!(
        monitor.take_changes(index_at),
        Changes::index(),
        "index notifications publish independently of the batching window"
    );
    assert_eq!(
        monitor.maintenance.take(),
        Some(index_at),
        "index maintenance is due immediately"
    );
    observe(&mut monitor, "/repo/src/second", index_at);

    observe(&mut monitor, "/repo/docs/.gitattributes", index_at);
    assert_eq!(
        monitor.take_changes(index_at),
        Changes {
            attributes: true,
            worktree: Some(Scope::Paths(vec![path_change(
                "docs",
                EventKind::Any,
                PathKind::Directory
            )])),
            ..Changes::default()
        },
        "a scoped rule invalidation publishes on its own"
    );
    observe(&mut monitor, "/repo/src/third", before_deadline);
    monitor.observe(&modified("/repo/.git/refs/heads/main"), false, before_deadline);
    assert_eq!(
        monitor.take_changes(before_deadline),
        Changes {
            references: true,
            ..Changes::default()
        },
        "metadata can publish while ordinary worktree edits wait"
    );
    assert_eq!(
        monitor.next_timeout(before_deadline),
        Some(Duration::from_millis(1)),
        "new edits leave the publication deadline in place"
    );
    #[cfg(feature = "async-notify")]
    assert_eq!(
        monitor.notification_deadline(before_deadline),
        Some(deadline),
        "async readiness waits for the same deadline"
    );
    assert_eq!(
        monitor.take_changes(deadline).worktree,
        Some(Scope::Paths(vec![file("src/second"), file("src/third")])),
        "the trailing batch includes both paths without another native event"
    );

    observe(&mut monitor, "/repo/src/fourth", deadline);
    assert!(
        monitor.take_changes(deadline).is_empty(),
        "the trailing batch starts another window"
    );
    monitor.layout.dependencies.push(Dependency {
        path: "/repo/.git/info/exclude".into(),
        kind: DependencyKind::Ignore,
    });
    monitor.observe(&modified("/repo/.git/info/exclude"), false, deadline);
    let changes = monitor.take_changes(deadline);
    assert!(
        changes.ignores && changes.worktree == Some(Scope::All),
        "metadata invalidates the whole checkout"
    );
    assert_eq!(
        monitor.pending_worktree.deadline(deadline),
        None,
        "a full invalidation consumes the pending paths"
    );

    observe(&mut monitor, "/repo/src/fifth", deadline);
    assert!(
        monitor.take_changes(deadline).is_empty(),
        "an early full invalidation preserves the window"
    );
    let mut out = Outcome::default();
    monitor.process_batch(true, batch(Some(plumbing::Loss::Overflow), vec![]), deadline, &mut out);
    assert_eq!(
        monitor.take_changes(deadline),
        Changes::worktree_all(),
        "recovery bypasses batching"
    );
    assert!(
        monitor.take_changes(deadline + interval).is_empty(),
        "recovery absorbs the pending edit"
    );
}

#[test]
fn an_index_rename_bypasses_batching_only_for_its_own_paths() {
    let now = Instant::now();
    let interval = Duration::from_millis(60);
    for shared in [false, true] {
        let mut monitor = monitor();
        monitor.options.all_worktrees = shared;
        monitor.options.worktree_batch_interval = interval;
        monitor.observe(&modified("/repo/first"), true, now);
        assert!(
            monitor.take_changes(now).worktree.is_some(),
            "the first edit opens the window"
        );
        monitor.observe(&modified("/repo/unrelated"), true, now);

        let rename = Event {
            paths: vec!["/repo/prepared-index".into(), "/repo/.git/index".into()],
            kind: EventKind::Rename,
            path_kind: PathKind::File,
            scope: plumbing::EventScope::Subtree,
        };
        let mut out = Outcome::default();
        if shared {
            monitor.process_batch(false, batch(None, vec![rename.clone()]), now, &mut out);
        }
        monitor.process_batch(true, batch(None, vec![rename]), now, &mut out);
        assert_eq!(
            monitor.take_changes(now),
            Changes {
                worktree: Some(Scope::Paths(vec![path_change(
                    "prepared-index",
                    EventKind::Rename,
                    PathKind::File
                )])),
                ..Changes::index()
            },
            "the index and its rename endpoint publish together (shared metadata: {shared})"
        );
        assert_eq!(
            monitor.take_changes(now + interval).worktree,
            Some(Scope::Paths(vec![path_change(
                "unrelated",
                EventKind::Modify,
                PathKind::File
            )])),
            "only unrelated edits wait for the deadline"
        );
    }
}

#[test]
fn worktree_batches_do_not_follow_retargeted_checkouts() -> TestResult {
    let mut monitor = monitor();
    monitor.options.checkout_filter = Some(vec![monitor.layout.git_dir.clone()]);
    monitor.options.worktree_batch_interval = Duration::from_millis(60);
    let now = Instant::now();
    let edit = modified("/repo/src/file");
    monitor.observe(&edit, true, now);
    assert!(monitor.take_changes(now).worktree.is_some(), "the first edit publishes");
    monitor.observe(&edit, true, now);
    assert!(monitor.take_changes(now).is_empty(), "the next edit is queued");
    monitor.observe(&modified("/repo/src/.gitattributes"), true, now);

    let new_layout = Layout {
        git_dir: "/repo/new-git-dir".into(),
        ..monitor.layout.clone()
    };
    monitor.update_layout(new_layout, now);
    assert_eq!(
        monitor.take_changes(now).worktree,
        None,
        "neither immediate nor batched paths belong to the deselected layout"
    );
    assert_eq!(monitor.pending_worktree.deadline(now), None, "no old batch remains");

    monitor.update_checkout_filter(None)?;
    assert_eq!(monitor.take_changes(now).worktree, Some(Scope::All), "new baseline");
    monitor.observe(&edit, true, now);
    assert!(
        monitor.take_changes(now).worktree.is_some(),
        "the new checkout does not inherit the old window"
    );
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
#[test]
fn worktree_batches_with_full_scope_cover_new_watches() -> TestResult {
    let root = gix_testtools::scripted_fixture_read_only("make_notify_repo.sh")?
        .join("unignored")
        .canonicalize()?;
    let mut monitor = monitor();
    monitor.layout.worktree = Some(root.clone());
    monitor.worktree.registered = BTreeMap::from([(root.clone(), false)]);
    let mut watcher = gix_notify::Watcher::new(Default::default())?;
    watcher.replace(Domain::watches(&monitor.worktree.registered))?;
    monitor.worktree.watcher = Some(watcher);
    monitor.options.worktree_batch_interval = Duration::from_millis(60);
    monitor.pending_worktree.add(Changes::all_worktree(), &monitor.options);

    let mut watches = monitor.worktree.registered.clone();
    watches.insert(root.join("ignored"), false);
    assert!(
        monitor.try_add_worktree_watches(&watches),
        "the queued full scope covers the added directory without replacing the existing watches"
    );
    Ok(())
}

fn layout() -> Layout {
    Layout {
        registration: None,
        git_dir: "/repo/.git".into(),
        common_dir: "/repo/.git".into(),
        worktree: Some("/repo".into()),
        index: "/repo/.git/index".into(),
        dependencies: Vec::new(),
    }
}

fn monitor() -> RepositoryMonitor {
    RepositoryMonitor {
        #[cfg(feature = "status-monitor")]
        status: Default::default(),
        #[cfg(feature = "async-notify")]
        wake: gix_parallel::OwnShared::new(tokio::sync::Notify::new()),
        layout: layout(),
        current_dir: "/repo".into(),
        options: Options::default(),
        metadata: Domain::default(),
        worktree: Domain {
            registered: BTreeMap::from([(PathBuf::from("/repo"), false), (PathBuf::from("/repo/src"), false)]),
            ..Domain::default()
        },
        external_files: external_files::Watcher::default(),
        directories: inventory::directory_lookup([PathBuf::from("/repo"), PathBuf::from("/repo/src")]),
        nested_repositories: HashSet::new(),
        index_fingerprint: None,
        directory_inventory: None,
        tracked_paths: Default::default(),
        changed_directories: HashSet::new(),
        pending_metadata: Pending::default(),
        pending_worktree: PendingWorktree::default(),
        pending_statistics: Statistics::default(),
        metadata_dirty: false,
        inventory_dirty: false,
        inventory_verify: false,
        index_dirty: false,
        maintenance: None,
        backlog: false,
        started: false,
        precompose_unicode: false,
        ignore_case: false,
        shared_metadata: false,
        other_worktrees: BTreeMap::new(),
        retired_worktrees: Vec::new(),
        worktree_transition: None,
        maintenance_failed: false,
        directory_vanished: false,
        primary_missing: false,
        undiscovered_worktrees: BTreeMap::new(),
    }
}

fn event(path: impl Into<PathBuf>, kind: EventKind, path_kind: PathKind) -> Event {
    Event {
        paths: vec![path.into()],
        kind,
        path_kind,
        scope: plumbing::EventScope::Subtree,
    }
}

#[test]
fn additional_paths_keep_component_boundaries_debounce_and_loss_invalidations() {
    let now = Instant::now();
    let expected = Changes {
        operations: true,
        worktree: Some(Scope::All),
        ..Changes::default()
    };
    for (path, ignore_case, matched) in [
        ("/external/state.lock", false, true),
        ("/external/state.lock-other", false, false),
        ("/external", false, true),
        ("/EXTERNAL/STATE.lock", false, false),
        ("/EXTERNAL/STATE.lock", true, true),
    ] {
        let mut monitor = monitor();
        monitor.options.worktree_coverage = None;
        monitor.options.additional_paths = vec![InvalidationPath {
            id: InvalidationId(1),
            path: "/external/state.lock".into(),
            changes: expected.clone(),
        }];
        monitor.ignore_case = ignore_case;
        monitor.observe(&event(path, EventKind::Modify, PathKind::File), false, now);
        let (changes, ids) = monitor.take_invalidations(now);
        assert!(
            changes.is_empty() && ids.is_empty(),
            "custom metadata respects debounce"
        );
        let (changes, ids) = monitor.take_invalidations(now + monitor.options.metadata_debounce);
        assert_eq!(ids, if matched { vec![InvalidationId(1)] } else { vec![] }, "{path}");
        assert_eq!(
            changes,
            if matched { expected.clone() } else { Changes::default() },
            "custom paths use native case rules and component boundaries: {path}"
        );
        monitor.coverage_lost(false, now);
        let (lost, ids) = monitor.take_invalidations(now);
        assert_eq!(
            ids,
            [InvalidationId(1)],
            "loss invalidates every application dependency"
        );
        assert!(lost.operations, "loss invalidates application operation state");
        assert_eq!(
            lost.worktree, expected.worktree,
            "loss retains custom scopes without built-in checkout coverage"
        );
    }
}

#[test]
fn additional_paths_only_ignore_entry_changes_to_independently_watched_parents() {
    use plumbing::EventScope::{Entry, Subtree};

    for (path, kind, scope, matched) in [
        ("/external/application", EventKind::Modify, Entry, false),
        ("/external/application", EventKind::Modify, Subtree, true),
        ("/external/application", EventKind::Rename, Subtree, true),
        // This directory isn't watched, so its modification can be all we see if `application` moved.
        ("/external", EventKind::Modify, Entry, true),
        ("/external/application/state", EventKind::Modify, Entry, true),
    ] {
        let mut monitor = monitor();
        let now = Instant::now();
        monitor.options.worktree_coverage = None;
        monitor.options.additional_paths = vec![InvalidationPath {
            id: InvalidationId(1),
            path: "/external/application/state".into(),
            changes: Changes::default(),
        }];
        monitor
            .metadata
            .registered
            .insert("/external/application".into(), false);
        let mut change = event(path, kind, PathKind::Any);
        change.scope = scope;
        monitor.observe(&change, false, now);
        let (_, ids) = monitor.take_invalidations(now + monitor.options.metadata_debounce);
        assert_eq!(!ids.is_empty(), matched, "{kind:?} {scope:?} at {path}");
    }
}

#[test]
fn watched_directory_metadata_does_not_invalidate_git_dependencies() {
    let now = Instant::now();
    for metadata in [false, true] {
        for (path, path_kind, refresh) in [
            ("/REPO", PathKind::Any, false),
            ("/REPO/.git", PathKind::Directory, false),
            ("/repo/.git/info", PathKind::Any, false),
            ("/repo/.git/info/exclude", PathKind::Any, true),
            ("/repo/.git/config", PathKind::Any, true),
            ("/repo/.git/refs/heads", PathKind::Directory, false),
            ("/repo/.git/refs/heads/main", PathKind::Any, metadata),
            ("/repo/unwatched", PathKind::Directory, true),
        ] {
            let mut monitor = monitor();
            monitor.options.metadata = metadata;
            monitor.ignore_case = true;
            monitor.metadata.registered = BTreeMap::from([
                ("/repo".into(), false),
                ("/repo/.git".into(), false),
                ("/repo/.git/info".into(), false),
                ("/repo/.git/refs".into(), true),
            ]);
            for path in ["/repo/.git/info/exclude", "/repo/unwatched/missing/exclude"] {
                monitor.layout.dependencies.push(Dependency {
                    path: path.into(),
                    kind: DependencyKind::Ignore,
                });
            }
            let mut change = event(path, EventKind::Modify, path_kind);
            change.scope = plumbing::EventScope::Entry;
            monitor.observe(&change, false, now);
            let changes = monitor.take_changes(now + monitor.options.metadata_debounce);
            assert_eq!(
                !changes.is_empty(),
                refresh,
                "{path} with metadata={metadata}: {changes:?}"
            );
            if !refresh {
                assert!(monitor.maintenance.is_none(), "no watch refresh for {path}");
            }
        }
    }
}

#[test]
fn application_only_coverage_does_not_classify_git_dependencies() {
    let mut monitor = monitor();
    let now = Instant::now();
    monitor.options.metadata = false;
    monitor.options.worktree_coverage = None;
    monitor.options.additional_paths = vec![InvalidationPath {
        id: InvalidationId(1),
        path: monitor.layout.git_dir.join("config"),
        changes: Changes::default(),
    }];
    monitor.observe(&modified("/repo/.git/config"), false, now);
    let (changes, ids) = monitor.take_invalidations(now + monitor.options.metadata_debounce);
    assert_eq!(ids, [InvalidationId(1)]);
    assert!(changes.is_empty(), "there is no ignore-aware checkout to refresh");
}

#[test]
fn application_ids_share_metadata_deadlines_without_inventing_git_changes() {
    let mut monitor = monitor();
    let now = Instant::now();
    let dependency = |id, path: &str| InvalidationPath {
        id: InvalidationId(id),
        path: path.into(),
        changes: Changes::default(),
    };
    monitor.options.additional_paths = vec![
        dependency(9, "/external"),
        dependency(2, "/external/state.lock"),
        dependency(9, "/external/state.lock"),
        dependency(4, "/repo/.git/refs/heads/main"),
    ];
    let debounce = monitor.options.metadata_debounce;
    let last = now + debounce / 2;
    for at in [now, last] {
        monitor.observe(&modified("/external/state.lock"), false, at);
    }
    monitor.observe(&modified("/unrelated"), false, now + debounce);
    let service =
        |monitor: &mut RepositoryMonitor, at| monitor.service(at, || panic!("file edits need no maintenance"));
    let early = service(&mut monitor, now + debounce);
    assert!(
        early.additional_invalidations.is_empty(),
        "a repeated ID extends debounce"
    );
    let due = service(&mut monitor, last + debounce);
    assert_eq!(due.additional_invalidations, [InvalidationId(2), InvalidationId(9)]);
    assert!(due.changes.is_empty(), "an ID alone does not invalidate Git data");
    assert!(
        service(&mut monitor, last + debounce)
            .additional_invalidations
            .is_empty()
    );

    let next = last + debounce;
    monitor.observe(&modified("/repo/.git/refs/heads/main"), false, next);
    let git = service(&mut monitor, next + debounce);
    assert_eq!(git.additional_invalidations, [InvalidationId(4)]);
    assert!(
        git.changes.references,
        "the same path still receives ordinary Git classification"
    );
}

fn modified(path: impl Into<PathBuf>) -> Event {
    event(path, EventKind::Modify, PathKind::File)
}

fn path_change(path: impl Into<BString>, kind: EventKind, path_kind: PathKind) -> PathChange {
    PathChange {
        path: path.into(),
        kind,
        path_kind,
    }
}

fn fixture() -> TestResult<gix_testtools::tempfile::TempDir> {
    let directory = gix_testtools::tempfile::tempdir()?;
    let status = gix_testtools::git_command(directory.path())
        .args(["init", "--quiet", "--initial-branch=main"])
        .status()?;
    assert!(status.success(), "the disposable repository initializes");
    Ok(directory)
}

fn open(path: &Path) -> Result<Repository> {
    crate::open_opts(path, crate::open::Options::isolated())
}

#[test]
fn immediate_metadata_does_not_get_delayed_by_a_later_event() {
    let now = Instant::now();
    let mut pending = Pending::default();
    pending.add(Changes::metadata_all(), now, &Options::default(), true);
    pending.add(
        Changes {
            references: true,
            ..Changes::default()
        },
        now,
        &Options::default(),
        false,
    );
    assert!(
        pending.take_due(now).changes.configuration,
        "a coverage loss is delivered immediately even alongside debounced refs"
    );
}

#[test]
fn metadata_classifier_separates_linked_worktrees_and_ignores_housekeeping() {
    let mut layout = layout();
    layout.git_dir = layout.common_dir.join("worktrees/current");
    layout.index = layout.git_dir.join("index");
    for path in [
        "index",
        "index.lock",
        "logs/HEAD",
        "objects/ab/cdef",
        "description",
        "worktrees/other/index",
        "worktrees/other/logs/HEAD",
        "worktrees/other/refs/worktree/private",
    ] {
        assert!(
            classify_metadata(&layout.common_dir.join(path), &layout, false)
                .0
                .is_empty(),
            "{path} does not invalidate references"
        );
    }
    for path in [
        layout.common_dir.join("refs/heads/main"),
        layout.common_dir.join("worktrees/other/HEAD"),
        layout.git_dir.join("refs/worktree/private"),
    ] {
        assert!(
            classify_metadata(&path, &layout, false).0.references,
            "{} affects reference views",
            path.display()
        );
    }
    layout.dependencies.push(Dependency {
        path: layout.git_dir.join("HEAD"),
        kind: DependencyKind::Configuration,
    });
    let (head, rediscover) = classify_metadata(&layout.git_dir.join("HEAD"), &layout, false);
    assert!(
        head.references && head.configuration && rediscover,
        "HEAD must invalidate and rediscover branch-conditioned configuration"
    );
    let (config, rediscover) = classify_metadata(&layout.git_dir.join("config.worktree"), &layout, false);
    assert!(
        config.configuration && rediscover,
        "worktree configuration has its own invalidation"
    );
    let (operation, rediscover) = classify_metadata(&layout.git_dir.join("rebase-merge"), &layout, false);
    assert!(
        operation.operations && rediscover,
        "new operation directories need recursive registration"
    );
    assert!(
        classify_metadata(&layout.common_dir.join("worktrees/new"), &layout, false)
            .0
            .layout,
        "linked-worktree membership is observed"
    );
}

#[test]
fn file_scopes_are_literal_and_do_not_reopen_a_repository() {
    let now = Instant::now();
    let mut monitor = monitor();
    monitor.observe(&modified("/repo/src/[literal]*"), true, now);
    monitor.observe(&modified("/repo/.git/HEAD"), true, now);
    monitor.observe(&modified("/outside/file"), true, now);
    let changes = monitor
        .service(now, || panic!("ordinary files do not require repository maintenance"))
        .changes;
    assert_eq!(
        changes.worktree,
        Some(Scope::Paths(vec![path_change(
            "src/[literal]*",
            EventKind::Modify,
            PathKind::File
        )])),
        "scope paths are repository-relative bytes, not pathspecs"
    );
    assert!(
        !monitor.inventory_dirty,
        "ordinary file contents do not change native registration"
    );
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        let name = std::ffi::OsString::from_vec(vec![b'n', 0xff]);
        monitor.observe(&modified(Path::new("/repo").join(name)), true, now);
        assert_eq!(
            monitor.pending_worktree.immediate.worktree,
            Some(Scope::Paths(vec![path_change(
                vec![b'n', 0xff],
                EventKind::Modify,
                PathKind::File
            )])),
            "non-UTF-8 filenames are preserved"
        );
    }
}

#[test]
fn ignored_file_events_are_filtered_before_scope_limits_and_status_publication() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only_with_args("make_notify_repo.sh", ["event-filter"])?;
    let repo = crate::open_opts(
        &fixture,
        crate::open::Options::isolated().config_overrides(["core.ignoreCase=true"]),
    )?;
    let mut project = monitor();
    project.options.worktree_coverage = Some(WorktreeCoverage::ExcludeIgnoredFiles);
    project.options.max_scopes = 2;
    project.layout = Layout::for_options(&repo, &project.options)?;
    let root = project.layout.worktree.clone().expect("the fixture has a checkout");
    #[cfg(feature = "status-monitor")]
    let cached_paths;
    {
        let index = repo.index()?;
        let mut dirs = inventory::worktree_directories(&repo, &inventory::Index::new(&index, true))?;
        let files = excludes::FileFilter::new(&repo, &root, &index, true, &project.tracked_paths)?;
        #[cfg(feature = "status-monitor")]
        {
            cached_paths = gix_parallel::OwnShared::downgrade(&files.tracked);
        }
        dirs.files = Some(Box::new(files));
        project.directory_inventory = Some(dirs);
    }
    #[cfg(feature = "status-monitor")]
    let status = {
        let mut status = project.worktree_status(&repo, Default::default())?;
        status.refresh(&repo, || false)?;
        assert_eq!(
            cached_paths.strong_count(),
            2,
            "the filter and baseline share the same path allocation"
        );
        status
    };
    drop(repo);
    let now = Instant::now();
    for n in 0..=project.options.max_scopes {
        let err = project.observe(&modified(root.join(format!("{n}.ignored"))), true, now);
        assert!(err.is_none(), "ignore lookup succeeds for a file-only hint");
    }
    project.observe(
        &event(root.join("drop.ignored"), EventKind::Modify, PathKind::Any),
        true,
        now,
    );
    let outcome = project.service(now, || panic!("ordinary file filtering must not reopen the repository"));
    assert!(
        outcome.changes.is_empty(),
        "ignored files consume no publication budget"
    );
    #[cfg(feature = "status-monitor")]
    assert!(!status.needs_refresh(), "ignored files leave the cached status current");

    project.observe(
        &event(root.join("unknown.ignored"), EventKind::Remove, PathKind::Any),
        true,
        now,
    );
    project.observe(&modified(root.join("MISSING.IGNORED")), true, now);
    let outcome = project.service(now, || panic!("removal hints also use the cached rules"));
    assert_eq!(
        outcome.changes.worktree,
        Some(Scope::Paths(vec![
            path_change("MISSING.IGNORED", EventKind::Modify, PathKind::File),
            path_change("unknown.ignored", EventKind::Remove, PathKind::Any),
        ])),
        "tracked names and unknown deletions that might be directories remain visible"
    );
    #[cfg(feature = "status-monitor")]
    assert!(status.needs_refresh(), "a tracked path still invalidates status");
    Ok(())
}

#[test]
fn literal_scopes_preserve_native_hints_and_both_rename_endpoints() {
    let now = Instant::now();
    for coverage in [WorktreeCoverage::ExcludeIgnoredFiles, WorktreeCoverage::All] {
        for kind in [
            EventKind::Any,
            EventKind::Create,
            EventKind::Modify,
            EventKind::Remove,
            EventKind::Rename,
        ] {
            for path_kind in [PathKind::File, PathKind::Directory, PathKind::Any] {
                let mut monitor = monitor();
                monitor.options.worktree_coverage = Some(coverage);
                monitor.nested_repositories.insert("/repo/nested".into());
                let mut observed = event("/repo/src/[literal]*", kind, path_kind);
                let mut expected = vec![path_change("src/[literal]*", kind, path_kind)];
                if kind == EventKind::Rename {
                    observed.paths.push("/repo/src/[destination]*".into());
                    expected.insert(0, path_change("src/[destination]*", kind, path_kind));
                }
                monitor.observe(&observed, true, now);
                monitor.observe(&observed, true, now);
                assert_eq!(
                    monitor.take_changes(now).worktree,
                    Some(Scope::Paths(expected)),
                    "{coverage:?}: duplicate {kind:?}/{path_kind:?} observations preserve literal endpoints and hints"
                );
                assert!(
                    monitor.take_changes(now).is_empty(),
                    "publication drains the observed paths"
                );
                monitor.observe(&event("/repo/nested", kind, path_kind), true, now);
                assert_eq!(
                    monitor.take_changes(now).worktree,
                    Some(Scope::Paths(vec![path_change("nested", kind, path_kind)])),
                    "an event on the sentinel itself is not widened and keeps its native hints"
                );
            }
        }
    }
}

#[test]
fn untyped_worktree_writes_identify_files_without_narrowing_missing_paths() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only("make_notify_repo.sh")?;
    let mut project = monitor();
    project.layout = Layout::from_repository(&open(&fixture.join("unignored"))?)?;
    let root = project.layout.worktree.clone().expect("fixture has a worktree");
    let now = Instant::now();
    for kind in [EventKind::Create, EventKind::Modify, EventKind::Rename] {
        for path in ["tracked/file", "missing"] {
            project.observe(&event(root.join(path), kind, PathKind::Any), true, now);
        }
        assert_eq!(
            project.take_changes(now).worktree,
            Some(Scope::Paths(vec![
                path_change("missing", kind, PathKind::Any),
                path_change("tracked/file", kind, PathKind::File),
            ])),
            "an untyped {kind:?} only gets a file hint for an observed file"
        );
    }
    for kind in [EventKind::Remove, EventKind::Any] {
        project.observe(&event(root.join("tracked/file"), kind, PathKind::Any), true, now);
        assert_eq!(
            project.take_changes(now).worktree,
            Some(Scope::Paths(vec![path_change("tracked/file", kind, PathKind::Any)])),
            "a present file cannot identify a removed or unknown object"
        );
    }
    Ok(())
}

#[test]
fn filesystem_directory_inference_preserves_native_hints() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only("make_notify_repo.sh")?;
    let layout = Layout::from_repository(&open(&fixture.join("unignored"))?)?;
    let directory = layout
        .worktree
        .as_ref()
        .expect("fixture has a worktree")
        .join("tracked");
    assert!(
        directory.is_dir(),
        "the read-only fixture supplies filesystem directory evidence"
    );
    let now = Instant::now();
    for kind in [
        EventKind::Any,
        EventKind::Create,
        EventKind::Modify,
        EventKind::Remove,
        EventKind::Rename,
    ] {
        for path_kind in [PathKind::File, PathKind::Any] {
            let mut monitor = monitor();
            monitor.layout = layout.clone();
            monitor.directories.clear();
            monitor.observe(&event(&directory, kind, path_kind), true, now);
            assert!(
                !monitor.changed_directories.is_empty(),
                "filesystem evidence still requests directory maintenance"
            );
            assert_eq!(
                monitor.take_changes(now).worktree,
                Some(Scope::Paths(vec![path_change("tracked", kind, path_kind)])),
                "filesystem evidence must not rewrite {kind:?}/{path_kind:?} from the watcher"
            );
        }
    }
    Ok(())
}

#[test]
fn widened_scopes_do_not_claim_native_events_on_the_parent() {
    let now = Instant::now();
    for (path, parent, sentinel) in [
        ("src/.gitignore", "src", false),
        ("nested/.git", "nested", false),
        ("nested/.git", "nested", true),
        ("nested/inside/file", "nested", true),
    ] {
        for kind in [
            EventKind::Create,
            EventKind::Modify,
            EventKind::Remove,
            EventKind::Rename,
        ] {
            for path_kind in [PathKind::File, PathKind::Directory, PathKind::Any] {
                let mut monitor = monitor();
                if sentinel {
                    monitor.nested_repositories.insert("/repo/nested".into());
                }
                monitor.observe(&event(Path::new("/repo").join(path), kind, path_kind), true, now);
                assert_eq!(
                    monitor.take_changes(now).worktree,
                    Some(Scope::Paths(vec![path_change(
                        parent,
                        EventKind::Any,
                        PathKind::Directory
                    )])),
                    "widening {path} to {parent} cannot claim the parent's {kind:?}/{path_kind:?} event happened"
                );
            }
        }
    }
}

#[test]
fn duplicate_path_hints_coalesce_independently_and_stay_unknown() {
    use EventKind::{Create, Modify, Remove};
    use PathKind::{Any, Directory, File};

    let now = Instant::now();
    for (hints, expected_kind, expected_path_kind) in [
        ([(Create, File), (Create, File), (Create, File)], Create, File),
        ([(Create, File), (Modify, File), (Create, File)], EventKind::Any, File),
        ([(Modify, File), (Modify, Directory), (Modify, File)], Modify, Any),
        ([(Modify, Directory), (Modify, File), (Modify, Directory)], Modify, Any),
        ([(Modify, Any), (Modify, File), (Modify, Directory)], Modify, Any),
        ([(Modify, File), (Modify, Any), (Modify, File)], Modify, Any),
        (
            [(Create, File), (Remove, Directory), (Create, File)],
            EventKind::Any,
            Any,
        ),
    ] {
        let mut monitor = monitor();
        for (kind, path_kind) in hints {
            monitor.observe(&event("/repo/file", kind, path_kind), true, now);
        }
        assert_eq!(
            monitor.take_changes(now).worktree,
            Some(Scope::Paths(vec![path_change(
                "file",
                expected_kind,
                expected_path_kind
            )])),
            "{hints:?} coalesces each hint separately without restoring certainty or invalidating all paths"
        );
    }
}

#[test]
fn merging_changes_preserves_equal_hints_and_sticky_conflicts() {
    let initial = Changes {
        worktree: Some(Scope::Paths(vec![
            path_change("equal", EventKind::Create, PathKind::File),
            path_change("event-conflict", EventKind::Create, PathKind::File),
            path_change("path-conflict", EventKind::Modify, PathKind::File),
            path_change("unknown", EventKind::Any, PathKind::Any),
        ])),
        ..Changes::default()
    };
    let incoming = Changes {
        worktree: Some(Scope::Paths(vec![
            path_change("equal", EventKind::Create, PathKind::File),
            path_change("event-conflict", EventKind::Remove, PathKind::File),
            path_change("path-conflict", EventKind::Modify, PathKind::Directory),
            path_change("unknown", EventKind::Modify, PathKind::File),
        ])),
        ..Changes::default()
    };
    let expected = Changes {
        worktree: Some(Scope::Paths(vec![
            path_change("equal", EventKind::Create, PathKind::File),
            path_change("event-conflict", EventKind::Any, PathKind::File),
            path_change("path-conflict", EventKind::Modify, PathKind::Any),
            path_change("unknown", EventKind::Any, PathKind::Any),
        ])),
        ..Changes::default()
    };
    for (mut changes, other) in [(initial.clone(), incoming.clone()), (incoming, initial.clone())] {
        changes.merge(other);
        assert_eq!(changes, expected, "merging hints is independent of batch order");
        changes.merge(initial.clone());
        assert_eq!(
            changes, expected,
            "later concrete hints cannot undo either kind of uncertainty"
        );
    }
}

#[test]
fn published_scopes_are_ordered_by_path_bytes() {
    let now = Instant::now();
    let mut monitor = monitor();
    for (path, kind, path_kind) in [
        ("z", EventKind::Create, PathKind::Directory),
        ("a/[literal]*", EventKind::Modify, PathKind::File),
        ("a", EventKind::Rename, PathKind::Any),
        ("Z", EventKind::Remove, PathKind::File),
    ] {
        monitor.observe(&event(Path::new("/repo").join(path), kind, path_kind), true, now);
    }
    let expected = vec![
        path_change("Z", EventKind::Remove, PathKind::File),
        path_change("a", EventKind::Rename, PathKind::Any),
        path_change("a/[literal]*", EventKind::Modify, PathKind::File),
        path_change("z", EventKind::Create, PathKind::Directory),
    ];
    #[cfg(unix)]
    let expected = {
        use std::os::unix::ffi::OsStringExt;
        let mut expected = expected;
        for byte in [0xff, 0x80] {
            let path = std::ffi::OsString::from_vec(vec![b'n', byte]);
            monitor.observe(&modified(Path::new("/repo").join(path)), true, now);
        }
        expected.insert(3, path_change(vec![b'n', 0x80], EventKind::Modify, PathKind::File));
        expected.insert(4, path_change(vec![b'n', 0xff], EventKind::Modify, PathKind::File));
        expected
    };
    assert_eq!(
        monitor.take_changes(now).worktree,
        Some(Scope::Paths(expected)),
        "publication sorts literal path bytes, not native event order, hints, or decoded Unicode"
    );
}

#[test]
fn special_worktree_files_request_the_correct_refresh() {
    let now = Instant::now();
    for (path, scope, ignores, attributes, inventory) in [
        (
            "src/.gitignore",
            Scope::Paths(vec![path_change("src", EventKind::Any, PathKind::Directory)]),
            true,
            false,
            true,
        ),
        (".gitignore", Scope::All, true, false, true),
        (
            "src/.gitattributes",
            Scope::Paths(vec![path_change("src", EventKind::Any, PathKind::Directory)]),
            false,
            true,
            false,
        ),
        (".gitattributes", Scope::All, false, true, false),
        (".gitmodules", Scope::All, false, true, false),
        (
            "nested/.git",
            Scope::Paths(vec![path_change("nested", EventKind::Any, PathKind::Directory)]),
            false,
            false,
            true,
        ),
    ] {
        let mut monitor = monitor();
        monitor.observe(&modified(Path::new("/repo").join(path)), true, now);
        assert_eq!(
            monitor.pending_worktree.immediate.worktree,
            Some(scope),
            "{path} invalidates its required scope"
        );
        assert_eq!(
            monitor.pending_worktree.immediate.ignores, ignores,
            "{path} identifies ignore changes"
        );
        assert_eq!(
            monitor.pending_worktree.immediate.attributes, attributes,
            "{path} identifies attribute/submodule changes"
        );
        assert_eq!(
            monitor.inventory_dirty, inventory,
            "{path} requests registration maintenance only when necessary"
        );
    }
}

#[test]
fn case_and_unicode_settings_apply_to_event_paths() {
    let now = Instant::now();
    let mut monitor = monitor();
    monitor.ignore_case = true;
    monitor.precompose_unicode = true;
    monitor.observe(&modified("/REPO/src/.GITIGNORE"), true, now);
    assert!(
        monitor.pending_worktree.immediate.ignores,
        "case-insensitive filesystems recognize special filenames"
    );
    for (precompose, name, expected) in [
        (true, "a\u{308}", &["a\u{308}", "ä"][..]),
        (true, "ä", &["ä"][..]),
        (false, "a\u{308}", &["a\u{308}"][..]),
    ] {
        monitor.pending_worktree = PendingWorktree::default();
        monitor.precompose_unicode = precompose;
        monitor.observe(&modified(Path::new("/repo").join(name)), true, now);
        assert_eq!(
            monitor.pending_worktree.immediate.worktree,
            Some(Scope::Paths(
                expected
                    .iter()
                    .map(|&name| path_change(name, EventKind::Modify, PathKind::File))
                    .collect()
            )),
            "like Git's Darwin listener, retain the native name and add only a distinct precomposition"
        );
    }
    assert!(
        classify_metadata(Path::new("/REPO/.GIT/head"), &monitor.layout, true)
            .0
            .references,
        "metadata comparisons honor ignoreCase too"
    );
    assert!(
        classify_metadata(Path::new("/repo/.git/head"), &monitor.layout, false)
            .0
            .is_empty(),
        "case-sensitive filesystems do not treat lowercase head as HEAD"
    );
}

#[test]
fn precomposition_preserves_native_scopes_below_a_decomposed_root() {
    let mut monitor = monitor();
    monitor.precompose_unicode = true;
    monitor.layout.worktree = Some("/répo".into());
    monitor.observe(&modified("/re\u{301}po/a\u{308}/.gitignore"), true, Instant::now());
    assert_eq!(
        monitor.pending_worktree.immediate.worktree,
        Some(Scope::Paths(vec![
            path_change("a\u{308}", EventKind::Any, PathKind::Directory),
            path_change("ä", EventKind::Any, PathKind::Directory),
        ])),
        "both spellings refer to the affected parent, excluding the root and rule file"
    );
}

#[test]
fn worktree_directory_scope_depends_on_child_coverage() {
    use plumbing::EventScope::{Entry, Subtree};

    let now = Instant::now();
    for (path, path_kind, scope, recursive, invalidated) in [
        ("/repo", PathKind::Any, Entry, false, false),
        ("/repo/src", PathKind::Directory, Entry, true, false),
        ("/repo/src", PathKind::Directory, Subtree, true, true),
        ("/repo/src/deep", PathKind::Directory, Entry, true, false),
        ("/repo/src/deep", PathKind::Directory, Entry, false, true),
        ("/repo/src/file", PathKind::Any, Entry, true, true),
    ] {
        let mut monitor = monitor();
        monitor.worktree.registered.insert("/repo/src".into(), recursive);
        let mut change = event(path, EventKind::Modify, path_kind);
        change.scope = scope;
        monitor.observe(&change, true, now);
        assert_eq!(
            monitor.take_changes(now).worktree.is_some(),
            invalidated,
            "{change:?}, recursive={recursive}"
        );
        assert_eq!(
            monitor.maintenance.is_some(),
            invalidated && path_kind == PathKind::Directory,
            "only directory hints that can include child changes need inventory maintenance: {change:?}"
        );
    }
}

#[test]
fn directory_replacement_rebuilds_native_handles() {
    let now = Instant::now();
    let mut monitor = monitor();
    monitor.metadata.registered.insert("/repo/.git/refs".into(), true);
    monitor.observe(
        &event("/repo/.git/refs", EventKind::Remove, PathKind::Directory),
        false,
        now,
    );
    assert!(
        monitor.metadata.rebuild,
        "recreating the same pathname must not retain a stale native directory handle"
    );
    monitor.observe(&event("/repo/src", EventKind::Rename, PathKind::Any), true, now);
    assert!(
        monitor.worktree.rebuild && !monitor.changed_directories.is_empty(),
        "remembered directory topology survives missing filesystem metadata"
    );
    assert_eq!(
        monitor.pending_worktree.immediate.worktree,
        Some(Scope::Paths(vec![path_change("src", EventKind::Rename, PathKind::Any)])),
        "renamed directories invalidate all descendants without replacing the native path-kind hint"
    );
    for (path, ignore_case, rebuild) in [
        ("/repo//./src/", false, true),
        ("/REPO//./SRC/", true, true),
        ("/REPO/src", false, false),
        ("/repo/src/file", true, false),
        ("/repo/src-other", true, false),
    ] {
        let mut monitor = self::monitor();
        monitor.ignore_case = ignore_case;
        monitor.observe(&event(path, EventKind::Remove, PathKind::Any), true, now);
        assert_eq!(
            monitor.worktree.rebuild, rebuild,
            "directory membership respects path components and ignoreCase for {path}"
        );
    }
}

#[test]
fn index_and_metadata_dependencies_are_separate() {
    let now = Instant::now();
    let lock = event("/repo/.git/index.lock", EventKind::Any, PathKind::File);
    for shared in [false, true] {
        let mut monitor = monitor();
        monitor.options.all_worktrees = shared;
        monitor.observe(&lock, !shared, now);
        if shared {
            monitor.observe_index(&lock, now);
        }
        assert_eq!(
            monitor.take_changes(now + monitor.options.metadata_debounce),
            Changes {
                index: true,
                ..Changes::default()
            },
            "a possible index lock rename only invalidates the index (shared metadata: {shared})"
        );
    }
    let mut monitor = monitor();
    monitor.observe(&modified("/repo/.git/index"), true, now);
    assert!(
        monitor.index_dirty && !monitor.inventory_dirty,
        "an index event compares topology before deciding to walk"
    );
    assert!(
        monitor.pending_worktree.immediate.index,
        "index changes are explicitly surfaced"
    );
    monitor.layout.dependencies.push(Dependency {
        path: "/repo/.git/info/exclude".into(),
        kind: DependencyKind::Ignore,
    });
    monitor.observe(&modified("/repo/.git/info/exclude"), false, now);
    assert!(
        monitor.pending_metadata.changes.ignores && monitor.inventory_dirty,
        "repository-local ignore dependencies invalidate status and watches"
    );
    assert_eq!(
        monitor.pending_metadata.changes.worktree,
        Some(Scope::All),
        "repository-local excludes affect the complete worktree"
    );
    monitor.observe(&event("/repo/new", EventKind::Create, PathKind::Directory), true, now);
    assert!(
        monitor.changed_directories.contains(Path::new("/repo/new")),
        "pending ignore reevaluation must not hide a simultaneous directory creation"
    );
}

fn batch(loss: Option<plumbing::Loss>, events: Vec<Event>) -> plumbing::Batch {
    plumbing::Batch {
        events,
        loss,
        error: None,
        generation: 0,
        sequence: 0,
        more: false,
    }
}

#[test]
fn repeated_loss_recovers_at_a_fixed_deadline_without_delaying_other_streams() {
    use plumbing::Loss;
    let mut monitor = monitor();
    let mut out = Outcome::default();
    let now = Instant::now();
    let interval = Duration::from_millis(75);
    monitor.options.retry_interval = interval;
    monitor.options.metadata_debounce = Duration::ZERO;
    monitor.options.worktree_batch_interval = Duration::from_millis(10);
    let deadline = now + interval;
    monitor.process_batch(true, batch(Some(Loss::PoolChanged), vec![]), now, &mut out);
    assert_eq!(
        monitor.take_changes(now),
        Changes::worktree_all(),
        "recheck shared coverage"
    );
    assert_eq!(monitor.maintenance.take(), Some(now));
    monitor.process_batch(true, batch(Some(Loss::Rescan), vec![]), now, &mut out);
    assert_eq!(
        monitor.take_changes(now),
        Changes::worktree_all(),
        "a pool change does not consume the first immediate recovery"
    );
    assert_eq!(monitor.maintenance.take(), Some(now));
    assert_eq!(
        monitor.next_timeout(now),
        None,
        "a cooldown alone does not wake the monitor"
    );
    let file_edit = || batch(None, vec![modified("/repo/src/file")]);
    monitor.process_batch(true, file_edit(), now, &mut out);
    assert!(monitor.take_changes(now).worktree.is_some(), "the first edit publishes");
    monitor.process_batch(true, file_edit(), now, &mut out);

    for elapsed in [1, 30, 74] {
        let at = now + Duration::from_millis(elapsed);
        let root = event("/repo", EventKind::Any, PathKind::Any);
        monitor.process_batch(true, batch(Some(Loss::Overflow), vec![root]), at, &mut out);
        monitor.process_batch(true, file_edit(), at, &mut out);
        assert!(
            monitor.take_changes(at).is_empty(),
            "the full scan covers incomplete batches"
        );
        assert_eq!(monitor.maintenance, None, "no intermediate inventory rebuild");
        assert_eq!(
            monitor.coverage_status(),
            CoverageStatus::Recovering {
                retry_at: Some(deadline)
            }
        );
        assert_eq!(monitor.next_timeout(at), Some(deadline - at));
        #[cfg(any(feature = "async-notify", feature = "status-monitor"))]
        assert_eq!(monitor.notification_deadline(at), Some(deadline));
    }
    monitor.process_batch(
        false,
        batch(None, vec![modified("/repo/.git/refs/heads/main")]),
        deadline,
        &mut out,
    );
    assert!(monitor.take_changes(deadline).references, "metadata is still live");
    monitor.process_batch(true, batch(Some(Loss::Rescan), vec![]), deadline, &mut out);
    assert_eq!(
        monitor.take_changes(deadline),
        Changes::worktree_all(),
        "continuous loss cannot postpone recovery"
    );
    assert_eq!(monitor.maintenance.take(), Some(deadline));
    monitor.process_batch(
        true,
        batch(Some(Loss::Overflow), vec![]),
        deadline + Duration::from_millis(1),
        &mut out,
    );
    monitor.process_batch(true, batch(None, vec![]), deadline + interval, &mut out);
    assert_eq!(
        monitor.take_changes(deadline + interval),
        Changes::worktree_all(),
        "a quiet stream also recovers"
    );
}

#[test]
fn pooled_loss_recovers_metadata_and_checkout_together() {
    let mut project = monitor();
    let mut out = Outcome::default();
    let start = Instant::now();
    let interval = project.options.retry_interval;
    let loss = || batch(Some(plumbing::Loss::Rescan), vec![]);
    for round in 0..3 {
        let now = start + interval * round;
        for worktree in [false, true] {
            let batch = if round == 1 { batch(None, vec![]) } else { loss() };
            project.process_batch(worktree, batch, now, &mut out);
        }
        let changes = project.take_changes(now);
        assert!(
            changes.layout && changes.worktree == Some(Scope::All),
            "one scan covers both streams"
        );
        assert_eq!(project.maintenance.take(), Some(now));
        assert_eq!(
            project.next_timeout(now),
            None,
            "no trailing scan after a joint recovery"
        );
        let again = now + Duration::from_millis(1);
        for worktree in [false, true] {
            project.process_batch(worktree, loss(), again, &mut out);
        }
        assert!(
            project.take_changes(again).is_empty(),
            "both streams respect the new cooldown"
        );
    }
}

#[test]
fn shared_metadata_loss_throttles_all_checkouts_but_not_forced_recovery() {
    use plumbing::Loss;
    for forced in [None, Some(Loss::BackendStopped)] {
        let mut project = monitor();
        let mut out = Outcome::default();
        project.options.all_worktrees = true;
        let key = PathBuf::from("/repo/.git/worktrees/other");
        project.other_worktrees.insert(key.clone(), monitor());
        let at = Instant::now();
        project.process_batch(false, batch(Some(Loss::Rescan), vec![]), at, &mut out);
        assert!(project.take_changes(at).layout);
        let child = project.other_worktrees.get_mut(&key).expect("linked checkout");
        assert!(child.take_changes(at).layout);
        let again = at + Duration::from_millis(1);
        project.process_batch(false, batch(Some(Loss::Overflow), vec![]), again, &mut out);
        assert!(project.take_changes(again).is_empty());
        assert!(
            project
                .other_worktrees
                .get_mut(&key)
                .expect("linked checkout")
                .take_changes(again)
                .is_empty()
        );
        match forced {
            None => project.rescan(),
            Some(loss) => project.process_batch(false, batch(Some(loss), vec![]), again, &mut out),
        }
        assert!(
            project.take_changes(again.max(Instant::now())).layout,
            "forced recovery bypasses the cooldown"
        );
        project.process_batch(
            false,
            batch(None, vec![]),
            at + project.options.retry_interval,
            &mut out,
        );
        assert!(
            project.take_changes(at + project.options.retry_interval).is_empty(),
            "forced recovery consumes pending loss"
        );
    }
}

#[test]
fn pathless_events_and_lost_coverage_invalidate_conservatively() {
    let now = Instant::now();
    for kind in [EventKind::Modify, EventKind::Any] {
        let event = Event {
            paths: Vec::new(),
            kind,
            path_kind: PathKind::File,
            scope: plumbing::EventScope::Subtree,
        };
        let mut monitor = monitor();
        monitor.process_batch(true, batch(None, vec![event]), now, &mut Outcome::default());
        assert_eq!(
            monitor.pending_worktree.immediate.worktree,
            Some(Scope::All),
            "incomplete native observations cannot retain incremental state"
        );
        assert_eq!(
            monitor.maintenance,
            Some(now),
            "coverage loss immediately requests inventory repair"
        );
    }
    let mut monitor = monitor();
    monitor.coverage_lost(false, now);
    assert!(
        monitor.pending_metadata.take_due(now).changes.configuration,
        "metadata loss invalidates all semantic metadata"
    );
    assert_eq!(
        monitor.pending_worktree.immediate.worktree,
        Some(Scope::All),
        "metadata loss can hide changed configuration or ignores"
    );
}

#[test]
fn native_events_share_the_configured_scope_limits_until_publication() {
    let now = Instant::now();
    for (max_scopes, max_scope_bytes) in [(1, 10), (10, 3), (0, 10), (10, 0)] {
        let mut project = monitor();
        project.options.max_scopes = max_scopes;
        project.options.max_scope_bytes = max_scope_bytes;
        project.observe(&modified("/repo/one"), true, now);
        if max_scopes > 0 && max_scope_bytes > 0 {
            assert!(
                matches!(project.pending_worktree.immediate.worktree, Some(Scope::Paths(_))),
                "a single path at the limit stays scoped"
            );
            project.observe(&modified("/repo/two"), true, now);
        }
        assert_eq!(
            project.take_changes(now).worktree,
            Some(Scope::All),
            "exceeding either budget ({max_scopes} paths, {max_scope_bytes} bytes) widens the checkout"
        );
    }
}

#[test]
fn scope_memory_is_bounded() {
    let mut changes = Changes::default();
    assert_eq!(changes.worktree, None, "default changes have no worktree scope");
    assert!(changes.is_empty(), "default changes have no invalidations");
    changes.merge(Changes {
        worktree: Some(Scope::Paths(Vec::new())),
        ..Changes::default()
    });
    assert_eq!(
        changes.worktree, None,
        "merging no paths does not create a worktree scope"
    );
    assert!(
        changes.is_empty(),
        "merging no paths does not introduce an invalidation"
    );
    for worktree in [
        None,
        Some(Scope::Paths(vec![path_change(
            "file",
            EventKind::Modify,
            PathKind::File,
        )])),
        Some(Scope::All),
    ] {
        let expected = Changes {
            worktree,
            references: true,
            ..Changes::default()
        };
        let mut merged = expected.clone();
        merged.merge(Changes::default());
        assert_eq!(merged, expected, "an absent scope preserves existing invalidations");
        let mut merged = Changes::default();
        merged.merge(expected.clone());
        assert_eq!(merged, expected, "an absent scope accepts incoming invalidations");
    }
    let options = Options {
        max_scopes: 3,
        max_scope_bytes: 32,
        ..Default::default()
    };
    let insert = |changes: &mut Changes, path| options.insert_worktree_path(&mut changes.worktree, path);
    for i in 0..options.max_scopes {
        insert(
            &mut changes,
            path_change(format!("file-{i}"), EventKind::Modify, PathKind::File),
        );
    }
    insert(
        &mut changes,
        path_change("file-0", EventKind::Create, PathKind::Directory),
    );
    assert!(
        matches!(&changes.worktree, Some(Scope::Paths(paths)) if paths.len() == options.max_scopes
            && paths[0] == path_change("file-0", EventKind::Any, PathKind::Any)),
        "the exact path-count budget permits duplicates and coalesces their hints without counting them again"
    );
    insert(
        &mut changes,
        path_change("one-too-many", EventKind::Create, PathKind::File),
    );
    assert_eq!(
        changes.worktree,
        Some(Scope::All),
        "too many scopes promote to a full invalidation"
    );
    insert(&mut changes, path_change("file-0", EventKind::Modify, PathKind::File));
    changes.merge(Changes {
        worktree: Some(Scope::Paths(vec![path_change(
            "new",
            EventKind::Create,
            PathKind::File,
        )])),
        ..Changes::default()
    });
    assert_eq!(
        changes.worktree,
        Some(Scope::All),
        "insertion and merging cannot narrow a full invalidation"
    );
    let mut partial = Changes::default();
    insert(&mut partial, path_change("file", EventKind::Modify, PathKind::File));
    partial.merge(changes);
    assert_eq!(
        partial.worktree,
        Some(Scope::All),
        "an incoming full invalidation replaces path hints"
    );
    let mut changes = Changes::default();
    insert(
        &mut changes,
        path_change(
            vec![b'x'; options.max_scope_bytes + 1],
            EventKind::Modify,
            PathKind::File,
        ),
    );
    assert_eq!(
        changes.worktree,
        Some(Scope::All),
        "a single long path cannot exceed the scope budget"
    );
    let mut changes = Changes::default();
    for byte in *b"xy" {
        insert(
            &mut changes,
            path_change(
                vec![byte; options.max_scope_bytes / 2],
                EventKind::Modify,
                PathKind::File,
            ),
        );
    }
    changes.merge_with_options(
        Changes {
            worktree: Some(Scope::Paths(vec![path_change(
                vec![b'x'; options.max_scope_bytes / 2],
                EventKind::Remove,
                PathKind::File,
            )])),
            ..Changes::default()
        },
        &options,
    );
    assert!(
        matches!(&changes.worktree, Some(Scope::Paths(paths)) if paths.len() == 2
            && paths.iter().map(|change| change.path.len()).sum::<usize>() == options.max_scope_bytes
            && paths[0].kind == EventKind::Any && paths[0].path_kind == PathKind::File),
        "the byte budget counts only distinct path bytes, not hints or duplicate observations merged at the limit"
    );
    changes.merge_with_options(Changes::worktree_paths(["z"]), &options);
    assert_eq!(
        changes.worktree,
        Some(Scope::All),
        "one more path byte exceeds the cumulative budget"
    );
}

#[test]
fn pending_diagnostics_survive_metadata_debounce() {
    let now = Instant::now();
    let mut monitor = monitor();
    let event = modified("/repo/.git/refs/heads/main");
    monitor.pending_statistics.received = 1;
    monitor.observe(&event, false, now);
    let initial = monitor.service(now, || panic!("ordinary refs do not change watches"));
    assert!(
        initial.changes.is_empty() && initial.statistics.received == 0,
        "metadata debounce retains its diagnostics"
    );
    let later = monitor.service(now + Duration::from_millis(100), || {
        panic!("ordinary refs do not change watches")
    });
    assert!(later.changes.references, "the due reference invalidation is delivered");
    assert_eq!(
        later.statistics.received, 1,
        "publication retains the original event count"
    );
}

#[test]
fn reopening_failures_keep_invalidations_and_retry_deadlines() {
    let now = Instant::now();
    let mut monitor = monitor();
    monitor.coverage_lost(false, now);
    let outcome = monitor.service(now, || Err(message("temporarily unavailable").raise()));
    assert_eq!(
        outcome.errors.len(),
        1,
        "the repository error is delivered with its context"
    );
    assert!(
        outcome.changes.configuration && outcome.changes.index,
        "failure does not discard the conservative invalidation"
    );
    assert_eq!(
        monitor.next_timeout(now),
        Some(monitor.options.retry_interval),
        "recovery waits for the retry interval"
    );
    monitor.service(now + Duration::from_secs(1), || panic!("retry is not due yet"));
}

#[test]
fn idle_monitor_does_not_refresh_by_elapsed_time() {
    let now = Instant::now();
    let mut monitor = monitor();
    for now in [now, now + Duration::from_secs(3600)] {
        let outcome = monitor.service(now, || panic!("idle monitoring must not reopen the repository"));
        assert!(outcome.changes.is_empty(), "elapsed time does not invalidate caches");
        assert_eq!(
            monitor.next_timeout(now),
            None,
            "idle monitoring has no refresh deadline"
        );
    }
}

#[test]
fn manual_refresh_invalidates_all_caches_even_when_native_recovery_is_delayed() -> TestResult {
    let mut monitor = monitor();
    let mut watcher = plumbing::Watcher::new(plumbing::Options::default())?;
    watcher.set_waker(|| panic!("simulate a queued worktree notification error"));
    monitor.worktree.watcher = Some(watcher);
    monitor.rescan();
    let now = Instant::now();
    let outcome = monitor.service(now, || panic!("native recovery must respect its retry delay"));
    assert_eq!(outcome.errors.len(), 1, "the queued worktree failure is reported");
    let mut expected = Changes::metadata_all();
    expected.merge(Changes::worktree_all());
    assert_eq!(
        outcome.changes, expected,
        "manual refresh invalidates every cache even when a worktree error postpones maintenance"
    );
    assert_eq!(
        monitor.next_timeout(now),
        Some(monitor.options.retry_interval),
        "full invalidation does not bypass native recovery backoff"
    );
    Ok(())
}

#[test]
fn inventory_honors_nested_ignores_and_nested_repository_boundaries() -> TestResult {
    let fixture = fixture()?;
    let root = fixture.path();
    for path in [
        "visible/nested",
        "project/fuzz/target/deep/out",
        "project/fuzz/target/visible",
        "nested/inside",
        "ignored/nested",
    ] {
        std::fs::create_dir_all(root.join(path))?;
    }
    std::fs::write(root.join(".gitignore"), "target/\nignored/\n")?;
    std::fs::write(root.join("project/.gitignore"), "!out/\n")?;
    let status = gix_testtools::git_command(root.join("nested"))
        .args(["init", "--quiet"])
        .status()?;
    assert!(status.success(), "a disposable nested repository initializes");
    let repo = open(root)?;
    let index = repo.index_or_empty()?;
    let index = inventory::Index::new(&index, repo.config.fs_capabilities(None)?.ignore_case);
    let inventory = inventory::worktree_directories(&repo, &index)?;
    let recursive = inventory::recursive_root_watch(root)?;
    assert_eq!(
        recursive,
        plumbing::Watch {
            path: root.canonicalize()?,
            recursive: true,
        },
        "all coverage uses one native canonical root, not the ignore-aware directory inventory"
    );
    let shallow = inventory.watches_for_backend(false);
    assert_eq!(
        inventory.watches_for_backend(true),
        inventory.watches,
        "native recursive coverage uses the compact directory plan"
    );
    let directories = inventory.watches;
    let root = Layout::from_repository(&repo)?
        .worktree
        .expect("fixture has a worktree");
    assert_eq!(
        shallow,
        ["", "visible", "visible/nested", "project", "project/fuzz", "nested"]
            .into_iter()
            .map(|path| (root.join(path), false))
            .collect(),
        "emulated recursion uses every included directory found by the walk, without ignored or nested repository descendants"
    );
    for (path, recursive) in [
        ("", false),
        ("visible", true),
        ("project", false),
        ("project/fuzz", false),
        ("nested", false),
    ] {
        assert_eq!(
            directories.get(&root.join(path)),
            Some(&recursive),
            "{path} uses recursive coverage only without ignored or repository boundaries"
        );
    }
    for path in [
        "project/fuzz/target",
        "project/fuzz/target/deep/out",
        "ignored",
        "nested/inside",
        ".git",
    ] {
        assert!(
            !directories.contains_key(&root.join(path)),
            "{path} must not be traversed through ignored or repository boundaries"
        );
    }
    let mut monitor = monitor();
    monitor.layout = Layout::from_repository(&repo)?;
    assert!(
        !directories.contains_key(&root.join("visible/nested")),
        "recursive roots cover their descendants without separate registrations"
    );
    monitor.directories = inventory::directory_lookup(directories.into_keys());
    monitor.nested_repositories = inventory.repositories;
    monitor.observe(&modified(root.join("nested/file")), true, Instant::now());
    assert_eq!(
        monitor.pending_worktree.immediate.worktree,
        Some(Scope::Paths(vec![path_change(
            "nested",
            EventKind::Any,
            PathKind::Directory
        )])),
        "sentinel events never request traversal into a nested repository or claim it was modified"
    );
    Ok(())
}

#[test]
fn inventory_rechecks_exclusions_and_rediscovers_only_reenabled_subtrees() -> TestResult {
    let fixture = fixture()?;
    let root = fixture.path().canonicalize()?;
    std::fs::create_dir_all(root.join("visible/deep"))?;
    std::fs::create_dir_all(root.join("ignored/deep"))?;
    std::fs::write(root.join("ignored/deep/file"), "tracked later\n")?;
    std::fs::write(root.join(".gitignore"), "ignored/\n")?;
    let repo = open(&root)?;
    let index = repo.index_or_empty()?;
    let index = inventory::Index::new(&index, repo.config.fs_capabilities(None)?.ignore_case);
    let mut inventory = inventory::worktree_directories(&repo, &index)?;
    assert!(
        !inventory.watches.contains_key(&root.join("ignored")),
        "fully ignored directories have no watches"
    );

    std::fs::write(root.join(".gitignore"), "# Expose the subtree.\n")?;
    let discover = inventory.recheck(&open(&root)?, &index)?;
    assert_eq!(
        discover,
        HashSet::from([root.join("ignored")]),
        "only never-discovered subtrees need an initial walk"
    );
    assert_eq!(
        inventory.read_dir_calls, 0,
        "rule reevaluation uses the recorded directory inventory"
    );
    inventory = inventory::worktree_directories_reusing(&open(&root)?, &index, Some(&inventory), &discover)?;
    assert_eq!(
        inventory.read_dir_calls, 3,
        "discovery reads the root and newly exposed subtree, skipping visible/"
    );

    std::fs::write(root.join(".gitignore"), "ignored/\n")?;
    assert!(
        inventory.recheck(&open(&root)?, &index)?.is_empty(),
        "excluding a known directory requires no discovery"
    );
    assert_eq!(
        inventory.read_dir_calls, 0,
        "exclusion changes use the directory inventory without a walk"
    );
    std::fs::create_dir_all(root.join("ignored/new/cache/deep"))?;
    std::fs::write(root.join("ignored/new/.gitignore"), "cache/\n")?;
    std::fs::write(root.join(".gitignore"), "# Reenable the subtree.\n")?;
    let discover = inventory.recheck(&open(&root)?, &index)?;
    assert_eq!(
        discover,
        HashSet::from([root.join("ignored")]),
        "changes inside unwatched subtrees require local rediscovery"
    );
    inventory = inventory::worktree_directories_reusing(&open(&root)?, &index, Some(&inventory), &discover)?;
    assert!(
        !inventory.watches.contains_key(&root.join("ignored/new/cache")),
        "rediscovery applies ignore files created while unwatched"
    );
    std::fs::write(root.join(".gitignore"), "ignored/\n")?;
    inventory.recheck(&open(&root)?, &index)?;
    let before = inventory.index_fingerprint(&index)?;
    gix_testtools::git(&root, "add -f -- ignored/deep/file")?;
    let repo = open(&root)?;
    let index = repo.index_or_empty()?;
    let index = inventory::Index::new(&index, repo.config.fs_capabilities(None)?.ignore_case);
    assert_ne!(
        inventory.index_fingerprint(&index)?,
        before,
        "tracking an ignored path changes coverage"
    );
    let discover = inventory.recheck(&repo, &index)?;
    assert_eq!(
        discover,
        HashSet::from([root.join("ignored")]),
        "index changes rediscover only the newly covered ignored subtree"
    );
    inventory = inventory::worktree_directories_reusing(&repo, &index, Some(&inventory), &discover)?;
    assert!(
        inventory.watches.contains_key(&root.join("ignored")),
        "tracked paths retain coverage despite ignores"
    );
    Ok(())
}

#[test]
fn directory_changes_reuse_unaffected_recursive_subtrees() -> TestResult {
    let fixture = fixture()?;
    let root = fixture.path().canonicalize()?;
    std::fs::create_dir_all(root.join("visible/deep"))?;
    std::fs::create_dir_all(root.join("other/deep/deeper"))?;
    let repo = open(&root)?;
    let index = repo.index_or_empty()?;
    let index = inventory::Index::new(&index, repo.config.fs_capabilities(None)?.ignore_case);
    let inventory = inventory::worktree_directories(&repo, &index)?;
    std::fs::create_dir_all(root.join("visible/new/a/cache/deep"))?;
    std::fs::write(root.join("visible/new/.gitignore"), "cache/\n")?;
    let refreshed = inventory::worktree_directories_reusing(
        &repo,
        &index,
        Some(&inventory),
        &HashSet::from([root.join("visible/new")]),
    )?;
    assert_eq!(
        refreshed.read_dir_calls, 4,
        "only the changed branch and its containing directories are read"
    );
    assert!(
        !refreshed.watches.contains_key(&root.join("visible/new/a/cache")),
        "new nested ignores prune complete directories"
    );
    assert_eq!(
        refreshed.watches.get(&root.join("other")),
        Some(&true),
        "unaffected subtrees keep their recursive watches"
    );
    assert_eq!(
        refreshed.watches.get(&root.join("visible/deep")),
        Some(&true),
        "splitting a recursive root preserves its known siblings"
    );
    Ok(())
}

#[test]
fn directory_lookup_hashes_components_and_resolves_case_collisions() -> TestResult {
    let paths = [PathBuf::from("/repo/Src"), PathBuf::from("/repo/Ä")].into_iter();
    #[cfg(unix)]
    let paths = paths.chain([gix_path::from_bstr(crate::bstr::BStr::new(b"/repo/\xffDir"))?.into_owned()]);
    let paths: Vec<_> = paths.collect();
    let lookup = inventory::directory_lookup(paths.clone());
    for directory in paths {
        assert!(
            lookup
                .find(inventory::path_hash(&directory), |path| same_path(
                    path, &directory, false
                ))
                .is_some(),
            "native byte paths survive insertion without text conversion"
        );
    }
    for (query, ignore_case, found) in [
        ("/repo//./Src/", false, true),
        ("/REPO/src", true, true),
        ("/repo/src", false, false),
        ("/repo/ä", true, false),
        ("/repo/Src/file", true, false),
    ] {
        let query = Path::new(query);
        assert_eq!(
            lookup
                .find(inventory::path_hash(query), |path| same_path(query, path, ignore_case))
                .is_some(),
            found,
            "hash lookup uses native components and ASCII-only case rules for {query:?}"
        );
    }
    #[cfg(windows)]
    for (stored, query) in [
        (r"\\server\share\dir", r"//server/share/dir"),
        (r"\\.\COM42\dir", r"//./COM42/dir"),
        (r"C:\dir", r"c:/dir"),
    ] {
        let query = Path::new(query);
        let lookup = inventory::directory_lookup([PathBuf::from(stored)]);
        assert!(
            lookup
                .find(inventory::path_hash(query), |path| same_path(query, path, false))
                .is_some(),
            "equivalent Windows prefixes hash equally even when their raw spellings differ"
        );
    }
    Ok(())
}

#[test]
fn index_fingerprint_tracks_only_ignore_and_repository_entries() -> TestResult {
    use gix_index::entry::{Flags, Mode, Stage};

    let project = |entries: &[(&[u8], Mode, Flags)]| {
        let mut index = gix_index::State::new(gix_hash::Kind::Sha1);
        for &(path, mode, flags) in entries {
            index.dangerously_push_entry(
                Default::default(),
                gix_hash::ObjectId::null(gix_hash::Kind::Sha1),
                flags,
                mode,
                path.into(),
            );
        }
        index.sort_entries();
        inventory::index_fingerprint(&index)
    };
    let file = (b"dir/\xff".as_slice(), Mode::FILE, Flags::empty());
    let before = project(&[file])?;
    for (entries, changed, reason) in [
        (
            vec![(b"a".as_slice(), Mode::FILE, Flags::empty()), file],
            false,
            "ordinary file entries do not affect the coverage fingerprint",
        ),
        (
            vec![file, (b"z".as_slice(), Mode::FILE, Flags::empty())],
            false,
            "ordinary file entries do not affect the coverage fingerprint",
        ),
        (
            vec![(b"dir/x".as_slice(), file.1, file.2)],
            false,
            "ordinary file entries do not affect the coverage fingerprint",
        ),
        (
            vec![(file.0, Mode::SYMLINK, file.2)],
            false,
            "ordinary file entries do not affect the coverage fingerprint",
        ),
        (
            vec![(file.0, file.1, Flags::SKIP_WORKTREE)],
            false,
            "ordinary file entries do not affect the coverage fingerprint",
        ),
        (
            vec![(file.0, file.1, Flags::from_stage(Stage::Ours))],
            false,
            "ordinary file entries do not affect the coverage fingerprint",
        ),
        (
            vec![(file.0, file.1, Flags::FSMONITOR_VALID)],
            false,
            "unrelated flags do not affect coverage",
        ),
        (
            vec![(file.0, file.1, Flags::ASSUME_VALID)],
            false,
            "ordinary file entries do not affect the coverage fingerprint",
        ),
        (
            vec![(file.0, file.1, Flags::UPTODATE)],
            false,
            "ordinary file entries do not affect the coverage fingerprint",
        ),
        (
            vec![(b"submodule".as_slice(), Mode::COMMIT, Flags::empty()), file],
            true,
            "root submodule boundaries affect coverage",
        ),
        (
            vec![(b"sparse".as_slice(), Mode::DIR, Flags::SKIP_WORKTREE), file],
            true,
            "root sparse directories affect coverage",
        ),
        (vec![], false, "ordinary file removals do not affect coverage"),
    ] {
        let after = project(&entries)?;
        assert_eq!(before != after, changed, "{reason}");
    }
    let stages = [
        (file.0, Mode::SYMLINK, Flags::from_stage(Stage::Base)),
        (file.0, Mode::FILE, Flags::from_stage(Stage::Ours)),
    ];
    assert_eq!(
        project(&stages)?,
        project(&[stages[1], stages[0]])?,
        "backing storage order is irrelevant, including conflict stages with different modes"
    );
    let entries = [(b"a".as_slice(), file.1, file.2), file];
    assert_eq!(
        project(&entries)?,
        project(&[entries[1], entries[0]])?,
        "path offsets do not contribute to the fingerprint"
    );
    Ok(())
}

#[test]
fn index_fingerprint_tracks_ignore_blob_ids() -> TestResult {
    for (path, changed) in [
        (".gitignore", true),
        ("dir/.gitignore", true),
        ("dir/.GITIGNORE", true),
        ("dir/ordinary", false),
        ("dir/other.gitignore", false),
    ] {
        let mut index = gix_index::State::new(gix_hash::Kind::Sha1);
        index.dangerously_push_entry(
            Default::default(),
            gix_hash::ObjectId::null(gix_hash::Kind::Sha1),
            gix_index::entry::Flags::SKIP_WORKTREE,
            gix_index::entry::Mode::FILE,
            path.into(),
        );
        let before = inventory::index_fingerprint(&index)?;
        index.entries_mut()[0].id = gix_hash::ObjectId::empty_blob(gix_hash::Kind::Sha1);
        assert_eq!(
            before != inventory::index_fingerprint(&index)?,
            changed,
            "only ignore-rule contents can change coverage for {path}"
        );
    }
    Ok(())
}

#[test]
fn index_fingerprint_ignores_content_and_tracks_directory_topology() -> TestResult {
    let fixture = fixture()?;
    let root = fixture.path();
    std::fs::write(root.join("file"), "one\n")?;
    let stage = |path| -> TestResult {
        let status = gix_testtools::git_command(root).args(["add", path]).status()?;
        assert!(status.success(), "git stages {path} in the fixture");
        Ok(())
    };
    stage("file")?;
    let before = inventory::index_fingerprint(&*open(root)?.index_or_empty()?)?;
    std::fs::write(root.join("file"), "two\n")?;
    stage("file")?;
    let content = inventory::index_fingerprint(&*open(root)?.index_or_empty()?)?;
    assert_eq!(
        before, content,
        "object IDs and stat caches do not change watch topology"
    );
    std::fs::create_dir(root.join("new"))?;
    std::fs::write(root.join("new/file"), "new\n")?;
    stage("new/file")?;
    let directory = inventory::index_fingerprint(&*open(root)?.index_or_empty()?)?;
    assert_eq!(
        content, directory,
        "ordinary staging leaves directory coverage unchanged"
    );
    Ok(())
}

#[test]
fn metadata_directory_watches_exclude_ancestors_and_external_files() -> TestResult {
    let fixture = fixture()?;
    let external = gix_testtools::tempfile::tempdir()?;
    let config = external.path().join("config");
    let ignore = external.path().join("ignore");
    let attributes = external.path().join("attributes");
    std::fs::write(&config, "[monitor]\nvalue = before\n")?;
    std::fs::write(&ignore, "ignored\n")?;
    std::fs::write(&attributes, "* text\n")?;
    let open = || {
        let mut options = crate::open::Options::isolated()
            .system_config_path(&config)
            .config_overrides([
                format!("core.excludesFile={}", ignore.display()),
                format!("core.attributesFile={}", attributes.display()),
            ]);
        options.permissions.config.system = true;
        crate::open_opts(fixture.path(), options)
    };
    let repo = open()?;
    let mut layout = Layout::from_repository(&repo)?;
    let root = layout.worktree.clone();
    let external_root = external.path().canonicalize()?;
    let is_local = |path: &Path| {
        path.starts_with(&layout.git_dir)
            || path.starts_with(&layout.common_dir)
            || root.as_ref().is_some_and(|root| path.starts_with(root))
    };
    assert!(
        layout
            .dependencies
            .iter()
            .all(|dependency| is_local(&dependency.path) || dependency.kind != DependencyKind::Attributes),
        "external attributes stay outside built-in notification coverage: {:?}",
        layout.dependencies
    );
    assert!(
        layout.dependencies.contains(&Dependency {
            path: external_root.join("config"),
            kind: DependencyKind::Configuration,
        }),
        "external configuration is retained for file-name watches"
    );
    for worktree in [root, None] {
        layout.worktree = worktree;
        let watches = inventory::metadata_watches(&layout, None, false)?;
        assert!(
            watches.keys().all(|path| path.starts_with(&layout.git_dir)
                || path.starts_with(&layout.common_dir)
                || layout.worktree.as_ref().is_some_and(|root| path.starts_with(root))),
            "normal and bare directory watches exclude repository ancestors and unrelated paths: {watches:?}"
        );
        assert!(
            watches.contains_key(&layout.git_dir),
            "local HEAD, configuration and index files remain covered"
        );
        assert!(
            watches.contains_key(&layout.common_dir.join("info")),
            "repository-local ignore and attribute files remain covered"
        );
    }
    std::fs::write(&config, "[monitor]\nvalue = after\n")?;
    assert_eq!(
        open()?
            .config_snapshot()
            .string("monitor.value")
            .map(|value| value.to_vec()),
        Some(b"after".to_vec()),
        "reopening naturally reads external configuration without a watcher"
    );
    drop(repo);
    layout.dependencies.retain(|dependency| {
        layout.git_dir.starts_with(&dependency.path) || dependency.path.starts_with(&layout.git_dir)
    });
    std::fs::remove_dir_all(&layout.git_dir)?;
    assert!(
        inventory::metadata_watches(&layout, None, false)?.is_empty(),
        "a missing repository root does not broaden coverage to its parent"
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn retargeting_an_external_ignore_watch_invalidates_ignores_only() -> TestResult {
    let fixture = fixture()?;
    let external = gix_testtools::tempfile::tempdir()?;
    let root = external.path().canonicalize()?;
    let ignore = root.join("ignore");
    let old = root.join("old");
    let new = root.join("new");
    let replacement = root.join("replacement");
    std::fs::write(&old, "ignored/\n")?;
    std::fs::write(&new, "other/\n")?;
    std::os::unix::fs::symlink(&old, &ignore)?;
    std::os::unix::fs::symlink(&new, &replacement)?;
    let open = || {
        crate::open_opts(
            fixture.path(),
            crate::open::Options::isolated().config_overrides([format!("core.excludesFile={}", ignore.display())]),
        )
    };
    let mut monitor = open()?.monitor(Options {
        watch_pool: Some(plumbing::WatchPool::default()),
        metadata_debounce: Duration::ZERO,
        max_latency: Duration::ZERO,
        ..Default::default()
    })?;
    let now = Instant::now();
    let outcome = monitor.service(now, open);
    assert!(outcome.errors.is_empty(), "registration succeeds: {:?}", outcome.errors);
    let poll_ignores = |monitor: &mut RepositoryMonitor| {
        monitor
            .external_files
            .poll(now, &monitor.options, &mut Outcome::default(), &mut monitor.backlog)
            .ignores
    };
    assert!(
        !poll_ignores(&mut monitor),
        "the initial scan already covers registration"
    );
    monitor.external_files.rescan(now, &mut Statistics::default());
    assert!(
        poll_ignores(&mut monitor),
        "reinstallation must cover the gap in observation"
    );
    for _ in 0..2 {
        let outcome = monitor.service(Instant::now(), open);
        assert!(outcome.errors.is_empty(), "registration succeeds: {:?}", outcome.errors);
    }
    assert!(
        !monitor.metadata.registered.keys().any(|path| root.starts_with(path)),
        "the pool has no directory watch covering the external ignore file's parent"
    );
    assert_eq!(
        monitor.external_files.registered_len(),
        1,
        "the symlink is watched by name"
    );
    // Observe the file watch without unrelated startup FSEvents from the new repository.
    monitor.metadata.watcher = None;
    monitor.worktree.watcher = None;
    monitor.take_changes(Instant::now());
    std::fs::rename(&replacement, &ignore)?;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let now = Instant::now();
        let mut outcome = Outcome::default();
        monitor.poll(now, &mut outcome);
        assert!(
            outcome.errors.is_empty(),
            "atomic retargeting keeps coverage: {:?}",
            outcome.errors
        );
        let changes = monitor.take_changes(now);
        if changes.ignores {
            assert_eq!(
                changes,
                Changes {
                    ignores: true,
                    worktree: Some(Scope::All),
                    ..Changes::default()
                },
                "external file changes refresh ignore rules and worktree coverage"
            );
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the watcher observes the name being retargeted"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        monitor
            .layout
            .dependencies
            .iter()
            .any(|dependency| dependency.path == ignore)
            && !monitor
                .layout
                .dependencies
                .iter()
                .any(|dependency| dependency.path == new),
        "the external file watch owns the configured name across retargeting"
    );
    monitor.update_checkout_filter(Some(Vec::new()))?;
    assert!(
        monitor.external_files.native.is_none() && monitor.external_files.retry.is_none(),
        "disabling checkout coverage releases the external ignore watch"
    );
    Ok(())
}

#[test]
fn metadata_inventory_limits_linked_worktrees_to_administrative_roots() -> TestResult {
    let fixture = fixture()?;
    let repo = open(fixture.path())?;
    let mut layout = Layout::from_repository(&repo)?;
    let worktrees = layout.common_dir.join("worktrees");
    for path in [
        "current/refs/worktree/tix/pins",
        "current/rebase-merge",
        "other/refs/worktree/tix/pins",
        "other/logs/refs/worktree/tix",
        "other/rebase-merge",
        "incomplete",
    ] {
        std::fs::create_dir_all(worktrees.join(path))?;
    }
    for git_dir in [layout.common_dir.clone(), worktrees.join("current")] {
        layout.git_dir = git_dir;
        layout.index = layout.git_dir.join("index");
        let dependencies = inventory::dependency_watches(&layout);
        assert!(
            dependencies.values().all(|recursive| !recursive),
            "ignore-aware dependencies never recursively inventory refs or operation state"
        );
        for directory in [&layout.git_dir, &layout.common_dir] {
            assert!(
                dependencies.contains_key(directory),
                "private and shared roots cover HEAD, configuration and layout dependencies"
            );
        }
        assert!(
            !dependencies.contains_key(&worktrees) && !dependencies.contains_key(&worktrees.join("other")),
            "worktree-only coverage does not enumerate linked-worktree membership"
        );
        let watches = inventory::metadata_watches(&layout, None, false)?;
        assert_eq!(
            watches.get(&worktrees),
            Some(&false),
            "worktree membership needs only immediate directory entries"
        );
        for name in ["current", "other", "incomplete"] {
            let directory = worktrees.join(name);
            assert_eq!(
                watches.get(&directory),
                Some(&false),
                "each administrative root is watched even before its gitdir file exists"
            );
            if directory != layout.git_dir {
                for relative in ["refs", "logs", "rebase-merge"] {
                    let nested = directory.join(relative);
                    assert!(
                        !watches
                            .iter()
                            .any(|(root, recursive)| *recursive && nested.starts_with(root)),
                        "foreign {name}/{relative} must not have recursive coverage"
                    );
                }
            }
        }
        for directory in [&layout.common_dir, &layout.git_dir] {
            assert_eq!(
                watches.get(&directory.join("refs")),
                Some(&true),
                "shared and current-worktree references retain recursive coverage"
            );
        }
        if layout.git_dir != layout.common_dir {
            assert_eq!(
                watches.get(&layout.git_dir.join("rebase-merge")),
                Some(&true),
                "the current worktree's operation state retains recursive coverage"
            );
        }
    }
    Ok(())
}

#[test]
fn linked_worktree_membership_reconciles_shallow_watches() -> TestResult {
    let fixture = fixture()?;
    let root = fixture.path();
    let mut monitor = open(root)?.monitor(Options {
        worktree_coverage: None,
        ..Options::default()
    })?;
    let now = Instant::now();
    for _ in 0..2 {
        let outcome = monitor.service(now, || open(root));
        assert!(
            outcome.errors.is_empty(),
            "startup installs and verifies metadata watches"
        );
    }

    let worktrees = monitor.layout.common_dir.join("worktrees");
    let added = worktrees.join("new");
    std::fs::create_dir_all(&added)?;
    monitor.observe(&event(&worktrees, EventKind::Create, PathKind::Directory), false, now);
    let outcome = monitor.service(now, || open(root));
    assert!(outcome.errors.is_empty(), "first-worktree discovery succeeds");
    assert_eq!(
        monitor.metadata.registered.get(&worktrees),
        Some(&false),
        "the first linked worktree installs shallow membership coverage"
    );
    assert_eq!(
        monitor.metadata.registered.get(&added),
        Some(&false),
        "an incomplete worktree is covered before HEAD and gitdir are written"
    );

    let head = added.join("HEAD");
    std::fs::write(&head, "ref: refs/heads/topic\n")?;
    monitor.observe(&modified(&head), false, now);
    let now = now + Duration::from_millis(250);
    let outcome = monitor.service(now, || open(root));
    assert!(outcome.errors.is_empty(), "completing HEAD preserves native coverage");
    assert!(
        outcome.changes.references && outcome.changes.layout,
        "HEAD changes remain visible after a shallow subscription is installed"
    );

    std::fs::remove_dir_all(&added)?;
    monitor.observe(&event(&added, EventKind::Remove, PathKind::Directory), false, now);
    let outcome = monitor.service(now, || open(root));
    assert!(
        outcome.errors.iter().all(|error| error.is_conflict()
            || error
                .downcast_any_ref::<std::io::Error>()
                .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound)),
        "removing a native watch can report lost coverage or its missing root: {:?}",
        outcome.errors
    );
    let outcome = monitor.service(now + monitor.options.retry_interval, || open(root));
    assert!(
        outcome.errors.is_empty(),
        "worktree removal restores coverage after any native loss: {:?}",
        outcome.errors
    );
    assert!(
        !monitor.metadata.registered.contains_key(&added),
        "removed administrative directories release their subscriptions"
    );
    assert_eq!(
        monitor.metadata.registered.get(&worktrees),
        Some(&false),
        "membership remains observable after the last linked worktree disappears"
    );
    Ok(())
}

#[test]
fn metadata_inventory_reports_unreadable_worktree_membership() -> TestResult {
    let fixture = fixture()?;
    let repo = open(fixture.path())?;
    let layout = Layout::from_repository(&repo)?;
    std::fs::write(layout.common_dir.join("worktrees"), "not a directory\n")?;
    assert!(
        inventory::dependency_watches(&layout)
            .values()
            .all(|recursive| !recursive),
        "worktree-only dependencies do not inspect unrelated linked-worktree membership"
    );
    assert!(
        inventory::metadata_watches(&layout, None, false).is_err(),
        "an unreadable worktree inventory cannot silently certify incomplete coverage"
    );
    std::fs::write(&layout.index, "invalid index\n")?;
    let mut monitor = monitor();
    monitor.options.metadata = false;
    monitor.options.worktree_coverage = Some(WorktreeCoverage::All);
    let mut statistics = Statistics::default();
    let mut errors = Vec::new();
    monitor.maintain(&repo, Instant::now(), &mut statistics, &mut errors)?;
    assert!(
        errors.is_empty(),
        "all coverage needs neither the index nor metadata inventory"
    );
    assert!(
        monitor.metadata.watcher.is_none()
            && monitor.layout.dependencies.is_empty()
            && monitor.index_fingerprint.is_none(),
        "all coverage retains no ignore/config dependencies or index fingerprint"
    );
    assert_eq!(
        statistics.added, 1,
        "classified all coverage needs only a single recursive root watch"
    );
    Ok(())
}

#[test]
fn missing_dependencies_follow_the_nearest_existing_ancestor() -> TestResult {
    let fixture = fixture()?;
    let repo = open(fixture.path())?;
    let mut layout = Layout::from_repository(&repo)?;
    let root = layout.worktree.clone().expect("fixture has a worktree");
    let dependency = root.join("missing/deeper/config");
    layout.dependencies.push(Dependency {
        path: dependency.clone(),
        kind: DependencyKind::Configuration,
    });
    assert!(
        inventory::metadata_watches(&layout, None, false)?.contains_key(&root),
        "missing parents are observed through an existing ancestor"
    );
    std::fs::create_dir_all(root.join("missing/deeper"))?;
    let (changes, refresh) = classify_metadata(&root.join("missing"), &layout, false);
    assert!(
        changes.configuration && refresh,
        "creating an ancestor rediscovers the dependency's parent"
    );
    assert!(
        inventory::metadata_watches(&layout, None, false)?
            .contains_key(dependency.parent().expect("dependency has parent")),
        "registration advances as missing ancestors appear"
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn physical_roots_and_config_symlink_replacements_are_both_observed() -> TestResult {
    let fixture = fixture()?;
    let root = fixture.path();
    let target = root.join("actual-config");
    std::fs::rename(root.join(".git/config"), &target)?;
    std::os::unix::fs::symlink(&target, root.join(".git/config"))?;
    let repo = open(root)?;
    let layout = Layout::from_repository(&repo)?;
    let physical_root = root.canonicalize()?;
    assert_eq!(
        layout.worktree.as_ref(),
        Some(&physical_root),
        "native registrations use the physical root spelling"
    );
    for path in [physical_root.join(".git/config"), physical_root.join("actual-config")] {
        assert!(
            layout.dependencies.iter().any(|dependency| dependency.path == path),
            "{} remains a configuration dependency",
            path.display()
        );
        assert!(
            classify_metadata(&path, &layout, false).0.configuration,
            "both symlink replacement and target edits invalidate configuration"
        );
    }
    let relative = absolute_path(Path::new("missing/config"), &physical_root, false)?;
    assert_eq!(
        relative,
        physical_root.join("missing/config"),
        "relative missing paths are made absolute"
    );
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn unicode_and_case_aliases_use_the_native_physical_root_without_precomposition() -> TestResult {
    let fixture = fixture()?;
    let root = fixture.path().join("Cafe\u{301}");
    std::fs::create_dir(&root)?;
    let status = gix_testtools::git_command(&root)
        .args(["init", "--quiet", "--initial-branch=main"])
        .status()?;
    assert!(
        status.success(),
        "the repository initializes under its physical spelling"
    );
    let config_path = root.join(".git/config");
    let mut config = std::fs::read_to_string(&config_path)?;
    config.push_str("\n[include]\npath = ../missing/deeper/config\n");
    std::fs::write(config_path, config)?;
    let physical = root.canonicalize()?;
    for name in ["Café", "CAFÉ"] {
        let alias = fixture.path().join(name);
        if !alias.exists() {
            continue;
        }
        let mut options = crate::open::Options::isolated()
            .config_overrides(["core.precomposeUnicode=false", "core.ignoreCase=false"]);
        options.permissions.config.includes = true;
        let repo = crate::open_opts(&alias, options)?;
        let mut monitor = repo.monitor(Options::default())?;
        monitor.observe(&modified(physical.join("tracked")), true, Instant::now());
        assert_eq!(
            monitor.pending_worktree.immediate.worktree,
            Some(Scope::Paths(vec![path_change(
                "tracked",
                EventKind::Modify,
                PathKind::File
            )])),
            "native events still reach a repository opened through the {name:?} alias"
        );
        assert!(
            classify_metadata(&physical.join(".git/HEAD"), monitor.layout(), false)
                .0
                .references,
            "native metadata paths also match the physical repository spelling"
        );
        assert_eq!(
            monitor.layout().index,
            physical.join(".git/index"),
            "an index that has not been created yet uses its physical existing parent"
        );
        monitor.observe(&modified(physical.join(".git/index")), true, Instant::now());
        assert!(
            monitor.pending_worktree.immediate.index,
            "native index events invalidate the selected index"
        );
        assert!(
            monitor.layout().dependencies.iter().any(|source| {
                source.kind == DependencyKind::Configuration && source.path == physical.join("missing/deeper/config")
            }),
            "missing configuration includes retain their dependency under the physical root"
        );
        assert_eq!(
            absolute_path(&alias.join("missing/deeper/config"), fixture.path(), false)?,
            physical.join("missing/deeper/config"),
            "missing dependency suffixes retain the existing ancestor's physical spelling"
        );
        let index = repo.index_or_empty()?;
        let index = inventory::Index::new(&index, repo.config.fs_capabilities(None)?.ignore_case);
        let directories = inventory::worktree_directories(&repo, &index)?;
        assert!(
            directories.paths.contains_key(&physical) && !directories.paths.contains_key(&physical.join(".git")),
            "worktree inventory shares physical spelling and still excludes its administrative directory"
        );
    }
    Ok(())
}

#[test]
fn startup_verifies_registration_once_and_unchanged_sets_are_stable() -> TestResult {
    let fixture = fixture()?;
    let root = fixture.path();
    let mut monitor = open(root)?.monitor(Options::default())?;
    let now = Instant::now();
    let mut opens = 0;
    let mut opener = || {
        opens += 1;
        open(root)
    };
    let initial = monitor.service(now, &mut opener);
    assert!(
        initial.errors.is_empty(),
        "initial registration succeeds: {:?}",
        initial.errors
    );
    assert!(
        initial.changes.references && initial.changes.index,
        "installing watches requests a complete baseline"
    );
    assert_eq!(
        monitor.next_timeout(now),
        Some(Duration::ZERO),
        "installation races require a later inventory verification"
    );
    let verified = monitor.service(now, &mut opener);
    assert!(
        verified.errors.is_empty(),
        "verification succeeds: {:?}",
        verified.errors
    );
    assert_eq!(opens, 2, "each service call opens at most once");
    assert!(
        monitor.maintenance.is_none(),
        "an unchanged inventory does not keep scheduling scans"
    );
    assert_eq!(
        (verified.statistics.added, verified.statistics.removed),
        (0, 0),
        "verification does not churn native registrations"
    );
    Ok(())
}

#[test]
fn head_changes_rediscover_branch_conditioned_dependencies() -> TestResult {
    let fixture = fixture()?;
    let root = fixture.path();
    let config = root.join(".git/config");
    let mut contents = std::fs::read_to_string(&config)?;
    contents.push_str(
        "\n[includeIf \"onbranch:main\"]\npath = main-config\n[includeIf \"onbranch:other\"]\npath = other-config\n",
    );
    std::fs::write(config, contents)?;
    let open = || {
        let mut options = crate::open::Options::isolated();
        options.permissions.config.includes = true;
        crate::open_opts(root, options)
    };
    let mut monitor = open()?.monitor(Options::default())?;
    assert!(
        monitor
            .layout
            .dependencies
            .iter()
            .any(|dependency| dependency.path.ends_with("main-config")),
        "initial dependencies reflect the current branch"
    );
    std::fs::write(root.join(".git/HEAD"), "ref: refs/heads/other\n")?;
    let now = Instant::now();
    monitor.observe(&modified(monitor.layout.git_dir.join("HEAD")), false, now);
    let outcome = monitor.service(now, open);
    assert!(
        outcome.errors.is_empty(),
        "branch dependency rediscovery succeeds: {:?}",
        outcome.errors
    );
    assert!(
        outcome.changes.configuration,
        "switching conditional includes invalidates loaded configuration"
    );
    assert!(
        monitor
            .layout
            .dependencies
            .iter()
            .any(|dependency| dependency.path.ends_with("other-config")),
        "the newly active missing include is observed"
    );
    assert!(
        !monitor
            .layout
            .dependencies
            .iter()
            .any(|dependency| dependency.path.ends_with("main-config")),
        "inactive include paths are removed"
    );
    Ok(())
}

#[test]
fn head_changes_refresh_coverage_with_unchanged_dependency_paths() -> TestResult {
    let fixture = fixture()?;
    let root = fixture.path();
    let config = root.join(".git/config");
    let mut contents = std::fs::read_to_string(&config)?;
    contents.push_str(
        "
[include]
    path = case-config
[core]
    ignoreCase = true
[includeIf \"onbranch:other\"]
    path = case-config
",
    );
    std::fs::write(config, contents)?;
    std::fs::write(
        root.join(".git/case-config"),
        "[core]
    ignoreCase = false
",
    )?;
    std::fs::write(root.join(".gitignore"), "*.ignored\n")?;
    std::fs::create_dir(root.join("FILE.IGNORED"))?;
    let open = || {
        let mut options = crate::open::Options::isolated();
        options.permissions.config.includes = true;
        crate::open_opts(root, options)
    };
    let mut monitor = open()?.monitor(Options::default())?;
    let now = Instant::now();
    for _ in 0..2 {
        let out = monitor.service(now, open);
        assert!(out.errors.is_empty(), "initial coverage succeeds: {:?}", out.errors);
    }
    let dependencies = monitor.layout.dependencies.clone();
    assert!(
        !monitor.worktree.registered.contains_key(&root.join("FILE.IGNORED")),
        "the initial effective case setting excludes the uppercase directory"
    );

    std::fs::write(root.join(".git/HEAD"), "ref: refs/heads/other\n")?;
    let repo = open()?;
    assert!(
        !repo.filesystem_options()?.ignore_case,
        "the repeated conditional include changes effective configuration without adding a source path"
    );
    monitor.observe(&modified(monitor.layout.git_dir.join("HEAD")), false, now);
    monitor.maintain(&repo, now, &mut Statistics::default(), &mut Vec::new())?;
    assert_eq!(
        monitor.layout.dependencies, dependencies,
        "deduplicated dependency paths cannot detect changed include precedence"
    );
    assert_eq!(
        monitor.worktree.registered.get(
            &monitor
                .layout
                .worktree
                .as_ref()
                .expect("fixture has a worktree")
                .join("FILE.IGNORED")
        ),
        Some(&plumbing::Watcher::supports_native_recursive_watches()),
        "HEAD refreshes backend-appropriate coverage even when configuration dependency paths are unchanged"
    );
    let changes = monitor.take_changes(now + monitor.options.metadata_debounce);
    assert!(
        changes.configuration && changes.worktree == Some(Scope::All),
        "consumers must re-evaluate configuration and worktree state after branch-conditioned settings change"
    );
    Ok(())
}

#[test]
fn a_missing_initial_watch_does_not_prevent_other_subscriptions() -> TestResult {
    let root = gix_testtools::tempfile::tempdir()?;
    let path = root.path().canonicalize()?;
    let mut monitor = monitor();
    monitor.options.watch_pool = Some(plumbing::WatchPool::default());
    monitor.worktree.registered = BTreeMap::from([(path.join("vanished"), true)]);
    monitor.metadata.registered.insert(path, false);
    let mut out = Outcome::default();
    monitor.install_initial_watches(&mut out);
    assert_eq!(out.errors.len(), 1, "only the vanished path failed");
    assert_eq!(out.statistics.added, 1, "only successful registrations count");
    assert!(monitor.metadata.watcher.is_some(), "metadata remains watched");
    assert!(monitor.worktree.rebuild, "checkout coverage needs repair");
    Ok(())
}

#[test]
fn pooled_worktrees_recheck_ignores_changed_during_registration() -> TestResult {
    use gix_parallel::{Mutable, OwnShared, lock};

    let fixture = gix_testtools::scripted_fixture_writable("make_notify_worktrees.sh")?;
    let root = fixture.path().canonicalize()?;
    let linked = root.join("linked-b");
    let pool = plumbing::WatchPool::new(plumbing::Options {
        backend: plumbing::BackendMode::Poll,
        poll_interval: Duration::from_secs(60),
        ..Default::default()
    })?;
    // Adding the checkouts below a shallow parent forces a synchronous pool replacement
    // after discovery. An independent root would keep its baseline and never wake here.
    let mut subscriber = pool.watcher();
    subscriber.replace([plumbing::Watch {
        path: root.clone(),
        recursive: false,
    }])?;
    assert_eq!(
        subscriber.drain(plumbing::Budget::default()).loss,
        Some(plumbing::Loss::WatchSetChanged)
    );
    let change = OwnShared::new(Mutable::new(None::<PathBuf>));
    subscriber.set_waker({
        let change = change.clone();
        move || {
            if let Some(path) = lock(&change).take() {
                std::fs::write(path, "").expect("the disposable checkout can be unignored during registration");
            }
        }
    });
    let main = root.join("main");
    let mut monitor = open(&main)?.monitor(Options {
        all_worktrees: true,
        watch_pool: Some(pool),
        worktree_coverage: Some(WorktreeCoverage::ExcludeIgnoredFiles),
        ..Options::default()
    })?;
    *lock(&change) = Some(linked.join(".gitignore"));
    let now = Instant::now();
    let git_dir = main.join(".git/worktrees/linked-b");
    let watched = |monitor: &RepositoryMonitor| {
        monitor.other_worktrees[&git_dir]
            .worktree
            .registered
            .contains_key(&linked.join("ignored"))
    };
    let initial = monitor.service(now, || open(&main));
    assert!(initial.errors.is_empty(), "{:?}", initial.errors);
    assert!(lock(&change).is_none(), "the change happened during registration");
    assert!(!watched(&monitor), "discovery used the original ignores");
    let verified = monitor.service(now, || open(&main));
    assert!(verified.errors.is_empty(), "{:?}", verified.errors);
    assert!(watched(&monitor), "verification covers the newly visible subtree");
    Ok(())
}

#[test]
fn all_worktrees_share_metadata_and_settle_without_reopening() -> TestResult {
    // Writable fixture copies emit FSEvents on their source; isolate this synthetic timeline.
    let (fixture, ()) = gix_testtools::scripted_fixture_read_only_with_post("make_notify_worktrees.sh", 3, |_| Ok(()))?;
    let root = fixture.join("main");
    let mut monitor = open(&root)?.monitor(Options {
        all_worktrees: true,
        ..Options::default()
    })?;
    let now = Instant::now();
    let initial = monitor.service(now, || open(&root));
    assert!(
        initial.errors.is_empty(),
        "initial union registration succeeds: {:?}",
        initial.errors
    );
    assert_eq!(
        monitor.other_worktrees.len(),
        2,
        "both sibling checkouts are discovered"
    );
    assert_eq!(
        initial.other_worktrees.len(),
        2,
        "each discovered checkout has one baseline"
    );
    assert!(
        initial
            .other_worktrees
            .iter()
            .all(|change| matches!(change.kind, WorktreeChange::Added)),
        "Added establishes the baseline without a redundant startup Changed event"
    );
    let registrations = monitor.metadata.registered.len()
        + monitor.worktree.registered.len()
        + monitor
            .other_worktrees
            .values()
            .map(|other| other.worktree.registered.len())
            .sum::<usize>();
    assert_eq!(
        initial.statistics.added, registrations,
        "only the owner registers shared metadata"
    );
    assert_eq!(
        monitor.metadata.registered.get(&monitor.layout.common_dir.join("refs")),
        Some(&true),
        "shared refs have one recursive registration"
    );
    for other in monitor.other_worktrees.values() {
        assert!(
            other.directory_inventory.is_some() && other.inventory_verify,
            "initial metadata registration preserves the newly discovered inventory for verification"
        );
        assert!(
            other.metadata.watcher.is_none(),
            "additional checkouts never allocate a metadata watcher"
        );
        assert!(
            other
                .worktree
                .registered
                .keys()
                .all(|path| path.starts_with(other.layout.worktree.as_ref().expect("checkout"))),
            "private index subscriptions belong to the union, not checkout streams"
        );
    }
    let verified = monitor.service(now, || open(&root));
    assert!(
        verified.errors.is_empty(),
        "inventory verification succeeds: {:?}",
        verified.errors
    );
    assert_eq!(
        (verified.statistics.added, verified.statistics.removed),
        (0, 0),
        "verification leaves registrations unchanged"
    );
    assert!(
        monitor.maintenance.is_none()
            && monitor
                .other_worktrees
                .values()
                .all(|other| other.maintenance.is_none()),
        "every inventory settles after verification"
    );
    monitor.service(now, || panic!("idle monitors must not reopen repositories"));
    // A checkout root has both a shallow shared metadata watch and its own worktree watch.
    let git_dir = monitor.layout.common_dir.join("worktrees/linked-a");
    let worktree = monitor.other_worktrees[&git_dir]
        .layout
        .worktree
        .clone()
        .expect("linked checkout");
    let changed = event(worktree.join("Cargo.lock"), EventKind::Any, PathKind::File);
    monitor.observe(&changed, false, now);
    for other in monitor.other_worktrees.values_mut() {
        other.observe(&changed, false, now);
        if other.layout.git_dir == git_dir {
            other.observe(&changed, true, now);
        }
    }
    let now = now + monitor.options.metadata_debounce;
    let out = monitor.service(now, || panic!("a known file path requires no coverage repair"));
    assert!(out.changes.is_empty(), "the primary checkout stays current");
    let path = path_change("Cargo.lock", EventKind::Any, PathKind::File);
    assert_eq!(
        out.other_worktrees,
        [WorktreeChanges {
            registration: Some("linked-a".into()),
            git_dir,
            worktree,
            kind: WorktreeChange::Changed(Changes {
                worktree: Some(Scope::Paths(vec![path])),
                ..Changes::default()
            }),
        }],
        "an unknown operation only invalidates the file in its own checkout"
    );
    monitor.coverage_lost(false, now);
    assert!(
        monitor
            .other_worktrees
            .values()
            .all(|other| other.pending_worktree.immediate.worktree == Some(Scope::All)),
        "union loss invalidates every checkout baseline"
    );
    let options = Options {
        worktree_coverage: None,
        ..monitor.options().clone()
    };
    drop(monitor);
    monitor = open(&root)?.monitor(options)?;
    assert!(
        monitor.other_worktrees.is_empty(),
        "construction defers metadata-only checkout discovery"
    );
    let disabled = monitor.service(Instant::now(), || open(&root));
    assert!(
        disabled.errors.is_empty() && disabled.other_worktrees.len() == 2 && monitor.other_worktrees.len() == 2,
        "metadata-only service discovers private metadata streams"
    );
    let options = Options {
        worktree_coverage: Some(WorktreeCoverage::ExcludeIgnoredFiles),
        ..monitor.options().clone()
    };
    drop(monitor);
    monitor = open(&root)?.monitor(options)?;
    let enabled = monitor.service(Instant::now(), || open(&root));
    assert!(
        enabled.errors.is_empty()
            && enabled.other_worktrees.len() == 2
            && enabled
                .other_worktrees
                .iter()
                .all(|change| matches!(change.kind, WorktreeChange::Added)),
        "enabling coverage establishes fresh Added baselines"
    );
    Ok(())
}

#[test]
fn all_worktrees_retry_backoff_covers_overdue_child_maintenance() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only("make_notify_worktrees.sh")?;
    let root = fixture.join("main");
    let mut monitor = open(&root)?.monitor(Options {
        all_worktrees: true,
        ..Options::default()
    })?;
    let now = Instant::now();
    for _ in 0..2 {
        let out = monitor.service(now, || open(&root));
        assert!(out.errors.is_empty(), "startup succeeds: {:?}", out.errors);
    }
    monitor
        .other_worktrees
        .values_mut()
        .next()
        .expect("linked checkout")
        .maintenance = Some(now);
    let out = monitor.service(now, || {
        Err(message("temporarily unavailable selected repository").raise())
    });
    assert_eq!(out.errors.len(), 1, "opening failure is reported once");
    assert!(
        monitor.next_timeout(now).is_some_and(|timeout| !timeout.is_zero()),
        "overdue children cannot bypass the coordinator's retry interval"
    );
    monitor.service(now, || panic!("failed maintenance must wait for retry backoff"));
    Ok(())
}

#[test]
fn all_worktrees_retry_backoff_covers_overdue_undiscovered_worktrees() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only("make_notify_worktrees.sh")?;
    let root = fixture.join("main");
    let mut monitor = open(&root)?.monitor(Options {
        all_worktrees: true,
        ..Options::default()
    })?;
    let mut now = Instant::now();
    for _ in 0..2 {
        let out = monitor.service(now, || open(&root));
        assert!(out.errors.is_empty(), "startup succeeds: {:?}", out.errors);
    }
    let git_dir = monitor.layout.common_dir.join("worktrees/linked-a");
    monitor
        .other_worktrees
        .remove(&git_dir)
        .expect("discovered linked checkout");
    monitor.undiscovered_worktrees.insert(git_dir.clone(), now);
    monitor.maintenance = Some(now);
    for _ in 0..2 {
        let out = monitor.service(now, || {
            Err(message("temporarily unavailable selected repository").raise())
        });
        assert_eq!(out.errors.len(), 1, "the coordinator reports its opening failure once");
        let retry = now + monitor.options.retry_interval;
        assert_eq!(
            monitor.undiscovered_worktrees.get(&git_dir),
            Some(&retry),
            "coordinator failure postpones overdue undiscovered entries just like known children"
        );
        assert_eq!(
            monitor.maintenance,
            Some(retry),
            "the old map deadline cannot override retry backoff"
        );
        assert!(
            monitor.next_timeout(now).is_some_and(|timeout| !timeout.is_zero()),
            "undiscovered entries cannot cause a busy loop after coordinator failure"
        );
        let idle = monitor.service(now, || panic!("failed discovery must wait for retry backoff"));
        assert!(
            idle.errors.is_empty(),
            "service before the retry deadline does not repeat the error"
        );
        now = retry;
    }
    Ok(())
}

#[test]
fn bare_main_without_checkout_recovers_undiscovered_registration() -> TestResult {
    // Writable fixture copies emit FSEvents on their source; isolate this synthetic timeline.
    let (fixture, ()) = gix_testtools::scripted_fixture_read_only_with_post("make_notify_worktrees.sh", 3, |_| Ok(()))?;
    let root = fixture.join("bare-a");
    let mut monitor = open(&root)?.monitor(Options {
        all_worktrees: true,
        ..Options::default()
    })?;
    let now = Instant::now();
    let main_git_dir = monitor.layout.common_dir.clone();
    for _ in 0..2 {
        let out = monitor.service(now, || open(&root));
        assert!(out.errors.is_empty(), "startup succeeds: {:?}", out.errors);
        assert!(
            out.other_worktrees.iter().all(|change| change.git_dir != main_git_dir),
            "a bare main has no checkout baseline or lifecycle event"
        );
    }
    monitor.undiscovered_worktrees.insert(main_git_dir.clone(), now);
    monitor.maintenance = Some(now);
    let recovered = monitor.service(now, || open(&root));
    assert!(
        recovered.errors.is_empty(),
        "rediscovery of the bare main succeeds: {:?}",
        recovered.errors
    );
    assert!(
        monitor.undiscovered_worktrees.is_empty(),
        "successfully discovering that the main is bare clears its previous failure deadline"
    );
    assert!(
        recovered.changes.is_empty() && recovered.other_worktrees.is_empty(),
        "an absent bare-main checkout neither publishes Added nor invalidates healthy checkouts"
    );
    assert!(
        !monitor.other_worktrees.contains_key(&main_git_dir),
        "a bare main never becomes a checkout monitor"
    );
    assert!(
        monitor.maintenance.is_none()
            && monitor
                .other_worktrees
                .values()
                .all(|other| other.maintenance.is_none()),
        "all inventories settle after rediscovering the bare main"
    );
    let idle = monitor.service(now + monitor.options.retry_interval, || {
        panic!("a recovered bare main must not schedule endless rediscovery")
    });
    assert!(
        idle.errors.is_empty() && idle.changes.is_empty() && idle.other_worktrees.is_empty(),
        "the old retry deadline remains cleared without generating a bare-main baseline"
    );
    Ok(())
}

#[test]
fn disabled_checkout_coverage_retains_all_worktree_metadata_routing() -> TestResult {
    // Isolate this synthetic timeline from native events emitted by writable fixture copies.
    let (fixture, ()) = gix_testtools::scripted_fixture_read_only_with_post("make_notify_worktrees.sh", 6, |_| Ok(()))?;
    let root = fixture.join("linked-a");
    for coverage in [
        None,
        Some(WorktreeCoverage::All),
        Some(WorktreeCoverage::ExcludeIgnoredFiles),
    ] {
        let mut monitor = open(&root)?.monitor(Options {
            all_worktrees: true,
            worktree_coverage: coverage,
            metadata_debounce: Duration::ZERO,
            ..Options::default()
        })?;
        let mut now = Instant::now();
        for _ in 0..2 {
            let out = monitor.service(now, || open(&root));
            assert!(out.errors.is_empty(), "startup succeeds: {:?}", out.errors);
        }
        if coverage.is_some() {
            let options = Options {
                worktree_coverage: None,
                ..monitor.options().clone()
            };
            drop(monitor);
            monitor = open(&root)?.monitor(options)?;
            now = Instant::now();
            for _ in 0..2 {
                let out = monitor.service(now, || open(&root));
                assert!(
                    out.errors.is_empty(),
                    "disabling checkout coverage succeeds: {:?}",
                    out.errors
                );
            }
        }
        let event = modified(monitor.layout.common_dir.join("MERGE_MSG"));
        monitor.observe(&event, false, now);
        for other in monitor.other_worktrees.values_mut() {
            other.observe(&event, false, now);
        }
        let out = monitor.service(now, || panic!("an operation-state file does not change watch coverage"));
        assert!(
            out.changes.is_empty(),
            "main-private operation state is not relabeled as linked-primary metadata"
        );
        assert!(
            out.other_worktrees
                .iter()
                .any(|change| change.git_dir == monitor.layout.common_dir
                    && matches!(&change.kind, WorktreeChange::Changed(changes) if changes.operations)),
            "metadata-only mode routes operation state to the main checkout"
        );
        assert_eq!(
            monitor.other_worktrees.len(),
            2,
            "metadata-only mode retains additional views"
        );
        assert!(
            monitor.metadata_is_shared(),
            "all-worktree metadata keeps shared routing without checkout coverage"
        );
    }
    Ok(())
}

#[test]
fn worktree_replace_failure_invalidates_coverage_despite_latched_maintenance_failure() -> TestResult {
    use gix_parallel::{Mutable, OwnShared, lock};

    for coverage in [WorktreeCoverage::All, WorktreeCoverage::ExcludeIgnoredFiles] {
        let fixture = gix_testtools::scripted_fixture_writable("make_notify_worktrees.sh")?;
        let root = fixture.path().join("linked-a");
        let mut monitor = open(&root)?.monitor(Options {
            metadata: false,
            worktree_coverage: Some(coverage),
            ..Options::default()
        })?;
        let now = Instant::now();
        // Install only the test watcher below so native startup events cannot reschedule the retry.
        monitor.maintenance_failed(now);
        let failed = monitor.service(now, || panic!("the first failure schedules a future retry"));
        assert_eq!(
            failed.changes.worktree,
            Some(Scope::All),
            "the initial failure publishes its baseline invalidation"
        );
        assert!(
            monitor.maintenance_failed,
            "the failure latch remains set before native replacement"
        );

        // An empty watcher has no backend thread. Arm its waker only after set_waker's initial
        // callback: replace wakes synchronously after losing coverage, before native registration.
        // Removing the checkout there deterministically fails registration, not inventory discovery.
        let remove_on_replace = OwnShared::new(Mutable::new(None::<PathBuf>));
        let mut watcher = plumbing::Watcher::new(plumbing::Options::default())?;
        watcher.set_waker({
            let remove_on_replace = remove_on_replace.clone();
            move || {
                if let Some(root) = lock(&remove_on_replace).take() {
                    std::fs::remove_dir_all(root).expect("the disposable checkout can be removed before registration");
                }
            }
        });
        *lock(&remove_on_replace) = Some(root.clone());
        // Isolate the worktree failure from the metadata watch on the checkout being removed.
        monitor.metadata.watcher = Some(plumbing::Watcher::new(plumbing::Options::default())?);
        monitor.metadata_dirty = false;
        monitor.worktree = Domain {
            watcher: Some(watcher),
            ..Domain::default()
        };
        monitor.inventory_dirty = true;
        let retry = now + monitor.options.retry_interval;
        let out = monitor.service(retry, || open(&root));
        assert!(!root.try_exists()?, "the waker removed the checkout during replacement");
        assert!(
            lock(&remove_on_replace).is_none(),
            "the one-shot registration failure was injected"
        );
        assert_eq!(
            out.errors.len(),
            1,
            "{coverage:?}: native registration reports the missing checkout: {:?}",
            out.errors
        );
        assert!(
            monitor.worktree.rebuild,
            "failed native replacement requires rebuilding coverage"
        );
        assert_eq!(
            out.changes,
            Changes {
                worktree: Some(Scope::All),
                ..Changes::default()
            },
            "{coverage:?}: new native coverage loss cannot be suppressed by an already-set maintenance failure latch"
        );
        assert_eq!(
            monitor.maintenance,
            Some(retry + monitor.options.poll_interval),
            "native registration failure still backs off, but not for long if a directory vanished"
        );
        assert!(
            monitor.worktree.watcher.is_none(),
            "a failed watcher must not report backend shutdown as another loss during backoff"
        );
        let idle = monitor.service(retry, || panic!("registration must wait for the retry deadline"));
        assert!(
            idle.errors.is_empty() && idle.changes.is_empty(),
            "{coverage:?}: backoff is quiet: {:?}, {:?}",
            idle.errors,
            idle.changes
        );
    }
    Ok(())
}

#[test]
fn all_worktrees_require_a_new_monitor_for_a_different_primary() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only("make_notify_worktrees.sh")?;
    let root = fixture.join("linked-a");
    let mut monitor = open(&root)?.monitor(Options {
        all_worktrees: true,
        ..Options::default()
    })?;
    let now = Instant::now();
    for _ in 0..2 {
        let out = monitor.service(now, || open(&root));
        assert!(out.errors.is_empty(), "startup succeeds: {:?}", out.errors);
    }
    let primary = monitor.layout.git_dir.clone();
    monitor.rescan();
    let out = monitor.service(Instant::now(), || open(&fixture.join("main")));
    assert!(
        out.errors.iter().any(gix_error::Error::is_validation),
        "an implicit primary switch must not duplicate the main checkout"
    );
    assert_eq!(monitor.layout.git_dir, primary, "the existing primary remains selected");
    let options = monitor.options().clone();
    drop(monitor);
    monitor = open(&fixture.join("main"))?.monitor(options)?;
    let out = monitor.service(Instant::now(), || open(&fixture.join("main")));
    assert!(
        out.errors.is_empty() && out.other_worktrees.len() == 2,
        "dropping the old monitor and constructing a new one safely selects another primary"
    );
    Ok(())
}

#[test]
fn native_errors_count_discarded_registrations() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only("make_notify_repo.sh")?;
    let root = fixture.join("unignored");
    let mut monitor = open(&root)?.monitor(Options {
        metadata: false,
        worktree_coverage: Some(WorktreeCoverage::All),
        ..Options::default()
    })?;
    let now = Instant::now();
    let initial = monitor.service(now, || panic!("all-worktree-only coverage does not reopen"));
    assert!(initial.errors.is_empty(), "startup succeeds: {:?}", initial.errors);
    let registered = monitor.worktree.registered.len();
    assert!(registered > 0, "the checkout has native coverage");
    // A failing callback queues a native error without filesystem mutation or timing races.
    monitor
        .worktree
        .watcher
        .as_mut()
        .expect("startup installed the watcher")
        .set_waker(|| panic!("deliberate wake callback failure"));
    let mut out = Outcome::default();
    monitor.poll(now, &mut out);
    assert!(!out.errors.is_empty(), "the callback failure is reported");
    assert!(monitor.worktree.registered.is_empty(), "failed coverage is discarded");
    assert_eq!(
        out.statistics.removed, registered,
        "discarded registrations count as removed"
    );
    let quiet = monitor.service(now, || panic!("native recovery must respect backoff"));
    assert!(quiet.errors.is_empty(), "quiet native retry does not repeat the error");
    assert_eq!(
        quiet.coverage,
        CoverageStatus::Recovering {
            retry_at: Some(now + monitor.options.retry_interval),
        },
        "quiet native retry preserves degraded coverage"
    );
    let recovered = monitor.service(now + monitor.options.retry_interval, || {
        panic!("all coverage does not reopen")
    });
    assert!(
        recovered.errors.is_empty() && matches!(recovered.coverage, CoverageStatus::Updating | CoverageStatus::Healthy),
        "native registration repairs coverage"
    );
    Ok(())
}

#[test]
fn incomplete_worktrees_do_not_poison_the_shared_metadata_inventory() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_writable("make_notify_worktrees.sh")?;
    let root = fixture.path().join("main");
    let mut monitor = open(&root)?.monitor(Options {
        all_worktrees: true,
        worktree_coverage: Some(WorktreeCoverage::All),
        ..Options::default()
    })?;
    let now = Instant::now();
    for _ in 0..2 {
        let out = monitor.service(now, || open(&root));
        assert!(out.errors.is_empty(), "startup succeeds: {:?}", out.errors);
    }
    let key = monitor.other_worktrees.keys().next().expect("linked checkout").clone();
    let checkout = monitor.other_worktrees[&key]
        .layout
        .worktree
        .clone()
        .expect("checkout path");
    std::fs::remove_dir_all(&checkout)?;
    std::fs::remove_file(key.join("gitdir"))?;
    monitor
        .other_worktrees
        .get_mut(&key)
        .expect("retained child")
        .maintenance = Some(now);
    monitor.service(now, || open(&root));
    // Native root loss can defer maintenance until the retry deadline.
    let out = monitor.service(now + monitor.options.retry_interval, || open(&root));
    assert!(
        !out.errors.is_empty(),
        "incomplete registration reports degraded coverage"
    );
    assert!(
        !monitor.metadata.rebuild,
        "a degraded child must not prevent rebuilding the metadata union"
    );
    assert!(
        monitor.metadata.registered.keys().all(|path| path.is_dir()),
        "the union does not retain registrations for missing checkout roots"
    );
    assert!(
        monitor.other_worktrees.contains_key(&key)
            && out
                .other_worktrees
                .iter()
                .all(|change| !matches!(change.kind, WorktreeChange::Removed)),
        "inaccessible checkouts are retained, not declared removed"
    );
    Ok(())
}

#[test]
fn stale_worktree_registration_retries_do_not_invalidate_healthy_checkouts() -> TestResult {
    let (fixture, ()) =
        gix_testtools::scripted_fixture_read_only_with_post("make_notify_worktrees.sh", 1, |fixture| {
            if let gix_testtools::FixtureState::Uninitialized(path) = fixture {
                // Keep HEAD, commondir, index and gitdir: Git still lists this complete registration,
                // but opening its missing checkout must fail during every coverage retry.
                std::fs::remove_dir_all(path.join("linked-a"))?;
            }
            Ok(())
        })?;
    let root = fixture.join("main");
    for coverage in [WorktreeCoverage::All, WorktreeCoverage::ExcludeIgnoredFiles] {
        let mut monitor = open(&root)?.monitor(Options {
            all_worktrees: true,
            worktree_coverage: Some(coverage),
            metadata_debounce: Duration::ZERO,
            ..Options::default()
        })?;
        let stale_git_dir = monitor.layout.common_dir.join("worktrees/linked-a");
        let healthy_git_dir = monitor.layout.common_dir.join("worktrees/linked-b");
        let mut now = Instant::now();
        let initial = monitor.service(now, || open(&root));
        assert_eq!(
            initial.errors.len(),
            1,
            "{coverage:?}: the complete-but-stale registration reports its missing checkout: {:?}",
            initial.errors
        );
        assert_eq!(initial.other_worktrees.len(), 2, "both registrations are retained");
        assert!(
            initial
                .other_worktrees
                .iter()
                .all(|change| matches!(change.kind, WorktreeChange::Added)),
            "startup establishes Added baselines, not Changed events: {:?}",
            initial.other_worktrees
        );
        assert!(
            monitor.other_worktrees.contains_key(&stale_git_dir),
            "failed checkout coverage must not retire a complete registration"
        );
        assert!(
            !monitor.metadata.rebuild && monitor.metadata.registered.keys().all(|path| path.is_dir()),
            "a missing checkout does not poison initial union registration"
        );
        let union = monitor.metadata.registered.clone();
        let retry_interval = monitor.options.retry_interval;
        for retry in 0..3 {
            now += retry_interval;
            let mut expected_primary = Changes::default();
            let mut expected_other = Vec::new();
            if retry == 1 {
                // Inject ordinary observations instead of mutating this read-only fixture or
                // forcing a rescan, which would legitimately invalidate the entire shared stream.
                let path = monitor
                    .layout
                    .worktree
                    .as_ref()
                    .expect("primary checkout")
                    .join("tracked/file");
                monitor.observe(&modified(path), true, now);
                monitor.observe(&modified(monitor.layout.common_dir.join("refs/heads/main")), false, now);
                expected_primary.references = true;
                expected_primary.worktree = Some(Scope::Paths(vec![path_change(
                    "tracked/file",
                    EventKind::Modify,
                    PathKind::File,
                )]));
                let other = monitor
                    .other_worktrees
                    .get_mut(&healthy_git_dir)
                    .expect("healthy child");
                let path = other
                    .layout
                    .worktree
                    .as_ref()
                    .expect("healthy checkout")
                    .join("tracked/file");
                other.observe(&modified(path), true, now);
                expected_other.push(healthy_git_dir.clone());
            }
            let out = monitor.service(now, || open(&root));
            assert_eq!(
                out.errors.len(),
                1,
                "{coverage:?}: retry {retry} still reports the child failure: {:?}",
                out.errors
            );
            assert_eq!(
                out.changes, expected_primary,
                "{coverage:?}: retry {retry} neither invents primary changes nor discards healthy observations"
            );
            assert_eq!(
                out.other_worktrees
                    .iter()
                    .map(|change| change.git_dir.clone())
                    .collect::<Vec<_>>(),
                expected_other,
                "{coverage:?}: unchanged child failures do not republish Changed or lifecycle events"
            );
            if let Some(change) = out.other_worktrees.first() {
                assert!(
                    matches!(&change.kind, WorktreeChange::Changed(changes) if *changes == Changes {
                        worktree: Some(Scope::Paths(vec![path_change("tracked/file", EventKind::Modify, PathKind::File)])),
                        ..Changes::default()
                    }),
                    "a healthy sibling's actual path observation survives another child's failed retry: {change:?}"
                );
            }
            assert_eq!(
                monitor.metadata.registered, union,
                "failed retries keep the settled union unchanged"
            );
            assert_eq!(
                (out.statistics.added, out.statistics.removed),
                (0, 0),
                "retries do not churn native registrations"
            );
            assert_eq!(
                monitor.other_worktrees[&stale_git_dir].maintenance,
                Some(now + retry_interval),
                "the failed child waits for its next retry deadline"
            );
            assert!(
                monitor.other_worktrees[&healthy_git_dir].maintenance.is_none(),
                "the healthy sibling settles despite failed retries elsewhere"
            );
            let idle = monitor.service(now, || panic!("a failed child must respect retry backoff"));
            assert!(
                idle.errors.is_empty() && idle.changes.is_empty() && idle.other_worktrees.is_empty(),
                "service before the next retry has neither changes nor repeated diagnostics"
            );
        }
    }
    Ok(())
}

#[test]
fn child_maintenance_failure_and_same_layout_recovery_invalidate_only_that_child() -> TestResult {
    // Copying a read-only fixture for writable tests emits FSEvents on the source files too.
    // A dedicated cache identity keeps native copy notifications out of this synthetic timeline.
    let (fixture, ()) = gix_testtools::scripted_fixture_read_only_with_post("make_notify_worktrees.sh", 2, |_| Ok(()))?;
    let root = fixture.join("main");
    for coverage in [WorktreeCoverage::All, WorktreeCoverage::ExcludeIgnoredFiles] {
        let mut monitor = open(&root)?.monitor(Options {
            all_worktrees: true,
            worktree_coverage: Some(coverage),
            ..Options::default()
        })?;
        let mut now = Instant::now();
        for _ in 0..2 {
            let out = monitor.service(now, || open(&root));
            assert!(out.errors.is_empty(), "startup succeeds: {:?}", out.errors);
        }
        let git_dir = monitor.layout.common_dir.join("worktrees/linked-a");
        let layout = monitor.other_worktrees[&git_dir].layout.clone();
        let union = monitor.metadata.registered.clone();
        let watches = monitor.other_worktrees[&git_dir].worktree.registered.clone();
        let mut full = Changes::metadata_all();
        full.merge(Changes::worktree_all());
        for _ in 0..2 {
            // Model a transient maintenance error without changing any watched path. Filesystem
            // deletion/restoration would change the union and mask a missing recovery invalidation.
            monitor
                .other_worktrees
                .get_mut(&git_dir)
                .expect("retained child")
                .maintenance_failed(now);
            let failed = monitor.service(now, || panic!("the injected failure has a future retry deadline"));
            assert_eq!(
                failed.coverage,
                CoverageStatus::Recovering {
                    retry_at: Some(now + monitor.options.retry_interval),
                },
                "the parent reports a degraded linked checkout"
            );
            assert!(
                failed.errors.is_empty(),
                "the state transition does not synthesize diagnostics"
            );
            assert_only_child_change(&failed, &layout, &full);

            monitor
                .other_worktrees
                .get_mut(&git_dir)
                .expect("retained child")
                .maintenance_failed(now);
            let repeated = monitor.service(now, || panic!("repeated failures still respect backoff"));
            assert_eq!(
                repeated.coverage, failed.coverage,
                "quiet child backoff remains degraded"
            );
            assert!(
                repeated.changes.is_empty() && repeated.other_worktrees.is_empty(),
                "{coverage:?}: the first failure invalidates once, not on every retry"
            );

            now += monitor.options.retry_interval;
            let mut opens = 0;
            let recovered = monitor.service(now, || {
                opens += 1;
                open(&root)
            });
            assert_eq!(opens, 1, "the due child recovery uses one freshly opened repository");
            assert!(recovered.errors.is_empty(), "recovery succeeds: {:?}", recovered.errors);
            assert!(
                matches!(recovered.coverage, CoverageStatus::Updating | CoverageStatus::Healthy),
                "repaired child coverage clears the parent recovery state"
            );
            assert_only_child_change(&recovered, &layout, &full);
            assert_eq!(
                monitor.other_worktrees[&git_dir].layout, layout,
                "recovery retains the same layout"
            );
            assert_eq!(
                monitor.metadata.registered, union,
                "recovery does not alter the shared union"
            );
            assert_eq!(
                monitor.other_worktrees[&git_dir].worktree.registered, watches,
                "recovery retains the same child watches"
            );
            assert_eq!(
                (recovered.statistics.added, recovered.statistics.removed),
                (0, 0),
                "recovery invalidates even without watch replacement"
            );
            let idle = monitor.service(now, || panic!("unchanged recovery needs no further inventory work"));
            assert!(
                idle.changes.is_empty() && idle.other_worktrees.is_empty(),
                "recovery publishes one full invalidation and re-arms the failure latch"
            );
        }
    }
    Ok(())
}

fn assert_only_child_change(out: &Outcome, layout: &Layout, expected: &Changes) {
    assert!(
        out.changes.is_empty(),
        "a child-only failure/recovery must not invalidate the primary: {:?}",
        out.changes
    );
    assert_eq!(
        out.other_worktrees.len(),
        1,
        "only the affected child publishes changes: {:?}",
        out.other_worktrees
    );
    let change = &out.other_worktrees[0];
    assert_eq!(
        change.git_dir, layout.git_dir,
        "the private Git directory owns the failure/recovery"
    );
    assert_eq!(
        Some(&change.worktree),
        layout.worktree.as_ref(),
        "the unchanged checkout keeps its identity"
    );
    assert!(
        matches!(&change.kind, WorktreeChange::Changed(changes) if changes == expected),
        "an existing child's failure/recovery is a full Changed invalidation, not a new baseline: {change:?}"
    );
}

#[test]
fn existing_application_files_keep_their_native_path() -> TestResult {
    let fixture = fixture()?;
    let root = fixture.path().canonicalize()?;
    let path = root.join("REFRESH");
    std::fs::write(&path, "refresh")?;
    let normalized = absolute_path(&path, &root, false)?;
    assert_eq!(
        normalized.as_os_str(),
        path.as_os_str(),
        "normalizing an existing file must not append a directory separator"
    );
    assert!(
        std::fs::metadata(&normalized)?.is_file(),
        "the normalized file remains accessible to inventory"
    );
    let watches = inventory::additional_watches(&[InvalidationPath {
        id: InvalidationId(1),
        path: normalized,
        changes: Changes {
            layout: true,
            ..Changes::default()
        },
    }])?;
    assert!(
        watches.contains_key(&root),
        "an existing application file is watched through its parent directory"
    );
    Ok(())
}

#[test]
fn checkout_selection_preserves_metadata_watches_and_only_replaces_affected_domains() -> TestResult {
    let (fixture, ()) = gix_testtools::scripted_fixture_read_only_with_post("make_notify_worktrees.sh", 4, |_| Ok(()))?;
    let root = fixture.join("main");
    let linked_a = open(&fixture.join("linked-a"))?.git_dir().canonicalize()?;
    let linked_b = open(&fixture.join("linked-b"))?.git_dir().canonicalize()?;
    for coverage in [WorktreeCoverage::All, WorktreeCoverage::ExcludeIgnoredFiles] {
        let mut monitor = open(&root)?.monitor(Options {
            all_worktrees: true,
            checkout_filter: Some(vec![linked_a.clone()]),
            worktree_coverage: Some(coverage),
            ..Options::default()
        })?;
        let now = Instant::now();
        for _ in 0..2 {
            let outcome = monitor.service(now, || open(&root));
            assert!(
                outcome.errors.is_empty(),
                "initial coverage settles: {:?}",
                outcome.errors
            );
        }
        let metadata = monitor.metadata.registered.clone();
        let private: BTreeMap<_, _> = monitor
            .other_worktrees
            .iter()
            .map(|(git_dir, other)| (git_dir.clone(), other.metadata.registered.clone()))
            .collect();
        assert!(
            monitor.worktree.watcher.is_none(),
            "the unselected coordinator has no checkout stream"
        );
        assert!(
            monitor.other_worktrees[&linked_a].worktree.watcher.is_some(),
            "A is covered"
        );
        assert!(
            monitor.other_worktrees[&linked_b].worktree.watcher.is_none(),
            "B is metadata only"
        );
        let removed = monitor.other_worktrees[&linked_a].worktree.registered.len();
        monitor.update_checkout_filter(Some(vec![linked_b.clone()]))?;
        let outcome = monitor.service(now, || open(&root));
        assert!(
            outcome.errors.is_empty(),
            "coverage replacement succeeds: {:?}",
            outcome.errors
        );
        assert_eq!(
            monitor.metadata.registered, metadata,
            "shared metadata registrations remain unchanged"
        );
        assert!(
            monitor.metadata.watcher.is_some() && !monitor.metadata.rebuild,
            "coverage replacement retains the healthy metadata domain"
        );
        assert_eq!(
            monitor
                .other_worktrees
                .iter()
                .map(|(git_dir, other)| (git_dir.clone(), other.metadata.registered.clone()))
                .collect::<BTreeMap<_, _>>(),
            private,
            "every private metadata inventory remains unchanged"
        );
        assert_eq!(
            outcome.statistics.removed, removed,
            "only A's checkout registrations are removed"
        );
        assert_eq!(
            outcome.statistics.added,
            monitor.other_worktrees[&linked_b].worktree.registered.len(),
            "only B's checkout registrations are installed"
        );
        assert!(
            monitor.other_worktrees[&linked_a].directory_inventory.is_none(),
            "A's checkout inventory is released"
        );
        monitor.update_checkout_filter(Some(vec![]))?;
        let outcome = monitor.service(now, || open(&root));
        assert!(
            outcome.errors.is_empty(),
            "metadata-only service succeeds: {:?}",
            outcome.errors
        );
        assert!(
            monitor
                .other_worktrees
                .values()
                .all(|other| other.worktree.watcher.is_none() && other.directory_inventory.is_none()),
            "no checkout inventory remains allocated"
        );
        assert_eq!(
            monitor.metadata.registered, metadata,
            "metadata remains registered with no status consumer"
        );
    }
    Ok(())
}

#[test]
fn metadata_only_all_worktree_maintenance_never_reads_checkout_indexes() -> TestResult {
    let (fixture, ()) =
        gix_testtools::scripted_fixture_read_only_with_post("make_notify_worktrees.sh", 5, |fixture| {
            if let gix_testtools::FixtureState::Uninitialized(path) = fixture {
                for index in [
                    "main/.git/index",
                    "main/.git/worktrees/linked-a/index",
                    "main/.git/worktrees/linked-b/index",
                ] {
                    std::fs::write(path.join(index), "invalid index")?;
                }
            }
            Ok(())
        })?;
    let root = fixture.join("main");
    for coverage in [None, Some(WorktreeCoverage::ExcludeIgnoredFiles)] {
        let mut monitor = open(&root)?.monitor(Options {
            all_worktrees: true,
            worktree_coverage: coverage,
            checkout_filter: Some(vec![]),
            ..Options::default()
        })?;
        for _ in 0..2 {
            let outcome = monitor.service(Instant::now(), || open(&root));
            assert!(
                outcome.errors.is_empty(),
                "metadata maintenance does not decode invalid indexes: {:?}",
                outcome.errors
            );
        }
        assert_eq!(
            monitor.other_worktrees.len(),
            2,
            "metadata-only coverage keeps both checkouts"
        );
        assert!(
            monitor.directory_inventory.is_none()
                && monitor
                    .other_worktrees
                    .values()
                    .all(|other| other.directory_inventory.is_none() && other.worktree.registered.is_empty()),
            "unselected checkout inventories and recursive watches are absent"
        );
    }
    Ok(())
}

#[test]
fn shallow_verification_revisits_only_new_subtrees() -> TestResult {
    let fixture = fixture()?;
    let root = fixture.path().canonicalize()?;
    std::fs::create_dir_all(root.join("other/deep/ignored"))?;
    std::fs::write(root.join(".gitignore"), "ignored/\n")?;
    let repo = open(&root)?;
    let index = repo.index_or_empty()?;
    let index = inventory::Index::new(&index, repo.config.fs_capabilities(None)?.ignore_case);
    let mut inventory = inventory::worktree_directories(&repo, &index)?;
    std::fs::create_dir_all(root.join("incoming/child"))?;
    let changed = HashSet::from([root.join("incoming")]);
    inventory.refresh_shallow(&repo, &index, &changed)?;
    assert_eq!(
        inventory.read_dir_calls, 3,
        "the unrelated shallow branch was not visited"
    );
    std::fs::create_dir_all(root.join("incoming/child/late"))?;
    std::fs::create_dir_all(root.join("incoming/ignored"))?;
    inventory.refresh_shallow(&repo, &index, &changed)?;
    assert_eq!(
        inventory.read_dir_calls, 4,
        "verification includes late children and respects ignores"
    );
    let full = inventory::worktree_directories(&repo, &index)?;
    assert_eq!(
        inventory.watches_for_backend(false),
        full.watches_for_backend(false),
        "local registration agrees with fresh discovery"
    );
    assert_eq!(
        inventory.index_fingerprint(&index)?,
        full.index_fingerprint(&index)?,
        "both ignored boundaries are retained"
    );
    Ok(())
}

// Native recursive watches only register the checkout itself.
#[cfg(target_os = "linux")]
#[test]
fn directories_vanishing_in_linked_worktrees_are_retried_soon() -> TestResult {
    use gix_parallel::{Mutable, OwnShared, lock};

    let fixture = gix_testtools::scripted_fixture_writable("make_notify_worktrees.sh")?;
    let root = fixture.path().canonicalize()?;
    let directory = root.join("linked-a/vanishing");
    std::fs::create_dir(&directory)?;
    let open = || open(&root.join("main"));
    let mut monitor = open()?.monitor(Options {
        all_worktrees: true,
        ..Options::default()
    })?;
    let now = Instant::now();
    monitor.service(now, open);

    // The waker runs after discovery, but before native registration.
    let remove_on_replace = OwnShared::new(Mutable::new(None::<PathBuf>));
    let mut watcher = plumbing::Watcher::new(plumbing::Options::default())?;
    watcher.set_waker({
        let remove_on_replace = remove_on_replace.clone();
        move || {
            if let Some(directory) = lock(&remove_on_replace).take() {
                std::fs::remove_dir(directory).expect("the disposable directory can be removed before registration");
            }
        }
    });
    *lock(&remove_on_replace) = Some(directory.clone());
    let other = monitor
        .other_worktrees
        .values_mut()
        .find(|other| other.layout.worktree.as_deref() == directory.parent())
        .expect("the linked worktree is monitored");
    other.worktree = Domain {
        watcher: Some(watcher),
        ..Domain::default()
    };
    other.coverage_lost(true, now);
    let out = monitor.service(now, open);
    assert_eq!(out.errors.len(), 1, "registration fails: {:?}", out.errors);
    assert!(!directory.try_exists()?, "the waker removed the directory");
    let retry = monitor
        .other_worktrees
        .values()
        .filter_map(|other| other.maintenance)
        .max();
    assert_eq!(
        retry,
        Some(now + monitor.options.poll_interval),
        "the next discovery won't find the directory, so there is no need to wait longer"
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn permission_changes_update_retained_directories() -> TestResult {
    use std::os::unix::fs::PermissionsExt;

    let fixture = fixture()?;
    let root = fixture.path().canonicalize()?;
    let set_modes = |modes: [u32; 3]| -> std::io::Result<()> {
        for (name, mode) in ["opened", "closed", "unchanged"].into_iter().zip(modes) {
            std::fs::set_permissions(root.join(name), std::fs::Permissions::from_mode(mode))?;
        }
        Ok(())
    };
    for name in ["opened", "closed", "unchanged"] {
        std::fs::create_dir_all(root.join(name).join("deep"))?;
    }
    set_modes([0o000, 0o755, 0o000])?;
    if std::fs::read_dir(root.join("opened")).is_ok() {
        return Ok(()); // Privileged users can list mode-000 directories.
    }
    let repo = open(&root)?;
    let index = repo.index_or_empty()?;
    let index = inventory::Index::new(&index, repo.config.fs_capabilities(None)?.ignore_case);
    let mut inventory = inventory::worktree_directories(&repo, &index)?;

    set_modes([0o755, 0o000, 0o000])?;
    let changed = HashSet::from(["opened", "closed"].map(|name| root.join(name)));
    let reused = inventory::worktree_directories_reusing(&repo, &index, Some(&inventory), &changed)?;
    inventory.refresh_shallow(&repo, &index, &changed)?;
    // Changed ignore rules derive the watches from the retained directories again.
    inventory.recheck(&repo, &index)?;
    let expected: std::collections::BTreeMap<_, _> = ["", "opened", "opened/deep"]
        .into_iter()
        .map(|path| (root.join(path), false))
        .collect();
    for (name, inventory) in [
        ("fresh", inventory::worktree_directories(&repo, &index)?),
        ("reused", reused),
        ("refreshed", inventory),
    ] {
        assert_eq!(
            inventory.watches_for_backend(false),
            expected,
            "the {name} inventory watches only directories that can be searched"
        );
    }
    set_modes([0o755; 3])?;
    Ok(())
}
