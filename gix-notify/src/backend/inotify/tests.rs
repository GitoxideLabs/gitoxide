use super::*;
use crate::{Budget, Options};
use gix_error::TestResult;
use gix_parallel::{Mutable, lock};
use std::ffi::OsStr;

fn setup() -> TestResult<(tempfile::TempDir, Stream, OwnShared<Mutable<queue::State>>)> {
    let directory = tempfile::tempdir()?;
    let state = OwnShared::new(Mutable::new(queue::State::new(Options::default())));
    let sender = OwnShared::new(queue::Sender::new(state.clone(), 0));
    let stream = Stream::new(
        &[Watch {
            path: directory.path().canonicalize()?,
            recursive: true,
        }],
        sender,
    )?;
    Ok((directory, stream, state))
}

fn event<'a>(stream: &Stream, name: Option<&'a str>, mask: EventMask) -> inotify::Event<&'a OsStr> {
    inotify::Event {
        wd: stream
            .paths
            .values()
            .next()
            .expect("setup installed a root watch")
            .clone(),
        mask,
        cookie: 0,
        name: name.map(OsStr::new),
    }
}

#[test]
fn stopped_workers_report_conflicts_and_preserve_channel_causes() -> TestResult {
    for disconnected in [false, true] {
        let (commands, receive) = mpsc::sync_channel(1);
        drop(receive);
        let mut backend = Backend {
            commands: disconnected.then_some(commands),
            wake: OwnShared::new(eventfd(0, EventfdFlags::NONBLOCK | EventfdFlags::CLOEXEC)?),
            worker: None,
        };
        let error = backend
            .replace(&[])
            .expect_err("a stopped worker cannot replace watches");
        assert!(
            error.is_conflict(),
            "the backend must be recreated before replacing watches"
        );
        assert!(
            !error.is_retryable(),
            "retrying the same stopped worker cannot recover it"
        );
        if disconnected {
            assert!(
                error.downcast_any_ref::<mpsc::SendError<Command>>().is_some(),
                "the original channel disconnection remains available"
            );
        }
    }
    Ok(())
}

#[test]
fn directory_aliases_are_unsupported() -> TestResult {
    let (directory, mut stream, _state) = setup()?;
    let before = directory.path().join("before");
    let after = directory.path().join("after");
    std::fs::create_dir(&before)?;
    stream.add_tree(&before, false)?;
    // Moving the watched inode produces a second path for the same native descriptor without a bind mount.
    std::fs::rename(&before, &after)?;
    let error = stream
        .add_tree(&after, false)
        .expect_err("one descriptor cannot map to two paths");
    assert!(
        error.is_unsupported(),
        "directory aliases need an unsupported descriptor mapping"
    );
    assert!(!error.is_validation(), "both directory paths are valid");
    Ok(())
}

#[test]
fn baseline_verification_reports_a_changed_mount_snapshot() -> TestResult {
    let (_directory, mut stream, state) = setup()?;
    let generation = lock(&state).fence()?.generation;
    let deadline = Instant::now() + std::time::Duration::from_secs(5);
    stream.verify_coverage(generation, deadline)?;

    // Simulate a different mount table without replacing the watched directory or emitting an event.
    stream.mounts = mounts::snapshot(&BTreeMap::new())?;
    assert_eq!(
        stream.verify_coverage(generation, deadline),
        Err(SynchronizeError::CoverageLost),
        "a matching root identity cannot certify a changed mount table"
    );
    let batch = lock(&state).drain(Budget::default());
    assert_eq!(batch.loss, Some(Loss::Rescan), "the consumer must rescan after repair");
    assert_ne!(
        batch.generation, generation,
        "a mount change invalidates earlier coverage"
    );
    Ok(())
}

