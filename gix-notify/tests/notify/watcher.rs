use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::mpsc,
    time::{Duration, Instant, SystemTime},
};

use gix_error::{Class, ErrorExt, TestResult, message};
use gix_notify::{BackendMode, Budget, Loss, Options, SynchronizeError, Watch, WatchPool, Watcher};

#[test]
fn native_recursive_capability_is_available_before_registration() {
    let native = Watcher::supports_native_recursive_watches();
    assert_eq!(
        native,
        cfg!(any(target_os = "macos", windows)),
        "only FSEvents and ReadDirectoryChangesW provide native subtree coverage"
    );
}

#[cfg(unix)]
#[test]
fn pooled_duplicates_resolve_again_after_retargeting() -> TestResult {
    let directory = tempfile::tempdir()?;
    let alias = directory.path().join("alias");
    for name in ["first", "second"] {
        fs::create_dir(directory.path().join(name))?;
    }
    let pool = WatchPool::new(Options {
        backend: BackendMode::Poll,
        ..Default::default()
    })?;
    let mut watcher = pool.watcher();
    for name in ["first", "second"] {
        std::os::unix::fs::symlink(name, &alias)?;
        watcher.replace([false, true].map(|recursive| Watch {
            path: alias.clone(),
            recursive,
        }))?;
        let baseline = watcher.drain(Budget::default());
        assert_eq!(
            baseline.loss,
            Some(Loss::WatchSetChanged),
            "each target needs a baseline"
        );
        watcher.replace([Watch {
            path: directory.path().join(name),
            recursive: true,
        }])?;
        assert_eq!(
            watcher.drain(Budget::default()).generation,
            baseline.generation,
            "duplicate aliases already provide recursive coverage of the current target"
        );
        fs::remove_file(&alias)?;
    }
    Ok(())
}

#[test]
fn shared_watches_route_events_without_replacing_overlapping_coverage() -> TestResult {
    let directory = tempfile::tempdir()?;
    let disjoint = tempfile::tempdir()?;
    let root = directory.path().canonicalize()?;
    let child = root.join("child");
    fs::create_dir(&child)?;
    for (backend, recursive) in [
        (BackendMode::Auto, true),
        (BackendMode::Poll, true),
        // Nested registrations can change beneath a shallow parent without losing events.
        #[cfg(any(target_os = "macos", windows))]
        (BackendMode::Auto, false),
    ] {
        // kqueue requires a fresh baseline after topology changes.
        let outside = root.join(format!("{backend:?}-{recursive}-outside"));
        let inside = child.join(format!("{backend:?}-{recursive}-inside"));
        fs::File::create(&outside)?.set_modified(SystemTime::UNIX_EPOCH)?;
        fs::File::create(&inside)?.set_modified(SystemTime::UNIX_EPOCH)?;

        let pool = WatchPool::new(Options {
            backend,
            poll_interval: Duration::from_millis(20),
            ..Options::default()
        })?;
        let mut broad = pool.watcher();
        let mut narrow = pool.watcher();
        broad.replace([Watch {
            path: root.clone(),
            recursive,
        }])?;
        let baseline = broad.drain(Budget::default());
        narrow.replace([Watch {
            path: child.clone(),
            recursive: true,
        }])?;
        assert_eq!(
            broad.drain(Budget::default()).generation,
            baseline.generation,
            "a subscriber under an existing native root needs no physical replacement"
        );
        assert_eq!(
            narrow.drain(Budget::default()).loss,
            Some(Loss::WatchSetChanged),
            "a new subscriber still needs to establish a baseline"
        );

        fs::write(&outside, "parent only")?;
        fs::write(&inside, "nested change")?;
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut broad_paths = Vec::new();
        let mut narrow_paths = Vec::new();
        loop {
            for (watcher, paths) in [(&mut broad, &mut broad_paths), (&mut narrow, &mut narrow_paths)] {
                let batch = watcher.drain(Budget::default());
                assert!(
                    batch.error.is_none(),
                    "shared watch registration stays healthy: {batch:?}"
                );
                paths.extend(batch.events.into_iter().flat_map(|event| event.paths));
            }
            if broad_paths.contains(&outside)
                && (!recursive || broad_paths.contains(&inside))
                && narrow_paths.contains(&inside)
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "both consumers should receive changes to their paths"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            !narrow_paths.contains(&outside),
            "siblings outside a subscriber's scope are filtered"
        );
        assert_eq!(
            broad_paths.contains(&inside),
            recursive,
            "a shallow subscriber retains its depth limit"
        );
        drop(narrow);
        assert_eq!(
            broad.drain(Budget::default()).generation,
            baseline.generation,
            "dropping the redundant subscription retains the shared coverage"
        );

        let preserves_coverage =
            backend == BackendMode::Poll || cfg!(any(target_os = "macos", target_os = "linux", windows));
        let before_add = root.join(format!("{backend:?}-{recursive}-before-add"));
        let before_drop = root.join(format!("{backend:?}-{recursive}-before-drop"));
        // On kqueue a file creation can supersede the new subscriber's baseline with a rescan.
        if preserves_coverage {
            fs::write(&before_add, "in flight")?;
        }
        let mut other = pool.watcher();
        other.replace([Watch {
            path: disjoint.path().canonicalize()?,
            recursive: true,
        }])?;
        assert_eq!(
            other.drain(Budget::default()).loss,
            Some(Loss::WatchSetChanged),
            "a subscriber sees its own replacement even when it changes physical coverage"
        );
        if preserves_coverage {
            fs::write(&before_drop, "in flight")?;
            drop(other);
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut seen = Vec::new();
            loop {
                let batch = broad.drain(Budget::default());
                assert_eq!(batch.loss, None, "unrelated roots preserve coverage");
                assert_eq!(batch.generation, baseline.generation);
                seen.extend(batch.events.into_iter().flat_map(|event| event.paths));
                if seen.contains(&before_add) && seen.contains(&before_drop) {
                    break;
                }
                assert!(Instant::now() < deadline, "missing in-flight changes: {seen:?}");
                std::thread::sleep(Duration::from_millis(10));
            }
        } else {
            assert_eq!(broad.drain(Budget::default()).loss, Some(Loss::PoolChanged));
            drop(other);
            assert_eq!(broad.drain(Budget::default()).loss, Some(Loss::PoolChanged));
        }
    }
    Ok(())
}

