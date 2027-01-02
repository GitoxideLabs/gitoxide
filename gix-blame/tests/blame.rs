use gix_error::Result;
use std::{collections::BTreeMap, path::PathBuf};

use gix_blame::BlameRanges;
use gix_hash::ObjectId;
use gix_object::bstr;

fn fixture_hash_kind() -> gix_hash::Kind {
    gix_testtools::object_hash()
}

struct Baseline<'a> {
    lines: bstr::Lines<'a>,
    filenames: BTreeMap<ObjectId, bstr::BString>,
}

mod baseline {
    use std::{collections::BTreeMap, path::Path};

    use gix_blame::BlameEntry;
    use gix_hash::ObjectId;
    use gix_ref::bstr::ByteSlice;

    use super::{Baseline, fixture_hash_kind};

    // These fields are used by `git` in its porcelain output.
    const HEADER_FIELDS: [&str; 12] = [
        // https://github.com/git/git/blob/6258f68c3c1092c901337895c864073dcdea9213/builtin/blame.c#L256-L280
        "author",
        "author-mail",
        "author-time",
        "author-tz",
        "committer",
        "committer-mail",
        "committer-time",
        "committer-tz",
        "summary",
        "boundary",
        // https://github.com/git/git/blob/6258f68c3c1092c901337895c864073dcdea9213/builtin/blame.c#L239-L248
        "previous",
        "filename",
    ];

    fn is_known_header_field(field: &&str) -> bool {
        HEADER_FIELDS.contains(field)
    }

    impl Baseline<'_> {
        pub fn collect(
            baseline_path: impl AsRef<Path>,
            source_file_name: gix_object::bstr::BString,
        ) -> std::io::Result<Vec<BlameEntry>> {
            Ok(Self::from_porcelain(&std::fs::read(baseline_path)?, source_file_name))
        }

        pub fn from_porcelain(content: &[u8], source_file_name: gix_object::bstr::BString) -> Vec<BlameEntry> {
            let baseline = Baseline {
                lines: content.lines(),
                filenames: BTreeMap::default(),
            };

            baseline
                .map(|entry| {
                    let source_file_name = if entry.source_file_name.as_ref() == Some(&source_file_name) {
                        None
                    } else {
                        entry.source_file_name
                    };

                    BlameEntry {
                        source_file_name,
                        ..entry
                    }
                })
                .collect()
        }
    }

    impl Iterator for Baseline<'_> {
        type Item = BlameEntry;

        fn next(&mut self) -> Option<Self::Item> {
            let mut ranges = None;
            let mut commit_id = fixture_hash_kind().null();
            let mut skip_lines: u32 = 0;
            let mut source_file_name: Option<gix_object::bstr::BString> = None;

            for line in self.lines.by_ref() {
                if line.starts_with(b"\t") {
                    // Each group consists of a header and one or more lines. We break from the
                    // loop, thus returning a `BlameEntry` from `next` once we have seen the number
                    // of lines starting with "\t" as indicated in the group’s header.
                    skip_lines -= 1;

                    if skip_lines == 0 {
                        break;
                    } else {
                        continue;
                    }
                }

                let fields: Vec<&str> = line.to_str().unwrap().split(' ').collect();
                if fields.len() == 4 {
                    // We’re possibly dealing with a group header.
                    // If we can’t parse the first field as an `ObjectId`, we know this is not a
                    // group header, so we continue. This can yield false positives, but for
                    // testing purposes, we don’t bother.
                    commit_id = match ObjectId::from_hex(fields[0].as_bytes()) {
                        Ok(id) => id,
                        Err(_) => continue,
                    };

                    let line_number_in_source_file = fields[1].parse::<u32>().unwrap();
                    let line_number_in_final_file = fields[2].parse::<u32>().unwrap();
                    // The last field indicates the number of lines this group contains info for
                    // (this is not equal to the number of lines in git blame’s porcelain output).
                    let number_of_lines_in_group = fields[3].parse::<u32>().unwrap();

                    skip_lines = number_of_lines_in_group;

                    let source_range =
                        (line_number_in_source_file - 1)..(line_number_in_source_file + number_of_lines_in_group - 1);
                    let blame_range =
                        (line_number_in_final_file - 1)..(line_number_in_final_file + number_of_lines_in_group - 1);
                    assert!(ranges.is_none(), "should not overwrite existing ranges");
                    ranges = Some((blame_range, source_range));
                } else if fields[0] == "filename" {
                    // We need to store `source_file_name` as it is not repeated for subsequent
                    // hunks that have the same `commit_id`.
                    source_file_name = Some(fields[1].into());

                    self.filenames.insert(commit_id, fields[1].into());
                } else if !is_known_header_field(&fields[0]) && ObjectId::from_hex(fields[0].as_bytes()).is_err() {
                    panic!("unexpected line: '{:?}'", line.as_bstr());
                }
            }

            let Some((range_in_blamed_file, range_in_source_file)) = ranges else {
                // No new lines were parsed, so we assume the iterator is finished.
                return None;
            };
            Some(BlameEntry::new(
                range_in_blamed_file,
                range_in_source_file,
                commit_id,
                source_file_name.or_else(|| self.filenames.get(&commit_id).cloned()),
            ))
        }
    }
}

