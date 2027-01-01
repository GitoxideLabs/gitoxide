use filetime::FileTime;
use gix_index::{State, Version, entry, extension, write, write::Options};
use gix_testtools::TestResult;

use crate::Fixture::*;

#[test]
fn conditional_writes_require_the_original_index_and_an_available_lock() -> TestResult {
    let dir = gix_testtools::tempfile::TempDir::new()?;
    let hash = gix_testtools::object_hash();
    for skip_hash in [false, true] {
        let path = dir.path().join(format!("index-{skip_hash}"));
        let lock = path.with_extension("lock");
        let options = Options {
            skip_hash,
            ..Default::default()
        };
        let permissions = gix_fs::SharedPermissions::Umask;
        let mut index = gix_index::File::from_state(State::new(hash), &path);
        index.set_fs_monitor_token(Some(extension::fs_monitor::Token::V2 { token: "old".into() }));
        assert!(
            !index.write_if_unchanged(options, permissions, None)?,
            "a synthetic index has no snapshot"
        );
        index.write(options, permissions, None)?;
        assert!(
            index.write_if_unchanged(
                options,
                permissions,
                Some(gix_fs::FsyncMethod::Fsync { best_effort: false }),
            )?,
            "a successful write updates the snapshot"
        );
        let mut old = gix_index::File::at(&path, hash, false, Default::default())?;
        std::fs::write(&lock, "another writer")?;
        assert!(
            !old.write_if_unchanged(options, permissions, None)?,
            "an optional write skips a busy index"
        );
        assert_eq!(
            std::fs::read(&lock)?,
            b"another writer",
            "another writer retains its lock"
        );
        std::fs::remove_file(lock)?;
        let new_token = extension::fs_monitor::Token::V2 { token: "new".into() };
        index.set_fs_monitor_token(Some(new_token.clone()));
        index.write(options, permissions, None)?;
        assert!(
            !old.write_if_unchanged(options, permissions, None)?,
            "a stale snapshot cannot replace the index"
        );
        assert_eq!(
            gix_index::File::at(&path, hash, false, Default::default())?
                .fs_monitor()
                .map(extension::FsMonitor::token),
            Some(&new_token),
            "the newer writer's checkpoint survives"
        );
        std::fs::remove_file(&path)?;
        assert!(
            !index.write_if_unchanged(options, permissions, None)?,
            "optional refresh does not recreate a deleted index"
        );
    }
    Ok(())
}

#[test]
#[cfg(unix)]
fn shared_permissions_apply_to_new_and_replaced_indexes() -> crate::Result {
    use std::{fs, os::unix::fs::PermissionsExt};

    let dir = gix_testtools::tempfile::TempDir::new()?;
    let path = dir.path().join("index");
    let mut index = gix_index::File::from_state(State::new(gix_testtools::object_hash()), path.clone());
    for mode in [0o640, 0o660] {
        index.write(Default::default(), gix_fs::SharedPermissions::Explicit(mode), None)?;
        assert_eq!(
            fs::metadata(&path)?.permissions().mode() & 0o777,
            mode,
            "the committed index uses the sharing policy after the umask"
        );
        assert!(
            gix_index::File::at(&path, gix_testtools::object_hash(), false, Default::default())?
                .entries()
                .is_empty(),
            "permission handling retains a readable index"
        );
    }
    Ok(())
}

#[test]
fn fsmonitor_extension_survives_writing() -> TestResult {
    let index = Loose("FSMN").open();
    let mut bytes = Vec::new();
    index.write_to(&mut bytes, Default::default())?;
    let (written, _) = State::from_bytes(&bytes, FileTime::now(), gix_hash::Kind::Sha1, Default::default())?;
    assert!(
        written.fs_monitor().is_some(),
        "writing the index must retain the filesystem monitor token"
    );
    Ok(())
}

