use gix::status::monitor::{
    Subscriptions,
    subscriptions::{CheckoutId, RefreshMode},
};
use gix_error::{ErrorExt, TestResult, message};

use super::{Changes, Options, fixture, open};

fn options(_: &gix::Repository) -> gix::Result<Options> {
    Ok(Options::default())
}

#[test]
fn failures_before_and_after_acquiring_a_handle_deliver_one_retry() -> TestResult {
    let root = fixture()?;
    let repo = open(root.path())?;
    let monitor = repo.monitor(Default::default())?;
    let mut statuses = Subscriptions::default();
    let checkout = CheckoutId::Primary;
    let fail = |_: &gix::Repository| Err(message("options unavailable").raise());
    statuses
        .refresh(&monitor, &checkout, RefreshMode::Pending, fail, || false)
        .expect_err("the first open cannot prepare options");
    let retry = statuses
        .next_retry()
        .expect("even checkout preparation schedules another attempt");
    assert_eq!(statuses.handles().count(), 0, "a failed open has no baseline");
    assert_eq!(
        statuses.take_due_retries(retry).collect::<Vec<_>>(),
        std::slice::from_ref(&checkout),
        "a silent checkout wakes its consumer"
    );
    assert_eq!(
        statuses.next_retry(),
        None,
        "not refreshing a hidden checkout must not cause a wake loop"
    );
    let initial = statuses.refresh(&monitor, &checkout, RefreshMode::Pending, options, || false)?;
    std::fs::write(root.path().join("tracked"), "changed")?;
    statuses
        .refresh(
            &monitor,
            &checkout,
            RefreshMode::Scoped(Changes::worktree_paths(["tracked"])),
            fail,
            || false,
        )
        .expect_err("the failed reopen must not forget the write");
    let refreshed = statuses.refresh(&monitor, &checkout, RefreshMode::Pending, options, || false)?;
    assert_eq!(
        refreshed.previous_id(),
        Some(initial.snapshot().id()),
        "reopening keeps the baseline"
    );
    assert!(refreshed.changed(), "the failed request preserved the scoped write");
    assert_eq!(
        statuses.next_retry(),
        None,
        "a successful request supersedes the outstanding retry"
    );
    statuses
        .refresh(&monitor, &checkout, RefreshMode::Full, options, || true)
        .expect_err("collection is interrupted");
    let failure = statuses
        .handles()
        .next()
        .and_then(|handle| handle.refresh_failure())
        .expect("interruption preserves the handle");
    assert_eq!(
        statuses.next_retry(),
        Some(failure.retry_at),
        "collection uses the handle's own deadline"
    );
    statuses.remove(&checkout);
    assert_eq!(statuses.next_retry(), None, "eviction also cancels scheduled retries");
    Ok(())
}

#[test]
fn subscriptions_do_not_reuse_handles_from_another_monitor() -> TestResult {
    let root = fixture()?;
    let repo = open(root.path())?;
    let first = repo.monitor(Default::default())?;
    let second = repo.monitor(Default::default())?;
    let mut statuses = Subscriptions::default();
    for monitor in [&first, &second] {
        let refresh = statuses.refresh(monitor, &CheckoutId::Primary, RefreshMode::Pending, options, || false)?;
        assert_eq!(
            refresh.previous_id(),
            None,
            "a new monitor cannot inherit another's notification coverage"
        );
    }
    Ok(())
}

#[test]
fn a_linked_primary_keeps_separate_baselines_and_retires_deselected_handles() -> TestResult {
    use std::time::Instant;

    let root = gix_testtools::scripted_fixture_read_only("make_notify_worktrees.sh")?;
    let linked = root.join("linked-a");
    let mut monitor = open(&linked)?.monitor(gix::notify::Options {
        all_worktrees: true,
        ..Default::default()
    })?;
    let mut statuses = Subscriptions::default();
    let service = |statuses: &mut Subscriptions, monitor: &mut gix::notify::RepositoryMonitor| -> TestResult {
        let outcome = statuses.service(monitor, Instant::now(), || open(&linked));
        assert!(
            outcome.errors.is_empty(),
            "coverage changes succeed: {:?}",
            outcome.errors
        );
        Ok(())
    };
    service(&mut statuses, &mut monitor)?;
    assert_eq!(statuses.handles().count(), 0, "watching alone doesn't open status");
    let main = CheckoutId::Other(None);
    let sibling = CheckoutId::Other(Some("linked-b".into()));
    for (id, dir) in [
        (&CheckoutId::Primary, "linked-a"),
        (&main, "main"),
        (&sibling, "linked-b"),
    ] {
        let refresh = statuses.refresh(&monitor, id, RefreshMode::Pending, options, || false)?;
        assert_eq!(
            refresh.snapshot().git_dir().canonicalize()?,
            open(&root.join(dir))?.git_dir().canonicalize()?,
            "the requested checkout owns its status"
        );
    }
    statuses.defer(&sibling, RefreshMode::Full, Instant::now());
    monitor.update_subscriptions(Some(vec![monitor.layout().common_dir.clone()]), Vec::new())?;
    service(&mut statuses, &mut monitor)?;
    assert_eq!(
        statuses.handles().count(),
        2,
        "deselecting a sibling retires only its baseline"
    );
    assert_eq!(statuses.next_retry(), None, "retired handles cannot wake the view");
    Ok(())
}
