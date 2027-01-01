mod optimize_chunk_size_and_thread_limit {
    use gix_parallel::optimize_chunk_size_and_thread_limit;

    #[test]
    fn not_enough_chunks_for_threads() {
        assert_eq!(
            optimize_chunk_size_and_thread_limit(1, Some(10), None, Some(10)),
            (1, Some(5), 5)
        );
        assert_eq!(
            optimize_chunk_size_and_thread_limit(1, Some(10), Some(3), Some(10)),
            (1, Some(3), 3),
            "the thread limit is always respected"
        );
    }

    #[test]
    fn some_more_chunks_per_thread() {
        assert_eq!(
            optimize_chunk_size_and_thread_limit(1, Some(30), None, Some(10)),
            (1, Some(10), 10)
        );
        assert_eq!(
            optimize_chunk_size_and_thread_limit(1, Some(30), Some(5), Some(10)),
            (3, Some(5), 5),
            "the thread limit is always respected"
        );
    }

    #[test]
    fn chunk_size_too_small() {
        assert_eq!(
            optimize_chunk_size_and_thread_limit(1, Some(100), None, Some(10)),
            (5, Some(10), 10)
        );
        assert_eq!(
            optimize_chunk_size_and_thread_limit(1, Some(100), Some(5), Some(10)),
            (10, Some(5), 5),
            "the thread limit is always respected"
        );
    }

    #[test]
    fn chunk_size_too_big() {
        assert_eq!(
            optimize_chunk_size_and_thread_limit(50, Some(100), None, Some(10)),
            (5, Some(10), 10)
        );
        assert_eq!(
            optimize_chunk_size_and_thread_limit(50, Some(100), Some(5), Some(10)),
            (10, Some(5), 5),
            "the thread limit is always respected"
        );
    }

    mod unknown_chunk_count {
        use gix_parallel::optimize_chunk_size_and_thread_limit;

        #[test]
        fn medium_chunk_size_many_threads() {
            assert_eq!(
                optimize_chunk_size_and_thread_limit(50, None, None, Some(4)),
                (50, Some(4), 4),
                "really, what do we know"
            );
        }

        #[test]
        fn medium_chunk_size_single_thread() {
            assert_eq!(
                optimize_chunk_size_and_thread_limit(50, None, None, Some(1)),
                (50, Some(1), 1),
                "single threaded - we don't touch that"
            );
        }

        #[test]
        fn small_chunk_size_single_thread() {
            assert_eq!(
                optimize_chunk_size_and_thread_limit(1, None, None, Some(1)),
                (1, Some(1), 1),
                "single threaded - we don't touch that"
            );
        }

        #[test]
        fn small_chunk_size_many_threads() {
            assert_eq!(
                optimize_chunk_size_and_thread_limit(1, None, None, Some(4)),
                (50, Some(4), 4),
                "we prefer an arbitrary number, which should really be based on effort, but the caller has to adjust for that"
            );
        }
    }

    mod real_values {
        use gix_parallel::optimize_chunk_size_and_thread_limit;

        #[test]
        fn linux_kernel_pack_my_machine_lookup() {
            assert_eq!(
                optimize_chunk_size_and_thread_limit(10000, Some(7_500_000), None, Some(4)),
                (1000, Some(4), 4),
                "the bucket size is capped actually, somewhat arbitrarily"
            );
        }

        #[test]
        fn linux_kernel_pack_my_machine_indexed() {
            assert_eq!(
                optimize_chunk_size_and_thread_limit(1, None, None, Some(4)),
                (50, Some(4), 4),
                "low values are raised to arbitrary value"
            );
            assert_eq!(
                optimize_chunk_size_and_thread_limit(10000, None, None, Some(4)),
                (1000, Some(4), 4),
                "high values are capped"
            );
        }
    }
}

#[test]
fn nested_work_shares_the_pool() -> gix_testtools::TestResult {
    use gix_parallel::ThreadPool;
    use std::{
        sync::atomic::{AtomicUsize, Ordering},
        thread,
    };
    for size in [1, 3] {
        let pool = ThreadPool::new(size, None)?;
        let active = AtomicUsize::new(0);
        let mut ids = [None; 12];
        pool.for_each(&mut ids, 2, |id| {
            assert!(
                active.fetch_add(1, Ordering::Relaxed) < 2,
                "the outer concurrency limit is independent of pool size"
            );
            let (pair, sum) = ThreadPool::pipeline(
                Some(&pool),
                |tx| {
                    tx.send(1).expect("the nested consumer is waiting");
                    pool.join(|| thread::current().id(), || thread::current().id())
                },
                |items| items.sum::<usize>(),
            );
            assert_eq!(sum, 1, "nested producers finish even on one worker");
            *id = Some(pair);
            active.fetch_sub(1, Ordering::Relaxed);
        });
        assert!(ids.iter().all(Option::is_some), "every job was visited");
        let workers: std::collections::HashSet<_> = ids.into_iter().flatten().flat_map(|(a, b)| [a, b]).collect();
        assert!(
            !workers.contains(&thread::current().id()),
            "the submitting thread performs no I/O"
        );
        assert!(
            (1..=size).contains(&workers.len()),
            "nested joins cannot increase the worker budget"
        );
    }
    Ok(())
}

