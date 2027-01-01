use bstr::BString;
use gix_dir::{
    EntryRef,
    entry::{self, Kind::*, Status::Untracked},
    walk,
    walk::{EmissionMode::*, ForDeletionMode},
};
use gix_testtools::TestResult;

use crate::walk_utils::{Options, options, options_emit_all, try_collect_filtered_opts_collect};

fn listing(includes_ignored: bool) -> walk::CachedListing {
    let mut listing = walk::CachedListing {
        includes_ignored,
        directories: [
            (
                "",
                vec![
                    ("top-untracked", File),
                    (".gitignore", File),
                    ("mixed", Directory),
                    ("uncached", Directory),
                    ("empty", Directory),
                ],
            ),
            ("mixed", vec![("tracked", File), ("new", File)]),
            ("uncached", vec![("file", File)]),
            ("empty", vec![]),
        ]
        .into_iter()
        .map(|(dir, entries)| {
            (
                dir.into(),
                entries
                    .into_iter()
                    .map(|(name, kind)| (name.into(), kind))
                    .collect::<Vec<_>>()
                    .into(),
            )
        })
        .collect(),
    };
    if includes_ignored {
        listing
            .directories
            .get_mut(&BString::default())
            .expect("the root has a listing")
            .entries
            .extend([
                (".git".into(), Directory.into()),
                ("generated".into(), Directory.into()),
            ]);
        listing
            .directories
            .get_mut(&BString::from("mixed"))
            .expect("mixed has a listing")
            .entries
            .push(("secret.ignored".into(), File.into()));
        listing
            .directories
            .insert("generated".into(), vec![("data".into(), File)].into());
    }
    listing
}

#[test]
fn providers_can_decline_a_single_directory() -> TestResult {
    struct Cache(walk::CachedListing, std::cell::Cell<bool>);

    impl walk::DirectoryCache for Cache {
        fn directory(
            &self,
            path: &bstr::BStr,
            disk_path: &std::path::Path,
        ) -> Option<std::borrow::Cow<'_, walk::CachedDirectory>> {
            assert!(disk_path.is_dir(), "the provider can consult the visited directory");
            if path == "mixed" || path == "uncached" {
                return None;
            }
            self.0.directories.get(path).cloned().map(std::borrow::Cow::Owned)
        }

        fn includes_ignored(&self) -> bool {
            true
        }

        fn filesystem_directory(&self, path: &bstr::BStr, _: &std::path::Path) -> Option<&walk::CachedDirectory> {
            if path == "mixed" {
                self.1.set(true);
                self.0.directories.get(path)
            } else {
                assert_eq!(path, "uncached", "only misses reach the filesystem cache");
                None
            }
        }
    }

    let root = gix_testtools::scripted_fixture_read_only("cached-listing.sh")?;
    let cache = Cache(listing(true), Default::default());
    let collect = |cached_listing: Option<&dyn walk::DirectoryCache>| {
        try_collect_filtered_opts_collect(
            &root,
            None,
            |keep, ctx| walk(&root, ctx, options(), keep),
            None::<&str>,
            Options {
                cached_listing,
                ..Default::default()
            },
        )
    };
    let (_, expected) = collect(None)?;
    let ((out, _), actual) = collect(Some(&cache))?;
    assert!(cache.1.get(), "the walk requested the complete filesystem listing");
    assert_eq!(
        actual, expected,
        "mixing owned listings and disk preserves classifications"
    );
    assert_eq!(
        out.read_dir_calls, 2,
        "both prefetched and live reads count as filesystem work"
    );
    Ok(())
}

