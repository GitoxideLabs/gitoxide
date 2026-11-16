use std::{ops::ControlFlow, path::Path};

use bstr::ByteSlice;
use gix_diff::{blob::pipeline::WorktreeRoots, rewrites::CopySource};
use gix_status::{
    index_as_worktree::{Change, EntryStatus, traits::FastEq},
    index_as_worktree_with_renames,
    index_as_worktree_with_renames::{Context, DirwalkContext, Entry, Options, Outcome, Recorder, Sorting, Summary},
};
use pretty_assertions::assert_eq;

use crate::fixture_path;

#[test]
fn gitlink_type_changes_are_not_also_untracked() -> gix_testtools::TestResult {
    for (name, worktree_mode) in [
        ("type-change", gix_index::entry::Mode::FILE),
        ("type-change-unconfigured-file", gix_index::entry::Mode::FILE),
        ("type-change-unconfigured-symlink", gix_index::entry::Mode::SYMLINK),
    ] {
        let git_dir = fixture_path("status_submodule").join(name).join(".git");
        if worktree_mode == gix_index::entry::Mode::SYMLINK && git_dir.join("symlinks-unavailable").is_file() {
            continue;
        }
        if worktree_mode == gix_index::entry::Mode::FILE {
            assert_eq!(
                std::fs::read_to_string(git_dir.join("status.baseline"))?,
                " T m1\n",
                "Git reports only a type change for {name}"
            );
        }
        assert_eq!(
            std::fs::read_to_string(git_dir.join("untracked.baseline"))?,
            "",
            "Git does not list the replaced gitlink as untracked for {name}"
        );
        fixture_filtered_detailed(
            "status_submodule.sh",
            name,
            &[],
            &[Expectation::Modification {
                rela_path: "m1",
                status: Change::Type { worktree_mode }.into(),
            }],
            None,
            Some(Default::default()),
            Fixture::ReadOnly,
        );
    }
    Ok(())
}

#[test]
fn changed_and_untracked_and_renamed() {
    let expectations_with_dirwalk = [
        // A deleted source can supply copies; its last destination is the rename.
        Expectation::Rewrite {
            source_rela_path: "dir/content",
            dest_rela_path: "content-copy",
            dest_dirwalk_status: gix_dir::entry::Status::Untracked,
            similarity: None,
            copy: true,
        },
        Expectation::Rewrite {
            source_rela_path: "dir/content",
            dest_rela_path: "content-copy-with-rewrite",
            dest_dirwalk_status: gix_dir::entry::Status::Untracked,
            similarity: gix_diff::rewrites::Similarity::from_score(40_000),
            copy: true,
        },
        Expectation::Rewrite {
            source_rela_path: "dir/content2",
            dest_rela_path: "content-with-rewrite",
            dest_dirwalk_status: gix_dir::entry::Status::Untracked,
            similarity: gix_diff::rewrites::Similarity::from_score(43_200),
            copy: false,
        },
        Expectation::Rewrite {
            source_rela_path: "empty",
            dest_rela_path: "dir/untracked",
            dest_dirwalk_status: gix_dir::entry::Status::Untracked,
            similarity: None,
            copy: true,
        },
        Expectation::Rewrite {
            source_rela_path: "dir/content",
            dest_rela_path: "plainly-renamed-content",
            dest_dirwalk_status: gix_dir::entry::Status::Untracked,
            similarity: None,
            copy: false,
        },
        Expectation::Rewrite {
            source_rela_path: "executable",
            dest_rela_path: "rewritten-executable",
            dest_dirwalk_status: gix_dir::entry::Status::Untracked,
            similarity: gix_diff::rewrites::Similarity::from_score(32_000),
            copy: false,
        },
        Expectation::Rewrite {
            source_rela_path: "empty",
            dest_rela_path: "untracked",
            dest_dirwalk_status: gix_dir::entry::Status::Untracked,
            similarity: None,
            copy: true,
        },
    ];
    let rewrites = gix_diff::Rewrites {
        copies: Some(gix_diff::rewrites::Copies {
            source: CopySource::FromSetOfModifiedFiles,
            percentage: Some(0.3),
        }),
        percentage: Some(0.3),
        limit: 0,
        track_empty: true,
    };
    let out = fixture_filtered_detailed(
        "status_many.sh",
        "changed-and-untracked-and-renamed",
        &[],
        &expectations_with_dirwalk,
        Some(rewrites),
        Some(Default::default()),
        Fixture::ReadOnlyNeedsArchive,
    );
    assert_eq!(
        out.rewrites,
        Some(gix_diff::rewrites::Outcome {
            options: rewrites,
            num_similarity_checks: 12,
            num_similarity_checks_skipped_for_rename_tracking_due_to_limit: 0,
            num_similarity_checks_skipped_for_copy_tracking_due_to_limit: 0,
        })
    );
}

