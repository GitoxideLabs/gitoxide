use std::{ffi::OsString, os::unix::ffi::OsStringExt};

use gix_parallel::{Mutable, lock};

use super::*;

fn deliver(context: &Context, names: &[CString], flags: &[fs::FSEventStreamEventFlags]) {
    assert_eq!(names.len(), flags.len(), "each event path has one set of flags");
    let paths: Vec<_> = names.iter().map(|name| name.as_ptr()).collect();
    let ids: Vec<fs::FSEventStreamEventId> = vec![0; paths.len()];
    unsafe {
        // SAFETY: the context, C strings and arrays remain live throughout the callback.
        callback(
            std::ptr::null(),
            std::ptr::from_ref(context).cast_mut().cast(),
            paths.len(),
            NonNull::from(paths.as_slice()).cast(),
            NonNull::from(flags).cast(),
            NonNull::from(ids.as_slice()).cast(),
        );
    }
}

#[test]
fn ambiguous_native_flags_do_not_guess_a_file_kind() {
    assert_eq!(
        translate(fs::kFSEventStreamEventFlagItemIsDir | fs::kFSEventStreamEventFlagItemIsFile).1,
        PathKind::Any,
        "FSEvents can combine flags from several objects occupying one path"
    );
}

#[test]
fn native_batches_are_published_before_the_fence_and_keep_byte_paths() {
    let state = OwnShared::new(Mutable::new(queue::State::new(crate::Options::default())));
    let sender = OwnShared::new(queue::Sender::new(state.clone(), 0));
    let (reply, receive) = mpsc::sync_channel(1);
    let context = Context {
        roots: MutableOnDemand::new(Vec::new()),
        canonical: true,
        pending: Mutable::new(Some(PendingFence {
            path: PathBuf::from("/watched/cookie"),
            generation: 0,
            reply,
        })),
        sender: sender.clone(),
        watches: MutableOnDemand::new(BTreeMap::from([(PathBuf::from("/watched"), true)])),
    };
    let names = [
        CString::new(b"/watched/first".as_slice()).expect("no NUL"),
        CString::new(b"/watched/cookie".as_slice()).expect("no NUL"),
        CString::new(b"/watched/\xff".as_slice()).expect("no NUL"),
    ];
    let flags = [fs::kFSEventStreamEventFlagItemModified; 3];
    deliver(&context, &names, &flags);
    let fence = wait_for_fence(&receive, Instant::now() + std::time::Duration::from_secs(1))
        .expect("the callback completes the fence after observing its marker");
    assert_eq!(fence.sequence, 2, "the complete native callback precedes a fence");
    let first = lock(&state).drain(crate::Budget {
        max_events: 1,
        max_bytes: usize::MAX,
    });
    assert!(
        first.sequence < fence.sequence,
        "one partial drain does not consume the whole native batch"
    );
    let second = lock(&state).drain(crate::Budget::default());
    assert_eq!(
        second.sequence, fence.sequence,
        "the final event consumes the fence boundary"
    );
    assert_eq!(
        second.events[0].paths[0].as_os_str().as_bytes(),
        b"/watched/\xff",
        "event paths are byte-preserving"
    );
}

#[test]
fn a_queued_marker_reply_cannot_certify_an_expired_fence() -> gix_error::TestResult {
    let (reply, receive) = mpsc::sync_channel(1);
    reply.send(Ok(Fence {
        generation: 7,
        sequence: 42,
    }))?;
    assert_eq!(
        wait_for_fence(&receive, Instant::now()),
        Err(SynchronizeError::TimedOut),
        "a marker result is usable only until the fence deadline"
    );
    Ok(())
}

#[test]
fn loss_after_a_marker_and_queue_overflow_both_abort_its_fence() {
    for case in 0..3 {
        let overflow = case == 0;
        let state = OwnShared::new(Mutable::new(queue::State::new(crate::Options {
            max_events: if overflow { 1 } else { 3 },
            max_bytes: usize::MAX,
            ..crate::Options::default()
        })));
        let (reply, receive) = mpsc::sync_channel(1);
        let context = Context {
            roots: MutableOnDemand::new(Vec::new()),
            canonical: true,
            sender: OwnShared::new(queue::Sender::new(state.clone(), 0)),
            watches: MutableOnDemand::new(BTreeMap::from([(PathBuf::from("/watched"), true)])),
            pending: Mutable::new(Some(PendingFence {
                path: PathBuf::from("/watched/cookie"),
                generation: 0,
                reply,
            })),
        };
        let names = ["/watched/cookie", "/watched/first", "/watched/last"];
        let names: Vec<_> = names
            .into_iter()
            .map(|name| CString::new(name).expect("no NUL"))
            .collect();
        let flags = [
            if case == 2 {
                1 << 31
            } else {
                fs::kFSEventStreamEventFlagItemCreated
            },
            fs::kFSEventStreamEventFlagItemModified,
            if case != 1 {
                fs::kFSEventStreamEventFlagItemModified
            } else {
                1 << 31
            },
        ];
        deliver(&context, &names, &flags);
        assert_eq!(
            receive.try_recv().expect("loss completes the pending request"),
            Err(SynchronizeError::CoverageLost),
            "no marker can certify a partially published or unknown native batch"
        );
        assert_eq!(
            lock(&state).drain(crate::Budget::default()).loss,
            Some(if overflow { Loss::Overflow } else { Loss::Rescan }),
            "each distinct loss remains visible to consumers"
        );
    }
}