/// Round-trips should eventually be possible for all files we have, as we write them back exactly as they were read.
#[test]
fn roundtrips() -> TestResult {
    let input = [
        (Loose("extended-flags"), only_tree_ext()),
        (Loose("conflicting-file"), only_tree_ext()),
        (Loose("very-long-path"), only_tree_ext()),
        (
            Generated("v2"),
            options_with(write::Extensions::Given {
                tree_cache: true,
                untracked_cache: false,
                resolve_undo: false,
                end_of_index_entry: true,
            }),
        ),
        (Generated("v2_empty"), only_tree_ext()),
        (Generated("v2_more_files"), only_tree_ext()),
        (Generated("v2_all_file_kinds"), only_tree_ext()),
    ];

    for (fixture, options) in input {
        // Loose fixtures only exist as SHA-1 version.
        if gix_testtools::object_hash() != gix_hash::Kind::Sha1 && matches!(fixture, Loose(_)) {
            continue;
        }

        let expected = fixture.open();
        let expected_bytes = std::fs::read(fixture.to_path())?;
        let mut out_bytes = Vec::new();

        let (actual_version, _digest) = expected.write_to(&mut out_bytes, options)?;
        let (actual, _) = State::from_bytes(
            &out_bytes,
            FileTime::now(),
            gix_testtools::object_hash(),
            Default::default(),
        )?;

        let name = fixture.to_name();
        compare_states_against_baseline(&actual, actual_version, &expected, options, name);
        compare_raw_bytes(&out_bytes, &expected_bytes, name);
    }
    Ok(())
}

#[test]
fn long_paths_match_git() -> TestResult {
    let dir = crate::scripted_fixture_read_only("make_index/long_paths.sh")?;
    let hash = gix_testtools::object_hash();
    for (input, version, expected) in [
        ("v2-no-tree", Version::V2, "v2-no-tree"),
        ("v2", Version::V2, "v2"),
        ("v3", Version::V3, "v3"),
        ("v4-plain", Version::V4, "v2"),
        ("v4-extended", Version::V4, "v3"),
    ] {
        let file = gix_index::File::at(dir.join(input), hash, false, Default::default())?;
        assert_eq!(file.version(), version, "Git wrote the requested {input} format");
        assert_eq!(file.entries().len(), 28, "two entries per path length");
        for entry in file.entries() {
            assert!(
                !entry.flags.intersects(entry::Flags::PATH_LEN),
                "length bits are disk-only"
            );
            let extended = expected == "v3" && entry.path(&file).starts_with(b"b");
            assert_eq!(
                entry.flags.contains(entry::Flags::SKIP_WORKTREE),
                extended,
                "skip-worktree was set for the v3 index specifically"
            );
        }
        let mut out = Vec::new();
        file.write_to(&mut out, only_tree_ext())?;
        compare_raw_bytes(&out, &std::fs::read(dir.join(expected))?, input);
    }
    Ok(())
}