#[test]
fn complete_listings_preserve_output_and_avoid_directory_reads() -> TestResult {
    let root = gix_testtools::scripted_fixture_read_only("cached-listing.sh")?;
    assert_eq!(
        std::fs::read_to_string(root.join(".git/untracked-files"))?,
        "mixed/new
top-untracked
uncached/file
",
        "Git excludes ignored files and preserves the tracked child of mixed"
    );
    let listing = listing(true);
    for (options, pattern) in [
        (options(), None),
        (
            walk::Options {
                emit_untracked: CollapseDirectory,
                ..options()
            },
            None,
        ),
        (options_emit_all(), None),
        (
            walk::Options {
                for_deletion: Some(ForDeletionMode::IgnoredDirectoriesCanHideNestedRepositories),
                ..options_emit_all()
            },
            None,
        ),
        (options_emit_all(), Some("mixed/*")),
    ] {
        let ((uncached, _), expected) = try_collect_filtered_opts_collect(
            &root,
            None,
            |keep, ctx| walk(&root, ctx, options, keep),
            pattern,
            Options::default(),
        )?;
        let ((cached, _), actual) = try_collect_filtered_opts_collect(
            &root,
            None,
            |keep, ctx| walk(&root, ctx, options, keep),
            pattern,
            Options {
                cached_listing: Some(&listing),
                ..Default::default()
            },
        )?;
        assert_eq!(
            actual, expected,
            "cached entries retain all classifications and collapse behavior"
        );
        assert_eq!(
            cached.read_dir_calls, 0,
            "complete listings replace every directory read"
        );
        assert_eq!(cached.cached_dir_listings, uncached.read_dir_calls);
        assert!(
            actual.iter().any(|(entry, _)| entry.rela_path == "mixed/new"),
            "the tracked sibling prevents collapsing mixed into an untracked directory"
        );
    }
    Ok(())
}

#[test]
fn cached_file_or_symlink_preserves_directory_matching_without_guessing_the_type() -> TestResult {
    let root = gix_testtools::scripted_fixture_read_only("cached-listing.sh")?;
    let mut listing = listing(true);
    let mixed = listing
        .directories
        .get_mut(&BString::from("mixed"))
        .expect("fixture directory");
    let (_, kind) = mixed
        .entries
        .iter_mut()
        .find(|(name, _)| name == "new")
        .expect("fixture file");
    *kind = walk::CachedEntryKind::FileOrSymlink;
    let names = walk::Options {
        allow_untyped_untracked: true,
        ..options()
    };
    for (opts, exact) in [
        (names, false),
        (options(), true),
        (
            walk::Options {
                symlinks_to_directories_are_ignored_like_directories: true,
                ..names
            },
            true,
        ),
        (
            walk::Options {
                for_deletion: Some(ForDeletionMode::default()),
                ..names
            },
            true,
        ),
    ] {
        let ((out, _), entries) = try_collect_filtered_opts_collect(
            &root,
            None,
            |keep, ctx| walk(&root, ctx, opts, keep),
            None::<&str>,
            Options {
                cached_listing: Some(&listing),
                ..Default::default()
            },
        )?;
        let (entry, _) = entries
            .iter()
            .find(|(e, _)| e.rela_path == "mixed/new")
            .expect("untracked file emitted");
        assert_eq!(
            entry.status, Untracked,
            "an unknown exact type does not hide an untracked leaf"
        );
        assert_eq!(
            entry.disk_kind,
            exact.then_some(File),
            "only a disk read establishes the exact type"
        );
        assert_eq!(
            out.read_dir_calls,
            u32::from(exact),
            "only the directory missing exact types may need a read"
        );
    }
    Ok(())
}

#[test]
fn partial_listings_only_apply_to_options_that_do_not_need_omitted_entries() -> TestResult {
    let root = gix_testtools::scripted_fixture_read_only("cached-listing.sh")?;
    let mut listing = listing(false);
    let mixed = listing
        .directories
        .get_mut(&BString::from("mixed"))
        .expect("fixture directory");
    mixed.entries.retain(|(name, _)| name != "tracked");
    mixed.omitted_tracked = true;
    let collapsed = walk::Options {
        emit_untracked: CollapseDirectory,
        ..options()
    };
    for (options, pattern, use_cache) in [
        (collapsed, None, true),
        (
            walk::Options {
                recurse_repositories: true,
                ..collapsed
            },
            None,
            true,
        ),
        (
            walk::Options {
                emit_tracked: true,
                ..collapsed
            },
            None,
            true,
        ),
        (
            walk::Options {
                emit_ignored: Some(Matching),
                ..collapsed
            },
            None,
            false,
        ),
        (
            walk::Options {
                emit_pruned: true,
                ..collapsed
            },
            None,
            false,
        ),
        (
            walk::Options {
                emit_empty_directories: true,
                ..collapsed
            },
            None,
            false,
        ),
        (
            walk::Options {
                emit_collapsed: true,
                ..collapsed
            },
            None,
            false,
        ),
        (
            walk::Options {
                for_deletion: Some(Default::default()),
                ..collapsed
            },
            None,
            false,
        ),
        (collapsed, Some("mixed/*"), false),
    ] {
        let ((uncached, _), expected) = try_collect_filtered_opts_collect(
            &root,
            None,
            |keep, ctx| walk(&root, ctx, options, keep),
            pattern,
            Options::default(),
        )?;
        let ((cached, _), actual) = try_collect_filtered_opts_collect(
            &root,
            None,
            |keep, ctx| walk(&root, ctx, options, keep),
            pattern,
            Options {
                cached_listing: Some(&listing),
                ..Default::default()
            },
        )?;
        assert_eq!(
            actual, expected,
            "omitting ignored entries cannot change observable output"
        );
        if use_cache {
            assert_eq!(
                cached.read_dir_calls,
                1 + u32::from(options.emit_tracked || options.recurse_repositories),
                "the empty directory and any listing missing requested tracked entries need disk reads"
            );
            assert!(cached.cached_dir_listings > 0);
            assert!(actual.iter().any(|(entry, _)| entry.rela_path == "mixed/new"));
        } else {
            assert_eq!(
                cached.cached_dir_listings, 0,
                "these options require the complete disk listing"
            );
            assert_eq!(cached.read_dir_calls, uncached.read_dir_calls);
        }
    }
    Ok(())
}

