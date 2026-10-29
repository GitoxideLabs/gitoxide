use bstr::{BString, ByteSlice};
use gix_index::entry::Stage;

use crate::Fixture;

fn icase_fixture() -> gix_index::File {
    Fixture::Generated("v2_icase_name_clashes").open()
}

#[test]
fn entry_by_path() {
    let file = icase_fixture();
    for entry in file.entries() {
        let path = entry.path(&file);
        assert_eq!(file.entry_by_path(path), Some(entry));
        assert_eq!(file.entry_by_path_and_stage(path, Stage::Unconflicted), Some(entry));
    }
}

#[test]
fn dirwalk_api_and_icase_support() {
    let file = Fixture::Loose("ignore-case-realistic").open();
    let icase = file.prepare_icase_backing(gix_index::accelerate::Mode::Eager);
    for entry in file.entries() {
        let entry_path = entry.path(&file);
        let a = file.entry_by_path_icase(entry_path, false, &icase);
        let b = file.entry_by_path_icase(entry_path, true, &icase);
        let c = file.entry_by_path_icase(entry_path.to_ascii_uppercase().as_bstr(), true, &icase);
        assert_eq!(
            a,
            b,
            "{entry_path}: an index without clashes produces exactly the same result, found {:?} and icase {:?}",
            a.map(|e| e.path(&file)),
            b.map(|e| e.path(&file))
        );
        assert_eq!(
            a,
            c,
            "{entry_path}: lower-case lookups work as well, found {:?} and icase {:?}",
            a.map(|e| e.path(&file)),
            c.map(|e| e.path(&file))
        );

        let mut last_pos = 0;
        while let Some(slash_idx) = entry_path[last_pos..].find_byte(b'/') {
            last_pos += slash_idx;
            let dir = entry_path[..last_pos].as_bstr();
            last_pos += 1;

            let entry = file
                .entry_closest_to_directory_or_directory(dir)
                .unwrap_or_else(|| panic!("didn't find {dir}"));
            assert!(
                entry.path(&file).starts_with(dir),
                "entry must actually be inside of directory"
            );

            let dir_upper: BString = dir.to_ascii_uppercase().into();
            let other_entry = file
                .entry_closest_to_directory_or_directory_icase(dir_upper.as_bstr(), true, &icase)
                .unwrap_or_else(|| panic!("didn't find upper-cased {dir_upper}"));
            assert_eq!(
                other_entry, entry,
                "the first entry is always the same, no matter what kind of search is conducted (as there are no clashes/ambiguities here)"
            );
        }
    }
}

#[test]
fn entry_closest_to_directory_or_directory_with_submodule() {
    let file = Fixture::Generated("v2_all_file_kinds").open();

    assert!(
        file.entry_closest_to_directory_or_directory("d".into()).is_some(),
        "this is a directory"
    );
    assert!(
        file.entry_closest_to_directory_or_directory("sub".into()).is_some(),
        "this is a checked in repository, a directory itself"
    );
    assert!(
        file.entry_closest_to_directory_or_directory("sub-worktree".into())
            .is_some(),
        "a submodule that is officially registered, absolutely the same as 'sub' in the index."
    );
    assert!(
        file.entry_closest_to_directory_or_directory("a".into()).is_none(),
        "'a' is a file, and we ask for a directory"
    );
}

#[test]
fn entry_closest_to_directory_or_directory_icase_with_submodule() {
    let file = Fixture::Generated("v2_all_file_kinds").open();
    let icase = file.prepare_icase_backing(gix_index::accelerate::Mode::Lazy);

    assert!(
        file.entry_closest_to_directory_or_directory_icase("D".into(), true, &icase)
            .is_some(),
        "this is a directory"
    );
    assert!(
        file.entry_closest_to_directory_or_directory_icase("D".into(), false, &icase)
            .is_none()
    );

    assert!(
        file.entry_closest_to_directory_or_directory_icase("SuB".into(), true, &icase)
            .is_some(),
        "this is a checked in repository, a directory itself"
    );
    assert!(
        file.entry_closest_to_directory_or_directory_icase("SuB".into(), false, &icase)
            .is_none()
    );

    assert!(
        file.entry_closest_to_directory_or_directory_icase("SUB-worktree".into(), true, &icase)
            .is_some(),
        "a submodule that is officially registered, absolutely the same as 'sub' in the index."
    );
    assert!(
        file.entry_closest_to_directory_or_directory_icase("SUB-worktree".into(), false, &icase)
            .is_none()
    );

    assert!(
        file.entry_closest_to_directory_or_directory_icase("A".into(), true, &icase)
            .is_none(),
        "'a' is a file, and we ask for a directory"
    );
}