#[test]
fn untracked_caches_roundtrip_when_enabled() -> TestResult {
    for fixture in [
        Generated("untracked_cache_empty"),
        Generated("untracked_cache_populated"),
        Generated("untracked_cache_nested"),
        Loose("UNTR"),
        Loose("UNTR-with-oids"),
    ] {
        let expected = fixture.open();
        assert!(expected.untracked().is_some(), "the fixture has an untracked cache");
        for extensions in [
            write::Extensions::AllUnconditionally,
            write::Extensions::All,
            write::Extensions::Given {
                tree_cache: false,
                untracked_cache: true,
                resolve_undo: false,
                end_of_index_entry: true,
            },
            write::Extensions::Given {
                tree_cache: true,
                untracked_cache: false,
                resolve_undo: false,
                end_of_index_entry: true,
            },
            write::Extensions::None,
        ] {
            let mut out = Vec::new();
            expected.write_to(&mut out, options_with(extensions))?;
            let (actual, _) =
                State::from_bytes(&out, expected.timestamp(), expected.object_hash(), Default::default())?;
            if extensions.should_write(extension::untracked_cache::SIGNATURE).is_some() {
                if matches!(extensions, write::Extensions::All) {
                    let cache = actual.untracked().expect("All writes the untracked cache");
                    let original = expected.untracked().expect("the fixture has an untracked cache");
                    assert_eq!(cache.identifier(), original.identifier(), "cache identity is retained");
                    assert_eq!(
                        cache.directories().len(),
                        original.directories().len(),
                        "directory structure is retained"
                    );
                    for (directory, old) in cache.directories().iter().zip(original.directories()) {
                        assert_eq!(directory.name, old.name, "directory names are retained");
                        assert_eq!(
                            directory.sub_directories, old.sub_directories,
                            "child directories are retained"
                        );
                        assert_eq!(
                            directory.exclude_file_oid, old.exclude_file_oid,
                            "ignore hashes are retained"
                        );
                        assert!(
                            directory.stat.is_none() && directory.untracked_entries.is_empty() && !directory.check_only,
                            "All invalidates cached directory listings"
                        );
                    }
                } else {
                    assert_eq!(
                        format!("{:#?}", actual.untracked()),
                        format!("{:#?}", expected.untracked()),
                        "writing {} preserves its untracked cache, including directory validity and ignore hashes",
                        fixture.to_name()
                    );
                }
                if let Generated(_) = &fixture {
                    let root = expected
                        .path()
                        .parent()
                        .and_then(std::path::Path::parent)
                        .expect("generated indexes live in the fixture's .git directory");
                    let temporary = gix_testtools::tempfile::TempDir::new()?;
                    let index_path = temporary.path().join("index");
                    std::fs::write(&index_path, &out)?;
                    let arguments = [
                        "--no-optional-locks",
                        "ls-files",
                        "--others",
                        "--exclude-standard",
                        "-z",
                    ];
                    let expected_listing = gix_testtools::git_command(root).args(arguments).output()?;
                    let actual_listing = gix_testtools::git_command(root)
                        .args(arguments)
                        .env("GIT_INDEX_FILE", &index_path)
                        .output()?;
                    assert!(
                        expected_listing.status.success(),
                        "Git can read the original fixture index"
                    );
                    assert!(
                        actual_listing.status.success(),
                        "Git can read the serialized UNTR: {actual_listing:?}"
                    );
                    assert_eq!(
                        actual_listing.stdout, expected_listing.stdout,
                        "Git produces the same untracked listing from its own index and the serialized cache"
                    );
                }
            } else {
                assert!(
                    actual.untracked().is_none(),
                    "untracked caches can be omitted explicitly"
                );
            }
        }
    }
    Ok(())
}

#[test]
fn default_write_invalidates_the_untracked_cache_after_an_index_edit() -> TestResult {
    let mut index = Generated("untracked_cache_nested").open();
    let original_cache = index.set_untracked(None).expect("the source has a populated cache");
    let root = index
        .path()
        .parent()
        .and_then(std::path::Path::parent)
        .expect("the generated index lives in .git")
        .to_owned();
    index.remove_entries(|_, path, _| path == "tracked-dir-with-ignore/tracked-file");
    index.set_untracked(Some(original_cache));
    let original_cache = format!("{:#?}", index.untracked());
    let temporary = gix_testtools::tempfile::TempDir::new()?;
    index.set_path(temporary.path().join("index"));
    index.write(Options::default(), Default::default(), None)?;
    assert_eq!(
        format!("{:#?}", index.untracked()),
        original_cache,
        "writing does not mutate the in-memory cache"
    );

    let status = gix_testtools::git_command(root)
        .args([
            "--no-optional-locks",
            "status",
            "--porcelain",
            "--untracked-files=normal",
            "-z",
        ])
        .env("GIT_INDEX_FILE", index.path())
        .output()?;
    assert!(status.status.success(), "Git reads the edited index: {status:?}");
    assert!(
        status
            .stdout
            .split(|byte| *byte == 0)
            .any(|line| line == b"?? tracked-dir-with-ignore/tracked-file"),
        "Git lists the file whose index entry was removed"
    );
    let reopened = gix_index::File::at(index.path(), index.object_hash(), false, Default::default())?;
    let cache = reopened.untracked().expect("default writes retain the untracked cache");
    assert!(
        cache.directories().iter().all(|directory| directory.stat.is_none()
            && directory.untracked_entries.is_empty()
            && !directory.check_only),
        "default writes invalidate all cached directory listings"
    );
    Ok(())
}