#[test]
fn kernel_overflow_after_marker_requires_reinstallation_even_after_draining() -> TestResult {
    let (directory, mut stream, state) = setup()?;
    let marker = directory.path().join("marker");
    let events = [
        event(&stream, Some("marker"), EventMask::CREATE),
        event(&stream, None, EventMask::Q_OVERFLOW),
    ];
    assert!(
        stream.publish_batch(events, Some(&marker)),
        "the marker was present in the read"
    );
    let batch = lock(&state).drain(Budget::default());
    assert_eq!(
        batch.loss,
        Some(Loss::Rescan),
        "kernel overflow can lose watch topology"
    );
    let error = batch.error.as_ref().expect("recovery needs a diagnostic");
    assert!(
        error.is_conflict(),
        "kernel overflow invalidates recursive watch coverage"
    );
    assert!(
        !error.is_retryable(),
        "recovery requires reinstallation, not a blind retry"
    );
    assert!(
        !error.is_resource_exhausted(),
        "kernel event loss is not an application allocation limit or allocation failure"
    );
    assert!(stream.failed, "the old directory map cannot continue delivering paths");
    assert_eq!(
        stream.sender.fence(batch.generation),
        Err(SynchronizeError::CoverageLost),
        "acknowledging the loss does not repair missing native watches"
    );
    Ok(())
}

#[test]
fn fences_include_paths_after_the_marker_and_reject_old_markers() -> TestResult {
    let (directory, mut stream, state) = setup()?;
    let marker = directory.path().join("marker");
    let events = [
        event(&stream, Some("before"), EventMask::MODIFY),
        event(&stream, Some("marker"), EventMask::CREATE),
        event(&stream, Some("after"), EventMask::CREATE | EventMask::ISDIR),
    ];
    std::fs::create_dir(directory.path().join("after"))?;
    assert!(
        stream.publish_batch(events, Some(&marker)),
        "the active marker is recognized"
    );
    let fence = stream.sender.fence(0)?;
    let batch = lock(&state).drain(Budget::default());
    assert_eq!(batch.sequence, fence.sequence, "the entire read precedes the fence");
    assert_eq!(batch.events.len(), 2, "only the active marker is filtered");
    assert_eq!(
        batch.events[1].paths,
        [directory.path().join("after")],
        "later paths are included"
    );
    assert_eq!(
        batch.events[1].path_kind,
        PathKind::Directory,
        "directory invalidations cover descendants"
    );
    let events = [event(&stream, Some("old-marker"), EventMask::CREATE)];
    assert!(
        !stream.publish_batch(events, Some(&marker)),
        "an earlier timed-out marker cannot satisfy a new request"
    );
    Ok(())
}

#[test]
fn move_self_after_installing_an_incoming_watch_preserves_coverage() -> TestResult {
    let (directory, mut stream, state) = setup()?;
    let child = directory.path().canonicalize()?.join("child");
    let outside = tempfile::tempdir()?;
    std::fs::create_dir(outside.path().join("source"))?;
    std::fs::rename(outside.path().join("source"), &child)?;
    stream.read_batch(None)?;

    // The parent can report MOVED_TO before the kernel emits MOVE_SELF.
    // Model a watch installed in that window by delivering the trailing
    // notification to the new descriptor.
    let move_self = inotify::Event {
        wd: stream.paths[&child].clone(),
        ..event(&stream, None, EventMask::MOVE_SELF)
    };
    stream.publish_batch([move_self], None);
    let changed = child.join("changed");
    std::fs::write(&changed, "after the move")?;
    stream.read_batch(None)?;
    let batch = lock(&state).drain(Budget::default());
    assert_eq!(batch.loss, None, "the parent already observed the move");
    assert!(
        batch.events.iter().any(|event| event.paths.contains(&changed)),
        "the new descriptor delivers subsequent writes"
    );
    Ok(())
}

#[test]
fn a_parent_installed_after_a_move_cannot_account_for_it() -> TestResult {
    let (directory, mut stream, state) = setup()?;
    let root = directory.path().canonicalize()?;
    let parent = root.join("parent");
    let child = parent.join("child");
    std::fs::create_dir_all(&child)?;
    let shallow = |path| Watch { path, recursive: false };
    stream = Stream::new(&[shallow(root), shallow(child.clone())], stream.sender.clone())?;

    std::fs::rename(&child, parent.join("moved"))?;
    assert!(
        stream.update(None, &[shallow(parent)]),
        "the outer watch permits adding the parent without replacing the stream"
    );
    stream.read_batch(None)?;
    assert_eq!(
        lock(&state).drain(Budget::default()).loss,
        Some(Loss::Rescan),
        "the new parent watch cannot have seen the queued move"
    );
    Ok(())
}

