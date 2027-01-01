use bstr::ByteSlice;
use gix_error::MetadataValue;
use gix_testtools::TestResult;
use std::{
    collections::BTreeSet,
    sync::atomic::{AtomicBool, Ordering},
};

use gix_dir::{
    EntryRef, entry,
    entry::{Kind::*, PathspecMatch::*, Property::*, Status::*},
    walk,
    walk::{EmissionMode::*, ForDeletionMode, IgnoredDirectories, IgnoredForDeletion},
};
use gix_ignore::Kind::*;
use pretty_assertions::assert_eq;

use crate::walk_utils::{
    EntryExt, Options, collect, collect_filtered, collect_filtered_with_cwd, entry, entry_dirstat, entry_nokind,
    entry_nomatch, entryps, entryps_dirstat, fixture, fixture_in, options, options_emit_all, try_collect,
    try_collect_filtered, try_collect_filtered_opts, try_collect_filtered_opts_collect,
    try_collect_filtered_opts_collect_with_root,
};

#[test]
fn conflict_paths_at_any_stage_stay_tracked_like_git() -> TestResult {
    let root = gix_testtools::scripted_fixture_read_only("conflicts.sh")?;
    assert_eq!(
        std::fs::read_to_string(root.join(".git/baseline-clean"))?,
        "",
        "Git preserves an ignored directory with an indexed conflict child"
    );
    for ignore_case in [false, true] {
        let baseline = std::fs::read_to_string(root.join(format!(".git/baseline-untracked-{ignore_case}")))?;
        assert_eq!(
            baseline,
            "nested/untracked
untracked
",
            "Git excludes every conflict-stage combination from untracked files"
        );
        for emit_untracked in [Matching, CollapseDirectory] {
            let ((_, _), entries) = try_collect_filtered_opts_collect(
                &root,
                None,
                |keep, ctx| {
                    walk(
                        &root,
                        ctx,
                        walk::Options {
                            ignore_case,
                            emit_untracked,
                            emit_ignored: Some(Matching),
                            for_deletion: Some(ForDeletionMode::IgnoredDirectoriesCanHideNestedRepositories),
                            ..options()
                        },
                        keep,
                    )
                },
                None::<&str>,
                Options {
                    fresh_index: false,
                    ..Default::default()
                },
            )?;
            assert_eq!(
                entries,
                &[
                    entry("nested/untracked", Untracked, File),
                    entry("untracked", Untracked, File)
                ],
                "conflicts are neither untracked nor ignored, including when directories collapse (ignore_case={ignore_case})"
            );
        }
    }
    assert!(
        std::fs::read_to_string(root.join(".git/baseline-stages"))?
            .lines()
            .any(|line| line.starts_with("120000 ") && line.split_whitespace().nth(2) == Some("2")),
        "Git's index records a symlink on our side of the mixed-type conflict"
    );
    let ((_, _), entries) = try_collect_filtered_opts_collect(
        &root,
        None,
        |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    emit_tracked: true,
                    ..options()
                },
                keep,
            )
        },
        Some("nested/UU.txt"),
        Options {
            fresh_index: false,
            ..Default::default()
        },
    )?;
    assert_eq!(entries.len(), 1, "the pathspec selects the mixed-type conflict");
    assert_eq!(
        entries[0].0.index_kind,
        Some(Symlink),
        "case-sensitive classification still prefers our side's type"
    );
    Ok(())
}

#[test]
fn conflict_children_with_different_casing_stay_tracked_like_git() -> TestResult {
    let root = gix_testtools::scripted_fixture_read_only("conflicts-ignore-case.sh")?;
    assert_eq!(
        std::fs::read_to_string(root.join(".git/baseline-clean"))?,
        "",
        "Git preserves conflict children when core.ignoreCase is enabled"
    );
    for emit in [Matching, CollapseDirectory] {
        let ((_, _), entries) = try_collect_filtered_opts_collect(
            &root,
            None,
            |keep, ctx| {
                walk(
                    &root,
                    ctx,
                    walk::Options {
                        ignore_case: true,
                        emit_untracked: emit,
                        emit_ignored: Some(emit),
                        for_deletion: Some(ForDeletionMode::IgnoredDirectoriesCanHideNestedRepositories),
                        ..options()
                    },
                    keep,
                )
            },
            None::<&str>,
            Options {
                fresh_index: false,
                ..Default::default()
            },
        )?;
        assert!(
            entries.is_empty(),
            "case-insensitive cleanup cannot emit tracked conflict children or their parents: {entries:?}"
        );
    }
    Ok(())
}

#[cfg(windows)]
#[test]
fn invalid_directory_names_return_errors_for_entries_and_traversal_roots() -> TestResult {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};

    let name = OsString::from_wide(&[0xd800]);
    let (root, ()) = gix_testtools::rust_fixture_read_only("walk-native-traversal-root", 2, |state| {
        if let gix_testtools::FixtureState::Uninitialized(path) = state {
            std::fs::create_dir_all(path.join(&name).join("child"))?;
        }
        Ok(())
    })?;
    let invalid_directory = root.join(name);
    let requested_root = invalid_directory.join("child");
    for explicit_root in [None, Some(requested_root.as_path())] {
        let err = try_collect_filtered_opts_collect_with_root(
            &root,
            None,
            explicit_root,
            |keep, mut ctx| {
                ctx.excludes = None;
                walk(&root, ctx, options(), keep)
            },
            None::<&str>,
            Default::default(),
        )
        .expect_err("unpaired surrogates must return an error during traversal");
        assert!(
            err.is_validation(),
            "the path encoding error remains a validation failure"
        );
        assert!(
            err.downcast_any_ref::<std::str::Utf8Error>().is_some(),
            "the encoding failure remains available to the caller"
        );
        if explicit_root.is_some() {
            assert!(
                err.to_string().starts_with("Could not encode traversal root component"),
                "the diagnostic distinguishes an invalid starting path from a discovered entry: {err:#}"
            );
            assert_eq!(
                err.metadata().find_map(|values| values.get("path")),
                Some(&gix_error::MetadataValue::Path(invalid_directory.clone())),
                "the metadata preserves the native path through the offending component, not its child"
            );
        }
    }
    Ok(())
}

#[test]
#[cfg(unix)]
fn root_is_fifo() {
    let root = fixture_in("fifo", "top-level");

    let err = try_collect(&root, None, |keep, ctx| {
        walk(
            &root,
            ctx,
            gix_dir::walk::Options {
                emit_ignored: Some(Matching),
                ..options()
            },
            keep,
        )
    })
    .unwrap_err();
    insta::assert_debug_snapshot!(gix_testtools::redact_debug_snapshot(&(err), &[(&(root).to_string_lossy(), "<root>")]), "roots simply need to be directories to work", @"Worktree root at \"<root>\" is not a directory");
    assert!(err.is_validation(), "roots simply need to be directories to work");
}

#[test]
#[cfg(unix)]
fn one_top_level_fifo() {
    let root = fixture_in("fifo", "single-top-level-fifo");

    let ((out, _root), entries) = collect(&root, None, |keep, ctx| {
        walk(
            &root,
            ctx,
            gix_dir::walk::Options {
                emit_pruned: false,
                ..options()
            },
            keep,
        )
    });
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 1,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 2,
        }
    );

    assert_eq!(
        entries,
        &[entry("top", Untracked, Untrackable),],
        "Untrackable entries are like normal files, but with a different state"
    );
}

#[test]
#[cfg(unix)]
fn fifo_in_traversal() {
    let root = fixture_in("fifo", "two-fifos-two-files");

    let ((out, _root), entries) = collect(&root, None, |keep, ctx| {
        walk(
            &root,
            ctx,
            gix_dir::walk::Options {
                emit_pruned: true,
                ..options()
            },
            keep,
        )
    });
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 3,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 5,
        }
    );

    assert_eq!(
        entries,
        &[
            entry_nokind(".git", Pruned).with_property(DotGit).with_match(Always),
            entry("dir-with-file/nested-file", Untracked, File),
            entry("dir/nested", Untracked, Untrackable),
            entry("file", Untracked, File),
            entry("top", Untracked, Untrackable),
        ],
        "Untrackable entries only differ by their disk-kind"
    );
}

#[test]
fn symlink_to_dir_can_be_excluded() -> TestResult {
    let root = fixture_in("many-symlinks", "excluded-symlinks-to-dir");
    let ((out, _root), entries) = collect(&root, None, |keep, ctx| {
        walk(
            &root,
            ctx,
            gix_dir::walk::Options {
                emit_ignored: Some(Matching),
                ..options()
            },
            keep,
        )
    });
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 2,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 9,
        }
    );

    assert_eq!(
        entries,
        &[
            entry("file1", Ignored(Expendable), Symlink),
            entry("file2", Untracked, Symlink),
            entry("ignored", Ignored(Expendable), Directory),
            entry("ignored-must-be-dir", Ignored(Expendable), Directory),
            entry("src/file", Untracked, File),
            entry("src1", Ignored(Expendable), Symlink),
            entry("src2", Untracked, Symlink), /* marked as src2/ in .gitignore */
        ],
        "by default, symlinks are counted as files only, even if they point to a directory, when handled by the exclude machinery"
    );

    let ((out, _root), entries) = collect(&root, None, |keep, ctx| {
        walk(
            &root,
            ctx,
            gix_dir::walk::Options {
                emit_ignored: Some(Matching),
                symlinks_to_directories_are_ignored_like_directories: true,
                ..options()
            },
            keep,
        )
    });
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 2,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 9,
        }
    );

    assert_eq!(
        entries,
        &[
            entry("file1", Ignored(Expendable), Symlink),
            entry("file2", Untracked, Symlink),
            entry("ignored", Ignored(Expendable), Directory),
            entry("ignored-must-be-dir", Ignored(Expendable), Directory),
            entry("src/file", Untracked, File),
            entry("src1", Ignored(Expendable), Symlink),
            entry("src2", Ignored(Expendable), Symlink), /* marked as src2/ in .gitignore */
        ],
        "with libgit2 compatibility enabled, symlinks to directories are treated like a directory, not symlink"
    );
    Ok(())
}

#[test]
fn root_may_not_lead_through_symlinks() -> TestResult {
    for (name, intermediate, normalized_intermediate) in [
        ("immediate-breakout-symlink", "", ""),
        ("breakout-symlink", "hide", "hide"),
        ("breakout-symlink", "hide/../hide", "hide"),
    ] {
        let root = fixture_in("many-symlinks", name);
        let troot = root.join(intermediate).join("breakout").join("child");
        let err = try_collect_filtered_opts_collect_with_root(
            &root,
            None,
            Some(&troot),
            |keep, ctx| walk(&root, ctx, options(), keep),
            None::<&str>,
            Default::default(),
        )
        .expect_err("symlinks in the traversal root are invalid");
        assert!(
            err.is_validation(),
            "symlinks in the traversal root are invalid: {err:#}"
        );
        assert_eq!(
            err.metadata().next().and_then(|values| values.get("path")),
            Some(&MetadataValue::Path(
                root.join(normalized_intermediate).join("breakout")
            )),
            "the metadata names the normalized symlink component, not the requested descendant"
        );
    }
    Ok(())
}

#[test]
fn inferred_root_through_a_symlink_selects_nothing() -> TestResult {
    let root = fixture_in("many-symlinks", "inferred-traversal-root");
    for (spec, baseline) in [("link/", "clean-link"), ("link/child/", "clean-child")] {
        let ((_, traversal_root), entries) = try_collect_filtered(
            &root,
            None,
            |keep, ctx| {
                walk(
                    &root,
                    ctx,
                    walk::Options {
                        for_deletion: Some(ForDeletionMode::default()),
                        ..options()
                    },
                    keep,
                )
            },
            [spec],
        )?;
        let baseline = std::fs::read_to_string(root.join(".git").join(baseline))?;
        assert_eq!(traversal_root, root, "the inferred root is only an optimization");
        assert_eq!(
            entries.len(),
            baseline.lines().count(),
            "Git cleans no paths for {spec}"
        );
    }
    let root = fixture_in("many-symlinks", "cached-directory-symlink");
    let ((out, _), entries) = try_collect_filtered(
        &root,
        None,
        |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    emit_tracked: true,
                    ..options()
                },
                keep,
            )
        },
        ["cached/"],
    )?;
    assert_eq!(
        out.read_dir_calls, 0,
        "the index cannot turn a rejected symlink into a directory"
    );
    assert!(
        entries.is_empty(),
        "the ordinary walk emits nothing through the symlink"
    );
    Ok(())
}

#[test]
fn traversal_root_setup_errors_preserve_the_native_path() -> TestResult {
    let root = fixture("empty");
    let outside = root.join("../outside");
    let missing = root.join("missing");
    for (requested, failed, is_validation) in [
        (outside.clone(), outside, true),
        (missing.join("child"), missing, false),
    ] {
        let err = try_collect_filtered_opts_collect_with_root(
            &root,
            None,
            Some(&requested),
            |keep, ctx| walk(&root, ctx, options(), keep),
            None::<&str>,
            Default::default(),
        )
        .expect_err("an escaping or nonexistent traversal root cannot be walked");
        assert_eq!(
            err.is_validation(),
            is_validation,
            "only the escaping path fails validation: {err:#}"
        );
        assert_eq!(
            err.metadata().next().and_then(|values| values.get("path")),
            Some(&MetadataValue::Path(failed)),
            "the metadata names the rejected root or the component whose metadata could not be read"
        );
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn deletion_preflight_errors_preserve_the_native_path() -> TestResult {
    let root = fixture("empty");
    let invalid = fixture("just-a-file").join("child");
    for (worktree, git_dir, cwd, operation) in [
        (invalid.as_path(), root.as_path(), root.as_path(), "worktree"),
        (&root, &invalid, &root, "Git directory"),
        (&root, &root, &invalid, "current directory"),
    ] {
        let err = try_collect(&root, None, |keep, ctx| {
            walk(
                worktree,
                walk::Context {
                    git_dir_realpath: git_dir,
                    current_dir: cwd,
                    index: ctx.index,
                    ignore_case_index_lookup: None,
                    pathspec: ctx.pathspec,
                    pathspec_attributes: &mut |_, _, _, _| unreachable!("preflight does not read attributes"),
                    excludes: None,
                    objects: ctx.objects,
                    explicit_traversal_root: None,
                    cached_listing: None,
                },
                walk::Options {
                    for_deletion: Some(ForDeletionMode::default()),
                    ..options()
                },
                keep,
            )
        })
        .expect_err("deletion cannot proceed when canonicalizing the path fails with ENOTDIR");
        assert_eq!(
            err.downcast_any_ref::<std::io::Error>().map(std::io::Error::kind),
            Some(std::io::ErrorKind::NotADirectory),
            "resolving the {operation} retains the OS error: {err:#}"
        );
        assert_eq!(
            err.metadata().next().and_then(|values| values.get("path")),
            Some(&MetadataValue::from(invalid.as_path())),
            "resolving the {operation} reports the path passed to canonicalize"
        );
    }
    Ok(())
}

#[cfg(windows)]
#[test]
fn walks_honor_the_selected_junction_mode_even_for_deletion() -> TestResult {
    let root = gix_testtools::scripted_fixture_read_only("windows_junction_walk.sh")?.join("worktree");
    let junction = root.join("junction");
    let nested = junction.join("nested");
    let baseline = std::fs::read_to_string(root.join(".git/status.baseline"))?;
    let expected: Vec<_> = baseline.lines().collect();
    assert_eq!(
        expected,
        ["?? junction/nested/file"],
        "Git reports the untracked file under the worktree's junction path"
    );

    let collect = |traversal_root, pathspec: Option<&str>, opts| {
        try_collect_filtered_opts_collect_with_root(
            &root,
            None,
            traversal_root,
            |keep, ctx| walk(&root, ctx, opts, keep),
            pathspec,
            Default::default(),
        )
    };
    let nested_pathspec = Some("junction/nested/");
    for for_deletion in [None, Some(ForDeletionMode::default())] {
        let opts = walk::Options {
            for_deletion,
            ..options()
        };
        assert_eq!(
            collect(None, None, opts)?.1,
            [entry("junction", Untracked, Symlink)],
            "junctions are leaves by default (for_deletion={for_deletion:?})"
        );
        let err = collect(Some(junction.as_path()), None, opts)
            .expect_err("strict walks reject an explicit root through a junction");
        assert!(err.is_validation(), "the traversal root fails validation: {err:?}");
        assert!(
            collect(None, nested_pathspec, opts)?.1.is_empty(),
            "an inferred root through a rejected junction selects nothing"
        );

        let follow = walk::Options {
            junctions: gix_fs::symlink::Junctions::Allow,
            ..opts
        };
        for (traversal_root, pathspec, expected_root) in [
            (None, None, root.as_path()),
            (Some(junction.as_path()), None, junction.as_path()),
            (None, nested_pathspec, nested.as_path()),
        ] {
            let ((_, actual_root), entries) = collect(traversal_root, pathspec, follow)?;
            assert_eq!(actual_root, expected_root, "the walk starts at the selected root");
            let mut actual = Vec::new();
            for (entry, _) in entries {
                assert_eq!(entry.status, Untracked, "the junction child is untracked");
                assert_eq!(entry.disk_kind, Some(File), "the junction child is a regular file");
                actual.push(format!("?? {}", entry.rela_path));
            }
            assert_eq!(
                actual, expected,
                "the walk preserves Git's worktree-relative path (root={expected_root:?}, for_deletion={for_deletion:?})"
            );
        }
    }
    Ok(())
}

#[test]
fn root_may_be_a_symlink_if_it_is_the_worktree() -> TestResult {
    let root = fixture_in("many-symlinks", "worktree-root-is-symlink");
    let ((_out, _root), entries) = collect(&root, None, |keep, ctx| {
        walk(
            &root,
            ctx,
            gix_dir::walk::Options {
                emit_ignored: Some(Matching),
                symlinks_to_directories_are_ignored_like_directories: true,
                ..options()
            },
            keep,
        )
    });

    assert_eq!(
        entries,
        &[
            entry("file1", Ignored(Expendable), Symlink),
            entry("file2", Untracked, Symlink),
            entry("ignored", Ignored(Expendable), Directory),
            entry("ignored-must-be-dir", Ignored(Expendable), Directory),
            entry("src/file", Untracked, File),
            entry("src1", Ignored(Expendable), Symlink),
            entry("src2", Ignored(Expendable), Symlink), /* marked as src2/ in .gitignore */
        ],
        "it traversed the directory normally - without this capability, symlinked repos can't be traversed"
    );
    Ok(())
}

#[test]
fn prepared_deletion_roots_protect_the_same_paths_as_a_standalone_walk() -> TestResult {
    let root = fixture_in("many-symlinks", "worktree-root-is-symlink");

    let opts = walk::Options {
        for_deletion: Some(ForDeletionMode::default()),
        ..options()
    };
    let run = |prepared: bool| {
        try_collect_filtered_opts_collect(
            &root,
            None,
            |keep, ctx| {
                if prepared {
                    walk::DeletionRoots::new(&root, ctx.git_dir_realpath)?.walk(ctx, opts, keep)
                } else {
                    walk(&root, ctx, opts, keep)
                }
            },
            None::<&str>,
            Options::git_dir("src"),
        )
    };
    let result = run(true)?;
    assert_eq!(
        result,
        run(false)?,
        "preparation preserves the traversal root and selection"
    );
    let ((_, traversal_root), entries) = result;
    assert_eq!(traversal_root, root, "the caller sees the original worktree spelling");
    assert!(!entries.is_empty());
    assert!(!entries.iter().any(|(entry, _)| entry.rela_path.starts_with(b"src/")));
    Ok(())
}

#[test]
#[cfg(unix)]
fn deletion_uses_the_observed_type_of_a_cached_directory() -> TestResult {
    let root = fixture_in("many-symlinks", "cached-directory-symlink");
    let ((out, _root), entries) = try_collect_filtered(
        &root,
        Some(&root),
        |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    for_deletion: Some(ForDeletionMode::default()),
                    ..options()
                },
                keep,
            )
        },
        ["cached"],
    )?;
    assert_eq!(out.read_dir_calls, 1, "cleanup only visits the worktree root");
    assert_eq!(
        entries,
        [entry("cached", Untracked, Symlink)
            .with_index_kind(Directory)
            .with_match(Verbatim)],
        "cleanup classifies the symlink as a leaf even with an up-to-date index entry below it"
    );
    Ok(())
}

#[test]
#[cfg(unix)]
fn assume_unchanged_submodule_replaced_with_symlink_is_hidden() -> TestResult {
    let root = fixture_in("many-symlinks", "submodule-assume-unchanged-symlink");
    let ((out, _root), entries) = try_collect_filtered_opts_collect(
        &root,
        None,
        |keep, ctx| walk(&root, ctx, options(), keep),
        None::<&str>,
        Options {
            fresh_index: false,
            ..Default::default()
        },
    )?;

    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 1,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 3,
        }
    );
    assert!(
        entries.is_empty(),
        "assume-unchanged entries should use index type information and stay hidden"
    );
    Ok(())
}