#[test]
#[cfg(unix)]
fn nonfile_untracked_are_not_visible() {
    fixture_filtered_detailed(
        "status_nonfile.sh",
        "untracked",
        &[],
        &[],
        None,
        Some(Default::default()),
        Fixture::ReadOnly,
    );
}

#[test]
#[cfg(unix)]
fn tracked_changed_to_non_file() {
    fixture_filtered_detailed(
        "status_nonfile.sh",
        "tracked-swapped",
        &[],
        &[Expectation::Modification {
            rela_path: "file",
            status: Change::Type {
                worktree_mode: gix_index::entry::Mode::FILE,
            }
            .into(),
        }],
        None,
        Some(Default::default()),
        Fixture::ReadOnly,
    );
}

#[test]
fn changed_and_untracked() {
    let out = fixture_filtered_detailed(
        "status_many.sh",
        "changed-and-untracked",
        &[],
        &[Expectation::Modification {
            rela_path: "executable",
            status: EntryStatus::Change(Change::Modification {
                executable_bit_changed: false,
                content_change: Some(()),
                set_entry_stat_size_zero: false,
            }),
        }],
        None,
        None,
        Fixture::ReadOnly,
    );
    assert_eq!(out.tracked_file_modification.entries_processed, 4);
    assert_eq!(
        out.dirwalk, None,
        "we didn't configure the dirwalk, so it's just like a modification check"
    );
    assert_eq!(out.rewrites, None, "rewrite checking isn't configured either");

    let expectations_with_dirwalk = [
        Expectation::DirwalkEntry {
            rela_path: "dir/untracked",
            status: gix_dir::entry::Status::Untracked,
            disk_kind: Some(gix_dir::entry::Kind::File),
        },
        Expectation::Modification {
            rela_path: "executable",
            status: EntryStatus::Change(Change::Modification {
                executable_bit_changed: false,
                content_change: Some(()),
                set_entry_stat_size_zero: false,
            }),
        },
        Expectation::DirwalkEntry {
            rela_path: "untracked",
            status: gix_dir::entry::Status::Untracked,
            disk_kind: Some(gix_dir::entry::Kind::File),
        },
    ];
    let out = fixture_filtered_detailed(
        "status_many.sh",
        "changed-and-untracked",
        &[],
        &expectations_with_dirwalk,
        None,
        Some(gix_dir::walk::Options::default()),
        Fixture::ReadOnly,
    );

    let dirwalk = out.dirwalk.expect("configured thus has output");
    assert_eq!(
        dirwalk,
        gix_dir::walk::Outcome {
            read_dir_calls: 3,
            read_dir_errors: 0,
            returned_entries: 2,
            seen_entries: 8,
        }
    );
    assert_eq!(out.rewrites, None, "rewrites are still not configured");

    let out = fixture_filtered_detailed(
        "status_many.sh",
        "changed-and-untracked",
        &[],
        &expectations_with_dirwalk,
        Some(Default::default()),
        Some(gix_dir::walk::Options::default()),
        Fixture::ReadOnly,
    );

    let rewrites = out.rewrites.expect("configured thus has output");
    assert_eq!(
        rewrites,
        gix_diff::rewrites::Outcome::default(),
        "there actually is no candidates pairs as there are no deletions"
    );
}

const CLEAN_FILTER_FIXTURE: &str = "status_clean_filter.sh";

fn configure_clean_filter(context: &mut Context<'_>, command: Option<&str>, working_dir: &Path) {
    let filter = &mut context.resource_cache.filter.worktree_filter;
    filter.set_fail_on_clean_filter_error(true);
    if let Some(command) = command {
        filter.driver_state_mut().context.worktree_dir = Some(working_dir.to_owned());
        filter.options_mut().drivers.push(gix_filter::Driver {
            name: "demo".into(),
            clean: Some(command.into()),
            smudge: None,
            process: None,
            required: false,
        });
    }
}