#[test]
fn cached_and_uncached_directories_can_be_mixed() -> TestResult {
    let root = gix_testtools::scripted_fixture_read_only("cached-listing.sh")?;
    let mut listing = listing(true);
    listing.directories.remove(&BString::from("uncached"));
    let ((out, _), entries) = try_collect_filtered_opts_collect(
        &root,
        None,
        |keep, ctx| walk(&root, ctx, options(), keep),
        None::<&str>,
        Options {
            cached_listing: Some(&listing),
            ..Default::default()
        },
    )?;
    assert_eq!(
        out.read_dir_calls, 1,
        "only the directory absent from the cache is read"
    );
    assert_eq!(
        out.cached_dir_listings, 3,
        "root, mixed, and empty use their cached listings"
    );
    assert!(
        entries
            .iter()
            .any(|(entry, _)| entry.rela_path == "uncached/file" && entry.status == Untracked),
        "uncached children still contribute their files"
    );
    Ok(())
}

#[test]
fn partial_listings_are_bypassed_when_ignores_are_disabled() -> TestResult {
    let root = gix_testtools::scripted_fixture_read_only("cached-listing.sh")?;
    let listing = listing(false);
    let ((out, _), entries) = try_collect_filtered_opts_collect(
        &root,
        None,
        |keep, mut ctx| {
            ctx.excludes = None;
            walk(&root, ctx, options(), keep)
        },
        None::<&str>,
        Options {
            cached_listing: Some(&listing),
            ..Default::default()
        },
    )?;
    assert_eq!(
        out.cached_dir_listings, 0,
        "without ignores, omitted names become observable"
    );
    assert!(
        entries
            .iter()
            .any(|(entry, _)| entry.rela_path == "mixed/secret.ignored")
    );
    assert!(entries.iter().any(|(entry, _)| entry.rela_path == "generated/data"));
    Ok(())
}

#[test]
fn cached_names_cannot_escape_their_directory() -> TestResult {
    let root = gix_testtools::scripted_fixture_read_only("cached-listing.sh")?;
    for name in [
        "",
        ".",
        "..",
        "../outside",
        "/absolute",
        "nested/file",
        "trailing/",
        "nul\0",
    ] {
        let listing = walk::CachedListing {
            includes_ignored: true,
            directories: [(BString::default(), vec![(name.into(), File)].into())].into(),
        };
        let err = try_collect_filtered_opts_collect(
            &root,
            None,
            |keep, ctx| walk(&root, ctx, options(), keep),
            None::<&str>,
            Options {
                cached_listing: Some(&listing),
                ..Default::default()
            },
        )
        .expect_err("cached entries must have the same single-component names as directory entries");
        assert!(err.is_validation(), "the malformed name {name:?} is rejected");
    }
    Ok(())
}