#[test]
fn batched_subscriptions_install_one_union_and_keep_independent_baselines() -> TestResult {
    let fixture = tempfile::tempdir()?;
    let root = fixture.path().canonicalize()?;
    let watch = |name: &str| Watch {
        path: root.join(name),
        recursive: false,
    };
    for name in ["existing", "one", "two"] {
        fs::create_dir(root.join(name))?;
    }
    let pool = WatchPool::new(Options {
        backend: BackendMode::Poll,
        poll_interval: Duration::from_millis(20),
        ..Default::default()
    })?;
    let mut existing = pool.watcher();
    existing.replace([watch("existing")])?;
    let baseline = existing.drain(Budget::default());
    assert!(pool.watchers([[watch("one")], [watch("missing")]]).is_err());
    assert!(!existing.is_ready(), "invalid input leaves the pool unchanged");
    let mut watchers = pool.watchers([[watch("one")], [watch("two")]])?;
    // Leave the second subscriber's initial baseline queued while another root changes.
    let (send, recv) = mpsc::channel();
    watchers[1].set_waker(move || {
        let _ = send.send(());
    });
    recv.recv_timeout(Duration::from_secs(5))?;
    assert_eq!(watchers.len(), 2);
    assert_eq!(watchers[0].drain(Budget::default()).loss, Some(Loss::WatchSetChanged));
    let file = root.join("one/file");
    fs::write(&file, "change")?;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let batch = watchers[0].drain(Budget::default());
        if batch.events.iter().any(|event| event.paths.contains(&file)) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the first set receives its own events: {batch:?}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let second = watchers[1].drain(Budget::default());
    assert_eq!(second.loss, Some(Loss::WatchSetChanged));
    assert!(second.events.is_empty(), "the second subscription is independent");
    assert!(
        recv.try_recv().is_err(),
        "an unrelated edit must not wake a pending subscriber again"
    );
    let batch = existing.drain(Budget::default());
    assert_eq!(batch.loss, None);
    assert_eq!(batch.generation, baseline.generation);
    let removals = pool.defer_removals();
    drop(watchers.pop());
    {
        let _nested = pool.defer_removals();
        drop(watchers);
    }
    assert!(!existing.is_ready(), "the outer batch still retains physical coverage");
    drop(removals);
    let removed = existing.drain(Budget::default());
    assert_eq!(removed.loss, None);
    assert_eq!(removed.generation, batch.generation);
    Ok(())
}

#[test]
fn deferred_registrations_cover_only_live_subscriptions_in_one_update() -> TestResult {
    let fixture = tempfile::tempdir()?;
    let root = fixture.path().canonicalize()?;
    let watch = |name: &str| Watch {
        path: root.join(name),
        recursive: false,
    };
    for name in ["existing", "one", "two", "discarded"] {
        fs::create_dir(root.join(name))?;
    }
    let pool = WatchPool::new(Options {
        backend: BackendMode::Poll,
        poll_interval: Duration::from_millis(20),
        ..Default::default()
    })?;
    let batch = pool.defer_registrations();
    let deferred = batch.pool();
    let mut first = deferred.watcher();
    first.replace([watch("discarded")])?;
    first.replace([watch("one")])?;
    let mut others = deferred.watchers([[watch("two")], [watch("discarded")]])?;
    drop(others.pop());
    let mut files = deferred.watcher_for_files();
    files.replace([watch("ignore")])?;
    fs::remove_dir(root.join("discarded"))?;
    let mut existing = pool.watcher();
    existing.replace([watch("existing")])?;
    let baseline = existing.drain(Budget::default());
    assert_eq!(
        baseline.loss,
        Some(Loss::WatchSetChanged),
        "the original pool registers immediately"
    );
    assert!(
        !first.is_ready() && !others[0].is_ready() && !files.is_ready(),
        "pending subscriptions receive nothing"
    );
    assert!(
        deferred.watchers([[watch("missing")]]).is_err(),
        "validate paths at submission"
    );
    batch.finish()?;
    let changed = existing.drain(Budget::default());
    assert_eq!(changed.loss, None);
    assert_eq!(
        changed.generation, baseline.generation,
        "existing coverage is continuous"
    );
    for watcher in [&mut first, &mut others[0], &mut files] {
        assert_eq!(watcher.drain(Budget::default()).loss, Some(Loss::WatchSetChanged));
    }
    let edit = root.join("one/edit");
    fs::write(&edit, "after registration")?;
    let deadline = Instant::now() + Duration::from_secs(5);
    while !first
        .drain(Budget::default())
        .events
        .iter()
        .any(|event| event.paths.contains(&edit))
    {
        assert!(Instant::now() < deadline, "the first edit after finish must arrive");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!others[0].is_ready(), "the second subscriber keeps its own scope");
    first.replace([watch("two")])?;
    assert_eq!(
        first.drain(Budget::default()).loss,
        Some(Loss::WatchSetChanged),
        "later changes are immediate"
    );
    Ok(())
}