#[test]
fn borrowed_jobs_finish_before_unwinding() -> gix_testtools::TestResult {
    use std::panic::{AssertUnwindSafe, catch_unwind};
    let pool = gix_parallel::ThreadPool::new(2, None)?;
    let mut count = 0;
    let result = catch_unwind(AssertUnwindSafe(|| {
        pool.join(|| panic!("left"), || count += 1);
    }));
    assert!(result.is_err(), "the caller observes worker panics");
    assert_eq!(count, 1, "the other job finished before the panic propagated");
    let result = catch_unwind(AssertUnwindSafe(|| {
        gix_parallel::ThreadPool::pipeline(
            Some(&pool),
            |_: std::sync::mpsc::Sender<()>| count += 1,
            |_| panic!("consumer"),
        );
    }));
    assert!(result.is_err(), "the caller observes consumer panics");
    assert_eq!(count, 2, "producer borrows end before the consumer unwinds");
    assert_eq!(pool.join(|| 1, || 2), (1, 2), "the pool remains usable");
    Ok(())
}

#[test]
fn nested_jobs_can_be_stolen_when_the_owner_is_busy() -> gix_testtools::TestResult {
    use std::{sync::mpsc, thread, time::Duration};
    let pool = gix_parallel::ThreadPool::new(2, None)?;
    pool.for_each(&mut [()], 1, |_| {
        let (send, receive) = mpsc::channel();
        let (left, right) = pool.join(
            move || {
                receive
                    .recv_timeout(Duration::from_secs(5))
                    .expect("a peer steals the queued half of the join");
                thread::current().id()
            },
            move || {
                send.send(()).expect("the other worker is waiting");
                thread::current().id()
            },
        );
        assert_ne!(left, right, "a peer runs one half of the nested join");
    });
    Ok(())
}

#[test]
fn detached_jobs_drain_when_a_worker_drops_the_last_pool_handle() -> gix_testtools::TestResult {
    use std::{sync::mpsc, time::Duration};
    let pool = gix_parallel::ThreadPool::new(1, None)?;
    let last = pool.clone();
    let (release, wait) = mpsc::channel();
    let (done, finished) = mpsc::channel();
    pool.spawn(move || {
        wait.recv().expect("the submitting thread releases this job");
        drop(last);
    });
    pool.spawn(move || done.send(()).expect("the receiver waits for shutdown"));
    drop(pool);
    release.send(())?;
    finished.recv_timeout(Duration::from_secs(5))?;
    Ok(())
}

#[test]
fn invalid_pool_size_is_reported() {
    assert!(
        gix_parallel::ThreadPool::new(usize::MAX, None).is_err(),
        "an impossible queue allocation fails before starting workers"
    );
}

#[test]
fn idle_workers_retire_and_return_for_nested_work() -> gix_testtools::TestResult {
    use std::{cell::OnceCell, sync::mpsc, thread, time::Duration};

    struct OnExit(mpsc::Sender<thread::ThreadId>);
    impl Drop for OnExit {
        fn drop(&mut self) {
            let _ = self.0.send(thread::current().id());
        }
    }
    thread_local! {
        static ON_EXIT: OnceCell<OnExit> = const { OnceCell::new() };
    }

    let pool = gix_parallel::ThreadPool::new(2, Some(Duration::from_millis(30)))?;
    let timeout = Duration::from_secs(5);
    let (exited, exits) = mpsc::channel();
    let (done, finished) = mpsc::channel();
    let clone = pool.clone();
    pool.spawn(move || {
        let register = || {
            ON_EXIT.with(|slot| {
                slot.get_or_init(|| OnExit(exited.clone()));
            });
            thread::current().id()
        };
        let owner = register();
        let peer = || {
            let (tx, rx) = mpsc::channel();
            clone
                .join(
                    move || rx.recv_timeout(timeout).expect("a peer steals the nested job"),
                    move || tx.send(register()).expect("the owner waits for the peer"),
                )
                .0
        };
        let first = peer();
        assert_eq!(exits.recv_timeout(timeout).expect("idle peer exits"), first);
        let second = peer();
        assert_ne!(first, second, "the busy owner restarted its retired peer");
        done.send((owner, second, exits))
            .expect("the caller waits for both workers");
    });
    let (owner, peer, exits) = finished.recv_timeout(timeout)?;
    let retired = [exits.recv_timeout(timeout)?, exits.recv_timeout(timeout)?];
    assert!(
        retired.contains(&owner) && retired.contains(&peer),
        "all idle workers exit"
    );
    assert_eq!(pool.size(), 2, "retirement preserves the worker budget");
    let (tx, rx) = mpsc::channel();
    pool.clone()
        .spawn(move || tx.send(thread::current().id()).expect("the caller is waiting"));
    assert!(
        !retired.contains(&rx.recv_timeout(timeout)?),
        "a clone can restart an idle pool"
    );
    Ok(())
}

