use std::sync::atomic::{AtomicBool, Ordering};

use gix_error::{TestResult, conflict};

use super::*;

#[test]
fn loss_reported_by_a_reused_registration_requires_a_same_set_retry() -> TestResult {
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
    let weak_sender = OwnShared::downgrade(&sender);
    let report_loss = AtomicBool::new(true);
    // Publish through the retained registration at the first wake after the transition, before
    // native replacement starts. The flag prevents the publication's own wake from recursing.
    lock(&watcher.state).waker = Some(OwnShared::new(move || {
        if report_loss.swap(false, Ordering::Relaxed)
            && let Some(sender) = weak_sender.upgrade()
        {
            sender.publish(
                Vec::new(),
                Some(Loss::BackendError),
                Some(conflict("retained watch lost coverage").raise()),
            );
        }
    }));

    let desired = [watch(&first), watch(&second)];
    watcher.replace(desired.clone())?;
    let lost = watcher.drain(Budget::default());
    assert_eq!(
        lost.loss,
        Some(Loss::BackendError),
        "the retained registration can still report coverage loss during replacement"
    );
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