#[test]
fn a_root_removed_before_installation_does_not_block_the_batch() -> TestResult {
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    let gone = root.join("gone");
    fs::create_dir(&gone)?;
    let pool = WatchPool::new(Options {
        backend: BackendMode::Poll,
        ..Default::default()
    })?;
    let batch = pool.defer_registrations();
    let watch = |path| Watch { path, recursive: false };
    let mut watchers = batch.pool().watchers([[watch(root)], [watch(gone.clone())]])?;
    fs::remove_dir(&gone)?;
    batch.finish()?;
    assert_eq!(watchers[0].drain(Budget::default()).loss, Some(Loss::WatchSetChanged));
    assert_eq!(watchers[1].drain(Budget::default()).loss, Some(Loss::BackendError));
    Ok(())
}

#[test]
fn dropping_a_registration_batch_installs_live_watches_and_wakes_subscribers() -> TestResult {
    let fixture = tempfile::tempdir()?;
    let root = fixture.path().canonicalize()?;
    let watch = |name: &str| Watch {
        path: root.join(name),
        recursive: false,
    };
    fs::create_dir(root.join("existing"))?;
    fs::create_dir(root.join("pending"))?;
    let pool = WatchPool::new(Options {
        backend: BackendMode::Poll,
        ..Default::default()
    })?;
    let mut existing = pool.watcher();
    existing.replace([watch("existing")])?;
    let baseline = existing.drain(Budget::default());
    {
        let batch = pool.defer_registrations();
        let mut discarded = batch.pool().watcher();
        discarded.replace([watch("pending")])?;
    }
    assert!(
        !existing.is_ready(),
        "dropping the last pending watcher leaves coverage alone"
    );
    let batch = pool.defer_registrations();
    let mut watcher = batch.pool().watcher();
    let mut files = batch.pool().watcher_for_files();
    files.replace([watch("ignore")])?;
    let (send, recv) = mpsc::channel();
    watcher.set_waker(move || {
        let _ = send.send(());
    });
    let _ = recv.try_iter().count();
    watcher.replace([watch("pending")])?;
    assert!(!watcher.is_ready(), "no baseline is published early");
    assert!(recv.try_recv().is_err(), "registration must not wake early");
    drop(batch);
    recv.recv_timeout(Duration::from_secs(5))?;
    let changed = existing.drain(Budget::default());
    assert_eq!(changed.loss, None);
    assert_eq!(
        changed.generation, baseline.generation,
        "existing coverage is continuous"
    );
    for subscriber in [&mut watcher, &mut files] {
        let installed = subscriber.drain(Budget::default());
        assert_eq!(
            installed.loss,
            Some(Loss::WatchSetChanged),
            "both backends install on drop"
        );
        assert!(installed.error.is_none(), "{:?}", installed.error);
    }
    Ok(())
}

#[test]
fn empty_watch_set_and_synchronization_contract() -> TestResult {
    let mut watcher = Watcher::new(Options::default())?;
    watcher.replace([])?;
    let batch = watcher.drain(Budget::default());
    assert_eq!(batch.generation, 0, "an identical empty watch set is a no-op");
    assert!(batch.loss.is_none(), "no coverage has been lost");
    assert_eq!(
        watcher.synchronize(Instant::now() + Duration::from_secs(1)),
        Err(SynchronizeError::Unsupported),
        "an empty queue is not a native delivery barrier"
    );
    Ok(())
}

