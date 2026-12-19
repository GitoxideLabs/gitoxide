use std::{
    cell::RefCell,
    marker::PhantomData,
    panic::{AssertUnwindSafe, catch_unwind, resume_unwind},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use crossbeam_channel::{Receiver, Sender, TryRecvError, after, bounded, never, select_biased, unbounded};
use crossbeam_deque::{Steal, Stealer, Worker};

type Task<'a> = Box<dyn FnOnce() + Send + 'a>;

struct Job {
    task: Task<'static>,
    done: Option<Sender<thread::Result<()>>>,
}

impl Job {
    fn run(self) {
        let result = catch_unwind(AssertUnwindSafe(self.task));
        if let Some(done) = self.done {
            let _ = done.send(result);
        }
    }
}

struct Local {
    shared: Arc<Shared>,
    queue: Worker<Job>,
}

thread_local! {
    static LOCAL: RefCell<Option<Local>> = const { RefCell::new(None) };
}

struct Shared {
    roots: Receiver<Job>,
    idle_timeout: Option<Duration>,
    workers: crate::Mutable<Workers>,
    peers: Vec<Stealer<Job>>,
    wake: Sender<()>,
    ready: Receiver<()>,
}

struct Workers {
    // Each queue has exactly one owner. Leave it here until spawning succeeds
    // so even a failed restart preserves the original peer stealers.
    queues: Vec<Option<Worker<Job>>>,
    vacant: Vec<usize>,
}

impl Shared {
    fn start(self: &Arc<Self>, workers: &mut Workers) -> std::io::Result<()> {
        if workers.vacant.is_empty() {
            return Ok(());
        }
        // Only transfer queues after the entire batch starts. On spawn failure
        // the new threads exit without touching their slots and a retry is safe.
        let started = Arc::new(AtomicBool::new(false));
        for &id in &workers.vacant {
            let shared = Arc::clone(self);
            let started = Arc::clone(&started);
            thread::Builder::new()
                .name(format!("gix-worker-{id}"))
                .spawn(move || shared.work(id, started))?;
        }
        workers.vacant.clear();
        started.store(true, Ordering::Relaxed);
        Ok(())
    }

    fn work(self: Arc<Self>, id: usize, started: Arc<AtomicBool>) {
        let queue = {
            let mut workers = self.workers.lock();
            if !started.load(Ordering::Relaxed) {
                return;
            }
            workers.queues[id].take().expect("each worker owns one queue")
        };
        drop(started);
        LOCAL.set(Some(Local {
            shared: Arc::clone(&self),
            queue,
        }));
        loop {
            let job = LOCAL
                .with_borrow(|slot| {
                    slot.as_ref()
                        .expect("worker installed")
                        .receive(&self.roots, self.idle_timeout)
                })
                .or_else(|| {
                    // On timeout, recheck under the same lock as submission. A racing
                    // publisher either left us work or will find our vacant slot.
                    let mut workers = self.workers.lock();
                    let job = self
                        .roots
                        .try_recv()
                        .ok()
                        .or_else(|| LOCAL.with_borrow(|slot| slot.as_ref().expect("worker installed").nested()));
                    if job.is_none() {
                        workers.queues[id] = Some(LOCAL.take().expect("worker installed").queue);
                        workers.vacant.push(id);
                    }
                    job
                });
            let Some(job) = job else { return };
            job.run();
        }
    }

    fn wake_one(&self) {
        // A single outstanding hint bridges the gap between scanning and parking.
        // A thief passes it on so a burst can engage more than one worker.
        let _ = self.wake.try_send(());
    }
}

impl Local {
    fn nested(&self) -> Option<Job> {
        loop {
            if let Some(job) = self.queue.pop() {
                return Some(job);
            }
            let mut retry = false;
            for peer in &self.shared.peers {
                match peer.steal() {
                    Steal::Success(job) => {
                        self.shared.wake_one();
                        return Some(job);
                    }
                    Steal::Retry => retry = true,
                    Steal::Empty => {}
                }
            }
            if !retry {
                return None;
            }
        }
    }

    // At top level prefer newly submitted roots, then local LIFO jobs, then peers.
    // Inside a scope prefer its results instead of recursively starting unrelated roots.
    fn receive<T>(&self, preferred: &Receiver<T>, idle_timeout: Option<Duration>) -> Option<T> {
        loop {
            match preferred.try_recv() {
                Ok(value) => return Some(value),
                Err(TryRecvError::Disconnected) => return None,
                Err(TryRecvError::Empty) => {}
            }
            if let Some(job) = self.nested() {
                job.run();
                continue;
            }
            // Only top-level workers can retire. Ignore stale wakeups without
            // extending the deadline, and reset it after actually running a job.
            let timeout = idle_timeout.map_or_else(never, after);
            loop {
                select_biased! {
                    recv(preferred) -> value => return value.ok(),
                    recv(timeout) -> _ => return None,
                    recv(self.shared.ready) -> _ => {
                        if let Some(job) = self.nested() {
                            job.run();
                            break;
                        }
                    }
                }
            }
        }
    }
}

pub(super) struct Pool {
    shared: Arc<Shared>,
    pub(super) metadata: Option<(Sender<()>, Receiver<()>)>,
    submit: Sender<Job>,
}

impl std::fmt::Debug for Pool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pool").field("workers", &self.size()).finish()
    }
}