struct Fixture {
    odb: gix_odb::Handle,
    resource_cache: gix_diff::blob::Platform,
    suspect: ObjectId,
}

impl Fixture {
    fn new() -> gix_testtools::Result<Fixture> {
        Self::for_worktree_path(fixture_path()?)
    }

    fn for_worktree_path(worktree_path: PathBuf) -> gix_testtools::Result<Fixture> {
        Self::for_worktree_path_with_drivers(worktree_path, vec![])
    }

    fn for_worktree_path_with_drivers(
        worktree_path: PathBuf,
        drivers: Vec<gix_diff::blob::Driver>,
    ) -> gix_testtools::Result<Fixture> {
        use gix_ref::store::WriteReflog;

        let object_hash = fixture_hash_kind();
        let store = gix_ref::file::Store::at_opts(
            worktree_path.join(".git"),
            object_hash,
            gix_ref::store::init::Options {
                write_reflog: WriteReflog::Disable,
                ..Default::default()
            },
        );
        let odb = gix_odb::at(worktree_path.join(".git/objects"), object_hash)?;

        let mut reference = gix_ref::file::Store::find(&store, "HEAD")?;

        // Needed for `peel_to_id`.
        use gix_ref::file::ReferenceExt;

        let head_id = reference.peel_to_id(&store, &odb)?;

        let git_dir = worktree_path.join(".git");
        let index = gix_index::File::at(git_dir.join("index"), object_hash, false, Default::default())?;
        let stack = gix_worktree::Stack::from_state_and_ignore_case(
            worktree_path.clone(),
            false,
            gix_worktree::stack::State::AttributesAndIgnoreStack {
                attributes: Default::default(),
                ignore: Default::default(),
            },
            &index,
            index.path_backing(),
        );
        let capabilities = gix_fs::Capabilities::probe(&git_dir);
        let resource_cache = gix_diff::blob::Platform::new(
            Default::default(),
            gix_diff::blob::Pipeline::new(
                gix_diff::blob::pipeline::WorktreeRoots {
                    old_root: None,
                    new_root: None,
                },
                gix_filter::Pipeline::new(Default::default(), gix_testtools::object_hash(), Default::default()),
                drivers,
                gix_diff::blob::pipeline::Options {
                    large_file_threshold_bytes: 0,
                    fs: capabilities,
                },
            ),
            gix_diff::blob::pipeline::Mode::ToGit,
            stack,
        );
        Ok(Fixture {
            odb,
            resource_cache,
            suspect: head_id,
        })
    }

    fn blame_file(&mut self, source_file_name: &bstr::BStr, options: gix_blame::Options) -> Result<gix_blame::Outcome> {
        gix_blame::file(
            &self.odb,
            gix_blame::Start::Commit(self.suspect),
            &mut gix_revision::Graph::new(&self.odb, None),
            &mut self.resource_cache,
            source_file_name,
            options,
        )
    }

    fn blame_untracked_changes(
        &mut self,
        source_file_name: &bstr::BStr,
        contents: Vec<u8>,
        options: gix_blame::Options,
    ) -> Result<gix_blame::Outcome> {
        gix_blame::file(
            &self.odb,
            gix_blame::Start::Contents {
                first_suspect: self.suspect,
                contents: contents.into(),
            },
            &mut gix_revision::Graph::new(&self.odb, None),
            &mut self.resource_cache,
            source_file_name,
            options,
        )
    }
}

