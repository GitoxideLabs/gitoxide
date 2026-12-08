use gix::Repository;
#[cfg(feature = "parallel")]
use gix_testtools::TestResult;

fn blob_id(repo: &Repository, data: &[u8]) -> gix_hash::ObjectId {
    gix_object::compute_hash(repo.object_hash(), gix_object::Kind::Blob, data).expect("valid object hash")
}

#[cfg(feature = "attributes")]
mod attributes;
#[cfg(feature = "blame")]
mod blame;
#[cfg(feature = "blame")]
mod blame_paths;
#[cfg(feature = "blame")]
mod blame_sparse;
#[cfg(feature = "blame")]
mod blame_textconv;
#[cfg(feature = "blame")]
mod blame_worktree;
mod branch;
#[cfg(feature = "pack-generate")]
mod bundle;
#[cfg(feature = "worktree-mutation")]
mod checkout;
#[cfg(feature = "worktree-mutation")]
mod clean;
pub(crate) mod config;
#[cfg(feature = "excludes")]
mod excludes;
#[cfg(feature = "attributes")]
mod filter;
#[cfg(feature = "fsmonitor-server")]
mod fsmonitor;
#[cfg(feature = "object-maintenance")]
mod gc;
#[cfg(feature = "command")]
mod hooks;
mod location;
#[cfg(feature = "mailmap")]
mod mailmap;
#[cfg(feature = "index")]
mod maintenance;
#[cfg(feature = "merge")]
mod merge;
#[cfg(feature = "notes")]
mod note;
#[cfg(feature = "notify")]
mod notify;
mod object;
mod open;
#[cfg(feature = "pack-generate")]
mod pack;
mod pack_refs;
#[cfg(feature = "attributes")]
mod pathspec;
mod reference;
mod reflog;
mod remote;
#[cfg(feature = "worktree-mutation")]
mod reset;
mod shallow;
mod state;
#[cfg(feature = "attributes")]
mod submodule;
#[cfg(feature = "merge")]
mod submodule_merge;
#[cfg(feature = "merge")]
mod submodule_merge_provider;
mod worktree;

mod format_version {
    use gix::repository::FormatVersion;
    use gix_error::MetadataValue;

    #[test]
    fn upgrade_to_v1_accepts_grandfathered_extensions() -> gix_testtools::TestResult {
        for input in [
            "",
            "[core]\nrepositoryFormatVersion = 0\n",
            "[EXTENSIONS]\nNoOp = true\nPreciousObjects = true\nPartialClone = origin\nWorktreeConfig = true\n",
            "[extensions]\nnoop = false\n[extensions]\nworktreeConfig = true\n",
        ] {
            let config = gix_config::File::try_from(input)?;
            FormatVersion::V0.validate_upgrade_to_v1(&config)?;
        }
        Ok(())
    }

    #[test]
    fn upgrade_to_v1_rejects_unknown_and_v1_only_extensions() -> gix_testtools::TestResult {
        for name in ["futureExtension", "objectFormat", "relativeWorktrees", "refStorage"] {
            let input = format!("[extensions]\nnoop = true\n[extensions]\n{name} = false\n");
            let config = gix_config::File::try_from(input.as_str())?;
            let error = FormatVersion::V0
                .validate_upgrade_to_v1(&config)
                .expect_err("upgrading must not activate an extension ignored in version 0");
            assert!(
                error.is_unsupported(),
                "extension activation requires a different strategy"
            );
            assert!(!error.is_validation(), "extension names are not malformed input");
            assert_eq!(
                error.metadata().next().and_then(|metadata| metadata.get("extension")),
                Some(&MetadataValue::from(name)),
                "the rejected extension is identified even if its value is false"
            );
        }
        Ok(())
    }

    #[test]
    fn upgrade_to_v1_rejects_extension_subsections() -> gix_testtools::TestResult {
        for subsection in ["", "scope"] {
            let input = format!("[extensions \"{subsection}\"]\nnoop = true\n");
            let config = gix_config::File::try_from(input.as_str())?;
            let error = FormatVersion::V0
                .validate_upgrade_to_v1(&config)
                .expect_err("even known extension names cannot have a subsection");
            assert!(error.is_validation(), "extension subsections prevent a safe upgrade");
            let metadata = error.metadata().next().expect("the invalid extension has metadata");
            assert_eq!(
                metadata.get("extension"),
                Some(&MetadataValue::from("noop")),
                "the otherwise-supported extension name remains visible in the diagnostic"
            );
            assert_eq!(
                metadata.get("subsection"),
                Some(&MetadataValue::from(subsection.as_bytes())),
                "the subsection is preserved, including an explicitly empty one"
            );
        }
        Ok(())
    }