#[test]
fn lookups_across_disjoint_directory_spellings() {
    use gix_index::entry::Mode;

    let hash = gix_testtools::object_hash();
    let mut index = gix_index::State::new(hash);
    for (path, mode, stage) in [
        ("Foo/Bar/A", Mode::FILE, Stage::Unconflicted),
        ("Foo/Bar/same", Mode::FILE, Stage::Unconflicted),
        ("Foo/bar/B", Mode::FILE, Stage::Unconflicted),
        ("Other/item", Mode::FILE, Stage::Unconflicted),
        ("foo", Mode::FILE, Stage::Unconflicted),
        ("foo/bar/C", Mode::FILE, Stage::Theirs),
        ("foo/bar/C", Mode::FILE, Stage::Ours),
        ("foo/bar/SAME", Mode::FILE, Stage::Unconflicted),
        ("foo/sparse", Mode::DIR, Stage::Unconflicted),
        ("foo/sub", Mode::COMMIT, Stage::Unconflicted),
    ] {
        index.dangerously_push_entry(Default::default(), hash.null(), stage.into(), mode, path.into());
    }
    index.sort_entries();
    let lookup = index.prepare_icase_backing(gix_index::accelerate::Mode::Lazy);
    gix_parallel::threads(|scope| {
        scope.spawn(|| lookup.prepare_all());
        for path in ["foo/bar/C", "Foo/Bar/A", "Foo/bar/B"] {
            let (index, lookup) = (&index, &lookup);
            scope.spawn(move || {
                let entry = index
                    .entry_by_path_icase(path.to_ascii_uppercase().as_str().into(), true, lookup)
                    .expect("all spellings contribute children");
                assert_eq!(entry.path(index), path);
                assert_eq!(index.entry_by_path_icase(path.into(), false, lookup), Some(entry));
            });
        }
    });
    let file = |path: &str, fold| index.entry_by_path_icase(path.into(), fold, &lookup);
    assert_eq!(file("FOO/bar/c", true).expect("conflict").stage(), Stage::Ours);
    assert_eq!(
        file("foo/bar/SAME", true).expect("first spelling").path(&index),
        "Foo/Bar/same"
    );
    assert_eq!(
        file("foo/bar/SAME", false).expect("exact spelling").path(&index),
        "foo/bar/SAME"
    );
    assert!(
        file("Foo/bar/C", false).is_none(),
        "exact searches include all ancestors"
    );
    assert!(file("foo/bar/missing", true).is_none());
    assert!(
        file("FOO", true).is_some(),
        "a file can coexist with a folded directory"
    );
    for dir in ["FOO", "FOO/BAR", "FOO/SUB", "FOO/SPARSE"] {
        assert!(index.path_is_directory_icase(dir.into(), true, &lookup));
        assert!(!index.path_is_directory_icase(dir.into(), false, &lookup));
    }
    assert!(index.path_is_directory_icase("foo/bar".into(), false, &lookup));
}

#[test]
fn ignorecase_clashes_and_order() {
    let file = icase_fixture();
    let icase = file.prepare_icase_backing(gix_index::accelerate::Mode::Lazy);
    for entry in file.entries() {
        let entry_path = entry.path(&file);
        let a = file.entry_by_path_icase(entry_path, false, &icase);
        assert_eq!(
            a,
            Some(entry),
            "{entry_path}: in a case-sensitive search, we get exact matches, found {:?} ",
            a.map(|e| e.path(&file)),
        );

        let mut last_pos = 0;
        while let Some(slash_idx) = entry_path[last_pos..].find_byte(b'/') {
            last_pos += slash_idx;
            let dir = entry_path[..last_pos].as_bstr();
            last_pos += 1;

            let entry = file
                .entry_closest_to_directory_or_directory(dir)
                .unwrap_or_else(|| panic!("didn't find {dir}"));
            assert!(
                entry.path(&file).starts_with(dir),
                "entry must actually be inside of directory"
            );
        }
    }
    assert_eq!(
        file.entry_by_path_icase("file_x".into(), true, &icase)
            .map(|e| e.path(&file))
            .expect("in index"),
        "FILE_X",
        "it finds the entry that was inserted first"
    );

    assert_eq!(
        file.entry_by_path_icase("x".into(), true, &icase)
            .map(|e| e.path(&file))
            .expect("in index"),
        "X",
        "the file 'X' was inserted first, no way to see the symlink under 'x'"
    );

    assert!(
        file.entry_closest_to_directory_or_directory("d".into()).is_none(),
        "this is a file, and this directory search isn't case-sensitive"
    );
    let entry = file.entry_closest_to_directory_or_directory("D".into());
    assert_eq!(
        entry.map(|e| e.path(&file)).expect("present"),
        "D/B",
        "this is a directory, indeed, we find the first file in it"
    );
    let entry_icase = file.entry_closest_to_directory_or_directory_icase("d".into(), true, &icase);
    assert_eq!(
        entry_icase, entry,
        "case-insensitive searches don't confuse directories and files, so `d` finds `D`, the directory."
    );
}