#[test]
fn late_marker_from_a_timed_out_request_cannot_complete_its_successor() {
    let state = OwnShared::new(Mutable::new(queue::State::new(crate::Options::default())));
    let (reply, receive) = mpsc::sync_channel(1);
    let context = Context {
        roots: MutableOnDemand::new(Vec::new()),
        canonical: true,
        sender: OwnShared::new(queue::Sender::new(state, 0)),
        watches: MutableOnDemand::new(BTreeMap::from([(PathBuf::from("/watched"), true)])),
        pending: Mutable::new(Some(PendingFence {
            path: PathBuf::from("/watched/new-cookie"),
            generation: 0,
            reply,
        })),
    };
    let name = CString::new("/watched/old-cookie").expect("no NUL");
    let flags = fs::kFSEventStreamEventFlagItemCreated;
    deliver(&context, &[name], &[flags]);
    assert!(
        matches!(receive.try_recv(), Err(mpsc::TryRecvError::Empty)),
        "each fence requires its own unique marker"
    );
    assert!(lock(&context.pending).is_some(), "the newer request remains pending");
}

#[test]
fn stream_wide_loss_is_processed_even_for_filtered_native_paths() {
    let state = OwnShared::new(Mutable::new(queue::State::new(crate::Options::default())));
    let sender = OwnShared::new(queue::Sender::new(state.clone(), 0));
    let context = Context {
        roots: MutableOnDemand::new(Vec::new()),
        canonical: true,
        pending: Mutable::new(None),
        sender: sender.clone(),
        watches: MutableOnDemand::new(BTreeMap::from([(PathBuf::from("/watched"), false)])),
    };
    let name = CString::new("/unrelated").expect("no NUL");
    let flags = fs::kFSEventStreamEventFlagMustScanSubDirs | fs::kFSEventStreamEventFlagKernelDropped;
    deliver(&context, &[name], &[flags]);
    assert_eq!(
        sender.fence(0),
        Err(SynchronizeError::CoverageLost),
        "loss invalidates every outstanding fence"
    );
    assert_eq!(
        lock(&state).drain(crate::Budget::default()).loss,
        Some(Loss::Rescan),
        "loss is not subject to scope filtering"
    );
}

#[test]
fn coalesced_subtrees_preserve_coverage_only_when_disjoint_from_the_logical_watches() {
    for (subtree, loses_coverage) in [
        ("/repo/ignored/deep", false),
        ("/repository", false),
        ("/repo/source", true),
        ("/REPO/SOURCE/subdir", true),
        ("/parent", true),
        ("/repo/ignored", true),
        ("/repo/öther/subdir", true),
        ("", true),
        ("/unrelated/../repo", true),
    ] {
        let state = OwnShared::new(Mutable::new(queue::State::new(crate::Options::default())));
        let sender = OwnShared::new(queue::Sender::new(state.clone(), 0));
        let context = Context {
            roots: MutableOnDemand::new(Vec::new()),
            canonical: true,
            pending: Mutable::new(None),
            sender: sender.clone(),
            watches: MutableOnDemand::new(BTreeMap::from([
                (PathBuf::from("/repo"), false),
                (PathBuf::from("/repo/source"), true),
                (PathBuf::from("/parent/deep/file"), false),
            ])),
        };
        let names = [
            CString::new(subtree).expect("no NUL"),
            CString::new("/repo/file").expect("no NUL"),
        ];
        let flags = [
            fs::kFSEventStreamEventFlagMustScanSubDirs,
            fs::kFSEventStreamEventFlagItemModified,
        ];
        deliver(&context, &names, &flags);
        assert_eq!(sender.fence(0).is_err(), loses_coverage, "coverage for {subtree:?}");
        let batch = lock(&state).drain(crate::Budget::default());
        assert_eq!(
            batch.loss,
            loses_coverage.then_some(Loss::Rescan),
            "loss for {subtree:?}"
        );
        assert!(
            batch
                .events
                .iter()
                .any(|event| event.paths == [PathBuf::from("/repo/file")]),
            "an ordinary change in the same batch is still delivered"
        );
    }
}