    #[test]
    fn already_v1_does_not_repeat_upgrade_validation() -> gix_testtools::TestResult {
        let config = gix_config::File::try_from(
            "[extensions]\nobjectFormat = sha256\nrelativeWorktrees = true\nfutureExtension = true\n\
             [extensions \"scope\"]\nnoop = true\n",
        )?;
        FormatVersion::V1.validate_upgrade_to_v1(&config)?;
        Ok(())
    }
}

#[cfg(feature = "revision")]
mod revision;

#[cfg(feature = "index")]
mod index {
    use gix_testtools::TestResult;

    #[test]
    fn checksum_verification_respects_configuration_trust() -> TestResult {
        use gix_sec::Trust;

        let (fixture, ()) = gix_testtools::scripted_fixture_read_only_with_post("make_basic_repo.sh", 1, |fixture| {
            if let gix_testtools::FixtureState::Uninitialized(path) = fixture {
                let index_path = path.join(".git/index");
                let mut index = std::fs::read(&index_path)?;
                *index.last_mut().expect("the index has a checksum") ^= 1;
                std::fs::write(index_path, index)?;
            }
            Ok(())
        })?;
        for (trust, options, use_config) in [
            (Trust::Reduced, crate::restricted(), false),
            (Trust::Full, crate::restricted(), true),
            (
                Trust::Full,
                crate::restricted().filter_config_section(|meta| meta.source != gix_config::Source::Local),
                false,
            ),
            (
                Trust::Reduced,
                crate::restricted().filter_config_section(|_| true),
                true,
            ),
        ] {
            let mut repo = gix::open_opts(&fixture, options.strict_config(true))?;
            repo.config_snapshot_mut()
                .append_config(["index.skipHash=false"], gix_config::Source::User)?;
            repo.config_snapshot_mut()
                .append(gix_config::File::from_bytes_no_includes(
                    b"[index]
                        skipHash = true
                    ",
                    gix_config::file::Metadata::from(gix_config::Source::Local).with(trust),
                    Default::default(),
                )?)?;
            assert_eq!(
                repo.open_index().is_ok(),
                use_config,
                "only eligible configuration can disable index checksum verification"
            );
        }
        Ok(())
    }

    #[test]
    fn tree_constructor_reuses_index_metadata_without_writing() -> TestResult {
        let repo = crate::basic_repo()?;
        let before = std::fs::read(repo.index_path())?;
        let mut previous = repo.open_index()?;
        for entry in previous.entries_mut() {
            entry.stat.mtime.secs = 1;
            entry.flags |= gix::index::entry::Flags::ASSUME_VALID;
        }
        let index = repo.index_from_tree_with_index(&repo.head_tree_id()?, &previous)?;
        assert_eq!(
            index.path(),
            repo.index_path(),
            "the new index uses the repository's index path"
        );
        for (entry, previous) in index.entries().iter().zip(previous.entries()) {
            assert_eq!(
                entry.stat, previous.stat,
                "the constructor reuses unchanged, non-racy stat"
            );
            assert_eq!(entry.flags, previous.flags, "unchanged files retain assume-valid");
        }
        assert_eq!(
            std::fs::read(repo.index_path())?,
            before,
            "construction only changes memory"
        );
        Ok(())
    }

    #[test]
    fn writing_index_trees_uses_repository_objects_without_writing_the_index() -> TestResult {
        let (repo, _tmp) = crate::basic_rw_repo()?;
        let before = std::fs::read(repo.index_path())?;
        let index = repo.open_index()?;
        assert_eq!(
            repo.write_index_tree(&index)?,
            repo.head_tree_id()?,
            "a clean index produces HEAD's tree"
        );
        assert_eq!(std::fs::read(repo.index_path())?, before, "the index is unchanged");
        Ok(())
    }