#[test]
fn prefixed_entries_icase_with_name_clashes() {
    let file = icase_fixture();
    assert_eq!(
        file.prefixed_entries_range("file".into()),
        Some(7..9),
        "case sensitive search yields only two: file_x and file_X"
    );
}

#[test]
fn entry_by_path_and_stage() {
    let file = Fixture::Generated("v4_more_files_IEOT").open();
    for entry in file.entries() {
        let path = entry.path(&file);
        assert_eq!(
            file.entry_index_by_path_and_stage(path, Stage::Unconflicted)
                .map(|idx| &file.entries()[idx]),
            Some(entry)
        );
        assert_eq!(file.entry_by_path_and_stage(path, Stage::Unconflicted), Some(entry));
    }
}

#[test]
fn entry_by_path_with_conflicting_file() {
    let file = Fixture::Loose("conflicting-file").open();
    for expected_stage in [Stage::Base, Stage::Ours, Stage::Theirs] {
        assert!(
            file.entry_by_path_and_stage("file".into(), expected_stage).is_some(),
            "we have no stage 0 during a conflict, but all other ones. Missed {expected_stage:?}"
        );
    }

    assert_eq!(
        file.entry_by_path("file".into()).expect("found").stage(),
        Stage::Ours,
        "we always find our stage while in a merge"
    );
}

#[test]
fn prefixed_entries_with_multi_stage_file() {
    let file = Fixture::Loose("conflicting-file").open();

    assert_eq!(
        file.prefixed_entries("fil".into()).expect("present"),
        file.entries(),
        "it's possible to get the entire range"
    );
    assert_eq!(
        file.prefixed_entries("file".into()).expect("present"),
        file.entries(),
        "it's possible to get the entire range even if the same path matches multiple times"
    );
    assert_eq!(
        file.prefixed_entries("".into()).expect("present"),
        file.entries(),
        "empty prefix matches all"
    );
    assert_eq!(file.prefixed_entries_range("".into()), Some(0..3));
    assert_eq!(file.prefixed_entries_range("foo".into()), None);
}

#[test]
fn entry_range() {
    let file = Fixture::Loose("conflicting-file").open();

    assert_eq!(
        file.entry_range("file".into()),
        Some(0..3),
        "three stages, all but stage zero"
    );
    assert_eq!(file.entry_range("foo".into()), None, "does not exist");
}

#[test]
fn file_directory_conflict() {
    use gix_index::entry::{Flags, Mode};

    let hash = gix_testtools::object_hash();
    let mut index = gix_index::State::new(hash);
    for (path, mode, flags) in [
        ("a", Mode::FILE, Flags::empty()),
        ("a.", Mode::FILE, Flags::empty()),
        ("a/child", Mode::FILE, Stage::Theirs.into()),
        ("b/c", Mode::FILE, Flags::REMOVE),
        ("collapsed/", Mode::DIR, Flags::SKIP_WORKTREE | Flags::EXTENDED),
    ] {
        let id = if mode == Mode::DIR {
            hash.empty_tree()
        } else {
            hash.empty_blob()
        };
        index.dangerously_push_entry(Default::default(), id, flags, mode, path.into());
    }
    index.sort_entries();

    for (path, expected) in [
        ("a", Some("a/child")),
        ("a/child", Some("a")),
        ("a/deeper/file", Some("a")),
        ("b", Some("b/c")),
        ("b/c/file", Some("b/c")),
        ("a.", None),
        ("ab", None),
        ("A/child", None),
        ("collapsed", Some("collapsed/")),
        ("collapsed/file", None),
    ] {
        assert_eq!(
            index.file_directory_conflict(path.into()),
            expected.map(Into::into),
            "{path:?} only conflicts with indexed ancestors or entries under its directory prefix"
        );
    }
}