#[test]
fn strict_clean_filters_control_tracked_comparison_and_rewrite_candidates() -> gix_error::TestResult {
    use gix_filter::driver::apply::CleanFilterError;

    for (command, succeeds) in [
        (Some("sed 's/^worktree://'"), true),
        (None, false),
        (Some("cat >/dev/null; exit 7"), false),
    ] {
        for rewrites in [None, Some(Default::default())] {
            with_sorted_fixture(
                CLEAN_FILTER_FIXTURE,
                "",
                &[],
                rewrites,
                Some(Default::default()),
                Fixture::ReadOnly,
                |index, worktree, objects, mut context, options| -> gix_error::TestResult {
                    configure_clean_filter(&mut context, command, worktree);
                    let mut visitor = EntryErrorRecorder {
                        recover: true,
                        ..Default::default()
                    };
                    index_as_worktree_with_renames(
                        index,
                        worktree,
                        &mut visitor,
                        FastEq,
                        crate::index_as_worktree::SubmoduleStatusMock { dirty: false },
                        objects,
                        &mut gix_utils::progress::Discard,
                        context,
                        || false,
                        options,
                    )?;

                    let records = &visitor.recorder.records;
                    assert_eq!(
                        records.iter().any(|entry| matches!(entry, Entry::Modification { rela_path, status: EntryStatus::NeedsUpdate(_), .. } if *rela_path == "tracked.filtered")),
                        succeeds,
                        "only successful cleaning makes the differently sized tracked file eligible for a stat update"
                    );
                    let changes: Vec<_> = records
                        .iter()
                        .filter_map(|entry| {
                            let summary = entry.summary()?;
                            let path = entry.destination_rela_path().to_str().expect("fixture paths are UTF-8");
                            Some((path, summary))
                        })
                        .collect();
                    let expected: &[_] = match (rewrites.is_some(), succeeds) {
                        (false, _) => &[
                            ("candidate.filtered", Summary::Added),
                            ("sibling", Summary::Modified),
                            ("source", Summary::Removed),
                        ],
                        (true, true) => &[("candidate.filtered", Summary::Renamed), ("sibling", Summary::Modified)],
                        (true, false) => &[("sibling", Summary::Modified), ("source", Summary::Removed)],
                    };
                    assert_eq!(
                        changes, expected,
                        "an untracked file is only cleaned for rewrite detection, and unrelated changes are still reported"
                    );

                    let mut failed_paths = Vec::new();
                    for err in &visitor.failures {
                        let entry = err
                            .error()
                            .downcast_ref::<gix_status::EntryError>()
                            .expect("the failure is local to one entry");
                        assert_eq!(
                            entry.operation, "apply clean filter",
                            "the entry error identifies the failed operation"
                        );
                        let cause = err
                            .downcast_any_ref::<CleanFilterError>()
                            .expect("the filter failure is retained");
                        assert_eq!(cause.name, "demo", "the failure identifies the selected filter");
                        failed_paths.push(entry.path.strip_prefix(worktree)?);
                    }
                    failed_paths.sort_unstable();
                    let expected: &[_] = match (rewrites.is_some(), succeeds) {
                        (_, true) => &[],
                        (false, false) => &[Path::new("tracked.filtered")],
                        (true, false) => &[Path::new("candidate.filtered"), Path::new("tracked.filtered")],
                    };
                    assert_eq!(
                        failed_paths, expected,
                        "each failed comparison yields one entry error (driver={command:?}, rewrites={rewrites:?})"
                    );
                    Ok(())
                },
            )?;
        }
    }
    Ok(())
}

#[test]
fn cancellation_retains_in_flight_clean_filter_failure() -> gix_error::TestResult {
    use gix_filter::driver::apply::CleanFilterError;

    for (path, rewrites) in [
        ("tracked.filtered", None),
        ("candidate.filtered", Some(Default::default())),
    ] {
        let filter_dir = gix_testtools::tempfile::tempdir()?;
        let started = filter_dir.path().join("started");
        let err = with_sorted_fixture(
            CLEAN_FILTER_FIXTURE,
            "",
            &[path],
            rewrites,
            Some(Default::default()),
            Fixture::ReadOnly,
            |index, worktree, objects, mut context, options| {
                // The filter requests cancellation before it fails, without a racing test thread.
                configure_clean_filter(
                    &mut context,
                    Some("cat >/dev/null; : >started; exit 7"),
                    filter_dir.path(),
                );
                let mut visitor = EntryErrorRecorder {
                    recover: true,
                    ..Default::default()
                };
                let result = index_as_worktree_with_renames(
                    index,
                    worktree,
                    &mut visitor,
                    FastEq,
                    crate::index_as_worktree::SubmoduleStatusMock { dirty: false },
                    objects,
                    &mut gix_utils::progress::Discard,
                    context,
                    || started.is_file(),
                    options,
                );
                assert!(
                    visitor.failures.is_empty(),
                    "cancellation is not delivered as a recoverable entry error for {path}"
                );
                result
            },
        )
        .expect_err("a filter failure during cancellation terminates the scan");
        assert_eq!(
            err.error()
                .downcast_ref::<gix_error::Message>()
                .and_then(|msg| msg.class),
            Some(gix_error::Class::Cancelled),
            "cancellation is the root error while filtering {path}: {err:?}"
        );
        let cause = err
            .downcast_any_ref::<CleanFilterError>()
            .expect("cancellation retains the in-flight filter failure");
        assert_eq!(cause.name, "demo", "the cause identifies the failing filter for {path}");
    }
    Ok(())
}

