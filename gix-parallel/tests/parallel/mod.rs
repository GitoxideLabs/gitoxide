//! Tests that are working similarly in parallel and serial mode
use gix_parallel as parallel;

mod in_order_iter;
mod in_parallel_with_slice;

#[derive(Default)]
struct Adder {
    count: usize,
}

impl parallel::Reduce for Adder {
    type Input = usize;
    type FeedProduce = usize;
    type Output = usize;
    type Error = ();

    fn feed(&mut self, item: Self::Input) -> Result<Self::FeedProduce, Self::Error> {
        self.count += item;
        Ok(item)
    }

    fn finalize(self) -> Result<Self::Output, Self::Error> {
        Ok(self.count)
    }
}

#[test]
fn in_parallel() {
    let res = parallel::in_parallel(
        std::iter::from_fn(|| Some(1)).take(100),
        None,
        |_n| (),
        |input, _state| input,
        Adder::default(),
    )
    .expect("successful computation");
    assert_eq!(res, 100);
}

#[test]
fn stepped_reduce_next() {
    let mut iter = parallel::Stepwise::new(
        std::iter::from_fn(|| Some(1)).take(100),
        None,
        |_n| (),
        |input, _state| input,
        Adder::default(),
    );

    let mut aggregate = 0;
    for value in iter.by_ref() {
        aggregate += value.expect("success");
    }
    assert_eq!(aggregate, 100);
}

#[test]
fn stepped_reduce_ref_input_and_consume() {
    let seq = std::sync::Arc::new(vec![0usize, 1, 2]);
    struct ArcIter(std::sync::Arc<Vec<usize>>, usize);
    impl Iterator for ArcIter {
        type Item = usize;

        fn next(&mut self) -> Option<Self::Item> {
            let n = self.0.get(self.1).copied();
            self.1 += 1;
            n
        }
    }

    let mut iter = parallel::Stepwise::new(
        ArcIter(seq.clone(), 0).enumerate(),
        None,
        {
            let seq = std::sync::Arc::clone(&seq);
            move |_n| seq.len()
        },
        {
            let seq = std::sync::Arc::clone(&seq);
            move |(idx, ref_val): (usize, usize), _state| seq[idx] * ref_val
        },
        Adder::default(),
    );

    let mut aggregate = 0;
    for value in iter.by_ref() {
        aggregate += value.expect("success");
    }
    assert_eq!(aggregate, 5);
}

#[test]
fn stepped_reduce_finalize() {
    let iter = parallel::Stepwise::new(
        std::iter::from_fn(|| Some(1)).take(100),
        None,
        |_n| (),
        |input, _state| input,
        Adder::default(),
    );

    assert_eq!(iter.finalize().expect("success"), 100);
}

#[test]
fn pooled_jobs_claim_input_lazily() -> gix_testtools::TestResult {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let pool = parallel::ThreadPool::new(2, None)?;
    let claimed = AtomicUsize::new(0);
    let first = AtomicUsize::new(usize::MAX);
    let sum = parallel::ThreadPool::in_parallel(
        Some(&pool),
        (0..100).inspect(|_| {
            claimed.fetch_add(1, Ordering::Relaxed);
        }),
        2,
        |_| std::rc::Rc::new(1),
        |n, state| {
            first.fetch_min(claimed.load(Ordering::Relaxed), Ordering::Relaxed);
            n + **state
        },
        Adder::default(),
    )
    .expect("the adder accepts every item");
    assert_eq!(sum, 5050, "the workers share one iterator and visit each item once");
    assert!(
        first.load(Ordering::Relaxed) <= pool.size(),
        "each worker can claim one job before processing starts"
    );
    Ok(())
}

#[test]
fn nested_install_uses_one_worker() -> std::io::Result<()> {
    let pool = parallel::ThreadPool::new(1, None)?;
    let value = pool.install(|| {
        assert_eq!(pool.is_current(), cfg!(feature = "parallel"));
        pool.install(|| 42)
    });
    assert_eq!(value, 42);
    Ok(())
}

#[cfg(not(feature = "parallel"))]
#[test]
fn serial_install_accepts_non_send_data() -> std::io::Result<()> {
    let value = std::rc::Rc::new(42);
    let pool = parallel::ThreadPool::new(1, None)?;
    assert_eq!(*pool.install(move || value), 42);
    Ok(())
}