#[test]
fn unknown_descriptors_and_removed_watches_invalidate_coverage() -> TestResult {
    for unknown in [false, true] {
        let (directory, mut stream, state) = setup()?;
        let mut notification = event(&stream, None, EventMask::IGNORED);
        if unknown {
            let child = directory.path().join("unmapped");
            std::fs::create_dir(&child)?;
            notification.wd = stream.native.watches().add(child, WatchMask::CREATE)?;
            notification.mask = EventMask::CREATE;
        }
        stream.publish_batch([notification], None);
        let batch = lock(&state).drain(Budget::default());
        assert_eq!(
            batch.loss,
            Some(Loss::Rescan),
            "unusable descriptor mappings lose coverage"
        );
        let error = batch.error.as_ref().expect("lost coverage has a diagnostic");
        assert!(
            error.is_conflict(),
            "the current watch topology cannot certify coverage"
        );
        assert!(
            !error.is_corrupted(),
            "unmapped descriptors do not prove malformed native data"
        );
        assert_eq!(
            stream.sender.fence(batch.generation),
            Err(SynchronizeError::CoverageLost),
            "loss stays latched until native watches are rebuilt"
        );
    }
    Ok(())
}

#[test]
fn a_failed_expansion_rolls_back_even_after_installation_started() -> TestResult {
    let (directory, mut stream, state) = setup()?;
    let root = directory.path().canonicalize()?;
    let child = root.join("child");
    std::fs::create_dir(&child)?;
    let shallow = |path: PathBuf| Watch { path, recursive: false };
    stream = Stream::new(&[shallow(root.clone())], stream.sender.clone())?;
    let original = stream.paths.clone();
    assert!(
        !stream.update(None, &[shallow(child.clone()), shallow(root.join("vanished"))]),
        "an entry disappeared after the caller validated it"
    );
    assert_eq!(
        stream.paths, original,
        "the unsuccessful expansion left no native mapping"
    );
    assert_eq!(stream.roots, stream.logical, "both filters were rolled back");
    assert!(
        stream.update(None, &[shallow(child.clone())]),
        "the subtree can be retried"
    );
    let retired = stream.paths[&child].clone();
    assert!(stream.update(Some(&child), &[]), "the nested watch can be removed");
    assert!(
        stream.update(None, &[shallow(child)]),
        "reinstall before draining the native queue"
    );
    let stale = |name, mask| inotify::Event {
        wd: retired.clone(),
        mask,
        cookie: 0,
        name,
    };
    stream.publish_batch(
        [
            stale(None, EventMask::IGNORED),
            stale(Some(OsStr::new("stale")), EventMask::MODIFY),
            event(&stream, Some("sibling"), EventMask::MODIFY),
        ],
        None,
    );
    let batch = lock(&state).drain(Budget::default());
    assert_eq!(batch.generation, 0, "retirement does not break continuity");
    assert_eq!(batch.events.len(), 1, "even a write racing IN_IGNORED is discarded");
    assert_eq!(
        batch.events[0].paths,
        [root.join("sibling")],
        "retained events still route"
    );
    Ok(())
}

#[test]
fn descriptor_reuse_requires_a_new_stream() -> TestResult {
    let (directory, mut stream, state) = setup()?;
    let child = directory.path().join("child");
    std::fs::create_dir(&child)?;
    // Simulate wraparound by making the next ID one that was previously allocated.
    stream.last_descriptor = i32::MAX;
    assert!(
        stream.add_tree(&child, false).is_err(),
        "reuse must not assign a stale event a new path"
    );
    assert_eq!(
        lock(&state).drain(Budget::default()).loss,
        Some(Loss::Rescan),
        "ambiguity latches coverage loss"
    );
    Ok(())
}

#[test]
fn failed_replacements_leave_the_worker_for_the_caller_to_retire() -> TestResult {
    let directory = tempfile::tempdir()?;
    let root = directory.path().canonicalize()?;
    let state = OwnShared::new(Mutable::new(queue::State::new(Options::default())));
    let watch = |path| Watch { path, recursive: false };
    let mut backend = Backend::new(
        &[watch(root.clone())],
        queue::Sender::new(state.clone(), 0),
        Options::default(),
    )?;
    let error = backend
        .replace(&[watch(root.join("missing"))])
        .expect_err("a missing directory can't be watched");
    assert!(error.is_not_found(), "the caller learns the cause: {error:?}");
    backend.replace(&[watch(root)])?;
    assert!(lock(&state).error.is_none(), "the worker didn't stop on its own");
    Ok(())
}