    #[test]
    fn missing_shared_index_is_an_error() -> TestResult {
        let (repo, _tmp) = crate::basic_rw_repo()?;
        let workdir = repo.workdir().expect("the fixture has a worktree");
        gix_testtools::git(workdir, "update-index --split-index")?;
        assert_eq!(
            repo.open_index()?.entries().len(),
            1,
            "the split index is initially valid"
        );
        let shared_index = gix_testtools::git(workdir, "rev-parse --shared-index-path")?;
        std::fs::remove_file(workdir.join(shared_index.trim()))?;

        assert!(
            !gix_testtools::run_git(workdir, &["ls-files"])?.success(),
            "Git rejects a split index whose shared file is missing"
        );
        assert!(repo.try_index().is_err(), "the primary index still exists");
        assert!(repo.index_or_empty().is_err(), "a broken index must not become empty");
        assert!(
            repo.index_or_load_from_head().is_err(),
            "a broken index must not be replaced with HEAD"
        );
        assert!(
            repo.index_or_load_from_head_or_empty().is_err(),
            "neither fallback applies to a broken index"
        );
        Ok(())
    }

    #[test]
    fn basics() -> TestResult {
        let repo = crate::named_subrepo_opts("make_basic_repo.sh", "unborn", gix::open::Options::isolated())?;
        let err = repo.index().expect_err("the fixture has no index");
        insta::assert_debug_snapshot!(gix_testtools::redact_debug_snapshot(&err, &[(&repo.git_dir().to_string_lossy(), "<git-dir>")]), "a missing index has standard not-found classification", @r#"
        Message {
            message: "Could not find index file at \"<git-dir>/index\" for opening.",
            class: NotFound,
        }
        "#);
        assert!(
            err.is_not_found(),
            "a missing index has standard not-found classification"
        );
        assert!(
            repo.index_or_load_from_head().is_err(),
            "can't read index if `HEAD^{{tree}}` can't be resolved"
        );
        assert!(
            repo.index_or_load_from_head_or_empty()?.entries().is_empty(),
            "an empty index is created on the fly"
        );
        assert_eq!(
            repo.is_pristine(),
            Some(false),
            "not pristine as it things the initial ref was changed to 'main'"
        );
        assert_eq!(
            repo.refs.is_pristine("refs/heads/main".try_into()?),
            Some(true),
            "This is a quirk of default values in gix and the way we override the initial branch for test fixtures"
        );
        Ok(())
    }
}

#[cfg(feature = "dirwalk")]
mod dirwalk {
    use gix_testtools::TestResult;
    #[cfg(feature = "parallel")]
    use std::sync::{Arc, atomic::AtomicBool};

    use gix_dir::{entry::Kind::*, walk::EmissionMode};

    #[test]
    #[cfg(feature = "parallel")]
    fn dropping_dirwalk_leaves_its_caller_flag_clear() -> TestResult {
        use std::sync::atomic::Ordering;

        let repo = crate::named_repo("make_basic_repo.sh")?;
        let interrupt = Arc::new(AtomicBool::new(false));
        let mut iter = repo.dirwalk_iter(
            repo.index()?,
            None::<&str>,
            {
                let interrupt = Arc::clone(&interrupt);
                move || interrupt.load(Ordering::Relaxed)
            },
            repo.dirwalk_options()?,
        )?;
        assert!(iter.next().transpose()?.is_some(), "the walk yields an untracked entry");
        drop(iter);
        assert!(
            !interrupt.load(Ordering::Relaxed),
            "dropping the iterator does not request caller cancellation"
        );
        Ok(())
    }

    #[test]
    fn basics() -> TestResult {
        let repo = crate::named_repo("make_basic_repo.sh")?;
        let untracked_only = repo.dirwalk_options()?.emit_untracked(EmissionMode::CollapseDirectory);
        let mut collect = gix::dir::walk::delegate::Collect::default();
        let index = repo.index()?;
        repo.dirwalk(&index, None::<&str>, untracked_only, &mut collect)?;
        // `some/` (a tree of only empty directories) is skipped now that empty trees collapse
        // to an empty directory and aren't emitted by default, matching Git which treats it as clean (#2490).
        let expected = [
            ("all-untracked".to_string(), Repository),
            ("bare-repo-with-index.git".to_string(), Directory),
            ("bare.git".into(), Directory),
            ("empty-core-excludes".into(), Repository),
            ("non-bare-repo-without-index".into(), Repository),
            ("non-bare-without-worktree".into(), Directory),
            ("repo.git".into(), Repository),
            ("some-with-file".into(), Directory),
            ("unborn".into(), Repository),
        ];
        assert_eq!(
            collect
                .into_entries_by_path()
                .into_iter()
                .map(|e| (e.0.rela_path.to_string(), e.0.disk_kind.expect("kind is known")))
                .collect::<Vec<_>>(),
            expected,
            "note how bare repos are just directories by default"
        );
        let mut iter = repo.dirwalk_iter(index, None::<&str>, || false, untracked_only)?;
        let mut actual: Vec<_> = iter
            .by_ref()
            .map(std::result::Result::unwrap)
            .map(|item| {
                (
                    item.entry.rela_path.to_string(),
                    item.entry.disk_kind.expect("kind is known"),
                )
            })
            .collect();
        actual.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(actual, expected, "the iterator works the same");
        let out = iter.into_outcome().expect("iteration done and no error");
        assert_eq!(
            out.dirwalk.returned_entries,
            expected.len(),
            "just a minor sanity check, assuming everything else works as well"
        );
        Ok(())
    }

