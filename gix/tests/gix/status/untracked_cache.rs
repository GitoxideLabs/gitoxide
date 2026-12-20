use std::path::{Path, PathBuf};

use gix_testtools::TestResult;

fn status(repo: &gix::Repository) -> gix::Result<(Vec<String>, gix::status::Outcome)> {
    collect(
        repo.status(gix::progress::Discard, None)?
            .into_index_worktree_iter(None)?,
    )
}

fn collect(mut iter: gix::status::index_worktree::Iter) -> gix::Result<(Vec<String>, gix::status::Outcome)> {
    let mut paths = iter
        .by_ref()
        .map(|item| item.map(|item| item.rela_path().to_string()))
        .collect::<gix::Result<Vec<_>>>()?;
    paths.sort();
    Ok((
        paths,
        iter.into_outcome().expect("fully consumed status has an outcome"),
    ))
}

fn fixture_with(version: u32, mut setup: impl FnMut(&Path) -> gix_testtools::Result) -> TestResult<PathBuf> {
    let (root, ()) =
        gix_testtools::scripted_fixture_read_only_with_post("make_status_untracked_cache.sh", version, |fixture| {
            if let gix_testtools::FixtureState::Uninitialized(path) = fixture {
                setup(path)?;
            }
            Ok(())
        })?;
    Ok(root)
}

fn prime_cache(root: &Path) -> gix_testtools::Result {
    gix_testtools::git(root, "update-index --no-untracked-cache")?;
    gix_testtools::git(root, "status --porcelain")?;
    gix_testtools::git(root, "status --porcelain")?;
    Ok(())
}

fn writable_fixture() -> TestResult<gix_testtools::tempfile::TempDir> {
    let fixture = gix_testtools::scripted_fixture_writable("make_status_untracked_cache.sh")?;
    // Copying the fixture changes the worktree identity and its absolute exclude path.
    let output = gix_testtools::git_command(fixture.path())
        .args(["config", "core.excludesFile"])
        .arg(fixture.path().join(".git/global-excludes"))
        .output()?;
    assert!(
        output.status.success(),
        "Git updates the exclude path: {:?}",
        output.stderr
    );
    prime_cache(fixture.path())?;
    Ok(fixture)
}

fn git_paths(root: &Path, extra: &[&str], use_cache: bool) -> TestResult<Vec<String>> {
    let mut command = gix_testtools::git_command(root);
    if !use_cache {
        command.args(["-c", "core.fsmonitor=false", "-c", "core.untrackedCache=false"]);
    }
    let output = command
        .args(["status", "--porcelain=v1", "-z"])
        .args(extra)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .output()?;
    assert!(output.status.success(), "Git status succeeds: {:?}", output.stderr);
    let mut paths = output
        .stdout
        .split(|byte| *byte == 0)
        .filter(|record| !record.is_empty())
        .map(|record| String::from_utf8(record[3..].to_vec()).map(|path| path.trim_end_matches('/').to_owned()))
        .collect::<Result<Vec<_>, _>>()?;
    paths.sort();
    Ok(paths)
}

#[test]
fn status_creates_a_git_readable_untracked_cache() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    for monitor in [true, false] {
        let fixture = writable_fixture()?;
        let root = fixture.path();
        if !monitor {
            gix_testtools::git(root, "config core.fsmonitor false")?;
        }
        gix_testtools::git(root, "update-index --no-untracked-cache")?;
        let index_path = root.join(".git/index");
        std::fs::File::options()
            .write(true)
            .open(&index_path)?
            .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1))?;
        let repo = gix::open_opts(root, gix::open::Options::isolated())?;
        assert!(repo.index()?.untracked().is_none(), "start without an untracked cache");

        let (paths, mut outcome) = status(&repo)?;
        assert_eq!(paths, git_paths(root, &[], false)?);
        assert!(outcome.has_changes(), "a new untracked cache is an index update");
        outcome.write_changes().expect("write the fresh UNTR extension")?;
        let index = repo.index()?;
        let directories = index
            .untracked()
            .expect("Gitoxide wrote UNTR to the index")
            .directories();
        assert!(
            directories.iter().any(|dir| dir.stat().is_some()),
            "fresh listings remain valid"
        );
        assert_eq!(git_paths(root, &[], true)?, paths, "Git can consume the new cache");

        std::fs::File::options()
            .write(true)
            .open(&index_path)?
            .set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(2))?;
        let (repeated, outcome) = status(&repo)?;
        assert_eq!(repeated, paths);
        let walk = outcome.index_worktree.dirwalk.expect("status collects untracked files");
        assert!(
            walk.cached_dir_listings > 0,
            "Gitoxide can reuse its own cache: {walk:?}"
        );

        if !monitor {
            std::fs::remove_file(root.join("untracked/visible"))?;
            let uncached = git_paths(root, &[], false)?;
            assert_ne!(uncached, paths, "deleting the last file changes the collapsed status");
            assert_eq!(
                git_paths(root, &[], true)?,
                uncached,
                "Git rechecks the collapsed directory"
            );
        }
    }
    Ok(())
}

#[test]
fn untracked_cache_reuses_current_directories_without_fsmonitor() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let root = fixture_with(186, |root| {
        gix_testtools::git(root, "config core.fsmonitor false")?;
        gix_testtools::git(root, "status --porcelain")?;
        std::fs::File::options()
            .write(true)
            .open(root.join(".git/index"))?
            .set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(2))?;
        Ok(())
    })?;
    let repo = gix::open_opts(&root, gix::open::Options::isolated())?;
    assert!(repo.index()?.fs_monitor().is_none(), "Git removed FSMN from the index");
    let (actual, outcome) = status(&repo)?;
    let mut expected = std::fs::read_to_string(root.join(".git/expected-status"))?
        .lines()
        .map(|line| line[3..].trim_end_matches('/').to_owned())
        .collect::<Vec<_>>();
    expected.sort();
    assert_eq!(actual, expected, "Git and Gix report the same entries");
    let walk = outcome
        .index_worktree
        .dirwalk
        .expect("the walk collects untracked files");
    assert!(walk.cached_dir_listings > 0, "UNTR works without FSMN: {walk:?}");
    let bypass = gix::open_opts(
        &root,
        gix::open::Options::isolated().config_overrides(["gitoxide.core.disableUntrackedCache=true"]),
    )?;
    let (paths, outcome) = status(&bypass)?;
    assert_eq!(paths, expected, "bypassing UNTR preserves the status");
    assert_eq!(
        outcome
            .index_worktree
            .dirwalk
            .expect("the walk collects untracked files")
            .cached_dir_listings,
        0,
        "the bypass avoids cached directory listings"
    );

    let changed = fixture_with(185, |root| {
        gix_testtools::git(root, "config core.fsmonitor false")?;
        gix_testtools::git(root, "status --porcelain")?;
        // Directory stat comparisons use whole seconds by default.
        std::thread::sleep(std::time::Duration::from_secs(1));
        std::fs::write(root.join("tracked-only/new"), "untracked")?;
        std::fs::File::options()
            .write(true)
            .open(root.join(".git/index"))?
            .set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(2))?;
        Ok(())
    })?;
    expected.push("tracked-only/new".into());
    expected.sort();
    for fscache in [false, true] {
        let repo = gix::open_opts(
            &changed,
            gix::open::Options::isolated().config_overrides([format!("core.fsCache={fscache}")]),
        )?;
        let (paths, outcome) = status(&repo)?;
        assert_eq!(
            paths, expected,
            "a change invalidates its listing with core.fsCache={fscache}"
        );
        let walk = outcome
            .index_worktree
            .dirwalk
            .expect("the walk collects untracked files");
        assert!(
            walk.cached_dir_listings > 0,
            "unchanged listings still save directory reads: {walk:?}"
        );
    }
    Ok(())
}

