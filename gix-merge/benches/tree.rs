use std::{collections::BTreeMap, hint::black_box, path::Path};

use criterion::{BatchSize, Criterion, Throughput, criterion_group, criterion_main};
use gix_diff::Rewrites;
use gix_hash::ObjectId;
use gix_merge::tree::{Options, Outcome};
use gix_object::{
    Kind, Tree, Write,
    tree::{EntryKind, EntryMode},
};
use gix_worktree::stack::state::attributes;

const CASE_COUNT: u64 = 34;

type ObjectDb = gix_odb::memory::Proxy<gix_object::find::Never>;
type Entries = BTreeMap<&'static str, (EntryMode, ObjectId)>;

/// A small, shallow tree containing independent examples of the main structural merge cases.
///
/// The numbered paths cover additions, deletions, modifications, modes, types, rename combinations,
/// directory renames, and file/directory replacements. Exact rename detection avoids spending the
/// benchmark on similarity scoring, and only the modify/modify case needs a genuine text merge.
struct Scenario {
    objects: ObjectDb,
    base: ObjectId,
    ours: ObjectId,
    theirs: ObjectId,
}

fn tree_merge(c: &mut Criterion) {
    let scenario = scenario();
    let mut diff_state = gix_diff::tree::State::default();
    let mut diff_resource_cache = new_diff_resource_cache();
    let mut blob_merge = new_blob_merge_platform();
    let options = options();

    let outcome = merge(
        &scenario,
        scenario.ours,
        scenario.theirs,
        &mut diff_state,
        &mut diff_resource_cache,
        &mut blob_merge,
        options.clone(),
    );
    assert!(
        outcome.conflicts.len() >= 12,
        "the mixed scenario should keep exercising many conflict resolutions"
    );

    let mut group = c.benchmark_group("tree-merge/mixed-structural-cases");
    group.throughput(Throughput::Elements(CASE_COUNT));
    for (name, ours, theirs) in [
        ("ours-theirs", scenario.ours, scenario.theirs),
        ("theirs-ours", scenario.theirs, scenario.ours),
    ] {
        group.bench_function(name, |b| {
            b.iter_batched(
                || options.clone(),
                |options| {
                    black_box(merge(
                        &scenario,
                        ours,
                        theirs,
                        &mut diff_state,
                        &mut diff_resource_cache,
                        &mut blob_merge,
                        options,
                    ))
                },
                BatchSize::SmallInput,
            );
        });
    }
    group.finish();
}

fn merge<'objects>(
    scenario: &'objects Scenario,
    ours: ObjectId,
    theirs: ObjectId,
    diff_state: &mut gix_diff::tree::State,
    diff_resource_cache: &mut gix_diff::blob::Platform,
    blob_merge: &mut gix_merge::blob::Platform,
    options: Options,
) -> Outcome<'objects> {
    gix_merge::tree(
        &scenario.base,
        &ours,
        &theirs,
        gix_merge::blob::builtin_driver::text::Labels {
            ancestor: Some("BASE".into()),
            current: Some("OURS".into()),
            other: Some("THEIRS".into()),
        },
        &scenario.objects,
        |buf| scenario.objects.write_buf(Kind::Blob, buf),
        diff_state,
        diff_resource_cache,
        blob_merge,
        gix_merge::tree::Context::default(),
        options,
    )
    .expect("in-memory tree merge succeeds")
}

