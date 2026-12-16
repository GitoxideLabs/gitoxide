use gix_error::TestResult;

use super::{Budget, Loss, Options, Path, Watch, Watcher, WatcherBackend};

#[test]
fn automatic_polling_keeps_disjoint_local_watches_native() -> TestResult {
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
        matches!(watcher.backend, WatcherBackend::Directory(Some(_))) && watcher.poll_backend.is_some(),
        "mixed coverage installs both backends"
    );
    assert_eq!(
        watcher.desired.as_slice(),
        std::slice::from_ref(&local),
        "the local root remains native"
    );
    assert_eq!(
        watcher.polled.as_slice(),
        std::slice::from_ref(&remote),
        "only the remote root is polled"
    );
    let polling = watcher.drain(Budget::default());
    assert_eq!(
        polling.loss,
        Some(Loss::WatchSetChanged),
        "adding a polling-only root requires a new baseline"
    );
    assert!(
        polling.generation > native.generation,
        "adding a polling-only root starts a new generation"
    );

    watcher.replace_with_probe([local.clone(), remote.clone()], probe)?;
    let unchanged = watcher.drain(Budget::default());
    assert_eq!(
        unchanged.generation, polling.generation,
        "the same healthy mixed set is a no-op"
    );
    assert_eq!(unchanged.loss, None, "repeating the mixed set does not require a scan");

    watcher.replace_with_probe([local.clone()], probe)?;
    assert!(
        matches!(watcher.backend, WatcherBackend::Directory(Some(_))) && watcher.poll_backend.is_none(),
        "removing the polling-only root leaves only the native backend"
    );
    let native = watcher.drain(Budget::default());
    assert_eq!(
        native.loss,
        Some(Loss::WatchSetChanged),
        "removing a polling-only root requires a new baseline"
    );
    assert!(
        native.generation > polling.generation,
        "removing a polling-only root starts a new generation"
    );

    watcher.replace_with_probe([local], |_| true)?;
    assert!(
        matches!(watcher.backend, WatcherBackend::Directory(None)) && watcher.poll_backend.is_some(),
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