#[test]
#[cfg(unix)]
fn submodule_replaced_with_symlink_without_assume_unchanged_stays_tracked() -> TestResult {
    let root = fixture_in("many-symlinks", "submodule-symlink");
    assert_eq!(
        gix_testtools::git(&root, "ls-files --others")?,
        "",
        "Git still tracks a gitlink replaced with a symlink"
    );
    let ((out, _root), entries) = try_collect_filtered_opts_collect(
        &root,
        None,
        |keep, ctx| walk(&root, ctx, options(), keep),
        None::<&str>,
        Options {
            fresh_index: false,
            ..Default::default()
        },
    )?;

    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 1,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 3,
        }
    );
    assert!(
        entries.is_empty(),
        "a tracked gitlink replaced by a symlink is not emitted as untracked"
    );
    Ok(())
}

#[test]
fn should_interrupt_works_even_in_empty_directories() {
    struct Interrupt(AtomicBool);

    impl walk::Delegate for Interrupt {
        fn should_interrupt(&self) -> bool {
            self.0.load(Ordering::Relaxed)
        }

        fn can_recurse(&mut self, _: EntryRef<'_>, default: bool) -> bool {
            default
        }

        fn emit(&mut self, _: EntryRef<'_>, _: Option<entry::Status>) -> walk::Action {
            panic!("a cancelled walk must not emit entries")
        }
    }

    for (root, pathspec) in [
        (fixture("empty"), None),
        (fixture_in("many-symlinks", "inferred-traversal-root"), Some("link/")),
    ] {
        let err = try_collect_filtered_opts(
            &root,
            None,
            None,
            None,
            |delegate, ctx| walk(&root, ctx, options(), delegate),
            pathspec,
            &mut Interrupt(AtomicBool::new(true)),
            Options::default(),
        )
        .expect_err("the interrupt flag stops a walk before it returns any entries");
        assert!(err.is_cancelled(), "the caller requested cancellation");
        assert!(
            !err.is_retryable() && !err.can_retry(),
            "cancellation stops rather than retries"
        );
    }
}

#[test]
fn delegate_can_interrupt_a_walk_before_or_during_emission() {
    struct Interrupt {
        recurse: bool,
        interrupted: std::cell::Cell<bool>,
    }

    impl walk::Delegate for Interrupt {
        fn should_interrupt(&self) -> bool {
            self.interrupted.replace(true)
        }

        fn can_recurse(&mut self, _: EntryRef<'_>, _: bool) -> bool {
            self.recurse
        }

        fn emit(&mut self, _: EntryRef<'_>, _: Option<entry::Status>) -> walk::Action {
            panic!("a cancelled walk must stop before emitting an entry")
        }
    }

    let root = fixture("submodule");
    for recurse in [true, false] {
        let err = try_collect_filtered_opts(
            &root,
            None,
            None,
            None,
            |delegate, ctx| walk(&root, ctx, options(), delegate),
            None::<&str>,
            &mut Interrupt {
                recurse,
                interrupted: (!recurse).into(),
            },
            Options::default(),
        )
        .expect_err("the delegate can cancel before an entry is emitted, even without recursion");
        assert!(
            err.is_cancelled(),
            "the delegate requested cancellation (recurse={recurse})"
        );
    }

    struct InterruptAfterFirst(usize);

    impl walk::Delegate for InterruptAfterFirst {
        fn should_interrupt(&self) -> bool {
            self.0 != 0
        }

        fn can_recurse(&mut self, _: EntryRef<'_>, default: bool) -> bool {
            default
        }

        fn emit(&mut self, _: EntryRef<'_>, _: Option<entry::Status>) -> walk::Action {
            self.0 += 1;
            std::ops::ControlFlow::Continue(())
        }
    }

    let root = fixture("only-untracked");
    for emit_untracked in [Matching, CollapseDirectory] {
        let mut delegate = InterruptAfterFirst(0);
        let result = try_collect_filtered_opts(
            &root,
            None,
            None,
            None,
            |delegate, ctx| {
                walk(
                    &root,
                    ctx,
                    walk::Options {
                        emit_untracked,
                        ..options()
                    },
                    delegate,
                )
            },
            ["a", "b"],
            &mut delegate,
            Options::default(),
        );
        assert_eq!(
            delegate.0, 1,
            "the delegate interrupts after the first entry ({emit_untracked:?})"
        );
        let err = result.expect_err("interruption during emission cancels the walk");
        assert!(err.is_cancelled(), "the delegate requested cancellation");
    }

    struct InterruptOnTrackedDirectory(bool);

    impl walk::Delegate for InterruptOnTrackedDirectory {
        fn should_interrupt(&self) -> bool {
            self.0
        }

        fn can_recurse(&mut self, entry: EntryRef<'_>, _: bool) -> bool {
            if entry.rela_path.as_ref() == "a/b" {
                assert_eq!(entry.status, Tracked, "the last child is filtered as tracked");
                self.0 = true;
            }
            !self.0
        }

        fn emit(&mut self, _: EntryRef<'_>, _: Option<entry::Status>) -> walk::Action {
            panic!("the tracked child is filtered")
        }
    }

    let root = fixture("uninitialized-submodules-with-files");
    let err = try_collect_filtered_opts(
        &root,
        None,
        Some(&root.join("a")),
        None,
        |delegate, ctx| walk(&root, ctx, options(), delegate),
        None::<&str>,
        &mut InterruptOnTrackedDirectory(false),
        Options::default(),
    )
    .expect_err("cancellation is reported even when the last child is filtered");
    assert!(err.is_cancelled(), "the delegate requested cancellation");
}

#[test]
fn empty_root() -> TestResult {
    let root = fixture("empty");
    let ((out, _root), entries) = collect(&root, None, |keep, ctx| walk(&root, ctx, options(), keep));
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 1,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 1,
        }
    );
    assert_eq!(
        entries.len(),
        0,
        "by default, nothing is shown as the directory is empty"
    );

    let ((out, _root), entries) = collect(&root, None, |keep, ctx| {
        walk(
            &root,
            ctx,
            walk::Options {
                emit_empty_directories: true,
                ..options()
            },
            keep,
        )
    });
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 1,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 1,
        }
    );
    assert_eq!(
        entries,
        [entry("", Untracked, Directory).with_property(EmptyDirectory)],
        "this is how we can indicate the worktree is entirely untracked"
    );
    Ok(())
}

#[test]
fn complex_empty() -> TestResult {
    let root = fixture("complex-empty");
    let ((out, _root), entries) = collect(&root, None, |keep, ctx| walk(&root, ctx, options_emit_all(), keep));
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 9,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 5,
        }
    );
    assert_eq!(
        entries,
        &[
            entry("dirs-and-files/dir/file", Untracked, File),
            entry("dirs-and-files/sub", Untracked, Directory).with_property(EmptyDirectory),
            entry("empty-toplevel", Untracked, Directory).with_property(EmptyDirectory),
            entry("only-dirs/other", Untracked, Directory).with_property(EmptyDirectory),
            entry("only-dirs/sub/subsub", Untracked, Directory).with_property(EmptyDirectory),
        ],
        "we see each and every directory, and get it classified as empty as it's set to be emitted"
    );

    let ((out, _root), entries) = collect(&root, None, |keep, ctx| {
        walk(
            &root,
            ctx,
            walk::Options {
                emit_empty_directories: false,
                ..options()
            },
            keep,
        )
    });
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 9,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 5,
        }
    );
    assert_eq!(
        entries,
        &[entry("dirs-and-files/dir/file", Untracked, File),],
        "by default, no empty directory shows up"
    );

    let ((out, _root), entries) = collect(&root, None, |keep, ctx| {
        walk(
            &root,
            ctx,
            walk::Options {
                emit_empty_directories: true,
                emit_untracked: CollapseDirectory,
                ..options()
            },
            keep,
        )
    });
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 9,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 9,
        }
    );
    assert_eq!(
        entries,
        &[
            entry("dirs-and-files", Untracked, Directory),
            entry("empty-toplevel", Untracked, Directory).with_property(EmptyDirectory),
            entry("only-dirs", Untracked, Directory).with_property(EmptyDirectory),
        ],
        "empty directories collapse just fine"
    );

    let (_, entries) = collect(&root, None, |keep, ctx| {
        walk(
            &root,
            ctx,
            walk::Options {
                emit_empty_directories: false,
                emit_untracked: CollapseDirectory,
                ..options()
            },
            keep,
        )
    });
    assert_eq!(
        entries,
        &[entry("dirs-and-files", Untracked, Directory)],
        "a tree of only empty directories is skipped when empty directories aren't emitted, \
         just like Git treats it as clean (https://github.com/GitoxideLabs/gitoxide/issues/2490)"
    );
    Ok(())
}

#[test]
fn ignored_entries_dont_make_a_collapsed_directory_of_empty_ones_untracked() -> TestResult {
    let root = fixture("ignored-and-empty");
    let (_, entries) = collect(&root, None, |keep, ctx| {
        walk(
            &root,
            ctx,
            walk::Options {
                emit_empty_directories: false,
                emit_untracked: CollapseDirectory,
                ..options()
            },
            keep,
        )
    });
    assert_eq!(
        entries,
        &[entry("with-file", Untracked, Directory)],
        "directories holding only ignored entries and empty directories have no untracked file, \
         and are skipped like a tree of only empty directories"
    );

    let (_, entries) = collect(&root, None, |keep, ctx| {
        walk(
            &root,
            ctx,
            walk::Options {
                emit_empty_directories: true,
                emit_untracked: CollapseDirectory,
                ..options()
            },
            keep,
        )
    });
    assert_eq!(
        entries,
        &[
            entry("dir-and-empty", Untracked, Directory).with_property(EmptyDirectory),
            entry("file-and-empty", Untracked, Directory).with_property(EmptyDirectory),
            entry("nested", Untracked, Directory).with_property(EmptyDirectory),
            entry("with-file", Untracked, Directory),
        ],
        "they collapse as empty directories, and the one with an untracked file as before"
    );

    let pathspec_root = fixture("ignored-and-empty-pathspec");
    for (root, mode, baseline, pathspec, emit_collapsed) in [
        (&root, None, "no", None, false),
        (&root, Some(Matching), "matching", None, false),
        (&root, Some(Matching), "matching", None, true),
        (&root, Some(CollapseDirectory), "traditional", None, false),
        (
            &pathspec_root,
            Some(CollapseDirectory),
            "traditional-d",
            Some("d"),
            false,
        ),
        (&pathspec_root, Some(CollapseDirectory), "traditional", None, false),
        (
            &pathspec_root,
            Some(CollapseDirectory),
            "traditional-exclude-file",
            Some(":(exclude)with-content/cache/leaf/file"),
            false,
        ),
    ] {
        let (_, mut entries) = try_collect_filtered(
            root,
            None,
            |keep, ctx| {
                walk(
                    root,
                    ctx,
                    walk::Options {
                        emit_ignored: mode,
                        ignored_directories: mode.map_or(IgnoredDirectories::Opaque, |mode| {
                            IgnoredDirectories::Inspect {
                                check_empty: mode == CollapseDirectory,
                            }
                        }),
                        emit_untracked: CollapseDirectory,
                        emit_collapsed,
                        ..options()
                    },
                    keep,
                )
            },
            pathspec,
        )?;
        if emit_collapsed {
            // Status skips entries already represented by a visible directory summary.
            entries.retain(|(_, dir_status)| dir_status.is_none());
        }
        let git_status = std::fs::read_to_string(root.join(format!(".git/baseline-status-{baseline}")))?;
        let mut expected: Vec<_> = git_status.lines().collect();
        expected.sort_unstable();
        assert_eq!(
            untracked_and_ignored_status_lines(&entries),
            expected,
            "paths match Git status baseline {baseline} (pathspec: {pathspec:?}, emit_collapsed: {emit_collapsed:?})"
        );
    }

    for (emit_untracked, check_empty, expected) in [
        (
            CollapseDirectory,
            false,
            &["!! cache/", "!! d/", "!! only-ignored/", "!! with-content/"][..],
        ),
        (Matching, true, &["!! with-content/"][..]),
        (
            Matching,
            false,
            &[
                "!! cache/",
                "!! d/cache/",
                "!! d/nested/cache/",
                "!! only-ignored/",
                "!! with-content/",
            ][..],
        ),
    ] {
        let ((out, _), entries) = try_collect(&pathspec_root, None, |keep, ctx| {
            walk(
                &pathspec_root,
                ctx,
                walk::Options {
                    emit_ignored: Some(CollapseDirectory),
                    emit_untracked,
                    ignored_directories: IgnoredDirectories::Inspect { check_empty },
                    ..options()
                },
                keep,
            )
        })?;
        if !check_empty {
            assert_eq!(out.read_dir_calls, 7, "skip mode opens only unignored directories");
        }
        assert_eq!(
            untracked_and_ignored_status_lines(&entries),
            expected,
            "collapsed ignored output (untracked: {emit_untracked:?}, check empty: {check_empty})"
        );
    }
    Ok(())
}

#[test]
fn ignored_nested_repository_counts_as_content_for_collapse() -> TestResult {
    let root = fixture("ignored-repository-and-empty");
    let run_walk = |keep: &mut dyn walk::Delegate, ctx: walk::Context<'_>| {
        walk(
            &root,
            ctx,
            walk::Options {
                emit_ignored: Some(CollapseDirectory),
                ignored_directories: IgnoredDirectories::Inspect { check_empty: true },
                emit_untracked: CollapseDirectory,
                emit_collapsed: true,
                ..options()
            },
            keep,
        )
    };
    let (_, entries) = try_collect_filtered(&root, None, run_walk, Some("d"))?;

    let (standalone, collapsed): (Vec<_>, Vec<_>) = entries.into_iter().partition(|(_, status)| status.is_none());
    let git_status = std::fs::read_to_string(root.join(".git/baseline-status-traditional"))?;
    assert_eq!(
        untracked_and_ignored_status_lines(&standalone),
        git_status.lines().collect::<Vec<_>>(),
        "the ignored repository makes its parent appear in collapsed status, as in Git"
    );
    assert_eq!(
        collapsed,
        [entryps_dirstat(
            "d/cache",
            Ignored(Expendable),
            Repository,
            Prefix,
            Ignored(Expendable)
        )],
        "the repository is a single collapsed entry carrying its ignored parent's status"
    );

    let (_, mut entries) = try_collect_filtered(&root, None, run_walk, Some(":(exclude)opaque/cache/repo/.git"))?;
    entries.retain(|(_, status)| status.is_none());
    let git_status = std::fs::read_to_string(root.join(".git/baseline-status-traditional-exclude-metadata"))?;
    assert_eq!(
        untracked_and_ignored_status_lines(&entries),
        git_status.lines().collect::<Vec<_>>(),
        "excluding repository metadata leaves the repository eligible to prove the ignored subtree has content"
    );
    Ok(())
}

#[test]
fn tracked_directory_with_missing_file_keeps_ignored_children_visible() -> TestResult {
    let root = fixture("tracked-with-ignored-and-empty");
    let baseline = std::fs::read_to_string(root.join(".git/baseline-status-traditional"))?;
    let expected: Vec<_> = baseline
        .lines()
        .filter(|line| line.starts_with("!! ") || line.starts_with("?? "))
        .collect();

    for emit_collapsed in [false, true] {
        let (_, entries) = try_collect_filtered_opts_collect(
            &root,
            None,
            |keep, ctx| {
                walk(
                    &root,
                    ctx,
                    walk::Options {
                        emit_ignored: Some(CollapseDirectory),
                        emit_untracked: CollapseDirectory,
                        emit_collapsed,
                        ..options()
                    },
                    keep,
                )
            },
            None::<&str>,
            Options {
                fresh_index: false,
                ..Default::default()
            },
        )?;
        assert_eq!(
            untracked_and_ignored_status_lines(&entries),
            expected,
            "the ignored file is reported directly as in Git (emit_collapsed: {emit_collapsed:?})"
        );
    }
    Ok(())
}

fn untracked_and_ignored_status_lines(entries: &[(gix_dir::Entry, Option<entry::Status>)]) -> Vec<String> {
    let mut lines = Vec::with_capacity(entries.len());
    for (entry, dir_status) in entries {
        assert_eq!(
            *dir_status, None,
            "status displays entries outside a collapsed directory"
        );
        let status = match entry.status {
            Ignored(_) => "!!",
            Untracked => "??",
            status => unreachable!("unexpected status {status:?}"),
        };
        let slash = if entry.disk_kind == Some(Directory) { "/" } else { "" };
        lines.push(format!("{status} {}{slash}", entry.rela_path));
    }
    lines.sort_unstable();
    lines
}

#[test]
fn deletion_never_offers_a_directory_skipped_by_the_delegate() -> TestResult {
    struct SkipSubtree {
        directory: &'static str,
        emitted: Vec<gix_testtools::bstr::BString>,
    }

    impl walk::Delegate for SkipSubtree {
        fn should_interrupt(&self) -> bool {
            false
        }

        fn can_recurse(&mut self, entry: EntryRef<'_>, default: bool) -> bool {
            default && entry.rela_path.as_ref() != self.directory
        }

        fn emit(&mut self, entry: EntryRef<'_>, _: Option<entry::Status>) -> walk::Action {
            self.emitted.push(entry.rela_path.into_owned());
            std::ops::ControlFlow::Continue(())
        }
    }

    let root = gix_testtools::scripted_fixture_read_only("collapse-pathspec.sh")?;
    let nested = root.join("part/nested");
    let part_patterns = &["part/", ":(exclude)part/nested/deeper.txt"];
    let symlinked_root = fixture_in("many-symlinks", "worktree-root-is-symlink");
    let src = symlinked_root.join("src");
    for (root, start, directory, patterns, expected) in [
        (
            &root,
            Some(root.as_path()),
            "part/nested",
            &part_patterns[..],
            &["part/keep.txt"][..],
        ),
        (&root, Some(nested.as_path()), "part/nested", part_patterns, &[][..]),
        (&root, None, "tree", &["tree/nested/"], &[][..]),
        (&symlinked_root, Some(src.as_path()), "", &["src/"], &[][..]),
        (&symlinked_root, Some(symlinked_root.as_path()), "", &["src/"], &[][..]),
        (
            &symlinked_root,
            Some(src.as_path()),
            "elsewhere",
            &["src/"],
            &["src"][..],
        ),
    ] {
        let mut delegate = SkipSubtree {
            directory,
            emitted: Vec::new(),
        };
        try_collect_filtered_opts(
            root,
            None,
            start,
            None,
            |delegate, ctx| {
                walk(
                    root,
                    ctx,
                    walk::Options {
                        emit_untracked: CollapseDirectory,
                        for_deletion: Some(ForDeletionMode::default()),
                        ..options()
                    },
                    delegate,
                )
            },
            patterns.iter().copied(),
            &mut delegate,
            Options::default(),
        )?;
        assert_eq!(
            delegate.emitted,
            expected
                .iter()
                .map(|path| gix_testtools::bstr::BString::from(*path))
                .collect::<Vec<_>>(),
            "cleanup honors the veto of {directory:?} from {start:?} with {patterns:?}"
        );
    }
    Ok(())
}