fn scenario() -> Scenario {
    let objects = ObjectDb::new(gix_object::find::Never, gix_hash::Kind::Sha1);
    let mut base = Entries::new();

    let modify_ours = insert_base(&objects, &mut base, "01-modify-ours", EntryKind::Blob);
    let modify_theirs = insert_base(&objects, &mut base, "02-modify-theirs", EntryKind::Blob);
    let modify_same = insert_base(&objects, &mut base, "03-modify-same", EntryKind::Blob);
    let _modify_both = insert_base(&objects, &mut base, "04-modify-both", EntryKind::Blob);
    let _delete_ours = insert_base(&objects, &mut base, "05-delete-ours", EntryKind::Blob);
    let _delete_both = insert_base(&objects, &mut base, "06-delete-both", EntryKind::Blob);
    let _modify_delete = insert_base(&objects, &mut base, "07-modify-delete", EntryKind::Blob);
    let mode_ours = insert_base(&objects, &mut base, "08-mode-ours", EntryKind::Blob);
    let mode_and_modify = insert_base(&objects, &mut base, "09-mode-and-modify", EntryKind::Blob);
    let _symlink_delete = insert_base(&objects, &mut base, "10-symlink-delete", EntryKind::Link);

    for path in [
        "16-rename-clean/source",
        "17-rename-same/source",
        "18-rename-modify/source",
        "19-rename-delete/source",
        "20-rename-different/source",
        "21-rename-add/source",
        "22-rename-destination/source",
        "22-rename-destination/target",
        "23-rename-destination-delete/source",
        "23-rename-destination-delete/target",
        "24-two-to-one/one",
        "24-two-to-one/two",
        "25-directory-rename/old/existing",
        "26-directory-rename-modify/old/file",
        "27-directory-rename-different/old/file",
        "28-file-to-directory/node",
        "29-directory-to-file/node/child",
        "30-both-file-to-directory/node",
        "31-delete-vs-file-to-directory/node",
        "32-rename-vs-file-to-directory/node",
    ] {
        insert_base(&objects, &mut base, path, EntryKind::Blob);
    }

    let mut ours = base.clone();
    let mut theirs = base.clone();

    set_blob(&objects, &mut ours, "01-modify-ours", b"ours\n", EntryKind::Blob);
    set_blob(&objects, &mut theirs, "02-modify-theirs", b"theirs\n", EntryKind::Blob);
    let same = blob(&objects, b"same\n");
    ours.insert("03-modify-same", (EntryKind::Blob.into(), same));
    theirs.insert("03-modify-same", (EntryKind::Blob.into(), same));
    set_blob(&objects, &mut ours, "04-modify-both", b"ours\n", EntryKind::Blob);
    set_blob(&objects, &mut theirs, "04-modify-both", b"theirs\n", EntryKind::Blob);
    ours.remove("05-delete-ours");
    ours.remove("06-delete-both");
    theirs.remove("06-delete-both");
    set_blob(&objects, &mut ours, "07-modify-delete", b"modified\n", EntryKind::Blob);
    theirs.remove("07-modify-delete");
    ours.insert("08-mode-ours", (EntryKind::BlobExecutable.into(), mode_ours));
    ours.insert(
        "09-mode-and-modify",
        (EntryKind::BlobExecutable.into(), mode_and_modify),
    );
    set_blob(
        &objects,
        &mut theirs,
        "09-mode-and-modify",
        b"modified\n",
        EntryKind::Blob,
    );
    set_blob(
        &objects,
        &mut ours,
        "10-symlink-delete",
        b"new-target\n",
        EntryKind::Link,
    );
    theirs.remove("10-symlink-delete");

    set_blob(&objects, &mut ours, "11-add-ours", b"added\n", EntryKind::Blob);
    let same_addition = blob(&objects, b"same addition\n");
    ours.insert("12-add-same", (EntryKind::Blob.into(), same_addition));
    theirs.insert("12-add-same", (EntryKind::Blob.into(), same_addition));
    let mode_addition = blob(&objects, b"mode addition\n");
    ours.insert("13-add-mode", (EntryKind::Blob.into(), mode_addition));
    theirs.insert("13-add-mode", (EntryKind::BlobExecutable.into(), mode_addition));
    let type_addition = blob(&objects, b"type addition\n");
    ours.insert("14-add-type", (EntryKind::Blob.into(), type_addition));
    theirs.insert("14-add-type", (EntryKind::Link.into(), type_addition));
    set_blob(&objects, &mut ours, "15-add-directory/ours", b"ours\n", EntryKind::Blob);
    set_blob(
        &objects,
        &mut theirs,
        "15-add-directory/theirs",
        b"theirs\n",
        EntryKind::Blob,
    );

    rename(&mut ours, "16-rename-clean/source", "16-rename-clean/target");
    rename(&mut ours, "17-rename-same/source", "17-rename-same/target");
    rename(&mut theirs, "17-rename-same/source", "17-rename-same/target");
    rename(&mut ours, "18-rename-modify/source", "18-rename-modify/target");
    set_blob(
        &objects,
        &mut theirs,
        "18-rename-modify/source",
        b"modified\n",
        EntryKind::Blob,
    );
    rename(&mut ours, "19-rename-delete/source", "19-rename-delete/target");
    theirs.remove("19-rename-delete/source");
    rename(&mut ours, "20-rename-different/source", "20-rename-different/ours");
    rename(&mut theirs, "20-rename-different/source", "20-rename-different/theirs");
    rename(&mut ours, "21-rename-add/source", "21-rename-add/target");
    set_blob(
        &objects,
        &mut theirs,
        "21-rename-add/target",
        b"addition\n",
        EntryKind::Blob,
    );
    replace_destination_with_source(
        &mut ours,
        "22-rename-destination/source",
        "22-rename-destination/target",
    );
    set_blob(
        &objects,
        &mut theirs,
        "22-rename-destination/target",
        b"modified target\n",
        EntryKind::Blob,
    );
    replace_destination_with_source(
        &mut ours,
        "23-rename-destination-delete/source",
        "23-rename-destination-delete/target",
    );
    theirs.remove("23-rename-destination-delete/target");
    rename(&mut ours, "24-two-to-one/one", "24-two-to-one/target");
    rename(&mut theirs, "24-two-to-one/two", "24-two-to-one/target");

    rename(
        &mut ours,
        "25-directory-rename/old/existing",
        "25-directory-rename/new/existing",
    );
    set_blob(
        &objects,
        &mut theirs,
        "25-directory-rename/old/added",
        b"added\n",
        EntryKind::Blob,
    );
    rename(
        &mut ours,
        "26-directory-rename-modify/old/file",
        "26-directory-rename-modify/new/file",
    );
    set_blob(
        &objects,
        &mut theirs,
        "26-directory-rename-modify/old/file",
        b"modified\n",
        EntryKind::Blob,
    );
    rename(
        &mut ours,
        "27-directory-rename-different/old/file",
        "27-directory-rename-different/ours/file",
    );
    rename(
        &mut theirs,
        "27-directory-rename-different/old/file",
        "27-directory-rename-different/theirs/file",
    );

    ours.remove("28-file-to-directory/node");
    set_blob(
        &objects,
        &mut ours,
        "28-file-to-directory/node/child",
        b"child\n",
        EntryKind::Blob,
    );
    set_blob(
        &objects,
        &mut theirs,
        "28-file-to-directory/node",
        b"modified\n",
        EntryKind::Blob,
    );
    ours.remove("29-directory-to-file/node/child");
    set_blob(
        &objects,
        &mut ours,
        "29-directory-to-file/node",
        b"file\n",
        EntryKind::Blob,
    );
    set_blob(
        &objects,
        &mut theirs,
        "29-directory-to-file/node/child",
        b"modified\n",
        EntryKind::Blob,
    );
    ours.remove("30-both-file-to-directory/node");
    theirs.remove("30-both-file-to-directory/node");
    set_blob(
        &objects,
        &mut ours,
        "30-both-file-to-directory/node/ours",
        b"ours\n",
        EntryKind::Blob,
    );
    set_blob(
        &objects,
        &mut theirs,
        "30-both-file-to-directory/node/theirs",
        b"theirs\n",
        EntryKind::Blob,
    );
    ours.remove("31-delete-vs-file-to-directory/node");
    theirs.remove("31-delete-vs-file-to-directory/node");
    set_blob(
        &objects,
        &mut theirs,
        "31-delete-vs-file-to-directory/node/child",
        b"child\n",
        EntryKind::Blob,
    );
    rename(
        &mut ours,
        "32-rename-vs-file-to-directory/node",
        "32-rename-vs-file-to-directory/away",
    );
    theirs.remove("32-rename-vs-file-to-directory/node");
    set_blob(
        &objects,
        &mut theirs,
        "32-rename-vs-file-to-directory/node/child",
        b"child\n",
        EntryKind::Blob,
    );
    set_blob(
        &objects,
        &mut ours,
        "33-add-file-vs-directory/node",
        b"file\n",
        EntryKind::Blob,
    );
    set_blob(
        &objects,
        &mut theirs,
        "33-add-file-vs-directory/node/child",
        b"child\n",
        EntryKind::Blob,
    );
    let executable_addition = blob(&objects, b"executable\n");
    ours.insert(
        "34-add-executable-same",
        (EntryKind::BlobExecutable.into(), executable_addition),
    );
    theirs.insert(
        "34-add-executable-same",
        (EntryKind::BlobExecutable.into(), executable_addition),
    );

    let base = write_tree(&objects, &base);
    let ours = write_tree(&objects, &ours);
    let theirs = write_tree(&objects, &theirs);
    assert_ne!(modify_ours, modify_theirs);
    assert_ne!(modify_same, modify_ours);

    Scenario {
        objects,
        base,
        ours,
        theirs,
    }
}

