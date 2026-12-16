use std::{
    fs,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use gix_error::TestResult;
use gix_notify::{Batch, Budget, EventKind, Loss, Options, Watch, Watcher};
use gix_parallel::OwnShared;
use notify::Watcher as _;

#[test]
fn inotify_regular_file_creation_is_incremental() -> TestResult {
    if notify::RecommendedWatcher::kind() != notify::WatcherKind::Inotify {
        return Ok(());
    }
    let dir = tempfile::tempdir()?;
    let root = Watch {
        path: dir.path().canonicalize()?,
        recursive: true,
    };
    let mut watcher = Watcher::new(Options::default())?;
    watcher.replace([root.clone()])?;
    let baseline = watcher.drain(Budget::default());
    let file = root.path.join("file");
    fs::write(&file, "created")?;
    let batch = wait_for(&mut watcher, |batch| {
        batch
            .events
            .iter()
            .any(|event| event.kind == EventKind::Create && event.paths.contains(&file))
    });
    assert!(
        batch.loss.is_none() && batch.error.is_none(),
        "creating a regular file is incremental"
    );
    watcher.replace([root])?;
    assert_eq!(
        watcher.drain(Budget::default()).generation,
        baseline.generation,
        "the same watch set needs no re-registration"
    );
    Ok(())
}

#[test]
fn inotify_lost_file_root_can_be_registered_again() -> TestResult {
    if notify::RecommendedWatcher::kind() != notify::WatcherKind::Inotify {
        return Ok(());
    }
    for rename in [false, true] {
        let dir = tempfile::tempdir()?;
        let root = Watch {
            path: dir.path().canonicalize()?.join("watched"),
            recursive: false,
        };
        fs::write(&root.path, "old root")?;
        let mut watcher = Watcher::new(Options::default())?;
        watcher.replace([root.clone()])?;
        let _baseline = watcher.drain(Budget::default());
        if rename {
            fs::rename(&root.path, root.path.with_file_name("moved"))?;
        } else {
            fs::remove_file(&root.path)?;
        }
        let lost = wait_for(&mut watcher, |batch| batch.loss.is_some());
        assert_eq!(
            lost.loss,
            Some(Loss::Rescan),
            "losing the watched root requires recovery"
        );
        assert!(lost.error.is_some(), "recovery must reinstall the watch");

        fs::write(&root.path, "replacement root")?;
        watcher.replace([root.clone()])?;
        let recovered = watcher.drain(Budget::default());
        assert_eq!(
            recovered.loss,
            Some(Loss::WatchSetChanged),
            "the retry installs a new watch"
        );
        fs::write(&root.path, "updated replacement root")?;
        let _delivered = wait_for(&mut watcher, |batch| {
            batch.events.iter().any(|event| event.paths.contains(&root.path))
        });
    }
    Ok(())
}

#[test]
fn inotify_repairs_subtrees_after_the_first_notification() -> TestResult {
    if notify::RecommendedWatcher::kind() != notify::WatcherKind::Inotify {
        return Ok(());
    }
    for move_in in [false, true] {
        let dir = tempfile::tempdir()?;
        let base = dir.path().canonicalize()?;
        let root = Watch {
            path: base.join("watched"),
            recursive: true,
        };
        fs::create_dir(&root.path)?;
        let child = root.path.join("child");
        let early = child.join("early");
        let staging = base.join("staging");
        fs::create_dir(&staging)?;
        let mut watcher = Watcher::new(Options::default())?;
        watcher.replace([root.clone()])?;
        let _baseline = watcher.drain(Budget::default());

        let armed = OwnShared::new(AtomicBool::new(false));
        let write_once = armed.clone();
        let before_watch = early.clone();
        let (written, completed) = mpsc::channel();
        watcher.set_waker(move || {
            if write_once.swap(false, Ordering::AcqRel) {
                // notify calls the waker through its event handler before installing descendant
                // watches. Simulate a scan followed immediately by another process's write.
                let result = (|| -> std::io::Result<bool> {
                    let Some(parent) = before_watch.parent() else {
                        return Ok(false);
                    };
                    let empty = fs::read_dir(parent)?.next().is_none();
                    fs::write(&before_watch, "early write")?;
                    Ok(empty)
                })();
                let _ = written.send(result);
            }
        });
        armed.store(true, Ordering::Release);
        if move_in {
            fs::rename(staging, &child)?;
        } else {
            fs::create_dir(&child)?;
        }
        assert!(
            completed.recv_timeout(Duration::from_secs(5))??,
            "the first notification can arrive before the early write"
        );
        let batch = watcher.drain(Budget::default());
        assert_eq!(
            batch.loss,
            Some(Loss::Rescan),
            "a new subtree requires a fresh baseline"
        );
        assert!(
            batch.error.is_some(),
            "recovery must finish watch installation before the scan"
        );
        watcher.replace([root])?;
        let recovered = watcher.drain(Budget::default());
        assert_eq!(
            recovered.loss,
            Some(Loss::WatchSetChanged),
            "retrying installs the replacement watch set"
        );
        assert!(recovered.error.is_none(), "the replacement watch set is healthy");
        assert_eq!(
            fs::read_to_string(early)?,
            "early write",
            "the new baseline includes the early write"
        );

        let late = child.join("late");
        fs::write(&late, "written after registration")?;
        let created = wait_for(&mut watcher, |batch| {
            batch
                .events
                .iter()
                .any(|event| event.kind == EventKind::Create && event.paths.contains(&late))
        });
        assert!(
            created.loss.is_none() && created.error.is_none(),
            "the descendant watch reports later file creation incrementally"
        );
    }
    Ok(())
}

fn wait_for(watcher: &mut Watcher, predicate: impl Fn(&Batch) -> bool) -> Batch {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let batch = watcher.drain(Budget::default());
        if predicate(&batch) {
            return batch;
        }
        assert!(Instant::now() < deadline, "expected notification did not arrive");
        std::thread::sleep(Duration::from_millis(10));
    }
}