#[test]
fn collapse_respects_pathspec_directory_selection() -> TestResult {
    let root = gix_testtools::scripted_fixture_read_only("collapse-pathspec.sh")?;
    for (case, specs) in [
        ("exclude-tracked-name", &["tracked/candidate", ":(exclude,glob)*/"][..]),
        (
            "exclude-tracked-subtree",
            &["tracked/candidate", ":(exclude)tracked/"][..],
        ),
        ("hidden-empty-subtree", &[":(glob)open/*"][..]),
        ("exact-first", &["part/keep.txt", "part/"][..]),
        ("directory-first", &["part/", "part/keep.txt"][..]),
        ("bare-exact-first", &["part/keep.txt", "part"][..]),
        ("bare-directory-first", &["part", "part/keep.txt"][..]),
        ("bare-with-glob", &["part/*.txt", "part"][..]),
        ("directory-only", &["*/"][..]),
        ("glob-directory-only", &[":(glob)part/*/"][..]),
        ("directory-glob-flat", &[":(glob)singl[e]/"][..]),
        ("directory-glob-unmatched-subtree", &[":(glob)build-o*/"][..]),
        ("directory-glob-unmatched-empty", &[":(glob)empt[y]/"][..]),
        ("directory-glob-union", &[":(glob)part/*", ":(glob)part*/"][..]),
        ("directory-glob-nested-union", &[":(glob)part/*/", ":(glob)part*/"][..]),
        (
            "directory-glob-covered-content",
            &[":(glob)part*/", ":(glob)part/nested/*.txt"][..],
        ),
        ("directory-glob-blocked", &["build*/"][..]),
        ("directory-glob-file", &["build*/", "build-blocked/output"][..]),
        ("exclude-leading", &["part/nested/deeper.txt", ":(exclude,glob)*/"][..]),
        (
            "exclude-inherited",
            &[":(glob)part/*/", ":(exclude)part/nested/deeper.txt"][..],
        ),
        ("exclude-directories", &[":(exclude,glob)*/"][..]),
        ("selected-ancestor", &[":(glob)part/*", ":(glob)part/nested/*.txt"][..]),
        ("extension", &["*.log"][..]),
        ("directory", &["tree/"][..]),
        ("recursive", &[":(glob)tree/**"][..]),
        ("exclude-empty", &["tree/empty/", ":(exclude)tree/empty"][..]),
        ("nonrecursive", &[":(glob)part*", ":(glob)part/keep*"][..]),
        ("exclude-name", &[":(exclude,glob)*"][..]),
        ("exclude-directory-only", &[":(exclude,glob)single/*/"][..]),
        ("immediate", &[":(glob)part/*"][..]),
    ] {
        for (command, prefix, for_deletion) in [
            ("status", "??", None),
            ("clean", "Would remove", Some(ForDeletionMode::default())),
        ] {
            let (_, entries) = try_collect_filtered(
                &root,
                None,
                |keep, ctx| {
                    walk(
                        &root,
                        ctx,
                        walk::Options {
                            emit_untracked: CollapseDirectory,
                            emit_empty_directories: for_deletion.is_some(),
                            for_deletion,
                            ..options()
                        },
                        keep,
                    )
                },
                specs.iter().copied(),
            )?;
            let actual: Vec<_> = untracked_and_ignored_status_lines(&entries)
                .into_iter()
                .map(|line| line.replacen("??", prefix, 1))
                .collect();
            if let Some(expected) = match (command, case) {
                ("status", "bare-exact-first" | "bare-directory-first" | "bare-with-glob") => Some(&["?? part/"][..]),
                ("clean", "bare-exact-first" | "bare-directory-first" | "bare-with-glob") => {
                    Some(&["Would remove part/"][..])
                }
                ("clean", "immediate") => Some(&["Would remove part/keep.txt"][..]),
                ("clean", "hidden-empty-subtree") => Some(&["Would remove open/root.txt"][..]),
                ("clean", "exclude-inherited") => Some(&[][..]),
                ("clean", "directory-glob-union") => Some(&["Would remove part/keep.txt"][..]),
                _ => None,
            } {
                assert_eq!(actual, expected, "{command} honors the full scope of {specs:?}");
            } else {
                let baseline = std::fs::read_to_string(root.join(format!(".git/{command}-{case}")))?;
                let mut expected: Vec<_> = baseline.lines().collect();
                expected.sort_unstable();
                assert_eq!(
                    actual, expected,
                    "directory selection matches Git {command} for {specs:?}"
                );
            }
        }
    }
    Ok(())
}

#[test]
fn emitting_pruned_entries_does_not_change_directory_summaries() -> TestResult {
    let root = gix_testtools::scripted_fixture_read_only("collapse-pathspec.sh")?;
    for emit_pruned in [false, true] {
        let (_, entries) = try_collect_filtered(
            &root,
            None,
            |keep, ctx| {
                walk(
                    &root,
                    ctx,
                    walk::Options {
                        emit_untracked: CollapseDirectory,
                        emit_pruned,
                        ..options()
                    },
                    keep,
                )
            },
            ["part", ":(exclude)part/keep.txt"],
        )?;
        let selected: Vec<_> = entries
            .into_iter()
            .filter(|(entry, _)| !entry.status.is_pruned() && entry.pathspec_match.is_some_and(|m| m != Excluded))
            .collect();
        assert_eq!(
            untracked_and_ignored_status_lines(&selected),
            ["?? part/"],
            "diagnostic entries leave the status summary intact (emit_pruned={emit_pruned})"
        );
    }
    Ok(())
}

#[test]
fn deletion_summaries_preserve_ignored_children() -> TestResult {
    let root = gix_testtools::scripted_fixture_read_only("collapse-deletion.sh")?;
    for (ignored_for_deletion, patterns, expected) in [
        (
            IgnoredForDeletion::None,
            &["build/"][..],
            std::fs::read_to_string(root.join(".git/clean"))?,
        ),
        (
            IgnoredForDeletion::Expendable,
            &["build/"][..],
            std::fs::read_to_string(root.join(".git/clean-ignored"))?,
        ),
        (
            IgnoredForDeletion::Expendable,
            &[":(exclude)build/sub/cache/keep", ":(exclude)hidden/keep"][..],
            "Would remove build/output
Would remove build/sub/cache/remove
Would remove build/sub/keep
"
            .to_owned(),
        ),
    ] {
        let (_, mut entries) = try_collect_filtered(
            &root,
            None,
            |keep, ctx| {
                walk(
                    &root,
                    ctx,
                    walk::Options {
                        emit_untracked: CollapseDirectory,
                        emit_ignored: Some(CollapseDirectory),
                        emit_empty_directories: true,
                        for_deletion: Some(ForDeletionMode::default()),
                        ignored_for_deletion,
                        ..options()
                    },
                    keep,
                )
            },
            patterns.iter().copied(),
        )?;
        entries.retain(|(entry, _)| {
            entry.disk_kind != Some(Repository)
                && (entry.status == Untracked
                    || (entry.status == Ignored(Expendable) && ignored_for_deletion == IgnoredForDeletion::Expendable))
        });
        let mut actual: Vec<_> = untracked_and_ignored_status_lines(&entries)
            .into_iter()
            .map(|line| format!("Would remove {}", &line[3..]))
            .collect();
        actual.sort_unstable();
        assert_eq!(
            actual,
            expected.lines().collect::<Vec<_>>(),
            "cleanup preserves protected paths for {patterns:?} (ignored_for_deletion={ignored_for_deletion:?})"
        );
    }
    Ok(())
}

#[test]
fn deletion_protects_explicit_paths_from_collapsed_and_opaque_candidates() -> TestResult {
    let root = gix_testtools::scripted_fixture_read_only("collapse-deletion.sh")?;
    for (pattern, protected, expected) in [
        ("build/", "BUILD/OUTPUT", &["build/sub"][..]),
        ("hidden/", "HIDDEN/KEEP", &[][..]),
    ] {
        let paths = BTreeSet::from([protected.into()]);
        let (_, entries) = try_collect_filtered(
            &root,
            None,
            |keep, ctx| {
                walk(
                    &root,
                    ctx,
                    walk::Options {
                        ignore_case: true,
                        emit_untracked: CollapseDirectory,
                        emit_ignored: Some(CollapseDirectory),
                        for_deletion: Some(ForDeletionMode::OpaqueIgnoredDirectories),
                        ignored_for_deletion: IgnoredForDeletion::All,
                        protected_paths: Some(&paths),
                        ..options_emit_all()
                    },
                    keep,
                )
            },
            [pattern],
        )?;
        let candidates: Vec<_> = entries
            .iter()
            .filter(|(entry, _)| {
                matches!(entry.status, Untracked | Ignored(_)) && entry.pathspec_match.is_some_and(|m| m != Excluded)
            })
            .map(|(entry, _)| entry.rela_path.as_bstr())
            .collect();
        assert_eq!(
            candidates, expected,
            "protected paths and opaque ancestors survive {pattern}"
        );
    }
    Ok(())
}

#[test]
fn deletion_precomposes_protected_paths_component_by_component() -> TestResult {
    let root = gix_testtools::scripted_fixture_read_only("precompose-deletion.sh")?;
    let paths = BTreeSet::from(["📹/café/índex".into()]);
    let (_, entries) = try_collect_filtered(
        &root,
        None,
        |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    precompose_unicode: true,
                    emit_ignored: Some(CollapseDirectory),
                    for_deletion: Some(ForDeletionMode::OpaqueIgnoredDirectories),
                    ignored_for_deletion: IgnoredForDeletion::All,
                    protected_paths: Some(&paths),
                    ..options_emit_all()
                },
                keep,
            )
        },
        ["📹/"],
    )?;
    let candidates: Vec<_> = entries
        .iter()
        .filter(|(entry, _)| matches!(entry.status, Untracked | Ignored(_)))
        .map(|(entry, _)| entry.rela_path.as_bstr())
        .collect();
    assert_eq!(
        candidates,
        ["📹/café/remove"],
        "only the unprotected sibling is offered for deletion"
    );
    Ok(())
}

#[test]
fn ignored_with_prefix_pathspec_collapses_just_like_untracked() -> TestResult {
    let root = fixture("untracked-and-ignored-for-collapse");
    let ((out, _root), entries) = collect_filtered(
        &root,
        None,
        |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    for_deletion: Some(Default::default()),
                    emit_untracked: CollapseDirectory,
                    emit_ignored: Some(CollapseDirectory),
                    ..options()
                },
                keep,
            )
        },
        ["untracked", "no-match"],
    );

    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 2,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 6,
        }
    );
    assert_eq!(
        entries,
        [entryps("untracked", Untracked, Directory, Prefix)],
        "prefix matches allow untracked directories to collapse"
    );

    let ((out, _root), entries) = collect_filtered(
        &root,
        None,
        |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    for_deletion: Some(Default::default()),
                    ignored_for_deletion: IgnoredForDeletion::Expendable,
                    emit_untracked: CollapseDirectory,
                    emit_ignored: Some(CollapseDirectory),
                    ..options()
                },
                keep,
            )
        },
        ["ignored", "ignored-inside"],
    );

    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 4,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 8,
        }
    );
    assert_eq!(
        entries,
        [
            entryps("ignored", Ignored(Expendable), Directory, Prefix),
            entryps("ignored-inside", Ignored(Expendable), Directory, Prefix)
        ],
        "prefix matches allow ignored directories to collapse as well"
    );
    Ok(())
}

#[test]
fn ignored_collapse_respects_empty_directory_emission() -> TestResult {
    let root = fixture("ignored-with-only-empty-dirs");
    for (emit_empty_directories, expected) in [
        (false, vec![]),
        (true, vec![entryps("target", Ignored(Expendable), Directory, Prefix)]),
    ] {
        let ((out, _), entries) = try_collect_filtered(
            &root,
            None,
            |keep, ctx| {
                walk(
                    &root,
                    ctx,
                    walk::Options {
                        emit_ignored: Some(CollapseDirectory),
                        ignored_directories: IgnoredDirectories::Inspect { check_empty: false },
                        emit_empty_directories,
                        ..options()
                    },
                    keep,
                )
            },
            ["target"],
        )?;
        assert_eq!(
            out,
            walk::Outcome {
                read_dir_calls: 5,
                read_dir_errors: 0,
                cached_dir_listings: 0,
                returned_entries: entries.len(),
                seen_entries: 6,
            }
        );
        assert_eq!(
            entries, expected,
            "collapsed ignored trees honor emit_empty_directories={emit_empty_directories}"
        );
    }
    Ok(())
}

#[test]
fn ignored_dir_with_cwd_handling() -> TestResult {
    let root = fixture("untracked-and-ignored-for-collapse");
    let ((out, _root), entries) = collect_filtered_with_cwd(
        &root,
        Some(&root.join("ignored")),
        None,
        |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    for_deletion: Some(Default::default()),
                    ignored_for_deletion: IgnoredForDeletion::Expendable,
                    emit_ignored: Some(CollapseDirectory),
                    ..options()
                },
                keep,
            )
        },
        None::<&str>,
    );

    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 2,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 3,
        }
    );
    assert_eq!(
        entries,
        [entryps("ignored", Ignored(Expendable), Directory, Prefix)],
        "even if the traversal root is for deletion, unless the CWD is set it will be collapsed (no special cases)"
    );

    let real_root = gix_path::realpath(&root)?;
    let ((out, _root), entries) = collect_filtered_with_cwd(
        &real_root,
        Some(&real_root.join("ignored")),
        Some("ignored"),
        |keep, ctx| {
            walk(
                &real_root,
                ctx,
                walk::Options {
                    for_deletion: Some(Default::default()),
                    ignored_for_deletion: IgnoredForDeletion::Expendable,
                    emit_ignored: Some(CollapseDirectory),
                    ..options()
                },
                keep,
            )
        },
        None::<&str>,
    );

    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 2,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 2,
        }
    );
    assert_eq!(
        entries,
        [entryps("ignored/b", Ignored(Expendable), File, Prefix),],
        "the traversal starts from the top, but we automatically prevent the 'd' directory from being deleted by stopping its collapse."
    );

    let real_root = gix_path::realpath(fixture("subdir-untracked-and-ignored"))?;
    let ((out, _root), entries) = collect_filtered_with_cwd(
        &real_root,
        None,
        Some("d/d/generated"),
        |keep, ctx| {
            walk(
                &real_root,
                ctx,
                walk::Options {
                    for_deletion: Some(Default::default()),
                    ignored_for_deletion: IgnoredForDeletion::Expendable,
                    emit_ignored: Some(CollapseDirectory),
                    emit_pruned: false,
                    ..options()
                },
                keep,
            )
        },
        Some(":/*generated/*"),
    );

    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 8,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 24
        }
    );
    assert_eq!(
        entries,
        [
            entryps("d/d/generated/b", Ignored(Expendable), File, WildcardMatch),
            entryps("d/generated", Ignored(Expendable), Directory, WildcardMatch),
            entryps("generated", Ignored(Expendable), Directory, WildcardMatch),
        ],
        "'d/d/generated/b' is there because the parent directory isn't allowed to fold due to the CWD rule."
    );

    Ok(())
}

#[test]
fn ignored_with_cwd_handling() -> TestResult {
    let root = gix_path::realpath(fixture("ignored-with-empty"))?;
    let ((out, _root), entries) = collect_filtered_with_cwd(
        &root,
        None,
        None,
        |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    for_deletion: Some(Default::default()),
                    emit_ignored: Some(CollapseDirectory),
                    emit_empty_directories: true,
                    ..options()
                },
                keep,
            )
        },
        None::<&str>,
    );

    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 1,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 3,
        }
    );

    assert_eq!(
        entries,
        [entry("target", Ignored(Expendable), Directory),],
        "the baseline shows the content"
    );

    let ((out, _root), entries) = collect_filtered_with_cwd(
        &root,
        Some(&root),
        Some("target/empty"),
        |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    for_deletion: Some(Default::default()),
                    ignored_for_deletion: IgnoredForDeletion::Expendable,
                    emit_ignored: Some(CollapseDirectory),
                    emit_empty_directories: true,
                    ..options()
                },
                keep,
            )
        },
        Some("target"),
    );

    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 5,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 7,
        }
    );

    assert_eq!(
        entries,
        [
            entryps("target/debug", Ignored(Expendable), Directory, Prefix),
            entryps("target/empty", Ignored(Expendable), Directory, Prefix).with_property(EmptyDirectoryAndCWD),
            entryps("target/release", Ignored(Expendable), Directory, Prefix),
        ],
        "it detects empty as CWD (very special case) and lists it as usual, while also preventing collapse to assure \
         to not accidentally end up trying to delete a parent directory"
    );
    Ok(())
}

#[test]
fn only_untracked_with_cwd_handling() -> TestResult {
    let root = fixture("only-untracked");
    let ((out, _root), entries) = collect_filtered_with_cwd(
        &root,
        None,
        None,
        |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    for_deletion: Some(Default::default()),
                    emit_untracked: CollapseDirectory,
                    ..options()
                },
                keep,
            )
        },
        None::<&str>,
    );

    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 3,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 9,
        }
    );
    assert_eq!(
        entries,
        [
            entry("a", Untracked, File),
            entry("b", Untracked, File),
            entry("c", Untracked, File),
            entry("d", Untracked, Directory),
        ],
        "the top-level is never collapsed, as our CWD is the worktree root"
    );

    let ((out, _root), entries) = collect_filtered_with_cwd(
        &root,
        Some(&root.join("d")),
        None,
        |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    for_deletion: Some(Default::default()),
                    emit_untracked: CollapseDirectory,
                    ..options()
                },
                keep,
            )
        },
        None::<&str>,
    );

    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 2,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 5,
        }
    );
    assert_eq!(
        entries,
        [entryps("d", Untracked, Directory, Prefix),],
        "even if the traversal root is for deletion, unless the CWD is set it will be collapsed (no special cases)"
    );

    let real_root = gix_path::realpath(&root)?;
    let ((out, _root), entries) = collect_filtered_with_cwd(
        &real_root,
        Some(&real_root),
        Some("d"),
        |keep, ctx| {
            walk(
                &real_root,
                ctx,
                walk::Options {
                    for_deletion: Some(Default::default()),
                    emit_untracked: CollapseDirectory,
                    ..options()
                },
                keep,
            )
        },
        None::<&str>,
    );

    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 3,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 8,
        }
    );
    assert_eq!(
        entries,
        [
            entry("a", Untracked, File),
            entry("b", Untracked, File),
            entry("c", Untracked, File),
            entry("d/a", Untracked, File),
            entry("d/b", Untracked, File),
            entry("d/d", Untracked, Directory),
        ],
        "the traversal starts from the top, but we automatically prevent the 'd' directory from being deleted by stopping its collapse."
    );

    let ((out, _root), entries) = collect_filtered_with_cwd(
        &real_root,
        None,
        Some("d"),
        |keep, ctx| {
            walk(
                &real_root,
                ctx,
                walk::Options {
                    for_deletion: Some(Default::default()),
                    emit_untracked: CollapseDirectory,
                    ..options()
                },
                keep,
            )
        },
        Some("../d/"),
    );

    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 2,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 4,
        }
    );
    assert_eq!(
        entries,
        [
            entryps("d/a", Untracked, File, Prefix),
            entryps("d/b", Untracked, File, Prefix),
            entryps("d/d", Untracked, Directory, Prefix),
        ],
        "this will correctly detect that the pathspec leads back into our CWD, which wouldn't be the case otherwise"
    );

    Ok(())
}

#[test]
fn only_untracked_with_pathspec() -> TestResult {
    let root = fixture("only-untracked");
    let ((out, _root), entries) = collect_filtered(
        &root,
        None,
        |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    for_deletion: Some(Default::default()),
                    emit_untracked: CollapseDirectory,
                    ..options()
                },
                keep,
            )
        },
        Some("d/"),
    );

    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 2,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 5,
        }
    );
    assert_eq!(
        entries,
        [entryps("d", Untracked, Directory, Prefix)],
        "this is equivalent as if we use a prefix, as we end up starting the traversal from 'd'"
    );

    let ((out, _root), entries) = collect_filtered(
        &root,
        None,
        |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    for_deletion: None,
                    emit_untracked: CollapseDirectory,
                    ..options()
                },
                keep,
            )
        },
        Some("d/"),
    );

    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 2,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 5,
        }
    );
    assert_eq!(
        entries,
        [entryps("d", Untracked, Directory, Prefix)],
        "When not deleting things, it's once again the same effect as with a prefix"
    );
    Ok(())
}

#[test]
fn only_untracked_with_prefix_deletion() -> TestResult {
    let root = fixture("only-untracked");
    let troot = root.join("d");
    let ((out, _root), entries) = collect(&root, Some(&troot), |keep, ctx| {
        walk(
            &root,
            ctx,
            walk::Options {
                for_deletion: Some(Default::default()),
                emit_untracked: CollapseDirectory,
                ..options()
            },
            keep,
        )
    });
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 2,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 5,
        }
    );
    assert_eq!(
        entries,
        [entryps("d", Untracked, Directory, Prefix),],
        "This is like being inside of 'd', but the CWD is now explicit so we happily fold"
    );

    let ((out, _root), entries) = collect(&root, Some(&troot), |keep, ctx| {
        walk(
            &root,
            ctx,
            walk::Options {
                for_deletion: None,
                emit_untracked: CollapseDirectory,
                ..options()
            },
            keep,
        )
    });
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 2,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 5,
        }
    );
    assert_eq!(
        entries,
        [entryps("d", Untracked, Directory, Prefix)],
        "However, when not deleting, we can collapse, as we could still add all with 'git add .'"
    );
    Ok(())
}

#[test]
fn only_untracked() -> TestResult {
    let root = fixture("only-untracked");
    let ((out, _root), entries) = collect(&root, None, |keep, ctx| walk(&root, ctx, options(), keep));
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 3,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 7,
        }
    );
    assert_eq!(
        entries,
        [
            entry("a", Untracked, File),
            entry("b", Untracked, File),
            entry("c", Untracked, File),
            entry("d/a", Untracked, File),
            entry("d/b", Untracked, File),
            entry("d/d/a", Untracked, File),
        ]
    );

    let ((out, _root), entries) =
        collect_filtered(&root, None, |keep, ctx| walk(&root, ctx, options(), keep), Some("d/*"));
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 2,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 3,
        }
    );
    assert_eq!(
        entries,
        [
            entryps("d/a", Untracked, File, WildcardMatch),
            entryps("d/b", Untracked, File, WildcardMatch),
            entryps("d/d/a", Untracked, File, WildcardMatch),
        ]
    );

    let ((out, _root), entries) = collect(&root, None, |keep, ctx| {
        walk(
            &root,
            ctx,
            walk::Options {
                emit_untracked: CollapseDirectory,
                ..options()
            },
            keep,
        )
    });
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 3,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 7 + 2,
        },
        "There are 2 extra directories that we fold into, but ultimately discard"
    );
    assert_eq!(
        entries,
        [
            entry("a", Untracked, File),
            entry("b", Untracked, File),
            entry("c", Untracked, File),
            entry("d", Untracked, Directory),
        ]
    );
    Ok(())
}