fn insert_base(objects: &ObjectDb, entries: &mut Entries, path: &'static str, kind: EntryKind) -> ObjectId {
    let id = blob(objects, path.as_bytes());
    entries.insert(path, (kind.into(), id));
    id
}

fn set_blob(objects: &ObjectDb, entries: &mut Entries, path: &'static str, data: &[u8], kind: EntryKind) {
    let mut unique_data = path.as_bytes().to_vec();
    unique_data.push(b'\n');
    unique_data.extend_from_slice(data);
    entries.insert(path, (kind.into(), blob(objects, &unique_data)));
}

fn blob(objects: &ObjectDb, data: &[u8]) -> ObjectId {
    objects
        .write_buf(Kind::Blob, data)
        .expect("in-memory object writes succeed")
}

fn rename(entries: &mut Entries, source: &'static str, destination: &'static str) {
    let entry = entries.remove(source).expect("rename source exists");
    entries.insert(destination, entry);
}

fn replace_destination_with_source(entries: &mut Entries, source: &'static str, destination: &'static str) {
    let source = entries.remove(source).expect("rename source exists");
    entries.insert(destination, source);
}

fn write_tree(objects: &ObjectDb, entries: &Entries) -> ObjectId {
    let mut editor = gix_object::tree::Editor::new(Tree::default(), &gix_object::find::Never, gix_hash::Kind::Sha1);
    for (path, (mode, id)) in entries {
        editor
            .upsert(path.split('/'), mode.kind(), *id)
            .expect("benchmark paths are valid");
    }
    editor
        .write(|tree| objects.write(tree))
        .expect("in-memory tree writes succeed")
}