#[test]
fn cancelled_rewrite_scan_retains_tracked_file_failure() -> gix_testtools::TestResult {
    use std::sync::atomic::{AtomicBool, Ordering};

    use gix_error::{bail, message};
    use gix_status::index_as_worktree::traits::{CompareBlobs, ReadData};

    #[derive(Clone)]
    struct CancelAndFail<'a> {
        interrupt: &'a AtomicBool,
        panics: bool,
    }

    impl CompareBlobs for CancelAndFail<'_> {
        type Output = ();

        fn compare_blobs<'a, 'b>(
            &mut self,
            _: &gix_index::Entry,
            _: u64,
            _: impl ReadData<'a>,
            _: &mut Vec<u8>,
        ) -> gix_error::Result<Option<()>> {
            self.interrupt.store(true, Ordering::Relaxed);
            if self.panics {
                panic!("tracked file comparison panicked");
            }
            bail!(message("tracked file comparison failed"));
        }
    }

    for (panics, expected) in [
        (false, "tracked file comparison failed"),
        (
            true,
            "Tracked-file status worker panicked: tracked file comparison panicked",
        ),
    ] {
        let err = with_sorted_fixture(
            "status_many.sh",
            "changed-and-untracked",
            &["executable"],
            Some(Default::default()),
            None,
            Fixture::ReadOnly,
            |index, worktree, objects, context, mut options| {
                let interrupt = AtomicBool::new(false);
                // Panic in the status worker itself rather than in one of its chunk workers.
                options.tracked_file_modifications.thread_limit = Some(1);
                index_as_worktree_with_renames(
                    index,
                    worktree,
                    &mut Recorder::default(),
                    CancelAndFail {
                        interrupt: &interrupt,
                        panics,
                    },
                    crate::index_as_worktree::SubmoduleStatusMock { dirty: false },
                    objects,
                    &mut gix_utils::progress::Discard,
                    context,
                    || interrupt.load(Ordering::Relaxed),
                    options,
                )
            },
        )
        .expect_err("the tracked file comparison requested cancellation and failed");
        assert_eq!(
            err.error()
                .downcast_ref::<gix_error::Message>()
                .and_then(|msg| msg.class),
            Some(gix_error::Class::Cancelled),
            "cancellation is the root error: {err:?}"
        );
        assert!(
            err.iter_errors().any(|cause| cause.to_string() == expected),
            "cancellation retains the tracked file worker failure: {err:?}"
        );
    }
    Ok(())
}

#[test]
fn visitor_can_stop_streamed_and_sorted_emission() {
    struct StopAfterFirst(usize);

    impl<'index> index_as_worktree_with_renames::VisitEntry<'index> for StopAfterFirst {
        type ContentChange = ();
        type SubmoduleStatus = ();

        fn visit_entry(&mut self, _: Entry<'index, (), ()>) -> ControlFlow<()> {
            self.0 += 1;
            ControlFlow::Break(())
        }
    }

    for rewrites in [None, Some(Default::default())] {
        for sorting in [None, Some(Sorting::ByPathCaseSensitive)] {
            with_sorted_fixture(
                "status_many.sh",
                "changed-and-untracked",
                &[],
                rewrites,
                Some(Default::default()),
                Fixture::ReadOnly,
                |index, worktree, objects, context, mut options| {
                    let mut collector = StopAfterFirst(0);
                    options.sorting = sorting;
                    let result = index_as_worktree_with_renames(
                        index,
                        worktree,
                        &mut collector,
                        FastEq,
                        crate::index_as_worktree::SubmoduleStatusMock { dirty: false },
                        objects,
                        &mut gix_utils::progress::Discard,
                        context,
                        || false,
                        options,
                    );
                    assert_eq!(
                        collector.0,
                        1,
                        "the visitor stops emission (sorting={sorting:?}, rewrites={})",
                        rewrites.is_some()
                    );
                    assert!(
                        result.expect_err("the collector requested shutdown").is_cancelled(),
                        "stopping emission returns a cancellation error"
                    );
                },
            );
        }
    }
}