    #[test]
    #[cfg(feature = "parallel")]
    fn dirwalk_iter_reports_a_worker_panic() -> TestResult {
        let repo = crate::named_repo("make_basic_repo.sh")?;
        let mut iter = repo.dirwalk_iter(
            repo.index()?,
            None::<&str>,
            || panic!("interrupt predicate failed"),
            repo.dirwalk_options()?,
        )?;
        let Err(err) = iter.next().expect("the iterator yields a terminal error") else {
            panic!("the walk must not emit entries after a worker panic");
        };
        assert_eq!(
            err.to_string(),
            "Directory walk worker panicked: interrupt predicate failed",
            "the error identifies the worker and preserves the panic message"
        );
        assert!(iter.next().is_none(), "the error is yielded only once");
        assert!(iter.into_outcome().is_none(), "a failed walk has no outcome");
        Ok(())
    }

    #[test]
    fn dirwalk_iter_reports_caller_cancellation() -> TestResult {
        let repo = crate::named_repo("make_basic_repo.sh")?;
        let cancelled = std::cell::Cell::new(true);
        #[cfg(feature = "parallel")]
        let should_interrupt = move || cancelled.get();
        #[cfg(not(feature = "parallel"))]
        let should_interrupt = || cancelled.get();
        let err = repo
            .dirwalk_iter(repo.index()?, None::<&str>, should_interrupt, repo.dirwalk_options()?)
            .and_then(|mut iter| {
                iter.try_for_each(|entry| {
                    entry?;
                    panic!("a pre-cancelled walk must not emit entries");
                })
            })
            .expect_err("the iterator reports the caller's cancellation");
        assert!(err.is_cancelled(), "the iterator returns a cancellation error");
        Ok(())
    }
}

#[test]
fn size_in_memory() {
    let actual_size = std::mem::size_of::<Repository>();
    // The selected index path adds one `PathBuf` to the repository.
    // Network-client features add protocol permission caching to `Repository::config`,
    // which grows the type by one more cached cell.
    // The ODB handle's sharing policy brings the Windows workspace layout to 1504 bytes.
    // Also allow for the related-repository callback and the refresh policy in both the ODB handle and config cache.
    // Linux x86-64 feature tests measured 1552 bytes with SHA-256 and either network client.
    let limit = if cfg!(all(
        feature = "sha256",
        any(feature = "blocking-network-client", feature = "async-network-client")
    )) {
        1552
    } else {
        1544
    };
    // The related-repository callback in `open::Options` brings the limit to 1512 bytes.
    // A Unix credential-cache launcher occupies one pointer in `open::Options`.
    let limit = limit
        + if cfg!(all(unix, feature = "credentials")) {
            std::mem::size_of::<usize>()
        } else {
            0
        };
    assert!(
        actual_size <= limit,
        "size of Repository shouldn't change without us noticing, it's meant to be cloned: should have been at most {limit:?}, was {actual_size}"
    );
}

#[test]
#[cfg(feature = "parallel")]
fn thread_safe_repository_is_sync() -> TestResult {
    fn f<T: Send + Sync + Clone>(_t: T) {}
    f(crate::util::basic_repo()?.into_sync());
    Ok(())
}

#[test]
#[cfg(feature = "parallel")]
fn repository_is_send() -> TestResult {
    fn f<T: Send + Clone>(_t: T) {}
    f(crate::util::basic_repo()?);
    Ok(())
}