macro_rules! mktest {
    ($name:ident, $case:expr, $number_of_lines:literal) => {
        #[test]
        fn $name() -> gix_testtools::TestResult {
            let Fixture {
                odb,
                mut resource_cache,
                suspect,
            } = Fixture::new()?;

            let source_file_name: gix_object::bstr::BString = format!("{}.txt", $case).into();

            let lines_blamed = gix_blame::file(
                &odb,
                gix_blame::Start::Commit(suspect),
                &mut gix_revision::Graph::new(&odb, None),
                &mut resource_cache,
                source_file_name.as_ref(),
                gix_blame::Options {
                    diff_algorithm: gix_diff::blob::Algorithm::Histogram,
                    ranges: BlameRanges::default(),
                    since: None,
                    rewrites: Some(gix_diff::Rewrites::default()),
                    debug_track_path: false,
                    boundary_commits: Vec::new(),
                    ignored_revisions: Vec::new(),
                    contents_mode: None,
                },
            )?
            .entries;

            assert_eq!(lines_blamed.len(), $number_of_lines);

            let git_dir = fixture_path()?.join(".git");
            let baseline = Baseline::collect(git_dir.join(format!("{}.baseline", $case)), source_file_name)?;

            assert_eq!(baseline.len(), $number_of_lines);
            pretty_assertions::assert_eq!(lines_blamed, baseline);
            Ok(())
        }
    };
}

mktest!(simple_case, "simple", 4);
mktest!(multiline_hunks, "multiline-hunks", 3);
mktest!(deleted_lines, "deleted-lines", 1);
mktest!(deleted_lines_multiple_hunks, "deleted-lines-multiple-hunks", 2);
mktest!(changed_lines, "changed-lines", 1);
mktest!(
    changed_line_between_unchanged_lines,
    "changed-line-between-unchanged-lines",
    3
);
mktest!(added_lines, "added-lines", 2);
mktest!(added_lines_around, "added-lines-around", 3);
mktest!(switched_lines, "switched-lines", 4);
mktest!(added_line_before_changed_line, "added-line-before-changed-line", 3);
mktest!(same_line_changed_twice, "same-line-changed-twice", 2);
mktest!(coalesce_adjacent_hunks, "coalesce-adjacent-hunks", 1);
mktest!(histogram_trims_common_tail, "histogram-common-tail", 3);

mktest!(sub_directory, "sub-directory/sub-directory", 3);

mktest!(after_rename, "after-rename", 1);
mktest!(after_second_rename, "after-second-rename", 1);
mktest!(after_rewrite, "after-rewrite", 3);
mktest!(
    after_move_to_sub_directory,
    "sub-directory/after-move-to-sub-directory",
    1
);

mktest!(resolved_conflict, "resolved-conflict", 2);
mktest!(file_in_one_chain_of_ancestors, "file-in-one-chain-of-ancestors", 1);
mktest!(
    different_file_in_another_chain_of_ancestors,
    "different-file-in-another-chain-of-ancestors",
    1
);
mktest!(file_only_changed_in_branch, "file-only-changed-in-branch", 2);
mktest!(file_changed_in_two_branches, "file-changed-in-two-branches", 3);
mktest!(
    file_topo_order_different_than_date_order,
    "file-topo-order-different-than-date-order",
    3
);

/// As of 2025-12-07, both algorithms are expected to pass. They use `imara-diff` 0.2 under the
/// hood. One of them failed with `imara-diff` 0.1.
///
/// Context: https://github.com/Byron/gitoxide/pull/1453#issuecomment-2371013904
#[test]
fn diff_algorithm_parity() {
    for (case, diff_algorithm) in [
        ("empty-lines-myers", gix_diff::blob::Algorithm::Myers),
        ("empty-lines-histogram", gix_diff::blob::Algorithm::Histogram),
    ] {
        let Fixture {
            odb,
            mut resource_cache,
            suspect,
        } = Fixture::new().unwrap();

        let source_file_name: gix_object::bstr::BString = format!("{case}.txt").into();

        let lines_blamed = gix_blame::file(
            &odb,
            gix_blame::Start::Commit(suspect),
            &mut gix_revision::Graph::new(&odb, None),
            &mut resource_cache,
            source_file_name.as_ref(),
            gix_blame::Options {
                diff_algorithm,
                ranges: BlameRanges::default(),
                since: None,
                rewrites: Some(gix_diff::Rewrites::default()),
                debug_track_path: false,
                boundary_commits: Vec::new(),
                ignored_revisions: Vec::new(),
                contents_mode: None,
            },
        )
        .unwrap()
        .entries;

        assert_eq!(lines_blamed.len(), 5);

        let git_dir = fixture_path().unwrap().join(".git");
        let baseline = Baseline::collect(git_dir.join(format!("{case}.baseline")), source_file_name).unwrap();

        pretty_assertions::assert_eq!(lines_blamed, baseline, "{case}");
    }
}