#[test]
fn only_untracked_explicit_pathspec_selection() -> TestResult {
    let root = fixture("only-untracked");
    let ((out, _root), entries) = collect_filtered(
        &root,
        None,
        |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    emit_untracked: Matching,
                    ..options()
                },
                keep,
            )
        },
        ["d/a", "d/d/a"],
    );
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 2,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 3,
        },
    );
    assert_eq!(
        entries,
        [
            entryps("d/a", Untracked, File, Verbatim),
            entryps("d/d/a", Untracked, File, Verbatim)
        ],
        "this works just like expected, as nothing is collapsed anyway"
    );

    let ((out, _root), entries) = collect_filtered(
        &root,
        None,
        |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    emit_untracked: CollapseDirectory,
                    emit_pruned: true,
                    ..options()
                },
                keep,
            )
        },
        ["d/a", "d/d/a"],
    );
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 2,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 3,
        },
        "no collapsing happens"
    );
    assert_eq!(
        entries,
        [
            entryps("d/a", Untracked, File, Verbatim),
            entry_nokind("d/b", Pruned),
            entryps("d/d/a", Untracked, File, Verbatim)
        ],
        "we actually want to mention the entries that matched the pathspec precisely, so two of them would be needed here \
        while preventing the directory collapse from happening"
    );

    let ((out, _root), entries) = collect_filtered(
        &root,
        None,
        |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    emit_untracked: CollapseDirectory,
                    ..options()
                },
                keep,
            )
        },
        Some("d/*"),
    );
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 2,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 2 + 3,
        },
        "collapsing happens just like Git"
    );
    assert_eq!(
        entries,
        [entryps("d", Untracked, Directory, WildcardMatch),],
        "wildcard matches on the top-level without deletion show just the top level"
    );
    Ok(())
}

#[test]
fn expendable_and_precious() -> TestResult {
    let root = fixture("expendable-and-precious");
    let ((out, _root), entries) = collect(&root, None, |keep, ctx| walk(&root, ctx, options_emit_all(), keep));
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 6,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 18,
        }
    );
    assert_eq!(
        entries,
        [
            entry_nokind(".git", Pruned).with_property(DotGit).with_match(Always),
            entry(".gitignore", Tracked, File),
            entry("a.o", Ignored(Expendable), File),
            entry("all-expendable", Ignored(Expendable), Directory),
            entry("all-expendable-by-filematch/e.o", Ignored(Expendable), File),
            entry("all-expendable-by-filematch/f.o", Ignored(Expendable), File),
            entry("all-precious", Ignored(Precious), Directory),
            entry("all-precious-by-filematch/a.precious", Ignored(Precious), File),
            entry("all-precious-by-filematch/b.precious", Ignored(Precious), File),
            entry("mixed/b.o", Ignored(Expendable), File),
            entry("mixed/precious", Ignored(Precious), File),
            entry("precious", Ignored(Precious), File),
            entry("some-expendable/file", Tracked, File),
            entry("some-expendable/file.o", Ignored(Expendable), File),
            entry("some-expendable/new", Untracked, File),
            entry("some-precious/file", Tracked, File),
            entry("some-precious/file.precious", Ignored(Precious), File),
            entry("some-precious/new", Untracked, File),
        ],
        "listing everything is a 'matching' preset, which is among the most efficient."
    );

    let ((out, _root), entries) = collect(&root, None, |keep, ctx| {
        walk(
            &root,
            ctx,
            walk::Options {
                emit_ignored: Some(CollapseDirectory),
                ignored_directories: IgnoredDirectories::Inspect { check_empty: true },
                emit_tracked: true,
                ..options()
            },
            keep,
        )
    });
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 6 + 2,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 18 + 2,
        },
        "collapsed ignored output also checks the skipped all-expendable and all-precious directories"
    );

    assert_eq!(
        entries,
        [
            entry(".gitignore", Tracked, File),
            entry("a.o", Ignored(Expendable), File),
            entry("all-expendable", Ignored(Expendable), Directory),
            entry("all-expendable-by-filematch", Ignored(Expendable), Directory),
            entry("all-precious", Ignored(Precious), Directory),
            entry("all-precious-by-filematch", Ignored(Precious), Directory),
            entry("mixed/b.o", Ignored(Expendable), File),
            entry("mixed/precious", Ignored(Precious), File),
            entry("precious", Ignored(Precious), File),
            entry("some-expendable/file", Tracked, File),
            entry("some-expendable/file.o", Ignored(Expendable), File),
            entry("some-expendable/new", Untracked, File),
            entry("some-precious/file", Tracked, File),
            entry("some-precious/file.precious", Ignored(Precious), File),
            entry("some-precious/new", Untracked, File),
        ],
        "those that have tracked and ignored won't be collapsed, nor will be folders that have mixed precious and ignored files,\
        those with all files of one type will be collapsed though"
    );

    let ((out, _root), entries) = collect(&root, None, |keep, ctx| {
        walk(
            &root,
            ctx,
            walk::Options {
                emit_ignored: None,
                emit_untracked: CollapseDirectory,
                emit_tracked: false,
                ..options()
            },
            keep,
        )
    });
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 6,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 16 + 2,
        }
    );

    assert_eq!(
        entries,
        [
            entry("some-expendable/new", Untracked, File),
            entry("some-precious/new", Untracked, File),
        ],
        "even with collapsing, once there is a tracked file in the directory, we show the untracked file directly"
    );

    let root = fixture("expendable-and-precious-with-empty");
    let (_, entries) = try_collect(&root, None, |keep, ctx| {
        walk(
            &root,
            ctx,
            walk::Options {
                emit_ignored: Some(CollapseDirectory),
                emit_untracked: CollapseDirectory,
                ..options()
            },
            keep,
        )
    })?;
    assert_eq!(
        entries,
        [
            entry("a/b/file.o", Ignored(Expendable), File),
            entry("a/b/file.precious", Ignored(Precious), File),
            entry("a/other.o", Ignored(Expendable), File),
        ],
        "both ignore kinds in b prevent a from collapsing into an expendable directory"
    );
    Ok(())
}

#[test]
fn subdir_untracked() -> TestResult {
    let root = fixture("subdir-untracked");
    let ((out, _root), entries) = collect(&root, None, |keep, ctx| walk(&root, ctx, options(), keep));
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 3,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 7,
        }
    );
    assert_eq!(entries, [entry("d/d/a", Untracked, File)]);

    let ((out, actual_root), entries) = try_collect_filtered_opts_collect_with_root(
        &root,
        None,
        Some(&root),
        |keep, ctx| walk(&root, ctx, options(), keep),
        Some("d/d/*"),
        Default::default(),
    )?;
    assert_eq!(actual_root, root);
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 3,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 7,
        },
        "pruning has no actual effect here as there is no extra directories that could be avoided"
    );
    assert_eq!(entries, &[entryps("d/d/a", Untracked, File, WildcardMatch)]);

    let ((out, _root), entries) = collect(&root, None, |keep, ctx| {
        walk(
            &root,
            ctx,
            walk::Options {
                emit_untracked: CollapseDirectory,
                ..options()
            },
            keep,
        )
    });
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 3,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 7 + 1,
        },
        "there is a folded directory we added"
    );
    assert_eq!(entries, [entry("d/d", Untracked, Directory)]);
    Ok(())
}

#[test]
fn only_untracked_from_subdir() -> TestResult {
    let root = fixture("only-untracked");
    let troot = root.join("d").join("d");
    let ((out, _root), entries) = collect(&root, Some(&troot), |keep, ctx| walk(&root, ctx, options(), keep));
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 1,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 1,
        }
    );
    assert_eq!(
        entries,
        [entryps("d/d/a", Untracked, File, Prefix)],
        "even from subdirs, paths are worktree relative"
    );
    Ok(())
}

#[test]
fn untracked_and_ignored_pathspec_guidance() -> TestResult {
    for for_deletion in [None, Some(Default::default())] {
        let root = fixture("subdir-untracked-and-ignored");
        let collect = |emit_ignored| {
            collect_filtered(
                &root,
                None,
                |keep, ctx| {
                    walk(
                        &root,
                        ctx,
                        walk::Options {
                            emit_ignored,
                            ignored_directories: IgnoredDirectories::Inspect { check_empty: false },
                            for_deletion,
                            ignored_for_deletion: IgnoredForDeletion::Expendable,
                            ..options()
                        },
                        keep,
                    )
                },
                Some("d/d/generated/b"),
            )
        };
        let ((out, _root), entries) = collect(Some(CollapseDirectory));
        assert_eq!(
            out,
            walk::Outcome {
                read_dir_calls: 1,
                read_dir_errors: 0,
                cached_dir_listings: 0,
                returned_entries: entries.len(),
                seen_entries: 1,
            },
            "we have to read the parent directory, just like git, as we can't assume a directory"
        );
        assert_eq!(
            entries,
            [entryps("d/d/generated/b", Ignored(Expendable), File, Verbatim)],
            "inspection finds a selected ignored file without collapsing it"
        );
        let ((hidden, _), entries) = collect(None);
        assert_eq!(
            hidden.read_dir_calls, out.read_dir_calls,
            "hiding output keeps inspection"
        );
        assert!(entries.is_empty(), "we only selected an ignored file");
    }

    struct ForceIgnoredDescent(walk::delegate::Collect);

    impl walk::Delegate for ForceIgnoredDescent {
        fn should_interrupt(&self) -> bool {
            false
        }

        fn can_recurse(&mut self, entry: EntryRef<'_>, default: bool) -> bool {
            default || entry.rela_path.as_ref() == "d/d/generated"
        }

        fn emit(&mut self, entry: EntryRef<'_>, summary: Option<entry::Status>) -> walk::Action {
            self.0.emit(entry, summary)
        }
    }

    let root = fixture("subdir-untracked-and-ignored");
    for (start, reads) in [(root.join("d/d"), 1), (root.join("d/d/generated/b"), 0)] {
        for emit_ignored in [None, Some(Matching), Some(CollapseDirectory)] {
            let mut delegate = ForceIgnoredDescent(Default::default());
            let (out, _) = try_collect_filtered_opts(
                &root,
                None,
                Some(&start),
                None,
                |keep, ctx| {
                    walk(
                        &root,
                        ctx,
                        walk::Options {
                            emit_ignored,
                            ..options()
                        },
                        keep,
                    )
                },
                Some("d/d/generated"),
                &mut delegate,
                Default::default(),
            )?;
            assert_eq!(
                out.read_dir_calls, reads,
                "the ignored directory stays opaque when walking from {start:?} with {emit_ignored:?}"
            );
            let expected = if emit_ignored.is_some() {
                &["!! d/d/generated/"][..]
            } else {
                &[]
            };
            assert_eq!(
                untracked_and_ignored_status_lines(&delegate.0.into_entries_by_path()),
                expected,
                "only reporting depends on the emission mode"
            );
        }
    }
    Ok(())
}

#[test]
fn untracked_and_ignored_for_deletion_negative_wildcard_spec() -> TestResult {
    let root = fixture("subdir-untracked-and-ignored");
    let ((out, _root), entries) = collect_filtered(
        &root,
        None,
        |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    emit_ignored: Some(CollapseDirectory),
                    emit_untracked: CollapseDirectory,
                    emit_pruned: true,
                    for_deletion: Some(Default::default()),
                    ..options()
                },
                keep,
            )
        },
        Some(":!*generated*"),
    );
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 5,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 23,
        },
    );
    assert_eq!(
        entries,
        [
            entry_nokind(".git", Pruned).with_property(DotGit).with_match(Always),
            entry(".gitignore", Untracked, File),
            entry("a.o", Ignored(Expendable), File),
            entry("b.o", Ignored(Expendable), File),
            entry("c.o", Ignored(Expendable), File),
            entry("d/a.o", Ignored(Expendable), File),
            entry("d/b.o", Ignored(Expendable), File),
            entry("d/d/a", Untracked, File),
            entry("d/d/a.o", Ignored(Expendable), File),
            entry("d/d/b.o", Ignored(Expendable), File),
            entryps("d/d/generated", Ignored(Expendable), Directory, Excluded),
            entryps("d/generated", Ignored(Expendable), Directory, Excluded),
            entryps("generated", Ignored(Expendable), Directory, Excluded),
            entry("objs", Ignored(Expendable), Directory),
        ],
        "'generated' folders are excluded, and collapsing is done where possible. \
         Note that Git wants to incorrectly delete `d/d` as it doesn't see the excluded \
         ignored file inside, which would incorrectly delete something the users didn't want deleted."
    );
    Ok(())
}

#[test]
fn untracked_and_ignored_for_deletion_positive_wildcard_spec() -> TestResult {
    let root = fixture("subdir-untracked-and-ignored");
    let ((out, _root), entries) = collect_filtered(
        &root,
        None,
        |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    emit_ignored: Some(CollapseDirectory),
                    emit_untracked: CollapseDirectory,
                    emit_pruned: true,
                    for_deletion: Some(Default::default()),
                    ignored_for_deletion: IgnoredForDeletion::Expendable,
                    ..options()
                },
                keep,
            )
        },
        Some("*generated*"),
    );
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 8,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 25,
        },
    );
    assert_eq!(
        entries,
        [
            entry_nokind(".git", Pruned).no_kind().with_property(DotGit),
            entry_nomatch(".gitignore", Pruned, File),
            entry_nomatch("a.o", Ignored(Expendable), File),
            entry_nomatch("b.o", Ignored(Expendable), File),
            entry_nomatch("c.o", Ignored(Expendable), File),
            entry_nomatch("d/a.o", Ignored(Expendable), File),
            entry_nomatch("d/b.o", Ignored(Expendable), File),
            entry_nomatch("d/d/a", Pruned, File),
            entry_nomatch("d/d/a.o", Ignored(Expendable), File),
            entry_nomatch("d/d/b.o", Ignored(Expendable), File),
            entryps("d/d/generated", Ignored(Expendable), Directory, WildcardMatch),
            entryps("d/generated", Ignored(Expendable), Directory, WildcardMatch),
            entryps("generated", Ignored(Expendable), Directory, WildcardMatch),
            entry_nomatch("objs/a.o", Ignored(Expendable), File),
            entry_nomatch("objs/b.o", Ignored(Expendable), File),
            entry_nomatch("objs/sub/other.o", Ignored(Expendable), File),
        ],
        "'generated' folders are included, and collapsing is done where possible"
    );
    Ok(())
}

#[test]
fn untracked_and_ignored_for_deletion_nonmatching_wildcard_spec() -> TestResult {
    let root = fixture("subdir-untracked-and-ignored");
    let ((out, _root), entries) = collect_filtered(
        &root,
        None,
        |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    emit_ignored: Some(CollapseDirectory),
                    emit_untracked: CollapseDirectory,
                    emit_pruned: true,
                    for_deletion: Some(Default::default()),
                    ignored_for_deletion: IgnoredForDeletion::Expendable,
                    ..options()
                },
                keep,
            )
        },
        Some("*foo*"),
    );
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 8,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 22,
        },
    );
    assert_eq!(
        entries,
        [
            entry_nokind(".git", Pruned).no_match().with_property(DotGit),
            entry_nomatch(".gitignore", Pruned, File),
            entry_nomatch("a.o", Ignored(Expendable), File),
            entry_nomatch("b.o", Ignored(Expendable), File),
            entry_nomatch("c.o", Ignored(Expendable), File),
            entry_nomatch("d/a.o", Ignored(Expendable), File),
            entry_nomatch("d/b.o", Ignored(Expendable), File),
            entry_nomatch("d/d/a", Pruned, File),
            entry_nomatch("d/d/a.o", Ignored(Expendable), File),
            entry_nomatch("d/d/b.o", Ignored(Expendable), File),
            entry_nomatch("d/d/generated/b", Ignored(Expendable), File),
            entry_nomatch("d/generated/b", Ignored(Expendable), File),
            entry_nomatch("generated/a", Ignored(Expendable), File),
            entry_nomatch("generated/a.o", Ignored(Expendable), File),
            entry_nomatch("objs/a.o", Ignored(Expendable), File),
            entry_nomatch("objs/b.o", Ignored(Expendable), File),
            entry_nomatch("objs/sub/other.o", Ignored(Expendable), File),
        ],
        "an unmatched pathspec leaves the individual pruned paths visible"
    );
    Ok(())
}
#[test]
fn nested_precious_repo_respects_wildcards() -> TestResult {
    let root = fixture("precious-nested-repository");
    for for_deletion in [
        Some(ForDeletionMode::FindNonBareRepositoriesInIgnoredDirectories),
        Some(ForDeletionMode::FindRepositoriesInIgnoredDirectories),
    ] {
        let (_out, entries) = collect_filtered(
            &root,
            None,
            |keep, ctx| {
                walk(
                    &root,
                    ctx,
                    walk::Options {
                        emit_ignored: Some(CollapseDirectory),
                        emit_untracked: CollapseDirectory,
                        emit_pruned: false,
                        for_deletion,
                        ..options()
                    },
                    keep,
                )
            },
            Some("*foo/"),
        );
        // NOTE: do not use `_out` as `.git` directory contents can change, it's controlled by Git, causing flakiness.

        assert_eq!(entries, [], "nothing matches, of course");
    }
    Ok(())
}

#[test]
fn nested_ignored_dirs_for_deletion_nonmatching_wildcard_spec() -> TestResult {
    let root = fixture("ignored-dir-nested-minimal");
    let (_out, entries) = collect_filtered(
        &root,
        None,
        |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    emit_ignored: Some(CollapseDirectory),
                    emit_untracked: CollapseDirectory,
                    emit_pruned: false,
                    for_deletion: Some(Default::default()),
                    ..options()
                },
                keep,
            )
        },
        Some("*foo*"),
    );
    // NOTE: do not use `_out` as `.git` directory contents can change, it's controlled by Git, causing flakiness.

    assert_eq!(
        entries,
        [],
        "it figures out that nothing actually matches, even though it has to check everything"
    );

    let (_out, entries) = collect_filtered(
        &root,
        None,
        |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    emit_ignored: Some(CollapseDirectory),
                    emit_untracked: CollapseDirectory,
                    emit_pruned: true,
                    for_deletion: Some(Default::default()),
                    ..options()
                },
                keep,
            )
        },
        Some("*foo*"),
    );
    // NOTE: do not use `_out` as `.git` directory contents can change, it's controlled by Git, causing flakiness.

    assert_eq!(
        entries,
        [
            entry_nokind(".git", Pruned).with_property(DotGit),
            entry_nomatch(".gitignore", Pruned, File),
            entry_nomatch("bare", Pruned, Repository),
            entry_nomatch("dir", Ignored(Expendable), Directory),
        ],
        "pruned entries are visible while ignored directories outside the deletion scope stay opaque"
    );
    Ok(())
}

#[test]
fn expendable_and_precious_in_ignored_dir_with_pathspec() -> TestResult {
    let root = fixture("expendable-and-precious-nested-in-ignored-dir");
    let ((out, _root), entries) = collect(&root, None, |keep, ctx| {
        walk(
            &root,
            ctx,
            walk::Options {
                emit_ignored: Some(CollapseDirectory),
                emit_untracked: CollapseDirectory,
                emit_pruned: true,
                emit_tracked: true,
                for_deletion: Some(Default::default()),
                ..options()
            },
            keep,
        )
    });
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 2,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 5,
        },
    );

    assert_eq!(
        entries,
        [
            entry_nokind(".git", Pruned).with_property(DotGit).with_match(Always),
            entry(".gitignore", Tracked, File).with_index_kind(File),
            entry("ignored", Ignored(Expendable), Directory),
            entry("other", Ignored(Expendable), Directory),
        ],
        "without pathspec, it collapses completely. \
         It's interesting that 'other' claims to be ignored - due to the collapse of `other/ignored` it inherits the sub-directory status.\
         However, it's what we want, compared to the alternative of leaving it empty, and then detecting it as empty\
         the next time we run."
    );

    let (_, entries) = collect_filtered(
        &root,
        None,
        |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    emit_ignored: Some(CollapseDirectory),
                    emit_untracked: CollapseDirectory,
                    emit_pruned: true,
                    for_deletion: Some(Default::default()),
                    ignored_for_deletion: IgnoredForDeletion::Expendable,
                    ..options()
                },
                keep,
            )
        },
        Some("*ignored*"),
    );
    assert_eq!(
        entries,
        [
            entry_nokind(".git", Pruned).with_property(DotGit).no_match(),
            entryps("ignored/d", Pruned, Repository, WildcardMatch),
            entryps("other/ignored", Ignored(Expendable), Directory, WildcardMatch),
        ],
        "precious descendants protect the repository even when the wildcard selects it for ignored cleanup"
    );

    let ((out, _root), entries) = collect_filtered(
        &root,
        None,
        |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    emit_ignored: Some(CollapseDirectory),
                    ignored_directories: IgnoredDirectories::Inspect { check_empty: true },
                    emit_untracked: CollapseDirectory,
                    emit_pruned: true,
                    recurse_repositories: true,
                    ..options()
                },
                keep,
            )
        },
        Some("*ignored*"),
    );
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 9,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 17,
        },
    );

    assert_eq!(
        entries,
        [
            entry_nokind(".git", Pruned).with_property(DotGit).no_match(),
            entry_nokind("ignored/d/.git", Pruned)
                .with_property(DotGit)
                .with_match(WildcardMatch),
            entryps("ignored/d/.gitignore", Ignored(Expendable), File, WildcardMatch),
            entryps("ignored/d/a.o", Ignored(Expendable), File, WildcardMatch),
            entryps(
                "ignored/d/all-expendable",
                Ignored(Expendable),
                Directory,
                WildcardMatch
            ),
            entryps("ignored/d/all-precious", Ignored(Precious), Directory, WildcardMatch),
            entryps("ignored/d/mixed/b.o", Ignored(Expendable), File, WildcardMatch),
            entryps("ignored/d/mixed/precious", Ignored(Precious), File, WildcardMatch),
            entryps("ignored/d/precious", Ignored(Precious), File, WildcardMatch),
            entryps("other/ignored", Ignored(Expendable), Directory, WildcardMatch),
        ],
        "reporting preserves more specific precious rules below an ignored directory"
    );
    Ok(())
}