fn complete_cache_fixture(
    version: u32,
    mut after_priming: impl FnMut(&Path) -> gix_testtools::Result,
) -> TestResult<PathBuf> {
    let fixture = fixture_with(version, |fixture| {
        let root = fixture.join("root-untracked");
        std::fs::create_dir(&root)?;
        gix_testtools::git(&root, "init -q")?;
        for directory in ["one", "two", "two/nested"] {
            let dir = root.join(directory);
            std::fs::create_dir(&dir)?;
            std::fs::write(dir.join("tracked"), "")?;
        }
        // On Windows this also exercises reusing metadata from one root enumeration.
        for n in 0..40 {
            let dir = root.join(format!("tracked-dir-{n:02}"));
            std::fs::create_dir(&dir)?;
            std::fs::write(dir.join("tracked"), "")?;
        }
        if cfg!(any(windows, target_os = "macos")) {
            // Enough cached directories to split validation across workers,
            // with most of the work below one top-level directory.
            for n in 0..1024 {
                let dir = root.join(format!("two/tracked-dir-{n:04}"));
                std::fs::create_dir(&dir)?;
                std::fs::write(dir.join("tracked"), "")?;
            }
        }
        std::fs::write(root.join("two/nested/.gitignore"), "ignored\n")?;
        std::fs::write(root.join("two/nested/ignored"), "")?;
        gix_testtools::git(&root, "add .")?;
        gix_testtools::git(&root, "commit -qm initial")?;
        std::fs::write(root.join("untracked"), "")?;
        gix_testtools::git(&root, "config core.ignoreCase true")?;
        gix_testtools::git(&root, "config core.untrackedCache true")?;
        prime_cache(&root)?;
        after_priming(&root)?;
        std::fs::File::options()
            .write(true)
            .open(root.join(".git/index"))?
            .set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(2))?;
        Ok(())
    })?;
    Ok(fixture.join("root-untracked"))
}

#[test]
fn fresh_cache_with_only_root_untracked_files_skips_tracked_subdirectories() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let root = complete_cache_fixture(318, |_| Ok(()))?;
    let repo = gix::open_opts(&root, gix::open::Options::isolated())?;
    for thread_limit in [1, 4] {
        let (paths, outcome) = collect(
            repo.status(
                gix::progress::Discard,
                Some(gix::parallel::ThreadPool::new(thread_limit, None)?),
            )?
            .into_index_worktree_iter(None)?,
        )?;
        assert_eq!(paths, ["untracked"], "cached root files are still reported");
        let walk = outcome
            .index_worktree
            .dirwalk
            .expect("status checks for untracked files");
        assert_eq!(walk.cached_dir_listings, 1, "only the root needs traversal: {walk:?}");
        assert_eq!(
            walk.read_dir_calls, 0,
            "fresh subtrees need no filesystem reads: {walk:?}"
        );
    }
    Ok(())
}

#[test]
fn a_verified_tracked_descendant_prevents_collapsing_its_ancestors() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let root = fixture_with(322, |root| {
        std::fs::remove_dir_all(root.join("untracked"))?;
        gix_testtools::git(root, "config core.fsmonitor false")?;
        gix_testtools::git(root, "config core.ignoreCase false")?;
        std::fs::create_dir_all(root.join("parent/only/leaf"))?;
        std::fs::write(root.join("parent/only/leaf/tracked"), "tracked")?;
        gix_testtools::git(root, "add parent")?;
        gix_testtools::git(root, "commit -qm nested")?;
        std::fs::write(root.join("parent/visible"), "untracked")?;
        std::fs::write(root.join("parent/only/hidden.ignored"), "ignored")?;
        prime_cache(root)?;
        std::fs::File::options()
            .write(true)
            .open(root.join(".git/index"))?
            .set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(2))?;
        Ok(())
    })?;
    let repo = gix::open_opts(&root, gix::open::Options::isolated())?;
    let (paths, outcome) = status(&repo)?;
    assert_eq!(
        paths,
        git_paths(&root, &[], false)?,
        "a tracked leaf keeps its sibling visible"
    );
    assert!(paths.iter().any(|name| name == "parent/visible"));
    let walk = outcome.index_worktree.dirwalk.expect("status walked directories");
    assert_eq!(walk.read_dir_calls, 0, "the parents need no extra reads: {walk:?}");
    Ok(())
}

#[test]
fn status_repairs_a_missing_root_listing_in_an_existing_untracked_cache() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let fixture = gix_testtools::scripted_fixture_writable("make_status_untracked_cache.sh")?;
    let root = fixture.path().join("missing-root");
    std::fs::create_dir_all(root.join("tracked/deep"))?;
    std::fs::create_dir(root.join("sibling"))?;
    std::fs::write(root.join("tracked/deep/file"), "tracked")?;
    std::fs::write(root.join("sibling/file"), "tracked")?;
    gix_testtools::git(&root, "init -q")?;
    gix_testtools::git(&root, "add .")?;
    gix_testtools::git(&root, "commit -qm initial")?;
    std::fs::write(root.join("untracked"), "untracked")?;
    gix_testtools::git(&root, "config core.ignoreCase true")?;
    gix_testtools::git(&root, "config core.untrackedCache true")?;
    // Cache validation may compare timestamps at whole-second precision.
    std::thread::sleep(std::time::Duration::from_secs(1));
    prime_cache(&root)?;
    gix_testtools::git(&root, "config --unset core.untrackedCache")?;
    let repo = gix::open_opts(&root, gix::open::Options::isolated())?;
    let mut index = repo.open_index()?;
    let cache = index.set_untracked(None).expect("Git primed an untracked cache");
    let mut directories = cache.directories().to_vec();
    assert!(
        directories.iter().skip(1).all(|dir| dir.stat().is_some()),
        "only the root will need repair"
    );
    directories[0].stat = None;
    directories[0].untracked_entries.clear();
    index.set_untracked(Some(gix::index::extension::UntrackedCache::new(
        cache.identifier().to_owned(),
        cache.info_exclude().cloned(),
        cache.excludes_file().cloned(),
        cache.dir_flags(),
        directories,
    )));
    index.write(
        gix::index::write::Options {
            extensions: gix::index::write::Extensions::AllUnconditionally,
            ..Default::default()
        },
        Default::default(),
        None,
    )?;
    let scan = || {
        collect(
            repo.status(gix::progress::Discard, None)?
                .dirwalk_options(|options| options.allow_untyped_untracked(true))
                .into_index_worktree_iter(None)?,
        )
    };
    let (paths, mut first) = scan()?;
    assert_eq!(paths, ["untracked"], "the walk finds the new root listing");
    let walk = first
        .index_worktree
        .dirwalk
        .as_ref()
        .expect("status walked the worktree");
    assert!(
        walk.read_dir_calls > 0 && walk.cached_dir_listings > 0,
        "the scan mixes live and cached listings: {walk:?}"
    );
    assert!(first.has_changes(), "the mixed scan requests an index update");
    first.write_changes().expect("write the repaired cache")?;

    let index = repo.open_index()?;
    let cache = index.untracked().expect("status preserved the untracked cache");
    assert!(
        cache.directories().iter().all(|dir| dir.stat().is_some()),
        "all directory listings are reusable"
    );
    assert_eq!(
        cache.directories()[0].untracked_entries(),
        ["untracked"],
        "writeback saves the real root entries"
    );
    let (paths, second) = scan()?;
    assert_eq!(paths, ["untracked"], "the repaired cache reports the same status");
    assert_eq!(
        second
            .index_worktree
            .dirwalk
            .as_ref()
            .expect("status walked the worktree")
            .read_dir_calls,
        0,
        "the complete cache avoids directory reads"
    );
    assert!(!second.has_changes(), "the next run needs no writeback");
    Ok(())
}

#[cfg(all(target_os = "macos", feature = "parallel"))]
#[test]
fn prefetched_directories_repair_git_listings_with_tracked_and_ignored_files() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let fixture = writable_fixture()?;
    let root = fixture.path();
    gix_testtools::git(root, "config core.fsmonitor false")?;
    prime_cache(root)?;
    // Git compares whole seconds by default. Change two cached parents together.
    std::thread::sleep(std::time::Duration::from_secs(1));
    std::fs::write(root.join("mixed/new"), "new")?;
    std::fs::write(root.join("stable/new.ignored"), "ignored")?;
    std::os::unix::fs::symlink("../mixed", root.join("stable/link"))?;
    let repo = gix::open_opts(
        root,
        gix::open::Options::isolated().config_overrides(["core.fsCache=true"]),
    )?;
    let expected = git_paths(root, &[], false)?;
    let (paths, mut outcome) = collect(
        repo.status(gix::progress::Discard, Some(gix::parallel::ThreadPool::new(4, None)?))?
            .into_index_worktree_iter(None)?,
    )?;
    assert_eq!(paths, expected, "the walk classifies all names from the filesystem");
    outcome.write_changes().expect("repair both stale listings")?;
    let index = repo.open_index()?;
    let dirs = index.untracked().expect("writeback retained UNTR").directories();
    for (name, new) in [("mixed", "new"), ("stable", "link")] {
        let dir = dirs.iter().find(|dir| dir.name() == name).expect("cached directory");
        assert_eq!(
            dir.untracked_entries(),
            [new, "visible"],
            "save only untracked names in {name}"
        );
    }
    assert_eq!(
        git_paths(root, &[], true)?,
        expected,
        "Git accepts the repaired listings"
    );
    Ok(())
}

