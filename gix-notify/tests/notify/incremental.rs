use gix_notify::{Budget, Loss, Options, Watch, WatchPool, Watcher};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

fn queued_event(watcher: &mut Watcher, _root: &Path) -> gix_error::TestResult {
    let deadline = Instant::now() + Duration::from_secs(5);
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    watcher.synchronize_at(_root, deadline)?;
    wait_until_ready(watcher, deadline);
    Ok(())
}

fn wait_until_ready(watcher: &Watcher, deadline: Instant) {
    while !watcher.is_ready() {
        assert!(
            Instant::now() < deadline,
            "the event must be queued before changing coverage"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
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
    wait_for_paths(watcher, expected, generation, deadline)
}

fn wait_for_paths(
    watcher: &mut Watcher,
    expected: &Path,
    generation: u64,
    deadline: Instant,
) -> gix_error::TestResult<Vec<PathBuf>> {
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
fn new_pooled_subscribers_preserve_queued_events_and_cover_new_directories() -> gix_error::TestResult {
    let fixture = tempfile::tempdir()?;
    let root = fixture.path().canonicalize()?;
    let child = root.join("child");
    let nested = child.join("nested");
    let sibling = root.join("sibling");
    std::fs::create_dir_all(&nested)?;
    std::fs::create_dir(&sibling)?;
    let watch = |path: &Path, recursive| Watch {
        path: path.to_owned(),
        recursive,
    };
    let pool = WatchPool::default();
    let mut parent = pool.watcher();
    parent.replace([watch(&root, false), watch(&nested, false)])?;
    let mut probe = pool.watcher();
    probe.replace([watch(&nested, false)])?;
    let generation = parent.drain(Budget::default()).generation;
    let probe_generation = probe.drain(Budget::default()).generation;
    let queued = nested.join("queued");
    std::fs::write(&queued, "before registration")?;
    // The event for `queued` must be in `parent`'s queue before more subscribers are added. Otherwise,
    // this test could pass even if adding them discarded queued events.
    //
    // Calling `parent.drain()` to check would remove the event from that queue. Instead, call
    // `probe.drain()` until it returns the event: `probe` also watches `nested`, but has its own queue.
    // The pool delivers an event to all current subscribers before adding any others, so `parent` will
    // have it too.
    //
    // `parent.is_ready()` wouldn't be enough. It is true after any event, and on macOS, events from
    // creating the directories above can still arrive at this point.
    let deadline = Instant::now() + Duration::from_secs(5);
    wait_for_paths(&mut probe, &queued, probe_generation, deadline)?;

    let mut subscribers = pool.watchers([[watch(&child, true)], [watch(&sibling, false)], [watch(&nested, true)]])?;
    let baseline = |watcher: &mut Watcher| {
        let batch = watcher.drain(Budget::default());
        assert_eq!(
            batch.loss,
            Some(Loss::WatchSetChanged),
            "each new subscriber establishes its own baseline"
        );
        batch.generation
    };
    let broad = baseline(&mut subscribers[0]);
    let narrow = baseline(&mut subscribers[1]);
    let covered = baseline(&mut subscribers[2]);
    let batch = parent.drain(Budget::default());
    assert_eq!(batch.generation, generation);
    assert_eq!(batch.loss, None);
    assert!(
        batch.events.iter().any(|event| event.paths.contains(&queued)),
        "a recursive addition must preserve queued changes from the narrower watch"
    );
    let inside = nested.join("after");
    let other = sibling.join("after");
    std::fs::write(&inside, "both subscriptions")?;
    std::fs::write(&other, "sibling only")?;
    let deadline = Instant::now() + Duration::from_secs(5);
    let paths = wait_for_paths(&mut parent, &inside, generation, deadline)?;
    assert!(!paths.contains(&other), "the shallow parent keeps its original scope");
    let paths = wait_for_paths(&mut subscribers[0], &inside, broad, deadline)?;
    assert!(!paths.contains(&other), "the recursive subscriber excludes its sibling");
    let paths = wait_for_paths(&mut subscribers[1], &other, narrow, deadline)?;
    assert!(!paths.contains(&inside), "the sibling has its own queue");
    let paths = wait_for_paths(&mut subscribers[2], &inside, covered, deadline)?;
    assert!(!paths.contains(&other), "a subsumed subscriber keeps its own scope");
    Ok(())
}

#[test]
fn adding_an_independent_root_cannot_hide_a_replaced_directory() -> gix_error::TestResult {
    let fixture = tempfile::tempdir()?;
    let parent = fixture.path().canonicalize()?;
    let watch = |name: &str| Watch {
        path: parent.join(name),
        recursive: true,
    };
    std::fs::create_dir(parent.join("first"))?;
    std::fs::create_dir(parent.join("second"))?;
    let pool = WatchPool::new(Options {
        backend: gix_notify::BackendMode::Native,
        root_check_interval: None,
        ..Options::default()
    })?;
    let mut first = pool.watcher();
    first.replace([watch("first")])?;
    let initial = first.drain(Budget::default());
    std::fs::rename(parent.join("first"), parent.join("old"))?;
    std::fs::create_dir(parent.join("first"))?;
    let mut second = pool.watcher();
    second.replace([watch("second")])?;
    let batch = first.drain(Budget::default());
    assert!(
        batch.generation != initial.generation && batch.loss.is_some(),
        "the retained watch referred to the old directory: {batch:?}"
    );
    Ok(())
}

#[test]
fn a_new_subscriber_must_reconcile_pending_root_removals() -> gix_error::TestResult {
    let fixture = tempfile::tempdir()?;
    let root = fixture.path().canonicalize()?;
    let watch = |name: &str| Watch {
        path: root.join(name),
        recursive: false,
    };
    std::fs::create_dir_all(root.join("kept/child"))?;
    std::fs::create_dir(root.join("retired"))?;
    let pool = WatchPool::default();
    let mut watchers = pool.watchers([[watch("kept")], [watch("retired")]])?;
    let guard = pool.defer_removals();
    drop(watchers.pop());
    let mut child = pool.watcher();
    child.replace([watch("kept/child")])?;
    assert_eq!(child.drain(Budget::default()).loss, Some(Loss::WatchSetChanged));
    assert_eq!(
        watchers[0].drain(Budget::default()).loss,
        Some(Loss::PoolChanged),
        "retiring a disjoint root requires replacement even when the addition is nested"
    );
    drop(guard);
    assert_eq!(
        watchers[0].drain(Budget::default()).loss,
        None,
        "the batch was already reconciled"
    );
    Ok(())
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
    let pool = WatchPool::default();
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
    let pool = WatchPool::default();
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