#[test]
fn untracked_and_ignored() -> TestResult {
    let root = fixture("subdir-untracked-and-ignored");
    let ((out, _root), entries) = collect(&root, None, |keep, ctx| {
        walk(
            &root,
            ctx,
            walk::Options {
                emit_ignored: Some(Matching),
                ..options()
            },
            keep,
        )
    });
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 5,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 21,
        },
        "some untracked ones are hidden by default"
    );
    assert_eq!(
        entries,
        [
            entry(".gitignore", Untracked, File),
            entry("a.o", Ignored(Expendable), File),
            entry("b.o", Ignored(Expendable), File),
            entry("c.o", Ignored(Expendable), File),
            entry("d/a.o", Ignored(Expendable), File),
            entry("d/b.o", Ignored(Expendable), File),
            entry("d/d/a", Untracked, File),
            entry("d/d/a.o", Ignored(Expendable), File),
            entry("d/d/b.o", Ignored(Expendable), File),
            entry("d/d/generated", Ignored(Expendable), Directory),
            entry("d/generated", Ignored(Expendable), Directory),
            entry("generated", Ignored(Expendable), Directory),
            entry("objs/a.o", Ignored(Expendable), File),
            entry("objs/b.o", Ignored(Expendable), File),
            entry("objs/sub/other.o", Ignored(Expendable), File),
        ]
    );

    let ((out, _root), entries) = collect_filtered(
        &root,
        None,
        |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    emit_pruned: true,
                    ..options()
                },
                keep,
            )
        },
        Some("**/a*"),
    );
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 5,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 21,
        },
        "basically the same result…"
    );

    assert_eq!(
        entries,
        [
            entry_nokind(".git", Pruned).with_property(DotGit).no_match(),
            entry_nomatch(".gitignore", Pruned, File),
            entryps("d/d/a", Untracked, File, WildcardMatch),
        ],
        "…but with different classification as the ignore file is pruned so it's not untracked anymore"
    );

    let ((out, _root), entries) = collect(&root, None, |keep, ctx| {
        walk(
            &root,
            ctx,
            walk::Options {
                emit_ignored: None,
                emit_untracked: CollapseDirectory,
                ..options()
            },
            keep,
        )
    });
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 5,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 21 + 1,
        },
        "we still encounter the same amount of entries, and 1 folded directory"
    );
    assert_eq!(
        entries,
        [entry(".gitignore", Untracked, File), entry("d/d", Untracked, Directory)],
        "aggregation kicks in here"
    );
    let baseline = std::fs::read_to_string(root.join(".git/baseline-status-no"))?;
    let mut expected: Vec<_> = baseline.lines().collect();
    expected.sort_unstable();
    assert_eq!(
        untracked_and_ignored_status_lines(&entries),
        expected,
        "collapsed untracked paths match git status when ignored entries are hidden"
    );

    let ((out, _root), entries) = collect(&root, None, |keep, ctx| {
        walk(
            &root,
            ctx,
            walk::Options {
                emit_ignored: Some(CollapseDirectory),
                ignored_directories: IgnoredDirectories::Inspect { check_empty: true },
                ..options()
            },
            keep,
        )
    });
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 5 + 3,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 21 + 2,
        },
        "collapsed ignored output checks skipped directories even when untracked files are matched individually"
    );
    assert_eq!(
        entries,
        [
            entry(".gitignore", Untracked, File),
            entry("a.o", Ignored(Expendable), File),
            entry("b.o", Ignored(Expendable), File),
            entry("c.o", Ignored(Expendable), File),
            entry("d/a.o", Ignored(Expendable), File),
            entry("d/b.o", Ignored(Expendable), File),
            entry("d/d/a", Untracked, File),
            entry("d/d/a.o", Ignored(Expendable), File),
            entry("d/d/b.o", Ignored(Expendable), File),
            entry("d/d/generated", Ignored(Expendable), Directory),
            entry("d/generated", Ignored(Expendable), Directory),
            entry("generated", Ignored(Expendable), Directory),
            entry("objs", Ignored(Expendable), Directory),
        ],
        "objects are aggregated"
    );

    let ((out, _root), entries) = collect(&root, None, |keep, ctx| {
        walk(
            &root,
            ctx,
            walk::Options {
                emit_ignored: Some(CollapseDirectory),
                ignored_directories: IgnoredDirectories::Inspect { check_empty: true },
                emit_untracked: CollapseDirectory,
                emit_collapsed: true,
                ..options()
            },
            keep,
        )
    });
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 5 + 3,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 21 + 3,
        },
        "each skipped generated directory gets a content check before collapse"
    );
    assert_eq!(
        entries,
        [
            entry(".gitignore", Untracked, File),
            entry("a.o", Ignored(Expendable), File),
            entry("b.o", Ignored(Expendable), File),
            entry("c.o", Ignored(Expendable), File),
            entry("d/a.o", Ignored(Expendable), File),
            entry("d/b.o", Ignored(Expendable), File),
            entry("d/d", Untracked, Directory),
            entry_dirstat("d/d/a", Untracked, File, Untracked),
            entryps_dirstat("d/d/a.o", Ignored(Expendable), File, Always, Untracked),
            entryps_dirstat("d/d/b.o", Ignored(Expendable), File, Always, Untracked),
            entryps_dirstat("d/d/generated", Ignored(Expendable), Directory, Always, Untracked),
            entry("d/generated", Ignored(Expendable), Directory),
            entry("generated", Ignored(Expendable), Directory),
            entry("objs", Ignored(Expendable), Directory),
            entry_dirstat("objs/a.o", Ignored(Expendable), File, Ignored(Expendable)),
            entry_dirstat("objs/b.o", Ignored(Expendable), File, Ignored(Expendable)),
            entry_dirstat("objs/sub", Ignored(Expendable), Directory, Ignored(Expendable)),
            entry_dirstat("objs/sub/other.o", Ignored(Expendable), File, Ignored(Expendable)),
        ],
        "both kinds of directories collapse, and emitted children identify the status of their directory summary"
    );
    Ok(())
}

#[test]
fn untracked_and_ignored_collapse_handling_mixed() -> TestResult {
    let root = fixture("subdir-untracked-and-ignored");
    let ((out, _root), entries) = collect_filtered(
        &root,
        None,
        |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    emit_ignored: Some(CollapseDirectory),
                    emit_untracked: CollapseDirectory,
                    for_deletion: None,
                    ..options()
                },
                keep,
            )
        },
        Some("d/d/b.o"),
    );
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 1,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 4,
        },
        "it has to read 'd/d' as 'd/d/b.o' isn't a directory candidate"
    );

    assert_eq!(
        entries,
        [entryps("d/d/b.o", Ignored(Expendable), File, Verbatim)],
        "when files are selected individually, they are never collapsed"
    );

    for (spec, pathspec_match) in [("d/d/*", WildcardMatch), ("d/d", Prefix), ("d/d/", Prefix)] {
        let ((out, _root), entries) = try_collect_filtered_opts_collect_with_root(
            &root,
            None,
            Some(&root),
            |keep, ctx| {
                walk(
                    &root,
                    ctx,
                    walk::Options {
                        emit_ignored: Some(CollapseDirectory),
                        ignored_directories: IgnoredDirectories::Inspect { check_empty: true },
                        emit_untracked: CollapseDirectory,
                        for_deletion: None,
                        emit_collapsed: true,
                        ..options()
                    },
                    keep,
                )
            },
            Some(spec),
            Default::default(),
        )?;
        assert_eq!(
            out,
            walk::Outcome {
                read_dir_calls: 4,
                read_dir_errors: 0,
                cached_dir_listings: 0,
                returned_entries: entries.len(),
                seen_entries: 21,
            },
        );

        assert_eq!(
            entries,
            [
                entryps("d/d", Untracked, Directory, pathspec_match),
                entryps_dirstat("d/d/a", Untracked, File, pathspec_match, Untracked),
                entryps_dirstat("d/d/a.o", Ignored(Expendable), File, pathspec_match, Untracked),
                entryps_dirstat("d/d/b.o", Ignored(Expendable), File, pathspec_match, Untracked),
                entryps_dirstat(
                    "d/d/generated",
                    Ignored(Expendable),
                    Directory,
                    pathspec_match,
                    Untracked
                ),
                entryps_dirstat(
                    "d/d/generated/b",
                    Ignored(Expendable),
                    File,
                    pathspec_match,
                    Ignored(Expendable)
                ),
            ],
            "{spec}: a directory-wide match allows collapse while retaining each child's parent status"
        );
    }
    Ok(())
}

#[test]
fn untracked_and_ignored_collapse_handling_mixed_with_prefix() -> TestResult {
    let root = fixture("subdir-untracked-and-ignored");
    let ((out, _root), entries) = collect_filtered(
        &root,
        None,
        |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    emit_ignored: Some(CollapseDirectory),
                    ignored_directories: IgnoredDirectories::Inspect { check_empty: true },
                    emit_untracked: CollapseDirectory,
                    for_deletion: None,
                    emit_collapsed: true,
                    ..options()
                },
                keep,
            )
        },
        Some("d/d"),
    );
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 3,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 11
        },
        "this is not a directory, so the prefix is only 'd', not 'd/d'"
    );

    assert_eq!(
        entries,
        [
            entryps("d/d", Untracked, Directory, Prefix),
            entryps_dirstat("d/d/a", Untracked, File, Prefix, Untracked),
            entryps_dirstat("d/d/a.o", Ignored(Expendable), File, Prefix, Untracked),
            entryps_dirstat("d/d/b.o", Ignored(Expendable), File, Prefix, Untracked),
            entryps_dirstat("d/d/generated", Ignored(Expendable), Directory, Prefix, Untracked),
            entryps_dirstat(
                "d/d/generated/b",
                Ignored(Expendable),
                File,
                Prefix,
                Ignored(Expendable)
            ),
        ],
        "as it's not the top-level anymore (which is 'd', not 'd/d'), we will collapse"
    );

    for (spec, pathspec_match) in [("d/d/*", WildcardMatch), ("d/d/", Prefix)] {
        let ((out, _root), entries) = collect_filtered(
            &root,
            None,
            |keep, ctx| {
                walk(
                    &root,
                    ctx,
                    walk::Options {
                        emit_ignored: Some(CollapseDirectory),
                        ignored_directories: IgnoredDirectories::Inspect { check_empty: true },
                        emit_untracked: CollapseDirectory,
                        for_deletion: None,
                        emit_collapsed: true,
                        ..options()
                    },
                    keep,
                )
            },
            Some(spec),
        );
        assert_eq!(
            out,
            walk::Outcome {
                read_dir_calls: 2,
                read_dir_errors: 0,
                cached_dir_listings: 0,
                returned_entries: entries.len(),
                seen_entries: 6,
            },
        );

        assert_eq!(
            entries,
            [
                entryps("d/d", Untracked, Directory, pathspec_match),
                entryps_dirstat("d/d/a", Untracked, File, pathspec_match, Untracked),
                entryps_dirstat("d/d/a.o", Ignored(Expendable), File, pathspec_match, Untracked),
                entryps_dirstat("d/d/b.o", Ignored(Expendable), File, pathspec_match, Untracked),
                entryps_dirstat(
                    "d/d/generated",
                    Ignored(Expendable),
                    Directory,
                    pathspec_match,
                    Untracked
                ),
                entryps_dirstat(
                    "d/d/generated/b",
                    Ignored(Expendable),
                    File,
                    pathspec_match,
                    Ignored(Expendable)
                ),
            ],
            "{spec}: a directory-wide match allows collapse while retaining each child's parent status"
        );
    }
    // TODO: try for deletion, and prefix combinations
    Ok(())
}

#[test]
fn untracked_and_ignored_collapse_handling_for_deletion_with_wildcards() -> TestResult {
    let root = fixture("subdir-untracked-and-ignored");
    let ((out, _root), entries) = collect_filtered(
        &root,
        None,
        |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    emit_ignored: Some(CollapseDirectory),
                    emit_untracked: CollapseDirectory,
                    for_deletion: Some(Default::default()),
                    ignored_for_deletion: IgnoredForDeletion::Expendable,
                    ..options()
                },
                keep,
            )
        },
        Some("*.o"),
    );
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 8,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 22
        },
    );
    assert_eq!(
        entries,
        [
            entryps("a.o", Ignored(Expendable), File, WildcardMatch),
            entryps("b.o", Ignored(Expendable), File, WildcardMatch),
            entryps("c.o", Ignored(Expendable), File, WildcardMatch),
            entryps("d/a.o", Ignored(Expendable), File, WildcardMatch),
            entryps("d/b.o", Ignored(Expendable), File, WildcardMatch),
            entryps("d/d/a.o", Ignored(Expendable), File, WildcardMatch),
            entryps("d/d/b.o", Ignored(Expendable), File, WildcardMatch),
            entryps("generated/a.o", Ignored(Expendable), File, WildcardMatch),
            entryps("objs/a.o", Ignored(Expendable), File, WildcardMatch),
            entryps("objs/b.o", Ignored(Expendable), File, WildcardMatch),
            entryps("objs/sub/other.o", Ignored(Expendable), File, WildcardMatch),
        ],
        "a file wildcard leaves directories open even when all their contents match"
    );

    let ((out, _root), entries) = collect_filtered(
        &root,
        None,
        |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    emit_ignored: Some(CollapseDirectory),
                    emit_untracked: CollapseDirectory,
                    for_deletion: Some(Default::default()),
                    ignored_for_deletion: IgnoredForDeletion::Expendable,
                    ..options()
                },
                keep,
            )
        },
        Some("*"),
    );
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 8,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 28
        },
    );
    assert_eq!(
        entries,
        [
            entryps(".gitignore", Untracked, File, WildcardMatch),
            entryps("a.o", Ignored(Expendable), File, WildcardMatch),
            entryps("b.o", Ignored(Expendable), File, WildcardMatch),
            entryps("c.o", Ignored(Expendable), File, WildcardMatch),
            entryps("d/a.o", Ignored(Expendable), File, WildcardMatch),
            entryps("d/b.o", Ignored(Expendable), File, WildcardMatch),
            entryps("d/d", Untracked, Directory, WildcardMatch),
            entryps("d/generated", Ignored(Expendable), Directory, WildcardMatch),
            entryps("generated", Ignored(Expendable), Directory, WildcardMatch),
            entryps("objs", Ignored(Expendable), Directory, WildcardMatch),
        ],
        "an unrestricted wildcard lets fully selected directories collapse for deletion"
    );
    Ok(())
}

#[test]
fn untracked_and_ignored_collapse_handling_for_deletion_with_prefix_wildcards() -> TestResult {
    let root = fixture("subdir-untracked-and-ignored");
    let ((out, _root), entries) = collect_filtered(
        &root,
        None,
        |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    emit_ignored: Some(CollapseDirectory),
                    emit_untracked: CollapseDirectory,
                    for_deletion: Some(Default::default()),
                    ignored_for_deletion: IgnoredForDeletion::Expendable,
                    ..options()
                },
                keep,
            )
        },
        Some("generated/*.o"),
    );
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 1,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 2,
        },
    );
    assert_eq!(
        entries,
        [entryps("generated/a.o", Ignored(Expendable), File, WildcardMatch)],
        "this is the same result as '*.o', but limited to a subdirectory"
    );
    Ok(())
}

#[test]
fn untracked_and_ignored_collapse_handling_for_deletion_mixed() -> TestResult {
    let root = fixture("subdir-untracked-and-ignored");
    let ((out, _root), entries) = collect(&root, None, |keep, ctx| {
        walk(
            &root,
            ctx,
            walk::Options {
                emit_ignored: None,
                emit_untracked: CollapseDirectory,
                for_deletion: Some(Default::default()),
                ..options()
            },
            keep,
        )
    });
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 5,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 21,
        },
    );

    assert_eq!(
        entries,
        [entry(".gitignore", Untracked, File), entry("d/d/a", Untracked, File)],
        "ordinary cleanup keeps ignored paths outside untracked candidates"
    );

    let ((out, _root), entries) = collect(&root, None, |keep, ctx| {
        walk(
            &root,
            ctx,
            walk::Options {
                emit_ignored: Some(CollapseDirectory),
                emit_untracked: CollapseDirectory,
                for_deletion: Some(Default::default()),
                ignored_for_deletion: IgnoredForDeletion::Expendable,
                ..options()
            },
            keep,
        )
    });
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 8,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 28,
        },
    );

    assert_eq!(
        entries,
        [
            entry(".gitignore", Untracked, File),
            entry("a.o", Ignored(Expendable), File),
            entry("b.o", Ignored(Expendable), File),
            entry("c.o", Ignored(Expendable), File),
            entry("d/a.o", Ignored(Expendable), File),
            entry("d/b.o", Ignored(Expendable), File),
            entry("d/d", Untracked, Directory),
            entry("d/generated", Ignored(Expendable), Directory),
            entry("generated", Ignored(Expendable), Directory),
            entry("objs", Ignored(Expendable), Directory),
        ],
        "inspecting ignored directories for deletion still allows the same summaries"
    );

    let ((out, _root), entries) = collect_filtered(
        &root,
        None,
        |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    emit_ignored: Some(CollapseDirectory),
                    emit_untracked: CollapseDirectory,
                    for_deletion: Some(Default::default()),
                    ignored_for_deletion: IgnoredForDeletion::Expendable,
                    emit_collapsed: true,
                    ..options()
                },
                keep,
            )
        },
        Some("d/d/*"),
    );
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 2,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 6,
        },
    );

    assert_eq!(
        entries,
        [
            entryps("d/d", Untracked, Directory, WildcardMatch),
            entryps_dirstat("d/d/a", Untracked, File, WildcardMatch, Untracked),
            entryps_dirstat("d/d/a.o", Ignored(Expendable), File, WildcardMatch, Untracked),
            entryps_dirstat("d/d/b.o", Ignored(Expendable), File, WildcardMatch, Untracked),
            entryps_dirstat(
                "d/d/generated",
                Ignored(Expendable),
                Directory,
                WildcardMatch,
                Untracked
            ),
            entryps_dirstat(
                "d/d/generated/b",
                Ignored(Expendable),
                File,
                WildcardMatch,
                Ignored(Expendable)
            ),
        ],
        "the wildcard matches the whole subtree, so both `d/d` and `d/d/generated` collapse"
    );

    let real_root = gix_path::realpath(&root)?;
    let ((out, _root), entries) = collect_filtered_with_cwd(
        &real_root,
        Some(&real_root),
        Some("d/d"),
        |keep, ctx| {
            walk(
                &real_root,
                ctx,
                walk::Options {
                    emit_ignored: Some(CollapseDirectory),
                    emit_untracked: CollapseDirectory,
                    for_deletion: Some(Default::default()),
                    ignored_for_deletion: IgnoredForDeletion::Expendable,
                    ..options()
                },
                keep,
            )
        },
        Some("d/d/*"), // NOTE: this would be '*' in the real world and automatically prefixed, but the test-setup is limited
    );
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 2,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 5,
        },
    );

    assert_eq!(
        entries,
        [
            entryps("d/d/a", Untracked, File, WildcardMatch),
            entryps("d/d/a.o", Ignored(Expendable), File, WildcardMatch),
            entryps("d/d/b.o", Ignored(Expendable), File, WildcardMatch),
            entryps("d/d/generated", Ignored(Expendable), Directory, WildcardMatch),
        ],
        "Now the CWD is 'd/d', which means we can't collapse it."
    );

    let ((out, _root), entries) = collect_filtered(
        &root,
        None,
        |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    emit_ignored: Some(CollapseDirectory),
                    emit_untracked: CollapseDirectory,
                    emit_tracked: true,
                    for_deletion: Some(Default::default()),
                    ignored_for_deletion: IgnoredForDeletion::Expendable,
                    ..options()
                },
                keep,
            )
        },
        Some("d/d/*.o"),
    );
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 2,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 4,
        },
    );

    assert_eq!(
        entries,
        [
            entryps("d/d/a.o", Ignored(Expendable), File, WildcardMatch),
            entryps("d/d/b.o", Ignored(Expendable), File, WildcardMatch),
        ],
        "If the wildcard doesn't match everything, it can't be collapsed"
    );

    let ((out, _root), entries) = collect_filtered(
        &root,
        None,
        |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    emit_ignored: Some(CollapseDirectory),
                    emit_untracked: CollapseDirectory,
                    for_deletion: Some(Default::default()),
                    ignored_for_deletion: IgnoredForDeletion::Expendable,
                    emit_collapsed: true,
                    ..options()
                },
                keep,
            )
        },
        Some("d/d/"),
    );
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 2,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 6,
        },
    );

    assert_eq!(
        entries,
        [
            entryps("d/d", Untracked, Directory, Prefix),
            entryps_dirstat("d/d/a", Untracked, File, Prefix, Untracked),
            entryps_dirstat("d/d/a.o", Ignored(Expendable), File, Prefix, Untracked),
            entryps_dirstat("d/d/b.o", Ignored(Expendable), File, Prefix, Untracked),
            entryps_dirstat("d/d/generated", Ignored(Expendable), Directory, Prefix, Untracked),
            entryps_dirstat(
                "d/d/generated/b",
                Ignored(Expendable),
                File,
                Prefix,
                Ignored(Expendable)
            ),
        ],
        "Now the whole folder is matched and can collapse, as no CWD is set - the prefix-based root isn't special anymore \
        as it is not easily predictable, and has its own rules."
    );

    let ((out, _root), entries) = collect_filtered(
        &root,
        None,
        |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    emit_ignored: None,
                    emit_untracked: CollapseDirectory,
                    for_deletion: Some(Default::default()),
                    ..options()
                },
                keep,
            )
        },
        Some("d/d/"),
    );
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 1,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 4,
        },
    );

    assert_eq!(
        entries,
        [entryps("d/d/a", Untracked, File, Prefix)],
        "a prefix match still leaves unselected ignored directories opaque"
    );
    Ok(())
}