#[test]
fn unsupported_subtree_updates_leave_registration_and_queues_intact() -> TestResult {
    let fixture = tempfile::tempdir()?;
    let root = fixture.path().canonicalize()?;
    let watch = |name: &str| Watch {
        path: root.join(name),
        recursive: false,
    };
    let original = [watch(""), watch("old")];
    let added = watch("new");
    fs::create_dir(&original[1].path)?;
    fs::create_dir(&added.path)?;
    for options in [
        polling_options(),
        #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
        Options::default(),
    ] {
        let pool = WatchPool::new(options)?;
        for mut watcher in [Watcher::new(options)?, pool.watcher()] {
            watcher.replace(original.clone())?;
            assert!(
                !watcher.try_add_subtrees(std::slice::from_ref(&added)),
                "unsupported additions must request ordinary replacement"
            );
            assert!(
                !watcher.try_remove_subtree(&original[1].path),
                "unsupported removals must request ordinary replacement"
            );
            let initial = watcher.drain(Budget::default());
            assert_eq!(
                initial.loss,
                Some(Loss::WatchSetChanged),
                "the initial baseline is still pending"
            );
            watcher.replace(original.clone())?;
            assert_eq!(
                watcher.drain(Budget::default()).generation,
                initial.generation,
                "the original watch set is still installed"
            );
            watcher.replace([original[0].clone(), added.clone()])?;
            assert_eq!(
                watcher.drain(Budget::default()).loss,
                Some(Loss::WatchSetChanged),
                "ordinary replacement still requires a fresh baseline"
            );
        }
    }
    Ok(())
}

#[test]
fn invalid_watch_configuration_is_classified_as_validation() -> TestResult {
    for options in [
        Options {
            max_events: 0,
            ..Options::default()
        },
        Options {
            max_bytes: 0,
            ..Options::default()
        },
        Options {
            root_check_interval: Some(Duration::ZERO),
            ..Options::default()
        },
    ] {
        let error = Watcher::new(options).err().expect("invalid options must be rejected");
        assert!(
            error.is_validation(),
            "invalid options are caller input errors: {error:?}"
        );
        #[cfg(feature = "async")]
        {
            let async_error = gix_notify::asynchronous::Watcher::new(options)
                .err()
                .expect("invalid options must also be rejected by the async constructor");
            assert!(
                async_error.is_validation(),
                "async validation retains the classification: {async_error:?}"
            );
            assert_eq!(
                async_error.to_string(),
                error.to_string(),
                "both watcher frontends reject invalid options identically"
            );
        }
    }
    let mut watcher = Watcher::new(Options::default())?;
    let error = watcher
        .replace([Watch {
            path: PathBuf::from("relative"),
            recursive: true,
        }])
        .expect_err("watch roots must be absolute");
    assert!(error.is_validation(), "relative roots are invalid input: {error:?}");
    assert_eq!(
        watcher.drain(Budget::default()).generation,
        0,
        "invalid input must not change existing coverage"
    );
    Ok(())
}

#[test]
fn synchronization_errors_retain_their_classification_and_concrete_type() {
    for (failure, class, can_retry) in [
        (SynchronizeError::Unsupported, Class::Unsupported, false),
        (SynchronizeError::TimedOut, Class::Retryable, true),
        (SynchronizeError::Busy, Class::Retryable, true),
        (SynchronizeError::CoverageLost, Class::Conflict, false),
        (SynchronizeError::Stopped, Class::Conflict, false),
    ] {
        let error = failure.and_raise(message("could not synchronize notifications"));
        assert_eq!(error.dominant_class(), Some(class), "classification survives context");
        assert_eq!(
            error.can_retry(),
            can_retry,
            "lost coverage requires recovery, not simply retrying synchronization"
        );
        assert_eq!(
            error.downcast_any_ref::<SynchronizeError>(),
            Some(&failure),
            "classification must not erase the concrete recovery contract"
        );
    }
}

#[test]
fn native_delivery_and_unchanged_registration() -> TestResult {
    delivery_and_unchanged_registration(Options::default())
}

#[test]
fn polling_delivery_and_unchanged_registration() -> TestResult {
    delivery_and_unchanged_registration(polling_options())
}

fn delivery_and_unchanged_registration(options: Options) -> TestResult {
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    let changed = root.join("changed");
    let (send, receive) = mpsc::sync_channel(1);
    let mut watcher = Watcher::new(options)?;
    watcher.set_waker(move || {
        let _ = send.try_send(());
    });
    let watch = Watch {
        path: root,
        recursive: true,
    };
    watcher.replace([watch.clone()])?;
    let initial = watcher.drain(Budget::default());
    assert_eq!(
        initial.loss,
        Some(Loss::WatchSetChanged),
        "registration requires a baseline scan"
    );
    watcher.replace([watch.clone()])?;
    let repeated = watcher.drain(Budget::default());
    assert_eq!(
        repeated.generation, initial.generation,
        "unchanged coverage must not restart the backend"
    );
    assert!(
        repeated.loss.is_none(),
        "a healthy unchanged set creates no coverage gap"
    );
    watcher.replace([
        watch.clone(),
        Watch {
            path: watch.path.join("changed"),
            recursive: false,
        },
    ])?;
    assert_eq!(
        watcher.drain(Budget::default()).generation,
        repeated.generation,
        "a child of a recursive root needs no independent registration"
    );

    let extra = tempfile::tempdir()?;
    watcher.replace([
        watch.clone(),
        Watch {
            path: extra.path().canonicalize()?,
            recursive: false,
        },
    ])?;
    assert_eq!(
        watcher.drain(Budget::default()).loss,
        Some(Loss::WatchSetChanged),
        "adding coverage invalidates the baseline without disabling the existing registration"
    );
    watcher.replace([watch])?;
    let reduced = watcher.drain(Budget::default());
    assert_eq!(
        reduced.loss,
        Some(Loss::WatchSetChanged),
        "removing the extra root invalidates the baseline"
    );
    assert!(
        reduced.error.is_none(),
        "reducing coverage must not fail: {:?}",
        reduced.error
    );

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut attempt = 0u32;
    loop {
        std::fs::write(&changed, attempt.to_string())?;
        attempt += 1;
        let _ = receive.recv_timeout(Duration::from_millis(25));
        let batch = watcher.drain(Budget::default());
        assert!(
            batch
                .error
                .as_ref()
                .is_none_or(|error| batch.loss == Some(Loss::Rescan) && error.is_conflict()),
            "delivery may require coverage recovery, but unrelated failures remain errors: {:?}",
            batch.error
        );
        if batch.loss == Some(Loss::Rescan) || batch.events.iter().any(|event| event.paths.contains(&changed)) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "watcher did not report a changing file within five seconds"
        );
    }
    watcher.replace([])?;
    assert_eq!(
        watcher.drain(Budget::default()).loss,
        Some(Loss::WatchSetChanged),
        "removing coverage requires invalidation"
    );
    Ok(())
}

