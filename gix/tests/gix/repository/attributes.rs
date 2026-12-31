use gix_testtools::TestResult;

use crate::util::named_repo;

#[test]
fn global_paths_include_missing_files_without_loading_them() -> TestResult {
    let mut repo = named_repo("make_basic_repo.sh")?;
    assert!(
        repo.attribute_global_paths()?.is_empty(),
        "isolated repositories select no external attribute files by default"
    );
    repo.config_snapshot_mut().set_value(
        &gix::config::tree::Core::ATTRIBUTES_FILE,
        "definitely-missing-attributes",
    )?;
    let expected = repo
        .current_dir()
        .join(repo.workdir().expect("non-bare"))
        .join("definitely-missing-attributes");
    assert!(!expected.exists(), "the selected file is absent");
    assert_eq!(
        repo.attribute_global_paths()?,
        vec![expected],
        "relative configured paths resolve against the worktree root, even when absent"
    );
    let index = repo.index_or_empty()?;
    repo.attributes_only(
        &index,
        gix_worktree::stack::state::attributes::Source::WorktreeThenIdMapping,
    )
    .expect("loading global attributes ignores missing files, even though path selection includes them");
    Ok(())
}

#[test]
fn global_paths_preserve_strict_and_lenient_configuration_handling() -> TestResult {
    let mut repo = named_repo("make_basic_repo.sh")?;
    repo.config_snapshot_mut()
        .set_value(&gix::config::tree::Core::ATTRIBUTES_FILE, "")?;
    assert!(
        repo.attribute_global_paths()?.is_empty(),
        "lenient configuration ignores an empty attribute path"
    );
    repo.reload_with(|options| options.strict_config(true))?;
    repo.config_snapshot_mut()
        .set_value(&gix::config::tree::Core::ATTRIBUTES_FILE, "")?;
    assert!(
        repo.attribute_global_paths().is_err(),
        "strict configuration retains invalid attribute path errors"
    );
    Ok(())
}

#[test]
fn only_worktree_pattern_sources_keep_the_original_root_after_changing_directory() -> TestResult {
    use gix_worktree::stack::state::{attributes, ignore};
    use std::path::Path;

    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let root = gix_testtools::scripted_fixture_read_only("make_relative_pattern_files.sh")?.canonicalize()?;
    let _cwd = gix_testtools::set_current_dir(root.join("sub"))?;
    let repo = gix::open_opts("..", crate::restricted())?;
    let index = repo.index_or_empty()?;
    let _changed = gix_testtools::set_current_dir(&root)?;
    let mut stack = repo.attributes(
        &index,
        attributes::Source::WorktreeThenIdMapping,
        ignore::Source::WorktreeThenIdMappingIfNotSkipped,
        None,
    )?;
    assert!(stack.base().is_absolute(), "I/O uses the captured absolute root");
    let mut out = stack.selected_attribute_matches(["mine"]);
    for (path, expected) in [
        ("sub/local", Path::new("..").join(".gitattributes")),
        ("sub/file", stack.base().join(".my-attributes")),
    ] {
        stack.at_entry(path, None)?.matching_attributes(&mut out);
        let matched = out.iter_selected().next().expect("one selected attribute");
        assert_eq!(
            matched.location.source,
            Some(expected.as_path()),
            "attribute source for {path}"
        );
    }
    for (path, expected) in [
        ("sub/local", Path::new("..").join(".gitignore")),
        ("sub/secret", stack.base().join(".my-ignore")),
    ] {
        let platform = stack.at_entry(path, None)?;
        let matched = platform.matching_exclude_pattern().expect("fixture excludes this path");
        assert_eq!(matched.source, Some(expected.as_path()), "ignore source for {path}");
    }
    Ok(())
}

#[test]
fn relative_core_attributes_file_resolves_against_the_worktree_root() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let root = gix_testtools::scripted_fixture_read_only("make_relative_pattern_files.sh")?.canonicalize()?;
    let git_baseline = std::fs::read_to_string(root.join(".git/check-attr.baseline"))?;
    assert_eq!(
        git_baseline.trim(),
        "../sub/file: mine: set",
        "Git, invoked from `sub/`, reads the relative `core.attributesFile` from the worktree root"
    );

    let _cwd = gix_testtools::set_current_dir(root.join("sub"))?;
    let repo = gix::open_opts(&root, crate::restricted())?;
    assert_eq!(
        repo.current_dir(),
        root.join("sub"),
        "the repository is opened from a subdirectory"
    );
    assert_eq!(
        repo.attribute_global_paths()?,
        vec![root.join(".my-attributes")],
        "relative configured paths resolve against the worktree root"
    );
    let index = repo.index_or_empty()?;
    let mut attributes = repo.attributes_only(
        &index,
        gix_worktree::stack::state::attributes::Source::WorktreeThenIdMapping,
    )?;
    let mut outcome = attributes.selected_attribute_matches(["mine"]);
    assert!(
        attributes
            .at_entry("sub/file", Some(gix::index::entry::Mode::FILE))?
            .matching_attributes(&mut outcome),
        "like Git, the relative `core.attributesFile` is found in the worktree root, not the current directory"
    );
    Ok(())
}