#[test]
fn precious_are_not_expendable() {
    let root = fixture("untracked-and-precious");
    let (_out, entries) = collect(&root, None, |keep, ctx| {
        walk(
            &root,
            ctx,
            walk::Options {
                emit_ignored: Some(Matching),
                emit_untracked: Matching,
                ..options_emit_all()
            },
            keep,
        )
    });
    assert_eq!(
        entries,
        [
            entry_nokind(".git", Pruned).with_property(DotGit).with_match(Always),
            entry(".gitignore", Tracked, File),
            entry("a.o", Ignored(Expendable), File),
            entry("d/a", Tracked, File),
            entry("d/a.o", Ignored(Expendable), File),
            entry("d/b", Tracked, File),
            entry("d/b.o", Ignored(Expendable), File),
            entry("d/d/a.precious", Ignored(Precious), File),
            entry("d/d/new", Untracked, File),
        ],
        "just to have an overview"
    );
    let ((out, _root), entries) = collect(&root, None, |keep, ctx| {
        walk(
            &root,
            ctx,
            walk::Options {
                emit_ignored: Some(CollapseDirectory),
                emit_untracked: CollapseDirectory,
                emit_collapsed: true,
                ..options()
            },
            keep,
        )
    });
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 3,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 10,
        },
    );

    assert_eq!(
        entries,
        [
            entry("a.o", Ignored(Expendable), File),
            entry("d/a.o", Ignored(Expendable), File),
            entry("d/b.o", Ignored(Expendable), File),
            entry("d/d", Untracked, Directory),
            entryps_dirstat("d/d/a.precious", Ignored(Precious), File, Always, Untracked),
            entry_dirstat("d/d/new", Untracked, File, Untracked),
        ],
        "by default precious files are treated no differently than expendable files, which is fine\
            unless you want to delete `d/d`. Then we shouldn't ever see `d/d` and have to deal with \
            a collapsed precious file."
    );

    let ((out, _root), entries) = collect_filtered(
        &root,
        None,
        |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    emit_ignored: Some(CollapseDirectory),
                    emit_untracked: CollapseDirectory,
                    emit_collapsed: true,
                    ..options()
                },
                keep,
            )
        },
        Some("d"),
    );

    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 3,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 10,
        },
        "'d' is assumed to be a file, hence it's stripped to its base '', yielding one more call."
    );

    assert_eq!(
        entries,
        [
            entryps("d/a.o", Ignored(Expendable), File, Prefix),
            entryps("d/b.o", Ignored(Expendable), File, Prefix),
            entryps("d/d", Untracked, Directory, Prefix),
            entryps_dirstat("d/d/a.precious", Ignored(Precious), File, Prefix, Untracked),
            entryps_dirstat("d/d/new", Untracked, File, Prefix, Untracked),
        ],
        "should yield the same entries - note how collapsed directories inherit the pathspec"
    );
    for (equivalent_pathspec, expected_match) in [("d/*", WildcardMatch), ("d/", Prefix)] {
        let ((out, _root), entries) = collect_filtered(
            &root,
            None,
            |keep, ctx| {
                walk(
                    &root,
                    ctx,
                    walk::Options {
                        emit_ignored: Some(CollapseDirectory),
                        emit_untracked: CollapseDirectory,
                        emit_collapsed: true,
                        ..options()
                    },
                    keep,
                )
            },
            Some(equivalent_pathspec),
        );
        assert_eq!(
            out,
            walk::Outcome {
                read_dir_calls: 2,
                read_dir_errors: 0,
                cached_dir_listings: 0,
                returned_entries: entries.len(),
                seen_entries: 7,
            },
            "{equivalent_pathspec}: should yield same result, they also see the 'd' prefix directory"
        );

        assert_eq!(
            entries,
            [
                entryps("d/a.o", Ignored(Expendable), File, expected_match),
                entryps("d/b.o", Ignored(Expendable), File, expected_match),
                entryps("d/d", Untracked, Directory, expected_match),
                entryps_dirstat("d/d/a.precious", Ignored(Precious), File, expected_match, Untracked),
                entryps_dirstat("d/d/new", Untracked, File, expected_match, Untracked),
            ],
            "'{equivalent_pathspec}' should yield the same entries - note how collapsed directories inherit the pathspec"
        );
    }

    let ((out, _root), entries) = collect(&root, None, |keep, ctx| {
        walk(
            &root,
            ctx,
            walk::Options {
                emit_ignored: Some(CollapseDirectory),
                emit_untracked: CollapseDirectory,
                for_deletion: Some(Default::default()),
                ..options()
            },
            keep,
        )
    });
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 3,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 9,
        },
    );

    assert_eq!(
        entries,
        [
            entry("a.o", Ignored(Expendable), File),
            entry("d/a.o", Ignored(Expendable), File),
            entry("d/b.o", Ignored(Expendable), File),
            entry("d/d/a.precious", Ignored(Precious), File),
            entryps("d/d/new", Untracked, File, Always),
        ],
        "If collapses are for deletion, we don't treat precious files like expendable/ignored anymore so they show up individually \
        and prevent collapsing into a folder in the first place"
    );
}

#[test]
#[cfg_attr(
    not(target_vendor = "apple"),
    ignore = "Needs filesystem that folds unicode composition"
)]
fn decomposed_unicode_in_directory_is_returned_precomposed() -> TestResult {
    let root = gix_testtools::tempfile::TempDir::new()?;

    let decomposed = "a\u{308}";
    let precomposed = "ä";
    std::fs::create_dir(root.path().join(decomposed))?;
    std::fs::write(root.path().join(decomposed).join(decomposed), [])?;

    let ((out, _root), entries) = collect(root.path(), None, |keep, ctx| {
        walk(
            root.path(),
            ctx,
            walk::Options {
                precompose_unicode: true,
                ..options()
            },
            keep,
        )
    });

    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 2,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 1,
        }
    );
    assert_eq!(
        entries,
        [entry(format!("{precomposed}/{precomposed}").as_str(), Untracked, File)],
        "even root paths are returned precomposed then"
    );

    let troot = root.path().join(decomposed);
    let ((out, _root), entries) = collect(root.path(), Some(&troot), |keep, ctx| {
        walk(
            root.path(),
            ctx,
            walk::Options {
                precompose_unicode: false,
                ..options()
            },
            keep,
        )
    });
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 1,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 1,
        },
        "note how it starts directly in the right repository"
    );
    assert_eq!(
        entries,
        [entryps(
            format!("{decomposed}/{decomposed}").as_str(),
            Untracked,
            File,
            Prefix
        )],
        "if disabled, it stays decomposed as provided"
    );
    Ok(())
}

#[test]
fn worktree_root_can_be_symlink() -> TestResult {
    let root = fixture_in("many-symlinks", "symlink-to-breakout-symlink");
    let troot = root.join("file");
    let ((out, _root), entries) = try_collect_filtered_opts_collect_with_root(
        &root,
        None,
        Some(&troot),
        |keep, ctx| walk(&root, ctx, options(), keep),
        None::<&str>,
        Default::default(),
    )?;
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 0,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 1,
        }
    );
    assert_eq!(
        entries,
        [entry("file", Untracked, File)],
        "it allows symlinks for the worktree itself"
    );
    Ok(())
}

#[test]
fn root_may_not_go_through_dot_git() -> TestResult {
    let root = fixture("with-nested-dot-git");
    for (dir, expected_pathspec) in [("", Some(Verbatim)), ("subdir", None)] {
        let troot = root.join("dir").join(".git").join(dir);
        let ((out, _root), entries) = collect(&root, Some(&troot), |keep, ctx| {
            walk(&root, ctx, options_emit_all(), keep)
        });
        assert_eq!(
            out,
            walk::Outcome {
                read_dir_calls: 0,
                read_dir_errors: 0,
                cached_dir_listings: 0,
                returned_entries: entries.len(),
                seen_entries: 1,
            }
        );
        assert_eq!(
            entries,
            [{
                let mut e = entry("dir/.git", Pruned, Directory).with_property(DotGit);
                e.0.pathspec_match = expected_pathspec;
                e
            }],
            "{dir}: no traversal happened as root passes though .git"
        );
    }
    Ok(())
}

#[test]
fn root_at_submodule_repository_allows_walk() -> TestResult {
    let root = fixture("repo-with-submodule");
    let troot = root.join("submodule");
    let ((out, _root), entries) = try_collect_filtered_opts_collect_with_root(
        &troot,
        None,
        Some(&troot),
        |keep, ctx| {
            walk(
                &troot,
                ctx,
                walk::Options {
                    emit_tracked: true,
                    emit_untracked: Matching,
                    ..options()
                },
                keep,
            )
        },
        None::<&str>,
        Options::git_dir("../.git/modules/submodule"),
    )?;

    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 2,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 3,
        }
    );

    assert_eq!(
        entries,
        [entry("dir/file", Tracked, File), entry("untracked", Untracked, File)],
        "this is a special case to allow walking submodules specifically, like a normal repository"
    );
    Ok(())
}

#[test]
fn root_in_submodule_repository_allows_walk() -> TestResult {
    let root = fixture("repo-with-submodule");
    let troot = root.join("submodule");
    let ((out, _root), entries) = try_collect_filtered_opts_collect_with_root(
        &troot,
        None,
        Some(&troot.join("dir")),
        |keep, ctx| {
            walk(
                &troot,
                ctx,
                walk::Options {
                    emit_tracked: true,
                    emit_untracked: Matching,
                    ..options()
                },
                keep,
            )
        },
        None::<&str>,
        Options::git_dir("../.git/modules/submodule"),
    )?;

    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 1,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 1,
        }
    );

    assert_eq!(
        entries,
        [entry("dir/file", Tracked, File)],
        "it's also working if the traversal root is inside the subdmodule"
    );
    Ok(())
}

#[test]
fn root_in_submodule_from_superproject_repository_allows_walk() -> TestResult {
    let root = fixture("repo-with-submodule");
    let troot = root.join("submodule").join("dir");
    let ((out, _root), entries) = try_collect_filtered_opts_collect_with_root(
        &root,
        None,
        Some(&troot),
        |keep, ctx| {
            walk(
                &troot,
                ctx,
                walk::Options {
                    emit_tracked: true,
                    emit_untracked: Matching,
                    ..options()
                },
                keep,
            )
        },
        None::<&str>,
        Default::default(),
    )?;

    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 1,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 1,
        }
    );

    assert_eq!(
        entries,
        [entry("file", Untracked, File)],
        "there is no index that has 'file' in it (it's 'dir/file'), hence it's untracked.\
        But the traversal is possible, even though it might not make the most sense."
    );
    Ok(())
}

#[test]
fn root_enters_directory_with_dot_git_in_reconfigured_worktree_tracked() -> TestResult {
    let root = fixture("nonstandard-worktree");
    let troot = root.join("dir-with-dot-git").join("inside");
    let ((out, _root), entries) = try_collect_filtered_opts_collect_with_root(
        &root,
        None,
        Some(&troot),
        |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    emit_tracked: true,
                    ..options()
                },
                keep,
            )
        },
        None::<&str>,
        Options::git_dir("dir-with-dot-git/.git"),
    )?;

    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 0,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 1,
        }
    );

    assert_eq!(
        entries,
        [entry("dir-with-dot-git/inside", Tracked, File)],
        "everything is tracked, so it won't try to detect git repositories anyway"
    );

    let ((out, _root), entries) = try_collect_filtered_opts_collect_with_root(
        &root,
        None,
        Some(&troot),
        |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    emit_tracked: false,
                    ..options()
                },
                keep,
            )
        },
        None::<&str>,
        Options::git_dir("dir-with-dot-git/.git"),
    )?;

    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 0,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: 0,
            seen_entries: 1,
        }
    );

    assert!(entries.is_empty());
    Ok(())
}

#[test]
fn root_enters_directory_with_dot_git_in_reconfigured_worktree_untracked() -> TestResult {
    let root = fixture("nonstandard-worktree-untracked");
    let troot = root.join("dir-with-dot-git").join("inside");
    let (_out, entries) = try_collect_filtered_opts_collect_with_root(
        &root,
        None,
        Some(&troot),
        |keep, ctx| walk(&root, ctx, options(), keep),
        None::<&str>,
        Options::git_dir("dir-with-dot-git/.git"),
    )?;
    assert_eq!(
        entries,
        [entry("dir-with-dot-git/inside", Untracked, File)],
        "it can enter a dir and treat it as normal even if own .git is inside,\
         which otherwise would be a repository"
    );
    Ok(())
}

#[test]
fn root_may_not_go_through_nested_repository_unless_enabled() -> TestResult {
    let root = fixture("nested-repository");
    let troot = root.join("nested").join("file");
    let (_out, entries) = try_collect_filtered_opts_collect_with_root(
        &root,
        None,
        Some(&troot),
        |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    recurse_repositories: true,
                    ..options()
                },
                keep,
            )
        },
        None::<&str>,
        Default::default(),
    )?;
    assert_eq!(
        entries,
        [entry("nested/file", Untracked, File)],
        "it happily enters the repository and lists the file"
    );

    let ((out, _root), entries) = try_collect_filtered_opts_collect_with_root(
        &root,
        None,
        Some(&troot),
        |keep, ctx| walk(&root, ctx, options(), keep),
        None::<&str>,
        Default::default(),
    )?;
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 0,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 1,
        }
    );
    assert_eq!(
        entries,
        [entry("nested", Untracked, Repository)],
        "thus it ends in the directory that is a repository"
    );
    Ok(())
}

#[test]
fn root_may_not_go_through_submodule() -> TestResult {
    let root = fixture("with-submodule");
    let troot = root.join("submodule").join("dir").join("file");
    let ((out, _root), entries) = try_collect_filtered_opts_collect_with_root(
        &root,
        None,
        Some(&troot),
        |keep, ctx| walk(&root, ctx, options_emit_all(), keep),
        None::<&str>,
        Default::default(),
    )?;
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 0,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 1,
        },
    );
    assert_eq!(
        entries,
        [entry("submodule", Tracked, Repository)],
        "it refuses to start traversal in a submodule, thus it ends in the directory that is the submodule, \
        if the root is another repository"
    );
    Ok(())
}

#[test]
fn walk_with_submodule() -> TestResult {
    let root = fixture("with-submodule");
    let ((out, _root), entries) = collect(&root, None, |keep, ctx| walk(&root, ctx, options_emit_all(), keep));
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 2,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 4,
        }
    );
    assert_eq!(
        entries,
        [
            entry_nokind(".git", Pruned).with_property(DotGit).with_match(Always),
            entry(".gitmodules", Tracked, File),
            entry("dir/file", Tracked, File),
            entry("submodule", Tracked, Repository)
        ],
        "thus it ends in the directory that is the submodule"
    );
    Ok(())
}

#[test]
fn root_that_is_tracked_file_is_returned() -> TestResult {
    let root = fixture("dir-with-tracked-file");
    let troot = &root.join("dir").join("file");
    let ((out, _root), entries) = try_collect_filtered_opts_collect_with_root(
        &root,
        None,
        Some(troot),
        |keep, ctx| walk(&root, ctx, options_emit_all(), keep),
        None::<&str>,
        Default::default(),
    )?;
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 0,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 1,
        }
    );

    assert_eq!(
        entries,
        [entry("dir/file", Tracked, File)],
        "a tracked file as root just returns that file (even though no iteration is possible)"
    );
    Ok(())
}

#[test]
fn root_that_is_untracked_file_is_returned() -> TestResult {
    let root = fixture("dir-with-file");
    let troot = root.join("dir").join("file");
    let ((out, _root), entries) = try_collect_filtered_opts_collect_with_root(
        &root,
        None,
        Some(&troot),
        |keep, ctx| walk(&root, ctx, options(), keep),
        None::<&str>,
        Default::default(),
    )?;
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 0,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 1,
        }
    );

    assert_eq!(
        entries,
        [entry("dir/file", Untracked, File)],
        "an untracked file as root just returns that file (even though no iteration is possible)"
    );

    #[derive(Default)]
    struct CancelOnEmit(bool);

    impl walk::Delegate for CancelOnEmit {
        fn should_interrupt(&self) -> bool {
            self.0
        }

        fn can_recurse(&mut self, _: EntryRef<'_>, default: bool) -> bool {
            default
        }

        fn emit(&mut self, entry: EntryRef<'_>, _: Option<entry::Status>) -> walk::Action {
            assert_eq!(entry.rela_path.as_ref(), "dir/file", "the walk emits its file root");
            self.0 = true;
            std::ops::ControlFlow::Continue(())
        }
    }

    let err = try_collect_filtered_opts(
        &root,
        None,
        Some(&troot),
        None,
        |delegate, ctx| walk(&root, ctx, options(), delegate),
        None::<&str>,
        &mut CancelOnEmit::default(),
        Default::default(),
    )
    .expect_err("the walk reports cancellation requested while emitting its file root");
    assert!(err.is_cancelled(), "the delegate requested cancellation");
    Ok(())
}

#[test]
fn top_level_root_that_is_a_file() {
    let root = fixture("just-a-file");
    let err = try_collect(&root, None, |keep, ctx| walk(&root, ctx, options(), keep)).unwrap_err();
    insta::assert_debug_snapshot!(gix_testtools::redact_debug_snapshot(&(err), &[(&(root).to_string_lossy(), "<root>")]), "top level root that is a file", @"Worktree root at \"<root>\" is not a directory");
    assert!(err.is_validation());
}

#[test]
fn root_can_be_pruned_early_with_pathspec() -> TestResult {
    let root = fixture("dir-with-file");
    let troot = root.join("dir");
    let ((out, _root), entries) = try_collect_filtered_opts_collect_with_root(
        &root,
        None,
        Some(&troot),
        |keep, ctx| walk(&root, ctx, options_emit_all(), keep),
        Some("no-match/"),
        Default::default(),
    )?;
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 0,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 1,
        }
    );

    assert_eq!(
        entries,
        [entry_nomatch("dir", Pruned, Directory)],
        "the pathspec didn't match the root, early abort"
    );
    Ok(())
}