#[test]
fn failed_registration_is_retried_for_the_same_set() -> TestResult {
    retry_failed_registration(Options::default())
}

#[test]
fn failed_polling_registration_is_retried_for_the_same_set() -> TestResult {
    retry_failed_registration(polling_options())
}

fn retry_failed_registration(options: Options) -> TestResult {
    let dir = tempfile::tempdir()?;
    let missing = dir.path().canonicalize()?.join("missing");
    let watch = Watch {
        path: missing.clone(),
        recursive: true,
    };
    let mut watcher = Watcher::new(options)?;
    let error = watcher
        .replace([watch.clone()])
        .expect_err("missing roots require a registration error");
    assert!(error.is_not_found(), "the missing-path classification survives context");
    assert!(!error.is_validation(), "a missing resource is not malformed input");
    assert_eq!(
        error
            .downcast_any_ref::<std::io::Error>()
            .expect("the I/O cause is retained")
            .kind(),
        std::io::ErrorKind::NotFound,
        "classification must preserve the original I/O error"
    );
    let failed = watcher.drain(Budget::default());
    assert!(
        failed.loss.is_some(),
        "a failed registration cannot leave apparently healthy coverage"
    );
    std::fs::create_dir(&missing)?;
    watcher.replace([watch])?;
    let recovered = watcher.drain(Budget::default());
    assert!(
        recovered.generation > failed.generation,
        "retrying the same desired set establishes a fresh generation"
    );
    Ok(())
}

#[cfg(any(
    target_os = "android",
    target_os = "dragonfly",
    target_os = "freebsd",
    target_os = "ios",
    target_os = "netbsd",
    target_os = "openbsd"
))]
#[test]
fn failed_recursive_registration_can_be_retried() -> TestResult {
    let dir = tempfile::tempdir()?;
    let base = dir.path().canonicalize()?;
    let existing = Watch {
        path: base.join("existing"),
        recursive: false,
    };
    fs::create_dir(&existing.path)?;
    let root = Watch {
        path: base.join("watched"),
        recursive: true,
    };
    let child = root.path.join("child");
    fs::create_dir_all(&child)?;
    let changed = child.join("file");
    fs::write(&changed, "initial")?;
    let cycle = root.path.join("cycle");

    for reuse_backend in [false, true] {
        // Both notify backends report a link back to an ancestor during their recursive walk.
        std::os::unix::fs::symlink(".", &cycle)?;
        let mut watcher = Watcher::new(Options::default())?;
        if reuse_backend {
            watcher.replace([existing.clone()])?;
            let baseline = watcher.drain(Budget::default());
            assert!(
                baseline.error.is_none(),
                "the existing watch is healthy before replacement"
            );
        }
        let desired = [existing.clone(), root.clone()];
        let error = watcher
            .replace(desired.clone())
            .expect_err("a failure to walk a descendant must fail the replacement");
        let cause = error
            .downcast_any_ref::<notify::Error>()
            .expect("the registration error retains notify's diagnostic");
        assert_eq!(
            cause.paths.as_slice(),
            std::slice::from_ref(&cycle),
            "the error identifies the descendant"
        );

        let failed = watcher.drain(Budget::default());
        assert_eq!(
            watcher.synchronize_at(&root.path, Instant::now()),
            Err(SynchronizeError::CoverageLost),
            "a failed registration leaves no usable coverage"
        );
        fs::remove_file(&cycle)?;
        watcher.replace(desired)?;
        let recovered = watcher.drain(Budget::default());
        assert_eq!(
            recovered.loss,
            Some(Loss::WatchSetChanged),
            "a retry establishes a baseline"
        );
        assert!(
            recovered.generation > failed.generation,
            "the retry starts a fresh generation"
        );

        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            fs::write(&changed, "updated after retry")?;
            std::thread::sleep(Duration::from_millis(25));
            let batch = watcher.drain(Budget::default());
            assert!(
                batch.error.is_none(),
                "the retried watch set is healthy: {:?}",
                batch.error
            );
            if batch.events.iter().any(|event| event.paths.contains(&changed)) {
                break;
            }
            assert!(Instant::now() < deadline, "the retried watch reports descendant writes");
        }
    }
    Ok(())
}

