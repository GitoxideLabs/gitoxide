use super::*;

struct Source {
    housekeeping: Housekeeping,
    batch: Option<Batch>,
    generation: u64,
    coverage: std::result::Result<(), SynchronizeError>,
    /// Simulated fence result. Tests can replace it to model recovery without a native watcher.
    fence: std::result::Result<Fence, SynchronizeError>,
    /// Counts `synchronize_at` calls, including failures, to verify that full-scan replies skip fencing.
    fence_attempts: usize,
}

impl Source {
    fn empty_batch(&self) -> Batch {
        Batch {
            events: Vec::new(),
            loss: None,
            error: None,
            generation: self.generation,
            sequence: 42,
            more: false,
        }
    }
}

#[allow(clippy::unused_async_trait_impl)]
impl EventSource for Source {
    fn housekeeping(&self) -> &Housekeeping {
        &self.housekeeping
    }
    async fn register(&mut self, _watches: &[Watch]) -> Result {
        self.generation += 1;
        self.batch = Some(Batch {
            loss: Some(gix_notify::Loss::WatchSetChanged),
            ..self.empty_batch()
        });
        Ok(())
    }
    fn drain(&mut self, _budget: Budget) -> Batch {
        self.batch.take().unwrap_or_else(|| self.empty_batch())
    }
    async fn verify_coverage(&mut self, _deadline: Instant) -> std::result::Result<(), SynchronizeError> {
        self.coverage
    }
    async fn synchronize_at(
        &mut self,
        _directory: &Path,
        _deadline: Instant,
    ) -> std::result::Result<Fence, SynchronizeError> {
        self.fence_attempts += 1;
        self.fence
    }
    fn supports_cookie_synchronization(&self) -> bool {
        false
    }
    async fn ready(&self) {
        std::future::pending::<()>().await;
    }
    async fn close(self) -> Result {
        Ok(())
    }
}

