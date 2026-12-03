use gix_error::TestResult;

use super::{Budget, Loss, Options, Path, Watch, Watcher, WatcherBackend};

#[test]
fn automatic_polling_switches_backends_as_coverage_changes() -> TestResult {
    let directory = tempfile::tempdir()?;
    let root = directory.path().canonicalize()?;
    let [local, remote] = ["local", "remote"].map(|name| Watch {
        path: root.join(name),
        recursive: false,
    });
    std::fs::create_dir(&local.path)?;
    std::fs::create_dir(&remote.path)?;
    let probe = |path: &Path| path == remote.path;
    let mut watcher = Watcher::new(Options::default())?;

    watcher.replace_with_probe([local.clone()], probe)?;
    assert!(
        matches!(watcher.backend, WatcherBackend::Directory(Some(_))),
        "a local-only watch set uses the native backend"
    );
    let native = watcher.drain(Budget::default());

    watcher.replace_with_probe([local.clone(), remote.clone()], probe)?;
    assert!(
        matches!(watcher.backend, WatcherBackend::Poll(Some(_))),
        "one polling-only root makes the whole watch set use polling"
    );
    let polling = watcher.drain(Budget::default());
    assert_eq!(
        polling.loss,
        Some(Loss::WatchSetChanged),
        "switching to polling requires a new baseline"
    );
    assert!(
        polling.generation > native.generation,
        "the switch starts a new generation"
    );

    watcher.replace_with_probe([local.clone(), remote.clone()], probe)?;
    let unchanged = watcher.drain(Budget::default());
    assert_eq!(
        unchanged.generation, polling.generation,
        "the same healthy polling set is a no-op"
    );
    assert_eq!(
        unchanged.loss, None,
        "repeating the polling set does not require a scan"
    );

    watcher.replace_with_probe([local.clone()], probe)?;
    assert!(
        matches!(watcher.backend, WatcherBackend::Directory(Some(_))),
        "removing the polling-only root restores native coverage"
    );
    let native = watcher.drain(Budget::default());
    assert_eq!(
        native.loss,
        Some(Loss::WatchSetChanged),
        "restoring native coverage requires a new baseline"
    );
    assert!(
        native.generation > polling.generation,
        "restoring native coverage starts a new generation"
    );

    watcher.replace_with_probe([local], |_| true)?;
    assert!(
        matches!(watcher.backend, WatcherBackend::Poll(Some(_))),
        "a change in filesystem classification switches the backend even when the watch paths are unchanged"
    );
    let reclassified = watcher.drain(Budget::default());
    assert_eq!(
        reclassified.loss,
        Some(Loss::WatchSetChanged),
        "reclassification requires a new baseline"
    );
    Ok(())
}
