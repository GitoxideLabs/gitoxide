use std::path::Path;

use gix::{
    bstr::ByteSlice,
    clean::Platform,
    dir::entry::{Kind, Status},
};
use gix_testtools::{Creation, TestResult, scripted_fixture_writable_with_args};

fn candidates(
    fixture: &Path,
    patterns: &[&str],
    configure: impl for<'repo> FnOnce(Platform<'repo>) -> Platform<'repo>,
) -> TestResult<Vec<String>> {
    candidates_in(
        gix::open_opts(fixture, gix::open::Options::isolated())?,
        patterns,
        configure,
    )
}

fn candidates_in(
    repo: gix::Repository,
    patterns: &[&str],
    configure: impl for<'repo> FnOnce(Platform<'repo>) -> Platform<'repo>,
) -> TestResult<Vec<String>> {
    let outcome = configure(repo.clean()).dry_run(patterns.iter().copied())?;
    let prefix = repo.prefix()?.unwrap_or(Path::new(""));
    outcome
        .entries()
        .map(|entry| {
            let path = gix::path::from_bstr(entry.rela_path.as_bstr())?;
            let path = gix::path::relativize_with_prefix(&path, prefix);
            let path = gix::path::to_unix_separators_on_windows(gix::path::into_bstr(path)?);
            let mut path = path.to_str()?.to_owned();
            if entry.disk_kind.is_some_and(|kind| kind.is_dir()) {
                path.push('/');
            }
            Ok(path)
        })
        .collect()
}

fn git_candidates(output: &str) -> Vec<&str> {
    output
        .lines()
        .map(|line| line.strip_prefix("Would remove ").expect("Git dry-run output"))
        .collect()
}

#[test]
fn rejects_sparse_indexes_before_previewing_or_removing_files() -> TestResult {
    let fixture = scripted_fixture_writable_with_args("discard.sh", ["sparse-index"], Creation::CopyFromReadOnly)?;
    let root = fixture.path();
    let repo = gix::open_opts(root, gix::open::Options::isolated())?;
    assert!(repo.index()?.is_sparse(), "the fixture must use a sparse index");

    let clean = repo.clean();
    let path = ["outside/omitted/file"];
    for result in [clean.dry_run(path), clean.execute(path)] {
        let err = result.expect_err("cleanup requires a full index");
        assert!(
            err.classify().is_unsupported() && err.to_string().contains("sparse index"),
            "expected a sparse index error, got {err}"
        );
    }
    assert_eq!(
        std::fs::read(root.join("outside/omitted/file"))?,
        b"local data",
        "the recreated file stays"
    );
    Ok(())
}

#[test]
fn whole_ignored_directories_is_opt_in_and_respects_candidate_boundaries() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let fixture = gix_testtools::scripted_fixture_read_only_with_args("clean.sh", ["ignored-repositories"])?;
    let open = || {
        gix::open_opts(
            &fixture,
            gix::open::Options::isolated().config_overrides(["gitoxide.parsePrecious=true"]),
        )
    };
    fn configure(clean: Platform<'_>) -> Platform<'_> {
        clean.ignored(true).directories(true).repositories(true)
    }
    let candidates = |patterns: &[&str], repositories| {
        candidates_in(open()?, patterns, |clean| {
            configure(clean)
                .whole_ignored_directories(true)
                .repositories(repositories)
        })
    };
    let baseline = std::fs::read_to_string(fixture.join(".git/clean-cache"))?;
    assert_eq!(
        candidates_in(open()?, &["cache/"], configure)?,
        ["cache/bare/", "cache/file", "cache/project/"],
        "the checked default still reports repositories as separate candidates"
    );
    assert_eq!(
        candidates(&["cache/"], true)?,
        git_candidates(&baseline),
        "the explicitly selected whole directory includes its nested repositories"
    );
    assert_eq!(
        candidates(&["cache/"], false)?,
        ["cache/file"],
        "the shortcut requires repository removal to be enabled"
    );
    assert_eq!(
        candidates(&["cache/", ":(exclude)cache/project/keep"], true)?,
        ["cache/bare/", "cache/file"],
        "an excluded path still protects its repository and the enclosing directory"
    );
    assert_eq!(
        candidates_in(open()?, &["mixed/"], configure)?,
        ["mixed/file", "mixed/project/"],
        "the checked default preserves a precious file without -p"
    );
    assert_eq!(
        candidates(&["mixed/"], true)?,
        ["mixed/"],
        "the opt-in skips checking for precious descendants"
    );
    assert_eq!(
        candidates(&["protected/", "registered/"], true)?,
        ["protected/drop", "registered/drop"],
        "indexed descendants and a registered checkout still prevent collapsing"
    );
    let _cwd = gix_testtools::set_current_dir(fixture.join("cache"))?;
    assert_eq!(
        candidates(&[], true)?,
        ["bare/", "file", "project/"],
        "the current directory still prevents collapsing"
    );
    Ok(())
}

#[test]
fn default_cleanup_keeps_untracked_directories_outside_its_scope() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let fixture = gix_testtools::scripted_fixture_read_only_with_args("clean.sh", ["directory-scope"])?;
    for (cwd, patterns, baseline) in [
        ("", &[][..], "clean"),
        ("tracked", &[][..], "clean-tracked"),
        ("untracked", &[][..], "clean-untracked"),
        ("untracked", &[":"][..], "clean-untracked-colon"),
    ] {
        let _cwd = gix_testtools::set_current_dir(fixture.join(cwd))?;
        let actual = candidates(&fixture, patterns, |clean| clean)?;
        let expected = std::fs::read_to_string(fixture.join(".git").join(baseline))?;
        assert_eq!(
            actual,
            git_candidates(&expected),
            "cleanup without -d matches Git from {cwd:?} with {patterns:?}"
        );
    }
    Ok(())
}