#[tokio::test(flavor = "current_thread")]
async fn cancelled_housekeeping_keeps_its_worker_budget_until_native_work_finishes() -> gix_error::TestResult {
    let budget = OwnShared::new(Semaphore::new(1));
    let (started, receive_started) = oneshot::channel();
    let (release, receive_release) = std::sync::mpsc::sync_channel(1);
    let mut operation = Box::pin(run_io(&budget, move || {
        let _ = started.send(());
        receive_release.recv().map_err(io::Error::other)?;
        Ok(())
    }));
    assert!(
        tokio::time::timeout(Duration::from_millis(10), &mut operation)
            .await
            .is_err(),
        "native housekeeping yields to executor deadlines"
    );
    receive_started.await?;
    drop(operation);
    assert!(
        budget.try_acquire().is_err(),
        "abandoning a reply does not release the outstanding native operation's budget"
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(10), run_io(&budget, || Ok(())))
            .await
            .is_err(),
        "successors cannot start additional workers while abandoned work remains active"
    );
    release.send(())?;
    let _released = tokio::time::timeout(Duration::from_secs(2), budget.acquire()).await??;
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn cookie_cleanup_holds_ownership_until_the_marker_is_removed() -> gix_error::TestResult {
    let directory = gix_testtools::tempfile::tempdir()?;
    let source = Source {
        housekeeping: Housekeeping::default(),
        batch: None,
        generation: 6,
        coverage: Ok(()),
        fence: Err(SynchronizeError::Unsupported),
        fence_attempts: 0,
    };
    let cookie = create_cookie(&source, directory.path()).await?;
    let path = cookie.path.clone();
    assert!(
        path.exists(),
        "the marker stays present while its observation is pending"
    );
    drop(cookie);
    let _cleaned = tokio::time::timeout(Duration::from_secs(2), source.housekeeping.cookies.acquire()).await??;
    assert!(
        !path.exists(),
        "the cookie budget is released only after native cleanup completes"
    );
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn cancelling_a_root_check_preserves_the_ingested_batch_and_recovery_state() -> gix_error::TestResult {
    let directory = gix_testtools::tempfile::tempdir()?;
    let root = directory.path().canonicalize()?;
    let git_dir = root.join(".git");
    std::fs::create_dir(&git_dir)?;
    let layout = Layout::from_context(Context {
        worktree: root,
        git_dir: git_dir.clone(),
        common_dir: git_dir.clone(),
        endpoint: git_dir.join("socket"),
        precompose_unicode: false,
        ignore_case: false,
    });
    let source = Source {
        housekeeping: Housekeeping::default(),
        batch: None,
        generation: 6,
        coverage: Ok(()),
        fence: Ok(Fence {
            generation: 7,
            sequence: 42,
        }),
        fence_attempts: 0,
    };
    let mut monitor = Monitor::new(layout, source, Default::default()).await?;
    let io = monitor.watcher.housekeeping.io.clone();
    let occupied = io.acquire_owned().await?;
    let batch = Batch {
        events: Vec::new(),
        loss: Some(gix_notify::Loss::Overflow),
        error: None,
        generation: 8,
        sequence: 43,
        more: false,
    };
    assert!(
        tokio::time::timeout(Duration::from_millis(10), monitor.ingest(batch, Instant::now()))
            .await
            .is_err(),
        "a blocked root check can be abandoned without blocking the executor"
    );
    assert_eq!(
        monitor.generation,
        Some(8),
        "coverage invalidation is ingested before any filesystem wait"
    );
    assert!(
        !monitor.healthy && monitor.retry.is_some(),
        "cancellation leaves conservative recovery pending"
    );
    drop(occupied);
    monitor.close().await?;
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn async_responses_use_the_shared_loss_generation_and_deadline_rules() -> gix_error::TestResult {
    for (loss, fence) in [
        (
            None,
            Ok(Fence {
                generation: 7,
                sequence: 42,
            }),
        ),
        (
            Some(gix_notify::Loss::Overflow),
            Ok(Fence {
                generation: 7,
                sequence: 42,
            }),
        ),
        (
            None,
            Ok(Fence {
                generation: 8,
                sequence: 42,
            }),
        ),
        (None, Err(SynchronizeError::TimedOut)),
        (None, Err(SynchronizeError::Busy)),
        (None, Err(SynchronizeError::CoverageLost)),
    ] {
        let directory = gix_testtools::tempfile::tempdir()?;
        let worktree = directory.path().canonicalize()?;
        let git_dir = worktree.join(".git");
        std::fs::create_dir(&git_dir)?;
        let layout = Layout::from_context(Context {
            worktree: worktree.clone(),
            git_dir: git_dir.clone(),
            common_dir: git_dir.clone(),
            endpoint: git_dir.join("socket"),
            precompose_unicode: false,
            ignore_case: false,
        });
        let source = Source {
            housekeeping: Housekeeping::default(),
            batch: None,
            generation: 6,
            coverage: Ok(()),
            fence,
            fence_attempts: 0,
        };
        let mut monitor = Monitor::new(layout, source, Default::default()).await?;
        let now = Instant::now();
        let baseline = monitor.response(b"", now, None).await;
        assert!(baseline.ends_with(b"\0/\0"), "a new client needs a full scan");
        assert_eq!(monitor.watcher.fence_attempts, 0, "a full scan needs no delivery fence");
        let previous = baseline
            .split(|byte| *byte == 0)
            .next()
            .expect("every response begins with a token");
        monitor.watcher.batch = Some(Batch {
            events: vec![gix_notify::Event {
                paths: vec![worktree.join("changed")],
                kind: gix_notify::EventKind::Modify,
                path_kind: gix_notify::PathKind::File,
                scope: gix_notify::EventScope::Entry,
            }],
            loss,
            error: None,
            generation: 7,
            sequence: 42,
            more: false,
        });
        let response = monitor.response(previous, now, None).await;
        if loss.is_none()
            && fence
                == Ok(Fence {
                    generation: 7,
                    sequence: 42,
                })
        {
            assert!(
                response.ends_with(b"\0changed\0"),
                "certified same-generation delivery returns incremental paths"
            );
        } else {
            assert!(
                response.ends_with(b"\0/\0"),
                "loss, generation conflicts and incomplete fences require a full baseline"
            );
        }
        if matches!(fence, Err(SynchronizeError::TimedOut | SynchronizeError::Busy)) {
            assert!(
                monitor.healthy && monitor.retry.is_none(),
                "a transient fence failure leaves coverage eligible for the next query"
            );
            let full_scan_token = response
                .split(|byte| *byte == 0)
                .next()
                .expect("the full response begins with a token");
            assert_ne!(
                full_scan_token, previous,
                "the full response invalidates earlier tokens"
            );
            for _ in 0..5 {
                assert_eq!(
                    monitor.response(previous, now, None).await,
                    response,
                    "queued clients with invalidated tokens receive the current full-scan baseline"
                );
            }
            assert_eq!(
                monitor.watcher.fence_attempts, 1,
                "only the first client waits on the stalled fence"
            );
            monitor.watcher.fence = Ok(Fence {
                generation: 7,
                sequence: 42,
            });
            let next = monitor.response(full_scan_token, now, None).await;
            assert!(
                !next.ends_with(b"\0/\0"),
                "the next query can certify incremental delivery within the recovery interval"
            );
        } else if fence.is_err() {
            assert!(
                !monitor.healthy && monitor.retry.is_some(),
                "failed synchronization schedules recovery"
            );
        }
        monitor.close().await?;
    }
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn full_scan_tokens_require_verified_coverage() -> gix_error::TestResult {
    let directory = gix_testtools::tempfile::tempdir()?;
    let worktree = directory.path().canonicalize()?;
    let git_dir = worktree.join(".git");
    std::fs::create_dir(&git_dir)?;
    let layout = Layout::from_context(Context {
        worktree,
        git_dir: git_dir.clone(),
        common_dir: git_dir.clone(),
        endpoint: git_dir.join("socket"),
        precompose_unicode: false,
        ignore_case: false,
    });
    let source = Source {
        housekeeping: Housekeeping::default(),
        batch: None,
        generation: 6,
        coverage: Ok(()),
        fence: Ok(Fence {
            generation: 7,
            sequence: 42,
        }),
        fence_attempts: 0,
    };
    let options = Options::default();
    let mut monitor = Monitor::new(layout, source, options).await?;
    let now = Instant::now();
    let baseline = monitor.response(b"", now, None).await;
    let previous = baseline.strip_suffix(b"\0/\0").expect("a new client needs a full scan");

    for error in [
        SynchronizeError::Busy,
        SynchronizeError::TimedOut,
        SynchronizeError::CoverageLost,
    ] {
        monitor.watcher.coverage = Err(error);
        let response = monitor.response(b"foreign", now, None).await;
        let token = response
            .strip_suffix(b"\0/\0")
            .expect("coverage failure requires a full scan");
        assert!(!token.is_empty(), "the v2 hook requires a token");
        assert!(
            monitor.journal.retained_sequence(token).is_none(),
            "a scan started after {error} cannot be an incremental baseline"
        );
    }
    assert!(
        monitor.journal.retained_sequence(previous).is_none(),
        "reported coverage loss invalidates earlier baselines"
    );
    assert!(monitor.retry.is_some(), "reported loss schedules watch repair");

    monitor.watcher.coverage = Ok(());
    let recovered = monitor.response(b"foreign", now + options.retry_interval, None).await;
    let token = recovered
        .strip_suffix(b"\0/\0")
        .expect("recovery starts with a full scan");
    assert!(
        monitor.journal.retained_sequence(token).is_some(),
        "verified coverage can establish a reusable baseline"
    );
    assert_eq!(monitor.watcher.fence_attempts, 0, "full scans skip marker delivery");

    monitor.watcher.fence = Ok(Fence {
        generation: 8,
        sequence: 42,
    });
    assert_eq!(
        monitor.response(token, now + options.retry_interval, None).await,
        [token, b"\0"].concat(),
        "the first baseline after repair is reusable on the next query"
    );

    monitor.watcher.fence = Err(SynchronizeError::TimedOut);
    monitor.watcher.coverage = Err(SynchronizeError::TimedOut);
    let fallback = monitor.response(token, now + options.retry_interval, None).await;
    let token = fallback
        .strip_suffix(b"\0/\0")
        .expect("a timed-out fence needs a full scan");
    assert!(
        monitor.journal.retained_sequence(token).is_none(),
        "falling back after a fence timeout also requires verified coverage for reuse"
    );
    monitor.close().await?;
    Ok(())
}