impl Pool {
    pub(super) fn new(size: usize, idle_timeout: Option<Duration>) -> std::io::Result<Self> {
        let mut queues = Vec::new();
        queues.try_reserve_exact(size).map_err(std::io::Error::other)?;
        queues.extend((0..size).map(|_| Worker::new_lifo()));
        // More concurrent lstat calls on macOS cost substantially more kernel time
        // without improving throughput. Keep the rest of the pool available for I/O.
        const METADATA_LIMIT: usize = 4;
        let (wake, ready) = bounded(1);
        let (submit, roots) = unbounded();
        Ok(Self {
            shared: Arc::new(Shared {
                wake,
                ready,
                peers: queues.iter().map(Worker::stealer).collect(),
                roots,
                idle_timeout,
                workers: crate::Mutable::new(Workers {
                    vacant: (0..size).collect(),
                    queues: queues.into_iter().map(Some).collect(),
                }),
            }),
            metadata: (cfg!(target_os = "macos") && size > METADATA_LIMIT).then(|| bounded(METADATA_LIMIT)),
            submit,
        })
    }

    pub(super) fn start(&self) -> std::io::Result<()> {
        self.shared.start(&mut self.shared.workers.lock())
    }

    pub(super) fn size(&self) -> usize {
        self.shared.peers.len()
    }

    fn local<T>(&self, f: impl FnOnce(&Local) -> T) -> Option<T> {
        LOCAL.with_borrow(|slot| {
            slot.as_ref()
                .filter(|local| Arc::ptr_eq(&local.shared, &self.shared))
                .map(f)
        })
    }

    pub(super) fn is_current(&self) -> bool {
        self.local(|_| ()).is_some()
    }

    pub(super) fn spawn(&self, job: impl FnOnce() + Send + 'static) {
        self.submit(Job {
            task: Box::new(job),
            done: None,
        });
    }

    fn submit(&self, job: Job) {
        let mut workers = self.shared.workers.lock();
        if let Err(_err) = self.shared.start(&mut workers) {
            drop(workers);
            gix_trace::warn!(error = %_err, "Could not start I/O workers");
            job.run();
            return;
        }
        if job.done.is_some() && self.is_current() {
            self.local(|local| local.queue.push(job));
            self.shared.wake_one();
        } else {
            self.submit.send(job).expect("the pool owns the receiver");
        }
    }

    pub(super) fn scope<'env, R>(&'env self, body: impl FnOnce(&Scope<'env>) -> R) -> R {
        let (done, results) = unbounded();
        let scope = Scope {
            pool: self,
            done,
            invariant: PhantomData,
        };
        // Unwinding past live borrowed jobs would invalidate their captures.
        struct Abort;
        impl Drop for Abort {
            fn drop(&mut self) {
                std::process::abort();
            }
        }
        let abort = Abort;
        let output = catch_unwind(AssertUnwindSafe(|| body(&scope)));
        drop(scope);
        let mut failure = None;
        while let Some(result) = self
            .local(|local| local.receive(&results, None))
            .unwrap_or_else(|| results.recv().ok())
        {
            if let Err(err) = result {
                failure.get_or_insert(err);
            }
        }
        std::mem::forget(abort);
        match (output, failure) {
            (Err(err), _) | (_, Some(err)) => resume_unwind(err),
            (Ok(value), None) => value,
        }
    }
}

pub(super) struct Scope<'env> {
    pool: &'env Pool,
    done: Sender<thread::Result<()>>,
    invariant: PhantomData<&'env mut &'env ()>,
}

impl<'env> Scope<'env> {
    pub(super) fn spawn(&self, task: impl FnOnce() + Send + 'env) {
        let task: Task<'env> = Box::new(task);
        // SAFETY: the scope cannot return or unwind until every sender is dropped.
        // Job::run consumes the task before releasing its sender. On drop the task
        // field is destroyed first. The invariant lifetime prevents shorter borrows.
        #[expect(unsafe_code)]
        let task = unsafe { std::mem::transmute::<Task<'env>, Task<'static>>(task) };
        let job = Job {
            task,
            done: Some(self.done.clone()),
        };
        self.pool.submit(job);
    }
}
