use bstr::ByteSlice;
use gix_attributes::search::Outcome;
use gix_testtools::TestResult;
use gix_worktree::stack::state;

use crate::stack::probe_case;

#[test]
fn baseline() -> TestResult {
    // Due to the way our setup differs from gits dynamic stack (which involves trying to read files from disk
    // by path) we can only test one case baseline, so we require multiple platforms (or filesystems) to run this.
    let case = probe_case()?;
    let dir = crate::scripted_fixture_read_only("make_attributes_baseline.sh")?;
    let base = dir.join("basics");
    let git_dir = base.join(".git");

    let mut buf = Vec::new();
    let mut collection = gix_attributes::search::MetadataCollection::default();
    let state = gix_worktree::stack::State::for_checkout(
        false,
        gix_worktree::validate::path::component::Options {
            protect_windows: false,
            protect_ntfs: false,
            ..Default::default()
        },
        state::Attributes::new(
            gix_attributes::Search::new_globals([base.join("user.attributes")], &mut buf, &mut collection)?,
            Some(git_dir.join("info").join("attributes")),
            gix_worktree::stack::state::attributes::Source::WorktreeThenIdMapping,
            collection,
        ),
    );

    let mut cache = gix_worktree::Stack::new(&base, state, case, buf, vec![]);

    let mut actual = cache.attribute_matches();
    let input = std::fs::read(base.join("baseline"))?;
    for (rela_path, expected) in (baseline::Expectations { lines: input.lines() }) {
        let entry = cache.at_entry(rela_path, None, &gix_object::find::Never)?;
        let has_match = entry.matching_attributes(&mut actual);

        assert_eq!(
            has_match,
            !expected.is_empty(),
            "matches are reported when git reports them, too"
        );
        assert_references(&actual);
        assert_eq!(actual.iter_selected().count(), 0, "no selection made yet");
        let actual: Vec<_> = actual
            .iter()
            .filter_map(|m| (!m.assignment.state.is_unspecified()).then_some(m.assignment))
            .collect();
        assert_eq!(actual, expected, "we have the same matches: {rela_path:?}");
        assert_eq!(has_match, !actual.is_empty());
    }

    let mut actual = cache.selected_attribute_matches(["info", "test"]);
    let input = std::fs::read(base.join("baseline.selected"))?;
    for (rela_path, expected) in (baseline::Expectations { lines: input.lines() }) {
        let entry = cache.at_entry(rela_path, None, &gix_object::find::Never)?;
        let has_match = entry.matching_attributes(&mut actual);

        assert_eq!(
            has_match,
            !expected.is_empty(),
            "matches are reported when git reports them, too"
        );
        assert_references(&actual);
        let actual: Vec<_> = actual.iter_selected().map(|m| m.assignment).collect();
        assert_eq!(actual, expected, "we have the same matches: {rela_path:?}");
        assert_eq!(has_match, !actual.is_empty());
    }

    Ok(())
}

#[test]
fn selected_attribute_files_use_only_index_mappings() -> TestResult {
    use gix_attributes::StateRef;

    let base = crate::scripted_fixture_read_only("make_attribute_source_overrides.sh")?;
    let git_dir = base.join(".git");
    let hash = gix_testtools::object_hash();
    let index = gix_index::File::at(git_dir.join("index"), hash, false, Default::default())?;
    let odb = gix_odb::at(git_dir.join("objects"), hash)?;
    let case = gix_glob::pattern::Case::Sensitive;
    let mut attributes = state::Attributes::new(
        Default::default(),
        None,
        state::attributes::Source::IdMappingThenWorktree,
        Default::default(),
    );
    attributes.use_worktree_except_for(["restored/.gitattributes".into(), "removed/.gitattributes".into()]);
    let state = gix_worktree::stack::State::AttributesStack(attributes);
    let mappings = state.id_mappings_from_index(&index, index.path_backing(), case);
    let mut stack = gix_worktree::Stack::new(base.canonicalize()?, state, case, Vec::new(), mappings)
        .with_pattern_source_root("..");
    let mut out = stack.selected_attribute_matches(["source"]);

    for (path, expected, reason) in [
        (
            "restored/file",
            StateRef::from_bytes(b"index"),
            "selected attributes use the index even if the worktree copy differs",
        ),
        (
            "removed/file",
            StateRef::Unspecified,
            "a selected attribute file missing from the index does not fall back to the worktree",
        ),
        (
            "unselected/file",
            StateRef::from_bytes(b"worktree"),
            "unselected attributes switch from index-first to worktree-first lookup",
        ),
    ] {
        stack.at_entry(path, None, &odb)?.matching_attributes(&mut out);
        let actual = out.iter_selected().next().expect("one selected attribute");
        assert_eq!(actual.assignment.state, expected, "{path}: {reason}");
        let source = match path {
            "restored/file" => Some(std::path::Path::new("restored").join(".gitattributes")),
            "unselected/file" => Some(std::path::Path::new("..").join("unselected").join(".gitattributes")),
            _ => None,
        };
        assert_eq!(
            actual.location.source,
            source.as_deref(),
            "only worktree sources use the original root"
        );
    }
    Ok(())
}

