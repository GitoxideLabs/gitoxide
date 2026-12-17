use std::{
    cell::RefCell,
    marker::PhantomData,
    panic::{AssertUnwindSafe, catch_unwind, resume_unwind},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use crossbeam_deque::{Injector, Steal, Stealer, Worker};
use parking_lot::Condvar;

type Task<'a> = Box<dyn FnOnce() + Send + 'a>;

struct Job {
    task: Task<'static>,
    done: Option<mpsc::Sender<thread::Result<()>>>,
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
    roots: Injector<Job>,
    peers: Vec<Stealer<Job>>,
    idle_timeout: Option<Duration>,
    workers: crate::Mutable<Workers>,
    ready: Condvar,
}

struct Workers {
    shutdown: bool,
    // Each queue has exactly one owner. Leave it here until spawning succeeds
    // so even a failed restart preserves the original peer stealers.
    queues: Vec<Option<Worker<Job>>>,
    vacant: Vec<usize>,
}

impl Local {
    // Give newly submitted work a turn before stealing nested jobs from peers.
    fn find(&self) -> Option<Job> {
        loop {
            match self.shared.roots.steal() {
                Steal::Success(job) => return Some(job),
                Steal::Retry => continue,
                Steal::Empty => {}
            }
            if let Some(job) = self.queue.pop() {
                return Some(job);
            }
            let mut retry = false;
            for peer in &self.shared.peers {
                match peer.steal() {
                    Steal::Success(job) => return Some(job),
                    Steal::Retry => retry = true,
                    Steal::Empty => {}
                }
            }
            if !retry {
                return None;
            }
        }
    }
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
        let find = || LOCAL.with_borrow(|slot| slot.as_ref().expect("worker installed").find());
        loop {
            let job = find().or_else(|| {
                let mut workers = self.workers.lock();
                let deadline = self
                    .idle_timeout
                    .and_then(|timeout| Instant::now().checked_add(timeout));
                loop {
                    // Check for work under the publication lock, including after a
                    // timeout. A racing submission either wins here or restarts us.
                    if let Some(job) = find() {
                        return Some(job);
                    }
                    if workers.shutdown {
                        return None;
                    }
                    if deadline.is_some_and(|at| Instant::now() >= at) {
                        workers.queues[id] = Some(LOCAL.take().expect("worker installed").queue);
                        workers.vacant.push(id);
                        return None;
                    }
                    if let Some(at) = deadline {
                        self.ready.wait_until(&mut workers, at);
                    } else {
                        self.ready.wait(&mut workers);
                    }
                }
            });
            let Some(job) = job else { return };
            job.run();
        }
    }
}

pub(super) struct Pool(Arc<Shared>);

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
        Ok(Self(Arc::new(Shared {
            roots: Injector::new(),
            peers: queues.iter().map(Worker::stealer).collect(),
            idle_timeout,
            workers: crate::Mutable::new(Workers {
                shutdown: false,
                vacant: (0..size).collect(),
                queues: queues.into_iter().map(Some).collect(),
            }),
            ready: Condvar::new(),
        })))
    }

    pub(super) fn start(&self) -> std::io::Result<()> {
        self.0.start(&mut self.0.workers.lock())
    }

    pub(super) fn size(&self) -> usize {
        self.0.peers.len()
    }

    fn local<T>(&self, f: impl FnOnce(&Worker<Job>) -> T) -> Option<T> {
        LOCAL.with_borrow(|slot| {
            slot.as_ref()
                .filter(|local| Arc::ptr_eq(&local.shared, &self.0))
                .map(|local| f(&local.queue))
        })
    }

    pub(super) fn is_current(&self) -> bool {
        self.local(|_| ()).is_some()
    }

    pub(super) fn yield_local(&self) -> bool {
        if let Some(job) = self.local(Worker::pop).flatten() {
            job.run();
            true
        } else {
            false
        }
    }

    pub(super) fn spawn(&self, job: impl FnOnce() + Send + 'static) {
        self.submit(Job {
            task: Box::new(job),
            done: None,
        });
    }

    fn submit(&self, job: Job) {
        let mut workers = self.0.workers.lock();
        if let Err(_err) = self.0.start(&mut workers) {
            drop(workers);
            gix_trace::warn!(error = %_err, "Could not start I/O workers");
            job.run();
            return;
        }
        if job.done.is_some() && self.is_current() {
            self.local(|queue| queue.push(job));
        } else {
            self.0.roots.push(job);
        }
        self.0.ready.notify_one();
    }

    pub(super) fn scope<'env, R>(&'env self, body: impl FnOnce(&Scope<'env>) -> R) -> R {
        let (done, results) = mpsc::channel();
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
        loop {
            let result = match results.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Disconnected) => break,
                Err(mpsc::TryRecvError::Empty) if self.yield_local() => continue,
                Err(mpsc::TryRecvError::Empty) => match results.recv() {
                    Ok(result) => result,
                    Err(_) => break,
                },
            };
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

impl Drop for Pool {
    fn drop(&mut self) {
        // The last owner can itself be a worker. Drain detached jobs without joining ourselves.
        self.0.workers.lock().shutdown = true;
        self.0.ready.notify_all();
    }
}

pub(super) struct Scope<'env> {
    pool: &'env Pool,
    done: mpsc::Sender<thread::Result<()>>,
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
