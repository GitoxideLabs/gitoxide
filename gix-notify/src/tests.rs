use std::{
    cell::RefCell,
    sync::atomic::{AtomicBool, Ordering},
};

use gix_error::{TestResult, conflict};

use super::*;

thread_local! {
    static AFTER_REUSE_DECISION: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
}

pub(super) fn after_reuse_decision() {
    if let Some(probe) = AFTER_REUSE_DECISION.with(RefCell::take) {
        probe();
    }
}

#[test]
fn loss_at_the_reuse_decision_requires_a_same_set_retry() -> TestResult {
    assert_same_set_retry(true)
}

#[test]
fn loss_reported_by_a_reused_registration_requires_a_same_set_retry() -> TestResult {
    assert_same_set_retry(false)
}

fn assert_same_set_retry(at_reuse_decision: bool) -> TestResult {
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
    let report_loss_on_wake = OwnShared::new(AtomicBool::new(!at_reuse_decision));
    let armed = report_loss_on_wake.clone();
    // The first wake after the transition runs before native replacement starts.
    lock(&watcher.state).waker = Some(OwnShared::new(move || {
        if armed.swap(false, Ordering::Relaxed)
            && let Some(sender) = weak_sender.upgrade()
        {
            report_coverage_loss(&sender);
        }
    }));
    if at_reuse_decision {
        let state = watcher.state.clone();
        let sender = sender.clone();
        AFTER_REUSE_DECISION.with(|probe| {
            probe.replace(Some(Box::new(move || {
                // Publish at the first point a native callback could take the queue lock.
                // With the old split transition, that point is here. With the lock still
                // held, defer publication to the first wake after it has been released.
                if state.try_lock().is_some() {
                    report_coverage_loss(&sender);
                } else {
                    report_loss_on_wake.store(true, Ordering::Relaxed);
                }
            })));
        });
    }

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

fn report_coverage_loss(sender: &queue::Sender) {
    sender.publish(
        Vec::new(),
        Some(Loss::BackendError),
        Some(conflict("retained watch lost coverage").raise()),
    );
}