#[test]
fn info_attributes_override_per_directory_files() -> TestResult {
    let base = crate::scripted_fixture_read_only("make_attributes_info_precedence.sh")?;
    assert_info_attributes_match_git(&base)
}

#[cfg(unix)]
#[test]
fn unreadable_info_attributes_fall_back_to_other_sources() -> TestResult {
    let base =
        gix_testtools::scripted_fixture_read_only_with_args("make_attributes_info_precedence.sh", ["unreadable"])?;
    let Err(err) = std::fs::File::open(base.join(".git/info/attributes")) else {
        // Privileged users can bypass the fixture's permissions.
        return Ok(());
    };
    assert_eq!(
        err.kind(),
        std::io::ErrorKind::PermissionDenied,
        "the fixture's info/attributes must exist but be unreadable"
    );
    assert_info_attributes_match_git(&base)
}

fn assert_info_attributes_match_git(base: &std::path::Path) -> TestResult {
    use state::attributes::Source::{IdMapping, IdMappingThenWorktree, WorktreeThenIdMapping};

    let git_dir = base.join(".git");
    let hash = gix_testtools::object_hash();
    let index = gix_index::File::at(git_dir.join("index"), hash, false, Default::default())?;
    let odb = gix_odb::at(git_dir.join("objects"), hash)?;
    let case = gix_glob::pattern::Case::Sensitive;
    for source in [WorktreeThenIdMapping, IdMapping, IdMappingThenWorktree] {
        let mut buf = Vec::new();
        let mut collection = gix_attributes::search::MetadataCollection::default();
        let globals = gix_attributes::Search::new_globals([base.join("user.attributes")], &mut buf, &mut collection)?;
        let state = gix_worktree::stack::State::AttributesStack(state::Attributes::new(
            globals,
            Some(git_dir.join("info/attributes")),
            source,
            collection,
        ));
        let mappings = state.id_mappings_from_index(&index, index.path_backing(), case);
        let mut stack = gix_worktree::Stack::new(base, state, case, buf, mappings);

        let baseline = if matches!(source, IdMapping) {
            "baseline.cached"
        } else {
            "baseline.worktree"
        };
        let input = std::fs::read(base.join(baseline))?;
        let mut cases = (baseline::Expectations { lines: input.lines() }).peekable();
        let (_, first) = cases.peek().expect("fixture has Git reference results");
        let mut out = stack.selected_attribute_matches(first.iter().map(|a| a.name.as_str()));

        // Looking up the root before the first file must not re-install root macros above info macros.
        let _root = stack.at_entry("", None, &odb)?;
        for (path, expected) in cases {
            stack.at_entry(path, None, &odb)?.matching_attributes(&mut out);
            let actual: Vec<_> = out.iter_selected().map(|m| m.assignment).collect();
            assert_eq!(actual, expected, "{source:?} must match git check-attr for {path:?}");
        }
    }
    Ok(())
}

fn assert_references(out: &Outcome) {
    for m in out.iter() {
        if let Some(source) = m.kind.source_id() {
            let sm = out
                .match_by_id(source)
                .expect("sources are always available in the outcome");
            assert_ne!(
                sm.assignment.name, m.assignment.name,
                "it's impossible to resolve to ourselves"
            );
        }
    }
}

mod baseline {
    use bstr::{BStr, ByteSlice};
    use gix_attributes::{AssignmentRef, StateRef};

    pub struct Expectations<'a> {
        pub lines: bstr::Lines<'a>,
    }

    impl<'a> Iterator for Expectations<'a> {
        type Item = (
            &'a BStr,
            // Names might refer to attributes or macros
            Vec<AssignmentRef<'a>>,
        );

        fn next(&mut self) -> Option<Self::Item> {
            let path = self.lines.next()?;
            let mut assignments = Vec::new();
            loop {
                let line = self.lines.next()?;
                if line.is_empty() {
                    return Some((path.as_bstr(), assignments));
                }

                let mut prev = None;
                let mut tokens = line.splitn(3, |b| {
                    let is_match = *b == b' ' && prev.take() == Some(b':');
                    prev = Some(*b);
                    is_match
                });

                if let Some(((_path, attr), info)) = tokens.next().zip(tokens.next()).zip(tokens.next()) {
                    let state = match info {
                        b"set" => StateRef::Set,
                        b"unset" => StateRef::Unset,
                        b"unspecified" => StateRef::Unspecified,
                        _ => StateRef::from_bytes(info),
                    };
                    let attr = attr.trim_end_with(|b| b == ':');
                    assignments.push(AssignmentRef {
                        name: gix_attributes::NameRef::try_from(attr.as_bstr()).expect("valid attributes"),
                        state,
                    });
                } else {
                    unreachable!("invalid line format: {line:?}", line = line.as_bstr())
                }
            }
        }
    }
}