#[derive(Default)]
struct EntryErrorRecorder<'index> {
    recover: bool,
    failures: Vec<gix_error::Error>,
    recorder: Recorder<'index>,
}

impl<'index> index_as_worktree_with_renames::VisitEntry<'index> for EntryErrorRecorder<'index> {
    type ContentChange = ();
    type SubmoduleStatus = ();

    fn visit_entry_error(&mut self, error: gix_error::Error) -> gix_error::Result<()> {
        if !self.recover {
            return self.recorder.visit_entry_error(error);
        }
        self.failures.push(error);
        Ok(())
    }

    fn visit_entry(&mut self, entry: Entry<'index, (), ()>) -> ControlFlow<()> {
        self.recorder.visit_entry(entry)
    }
}

#[cfg(unix)]
#[test]
fn entry_errors_reach_the_visitor_with_or_without_rewrites() -> gix_error::TestResult {
    use crate::index_as_worktree::{
        INACCESSIBLE_FIXTURE, SubmoduleStatusMock, assert_entry_failures, entry_failure, mode_zero_blocks_reads,
    };

    for rewrites in [None, Some(Default::default())] {
        for (sorting, recover) in [(None, false), (None, true), (Some(Sorting::ByPathCaseSensitive), true)] {
            with_sorted_fixture(
                INACCESSIBLE_FIXTURE,
                "",
                &[],
                rewrites,
                None,
                Fixture::ReadOnly,
                |index, worktree, objects, context, mut options| -> gix_error::TestResult {
                    if !mode_zero_blocks_reads(worktree)? {
                        return Ok(());
                    }
                    options.tracked_file_modifications.thread_limit = Some(1);
                    options.sorting = sorting;

                    let mut visitor = EntryErrorRecorder {
                        recover,
                        ..Default::default()
                    };
                    let outcome = index_as_worktree_with_renames(
                        index,
                        worktree,
                        &mut visitor,
                        FastEq,
                        SubmoduleStatusMock { dirty: false },
                        objects,
                        &mut gix_utils::progress::Discard,
                        context,
                        || false,
                        options,
                    );
                    if recover {
                        assert_eq!(
                            outcome?.rewrites.is_some(),
                            rewrites.is_some(),
                            "the requested scan mode ran"
                        );
                        assert_entry_failures(&visitor.failures, worktree);
                        assert!(
                            matches!(visitor.recorder.records.as_slice(), [Entry::Modification { rela_path, status: EntryStatus::Change(Change::Modification { .. }), .. }] if *rela_path == "b-changed"),
                            "accepting errors preserves the readable sibling without reporting a failed entry (sorting={sorting:?}, rewrites={})",
                            rewrites.is_some(),
                        );
                    } else {
                        let err =
                            outcome.expect_err("the default outer visitor aborts on the first tracked entry error");
                        assert_eq!(
                            entry_failure(&err, worktree),
                            (Path::new("a-content"), "open worktree file"),
                            "the outer scan propagates the original first entry failure"
                        );
                        assert!(
                            visitor.recorder.records.is_empty(),
                            "no changes are visited after the first error"
                        );
                    }
                    Ok(())
                },
            )?;
        }
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn unreadable_untracked() {
    let expectations_with_dirwalk = [Expectation::DirwalkEntry {
        rela_path: "unreadable",
        status: gix_dir::entry::Status::Untracked,
        disk_kind: Some(gix_dir::entry::Kind::File),
    }];
    let out = fixture_filtered_detailed(
        "unreadable_untracked.sh",
        "",
        &[],
        &expectations_with_dirwalk,
        Some(Default::default()),
        Some(gix_dir::walk::Options::default()),
        Fixture::WritableExecuted,
    );

    let dirwalk = out.dirwalk.expect("configured thus has output");
    assert_eq!(
        dirwalk,
        gix_dir::walk::Outcome {
            read_dir_calls: 1,
            read_dir_errors: 0,
            returned_entries: 1,
            seen_entries: 3,
        }
    );
}

#[test]
fn untracked_file_removed_after_open() -> gix_testtools::TestResult {
    untracked_file_changed_after_open("bash .git/change-untracked.sh remove")
}

#[test]
fn untracked_file_replaced_after_open() -> gix_testtools::TestResult {
    untracked_file_changed_after_open("bash .git/change-untracked.sh replace")
}

fn untracked_file_changed_after_open(process: &'static str) -> gix_testtools::TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let out = fixture_filtered_detailed(
        "status_untracked_race.sh",
        "",
        &[],
        &[Expectation::Rewrite {
            source_rela_path: "source",
            dest_rela_path: "renamed",
            dest_dirwalk_status: gix_dir::entry::Status::Untracked,
            similarity: None,
            copy: false,
        }],
        Some(gix_diff::Rewrites {
            percentage: None,
            ..Default::default()
        }),
        Some(Default::default()),
        Fixture::WritableWithFilterProcess(process),
    );
    assert_eq!(
        out.rewrites.expect("rewrite tracking is enabled").num_similarity_checks,
        0,
        "the opened file's contents and length still identify an exact rename after its path changes"
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn cached_rewrites_use_the_same_clean_filter_as_streaming() {
    fixture_filtered_detailed(
        "status_untracked_race.sh",
        "",
        &[],
        &[
            Expectation::DirwalkEntry {
                rela_path: "renamed",
                status: gix_dir::entry::Status::Untracked,
                disk_kind: Some(gix_dir::entry::Kind::File),
            },
            Expectation::Modification {
                rela_path: "source",
                status: Change::Removed.into(),
            },
        ],
        Some(gix_diff::Rewrites {
            percentage: None,
            ..Default::default()
        }),
        Some(Default::default()),
        Fixture::ReadOnlyWithCleanFilter("sed s/original/transformed/"),
    );
}

enum Fixture {
    ReadOnly,
    #[cfg(unix)]
    ReadOnlyWithCleanFilter(&'static str),
    ReadOnlyNeedsArchive,
    #[cfg(unix)]
    WritableExecuted,
    WritableWithFilterProcess(&'static str),
}

fn fixture_filtered_detailed(
    script: &str,
    subdir: &str,
    pathspecs: &[&str],
    expected: &[Expectation<'_>],
    rewrites: Option<gix_diff::Rewrites>,
    dirwalk: Option<gix_dir::walk::Options>,
    fixture: Fixture,
) -> Outcome {
    let compare_cached_entries = match &fixture {
        Fixture::ReadOnly | Fixture::ReadOnlyNeedsArchive => true,
        #[cfg(unix)]
        Fixture::ReadOnlyWithCleanFilter(_) => true,
        _ => false,
    };
    with_sorted_fixture(
        script,
        subdir,
        pathspecs,
        rewrites,
        dirwalk,
        fixture,
        |index, worktree, objects, context, options| {
            let cached = if compare_cached_entries {
                let mut raw = Recorder::default();
                index_as_worktree_with_renames(
                    index,
                    worktree,
                    &mut raw,
                    FastEq,
                    crate::index_as_worktree::SubmoduleStatusMock { dirty: false },
                    objects.clone(),
                    &mut gix_utils::progress::Discard,
                    Context {
                        pathspec: context.pathspec.clone(),
                        resource_cache: context.resource_cache.clone(),
                        dirwalk: DirwalkContext { ..context.dirwalk },
                    },
                    || false,
                    Options {
                        rewrites: None,
                        ..options.clone()
                    },
                )
                .expect("collecting underlying entries succeeds");
                Some((raw.records, context.resource_cache.clone()))
            } else {
                None
            };
            let mut recorder = Recorder::default();
            let mut outcome = index_as_worktree_with_renames(
                index,
                worktree,
                &mut recorder,
                FastEq,
                crate::index_as_worktree::SubmoduleStatusMock { dirty: false },
                objects.clone(),
                &mut gix_utils::progress::Discard,
                context,
                || false,
                options.clone(),
            )
            .expect("the sorted fixture scan succeeds");

            let actual = records_to_expectations(&recorder.records);
            assert_eq!(actual, expected);
            assert_summary(&recorder.records, expected);
            if let Some((entries, mut cache)) = cached {
                use std::sync::atomic::AtomicBool;

                let mut recomputed = Recorder::default();
                let rewrite_outcome = index_as_worktree_with_renames::track_rewrites(
                    index,
                    worktree,
                    entries.iter().cloned(),
                    &mut recomputed,
                    &mut cache,
                    &objects,
                    &AtomicBool::new(false),
                    options.rewrites,
                    options.sorting,
                )
                .expect("cached entries use the existing rewrite engine");
                assert_eq!(
                    records_to_expectations(&recomputed.records),
                    actual,
                    "cached and streaming entries produce the same rewrites and ordering"
                );
                assert_eq!(
                    rewrite_outcome, outcome.rewrites,
                    "cached and streaming tracking perform the same similarity and copy checks"
                );
                let mut cancelled_records = Recorder::default();
                assert!(
                    index_as_worktree_with_renames::track_rewrites(
                        index,
                        worktree,
                        entries,
                        &mut cancelled_records,
                        &mut cache,
                        &objects,
                        &AtomicBool::new(true),
                        options.rewrites,
                        options.sorting,
                    )
                    .expect_err("cached tracking honors cancellation before the first entry")
                    .is_cancelled()
                );
                assert!(cancelled_records.records.is_empty(), "cancellation emits no entries");
                if let Some(rewrite) = recomputed
                    .records
                    .into_iter()
                    .find(|entry| matches!(entry, Entry::Rewrite { .. }))
                {
                    assert!(
                        index_as_worktree_with_renames::track_rewrites(
                            index,
                            worktree,
                            [rewrite],
                            &mut Recorder::default(),
                            &mut cache,
                            &objects,
                            &AtomicBool::new(false),
                            options.rewrites,
                            options.sorting,
                        )
                        .expect_err("already paired rewrites are invalid input")
                        .is_validation()
                    );
                }
            }
            outcome.tracked_file_modification.worktree_bytes = 0;
            outcome.tracked_file_modification.worktree_files_read = 0;
            outcome.tracked_file_modification.entries_to_update = 0;
            outcome.tracked_file_modification.racy_clean = 0;
            outcome
        },
    )
}

fn with_sorted_fixture<T>(
    script: &str,
    subdir: &str,
    pathspecs: &[&str],
    rewrites: Option<gix_diff::Rewrites>,
    dirwalk: Option<gix_dir::walk::Options>,
    fixture: Fixture,
    run: impl FnOnce(&gix_index::State, &Path, gix_odb::HandleArc, Context<'_>, Options<'_>) -> T,
) -> T {
    let clean_filter: Option<&str> = match &fixture {
        #[cfg(unix)]
        Fixture::ReadOnlyWithCleanFilter(clean) => Some(clean),
        _ => None,
    };
    let mut filter_process = None;
    let (worktree, tmp) = match fixture {
        Fixture::ReadOnly => {
            let dir = fixture_path(script).join(subdir);
            (dir, None::<gix_testtools::tempfile::TempDir>)
        }
        #[cfg(unix)]
        Fixture::ReadOnlyWithCleanFilter(_) => (fixture_path(script).join(subdir), None),
        Fixture::ReadOnlyNeedsArchive => {
            let dir = gix_testtools::scripted_fixture_read_only_needs_archive(script)
                .expect("script works")
                .join(subdir);
            (dir, None)
        }
        #[cfg(unix)]
        Fixture::WritableExecuted => {
            let tmp = crate::fixture_path_rw_slow(script);
            let dir = tmp.path().join(subdir);
            (dir, Some(tmp))
        }
        Fixture::WritableWithFilterProcess(process) => {
            filter_process = Some(process);
            let tmp = crate::scripted_fixture_writable(script).expect("script works");
            let dir = tmp.path().join(subdir);
            (dir, Some(tmp))
        }
    };
    let git_dir = worktree.join(".git");
    let object_hash = gix_testtools::object_hash();
    let index = gix_index::File::at(git_dir.join("index"), object_hash, false, Default::default()).unwrap();
    let search = gix_pathspec::Search::from_specs(
        crate::index_as_worktree::to_pathspecs(pathspecs),
        None,
        std::path::Path::new(""),
    )
    .expect("valid specs can be normalized");
    let stack = gix_worktree::Stack::from_state_and_ignore_case(
        worktree.clone(),
        false,
        gix_worktree::stack::State::AttributesAndIgnoreStack {
            attributes: Default::default(),
            ignore: Default::default(),
        },
        &index,
        index.path_backing(),
    );
    let capabilities = if tmp.is_some() {
        gix_fs::Capabilities::probe(&git_dir)
    } else {
        gix_fs::Capabilities::default()
    };
    let mut filter = gix_filter::Pipeline::new(Default::default(), object_hash, Default::default());
    if let Some(process) = filter_process {
        filter.driver_state_mut().context.worktree_dir = Some(worktree.clone());
        filter.options_mut().drivers.push(gix_filter::Driver {
            name: "race".into(),
            clean: None,
            smudge: None,
            process: Some(process.into()),
            required: true,
        });
    }
    if let Some(clean) = clean_filter {
        filter.driver_state_mut().context.worktree_dir = Some(worktree.clone());
        filter.options_mut().drivers.push(gix_filter::Driver {
            name: "race".into(),
            clean: Some(clean.into()),
            smudge: None,
            process: None,
            required: true,
        });
    }
    let resource_cache = gix_diff::blob::Platform::new(
        Default::default(),
        gix_diff::blob::Pipeline::new(
            WorktreeRoots {
                old_root: None,
                new_root: Some(worktree.to_owned()),
            },
            filter,
            vec![],
            gix_diff::blob::pipeline::Options {
                large_file_threshold_bytes: 0,
                fs: capabilities,
            },
        ),
        gix_diff::blob::pipeline::Mode::ToGit,
        stack,
    );

    let git_dir_real = gix_path::realpath(&git_dir).unwrap();
    let cwd = gix_fs::current_dir(capabilities.precompose_unicode).unwrap();
    let context = Context {
        pathspec: search,
        resource_cache,
        dirwalk: DirwalkContext {
            git_dir_realpath: &git_dir_real,
            current_dir: &cwd,
            ignore_case_index_lookup: None,
        },
    };
    let options = Options {
        tracked_file_modifications: gix_status::index_as_worktree::Options {
            fs: capabilities,
            stat: crate::index_as_worktree::TEST_OPTIONS,
            ..Default::default()
        },
        fscache: false,
        dirwalk,
        sorting: Some(Sorting::ByPathCaseSensitive),
        rewrites,
    };

    run(
        &index,
        &worktree,
        crate::odb_at(&git_dir, object_hash),
        context,
        options,
    )
}

fn assert_summary(entries: &[Entry<(), ()>], expected: &[Expectation]) {
    let entries: Vec<_> = entries
        .iter()
        .filter(|r| {
            !matches!(
                r,
                Entry::Modification {
                    status: EntryStatus::NeedsUpdate(..),
                    ..
                }
            )
        })
        .collect();
    assert_eq!(entries.len(), expected.len());
    for (entry, expected) in entries.iter().zip(expected) {
        assert_eq!(entry.summary(), expected.summary());
    }
}

fn records_to_expectations<'a>(recs: &'a [Entry<'_, (), ()>]) -> Vec<Expectation<'a>> {
    recs.iter()
        .filter(|r| {
            !matches!(
                r,
                Entry::Modification {
                    status: EntryStatus::NeedsUpdate(..),
                    ..
                }
            )
        })
        .map(|r| match r {
            Entry::Modification { rela_path, status, .. } => Expectation::Modification {
                rela_path: rela_path.to_str().unwrap(),
                status: status.clone(),
            },
            Entry::DirectoryContents { entry, .. } => Expectation::DirwalkEntry {
                rela_path: entry.rela_path.to_str().unwrap(),
                status: entry.status,
                disk_kind: entry.disk_kind,
            },
            Entry::Rewrite {
                source,
                dirwalk_entry,
                similarity,
                copy,
                ..
            } => Expectation::Rewrite {
                source_rela_path: source.rela_path().to_str().unwrap(),
                dest_rela_path: dirwalk_entry.rela_path.to_str().unwrap(),
                dest_dirwalk_status: dirwalk_entry.status,
                similarity: *similarity,
                copy: *copy,
            },
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
enum Expectation<'a> {
    Modification {
        rela_path: &'a str,
        status: EntryStatus<(), ()>,
    },
    DirwalkEntry {
        rela_path: &'a str,
        status: gix_dir::entry::Status,
        disk_kind: Option<gix_dir::entry::Kind>,
    },
    Rewrite {
        source_rela_path: &'a str,
        dest_rela_path: &'a str,
        dest_dirwalk_status: gix_dir::entry::Status,
        similarity: Option<gix_diff::rewrites::Similarity>,
        copy: bool,
    },
}

impl Expectation<'_> {
    pub fn summary(&self) -> Option<Summary> {
        Some(match self {
            Expectation::Modification { status, .. } => match status {
                EntryStatus::Conflict { .. } => Summary::Conflict,
                EntryStatus::Change(change) => match change {
                    Change::Removed => Summary::Removed,
                    Change::Type { .. } => Summary::TypeChange,
                    Change::Modification { .. } | Change::SubmoduleModification(_) => Summary::Modified,
                },
                EntryStatus::NeedsUpdate(_) => return None,
                EntryStatus::IntentToAdd => Summary::IntentToAdd,
            },
            Expectation::DirwalkEntry { status, .. } => {
                if matches!(status, gix_dir::entry::Status::Untracked) {
                    Summary::Added
                } else {
                    return None;
                }
            }
            Expectation::Rewrite { copy, .. } => {
                if *copy {
                    Summary::Copied
                } else {
                    Summary::Renamed
                }
            }
        })
    }
}
