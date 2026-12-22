use std::{
    cell::Cell,
    ops::{Deref, DerefMut},
};

use gix_error::{TestResult, conflict};

use super::*;

thread_local! {
    static AFTER_REUSE_UNLOCK: Cell<Option<Box<dyn FnOnce()>>> = const { Cell::new(None) };
}

pub(super) fn lock_for_reuse(state: &Mutable<queue::State>) -> impl DerefMut<Target = queue::State> + '_ {
    ReuseGuard {
        guard: lock(state),
        _publish_after_unlock: PublishAfterUnlock(AFTER_REUSE_UNLOCK.take()),
    }
}

struct ReuseGuard<G> {
    // Struct fields drop in declaration order. Release the guard before running the callback.
    guard: G,
    _publish_after_unlock: PublishAfterUnlock,
}

impl<G: Deref> Deref for ReuseGuard<G> {
    type Target = G::Target;

    fn deref(&self) -> &Self::Target {
        &self.guard
    }
}

impl<G: DerefMut> DerefMut for ReuseGuard<G> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.guard
    }
}

struct PublishAfterUnlock(Option<Box<dyn FnOnce()>>);

impl Drop for PublishAfterUnlock {
    fn drop(&mut self) {
        if let Some(publish) = self.0.take() {
            publish();
        }
    }
}

#[test]
fn loss_at_reuse_unlock_requires_a_same_set_retry() -> TestResult {
    let first = tempfile::tempdir()?;
    let second = tempfile::tempdir()?;
    let watch = |dir: &tempfile::TempDir| Watch {
        path: dir.path().to_owned(),
        recursive: false,
    };
    let mut watcher = Watcher::new(Options::default())?;
    watcher.replace([watch(&first)])?;
    let _ = watcher.drain(Budget::default());

    let registration = lock(&watcher.state).registration;
    let sender = OwnShared::new(queue::Sender::new(watcher.state.clone(), registration));
    let retained_sender = sender.clone();
    AFTER_REUSE_UNLOCK.set(Some(Box::new(move || {
        retained_sender.publish(
            Vec::new(),
            Some(Loss::BackendError),
            Some(conflict("retained watch lost coverage").raise()),
        );
    })));

    let desired = [watch(&first), watch(&second)];
    watcher.replace(desired.clone())?;
    let lost = watcher.drain(Budget::default());
    assert!(
        lost.error.is_some_and(|error| error.is_conflict()),
        "loss explains the need to retry"
    );

    watcher.replace(desired.clone())?;
    assert_eq!(
        watcher.drain(Budget::default()).loss,
        Some(Loss::WatchSetChanged),
        "retrying the same set must re-register after a loss"
    );
    assert_eq!(
        lost.loss,
        Some(Loss::BackendError),
        "the retained registration can still report coverage loss during replacement"
    );

    sender.publish(
        Vec::new(),
        Some(Loss::BackendError),
        Some(conflict("stale registration").raise()),
    );
    drop(sender);
    watcher.replace(desired)?;
    let healthy = watcher.drain(Budget::default());
    assert!(
        healthy.loss.is_none() && healthy.error.is_none(),
        "callbacks and shutdown from the old registration leave the recovered set healthy"
    );
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
#[test]
fn extending_a_filter_keeps_only_the_outermost_recursive_watch() -> TestResult {
    let directory = tempfile::tempdir()?;
    let root = directory.path().canonicalize()?;
    std::fs::create_dir_all(root.join("child/nested"))?;
    std::fs::create_dir(root.join("sibling"))?;
    let watch = |name: &str, recursive| Watch {
        path: root.join(name),
        recursive,
    };
    let mut watcher = Watcher::new(Options::default())?;
    watcher.replace([watch("", false), watch("child", false), watch("child/nested", false)])?;
    assert!(watcher.try_add_subtrees(&[
        watch("sibling", false),
        watch("child", true),
        watch("child/nested", true),
        watch("child", false),
    ]));
    assert_eq!(
        watcher.desired,
        [watch("", false), watch("child", true), watch("sibling", false)],
        "upgrading the child subsumes descendants and later shallow additions cannot narrow it"
    );
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
#[test]
fn nested_subscribers_extend_the_filter_without_replacing_the_union() -> TestResult {
    let directory = tempfile::tempdir()?;
    let root = directory.path().canonicalize()?;
    let child = root.join("child");
    let nested = child.join("nested");
    std::fs::create_dir_all(&nested)?;
    let pool = WatchPool::default();
    let mut parent = pool.watcher();
    parent.replace([Watch {
        path: root,
        recursive: false,
    }])?;
    let generation = parent.drain(Budget::default()).generation;

    AFTER_REUSE_UNLOCK.set(Some(Box::new(|| {})));
    let mut subscribers = pool.watchers(
        [
            (nested.clone(), false),
            (child.clone(), true),
            (nested.clone(), true),
            (child, false),
        ]
        .map(|(path, recursive)| [Watch { path, recursive }]),
    )?;
    assert!(
        AFTER_REUSE_UNLOCK.take().is_some(),
        "adding subscriptions under a retained root should bypass full watch set replacement"
    );
    for subscriber in &mut subscribers {
        assert_eq!(subscriber.drain(Budget::default()).loss, Some(Loss::WatchSetChanged));
    }
    // Even a redundant subscriber would reach the reuse check if the pool rebuilt the union.
    AFTER_REUSE_UNLOCK.set(Some(Box::new(|| {})));
    let mut redundant = pool.watcher();
    let covered_watch = Watch {
        path: nested,
        recursive: false,
    };
    redundant.replace([covered_watch.clone()])?;
    assert!(
        AFTER_REUSE_UNLOCK.take().is_some(),
        "a covered addition skips replacement"
    );
    assert_eq!(redundant.drain(Budget::default()).loss, Some(Loss::WatchSetChanged));
    assert_eq!(parent.drain(Budget::default()).generation, generation);

    // The pending drop must be reconciled even if the new registration is
    // already covered by the same recursive read.
    let _batch = pool.defer_removals();
    drop(redundant);
    AFTER_REUSE_UNLOCK.set(Some(Box::new(|| {})));
    let mut replacement = pool.watcher();
    replacement.replace([covered_watch])?;
    assert!(
        AFTER_REUSE_UNLOCK.take().is_none(),
        "a pending removal requires recomputing the union"
    );
    Ok(())
}

#[test]
fn automatic_polling_keeps_disjoint_local_watches_native() -> TestResult {
    let directory = tempfile::tempdir()?;
    let root = directory.path().canonicalize()?;
    let [local, remote] = ["local", "remote"].map(|name| Watch {
        path: root.join(name),
        recursive: false,
    });
    let probe = |path: &Path| path == remote.path;
    let mut files = Watcher::new_for_files(Options::default())?;
    files.replace_with_probe([local.clone(), remote.clone()], probe)?;
    assert_eq!(
        files.desired,
        std::slice::from_ref(&local),
        "missing local names use native coverage"
    );
    assert_eq!(
        files.polled,
        std::slice::from_ref(&remote),
        "missing remote names use polling"
    );
    drop(files);

    std::fs::create_dir(&local.path)?;
    std::fs::create_dir(&remote.path)?;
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