#[test]
fn cleanup_collapses_directories_only_when_the_selected_ignored_kinds_allow_it() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let fixture = gix_testtools::scripted_fixture_read_only_with_args("clean.sh", ["cleanup-scope"])?;
    let _cwd = gix_testtools::set_current_dir(fixture.join("cleanup-scope"))?;
    for (directories, ignored, precious, expected) in [
        (true, false, false, &["both/new", "expendable/new", "precious/new"][..]),
        (
            true,
            true,
            false,
            &["both/cache", "both/new", "expendable/", "precious/new"][..],
        ),
        (
            true,
            false,
            true,
            &["both/new", "both/saved", "expendable/new", "precious/"][..],
        ),
        (true, true, true, &["both/", "expendable/", "precious/"][..]),
        (
            false,
            true,
            true,
            &[
                "both/cache",
                "both/new",
                "both/saved",
                "expendable/cache",
                "expendable/new",
                "precious/new",
                "precious/saved",
            ][..],
        ),
    ] {
        let repo = gix::open_opts(
            &fixture,
            gix::open::Options::isolated().config_overrides(["gitoxide.parsePrecious=true"]),
        )?;
        // Match files in the result when directory removal isn't enabled.
        let patterns: &[_] = if directories { &[] } else { &["*"] };
        let paths = candidates_in(repo, patterns, |clean| {
            clean
                .ignored(ignored)
                .precious(precious)
                .directories(directories)
                .pathspec_matches_result(!directories)
        })?;
        assert_eq!(
            paths, expected,
            "a directory candidate must not hide protected or individually selected files (-d: {directories}, -x: {ignored}, -p: {precious})"
        );
    }
    Ok(())
}

#[test]
fn precious_protection_survives_nested_ignore_rules() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only_with_args("clean.sh", ["ignored-ancestors"])?;
    let repo = gix::open_opts(
        &fixture,
        gix::open::Options::isolated().config_overrides(["gitoxide.parsePrecious=true"]),
    )?;
    assert_eq!(
        candidates_in(repo, &["precious-ancestor/", "ignored-ancestor/"], |clean| clean
            .ignored(true))?,
        ["ignored-ancestor/.gitignore", "ignored-ancestor/trash"],
        "nested rules can add precious protection and cannot take it away"
    );
    Ok(())
}

#[test]
fn cleanup_collapses_mixed_ignored_directories_when_both_kinds_are_selected() -> TestResult {
    let expendable = Status::Ignored(gix::ignore::Kind::Expendable);
    let precious_status = Status::Ignored(gix::ignore::Kind::Precious);
    let fixture = gix_testtools::scripted_fixture_read_only_with_args("clean.sh", ["ignored-mix"])?;
    for (ignored, precious, expected) in [
        (
            true,
            false,
            &[
                ("ignored-mix/.gitignore", Some(Kind::File), expendable),
                ("ignored-mix/trash", Some(Kind::File), expendable),
            ][..],
        ),
        (
            false,
            true,
            &[("ignored-mix/keep", Some(Kind::File), precious_status)][..],
        ),
        (
            true,
            true,
            &[("ignored-mix", Some(Kind::Directory), precious_status)][..],
        ),
    ] {
        let repo = gix::open_opts(
            &fixture,
            gix::open::Options::isolated().config_overrides(["gitoxide.parsePrecious=true"]),
        )?;
        let outcome = repo
            .clean()
            .directories(true)
            .ignored(ignored)
            .precious(precious)
            .dry_run(["ignored-mix/"])?;
        let entries = outcome
            .entries()
            .map(|entry| Ok((entry.rela_path.to_str()?, entry.disk_kind, entry.status)))
            .collect::<TestResult<Vec<_>>>()?;
        assert_eq!(
            entries, expected,
            "collapse requires both ignore kinds when expendable is {ignored} and precious is {precious}"
        );
    }
    Ok(())
}

#[test]
fn cleanup_pathspecs_use_a_shared_traversal_root() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let fixture = gix_testtools::scripted_fixture_read_only_with_args("clean.sh", ["pathspec-prefix"])?;
    let worktree = gix::path::realpath(&fixture)?;
    let worktree = gix::path::to_unix_separators_on_windows(gix::path::into_bstr(worktree)?);
    let absolute_exclusion = format!(":(exclude){}/build-*/keep.tmp", worktree.to_str()?);
    for (cwd, patterns, baseline) in [
        ("", &["foo*/"][..], "clean-glob"),
        ("tracked", &["local", ":(top)standalone"][..], "clean-from-subdirectory"),
        ("project[1]", &["*.tmp"][..], "clean-literal-prefix"),
        (
            "",
            &["build-one/", absolute_exclusion.as_str()][..],
            "clean-absolute-exclusion",
        ),
    ] {
        let _cwd = gix_testtools::set_current_dir(fixture.join(cwd))?;
        let expected = std::fs::read_to_string(fixture.join(".git").join(baseline))?;
        assert_eq!(
            candidates(&fixture, patterns, |clean| clean)?,
            git_candidates(&expected),
            "traversal reaches every selected path from {cwd:?} with {patterns:?}"
        );
    }
    Ok(())
}

#[test]
fn directory_globs_do_not_inherit_through_tracked_directories() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only_with_args("clean.sh", ["directory-scope"])?;
    let expected = std::fs::read_to_string(fixture.join(".git/clean-directory-glob"))?;
    assert_eq!(
        candidates(&fixture, &[":(glob)tracked*/"], |clean| clean)?,
        git_candidates(&expected),
        "the directory-only glob does not independently select files in an indexed directory"
    );
    Ok(())
}

#[test]
fn cleanup_honors_exclusions_for_unspecified_attributes() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only_with_args("clean.sh", ["selected-directory"])?;
    for pathspec_matches_result in [false, true] {
        assert!(
            candidates(
                &fixture,
                &["selected/file", ":(exclude,attr:!protect)selected/file"],
                |clean| clean.pathspec_matches_result(pathspec_matches_result),
            )?
            .is_empty(),
            "an absent attribute is unspecified (matching results: {pathspec_matches_result})"
        );
    }
    Ok(())
}

