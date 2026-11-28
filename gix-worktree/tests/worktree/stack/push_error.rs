use std::{fs, path::Path};

use gix_attributes::StateRef;
use gix_glob::pattern::Case;
use gix_hash::ObjectId;
use gix_object::{Kind::Blob, Write, find::Never};
use gix_worktree::{
    Stack,
    stack::{State, state},
};

fn stack<const N: usize>(root: &Path, state: State, mappings: [(&str, ObjectId); N]) -> Stack {
    Stack::new(
        root,
        state,
        Case::Sensitive,
        Vec::new(),
        mappings
            .into_iter()
            .map(|(path, blob_id)| (path.into(), blob_id))
            .collect(),
    )
}

fn ignore(source: state::ignore::Source) -> state::Ignore {
    state::Ignore::new(Default::default(), Default::default(), None, source, Default::default())
}

fn attributes(root: &Path) -> state::Attributes {
    state::Attributes::new(
        Default::default(),
        Some(root.join("info-attributes")),
        state::attributes::Source::WorktreeThenIdMapping,
        Default::default(),
    )
}

fn value(stack: &mut Stack, path: &str, name: &str, objects: &dyn gix_object::Find) -> std::io::Result<Option<String>> {
    let mut out = stack.attribute_matches();
    stack.at_entry(path, None, objects)?.matching_attributes(&mut out);
    Ok(out
        .iter()
        .find(|m| m.assignment.name.as_str() == name)
        .and_then(|m| match m.assignment.state {
            StateRef::Value(value) => Some(value.as_bstr().to_string()),
            _ => None,
        }))
}

#[test]
fn ignore_matches_remain_balanced_on_failed_descent_and_promotion() -> gix_error::TestResult {
    let root = gix_testtools::tempfile::tempdir()?;
    let parent_only = gix_odb::memory::Proxy::new(Never, gix_testtools::object_hash());
    let parent_blob_id = parent_only.write_buf(Blob, b"bad/\n!inner/\n")?;
    let complete = gix_odb::memory::Proxy::new(&parent_only, gix_testtools::object_hash());
    let child_blob_id = complete.write_buf(Blob, b"# child")?;
    for source in [
        state::ignore::Source::IdMapping,
        state::ignore::Source::WorktreeThenIdMappingIfNotSkipped,
    ] {
        for promote in [false, true] {
            let mut cache = stack(
                root.path(),
                State::IgnoreStack(ignore(source)),
                [
                    ("parent/.gitignore", parent_blob_id),
                    ("parent/bad/.gitignore", child_blob_id),
                ],
            );
            if promote {
                assert!(!cache.at_entry("parent/bad", None, &parent_only)?.is_excluded());
            }
            for _ in 0..2 {
                assert!(cache.at_entry("parent/bad/file", None, &parent_only).is_err());
            }
            assert!(
                cache
                    .at_entry("parent/sibling", None, &parent_only)?
                    .matching_exclude_pattern()
                    .is_none()
            );
            assert!(!cache.at_entry("elsewhere/file", None, &parent_only)?.is_excluded());

            assert!(cache.at_entry("parent/bad/inner/file", None, &complete)?.is_excluded());
            assert!(
                cache
                    .at_entry("parent/inner/file", None, &complete)?
                    .matching_exclude_pattern()
                    .is_some_and(|m| m.pattern.is_negative())
            );
        }
    }
    Ok(())
}