#[test]
fn root_check_interval_must_be_nonzero_or_disabled() -> TestResult {
    assert_eq!(
        Options::default().root_check_interval,
        Some(Duration::from_secs(1)),
        "periodic root checks retain their one-second default"
    );
    for root_check_interval in [None, Some(Duration::from_millis(25)), Some(Duration::MAX)] {
        let options = Options {
            root_check_interval,
            ..Options::default()
        };
        Watcher::new(options)?;
        #[cfg(feature = "async")]
        gix_notify::asynchronous::Watcher::new(options)?.shutdown().wait()?;
    }
    let error = Watcher::new(Options {
        root_check_interval: Some(Duration::ZERO),
        ..Options::default()
    })
    .err()
    .expect("a zero interval must not create a busy-looping backend; use None to disable checks");
    assert!(error.is_validation(), "a zero interval is invalid caller input");
    Ok(())
}

#[test]
fn application_reconciles_one_shot_changes_and_recovers_from_loss() -> TestResult {
    exercise_application(Options::default())
}

#[test]
fn application_can_select_polling_for_a_local_directory() -> TestResult {
    exercise_application(polling_options())
}

#[test]
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn forced_polling_does_not_offer_a_native_delivery_fence() -> TestResult {
    let directory = tempfile::tempdir()?;
    let root = directory.path().canonicalize()?;
    let watch = Watch {
        path: root.clone(),
        recursive: false,
    };
    let deadline = || Instant::now() + Duration::from_secs(5);
    let mut native = Watcher::new(Options {
        backend: BackendMode::Native,
        ..Options::default()
    })?;
    native.replace([watch.clone()])?;
    native.synchronize_at(&root, deadline())?;

    let mut polling = Watcher::new(polling_options())?;
    polling.replace([watch])?;
    assert_eq!(
        polling.synchronize_at(&root, deadline()),
        Err(SynchronizeError::Unsupported),
        "forcing polling must not install a native watcher even on a local filesystem"
    );
    #[cfg(target_os = "linux")]
    assert_eq!(
        polling.verify_coverage(deadline()),
        Err(SynchronizeError::Unsupported),
        "polling does not offer inotify coverage verification"
    );
    Ok(())
}

fn polling_options() -> Options {
    Options {
        backend: BackendMode::Poll,
        poll_interval: Duration::from_millis(20),
        ..Options::default()
    }
}

#[test]
fn application_reconciles_without_periodic_root_checks() -> TestResult {
    exercise_application(Options {
        root_check_interval: None,
        ..Options::default()
    })
}

fn exercise_application(options: Options) -> TestResult {
    for options in [
        options,
        // Even one event exceeds this limit, regardless of native batching or coalescing.
        Options {
            max_bytes: 1,
            ..options
        },
    ] {
        let directory = tempfile::tempdir()?;
        let root = directory.path().canonicalize()?.join("watched");
        fs::create_dir_all(root.join("before/nested"))?;
        fs::write(root.join("before/nested/file"), "baseline")?;
        // A recovery scan can see a rename before the poller snapshots it. Delete a subtree
        // that was already present at registration so polling always sees a removal.
        let subtree_to_delete = root.join("subtree-to-delete");
        fs::create_dir_all(subtree_to_delete.join("nested"))?;
        fs::write(subtree_to_delete.join("nested/file"), "baseline")?;
        for name in ["edited", "replaced", "deleted"] {
            fs::write(root.join(name), "baseline")?;
        }
        let mut application = Application::new(root.clone(), options)?;
        assert_converges(&mut application, "initial baseline")?;
        assert!(
            !application.losses.is_empty(),
            "registration requires a baseline even if newer loss supersedes WatchSetChanged"
        );

        let created = root.join("created");
        fs::write(&created, "created once")?;
        assert_converges(&mut application, "file creation")?;
        fs::write(root.join("edited"), "edited once")?;
        assert_converges(&mut application, "content change")?;

        // Prepare outside coverage so only the replacement can invalidate the cached file.
        let replacement = directory.path().join("replacement");
        fs::write(&replacement, "atomically replaced")?;
        fs::rename(&replacement, root.join("replaced"))?;
        assert_converges(&mut application, "atomic file replacement")?;

        let renamed = root.join("renamed");
        fs::rename(&created, &renamed)?;
        assert_converges(&mut application, "file rename")?;
        fs::remove_file(root.join("deleted"))?;
        assert_converges(&mut application, "file deletion")?;

        fs::create_dir_all(root.join("new/nested"))?;
        fs::write(
            root.join("new/nested/early"),
            "written before descendant watches may exist",
        )?;
        assert_converges(&mut application, "new populated subtree")?;

        let incoming = directory.path().join("incoming");
        fs::create_dir_all(incoming.join("nested"))?;
        fs::write(incoming.join("nested/file"), "populated outside coverage")?;
        fs::rename(&incoming, root.join("imported"))?;
        assert_converges(&mut application, "subtree moved into coverage")?;

        fs::rename(root.join("before"), root.join("after"))?;
        assert_converges(&mut application, "subtree rename")?;
        fs::write(root.join("after/nested/file"), "edited after moving")?;
        assert_converges(&mut application, "continued coverage of renamed descendants")?;
        fs::remove_dir_all(subtree_to_delete)?;
        assert_converges(&mut application, "subtree deletion")?;

        if options.max_bytes == 1 {
            assert!(
                application.losses.contains(&Loss::Overflow),
                "the bounded queue must exercise full-scan recovery, not just incremental refreshes"
            );
        }
    }
    Ok(())
}