#[test]
fn remove_entries() {
    let mut file = Fixture::Loose("conflicting-file").open();

    file.remove_entries(|idx, _, _| idx == 0);
    assert_eq!(file.entries().len(), 2);
    file.remove_entries(|idx, _, _| idx == 0);
    assert_eq!(file.entries().len(), 1);
    file.remove_entries(|idx, _, _| idx == 0);
    assert_eq!(file.entries().len(), 0);
    file.remove_entries(|_, _, _| unreachable!("should not be called"));
}

#[test]
fn remove_entry_at_index() {
    let mut file = Fixture::Loose("conflicting-file").open();

    file.remove_entry_at_index(0);
    assert_eq!(file.entries().len(), 2);
    file.remove_entry_at_index(0);
    assert_eq!(file.entries().len(), 1);
    file.remove_entry_at_index(0);
    assert_eq!(file.entries().len(), 0);
}

#[test]
fn sort_entries() {
    let mut file = Fixture::Generated("v4_more_files_IEOT").open();
    assert!(file.verify_entries().is_ok());
    let valid_entries = file.entries().len();

    let entry = file.entry(0).clone();
    let new_entry_path = "an initially incorrectly ordered entry".into();
    file.dangerously_push_entry(entry.stat, entry.id, entry.flags, entry.mode, new_entry_path);
    assert!(file.verify_entries().is_err(), "sort order doesn't fit anymore");

    for (idx, entry) in file.entries()[..valid_entries].iter().enumerate() {
        assert_eq!(
            file.entry_index_by_path_and_stage_bounded(entry.path(&file), Stage::Unconflicted, valid_entries),
            Some(idx),
            "we can still find entries in the correctly sorted region"
        );
    }
    assert_eq!(
        file.entry_by_path_and_stage(new_entry_path, Stage::Unconflicted),
        None,
        "new entry can't be found due to incorrect order"
    );

    file.sort_entries();
    assert!(file.verify_entries().is_ok(), "sorting of entries restores invariants");

    assert_eq!(
        file.entry_by_path_and_stage(new_entry_path, Stage::Unconflicted)
            .expect("can be found")
            .path(&file),
        new_entry_path,
        "we can find the correct entry now"
    );

    check_prefix(
        &file,
        "d",
        &["d/a", "d/b", "d/c", "d/last/123", "d/last/34", "d/last/6"],
    );
    check_prefix(
        &file,
        "d/",
        &["d/a", "d/b", "d/c", "d/last/123", "d/last/34", "d/last/6"],
    );
    check_prefix(&file, "d/last", &["d/last/123", "d/last/34", "d/last/6"]);
    check_prefix(&file, "d/last/", &["d/last/123", "d/last/34", "d/last/6"]);
    check_prefix(&file, "d/las", &["d/last/123", "d/last/34", "d/last/6"]);
    check_prefix(&file, "d/last/123", &["d/last/123"]);
    check_prefix(&file, "d/last/34", &["d/last/34"]);
    check_prefix(&file, "d/last/6", &["d/last/6"]);
    check_prefix(&file, "x", &["x"]);
    check_prefix(&file, "a", &["a", "an initially incorrectly ordered entry"]);
}

#[test]
fn prefixed_entries() {
    let mut file = Fixture::Generated("v4_more_files_IEOT").open();
    let entry = file.entry(0).clone();
    let new_entry_path = "an initially incorrectly ordered entry".into();
    file.dangerously_push_entry(entry.stat, entry.id, entry.flags, entry.mode, new_entry_path);
    file.sort_entries();

    check_prefix(&file, "a", &["a", "an initially incorrectly ordered entry"]);
    check_prefix(&file, "an", &["an initially incorrectly ordered entry"]);
    check_prefix(
        &file,
        "an initially incorrectly ordered entry",
        &["an initially incorrectly ordered entry"],
    );
    check_prefix(&file, "x", &["x"]);
    check_prefix(&file, "b", &["b"]);
    check_prefix(&file, "c", &["c"]);

    assert_eq!(
        file.prefixed_entries_range("".into()),
        Some(0..11),
        "empty prefixes match everything"
    );
    assert!(
        file.prefixed_entries_range("foo".into()).is_none(),
        "there is no match for this prefix"
    );
}