#[test]
fn default_write_invalidates_all_tree_nodes_after_index_edits() -> TestResult {
    let mut index = Generated("v2_deeper_tree").open();
    let original_tree = index.tree().expect("committing populates TREE").clone();
    let root = index
        .path()
        .parent()
        .and_then(std::path::Path::parent)
        .expect("the generated index lives in .git")
        .to_owned();
    index
        .entry_mut_by_path_and_stage("sub/a/1".into(), entry::Stage::Unconflicted)
        .expect("the fixture tracks this nested file")
        .mode = entry::Mode::FILE_EXECUTABLE;
    index
        .entry_mut_by_path_and_stage("sub/c/d/3".into(), entry::Stage::Unconflicted)
        .expect("the fixture tracks this deeply nested file")
        .flags
        .insert(entry::Flags::REMOVE);
    index.set_tree(Some(original_tree.clone()));

    let temporary = gix_testtools::tempfile::TempDir::new()?;
    index.set_path(temporary.path().join("cached-index"));
    index.write(Options::default(), Default::default(), None)?;
    assert_eq!(
        index.tree(),
        Some(&original_tree),
        "writing does not mutate the in-memory cache"
    );
    let reopened = gix_index::File::at(index.path(), index.object_hash(), false, Default::default())?;
    assert_invalidated_tree(reopened.tree().expect("All retains TREE"), &original_tree);
    reopened.verify_extensions(false, gix_object::find::Never)?;

    let uncached_path = temporary.path().join("uncached-index");
    let mut uncached_bytes = Vec::new();
    index.write_to(&mut uncached_bytes, options_with(write::Extensions::None))?;
    std::fs::write(&uncached_path, uncached_bytes)?;
    // Git may write trees and refresh the index, but must not modify the read-only fixture.
    let objects = temporary.path().join("objects");
    std::fs::create_dir(&objects)?;
    let write_tree = |path| {
        gix_testtools::git_command(&root)
            .arg("write-tree")
            .env("GIT_INDEX_FILE", path)
            .env("GIT_OBJECT_DIRECTORY", &objects)
            .env("GIT_ALTERNATE_OBJECT_DIRECTORIES", root.join(".git/objects"))
            .output()
    };
    let cached = write_tree(index.path())?;
    let uncached = write_tree(&uncached_path)?;
    assert!(
        cached.status.success() && uncached.status.success(),
        "Git reads both indexes: {cached:?}, {uncached:?}"
    );
    assert_eq!(
        cached.stdout, uncached.stdout,
        "invalidated caches produce the same tree as rebuilding from scratch"
    );
    assert_ne!(
        cached.stdout,
        format!("{}\n", original_tree.id).as_bytes(),
        "the rebuilt tree reflects the entry edits"
    );
    Ok(())
}