fn options() -> Options {
    Options {
        rewrites: Some(Rewrites {
            copies: None,
            percentage: Some(1.0),
            limit: 0,
            track_empty: false,
        }),
        ..Default::default()
    }
}

fn new_diff_resource_cache() -> gix_diff::blob::Platform {
    gix_diff::blob::Platform::new(
        Default::default(),
        gix_diff::blob::Pipeline::new(
            Default::default(),
            gix_filter::Pipeline::new(Default::default(), gix_hash::Kind::Sha1, Default::default()),
            Vec::new(),
            Default::default(),
        ),
        Default::default(),
        gix_worktree::Stack::new(
            Path::new("gix-merge-benchmark-no-worktree"),
            gix_worktree::stack::State::AttributesStack(gix_worktree::stack::state::Attributes::default()),
            Default::default(),
            Vec::new(),
            Vec::new(),
        ),
    )
}

fn new_blob_merge_platform() -> gix_merge::blob::Platform {
    let attributes = gix_worktree::Stack::new(
        Path::new("gix-merge-benchmark-no-worktree"),
        gix_worktree::stack::State::AttributesStack(gix_worktree::stack::state::Attributes::new(
            Default::default(),
            None,
            attributes::Source::WorktreeThenIdMapping,
            Default::default(),
        )),
        gix_worktree::glob::pattern::Case::Sensitive,
        Vec::new(),
        Vec::new(),
    );
    gix_merge::blob::Platform::new(
        gix_merge::blob::Pipeline::new(
            Default::default(),
            gix_filter::Pipeline::new(Default::default(), gix_hash::Kind::Sha1, Default::default()),
            Default::default(),
        ),
        gix_merge::blob::pipeline::Mode::ToGit,
        attributes,
        vec![],
        Default::default(),
    )
}

mod edited_renames {
    use std::{fmt::Write as _, hint::black_box};

    use criterion::{BatchSize, BenchmarkId, Criterion, Throughput};
    use gix_merge::tree::TreatAsUnresolved;

    use super::*;

    pub(super) fn tree_merge(c: &mut Criterion) {
        let mut group = c.benchmark_group("tree-merge/edited-renames");
        for count in [128, 512] {
            let (scenario, expected_tree_id) = scenario(count);
            let mut diff_state = gix_diff::tree::State::default();
            let mut diff_resource_cache = new_diff_resource_cache();
            let mut blob_merge = new_blob_merge_platform();
            let options = Options {
                rewrites: Some(Rewrites::default()),
                ..Default::default()
            };
            let mut actual = merge(
                &scenario,
                scenario.ours,
                scenario.theirs,
                &mut diff_state,
                &mut diff_resource_cache,
                &mut blob_merge,
                options.clone(),
            );
            assert!(
                !actual.has_unresolved_conflicts(TreatAsUnresolved::git()),
                "distant edits merge cleanly after fuzzy rename detection"
            );
            assert_eq!(
                actual
                    .tree
                    .write(|tree| scenario.objects.write(tree))
                    .expect("merged tree can be written"),
                expected_tree_id,
                "every renamed destination contains both edits, with no original paths left"
            );
            group.throughput(Throughput::Elements(count as u64));
            group.bench_with_input(BenchmarkId::from_parameter(count), &scenario, |b, scenario| {
                b.iter_batched(
                    || options.clone(),
                    |options| {
                        black_box(merge(
                            scenario,
                            scenario.ours,
                            scenario.theirs,
                            &mut diff_state,
                            &mut diff_resource_cache,
                            &mut blob_merge,
                            options,
                        ))
                    },
                    BatchSize::SmallInput,
                );
            });
        }
        group.finish();
    }