#[test]
fn submodules() -> TestResult {
    let root = fixture("multiple-submodules");
    let ((out, _root), entries) = collect(&root, None, |keep, ctx| walk(&root, ctx, options_emit_all(), keep));
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 2,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 5,
        }
    );
    let expected_content = [
        entry_nokind(".git", Pruned).with_property(DotGit).with_match(Always),
        entry(".gitmodules", Tracked, File).with_index_kind(File),
        entry("a/b", Tracked, Repository).with_index_kind(Repository),
        entry("empty", Tracked, File).with_index_kind(File),
        entry("submodule", Tracked, Repository).with_index_kind(Repository),
    ];
    assert_eq!(entries, expected_content, "submodules are detected as repositories");

    let ((out1, _root), entries) = try_collect_filtered_opts_collect(
        &root,
        None,
        |keep, ctx| walk(&root, ctx, options_emit_all(), keep),
        None::<&str>,
        Options {
            fresh_index: false,
            ..Default::default()
        },
    )?;
    assert_eq!(out1, out, "the output matches precisely");
    assert_eq!(
        entries, expected_content,
        "this is also the case if the index isn't considered fresh"
    );

    let ((out2, _root), entries) = try_collect_filtered_opts_collect(
        &root,
        None,
        |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    ignore_case: true,
                    ..options_emit_all()
                },
                keep,
            )
        },
        None::<&str>,
        Options {
            fresh_index: false,
            ..Default::default()
        },
    )?;
    assert_eq!(out2, out, "the output matches precisely, even with ignore-case");
    assert_eq!(
        entries, expected_content,
        "ignore case doesn't change anything (even though our search is quite different)"
    );
    Ok(())
}

#[test]
fn uninitialized_submodules_with_files_remain_tracked() -> TestResult {
    let root = fixture("uninitialized-submodules-with-files");
    assert_eq!(
        gix_testtools::git(&root, "--no-optional-locks status --porcelain=v1 --untracked-files=all")?,
        "",
        "Git ignores files placed inside uninitialized submodules"
    );

    for fresh_index in [false, true] {
        for ignore_case in [false, true] {
            let ((out, _), entries) = try_collect_filtered_opts_collect(
                &root,
                None,
                |keep, ctx| {
                    walk(
                        &root,
                        ctx,
                        walk::Options {
                            ignore_case,
                            emit_tracked: true,
                            ..options()
                        },
                        keep,
                    )
                },
                None::<&str>,
                Options {
                    fresh_index,
                    ..Default::default()
                },
            )?;
            assert_eq!(
                entries,
                [
                    entry(".gitmodules", Tracked, File),
                    entry("a/b", Tracked, Repository),
                    entry("empty", Tracked, File),
                    entry("submodule", Tracked, Repository),
                ],
                "gitlinks stay tracked without a checkout (fresh_index={fresh_index}, ignore_case={ignore_case})"
            );
            assert_eq!(out.read_dir_calls, 2, "submodule contents are never traversed");
        }
    }
    Ok(())
}

#[test]
fn cancel_with_collection_does_not_fail() -> TestResult {
    struct CancelDelegate {
        emits_left_until_cancel: usize,
    }

    impl gix_dir::walk::Delegate for CancelDelegate {
        fn should_interrupt(&self) -> bool {
            false
        }

        fn can_recurse(&mut self, _: EntryRef<'_>, default: bool) -> bool {
            default
        }

        fn emit(&mut self, _entry: EntryRef<'_>, _collapsed_directory_status: Option<entry::Status>) -> walk::Action {
            if self.emits_left_until_cancel == 0 {
                std::ops::ControlFlow::Break(())
            } else {
                self.emits_left_until_cancel -= 1;
                std::ops::ControlFlow::Continue(())
            }
        }
    }

    for (idx, fixture_name) in [
        "nonstandard-worktree",
        "nonstandard-worktree-untracked",
        "dir-with-file",
        "expendable-and-precious",
        "subdir-untracked-and-ignored",
        "empty-and-untracked-dir",
        "complex-empty",
        "type-mismatch-icase-clash-file-is-dir",
    ]
    .into_iter()
    .enumerate()
    {
        let root = fixture(fixture_name);
        let mut dlg = CancelDelegate {
            emits_left_until_cancel: idx,
        };
        let _out = try_collect_filtered_opts(
            &root,
            None,
            None,
            None,
            |keep, ctx| {
                walk(
                    &root,
                    ctx,
                    walk::Options {
                        emit_untracked: CollapseDirectory,
                        emit_ignored: Some(CollapseDirectory),
                        emit_empty_directories: true,
                        emit_tracked: true,
                        for_deletion: Some(Default::default()),
                        emit_pruned: true,
                        ..options()
                    },
                    keep,
                )
            },
            None::<&str>,
            &mut dlg,
            Options::default(),
        )?;
        // Note that this also doesn't trigger an error - the caller has to deal with that.
    }
    Ok(())
}

#[test]
fn file_root_is_shown_if_pathspec_matches_exactly() -> TestResult {
    let root = fixture("dir-with-file");
    let troot = root.join("dir").join("file");
    let ((out, _root), entries) = try_collect_filtered_opts_collect_with_root(
        &root,
        None,
        Some(&troot),
        |keep, ctx| walk(&root, ctx, options(), keep),
        Some("*dir/*"),
        Default::default(),
    )?;
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 0,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 1,
        },
    );

    assert_eq!(
        entries,
        [entryps("dir/file", Untracked, File, WildcardMatch)],
        "the pathspec matched the root precisely"
    );
    Ok(())
}

#[test]
fn root_that_is_tracked_and_ignored_is_considered_tracked() -> TestResult {
    let root = fixture("tracked-is-ignored");
    let walk_root = "dir/file";
    let troot = root.join(walk_root);
    let ((out, actual_root), entries) = try_collect_filtered_opts_collect_with_root(
        &root,
        None,
        Some(&troot),
        |keep, ctx| walk(&root, ctx, options_emit_all(), keep),
        None::<&str>,
        Default::default(),
    )?;
    assert_eq!(actual_root, troot, "it uses the root we provide");
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 0,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 1,
        }
    );

    assert_eq!(
        entries,
        [entry(walk_root, Tracked, File)],
        "tracking is checked first, so we can safe exclude checks for most entries"
    );
    Ok(())
}

#[test]
fn root_with_dir_that_is_tracked_and_ignored() -> TestResult {
    let root = fixture("tracked-is-ignored");
    for emission in [Matching, CollapseDirectory] {
        let ((out, _root), entries) = collect(&root, None, |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    emit_ignored: Some(emission),
                    emit_tracked: true,
                    emit_untracked: emission,
                    ..options_emit_all()
                },
                keep,
            )
        });
        assert_eq!(
            out,
            walk::Outcome {
                read_dir_calls: 2,
                read_dir_errors: 0,
                cached_dir_listings: 0,
                returned_entries: entries.len(),
                seen_entries: 3,
            }
        );

        assert_eq!(
            entries,
            [
                entry_nokind(".git", Pruned).with_property(DotGit).with_match(Always),
                entry(".gitignore", Tracked, File),
                entry("dir/file", Tracked, File)
            ],
            "'tracked' is the overriding property here, so we even enter ignored directories if they have tracked contents,\
            otherwise we might permanently miss new untracked files in there. Emission mode has no effect"
        );
    }

    Ok(())
}

#[test]
fn empty_and_nested_untracked() -> TestResult {
    let root = fixture("empty-and-untracked-dir");
    for for_deletion in [None, Some(Default::default())] {
        let ((out, _root), entries) = collect(&root, None, |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    emit_untracked: Matching,
                    for_deletion,
                    emit_empty_directories: true,
                    ..options()
                },
                keep,
            )
        });
        assert_eq!(
            out,
            walk::Outcome {
                read_dir_calls: 3,
                read_dir_errors: 0,
                cached_dir_listings: 0,
                returned_entries: entries.len(),
                seen_entries: 2,
            }
        );

        assert_eq!(
            entries,
            [
                entry("empty", Untracked, Directory).with_property(EmptyDirectory),
                entry("untracked/file", Untracked, File)
            ],
            "we find all untracked entries, no matter the deletion mode"
        );
        let ((out, _root), entries) = collect(&root, None, |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    emit_untracked: CollapseDirectory,
                    emit_empty_directories: true,
                    for_deletion,
                    ..options()
                },
                keep,
            )
        });
        assert_eq!(
            out,
            walk::Outcome {
                read_dir_calls: 3,
                read_dir_errors: 0,
                cached_dir_listings: 0,
                returned_entries: entries.len(),
                seen_entries: 3,
            }
        );

        assert_eq!(
            entries,
            [
                entry("empty", Untracked, Directory).with_property(EmptyDirectory),
                entry("untracked", Untracked, Directory)
            ],
            "we find all untracked directories, no matter the deletion mode"
        );
    }
    Ok(())
}

#[test]
fn root_that_is_ignored_is_listed_for_files_and_directories() -> TestResult {
    let root = fixture("ignored-dir");
    for walk_root in ["dir", "dir/file"] {
        let troot = root.join(walk_root);
        for (emit_ignored, emit_untracked, check_empty) in [
            (Some(Matching), Matching, false),
            (Some(CollapseDirectory), Matching, true),
            (Some(CollapseDirectory), CollapseDirectory, true),
            (None, CollapseDirectory, true),
        ] {
            let ((out, actual_root), entries) = try_collect_filtered_opts_collect_with_root(
                &root,
                None,
                Some(&troot),
                |keep, ctx| {
                    walk(
                        &root,
                        ctx,
                        walk::Options {
                            emit_ignored,
                            ignored_directories: IgnoredDirectories::Inspect { check_empty },
                            emit_untracked,
                            ..options()
                        },
                        keep,
                    )
                },
                None::<&str>,
                Default::default(),
            )?;
            assert_eq!(actual_root, troot);
            assert_eq!(
                out,
                walk::Outcome {
                    read_dir_calls: u32::from(check_empty),
                    read_dir_errors: 0,
                    cached_dir_listings: 0,
                    returned_entries: entries.len(),
                    seen_entries: 1,
                }
            );

            let expected = emit_ignored.map(|_| entry("dir", Ignored(Expendable), Directory));
            assert_eq!(
                entries,
                expected.as_slice(),
                "reporting the ancestor is independent of the content check"
            );
        }
    }
    Ok(())
}

#[test]
fn nested_bare_repos_in_ignored_directories() -> TestResult {
    let root = fixture("ignored-dir-with-nested-bare-repository");
    let (_out, entries) = collect(&root, None, |keep, ctx| {
        walk(
            &root,
            ctx,
            walk::Options {
                emit_ignored: Some(CollapseDirectory),
                for_deletion: Some(Default::default()),
                emit_untracked: CollapseDirectory,
                ..options()
            },
            keep,
        )
    });
    // NOTE: do not use `_out` as `.git` directory contents can change, it's controlled by Git, causing flakiness.

    assert_eq!(
        entries,
        [
            entry(".gitignore", Untracked, File),
            entry("bare", Untracked, Repository),
            entry("dir", Ignored(Expendable), Directory),
        ],
        "default deletion finds untracked bare repositories and leaves ignored directories opaque"
    );

    let (_out, entries) = collect(&root, None, |keep, ctx| {
        walk(
            &root,
            ctx,
            walk::Options {
                emit_ignored: Some(CollapseDirectory),
                for_deletion: Some(ForDeletionMode::FindNonBareRepositoriesInIgnoredDirectories),
                emit_untracked: CollapseDirectory,
                ..options()
            },
            keep,
        )
    });

    assert_eq!(
        entries,
        [
            entry(".gitignore", Untracked, File),
            entry("bare", Untracked, Repository),
            entry("dir", Ignored(Expendable), Directory),
        ],
        "a non-bare scan of ignored directories still recognizes bare repositories in untracked directories"
    );

    let (_out, entries) = collect(&root, None, |keep, ctx| {
        walk(
            &root,
            ctx,
            walk::Options {
                emit_ignored: Some(CollapseDirectory),
                for_deletion: Some(ForDeletionMode::FindRepositoriesInIgnoredDirectories),
                emit_untracked: CollapseDirectory,
                ..options()
            },
            keep,
        )
    });

    assert_eq!(
        entries,
        [
            entry(".gitignore", Untracked, File),
            entry("bare", Untracked, Repository),
            entry("dir/file", Ignored(Expendable), File),
            entry("dir/subdir/nested-bare", Ignored(Expendable), Repository),
        ],
        "an explicit scan also finds bare repositories inside ignored directories without a deletion request"
    );
    Ok(())
}

#[test]
fn opaque_ignored_directories_only_skip_inspection_when_fully_selected() -> TestResult {
    let root = fixture("ignored-bare-repository");
    let cache = root.join("cache");
    let opaque = walk::Options {
        emit_ignored: Some(CollapseDirectory),
        for_deletion: Some(ForDeletionMode::OpaqueIgnoredDirectories),
        ignored_for_deletion: IgnoredForDeletion::All,
        ..options()
    };
    let collect = |options, patterns: &[&str]| {
        try_collect_filtered_opts_collect_with_root(
            &root,
            None,
            Some(&cache),
            |keep, ctx| walk(&root, ctx, options, keep),
            patterns.iter().copied(),
            Options::default(),
        )
    };
    let ((out, _), entries) = collect(opaque, &["cache/"])?;
    assert_eq!(out.read_dir_calls, 0, "an opaque candidate needs no directory reads");
    assert_eq!(
        entries,
        [entryps("cache", Ignored(Expendable), Directory, Prefix)],
        "a fully selected ignored directory is emitted without detecting its repository kind"
    );

    for options in [
        walk::Options {
            emit_ignored: Some(Matching),
            ..opaque
        },
        walk::Options {
            emit_collapsed: true,
            ..opaque
        },
    ] {
        let ((out, _), entries) = collect(options, &["cache/"])?;
        assert_eq!(
            out.read_dir_calls, 0,
            "emission settings keep the deletion candidate opaque"
        );
        assert_eq!(
            entries,
            [entryps("cache", Ignored(Expendable), Directory, Prefix)],
            "the walk only knows about the opaque directory itself"
        );
    }

    let (_, entries) = collect(
        walk::Options {
            ignored_for_deletion: IgnoredForDeletion::None,
            ..opaque
        },
        &["cache/"],
    )?;
    assert_eq!(
        entries,
        [entryps("cache", Ignored(Expendable), Repository, Prefix)],
        "a directory outside the deletion scope can still be classified as a repository"
    );

    let (_, entries) = collect(opaque, &["cache/", ":(exclude)cache/keep"])?;
    assert!(
        entries.is_empty(),
        "an excluded descendant protects its enclosing repository: {entries:?}"
    );
    Ok(())
}

#[test]
fn nested_repos_in_untracked_directories() -> TestResult {
    let root = fixture("untracked-hidden-bare");
    let (_out, entries) = collect(&root, None, |keep, ctx| {
        walk(
            &root,
            ctx,
            walk::Options {
                emit_untracked: CollapseDirectory,
                ..options()
            },
            keep,
        )
    });
    // NOTE: do not use `_out` as `.git` directory contents can change, it's controlled by Git, causing flakiness.

    assert_eq!(
        entries,
        [entry("subdir", Untracked, Directory)],
        "by default, the subdir is collapsed and we don't see the contained repository as it doesn't get classified"
    );

    let (_out, entries) = collect(&root, None, |keep, ctx| {
        walk(
            &root,
            ctx,
            walk::Options {
                emit_untracked: CollapseDirectory,
                classify_untracked_bare_repositories: true,
                ..options()
            },
            keep,
        )
    });

    assert_eq!(
        entries,
        [
            entry("subdir/file", Untracked, File),
            entry("subdir/hidden-bare", Untracked, Repository)
        ],
        "With this flag we are able to find the bare repository"
    );

    Ok(())
}

#[test]
fn nested_repos_in_ignored_directories() -> TestResult {
    let root = fixture("ignored-dir-with-nested-repository");
    let ((out, _root), entries) = collect(&root, None, |keep, ctx| {
        walk(
            &root,
            ctx,
            walk::Options {
                emit_ignored: Some(Matching),
                for_deletion: Some(Default::default()),
                emit_untracked: CollapseDirectory,
                ..options()
            },
            keep,
        )
    });
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 2,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 4,
        }
    );

    assert_eq!(
        entries,
        [
            entry("dir", Ignored(Expendable), Directory),
            entry("objs/a.o", Ignored(Expendable), File),
        ],
        "by default, only the directory is listed and recursion is stopped there, as it matches the ignore directives."
    );

    let ((out, _root), entries) = collect(&root, None, |keep, ctx| {
        walk(
            &root,
            ctx,
            walk::Options {
                emit_ignored: Some(Matching),
                emit_untracked: CollapseDirectory,
                for_deletion: Some(ForDeletionMode::FindNonBareRepositoriesInIgnoredDirectories),
                ..options()
            },
            keep,
        )
    });
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 4,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 6,
        }
    );

    assert_eq!(
        entries,
        [
            entry("dir/file", Ignored(Expendable), File),
            entry("dir/subdir/a", Ignored(Expendable), File),
            entry("dir/subdir/nested", Ignored(Expendable), Repository),
            entry("objs/a.o", Ignored(Expendable), File)
        ],
        "in this mode, we will list repositories nested in ignored directories separately"
    );

    let ((out, _root), entries) = collect(&root, None, |keep, ctx| {
        walk(
            &root,
            ctx,
            walk::Options {
                emit_ignored: Some(CollapseDirectory),
                emit_untracked: CollapseDirectory,
                for_deletion: Some(ForDeletionMode::FindNonBareRepositoriesInIgnoredDirectories),
                ..options()
            },
            keep,
        )
    });
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 4,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 7,
        }
    );

    assert_eq!(
        entries,
        [
            entry("dir/file", Ignored(Expendable), File),
            entry("dir/subdir/a", Ignored(Expendable), File),
            entry("dir/subdir/nested", Ignored(Expendable), Repository),
            entry("objs", Ignored(Expendable), Directory),
        ],
        "finally, we can't fold if there are any nested repositories. Note how the folding isn't affected in unrelated directories"
    );
    Ok(())
}

#[test]
#[cfg_attr(
    not(target_vendor = "apple"),
    ignore = "Needs filesystem that folds unicode composition"
)]
fn decomposed_unicode_in_root_is_returned_precomposed() -> TestResult {
    for (decomposed, precomposed) in [
        ("a\u{308}", "ä"),
        ("📹/a\u{308}", "📹/ä"),
        ("a\u{308}/📹a\u{308}", "ä/📹a\u{308}"),
    ] {
        let root = gix_testtools::tempfile::TempDir::new()?;
        let troot = root.path().join(decomposed);
        std::fs::create_dir_all(troot.parent().expect("the file is inside the temporary directory"))?;
        std::fs::write(&troot, [])?;
        for (precompose_unicode, expected) in [(true, precomposed), (false, decomposed)] {
            let ((out, actual_root), entries) = try_collect_filtered_opts_collect_with_root(
                root.path(),
                None,
                Some(&troot),
                |keep, ctx| {
                    walk(
                        root.path(),
                        ctx,
                        walk::Options {
                            precompose_unicode,
                            ..options()
                        },
                        keep,
                    )
                },
                None::<&str>,
                Default::default(),
            )?;

            assert_eq!(actual_root, troot, "the traversal root keeps its original spelling");
            assert_eq!(
                out,
                walk::Outcome {
                    read_dir_calls: 0,
                    read_dir_errors: 0,
                    cached_dir_listings: 0,
                    returned_entries: entries.len(),
                    seen_entries: 1,
                },
                "a file root is emitted without reading a directory"
            );
            assert_eq!(
                entries,
                [entry(expected, Untracked, File)],
                "root entries compose each path component independently when enabled"
            );
        }
    }
    Ok(())
}

#[test]
fn precompose_unicode_preserves_noncanonical_combining_mark_order() -> TestResult {
    let root = gix_testtools::scripted_fixture_read_only("noncanonical-combining-mark-order.sh")?.join("tracked");

    let ((_out, _root), entries) = collect(&root, None, |keep, ctx| {
        walk(
            &root,
            ctx,
            walk::Options {
                precompose_unicode: true,
                ..options()
            },
            keep,
        )
    });

    assert_eq!(
        entries,
        [],
        "clean tracked files must not be emitted as untracked after precomposition"
    );
    Ok(())
}

#[test]
fn precompose_unicode_preserves_untracked_noncanonical_combining_mark_order() -> TestResult {
    let root = gix_testtools::scripted_fixture_read_only("noncanonical-combining-mark-order.sh")?.join("untracked");

    let ((_out, _root), entries) = collect(&root, None, |keep, ctx| {
        walk(
            &root,
            ctx,
            walk::Options {
                precompose_unicode: true,
                ..options()
            },
            keep,
        )
    });

    assert_eq!(
        entries,
        [
            entry("ا\u{651}\u{64f}", Untracked, File),
            #[allow(clippy::unicode_not_nfc)]
            entry(
                "مُنَاقَشَةُ سُبُلِ اِسْتِخْدَامِ اللُّغَةِ فِي النُّظُمِ الْقَائِمَةِ، وَلَا سِيَّمَا فِي التَّطْبِيقَاتِ الْحَاسُوبِيَّةِ",
                Untracked,
                File
            ),
        ],
        "both fixture filenames must be emitted byte-for-byte as untracked"
    );
    Ok(())
}