#[test]
fn optional_extensions_can_be_selected_independently() {
    let signatures = [
        extension::tree::SIGNATURE,
        extension::untracked_cache::SIGNATURE,
        extension::resolve_undo::SIGNATURE,
        extension::end_of_index_entry::SIGNATURE,
    ];
    for signature in signatures {
        for extensions in [write::Extensions::default(), write::Extensions::AllUnconditionally] {
            assert_eq!(
                extensions.should_write(signature),
                Some(signature),
                "all modes select every writable optional extension"
            );
        }
        assert_eq!(
            write::Extensions::None.should_write(signature),
            None,
            "None selects no optional extensions"
        );
    }
    for mask in 0..(1 << signatures.len()) {
        let enabled = std::array::from_fn(|i| mask & (1 << i) != 0);
        let [tree_cache, untracked_cache, resolve_undo, end_of_index_entry] = enabled;
        let extensions = write::Extensions::Given {
            tree_cache,
            untracked_cache,
            resolve_undo,
            end_of_index_entry,
        };
        for (signature, enabled) in signatures.into_iter().zip(enabled) {
            assert_eq!(
                extensions.should_write(signature),
                enabled.then_some(signature),
                "Given selects only enabled extensions ({signature:?})"
            );
        }
        assert_eq!(
            extensions.should_write(extension::sparse::SIGNATURE),
            None,
            "mandatory extensions cannot be selected"
        );
    }
}

#[test]
fn skip_hash() -> TestResult {
    let tmp = gix_testtools::tempfile::TempDir::new()?;
    let path = tmp.path().join("index");
    let mut expected = Generated("v2_more_files").open();
    assert!(expected.checksum().is_some(), "the fixture starts with a checksum");

    expected.set_path(&path);
    for (skip_hash, sync_method) in [
        (false, None),
        (true, Some(gix_fs::FsyncMethod::default())),
        (false, None),
    ] {
        expected.write(
            Options {
                extensions: Default::default(),
                skip_hash,
            },
            Default::default(),
            sync_method,
        )?;
        assert_eq!(
            expected.checksum().is_none(),
            skip_hash,
            "writing without a hash clears the checksum; hashing again restores it"
        );

        let actual = gix_index::File::at(&path, expected.object_hash(), false, Default::default())?;
        assert_eq!(
            actual.checksum(),
            expected.checksum(),
            "checksum availability and value agree immediately after writing and after reopening"
        );
    }

    Ok(())
}

#[test]
fn roundtrips_sparse_index() -> TestResult {
    // NOTE: I initially tried putting these fixtures into the main roundtrip test above,
    // but the call to `compare_raw_bytes` panics. It seems like git is using a different
    // ordering when it comes to writing the tree extension. Need to investigate more, hence
    // the separate test for now.
    //
    //          git                     gitoxide
    //
    //          treeroot                treeroot
    //            | d                     | c1
    //            | d/c4                  | c1/c2
    //            | c1                    | c1/c3
    //            | c1/c2                 | d
    //            | c1/c3                 | d/c4
    //

    let input = [
        ("v3_skip_worktree", only_tree_ext()),
        ("v3_sparse_index_non_cone", only_tree_ext()),
        ("v3_sparse_index", only_tree_ext()),
        ("v2_sparse_index_no_dirs", only_tree_ext()),
    ];

    for (fixture, options) in input {
        let fixture = Generated(fixture);
        let expected = fixture.open();
        let _expected_bytes = std::fs::read(fixture.to_path())?;
        let mut out_bytes = Vec::new();

        let (actual_version, _) = expected.write_to(&mut out_bytes, options)?;
        let (actual, _) = State::from_bytes(
            &out_bytes,
            FileTime::now(),
            gix_testtools::object_hash(),
            Default::default(),
        )?;

        compare_states_against_baseline(&actual, actual_version, &expected, options, fixture.to_name());
        // TODO: make this work and re-enable it, once this is done the fixtures can be merged into the main "roundtrip" test
        // compare_raw_bytes(&out_bytes, &_expected_bytes, fixture);
    }
    Ok(())
}

