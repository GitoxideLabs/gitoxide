#[cfg(feature = "parallel")]
mod scheduler;

/// A fixed worker budget shared by all clones. Workers start on first submission,
/// and nested jobs use the same crossbeam-deque work-stealing queues.
/// Workers waiting for nested jobs can also execute jobs stolen from peers.
/// Avoid holding locks needed by other jobs across calls into the pool.
/// If worker startup fails, jobs run on the calling thread. Use [`Self::start()`] to
/// check for startup errors before submitting work that requires concurrency.
/// Without the `parallel` feature all work runs on the calling thread.
#[derive(Clone, Debug)]
pub struct ThreadPool(#[cfg(feature = "parallel")] std::sync::Arc<scheduler::Pool>);

/// A reservation for a burst of filesystem metadata calls. Dropping it
/// lets another worker of the same pool use its slot.
#[must_use = "hold the permit until the metadata calls are done"]
pub struct MetadataPermit<'a> {
    #[cfg(feature = "parallel")]
    release: Option<&'a crossbeam_channel::Receiver<()>>,
    #[cfg(not(feature = "parallel"))]
    _pool: &'a ThreadPool,
}

impl Drop for MetadataPermit<'_> {
    fn drop(&mut self) {
        #[cfg(feature = "parallel")]
        if let Some(release) = self.release {
            release.recv().expect("the permit owns one slot");
        }
    }
}

impl ThreadPool {
    /// Reserve a metadata slot for this worker. On macOS at most four workers
    /// across all clones can issue bursts of `lstat` calls concurrently. Elsewhere
    /// metadata uses the full worker budget.
    ///
    /// Release the permit before submitting or waiting for other work.
    pub fn acquire_metadata(&self) -> MetadataPermit<'_> {
        MetadataPermit {
            #[cfg(feature = "parallel")]
            release: self.0.metadata.as_ref().map(|(acquire, release)| {
                acquire.send(()).expect("the pool owns the receiver");
                release
            }),
            #[cfg(not(feature = "parallel"))]
            _pool: self,
        }
    }

    /// Prepare a pool for `threads` workers, or one per logical core if zero.
    ///
    /// With `idle_timeout`, each worker exits after waiting that long without work.
    /// Submitting a job through any clone restores the configured capacity, even
    /// when the submission comes from a busy worker. Use `None` to retain workers
    /// until the last pool handle is dropped.
    pub fn new(threads: usize, idle_timeout: Option<std::time::Duration>) -> std::io::Result<Self> {
        #[cfg(feature = "parallel")]
        {
            Ok(Self(
                scheduler::Pool::new(crate::num_threads(Some(threads)), idle_timeout)?.into(),
            ))
        }
        #[cfg(not(feature = "parallel"))]
        {
            let _ = (threads, idle_timeout);
            Ok(Self())
        }
    }

    /// Start all workers now, including any that have retired, and report startup errors.
    pub fn start(&self) -> std::io::Result<()> {
        #[cfg(feature = "parallel")]
        return self.0.start();
        #[cfg(not(feature = "parallel"))]
        Ok(())
    }

    /// Configured worker budget for all operations combined, including retired workers.
    pub fn size(&self) -> usize {
        #[cfg(feature = "parallel")]
        return self.0.size();
        #[cfg(not(feature = "parallel"))]
        1
    }

    /// True when called from a worker of this pool.
    pub fn is_current(&self) -> bool {
        #[cfg(feature = "parallel")]
        return self.0.is_current();
        #[cfg(not(feature = "parallel"))]
        false
    }

    /// Schedule an owned job. The job must handle its own panics.
    #[cfg(feature = "parallel")]
    pub fn spawn(&self, job: impl FnOnce() + Send + 'static) {
        self.0.spawn(gix_trace::in_thread(job));
    }

    /// Run both jobs on the pool, waiting for both even if one panics.
    #[cfg(feature = "parallel")]
    pub fn join<A: Send, B: Send>(&self, left: impl FnOnce() -> A + Send, right: impl FnOnce() -> B + Send) -> (A, B) {
        let (left, right) = (gix_trace::in_thread(left), gix_trace::in_thread(right));
        let (mut a, mut b) = (None, None);
        self.0.scope(|scope| {
            scope.spawn(|| b = Some(right()));
            if self.is_current() {
                a = Some(left());
            } else {
                scope.spawn(|| a = Some(left()));
            }
        });
        (a.expect("left job completed"), b.expect("right job completed"))
    }

    /// Run both jobs inline.
    #[cfg(not(feature = "parallel"))]
    pub fn join<A, B>(&self, left: impl FnOnce() -> A, right: impl FnOnce() -> B) -> (A, B) {
        (left(), right())
    }

    /// Process `items` using at most `limit` concurrent jobs (at least one).
    /// Nested work can still use every worker.
    #[cfg(feature = "parallel")]
    pub fn for_each<T: Send>(&self, items: &mut [T], limit: usize, visit: impl Fn(&mut T) + Sync) {
        if !items.is_empty() {
            self.distribute(items.iter_mut(), limit, |_, jobs| jobs.for_each(&visit));
        }
    }

    #[cfg(feature = "parallel")]
    fn distribute<T: Send>(
        &self,
        items: impl Iterator<Item = T> + Send,
        limit: usize,
        run: impl FnOnce(usize, &mut dyn Iterator<Item = T>) + Send + Clone,
    ) {
        let workers = limit
            .max(1)
            .min(self.size())
            .min(items.size_hint().1.unwrap_or(usize::MAX));
        let items = crate::Mutable::new(items.fuse());
        self.0.scope(|scope| {
            for id in 0..workers {
                let (run, items) = (run.clone(), &items);
                let work = gix_trace::in_thread(move || {
                    // Release the lock before running a job, including nested work.
                    let mut jobs = std::iter::from_fn(|| items.lock().next()).peekable();
                    if jobs.peek().is_some() {
                        run(id, &mut jobs);
                    }
                });
                scope.spawn(work);
            }
        });
    }

    /// Process `items` sequentially.
    #[cfg(not(feature = "parallel"))]
    pub fn for_each<T>(&self, items: &mut [T], _limit: usize, visit: impl Fn(&mut T)) {
        items.iter_mut().for_each(visit);
    }
}