fn check_prefix(index: &gix_index::State, prefix: &str, expected: &[&str]) {
    assert_eq!(
        index
            .prefixed_entries(prefix.into())
            .unwrap_or_else(|| panic!("{prefix:?} must match at least one entry"))
            .iter()
            .map(|e| e.path(index))
            .collect::<Vec<_>>(),
        expected,
        "{prefix:?}"
    );
}

#[test]
fn path_overlapping_sparse_directory_matches_at_component_boundaries() {
    let file = Fixture::Generated("v3_sparse_index").open();
    for (path, overlaps) in [
        ("c1/c3", true),
        ("c1/c3/", true),
        ("c1/c3/a", true),
        ("c1", true),
        ("c1/", true),
        ("c1/c", false),
        ("c1/c30/a", false),
        ("c1/c2/a", false),
    ] {
        let path = path.as_bytes().as_bstr();
        assert_eq!(
            file.path_overlapping_sparse_directory([path], false, false),
            overlaps.then_some(path),
            "{path:?} overlaps only if it is at, above, or below a collapsed directory"
        );
    }

    assert_eq!(
        file.path_overlapping_sparse_directory(["c1/c2/a".into(), "d/a".into(), "c1/c3".into()], false, false),
        Some("d/a".into()),
        "the first overlap in input order wins, not the first in index order"
    );
}

#[test]
fn path_overlapping_sparse_directory_requires_a_collapsed_entry() {
    for (fixture, path) in [("v3_skip_worktree", "c1/c3/a"), ("v2_sparse_index_no_dirs", "a")] {
        let file = Fixture::Generated(fixture).open();
        assert_eq!(
            file.path_overlapping_sparse_directory([path.into()], false, false),
            None,
            "a regular file in {fixture} is not a collapsed directory"
        );
    }
}

#[test]
fn path_overlapping_sparse_directory_can_normalize_case_and_unicode() {
    let file = Fixture::Generated("sparse_index_path_aliases").open();
    let decomposed = "outside/Cafe\u{301}/file";
    let alias = "outside/CAFé/file";
    for (path, ignore_case, precompose_unicode, overlaps) in [
        (decomposed, false, false, true),
        (decomposed, false, true, true),
        ("outside/CAFE\u{301}/file", true, false, true),
        ("outside/Café/file", false, true, true),
        (alias, false, false, false),
        (alias, true, false, false),
        (alias, false, true, false),
        (alias, true, true, true),
        ("outside/CAFÉ/file", true, true, false),
    ] {
        let path = path.as_bytes().as_bstr();
        assert_eq!(
            file.path_overlapping_sparse_directory([path], ignore_case, precompose_unicode),
            overlaps.then_some(path),
            "{path:?} must retain its original spelling when matched (ignore_case: {ignore_case}, precompose_unicode: {precompose_unicode})"
        );
    }
}

#[test]
fn path_is_directory_with_submodule() {
    let file = Fixture::Generated("v2_all_file_kinds").open();

    assert!(file.path_is_directory("sub-worktree".into()), "a submodule worktree");
    assert!(file.path_is_directory("d".into()), "a single-letter directory");
    assert!(
        file.path_is_directory("sub".into()),
        "this is the parent repository, and it was added as well"
    );
    assert!(
        !file.path_is_directory("su".into()),
        "just a sub-string of the directory which doesn't match"
    );
    assert!(
        !file.path_is_directory("a".into()),
        "a one-letter file isn't a directory"
    );
}

#[test]
fn path_is_directory() {
    let file = Fixture::Loose("ignore-case-realistic").open();

    // Test that directories containing entries are detected
    assert!(
        file.path_is_directory("tests".into()),
        "tests is a directory containing entries"
    );
    assert!(
        file.path_is_directory("tests/snapshots".into()),
        "tests/snapshots is a directory containing entries"
    );
    assert!(
        file.path_is_directory("tests/snapshots/porcelain".into()),
        "tests/snapshots/porcelain is a directory"
    );
    assert!(
        file.path_is_directory("tests/tools".into()),
        "tests/tools is a directory"
    );

    // Test that non-existent directories return false
    assert!(
        !file.path_is_directory("nonexistent".into()),
        "nonexistent is not a directory"
    );
    assert!(!file.path_is_directory("z".into()), "z is not a directory");
    assert!(
        !file.path_is_directory("test".into()),
        "test is not a directory (tests is)"
    );

    // Test that files are not directories
    assert!(
        !file.path_is_directory("tests/utilities.sh".into()),
        "tests/utilities.sh is a file, not a directory"
    );

    // Test that partial directory names don't match
    assert!(!file.path_is_directory("".into()), "empty path is not a directory");
}