#[test]
fn state_comparisons_with_various_extension_configurations() -> TestResult {
    for fixture in [
        Loose("extended-flags"),
        Loose("conflicting-file"),
        Loose("very-long-path"),
        Loose("FSMN"),
        Loose("REUC"),
        Loose("UNTR-with-oids"),
        Loose("UNTR"),
        Generated("v2_empty"),
        Generated("v2"),
        Generated("v2_more_files"),
        Generated("v2_all_file_kinds"),
        Generated("v2_split_index"),
        // TODO: this fails because git allows to configure the index version while gitoxide doesn't
        //       the fixture artificially sets the version to V4 and gitoxide writes it back out as the lowest required version, V2
        // Generated("v4_more_files_IEOT"),
        Generated("v3_skip_worktree"),
        Generated("v3_added_files"),
        Generated("v3_sparse_index_non_cone"),
        Generated("v3_sparse_index"),
        // TODO: this fails because git writes the sdir extension in this case while gitoxide doesn't
        // Generated("v2_sparse_index_no_dirs"),
    ] {
        // Loose fixtures only exist as SHA-1 version.
        if gix_testtools::object_hash() != gix_hash::Kind::Sha1 && matches!(fixture, Loose(_)) {
            continue;
        }

        for options in [
            options_with(write::Extensions::None),
            options_with(write::Extensions::All),
            options_with(write::Extensions::AllUnconditionally),
            options_with(write::Extensions::Given {
                tree_cache: true,
                untracked_cache: false,
                resolve_undo: false,
                end_of_index_entry: false,
            }),
            options_with(write::Extensions::Given {
                tree_cache: false,
                untracked_cache: false,
                resolve_undo: false,
                end_of_index_entry: true,
            }),
            options_with(write::Extensions::Given {
                tree_cache: false,
                untracked_cache: false,
                resolve_undo: true,
                end_of_index_entry: false,
            }),
        ] {
            let expected = fixture.open();
            let fixture = fixture.to_name();

            let mut out = Vec::<u8>::new();
            let (actual_version, _digest) = expected.write_to(&mut out, options)?;

            let (actual, _) =
                State::from_bytes(&out, FileTime::now(), gix_testtools::object_hash(), Default::default())?;
            compare_states(&actual, actual_version, &expected, options, fixture);
        }
    }
    Ok(())
}

#[test]
fn extended_flags_automatically_upgrade_the_version_to_avoid_data_loss() -> TestResult {
    let mut expected = Generated("v2").open();
    assert_eq!(expected.version(), Version::V2);
    expected.entries_mut()[0].flags.insert(entry::Flags::EXTENDED);

    let mut buf = Vec::new();
    let (actual_version, _digest) = expected.write_to(&mut buf, Default::default())?;
    assert_eq!(actual_version, Version::V3, "extended flags need V3");

    Ok(())
}

#[test]
fn remove_flag_is_respected() -> TestResult {
    let mut index = Generated("v4_more_files_IEOT").open();
    let total_entries = 10;
    assert_eq!(index.entries().len(), total_entries);
    let entries_to_remove = 4;
    for entry in &mut index.entries_mut()[..entries_to_remove] {
        entry.flags.toggle(entry::Flags::REMOVE);
    }
    index.entries_mut()[0].flags.insert(entry::Flags::EXTENDED);
    let mut buf = Vec::<u8>::new();
    let (version, _) = index.write_to(&mut buf, Default::default())?;
    assert_eq!(
        version,
        Version::V3,
        "even removed entries participate in version detection"
    );

    let (state, _checksum) =
        State::from_bytes(&buf, FileTime::now(), gix_testtools::object_hash(), Default::default())?;
    assert_eq!(
        state.entries().len(),
        total_entries - entries_to_remove,
        "entries are removed when writing"
    );
    assert_eq!(
        state.entries().iter().map(|e| e.path(&state)).collect::<Vec<_>>(),
        index.entries()[entries_to_remove..]
            .iter()
            .map(|e| e.path(&index))
            .collect::<Vec<_>>(),
        "the correct entries are removed"
    );
    Ok(())
}