#[cfg(all(windows, feature = "parallel"))]
#[test]
fn large_cache_rechecks_only_directories_with_older_cached_timestamps() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let root = complete_cache_fixture(311, |root| {
        let repo = gix::open_opts(root, gix::open::Options::isolated())?;
        let mut index = repo.open_index()?;
        let cache = index.set_untracked(None).expect("Git primed the cache");
        let mut directories = cache.directories().to_vec();
        let stale = directories
            .iter_mut()
            .find(|directory| directory.name() == "tracked-dir-0000")
            .expect("the tracked subdirectory is cached");
        // Windows parent enumeration can return an older mtime than a direct stat.
        stale.stat.as_mut().expect("Git recorded a directory stat").mtime.secs -= 1;
        index.set_untracked(Some(gix::index::extension::UntrackedCache::new(
            cache.identifier().to_owned(),
            cache.info_exclude().cloned(),
            cache.excludes_file().cloned(),
            cache.dir_flags(),
            directories,
        )));
        index.write(
            gix::index::write::Options {
                extensions: gix::index::write::Extensions::AllUnconditionally,
                ..Default::default()
            },
            Default::default(),
            None,
        )?;
        Ok(())
    })?;
    let repo = gix::open_opts(
        &root,
        gix::open::Options::isolated().config_overrides(["core.fscache=true"]),
    )?;
    let (paths, outcome) = collect(
        repo.status(gix::progress::Discard, Some(gix::parallel::ThreadPool::new(4, None)?))?
            .dirwalk_options(|options| options.allow_untyped_untracked(true))
            .into_index_worktree_iter(None)?,
    )?;
    assert_eq!(paths, ["untracked"], "the same untracked file is reported");
    let walk = outcome
        .index_worktree
        .dirwalk
        .as_ref()
        .expect("status walked the worktree");
    assert_eq!(
        walk.cached_dir_listings, 1,
        "the root still represents the complete cache: {walk:?}"
    );
    assert_eq!(
        walk.read_dir_calls, 0,
        "only the suspect listing needs rechecking during validation: {walk:?}"
    );
    assert!(
        !outcome.has_changes(),
        "compatible older stats do not require writeback"
    );
    Ok(())
}

#[cfg(all(windows, feature = "parallel"))]
#[test]
fn large_unmonitored_cache_checks_non_ascii_tracked_spellings() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let tracked = "two/tracked-dir-0000/café";
    let renamed = "two/tracked-dir-0000/cafe\u{301}";
    for (version, changed) in [(312, false), (313, true)] {
        let root = complete_cache_fixture(version, |root| {
            std::fs::write(root.join(tracked), "tracked\n")?;
            gix_testtools::git(root, "add two/tracked-dir-0000")?;
            gix_testtools::git(root, "commit -qm unicode")?;
            prime_cache(root)?;
            if changed {
                std::fs::rename(root.join(tracked), root.join(renamed))?;
                // Keep the directory stat current to test name validation independent of mtimes.
                let current = gix::index::fs::Metadata::from_path_no_follow(&root.join("two/tracked-dir-0000"))?;
                let mut stat = gix::index::entry::Stat::from_fs(&current)?;
                stat.size = 0;
                let repo = gix::open_opts(root, gix::open::Options::isolated())?;
                let mut index = repo.open_index()?;
                let cache = index.set_untracked(None).expect("Git primed the cache");
                let mut directories = cache.directories().to_vec();
                directories
                    .iter_mut()
                    .find(|directory| directory.name() == "tracked-dir-0000")
                    .expect("the directory is cached")
                    .stat = Some(stat);
                index.set_untracked(Some(gix::index::extension::UntrackedCache::new(
                    cache.identifier().to_owned(),
                    cache.info_exclude().cloned(),
                    cache.excludes_file().cloned(),
                    cache.dir_flags(),
                    directories,
                )));
                index.write(
                    gix::index::write::Options {
                        extensions: gix::index::write::Extensions::AllUnconditionally,
                        ..Default::default()
                    },
                    Default::default(),
                    None,
                )?;
            }
            Ok(())
        })?;
        let repo = gix::open_opts(
            &root,
            gix::open::Options::isolated().config_overrides(["core.fscache=true", "core.precomposeUnicode=false"]),
        )?;
        let (paths, outcome) = collect(
            repo.status(gix::progress::Discard, Some(gix::parallel::ThreadPool::new(4, None)?))?
                .into_index_worktree_iter(None)?,
        )?;
        let walk = outcome
            .index_worktree
            .dirwalk
            .expect("status checks for untracked files");
        if changed {
            assert_eq!(
                paths,
                [renamed, tracked, "untracked"],
                "status reports both literal spellings"
            );
            assert!(
                walk.read_dir_calls > 0,
                "the different spelling needs a live listing: {walk:?}"
            );
            assert!(
                walk.cached_dir_listings > 0,
                "unaffected directories still use the cache: {walk:?}"
            );
        } else {
            assert_eq!(paths, ["untracked"], "the tracked Unicode file contributes no change");
            assert_eq!(
                walk.cached_dir_listings, 1,
                "the full cache reduces to the root: {walk:?}"
            );
            assert_eq!(walk.read_dir_calls, 0, "the walk can use the verified cache: {walk:?}");
        }
    }
    Ok(())
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn large_cache_revalidates_directories_and_ignore_rules_after_tracked_checks() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    for (version, changed, contents) in [
        (319, "two/nested/new", "new"),
        (320, "two/nested/.gitignore", "something-else\n"),
    ] {
        let root = complete_cache_fixture(version, |root| {
            // Status can compare whole seconds. Editing an existing `.gitignore` leaves
            // its parent directory's mtime alone, unlike creating a new file.
            std::thread::sleep(std::time::Duration::from_secs(1));
            std::fs::write(root.join(changed), contents)?;
            let baseline = gix_testtools::git_command(root)
                .args([
                    "--no-optional-locks",
                    "-c",
                    "core.untrackedCache=false",
                    "status",
                    "--porcelain=v1",
                ])
                .output()?;
            assert!(baseline.status.success(), "Git supplies a fresh status: {baseline:?}");
            std::fs::write(root.join(".git/expected-status"), baseline.stdout)?;
            Ok(())
        })?;
        let repo = gix::open_opts(
            &root,
            gix::open::Options::isolated().config_overrides(["core.fscache=true"]),
        )?;
        let index = repo.index()?;
        assert!(
            index.untracked().is_some_and(|cache| cache.directories().len() >= 1024),
            "the original cache is large enough to reuse tracked metadata"
        );
        let mut expected: Vec<_> = std::fs::read_to_string(root.join(".git/expected-status"))?
            .lines()
            .map(|line| line[3..].to_owned())
            .collect();
        expected.sort();
        let (paths, _) = collect(
            repo.status(gix::progress::Discard, Some(gix::parallel::ThreadPool::new(4, None)?))?
                .dirwalk_options(|options| options.allow_untyped_untracked(true))
                .into_index_worktree_iter(None)?,
        )?;
        assert_eq!(paths, expected, "status sees the change to {changed}");
    }
    Ok(())
}

#[cfg(windows)]
#[test]
fn git_untracked_cache_reuses_large_windows_directories() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let fixture = fixture_with(187, |fixture| {
        let root = fixture.join("large-directory");
        std::fs::create_dir(&root)?;
        gix_testtools::git(&root, "init -q")?;
        for n in 0..256 {
            std::fs::write(root.join(format!("tracked-entry-{n:04}")), "")?;
        }
        gix_testtools::git(&root, "add .")?;
        gix_testtools::git(&root, "commit -qm initial")?;
        std::fs::write(root.join("untracked"), "")?;
        gix_testtools::git(&root, "config core.untrackedCache true")?;
        prime_cache(&root)?;
        std::fs::File::options()
            .write(true)
            .open(root.join(".git/index"))?
            .set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(2))?;
        Ok(())
    })?;
    let root = fixture.join("large-directory");
    let repo = gix::open_opts(root, gix::open::Options::isolated())?;
    let (paths, outcome) = collect(
        repo.status(gix::progress::Discard, None)?
            .dirwalk_options(|options| options.allow_untyped_untracked(true))
            .into_index_worktree_iter(None)?,
    )?;
    assert_eq!(paths, ["untracked"]);
    let walk = outcome
        .index_worktree
        .dirwalk
        .expect("untracked status walks directories");
    assert_eq!(walk.cached_dir_listings, 1, "Git's root listing is reused: {walk:?}");
    assert_eq!(walk.read_dir_calls, 0, "no directory reads are needed: {walk:?}");
    Ok(())
}

