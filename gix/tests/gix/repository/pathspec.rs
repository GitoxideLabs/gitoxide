use gix::{
    bstr::ByteSlice,
    config::tree::{Core, gitoxide},
    pathspec::Options,
};
use gix_testtools::TestResult;
use gix_worktree::stack::state::attributes::Source;

use crate::util::named_repo;

#[test]
fn defaults_are_taken_from_repo_config() -> TestResult {
    let mut repo = named_repo("make_basic_repo.sh")?;
    repo.config_snapshot_mut()
        .set_value(&gitoxide::Pathspec::ICASE, "true")?;
    let mut pathspec = repo.pathspec(
        [
            "hi",
            ":!hip",
            gix::path::to_unix_separators_on_windows(gix::path::into_bstr(
                repo.workdir().expect("present").join("for-normalization"),
            )?)
            .to_str_lossy()
            .as_ref(),
        ],
        &**repo.index()?,
        Source::WorktreeThenIdMapping.adjust_for_bare(repo.is_bare()),
        Options::default(),
    )?;
    assert!(pathspec.is_included("hi", Some(false))?);
    assert!(!pathspec.is_included("ho", Some(false))?);
    assert!(!pathspec.is_included("hip", Some(false))?);
    assert!(
        pathspec
            .pattern_matching_relative_path("hip", Some(false))?
            .expect("match")
            .is_excluded()
    );

    assert!(
        pathspec.is_included("HI", Some(false))?,
        "icase is enabled, so filesystem doesn't matter"
    );
    Ok(())
}

#[test]
fn filesystem_case_folding_is_opt_in() -> TestResult {
    let mut repo = named_repo("make_basic_repo.sh")?;
    repo.config_snapshot_mut().set_value(&Core::IGNORE_CASE, "true")?;
    let index = repo.index()?;
    let inheriting = Options {
        inherit_ignore_case: true,
        ..Default::default()
    };
    for (options, expected) in [(Options::default(), false), (inheriting, true)] {
        let mut pathspec = repo.pathspec(["hi"], &index, Source::WorktreeThenIdMapping, options)?;
        assert_eq!(
            pathspec.is_included("HI", Some(false))?,
            expected,
            "core.ignoreCase only affects matching when enabled by the caller"
        );
    }
    Ok(())
}

#[test]
fn index_entries_with_paths_selects_gitlinks_for_literal_directory_pathspecs() -> TestResult {
    let repo = named_repo("make_tree_path_revspecs.sh")?;
    let index = repo.index()?;
    let mut pathspec = repo.pathspec(["sub/", "file/"], &index, Source::IdMapping, Options::default())?;
    let mut entries = pathspec
        .index_entries_with_paths(&index)
        .expect("the pathspec can match entries in the index");
    let (path, entry) = entries.next().expect("sub/ selects the gitlink without a checkout")?;
    assert_eq!(path, "sub", "the match retains the index pathname");
    assert!(entry.mode.is_submodule(), "the selected entry is a gitlink");
    assert!(entries.next().is_none(), "file/ does not select a regular file");
    Ok(())
}

#[test]
fn implicit_pathspecs_use_the_requested_prefix_scope() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let root = gix_testtools::scripted_fixture_read_only("make_basic_repo.sh")?;
    let _cwd = gix_testtools::set_current_dir(root.join("some"))?;
    let repo = gix::open_opts(root, crate::restricted())?;
    let index = repo.index()?;
    let scoped = Options {
        empty_patterns_match_prefix: true,
        ..Default::default()
    };
    for (options, spec, outside_matches) in [
        (scoped, ":(exclude)keep", false),
        (Options::default(), ":(exclude)keep", true),
        (scoped, ":", false),
        (Options::default(), ":", true),
    ] {
        let mut pathspec = repo.pathspec([spec], &index, Source::WorktreeThenIdMapping, options)?;
        assert!(
            pathspec.is_included("some/remove", Some(false))?,
            "the implicit include covers other paths in the prefix"
        );
        assert_eq!(
            pathspec.is_included("some/keep", Some(false))?,
            spec == ":",
            "exclusions take precedence for {spec:?}"
        );
        assert_eq!(
            pathspec.is_included("outside", Some(false))?,
            outside_matches,
            "the caller chooses the scope of the implicit include for {spec:?}"
        );
    }
    Ok(())
}

#[test]
#[cfg(feature = "dirwalk")]
fn cleanup_keeps_unselected_ignored_directories_opaque() -> TestResult {
    use gix::dir::{
        entry::Status,
        walk::{EmissionMode::CollapseDirectory, IgnoredForDeletion, delegate::Collect},
    };

    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let root = gix_testtools::scripted_fixture_read_only("dirwalk-exclusion-only.sh")?;
    for (cwd, specs, baseline, expected_reads) in [
        ("", &[":(exclude)keep"][..], "clean-root", 2),
        ("sub", &[":(exclude)keep"][..], "clean-sub", 1),
        ("sub", &[":"][..], "clean-sub-nil", 1),
        ("sub", &[":", ":!keep"][..], "clean-sub-mixed-nil", 1),
        ("sub", &["."][..], "clean-sub-dot", 1),
    ] {
        let _cwd = gix_testtools::set_current_dir(root.join(cwd))?;
        let repo = gix::open_opts(&root, crate::restricted())?;
        let index = repo.index()?;
        let options = repo
            .dirwalk_options()?
            .for_deletion(Some(Default::default()))
            .empty_patterns_match_prefix(true)
            .emit_untracked(CollapseDirectory)
            .emit_ignored(Some(CollapseDirectory));
        let mut collected = Collect::default();
        let outcome = repo.dirwalk(&index, specs.iter().copied(), options, &mut collected)?;
        let expected = std::fs::read_to_string(root.join(".git").join(baseline))?;
        let prefix = repo.prefix()?.unwrap_or_else(|| std::path::Path::new(""));
        let actual = collected
            .into_entries_by_path()
            .into_iter()
            .filter(|(entry, _)| entry.status == Status::Untracked)
            .map(|(entry, _)| {
                let path = gix::path::from_bstr(entry.rela_path.as_bstr())?;
                let path = gix::path::relativize_with_prefix(&path, prefix);
                let path = gix::path::to_unix_separators_on_windows(gix::path::into_bstr(path.into_owned())?);
                Ok(format!("Would remove {path}"))
            })
            .collect::<gix::Result<Vec<_>>>()?;
        assert_eq!(
            actual,
            expected.lines().collect::<Vec<_>>(),
            "cleanup candidates for {specs:?} match Git from {cwd:?}"
        );
        assert_eq!(
            outcome.dirwalk.read_dir_calls, expected_reads,
            "cleanup never reads ignored directories outside the deletion scope for {specs:?} from {cwd:?}"
        );

        let outcome = repo.dirwalk(
            &index,
            specs.iter().copied(),
            options.ignored_for_deletion(IgnoredForDeletion::Precious),
            &mut Collect::default(),
        )?;
        assert!(
            outcome.dirwalk.read_dir_calls > expected_reads,
            "precious deletion still checks for nested ignored entries from {cwd:?}"
        );
    }
    Ok(())
}