#[test]
fn file_that_was_added_in_two_branches() -> gix_testtools::TestResult {
    let worktree_path = gix_testtools::scripted_fixture_read_only("make_blame_two_roots_repo.sh")?;

    let Fixture {
        odb,
        mut resource_cache,
        suspect,
    } = Fixture::for_worktree_path(worktree_path.to_path_buf())?;

    let source_file_name = "file-with-two-roots.txt";
    let lines_blamed = gix_blame::file(
        &odb,
        gix_blame::Start::Commit(suspect),
        &mut gix_revision::Graph::new(&odb, None),
        &mut resource_cache,
        source_file_name.into(),
        gix_blame::Options::default(),
    )?
    .entries;

    assert_eq!(lines_blamed.len(), 4);

    let git_dir = worktree_path.join(".git");
    let baseline = Baseline::collect(git_dir.join("file-with-two-roots.baseline"), source_file_name.into())?;

    pretty_assertions::assert_eq!(lines_blamed, baseline);

    Ok(())
}

#[test]
fn since() -> gix_testtools::TestResult {
    let Fixture {
        odb,
        mut resource_cache,
        suspect,
    } = Fixture::new()?;

    let source_file_name: gix_object::bstr::BString = "simple.txt".into();

    let lines_blamed = gix_blame::file(
        &odb,
        gix_blame::Start::Commit(suspect),
        &mut gix_revision::Graph::new(&odb, None),
        &mut resource_cache,
        source_file_name.as_ref(),
        gix_blame::Options {
            diff_algorithm: gix_diff::blob::Algorithm::Histogram,
            ranges: BlameRanges::default(),
            since: Some(gix_date::parse("2025-01-31", None)?),
            rewrites: Some(gix_diff::Rewrites::default()),
            debug_track_path: false,
            boundary_commits: Vec::new(),
            ignored_revisions: Vec::new(),
            contents_mode: None,
        },
    )?
    .entries;

    assert_eq!(lines_blamed.len(), 1);

    let git_dir = fixture_path()?.join(".git");
    let baseline = Baseline::collect(git_dir.join("simple-since.baseline"), source_file_name)?;

    pretty_assertions::assert_eq!(lines_blamed, baseline);

    Ok(())
}

mod blame_ranges {
    use crate::{Baseline, Fixture, fixture_path};
    use gix_blame::BlameRanges;

    #[test]
    fn line_range() -> gix_testtools::TestResult {
        let Fixture {
            odb,
            mut resource_cache,
            suspect,
        } = Fixture::new()?;

        let source_file_name: gix_object::bstr::BString = "simple.txt".into();

        let lines_blamed = gix_blame::file(
            &odb,
            gix_blame::Start::Commit(suspect),
            &mut gix_revision::Graph::new(&odb, None),
            &mut resource_cache,
            source_file_name.as_ref(),
            gix_blame::Options {
                diff_algorithm: gix_diff::blob::Algorithm::Histogram,
                ranges: BlameRanges::from_one_based_inclusive_range(1..=2).unwrap(),
                since: None,
                rewrites: Some(gix_diff::Rewrites::default()),
                debug_track_path: false,
                boundary_commits: Vec::new(),
                ignored_revisions: Vec::new(),
                contents_mode: None,
            },
        )?
        .entries;

        assert_eq!(lines_blamed.len(), 2);

        let git_dir = fixture_path()?.join(".git");
        let baseline = Baseline::collect(git_dir.join("simple-lines-1-2.baseline"), source_file_name)?;

        pretty_assertions::assert_eq!(lines_blamed, baseline);

        Ok(())
    }

    #[test]
    fn multiple_ranges_using_add_range() -> gix_testtools::TestResult {
        let Fixture {
            odb,
            mut resource_cache,
            suspect,
        } = Fixture::new()?;

        let ranges = BlameRanges::from_one_based_inclusive_ranges(vec![
            1..=2, // Lines 1-2
            1..=1, // Duplicate range, should be ignored
            4..=4, // Line 4
        ])
        .unwrap();

        let source_file_name: gix_object::bstr::BString = "simple.txt".into();

        let lines_blamed = gix_blame::file(
            &odb,
            gix_blame::Start::Commit(suspect),
            &mut gix_revision::Graph::new(&odb, None),
            &mut resource_cache,
            source_file_name.as_ref(),
            gix_blame::Options {
                diff_algorithm: gix_diff::blob::Algorithm::Histogram,
                ranges,
                since: None,
                rewrites: None,
                debug_track_path: false,
                boundary_commits: Vec::new(),
                ignored_revisions: Vec::new(),
                contents_mode: None,
            },
        )?
        .entries;

        assert_eq!(lines_blamed.len(), 3); // Should have 3 lines total (2 from first range + 1 from second range)

        let git_dir = fixture_path()?.join(".git");
        let baseline = Baseline::collect(
            git_dir.join("simple-lines-multiple-1-2-and-4.baseline"),
            source_file_name,
        )?;

        pretty_assertions::assert_eq!(lines_blamed, baseline);

        Ok(())
    }

