use std::{
    collections::BTreeSet,
    hint::black_box,
    sync::{
        Arc, Barrier,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use criterion::{BenchmarkId, Criterion, Throughput, criterion_group};
use gix_object::Find as _;

#[path = "../tests/tools/odb.rs"]
mod odb_fixture;

use odb_fixture::{Database, OdbFixture, Pack};

fn populated_fixture(with_multi_index: bool) -> OdbFixture {
    let mut fixture = OdbFixture::from_script().expect("the shared ODB fixture is available");
    for pack in Pack::ALL {
        fixture
            .install_pack(Database::Primary, pack)
            .expect("fixture packs can be installed");
    }
    if with_multi_index {
        fixture
            .write_multi_index(Database::Primary, &Pack::ALL)
            .expect("the fixture MIDX can be written");
    }
    fixture
}

fn open(fixture: &OdbFixture, slots: gix_odb::store::init::Slots) -> gix_odb::Handle {
    gix_odb::at_opts(
        fixture.objects_dir(Database::Primary),
        fixture.manifest.object_hash,
        Vec::new(),
        gix_odb::store::init::Options {
            slots,
            ..Default::default()
        },
    )
    .expect("the fixture ODB opens")
}

#[derive(Clone, Copy)]
enum RefreshPolicy {
    Strict,
    Fresh,
    Never,
    Expired,
}

impl RefreshPolicy {
    const STEADY: [Self; 3] = [Self::Strict, Self::Fresh, Self::Never];

    fn apply(self, handle: &mut gix_odb::Handle) {
        handle.refresh = match self {
            RefreshPolicy::Strict => gix_odb::store::RefreshMode::AfterAllIndicesLoaded,
            RefreshPolicy::Fresh => gix_odb::store::RefreshMode::AfterDuration(Duration::MAX),
            RefreshPolicy::Never => gix_odb::store::RefreshMode::Never,
            RefreshPolicy::Expired => gix_odb::store::RefreshMode::AfterDuration(Duration::ZERO),
        };
    }

    fn name(self) -> &'static str {
        match self {
            RefreshPolicy::Strict => "strict",
            RefreshPolicy::Fresh => "after-duration-fresh",
            RefreshPolicy::Never => "never",
            RefreshPolicy::Expired => "after-duration-expired",
        }
    }

    fn refreshes_per_miss(self) -> usize {
        match self {
            RefreshPolicy::Strict | RefreshPolicy::Expired => 1,
            RefreshPolicy::Fresh | RefreshPolicy::Never => 0,
        }
    }
}

fn bench_open(c: &mut Criterion) {
    let mut group = c.benchmark_group("dynamic/open");
    let fixture = populated_fixture(false);
    for (name, slots) in [
        ("growable", gix_odb::store::init::Slots::default()),
        (
            "scan",
            gix_odb::store::init::Slots::AsNeededByDiskState {
                multiplier: 1.1,
                minimum: 32,
            },
        ),
        ("limit", gix_odb::store::init::Slots::Limit(8)),
    ] {
        group.bench_function(name, |b| {
            b.iter(|| black_box(open(&fixture, slots)));
        });
    }
    group.finish();
}

fn bench_growth(c: &mut Criterion) {
    let fixture = populated_fixture(false);
    let id = fixture.manifest.pack(Pack::C).object_ids[0];
    c.bench_function("dynamic/grow/1-to-3", |b| {
        b.iter_batched(
            || open(&fixture, gix_odb::store::init::Slots::Growable { initial: 1 }),
            |handle| {
                let mut buffer = Vec::new();
                black_box(
                    handle
                        .try_find(&id, &mut buffer)
                        .expect("growth succeeds")
                        .expect("fixture object exists")
                        .data
                        .len(),
                )
            },
            criterion::BatchSize::SmallInput,
        );
    });
}

fn bench_lookup(c: &mut Criterion) {
    let mut group = c.benchmark_group("dynamic/lookup");
    for with_multi_index in [false, true] {
        let layout = if with_multi_index { "midx" } else { "indices" };
        let fixture = populated_fixture(with_multi_index);
        let id = fixture.manifest.pack(Pack::C).object_ids[0];
        let handle = open(&fixture, gix_odb::store::init::Slots::Limit(8));
        let mut buffer = Vec::new();
        handle
            .try_find(&id, &mut buffer)
            .expect("lookup succeeds")
            .expect("fixture object exists");

        group.throughput(Throughput::Elements(1));
        group.bench_function(BenchmarkId::new("warm-hit", layout), |b| {
            b.iter(|| {
                black_box(
                    handle
                        .try_find(black_box(&id), &mut buffer)
                        .expect("lookup succeeds")
                        .expect("fixture object exists")
                        .data
                        .len(),
                )
            });
        });

        group.bench_function(BenchmarkId::new("cold-hit", layout), |b| {
            b.iter_batched(
                || open(&fixture, gix_odb::store::init::Slots::Limit(8)),
                |cold| {
                    let mut buffer = Vec::new();
                    black_box(
                        cold.try_find(&id, &mut buffer)
                            .expect("lookup succeeds")
                            .expect("fixture object exists")
                            .data
                            .len(),
                    )
                },
                criterion::BatchSize::SmallInput,
            );
        });
    }
    group.finish();
}

fn bench_search_order(c: &mut Criterion) {
    let dir = gix_testtools::scripted_fixture_read_only("make_overlapping_packs.sh").expect("ten ordered packs");
    let hash = gix_testtools::object_hash();
    let blob_id = |data: &[u8]| gix_object::compute_hash(hash, gix_object::Kind::Blob, data).expect("valid blob");
    let mut group = c.benchmark_group("dynamic/search-order");
    for (layout, path) in [("local", ".git/objects"), ("alternate", "primary/objects")] {
        let objects = dir.join(path);
        // Exclude the initial directory scan and the refresh on a miss, leaving all ten indices cold.
        let open = || {
            let mut handle = gix_odb::at(&objects, hash).expect("fixture opens");
            handle
                .store_ref()
                .alternate_db_paths()
                .expect("pack discovery succeeds");
            handle.refresh = gix_odb::store::RefreshMode::Never;
            handle
        };
        let first_blob_id = blob_id(b"shared\n");
        let third_blob_id = blob_id(b"in-2\n");
        let last_blob_id = blob_id(b"in-9\n");
        for (case, id) in [
            ("first", first_blob_id),
            ("last", last_blob_id),
            ("missing", hash.null()),
            ("loose", blob_id(b"loose\n")),
        ] {
            if layout == "local" && case == "loose" {
                continue;
            }
            let lookup = |handle: &gix_odb::Handle| {
                gix_odb::Header::try_header(handle, black_box(&id)).expect("header lookup succeeds")
            };
            let warm = open();
            assert_eq!(lookup(&warm).is_some(), case != "missing", "expected lookup outcome");
            if matches!(case, "first" | "last") {
                assert_eq!(
                    warm.store_ref().metrics().open_reachable_indices,
                    if case == "first" { 1 } else { 10 },
                    "the hit must occur in the intended pack"
                );
            }
            group.bench_function(format!("{layout}/cold-{case}"), |b| {
                b.iter_batched_ref(open, |handle| lookup(handle), criterion::BatchSize::SmallInput);
            });
            if case == "last" {
                group.bench_function(format!("{layout}/warm-hit"), |b| b.iter(|| lookup(&warm)));
            }
            if case == "missing" {
                assert_eq!(
                    warm.store_ref().metrics().open_reachable_indices,
                    10,
                    "a warm miss starts with every index loaded"
                );
                group.bench_function(format!("{layout}/warm-missing"), |b| b.iter(|| lookup(&warm)));
            }
        }

        let partially_loaded = || {
            let handle = open();
            assert!(
                gix_odb::Header::try_header(&handle, &third_blob_id)
                    .expect("the third pack is readable")
                    .is_some(),
                "the setup hits the third pack and moves it first"
            );
            handle
        };
        let handle = partially_loaded();
        assert_eq!(
            handle.store_ref().metrics().open_reachable_indices,
            3,
            "the setup leaves seven indices unopened"
        );
        assert!(
            gix_odb::Header::try_header(&handle, &last_blob_id)
                .expect("the last pack is readable")
                .is_some(),
            "the retry finds the object in the last pack"
        );
        assert_eq!(
            handle.store_ref().metrics().open_reachable_indices,
            10,
            "the retry reaches the last index"
        );
        group.bench_function(format!("{layout}/partially-loaded-hit"), |b| {
            b.iter_batched_ref(
                partially_loaded,
                |handle| gix_odb::Header::try_header(handle, black_box(&last_blob_id)).expect("lookup succeeds"),
                criterion::BatchSize::SmallInput,
            );
        });

        let mut buf = Vec::new();
        let ids = [first_blob_id, last_blob_id];
        for id in &ids {
            assert!(
                handle.try_find(id, &mut buf).expect("lookup succeeds").is_some(),
                "both packs are warm before alternating lookups"
            );
        }
        group.bench_function(format!("{layout}/warm-object-pair"), |b| {
            b.iter(|| {
                for id in &ids {
                    black_box(
                        handle
                            .try_find(black_box(id), &mut buf)
                            .expect("lookup succeeds")
                            .expect("object exists")
                            .data
                            .len(),
                    );
                }
            });
        });
    }
}

fn bench_missing(c: &mut Criterion) {
    let mut group = c.benchmark_group("dynamic/missing");
    let fixture = populated_fixture(true);
    let missing = fixture.manifest.missing_id();
    for policy in RefreshPolicy::STEADY {
        let mut handle = open(&fixture, gix_odb::store::init::Slots::Limit(8));
        handle.packed_object_count().expect("all indices load");
        handle
            .try_find(&missing, &mut Vec::new())
            .expect("the initial missing lookup establishes freshness");
        policy.apply(&mut handle);
        let mut buffer = Vec::new();
        let refreshes = handle.store_ref().metrics().num_refreshes;
        assert!(
            handle
                .try_find(&missing, &mut buffer)
                .expect("policy probe succeeds")
                .is_none(),
            "the policy probe uses a missing object"
        );
        assert_eq!(
            handle.store_ref().metrics().num_refreshes - refreshes,
            policy.refreshes_per_miss(),
            "the benchmark mode must exercise its intended refresh path"
        );
        group.throughput(Throughput::Elements(1));
        group.bench_function(policy.name(), |b| {
            b.iter(|| {
                black_box(
                    handle
                        .try_find(black_box(&missing), &mut buffer)
                        .expect("missing lookup succeeds")
                        .is_none(),
                )
            });
        });
    }
    group.finish();
}

fn bench_prefix(c: &mut Criterion) {
    let mut group = c.benchmark_group("dynamic/disambiguate-prefix");
    let fixture = populated_fixture(true);
    let ids = fixture.manifest.object_ids().collect::<Vec<_>>();
    group.throughput(Throughput::Elements(ids.len() as u64));

    for policy in RefreshPolicy::STEADY {
        let mut handle = open(&fixture, gix_odb::store::init::Slots::Limit(8));
        handle.packed_object_count().expect("all indices load");
        handle
            .try_find(&fixture.manifest.missing_id(), &mut Vec::new())
            .expect("the initial missing lookup establishes freshness");
        policy.apply(&mut handle);
        let refreshes = handle.store_ref().metrics().num_refreshes;
        handle
            .disambiguate_prefix(
                gix_odb::store::prefix::disambiguate::Candidate::new(ids[0], 4)
                    .expect("four hex characters form a prefix"),
            )
            .expect("policy probe succeeds");
        assert_eq!(
            handle.store_ref().metrics().num_refreshes - refreshes,
            policy.refreshes_per_miss(),
            "the benchmark mode must exercise its intended refresh path"
        );
        group.bench_function(policy.name(), |b| {
            b.iter(|| {
                for id in &ids {
                    black_box(
                        handle
                            .disambiguate_prefix(
                                gix_odb::store::prefix::disambiguate::Candidate::new(*id, 4)
                                    .expect("four hex characters form a prefix"),
                            )
                            .expect("disambiguation succeeds"),
                    );
                }
            });
        });
    }
    group.finish();
}

fn setup_post_publication(policy: RefreshPolicy) -> (OdbFixture, gix_odb::Handle, gix_hash::ObjectId) {
    let mut fixture = OdbFixture::from_script().expect("the shared ODB fixture is available");
    fixture
        .install_pack(Database::Primary, Pack::A)
        .expect("the initial pack can be installed");
    let mut handle = open(&fixture, gix_odb::store::init::Slots::Limit(8));
    handle.packed_object_count().expect("the initial index loads");
    policy.apply(&mut handle);
    fixture
        .install_pack(Database::Primary, Pack::B)
        .expect("the new pack can be published");
    let id = fixture.manifest.pack(Pack::B).object_ids[0];
    (fixture, handle, id)
}

fn bench_post_publication(c: &mut Criterion) {
    let mut group = c.benchmark_group("dynamic/post-publication");
    group.throughput(Throughput::Elements(1));

    for policy in [RefreshPolicy::Strict, RefreshPolicy::Expired] {
        {
            let (_fixture, handle, id) = setup_post_publication(policy);
            let refreshes = handle.store_ref().metrics().num_refreshes;
            let mut buffer = Vec::new();
            assert!(
                handle
                    .try_find(&id, &mut buffer)
                    .expect("published-object probe succeeds")
                    .is_some(),
                "an allowed refresh discovers the published object"
            );
            assert_eq!(
                handle.store_ref().metrics().num_refreshes - refreshes,
                1,
                "post-publication lookup performs exactly one refresh"
            );
        }

        group.bench_function(policy.name(), |b| {
            b.iter_batched_ref(
                || setup_post_publication(policy),
                |(_fixture, handle, id)| {
                    let mut buffer = Vec::new();
                    black_box(
                        handle
                            .try_find(id, &mut buffer)
                            .expect("published-object lookup succeeds")
                            .expect("the published object is discovered")
                            .data
                            .len(),
                    )
                },
                criterion::BatchSize::SmallInput,
            );
        });
    }
    group.finish();
}

fn bench_slot_pressure(c: &mut Criterion) {
    let mut group = c.benchmark_group("dynamic/slot-pressure");
    group.throughput(Throughput::Elements(1));

    for with_multi_index in [false, true] {
        let fixture = populated_fixture(with_multi_index);
        let layout = if with_multi_index { "midx" } else { "indices" };
        let slot_counts = if with_multi_index { &[1][..] } else { &[1, 3][..] };
        for &slots in slot_counts {
            for policy in [RefreshPolicy::Strict, RefreshPolicy::Never] {
                let mut handle = open(&fixture, gix_odb::store::init::Slots::Limit(slots));
                policy.apply(&mut handle);
                let id = fixture.manifest.pack(Pack::C).object_ids[0];
                let mut buffer = Vec::new();
                let _ = black_box(handle.try_find(&id, &mut buffer).map(|object| object.is_some()));
                assert!(
                    handle.store_ref().metrics().num_refreshes >= 1,
                    "the setup query initializes the store"
                );

                group.bench_function(BenchmarkId::new(format!("{layout}/{}", policy.name()), slots), |b| {
                    b.iter(|| {
                        black_box(
                            handle
                                .try_find(black_box(&id), &mut buffer)
                                .map(|object| object.is_some()),
                        )
                    });
                });
            }
        }
    }
    group.finish();
}

fn bench_concurrent(c: &mut Criterion) {
    let fixture = populated_fixture(true);
    let ids = Arc::new(fixture.manifest.object_ids().collect::<Vec<_>>());
    let missing = fixture.manifest.missing_id();
    let base = open(&fixture, gix_odb::store::init::Slots::Limit(8));
    base.packed_object_count().expect("all indices load");
    assert!(
        base.try_find(&missing, &mut Vec::new())
            .expect("the post-initialization refresh succeeds")
            .is_none(),
        "the setup miss starts the cooldown shared by all workers"
    );
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    let worker_counts = [1, cores, cores.saturating_mul(2)].into_iter().collect::<BTreeSet<_>>();

    let mut group = c.benchmark_group("dynamic/concurrent");
    for workers in worker_counts {
        for workload in [
            Workload::Hit,
            Workload::Missing(RefreshPolicy::Strict),
            Workload::Missing(RefreshPolicy::Fresh),
            Workload::Missing(RefreshPolicy::Never),
        ] {
            let refreshes = base.store_ref().metrics().num_refreshes;
            run_workers(base.clone(), Arc::clone(&ids), missing, workers, 1, workload);
            let expected = match workload {
                Workload::Hit => 0,
                Workload::Missing(policy) => policy.refreshes_per_miss(),
            };
            assert_eq!(
                base.store_ref().metrics().num_refreshes - refreshes,
                expected,
                "the concurrent benchmark mode must exercise its intended refresh path"
            );
            group.throughput(Throughput::Elements(1));
            group.bench_with_input(BenchmarkId::new(workload.name(), workers), &workers, |b, &workers| {
                b.iter_custom(|iterations| {
                    run_workers(base.clone(), Arc::clone(&ids), missing, workers, iterations, workload)
                });
            });
        }
    }
    group.finish();
}

#[derive(Clone, Copy)]
enum Workload {
    Hit,
    Missing(RefreshPolicy),
}

impl Workload {
    fn name(self) -> &'static str {
        match self {
            Workload::Hit => "hit",
            // Keep the existing concurrent benchmark name for comparisons with prior runs.
            Workload::Missing(RefreshPolicy::Fresh) => "throttled",
            Workload::Missing(policy) => policy.name(),
        }
    }
}

