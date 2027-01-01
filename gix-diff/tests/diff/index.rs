use gix_diff::{
    Rewrites,
    index::Change,
    rewrites::{Copies, CopySource},
};
use gix_error::ErrorExt;
use gix_object::bstr::BStr;
use gix_testtools::TestResult;

#[test]
fn empty_to_new_tree_without_rename_tracking() -> TestResult {
    let changes = collect_changes_no_renames(None, "c1 - initial")?;
    insta::assert_snapshot!(crate::normalize_debug_snapshot(&changes).0, @r#"
    [
        Addition {
            location: "a",
            index: 0,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(1),
        },
        Addition {
            location: "b",
            index: 1,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(1),
        },
        Addition {
            location: "d",
            index: 2,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(1),
        },
        Addition {
            location: "dir/c",
            index: 3,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(1),
        },
    ]
    "#);

    {
        let (lhs, rhs, _cache, _odb, mut pathspec) = repo_with_indices(None, "c1 - initial", None)?;
        let err = gix_diff::index(
            &lhs,
            &rhs,
            |_change| Err(gix_error::message("custom error").raise()),
            None::<gix_diff::index::RewriteOptions<'_, gix_odb::Handle>>,
            &mut pathspec,
            &mut |_, _, _, _| Ok(()),
        )
        .unwrap_err();
        insta::assert_debug_snapshot!(err, "index diff retains both callback context and the callback's error", @"
        The callback indicated failure

        Caused by:
            0: custom error
        ");
    }
    Ok(())
}

#[test]
fn changes_against_modified_tree_with_filename_tracking() -> TestResult {
    let changes = collect_changes_no_renames("c2", "c3-modification")?;
    insta::assert_snapshot!(crate::normalize_debug_snapshot(&changes).0, @r#"
    [
        Modification {
            location: "a",
            previous_index: 0,
            previous_entry_mode: Mode(
                FILE,
            ),
            previous_id: Oid(1),
            index: 0,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(2),
        },
        Modification {
            location: "dir/c",
            previous_index: 3,
            previous_entry_mode: Mode(
                FILE,
            ),
            previous_id: Oid(3),
            index: 3,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(4),
        },
    ]
    "#);
    Ok(())
}

#[test]
fn renames_by_identity() -> TestResult {
    for (from, to, expected, assert_msg, track_empty) in [
        (
            "c3-modification",
            "r1-identity",
            vec![BStr::new("a"), "dir/a-moved".into()],
            "one rename and nothing else",
            false,
        ),
        (
            "c4 - add identical files",
            "r2-ambiguous",
            vec![
                "s1".into(),
                "b1".into(),
                "s2".into(),
                "b2".into(),
                "s3".into(),
                "z".into(),
            ],
            "multiple possible sources decide by ordering everything lexicographically",
            true,
        ),
        (
            "c4 - add identical files",
            "r2-ambiguous",
            vec![],
            "nothing is tracked with `track_empty = false`",
            false,
        ),
        (
            "c5 - add links",
            "r4-symlinks",
            vec!["link-1".into(), "renamed-link-1".into()],
            "symlinks are only tracked by identity",
            false,
        ),
        (
            "r1-identity",
            "c4 - add identical files",
            vec![],
            "not having any renames is OK as well",
            false,
        ),
        (
            "tc1-identity",
            "tc1-identity",
            vec![],
            "copy tracking is off by default",
            false,
        ),
    ] {
        for percentage in [None, Some(0.5)] {
            let (changes, _out) = collect_changes_opts(
                from,
                to,
                Some(Rewrites {
                    percentage,
                    track_empty,
                    ..Default::default()
                }),
            )?;
            let actual: Vec<_> = changes
                .into_iter()
                .flat_map(|c| match c {
                    Change::Rewrite {
                        source_location,
                        location,
                        copy,
                        ..
                    } => {
                        assert!(!copy);
                        vec![source_location, location]
                    }
                    _ => vec![],
                })
                .collect();

            assert_eq!(actual, expected, "{assert_msg}");
            #[cfg(not(windows))]
            assert_eq!(
                _out.expect("present as rewrites are configured").num_similarity_checks,
                0,
                "there are no fuzzy checks in if everything was resolved by identity only"
            );
        }
    }
    Ok(())
}

#[test]
fn rename_by_similarity() -> TestResult {
    for percentage in [
        None,
        Some(0.76), /*cutoff point where git stops seeing it as equal */
    ] {
        let (changes, out) = collect_changes_opts(
            "r2-ambiguous",
            "r3-simple",
            Some(Rewrites {
                percentage,
                ..Default::default()
            }),
        )?;
        insta::allow_duplicates! {
            insta::assert_snapshot!(crate::normalize_debug_snapshot(&changes).0, @r#"
            [
                Modification {
                    location: "b",
                    previous_index: 0,
                    previous_entry_mode: Mode(
                        FILE,
                    ),
                    previous_id: Oid(1),
                    index: 0,
                    entry_mode: Mode(
                        FILE,
                    ),
                    id: Oid(2),
                },
                Deletion {
                    location: "dir/c",
                    index: 5,
                    entry_mode: Mode(
                        FILE,
                    ),
                    id: Oid(3),
                },
                Addition {
                    location: "dir/c-moved",
                    index: 5,
                    entry_mode: Mode(
                        FILE,
                    ),
                    id: Oid(4),
                },
            ]
            "#);
        }
        let out = out.expect("tracking enabled");
        assert_eq!(out.num_similarity_checks, if percentage.is_some() { 1 } else { 0 });
        assert_eq!(out.num_similarity_checks_skipped_for_rename_tracking_due_to_limit, 0);
        assert_eq!(out.num_similarity_checks_skipped_for_copy_tracking_due_to_limit, 0);
    }

    let (changes, out) = collect_changes_opts(
        "r2-ambiguous",
        "r3-simple",
        Some(Rewrites {
            percentage: Some(0.6),
            limit: 1, // has no effect as it's just one item here.
            ..Default::default()
        }),
    )?;

    insta::assert_snapshot!(crate::normalize_debug_snapshot(&changes).0, @r#"
    [
        Modification {
            location: "b",
            previous_index: 0,
            previous_entry_mode: Mode(
                FILE,
            ),
            previous_id: Oid(1),
            index: 0,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(2),
        },
        Rewrite {
            source_location: "dir/c",
            source_index: 5,
            source_entry_mode: Mode(
                FILE,
            ),
            source_id: Oid(3),
            location: "dir/c-moved",
            index: 5,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(4),
            similarity: Some(
                Similarity(
                    39000,
                ),
            ),
            copy: false,
        },
    ]
    "#);

    let out = out.expect("tracking enabled");
    assert_eq!(out.num_similarity_checks, 1);
    assert_eq!(out.num_similarity_checks_skipped_for_rename_tracking_due_to_limit, 0);
    assert_eq!(out.num_similarity_checks_skipped_for_copy_tracking_due_to_limit, 0);
    Ok(())
}

#[test]
fn renames_by_similarity_with_limit() -> TestResult {
    let (changes, out) = collect_changes_opts(
        "c6",
        "r5",
        Some(Rewrites {
            limit: 1, // prevent fuzzy tracking from happening
            ..Default::default()
        }),
    )?;
    assert_eq!(
        changes.iter().filter(|c| matches!(c, Change::Rewrite { .. })).count(),
        0,
        "fuzzy tracking is effectively disabled due to limit"
    );

    use gix_diff::index::ChangeRef;

    let actual_locations: Vec<_> = changes.iter().map(ChangeRef::location).collect();
    assert_eq!(actual_locations, ["f1", "f1-renamed", "f2", "f2-renamed"]);

    let actual_indices: Vec<_> = changes.iter().map(ChangeRef::index).collect();
    assert_eq!(actual_indices, [6, 6, 7, 7]);

    use gix_index::entry::Mode;

    let actual_entry_modes: Vec<_> = changes.iter().map(ChangeRef::entry_mode).collect();
    assert_eq!(actual_entry_modes, [Mode::FILE, Mode::FILE, Mode::FILE, Mode::FILE]);

    let actual_ids: Vec<_> = changes.iter().map(ChangeRef::id).collect();
    let expected_ids = [
        crate::hex_to_id(
            "f00c965d8307308469e537302baa73048488f162",
            "300fc9db3fb50e3794eb4013cfe2c9f6c0fa1d8db7f9e3a4f6f0158b3b62cc69",
        ),
        crate::hex_to_id(
            "683cfcc0f47566c332aa45d81c5cc98acb4aab49",
            "b863f94555dd058a680cca6d4afa1bad30b5f9c36122c7089f853081aa1c5a28",
        ),
        crate::hex_to_id(
            "3bb459b831ea471b9cd1cbb7c6d54a74251a711b",
            "19ebb6b2c2f3a64e6578013f680ec39330ce158af5977a1b17be0d551185fbab",
        ),
        crate::hex_to_id(
            "0a805f8e02d72bd354c1f00607906de2e49e00d6",
            "6271a9ad76b692e75a96d260cf02c4cd89e1d2071256447ff50e8a8f443299b4",
        ),
    ];
    assert_eq!(actual_ids, expected_ids);

    let out = out.expect("tracking enabled");
    assert_eq!(out.num_similarity_checks, 0);
    assert_eq!(out.num_similarity_checks_skipped_for_rename_tracking_due_to_limit, 4);
    assert_eq!(out.num_similarity_checks_skipped_for_copy_tracking_due_to_limit, 0);

    Ok(())
}

#[test]
fn copies_by_identity() -> TestResult {
    let (changes, out) = collect_changes_opts(
        "c7",
        "tc1-identity",
        Some(Rewrites {
            copies: Some(Copies {
                source: CopySource::FromSetOfModifiedFiles,
                percentage: None,
            }),
            limit: 1, // the limit isn't actually used for identity based checks
            ..Default::default()
        }),
    )?;
    insta::assert_snapshot!(crate::normalize_debug_snapshot(&changes).0, @r#"
    [
        Modification {
            location: "base",
            previous_index: 3,
            previous_entry_mode: Mode(
                FILE,
            ),
            previous_id: Oid(1),
            index: 3,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(2),
        },
        Addition {
            location: "c1",
            index: 4,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(2),
        },
        Addition {
            location: "c2",
            index: 5,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(2),
        },
        Addition {
            location: "dir/c3",
            index: 9,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(2),
        },
    ]
    "#);
    let out = out.expect("tracking enabled");
    assert_eq!(out.num_similarity_checks, 0);
    assert_eq!(out.num_similarity_checks_skipped_for_rename_tracking_due_to_limit, 0);
    assert_eq!(out.num_similarity_checks_skipped_for_copy_tracking_due_to_limit, 0);

    Ok(())
}

#[test]
fn copies_by_similarity() -> TestResult {
    let (changes, out) = collect_changes_opts(
        "tc1-identity",
        "tc2-similarity",
        Some(Rewrites {
            copies: Some(Copies::default()),
            ..Default::default()
        }),
    )?;
    insta::assert_snapshot!(crate::normalize_debug_snapshot(&changes).0, @r#"
    [
        Rewrite {
            source_location: "base",
            source_index: 3,
            source_entry_mode: Mode(
                FILE,
            ),
            source_id: Oid(1),
            location: "c4",
            index: 6,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(2),
            similarity: Some(
                Similarity(
                    52500,
                ),
            ),
            copy: true,
        },
        Rewrite {
            source_location: "base",
            source_index: 3,
            source_entry_mode: Mode(
                FILE,
            ),
            source_id: Oid(1),
            location: "c5",
            index: 7,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(3),
            similarity: Some(
                Similarity(
                    46666,
                ),
            ),
            copy: true,
        },
        Rewrite {
            source_location: "base",
            source_index: 3,
            source_entry_mode: Mode(
                FILE,
            ),
            source_id: Oid(1),
            location: "dir/c6",
            index: 12,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(4),
            similarity: Some(
                Similarity(
                    46666,
                ),
            ),
            copy: true,
        },
        Modification {
            location: "base",
            previous_index: 3,
            previous_entry_mode: Mode(
                FILE,
            ),
            previous_id: Oid(1),
            index: 3,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(2),
        },
    ]
    "#);

    let out = out.expect("tracking enabled");
    assert_eq!(
        out.num_similarity_checks, 3,
        "all three copies differ from the original source"
    );
    assert_eq!(out.num_similarity_checks_skipped_for_rename_tracking_due_to_limit, 0);
    assert_eq!(out.num_similarity_checks_skipped_for_copy_tracking_due_to_limit, 0);

    Ok(())
}

#[test]
fn copies_in_entire_tree_by_similarity() -> TestResult {
    let (changes, out) = collect_changes_opts(
        "tc2-similarity",
        "tc3-find-harder",
        Some(Rewrites {
            copies: Some(Copies::default()),
            ..Default::default()
        }),
    )?;
    assert_eq!(
        changes.iter().filter(|c| matches!(c, Change::Rewrite { .. })).count(),
        0,
        "needs --find-copies-harder to detect rewrites here"
    );
    let actual: Vec<_> = changes.iter().map(gix_diff::index::ChangeRef::location).collect();
    assert_eq!(actual, ["b", "c6", "c7", "newly-added"]);

    let out = out.expect("tracking enabled");
    assert_eq!(
        out.num_similarity_checks, 3,
        "it does have some candidates, probably for rename tracking"
    );
    assert_eq!(
        out.num_similarity_checks_skipped_for_rename_tracking_due_to_limit, 0,
        "no limit configured"
    );
    assert_eq!(out.num_similarity_checks_skipped_for_copy_tracking_due_to_limit, 0);

    let (changes, out) = collect_changes_opts(
        "tc2-similarity",
        "tc3-find-harder",
        Some(Rewrites {
            copies: Some(Copies {
                source: CopySource::FromSetOfModifiedFilesAndAllSources,
                ..Default::default()
            }),
            ..Default::default()
        }),
    )?;

    insta::assert_snapshot!(crate::normalize_debug_snapshot(&changes).0, @r#"
    [
        Rewrite {
            source_location: "base",
            source_index: 3,
            source_entry_mode: Mode(
                FILE,
            ),
            source_id: Oid(1),
            location: "c6",
            index: 8,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(1),
            similarity: None,
            copy: true,
        },
        Rewrite {
            source_location: "dir/c6",
            source_index: 12,
            source_entry_mode: Mode(
                FILE,
            ),
            source_id: Oid(2),
            location: "c7",
            index: 9,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(2),
            similarity: None,
            copy: true,
        },
        Rewrite {
            source_location: "c5",
            source_index: 7,
            source_entry_mode: Mode(
                FILE,
            ),
            source_id: Oid(3),
            location: "newly-added",
            index: 19,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(4),
            similarity: Some(
                Similarity(
                    45000,
                ),
            ),
            copy: true,
        },
        Modification {
            location: "b",
            previous_index: 0,
            previous_entry_mode: Mode(
                FILE,
            ),
            previous_id: Oid(5),
            index: 0,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(6),
        },
    ]
    "#);
    let out = out.expect("tracking enabled");
    assert_eq!(
        out.num_similarity_checks, 13,
        "each regular-file source is compared once"
    );
    assert_eq!(
        out.num_similarity_checks_skipped_for_rename_tracking_due_to_limit, 0,
        "no limit configured"
    );
    assert_eq!(out.num_similarity_checks_skipped_for_copy_tracking_due_to_limit, 0);

    Ok(())
}

#[test]
fn copies_in_entire_tree_by_similarity_with_limit() -> TestResult {
    let (changes, out) = collect_changes_opts(
        "tc2-similarity",
        "tc3-find-harder",
        Some(Rewrites {
            copies: Some(Copies {
                source: CopySource::FromSetOfModifiedFilesAndAllSources,
                ..Default::default()
            }),
            limit: 1, // similarity checks can't be made that way
            track_empty: false,
            ..Default::default()
        }),
    )?;

    // Again, it finds a different first match for the rewrite compared to tree-traversal, expected for now.
    insta::assert_snapshot!(crate::normalize_debug_snapshot(&changes).0, @r#"
    [
        Rewrite {
            source_location: "base",
            source_index: 3,
            source_entry_mode: Mode(
                FILE,
            ),
            source_id: Oid(1),
            location: "c6",
            index: 8,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(1),
            similarity: None,
            copy: true,
        },
        Rewrite {
            source_location: "dir/c6",
            source_index: 12,
            source_entry_mode: Mode(
                FILE,
            ),
            source_id: Oid(2),
            location: "c7",
            index: 9,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(2),
            similarity: None,
            copy: true,
        },
        Modification {
            location: "b",
            previous_index: 0,
            previous_entry_mode: Mode(
                FILE,
            ),
            previous_id: Oid(3),
            index: 0,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(4),
        },
        Addition {
            location: "newly-added",
            index: 19,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(5),
        },
    ]
    "#);

    let out = out.expect("tracking enabled");
    assert_eq!(
        out.num_similarity_checks, 1,
        "the limit permits falling back to modified sources"
    );
    assert_eq!(
        out.num_similarity_checks_skipped_for_rename_tracking_due_to_limit, 0,
        "no limit configured"
    );
    assert_eq!(out.num_similarity_checks_skipped_for_copy_tracking_due_to_limit, 15);

    Ok(())
}

#[test]
fn realistic_renames_by_identity() -> TestResult {
    let (changes, out) = collect_changes_opts(
        "r1-base",
        "r1-change",
        Some(Rewrites {
            copies: Some(Copies::default()),
            limit: 1,
            track_empty: true,
            ..Default::default()
        }),
    )?;

    insta::assert_snapshot!(crate::normalize_debug_snapshot(&(changes.into_iter().collect::<Vec<_>>())).0, @r#"
    [
        Rewrite {
            source_location: "git-index/src/file.rs",
            source_index: 18,
            source_entry_mode: Mode(
                FILE,
            ),
            source_id: Oid(1),
            location: "git-index/src/file/mod.rs",
            index: 19,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(1),
            similarity: None,
            copy: true,
        },
        Rewrite {
            source_location: "git-index/src/file.rs",
            source_index: 18,
            source_entry_mode: Mode(
                FILE,
            ),
            source_id: Oid(1),
            location: "git-index/tests/index/file/access.rs",
            index: 45,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(1),
            similarity: None,
            copy: false,
        },
        Modification {
            location: "git-index/tests/index/file/mod.rs",
            previous_index: 45,
            previous_entry_mode: Mode(
                FILE,
            ),
            previous_id: Oid(1),
            index: 46,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(2),
        },
    ]
    "#);

    let out = out.expect("tracking enabled");
    assert_eq!(out.num_similarity_checks, 0, "both destinations have exact sources");
    assert_eq!(out.num_similarity_checks_skipped_for_rename_tracking_due_to_limit, 0);
    assert_eq!(out.num_similarity_checks_skipped_for_copy_tracking_due_to_limit, 0);

    Ok(())
}

#[test]
fn realistic_renames_disabled() -> TestResult {
    let changes = collect_changes_no_renames("r1-base", "r1-change")?;
    insta::assert_snapshot!(crate::normalize_debug_snapshot(&(changes.into_iter().collect::<Vec<_>>())).0, @r#"
    [
        Deletion {
            location: "git-index/src/file.rs",
            index: 18,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(1),
        },
        Addition {
            location: "git-index/src/file/mod.rs",
            index: 19,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(1),
        },
        Addition {
            location: "git-index/tests/index/file/access.rs",
            index: 45,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(1),
        },
        Modification {
            location: "git-index/tests/index/file/mod.rs",
            previous_index: 45,
            previous_entry_mode: Mode(
                FILE,
            ),
            previous_id: Oid(1),
            index: 46,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(2),
        },
    ]
    "#);
    Ok(())
}

#[test]
fn realistic_renames_disabled_3() -> TestResult {
    let changes = collect_changes_no_renames("r3-base", "r3-change")?;

    insta::assert_snapshot!(crate::normalize_debug_snapshot(&(changes.into_iter().collect::<Vec<_>>())).0, @r#"
    [
        Addition {
            location: "src/ein.rs",
            index: 0,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(1),
        },
        Addition {
            location: "src/gix.rs",
            index: 1,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(1),
        },
        Deletion {
            location: "src/plumbing-cli.rs",
            index: 0,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(1),
        },
        Deletion {
            location: "src/porcelain-cli.rs",
            index: 4,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(1),
        },
    ]
    "#);

    Ok(())
}

#[test]
fn realistic_renames_by_identity_3() -> TestResult {
    let (changes, out) = collect_changes_opts(
        "r3-base",
        "r3-change",
        Some(Rewrites {
            copies: Some(Copies::default()),
            limit: 1,
            track_empty: true,
            ..Default::default()
        }),
    )?;

    insta::assert_snapshot!(crate::normalize_debug_snapshot(&(changes.into_iter().collect::<Vec<_>>())).0, @r#"
    [
        Rewrite {
            source_location: "src/plumbing-cli.rs",
            source_index: 0,
            source_entry_mode: Mode(
                FILE,
            ),
            source_id: Oid(1),
            location: "src/ein.rs",
            index: 0,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(1),
            similarity: None,
            copy: false,
        },
        Rewrite {
            source_location: "src/porcelain-cli.rs",
            source_index: 4,
            source_entry_mode: Mode(
                FILE,
            ),
            source_id: Oid(1),
            location: "src/gix.rs",
            index: 1,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(1),
            similarity: None,
            copy: false,
        },
    ]
    "#);

    let out = out.expect("tracking enabled");
    assert_eq!(
        out.num_similarity_checks, 0,
        "similarity checks disabled, and not necessary"
    );
    assert_eq!(out.num_similarity_checks_skipped_for_rename_tracking_due_to_limit, 0);
    assert_eq!(out.num_similarity_checks_skipped_for_copy_tracking_due_to_limit, 0);

    Ok(())
}

#[test]
fn realistic_renames_2() -> TestResult {
    let (changes, out) = collect_changes_opts(
        "r2-base",
        "r2-change",
        Some(Rewrites {
            copies: Some(Copies::default()),
            track_empty: false,
            ..Default::default()
        }),
    )?;

    // We cannot capture renames if track-empty is disabled, as these are actually empty,
    // and we can't take directory-shortcuts here (i.e. tracking knows no directories here
    // as is the case with trees where we traverse breadth-first.
    insta::assert_snapshot!(crate::normalize_debug_snapshot(&(changes.into_iter().collect::<Vec<_>>())).0, @r#"
    [
        Deletion {
            location: "git-sec/CHANGELOG.md",
            index: 3,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(1),
        },
        Deletion {
            location: "git-sec/Cargo.toml",
            index: 4,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(1),
        },
        Deletion {
            location: "git-sec/src/identity.rs",
            index: 5,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(1),
        },
        Deletion {
            location: "git-sec/src/lib.rs",
            index: 6,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(1),
        },
        Deletion {
            location: "git-sec/src/permission.rs",
            index: 7,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(1),
        },
        Deletion {
            location: "git-sec/src/trust.rs",
            index: 8,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(1),
        },
        Deletion {
            location: "git-sec/tests/identity/mod.rs",
            index: 9,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(1),
        },
        Deletion {
            location: "git-sec/tests/sec.rs",
            index: 10,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(1),
        },
        Addition {
            location: "gix-sec/CHANGELOG.md",
            index: 231,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(1),
        },
        Addition {
            location: "gix-sec/Cargo.toml",
            index: 232,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(1),
        },
        Addition {
            location: "gix-sec/src/identity.rs",
            index: 233,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(1),
        },
        Addition {
            location: "gix-sec/src/lib.rs",
            index: 234,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(1),
        },
        Addition {
            location: "gix-sec/src/permission.rs",
            index: 235,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(1),
        },
        Addition {
            location: "gix-sec/src/trust.rs",
            index: 236,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(1),
        },
        Addition {
            location: "gix-sec/tests/identity/mod.rs",
            index: 237,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(1),
        },
        Addition {
            location: "gix-sec/tests/sec.rs",
            index: 238,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(1),
        },
    ]
    "#);

    let out = out.expect("tracking enabled");
    assert_eq!(
        out.num_similarity_checks, 0,
        "similarity checks disabled, and not necessary"
    );
    assert_eq!(out.num_similarity_checks_skipped_for_rename_tracking_due_to_limit, 0);
    assert_eq!(out.num_similarity_checks_skipped_for_copy_tracking_due_to_limit, 0);

    Ok(())
}

#[test]
fn realistic_renames_3_without_identity() -> TestResult {
    let (changes, out) = collect_changes_opts(
        "r4-base",
        "r4-dir-rename-non-identity",
        Some(Rewrites {
            copies: None,
            percentage: None,
            limit: 0,
            track_empty: false,
        }),
    )?;

    // We don't actually track directory renames here, only file-level rewrites show up.
    // Their order depends on fixture hash kind because exact-match rewrite tracking sorts candidates by object id first,
    // and SHA-1/SHA-256 produce a different id ordering for these same files.
    match crate::fixture_hash_kind() {
        gix_hash::Kind::Sha1 => {
            insta::assert_snapshot!(crate::normalize_debug_snapshot(&(changes.into_iter().collect::<Vec<_>>())).0, @r#"
            [
                Rewrite {
                    source_location: "src/plumbing/main.rs",
                    source_index: 2,
                    source_entry_mode: Mode(
                        FILE,
                    ),
                    source_id: Oid(1),
                    location: "src/plumbing-renamed/main.rs",
                    index: 2,
                    entry_mode: Mode(
                        FILE,
                    ),
                    id: Oid(1),
                    similarity: None,
                    copy: false,
                },
                Rewrite {
                    source_location: "src/plumbing/mod.rs",
                    source_index: 3,
                    source_entry_mode: Mode(
                        FILE,
                    ),
                    source_id: Oid(2),
                    location: "src/plumbing-renamed/mod.rs",
                    index: 3,
                    entry_mode: Mode(
                        FILE,
                    ),
                    id: Oid(2),
                    similarity: None,
                    copy: false,
                },
                Rewrite {
                    source_location: "src/plumbing/options.rs",
                    source_index: 4,
                    source_entry_mode: Mode(
                        FILE,
                    ),
                    source_id: Oid(3),
                    location: "src/plumbing-renamed/options/mod.rs",
                    index: 4,
                    entry_mode: Mode(
                        FILE,
                    ),
                    id: Oid(3),
                    similarity: None,
                    copy: false,
                },
            ]
            "#);
        }
        gix_hash::Kind::Sha256 => {
            insta::assert_snapshot!(crate::normalize_debug_snapshot(&(changes.into_iter().collect::<Vec<_>>())).0, @r#"
            [
                Rewrite {
                    source_location: "src/plumbing/main.rs",
                    source_index: 2,
                    source_entry_mode: Mode(
                        FILE,
                    ),
                    source_id: Oid(1),
                    location: "src/plumbing-renamed/main.rs",
                    index: 2,
                    entry_mode: Mode(
                        FILE,
                    ),
                    id: Oid(1),
                    similarity: None,
                    copy: false,
                },
                Rewrite {
                    source_location: "src/plumbing/mod.rs",
                    source_index: 3,
                    source_entry_mode: Mode(
                        FILE,
                    ),
                    source_id: Oid(2),
                    location: "src/plumbing-renamed/mod.rs",
                    index: 3,
                    entry_mode: Mode(
                        FILE,
                    ),
                    id: Oid(2),
                    similarity: None,
                    copy: false,
                },
                Rewrite {
                    source_location: "src/plumbing/options.rs",
                    source_index: 4,
                    source_entry_mode: Mode(
                        FILE,
                    ),
                    source_id: Oid(3),
                    location: "src/plumbing-renamed/options/mod.rs",
                    index: 4,
                    entry_mode: Mode(
                        FILE,
                    ),
                    id: Oid(3),
                    similarity: None,
                    copy: false,
                },
            ]
            "#);
        }
        _ => unreachable!("tests only support sha1 and sha256 fixtures"),
    }

    let out = out.expect("tracking enabled");
    assert_eq!(
        out.num_similarity_checks, 0,
        "similarity checks disabled, and not necessary"
    );
    assert_eq!(out.num_similarity_checks_skipped_for_rename_tracking_due_to_limit, 0);
    assert_eq!(out.num_similarity_checks_skipped_for_copy_tracking_due_to_limit, 0);

    let (changes, _out) = collect_changes_opts_with_pathspec(
        "r4-base",
        "r4-dir-rename-non-identity",
        Some(Rewrites {
            copies: None,
            percentage: None,
            limit: 0,
            track_empty: false,
        }),
        Some("src/plumbing/m*"),
    )?;

    // Pathspecs are applied in advance, which affects rename tracking.
    insta::assert_snapshot!(crate::normalize_debug_snapshot(&(changes.into_iter().collect::<Vec<_>>())).0, @r#"
    [
        Deletion {
            location: "src/plumbing/main.rs",
            index: 2,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(1),
        },
        Deletion {
            location: "src/plumbing/mod.rs",
            index: 3,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(2),
        },
    ]
    "#);

    let (changes, _out) = collect_changes_opts_with_pathspec(
        "r4-base",
        "r4-dir-rename-non-identity",
        Some(Rewrites {
            copies: None,
            percentage: None,
            limit: 0,
            track_empty: false,
        }),
        Some("src/plumbing-renamed/m*"),
    )?;
    // One can also get the other side of the rename
    insta::assert_snapshot!(crate::normalize_debug_snapshot(&(changes.into_iter().collect::<Vec<_>>())).0, @r#"
    [
        Addition {
            location: "src/plumbing-renamed/main.rs",
            index: 2,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(1),
        },
        Addition {
            location: "src/plumbing-renamed/mod.rs",
            index: 3,
            entry_mode: Mode(
                FILE,
            ),
            id: Oid(2),
        },
    ]
    "#);

    Ok(())
}

#[test]
fn sparse_indices_are_invalid_diff_input() -> gix_error::TestResult {
    let (empty, mut sparse, _, _, mut pathspec) = repo_with_indices(None, None, None)?;
    let object_hash = crate::fixture_hash_kind();
    sparse.dangerously_push_entry(
        Default::default(),
        object_hash.empty_tree(),
        gix_index::entry::Flags::SKIP_WORKTREE,
        gix_index::entry::Mode::DIR,
        "sparse/".into(),
    );
    let mut bytes = Vec::new();
    sparse.write_to(
        &mut bytes,
        gix_index::write::Options {
            extensions: gix_index::write::Extensions::None,
            ..Default::default()
        },
    )?;
    gix_index::extension::sparse::write_to(&mut bytes)?;
    bytes.extend_from_slice(object_hash.null().as_bytes());
    let (sparse, _) = gix_index::State::from_bytes(&bytes, sparse.timestamp(), object_hash, Default::default())?;
    assert!(
        sparse.is_sparse(),
        "decoding records the sparse directory entry and marker"
    );

    for (lhs, rhs) in [(&sparse, &empty), (&empty, &sparse)] {
        let err = gix_diff::index(
            lhs,
            rhs,
            |_| panic!("sparse indices must be rejected before emitting changes"),
            None::<gix_diff::index::RewriteOptions<'_, gix_object::find::Never>>,
            &mut pathspec,
            &mut |_, _, _, _| Ok(()),
        )
        .expect_err("both sides of an index diff must be non-sparse");
        assert!(err.is_validation(), "sparse indices must be expanded before diffing");
        assert_eq!(
            err.to_string(),
            "Cannot diff indices that contain sparse entries",
            "classification preserves the diagnostic"
        );
    }
    Ok(())
}

#[test]
fn intent_to_add_replacements_match_git() -> TestResult {
    use std::fmt::Write;

    let root = crate::scripted_fixture_read_only("make_diff_for_rewrites_repo.sh")?;
    for (index, baseline) in [
        (".git/index-intent-to-add", "intent-to-add"),
        (".git/index-intent-to-add-skip", "intent-to-add-skip"),
        (".git/index-intent-to-add-rename", "intent-to-add-rename"),
    ] {
        for renames in [false, true] {
            let (changes, _) = collect_changes_opts(
                "c2",
                index,
                renames.then_some(Rewrites {
                    percentage: None,
                    ..Default::default()
                }),
            )?;
            let mut lines = Vec::new();
            for change in changes {
                let mut line = String::new();
                match change {
                    Change::Addition { location, .. } => writeln!(line, "A\t{location}")?,
                    Change::Deletion { location, .. } => writeln!(line, "D\t{location}")?,
                    Change::Rewrite {
                        source_location,
                        location,
                        copy: false,
                        ..
                    } => {
                        writeln!(line, "R100\t{source_location}\t{location}")?;
                    }
                    other => panic!("unexpected index change: {other:?}"),
                }
                lines.push(line);
            }
            lines.sort();
            let suffix = if renames && baseline.ends_with("rename") {
                "-with-renames"
            } else {
                ""
            };
            let expected = std::fs::read_to_string(root.join(format!(".git/{baseline}{suffix}.git")))?;
            let mut expected: Vec<_> = expected.lines().map(|line| format!("{line}\n")).collect();
            expected.sort();
            assert_eq!(
                lines, expected,
                "{index}, renames={renames}: ITA entries are absent from the staged tree"
            );
        }
    }
    Ok(())
}

#[test]
fn unmerged_entries_and_intent_to_add() -> TestResult {
    let (changes, _out) = collect_changes_opts(
        "r4-dir-rename-non-identity",
        ".git/index",
        Some(Rewrites {
            copies: None,
            percentage: None,
            limit: 0,
            track_empty: false,
        }),
    )?;

    // Intent-to-add is transparent. And unmerged entries aren't emitted either, along with
    // their sibling paths.
    // All that with rename tracking…
    insta::assert_snapshot!(crate::normalize_debug_snapshot(&(changes.into_iter().collect::<Vec<_>>())).0, @"[]");

    let changes = collect_changes_no_renames("r4-dir-rename-non-identity", ".git/index")?;
    // …or without
    insta::assert_snapshot!(crate::normalize_debug_snapshot(&(changes.into_iter().collect::<Vec<_>>())).0, @"[]");

    let (index, _, _, _, mut pathspec) = repo_with_indices(".git/index", ".git/index", None)?;
    let err = gix_diff::index(
        &index,
        &index,
        |_| panic!("unmerged left-hand entries must be rejected before emitting changes"),
        None::<gix_diff::index::RewriteOptions<'_, gix_object::find::Never>>,
        &mut pathspec,
        &mut |_, _, _, _| Ok(()),
    )
    .expect_err("unmerged entries are allowed only in the right-hand index");
    assert!(
        err.is_validation(),
        "unmerged left-hand entries violate the diff contract"
    );
    assert_eq!(
        err.to_string(),
        "Unmerged entries aren't allowed in the left-hand index, only in the right-hand index",
        "classification preserves the diagnostic"
    );
    assert_eq!(
        index.entry_by_path("will-add".into()).map(|e| e.id),
        Some(crate::fixture_hash_kind().empty_blob()),
        "the file is there, but we don't see it"
    );

    Ok(())
}

mod util {
    use crate::Result;
    use std::path::{Path, PathBuf};

    use gix_diff::rewrites;

    fn repo_workdir() -> Result<PathBuf> {
        crate::scripted_fixture_read_only("make_diff_for_rewrites_repo.sh")
    }

    pub fn repo_with_indices(
        lhs: impl Into<Option<&'static str>>,
        rhs: impl Into<Option<&'static str>>,
        patterns: impl IntoIterator<Item = &'static str>,
    ) -> gix_testtools::Result<(
        gix_index::State,
        gix_index::State,
        gix_diff::blob::Platform,
        gix_odb::Handle,
        gix_pathspec::Search,
    )> {
        let root = repo_workdir()?;
        let odb = crate::open_odb(root.join(".git/objects"))?;
        let lhs = read_index(&odb, &root, lhs.into())?;
        let rhs = read_index(&odb, &root, rhs.into())?;

        let cache = gix_diff::blob::Platform::new(
            Default::default(),
            gix_diff::blob::Pipeline::new(
                Default::default(),
                gix_filter::Pipeline::new(Default::default(), gix_testtools::object_hash(), Default::default()),
                Vec::new(),
                Default::default(),
            ),
            Default::default(),
            gix_worktree::Stack::new(
                &root,
                gix_worktree::stack::State::AttributesStack(gix_worktree::stack::state::Attributes::default()),
                Default::default(),
                Vec::new(),
                Vec::new(),
            ),
        );
        let pathspecs = gix_pathspec::Search::from_specs(
            patterns
                .into_iter()
                .map(|p| gix_pathspec::Pattern::from_bytes(p.as_bytes(), Default::default()).expect("valid pattern")),
            None,
            &root,
        )?;
        Ok((lhs, rhs, cache, odb, pathspecs))
    }

    pub fn collect_changes_no_renames(
        lhs: impl Into<Option<&'static str>>,
        rhs: impl Into<Option<&'static str>>,
    ) -> gix_testtools::Result<Vec<gix_diff::index::Change>> {
        Ok(collect_changes_opts(lhs, rhs, None)?.0)
    }

    pub fn collect_changes_opts(
        lhs: impl Into<Option<&'static str>>,
        rhs: impl Into<Option<&'static str>>,
        options: Option<gix_diff::Rewrites>,
    ) -> gix_testtools::Result<(Vec<gix_diff::index::Change>, Option<rewrites::Outcome>)> {
        collect_changes_opts_with_pathspec(lhs, rhs, options, None)
    }

    pub fn collect_changes_opts_with_pathspec(
        lhs: impl Into<Option<&'static str>>,
        rhs: impl Into<Option<&'static str>>,
        options: Option<gix_diff::Rewrites>,
        patterns: impl IntoIterator<Item = &'static str>,
    ) -> gix_testtools::Result<(Vec<gix_diff::index::Change>, Option<rewrites::Outcome>)> {
        let (from, to, mut cache, odb, mut pathspecs) = repo_with_indices(lhs, rhs, patterns)?;
        let mut out = Vec::new();
        let rewrites_info = gix_diff::index(
            &from,
            &to,
            |change| -> gix_error::Result<_> {
                out.push(change.into_owned());
                Ok(std::ops::ControlFlow::Continue(()))
            },
            options.map(|rewrites| gix_diff::index::RewriteOptions {
                rewrites,
                resource_cache: &mut cache,
                find: &odb,
            }),
            &mut pathspecs,
            &mut |_, _, _, _| Ok(()),
        )?;
        Ok((out, rewrites_info))
    }

    fn read_index(
        odb: impl gix_object::Find,
        root: &Path,
        tree: Option<&str>,
    ) -> gix_testtools::Result<gix_index::State> {
        let Some(tree) = tree else {
            return Ok(gix_index::State::new(crate::fixture_hash_kind()));
        };
        if tree.starts_with(".git/index") {
            Ok(gix_index::File::at(root.join(tree), crate::fixture_hash_kind(), false, Default::default())?.into())
        } else {
            let tree_id_path = root.join(tree).with_extension("tree");
            let hex_id = std::fs::read_to_string(&tree_id_path).map_err(|err| {
                std::io::Error::other(format!("Could not read \"{}\": {err}", tree_id_path.display()))
            })?;
            let tree_id = gix_hash::ObjectId::from_hex(hex_id.trim().as_bytes())?;
            Ok(gix_index::State::from_tree(&tree_id, odb, Default::default())?)
        }
    }
}
use util::{collect_changes_no_renames, collect_changes_opts, collect_changes_opts_with_pathspec, repo_with_indices};