impl ThreadPool {
    /// Run a producer on this pool and consume its output on the caller, which
    /// can borrow non-`Send` data. Inside this pool or without a pool the producer
    /// finishes first, so a worker never blocks waiting for a stolen producer.
    #[cfg(feature = "parallel")]
    pub fn pipeline<T: Send, A: Send, B>(
        pool: Option<&Self>,
        produce: impl FnOnce(std::sync::mpsc::Sender<T>) -> A + Send,
        consume: impl FnOnce(&mut dyn Iterator<Item = T>) -> B,
    ) -> (A, B) {
        let (tx, rx) = std::sync::mpsc::channel();
        if let Some(pool) = pool.filter(|pool| !pool.is_current()) {
            let mut result = None;
            let slot = &mut result;
            let run = gix_trace::in_thread(move || *slot = Some(produce(tx)));
            let consumed = pool.0.scope(|scope| {
                scope.spawn(run);
                consume(&mut rx.into_iter())
            });
            return (result.expect("scope joined the producer"), consumed);
        }
        (produce(tx), consume(&mut rx.into_iter()))
    }

    /// Run the producer before draining the channel on this thread.
    #[cfg(not(feature = "parallel"))]
    pub fn pipeline<T, A, B>(
        _pool: Option<&Self>,
        produce: impl FnOnce(std::sync::mpsc::Sender<T>) -> A,
        consume: impl FnOnce(&mut dyn Iterator<Item = T>) -> B,
    ) -> (A, B) {
        let (tx, rx) = std::sync::mpsc::channel();
        (produce(tx), consume(&mut rx.into_iter()))
    }

    /// Like [`crate::in_parallel()`], claiming one item at a time from a shared iterator.
    /// With no pool, consume each item immediately on the caller.
    #[cfg(feature = "parallel")]
    pub fn in_parallel<I: Send, S, O: Send, R: crate::Reduce<Input = O>>(
        pool: Option<&Self>,
        input: impl Iterator<Item = I> + Send,
        workers: usize,
        new_state: impl FnOnce(usize) -> S + Send + Clone,
        consume: impl FnMut(I, &mut S) -> O + Send + Clone,
        reducer: R,
    ) -> Result<R::Output, R::Error> {
        if let Some(pool) = pool.filter(|pool| workers > 1 || !pool.is_current()) {
            let mut reducer = reducer;
            let (_, result) = Self::pipeline(
                Some(pool),
                move |tx| {
                    pool.distribute(input, workers, move |id, jobs| {
                        let mut state = new_state(id);
                        let mut consume = consume;
                        for item in jobs {
                            if tx.send(consume(item, &mut state)).is_err() {
                                break;
                            }
                        }
                    });
                },
                |items| {
                    for item in items {
                        reducer.feed(item)?;
                    }
                    reducer.finalize()
                },
            );
            return result;
        }
        crate::serial::in_parallel(input, None, new_state, consume, reducer)
    }

    /// Run the computation sequentially.
    #[cfg(not(feature = "parallel"))]
    pub fn in_parallel<I, S, O, R: crate::Reduce<Input = O>>(
        _pool: Option<&Self>,
        input: impl Iterator<Item = I>,
        _workers: usize,
        new_state: impl FnOnce(usize) -> S,
        consume: impl FnMut(I, &mut S) -> O,
        reducer: R,
    ) -> Result<R::Output, R::Error> {
        crate::serial::in_parallel(input, None, new_state, consume, reducer)
    }
}
