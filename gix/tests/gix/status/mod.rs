use crate::Result;
mod fsmonitor;
mod fsmonitor_daemon;
mod tree_index;
mod untracked_cache;
pub fn submodule_repo(name: &str) -> Result<gix::Repository> {
    use crate::util::named_subrepo_opts;
    Ok(named_subrepo_opts(
        "make_submodules.sh",
        name,
        gix::open::Options::isolated(),
    )?)
}

pub fn repo(name: &str) -> Result<gix::Repository> {
    use crate::util::named_subrepo_opts;
    Ok(named_subrepo_opts(
        "make_status_repos.sh",
        name,
        gix::open::Options::isolated(),
    )?)
}

#[test]
fn status_io_threads() -> gix_error::TestResult {
    let mut repo = repo("untracked-only")?;
    let default = cfg!(target_os = "macos").then_some(4);
    assert_eq!(
        repo.status_thread_pool(None, None)?.size(),
        gix::parallel::num_threads(default),
        "the platform default limits macOS metadata contention"
    );
    repo.config_snapshot_mut()
        .append_config(["gitoxide.core.ioThreads=2"], gix_config::Source::User)?;
    let pool = repo.status_thread_pool(None, None)?;
    assert_eq!(
        pool.size(),
        gix::parallel::num_threads(Some(2)),
        "status honors the configured I/O budget"
    );
    assert_eq!(
        repo.status_thread_pool(Some(1), None)?.size(),
        1,
        "explicit limits override configuration"
    );
    let mut expected = None;
    for pool in [None, Some(repo.status_thread_pool(Some(1), None)?), Some(pool)] {
        let entries = repo
            .status(gix::progress::Discard, pool)?
            .into_iter(None)?
            .collect::<gix::Result<Vec<_>>>()?;
        assert!(!entries.is_empty(), "inline and pooled scans both find untracked files");
        assert_eq!(
            &entries,
            expected.get_or_insert_with(|| entries.clone()),
            "all pool sizes return the same changes"
        );
    }
    Ok(())
}

mod into_iter {
    use gix::status::{Item, Submodule, tree_index::TrackRenames};
    use gix_diff::Rewrites;
    use gix_testtools::TestResult;
    use gix_testtools::size_ok;

    use crate::status::{repo, submodule_repo};