/// A file-content index driven by notifications.
struct Application {
    watcher: Watcher,
    watch: Watch,
    receive: mpsc::Receiver<()>,
    files: BTreeMap<PathBuf, Vec<u8>>,
    losses: Vec<Loss>,
}

impl Application {
    fn new(root: PathBuf, options: Options) -> TestResult<Self> {
        let (send, receive) = mpsc::sync_channel(1);
        let mut watcher = Watcher::new(options)?;
        watcher.set_waker(move || {
            let _ = send.try_send(());
        });
        let watch = Watch {
            path: root,
            recursive: true,
        };
        watcher.replace([watch.clone()])?;
        Ok(Self {
            watcher,
            watch,
            receive,
            files: BTreeMap::new(),
            losses: Vec::new(),
        })
    }

    /// Return whether the event loop should keep draining without waiting for another wake.
    fn poll(&mut self) -> TestResult<bool> {
        let batch = self.watcher.drain(Budget {
            max_events: 1,
            ..Budget::default()
        });
        if let Some(loss) = batch.loss {
            self.losses.push(loss);
            // Healthy registrations are unchanged; failed coverage is restored before scanning.
            self.watcher.replace([self.watch.clone()])?;
            self.files.clear();
            read_files(&self.watch.path, &mut self.files)?;
            // Retrying registration may itself have queued WatchSetChanged. Consume it too.
            return Ok(true);
        }
        assert!(batch.error.is_none(), "native delivery failed without loss: {batch:?}");
        for event in batch.events {
            // Kinds are hints, not operations to replay. Refresh every endpoint and invalidate
            // cached descendants even when the path no longer exists or has changed its type.
            for path in event.paths {
                if path.starts_with(&self.watch.path) {
                    self.files.retain(|cached, _| !cached.starts_with(&path));
                    read_files(&path, &mut self.files)?;
                }
            }
        }
        Ok(batch.more)
    }
}

fn read_files(path: &Path, files: &mut BTreeMap<PathBuf, Vec<u8>>) -> TestResult {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(());
        }
        Err(error) => return Err(error.into()),
    };
    if metadata.is_dir() {
        for entry in fs::read_dir(path)? {
            read_files(&entry?.path(), files)?;
        }
    } else if metadata.is_file() {
        files.insert(path.to_path_buf(), fs::read(path)?);
    }
    Ok(())
}

fn assert_converges(application: &mut Application, phase: &str) -> TestResult {
    // This full scan is only the test oracle: the application never receives it. Each mutation
    // happens once, before polling; the wait loop never writes or refreshes the cache itself.
    let mut expected = BTreeMap::new();
    read_files(&application.watch.path, &mut expected)?;
    assert_ne!(
        application.files, expected,
        "{phase} must make the index stale before notifications are processed"
    );
    // Also allow compatibility backends using notify's default 30-second polling interval.
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let more = application.poll()?;
        if application.files == expected && !more {
            return Ok(());
        }
        assert!(
            Instant::now() < deadline,
            "{phase}: the index did not converge; losses: {:?}, cached: {:?}, expected: {expected:?}",
            application.losses,
            application.files
        );
        if !more {
            // An empty queue is not a delivery barrier. Wait for a wake, not a fixed sleep.
            assert!(
                application
                    .receive
                    .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    .is_ok(),
                "{phase}: no wake before the deadline; losses: {:?}, cached: {:?}, expected: {expected:?}",
                application.losses,
                application.files
            );
        }
    }
}