#[test]
fn cleanup_fails_when_a_missing_attribute_lookup_can_change_selection() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only_with_args("clean.sh", ["missing-attributes"])?;
    for pathspec_matches_result in [false, true] {
        for patterns in [
            &["candidate", ":(exclude,attr:protect)candidate"][..],
            &[":(attr:protect)candidate"],
        ] {
            let err = candidates(&fixture, patterns, |clean| {
                clean.pathspec_matches_result(pathspec_matches_result)
            })
            .expect_err("cleanup must fail when it cannot evaluate an attribute pathspec");
            assert!(format!("{err:?}").contains("attributes"), "{err:?}");
        }
    }
    let expected = std::fs::read_to_string(fixture.join(".git/clean-redundant-attributes"))?;
    for patterns in [[":(glob)dir/*", ":(attr:tag)dir"], [":(attr:tag)dir", ":(glob)dir/*"]] {
        assert_eq!(
            candidates(&fixture, &patterns, |clean| clean)?,
            git_candidates(&expected),
            "cleanup matches Git when the attribute-qualified inclusion cannot change the selection"
        );
    }
    let err = candidates(
        &fixture,
        &[":(glob)summar[y]/", ":(exclude,attr:protect)summary/file"],
        |clean| clean,
    )
    .expect_err("a failed exclusion can veto the enclosing directory summary");
    assert!(format!("{err:?}").contains("attributes"), "{err:?}");
    Ok(())
}

#[test]
fn cleanup_uses_repository_case_rules_for_attributes() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only_with_args("clean.sh", ["attribute-case"])?;
    let repo = gix::open_opts(
        &fixture,
        gix::open::Options::isolated().config_overrides(["core.ignoreCase=true"]),
    )?;
    let expected = std::fs::read_to_string(fixture.join(".git/clean-attribute-case"))?;
    assert_eq!(
        git_candidates(&expected),
        ["attribute-case/discarded"],
        "Git applies the lowercase attribute rule to the uppercase file"
    );
    assert_eq!(
        candidates_in(
            repo,
            &[
                "attribute-case/KEPT",
                "attribute-case/discarded",
                ":(exclude,attr:keep)attribute-case/*",
            ],
            |clean| clean,
        )?,
        git_candidates(&expected),
        "an attribute-qualified exclusion protects the same path as in Git"
    );
    Ok(())
}

#[test]
fn filtering_results_preserves_descendant_exclusions() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only_with_args("clean.sh", ["selected-directory"])?;
    assert_eq!(
        candidates(&fixture, &[":(glob)selected*"], |clean| clean
            .directories(true)
            .pathspec_matches_result(true))?,
        ["selected/"],
        "positive patterns can match the finished directory summary"
    );
    for directories in [false, true] {
        for exclusion in [
            ":(exclude)selected/sub/keep",
            ":(exclude,glob)selected/s*",
            ":(exclude,glob)selected/s*/",
        ] {
            assert_eq!(
                candidates(&fixture, &["selected/", exclusion], |clean| clean
                    .directories(directories)
                    .pathspec_matches_result(true))?,
                ["selected/file"],
                "{exclusion} protects its match even when directory removal is {directories}"
            );
        }
    }
    assert_eq!(
        candidates(&fixture, &["selected/file"], |clean| clean
            .pathspec_matches_result(true))?,
        ["selected/file"],
        "a directory that cannot be removed must not hide a selected file"
    );
    Ok(())
}

#[test]
fn repository_cleanup_requires_the_whole_repository_to_be_selected() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only_with_args("clean.sh", ["nested-repository"])?;
    fn repositories(clean: Platform<'_>) -> Platform<'_> {
        clean.repositories(true)
    }
    for (pattern, baseline) in [
        ("nested*", "clean-nested-shell-glob"),
        (":(glob)nested/**", "clean-nested-globstar"),
    ] {
        let expected = std::fs::read_to_string(fixture.join(".git").join(baseline))?;
        assert_eq!(
            candidates(&fixture, &[pattern], repositories)?,
            git_candidates(&expected),
            "cleanup matches Git when {pattern:?} selects the whole repository"
        );
    }
    for pattern in ["nested?", ":(glob)nested*", ":(glob)nested*/"] {
        assert!(
            candidates(&fixture, &[pattern], repositories)?.is_empty(),
            "{pattern:?} cannot select the entire subtree"
        );
    }
    for patterns in [
        [":(glob)nested*/", ":(glob)nested/**"],
        [":(glob)nested/**", ":(glob)nested*/"],
    ] {
        assert_eq!(
            candidates(&fixture, &patterns, repositories)?,
            ["nested/"],
            "a directory-only glob and a recursive glob combine in either order"
        );
    }
    let patterns = ["nested?", "nested/.git", "nested/file", "nested/keep"];
    assert_eq!(
        candidates(&fixture, &patterns, repositories)?,
        ["nested/"],
        "individual operands can cover all paths in an opaque repository"
    );
    assert!(
        candidates(&fixture, &patterns[..3], repositories)?.is_empty(),
        "one unselected file protects the whole opaque repository"
    );
    for pattern in ["nested/", "nested*"] {
        for (excluded, expected) in [
            (":(exclude)nested/keep", &[][..]),
            (":(exclude,icase)NESTED/KEEP", &[][..]),
            (":(exclude,glob)nested/**/keep", &[][..]),
            (":(exclude)nested/absent", &["nested/"][..]),
            (":(exclude,glob)nested/**/absent", &["nested/"][..]),
            (":(exclude)nested-sibling/keep", &["nested/"][..]),
        ] {
            assert_eq!(
                candidates(&fixture, &[pattern, excluded], repositories)?,
                expected,
                "cleanup treats the repository as one candidate for {pattern:?}, subject to {excluded}"
            );
        }
    }
    let fixture = gix_testtools::scripted_fixture_read_only_with_args("clean.sh", ["nested-bare"])?;
    let repo = gix::open_opts(&fixture, gix::open::Options::isolated())?;
    let outcome = repositories(repo.clean()).dry_run(["bare/"])?;
    let entry = outcome
        .entries()
        .next()
        .expect("a selected bare repository is a candidate");
    assert_eq!(entry.rela_path, "bare", "its worktree-relative path is retained");
    assert_eq!(
        entry.disk_kind,
        Some(Kind::Repository),
        "a bare repository requires repository removal"
    );
    assert_eq!(outcome.entries().count(), 1, "the repository is a single candidate");
    assert!(
        candidates(&fixture, &["bare/config"], repositories)?.is_empty(),
        "a pathspec aimed inside a bare repository cannot select its internals"
    );
    Ok(())
}