#[test]
fn git_untracked_cache_skips_tracked_subtrees_without_collapsing_mixed_directories() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let root = fixture_with(194, |root| {
        // Direct tracked files on either side of a child directory must leave that child visible.
        std::fs::write(root.join("mixed/a"), "tracked")?;
        std::fs::write(root.join("mixed/z"), "tracked")?;
        let deep = root.join("tracked-only/only/dirs/until/here");
        std::fs::create_dir_all(&deep)?;
        for n in 0..64 {
            std::fs::write(deep.join(n.to_string()), "tracked")?;
        }
        gix_testtools::git(root, "add tracked-only mixed/a mixed/z")?;
        gix_testtools::git(root, "commit -qm tracked")?;
        prime_cache(root)
    })?;
    let repo = gix::open_opts(&root, gix::open::Options::isolated())?;
    let (actual, outcome) = status(&repo)?;
    assert_eq!(
        actual,
        ["mixed/deep/visible", "mixed/visible", "stable/visible", "untracked"]
    );
    let walk = outcome
        .index_worktree
        .dirwalk
        .expect("untracked status walks directories");
    assert!(
        walk.cached_dir_listings > 0,
        "the root and tracked-only branch avoid directory reads: {walk:?}"
    );
    assert_eq!(
        actual,
        git_paths(&root, &[], false)?,
        "Git agrees on every untracked path"
    );
    assert!(
        walk.seen_entries < 64,
        "the walk skips the entire tracked-only branch: {walk:?}"
    );
    let precious = gix::open_opts(
        &root,
        gix::open::Options::isolated().config_overrides(["gitoxide.parsePrecious=true"]),
    )?;
    let (paths, outcome) = status(&precious)?;
    assert_eq!(paths, actual, "precious parsing preserves ordinary ignore rules");
    assert_eq!(
        outcome.index_worktree.dirwalk.expect("dirwalk is enabled"),
        walk,
        "enabling precious parsing alone must not disable the cache"
    );
    #[cfg(windows)]
    {
        let repo = gix::open_opts(root.canonicalize()?, gix::open::Options::isolated())?;
        let (paths, outcome) = status(&repo)?;
        assert_eq!(paths, actual, "a verbatim worktree path has the same status");
        let walk = outcome.index_worktree.dirwalk.expect("dirwalk is enabled");
        assert!(
            walk.cached_dir_listings > 0,
            "Windows path aliases retain the warmed cache: {walk:?}"
        );
    }
    let uncached = gix::open_opts(
        &root,
        gix::open::Options::isolated().config_overrides(["core.fsmonitor=false", "core.untrackedCache=false"]),
    )?;
    assert!(
        walk.read_dir_calls
            < status(&uncached)?
                .1
                .index_worktree
                .dirwalk
                .expect("dirwalk is enabled")
                .read_dir_calls,
        "eligible cached directories reduce actual filesystem reads: {walk:?}"
    );
    Ok(())
}

#[test]
fn precious_patterns_cannot_reuse_git_ignore_decisions() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    for (version, source) in [
        (170, ".gitignore"),
        (171, "tracked-only/.gitignore"),
        (172, ".git/global-excludes"),
        (173, ".git/info/exclude"),
    ] {
        let root = fixture_with(version, |root| {
            // Git hides the literal dollar-prefixed name, while precious parsing reveals it.
            std::fs::write(root.join(source), "$literal\n")?;
            std::fs::write(root.join("tracked-only/$literal"), "untracked\n")?;
            prime_cache(root)
        })?;
        let repo = gix::open_opts(
            &root,
            gix::open::Options::isolated().config_overrides(["gitoxide.parsePrecious=true"]),
        )?;
        let (actual, outcome) = status(&repo)?;
        let uncached = gix::open_opts(
            &root,
            gix::open::Options::isolated()
                .config_overrides(["gitoxide.parsePrecious=true", "core.untrackedCache=false"]),
        )?;
        assert_eq!(actual, status(&uncached)?.0, "{source}: cached and fresh walks agree");
        assert!(
            actual.iter().any(|path| path == "tracked-only/$literal"),
            "{source}: precious parsing reveals the name omitted by Git"
        );
        assert_eq!(
            outcome
                .index_worktree
                .dirwalk
                .as_ref()
                .expect("dirwalk is enabled")
                .cached_dir_listings,
            0,
            "{source}: different ignore semantics require fresh listings"
        );
        if source.starts_with(".git/") {
            assert!(
                !outcome.has_changes(),
                "different parser settings alone must not invalidate Git's cache"
            );
        }
    }
    Ok(())
}

#[test]
fn differently_cased_cached_directories_fall_back_without_duplicate_paths() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    for (version, from, to) in [(160, "mixed", "Mixed"), (161, "mixed/deep", "mixed/Deep")] {
        let root = fixture_with(version, |root| {
            gix_testtools::git(root, "config core.ignoreCase true")?;
            // Keep unchanged tracked files clean on both case-sensitive and insensitive filesystems.
            gix_testtools::git(root, "update-index --assume-unchanged mixed/tracked mixed/deep/tracked")?;
            let intermediate = root.join("case-rename-intermediate");
            std::fs::rename(root.join(from), &intermediate)?;
            std::fs::rename(&intermediate, root.join(to))?;
            gix_testtools::git(root, "update-index --fsmonitor-valid mixed/tracked mixed/deep/tracked")?;
            if ["mixed/tracked", "mixed/deep/tracked"]
                .iter()
                .all(|path| root.join(path).is_file())
            {
                gix_testtools::git(
                    root,
                    "update-index --no-assume-unchanged mixed/tracked mixed/deep/tracked",
                )?;
            }
            prime_cache(root)
        })?;
        let repo = gix::open_opts(&root, gix::open::Options::isolated())?;
        let index = repo.index()?;
        let old_spelling_resolves = ["mixed/tracked", "mixed/deep/tracked"]
            .iter()
            .all(|path| root.join(path).is_file());
        if old_spelling_resolves {
            assert!(
                index
                    .entries()
                    .iter()
                    .all(|entry| !entry.flags.contains(gix::index::entry::Flags::ASSUME_VALID)),
                "case-insensitive filesystems exercise the spelling guard without assume-valid flags"
            );
        }
        let cache = index.untracked().expect("Git primed UNTR after the case-only rename");
        let basename = to.rsplit('/').next().expect("renamed directory has a name");
        assert!(
            cache.directories().iter().any(|dir| dir.name() == basename),
            "UNTR retains the directory spelling on disk"
        );
        assert!(
            cache.directories()[0].stat().is_some(),
            "the parent listing can otherwise be reused"
        );

        let (actual, outcome) = status(&repo)?;
        assert_eq!(
            actual,
            git_paths(&root, &[], false)?,
            "index spelling cannot create another directory"
        );
        let uncached = gix::open_opts(
            &root,
            gix::open::Options::isolated().config_overrides(["core.fsmonitor=false", "core.untrackedCache=false"]),
        )?;
        assert_eq!(
            actual,
            status(&uncached)?.0,
            "cached and uncached gix agree on path spelling"
        );
        let walk = outcome
            .index_worktree
            .dirwalk
            .expect("untracked status walks directories");
        if old_spelling_resolves {
            assert_eq!(
                walk.cached_dir_listings, 0,
                "the spelling guard rejects an otherwise valid listing before merging tracked names"
            );
        }
        // On a case-sensitive filesystem the fixture has to assume the old tracked spelling is valid.
        // Those entries already invalidate the renamed subtree, so unrelated listings may be reused.
        assert!(walk.read_dir_calls > 0, "the walk obtains the actual directory names");
        assert!(
            actual.contains(&format!("{to}/visible")),
            "status reports the spelling found on disk"
        );
    }
    Ok(())
}