fn run_workers(
    base: gix_odb::Handle,
    ids: Arc<Vec<gix_hash::ObjectId>>,
    missing: gix_hash::ObjectId,
    workers: usize,
    iterations: u64,
    workload: Workload,
) -> Duration {
    std::thread::scope(|scope| {
        let ready = Arc::new(Barrier::new(workers + 1));
        let start = Arc::new(AtomicBool::new(false));
        let mut handles = Vec::with_capacity(workers);
        for worker in 0..workers {
            let mut handle = base.clone();
            if let Workload::Missing(policy) = workload {
                policy.apply(&mut handle);
            }
            let ready = Arc::clone(&ready);
            let start = Arc::clone(&start);
            let ids = Arc::clone(&ids);
            let worker_iterations =
                iterations / workers as u64 + u64::from((worker as u64) < iterations % workers as u64);
            handles.push(scope.spawn(move || {
                let mut buffer = Vec::new();
                ready.wait();
                while !start.load(Ordering::Acquire) {
                    std::hint::spin_loop();
                }
                for iteration in 0..worker_iterations {
                    match workload {
                        Workload::Hit => {
                            let id = ids[(iteration as usize + worker) % ids.len()];
                            black_box(
                                handle
                                    .try_find(&id, &mut buffer)
                                    .expect("lookup succeeds")
                                    .expect("fixture object exists")
                                    .data
                                    .len(),
                            );
                        }
                        Workload::Missing(_) => {
                            black_box(
                                handle
                                    .try_find(&missing, &mut buffer)
                                    .expect("missing lookup succeeds")
                                    .is_none(),
                            );
                        }
                    }
                }
            }));
        }
        ready.wait();
        let before = Instant::now();
        start.store(true, Ordering::Release);
        for handle in handles {
            handle.join().expect("benchmark worker does not panic");
        }
        before.elapsed()
    })
}

criterion_group!(
    benches,
    bench_open,
    bench_growth,
    bench_lookup,
    bench_search_order,
    bench_missing,
    bench_prefix,
    bench_post_publication,
    bench_slot_pressure,
    bench_concurrent
);

fn main() {
    benches();
    Criterion::default().configure_from_args().final_summary();
}
