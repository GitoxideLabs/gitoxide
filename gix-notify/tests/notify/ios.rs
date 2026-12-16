use std::{
    fs,
    time::{Duration, Instant},
};

use gix_error::TestResult;
use gix_notify::{Batch, Budget, EventKind, Loss, Options, Watch, Watcher};

#[test]
fn a_lost_kqueue_root_can_be_registered_again() -> TestResult {
    for rename in [false, true] {
        let dir = tempfile::tempdir()?;
        let root = Watch {
            path: dir.path().canonicalize()?.join("watched"),
            recursive: false,
        };
        fs::write(&root.path, "original")?;
        let mut watcher = Watcher::new(Options::default())?;
        watcher.replace([root.clone()])?;
        let _baseline = watcher.drain(Budget::default());

        let event_kind = if rename {
            fs::rename(&root.path, root.path.with_file_name("moved"))?;
            EventKind::Rename
        } else {
            fs::remove_file(&root.path)?;
            EventKind::Remove
        };
        let loss = wait_for(&mut watcher, |batch| {
            batch
                .events
                .iter()
                .any(|event| event.kind == event_kind && event.paths.contains(&root.path))
        });
        assert_eq!(loss.loss, Some(Loss::Rescan), "the registered path lost coverage");
        assert!(
            loss.error.is_some_and(|error| error.is_conflict()),
            "the same watch set must be registered again"
        );

        fs::write(&root.path, "replacement")?;
        watcher.replace([root.clone()])?;
        assert_eq!(
            watcher.drain(Budget::default()).loss,
            Some(Loss::WatchSetChanged),
            "retrying the same paths installs a replacement watch"
        );
        fs::write(&root.path, "updated replacement")?;
        let _delivered = wait_for(&mut watcher, |batch| {
            batch
                .events
                .iter()
                .any(|event| event.kind == EventKind::Modify && event.paths.contains(&root.path))
        });
    }
    Ok(())
}

#[test]
fn removing_a_descendant_keeps_the_root_registered() -> TestResult {
    let dir = tempfile::tempdir()?;
    let root = Watch {
        path: dir.path().canonicalize()?,
        recursive: true,
    };
    let child = root.path.join("child");
    fs::write(&child, "initial")?;
    let mut watcher = Watcher::new(Options::default())?;
    watcher.replace([root.clone()])?;
    let baseline = watcher.drain(Budget::default());

    fs::remove_file(&child)?;
    let removed = wait_for(&mut watcher, |batch| {
        batch
            .events
            .iter()
            .any(|event| event.kind == EventKind::Remove && event.paths.contains(&child))
    });
    assert!(
        removed.loss.is_none() && removed.error.is_none(),
        "a descendant removal leaves recursive root coverage intact"
    );
    watcher.replace([root])?;
    assert_eq!(
        watcher.drain(Budget::default()).generation,
        baseline.generation,
        "healthy root coverage needs no new baseline"
    );
    Ok(())
}

fn wait_for(watcher: &mut Watcher, predicate: impl Fn(&Batch) -> bool) -> Batch {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let batch = watcher.drain(Budget::default());
        if predicate(&batch) {
            return batch;
        }
        assert!(Instant::now() < deadline, "expected kqueue notification did not arrive");
        std::thread::sleep(Duration::from_millis(10));
    }
}