#[test]
fn repository_cleanup_respects_ignored_descendants() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only_with_args("clean.sh", ["repository-ignored-descendants"])?;
    for (pattern, ignored, precious, expected) in [
        ("artifacts/artifact/", false, false, &[][..]),
        ("artifacts/artifact/", false, true, &["artifacts/artifact/"][..]),
        ("artifacts/", true, false, &["artifacts/cache/"][..]),
        ("artifacts/", false, true, &["artifacts/artifact/"][..]),
        (
            "artifacts/",
            true,
            true,
            &["artifacts/artifact/", "artifacts/cache/", "artifacts/ignored/"][..],
        ),
    ] {
        let repo = gix::open_opts(
            &fixture,
            gix::open::Options::isolated().config_overrides(["gitoxide.parsePrecious=true"]),
        )?;
        assert_eq!(
            candidates_in(repo, &[pattern], |clean| clean
                .ignored(ignored)
                .precious(precious)
                .directories(true)
                .repositories(true))?,
            expected,
            "opaque candidates for {pattern:?} must respect -x ({ignored}) and -p ({precious})"
        );
    }
    Ok(())
}

#[test]
fn cleanup_protects_the_active_git_directory() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only("clean-separate-git-dir.sh")?;
    for repositories in [false, true] {
        for pathspec in ["container/.metadata/", "container/.metadata/objects/"] {
            assert!(
                candidates(&fixture, &[pathspec], |clean| clean
                    .directories(true)
                    .repositories(repositories))?
                .is_empty(),
                "cleanup must prune the active Git directory when selecting {pathspec}"
            );
        }
        assert_eq!(
            candidates(&fixture, &["container/"], |clean| clean
                .directories(true)
                .repositories(repositories))?,
            ["container/trash"],
            "cleanup must keep any ancestor of the Git directory while offering its untracked siblings"
        );
        assert!(
            candidates(&fixture.join("opaque"), &["container/"], |clean| clean
                .directories(true)
                .repositories(repositories))?
            .is_empty(),
            "cleanup must protect the Git directory when a repository ancestor is opaque"
        );
        if fixture.join("container/.METADATA").is_dir() {
            assert!(
                candidates(&fixture, &["container/.METADATA/"], |clean| clean
                    .directories(true)
                    .repositories(repositories))?
                .is_empty(),
                "cleanup must recognize the Git directory under a filesystem alias"
            );
        }
    }
    let expected = std::fs::read_to_string(fixture.join("meta/clean-worktree"))?;
    assert_eq!(
        candidates(&fixture.join("meta/work"), &[], |clean| clean)?,
        git_candidates(&expected),
        "cleanup matches Git when the checkout is below its separate Git directory"
    );
    Ok(())
}