#[test]
fn indices_larger_than_the_write_buffer_roundtrip() -> TestResult {
    let dir = gix_testtools::tempfile::TempDir::new()?;
    for object_hash in [gix_hash::Kind::Sha1, gix_hash::Kind::Sha256] {
        let mut state = State::new(object_hash);
        for idx in 0..2000 {
            let flags = if idx % 2 == 0 {
                entry::Flags::empty()
            } else {
                entry::Flags::EXTENDED | entry::Flags::SKIP_WORKTREE
            };
            let stat = entry::Stat {
                size: idx as u32,
                ..Default::default()
            };
            let path = format!("{idx:04}{}", "p".repeat(idx % 64));
            state.dangerously_push_entry(stat, object_hash.null(), flags, entry::Mode::FILE, path.as_str().into());
        }

        let mut expected = gix_index::File::from_state(state, dir.path().join(object_hash.to_string()));
        for skip_hash in [false, true] {
            expected.write(
                Options {
                    skip_hash,
                    ..Default::default()
                },
                Default::default(),
                None,
            )?;
            assert!(
                std::fs::metadata(expected.path())?.len() > 2 * 64 * 1024,
                "the index is written and hashed in multiple chunks"
            );

            let actual = gix_index::File::at(expected.path(), object_hash, false, Default::default())?;
            assert_eq!(
                actual.checksum().is_none(),
                skip_hash,
                "the checksum was validated when reading, unless it was skipped"
            );
            assert_eq!(
                actual.checksum(),
                expected.checksum(),
                "the returned checksum is the one that was written"
            );
            assert_eq!(actual.entries(), expected.entries(), "all entries are written in order");
            assert_eq!(
                actual.path_backing(),
                expected.path_backing(),
                "all paths are written in full"
            );
        }
    }
    Ok(())
}

#[test]
fn partial_writes_are_completed_and_write_errors_are_not_lost() -> TestResult {
    /// Writes a single byte at a time, and fails once when `fail_at_len` bytes were written.
    struct Writer {
        out: Vec<u8>,
        fail_at_len: Option<usize>,
    }

    impl std::io::Write for Writer {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            if self.fail_at_len.take_if(|len| *len == self.out.len()).is_some() {
                return Err(std::io::Error::other("failed once"));
            }
            self.out.extend(buf.first());
            Ok(buf.len().min(1))
        }

        fn flush(&mut self) -> std::io::Result<()> {
            panic!("writing an index must not flush the destination")
        }
    }

    let mut index = Generated("v2_more_files").open();
    // A path larger than a chunk exercises writes both during serialization and when draining the final bytes.
    index.dangerously_push_entry(
        Default::default(),
        gix_testtools::object_hash().null(),
        entry::Flags::empty(),
        entry::Mode::FILE,
        "p".repeat(70_000).as_str().into(),
    );
    let empty = gix_index::File::from_state(State::new(gix_testtools::object_hash()), "unused");
    for (index, skip_hash) in [(&empty, false), (&empty, true), (&index, false), (&index, true)] {
        let options = Options {
            skip_hash,
            ..Default::default()
        };
        let mut expected = Vec::new();
        index.write_to(&mut expected, options)?;

        let mut writer = Writer {
            out: Vec::new(),
            fail_at_len: None,
        };
        index.write_to(&mut writer, options)?;
        assert_eq!(writer.out, expected, "partial writes are retried until all is written");

        let checksum_offset = expected.len() - index.object_hash().len_in_bytes();
        for fail_at_len in [0, checksum_offset / 2, checksum_offset - 1, checksum_offset] {
            let mut writer = Writer {
                out: Vec::new(),
                fail_at_len: Some(fail_at_len),
            };
            assert!(
                index.write_to(&mut writer, options).is_err(),
                "errors are reported even if they happen when writing buffered data or the checksum"
            );
            assert_eq!(writer.out, expected[..fail_at_len], "writing stops at the first error");
        }
    }
    Ok(())
}

