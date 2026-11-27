use std::{
    collections::BTreeMap,
    fmt::Write,
    path::{Path, PathBuf},
};

use bstr::{BStr, ByteSlice};
use gix_attributes::{
    AssignmentRef, NameRef, Search, StateRef,
    search::{AttributeId, MetadataCollection, Outcome},
};
use gix_glob::pattern::Case;
use gix_testtools::size_ok;

mod specials {
    use std::path::Path;

    use gix_attributes::{
        Search,
        search::{MetadataCollection, Outcome},
    };
    use gix_glob::pattern::Case;

    #[test]
    fn dir_slash_never_matches_but_dir_slah_double_star_does() {
        assert!(!searchi("dir/", "dir/a", None));
    }

    #[test]
    fn dir_slash_double_star_matches_recursively() {
        assert!(searchi("dir/**", "dir/a", None));
        assert!(!search("Dir/**", "dir/a", None), "case doesn't match");
    }

    #[test]
    fn global_and_local_prefixes_respect_case_sensitivity() {
        assert!(searchi("a/b/d/*", "a/B/D/g", None), "fold: this works globally…");
        assert!(searchi("D/*", "a/B/D/g", Some("a/b")), "fold: …and it works locally");
        assert!(!search("a/b/d/*", "a/B/D/g", None), "sensitive: won't match globally");
        assert!(
            !search("D/*", "a/B/D/g", Some("a/b")),
            "sensitive: …and also does not match locally!"
        );
    }

    fn search_case(pattern: &str, path: &str, rela_containing_dir: Option<&str>, case: Case) -> bool {
        let mut search = Search::default();
        let mut collection = MetadataCollection::default();
        search
            .add_patterns_buffer(
                format!("{pattern} test").as_bytes(),
                rela_containing_dir.map_or_else(|| Path::new("<memory>").into(), |d| Path::new(d).join("filename")),
                rela_containing_dir.map(|_| Path::new("")),
                &mut collection,
                true,
            )
            .expect("UTF-8 pattern source has a valid base");
        let mut out = Outcome::default();
        out.initialize(&collection);
        search.pattern_matching_relative_path(path.into(), case, None, &mut out)
    }

    fn searchi(pattern: &str, path: &str, rela_containing_dir: Option<&str>) -> bool {
        search_case(pattern, path, rela_containing_dir, Case::Fold)
    }
    fn search(pattern: &str, path: &str, rela_containing_dir: Option<&str>) -> bool {
        search_case(pattern, path, rela_containing_dir, Case::Sensitive)
    }
}

