use std::hint::black_box;

use bstr::{BStr, BString, ByteSlice};
use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use gix_index::{State, entry::Mode, hash::Kind};

fn push(state: &mut State, path: &BStr) {
    state.dangerously_push_entry(
        Default::default(),
        Kind::Sha1.null(),
        gix_index::entry::Flags::empty(),
        Mode::FILE,
        path,
    );
}

fn state(c: &mut Criterion) {
    const COUNT: usize = 10_000;
    for layout in ["flat", "nested"] {
        let mut group = c.benchmark_group(format!("state/{layout}"));
        let paths: Vec<BString> = (0..COUNT)
            .map(|i| match layout {
                "flat" => format!("file-{i:05}").into(),
                _ => format!(
                    "crates/component_{:03}/src/module_{:03}/file_{:04}.rs",
                    i / 1000,
                    i / 100 % 10,
                    i % 100
                )
                .into(),
            })
            .collect();
        let mut state = State::new(Kind::Sha1);
        for path in &paths {
            push(&mut state, path.as_bstr());
        }
        state.sort_entries();
        let mut data = Vec::new();
        state
            .write_to(&mut data, Default::default())
            .expect("write benchmark index");
        data.extend_from_slice(Kind::Sha1.null().as_bytes());
        let decode = || {
            State::from_bytes(&data, state.timestamp(), Kind::Sha1, Default::default())
                .expect("read benchmark index")
                .0
        };
        group.bench_function("decode-v2", |b| b.iter(decode));
        let index = decode();
        eprintln!(
            "{layout} entry bytes {}, path bytes {}",
            std::mem::size_of_val(index.entries()),
            index.path_backing().len()
        );
        group.bench_function("scan", |b| {
            b.iter(|| {
                for entry in index.entries() {
                    black_box(entry.path(&index));
                }
            });
        });
        group.bench_function("lookup-1000", |b| {
            b.iter(|| {
                for i in 0..1000 {
                    black_box(index.entry_by_path(paths[i * 7919 % COUNT].as_bstr()));
                }
            });
        });
        let prefix = if layout == "flat" {
            "file-040"
        } else {
            "crates/component_004/src/module_000/"
        };
        assert_eq!(
            index.prefixed_entries(prefix.into()).expect("matching prefix").len(),
            100
        );
        group.bench_function("prefix", |b| {
            b.iter(|| index.prefixed_entries(black_box(prefix.into())));
        });
        group.bench_function("write", |b| {
            let mut buf = Vec::with_capacity(data.len());
            b.iter(|| {
                buf.clear();
                index.write_to(&mut buf, Default::default()).expect("write index");
                black_box(&buf);
            });
        });
        let additions: Vec<BString> = paths
            .iter()
            .step_by(100)
            .rev()
            .map(|p| format!("{p}.new").into())
            .collect();
        group.bench_function("add-100-sort", |b| {
            b.iter_batched_ref(
                || index.clone(),
                |index| {
                    for path in &additions {
                        push(index, path.as_bstr());
                    }
                    index.sort_entries();
                },
                BatchSize::LargeInput,
            );
        });
    }
}

criterion_group!(benches, state);
criterion_main!(benches);
