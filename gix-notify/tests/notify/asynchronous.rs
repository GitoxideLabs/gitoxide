use std::time::{Duration, Instant};

use gix_notify::{Budget, Loss, Watch, asynchronous::Watcher};

#[test]
fn registration_readiness_fencing_and_shutdown() -> gix_error::TestResult {
    futures_lite::future::block_on(async {
        let directory = tempfile::tempdir()?;
        let root = directory.path().canonicalize()?;
        let mut watcher = Watcher::new(Default::default())?;
        watcher
            .replace([Watch {
                path: root.clone(),
                recursive: true,
            }])?
            .await?;
        watcher.ready().await;
        let baseline = watcher.drain(Budget::default());
        assert_eq!(
            baseline.loss,
            Some(Loss::WatchSetChanged),
            "registration requires a baseline"
        );
        watcher
            .replace([Watch {
                path: root.clone(),
                recursive: true,
            }])?
            .wait()?;
        assert_eq!(
            watcher.drain(Budget::default()).generation,
            baseline.generation,
            "healthy registration preserves coverage"
        );
        std::fs::write(root.join("changed"), b"data")?;
        let fence = watcher.synchronize_at(&root, Instant::now() + Duration::from_secs(5))?;
        if cfg!(any(target_os = "macos", target_os = "linux")) {
            let fence = fence.await?;
            let mut seen = false;
            loop {
                let batch = watcher.drain(Budget::default());
                assert_eq!(
                    batch.generation, fence.generation,
                    "delivery stays in the certified generation"
                );
                seen |= batch
                    .events
                    .iter()
                    .any(|event| event.paths.contains(&root.join("changed")));
                if batch.sequence >= fence.sequence {
                    break;
                }
            }
            assert!(seen, "preceding writes are published before the same-stream fence");
        } else {
            assert_eq!(fence.await, Err(gix_notify::SynchronizeError::Unsupported));
        }
        watcher.shutdown().await?;
        Ok(())
    })
}

#[test]
fn dropping_registration_preserves_loss_and_diagnostics() -> gix_error::TestResult {
    futures_lite::future::block_on(async {
        let directory = tempfile::tempdir()?;
        let root = directory.path().canonicalize()?;
        let mut watcher = Watcher::new(Default::default())?;
        drop(watcher.replace([Watch {
            path: root.join("missing"),
            recursive: true,
        }])?);
        // Wait for the owner to finish, without assuming dropping a future cancelled native work.
        watcher.idle().await;
        watcher.ready().await;
        let batch = watcher.drain(Budget::default());
        assert!(
            batch.loss.is_some(),
            "cancelled callers cannot hide coverage invalidation"
        );
        assert!(
            batch.error.is_some(),
            "unobserved registration errors remain in the event stream"
        );
        watcher
            .replace([Watch {
                path: root,
                recursive: true,
            }])?
            .await?;
        watcher.shutdown().await?;
        Ok(())
    })
}

#[test]
fn file_subscriptions_observe_creation_and_replacement() -> gix_error::TestResult {
    use gix_notify::{BackendMode, Options, WatchPool};

    futures_lite::future::block_on(async {
        for backend in [BackendMode::Auto, BackendMode::Poll] {
            let options = Options {
                backend,
                poll_interval: Duration::from_millis(20),
                root_check_interval: None,
                ..Default::default()
            };
            let pool = WatchPool::new(options)?;
            // Both standalone and pooled watchers subscribe to the path, not the original file.
            // Its parent can be missing at registration, and edits must still arrive after a rename replaces the file.
            for mut watcher in [Watcher::new_for_files(options)?, pool.watcher_for_files_async()?] {
                let fixture = tempfile::tempdir()?;
                let dir = fixture.path().join("config");
                let path = dir.join("settings");
                watcher
                    .replace([Watch {
                        path: path.clone(),
                        recursive: false,
                    }])?
                    .await?;
                assert_eq!(watcher.drain(Budget::default()).loss, Some(Loss::WatchSetChanged));
                std::fs::create_dir(&dir)?;
                std::fs::write(&path, "created")?;
                expect_file(&mut watcher, &path).await;
                let replacement = dir.join("temporary");
                std::fs::write(&replacement, "replacement")?;
                std::fs::rename(replacement, &path)?;
                expect_file(&mut watcher, &path).await;
                std::fs::write(&path, "edited")?;
                expect_file(&mut watcher, &path).await;
                watcher.shutdown().await?;
            }
        }
        Ok(())
    })
}

async fn expect_file(watcher: &mut Watcher, path: &std::path::Path) {
    let deadline = Instant::now() + Duration::from_secs(1);
    while futures_lite::future::poll_once(watcher.ready()).await.is_none() {
        assert!(Instant::now() < deadline, "no notification for {}", path.display());
        std::thread::sleep(Duration::from_millis(5));
    }
    let batch = watcher.drain(Budget::default());
    assert!(batch.loss.is_none() && batch.error.is_none(), "{batch:?}");
    assert!(!batch.events.is_empty());
    for event in batch.events {
        assert_eq!(event.paths, [path]);
    }
}