#[test]
fn every_index_parent_must_match_the_cached_directory_spelling() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let root = fixture_with(162, |root| {
        gix_testtools::git(root, "config core.ignoreCase true")?;
        gix_testtools::git(root, "update-index --force-remove mixed/deep/tracked")?;
        gix_testtools::git(root, "update-index --assume-unchanged mixed/tracked")?;
        std::fs::rename(root.join("mixed"), root.join("intermediate"))?;
        std::fs::rename(root.join("intermediate"), root.join("MIXED"))?;
        let index = gix::index::File::at(
            root.join(".git/index"),
            gix_testtools::object_hash(),
            false,
            Default::default(),
        )?;
        let blob_id = index
            .entry_by_path("mixed/tracked".into())
            .expect("the fixture tracks this file")
            .id;
        std::fs::write(root.join("MIXED/another"), "tracked\n")?;
        let output = gix_testtools::git_command(root)
            .args(["update-index", "--add", "--cacheinfo", "100644"])
            .arg(blob_id.to_string())
            .arg("MIXED/another")
            .output()?;
        assert!(
            output.status.success(),
            "Git accepts the explicitly cased index path: {:?}",
            output.stderr
        );
        gix_testtools::git(root, "update-index --fsmonitor-valid mixed/tracked")?;
        if root.join("mixed/tracked").is_file() {
            gix_testtools::git(root, "update-index --no-assume-unchanged mixed/tracked")?;
        }
        prime_cache(root)
    })?;
    let repo = gix::open_opts(&root, gix::open::Options::isolated())?;
    let index = repo.index()?;
    let lookup = index.prepare_icase_backing(gix::index::accelerate::Mode::Eager);
    assert!(
        index
            .entry_closest_to_directory_or_directory_icase("MIXED".into(), true, &lookup)
            .expect("the directory is tracked")
            .path(&index)
            .starts_with(b"MIXED/"),
        "the canonical lookup alone matches the cache and misses the second spelling"
    );
    let uncached = gix::open_opts(
        &root,
        gix::open::Options::isolated().config_overrides(["core.fsmonitor=false", "core.untrackedCache=false"]),
    )?;
    let (actual, outcome) = status(&repo)?;
    assert_eq!(
        actual,
        status(&uncached)?.0,
        "no extra index spelling may become a directory entry"
    );
    assert_eq!(
        outcome
            .index_worktree
            .dirwalk
            .expect("dirwalk is enabled")
            .cached_dir_listings,
        0
    );
    Ok(())
}

#[test]
fn absent_skipped_entries_do_not_become_cached_siblings() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    for (version, flag) in [(163, "--skip-worktree"), (164, "--assume-unchanged")] {
        let root = fixture_with(version, |root| {
            gix_testtools::git(root, &format!("update-index {flag} stable/tracked"))?;
            std::fs::remove_file(root.join("stable/tracked"))?;
            std::fs::remove_file(root.join("stable/visible"))?;
            std::fs::create_dir(root.join("stable/untracked-directory"))?;
            std::fs::write(root.join("stable/untracked-directory/visible"), "untracked\n")?;
            prime_cache(root)?;
            let mut index = gix::index::File::at(
                root.join(".git/index"),
                gix_testtools::object_hash(),
                false,
                Default::default(),
            )?;
            let token = index
                .fs_monitor()
                .expect("the fixture has a monitor checkpoint")
                .token()
                .clone();
            let cache = index.set_untracked(None);
            index
                .entry_mut_by_path_and_stage("stable/tracked".into(), gix::index::entry::Stage::Unconflicted)
                .expect("the absent file is still tracked")
                .flags
                .insert(gix::index::entry::Flags::FSMONITOR_VALID);
            index.set_fs_monitor_token(Some(token));
            index.set_untracked(cache);
            index.write(Default::default(), Default::default(), None)?;
            Ok(())
        })?;
        let repo = gix::open_opts(&root, gix::open::Options::isolated())?;
        let uncached = gix::open_opts(
            &root,
            gix::open::Options::isolated().config_overrides(["core.fsmonitor=false", "core.untrackedCache=false"]),
        )?;
        let (actual, outcome) = status(&repo)?;
        assert_eq!(
            actual,
            status(&uncached)?.0,
            "{flag}: absent entries do not affect collapsing"
        );
        assert!(
            outcome.has_changes(),
            "{flag}: an absent entry cannot leave its directory cache valid"
        );
    }
    Ok(())
}

#[test]
fn cached_untracked_names_only_need_types_for_typed_status_and_rewrites() -> TestResult {
    use gix::dir::entry::Kind;
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let root = fixture_with(254, |root| {
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("../mixed", root.join("stable/link"))?;
            std::os::unix::fs::symlink("absent", root.join("stable/dangling"))?;
            std::fs::write(root.join("stable/.gitignore"), "link/\n")?;
        }
        prime_cache(root)
    })?;
    let repo = gix::open_opts(&root, gix::open::Options::isolated())?;
    let expected = git_paths(&root, &[], false)?;
    for (allow_untyped, rewrites) in [(false, false), (true, false), (true, true)] {
        let mut iter = repo
            .status(gix::progress::Discard, None)?
            .dirwalk_options(|opts| opts.allow_untyped_untracked(allow_untyped))
            .index_worktree_rewrites(rewrites.then(gix::diff::Rewrites::default))
            .into_index_worktree_iter(None)?;
        let mut entries = std::collections::BTreeMap::new();
        for item in iter.by_ref() {
            if let gix::status::index_worktree::Item::DirectoryContents { entry, .. } = item? {
                entries.insert(entry.rela_path.to_string(), entry.disk_kind);
            }
        }
        assert_eq!(
            entries.keys().cloned().collect::<Vec<_>>(),
            expected,
            "uncached Git agrees"
        );
        let walk = iter
            .into_outcome()
            .expect("status completed")
            .index_worktree
            .dirwalk
            .expect("dirwalk is enabled");
        let typed = !allow_untyped || rewrites;
        assert!(
            walk.read_dir_calls <= 1,
            "resolving a few untracked file types can reuse their directory listings: {walk:?}"
        );
        assert_eq!(
            entries["stable/visible"],
            typed.then_some(Kind::File),
            "only typed status distinguishes regular files"
        );
        #[cfg(unix)]
        for link in ["stable/link", "stable/dangling"] {
            assert_eq!(
                entries[link],
                typed.then_some(Kind::Symlink),
                "directory and dangling symlinks are both non-directories"
            );
        }
        assert_eq!(
            entries["untracked"],
            Some(Kind::Directory),
            "collapsed directories retain their trailing slash in status"
        );
    }
    Ok(())
}

#[test]
fn typed_status_reopens_a_listing_when_a_cached_file_is_missing_or_is_now_a_directory() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let root = fixture_with(314, |root| {
        // The fixture's hook reports no changes, so the cached names still refer to files.
        std::fs::remove_file(root.join("mixed/visible"))?;
        std::fs::remove_file(root.join("stable/visible"))?;
        std::fs::create_dir(root.join("stable/visible"))?;
        std::fs::write(root.join("stable/visible/child"), "untracked\n")?;
        Ok(())
    })?;
    let repo = gix::open_opts(root, gix::open::Options::isolated())?;
    let mut status = repo
        .status(gix::progress::Discard, None)?
        .into_index_worktree_iter(None)?;
    let mut entries = std::collections::BTreeMap::new();
    for item in status.by_ref() {
        if let gix::status::index_worktree::Item::DirectoryContents { entry, .. } = item? {
            entries.insert(entry.rela_path.to_string(), entry.disk_kind);
        }
    }
    assert_eq!(
        entries.keys().map(String::as_str).collect::<Vec<_>>(),
        ["mixed/deep/visible", "stable/visible", "untracked"],
        "the live walk omits the removed file and includes the replacement directory"
    );
    assert_eq!(
        entries["stable/visible"],
        Some(gix::dir::entry::Kind::Directory),
        "a formerly cached file can become a collapsed directory"
    );
    let walk = status
        .into_outcome()
        .expect("status has a complete outcome")
        .index_worktree
        .dirwalk
        .expect("status checks for untracked files");
    assert!(
        walk.cached_dir_listings > 0,
        "other cached listings remain usable: {walk:?}"
    );
    Ok(())
}