#[test]
fn untracked_and_ignored_collapse_mix() {
    let root = fixture("untracked-and-ignored-for-collapse");
    let ((out, _root), entries) = collect(&root, None, |keep, ctx| {
        walk(
            &root,
            ctx,
            walk::Options {
                emit_ignored: Some(CollapseDirectory),
                emit_untracked: Matching,
                ..options_emit_all()
            },
            keep,
        )
    });
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 4,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 7,
        }
    );
    assert_eq!(
        entries,
        [
            entry(".gitignore", Untracked, File),
            entry("ignored", Ignored(Expendable), Directory),
            entry("ignored-inside", Ignored(Expendable), Directory),
            entry("mixed/c", Untracked, File),
            entry("mixed/c.o", Ignored(Expendable), File),
            entry("untracked/a", Untracked, File),
        ],
        "ignored collapses separately from untracked"
    );

    let ((out, _root), entries) = collect(&root, None, |keep, ctx| {
        walk(
            &root,
            ctx,
            walk::Options {
                emit_ignored: Some(Matching),
                emit_untracked: CollapseDirectory,
                emit_collapsed: false,
                ..options_emit_all()
            },
            keep,
        )
    });
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 4,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 8,
        }
    );
    assert_eq!(
        entries,
        [
            entry(".gitignore", Untracked, File),
            entry("ignored", Ignored(Expendable), Directory),
            entry("ignored-inside/d.o", Ignored(Expendable), File),
            entry("mixed", Untracked, Directory),
            entry("untracked", Untracked, Directory),
        ],
        "with collapsed entry emission disabled, only the summaries and standalone entries are emitted"
    );

    let ((out, _root), entries) = collect(&root, None, |keep, ctx| {
        walk(
            &root,
            ctx,
            walk::Options {
                emit_ignored: Some(Matching),
                emit_untracked: CollapseDirectory,
                emit_collapsed: true,
                ..options_emit_all()
            },
            keep,
        )
    });
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 4,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 8,
        }
    );
    assert_eq!(
        entries,
        [
            entry(".gitignore", Untracked, File),
            entry("ignored", Ignored(Expendable), Directory),
            entry("ignored-inside/d.o", Ignored(Expendable), File),
            entry("mixed", Untracked, Directory),
            entry_dirstat("mixed/c", Untracked, File, Untracked),
            entry_dirstat("mixed/c.o", Ignored(Expendable), File, Untracked),
            entry("untracked", Untracked, Directory),
            entry_dirstat("untracked/a", Untracked, File, Untracked),
        ],
        "with collapsed entry emission enabled, children carry their parent's status even when their own status matches it"
    );
}

#[test]
fn root_cannot_pass_through_case_altered_capital_dot_git_if_case_insensitive() -> TestResult {
    let root = fixture("with-nested-capitalized-dot-git");
    for (dir, expected_pathspec) in [("", Some(Verbatim)), ("subdir", None)] {
        let troot = root.join("dir").join(".GIT").join(dir);
        let ((out, _root), entries) = collect(&root, Some(&troot), |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    ignore_case: true,
                    ..options_emit_all()
                },
                keep,
            )
        });
        assert_eq!(
            out,
            walk::Outcome {
                read_dir_calls: 0,
                read_dir_errors: 0,
                cached_dir_listings: 0,
                returned_entries: entries.len(),
                seen_entries: 1,
            }
        );
        assert_eq!(
            entries,
            [{
                let mut e = entry("dir/.GIT", Pruned, Directory).with_property(DotGit);
                e.0.pathspec_match = expected_pathspec;
                e
            }],
            "{dir}: no traversal happened as root passes though .git, it compares in a case-insensitive fashion"
        );
    }

    let troot = root.join("dir").join(".GIT").join("config");
    let ((_out, actual_root), entries) = try_collect_filtered_opts_collect_with_root(
        &root,
        None,
        Some(&troot),
        |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    ignore_case: false,
                    ..options()
                },
                keep,
            )
        },
        None::<&str>,
        Default::default(),
    )?;
    assert_eq!(actual_root, troot);
    assert_eq!(
        entries,
        [entry("dir/.GIT/config", Untracked, File)],
        "it passes right through what now seems like any other directory"
    );
    Ok(())
}

#[test]
fn partial_checkout_cone_and_non_one() -> TestResult {
    for fixture_name in ["partial-checkout-cone-mode", "partial-checkout-non-cone"] {
        let root = fixture(fixture_name);
        let not_in_cone_but_created_locally_by_hand = "d/file-created-manually";
        let troot = root.join(not_in_cone_but_created_locally_by_hand);
        let ((out, actual_root), entries) = try_collect_filtered_opts_collect_with_root(
            &root,
            None,
            Some(&troot),
            |keep, ctx| walk(&root, ctx, options_emit_all(), keep),
            None::<&str>,
            Default::default(),
        )?;
        assert_eq!(actual_root, troot);
        assert_eq!(
            out,
            walk::Outcome {
                read_dir_calls: 0,
                read_dir_errors: 0,
                cached_dir_listings: 0,
                returned_entries: entries.len(),
                seen_entries: 1,
            }
        );
        assert_eq!(
            entries,
            [entry("d", Pruned, Directory)
                .with_index_kind(Directory)
                .with_property(TrackedExcluded)],
            "{fixture_name}: we avoid entering excluded sparse-checkout directories even if they are present on disk,\
            no matter with cone or without."
        );
    }
    Ok(())
}

#[test]
fn type_mismatch() -> TestResult {
    let root = fixture("type-mismatch");
    let ((out, _root), entries) = try_collect_filtered_opts_collect(
        &root,
        None,
        |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    emit_tracked: true,
                    emit_untracked: Matching,
                    ..options()
                },
                keep,
            )
        },
        None::<&str>,
        Options {
            fresh_index: false,
            ..Default::default()
        },
    )?;
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 2,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 3,
        }
    );

    assert_eq!(
        entries,
        [
            entry("dir-is-file", Untracked, File).with_index_kind(Directory),
            entry("file-is-dir/b", Untracked, File)
        ],
        "as long as the index doesn't claim otherwise (i.e. uptodate) it will handle these changes correctly. \
         Also, `dir-is-file` is tracked as directory, but not as file.\
         The typechange is visible only when there is an entry in the index, of course"
    );

    let ((out, _root), entries) = try_collect_filtered_opts_collect(
        &root,
        None,
        |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    emit_tracked: true,
                    emit_untracked: CollapseDirectory,
                    ..options()
                },
                keep,
            )
        },
        None::<&str>,
        Options {
            fresh_index: false,
            ..Default::default()
        },
    )?;
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 2,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 3 + 1,
        }
    );

    assert_eq!(
        entries,
        [
            entry("dir-is-file", Untracked, File).with_index_kind(Directory),
            entry("file-is-dir", Untracked, Directory).with_index_kind(File)
        ],
        "collapsing works as well, and we allow to see the typechange"
    );
    Ok(())
}

#[test]
fn type_mismatch_ignore_case() -> TestResult {
    let root = fixture("type-mismatch-icase");
    let ((out, _root), entries) = try_collect_filtered_opts_collect(
        &root,
        None,
        |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    emit_tracked: true,
                    emit_untracked: Matching,
                    ignore_case: true,
                    ..options()
                },
                keep,
            )
        },
        None::<&str>,
        Options {
            fresh_index: false,
            ..Default::default()
        },
    )?;
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 2,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 3,
        }
    );
    assert_eq!(
        entries,
        [
            entry("Dir-is-File", Untracked, File).with_index_kind(Directory),
            entry("File-is-Dir/b", Untracked, File)
        ],
        "this is the same as in the non-icase version, which means that icase lookup works"
    );

    let ((out, _root), entries) = try_collect_filtered_opts_collect(
        &root,
        None,
        |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    emit_tracked: true,
                    emit_untracked: CollapseDirectory,
                    ignore_case: true,
                    ..options()
                },
                keep,
            )
        },
        None::<&str>,
        Options {
            fresh_index: false,
            ..Default::default()
        },
    )?;
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 2,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 3 + 1,
        }
    );
    assert_eq!(
        entries,
        [
            entry("Dir-is-File", Untracked, File).with_index_kind(Directory),
            entry("File-is-Dir", Untracked, Directory).with_index_kind(File)
        ],
        "this is the same as in the non-icase version, which means that icase lookup works"
    );
    Ok(())
}

#[test]
fn type_mismatch_ignore_case_clash_dir_is_file() -> TestResult {
    let root = fixture("type-mismatch-icase-clash-dir-is-file");
    let ((out, _root), entries) = try_collect_filtered_opts_collect(
        &root,
        None,
        |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    emit_tracked: true,
                    emit_untracked: Matching,
                    ignore_case: true,
                    ..options()
                },
                keep,
            )
        },
        None::<&str>,
        Options {
            fresh_index: false,
            ..Default::default()
        },
    )?;
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 1,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 2,
        }
    );
    assert_eq!(
        entries,
        [entry("d", Tracked, File)],
        "file `d` exists on disk and it is found as well. This is just because we prefer finding files over dirs, coincidence"
    );
    Ok(())
}

#[test]
fn type_mismatch_ignore_case_clash_file_is_dir() -> TestResult {
    let root = fixture("type-mismatch-icase-clash-file-is-dir");
    let ((out, _root), entries) = try_collect_filtered_opts_collect(
        &root,
        None,
        |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    emit_tracked: true,
                    emit_untracked: CollapseDirectory,
                    ignore_case: true,
                    ..options()
                },
                keep,
            )
        },
        None::<&str>,
        Options {
            fresh_index: false,
            ..Default::default()
        },
    )?;
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 2,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 2,
        }
    );
    assert_eq!(
        entries,
        [entry("D/a", Tracked, File)],
        "`D` exists on disk as directory, and we manage to to find it in in the index, hence no collapsing happens.\
         If there was no special handling for this, it would have found the file (`d` in the index, icase), which would have been wrong."
    );
    Ok(())
}

#[test]
fn top_level_slash_with_negations() -> TestResult {
    for repo_name in ["slash-in-root-and-negated", "star-in-root-and-negated"] {
        let root = fixture(repo_name);
        let ((out, _root), entries) = collect(&root, None, |keep, ctx| walk(&root, ctx, options_emit_all(), keep));
        assert_eq!(
            out,
            walk::Outcome {
                read_dir_calls: 2,
                read_dir_errors: 0,
                cached_dir_listings: 0,
                returned_entries: entries.len(),
                seen_entries: 5,
            }
        );
        assert_eq!(
            entries,
            &[
                entry_nokind(".git", Pruned).with_property(DotGit).with_match(Always),
                entry(".github/workflow.yml", Tracked, File),
                entry(".gitignore", Tracked, File),
                entry("file", Untracked, File),
                entry("readme.md", Tracked, File),
            ],
            "the top-level is never considered ignored"
        );

        let ((out, _root), entries) = collect(&root, None, |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    for_deletion: Some(ForDeletionMode::FindRepositoriesInIgnoredDirectories),
                    emit_tracked: false,
                    ..options_emit_all()
                },
                keep,
            )
        });
        assert_eq!(
            out,
            walk::Outcome {
                read_dir_calls: 2,
                read_dir_errors: 0,
                cached_dir_listings: 0,
                returned_entries: entries.len(),
                seen_entries: 5,
            }
        );
        assert_eq!(
            entries,
            &[
                entry_nokind(".git", Pruned).with_property(DotGit).with_match(Always),
                entry("file", Untracked, File)
            ],
            "And the negated file is correctly detected as untracked"
        );
    }
    Ok(())
}

#[test]
fn subdir_slash_with_negations() -> TestResult {
    for repo_name in ["slash-in-subdir-and-negated", "star-in-subdir-and-negated"] {
        let root = fixture(repo_name);
        let ((out, _root), entries) = collect(&root, None, |keep, ctx| walk(&root, ctx, options_emit_all(), keep));
        assert_eq!(
            out,
            walk::Outcome {
                read_dir_calls: 3,
                read_dir_errors: 0,
                cached_dir_listings: 0,
                returned_entries: entries.len(),
                seen_entries: 5,
            }
        );
        assert_eq!(
            entries,
            &[
                entry_nokind(".git", Pruned).with_property(DotGit).with_match(Always),
                entry("sub/.github/workflow.yml", Tracked, File),
                entry("sub/.gitignore", Tracked, File),
                entry("sub/file", Untracked, File),
                entry("sub/readme.md", Tracked, File),
            ],
            "subdirectory matches work as expected, also with a `/` which has no bearing."
        );

        let ((out, _root), entries) = collect(&root, None, |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    for_deletion: Some(ForDeletionMode::FindRepositoriesInIgnoredDirectories),
                    emit_tracked: false,
                    ..options_emit_all()
                },
                keep,
            )
        });
        assert_eq!(
            out,
            walk::Outcome {
                read_dir_calls: 3,
                read_dir_errors: 0,
                cached_dir_listings: 0,
                returned_entries: entries.len(),
                seen_entries: 5,
            }
        );
        assert_eq!(
            entries,
            &[
                entry_nokind(".git", Pruned).with_property(DotGit).with_match(Always),
                entry("sub/file", Untracked, File)
            ],
            "This is expected, and the `.git` top-level is pruned."
        );
    }
    Ok(())
}

#[test]
fn one_ignored_submodule() -> TestResult {
    let root = fixture("one-ignored-submodule");
    let ((out, _root), entries) = collect(&root, None, |keep, ctx| walk(&root, ctx, options_emit_all(), keep));
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 1,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 5,
        }
    );
    assert_eq!(
        entries,
        &[
            entry_nokind(".git", Pruned).with_property(DotGit).with_match(Always),
            entry(".gitignore", Untracked, File),
            entry(".gitmodules", Tracked, File),
            entry("empty", Tracked, File),
            entry("submodule", Tracked, Repository),
        ],
        "when traversing the worktree root, this is correct, the submodule doesn't count as ignored"
    );

    let troot = root.join("submodule");
    let ((out, _root), entries) = collect(&root, Some(&troot), |keep, ctx| {
        walk(&root, ctx, options_emit_all(), keep)
    });
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 0,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 1
        }
    );
    assert_eq!(
        entries,
        &[entryps("submodule", Tracked, Repository, Verbatim)],
        "The submodule is simply tracked, it doesn't count as ignored"
    );
    Ok(())
}

#[test]
fn ignored_sub_repo() -> TestResult {
    let root = fixture("with-sub-repo");
    let ((out, _root), entries) = collect(&root, None, |keep, ctx| walk(&root, ctx, options_emit_all(), keep));
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 1,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 3,
        }
    );
    assert_eq!(
        entries,
        &[
            entry_nokind(".git", Pruned).with_property(DotGit).with_match(Always),
            entry(".gitignore", Tracked, File),
            entry("sub-repo", Ignored(Expendable), Directory),
        ],
        "without intent to delete, this looks like just like an untracked directory"
    );

    for ignored_emission_mode in [Matching, CollapseDirectory] {
        for untracked_emission_mode in [Matching, CollapseDirectory] {
            let ((out, _root), entries) = collect(&root, None, |keep, ctx| {
                walk(
                    &root,
                    ctx,
                    walk::Options {
                        for_deletion: Some(ForDeletionMode::IgnoredDirectoriesCanHideNestedRepositories),
                        emit_tracked: false,
                        emit_ignored: Some(ignored_emission_mode),
                        emit_untracked: untracked_emission_mode,
                        ..options_emit_all()
                    },
                    keep,
                )
            });
            assert_eq!(
                out,
                walk::Outcome {
                    read_dir_calls: 1,
                    read_dir_errors: 0,
                    cached_dir_listings: 0,
                    returned_entries: entries.len(),
                    seen_entries: 3,
                }
            );
            assert_eq!(
                entries,
                &[
                    entry_nokind(".git", Pruned).with_property(DotGit).with_match(Always),
                    entry("sub-repo", Ignored(Expendable), Repository),
                ],
                "Even when ignored directories can hide repositories, we are able to detect top-level repositories"
            );
        }
    }
    Ok(())
}

#[test]
fn in_repo_worktree() -> TestResult {
    let root = fixture("in-repo-worktree");
    let ((out, _root), entries) = collect(&root, None, |keep, ctx| walk(&root, ctx, options_emit_all(), keep));
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 2,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 4,
        }
    );
    assert_eq!(
        entries,
        &[
            entry_nokind(".git", Pruned).with_property(DotGit).with_match(Always),
            entry("dir/file", Tracked, File),
            entry("dir/worktree", Untracked, Repository),
            entry("worktree", Untracked, Repository),
        ],
        "without passing worktree information, they count as untracked repositories, making them vulnerable"
    );

    for (ignore_case, registered) in [
        (false, ["worktree", "dir/worktree"]),
        (true, ["WORKTREE", "DIR/WORKTREE"]),
    ] {
        let ((out, _root), entries) = collect(&root, None, |keep, ctx| {
            walk(
                &root,
                ctx,
                walk::Options {
                    ignore_case,
                    worktree_relative_worktree_dirs: Some(&BTreeSet::from(registered.map(Into::into))),
                    ..options_emit_all()
                },
                keep,
            )
        });
        assert_eq!(
            out,
            walk::Outcome {
                read_dir_calls: 2,
                read_dir_errors: 0,
                cached_dir_listings: 0,
                returned_entries: entries.len(),
                seen_entries: 4,
            }
        );
        assert_eq!(
            entries,
            &[
                entry_nokind(".git", Pruned).with_property(DotGit).with_match(Always),
                entry("dir/file", Tracked, File),
                entry("dir/worktree", Tracked, Repository).no_index_kind(),
                entry("worktree", Tracked, Repository).no_index_kind(),
            ],
            "registered checkouts are tracked with ignore_case={ignore_case}"
        );
    }
    Ok(())
}

#[test]
fn in_repo_hidden_worktree() -> TestResult {
    let root = fixture("in-repo-hidden-worktree");
    let ((out, _root), entries) = collect(&root, None, |keep, ctx| walk(&root, ctx, options_emit_all(), keep));
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 2,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 4,
        }
    );
    assert_eq!(
        entries,
        &[
            entry_nokind(".git", Pruned).with_property(DotGit).with_match(Always),
            entry(".gitignore", Untracked, File),
            entry("dir/file", Tracked, File),
            entry("hidden", Ignored(Expendable), Directory),
        ],
        "if worktree information isn't provided, they would not be discovered in hidden directories"
    );

    let ((out, _root), entries) = collect(&root, None, |keep, ctx| {
        walk(
            &root,
            ctx,
            walk::Options {
                for_deletion: None,
                worktree_relative_worktree_dirs: Some(&BTreeSet::from(["hidden/subdir/worktree".into()])),
                ..options_emit_all()
            },
            keep,
        )
    });
    assert_eq!(
        out,
        walk::Outcome {
            read_dir_calls: 2,
            read_dir_errors: 0,
            cached_dir_listings: 0,
            returned_entries: entries.len(),
            seen_entries: 4,
        }
    );
    assert_eq!(
        entries,
        &[
            entry_nokind(".git", Pruned).with_property(DotGit).with_match(Always),
            entry(".gitignore", Untracked, File),
            entry("dir/file", Tracked, File),
            entry("hidden", Ignored(Expendable), Directory),
        ],
        "Without the intend to delete, the worktree remains hidden, which is what we want to see in a `status` for example"
    );

    for ignored_emission_mode in [Matching, CollapseDirectory] {
        for (deletion_mode, ignored_for_deletion) in [
            (
                ForDeletionMode::IgnoredDirectoriesCanHideNestedRepositories,
                IgnoredForDeletion::None,
            ),
            (
                ForDeletionMode::FindRepositoriesInIgnoredDirectories,
                IgnoredForDeletion::None,
            ),
            (
                ForDeletionMode::FindNonBareRepositoriesInIgnoredDirectories,
                IgnoredForDeletion::None,
            ),
            (ForDeletionMode::OpaqueIgnoredDirectories, IgnoredForDeletion::All),
        ] {
            let ((out, _root), entries) = collect(&root, None, |keep, ctx| {
                walk(
                    &root,
                    ctx,
                    walk::Options {
                        emit_ignored: Some(ignored_emission_mode),
                        for_deletion: Some(deletion_mode),
                        ignored_for_deletion,
                        worktree_relative_worktree_dirs: Some(&BTreeSet::from(["hidden/subdir/worktree".into()])),
                        ..options_emit_all()
                    },
                    keep,
                )
            });
            assert_eq!(
                out,
                walk::Outcome {
                    read_dir_calls: 4,
                    read_dir_errors: 0,
                    cached_dir_listings: 0,
                    returned_entries: entries.len(),
                    seen_entries: 5,
                }
            );
            assert_eq!(
                entries,
                &[
                    entry_nokind(".git", Pruned).with_property(DotGit).with_match(Always),
                    entry(".gitignore", Untracked, File),
                    entry("dir/file", Tracked, File),
                    entry("hidden/file", Ignored(Expendable), File),
                    entry("hidden/subdir/worktree", Tracked, Repository).no_index_kind(),
                ],
                "Worktrees within hidden directories are also detected and protected by counting them as tracked (like submodules)"
            );
        }
    }
    Ok(())
}