#[test]
fn pooled_file_watches_share_missing_names_and_keep_independent_queues() -> gix_error::TestResult {
    let fixture = tempfile::tempdir()?;
    let name = fixture.path().canonicalize()?.join("ignore");
    let pool = gix_notify::WatchPool::default();
    let mut first = pool.watcher_for_files();
    let mut second = pool.watcher_for_files();
    let mut other = pool.watcher_for_files();
    other.replace([Watch {
        path: name.with_file_name("other"),
        recursive: false,
    }])?;
    let watch = Watch {
        path: name.clone(),
        recursive: false,
    };
    first.replace([watch.clone()])?;
    assert_eq!(other.drain(Budget::default()).loss, Some(Loss::PoolChanged));
    let baseline = first.drain(Budget::default());
    assert!(
        second
            .replace([Watch {
                recursive: true,
                ..watch.clone()
            }])
            .is_err(),
        "file subscriptions only support individual names"
    );
    second.replace([watch])?;
    assert_eq!(second.drain(Budget::default()).loss, Some(Loss::WatchSetChanged));
    std::fs::write(&name, "rules")?;
    let deadline = Instant::now() + Duration::from_secs(5);
    while !first.is_ready() || !second.is_ready() {
        assert!(Instant::now() < deadline, "both subscriptions observe file creation");
        std::thread::sleep(Duration::from_millis(10));
    }
    drop(second);
    // BSD kqueue can force a parent rescan on creation, invalidating every subscribed name.
    if cfg!(any(
        target_os = "dragonfly",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd"
    )) {
        let batch = other.drain(Budget::default());
        assert_eq!(batch.loss, None, "{batch:?}");
        assert!(batch.error.is_none(), "{batch:?}");
        for event in batch.events {
            assert_eq!(
                event.paths,
                [name.with_file_name("other")],
                "each queue receives only its own name"
            );
        }
    } else {
        assert!(!other.is_ready(), "unrelated file subscribers stay idle");
    }
    let batch = first.drain(Budget::default());
    assert_eq!(
        batch.generation, baseline.generation,
        "duplicate watches preserve queued changes"
    );
    assert!(
        batch.events.iter().any(|event| event.paths.contains(&name)),
        "{batch:?}"
    );
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn file_path_watches_follow_replacement_and_symlink_retargeting() -> gix_error::TestResult {
    let fixture = tempfile::tempdir()?;
    let scratch = fixture.path().canonicalize()?;
    let root = scratch.join("work");
    let link = root.join("ignore");
    let target = scratch.join("rules");
    let replacement = root.join("replacement");
    let other = scratch.join("other-rules");
    let nested = root.join("ignored/deep");
    std::fs::create_dir_all(&nested)?;
    std::fs::write(nested.join("unrelated"), "unrelated")?;

    let mut watcher = Watcher::new_for_files(Options {
        backend: BackendMode::Native,
        root_check_interval: Some(Duration::from_millis(50)),
        ..Default::default()
    })?;
    let watch = Watch {
        path: link.clone(),
        recursive: false,
    };
    watcher.replace([watch.clone()])?;
    assert_eq!(
        watcher.drain(Budget::default()).loss,
        Some(Loss::WatchSetChanged),
        "file mode can register a missing path"
    );
    let (wake, ready) = std::sync::mpsc::channel();
    watcher.set_waker(move || {
        let _ = wake.send(());
    });
    ready.try_recv()?;
    std::fs::remove_file(nested.join("unrelated"))?;
    assert!(
        ready.recv_timeout(Duration::from_millis(200)).is_err(),
        "a deletion below an unrelated directory does not wake a file watcher"
    );

    let mut wait_for_change = || -> gix_error::TestResult {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let batch = watcher.drain(Budget::default());
            assert!(
                batch.loss.is_none(),
                "rebinding a pathname preserves coverage: {batch:?}"
            );
            assert!(batch.error.is_none(), "file watching stays healthy: {:?}", batch.error);
            if !batch.events.is_empty() {
                assert!(
                    batch
                        .events
                        .iter()
                        .all(|event| event.paths.as_slice() == std::slice::from_ref(&link)),
                    "file watches report the subscribed name for changes to either inode"
                );
                return Ok(());
            }
            ready.recv_timeout(deadline.saturating_duration_since(Instant::now()))?;
        }
    };

    std::fs::write(&link, "file created")?;
    wait_for_change()?;
    std::fs::write(&replacement, "file replaced")?;
    std::fs::rename(&replacement, &link)?;
    wait_for_change()?;
    std::fs::write(&link, "replacement edited")?;
    wait_for_change()?;

    std::os::unix::fs::symlink(&target, &replacement)?;
    std::fs::rename(&replacement, &link)?;
    wait_for_change()?;
    std::fs::write(&target, "missing target created")?;
    wait_for_change()?;
    std::fs::write(&target, "target edited")?;
    wait_for_change()?;
    std::fs::write(&other, "retargeted")?;
    std::os::unix::fs::symlink(&other, &replacement)?;
    std::fs::rename(&replacement, &link)?;
    wait_for_change()?;
    std::fs::write(&other, "new target edited")?;
    wait_for_change()?;
    std::fs::remove_file(&link)?;
    wait_for_change()?;
    std::fs::write(&link, "name recreated")?;
    wait_for_change()?;

    std::fs::rename(&root, scratch.join("moved"))?;
    wait_for_change()?;
    std::fs::create_dir(&root)?;
    std::fs::write(&link, "ancestor recreated")?;
    wait_for_change()?;

    watcher.replace([])?;
    let error = watcher
        .replace([Watch {
            recursive: true,
            ..watch.clone()
        }])
        .expect_err("clearing the watch set preserves file-watcher mode");
    assert!(error.is_validation(), "file watchers reject recursive coverage");
    watcher.replace([watch])?;
    assert_eq!(
        watcher.drain(Budget::default()).loss,
        Some(Loss::WatchSetChanged),
        "reinstalling the file watch needs a new baseline"
    );
    assert_eq!(
        watcher.synchronize_at(&root, Instant::now() + Duration::from_secs(1)),
        Err(SynchronizeError::Unsupported),
        "reinstalling the file watch does not switch to the FSEvents marker contract"
    );
    Ok(())
}
