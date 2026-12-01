//! Run with `cargo bench -p gix-ref --bench iteration`.
//!
//! The mixed scan visits 10,000 loose refs, half symbolic, followed by one packed ref with a
//! 4 KiB name. Separate measurements time iterator construction and draining the prepared
//! iterator. With lazy loose iteration, draining includes the loose scan. The cache-hit benchmark
//! checks an unchanged, in-memory packed file of about 6 MB.

use std::{hint::black_box, mem};

use criterion::{BatchSize, Criterion, Throughput, criterion_group, criterion_main};
use gix_ref::{Target, file::iter::LooseThenPacked};

fn iteration(c: &mut Criterion) {
    let root = gix_testtools::scripted_fixture_read_only("make_reference_iteration_benchmark.sh")
        .expect("the benchmark fixture can be generated");
    let mut store = gix_ref::file::Store::at(root, gix_hash::Kind::Sha1);
    store.set_packed_buffer_mmap_threshold(u64::MAX);
    store
        .cached_packed_buffer()
        .expect("the packed snapshot opens")
        .expect("the fixture has packed refs");

    let platform = store.iter().expect("the iterator platform opens");
    let prefix = b"refs/heads/mixed/".try_into().expect("the benchmark prefix is valid");
    let new_iter = || platform.prefixed(prefix).expect("the mixed iterator opens");
    let ref_count = 10_001;
    assert_eq!(
        drain(&mut new_iter()),
        ref_count,
        "the fixture yields the full mixed scan"
    );

    let mut group = c.benchmark_group("ref-iteration");
    group.bench_function("mixed/construct", |b| {
        b.iter_batched(|| (), |()| new_iter(), BatchSize::PerIteration);
    });
    group.throughput(Throughput::Elements(ref_count));
    group.bench_function("mixed/scan", |b| b.iter(|| drain(&mut new_iter())));
    group.bench_function("mixed/drain", |b| {
        b.iter_batched_ref(new_iter, drain, BatchSize::PerIteration);
    });
    group.throughput(Throughput::Elements(1));
    group.bench_function("packed/cache-hit", |b| {
        b.iter(|| {
            store
                .cached_packed_buffer()
                .expect("the packed snapshot stays readable")
        });
    });
    group.finish();
}

fn drain(iter: &mut LooseThenPacked<'_, '_>) -> u64 {
    let mut name_buf = Vec::new();
    let mut target_buf = Vec::new();
    let mut count = 0;
    while let Some(reference) = iter.next_with_buffers(&mut name_buf, || mem::take(&mut target_buf)) {
        let reference = reference.expect("the fixture contains valid refs");
        black_box(&reference);
        name_buf = reference.name.into_inner().into();
        if let Target::Symbolic(target) = reference.target {
            target_buf = target.into_inner().into();
        }
        count += 1;
    }
    count
}

criterion_group!(benches, iteration);
criterion_main!(benches);