#[test]
fn baseline() -> gix_testtools::TestResult {
    let mut buf = Vec::new();
    // Due to the way our setup differs from gits dynamic stack (which involves trying to read files from disk
    // by path) we can only test one case baseline, so we require multiple platforms (or filesystems) to run this.
    // Probe a disposable directory; a linked checkout's .git is a file, and the probe can write files.
    let probe = gix_testtools::tempfile::tempdir()?;
    let case = if gix_fs::Capabilities::probe_dir(probe.path()).ignore_case {
        Case::Fold
    } else {
        Case::Sensitive
    };
    let (mut group, mut collection, base, input) = baseline::user_attributes("basics")?;

    // Note that we have to hard-code these files for a lack of dynamic stack.
    // This isn't a problem as non-matching prefixes will simply be ignored.
    for (file, use_base) in [
        (".gitattributes", false),
        ("a/.gitattributes", true),
        ("a/b/.gitattributes", true),
    ] {
        let is_global = !use_base;
        group.add_patterns_file(
            base.join(file),
            false,
            use_base.then_some(base.as_path()),
            &mut buf,
            &mut collection,
            is_global, /* allow macros */
        )?;
    }
    assert_eq!(
        group.num_pattern_lists(),
        1 + 4,
        "should have loaded all files, and the builtins"
    );

    let mut actual = gix_attributes::search::Outcome::default();
    actual.initialize(&collection);
    for (rela_path, expected) in (baseline::Expectations { lines: input.lines() }) {
        actual.reset();
        let has_match = group.pattern_matching_relative_path(rela_path, case, None, &mut actual);
        assert_references(&actual);
        let actual: Vec<_> = actual
            .iter()
            .filter_map(|m| (!m.assignment.state.is_unspecified()).then_some(m.assignment))
            .collect();
        assert_eq!(actual, expected, "we have the same matches: {rela_path:?}");
        assert_ne!(has_match, actual.is_empty());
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

#[test]
fn all_attributes_are_listed_in_declaration_order() -> gix_testtools::TestResult {
    let (mut group, mut collection, base, input) = baseline::user_attributes("lookup-order")?;

    let mut buf = Vec::new();
    group.add_patterns_file(
        base.join(".gitattributes"),
        false,
        None,
        &mut buf,
        &mut collection,
        true, /* use macros */
    )?;

    let mut out = Outcome::default();
    out.initialize(&collection);
    let mut alt = Outcome::default();
    alt.initialize(&collection);

    let mut orders = collection
        .iter()
        .map(|attr| {
            (
                attr.0,
                attr.1.id,
                attr.1
                    .macro_attributes
                    .iter()
                    .map(|attr| (attr.id, attr.inner.name.as_ref()))
                    .collect::<Vec<_>>(),
            )
        })
        .collect::<Vec<_>>();
    orders.sort_by_key(|t| t.1);
    assert_eq!(
        orders,
        [
            (
                "binary",
                AttributeId(0),
                assignments([("diff", 1), ("merge", 2), ("text", 3)]).collect()
            ),
            ("diff", AttributeId(1), vec![]),
            ("merge", AttributeId(2), vec![]),
            ("text", AttributeId(3), vec![]),
            ("my-text", AttributeId(4), assignments(Some(("text", 3))).collect()),
            (
                "my-binary",
                AttributeId(5),
                assignments([("binary", 0), ("macro-overridden", 11), ("recursive", 9)]).collect()
            ),
            ("location", AttributeId(6), vec![]),
            (
                "b-cycle",
                AttributeId(7),
                assignments([("a-cycle", 8), ("my-text", 4)]).collect()
            ),
            (
                "a-cycle",
                AttributeId(8),
                assignments([("b-cycle", 7), ("my-binary", 5)]).collect()
            ),
            (
                "recursive",
                AttributeId(9),
                assignments(Some(("recursively-assigned-attr", 10))).collect()
            ),
            ("recursively-assigned-attr", AttributeId(10), vec![]),
            ("macro-overridden", AttributeId(11), vec![]),
            ("other", AttributeId(12), vec![])
        ],
        "binary is built-in, macros come first then their attributes (or macros)\
         , macros can be overridden, and it's exactly in declaration order"
    );

    for (rela_path, expected) in (baseline::Expectations { lines: input.lines() }) {
        out.reset();
        group.pattern_matching_relative_path(rela_path, Case::Sensitive, None, &mut out);
        assert_references(&out);
        let actual: Vec<_> = out.iter().map(|m| m.assignment).collect();
        assert_eq!(
            by_name(actual.clone()),
            by_name(expected),
            "{rela_path}: the order of everything matches perfectly"
        );
        out.copy_into(&collection, &mut alt);
        let alt_actual: Vec<_> = alt.iter().map(|m| m.assignment).collect();
        assert_eq!(alt_actual, actual);
    }
    assert_eq!(
        out.iter().count(),
        collection.iter().count(),
        "we manage to fill in all attributes in this baseline at least"
    );
    Ok(())
}

#[test]
fn given_attributes_are_made_available_in_given_order() -> gix_testtools::TestResult {
    let (mut group, mut collection, base, input) =
        baseline::user_attributes_named_baseline("lookup-order", "baseline.selected")?;

    let mut buf = Vec::new();
    group.add_patterns_file(
        base.join(".gitattributes"),
        false,
        None,
        &mut buf,
        &mut collection,
        true, /* use macros */
    )?;

    let mut out = Outcome::default();
    out.initialize_with_selection(&collection, ["my-binary", "recursive", "unspecified"]);
    let mut alt = Outcome::default();
    alt.initialize_with_selection(&collection, ["my-binary", "unspecified"]);

    for (rela_path, expected) in (baseline::Expectations { lines: input.lines() }) {
        out.reset();
        group.pattern_matching_relative_path(rela_path, Case::Sensitive, None, &mut out);
        assert_references(&out);
        let actual: Vec<_> = out.iter_selected().map(|m| m.assignment).collect();
        assert_eq!(
            actual, expected,
            "{rela_path}: the order of everything matches perfectly"
        );
        out.copy_into(&collection, &mut alt);
        let alt_actual: Vec<_> = alt.iter_selected().map(|m| m.assignment).collect();
        assert_eq!(alt_actual[0], actual[0]);
        assert_eq!(alt_actual[1], actual[2]);
    }
    assert_eq!(
        out.iter().count(),
        4,
        "the search stops early and skips what can't affect the selection, leaving many attributes unspecified"
    );
    Ok(())
}

#[test]
fn selected_attributes_match_like_they_do_without_selection() -> gix_testtools::TestResult {
    let mut collection = MetadataCollection::default();
    let mut search = Search::new_globals(None::<PathBuf>, &mut Vec::new(), &mut collection)?;
    let mut attributes = String::from(
        "[attr]chain-1 chain-2 -noise-0
        [attr]chain-2 target=from-chain
        [attr]cycle-a cycle-b target=from-cycle
        [attr]cycle-b cycle-a
        [attr]unrelated noise-1
        *.bin binary
        unset.bin -binary
        unspecified.bin !binary
        value.bin binary=custom
        *.chain chain-1
        unset.chain -chain-2
        *.cycle cycle-b
        *.rs text eol=lf diff=rust unrelated
        *.rs !eol
        *.rs target=direct
        ",
    );
    // With more than 64 attributes, some of them share a bit in the masks used to skip patterns.
    for idx in 0..70 {
        writeln!(attributes, "*.noise noise-{idx}=value-{idx}")?;
    }
    attributes.push_str("*.noise target=last\n");
    for (attributes, source) in [
        (attributes.as_str(), ".gitattributes"),
        ("*.rs eol=crlf -text\n", "dir/.gitattributes"),
    ] {
        search.add_patterns_buffer(
            attributes.as_bytes(),
            source.into(),
            Some(Path::new("")),
            &mut collection,
            true, /* allow macros */
        )?;
    }

    let (mut selected, mut copy) = (Outcome::default(), Outcome::default());
    // Besides macros, unknown and duplicate names, select attributes with ids beyond 64, like `noise-69`,
    // with the last bit of a mask, like `noise-52`, or with a bit shared with `target`, like `noise-60`.
    for selection in [
        &["text"][..],
        &["diff", "merge"],
        &["target"],
        &["cycle-a", "target", "target"],
        &["eol", "unknown", "text", "target"],
        &["noise-69", "binary", "noise-30", "noise-52", "noise-60"],
    ] {
        selected.initialize_with_selection(&collection, selection);
        copy.initialize_with_selection(&collection, selection);
        for (path, expected_target) in [
            ("a.bin", &[][..]),
            ("unset.bin", &[]),
            ("unspecified.bin", &[]),
            ("value.bin", &[]),
            ("a.chain", &["target=from-chain", "chain-2", "chain-1"]),
            ("unset.chain", &[]),
            ("a.cycle", &["target=from-cycle", "cycle-a", "cycle-b"]),
            ("a.rs", &["target=direct"]),
            ("dir/a.rs", &["target=direct"]),
            ("a.noise", &["target=last"]),
            ("unmatched", &[]),
        ] {
            // It never reuses memory of previous matches, unlike `selected` and `copy`.
            let mut all = Outcome::default();
            all.initialize(&collection);
            search.pattern_matching_relative_path(path.into(), Case::Sensitive, Some(false), &mut all);
            let mut target = all.iter().find(|m| m.assignment.name.as_str() == "target");
            let mut actual_target = Vec::new();
            while let Some(m) = target {
                actual_target.push(m.assignment.to_string());
                target = m.kind.source_id().and_then(|id| all.match_by_id(id));
            }
            assert_eq!(
                actual_target, expected_target,
                "{path}: the attribute is resolved through macros as expected"
            );

            selected.reset();
            let has_match =
                search.pattern_matching_relative_path(path.into(), Case::Sensitive, Some(false), &mut selected);
            assert_references(&selected);

            let expected: Vec<_> = selection
                .iter()
                .map(|name| all.iter().find(|m| m.assignment.name.as_str() == *name))
                .collect();
            let actual: Vec<_> = selected.iter_selected().collect();
            assert_eq!(
                actual.len(),
                expected.len(),
                "each selected attribute is returned, matched or not"
            );
            assert_eq!(
                has_match,
                expected.iter().any(Option::is_some),
                "{path}: {selection:?}: only selected attributes count as match"
            );
            for (actual, expected) in actual.iter().zip(&expected) {
                let Some(expected) = expected else {
                    assert!(
                        actual.assignment.state.is_unspecified() && actual.location.source.is_none(),
                        "{path}: {selection:?}: what isn't matched without selection isn't matched with it either"
                    );
                    continue;
                };
                assert_eq!(
                    actual, expected,
                    "{path}: {selection:?}: pattern, assignment, kind and location are the same"
                );
                let mut macro_id = actual.kind.source_id();
                while let Some(id) = macro_id {
                    let actual = selected
                        .match_by_id(id)
                        .expect("macros are available if they were resolved");
                    assert_eq!(
                        Some(&actual),
                        all.match_by_id(id).as_ref(),
                        "{path}: {selection:?}: the macros leading to selected attributes are the same"
                    );
                    macro_id = actual.kind.source_id();
                }
            }

            selected.copy_into(&collection, &mut copy);
            assert_eq!(
                copy.iter_selected().collect::<Vec<_>>(),
                actual,
                "{path}: {selection:?}: copies are exact"
            );
        }
    }
    Ok(())
}

#[test]
fn selection_is_updated_as_pattern_lists_are_added_and_removed() -> gix_testtools::TestResult {
    let mut collection = MetadataCollection::default();
    let mut search = Search::default();
    let mut out = Outcome::default();
    out.initialize_with_selection(&collection, ["target"]);

    search.add_patterns_buffer(
        b"[attr]macro other
          * macro
          unused target
          ",
        "first".into(),
        None,
        &mut collection,
        true, /* allow macros */
    )?;
    out.initialize(&collection);
    assert!(!search.pattern_matching_relative_path("path".into(), Case::Sensitive, None, &mut out));
    assert_eq!(
        out.iter().count(),
        0,
        "the macro cannot yet set the selected attribute and the direct assignment does not match"
    );

    search.add_patterns_buffer(
        b"[attr]macro target=from-macro\n",
        "second".into(),
        None,
        &mut collection,
        true, /* allow macros */
    )?;
    out.initialize(&collection);
    assert!(search.pattern_matching_relative_path("path".into(), Case::Sensitive, None, &mut out));
    let actual: Vec<_> = out.iter_selected().map(|m| m.assignment.to_string()).collect();
    assert_eq!(actual, ["target=from-macro"]);
    assert_eq!(
        out.iter().count(),
        2,
        "redefining a macro can make it relevant even when no new attribute names were added"
    );

    assert!(search.pop_pattern_list().is_some());
    search.add_patterns_buffer(b"* target=replaced\n", "third".into(), None, &mut collection, true)?;
    out.initialize(&collection);
    assert!(search.pattern_matching_relative_path("path".into(), Case::Sensitive, None, &mut out));
    let actual: Vec<_> = out.iter_selected().map(|m| m.assignment.to_string()).collect();
    assert_eq!(
        actual,
        ["target=replaced"],
        "new lists are still searched after removing one"
    );
    Ok(())
}

#[test]
fn reinitialize_with_another_collection() -> gix_testtools::TestResult {
    let mut out = Outcome::default();
    let original = MetadataCollection::default();
    for name in ["text", "diff"] {
        let mut search = Search::default();
        let mut collection = original.clone();
        search.add_patterns_buffer(
            format!("* {name}").as_bytes(),
            "attrs".into(),
            None,
            &mut collection,
            true,
        )?;
        out.initialize(&collection);
        assert!(search.pattern_matching_relative_path("file".into(), Case::Sensitive, None, &mut out));
        assert_eq!(
            out.iter().map(|m| m.assignment.to_string()).collect::<Vec<_>>(),
            [name],
            "the name comes from the current search, even when two collections have equally many names"
        );
    }
    Ok(())
}

#[test]
fn macro_attributes_expand_only_when_macro_is_set() -> gix_testtools::TestResult {
    assert_baseline("macro-expansion")?;
    Ok(())
}

#[test]
fn attribute_tokenisation_matches_git() -> gix_testtools::TestResult {
    assert_baseline("tokenisation")?;
    Ok(())
}

fn assert_baseline(name: &str) -> gix_testtools::Result {
    let (mut group, mut collection, base, input) = baseline::user_attributes(name)?;

    let mut buf = Vec::new();
    group.add_patterns_file(
        base.join(".gitattributes"),
        false,
        None,
        &mut buf,
        &mut collection,
        true, /* use macros */
    )?;

    let mut out = Outcome::default();
    out.initialize(&collection);
    let mut count = 0;
    for (rela_path, expected) in (baseline::Expectations { lines: input.lines() }) {
        count += 1;
        out.reset();
        group.pattern_matching_relative_path(rela_path, Case::Sensitive, Some(false), &mut out);
        assert_references(&out);
        let actual: Vec<_> = out
            .iter()
            .filter_map(|m| (!m.assignment.state.is_unspecified()).then_some(m.assignment))
            .collect();
        assert_eq!(actual, expected, "we match git check-attr -a for {rela_path:?}");
    }
    assert_ne!(count, 0, "should have seen some baseline samples");

    Ok(())
}

#[test]
fn size_of_outcome() {
    let actual = std::mem::size_of::<Outcome>();
    let expected = 488;
    assert!(
        size_ok(actual, expected),
        "it's quite big, shouldn't change without us noticing: {actual} <~ {expected}"
    );
}

fn by_name(assignments: Vec<AssignmentRef>) -> BTreeMap<NameRef, StateRef> {
    assignments.into_iter().map(|a| (a.name, a.state)).collect()
}

fn assignments<'a>(
    input: impl IntoIterator<Item = (&'a str, usize)> + 'a,
) -> impl Iterator<Item = (AttributeId, gix_attributes::NameRef<'a>)> + 'a {
    input.into_iter().map(|(name, order)| {
        (
            AttributeId(order),
            gix_attributes::NameRef::try_from(BStr::new(name)).expect("valid name"),
        )
    })
}

mod baseline {
    use std::path::PathBuf;

    use bstr::{BStr, ByteSlice};
    use gix_attributes::{AssignmentRef, StateRef, search::MetadataCollection};

    /// Read user-attributes and baseline in one go.
    pub fn user_attributes_named_baseline(
        name: &str,
        baseline: &str,
    ) -> gix_testtools::Result<(gix_attributes::Search, MetadataCollection, PathBuf, Vec<u8>)> {
        let dir = gix_testtools::scripted_fixture_read_only("make_attributes_baseline.sh")?;
        let base = dir.join(name);
        let input = std::fs::read(base.join(baseline))?;

        let mut buf = Vec::new();
        let mut collection = MetadataCollection::default();
        let group = gix_attributes::Search::new_globals([base.join("user.attributes")], &mut buf, &mut collection)?;

        Ok((group, collection, base, input))
    }

    /// Read user-attributes and baseline in one go.
    pub fn user_attributes(
        name: &str,
    ) -> gix_testtools::Result<(gix_attributes::Search, MetadataCollection, PathBuf, Vec<u8>)> {
        user_attributes_named_baseline(name, "baseline")
    }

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