    #[test]
    fn multiple_ranges_using_from_ranges() -> gix_testtools::TestResult {
        let Fixture {
            odb,
            mut resource_cache,
            suspect,
        } = Fixture::new()?;

        let ranges = BlameRanges::from_one_based_inclusive_ranges(vec![1..=2, 1..=1, 4..=4]).unwrap();

        let source_file_name: gix_object::bstr::BString = "simple.txt".into();

        let lines_blamed = gix_blame::file(
            &odb,
            gix_blame::Start::Commit(suspect),
            &mut gix_revision::Graph::new(&odb, None),
            &mut resource_cache,
            source_file_name.as_ref(),
            gix_blame::Options {
                diff_algorithm: gix_diff::blob::Algorithm::Histogram,
                ranges,
                since: None,
                rewrites: None,
                debug_track_path: false,
                boundary_commits: Vec::new(),
                ignored_revisions: Vec::new(),
                contents_mode: None,
            },
        )?
        .entries;

        assert_eq!(lines_blamed.len(), 3); // Should have 3 lines total (2 from first range + 1 from second range)

        let git_dir = fixture_path()?.join(".git");
        let baseline = Baseline::collect(
            git_dir.join("simple-lines-multiple-1-2-and-4.baseline"),
            source_file_name,
        )?;

        pretty_assertions::assert_eq!(lines_blamed, baseline);

        Ok(())
    }
}

mod rename_tracking {
    use gix_blame::BlameRanges;

    use crate::{Baseline, Fixture};

