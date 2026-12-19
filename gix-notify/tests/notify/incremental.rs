use gix_notify::{Budget, Options, Watch, Watcher};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

fn queued_event(watcher: &mut Watcher, _root: &Path) -> gix_error::TestResult {
    let deadline = Instant::now() + Duration::from_secs(5);
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    watcher.synchronize_at(_root, deadline)?;
    while !watcher.is_ready() {
        assert!(
            Instant::now() < deadline,
            "the event must be queued before changing coverage"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

fn delivered(
    watcher: &mut Watcher,
    _root: &Path,
    expected: &Path,
    generation: u64,
) -> gix_error::TestResult<Vec<PathBuf>> {
    let deadline = Instant::now() + Duration::from_secs(5);
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    assert_eq!(
        watcher.synchronize_at(_root, deadline)?.generation,
        generation,
        "both fences span one native registration"
    );
    let mut paths = Vec::new();
    loop {
        let batch = watcher.drain(Budget::default());
        assert_eq!(batch.generation, generation, "the queue retains its baseline");
        assert_eq!(batch.loss, None, "changing nested watches preserves continuity");
        paths.extend(batch.events.into_iter().flat_map(|event| event.paths));
        if paths.iter().any(|path| path == expected) {
            return Ok(paths);
        }
        assert!(Instant::now() < deadline, "missing {} in {paths:?}", expected.display());
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn changing_nested_watches_preserves_queued_events_and_the_generation() -> gix_error::TestResult {
    let fixture = tempfile::tempdir()?;
    let root = fixture.path().canonicalize()?;
    let child = root.join("child");
    let sibling = root.join("sibling");
    let deep = child.join("deep");
    std::fs::create_dir_all(&deep)?;
    std::fs::create_dir(&sibling)?;
    let mut watcher = Watcher::new(Options::default())?;
    #[cfg(windows)]
    let alias = root.join("CHILD");
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let alias = root.join("alias");
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    std::os::unix::fs::symlink(&child, &alias)?;
    watcher.replace([&root, &child, &alias].map(|path| Watch {
        path: path.clone(),
        recursive: false,
    }))?;
    assert!(
        !watcher.try_remove_subtree(&child),
        "a second subscription through an alias shares the canonical child watch"
    );
    assert!(
        !watcher.try_add_subtrees(&[Watch {
            path: sibling.clone(),
            recursive: true
        }]),
        "rebuilding from aliased registrations would lose the native spelling"
    );
    watcher.replace(
        [(&root, false), (&child, false), (&deep, true), (&sibling, true)].map(|(path, recursive)| Watch {
            path: path.clone(),
            recursive,
        }),
    )?;
    let generation = watcher.drain(Budget::default()).generation;
    assert!(
        !watcher.try_remove_subtree(&root),
        "a request that includes the physical root must leave coverage intact"
    );
    let queued = deep.join("queued");
    std::fs::write(&queued, "before removal")?;
    queued_event(&mut watcher, &root)?;
    assert!(
        watcher.try_remove_subtree(&child),
        "the shallow parent keeps the native stream alive"
    );
    let excluded = deep.join("later");
    let included = sibling.join("later");
    std::fs::write(&excluded, "retired subscription")?;
    std::fs::write(&included, "retained subscription")?;
    let paths = delivered(&mut watcher, &root, &included, generation)?;
    assert!(
        paths.contains(&queued) && paths.contains(&included),
        "both old and new events are delivered"
    );
    assert!(
        !paths.contains(&excluded),
        "future descendants of the retired subscription are filtered"
    );

    let queued = sibling.join("queued");
    std::fs::write(&queued, "before addition")?;
    queued_event(&mut watcher, &root)?;
    let recursive = |path: &std::path::Path| Watch {
        path: path.to_owned(),
        recursive: true,
    };
    let outside = tempfile::tempdir()?;
    assert!(
        !watcher.try_add_subtrees(&[recursive(&child), recursive(&outside.path().canonicalize()?)]),
        "adding a physical root requires replacement of the entire set"
    );
    assert!(
        !watcher.try_add_subtrees(&[recursive(&alias)]),
        "an alias is not a canonical registration"
    );
    let rejected = deep.join("rejected");
    std::fs::write(&rejected, "no partial registration")?;
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    watcher.synchronize_at(&root, Instant::now() + Duration::from_secs(5))?;
    assert!(
        watcher.try_add_subtrees(&[recursive(&child)]),
        "the retained native root covers the added subtree"
    );
    let restored = deep.join("restored");
    std::fs::write(&restored, "after addition")?;
    let paths = delivered(&mut watcher, &root, &restored, generation)?;
    assert!(!paths.contains(&rejected), "failed expansion must be atomic");
    assert!(
        paths.contains(&queued) && paths.contains(&restored),
        "queued sibling events survive and new descendants reach the same queue"
    );
    Ok(())
}

#[test]
fn expanding_one_shallow_subscription_keeps_the_other_shallow() -> gix_error::TestResult {
    let fixture = tempfile::tempdir()?;
    let root = fixture.path().canonicalize()?;
    let child = root.join("child");
    std::fs::create_dir(&child)?;
    let shallow = Watch {
        path: root,
        recursive: false,
    };
    let pool = gix_notify::WatchPool::default();
    let mut expanded = pool.watcher();
    let mut unchanged = pool.watcher();
    expanded.replace([shallow.clone()])?;
    unchanged.replace([shallow])?;
    let before = expanded.drain(Budget::default());
    let other = unchanged.drain(Budget::default());
    let file = child.join("file");
    assert!(
        expanded.try_add_subtrees(&[Watch {
            path: child,
            recursive: true
        }]),
        "a shallow physical filter can expand without replacing the stream"
    );
    std::fs::write(&file, "new coverage")?;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let batch = expanded.drain(Budget::default());
        assert_eq!(
            batch.generation, before.generation,
            "expansion preserves the subscriber's queue"
        );
        if batch.events.iter().any(|event| event.paths.contains(&file)) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "newly covered descendants must reach the subscriber"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let batch = unchanged.drain(Budget::default());
    assert_eq!(
        batch.generation, other.generation,
        "other subscribers keep their baselines"
    );
    assert!(
        !batch.events.iter().any(|event| event.paths.contains(&file)),
        "expanding the physical filter must not widen another subscriber's coverage"
    );
    Ok(())
}

#[test]
fn retiring_a_pooled_subtree_preserves_another_subscribers_nested_watch() -> gix_error::TestResult {
    let fixture = tempfile::tempdir()?;
    let root = fixture.path().canonicalize()?;
    let child = root.join("child");
    let nested = child.join("nested");
    std::fs::create_dir_all(&nested)?;
    let pool = gix_notify::WatchPool::default();
    let mut broad = pool.watcher();
    let mut narrow = pool.watcher();
    broad.replace([(&root, false), (&child, true)].map(|(path, recursive)| Watch {
        path: path.clone(),
        recursive,
    }))?;
    narrow.replace([Watch {
        path: nested.clone(),
        recursive: true,
    }])?;
    let broad_generation = broad.drain(Budget::default()).generation;
    let narrow_generation = narrow.drain(Budget::default()).generation;
    assert!(
        !broad.try_remove_subtree(&root),
        "changing the physical root requires replacement and must leave both subscriptions intact"
    );
    assert!(
        broad.try_remove_subtree(&child),
        "a shallow ancestor retains the physical stream"
    );
    let file = nested.join("still-watched");
    std::fs::write(&file, "after removal")?;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let batch = narrow.drain(Budget::default());
        assert_eq!(
            batch.generation, narrow_generation,
            "the nested subscriber keeps its baseline"
        );
        if batch.events.iter().any(|event| event.paths.contains(&file)) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the previously subsumed nested watch must still deliver events"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let batch = broad.drain(Budget::default());
    assert_eq!(
        batch.generation, broad_generation,
        "retiring a subtree preserves the queue"
    );
    assert!(
        !batch.events.iter().any(|event| event.paths.contains(&file)),
        "the retired subtree no longer routes descendant events to its former subscriber"
    );
    Ok(())
}