    fn scenario(count: usize) -> (Scenario, ObjectId) {
        let objects = ObjectDb::new(gix_object::find::Never, gix_hash::Kind::Sha1);
        // Base, renamed with our edit, original paths with their edit, and expected combined destinations.
        let mut trees: [_; 4] = std::array::from_fn(|_| {
            gix_object::tree::Editor::new(Tree::default(), &gix_object::find::Never, gix_hash::Kind::Sha1)
        });
        for idx in 0..count {
            for (state, tree) in trees.iter_mut().enumerate() {
                let path = format!(
                    "{}/file-{idx:04}.txt",
                    if state == 1 || state == 3 { "new" } else { "old" }
                );
                let mut content = String::new();
                for line in 0..32 {
                    let text = match (state, line) {
                        (1 | 3, 0) => "edited by ours",
                        (2 | 3, 31) => "edited by theirs",
                        _ => "original content",
                    };
                    writeln!(content, "file {idx:04}, line {line:02}: {text}").expect("writing to a string succeeds");
                }
                let blob_id = objects
                    .write_buf(Kind::Blob, content.as_bytes())
                    .expect("in-memory blob writes succeed");
                tree.upsert(path.split('/'), EntryKind::Blob, blob_id)
                    .expect("generated paths are valid");
            }
        }
        let tree_ids = trees.each_mut().map(|tree| {
            tree.write(|tree| objects.write(tree))
                .expect("in-memory tree writes succeed")
        });
        (
            Scenario {
                objects,
                base: tree_ids[0],
                ours: tree_ids[1],
                theirs: tree_ids[2],
            },
            tree_ids[3],
        )
    }
}

mod linux {
    use std::{fmt::Write as _, hint::black_box};

    use super::{ObjectDb, new_blob_merge_platform, new_diff_resource_cache};
    use criterion::{BatchSize, Criterion, Throughput};
    use gix_diff::Rewrites;
    use gix_hash::ObjectId;
    use gix_merge::tree::{IndexPlan, Options, Outcome, TreatAsUnresolved};
    use gix_object::{
        FindExt, Kind, Tree, Write,
        tree::{Editor, EntryKind},
    };

    const ROOT_FILES: usize = 17;
    const FILES: usize = 94_852;
    const TREES: usize = 6_202;
    const MAX_DEPTH: usize = 11;
    const MODIFICATIONS_PER_SIDE: usize = 4_500;
    const RENAMES_PER_SIDE: usize = 500;
    const LARGE_SIDE_CHANGES: u64 = ((MODIFICATIONS_PER_SIDE + RENAMES_PER_SIDE) * 2) as u64;
    const SPREAD_STEP: usize = 7_919;

    /// Shape of Linux commit 8ba098e6b6ff0db8edf28528d1552be261af30d4.
    const LINUX_LAYOUT: &[Layout] = &[
        Layout::new("Documentation", 11_301, 736, 8),
        Layout::new("LICENSES", 23, 5, 3),
        Layout::new("arch", 18_521, 931, 7),
        Layout::new("block", 103, 2, 3),
        Layout::new("certs", 12, 1, 2),
        Layout::new("crypto", 184, 4, 3),
        Layout::new("drivers", 37_497, 2_466, 11),
        Layout::new("fs", 2_369, 99, 5),
        Layout::new("include", 6_675, 347, 6),
        Layout::new("init", 17, 1, 2),
        Layout::new("io_uring", 89, 1, 2),
        Layout::new("ipc", 13, 1, 2),
        Layout::new("kernel", 722, 46, 6),
        Layout::new("lib", 905, 67, 5),
        Layout::new("mm", 201, 7, 4),
        Layout::new("net", 1_906, 88, 4),
        Layout::new("rust", 585, 56, 5),
        Layout::new("samples", 292, 49, 4),
        Layout::new("scripts", 694, 75, 6),
        Layout::new("security", 308, 24, 4),
        Layout::new("sound", 2_981, 188, 6),
        Layout::new("tools", 9_394, 1_000, 10),
        Layout::new("usr", 23, 5, 4),
        Layout::new("virt", 20, 3, 3),
    ];

    /// The measured shape of one top-level directory in the reference Linux tree.
    ///
    /// [`directories()`] deterministically creates `trees` directory paths rooted at `name`, including one path at
    /// `depth`, and [`base_tree()`] distributes `files` synthetic files across them.
    #[derive(Clone, Copy)]
    struct Layout {
        /// The top-level directory name.
        name: &'static str,
        /// The number of files below this directory.
        files: usize,
        /// The number of directory entries below and including this directory.
        trees: usize,
        /// The greatest component depth of a generated path below this directory.
        depth: usize,
    }

    impl Layout {
        const fn new(name: &'static str, files: usize, trees: usize, depth: usize) -> Self {
            Layout {
                name,
                files,
                trees,
                depth,
            }
        }
    }