fn compare_states_against_baseline(
    actual: &State,
    actual_version: Version,
    expected: &State,
    options: Options,
    fixture: &str,
) {
    compare_states(actual, actual_version, expected, options, fixture);

    assert_eq!(
        actual.tree(),
        expected.tree(),
        "tree extension mismatch, actual vs expected in {fixture:?}"
    );
}

fn compare_states(actual: &State, actual_version: Version, expected: &State, options: Options, fixture: &str) {
    actual.verify_entries().expect("valid");
    actual.verify_extensions(false, gix_object::find::Never).expect("valid");

    assert_eq!(
        actual.version(),
        actual_version,
        "version mismatch, read vs written, in {fixture:?}"
    );
    if matches!(options.extensions, write::Extensions::All) {
        match (actual.tree(), expected.tree()) {
            (Some(actual), Some(expected)) => assert_invalidated_tree(actual, expected),
            (actual, expected) => assert_eq!(actual, expected, "absent caches are not created in {fixture:?}"),
        }
    } else {
        assert_eq!(
            actual.tree(),
            options
                .extensions
                .should_write(extension::tree::SIGNATURE)
                .and_then(|_| expected.tree()),
            "tree extension mismatch, actual vs option in {fixture:?}"
        );
    }

    // As `write_to` does / should not mutate we can test those properties here.
    // Anything that can be configured has to be tested separately when comparing against baseline
    assert_eq!(
        actual.version(),
        expected.version(),
        "version mismatch, actual vs expected, in {fixture:?}"
    );
    assert_eq!(
        actual.is_sparse(),
        expected.is_sparse(),
        "sparse index entries extension mismatch in {fixture:?}"
    );
    assert_eq!(
        actual.entries().len(),
        expected.entries().len(),
        "entry count mismatch in {fixture:?}",
    );
    assert_eq!(actual.entries(), expected.entries(), "entries mismatch in {fixture:?}");
    assert_eq!(
        actual.resolve_undo(),
        options
            .extensions
            .should_write(extension::resolve_undo::SIGNATURE)
            .and_then(|_| expected.resolve_undo()),
        "resolve-undo stages mismatch in {fixture:?}"
    );
    assert_eq!(
        actual.path_backing(),
        expected.path_backing(),
        "path_backing mismatch in {fixture:?}",
    );
}

fn assert_invalidated_tree(actual: &extension::Tree, expected: &extension::Tree) {
    assert!(
        actual.num_entries.is_none() && actual.id.is_null(),
        "all cache-tree nodes are invalidated"
    );
    assert_eq!(actual.name, expected.name, "cache-tree names are retained");
    assert_eq!(
        actual.children.len(),
        expected.children.len(),
        "cache-tree structure is retained"
    );
    for (actual, expected) in actual.children.iter().zip(&expected.children) {
        assert_invalidated_tree(actual, expected);
    }
}

fn compare_raw_bytes(generated: &[u8], expected: &[u8], fixture: &str) {
    assert_eq!(generated.len(), expected.len(), "file length mismatch in {fixture:?}");

    let print_range = 10;
    for (index, (a, b)) in generated.iter().zip(expected.iter()).enumerate() {
        if a != b {
            let range_left = index.saturating_sub(print_range);
            let range_right = (index + print_range).min(generated.len());
            let generated = &generated[range_left..range_right];
            let expected = &expected[range_left..range_right];

            panic! {"\n\nRoundtrip failed for index in fixture {fixture:?} at position {index:?}\n\
            \t  Actual: ... {generated:?} ...\n\
            \tExpected: ... {expected:?} ...\n\n\
            "}
        }
    }
}

fn only_tree_ext() -> Options {
    Options {
        extensions: write::Extensions::Given {
            end_of_index_entry: false,
            tree_cache: true,
            untracked_cache: false,
            resolve_undo: false,
        },
        skip_hash: false,
    }
}

fn options_with(extensions: write::Extensions) -> Options {
    Options {
        extensions,
        skip_hash: false,
    }
}