#[test]
fn cached_untracked_file_replacing_indexed_descendants_is_reported() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let root = fixture_with(255, |root| {
        std::fs::remove_dir_all(root.join("mixed/deep"))?;
        std::fs::write(root.join("mixed/deep"), "now a file\n")?;
        std::fs::write(root.join(".git/fsmonitor-paths"), b"mixed/deep/\0")?;
        prime_cache(root)?;
        std::fs::write(root.join(".git/fsmonitor-paths"), b"")?;
        Ok(())
    })?;
    let repo = gix::open_opts(&root, gix::open::Options::isolated())?;
    let (actual, _) = collect(
        repo.status(gix::progress::Discard, None)?
            .dirwalk_options(|opts| opts.allow_untyped_untracked(true))
            .into_index_worktree_iter(None)?,
    )?;
    assert_eq!(
        actual,
        git_paths(&root, &[], false)?,
        "the replacement and missing tracked child agree with Git"
    );
    assert!(
        actual.iter().any(|p| p == "mixed/deep"),
        "the replacement is an untracked file"
    );
    assert!(
        actual.iter().any(|p| p == "mixed/deep/tracked"),
        "the indexed descendant is removed"
    );
    Ok(())
}

#[test]
fn uncertain_unicode_composition_falls_back_to_disk_names() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    for (version, tracked) in [(155, false), (156, true)] {
        let root = fixture_with(version, |root| {
            gix_testtools::git(root, "config core.precomposeUnicode true")?;
            std::fs::write(root.join("stable/caf\u{e9}"), "unicode\n")?;
            if tracked {
                gix_testtools::git(root, "add stable")?;
            }
            prime_cache(root)
        })?;
        for precompose in ["core.precomposeUnicode=false", "core.precomposeUnicode=true"] {
            let repo = gix::open_opts(&root, gix::open::Options::isolated().config_overrides([precompose]))?;
            let uncached = gix::open_opts(
                &root,
                gix::open::Options::isolated().config_overrides([
                    precompose,
                    "core.fsmonitor=false",
                    "core.untrackedCache=false",
                ]),
            )?;
            let (actual, outcome) = status(&repo)?;
            assert_eq!(
                actual,
                status(&uncached)?.0,
                "the configured walk decides filename composition"
            );
            assert_eq!(
                outcome
                    .index_worktree
                    .dirwalk
                    .as_ref()
                    .expect("dirwalk is enabled")
                    .cached_dir_listings,
                0,
                "UNTR does not record the Unicode policy used to produce its names"
            );
            assert!(
                outcome.has_changes(),
                "an advanced checkpoint must not preserve uncertain Unicode listings"
            );
        }
    }
    Ok(())
}

#[cfg(all(windows, feature = "fsmonitor-server"))]
#[test]
fn windows_monitor_reuses_listings_outside_directories_with_non_ascii_tracked_names() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let fixture = writable_fixture()?;
    let root = fixture.path();
    gix_testtools::git(root, "config core.fsmonitor false")?;
    let name = "tracked-only/deep/café";
    std::fs::write(root.join(name), "tracked\n")?;
    let staged = gix_testtools::git_command(root).args(["add", "--", name]).output()?;
    assert!(
        staged.status.success(),
        "Git stages the Unicode filename: {:?}",
        staged.stderr
    );
    gix_testtools::git(root, "commit -qm unicode")?;
    let expected = status(&gix::open_opts(root, gix::open::Options::isolated())?)?.0;

    let repo = gix::open_opts(
        root,
        gix::open::Options::isolated().config_overrides([
            "core.fsmonitor=true",
            "core.precomposeUnicode=false",
            "gitoxide.fsmonitor.allowExternalCommands=false",
        ]),
    )?;
    let server = repo.fsmonitor_server(Default::default())?;
    status(&repo)?.1.write_changes().transpose()?;
    let index = repo.index()?;
    let token = index.fs_monitor().map(gix::index::extension::FsMonitor::token);
    assert!(
        matches!(token, Some(gix::index::extension::fs_monitor::Token::V2 { token }) if token.starts_with(b"gix:")),
        "writeback saves the running monitor's checkpoint: {token:?}"
    );
    let (paths, outcome) = status(&repo)?;
    assert_eq!(
        paths, expected,
        "monitor reuse preserves status for ASCII directory names"
    );
    assert!(
        outcome
            .index_worktree
            .dirwalk
            .expect("untracked files are requested")
            .cached_dir_listings
            > 0,
        "the Unicode filename does not discard unaffected cached listings"
    );

    std::fs::write(root.join(name), "edited tracked file\n")?;
    let (paths, _) = status(&repo)?;
    assert!(
        paths.iter().any(|path| path == name),
        "the monitor still reports Unicode edits"
    );
    server.shutdown()?;
    Ok(())
}

#[test]
fn restricted_status_invalidates_uncertain_unicode_before_writeback() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    for partial in [false, true] {
        let fixture = writable_fixture()?;
        let root = fixture.path();
        std::fs::write(root.join("stable/caf\u{e9}"), "unicode\n")?;
        prime_cache(root)?;
        std::fs::write(root.join(".git/fsmonitor-token"), b"after-unicode-change")?;
        let repo = gix::open_opts(root, gix::open::Options::isolated())?;
        let mut platform = repo.status(gix::progress::Discard, None)?;
        if !partial {
            platform = platform.untracked_files(gix::status::UntrackedFiles::None);
        }
        let (_, mut outcome) = collect(platform.into_index_worktree_iter(partial.then(|| "mixed/".into()))?)?;
        outcome.write_changes().expect("the new checkpoint is pending")?;
        let written = repo.index()?;
        assert_eq!(
            written.fs_monitor().expect("writeback retains FSMN").token(),
            &gix::index::extension::fs_monitor::Token::V2 {
                token: "after-unicode-change".into()
            }
        );
        assert!(
            written
                .untracked()
                .expect("writeback retains the cache structure")
                .directories()
                .iter()
                .all(|dir| dir.stat().is_none()),
            "restricted status cannot advance the checkpoint with uncertain Unicode cache entries"
        );
    }
    Ok(())
}

#[test]
fn all_untracked_mode_reaches_cached_child_only_directories() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let root = fixture_with(100, |root| {
        std::fs::create_dir_all(root.join("only-untracked/deep"))?;
        std::fs::write(root.join("only-untracked/deep/file"), "untracked\n")?;
        gix_testtools::git(root, "config status.showUntrackedFiles all")?;
        prime_cache(root)
    })?;
    let repo = gix::open_opts(&root, gix::open::Options::isolated())?;
    let all_mode_cached = repo.index()?.untracked().expect("Git populated UNTR").dir_flags() == 0;
    let (actual, outcome) = status(&repo)?;
    assert_eq!(
        actual,
        git_paths(&root, &[], false)?,
        "cached directory nodes remain reachable without tracked names"
    );
    assert!(actual.iter().any(|path| path == "only-untracked/deep/file"));
    let walk = outcome
        .index_worktree
        .dirwalk
        .expect("untracked status walks directories");
    if all_mode_cached {
        assert!(
            walk.cached_dir_listings > 0,
            "compatible all-file listings are reused: {walk:?}"
        );
    } else {
        assert_eq!(
            walk.cached_dir_listings, 0,
            "older Git leaves an incompatible UNTR policy"
        );
        assert!(walk.read_dir_calls > 0, "incompatible listings fall back to disk");
    }
    Ok(())
}

#[test]
fn changed_ignore_sources_reveal_previously_omitted_files() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    for (version, source, revealed) in [
        (110, ".gitignore", "mixed/hidden.ignored"),
        (111, ".git/global-excludes", "global"),
        (112, ".git/info/exclude", "info-hidden"),
    ] {
        let root = fixture_with(version, |root| {
            if source == ".git/info/exclude" {
                std::fs::write(root.join(source), "info-hidden\n")?;
                std::fs::write(root.join("info-hidden"), "ignored\n")?;
                prime_cache(root)?;
            }
            std::fs::write(root.join(source), "")?;
            if source == ".gitignore" {
                std::fs::write(root.join(".git/fsmonitor-paths"), b".gitignore\0")?;
            }
            Ok(())
        })?;
        let repo = gix::open_opts(&root, gix::open::Options::isolated())?;
        let (actual, outcome) = status(&repo)?;
        assert_eq!(
            actual,
            git_paths(&root, &[], false)?,
            "changed {source} invalidates omitted names"
        );
        assert!(
            actual.iter().any(|path| path == revealed),
            "{source} no longer hides {revealed}"
        );
        let walk = outcome
            .index_worktree
            .dirwalk
            .expect("untracked status walks directories");
        assert_eq!(
            walk.cached_dir_listings, 0,
            "changed ignore rules force a fresh walk: {source}"
        );
        assert!(walk.read_dir_calls > 0);
    }
    Ok(())
}