    struct File {
        path: String,
        id: ObjectId,
    }

    #[derive(Clone, Copy)]
    struct Scenario {
        base: ObjectId,
        ours: ObjectId,
        theirs: ObjectId,
        changes: u64,
        conflicts: usize,
    }

    struct Fixture {
        objects: ObjectDb,
        small: Scenario,
        disjoint: Scenario,
        overlapping: Scenario,
        large: Scenario,
    }

    pub(super) fn tree_merge(c: &mut Criterion) {
        let fixture = fixture();
        let unchanged = Scenario {
            base: fixture.small.base,
            ours: fixture.small.base,
            theirs: fixture.small.base,
            changes: 0,
            conflicts: 0,
        };
        let equal_tips = Scenario {
            theirs: fixture.small.ours,
            conflicts: 0,
            ..fixture.small
        };
        // Equal roots exercise shortcuts; the single deep conflict exposes unchanged-subtree collection cost.
        // Subtrees changed by one side are taken as a whole, unless an overlap lets rename tracking read them.
        for (name, scenario) in [
            ("unchanged", unchanged),
            ("equal-tips", equal_tips),
            ("small-conflict", fixture.small),
            ("disjoint-subtrees", fixture.disjoint),
            ("overlapping-subtrees", fixture.overlapping),
            ("large-change", fixture.large),
        ] {
            let mut group = c.benchmark_group(format!("tree-merge/linux-sized/{name}"));
            if scenario.changes != 0 {
                group.throughput(Throughput::Elements(scenario.changes));
            }
            for (name, rewrites) in [("without-renames", None), ("with-renames", Some(Rewrites::default()))] {
                validate(&fixture.objects, scenario, rewrites);
                let mut diff_state = gix_diff::tree::State::default();
                let mut diff_resource_cache = new_diff_resource_cache();
                let mut blob_merge = new_blob_merge_platform();
                group.bench_function(name, |b| {
                    b.iter_batched(
                        || options(rewrites),
                        |options| {
                            black_box(merge(
                                &fixture.objects,
                                scenario,
                                &mut diff_state,
                                &mut diff_resource_cache,
                                &mut blob_merge,
                                options,
                            ))
                        },
                        BatchSize::SmallInput,
                    );
                });
            }
            // The index contains all files, most of which the merge itself never reads.
            let index = validate(&fixture.objects, scenario, None);
            group.throughput(Throughput::Elements(FILES as u64));
            group.bench_function("to-index", |b| {
                b.iter(|| {
                    black_box(
                        index
                            .to_index(TreatAsUnresolved::git(), None, &fixture.objects, Default::default())
                            .expect("the generated paths are valid"),
                    )
                });
            });
            group.finish();
        }
    }

    fn validate(objects: &ObjectDb, scenario: Scenario, rewrites: Option<Rewrites>) -> IndexPlan {
        let mut diff_state = gix_diff::tree::State::default();
        let mut diff_resource_cache = new_diff_resource_cache();
        let mut blob_merge = new_blob_merge_platform();
        let mut outcome = merge(
            objects,
            scenario,
            &mut diff_state,
            &mut diff_resource_cache,
            &mut blob_merge,
            options(rewrites),
        );
        if scenario.ours == scenario.theirs {
            assert!(
                outcome.conflicts.is_empty(),
                "equal input trees merge without conflicts"
            );
            assert_eq!(
                outcome
                    .tree
                    .write(|tree| objects.write(tree))
                    .expect("the result tree can be written"),
                scenario.ours,
                "equal input trees retain all unchanged entries"
            );
        } else {
            assert_eq!(
                outcome.conflicts.len(),
                scenario.conflicts,
                "the workload has the expected conflicts"
            );
            assert!(
                outcome
                    .conflicts
                    .iter()
                    .all(|conflict| conflict.is_unresolved(TreatAsUnresolved::git())),
                "the conflicting text edit remains unresolved"
            );
        }
        outcome.index
    }