#[test]
fn cleanup_protects_an_alternate_index_and_its_existing_lock_in_an_ignored_directory() -> TestResult {
    let fixture = scripted_fixture_writable_with_args("discard.sh", ["alternate-index"], Creation::CopyFromReadOnly)?;
    let root = fixture.path();
    let repo = gix::open_opts(root, gix::open::Options::isolated())?;
    let index_path = repo.index_path();
    let index = std::fs::read(&index_path)?;
    let lock = root.join("scratch/metadata/alternate.index.lock");
    std::fs::write(&lock, b"active lock")?;
    std::fs::write(repo.git_dir().join("info/exclude"), b"/scratch/\n")?;

    let clean = repo
        .clean()
        .ignored(true)
        .directories(true)
        .repositories(true)
        .whole_ignored_directories(true);
    for outcome in [clean.dry_run(["scratch/"])?, clean.execute(["scratch/"])?] {
        assert_eq!(
            outcome
                .entries()
                .map(|entry| entry.rela_path.as_bstr())
                .collect::<Vec<_>>(),
            ["scratch/metadata/drop"],
            "the selected untracked sibling is the only candidate"
        );
    }
    assert_eq!(
        std::fs::read(index_path)?,
        index,
        "the active index is retained byte for byte"
    );
    assert_eq!(std::fs::read(lock)?, b"active lock", "cleanup retains the lock");
    assert!(
        !root.join("scratch/metadata/drop").try_exists()?,
        "cleanup removes the untracked sibling"
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn cleanup_protects_the_symlinks_that_reach_the_active_index() -> TestResult {
    let fixture = scripted_fixture_writable_with_args("discard.sh", ["alternate-index"], Creation::CopyFromReadOnly)?;
    let root = fixture.path();
    let aliases = root.join("aliases");
    std::fs::create_dir(&aliases)?;
    std::os::unix::fs::symlink("next", aliases.join("index"))?;
    std::os::unix::fs::symlink("../scratch/metadata/alternate.index", aliases.join("next"))?;
    let repo = gix::open_opts(
        root,
        gix::open::Options::isolated().config_overrides(["gitoxide.core.indexFile=../aliases/index"]),
    )?;
    let original = std::fs::read(repo.index_path())?;

    repo.clean().execute(["scratch/", "aliases/"])?;

    assert_eq!(
        std::fs::read(repo.index_path())?,
        original,
        "cleanup preserves the links and their target"
    );
    assert!(
        !root.join("scratch/metadata/drop").try_exists()?,
        "cleanup removes the untracked sibling"
    );
    Ok(())
}

#[test]
fn cleanup_protects_the_index_under_an_alternate_spelling_of_its_ancestor() -> TestResult {
    let fixture = scripted_fixture_writable_with_args("discard.sh", ["alternate-index"], Creation::CopyFromReadOnly)?;
    let root = fixture.path();
    if !root.join("SCRATCH").is_dir() {
        return Ok(());
    }
    let repo = gix::open_opts(
        root,
        gix::open::Options::isolated().config_overrides(["core.ignoreCase=false"]),
    )?;
    let original = std::fs::read(repo.index_path())?;

    repo.clean().execute(["SCRATCH/"])?;

    assert_eq!(
        std::fs::read(repo.index_path())?,
        original,
        "cleanup protects the on-disk index path"
    );
    assert!(
        !root.join("scratch/metadata/drop").try_exists()?,
        "cleanup removes the untracked sibling"
    );
    Ok(())
}

#[test]
fn cleanup_preserves_the_current_directory_inside_an_opaque_repository() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let fixture = gix_testtools::scripted_fixture_read_only_with_args("clean.sh", ["nested-bare"])?;
    for cwd in ["bare", "bare/objects"] {
        let _cwd = gix_testtools::set_current_dir(fixture.join(cwd))?;
        assert!(
            candidates(&fixture, &[":(top)bare/"], |clean| clean
                .directories(true)
                .repositories(true))?
            .is_empty(),
            "an opaque cleanup candidate must not contain the current directory {cwd:?}"
        );
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn special_files_prevent_directory_cleanup() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only_with_args("clean.sh", ["special"])?;
    assert_eq!(
        candidates(&fixture, &["dir/"], |clean| clean)?,
        ["dir/file"],
        "cleanup preserves the FIFO even when its parent is selected"
    );
    assert_eq!(
        candidates(&fixture, &[], |clean| clean.directories(true).ignored(true))?,
        ["dir/file", "ignored/file"],
        "ignored directories must also preserve special files without a pathspec"
    );
    assert!(
        candidates(&fixture, &["ignored/repo/"], |clean| clean
            .directories(true)
            .repositories(true)
            .ignored(true)
            .precious(true))?
        .is_empty(),
        "a special file is protected even within an otherwise selected opaque repository"
    );
    Ok(())
}

#[test]
fn cleanup_protects_linked_worktrees_inside_opaque_repositories() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only_with_args("clean.sh", ["linked-worktree"])?;
    assert!(
        candidates(&fixture, &["enclosing-repository/"], |clean| clean.repositories(true))?.is_empty(),
        "a checkout registered by this repository stays protected inside an opaque candidate"
    );
    Ok(())
}

#[test]
fn cleanup_protects_the_main_worktree_inside_a_linked_checkout() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only_with_args("clean.sh", ["nested-main-worktree"])?;
    assert_eq!(
        candidates(&fixture.join("linked"), &[], |clean| clean
            .directories(true)
            .repositories(true))?,
        ["trash"],
        "cleanup protects the main checkout but still finds untracked files in the linked checkout"
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn cleanup_protects_the_resolved_location_of_linked_worktrees() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only_with_args("clean.sh", ["linked-worktree-alias"])?;
    assert_eq!(
        std::fs::read_to_string(fixture.join(".git/linked-alias-baseline"))?,
        "true\n",
        "Git recognizes the linked checkout through the registered symlink"
    );
    assert!(
        candidates(&fixture, &["enclosing-repository/"], |clean| clean.repositories(true))?.is_empty(),
        "the actual containment of a linked checkout protects its enclosing repository"
    );
    Ok(())
}

mod execute {
    use std::{cell::Cell, fs, path::Path};

    use gix::{
        Repository,
        clean::Skip,
        dir::entry::{Kind, Property, Status},
        error::ResultExt,
    };
    use gix_testtools::{Creation, TestResult, tempfile::TempDir};

    fn writable_fixture() -> TestResult<TempDir> {
        Ok(gix_testtools::scripted_fixture_writable_with_args(
            "clean.sh",
            ["execute"],
            Creation::CopyFromReadOnly,
        )?)
    }

    fn open(path: &Path) -> gix::Result<Repository> {
        gix::open_opts(
            path,
            gix::open::Options::isolated().config_overrides(["gitoxide.parsePrecious=true"]),
        )
    }

    #[test]
    fn reports_the_same_selection_in_preview_and_execution() -> TestResult {
        let fixture = writable_fixture()?;
        let root = fixture.path();
        let repo = open(root)?;
        let clean = repo.clean().ignored(true);
        let patterns = [":(exclude)selected/keep"];
        let preview = clean.dry_run(patterns)?;
        assert!(!preview.executed(), "a dry run reports its preview status");
        let entries: Vec<_> = preview
            .entries()
            .map(|entry| {
                (
                    entry.rela_path.to_string(),
                    entry.disk_kind,
                    entry.status,
                    entry.property,
                )
            })
            .collect();
        assert_eq!(
            entries,
            [
                ("a-candidate".into(), Some(Kind::File), Status::Untracked, None),
                (
                    "empty".into(),
                    Some(Kind::Directory),
                    Status::Untracked,
                    Some(Property::EmptyDirectory)
                ),
                (
                    "ignored".into(),
                    Some(Kind::File),
                    Status::Ignored(gix::ignore::Kind::Expendable),
                    None
                ),
                ("loose".into(), Some(Kind::Directory), Status::Untracked, None),
                ("selected/drop".into(), Some(Kind::File), Status::Untracked, None),
                ("z-candidate".into(), Some(Kind::File), Status::Untracked, None),
            ],
            "cleanup selects files, empty directories, collapsed directories and selected ignored entries"
        );
        for (path, _, _, _) in &entries {
            assert!(root.join(path).exists(), "previewing must leave {path} on disk");
        }
        assert!(
            preview.items().iter().any(|item| item.entry.rela_path == "nested"
                && item.skip
                    == Some(Skip::MissingOptions {
                        ignored: None,
                        directories: false,
                        repositories: true,
                    })),
            "the outcome explains why a nested repository is kept"
        );

        let outcome = clean.execute(patterns)?;
        assert!(outcome.executed(), "successful execution reports its status");
        assert_eq!(
            outcome.items(),
            preview.items(),
            "both operations report the same selection"
        );
        for (path, _, _, _) in &entries {
            assert!(!root.join(path).exists(), "execution removes {path}");
        }
        for path in [
            ".git/HEAD",
            "tracked",
            ".gitignore",
            "precious",
            "nested/local",
            "selected/keep",
        ] {
            assert!(root.join(path).is_file(), "execution preserves {path}");
        }

        let outcome = repo
            .clean()
            .precious(true)
            .repositories(true)
            .execute(["nested/", "precious"])?;
        assert_eq!(
            outcome.entries().map(|entry| entry.disk_kind).collect::<Vec<_>>(),
            [Some(Kind::Repository), Some(Kind::File)],
            "explicit options admit nested repositories and precious files"
        );
        assert!(
            !root.join("nested").exists(),
            "execution removes the nested repository recursively"
        );
        assert!(
            !root.join("precious").exists(),
            "execution removes the opted-in precious file"
        );

        let empty = repo.clean().execute(["absent"])?;
        assert!(
            empty.entries().next().is_none(),
            "an unmatched pathspec selects no removals"
        );
        assert!(empty.executed(), "execution can succeed with no removals");
        assert!(
            root.join("selected/keep").is_file(),
            "an unmatched pathspec leaves untracked files on disk"
        );
        Ok(())
    }

    #[test]
    fn rejects_bare_repositories() -> TestResult {
        let root = gix_testtools::scripted_fixture_read_only_with_args("clean.sh", ["bare"])?;
        let repo = open(&root)?;
        let err = repo
            .clean()
            .dry_run(None::<&str>)
            .expect_err("cleanup needs a worktree");
        assert!(err.is_unsupported(), "bare cleanup reports an unsupported operation");
        Ok(())
    }

    #[test]
    fn execute_selects_entries_using_the_current_index_and_ignore_rules() -> TestResult {
        let fixture = writable_fixture()?;
        let root = fixture.path();
        let repo = open(root)?;
        let clean = repo.clean();
        let patterns = ["a-candidate", "z-candidate", "loose/"];
        let preview = clean.dry_run(patterns)?;
        assert_eq!(
            preview
                .entries()
                .map(|entry| entry.rela_path.to_string())
                .collect::<Vec<_>>(),
            ["a-candidate", "loose", "z-candidate"],
            "the preview selects both files and the whole directory"
        );
        gix_testtools::git(root, "add z-candidate")?;
        fs::write(root.join("loose/sub/.gitignore"), "file\n")?;
        clean.execute(patterns)?;
        assert!(!root.join("a-candidate").exists(), "the eligible file is removed");
        assert!(root.join("z-candidate").is_file(), "the newly tracked file survives");
        assert!(
            root.join("loose/sub/file").is_file(),
            "the newly ignored descendant survives"
        );
        Ok(())
    }

    #[test]
    fn execute_protects_linked_worktrees_created_after_a_preview() -> TestResult {
        let fixture = writable_fixture()?;
        let root = fixture.path();
        let repo = open(root)?;
        let clean = repo.clean().repositories(true);
        let preview = clean.dry_run(["loose/"])?;
        assert!(
            preview.entries().any(|entry| entry.rela_path == "loose"),
            "the parent begins as a directory candidate"
        );

        gix_testtools::git(root, "worktree add -qb cleanup-linked loose/linked")?;
        let outcome = clean.execute(["loose/"])?;
        assert!(
            outcome.entries().all(|entry| entry.rela_path != "loose"),
            "the new linked worktree protects its parent"
        );
        assert!(
            root.join("loose/linked/.git").is_file(),
            "the checkout's Git file survives"
        );
        assert!(
            !root.join("loose/sub/file").exists(),
            "execution can still remove eligible siblings"
        );
        Ok(())
    }

    #[test]
    fn cancellation_and_callback_errors_stop_execution() -> TestResult {
        let fixture = writable_fixture()?;
        let root = fixture.path();
        let repo = open(root)?;
        let interrupted = Cell::new(true);
        let check = || interrupted.get();
        let clean = repo.clean().should_interrupt(&check);
        let patterns = ["a-candidate", "z-candidate"];
        let err = clean.dry_run(patterns).expect_err("the walk must stop when cancelled");
        assert!(err.is_cancelled(), "the walk reports caller cancellation");

        interrupted.set(false);
        let err = clean
            .execute_with(patterns, |item| {
                if item.entry.rela_path == "z-candidate" {
                    interrupted.set(true);
                }
                Ok(())
            })
            .expect_err("cancellation must stop execution between removals");
        assert!(err.is_cancelled(), "execution reports caller cancellation");
        assert!(
            !root.join("a-candidate").exists(),
            "completed removals remain in effect"
        );
        assert!(
            root.join("z-candidate").is_file(),
            "the next candidate survives cancellation"
        );

        interrupted.set(false);
        let err = clean
            .execute_with(patterns, |_| {
                Err(gix::Error::from_error(std::io::Error::other("display failed")))
            })
            .expect_err("callback failure must stop execution before removal");
        assert_eq!(err.to_string(), "display failed", "the callback error is propagated");
        assert!(
            root.join("z-candidate").is_file(),
            "a candidate survives if its callback failed"
        );
        clean.execute(patterns)?;
        Ok(())
    }

    #[test]
    fn preserves_the_current_directory_during_selection_and_execution() -> TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let fixture = writable_fixture()?;
        let root = fixture.path();
        let repo = open(root)?;
        let mut _cwd = None;
        let err = repo
            .clean()
            .execute_with(["empty/"], |item| {
                if item.skip.is_none() {
                    _cwd = Some(gix_testtools::set_current_dir(root.join("empty")).or_error()?);
                }
                Ok(())
            })
            .expect_err("execution must preserve the new current directory");
        assert!(
            err.to_string().contains("contains the current working directory"),
            "the deletion-time check detects the new current directory"
        );
        assert!(root.join("empty").is_dir(), "the current working directory survives");

        let repo = open(root)?;
        let outcome = repo.clean().execute([":"])?;
        assert!(
            outcome.entries().next().is_none(),
            "the current directory isn't a removal candidate"
        );
        assert!(
            outcome
                .items()
                .iter()
                .any(|item| item.entry.rela_path == "empty" && item.skip == Some(Skip::CurrentDirectory)),
            "the outcome records that the empty current directory is protected"
        );
        assert!(
            root.join("empty").is_dir(),
            "cleanup preserves the empty current directory"
        );
        Ok(())
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn removes_symlinks_without_following_links() -> TestResult {
        #[cfg(unix)]
        use std::os::unix::fs::{symlink as symlink_dir, symlink as symlink_file};
        #[cfg(windows)]
        use std::os::windows::fs::{symlink_dir, symlink_file};

        let fixture = writable_fixture()?;
        let root = fixture.path();
        if !gix_fs::Capabilities::probe_symlink(root)? {
            return Ok(());
        }
        let outside = gix_testtools::tempfile::tempdir()?;
        let repo = open(root)?;
        fs::write(outside.path().join("file"), "preserved")?;
        symlink_dir(outside.path(), root.join("link"))?;
        symlink_file("missing", root.join("dangling"))?;
        let outcome = repo.clean().execute(["link", "dangling"])?;
        assert_eq!(
            outcome.entries().map(|entry| entry.disk_kind).collect::<Vec<_>>(),
            [Some(Kind::Symlink), Some(Kind::Symlink)],
            "the outcome records the symlink types"
        );
        assert!(!root.join("link").is_symlink(), "the directory link is removed");
        assert!(!root.join("dangling").is_symlink(), "the dangling link is removed");
        assert_eq!(
            fs::read_to_string(outside.path().join("file"))?,
            "preserved",
            "the symlink target is untouched"
        );

        let err = repo
            .clean()
            .execute_with(["loose/sub/file"], |item| {
                if item.skip.is_none() {
                    fs::rename(root.join("loose/sub"), root.join("loose/moved")).or_error()?;
                    symlink_dir(outside.path(), root.join("loose/sub")).or_error()?;
                }
                Ok(())
            })
            .expect_err("execution must stop if an ancestor becomes a symlink");
        assert!(
            err.to_string().contains("contains a symbolic link"),
            "the deletion-time check detects the replacement link"
        );
        assert!(
            outside.path().join("file").is_file(),
            "execution cannot follow the replacement link"
        );
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn preserves_non_utf8_paths_through_execution() -> TestResult {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

        let fixture = writable_fixture()?;
        let filename = b"non-utf8-\xff";
        let path = fixture.path().join(OsStr::from_bytes(filename));
        fs::write(&path, "untracked")?;
        let repo = open(fixture.path())?;
        let outcome = repo.clean().execute([filename.as_slice()])?;
        assert_eq!(
            outcome
                .entries()
                .map(|entry| entry.rela_path.as_slice())
                .collect::<Vec<_>>(),
            [filename.as_slice()],
            "the outcome preserves the exact path bytes"
        );
        assert!(!path.exists(), "execution removes the byte path");
        Ok(())
    }
}

#[cfg(feature = "worktree-mutation")]
mod worktree_api {
    use std::{fs, sync::atomic::AtomicBool};

    use gix::{bstr::BString, worktree::clean::Options};
    use gix_testtools::TestResult;

    fn paths(entries: Vec<gix::dir::Entry>) -> Vec<BString> {
        entries.into_iter().map(|entry| entry.rela_path).collect()
    }

    #[test]
    fn unborn_repositories_need_no_index_and_bare_repositories_are_rejected() -> TestResult {
        let (repo, _tmp) = crate::util::repo_rw("make_empty_repo.sh")?;
        let workdir = repo.workdir().expect("non-bare");
        fs::write(workdir.join("untracked"), b"remove")?;
        let removed = repo.clean_worktree(
            Vec::<BString>::new(),
            &AtomicBool::new(false),
            Options {
                dry_run: false,
                ..Default::default()
            },
        )?;
        assert_eq!(
            paths(removed),
            vec![BString::from("untracked")],
            "an unborn repository can clean before its first index write"
        );
        assert!(!repo.index_path().exists(), "clean never creates an absent index");
        assert!(workdir.is_dir(), "clean preserves the worktree root");
        let fixture = gix_testtools::scripted_fixture_read_only("make_clean_worktree.sh")?;
        let bare = gix::open_opts(fixture.join("protected/bare"), crate::restricted())?;
        assert!(
            bare.clean_worktree(Vec::<BString>::new(), &AtomicBool::new(false), Options::default())
                .is_err(),
            "bare repositories have no cleanable worktree"
        );
        Ok(())
    }

    #[test]
    fn dry_run_and_deletion_match_git_clean() -> TestResult {
        for ignored in [false, true] {
            for directories in [false, true] {
                let fixture = gix_testtools::scripted_fixture_writable("make_clean_worktree.sh")?;
                let path = fixture.path().join("simple");
                #[cfg(unix)]
                let _sockets = {
                    fs::create_dir(path.join("special-dir"))?;
                    [
                        std::os::unix::net::UnixListener::bind(path.join("special-file"))?,
                        std::os::unix::net::UnixListener::bind(path.join("special-dir/socket"))?,
                    ]
                };
                let repo = gix::open_opts(&path, crate::restricted())?;
                let before = fs::read(repo.index_path())?;
                let git = gix_testtools::git_command(&path)
                    .args(["clean", if directories { "-nd" } else { "-n" }])
                    .args(ignored.then_some("-x"))
                    .output()?;
                assert!(git.status.success(), "Git provides the clean reference result");
                let mut expected: Vec<BString> = String::from_utf8(git.stdout)?
                    .lines()
                    .map(|line| {
                        line.strip_prefix("Would remove ")
                            .expect("Git dry-run output")
                            .trim_end_matches('/')
                            .into()
                    })
                    .filter(|path: &BString| path != "special-dir")
                    .collect();
                expected.sort();
                let options = Options {
                    ignored,
                    directories,
                    ..Default::default()
                };
                let preview = repo.clean_worktree(Vec::<BString>::new(), &AtomicBool::new(false), options)?;
                assert_eq!(paths(preview.clone()), expected, "dry-run candidates match Git's flags");
                assert!(path.join("untracked").exists(), "dry-run leaves candidates intact");
                let deleted = repo.clean_worktree(
                    Vec::<BString>::new(),
                    &AtomicBool::new(false),
                    Options {
                        dry_run: false,
                        ..options
                    },
                )?;
                assert_eq!(
                    paths(deleted),
                    expected,
                    "execution deletes the same candidates as dry-run"
                );
                for entry in preview {
                    assert!(
                        !path.join(gix::path::from_bstr(entry.rela_path)?).exists(),
                        "each reported path was removed"
                    );
                }
                assert_eq!(fs::read(repo.index_path())?, before, "clean never changes the index");
                assert!(path.join("tracked-dir/tracked").exists(), "tracked contents survive");
                #[cfg(unix)]
                assert!(
                    path.join("special-file").exists() && path.join("special-dir/socket").exists(),
                    "cleanup preserves special files even inside an untracked directory"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn explicit_paths_enable_directories_and_obey_exclusions() -> TestResult {
        let fixture = gix_testtools::scripted_fixture_writable("make_clean_worktree.sh")?;
        let path = fixture.path().join("simple");
        let repo = gix::open_opts(&path, crate::restricted())?;
        let patterns = [
            BString::from("untracked-dir"),
            BString::from("tracked-dir"),
            BString::from(":(exclude)tracked-dir"),
        ];
        let removed = repo.clean_worktree(
            patterns,
            &AtomicBool::new(false),
            Options {
                dry_run: false,
                ..Default::default()
            },
        )?;
        assert_eq!(
            paths(removed),
            vec![BString::from("untracked-dir")],
            "explicit pathspecs imply directory cleaning like Git"
        );
        assert!(path.join("tracked-dir/untracked").exists(), "excluded paths survive");
        assert!(path.join("untracked").exists(), "unmatched paths survive");
        assert!(
            repo.clean_worktree(
                [BString::from("../outside")],
                &AtomicBool::new(false),
                Options::default()
            )
            .is_err(),
            "pathspecs cannot escape the worktree"
        );
        Ok(())
    }

    #[test]
    fn repositories_precious_paths_and_tracked_typechanges_survive() -> TestResult {
        let fixture = gix_testtools::scripted_fixture_writable("make_clean_worktree.sh")?;
        let path = fixture.path().join("protected");
        let repo = gix::open_opts(&path, crate::restricted())?;
        let removed = paths(repo.clean_worktree(
            Vec::<BString>::new(),
            &AtomicBool::new(false),
            Options {
                dry_run: false,
                ignored: true,
                directories: true,
            },
        )?);
        for name in ["untracked", "ignored/trash", "precious-dir/trash", "outer/trash"] {
            assert!(
                removed.contains(&BString::from(name)),
                "ordinary candidates are removed: {name}"
            );
        }
        for name in [
            "nested/.git",
            "bare/HEAD",
            "ignored/nested/.git",
            "ignored/bare/HEAD",
            "ignored/linked/.git",
            "precious",
            "precious-dir/keep",
            "tracked-file/child",
            "outer/tracked/child",
            "tracked-dir",
        ] {
            assert!(
                path.join(name).exists(),
                "protected data survives, including inside ignored directories: {name}"
            );
        }
        assert_eq!(
            fs::read(fixture.path().join("outside/sentinel"))?,
            b"outside\n",
            "symlink targets outside the worktree survive"
        );
        #[cfg(unix)]
        assert!(
            fs::symlink_metadata(path.join("outside-link")).is_err(),
            "an untracked symlink itself is removed"
        );
        Ok(())
    }

    #[test]
    fn cancellation_and_index_lock_precede_any_deletion() -> TestResult {
        let fixture = gix_testtools::scripted_fixture_writable("make_clean_worktree.sh")?;
        let path = fixture.path().join("simple");
        let repo = gix::open_opts(&path, crate::restricted())?;
        let options = Options {
            dry_run: false,
            directories: true,
            ..Default::default()
        };
        assert!(
            repo.clean_worktree(Vec::<BString>::new(), &AtomicBool::new(true), options)
                .is_err(),
            "cancellation is an error before any mutation"
        );
        fs::write(repo.index_path().with_extension("lock"), b"held")?;
        assert!(
            repo.clean_worktree(Vec::<BString>::new(), &AtomicBool::new(false), options)
                .is_err(),
            "another writer's index lock prevents deletion"
        );
        assert!(
            !repo
                .clean_worktree(Vec::<BString>::new(), &AtomicBool::new(false), Options::default())?
                .is_empty(),
            "dry-run does not need the index lock"
        );
        assert!(
            path.join("untracked").exists(),
            "blocked operations leave the worktree intact"
        );
        assert_eq!(
            fs::read(repo.index_path().with_extension("lock"))?,
            b"held",
            "another writer's lock is untouched"
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_index_uses_the_target_lock() -> TestResult {
        let fixture = gix_testtools::scripted_fixture_writable("make_clean_worktree.sh")?;
        let repo = gix::open_opts(fixture.path().join("simple"), crate::restricted())?;
        let index = repo.index_path();
        let target = index.with_file_name("other-index");
        fs::rename(&index, &target)?;
        std::os::unix::fs::symlink("other-index", &index)?;
        fs::write(target.with_extension("lock"), b"held")?;
        let options = Options {
            dry_run: false,
            directories: true,
            ..Default::default()
        };
        assert!(
            repo.clean_worktree(Vec::<BString>::new(), &AtomicBool::new(false), options)
                .is_err(),
            "a writer locking a symlinked index target prevents cleaning"
        );
        assert!(
            repo.workdir().expect("non-bare").join("untracked").exists(),
            "a symlinked index lock protects the worktree before deletion"
        );
        assert_eq!(
            fs::read(target.with_extension("lock"))?,
            b"held",
            "the writer's target lock stays intact"
        );
        Ok(())
    }

    #[test]
    fn current_directory_prefix_and_empty_directory_are_preserved() -> TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let fixture = gix_testtools::scripted_fixture_writable("make_clean_worktree.sh")?;
        let path = fixture.path().join("simple").canonicalize()?;
        let _cwd = gix_testtools::set_current_dir(path.join("tracked-dir"))?;
        let repo = gix::open_opts(&path, crate::restricted())?;
        let removed = repo.clean_worktree(
            Vec::<BString>::new(),
            &AtomicBool::new(false),
            Options {
                dry_run: false,
                directories: true,
                ..Default::default()
            },
        )?;
        assert_eq!(
            paths(removed),
            vec![BString::from("tracked-dir/untracked")],
            "empty pathspecs apply to the repository prefix"
        );
        assert!(path.join("untracked").exists(), "paths outside the prefix survive");
        drop(_cwd);
        let _cwd = gix_testtools::set_current_dir(path.join("empty-dir"))?;
        let repo = gix::open_opts(&path, crate::restricted())?;
        assert!(
            repo.clean_worktree(
                Vec::<BString>::new(),
                &AtomicBool::new(false),
                Options {
                    dry_run: false,
                    directories: true,
                    ..Default::default()
                }
            )?
            .is_empty(),
            "the empty current directory is not a deletion candidate"
        );
        assert!(path.join("empty-dir").is_dir(), "the current directory survives");
        Ok(())
    }
}