#[test]
fn directory_and_file_events_invalidate_additions_and_removals() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    for (version, events, ignore_case) in [
        (120, b"mixed/\0".as_slice(), false),
        (121, b"mixed/visible\0mixed/deep/added\0".as_slice(), false),
        (122, b"mixed/visible\0MIXED/deep/added\0".as_slice(), true),
    ] {
        let root = fixture_with(version, |root| {
            std::fs::remove_file(root.join("mixed/visible"))?;
            std::fs::write(root.join("mixed/deep/added"), "new\n")?;
            std::fs::write(root.join(".git/fsmonitor-paths"), events)?;
            Ok(())
        })?;
        let repo = gix::open_opts(
            &root,
            gix::open::Options::isolated().config_overrides([format!("core.ignoreCase={ignore_case}")]),
        )?;
        let (actual, outcome) = status(&repo)?;
        assert_eq!(
            actual,
            git_paths(&root, &[], false)?,
            "events invalidate affected descendants and parents"
        );
        assert!(actual.iter().any(|path| path == "mixed/deep/added"));
        assert!(!actual.iter().any(|path| path == "mixed/visible"));
        let walk = outcome
            .index_worktree
            .dirwalk
            .expect("untracked status walks directories");
        assert!(
            walk.cached_dir_listings > 0,
            "the unchanged stable directory keeps its listing"
        );
        assert!(
            walk.read_dir_calls >= 3,
            "affected root and nested listings are reread: {walk:?}"
        );
    }
    Ok(())
}

#[test]
fn nested_ignore_event_preserves_siblings_across_writeback() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let fixture = writable_fixture()?;
    let root = fixture.path();
    std::fs::write(root.join("mixed/.gitignore"), "visible\n")?;
    std::fs::write(root.join(".git/fsmonitor-paths"), b"MIXED/.GITIGNORE\0")?;
    let repo = gix::open_opts(
        root,
        gix::open::Options::isolated().config_overrides(["core.ignoreCase=true"]),
    )?;
    let (actual, mut outcome) = status(&repo)?;
    assert_eq!(
        actual,
        git_paths(root, &[], false)?,
        "nested rules apply to descendants"
    );
    assert!(!actual.iter().any(|p| p == "mixed/deep/visible"));
    assert!(
        outcome
            .index_worktree
            .dirwalk
            .as_ref()
            .expect("directory walk")
            .cached_dir_listings
            > 0,
        "siblings still use Git's listings"
    );
    outcome.write_changes().expect("the invalidations must be written")?;
    std::fs::write(root.join(".git/fsmonitor-paths"), b"")?;
    assert_eq!(git_paths(root, &[], true)?, actual, "Git accepts the updated cache");
    let (repeated, outcome) = status(&repo)?;
    assert_eq!(repeated, actual, "advancing the checkpoint does not hide changes");
    assert!(
        outcome
            .index_worktree
            .dirwalk
            .expect("directory walk")
            .cached_dir_listings
            > 0
    );
    Ok(())
}

#[test]
fn a_dirty_tracked_entry_does_not_change_gits_untracked_cache() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let fixture = writable_fixture()?;
    let root = fixture.path();
    let paths = root.join(".git/fsmonitor-paths");
    let token = root.join(".git/fsmonitor-token");
    std::fs::write(root.join("mixed/tracked"), "modified tracked file\n")?;
    std::fs::write(&paths, b"mixed/tracked\0")?;
    std::fs::write(&token, b"tracked-file-modified")?;
    gix_testtools::git(root, "status --porcelain")?;
    std::fs::write(&paths, b"")?;
    gix_testtools::git(root, "status --porcelain")?;

    let repo = gix::open_opts(root, gix::open::Options::isolated())?;
    let index = repo.index()?;
    let entry = index
        .entry_index_by_path("mixed/tracked".into())
        .expect("the dirty file is tracked");
    let valid = index
        .fs_monitor()
        .expect("Git wrote the monitor checkpoint")
        .valid_entries(index.entries().len())
        .expect("the checkpoint applies to this index");
    assert!(!valid[entry], "Git leaves the modified file dirty");
    assert!(
        index
            .untracked()
            .expect("Git cached the untracked files")
            .directories()
            .iter()
            .all(|dir| dir.stat().is_some()),
        "a dirty tracked file can coexist with a fully valid Git untracked cache"
    );

    let index_path = root.join(".git/index");
    let before = std::fs::read(&index_path)?;
    let (actual, mut outcome) = status(&repo)?;
    assert_eq!(actual, git_paths(root, &[], false)?);
    assert!(
        outcome.write_changes().is_none(),
        "checking an already-dirty entry must leave Git's index untouched"
    );
    gix_testtools::git(root, "status --porcelain")?;
    assert_eq!(
        std::fs::read(&index_path)?,
        before,
        "both tools can reuse the same index"
    );

    std::fs::write(root.join("stable/new-file"), "untracked\n")?;
    std::fs::write(&paths, b"stable/new-file\0")?;
    std::fs::write(&token, b"untracked-file-created")?;
    let (actual, mut outcome) = status(&repo)?;
    assert_eq!(actual, git_paths(root, &[], false)?);
    outcome.write_changes().expect("the real event invalidated a listing")?;
    let written = repo.index()?;
    let dirs = written.untracked().expect("writeback preserves UNTR").directories();
    for (name, valid) in [("mixed", true), ("stable", false)] {
        assert_eq!(
            dirs.iter()
                .find(|dir| dir.name() == name)
                .expect("cached directory")
                .stat()
                .is_some(),
            valid,
            "{name}: only the reported change affects persisted validity"
        );
    }
    assert_eq!(
        git_paths(root, &[], true)?,
        actual,
        "Git sees the new file after writeback"
    );
    Ok(())
}

#[test]
fn writeback_preserves_valid_siblings_and_git_can_read_the_result() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let fixture = writable_fixture()?;
    let root = fixture.path();
    std::fs::remove_file(root.join("mixed/visible"))?;
    std::fs::write(root.join("mixed/deep/added"), "new\n")?;
    // A newly created, empty .gitignore adds a visible file but changes no ignore rules.
    std::fs::write(root.join("mixed/.gitignore"), "")?;
    std::fs::write(root.join(".git/fsmonitor-paths"), b"mixed/\0")?;
    std::fs::write(root.join(".git/fsmonitor-token"), b"after-mixed-change")?;
    let repo = gix::open_opts(
        root,
        gix::open::Options::isolated().config_overrides(["core.ignoreCase=true"]),
    )?;
    let (expected, mut outcome) = status(&repo)?;
    assert_eq!(expected, git_paths(root, &[], false)?);
    assert!(
        outcome.has_changes(),
        "invalidated directory validity must be persisted"
    );
    outcome.write_changes().expect("the cache invalidation is pending")?;
    let written = repo.index()?;
    assert_eq!(
        written.fs_monitor().expect("writeback retains FSMN").token(),
        &gix::index::extension::fs_monitor::Token::V2 {
            token: "after-mixed-change".into()
        },
        "directory invalidation and token advancement are persisted together"
    );
    let cache = written.untracked().expect("writeback preserves the cache structure");
    assert!(
        cache
            .directories()
            .iter()
            .any(|dir| dir.name() == "stable" && dir.stat().is_some()),
        "the unreported sibling remains valid"
    );
    assert!(
        cache
            .directories()
            .iter()
            .any(|dir| dir.name() == "mixed" && dir.stat().is_none()),
        "the reported directory remains invalid until Git rebuilds its listing"
    );
    assert_eq!(
        git_paths(root, &[], true)?,
        expected,
        "Git accepts and uses the rewritten UNTR extension"
    );

    std::fs::write(root.join(".git/fsmonitor-paths"), b"")?;
    let (actual, repeated) = status(&repo)?;
    assert_eq!(actual, expected);
    assert!(
        !repeated.has_changes(),
        "unchanged token and cache validity do not request another index write"
    );
    Ok(())
}

