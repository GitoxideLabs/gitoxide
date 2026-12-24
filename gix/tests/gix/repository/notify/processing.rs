use std::{thread::ThreadId, time::Duration};

use gix::error::{ErrorExt, message};

use super::*;

#[tokio::test(flavor = "current_thread")]
async fn processing_uses_the_service_worker_and_retains_simultaneous_changes_and_errors() -> TestResult {
    let repo = crate::basic_repo()?;
    let monitor = repo.monitor(Options::default())?;
    let executor = std::thread::current().id();
    let (mut owner, outcome) = monitor
        .into_async(std::cell::Cell::new(0))
        .with_blocking(move |monitor, count| {
            let worker = std::thread::current().id();
            assert_ne!(worker, executor, "outcome processing stays off the executor");
            let mut outcome = monitor.service(Instant::now(), || {
                assert_eq!(
                    std::thread::current().id(),
                    worker,
                    "service and processing use one dispatch"
                );
                count.set(count.get() + 1);
                Err(message("deliberate opener failure").raise())
            });
            assert_eq!(outcome.errors.len(), 1, "servicing errors reach the processor");
            assert!(
                !outcome.changes.is_empty(),
                "failed coverage retains conservative invalidations"
            );
            assert!(
                matches!(outcome.coverage, CoverageStatus::Recovering { .. }),
                "the processor receives coverage recovery state"
            );
            monitor
                .update_subscriptions(
                    None,
                    vec![InvalidationPath {
                        id: InvalidationId(1),
                        path: monitor.layout().git_dir.join("application-state"),
                        changes: Changes {
                            operations: true,
                            ..Changes::default()
                        },
                    }],
                )
                .expect("the worker can resolve an application dependency");
            outcome.errors.push(message("processing diagnostic").raise());
            outcome
        })
        .await?;
    assert_eq!(owner.state().get(), 1, "service updated the non-Sync application state");
    *owner.state_mut().get_mut() += 1;
    let (owner, count) = owner.with_blocking(|_, count| count.get()).await?;
    assert_eq!(count, 2, "the next dispatch sees changes made between calls");
    assert_eq!(outcome.errors.len(), 2, "the returned value preserves both diagnostics");
    assert_eq!(
        owner.monitor().options().additional_paths.len(),
        1,
        "subscription updates remain on the returned monitor"
    );
    assert!(
        !outcome.changes.is_empty(),
        "the returned value preserves simultaneous changes"
    );
    owner.shutdown().await?;
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn processing_failures_can_return_the_monitor_and_panics_report_task_errors() -> TestResult {
    let repo = crate::basic_repo()?;
    let inactive = Options {
        metadata: false,
        worktree_coverage: None,
        ..Options::default()
    };
    let (owner, processed) = repo
        .monitor(inactive.clone())?
        .into_async(())
        .with_blocking(|monitor, ()| {
            let outcome = monitor.service(Instant::now(), || {
                panic!("inactive monitoring never opens a repository")
            });
            assert!(outcome.errors.is_empty(), "inactive servicing has no native errors");
            assert_eq!(
                outcome.coverage,
                CoverageStatus::Inactive,
                "processing failures do not imply failed coverage"
            );
            Err::<(), _>(message("processing failed").raise())
        })
        .await?;
    assert!(
        processed.is_err(),
        "processing failure is separate from service task failure"
    );
    owner.shutdown().await?;
    let (record, dropped) = record_drop();
    let error = repo
        .monitor(inactive)?
        .into_async(record)
        .with_blocking(|_, _| -> () { panic!("deliberate processing panic") })
        .await
        .err()
        .expect("a processing panic is returned as a task error");
    assert!(
        error.to_string().contains("processing repository notifications"),
        "the task failure preserves service context: {error}"
    );
    assert_off_executor(dropped).await?;
    Ok(())
}

struct RecordDrop(Option<tokio::sync::oneshot::Sender<ThreadId>>);

impl Drop for RecordDrop {
    fn drop(&mut self) {
        if let Some(record) = self.0.take() {
            let _ = record.send(std::thread::current().id());
        }
    }
}

fn record_drop() -> (RecordDrop, tokio::sync::oneshot::Receiver<ThreadId>) {
    let (record, dropped) = tokio::sync::oneshot::channel();
    (RecordDrop(Some(record)), dropped)
}

async fn assert_off_executor(dropped: tokio::sync::oneshot::Receiver<ThreadId>) -> TestResult {
    assert_ne!(
        tokio::time::timeout(Duration::from_secs(2), dropped).await??,
        std::thread::current().id(),
        "teardown runs on a blocking worker"
    );
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn dropping_an_idle_owner_releases_state_off_the_executor() -> TestResult {
    let (record, dropped) = record_drop();
    let owner = crate::basic_repo()?.monitor(Options::default())?.into_async(record);
    drop(owner);
    assert_off_executor(dropped).await
}

#[tokio::test(flavor = "current_thread")]
async fn cancelling_processing_keeps_active_work_and_unclaimed_results_on_workers() -> TestResult {
    let (state, state_dropped) = record_drop();
    let (result, result_dropped) = record_drop();
    let owner = crate::basic_repo()?.monitor(Options::default())?.into_async(state);
    let (started, processing) = tokio::sync::oneshot::channel();
    let (release, released) = std::sync::mpsc::channel();
    let reply = owner.with_blocking(move |_, _| {
        let _ = started.send(());
        released.recv().expect("the test releases the active processor");
        result
    });
    tokio::time::timeout(Duration::from_secs(2), processing).await??;
    drop(reply);
    release.send(())?;
    assert_off_executor(state_dropped).await?;
    assert_off_executor(result_dropped).await
}

#[cfg(feature = "status-monitor")]
#[tokio::test(flavor = "current_thread")]
async fn status_handles_travel_with_the_monitor() -> TestResult {
    let repo = crate::basic_repo()?;
    let monitor = repo.monitor(Options::default())?;
    let handle = monitor.worktree_status(&repo, Default::default())?;
    let owner = monitor.into_async(vec![handle]);
    let (owner, result) = owner
        .with_blocking(|monitor, handles| -> gix::Result<_> {
            let repo = monitor.open_worktree(&monitor.layout().git_dir)?;
            let outcome = monitor.service_with_status(Instant::now(), || Ok(repo.clone()), handles.iter_mut());
            handles[0].refresh(&repo, || false)?;
            Ok(outcome)
        })
        .await?;
    assert!(
        result?.errors.is_empty(),
        "the monitor and handle were serviced together"
    );
    assert!(
        owner.state()[0].snapshot().is_some(),
        "the refreshed snapshot remains available"
    );
    owner.shutdown().await?;
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn shutdown_batches_removals_from_monitor_and_state() -> TestResult {
    use gix::notify::plumbing::{BackendMode, Budget, Loss, Watch, WatchPool};

    let pool = WatchPool::new(gix::notify::plumbing::Options {
        backend: BackendMode::Poll,
        ..Default::default()
    })?;
    let fixture = gix_testtools::tempfile::tempdir()?;
    let root = fixture.path().canonicalize()?;
    let mut observer = pool.watcher();
    observer.replace([Watch {
        path: root.clone(),
        recursive: false,
    }])?;
    let mut watchers = Vec::new();
    for name in ["one", "two"] {
        let path = root.join(name);
        std::fs::create_dir(&path)?;
        let mut watcher = pool.watcher();
        watcher.replace([Watch { path, recursive: false }])?;
        watchers.push(watcher);
    }
    let repo = crate::basic_repo()?;
    let monitor = repo.monitor(Options {
        watch_pool: Some(pool),
        ..Options::default()
    })?;
    let (record, mut dropped) = record_drop();
    let (owner, outcome) = monitor
        .into_async((watchers, record))
        .with_blocking(|monitor, _| {
            let git_dir = monitor.layout().git_dir.clone();
            monitor.service(Instant::now(), || gix::open_opts(&git_dir, crate::restricted()))
        })
        .await?;
    assert!(
        outcome.errors.is_empty(),
        "monitor registration succeeded: {:?}",
        outcome.errors
    );
    let baseline = observer.drain(Budget::default());
    owner.shutdown().await?;
    assert_ne!(
        dropped.try_recv()?,
        std::thread::current().id(),
        "shutdown waits for state teardown off the executor"
    );
    let batch = observer.drain(Budget::default());
    assert_eq!(
        batch.loss,
        Some(Loss::PoolChanged),
        "shutdown released physical coverage"
    );
    assert_eq!(
        batch.generation,
        baseline.generation + 1,
        "all subscriptions were removed in one update"
    );
    Ok(())
}