    #[test]
    fn historical_paths_are_used_for_diff_resources_and_hunk_boundaries() -> gix_error::TestResult {
        let worktree = gix_testtools::scripted_fixture_read_only("make_blame_historical_paths.sh")?;
        for (path, expected_paths) in [
            ("combined", None),
            ("mixed", None),
            ("final-edit", Some(("edited", "edited"))),
            ("final-rename", Some(("original", "intermediate"))),
        ] {
            let mut fixture = Fixture::for_worktree_path(worktree.clone())?;
            let outcome = fixture.blame_file(
                path.into(),
                gix_blame::Options {
                    rewrites: Some(Default::default()),
                    ..Default::default()
                },
            )?;
            let baseline = Baseline::collect(worktree.join(format!(".git/{path}.baseline")), path.into())?;
            pretty_assertions::assert_eq!(outcome.entries, baseline, "git blame --porcelain HEAD -- {path}");
            if let Some((old, new)) = expected_paths {
                let (before, after) = fixture
                    .resource_cache
                    .resources()
                    .expect("the oldest comparison has two blobs");
                assert_eq!(before.rela_path, old, "parent path for {path}");
                assert_eq!(after.rela_path, new, "historical destination for {path}");
            } else {
                let expected = std::fs::read_to_string(worktree.join(format!(".git/{path}.previous")))?;
                let actual: Vec<_> = outcome
                    .entries
                    .iter()
                    .map(|entry| {
                        outcome
                            .previous_revision(entry)
                            .map(|prev| format!("{} {}", prev.commit_id, prev.path))
                            .unwrap_or_default()
                    })
                    .collect();
                assert_eq!(
                    actual,
                    expected.lines().collect::<Vec<_>>(),
                    "previous revisions for {path}"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn source_file_name_is_tracked_per_hunk() -> gix_testtools::TestResult {
        let worktree_path = gix_testtools::scripted_fixture_read_only("make_blame_rename_tracking_repo.sh")?;

        let Fixture {
            odb,
            mut resource_cache,
            suspect,
        } = Fixture::for_worktree_path(worktree_path.to_path_buf())?;

        let source_file_name = "after-rename.txt";
        let lines_blamed = gix_blame::file(
            &odb,
            gix_blame::Start::Commit(suspect),
            &mut gix_revision::Graph::new(&odb, None),
            &mut resource_cache,
            source_file_name.into(),
            gix_blame::Options {
                diff_algorithm: gix_diff::blob::Algorithm::Histogram,
                ranges: BlameRanges::default(),
                since: None,
                rewrites: Some(gix_diff::Rewrites::default()),
                debug_track_path: false,
                boundary_commits: Vec::new(),
                ignored_revisions: Vec::new(),
                contents_mode: None,
            },
        )?
        .entries;

        assert_eq!(lines_blamed.len(), 3);

        let git_dir = worktree_path.join(".git");
        let baseline = Baseline::collect(git_dir.join("after-rename.baseline"), source_file_name.into())?;

        pretty_assertions::assert_eq!(lines_blamed, baseline);

        Ok(())
    }

    #[test]
    fn rename_and_change_in_merge_commit() -> gix_testtools::TestResult {
        let worktree_path = gix_testtools::scripted_fixture_read_only("make_blame_rename_tracking_repo.sh")?;

        let mut fixture = Fixture::for_worktree_path(worktree_path.to_path_buf())?;
        let source_file_name = "change-and-renamed.txt";

        let lines_blamed = fixture
            .blame_file(
                source_file_name.into(),
                gix_blame::Options {
                    diff_algorithm: gix_diff::blob::Algorithm::Histogram,
                    ranges: BlameRanges::default(),
                    since: None,
                    rewrites: Some(gix_diff::Rewrites::default()),
                    debug_track_path: false,
                    boundary_commits: Vec::new(),
                    ignored_revisions: Vec::new(),
                    contents_mode: None,
                },
            )?
            .entries;

        assert_eq!(lines_blamed.len(), 4);

        let git_dir = worktree_path.join(".git");
        let baseline = Baseline::collect(git_dir.join("change-and-renamed.baseline"), source_file_name.into())?;

        pretty_assertions::assert_eq!(lines_blamed, baseline);

        Ok(())
    }
}

mod untracked_changes {
    use gix_blame::BlameRanges;

    use crate::{Baseline, Fixture};

    #[test]
    fn untracked_lines() -> gix_testtools::TestResult {
        let worktree_path = gix_testtools::scripted_fixture_read_only("make_blame_repo.sh")?;

        let mut fixture = Fixture::for_worktree_path(worktree_path.to_path_buf())?;
        let source_file_name = "untracked-lines.txt";
        let contents = std::fs::read(worktree_path.join(source_file_name))?;

        let lines_blamed = fixture
            .blame_untracked_changes(
                source_file_name.into(),
                contents,
                gix_blame::Options {
                    diff_algorithm: gix_diff::blob::Algorithm::Histogram,
                    ranges: BlameRanges::default(),
                    since: None,
                    rewrites: Some(gix_diff::Rewrites::default()),
                    debug_track_path: false,
                    boundary_commits: Vec::new(),
                    ignored_revisions: Vec::new(),
                    contents_mode: None,
                },
            )?
            .entries;

        assert_eq!(lines_blamed.len(), 2);

        let git_dir = worktree_path.join(".git");
        let baseline = Baseline::collect(git_dir.join("untracked-lines.baseline"), source_file_name.into())?;

        pretty_assertions::assert_eq!(lines_blamed, baseline);

        Ok(())
    }

    #[test]
    fn untracked_file() -> gix_testtools::TestResult {
        let worktree_path = gix_testtools::scripted_fixture_read_only("make_blame_repo.sh")?;

        let mut fixture = Fixture::for_worktree_path(worktree_path.to_path_buf())?;
        let source_file_name = "untracked-file.txt";
        let contents = std::fs::read(worktree_path.join(source_file_name))?;

        let lines_blamed = fixture
            .blame_untracked_changes(
                source_file_name.into(),
                contents,
                gix_blame::Options {
                    diff_algorithm: gix_diff::blob::Algorithm::Histogram,
                    ranges: BlameRanges::default(),
                    since: None,
                    rewrites: Some(gix_diff::Rewrites::default()),
                    debug_track_path: false,
                    boundary_commits: Vec::new(),
                    ignored_revisions: Vec::new(),
                    contents_mode: None,
                },
            )?
            .entries;

        assert_eq!(lines_blamed.len(), 1);

        let git_dir = worktree_path.join(".git");
        let baseline = Baseline::collect(git_dir.join("untracked-file.baseline"), source_file_name.into())?;

        pretty_assertions::assert_eq!(lines_blamed, baseline);

        Ok(())
    }

    #[test]
    fn untracked_lines_with_ranges() -> gix_testtools::TestResult {
        let worktree_path = gix_testtools::scripted_fixture_read_only("make_blame_repo.sh")?;

        let mut fixture = Fixture::for_worktree_path(worktree_path.to_path_buf())?;
        let source_file_name = "untracked-lines.txt";
        let contents = std::fs::read(worktree_path.join(source_file_name))?;

        let lines_blamed = fixture
            .blame_untracked_changes(
                source_file_name.into(),
                contents,
                gix_blame::Options {
                    diff_algorithm: gix_diff::blob::Algorithm::Histogram,
                    ranges: BlameRanges::from_one_based_inclusive_range(3..=7).unwrap(),
                    since: None,
                    rewrites: Some(gix_diff::Rewrites::default()),
                    debug_track_path: false,
                    boundary_commits: Vec::new(),
                    ignored_revisions: Vec::new(),
                    contents_mode: None,
                },
            )?
            .entries;

        assert_eq!(lines_blamed.len(), 2);

        let git_dir = worktree_path.join(".git");
        let baseline = Baseline::collect(git_dir.join("untracked-lines-ranges.baseline"), source_file_name.into())?;

        pretty_assertions::assert_eq!(lines_blamed, baseline);

        Ok(())
    }
}

mod diff_resources {
    use gix_diff::blob::{
        Algorithm, Driver,
        pipeline::Mode,
        platform::prepare_diff::{Operation, TextChange},
    };

    use crate::{Baseline, Fixture};

    #[test]
    fn binary_comparisons_blame_original_bytes() -> gix_error::TestResult {
        let worktree_path = gix_testtools::scripted_fixture_read_only("make_blame_diff_resources_repo.sh")?;
        for path in ["old-binary.txt", "new-binary.txt", "both-binary.txt"] {
            let mut fixture = Fixture::for_worktree_path(worktree_path.clone())?;
            let outcome = fixture.blame_file(path.into(), Default::default())?;
            assert_eq!(
                outcome.blob,
                std::fs::read(worktree_path.join(path))?,
                "blame returns the original bytes of {path}"
            );
            let oracle = gix_testtools::git(&worktree_path, &format!("blame --porcelain -- {path}"))?;
            assert_eq!(
                outcome.entries,
                Baseline::from_porcelain(oracle.as_bytes(), path.into()),
                "blame attributes binary lines like Git for {path}"
            );
        }
        Ok(())
    }

    #[test]
    fn missing_comparison_resources_are_rejected() -> gix_error::TestResult {
        let worktree_path = gix_testtools::scripted_fixture_read_only("make_blame_diff_resources_repo.sh")?;
        for (old_missing, new_missing) in [(true, false), (false, true), (true, true)] {
            let mut fixture = Fixture::for_worktree_path(worktree_path.clone())?;
            // The committed blobs exist, but these worktree overrides deliberately have no file.
            fixture.resource_cache.filter.roots.old_root = old_missing.then(|| worktree_path.join("missing"));
            fixture.resource_cache.filter.roots.new_root = new_missing.then(|| worktree_path.join("missing"));
            let err = fixture
                .blame_file("text.txt".into(), Default::default())
                .expect_err("missing diff resources must not be replaced with empty text");
            let message = err.to_string();
            assert!(
                message.contains("both diff resources must exist"),
                "missing resources require an explicit error (old: {old_missing}, new: {new_missing}): {err}"
            );
            assert!(
                message.contains("text.txt"),
                "the error identifies the file to blame: {err}"
            );
        }
        Ok(())
    }

    #[test]
    fn empty_text_is_not_a_missing_resource() -> gix_error::TestResult {
        let worktree_path = gix_testtools::scripted_fixture_read_only("make_blame_diff_resources_repo.sh")?;
        let mut fixture = Fixture::for_worktree_path(worktree_path.clone())?;
        let outcome = fixture.blame_file("empty-before.txt".into(), Default::default())?;
        let baseline = Baseline::collect(
            worktree_path.join(".git/empty-before.baseline"),
            "empty-before.txt".into(),
        )?;
        assert_eq!(
            outcome.entries, baseline,
            "an existing empty blob remains a valid text input"
        );
        assert_eq!(
            outcome.statistics.blobs_diffed, 1,
            "the empty parent blob is actually compared"
        );
        Ok(())
    }

    #[test]
    fn external_diff_configuration_still_uses_blames_algorithm() -> gix_error::TestResult {
        let worktree_path = gix_testtools::scripted_fixture_read_only("make_blame_diff_resources_repo.sh")?;
        let baseline = Baseline::collect(worktree_path.join(".git/text.baseline"), "text.txt".into())?;
        for diff_algorithm in [Algorithm::Myers, Algorithm::Histogram] {
            let mut fixture = Fixture::for_worktree_path_with_drivers(
                worktree_path.clone(),
                vec![Driver {
                    name: "custom".into(),
                    command: Some("false".into()),
                    algorithm: Some(Algorithm::MyersMinimal),
                    ..Default::default()
                }],
            )?;
            fixture
                .resource_cache
                .options
                .skip_internal_diff_if_external_is_configured = true;
            let outcome = fixture.blame_file(
                "text.txt".into(),
                gix_blame::Options {
                    diff_algorithm,
                    ..Default::default()
                },
            )?;
            assert_eq!(
                outcome.entries, baseline,
                "blame computes its own diff despite an external command"
            );
            assert_eq!(
                outcome.statistics.blobs_diffed, 1,
                "the configured comparison is exercised"
            );
            assert!(
                matches!(
                    fixture.resource_cache.prepare_diff()?.operation,
                    Operation::ExternalCommand {
                        change: TextChange::Modification(_),
                        ..
                    }
                ),
                "the driver actually requests an external diff with a validated text pair"
            );
        }
        Ok(())
    }

    #[test]
    fn text_converted_comparisons_match_git() -> gix_error::TestResult {
        let worktree_path = gix_testtools::scripted_fixture_read_only("make_blame_diff_resources_repo.sh")?;
        // Removing the unchanged first line would attribute the raw "stable" line to the latest commit.
        for (command, expected_blob) in [("sed '1d'", b"new\n".as_slice()), ("cat", b"stable\nnew\n")] {
            let mut fixture = Fixture::for_worktree_path_with_drivers(
                worktree_path.clone(),
                vec![Driver {
                    name: "custom".into(),
                    is_binary: Some(true),
                    binary_to_text_command: Some(command.into()),
                    ..Default::default()
                }],
            )?;
            fixture.resource_cache.filter_mode = Mode::ToGitUnlessBinaryToTextIsPresent;
            let outcome = fixture.blame_file("text.txt".into(), Default::default())?;
            assert_eq!(outcome.blob, expected_blob, "blame returns the converted bytes");
            let oracle = gix_testtools::git_command(&worktree_path)
                .args([
                    "-c",
                    &format!("diff.custom.textconv={command}"),
                    "blame",
                    "--porcelain",
                    "--",
                    "text.txt",
                ])
                .output()?;
            assert!(oracle.status.success(), "Git blame succeeds: {oracle:?}");
            assert_eq!(
                outcome.entries,
                Baseline::from_porcelain(&oracle.stdout, "text.txt".into()),
                "converted line attribution matches Git for {command}"
            );
            assert!(
                matches!(
                    fixture.resource_cache.prepare_diff()?.operation,
                    Operation::InternalDiff {
                        change: TextChange::Modification(pair),
                        ..
                    } if pair.before().is_derived() && pair.after().is_derived()
                ),
                "both diff inputs actually passed through text conversion"
            );
        }
        Ok(())
    }
}

mod symlinks {
    use gix_blame::BlameRanges;

    use crate::{Baseline, Fixture};

    fn run_test(source_file_name: &str, baseline_name: &str) -> gix_testtools::TestResult {
        let worktree_path = gix_testtools::scripted_fixture_read_only("make_blame_symlinks_repo.sh")?;
        let mut fixture = Fixture::for_worktree_path(worktree_path.to_path_buf())?;

        let lines_blamed = fixture
            .blame_file(
                source_file_name.into(),
                gix_blame::Options {
                    diff_algorithm: gix_diff::blob::Algorithm::Histogram,
                    ranges: BlameRanges::default(),
                    since: None,
                    rewrites: Some(gix_diff::Rewrites::default()),
                    debug_track_path: false,
                    boundary_commits: Vec::new(),
                    ignored_revisions: Vec::new(),
                    contents_mode: None,
                },
            )?
            .entries;

        assert_eq!(lines_blamed.len(), 1);

        let git_dir = worktree_path.join(".git");
        let baseline = Baseline::collect(git_dir.join(baseline_name), source_file_name.into())?;

        pretty_assertions::assert_eq!(lines_blamed, baseline);

        Ok(())
    }

    #[test]
    fn lines_added_to_file_targeted_by_symlink() -> gix_testtools::TestResult {
        run_test("symlink", "symlink.baseline")
    }

    #[test]
    fn symlink_changing_target() -> gix_testtools::TestResult {
        run_test("symlink-changing-target", "symlink-changing-target.baseline")
    }

    #[test]
    fn symlink_renamed() -> gix_testtools::TestResult {
        run_test("symlink-after-rename", "symlink-renamed.baseline")
    }

    #[test]
    fn file_becomes_symlink() -> gix_testtools::TestResult {
        run_test("file-then-symlink", "file-becomes-symlink.baseline")
    }

    #[test]
    fn symlink_becomes_file() -> gix_testtools::TestResult {
        run_test("symlink-then-file", "symlink-becomes-file.baseline")
    }
}

fn fixture_path() -> gix_testtools::Result<PathBuf> {
    gix_testtools::scripted_fixture_read_only("make_blame_repo.sh")
}