#[test]
fn full_monitor_response_rebuilds_the_untracked_cache_for_writeback() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let fixture = writable_fixture()?;
    let root = fixture.path();
    gix_testtools::git(root, "-c core.fsmonitor=false status --porcelain")?;
    gix_testtools::git(root, "config --unset core.untrackedCache")?;
    let repo = gix::open_opts(root, gix::open::Options::isolated())?;
    let index = repo.open_index()?;
    assert!(index.fs_monitor().is_none(), "the monitor has no saved checkpoint");
    assert!(
        index
            .untracked()
            .expect("Git populated UNTR")
            .directories()
            .iter()
            .any(|dir| dir.stat().is_some()),
        "the untracked cache starts warm"
    );

    let index_path = root.join(".git/index");
    std::fs::File::options()
        .write(true)
        .open(&index_path)?
        .set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(2))?;
    let checkpoint = "gix:0123456789abcdef0123456789abcdef-0:1";
    std::fs::write(root.join(".git/fsmonitor-token"), checkpoint)?;
    std::fs::write(root.join(".git/fsmonitor-paths"), b"/\0")?;
    let (actual, mut outcome) = status(&repo)?;
    assert_eq!(actual, git_paths(root, &[], false)?);
    outcome.write_changes().expect("write the baseline checkpoint")?;
    let index = repo.open_index()?;
    assert_eq!(
        index.fs_monitor().expect("writeback saved FSMN").token(),
        &gix::index::extension::fs_monitor::Token::V2 {
            token: checkpoint.into()
        },
    );
    assert!(
        index
            .untracked()
            .expect("writeback saved UNTR")
            .directories()
            .iter()
            .any(|dir| dir.name() == "stable" && dir.stat().is_some()),
        "the new checkpoint retains a usable listing"
    );

    #[cfg(windows)]
    {
        gix_testtools::git(root, "config --unset core.fsmonitor")?;
        std::fs::File::options()
            .write(true)
            .open(&index_path)?
            .set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(2))?;
        let repo = gix::open_opts(root, gix::open::Options::isolated())?;
        let before = std::fs::read(&index_path)?;
        let (paths, mut outcome) = status(&repo)?;
        assert_eq!(paths, actual);
        assert!(
            outcome.write_changes().is_none(),
            "an unused checkpoint requires no write"
        );
        assert_eq!(std::fs::read(&index_path)?, before);
    }
    let disabled = gix::open_opts(
        root,
        gix::open::Options::isolated().config_overrides(["core.fsmonitor=false"]),
    )?;
    let (_, mut outcome) = status(&disabled)?;
    if let Some(write) = outcome.write_changes() {
        write?;
    }
    let written = disabled.open_index()?;
    assert_eq!(
        written.fs_monitor().map(gix::index::extension::FsMonitor::token),
        index.fs_monitor().map(gix::index::extension::FsMonitor::token),
        "explicit disablement leaves the checkpoint in place"
    );

    Ok(())
}

#[test]
fn failed_and_malformed_monitors_fall_back_to_directory_metadata() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    for (malformed, racy) in [(false, false), (true, false), (false, true)] {
        let fixture = writable_fixture()?;
        let root = fixture.path();
        let timestamp = if racy {
            std::time::UNIX_EPOCH + std::time::Duration::from_secs(1)
        } else {
            std::time::SystemTime::now() + std::time::Duration::from_secs(2)
        };
        std::fs::File::options()
            .write(true)
            .open(root.join(".git/index"))?
            .set_modified(timestamp)?;
        let command = if malformed {
            std::fs::write(root.join(".git/fsmonitor-token"), b"")?;
            ".git/fsmonitor-hook"
        } else {
            ".git/missing-fsmonitor-hook"
        };
        let repo = gix::open_opts(
            root,
            gix::open::Options::isolated().config_overrides([
                format!("core.fsmonitor={command}"),
                "gitoxide.core.externalCommandStderr=false".into(),
            ]),
        )?;
        let (actual, mut outcome) = status(&repo)?;
        assert_eq!(actual, git_paths(root, &[], false)?);
        let walk = outcome.index_worktree.dirwalk.as_ref().expect("dirwalk is enabled");
        assert_eq!(
            walk.cached_dir_listings > 0,
            !racy,
            "an unusable monitor falls back to checking directory metadata and misses racy listings"
        );
        assert!(walk.read_dir_calls > 0);
        outcome
            .write_changes()
            .expect("the stale checkpoint must be invalidated")?;
        let written = repo.index()?;
        assert!(written.fs_monitor().is_none(), "no usable checkpoint remains");
        let cache = written
            .untracked()
            .expect("UNTR remains available without the checkpoint");
        assert_eq!(
            cache.directories().iter().any(|dir| dir.stat().is_some()),
            !racy,
            "writeback preserves current listings and drops racy ones before advancing the index timestamp"
        );
        assert_eq!(
            git_paths(root, &[], true)?,
            actual,
            "Git safely reads the preserved cache"
        );
    }
    Ok(())
}

#[test]
fn removed_and_replaced_cached_directories_do_not_leave_stale_children() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    for (version, replace_with_file) in [(140, false), (141, true)] {
        let root = fixture_with(version, |root| {
            gix_testtools::git(root, "config status.showUntrackedFiles all")?;
            prime_cache(root)?;
            std::fs::remove_dir_all(root.join("untracked"))?;
            if replace_with_file {
                std::fs::write(root.join("untracked"), "now a file\n")?;
            }
            std::fs::write(root.join(".git/fsmonitor-paths"), b"untracked/\0")?;
            Ok(())
        })?;
        let repo = gix::open_opts(
            &root,
            gix::open::Options::isolated().config_overrides(["core.ignoreCase=false"]),
        )?;
        let (actual, outcome) = status(&repo)?;
        assert_eq!(actual, git_paths(&root, &[], false)?);
        assert!(!actual.iter().any(|path| path == "untracked/visible"));
        assert_eq!(actual.iter().any(|path| path == "untracked"), replace_with_file);
        assert!(
            outcome
                .index_worktree
                .dirwalk
                .expect("dirwalk is enabled")
                .read_dir_calls
                > 0,
            "the reported replacement is inspected on disk"
        );
    }
    Ok(())
}

#[test]
fn disabled_and_foreign_caches_fall_back_to_directory_reads() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let root = gix_testtools::scripted_fixture_read_only("make_status_untracked_cache.sh")?;
    let foreign = fixture_with(130, |root| {
        let mut index = gix::index::File::at(
            root.join(".git/index"),
            gix_testtools::object_hash(),
            false,
            Default::default(),
        )?;
        let mut bytes = Vec::new();
        index
            .untracked()
            .expect("Git populated UNTR")
            .write_to(&mut bytes, index.object_hash())?;
        let position = bytes
            .windows(b"Location ".len())
            .position(|bytes| bytes == b"Location ")
            .expect("Git's cache has an identity");
        bytes[position] = b'X';
        let cache = gix::index::extension::untracked_cache::decode(&bytes[8..], index.object_hash())
            .expect("only the cache identity changed");
        index.set_untracked(Some(cache));
        index.write(Default::default(), Default::default(), None)?;
        Ok(())
    })?;
    for (root, overrides) in [(&root, vec!["core.untrackedCache=false"]), (&foreign, Vec::new())] {
        let repo = gix::open_opts(root, gix::open::Options::isolated().config_overrides(overrides))?;
        let (actual, outcome) = status(&repo)?;
        assert_eq!(actual, git_paths(root, &[], false)?);
        let walk = outcome
            .index_worktree
            .dirwalk
            .expect("untracked status walks directories");
        assert_eq!(
            walk.cached_dir_listings, 0,
            "disabled or foreign cache data cannot be reused"
        );
        assert!(walk.read_dir_calls > 0);
    }
    Ok(())
}

#[test]
fn ignored_output_and_pathspecs_bypass_partial_listings() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let root = gix_testtools::scripted_fixture_read_only("make_status_untracked_cache.sh")?;
    let repo = gix::open_opts(&root, gix::open::Options::isolated())?;
    let (actual, outcome) = collect(
        repo.status(gix::progress::Discard, None)?
            .dirwalk_options(|options| options.emit_ignored(Some(gix::dir::walk::EmissionMode::Matching)))
            .into_index_worktree_iter(None)?,
    )?;
    assert_eq!(actual, git_paths(&root, &["--ignored=matching"], false)?);
    assert_eq!(
        outcome
            .index_worktree
            .dirwalk
            .expect("dirwalk is enabled")
            .cached_dir_listings,
        0
    );
    let (actual, outcome) = collect(
        repo.status(gix::progress::Discard, None)?
            .into_index_worktree_iter(Some("mixed/".into()))?,
    )?;
    assert_eq!(actual, git_paths(&root, &["--", "mixed/"], false)?);
    assert_eq!(
        outcome
            .index_worktree
            .dirwalk
            .expect("dirwalk is enabled")
            .cached_dir_listings,
        0
    );
    Ok(())
}