    fn merge<'objects>(
        objects: &'objects ObjectDb,
        scenario: Scenario,
        diff_state: &mut gix_diff::tree::State,
        diff_resource_cache: &mut gix_diff::blob::Platform,
        blob_merge: &mut gix_merge::blob::Platform,
        options: Options,
    ) -> Outcome<'objects> {
        gix_merge::tree(
            &scenario.base,
            &scenario.ours,
            &scenario.theirs,
            gix_merge::blob::builtin_driver::text::Labels {
                ancestor: Some("BASE".into()),
                current: Some("OURS".into()),
                other: Some("THEIRS".into()),
            },
            objects,
            |buf| objects.write_buf(Kind::Blob, buf),
            diff_state,
            diff_resource_cache,
            blob_merge,
            gix_merge::tree::Context::default(),
            options,
        )
        .expect("the synthetic tree merge succeeds")
    }

    fn fixture() -> Fixture {
        assert_eq!(
            ROOT_FILES + LINUX_LAYOUT.iter().map(|layout| layout.files).sum::<usize>(),
            FILES,
            "the layout has the Linux file count"
        );
        assert_eq!(
            LINUX_LAYOUT.iter().map(|layout| layout.trees).sum::<usize>(),
            TREES,
            "the layout has the Linux tree count"
        );
        assert_eq!(
            LINUX_LAYOUT.iter().map(|layout| layout.depth).max(),
            Some(MAX_DEPTH),
            "the layout has the Linux maximum depth"
        );

        let objects = ObjectDb::new(gix_object::find::Never, gix_hash::Kind::Sha1);
        let (base, files) = base_tree(&objects);
        let conflict_idx = files
            .iter()
            .enumerate()
            .max_by_key(|(_, file)| depth(&file.path))
            .map(|(idx, _)| idx)
            .expect("the fixture contains files");
        let small = small_scenario(&objects, base, &files[conflict_idx]);
        let disjoint = one_sided_scenario(&objects, base, &files, false);
        let overlapping = one_sided_scenario(&objects, base, &files, true);
        let large = large_scenario(&objects, base, &files, conflict_idx);
        Fixture {
            objects,
            small,
            disjoint,
            overlapping,
            large,
        }
    }

    fn base_tree(objects: &ObjectDb) -> (ObjectId, Vec<File>) {
        let mut editor = Editor::new(Tree::default(), &gix_object::find::Never, gix_hash::Kind::Sha1);
        let mut files = Vec::with_capacity(FILES);
        for idx in 0..ROOT_FILES {
            add_base_file(objects, &mut editor, &mut files, format!("root-{idx:02}.txt"));
        }
        for layout in LINUX_LAYOUT {
            let directories = directories(*layout);
            assert_eq!(
                directories.len(),
                layout.trees,
                "{} has the requested tree count",
                layout.name
            );
            for idx in 0..layout.files {
                let directory = &directories[idx % directories.len()];
                add_base_file(objects, &mut editor, &mut files, format!("{directory}/file-{idx:05}.c"));
            }
        }
        assert_eq!(files.len(), FILES, "the generated fixture has the requested file count");
        assert_eq!(
            files.iter().map(|file| depth(&file.path)).max(),
            Some(MAX_DEPTH),
            "the generated fixture has the requested maximum depth"
        );
        let id = editor
            .write(|tree| objects.write(tree))
            .expect("the base tree can be written");
        (id, files)
    }

    fn directories(layout: Layout) -> Vec<String> {
        let mut directories = Vec::with_capacity(layout.trees);
        directories.push(layout.name.to_owned());

        let mut deepest = layout.name.to_owned();
        for level in 2..layout.depth {
            write!(deepest, "/deep-{level:02}").expect("writing to a string succeeds");
            directories.push(deepest.clone());
        }

        while directories.len() < layout.trees {
            let idx = directories.len();
            let mut parent = idx.wrapping_mul(37) % directories.len();
            while depth(&directories[parent]) >= layout.depth - 1 {
                parent = (parent + 1) % directories.len();
            }
            directories.push(format!("{}/dir-{idx:04}", directories[parent]));
        }
        directories
    }

    fn add_base_file(objects: &ObjectDb, editor: &mut Editor<'_>, files: &mut Vec<File>, path: String) {
        let id = blob(objects, &path, "base");
        editor
            .upsert(path.split('/'), EntryKind::Blob, id)
            .expect("generated paths are valid");
        files.push(File { path, id });
    }

    fn small_scenario(objects: &ObjectDb, base: ObjectId, conflict: &File) -> Scenario {
        let mut ours = editor(objects, base);
        let mut theirs = editor(objects, base);
        modify(objects, &mut ours, conflict, "ours");
        modify(objects, &mut theirs, conflict, "theirs");
        Scenario {
            base,
            ours: write_tree(objects, &mut ours),
            theirs: write_tree(objects, &mut theirs),
            changes: 2,
            conflicts: 1,
        }
    }

    /// We edit a few files below `rust`, while they edit and rename many files elsewhere.
    /// With `overlap`, they also remove a file that we edited, so rename tracking has to read their directories.
    fn one_sided_scenario(objects: &ObjectDb, base: ObjectId, files: &[File], overlap: bool) -> Scenario {
        const OUR_MODIFICATIONS: usize = 10;
        let mut ours = editor(objects, base);
        let mut theirs = editor(objects, base);
        let (our_files, their_files): (Vec<_>, Vec<_>) = files.iter().partition(|file| file.path.starts_with("rust/"));
        for file in &our_files[..OUR_MODIFICATIONS] {
            modify(objects, &mut ours, file, "ours");
        }
        if overlap {
            theirs
                .remove(our_files[0].path.split('/'))
                .expect("generated paths are valid");
        }
        let mut indices = (0..their_files.len()).map(|idx| idx * SPREAD_STEP % their_files.len());
        for _ in 0..MODIFICATIONS_PER_SIDE {
            modify(
                objects,
                &mut theirs,
                their_files[indices.next().expect("enough files for their modifications")],
                "theirs",
            );
        }
        for idx in 0..RENAMES_PER_SIDE {
            rename(
                &mut theirs,
                their_files[indices.next().expect("enough files for their renames")],
                &format!("moved/theirs/batch-{:02}/file-{idx:04}.c", idx / 50),
            );
        }
        Scenario {
            base,
            ours: write_tree(objects, &mut ours),
            theirs: write_tree(objects, &mut theirs),
            changes: (OUR_MODIFICATIONS + MODIFICATIONS_PER_SIDE + RENAMES_PER_SIDE) as u64 + u64::from(overlap),
            conflicts: usize::from(overlap),
        }
    }

    fn large_scenario(objects: &ObjectDb, base: ObjectId, files: &[File], conflict_idx: usize) -> Scenario {
        let mut ours = editor(objects, base);
        let mut theirs = editor(objects, base);
        modify(objects, &mut ours, &files[conflict_idx], "ours");
        modify(objects, &mut theirs, &files[conflict_idx], "theirs");

        let mut indices = (0..files.len())
            .map(|idx| idx * SPREAD_STEP % files.len())
            .filter(|idx| *idx != conflict_idx);
        for _ in 1..MODIFICATIONS_PER_SIDE {
            modify(
                objects,
                &mut ours,
                &files[indices.next().expect("enough files for our modifications")],
                "ours",
            );
        }
        for _ in 1..MODIFICATIONS_PER_SIDE {
            modify(
                objects,
                &mut theirs,
                &files[indices.next().expect("enough files for their modifications")],
                "theirs",
            );
        }
        for idx in 0..RENAMES_PER_SIDE {
            rename(
                &mut ours,
                &files[indices.next().expect("enough files for our renames")],
                &format!("moved/ours/batch-{:02}/file-{idx:04}.c", idx / 50),
            );
        }
        for idx in 0..RENAMES_PER_SIDE {
            rename(
                &mut theirs,
                &files[indices.next().expect("enough files for their renames")],
                &format!("moved/theirs/batch-{:02}/file-{idx:04}.c", idx / 50),
            );
        }

        Scenario {
            base,
            ours: write_tree(objects, &mut ours),
            theirs: write_tree(objects, &mut theirs),
            changes: LARGE_SIDE_CHANGES,
            conflicts: 1,
        }
    }

    fn modify(objects: &ObjectDb, editor: &mut Editor<'_>, file: &File, side: &str) {
        editor
            .upsert(file.path.split('/'), EntryKind::Blob, blob(objects, &file.path, side))
            .expect("generated paths are valid");
    }

    fn rename(editor: &mut Editor<'_>, file: &File, destination: &str) {
        editor
            .remove(file.path.split('/'))
            .expect("the rename source exists")
            .upsert(destination.split('/'), EntryKind::Blob, file.id)
            .expect("generated paths are valid");
    }

    fn blob(objects: &ObjectDb, path: &str, state: &str) -> ObjectId {
        objects
            .write_buf(
                Kind::Blob,
                format!("path: {path}\nstate: {state}\nstable line\n").as_bytes(),
            )
            .expect("in-memory blob writes succeed")
    }

    fn editor(objects: &ObjectDb, tree: ObjectId) -> Editor<'_> {
        let mut buf = Vec::new();
        let root = objects
            .find_tree(&tree, &mut buf)
            .expect("the generated base tree exists")
            .to_owned();
        Editor::new(root, objects, gix_hash::Kind::Sha1)
    }

    fn write_tree(objects: &ObjectDb, editor: &mut Editor<'_>) -> ObjectId {
        editor
            .write(|tree| objects.write(tree))
            .expect("the side tree can be written")
    }

    fn depth(path: &str) -> usize {
        path.bytes().filter(|byte| *byte == b'/').count() + 1
    }

    fn options(rewrites: Option<Rewrites>) -> Options {
        Options {
            rewrites,
            ..Default::default()
        }
    }
}

criterion_group!(benches, tree_merge, edited_renames::tree_merge, linux::tree_merge);
criterion_main!(benches);