#[test]
fn cached_walks_obey_interrupts_and_stop_after_the_delegate_breaks() -> TestResult {
    let root = gix_testtools::scripted_fixture_read_only("cached-listing.sh")?;
    let listing = listing(true);
    struct Interrupt;
    impl walk::Delegate for Interrupt {
        fn should_interrupt(&self) -> bool {
            true
        }

        fn can_recurse(&mut self, _: EntryRef<'_>, default: bool) -> bool {
            default
        }

        fn emit(&mut self, _: EntryRef<'_>, _: Option<entry::Status>) -> walk::Action {
            panic!("cancellation prevents cached entries from being emitted");
        }
    }
    let err = try_collect_filtered_opts_collect(
        &root,
        None,
        |_, ctx| walk(&root, ctx, options(), &mut Interrupt),
        None::<&str>,
        Options {
            cached_listing: Some(&listing),
            ..Default::default()
        },
    )
    .expect_err("the cache cannot bypass cancellation");
    assert!(err.is_cancelled());

    struct Stop;
    impl walk::Delegate for Stop {
        fn should_interrupt(&self) -> bool {
            false
        }

        fn can_recurse(&mut self, _: EntryRef<'_>, default: bool) -> bool {
            default
        }

        fn emit(&mut self, entry: EntryRef<'_>, _: Option<entry::Status>) -> walk::Action {
            assert_eq!(
                entry.rela_path.as_ref(),
                "top-untracked",
                "the first cached entry is emitted first"
            );
            std::ops::ControlFlow::Break(())
        }
    }
    let ((out, _), _) = try_collect_filtered_opts_collect(
        &root,
        None,
        |_, ctx| walk(&root, ctx, options(), &mut Stop),
        None::<&str>,
        Options {
            cached_listing: Some(&listing),
            ..Default::default()
        },
    )?;
    assert_eq!(
        out.cached_dir_listings, 1,
        "breaking in the root never visits cached children"
    );
    assert_eq!(out.read_dir_calls, 0, "breaking does not start any disk traversal");
    assert_eq!(out.returned_entries, 1);
    Ok(())
}

#[test]
fn empty_partial_listings_do_not_make_submodule_roots_appear_empty() -> TestResult {
    let root = gix_testtools::scripted_fixture_read_only("cached-listing-empty-submodule.sh")?.join("submodule");
    let listing = walk::CachedListing {
        directories: [(BString::default(), Vec::new().into())].into(),
        includes_ignored: false,
    };
    for cached_listing in [None, Some(&listing as &dyn walk::DirectoryCache)] {
        let ((out, _), entries) = try_collect_filtered_opts_collect(
            &root,
            None,
            |keep, ctx| walk(&root, ctx, options(), keep),
            None::<&str>,
            Options {
                git_dir: Some("../gitdir"),
                cached_listing,
                ..Default::default()
            },
        )?;
        assert!(entries.is_empty(), "the only disk entry is the pruned .git file");
        assert_eq!(
            out.read_dir_calls, 1,
            "an omitted .git file still makes the root nonempty"
        );
        assert_eq!(out.cached_dir_listings, 0, "empty partial listings are read from disk");
    }
    Ok(())
}

#[test]
fn partial_listings_preserve_collapses_with_empty_and_ignored_children() -> TestResult {
    let root = gix_testtools::scripted_fixture_read_only("cached-listing-partial-collapse.sh")?;
    let listing = walk::CachedListing {
        includes_ignored: false,
        directories: [
            (
                "",
                vec![
                    (".gitignore", File),
                    ("parent", Directory),
                    ("with-pruned", Directory),
                    ("nested", Directory),
                    ("only-empty", Directory),
                    ("leaf", Directory),
                ],
            ),
            ("parent", vec![("empty", Directory)]),
            ("with-pruned", vec![(".git", File), ("empty", Directory)]),
            ("nested", vec![("parent", Directory)]),
            ("nested/parent", vec![("empty", Directory)]),
            ("only-empty", vec![("empty", Directory)]),
            (
                "leaf",
                vec![("tracked", File), ("untracked", File), ("empty", Directory)],
            ),
        ]
        .into_iter()
        .map(|(path, entries)| {
            (
                path.into(),
                entries
                    .into_iter()
                    .map(|(name, kind)| (name.into(), kind))
                    .collect::<Vec<_>>()
                    .into(),
            )
        })
        .collect(),
    };
    for emit_untracked in [Matching, CollapseDirectory] {
        let options = walk::Options {
            emit_untracked,
            ..options()
        };
        let ((uncached, _), expected) = try_collect_filtered_opts_collect(
            &root,
            None,
            |keep, ctx| walk(&root, ctx, options, keep),
            None::<&str>,
            Options::default(),
        )?;
        let ((cached, _), actual) = try_collect_filtered_opts_collect(
            &root,
            None,
            |keep, ctx| walk(&root, ctx, options, keep),
            None::<&str>,
            Options {
                cached_listing: Some(&listing),
                ..Default::default()
            },
        )?;
        assert_eq!(
            actual, expected,
            "omitted ignored files cannot make a parent look empty"
        );
        let ((with_tracked, _), mut visible) = try_collect_filtered_opts_collect(
            &root,
            None,
            |keep, ctx| {
                walk(
                    &root,
                    ctx,
                    walk::Options {
                        emit_tracked: true,
                        ..options
                    },
                    keep,
                )
            },
            None::<&str>,
            Options {
                cached_listing: Some(&listing),
                ..Default::default()
            },
        )?;
        visible.retain(|(entry, _)| entry.status != entry::Status::Tracked);
        assert_eq!(visible, actual, "hidden tracked paths still prevent ancestor collapse");
        assert_eq!(
            with_tracked.seen_entries, cached.seen_entries,
            "hidden tracked paths count as seen without being retained for output"
        );
        assert!(
            cached.cached_dir_listings >= 2,
            "a tracked file keeps its parent listing reusable even beside a subdirectory: {cached:?}"
        );
        assert!(cached.read_dir_calls < uncached.read_dir_calls);
        if emit_untracked == CollapseDirectory {
            assert!(
                actual.iter().all(|(entry, _)| {
                    !matches!(
                        entry.rela_path.as_slice(),
                        b"parent" | b"with-pruned" | b"nested" | b"only-empty"
                    )
                }),
                "ignored and pruned files do not make trees of empty untracked directories reportable"
            );
        }
    }
    Ok(())
}

