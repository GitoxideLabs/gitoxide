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