#[test]
fn path_is_directory_icase() {
    let file = Fixture::Loose("ignore-case-realistic").open();
    let icase = file.prepare_icase_backing(gix_index::accelerate::Mode::Lazy);

    // Test case-sensitive matching
    assert!(
        file.path_is_directory_icase("tests".into(), false, &icase),
        "tests is a directory (case-sensitive)"
    );
    assert!(
        file.path_is_directory_icase("tests/tools".into(), false, &icase),
        "tests/tools is a directory (case-sensitive)"
    );

    // Test case-insensitive matching
    assert!(
        file.path_is_directory_icase("TESTS".into(), true, &icase),
        "TESTS is a directory (case-insensitive, matches 'tests')"
    );
    assert!(
        file.path_is_directory_icase("tests/TOOLS".into(), true, &icase),
        "tests/TOOLS is a directory (case-insensitive, matches 'tests/tools')"
    );
    assert!(
        file.path_is_directory_icase("TESTS/SNAPSHOTS".into(), true, &icase),
        "TESTS/SNAPSHOTS is a directory (case-insensitive)"
    );

    // Test that non-existent paths return false even with icase
    assert!(
        !file.path_is_directory_icase("nonexistent".into(), true, &icase),
        "nonexistent is not a directory even with icase"
    );
    assert!(
        !file.path_is_directory_icase("Z".into(), true, &icase),
        "Z is not a directory even with icase"
    );
}

#[test]
fn path_is_directory_icase_with_submodule() {
    let file = Fixture::Generated("v2_all_file_kinds").open();
    let icase = file.prepare_icase_backing(gix_index::accelerate::Mode::Lazy);

    assert!(
        file.path_is_directory_icase("SUB-worktree".into(), true, &icase),
        "a submodule worktree"
    );
    assert!(!file.path_is_directory_icase("SUB-worktree".into(), false, &icase));

    assert!(
        file.path_is_directory_icase("D".into(), true, &icase),
        "a single-letter directory"
    );
    assert!(!file.path_is_directory_icase("D".into(), false, &icase));

    assert!(
        file.path_is_directory_icase("SuB".into(), true, &icase),
        "this is the parent repository, and it was added as well"
    );
    assert!(!file.path_is_directory_icase("SuB".into(), false, &icase));

    assert!(
        !file.path_is_directory_icase("Su".into(), true, &icase),
        "just a sub-string of the directory which doesn't match"
    );
    assert!(
        !file.path_is_directory_icase("A".into(), true, &icase),
        "a one-letter file isn't a directory"
    );
    assert!(
        !file.path_is_directory_icase("a".into(), true, &icase),
        "a one-letter file isn't a directory, even with correct case"
    );
}

#[test]
fn path_is_directory_icase_with_clashes() {
    let file = icase_fixture();
    let icase = file.prepare_icase_backing(gix_index::accelerate::Mode::Lazy);

    // Test directory detection with case clashes
    assert!(
        file.path_is_directory_icase("D".into(), false, &icase),
        "D is a directory (case-sensitive)"
    );
    assert!(
        file.path_is_directory_icase("d".into(), true, &icase),
        "d matches D directory (case-insensitive)"
    );

    // Test that files aren't detected as directories
    assert!(
        !file.path_is_directory_icase("X".into(), false, &icase),
        "X is a file, not a directory"
    );
    assert!(
        !file.path_is_directory_icase("x".into(), false, &icase),
        "x is a symlink, not a directory"
    );
}

