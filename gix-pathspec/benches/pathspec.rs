use std::hint::black_box;

use bstr::{BString, ByteSlice};
use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use gix_pathspec::Search;

const FILES_PER_GROUP: usize = 1024;

fn paths() -> Vec<BString> {
    let mut paths = vec!["Cargo.toml".into(), "README.md".into(), "crates/cli/src/main.rs".into()];
    for id in 0..FILES_PER_GROUP {
        paths.extend([
            BString::from(format!("crates/core/src/module{id}/mod.rs")),
            format!("crates/core/src/generated/schema{id}.rs").into(),
            format!("crates/cli/tests/ui/case{id}.rs").into(),
            format!("docs/guide/section{id}.md").into(),
            format!("vendor/library{id}/include/api.h").into(),
        ]);
    }
    paths.sort_unstable();
    paths
}

fn count_selected(search: &mut Search, paths: &[BString]) -> usize {
    paths
        .iter()
        .filter(|path| {
            search
                .pattern_matching_relative_path(path.as_bstr(), Some(false), &mut |_, _, _, _| {
                    unreachable!("the benchmark patterns have no attribute requirements")
                })
                .expect("attribute-free matching cannot fail")
                .is_some_and(|matched| !matched.is_excluded())
        })
        .count()
}

fn pathspec(c: &mut Criterion) {
    let root = std::env::current_dir().expect("the benchmark starts in an accessible directory");
    let paths = paths();
    let cases: [(&str, &[&str], usize); 8] = [
        ("whole-tree", &[], paths.len()),
        ("single-file", &["crates/cli/src/main.rs"], 1),
        ("directory", &["crates/core/"], 2 * FILES_PER_GROUP),
        (
            "several-paths",
            &["Cargo.toml", "README.md", "crates/cli/tests/"],
            2 + FILES_PER_GROUP,
        ),
        ("extension-glob", &["*.rs"], 1 + 3 * FILES_PER_GROUP),
        ("recursive-glob", &[":(glob)crates/**/mod.rs"], FILES_PER_GROUP),
        (
            "include-exclude",
            &["crates/core/", ":(exclude)crates/core/src/generated/"],
            FILES_PER_GROUP,
        ),
        ("exclude-only", &[":(exclude)vendor/"], paths.len() - FILES_PER_GROUP),
    ];
    let mut group = c.benchmark_group("pathspec");
    group.throughput(Throughput::Elements(paths.len() as u64));
    for (name, patterns, expected) in cases {
        let patterns = patterns
            .iter()
            .map(|pattern| gix_pathspec::parse(pattern.as_bytes(), Default::default()).expect("valid pathspec"));
        let mut search = Search::from_specs(patterns, None, &root).expect("valid search");
        assert_eq!(count_selected(&mut search, &paths), expected, "selection for {name}");
        group.bench_function(name, |b| {
            b.iter(|| black_box(count_selected(&mut search, black_box(&paths))));
        });
    }
    group.finish();
}

criterion_group!(benches, pathspec);
criterion_main!(benches);