    #[test]
    fn unavailable_clean_filters_are_reported_per_entry() -> TestResult {
        use gix::{filter::plumbing::driver::apply::CleanFilterError, sec::Trust, status::plumbing::EntryError};
        use std::{io::Read, path::Path};

        let fixture = gix_testtools::scripted_fixture_read_only("status-clean-filter.sh")?;
        let with_filter = std::fs::read_to_string(fixture.join(".git/status-with-filter"))?;
        let without_filter = std::fs::read_to_string(fixture.join(".git/status-without-filter"))?;
        assert!(
            !with_filter.contains("tracked.filtered") && without_filter.contains(" M tracked.filtered"),
            "Git's optional clean filter distinguishes actual content changes from worktree spellings"
        );

        for (trust, clean_override, available) in [
            (Trust::Full, None, true),
            (Trust::Reduced, None, false),
            (Trust::Full, Some("filter.demo.clean="), false),
            (Trust::Full, Some("filter.demo.clean=./missing-filter-3340"), false),
            (Trust::Full, Some("filter.demo.clean=./missing-filter-3340 %f"), false),
        ] {
            let repo = gix::open_opts(
                &fixture,
                gix::open::Options::isolated()
                    .with_trust(trust)
                    .config_overrides(clean_override),
            )?;
            if trust == Trust::Reduced {
                let (mut pipeline, index) = repo.filter_pipeline(None)?;
                let mut cleaned = Vec::new();
                pipeline
                    .convert_to_git(&b"smudged\n"[..], Path::new("tracked.filtered"), &index)?
                    .read_to_end(&mut cleaned)?;
                assert_eq!(
                    cleaned, b"smudged\n",
                    "the ordinary filter pipeline still falls back to its input"
                );
            }
            for rewrites in [None, Some(Rewrites::default())] {
                let mut paths = Vec::new();
                let mut failures = Vec::new();
                let mut iter = repo
                    .status(gix::progress::Discard, None)?
                    .untracked_files(gix::status::UntrackedFiles::Files)
                    .index_worktree_rewrites(rewrites)
                    .into_index_worktree_iter(None)?;
                for item in iter.by_ref() {
                    match item {
                        Ok(item) => paths.push(item.rela_path().to_string()),
                        Err(err) => {
                            let entry = err
                                .error()
                                .downcast_ref::<EntryError>()
                                .expect("recoverable entry error");
                            assert_eq!(
                                err.downcast_any_ref::<CleanFilterError>()
                                    .map(|err| err.name.as_slice()),
                                Some(b"demo".as_slice()),
                                "the cause identifies the selected filter"
                            );
                            failures.push(entry.path.strip_prefix(&fixture)?.to_string_lossy().into_owned());
                        }
                    }
                }
                paths.sort_unstable();
                failures.sort_unstable();
                let (expected_paths, expected_failures): (&[_], &[_]) = match (available, rewrites.is_some()) {
                    (true, _) => (&["candidate.filtered", "sibling"], &[]),
                    (false, false) => (
                        &["candidate.filtered", "sibling"],
                        &["resized.filtered", "tracked.filtered"],
                    ),
                    (false, true) => (
                        &["sibling"],
                        &["candidate.filtered", "resized.filtered", "tracked.filtered"],
                    ),
                };
                assert_eq!(paths, expected_paths, "status reports paths whose status is known");
                assert_eq!(
                    failures, expected_failures,
                    "status reports unavailable filters per path"
                );
                let outcome = iter.into_outcome().expect("filter failures allow the scan to finish");
                assert_eq!(
                    outcome.has_changes(),
                    available,
                    "only a complete scan can refresh the index"
                );
            }
        }
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn filter_failure_during_similarity_scoring_only_skips_the_candidate() -> TestResult {
        use gix::{filter::plumbing::driver::apply::CleanFilterError, status::plumbing::EntryError};

        let fixture = gix_testtools::scripted_fixture_read_only("status-clean-filter-rewrite.sh")?;
        let tmp = gix_testtools::tempfile::tempdir()?;
        let marker = gix::quote::single(gix::path::into_bstr(tmp.path().join("called"))?.as_ref());
        // Initial hashing succeeds; the second invocation, for similarity scoring, fails.
        let clean = format!("[ ! -e {marker} ] || exit 9; : > {marker}; cat");
        let repo = gix::open_opts(
            &fixture,
            gix::open::Options::isolated().config_overrides([format!("filter.retry.clean={clean}")]),
        )?;
        let mut iter = repo
            .status(gix::progress::Discard, None)?
            .untracked_files(gix::status::UntrackedFiles::Files)
            .index_worktree_rewrites(Some(Rewrites::default()))
            .index_worktree_options_mut(|opts| opts.sorting = Some(Default::default()))
            .into_index_worktree_iter(None)?;
        let err = iter
            .next()
            .expect("candidate failure")
            .expect_err("errors precede sorted entries");
        let entry = err
            .error()
            .downcast_ref::<EntryError>()
            .expect("failure belongs to one candidate");
        assert_eq!(entry.path, fixture.join("candidate"));
        assert_eq!(entry.relative_path, Some("candidate".into()));
        assert_eq!(entry.entry_index, None, "the failed destination is untracked");
        let paths = iter
            .by_ref()
            .map(|item| item.map(|item| item.rela_path().to_string()))
            .collect::<gix::Result<Vec<_>>>()?;
        assert_eq!(
            paths,
            ["sibling", "source"],
            "the sibling and unmatched deletion remain visible"
        );
        assert!(iter.into_outcome().is_some(), "the scan finishes");
        assert_eq!(
            err.downcast_any_ref::<CleanFilterError>()
                .map(|err| err.name.as_slice()),
            Some(b"retry".as_slice()),
            "the entry error retains the clean-filter failure"
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn clean_filter_failure_takes_precedence_over_executable_change() -> TestResult {
        use gix::{filter::plumbing::driver::apply::CleanFilterError, status::plumbing::EntryError};

        let fixture = gix_testtools::scripted_fixture_read_only("status-clean-filter-mode.sh")?;
        let baseline = std::fs::read_to_string(fixture.join(".git/status"))?;
        assert_eq!(baseline.trim_end(), " M file", "Git detects the executable-bit change");
        let repo = gix::open_opts(&fixture, gix::open::Options::isolated())?;
        let mut iter = repo
            .status(gix::progress::Discard, None)?
            .untracked_files(gix::status::UntrackedFiles::None)
            .into_index_worktree_iter(None)?;
        let err = iter
            .next()
            .expect("status reports the attempted content comparison")
            .expect_err("cleaning failed");
        let entry = err
            .error()
            .downcast_ref::<EntryError>()
            .expect("entry error for the filtered file");
        assert_eq!(
            entry.path,
            fixture.join("file"),
            "the content error retains the affected path"
        );
        assert!(
            err.downcast_any_ref::<CleanFilterError>().is_some(),
            "the entry error retains the clean-filter failure"
        );
        assert!(
            iter.next().is_none(),
            "status reports only the error, not a separate executable-bit change"
        );
        let err = repo
            .is_dirty()
            .expect_err("without another reported change, dirtiness is undetermined");
        assert!(
            err.downcast_any_ref::<CleanFilterError>().is_some(),
            "the dirtiness check propagates the clean-filter failure"
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn inaccessible_tracked_entries_leave_siblings_observable() -> TestResult {
        let fixture = gix_testtools::scripted_fixture_read_only("status-inaccessible.sh")?;
        if std::fs::File::open(fixture.join("same")).is_ok() {
            return Ok(()); // Privileged users can read mode-000 files.
        }
        let repo = gix::open_opts(&fixture, gix::open::Options::isolated())?;
        let baseline = std::fs::read_to_string(fixture.join(".git/status"))?;
        assert!(
            repo.is_dirty()?,
            "a known change establishes dirtiness despite unreadable siblings"
        );
        for (rewrites, sorting) in [
            (None, None),
            (Some(Rewrites::default()), None),
            (Some(Rewrites::default()), Some(Default::default())),
        ] {
            let mut changes = Vec::new();
            let mut failures = Vec::new();
            let mut iter = repo
                .status(gix::progress::Discard, None)?
                .untracked_files(gix::status::UntrackedFiles::Files)
                .index_worktree_rewrites(rewrites)
                .index_worktree_options_mut(|opts| opts.sorting = sorting)
                .into_index_worktree_iter(None)?;
            for item in iter.by_ref() {
                match item {
                    Ok(item) => changes.push(item.rela_path().to_string()),
                    Err(err) => {
                        assert!(err.is_permission_denied(), "the OS cause is retained: {err:#}");
                        let entry = err
                            .error()
                            .downcast_ref::<gix::status::plumbing::EntryError>()
                            .expect("recoverable top-level entry error");
                        failures.push(entry.path.strip_prefix(&fixture)?.to_owned());
                    }
                }
            }
            assert_eq!(
                changes.iter().any(|path| path == "candidate"),
                rewrites.is_none(),
                "only rename tracking needs to read the untracked candidate"
            );
            assert_eq!(
                failures.iter().any(|path| path == std::path::Path::new("candidate")),
                rewrites.is_some()
            );
            for name in ["attrs/file.txt", "removed", "top", "untracked"] {
                assert!(
                    baseline.lines().any(|l| l.ends_with(name)) && changes.iter().any(|c| c == name),
                    "both Git and gix report {name}: {changes:?}"
                );
            }
            for name in [
                "secret",
                "secret/file",
                "same",
                "attrs/.gitattributes",
                "rules/candidate",
            ] {
                assert!(
                    failures.iter().any(|path| path == std::path::Path::new(name)),
                    "missing diagnostic for {name}: {failures:?}"
                );
                assert!(!changes.iter().any(|c| c == name), "no inferred change for {name}");
            }
            let out = iter.into_outcome().expect("entry failures allow the scan to finish");
            assert!(
                out.index_worktree.tracked_file_modification.entries_to_update > 0,
                "refresh needs a stat update"
            );
            assert!(
                !out.has_changes(),
                "refresh must preserve the index timestamp after a failed comparison"
            );
        }
        let uncertain =
            gix_testtools::scripted_fixture_read_only_with_args("status-inaccessible.sh", ["only-inaccessible"])?;
        let err = gix::open_opts(uncertain, gix::open::Options::isolated())?
            .is_dirty()
            .expect_err("unreadable tracked files prevent a clean verdict");
        assert!(err.is_permission_denied(), "retain the reason dirtiness is unknown");
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn an_unrepresentable_name_and_its_replacement_are_distinct() -> TestResult {
        use gix::status::{UntrackedFiles, plumbing::EntryError};
        use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::Path};

        let name = OsString::from_wide(&[0x61, 0xd800, 0x2e, 0x74, 0x78, 0x74]);
        let native = Path::new("dir").join(name);
        let (fixture, ()) = gix_testtools::scripted_fixture_read_only_with_post("status-native-name.sh", 1, |state| {
            if let gix_testtools::FixtureState::Uninitialized(path) = state {
                std::fs::write(path.join(&native), "original")?;
                gix_testtools::invoke_bash(path, "bash .git/probe.sh");
            }
            Ok(())
        })?;
        let status = std::fs::read(fixture.join(".git/status-z"))?;
        assert!(
            status
                .split(|b| *b == 0)
                .any(|record| record == "?? dir/a�.txt".as_bytes()),
            "Git lists the replacement spelling even before it exists on disk"
        );
        assert_ne!(
            std::fs::read_to_string(fixture.join(".git/add-status"))?.trim(),
            "0",
            "Git cannot stage a file through the missing replacement spelling"
        );
        assert_eq!(
            std::fs::read_to_string(fixture.join(".git/staged-replacement"))?,
            "real replacement\n",
            "Git stages the contents addressed by the replacement spelling when it exists"
        );

        let repo = gix::open_opts(&fixture, gix::open::Options::isolated())?;
        for untracked in [UntrackedFiles::Collapsed, UntrackedFiles::Files] {
            let mut paths = Vec::new();
            let mut failures = Vec::new();
            let mut iter = repo
                .status(gix::progress::Discard, None)?
                .untracked_files(untracked)
                .into_index_worktree_iter(None)?;
            for item in iter.by_ref() {
                match item {
                    Ok(item) => paths.push(item.rela_path().to_string()),
                    Err(err) => {
                        assert!(err.is_validation(), "the encoding cause is preserved");
                        let error = err
                            .error()
                            .downcast_ref::<EntryError>()
                            .expect("recoverable native path");
                        assert_eq!(error.relative_path, None, "the native name has no Git spelling");
                        failures.push(error.path.strip_prefix(&fixture)?.to_owned());
                    }
                }
            }
            paths.sort();
            assert_eq!(
                paths,
                ["dir/a�.txt", "dir/sibling", "tracked"],
                "only the real replacement file gets a Git path and an incomplete directory stays expanded"
            );
            assert_eq!(
                failures.as_slice(),
                std::slice::from_ref(&native),
                "the error retains the exact on-disk spelling"
            );
            assert_eq!(
                iter.into_outcome()
                    .expect("completed")
                    .index_worktree
                    .dirwalk
                    .expect("enabled")
                    .read_dir_errors,
                1,
                "one unrepresentable entry makes the listing incomplete"
            );
        }

        let strict = repo
            .status(gix::progress::Discard, None)?
            .dirwalk_options(|opts| opts.for_deletion(Some(Default::default())))
            .into_index_worktree_iter(None)
            .and_then(|iter| iter.collect::<gix::Result<Vec<_>>>());
        let err = strict.expect_err("deletion requires a complete listing");
        assert!(
            err.is_validation() && !err.error().is::<EntryError>(),
            "deletion reports a terminal encoding failure"
        );
        Ok(())
    }

    #[test]
    fn status_respects_deletion_mode() -> TestResult {
        let repo = crate::named_repo("status-deletion-mode.sh")?;
        for (mode, expected) in [(None, "sample"), (Some(Default::default()), "sample/remove")] {
            let mut paths = repo
                .status(gix::progress::Discard, None)?
                .dirwalk_options(|opts| opts.for_deletion(mode))
                .into_index_worktree_iter(None)?
                .map(|item| item.map(|item| item.rela_path().to_owned()))
                .collect::<gix::Result<Vec<_>>>()?;
            paths.sort();
            assert_eq!(
                paths,
                ["keepme", expected],
                "status forwards {mode:?}, which controls whether to collapse over ignored siblings"
            );
        }
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn status_walks_junctions_for_untracked_entries() -> TestResult {
        use gix::status::{
            index_worktree::Item as WorktreeItem,
            plumbing::index_as_worktree::{Change, EntryStatus},
        };

        let fixture = gix_testtools::scripted_fixture_read_only(
            "../../../gix-status/tests/fixtures/status_junction_ancestors.sh",
        )?;
        let repo = gix::open_opts(fixture.join("worktree"), gix::open::Options::isolated())?;
        let baseline = std::fs::read_to_string(repo.git_dir().join("status-with-untracked.baseline"))?;
        let expected: Vec<_> = baseline.lines().collect();
        assert_eq!(
            expected,
            [" M tracked/modified", "?? tracked/untracked"],
            "Git sees the modified and untracked entries inside the junction"
        );

        let mut actual = Vec::new();
        for item in repo.status(gix::progress::Discard, None)?.into_iter(None)? {
            match item? {
                Item::IndexWorktree(WorktreeItem::Modification {
                    rela_path,
                    status:
                        EntryStatus::Change(Change::Modification {
                            content_change: Some(()),
                            ..
                        }),
                    ..
                }) => actual.push(format!(" M {rela_path}")),
                Item::IndexWorktree(WorktreeItem::DirectoryContents { entry, .. }) => {
                    actual.push(format!("?? {}", entry.rela_path));
                }
                other => panic!("unexpected status item: {other:?}"),
            }
        }
        actual.sort();
        assert_eq!(
            actual, expected,
            "default status lists paths through junctions like Git"
        );

        let mut untracked = Vec::new();
        for item in repo
            .status(gix::progress::Discard, None)?
            .dirwalk_options(|opts| opts.for_deletion(Some(Default::default())))
            .into_index_worktree_iter(None)?
        {
            if let WorktreeItem::DirectoryContents { entry, .. } = item? {
                untracked.push((entry.rela_path, entry.disk_kind));
            }
        }
        assert_eq!(
            untracked,
            [("tracked".into(), Some(gix::dir::entry::Kind::Symlink))],
            "the deletion walk presents the junction itself and never visits its children"
        );
        Ok(())
    }

    #[test]
    fn status_reads_the_index_without_verifying_its_checksum() -> TestResult {
        let (fixture, ()) = gix_testtools::scripted_fixture_read_only_with_post("make_status_repos.sh", 2, |state| {
            if let gix_testtools::FixtureState::Uninitialized(path) = state {
                let index_path = path.join("untracked-only/.git/index");
                let mut bytes = std::fs::read(&index_path)?;
                *bytes.last_mut().expect("the index has a checksum") ^= 1;
                std::fs::write(index_path, bytes)?;
            }
            Ok(())
        })?;
        let repo = gix::open_opts(fixture.join("untracked-only"), gix::open::Options::isolated())?;
        let mut paths = repo
            .status(gix::progress::Discard, None)?
            .into_iter(None)?
            .map(|item| item.map(|item| item.location().to_string()))
            .collect::<gix::Result<Vec<_>>>()?;
        paths.sort();
        assert_eq!(paths, ["new", "subdir/untracked"], "status decodes the index entries");
        #[cfg(feature = "status-monitor")]
        {
            let mut synchronous_paths = repo
                .status(gix::progress::Discard, None)?
                .into_vec(None)?
                .into_iter()
                .map(|item| item.location().to_string())
                .collect::<Vec<_>>();
            synchronous_paths.sort();
            assert_eq!(
                synchronous_paths, paths,
                "both status entry points use the same index read policy"
            );
        }
        assert!(!repo.is_dirty()?, "the checksum does not affect tracked-file status");
        assert!(
            repo.index().is_err(),
            "the status snapshot cannot satisfy a verifying read"
        );
        assert!(
            repo.open_index().is_err(),
            "explicit verification still rejects the checksum"
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn status_does_not_write_to_the_worktree() -> TestResult {
        let (fixture, ()) = gix_testtools::scripted_fixture_read_only_with_post("make_status_repos.sh", 1, |state| {
            if let gix_testtools::FixtureState::Uninitialized(path) = state {
                // An old timestamp exposes even short-lived probes on coarse filesystems.
                std::fs::File::open(path.join("untracked-only"))?
                    .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000))?;
            }
            Ok(())
        })?;
        let root = fixture.join("untracked-only");
        let repo = gix::open_opts(&root, gix::open::Options::isolated().filter_config_section(|_| false))?;
        let before = std::fs::metadata(&root)?.modified()?;
        for item in repo.status(gix::progress::Discard, None)?.into_iter(None)? {
            item?;
        }
        assert_eq!(
            std::fs::metadata(&root)?.modified()?,
            before,
            "reading status must not create temporary entries that invalidate the monitor"
        );
        Ok(())
    }

    #[test]
    fn index_writes_respect_checksum_configuration_trust() -> TestResult {
        for trust in [gix_sec::Trust::Reduced, gix_sec::Trust::Full] {
            let (mut repo, _fixture) = crate::basic_rw_repo()?;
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
            let mut index = repo.open_index()?;
            index.entries_mut()[0].stat = Default::default();
            let mut status = repo
                .status(gix::progress::Discard, None)?
                .index(gix::worktree::IndexPersistedOrInMemory::InMemory(index))
                .into_iter(None)?;
            for item in status.by_ref() {
                item?;
            }
            let mut outcome = status.into_outcome().expect("status completed");
            assert!(outcome.has_changes(), "status refreshes the cleared index stat");
            outcome.write_changes().expect("the refreshed index can be written")?;
            assert_eq!(
                repo.open_index()?.checksum().is_none(),
                trust == gix_sec::Trust::Full,
                "only trusted configuration can omit checksums from refreshed indexes"
            );
        }
        Ok(())
    }

    #[test]
    fn content_check_with_identical_stat_needs_no_index_write() -> TestResult {
        let root = gix_testtools::scripted_fixture_read_only("status-identical-stat.sh")?;
        let repo = gix::open_opts(root, gix::open::Options::isolated())?;
        let index = repo.index()?;
        let entry = index
            .entry_by_path("empty".into())
            .expect("the fixture tracks the filtered file");
        assert_eq!(entry.stat.size, 0, "the worktree file is empty");
        assert!(!entry.id.is_empty_blob(), "the clean filter supplies content");

        let mut status = repo
            .status(gix::progress::Discard, None)?
            .untracked_files(gix::status::UntrackedFiles::None)
            .into_index_worktree_iter(None)?;
        assert!(
            status.next().transpose()?.is_none(),
            "the filtered content matches the index"
        );
        let outcome = status.into_outcome().expect("status completed");
        assert_eq!(
            outcome.index_worktree.tracked_file_modification.worktree_files_read, 1,
            "a zero cached size still requires checking the contents of a nonempty blob"
        );
        assert!(!outcome.has_changes(), "identical stat data needs no index write");
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn git_staged_symlink_sizes_need_no_index_write() -> TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let (fixture, supported) =
            gix_testtools::scripted_fixture_read_only_with_post("status-identical-stat.sh", 1, |fixture| {
                let root = fixture.path().join("native-symlink");
                if let gix_testtools::FixtureState::Uninitialized(_) = fixture {
                    std::fs::create_dir(&root)?;
                    match std::os::windows::fs::symlink_file("target", root.join("link")) {
                        Ok(()) => {}
                        Err(err)
                            if err.kind() == std::io::ErrorKind::PermissionDenied
                                || err.raw_os_error() == Some(1314) =>
                        {
                            return Ok(false);
                        }
                        Err(err) => return Err(err.into()),
                    }
                    gix_testtools::git(&root, "init -q")?;
                    gix_testtools::git(&root, "config core.symlinks true")?;
                    gix_testtools::git(&root, "add link")?;
                }
                Ok(root.join("link").is_symlink())
            })?;
        if !supported {
            return Ok(());
        }
        for fscache in [false, true] {
            let repo = gix::open_opts(
                fixture.join("native-symlink"),
                gix::open::Options::isolated().config_overrides([format!("core.fscache={fscache}")]),
            )?;
            let index = repo.index()?;
            let entry = index.entry_by_path("link".into()).expect("Git tracked the symlink");
            assert_eq!(entry.stat.size, 6, "Git stores the target length");
            let mut status = repo
                .status(gix::progress::Discard, None)?
                .untracked_files(gix::status::UntrackedFiles::None)
                .into_index_worktree_iter(None)?;
            assert!(status.next().transpose()?.is_none(), "the tracked link is clean");
            let outcome = status.into_outcome().expect("status completed");
            assert!(!outcome.has_changes(), "the saved target length is already current");
        }
        Ok(())
    }

    #[test]
    fn conflict_paths_are_reported_once_like_git() -> TestResult {
        use gix::status::{
            UntrackedFiles, index_worktree::Item as WorktreeItem, plumbing::index_as_worktree::EntryStatus,
        };

        let root = gix_testtools::scripted_fixture_read_only("conflicts.sh")?;
        let baseline = std::fs::read_to_string(root.join(".git/baseline-status"))?;
        assert_eq!(
            baseline.lines().count(),
            29,
            "Git reports twenty-seven conflicts and two untracked files"
        );
        for ignore_case in [false, true] {
            let repo = gix::open_opts(
                &root,
                gix::open::Options::isolated().config_overrides([format!("core.ignoreCase={ignore_case}")]),
            )?;
            for untracked in [UntrackedFiles::Files, UntrackedFiles::Collapsed] {
                let items = repo
                    .status(gix::progress::Discard, None)?
                    .untracked_files(untracked)
                    .into_iter(None)?
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                let mut actual = Vec::new();
                for item in items {
                    let code = match &item {
                        Item::IndexWorktree(WorktreeItem::Modification {
                            status: EntryStatus::Conflict { summary, .. },
                            ..
                        }) => summary.as_str(),
                        Item::IndexWorktree(WorktreeItem::DirectoryContents { entry, .. }) => {
                            assert_eq!(
                                entry.status,
                                gix::dir::entry::Status::Untracked,
                                "only untracked controls remain"
                            );
                            "??"
                        }
                        other => panic!("unexpected status item: {other:?}"),
                    };
                    actual.push(format!("{code} {}", item.location()));
                }
                actual.sort();
                let mut expected: Vec<_> = baseline.lines().map(str::to_owned).collect();
                expected.sort();
                assert_eq!(
                    actual, expected,
                    "each conflict appears once, with Git's status (ignore_case={ignore_case})"
                );
            }
        }
        Ok(())
    }

    #[test]
    #[cfg(unix)]
    fn writing_stat_updates_honors_shared_repository_permissions() -> TestResult {
        use std::{fs, os::unix::fs::PermissionsExt};

        let fixture = gix_testtools::scripted_fixture_writable_with_args(
            "make_shared_repository.sh",
            ["0640", "common"],
            gix_testtools::Creation::CopyFromReadOnly,
        )?;
        let mut repo = gix::open_opts(fixture.path(), crate::restricted().strict_config(true))?;
        let mut config = repo.config_snapshot_mut();
        config.set_raw_value("core.sharedRepository", "0664")?;
        config.set_raw_value("core.deltaBaseCacheLimit", "invalid")?;
        let err = config.commit().expect_err("the object cache limit is invalid");
        assert!(
            err.to_string().contains("core.deltaBaseCacheLimit"),
            "the object cache limit causes the update to fail: {err}"
        );
        let mut index = repo.open_index()?;
        index.entries_mut()[0].stat = Default::default();
        index.write(Default::default(), gix::fs::SharedPermissions::Explicit(0o640), None)?;
        let mut status = repo.status(gix::progress::Discard, None)?.into_iter(None)?;
        for item in status.by_ref() {
            item?;
        }
        status
            .into_outcome()
            .expect("status iteration is complete")
            .write_changes()
            .expect("the stale stat data needs to be refreshed")?;
        assert_eq!(
            fs::metadata(repo.index_path())?.permissions().mode() & 0o777,
            0o640,
            "refreshing index stat data uses the sharing policy from before the failed update"
        );
        Ok(())
    }

    #[test]
    fn item_size() {
        let actual = std::mem::size_of::<Item>();
        let sha1 = 240;
        let sha256_extra = 56;
        let expected = sha1 + sha256_extra;
        assert!(
            size_ok(actual, expected),
            "The size is the same as the one for the index-worktree-item: {actual} <~ {expected}"
        );
    }

    #[test]
    fn submodule_tree_index_modification() -> TestResult {
        let repo = submodule_repo("git-mv-and-untracked-and-submodule-head-changed-and-modified")?;
        let mut status = repo
            .status(gix::progress::Discard, None)?
            .index_worktree_options_mut(|opts| {
                opts.sorting =
                    Some(gix::status::plumbing::index_as_worktree_with_renames::Sorting::ByPathCaseSensitive);
            })
            .tree_index_track_renames(TrackRenames::Given(Rewrites {
                track_empty: true,
                ..Default::default()
            }))
            .into_iter(None)?;
        let mut items: Vec<_> = status.by_ref().filter_map(std::result::Result::ok).collect();
        items.sort_by(|a, b| a.location().cmp(b.location()));
        assert_eq!(items.len(), 3, "1 untracked, 1 move, 1 submodule modification");
        let snapshot = gix_testtools::normalize_debug_snapshot(&&items[1..]).0;
        insta::assert_snapshot!(snapshot, @r#"
        [
            TreeIndex(
                Rewrite {
                    source_location: "this",
                    source_index: 2,
                    source_entry_mode: Mode(
                        FILE,
                    ),
                    source_id: Oid(1),
                    location: "that",
                    index: 2,
                    entry_mode: Mode(
                        FILE,
                    ),
                    id: Oid(1),
                    similarity: None,
                    copy: false,
                },
            ),
            IndexWorktree(
                DirectoryContents {
                    entry: Entry {
                        rela_path: "untracked",
                        status: Untracked,
                        property: None,
                        disk_kind: Some(
                            File,
                        ),
                        index_kind: None,
                        pathspec_match: Some(
                            Always,
                        ),
                    },
                    collapsed_directory_status: None,
                },
            ),
        ]
        "#);
        Ok(())
    }

    #[test]
    fn submodule_fully_ignored_by_override() -> TestResult {
        let repo = submodule_repo("git-mv-and-untracked-and-submodule-head-changed-and-modified")?;
        let mut status = repo
            .status(gix::progress::Discard, None)?
            .index_worktree_options_mut(|opts| {
                opts.sorting =
                    Some(gix::status::plumbing::index_as_worktree_with_renames::Sorting::ByPathCaseSensitive);
            })
            .tree_index_track_renames(TrackRenames::Given(Rewrites {
                track_empty: true,
                ..Default::default()
            }))
            .index_worktree_submodules(Some(Submodule::Given {
                ignore: gix::submodule::config::Ignore::All,
                check_dirty: false,
            }))
            .into_iter(None)?;
        let mut items: Vec<_> = status.by_ref().filter_map(std::result::Result::ok).collect();
        items.sort_by(|a, b| a.location().cmp(b.location()));
        assert_eq!(
            items.len(),
            2,
            "1 untracked, 1 move, 0 submodule modification (ignored)"
        );
        let snapshot = gix_testtools::normalize_debug_snapshot(&items).0;
        insta::assert_snapshot!(snapshot, @r#"
        [
            TreeIndex(
                Rewrite {
                    source_location: "this",
                    source_index: 2,
                    source_entry_mode: Mode(
                        FILE,
                    ),
                    source_id: Oid(1),
                    location: "that",
                    index: 2,
                    entry_mode: Mode(
                        FILE,
                    ),
                    id: Oid(1),
                    similarity: None,
                    copy: false,
                },
            ),
            IndexWorktree(
                DirectoryContents {
                    entry: Entry {
                        rela_path: "untracked",
                        status: Untracked,
                        property: None,
                        disk_kind: Some(
                            File,
                        ),
                        index_kind: None,
                        pathspec_match: Some(
                            Always,
                        ),
                    },
                    collapsed_directory_status: None,
                },
            ),
        ]
        "#);
        Ok(())
    }
    #[test]
    fn submodule_fully_ignored_by_configuration() -> TestResult {
        let repo = submodule_repo("git-mv-and-untracked-and-submodule-head-changed-and-modified-ignore-all")?;
        let mut status = repo
            .status(gix::progress::Discard, None)?
            .index_worktree_options_mut(|opts| {
                opts.sorting =
                    Some(gix::status::plumbing::index_as_worktree_with_renames::Sorting::ByPathCaseSensitive);
            })
            .tree_index_track_renames(TrackRenames::Given(Rewrites {
                track_empty: true,
                ..Default::default()
            }))
            .into_iter(None)?;
        let mut items: Vec<_> = status.by_ref().filter_map(std::result::Result::ok).collect();
        items.sort_by(|a, b| a.location().cmp(b.location()));
        assert_eq!(items.len(), 1, "1 untracked, 0 submodule modification (ignored)");
        insta::assert_debug_snapshot!(&items, @r#"
        [
            IndexWorktree(
                DirectoryContents {
                    entry: Entry {
                        rela_path: "untracked",
                        status: Untracked,
                        property: None,
                        disk_kind: Some(
                            File,
                        ),
                        index_kind: None,
                        pathspec_match: Some(
                            Always,
                        ),
                    },
                    collapsed_directory_status: None,
                },
            ),
        ]
        "#);
        Ok(())
    }

    #[test]
    fn tree_index_modification_worktree_modification_racy_git() -> TestResult {
        let repo = repo("racy-git")?;
        let mut status = repo.status(gix::progress::Discard, None)?.into_iter(None)?;
        let mut items: Vec<_> = status.by_ref().filter_map(std::result::Result::ok).collect();
        items.sort_by(|a, b| a.location().cmp(b.location()));
        assert_eq!(items.len(), 2, "1 modified in index, the same in worktree");
        Ok(())
    }

    #[test]
    fn core_use_nanosec() -> TestResult {
        use gix::index::{entry::Stat, fs::Metadata};
        use std::time::{Duration, SystemTime};

        let repo = repo("git-mv")?;
        let workdir = repo.workdir().expect("the fixture has a worktree");
        let mut index = repo.open_index()?;
        let stat = Stat::from_fs(&Metadata::from_path_no_follow(&workdir.join("renamed"))?)?;
        let scan = |config: &[&str], index: &gix::index::File| -> gix::Result<_> {
            let repo = gix::open_opts(
                workdir,
                gix::open::Options::isolated().config_overrides(config.iter().copied()),
            )?;
            let mut status = repo
                .status(gix::progress::Discard, None)?
                .index(gix::worktree::IndexPersistedOrInMemory::InMemory(index.clone()))
                .untracked_files(gix::status::UntrackedFiles::None)
                .into_index_worktree_iter(None)?;
            assert!(
                status.next().transpose()?.is_none(),
                "the file contents match the index"
            );
            Ok(status
                .into_outcome()
                .expect("scan completed")
                .index_worktree
                .tracked_file_modification)
        };

        let mut changed_mtime = stat;
        changed_mtime.mtime.nsecs ^= 1;
        let mut changed_ctime = stat;
        changed_ctime.ctime.nsecs ^= 1;
        index.set_timestamp((SystemTime::from(stat.mtime) + Duration::from_secs(1)).into());
        for (config, reads) in [
            (&[][..], [0, 0]),
            (&["core.useNanosec=true"], [1, 1]),
            (&["core.useNanosec=true", "core.checkStat=minimal"], [0, 0]),
            (&["core.useNanosec=true", "core.trustCTime=false"], [1, 0]),
            (&["core.useNanosec=false"], [0, 0]),
        ] {
            for (cached, expected_reads) in [changed_mtime, changed_ctime].into_iter().zip(reads) {
                index.entries_mut()[0].stat = cached;
                assert_eq!(
                    scan(config, &index)?.worktree_files_read,
                    expected_reads,
                    "{config:?} determines whether a subsecond stat difference needs a content check"
                );
            }
        }

        index.entries_mut()[0].stat = stat;
        let mtime = SystemTime::from(stat.mtime);
        // A 100-nanosecond offset is representable on Windows too.
        for (timestamp, racy) in [(mtime, 1), (mtime + Duration::from_nanos(100), 0)] {
            index.set_timestamp(timestamp.into());
            assert_eq!(
                scan(&["core.useNanosec=true"], &index)?.racy_clean,
                racy,
                "the file mtime is racy at or after the index timestamp"
            );
        }
        Ok(())
    }

    #[test]
    fn untracked_unborn() -> TestResult {
        let repo = repo("untracked-unborn")?;
        let mut status = repo.status(gix::progress::Discard, None)?.into_iter(None)?;
        let mut items: Vec<_> = status.by_ref().filter_map(std::result::Result::ok).collect();
        items.sort_by(|a, b| a.location().cmp(b.location()));
        insta::assert_debug_snapshot!(items, @r#"
        [
            IndexWorktree(
                DirectoryContents {
                    entry: Entry {
                        rela_path: "untracked",
                        status: Untracked,
                        property: None,
                        disk_kind: Some(
                            File,
                        ),
                        index_kind: None,
                        pathspec_match: Some(
                            Always,
                        ),
                    },
                    collapsed_directory_status: None,
                },
            ),
        ]
        "#);
        Ok(())
    }

    #[test]
    fn added_unborn() -> TestResult {
        let repo = repo("added-unborn")?;
        let mut status = repo.status(gix::progress::Discard, None)?.into_iter(None)?;
        let mut items: Vec<_> = status.by_ref().filter_map(std::result::Result::ok).collect();
        items.sort_by(|a, b| a.location().cmp(b.location()));
        let snapshot = gix_testtools::normalize_debug_snapshot(&items).0;
        insta::assert_snapshot!(snapshot, @r#"
        [
            TreeIndex(
                Addition {
                    location: "added",
                    index: 0,
                    entry_mode: Mode(
                        FILE,
                    ),
                    id: Oid(1),
                },
            ),
            TreeIndex(
                Addition {
                    location: "dir/nested",
                    index: 1,
                    entry_mode: Mode(
                        FILE,
                    ),
                    id: Oid(1),
                },
            ),
        ]
        "#);
        Ok(())
    }

    #[test]
    fn untracked_added() -> TestResult {
        let repo = repo("untracked-added")?;
        let mut status = repo.status(gix::progress::Discard, None)?.into_iter(None)?;
        let mut items: Vec<_> = status.by_ref().filter_map(std::result::Result::ok).collect();
        items.sort_by(|a, b| a.location().cmp(b.location()));
        let snapshot = gix_testtools::normalize_debug_snapshot(&items).0;
        insta::assert_snapshot!(snapshot, @r#"
        [
            TreeIndex(
                Addition {
                    location: "added",
                    index: 0,
                    entry_mode: Mode(
                        FILE,
                    ),
                    id: Oid(1),
                },
            ),
        ]
        "#);
        Ok(())
    }

    #[test]
    #[cfg(unix)]
    fn submodule_assume_unchanged_replaced_with_symlink_is_ignored() -> TestResult {
        let repo = repo("submodule-assume-unchanged-symlink")?;
        let mut status = repo.status(gix::progress::Discard, None)?.into_iter(None)?;
        let items: Vec<_> = status.by_ref().filter_map(std::result::Result::ok).collect();
        assert!(
            items.is_empty(),
            "assume-unchanged submodule should not show up in status"
        );
        Ok(())
    }

    #[test]
    fn uninitialized_submodule_with_files_is_clean() -> TestResult {
        let root = gix_testtools::scripted_fixture_read_only("make_uninitialized_submodule.sh")?.join("uninitialized");
        assert_eq!(
            gix_testtools::git(&root, "--no-optional-locks status --porcelain=v1 --untracked-files=all")?,
            "",
            "Git ignores files in an uninitialized submodule"
        );

        let repo = gix::open_opts(root, gix::open::Options::isolated())?;
        for untracked in [
            gix::status::UntrackedFiles::Collapsed,
            gix::status::UntrackedFiles::Files,
        ] {
            let items = repo
                .status(gix::progress::Discard, None)?
                .untracked_files(untracked)
                .into_iter(None)?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            assert!(
                items.is_empty(),
                "an uninitialized submodule must stay clean: {items:?}"
            );
        }
        Ok(())
    }

    #[test]
    #[cfg(any(unix, windows))]
    fn unconfigured_submodule_status_rejects_symlinks() -> TestResult {
        use gix::status::plumbing::index_as_worktree::traits::SubmoduleStatus;

        let root = gix_testtools::scripted_fixture_read_only("make_unlisted_gitlink_symlinks.sh")?;
        if !gix_testtools::fixture_has_symlinks(&root)? {
            return Ok(());
        }
        let repo = gix::open_opts(root, gix::open::Options::isolated())?;
        let index = repo.index()?;
        let entry = &index.entries()[0];
        let mut status = gix::status::index_worktree::BuiltinSubmoduleStatus::new(
            repo.into_sync(),
            Submodule::Given {
                ignore: gix::submodule::config::Ignore::None,
                check_dirty: false,
            },
        )?;
        assert!(
            status.status(entry, "d".into(), None)?.is_some(),
            "the unconfigured gitlink's changed commit is reported"
        );
        for path in ["module-link", "alias/d", "alias/../d"] {
            let err = status
                .status(entry, path.into(), None)
                .expect_err("the provider must validate paths independently of worktree traversal");
            assert!(err.is_validation(), "the symlink in {path} is rejected: {err:?}");
        }
        Ok(())
    }

    #[test]
    #[cfg(windows)]
    fn gitlinks_below_a_junction_match_git() -> TestResult {
        use gix::status::{
            UntrackedFiles,
            index_worktree::Item as WorktreeItem,
            plumbing::index_as_worktree::{Change, EntryStatus},
        };

        let fixture = gix_testtools::scripted_fixture_read_only("make_gitlinks_below_junction.sh")?;
        let repo = gix::open_opts(fixture.join("parent"), gix::open::Options::isolated())?;
        let git_status = std::fs::read_to_string(repo.git_dir().join("status.git"))?;
        let expected: Vec<_> = git_status.lines().collect();
        assert_eq!(
            expected,
            [" M modules/configured", " M modules/unconfigured"],
            "Git reports both dirty gitlinks through the junction"
        );

        let mut actual = Vec::new();
        for item in repo
            .status(gix::progress::Discard, None)?
            .untracked_files(UntrackedFiles::None)
            .into_iter(None)?
        {
            match item? {
                Item::IndexWorktree(WorktreeItem::Modification {
                    entry,
                    rela_path,
                    status: EntryStatus::Change(Change::SubmoduleModification(status)),
                    ..
                }) => {
                    assert_eq!(status.index_id, Some(entry.id), "compare the indexed gitlink commit");
                    assert_eq!(status.is_dirty(), Some(true), "report the dirty submodule");
                    actual.push(format!(" M {rela_path}"));
                }
                other => panic!("expected a submodule modification, got {other:?}"),
            }
        }
        actual.sort();
        assert_eq!(actual, expected, "status agrees with Git for both gitlinks");

        let submodule = repo
            .submodules()?
            .expect("the fixture has configured submodules")
            .next()
            .expect("the configured submodule is listed");
        assert_eq!(
            submodule.git_dir_try_old_form()?,
            repo.workdir()
                .expect("the superproject has a checkout")
                .join("modules/configured/.git"),
            "repository lookup follows the junction and preserves the checkout path"
        );
        let state = submodule.state()?;
        assert!(
            state.repository_exists && state.worktree_checkout && state.is_old_form,
            "state recognizes the old-form checkout through the junction"
        );
        let subrepo = submodule.open()?.expect("the checkout opens through the junction");
        assert_eq!(
            subrepo.head_id()?,
            submodule.index_id()?.expect("the submodule has a recorded gitlink"),
            "the opened repository provides the checked-out commit"
        );
        assert_eq!(
            submodule
                .status(gix::submodule::config::Ignore::None, false)?
                .is_dirty(),
            Some(true),
            "direct submodule status sees the dirty checkout through the junction"
        );
        Ok(())
    }

    #[test]
    fn submodule_status_preserves_worktree_overrides() -> TestResult {
        use gix::status::plumbing::index_as_worktree::traits::SubmoduleStatus;

        let root = gix_testtools::scripted_fixture_read_only("make_unlisted_gitlinks.sh")?;
        for modules in ["absent", "listed"] {
            let mut repo = gix::open_opts(root.join(format!("{modules}-commit")), gix::open::Options::isolated())?;
            let index = repo.index()?;
            let entry = index.entry_by_path("d".into()).expect("the fixture has a gitlink");
            for (work_dir, expected_dirty) in [
                (Some(root.join(format!("{modules}-commit"))), true),
                (Some(root.join(format!("{modules}-clean"))), false),
                (None, false),
            ] {
                repo.set_workdir(work_dir.clone())?;
                let mut status = gix::status::index_worktree::BuiltinSubmoduleStatus::new(
                    repo.clone().into_sync(),
                    Submodule::Given {
                        ignore: gix::submodule::config::Ignore::None,
                        check_dirty: false,
                    },
                )?;
                assert_eq!(
                    status.status(entry, "d".into(), None)?.is_some(),
                    expected_dirty,
                    "the provider uses the effective parent worktree, including None: {modules}, {work_dir:?}"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn submodule_discovery_skips_missing_paths_but_propagates_invalid_ones() -> TestResult {
        for case in ["missing", "implicit", "empty", "absolute", "escaping"] {
            let repo = submodule_repo(&format!("path-{case}"))?;
            let status = gix::status::index_worktree::BuiltinSubmoduleStatus::new(
                repo.into_sync(),
                Submodule::AsConfigured { check_dirty: false },
            );
            if case == "missing" {
                status?;
            } else {
                let err = status.err().expect("invalid paths must fail discovery");
                assert!(err.is_validation(), "{case}: status preserves path-validation errors");
            }
        }
        Ok(())
    }

    #[test]
    fn submodule_status_preserves_parent_namespace_without_inheriting_it_in_children() -> TestResult {
        use gix::status::plumbing::index_as_worktree::traits::SubmoduleStatus;

        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let environment = gix_testtools::isolate_git_environment()?;
        let fixture = gix_testtools::scripted_fixture_read_only("make_namespaced_submodule_status.sh")?;
        let root = fixture.join("superproject");
        let child_commit_id = gix::open_opts(root.join("d"), gix::open::Options::isolated())?
            .head_id()?
            .detach();
        let ordinary = gix::open_opts(&root, gix::open::Options::isolated())?;
        let mut runtime = ordinary.clone();
        runtime.set_namespace("status")?;
        let _environment = environment.set("GIT_NAMESPACE", "status");
        let mut permissions = gix::open::Permissions::isolated();
        permissions.env.git_prefix = gix_sec::Permission::Allow;
        let environment = gix::open_opts(&root, gix::open::Options::isolated().permissions(permissions))?;

        for (repo, ignored, source) in [
            (ordinary, false, "ordinary"),
            (environment, true, "environment"),
            (runtime, true, "runtime"),
        ] {
            assert_eq!(
                repo.namespace().is_some(),
                ignored,
                "{source}: the parent namespace is selected"
            );
            assert!(
                repo.open_modules_file()?.is_none(),
                "the fixture has no worktree .gitmodules"
            );
            let index = repo.index()?;
            assert!(
                index.entry_by_path(".gitmodules".into()).is_none(),
                "the fixture forces .gitmodules fallback to the effective HEAD"
            );
            let entry = index.entry_by_path("d".into()).expect("the fixture has a gitlink");
            let mut provider = gix::status::index_worktree::BuiltinSubmoduleStatus::new(
                repo.clone().into_sync(),
                Submodule::AsConfigured { check_dirty: false },
            )?;
            let mut cloned = provider.clone();
            for provider in [&mut provider, &mut cloned] {
                assert_eq!(
                    provider.status(entry, "d".into(), None)?.is_none(),
                    ignored,
                    "{source}: providers and their clones use the parent namespace's ignore configuration"
                );
            }
            let mut provider = gix::status::index_worktree::BuiltinSubmoduleStatus::new(
                repo.into_sync(),
                Submodule::Given {
                    ignore: gix::submodule::config::Ignore::None,
                    check_dirty: false,
                },
            )?;
            let status = provider
                .status(entry, "d".into(), None)?
                .expect("the child commit differs from its indexed gitlink");
            assert_eq!(
                status.checked_out_head_id,
                Some(child_commit_id),
                "{source}: the child's HEAD is read from its own namespace"
            );
        }
        Ok(())
    }

    #[test]
    fn submodule_status_uses_the_git_directory_selected_by_the_gitfile() -> TestResult {
        use gix::status::plumbing::index_as_worktree::traits::SubmoduleStatus;

        let root = gix_testtools::scripted_fixture_read_only("make_unlisted_gitlinks.sh")?;
        let repo = gix::open_opts(root.join("nested-admin"), gix::open::Options::isolated())?;
        let index = repo.index()?;
        let entry = index.entry_by_path("d".into()).expect("the fixture has a gitlink");
        let mut status = gix::status::index_worktree::BuiltinSubmoduleStatus::new(
            repo.into_sync(),
            Submodule::AsConfigured { check_dirty: false },
        )?;
        assert!(
            status.status(entry, "d".into(), None)?.is_some(),
            "the nested repository's ignore=all must not hide the changed gitlink"
        );
        Ok(())
    }

    #[test]
    fn submodule_status_preserves_missing_configured_worktree() -> TestResult {
        use gix::status::plumbing::index_as_worktree::traits::SubmoduleStatus;

        let root = gix_testtools::scripted_fixture_read_only("make_unlisted_gitlinks.sh")?;
        let repo = gix::open_opts(
            root.join("missing-worktree"),
            gix::open::Options::isolated()
                .filter_config_section(|_| true)
                .config_overrides(["diff.ignoreSubmodules=all"]),
        )?;
        assert!(
            !repo.workdir().expect("core.worktree is configured").exists(),
            "an eligible configuration section can select a missing checkout"
        );
        let index = repo.index()?;
        let entry = index.entry_by_path("d".into()).expect("the fixture has a gitlink");
        let mut status = gix::status::index_worktree::BuiltinSubmoduleStatus::new(
            repo.into_sync(),
            Submodule::AsConfigured { check_dirty: false },
        )?;
        assert!(
            status.status(entry, "d".into(), None)?.is_none(),
            "configured ignore=all does not require the missing worktree to become accessible"
        );
        Ok(())
    }

    #[test]
    fn gitfile_dot_dot_target_configured_worktree_matches_git() -> TestResult {
        gitlinks_match_git(&["gitfile-worktree-config"])
    }

    #[test]
    fn gitfile_dot_dot_target_empty_worktree_config_is_reported() -> TestResult {
        use gix::status::plumbing::index_as_worktree::traits::SubmoduleStatus;

        let root = gix_testtools::scripted_fixture_read_only("make_unlisted_gitlinks.sh")?;
        for modules in ["absent", "unrelated", "listed"] {
            let worktree = root.join(format!("{modules}-gitfile-empty-worktree-config"));
            assert!(
                worktree.join("d/.git").is_file(),
                "{modules}: the checkout gitfile is present"
            );
            let repo = gix::open_opts(worktree, gix::open::Options::isolated())?;
            let index = repo.index()?;
            let entry = index.entry_by_path("d".into()).expect("the fixture has a gitlink");
            let mut status = gix::status::index_worktree::BuiltinSubmoduleStatus::new(
                repo.into_sync(),
                Submodule::Given {
                    ignore: gix::submodule::config::Ignore::None,
                    check_dirty: false,
                },
            )?;
            let err = status
                .status(entry, "d".into(), None)
                .expect_err("empty core.worktree must propagate for configured and unconfigured gitlinks");
            assert!(
                err.is_validation(),
                "{modules}: empty core.worktree is invalid configuration: {err:?}"
            );
        }
        Ok(())
    }

    fn gitlinks_match_git(states: &[&str]) -> TestResult {
        use gix::status::plumbing::index_as_worktree::{Change, EntryStatus};
        use gix::submodule::config::Ignore;
        use std::fmt::Write;

        let root = gix_testtools::scripted_fixture_read_only("make_unlisted_gitlinks.sh")?;
        for modules in ["absent", "unrelated", "listed"] {
            for state in states {
                let repo = gix::open_opts(root.join(format!("{modules}-{state}")), gix::open::Options::isolated())?;
                for (name, ignore) in [
                    ("none", Ignore::None),
                    ("untracked", Ignore::Untracked),
                    ("dirty", Ignore::Dirty),
                    ("all", Ignore::All),
                ] {
                    let items = repo
                        .status(gix::progress::Discard, None)?
                        .index_worktree_submodules(Submodule::Given {
                            ignore,
                            check_dirty: false,
                        })
                        .into_iter(None)?
                        .collect::<gix::Result<Vec<_>>>()?;
                    let mut actual = String::new();
                    for item in &items {
                        match item {
                            Item::IndexWorktree(gix::status::index_worktree::Item::Modification {
                                entry,
                                rela_path,
                                status: EntryStatus::Change(Change::SubmoduleModification(status)),
                                ..
                            }) => {
                                assert_eq!(status.index_id, Some(entry.id), "compare the indexed gitlink commit");
                                assert_eq!(status.is_dirty(), Some(true), "only dirty gitlinks are emitted");
                                writeln!(actual, " M {rela_path}")?;
                            }
                            other => panic!("unexpected status for {modules}-{state}: {other:?}"),
                        }
                    }
                    let expected = std::fs::read_to_string(repo.git_dir().join(format!("status-{name}.git")))?;
                    assert_eq!(actual, expected, "{modules}-{state} with ignore={name} agrees with Git");
                    #[cfg(feature = "status-monitor")]
                    assert_eq!(
                        repo.status(gix::progress::Discard, None)?
                            .index_worktree_submodules(Submodule::Given {
                                ignore,
                                check_dirty: false,
                            })
                            .into_vec(None)?,
                        items,
                        "synchronous status preserves Git parity for {modules}-{state} with ignore={name}"
                    );
                }
                let expected = std::fs::read_to_string(repo.git_dir().join("status-none.git"))?;
                assert_eq!(
                    repo.is_dirty()?,
                    !expected.is_empty(),
                    "is_dirty includes unlisted gitlinks"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn gitlinks_without_matching_modules_configuration_match_git() -> TestResult {
        gitlinks_match_git(&[
            "clean",
            "commit",
            "modified",
            "staged",
            "untracked",
            "gitfile",
            "gitfile-worktree-inference",
            "uninitialized",
        ])?;
        let root = gix_testtools::scripted_fixture_read_only("make_unlisted_gitlinks.sh")?;
        let repo = gix::open_opts(root.join("global-ignore"), gix::open::Options::isolated())?;
        assert!(
            std::fs::read(repo.git_dir().join("status-configured.git"))?.is_empty(),
            "Git honors the global ignore setting for unlisted gitlinks"
        );
        assert!(
            !repo.is_dirty()?,
            "the global ignore setting applies to unlisted gitlinks"
        );
        let reduced = || gix::open::Options::isolated().with_trust(gix::sec::Trust::Reduced);
        assert!(
            gix::open_opts(root.join("global-ignore"), reduced())?.is_dirty()?,
            "a reduced-trust ignore setting cannot hide a dirty gitlink"
        );
        assert!(
            !gix::open_opts(
                root.join("global-ignore"),
                reduced().config_overrides(["diff.ignoreSubmodules=all"]),
            )?
            .is_dirty()?,
            "an API ignore setting still applies to a reduced-trust repository"
        );
        for modules in ["absent", "listed"] {
            let repo = gix::open_opts(
                root.join(format!("{modules}-commit")),
                gix::open::Options::isolated().config_overrides(["diff.ignoreSubmodules=all"]),
            )?;
            assert!(
                std::fs::read(repo.git_dir().join("status-all.git"))?.is_empty(),
                "Git ignores submodule changes with the same setting"
            );
            assert!(
                !repo.is_dirty()?,
                "API open options must survive serial submodule status checks"
            );
            assert!(
                repo.status(gix::progress::Discard, None)?
                    .into_iter(None)?
                    .collect::<gix::Result<Vec<_>>>()?
                    .is_empty(),
                "the full status iterator must honor the caller's ignore override"
            );
        }
        Ok(())
    }

    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "Needs Git's macOS Unicode precomposition")]
    fn emoji_with_decomposed_unicode_matches_git() -> TestResult {
        let root = gix_testtools::scripted_fixture_read_only_needs_archive("make_emoji_with_decomposed_unicode.sh")?;
        assert_eq!(
            gix_testtools::git(&root, "--no-optional-locks status --porcelain=v1 --untracked-files=all")?,
            "",
            "the filenames from the report are tracked and clean in Git"
        );

        let repo = gix::open_opts(root, gix::open::Options::isolated())?;
        let items = repo
            .status(gix::progress::Discard, None)?
            .into_iter(None)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        assert!(
            items.is_empty(),
            "Unicode precomposition must agree with Git: {items:?}"
        );
        Ok(())
    }

    mod progress_hook {
        pub(super) enum Hook {
            Init,
            Drop,
        }

        pub(super) struct Progress(pub(super) Box<dyn FnMut(Hook) + Send + Sync>);

        impl gix::progress::Count for Progress {
            fn set(&self, _: usize) {}
            fn step(&self) -> usize {
                0
            }
            fn inc_by(&self, _: usize) {}
            fn counter(&self) -> gix::progress::StepShared {
                gix::progress::Discard.counter()
            }
        }

        impl gix::progress::Progress for Progress {
            fn init(&mut self, _: Option<usize>, _: Option<gix::progress::Unit>) {
                (self.0)(Hook::Init);
            }
            fn set_name(&mut self, _: String) {}
            fn name(&self) -> Option<String> {
                None
            }
            fn id(&self) -> gix::progress::Id {
                gix::progress::UNKNOWN
            }
            fn message(&self, _: gix::progress::MessageLevel, _: String) {}
        }

        impl Drop for Progress {
            fn drop(&mut self) {
                (self.0)(Hook::Drop);
            }
        }
    }

    #[test]
    #[cfg(not(feature = "parallel"))]
    fn serial_status_cancels_before_filtering_queued_rewrites() -> TestResult {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };

        // Other packages in a workspace test can still enable parallel plumbing through feature unification.
        if gix::parallel::num_threads(Some(2)) != 1 {
            return Ok(());
        }
        let fixture = gix_testtools::scripted_fixture_read_only("status-cancel-queued-rewrite.sh")?;
        let repo = gix::open_opts(fixture, gix::open::Options::isolated())?;
        let interrupt = Arc::new(AtomicBool::new(false));
        let scan = |repo: &gix::Repository, progress, for_deletion| {
            repo.status(progress, Some(repo.status_thread_pool(None, None)?))?
                .untracked_files(gix::status::UntrackedFiles::Files)
                .dirwalk_options(|opts| opts.for_deletion(for_deletion))
                .index_worktree_rewrites(Some(gix_diff::Rewrites::default()))
                .should_interrupt({
                    let interrupt = Arc::clone(&interrupt);
                    move || interrupt.load(Ordering::SeqCst)
                })
                .into_iter(None)
        };
        let filter_failed = |err: &gix::Error| {
            err.iter_errors()
                .any(|cause| cause.to_string().contains("Driver process failed"))
        };
        let err = scan(&repo, progress_hook::Progress(Box::new(|_| {})), None)?
            .find_map(std::result::Result::err)
            .expect("the queued candidate's required filter yields an entry error in an uninterrupted scan");
        assert!(
            filter_failed(&err),
            "the fixture exercises the required filter: {err:?}"
        );

        let cancel_during_tracked_scan = || {
            let interrupt = Arc::clone(&interrupt);
            progress_hook::Progress(Box::new(move |hook| {
                if matches!(hook, progress_hook::Hook::Init) {
                    interrupt.store(true, Ordering::SeqCst);
                }
            }))
        };
        let err = scan(&repo, cancel_during_tracked_scan(), None)
            .err()
            .expect("the tracked-file scan requested cancellation");
        assert!(err.is_cancelled(), "expected cancellation, got {err:?}");
        assert!(!filter_failed(&err), "the queued filter must be skipped: {err:?}");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            let (fixture, ()) =
                gix_testtools::scripted_fixture_read_only_with_post("status-cancel-queued-rewrite.sh", 1, |state| {
                    if let gix_testtools::FixtureState::Uninitialized(path) = state {
                        let ignore = path.join(".gitignore");
                        std::fs::write(&ignore, "ignored\n")?;
                        std::fs::set_permissions(ignore, std::fs::Permissions::from_mode(0o000))?;
                    }
                    Ok(())
                })?;
            // Privileged users can still read this fixture.
            if let Err(err) = std::fs::File::open(fixture.join(".gitignore")) {
                assert_eq!(
                    err.kind(),
                    std::io::ErrorKind::PermissionDenied,
                    "the ignore file must fail with a permission error"
                );
                let repo = gix::open_opts(fixture, gix::open::Options::isolated())?;
                interrupt.store(false, Ordering::SeqCst);
                // Deletion walks make directory classification failures terminal.
                let err = scan(&repo, cancel_during_tracked_scan(), Some(Default::default()))
                    .err()
                    .expect("the directory walk fails before the tracked-file scan requests cancellation");
                assert!(err.is_cancelled(), "expected cancellation, got {err:?}");
                assert!(
                    err.is_permission_denied(),
                    "cancellation retains the directory-walk permission error: {err:?}"
                );
            }
        }
        Ok(())
    }

    #[test]
    #[cfg(unix)]
    fn status_cancels_during_a_clean_filter() -> TestResult {
        use std::{
            sync::{
                Arc,
                atomic::{AtomicBool, Ordering},
            },
            thread,
            time::{Duration, Instant},
        };

        let gate = gix_testtools::tempfile::tempdir()?;
        let quoted = gix::quote::single(gix::path::into_bstr(gate.path())?.as_ref());
        let finish = if cfg!(feature = "parallel") { "cat" } else { "exit 7" };
        let clean = format!(
            "gate={quoted}; : > \"$gate/started\"; \
             while [ -d \"$gate\" ] && [ ! -f \"$gate/release\" ]; do sleep 0.001; done; {finish}"
        );
        let fixture = gix_testtools::scripted_fixture_read_only("status-cancel-during-filter.sh")?;
        let repo = gix::open_opts(
            fixture,
            gix::open::Options::isolated()
                .config_overrides([format!("filter.gate.clean={clean}"), "filter.gate.required=true".into()]),
        )?;
        let mut index = repo.open_index()?;
        let file = index
            .entry_index_by_path("file".into())
            .expect("the fixture tracks file");
        index.entries_mut()[file].stat = Default::default();
        let interrupt = Arc::new(AtomicBool::new(false));
        let scan = repo
            .status(gix::progress::Discard, Some(repo.status_thread_pool(None, None)?))?
            .index(gix::worktree::IndexPersistedOrInMemory::InMemory(index))
            .untracked_files(gix::status::UntrackedFiles::None)
            .should_interrupt({
                let interrupt = Arc::clone(&interrupt);
                move || interrupt.load(Ordering::SeqCst)
            });

        let wait_for_start = || {
            let started = gate.path().join("started");
            let deadline = Instant::now() + Duration::from_secs(5);
            while !started.is_file() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(1));
            }
            started.is_file()
        };
        let cancel_filter = || -> std::io::Result<_> {
            interrupt.store(true, Ordering::SeqCst);
            std::fs::File::create(gate.path().join("release"))
        };
        #[cfg(not(feature = "parallel"))]
        let err = thread::scope(|scope| -> TestResult<_> {
            let cancel = scope.spawn(|| -> TestResult {
                let filter_started = wait_for_start();
                cancel_filter()?;
                assert!(filter_started, "status must start the clean filter before cancellation");
                Ok(())
            });
            let result = scan.into_index_worktree_iter(None);
            cancel.join().expect("the canceller completed")?;
            Ok(result.err().expect("the clean filter failed after cancellation"))
        })?;
        #[cfg(feature = "parallel")]
        let err = thread::scope(|scope| -> TestResult<_> {
            let mut iter = scan.into_index_worktree_iter(None)?;
            assert!(wait_for_start(), "the filter is in flight before polling the iterator");
            let cancel = scope.spawn(|| {
                // Give next() time to wait for the item produced by this filter.
                thread::sleep(Duration::from_millis(5));
                cancel_filter()
            });
            let item = iter.next();
            cancel.join().expect("the canceller completed")?;
            let err = item
                .expect("the iterator reports cancellation")
                .expect_err("cancellation takes precedence over the in-flight change");
            assert!(iter.next().is_none(), "cancellation is reported once");
            assert!(iter.into_outcome().is_none(), "a cancelled scan has no outcome");
            Ok(err)
        })?;
        assert!(err.is_cancelled(), "expected cancellation, got {err:?}");
        #[cfg(not(feature = "parallel"))]
        {
            let worktree = repo.workdir().expect("the fixture has a worktree");
            let diagnostic =
                gix_testtools::redact_debug_snapshot(&err.into_exn(), &[(&worktree.to_string_lossy(), "<worktree>")]);
            insta::with_settings!({ filters => vec![(r#"command="(?:\\.|[^"\\])*""#, r#"command="<command>""#)] }, {
                insta::assert_debug_snapshot!(diagnostic, "cancellation retains the required filter failure", @r#"
                Interrupted

                Caused by:
                    0: Could not compare worktree file at "<worktree>/file"
                    1: I/O error (Other)
                    2: Could not apply clean filter 'gate'
                    3: I/O error (Other)
                    4: Driver process failed, command="<command>", exit_code=7, exit_status="exit status: 7", program="/bin/sh"
                "#);
            });
        }
        Ok(())
    }

    #[test]
    fn error_during_tree_traversal_causes_failure() -> TestResult {
        let mut error_snapshots = Vec::new();
        let repo = repo("untracked-only")?;
        let invalid_tree_id = repo.object_hash().empty_blob();
        let platform = repo.status(gix::progress::Discard, None)?.head_tree(invalid_tree_id);
        if cfg!(feature = "parallel") {
            let mut items: Vec<_> = platform.into_iter(None)?.collect();
            assert_eq!(
                items.len(),
                3,
                "2 untracked and one error, which is detected only in the end."
            );
            error_snapshots.push(gix_testtools::redact_debug_snapshot(
                &(items.pop().expect("last item").unwrap_err()),
                &[],
            ));
        } else {
            match platform.into_iter(None) {
                Ok(_) => {
                    unreachable!("errors would be detected early here as everything is done ahead of time")
                }
                Err(err) => {
                    error_snapshots.push(gix_testtools::redact_debug_snapshot(&(err), &[]));
                }
            }
        }
        insta::assert_debug_snapshot!(error_snapshots, "error during tree traversal causes failure", @"
        [
            Could not create index from tree at Oid(1)
            
            Caused by:
                0: Expected object of kind tree but got blob at Oid(1),
        ]
        ");
        #[cfg(not(feature = "parallel"))]
        {
            use std::sync::{
                Arc,
                atomic::{AtomicBool, Ordering},
            };

            let interrupt = Arc::new(AtomicBool::new(false));
            let patterns = std::iter::from_fn(|| {
                interrupt.store(true, Ordering::SeqCst);
                None
            });
            let err = repo
                .status(gix::progress::Discard, None)?
                .head_tree(invalid_tree_id)
                .should_interrupt({
                    let interrupt = Arc::clone(&interrupt);
                    move || interrupt.load(Ordering::SeqCst)
                })
                .into_iter(patterns)
                .err()
                .expect("the tree scan fails after pattern collection requests cancellation");
            assert!(!err.is_cancelled(), "the tree scan failure takes precedence: {err:?}");
            insta::assert_debug_snapshot!(gix_testtools::redact_debug_snapshot(&err.into_exn(), &[]), "the interrupted scan propagates the tree error directly", @"
            Could not create index from tree at Oid(1)

            Caused by:
                0: Expected object of kind tree but got blob at Oid(1)
            ");
        }
        Ok(())
    }

    #[test]
    fn pre_interrupted_status_returns_cancellation() -> TestResult {
        let repo = repo("racy-git")?;
        #[cfg(feature = "status-monitor")]
        {
            let err = repo
                .status(gix::progress::Discard, None)?
                .should_interrupt(|| true)
                .into_vec(None)
                .expect_err("synchronous collection must honor the platform's cancellation predicate");
            assert_eq!(err.to_string(), "status collection was interrupted");
        }
        for untracked in [gix::status::UntrackedFiles::None, gix::status::UntrackedFiles::Files] {
            let res = repo
                .status(gix::progress::Discard, None)?
                .untracked_files(untracked)
                .should_interrupt(|| true)
                .into_iter(None);
            let err = if cfg!(feature = "parallel") {
                let mut iter = res?;
                let err = iter
                    .next()
                    .expect("cancellation is reported before any status items")
                    .expect_err("a pre-interrupted scan cannot yield status items");
                assert!(iter.next().is_none(), "cancellation is reported only once");
                assert!(iter.into_outcome().is_none(), "a cancelled scan has no outcome");
                err
            } else {
                res.err().expect("serial status reports cancellation from into_iter()")
            };
            assert!(err.is_cancelled(), "expected cancellation, got {err:?}");
        }
        Ok(())
    }

    #[test]
    #[cfg(feature = "parallel")]
    fn stopping_status_preserves_caller_flags() -> TestResult {
        use std::{
            sync::{
                Arc, Mutex,
                atomic::{AtomicBool, Ordering},
                mpsc,
            },
            time::Duration,
        };

        use gix::progress::{Count, Id, MessageLevel, Progress, Step, StepShared, UNKNOWN, Unit};

        struct PausedProgress {
            resume: Mutex<mpsc::Receiver<()>>,
            finished: mpsc::Sender<()>,
            count: StepShared,
        }

        impl Progress for PausedProgress {
            fn init(&mut self, max: Option<Step>, _unit: Option<Unit>) {
                assert_eq!(max, Some(1), "the worker has one tracked entry to check");
                self.resume
                    .get_mut()
                    .expect("the worker has exclusive access to progress")
                    .recv_timeout(Duration::from_secs(5))
                    .ok();
            }
            fn set_name(&mut self, _name: String) {}
            fn name(&self) -> Option<String> {
                None
            }
            fn id(&self) -> Id {
                UNKNOWN
            }
            fn message(&self, _level: MessageLevel, _message: String) {}
        }

        impl Count for PausedProgress {
            fn set(&self, step: Step) {
                self.count.store(step, Ordering::Relaxed);
            }
            fn step(&self) -> Step {
                self.count.load(Ordering::Relaxed)
            }
            fn inc_by(&self, step: Step) {
                self.count.fetch_add(step, Ordering::Relaxed);
            }
            fn counter(&self) -> StepShared {
                Arc::clone(&self.count)
            }
        }

        impl Drop for PausedProgress {
            fn drop(&mut self) {
                self.finished.send(()).ok();
            }
        }

        #[derive(Debug)]
        enum Stop {
            DropWithOwnedFlag,
            DropWithSharedFlag,
            InterruptWhilePaused,
            InterruptBeforeDraining,
        }

        static SHARED: AtomicBool = AtomicBool::new(false);
        let repo = repo("racy-git")?;
        for stop in [
            Stop::DropWithOwnedFlag,
            Stop::DropWithSharedFlag,
            Stop::InterruptWhilePaused,
            Stop::InterruptBeforeDraining,
        ] {
            let owned = Arc::new(AtomicBool::new(false));
            let (resume, paused) = mpsc::channel();
            let (finished, worker) = mpsc::channel();
            let count = StepShared::default();
            let platform = repo
                .status(
                    PausedProgress {
                        resume: Mutex::new(paused),
                        finished,
                        count: Arc::clone(&count),
                    },
                    Some(repo.status_thread_pool(Some(2), None)?),
                )?
                .untracked_files(gix::status::UntrackedFiles::None);
            let platform = if matches!(stop, Stop::DropWithSharedFlag) {
                platform.should_interrupt(|| SHARED.load(Ordering::SeqCst))
            } else {
                platform.should_interrupt({
                    let owned = Arc::clone(&owned);
                    move || owned.load(Ordering::SeqCst)
                })
            };
            let mut iter = platform.into_iter(None)?;
            assert!(
                matches!(iter.next().transpose()?, Some(Item::TreeIndex(_))),
                "the staged change is available while the tracked-file worker is paused"
            );
            let resume_and_wait = || -> TestResult {
                resume.send(())?;
                worker.recv_timeout(Duration::from_secs(5))?;
                Ok(())
            };
            let interrupt = matches!(stop, Stop::InterruptWhilePaused | Stop::InterruptBeforeDraining);
            let wait_before_draining = matches!(stop, Stop::InterruptBeforeDraining);
            if interrupt {
                owned.store(true, Ordering::SeqCst);
                if wait_before_draining {
                    // Let the caller's flag stop the scan before next() can request private shutdown.
                    resume_and_wait()?;
                }
                let err = iter
                    .next()
                    .expect("cancellation is reported regardless of whether the worker has finished")
                    .expect_err("the interrupted scan must not end successfully");
                assert!(err.is_cancelled(), "expected cancellation, got {err:?}");
                assert!(iter.next().is_none(), "cancellation is reported only once");
                assert!(iter.into_outcome().is_none(), "a cancelled scan has no outcome");
            } else {
                drop(iter);
            }
            if !wait_before_draining {
                resume_and_wait()?;
            }
            assert_eq!(
                count.load(Ordering::Relaxed),
                0,
                "the scan stopped before checking tracked entries ({stop:?})"
            );
            assert!(
                !SHARED.load(Ordering::Relaxed),
                "dropping the iterator leaves the shared flag clear"
            );
            assert_eq!(
                owned.load(Ordering::Relaxed),
                interrupt,
                "the caller's flag indicates whether it requested interruption ({stop:?})"
            );
        }
        Ok(())
    }

    #[test]
    #[cfg(feature = "parallel")]
    fn status_reports_the_tracked_file_worker_panic_during_cancellation() -> TestResult {
        use std::{
            sync::{
                atomic::{AtomicBool, Ordering},
                mpsc,
            },
            thread,
            time::Duration,
        };

        let (finished, wait_for_worker) = mpsc::channel();
        let progress = progress_hook::Progress(Box::new(move |hook| match hook {
            progress_hook::Hook::Init => panic!("progress initialization failed"),
            progress_hook::Hook::Drop => {
                finished.send(()).ok();
            }
        }));
        let iterator_thread = thread::current().id();
        let checked = AtomicBool::new(false);
        let repo = repo("untracked-unborn")?;
        let mut iter = repo
            .status(progress, Some(repo.status_thread_pool(None, None)?))?
            .untracked_files(gix::status::UntrackedFiles::None)
            .should_interrupt(move || {
                thread::current().id() == iterator_thread && checked.swap(true, Ordering::Relaxed)
            })
            .into_index_worktree_iter(None)?;
        // The worker publishes its error before dropping progress, so the second check runs after receipt.
        wait_for_worker.recv_timeout(Duration::from_secs(5))?;
        let err = iter
            .next()
            .expect("the worker panic is reported")
            .expect_err("the scan failed");
        assert!(
            !err.is_cancelled(),
            "the observed worker failure takes precedence: {err:?}"
        );
        insta::assert_debug_snapshot!(
            err.into_exn(),
            "the interrupted iterator reports the worker failure directly",
            @"Tracked-file status worker panicked: progress initialization failed"
        );
        assert!(iter.next().is_none(), "the error is reported once");
        assert!(iter.into_outcome().is_none(), "an incomplete scan has no outcome");
        Ok(())
    }

    #[test]
    #[cfg(feature = "parallel")]
    fn status_completes_while_worktree_progress_is_dropping() -> TestResult {
        use std::{
            sync::{Mutex, mpsc},
            thread,
            time::Duration,
        };

        let repo = repo("untracked-unborn")?;
        for invalid_tree in [true, false] {
            let (finishing, wait_for_finishing) = mpsc::channel();
            let (release, wait_for_release) = mpsc::channel::<()>();
            let mut wait_for_release = Mutex::new(wait_for_release);
            let progress = progress_hook::Progress(Box::new(move |hook| {
                if matches!(hook, progress_hook::Hook::Drop) {
                    finishing.send(()).ok();
                    wait_for_release.get_mut().expect("exclusive access").recv().ok();
                }
            }));
            let mut platform = repo
                .status(progress, Some(repo.status_thread_pool(None, None)?))?
                .untracked_files(gix::status::UntrackedFiles::None);
            if invalid_tree {
                platform = platform.head_tree(repo.object_hash().empty_blob());
            }
            let mut iter = platform.into_iter(None)?;
            wait_for_finishing.recv_timeout(Duration::from_secs(5))?;

            let (returned, wait_for_next) = mpsc::channel();
            thread::scope(|scope| {
                let release_cleanup = scope.spawn(move || {
                    let returned = wait_for_next.recv_timeout(Duration::from_secs(2));
                    drop(release);
                    returned
                });
                let item = iter.next();
                returned.send(()).ok();
                release_cleanup
                    .join()
                    .expect("helper thread completed")
                    .expect("next() must return even while worktree cleanup is blocked");
                if invalid_tree {
                    let err = item
                        .expect("the iterator reports the tree error")
                        .expect_err("there are no status entries to report");
                    assert!(
                        err.to_string().contains("Could not create index from tree"),
                        "expected the tree error, got {err:?}"
                    );
                    assert!(iter.next().is_none(), "the error is reported once");
                    assert!(iter.into_outcome().is_none(), "a failed scan has no outcome");
                } else {
                    assert!(item.is_none(), "there are no status entries to report");
                    assert!(iter.into_outcome().is_some(), "both scans completed successfully");
                }
            });
        }
        Ok(())
    }

    #[test]
    #[cfg(not(feature = "parallel"))]
    fn serial_status_reports_cancellation_during_into_iter() -> TestResult {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };

        let repo = repo("racy-git")?;
        let interrupt = Arc::new(AtomicBool::new(false));
        let res = repo
            .status(gix::progress::Discard, None)?
            .untracked_files(gix::status::UntrackedFiles::None)
            .should_interrupt({
                let interrupt = Arc::clone(&interrupt);
                move || interrupt.load(Ordering::SeqCst)
            })
            .into_iter(std::iter::once_with(|| {
                interrupt.store(true, Ordering::SeqCst);
                gix::bstr::BString::from(".")
            }));
        let err = res.err().expect("status must not return a partially computed scan");
        assert!(err.is_cancelled(), "expected cancellation, got {err:?}");
        Ok(())
    }

    #[test]
    #[cfg(not(feature = "parallel"))]
    fn serial_status_preserves_results_when_interrupted_after_the_scan() -> TestResult {
        use std::sync::atomic::{AtomicBool, Ordering};

        let repo = repo("racy-git")?;
        let interrupt = AtomicBool::new(false);
        let mut iter = repo
            .status(gix::progress::Discard, None)?
            .untracked_files(gix::status::UntrackedFiles::None)
            .should_interrupt(|| interrupt.load(Ordering::Relaxed))
            .into_iter(None)?;
        interrupt.store(true, Ordering::Relaxed);
        let items: Vec<_> = iter.by_ref().collect::<gix::Result<_>>()?;
        assert!(
            matches!(items.as_slice(), [Item::TreeIndex(_), Item::IndexWorktree(_)]),
            "the staged and unstaged changes were already computed"
        );
        let outcome = iter.into_outcome().expect("the completed scan has an outcome");
        assert_eq!(outcome.index_worktree.tracked_file_modification.entries_processed, 1);
        Ok(())
    }
}

mod index_worktree {
    mod iter {
        use gix::status::index_worktree::Item;
        use gix_testtools::TestResult;
        use gix_testtools::size_ok;
        use pretty_assertions::assert_eq;

        use crate::status::{repo, submodule_repo};

        #[test]
        #[cfg(unix)]
        fn status_reads_only_required_attribute_and_ignore_files() -> TestResult {
            fn assert_symlink(path: &std::path::Path) -> TestResult {
                assert!(
                    path.symlink_metadata()?.file_type().is_symlink(),
                    "{} must be an unreadable symlink loop",
                    path.display()
                );
                Ok(())
            }

            let fixture = gix_testtools::scripted_fixture_read_only("make_status_attribute_and_ignore_repos.sh")?;
            if !gix_testtools::fixture_has_symlinks(&fixture)? {
                return Ok(());
            }
            let tracked_root = fixture.join("tracked");
            assert_symlink(&tracked_root.join(".gitignore"))?;
            let tracked = gix::open_opts(tracked_root, gix::open::Options::isolated())?;
            for (pattern, expected_count) in [("file", 1), (":(attr:visible)*", 1), (":(attr:missing)*", 0)] {
                let items = tracked
                    .status(gix::progress::Discard, None)?
                    .untracked_files(gix::status::UntrackedFiles::None)
                    .into_index_worktree_iter([pattern.into()])?
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                assert_eq!(
                    items.len(),
                    expected_count,
                    "tracked status needs attributes for pathspecs and filters, but never ignores: {pattern}"
                );
                if let Some(item) = items.first() {
                    assert_eq!(item.rela_path(), "file", "the changed tracked file is selected");
                    assert_eq!(
                        item.summary(),
                        Some(gix::status::index_worktree::iter::Summary::Modified),
                        "the equal-sized content change is detected"
                    );
                }
            }

            let untracked_root = fixture.join("untracked");
            assert_symlink(&untracked_root.join(".gitattributes"))?;
            let untracked = gix::open_opts(untracked_root, gix::open::Options::isolated())?;
            let items = untracked
                .status(gix::progress::Discard, None)?
                .into_index_worktree_iter(None)?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            assert_eq!(
                items.len(),
                1,
                "untracked status applies ignores without reading attributes"
            );
            assert_eq!(items[0].rela_path(), "untracked", "only the unignored file is reported");
            Ok(())
        }

        #[test]
        fn item_size() {
            let actual = std::mem::size_of::<Item>();
            let sha1 = 240;
            let sha256_extra = 56;
            let expected = sha1 + sha256_extra;
            assert!(
                size_ok(actual, expected),
                "The size is pretty huge and goes down ideally: {actual} <~ {expected}"
            );
        }

        #[test]
        fn submodule_modification() -> TestResult {
            let repo = submodule_repo("modified-untracked-and-submodule-head-changed-and-modified")?;
            let mut status = repo
                .status(gix::progress::Discard, None)?
                .index_worktree_options_mut(|opts| {
                    opts.sorting =
                        Some(gix::status::plumbing::index_as_worktree_with_renames::Sorting::ByPathCaseSensitive);
                })
                .into_index_worktree_iter(None)?;
            let items: Vec<_> = status.by_ref().filter_map(std::result::Result::ok).collect();
            assert_eq!(items.len(), 3, "1 untracked, 1 modified file, 1 submodule modification");
            Ok(())
        }

        #[test]
        fn untracked_files_collapse_by_default() -> TestResult {
            let repo = repo("untracked-only")?;
            let status = repo
                .status(gix::progress::Discard, None)?
                .index_worktree_options_mut(|opts| {
                    opts.sorting =
                        Some(gix::status::plumbing::index_as_worktree_with_renames::Sorting::ByPathCaseSensitive);
                })
                .into_index_worktree_iter(None)?;
            let items: Vec<_> = status.filter_map(std::result::Result::ok).collect();
            assert_eq!(
                items,
                [
                    Item::DirectoryContents {
                        entry: gix_dir::Entry {
                            rela_path: "new".into(),
                            status: gix_dir::entry::Status::Untracked,
                            property: None,
                            disk_kind: Some(gix_dir::entry::Kind::Directory),
                            index_kind: None,
                            pathspec_match: Some(gix_dir::entry::PathspecMatch::Always),
                        },
                        collapsed_directory_status: None
                    },
                    Item::DirectoryContents {
                        entry: gix_dir::Entry {
                            rela_path: "subdir/untracked".into(),
                            status: gix_dir::entry::Status::Untracked,
                            property: None,
                            disk_kind: Some(gix_dir::entry::Kind::File),
                            index_kind: None,
                            pathspec_match: Some(gix_dir::entry::PathspecMatch::Always),
                        },
                        collapsed_directory_status: None
                    }
                ],
                "'new/untracked' gets collapsed, but the second untracked is in a folder with a tracked file.\
                This collapsing behaviour is the default."
            );
            Ok(())
        }

        #[test]
        fn untracked_files_settings_none_can_be_overridden() -> TestResult {
            use gix::status::UntrackedFiles;

            let mut repo = repo("untracked-only")?;
            repo.config_snapshot_mut()
                .set_value(&gix::config::tree::Status::SHOW_UNTRACKED_FILES, "no")?;

            let mut status = repo
                .status(gix::progress::Discard, None)?
                .index_worktree_options_mut(|opts| {
                    opts.sorting =
                        Some(gix::status::plumbing::index_as_worktree_with_renames::Sorting::ByPathCaseSensitive);
                })
                .into_index_worktree_iter(None)?;
            let items = status.by_ref().collect::<gix::Result<Vec<_>>>()?;
            assert_eq!(items, [], "no untracked files are found…");
            assert_eq!(
                status.outcome_mut().expect("iteration done").index_worktree.dirwalk,
                None,
                "…as there was no directory walk"
            );

            for (mode, expected) in [
                (UntrackedFiles::Files, ["new/untracked", "subdir/untracked"]),
                (UntrackedFiles::Collapsed, ["new", "subdir/untracked"]),
            ] {
                let mut paths = repo
                    .status(gix::progress::Discard, None)?
                    .untracked_files(mode)
                    .into_iter(None)?
                    .map(|item| item.map(|item| item.location().to_string()))
                    .collect::<gix::Result<Vec<_>>>()?;
                paths.sort_unstable();
                assert_eq!(paths, expected, "explicit {mode:?} overrides the configuration");
            }

            for (first, last, expected) in [
                (UntrackedFiles::None, UntrackedFiles::Files, 2),
                (UntrackedFiles::Files, UntrackedFiles::None, 0),
            ] {
                let status = || {
                    repo.status(gix::progress::Discard, None)
                        .map(|s| s.untracked_files(first).untracked_files(last))
                };
                let items = status()?.into_iter(None)?.collect::<gix::Result<Vec<_>>>()?;
                assert_eq!(items.len(), expected, "{last:?} overrides {first:?}");
                #[cfg(feature = "status-monitor")]
                assert_eq!(
                    status()?.into_vec(None)?.len(),
                    expected,
                    "{last:?} overrides {first:?}"
                );
            }
            Ok(())
        }

        #[test]
        fn early_drop_for_is_dirty_emulation() -> TestResult {
            let repo = submodule_repo("modified-untracked-and-submodule-head-changed-and-modified")?;
            let is_dirty = repo
                .status(gix::progress::Discard, None)?
                .index_worktree_submodules(gix::status::Submodule::AsConfigured { check_dirty: true })
                .index_worktree_options_mut(|opts| {
                    opts.sorting =
                        Some(gix::status::plumbing::index_as_worktree_with_renames::Sorting::ByPathCaseSensitive);
                })
                .into_index_worktree_iter(None)?
                .next()
                .is_some();
            assert!(is_dirty, "this should abort the work as quickly as possible");
            Ok(())
        }

        #[test]
        #[cfg(unix)] // symlinks are used here, let's not try our luck on Windows.
        fn tracked_entries_under_a_symlinked_directory_are_reported_as_removed() -> TestResult {
            let repo = repo("symlink-replaces-tracked-dir")?;
            let mut items: Vec<_> = repo
                .status(gix::progress::Discard, None)?
                .into_index_worktree_iter(None)?
                .collect::<std::result::Result<_, _>>()?;
            items.sort_by(|a, b| a.rela_path().cmp(b.rela_path()));
            let idx = 2;
            assert_eq!(items[idx].rela_path(), "tracked/file");
            assert_eq!(
                items[idx].summary(),
                Some(gix::status::index_worktree::iter::Summary::Removed)
            );
            // Remove the entry with stat information which can't be stable.
            items.remove(idx);
            // We correctly identify the `tracked` folder as tracked, knowing that in the index
            // it's a directory, and locally it's a symlink.
            insta::assert_debug_snapshot!(&items, @r#"
            [
                DirectoryContents {
                    entry: Entry {
                        rela_path: "target",
                        status: Untracked,
                        property: None,
                        disk_kind: Some(
                            Directory,
                        ),
                        index_kind: None,
                        pathspec_match: Some(
                            Always,
                        ),
                    },
                    collapsed_directory_status: None,
                },
                DirectoryContents {
                    entry: Entry {
                        rela_path: "tracked",
                        status: Untracked,
                        property: None,
                        disk_kind: Some(
                            Symlink,
                        ),
                        index_kind: Some(
                            Directory,
                        ),
                        pathspec_match: Some(
                            Always,
                        ),
                    },
                    collapsed_directory_status: None,
                },
            ]
            "#);
            Ok(())
        }
    }
}

mod is_dirty {
    use crate::status::{repo, submodule_repo};
    use gix_testtools::TestResult;

    #[test]
    fn various_changes_positive() -> TestResult {
        let repo = submodule_repo("modified-untracked-and-submodule-head-changed-and-modified")?;
        assert!(repo.is_dirty()?, "The repository has various changes");
        Ok(())
    }

    #[test]
    fn submodule_changes_are_picked_up() -> TestResult {
        let repo = submodule_repo("submodule-head-changed")?;
        assert!(repo.is_dirty()?, "head-changes are also discovered");
        Ok(())
    }

    #[test]
    fn untracked_files_are_excluded() -> TestResult {
        let repo = submodule_repo("module1")?;
        assert_eq!(
            repo.status(gix::progress::Discard, None)?
                .into_index_worktree_iter(None)?
                .count(),
            1,
            "there is one untracked file"
        );
        assert!(
            !repo.is_dirty()?,
            "untracked files aren't taken into consideration, just like `git describe` which ignores them"
        );
        Ok(())
    }

    #[test]
    fn unborn_head_is_not_an_error() -> TestResult {
        let repo = repo("untracked-unborn")?;

        assert!(
            !repo.is_dirty()?,
            "untracked files aren't taken into consideration, even if HEAD is unborn"
        );
        Ok(())
    }

    #[test]
    fn added_files_in_unborn_head_are_dirty() -> TestResult {
        let repo = repo("added-unborn")?;

        assert!(
            repo.is_dirty()?,
            "files added to the index make an unborn repository dirty"
        );
        Ok(())
    }

    #[test]
    fn index_changed() -> TestResult {
        let repo = repo("git-mv")?;
        assert!(
            repo.is_dirty()?,
            "the only detectable change is in the index, in comparison to the HEAD^{{tree}}"
        );

        let repo = submodule_repo("with-submodules")?;
        assert!(
            repo.is_dirty()?,
            "the index changed here as well, this time there is also a new file"
        );
        Ok(())
    }
}