#[test]
fn entry_mutations_invalidate_the_tree_cache() -> gix_testtools::TestResult {
    let dir = gix_testtools::tempfile::TempDir::new()?;
    let root = dir.path();
    gix_testtools::git(root, "init")?;
    std::fs::write(root.join("a"), "first\n")?;
    std::fs::write(root.join("b"), "second\n")?;
    gix_testtools::git(root, "add a b")?;
    gix_testtools::git(root, "write-tree")?;
    let index_path = root.join(".git/index");
    let original = std::fs::read(&index_path)?;
    for operation in 0..10 {
        std::fs::write(&index_path, &original)?;
        let mut index = gix_index::File::at(&index_path, gix_testtools::object_hash(), false, Default::default())?;
        assert!(index.tree().is_some(), "the original index has a cached tree");
        match operation {
            0 => {
                index.entries_mut()[0].mode = gix_index::entry::Mode::FILE_EXECUTABLE;
            }
            1 => {
                index.entries_mut_and_pathbacking().0[0].id = index.entries()[1].id;
            }
            2 => {
                index.entries_mut_with_paths().next().expect("two entries").0.mode =
                    gix_index::entry::Mode::FILE_EXECUTABLE;
            }
            3 => {
                let backing = index.take_path_backing();
                index
                    .entries_mut_with_paths_in(&backing)
                    .next()
                    .expect("two entries")
                    .0
                    .mode = gix_index::entry::Mode::FILE_EXECUTABLE;
                index.return_path_backing(backing);
            }
            4 => {
                index
                    .entry_mut_by_path_and_stage("a".into(), Stage::Unconflicted)
                    .expect("entry exists")
                    .mode = gix_index::entry::Mode::FILE_EXECUTABLE;
            }
            5 => {
                let entry = index.entries()[0].clone();
                index.dangerously_push_entry(entry.stat, entry.id, entry.flags, entry.mode, "c".into());
            }
            6 => {
                index.remove_entries(|_, _, entry| {
                    entry.mode = gix_index::entry::Mode::FILE_EXECUTABLE;
                    false
                });
            }
            7 => {
                index.remove_entry_at_index(0);
            }
            8 => {
                index.entries_mut()[0].flags.insert(gix_index::entry::Flags::REMOVE);
            }
            9 => {
                let mut backing = index.take_path_backing();
                backing[0] = b'c';
                index.return_path_backing(backing);
                index.sort_entries();
            }
            _ => unreachable!(),
        }
        assert!(
            index.tree().is_none(),
            "mutation {operation} must discard the cached tree"
        );
        index.write(Default::default(), Default::default(), None)?;
        gix_testtools::git(root, "fsck --cache --no-reflogs")?;
    }
    Ok(())
}

#[test]
fn writing_mutated_entries_matches_git_write_tree() -> gix_testtools::TestResult {
    let dir = gix_testtools::tempfile::TempDir::new()?;
    let root = dir.path();
    gix_testtools::git(root, "init")?;
    std::fs::write(root.join("a"), "first\n")?;
    std::fs::write(root.join("b"), "second\n")?;
    gix_testtools::git(root, "add a b")?;
    let original_tree = gix_testtools::git(root, "write-tree")?;
    let index_path = root.join(".git/index");
    let original = std::fs::read(&index_path)?;
    for operation in 0..3 {
        std::fs::write(&index_path, &original)?;
        let mut index = gix_index::File::at(&index_path, gix_testtools::object_hash(), false, Default::default())?;
        let second_blob_id = index.entries()[1].id;
        match operation {
            0 => {
                index.entries_mut()[0].id = second_blob_id;
                gix_testtools::git(root, &format!("update-index --cacheinfo 100644,{second_blob_id},a"))?;
            }
            1 => {
                index.remove_entries(|_, path, entry| {
                    if path == "a" {
                        entry.mode = gix_index::entry::Mode::FILE_EXECUTABLE;
                    }
                    false
                });
                gix_testtools::git(root, "update-index --chmod=+x a")?;
            }
            2 => {
                index.entries_mut()[0].flags.insert(gix_index::entry::Flags::REMOVE);
                gix_testtools::git(root, "update-index --force-remove a")?;
            }
            _ => unreachable!(),
        }
        let expected_tree = gix_testtools::git(root, "write-tree")?;
        assert_ne!(expected_tree, original_tree, "each edit changes the tree");
        index.write(
            gix_index::write::Options {
                extensions: gix_index::write::Extensions::AllUnconditionally,
                ..Default::default()
            },
            Default::default(),
            None,
        )?;
        assert_eq!(
            gix_testtools::git(root, "write-tree")?,
            expected_tree,
            "mutation {operation} must not reuse the old tree"
        );
        gix_testtools::git(root, "fsck --cache --no-reflogs")?;
    }
    Ok(())
}