#[test]
fn submissions_racing_immediate_retirement_are_drained() -> gix_testtools::TestResult {
    use std::{sync::mpsc, thread, time::Duration};

    let pool = gix_parallel::ThreadPool::new(2, Some(Duration::ZERO))?;
    let (send, recv) = mpsc::channel();
    thread::scope(|scope| {
        for batch in 0..4 {
            let pool = pool.clone();
            let send = send.clone();
            scope.spawn(move || {
                for i in 0..16 {
                    let send = send.clone();
                    pool.spawn(move || {
                        send.send(batch * 16 + i).expect("the caller collects all submissions");
                    });
                    thread::yield_now();
                }
            });
        }
    });
    drop(send);
    let mut seen = (0..64)
        .map(|_| recv.recv_timeout(Duration::from_secs(5)))
        .collect::<Result<Vec<_>, _>>()?;
    seen.sort_unstable();
    assert_eq!(seen, (0..64).collect::<Vec<_>>(), "each submitted job ran exactly once");
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn workers_start_on_the_first_submission() -> gix_testtools::TestResult {
    use gix_parallel::ThreadPool;
    use std::{
        sync::{Barrier, mpsc},
        thread,
    };

    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let thread_count = || {
        std::fs::read_dir("/proc/self/task")
            .and_then(|mut tasks| tasks.try_fold(0, |count, task| task.map(|_| count + 1)))
    };
    let initial = thread_count()?;
    let pool = ThreadPool::new(2, None)?;
    let clone = pool.clone();
    assert_eq!(pool.size(), 2, "the configured size is available before startup");
    assert!(!pool.is_current(), "the caller is outside the pool");
    pool.for_each::<()>(&mut [], 2, |_| unreachable!("no jobs to run"));
    assert_eq!(thread_count()?, initial, "idle pools allocate no worker threads");

    let start = Barrier::new(2);
    let (count, first, second) = thread::scope(|scope| {
        let (release, wait) = mpsc::channel::<()>();
        let submitter = scope.spawn({
            let start = &start;
            move || {
                start.wait();
                let result = clone.join(|| 1, || 2);
                let _ = wait.recv();
                result
            }
        });
        start.wait();
        let first = pool.join(|| 3, || 4);
        let count = thread_count();
        drop(release);
        let second = submitter.join().expect("the second submitter finishes");
        (count, first, second)
    });
    assert_eq!(first, (3, 4), "the original handle submits work");
    assert_eq!(second, (1, 2), "jobs submitted through a clone finish");
    assert_eq!(count?, initial + 3, "the two submitters share two workers");
    Ok(())
}

#[test]
fn a_worker_waiting_for_a_stolen_job_can_help_its_children() -> gix_testtools::TestResult {
    use std::{sync::mpsc, time::Duration};
    let pool = gix_parallel::ThreadPool::new(2, None)?;
    let timeout = Duration::from_secs(2);
    pool.for_each(&mut [()], 1, |_| {
        let (started, entered) = mpsc::channel();
        let (finish, finished) = mpsc::channel();
        let pool = &pool;
        pool.join(
            move || {
                entered.recv_timeout(timeout).expect("a peer stole the outer job");
                finish.send(()).expect("peer waits for the outer job");
            },
            move || {
                started.send(()).expect("owner is active");
                finished.recv_timeout(timeout).expect("owner finished its job");
                let (send, receive) = mpsc::channel();
                pool.join(
                    move || {
                        receive
                            .recv_timeout(timeout)
                            .expect("the waiting owner steals nested work");
                    },
                    move || send.send(()).expect("the peer is active"),
                );
            },
        );
    });
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn metadata_budget_is_shared_by_worktrees() -> gix_testtools::TestResult {
    use std::time::Duration;

    let pool = gix_parallel::ThreadPool::new(8, None)?;
    let timeout = Duration::from_secs(5);
    let (started, starting) = crossbeam_channel::unbounded();
    let (acquired, holders) = crossbeam_channel::unbounded();
    let (release, wait) = crossbeam_channel::bounded(0);
    for _ in 0..8 {
        let worktree = pool.clone();
        let (started, acquired, wait) = (started.clone(), acquired.clone(), wait.clone());
        pool.spawn(move || {
            started.send(()).expect("the caller waits for all jobs");
            let _permit = worktree.acquire_metadata();
            acquired.send(()).expect("the caller counts active batches");
            wait.recv_timeout(timeout).expect("the caller releases each batch");
        });
    }
    for _ in 0..8 {
        starting.recv_timeout(timeout)?;
    }
    for _ in 0..4 {
        holders.recv_timeout(timeout)?;
    }
    assert!(
        holders.recv_timeout(Duration::from_millis(50)).is_err(),
        "the other worktrees wait until a metadata slot is released"
    );
    for _ in 0..4 {
        release.send_timeout((), timeout)?;
        holders.recv_timeout(timeout)?;
    }
    for _ in 0..4 {
        release.send_timeout((), timeout)?;
    }
    Ok(())
}