#[test]
fn local_filesystem_classification_preserves_io_errors() -> gix_error::TestResult {
    let directory = tempfile::tempdir()?;
    assert!(
        is_local(directory.path())?,
        "the native test fixture resides on a local filesystem"
    );

    let error =
        is_local(&directory.path().join("missing")).expect_err("statfs must fail for a nonexistent fixture path");
    assert!(
        error.is_not_found(),
        "filesystem inspection retains the native classification"
    );
    assert!(!error.is_validation(), "a missing path is not malformed input");
    assert!(
        error.to_string().contains("could not inspect watched filesystem"),
        "statfs failures retain the filesystem inspection context"
    );
    assert_eq!(
        error
            .downcast_any_ref::<std::io::Error>()
            .expect("the native I/O cause is retained")
            .raw_os_error(),
        Some(libc::ENOENT),
        "statfs preserves the missing-path errno"
    );
    Ok(())
}

#[test]
fn invalid_native_paths_are_validation_errors_with_the_original_cause() {
    let error = is_local(Path::new("/invalid\0path")).expect_err("native paths cannot contain NUL bytes");
    assert!(error.is_validation(), "NUL bytes are invalid input, not an I/O failure");
    assert!(
        error.downcast_any_ref::<std::ffi::NulError>().is_some(),
        "validation context retains the concrete conversion error"
    );
}

#[test]
fn trailing_nul_paths_remain_validation_errors() -> gix_error::TestResult {
    let directory = tempfile::tempdir()?;
    let mut bytes = directory.path().as_os_str().as_bytes().to_vec();
    bytes.push(0);
    let path = PathBuf::from(OsString::from_vec(bytes));
    let error = is_local(&path).expect_err("a trailing NUL must not be treated as a path terminator");
    assert!(error.is_validation(), "NUL bytes remain invalid caller input");
    assert!(
        error.to_string().contains("filesystem path contains a NUL byte"),
        "invalid paths retain their validation context"
    );
    assert!(
        error.downcast_any_ref::<std::ffi::NulError>().is_some(),
        "validation retains the concrete conversion error"
    );
    Ok(())
}

#[test]
fn disconnected_control_workers_require_recovery() {
    let (commands, receive) = mpsc::sync_channel(1);
    drop(receive);
    let mut backend = Backend {
        commands: Some(commands),
        worker: None,
        context: WeakShared::new(),
    };
    let error = backend.replace(&[]).expect_err("the control receiver has stopped");
    assert!(error.is_conflict(), "a stopped worker must be recreated");
    assert!(
        error.downcast_any_ref::<mpsc::SendError<Command>>().is_some(),
        "coverage context retains the native channel failure"
    );
}

#[test]
fn identity_checks_cover_reduced_native_roots() -> gix_error::TestResult {
    let directory = tempfile::tempdir()?;
    let parent = directory.path().canonicalize()?;
    let root = parent.join("root");
    let child = root.join("child");
    std::fs::create_dir_all(&child)?;
    let alias = parent.join("alias");
    std::os::unix::fs::symlink(&root, &alias)?;
    let state = OwnShared::new(Mutable::new(queue::State::new(crate::Options::default())));
    let sender = OwnShared::new(queue::Sender::new(state, 0));
    let stream = Stream::new(
        &[
            Watch {
                path: alias,
                recursive: false,
            },
            Watch {
                path: child.clone(),
                recursive: true,
            },
        ],
        sender,
        false,
    )?;
    assert_eq!(
        get_ref(&stream.context.roots).len(),
        1,
        "nested logical watches share one native root"
    );
    assert_eq!(
        get_ref(&stream.context.roots)[0].path,
        root,
        "aliased logical paths reduce to the canonical outer directory"
    );
    assert!(!stream.context.canonical, "aliased watches require full replacement");
    std::fs::rename(&child, root.join("old-child"))?;
    std::fs::create_dir(&child)?;
    stream.context.verify_roots()?;
    std::fs::rename(&root, parent.join("old-root"))?;
    std::fs::create_dir(&root)?;
    let error = stream
        .context
        .verify_roots()
        .expect_err("replacing a native root loses coverage");
    assert!(error.is_conflict(), "root replacement requires coverage reconciliation");
    std::fs::remove_dir(&root)?;
    std::os::unix::fs::symlink(parent.join("old-root"), &root)?;
    let error = stream
        .context
        .verify_roots()
        .expect_err("a symlink to the moved original directory must not hide native root replacement");
    assert!(
        error.is_conflict(),
        "replacement symlinks invalidate native root coverage"
    );
    Ok(())
}