#[test]
fn failed_ignore_read_does_not_publish_attribute_names_or_macros() -> gix_error::TestResult {
    let dir = gix_testtools::tempfile::tempdir()?;
    let root = dir.path();
    let objects = gix_odb::memory::Proxy::new(Never, gix_testtools::object_hash());
    let blob_id = objects.write_buf(Blob, b"# ignore")?;
    for prefix in ["", "parent/child/"] {
        fs::create_dir_all(root.join(prefix))?;
        let attrs = root.join(prefix).join(".gitattributes");
        fs::write(&attrs, "[attr]palette color=stale\n* palette color=stale\n")?;
        fs::write(root.join("info-attributes"), "* info=loaded\n")?;
        let state = State::for_add(attributes(root), ignore(state::ignore::Source::IdMapping));
        let mut cache = stack(root, state, [(&format!("{prefix}.gitignore"), blob_id)]);
        let file = format!("{prefix}file");
        assert!(cache.at_entry(file.as_str(), None, &Never).is_err());
        assert!(!cache.attributes_collection().iter().any(|(name, _)| name == "color"));

        fs::write(&attrs, "* palette\n")?;
        assert_eq!(value(&mut cache, &file, "info", &objects)?.as_deref(), Some("loaded"));
        assert_eq!(value(&mut cache, &file, "color", &objects)?, None);
        fs::remove_file(attrs)?;
    }
    Ok(())
}

#[test]
fn depth_one_failure_keeps_the_successful_root() -> gix_error::TestResult {
    let dir = gix_testtools::tempfile::tempdir()?;
    let root = dir.path();
    fs::write(root.join(".gitattributes"), "* choice=root\n")?;
    fs::write(root.join("info-attributes"), "* choice=info\n")?;
    fs::write(root.join("bad"), "obstruct directory creation")?;
    for state in [
        State::AttributesStack(attributes(root)),
        State::for_add(attributes(root), ignore(Default::default())),
        State::for_checkout(false, Default::default(), attributes(root)),
    ] {
        let mut cache = stack(
            root,
            state,
            [("bad/.gitattributes", ObjectId::null(gix_testtools::object_hash()))],
        );
        for _ in 0..2 {
            assert!(cache.at_entry("bad/file", None, &Never).is_err());
        }
        assert_eq!(
            value(&mut cache, "good/file", "choice", &Never)?.as_deref(),
            Some("info")
        );
    }
    assert!(root.join("good").is_dir());

    // Directory creation can succeed before reading its attributes fails. Retry in that directory.
    let objects = gix_odb::memory::Proxy::new(Never, gix_testtools::object_hash());
    let blob_id = objects.write_buf(Blob, b"* child=loaded\n")?;
    let mut cache = stack(
        root,
        State::for_checkout(false, Default::default(), attributes(root)),
        [("created/.gitattributes", blob_id)],
    );
    assert!(cache.at_entry("created/file", None, &Never).is_err());
    assert!(root.join("created").is_dir());
    assert_eq!(
        value(&mut cache, "created/file", "child", &objects)?.as_deref(),
        Some("loaded")
    );
    assert_eq!(
        value(&mut cache, "other/file", "choice", &Never)?.as_deref(),
        Some("info")
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn worktree_read_errors_leave_the_directory_retryable() -> gix_error::TestResult {
    use std::os::unix::fs::symlink;

    let dir = gix_testtools::tempfile::tempdir()?;
    let root = dir.path();
    symlink("bad", root.join("bad"))?;
    fs::write(root.join(".gitignore"), "bad/\n")?;
    let mut cache = stack(root, State::IgnoreStack(ignore(Default::default())), []);
    assert!(cache.at_entry("bad/file", None, &Never).is_err());
    assert!(!cache.at_entry("good/file", None, &Never)?.is_excluded());

    fs::write(root.join(".gitattributes"), "[attr]palette color=stale\n")?;
    symlink("info-attributes", root.join("info-attributes"))?;
    let mut cache = stack(root, State::AttributesStack(attributes(root)), []);
    assert!(cache.at_entry("", None, &Never).is_err());
    fs::remove_file(root.join(".gitattributes"))?;
    fs::remove_file(root.join("info-attributes"))?;
    fs::write(root.join("info-attributes"), "* palette info=repaired\n")?;
    assert_eq!(value(&mut cache, "file", "info", &Never)?.as_deref(), Some("repaired"));
    assert_eq!(value(&mut cache, "file", "color", &Never)?, None);
    Ok(())
}