#[test]
fn custom_delegates_keep_directory_callbacks_without_opt_in() -> TestResult {
    #[derive(Default)]
    struct RecordDirectories {
        paths: Vec<BString>,
        omit_ignored: bool,
    }
    impl walk::Delegate for RecordDirectories {
        fn should_interrupt(&self) -> bool {
            false
        }

        fn can_omit_ignored_directories(&self) -> bool {
            self.omit_ignored
        }

        fn emit(&mut self, _: EntryRef<'_>, _: Option<entry::Status>) -> walk::Action {
            std::ops::ControlFlow::Continue(())
        }

        fn can_recurse(&mut self, entry: EntryRef<'_>, default: bool) -> bool {
            self.paths.push(entry.rela_path.as_ref().to_owned());
            default
        }
    }

    let root = gix_testtools::scripted_fixture_read_only("cached-listing.sh")?;
    let collect_callbacks = |cached_listing: Option<&dyn walk::DirectoryCache>, omit_ignored| -> TestResult<_> {
        let mut delegate = RecordDirectories {
            omit_ignored,
            ..Default::default()
        };
        let ((outcome, _), _) = try_collect_filtered_opts_collect(
            &root,
            None,
            |_, ctx| walk(&root, ctx, options(), &mut delegate),
            None::<&str>,
            Options {
                cached_listing,
                ..Default::default()
            },
        )?;
        delegate.paths.sort();
        Ok((outcome, delegate.paths))
    };
    let (uncached, expected) = collect_callbacks(None, false)?;
    assert!(
        expected.iter().any(|path| path == "generated"),
        "ignored directories are visible to the custom recursion callback"
    );
    for includes_ignored in [false, true] {
        let listing = listing(includes_ignored);
        let (cached, actual) = collect_callbacks(Some(&listing), false)?;
        assert_eq!(
            actual, expected,
            "caching must preserve the delegate's directory callbacks"
        );
        if includes_ignored {
            assert_eq!(cached.read_dir_calls, 0, "complete listings need no delegate opt-in");
            assert!(cached.cached_dir_listings > 0);
        } else {
            assert_eq!(
                cached.cached_dir_listings, 0,
                "partial listings require explicit opt-in"
            );
            assert_eq!(cached.read_dir_calls, uncached.read_dir_calls);
        }
    }
    let mut compact = listing(false);
    compact.directories.retain(|path, _| path.is_empty());
    let root = compact.directories.get_mut(&BString::default()).expect("root listing");
    root.entries.retain(|(name, _)| name != ".gitignore");
    root.omitted_tracked = true;
    let (out, actual) = collect_callbacks(Some(&compact), true)?;
    assert_eq!(
        out.cached_dir_listings, 0,
        "permission to omit ignored directories cannot omit tracked ones"
    );
    assert_eq!(actual, expected, "the delegate still sees every directory on disk");
    Ok(())
}
