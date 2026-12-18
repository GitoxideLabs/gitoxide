use gix_testtools::TestResult;
use std::path::Path;

use bstr::BStr;
use gix_pathspec::search::MatchKind::*;

#[test]
fn directories() -> TestResult {
    baseline::run("directory", true, baseline::directories).map_err(Into::into)
}

#[test]
fn empty_dir_always_matches() -> TestResult {
    for specs in [
        &["*ir"] as &[_],
        &[],
        &["included", ":!excluded"],
        &[":!all", ":!excluded"],
    ] {
        let mut search = gix_pathspec::Search::from_specs(pathspecs(specs), None, Path::new(""))?;
        assert_eq!(
            search
                .pattern_matching_relative_path("".into(), None, &mut no_attrs)?
                .map(|m| m.kind),
            Some(Always),
            "{specs:?}"
        );
        for is_dir in [Some(true), Some(false), None] {
            assert!(search.can_match_relative_path("".into(), is_dir));
        }
    }
    Ok(())
}

#[test]
fn no_pathspecs_match_everything() -> TestResult {
    let mut search = gix_pathspec::Search::from_specs([], None, Path::new(""))?;
    assert_eq!(search.patterns().count(), 0, "nothing artificial is added");
    let m = search
        .pattern_matching_relative_path("hello".into(), None, &mut no_attrs)?
        .expect("matches");
    assert_eq!(m.pattern.prefix_directory(), "", "there is no prefix as none was given");
    assert_eq!(m.kind, Always, "no pathspec always matches");
    assert_eq!(
        m.sequence_number, 0,
        "this is actually a fake pattern, as we have to match even though there isn't anything"
    );
    assert!(search.can_match_relative_path("anything".into(), None));
    Ok(())
}

#[test]
fn included_directory_and_excluded_subdir_top_level_with_prefix() -> TestResult {
    let mut search = gix_pathspec::Search::from_specs(pathspecs(&[":/foo", ":!/foo/target/"]), None, Path::new("foo"))?;
    let m = search
        .pattern_matching_relative_path("foo".into(), Some(true), &mut no_attrs)?
        .expect("matches");
    assert_eq!(m.kind, Verbatim);

    let m = search
        .pattern_matching_relative_path("foo/bar".into(), Some(false), &mut no_attrs)?
        .expect("matches");
    assert_eq!(m.kind, Prefix);

    let m = search
        .pattern_matching_relative_path("foo/target".into(), Some(false), &mut no_attrs)?
        .expect("matches");
    assert_eq!(m.kind, Prefix, "files named `target` are allowed");

    let m = search
        .pattern_matching_relative_path("foo/target".into(), Some(true), &mut no_attrs)?
        .expect("matches");
    assert!(m.is_excluded(), "directories named `target` are excluded");
    assert_eq!(m.kind, Verbatim);

    let m = search
        .pattern_matching_relative_path("foo/target/file".into(), Some(false), &mut no_attrs)?
        .expect("matches");
    assert!(m.is_excluded(), "everything below `target/` is also excluded");
    assert_eq!(m.kind, Prefix);

    assert!(search.can_match_relative_path("foo".into(), Some(true)));
    assert!(search.can_match_relative_path("foo".into(), Some(false)));
    assert!(search.can_match_relative_path("foo/hi".into(), Some(true)));
    assert!(search.can_match_relative_path("foo/hi".into(), Some(false)));
    Ok(())
}

#[test]
fn directory_only_globs_match_slash_terminated_paths() -> TestResult {
    let mut search = gix_pathspec::Search::from_specs(pathspecs(&[":(exclude,glob)dir/*/"]), None, Path::new(""))?;
    for (path, excluded) in [("dir/", false), ("dir/sub/", true), ("dir/sub", true)] {
        let matched = search
            .pattern_matching_relative_path(path.into(), Some(true), &mut no_attrs)?
            .expect("an exclusion-only pathspec produces a match result");
        assert_eq!(
            matched.is_excluded(),
            excluded,
            "the glob selects direct subdirectories of dir: {path}"
        );
    }

    let mut search = gix_pathspec::Search::from_specs(pathspecs(&[":(glob)dir/**/"]), None, Path::new(""))?;
    assert!(
        search
            .pattern_matching_relative_path("dir/".into(), Some(true), &mut no_attrs)?
            .is_some(),
        "a recursive directory glob can match zero directory components"
    );
    Ok(())
}

#[test]
fn index_entry_matching_distinguishes_gitlinks_from_files_and_directories() -> TestResult {
    for (spec, prefix, is_gitlink, expected) in [
        ("module/", None, true, Some((Verbatim, false))),
        ("module/", None, false, None),
        (":(top)module/", None, true, Some((Verbatim, false))),
        (":(top)module//", None, true, None),
        ("mo*", None, true, Some((WildcardMatch, false))),
        ("mo*/", None, true, None),
        (":(exclude)module/", None, true, Some((Verbatim, true))),
        (":(exclude)mo*/", None, true, Some((Always, false))),
        ("./", Some("module"), true, Some((Verbatim, false))),
        (":(icase)./", Some("module"), true, None),
    ] {
        let mut search = gix_pathspec::Search::from_specs(pathspecs(&[spec]), prefix.map(Path::new), Path::new(""))?;
        assert_eq!(
            search
                .pattern_matching_index_entry("module".into(), is_gitlink, &mut no_attrs)?
                .map(|matched| (matched.kind, matched.is_excluded())),
            expected,
            "index matching for {spec:?}, prefix {prefix:?}, gitlink {is_gitlink}"
        );
    }

    let mut search = gix_pathspec::Search::from_specs(pathspecs(&[":(attr:marker)module/"]), None, Path::new(""))?;
    let mut queried = false;
    search.pattern_matching_index_entry("module".into(), true, &mut |path, _, is_dir, _| {
        queried = true;
        assert_eq!(path, "module", "attributes use the slashless index path");
        assert!(!is_dir, "attributes see a gitlink as a leaf");
        Ok(())
    })?;
    assert!(queried, "the literal directory pathspec reaches attribute lookup");
    Ok(())
}

#[test]
fn directory_matching_uses_a_trailing_slash() -> TestResult {
    for (spec, directory, repository, other) in [
        (
            "dir/s?b*",
            (Some(WildcardMatch), false),
            Some(WildcardMatch),
            Some(WildcardMatch),
        ),
        ("dir/sub?", (Some(WildcardMatch), false), None, None),
        (":(glob)dir/sub/**", (Some(WildcardMatch), false), None, None),
        (
            ":(glob)dir/s**",
            (Some(WildcardMatch), false),
            Some(WildcardMatch),
            Some(WildcardMatch),
        ),
        (":(glob)dir/*", (None, false), Some(WildcardMatch), Some(WildcardMatch)),
        (":(glob)dir/*/", (Some(WildcardMatch), true), Some(WildcardMatch), None),
    ] {
        let mut search = gix_pathspec::Search::from_specs(pathspecs(&[spec]), None, Path::new(""))?;
        let matched = search.match_directory("dir/sub".into(), &mut no_attrs)?;
        assert_eq!(
            (matched.matched.map(|m| m.kind), matched.matched_directory_glob),
            directory,
            "the slash-terminated directory and summary scope for {spec}"
        );
        for (is_dir, expected) in [(true, repository), (false, other)] {
            assert_eq!(
                search
                    .pattern_matching_relative_path("dir/sub".into(), Some(is_dir), &mut no_attrs)?
                    .map(|m| m.kind),
                expected,
                "matching an entry given without the trailing slash (directory={is_dir}) for {spec}"
            );
        }
    }
    let mut search = gix_pathspec::Search::from_specs(pathspecs(&[":(top,glob)dir/*/."]), None, Path::new(""))?;
    assert!(
        search
            .match_directory("dir/sub".into(), &mut no_attrs)?
            .matched
            .is_none(),
        "top magic does not turn a final dot into a directory glob"
    );
    Ok(())
}

#[test]
fn traversal_attributes_receive_the_path_without_a_slash() -> TestResult {
    let mut search = gix_pathspec::Search::from_specs(pathspecs(&[":(glob,attr:marker)dir/*/"]), None, Path::new(""))?;
    let mut called = false;
    let matched = search.match_directory("dir/sub".into(), &mut |path, _, is_dir, _| {
        assert_eq!(path, "dir/sub", "attribute lookup uses the repository-relative path");
        assert!(is_dir, "the path's type still reaches attribute lookup");
        called = true;
        Ok(())
    })?;
    assert!(called, "the attribute filter is evaluated for matching directories");
    assert!(
        matched.matched.is_none() && !matched.matched_directory_glob,
        "attributes can reject the match"
    );
    Ok(())
}

#[test]
fn failed_attribute_lookups_only_abort_undecided_matches() -> TestResult {
    use gix_error::{ErrorExt, message};

    let mut search = gix_pathspec::Search::from_specs(
        pathspecs(&["*", ":(exclude,attr:protect)candidate"]),
        None,
        Path::new(""),
    )?;
    let mut attributes =
        |_: &BStr, _, _, _: &mut gix_attributes::search::Outcome| Err(message("attribute lookup failed").raise());
    let matched = search
        .pattern_matching_relative_path("unrelated".into(), Some(false), &mut attributes)?
        .expect("matches the positive pathspec without resolving attributes");
    assert!(!matched.is_excluded());
    let err = search
        .pattern_matching_relative_path("candidate".into(), Some(false), &mut attributes)
        .expect_err("a relevant lookup error prevents a match decision");
    assert!(err.to_string().contains("attribute lookup failed"), "{err}");

    for (patterns, expected_exclusion) in [
        (&["cand*.log", ":(exclude,attr:protect)candidate"][..], None),
        (&[":(attr:tag)candidate", "candidate"][..], Some(false)),
        (
            &["candidate", ":(exclude,attr:protect)candidate", ":(exclude)candidate"][..],
            Some(true),
        ),
    ] {
        let mut search = gix_pathspec::Search::from_specs(pathspecs(patterns), None, Path::new(""))?;
        assert_eq!(
            search
                .pattern_matching_relative_path("candidate".into(), Some(false), &mut attributes)?
                .map(|m| m.is_excluded()),
            expected_exclusion,
            "a failed lookup is irrelevant when the other operands decide selection for {patterns:?}"
        );
    }

    let mut search = gix_pathspec::Search::from_specs(
        pathspecs(&[":(glob)dir/*", ":(attr:tag)dir", ":(glob)di[r]/"]),
        None,
        Path::new(""),
    )?;
    let matched = search.match_directory("dir".into(), &mut attributes)?;
    assert_eq!(
        matched.matched.map(|m| m.sequence_number),
        Some(0),
        "the first inclusion already decides directory membership"
    );
    assert!(
        matched.matched_directory_glob,
        "a later operand can still authorize a directory summary"
    );
    Ok(())
}

#[test]
fn starts_with() -> TestResult {
    let mut search = gix_pathspec::Search::from_specs(pathspecs(&["a/*"]), None, Path::new(""))?;
    assert!(
        search
            .pattern_matching_relative_path("a".into(), Some(false), &mut no_attrs)?
            .is_none(),
        "this can only match if it's a directory"
    );
    assert!(
        search
            .pattern_matching_relative_path("a".into(), Some(true), &mut no_attrs)?
            .is_none(),
        "can't match as the '*' part is missing in value"
    );
    assert!(
        search.can_match_relative_path("a".into(), Some(true)),
        "prefix-matches work though"
    );
    assert!(
        !search.can_match_relative_path("a".into(), Some(false)),
        "but not if it's a file"
    );
    assert!(
        search.can_match_relative_path("a".into(), None),
        "if unspecified, we match for good measure"
    );
    assert_eq!(
        search
            .pattern_matching_relative_path("a/file".into(), None, &mut no_attrs)?
            .expect("matches")
            .kind,
        WildcardMatch,
        "a wildmatch is always performed here, even though it looks like a prefix"
    );
    Ok(())
}

#[test]
fn simplified_search_respects_must_be_dir() -> TestResult {
    let mut search = gix_pathspec::Search::from_specs(pathspecs(&["a/be/"]), None, Path::new(""))?;
    assert_eq!(
        search
            .pattern_matching_relative_path("a/be/file".into(), Some(false), &mut no_attrs)?
            .expect("matches as this is a prefix match")
            .kind,
        Prefix,
        "a verbatim part of the spec matches"
    );
    assert!(
        !search.can_match_relative_path("any".into(), Some(false)),
        "not our directory: a, and must be dir"
    );
    assert!(
        !search.can_match_relative_path("any".into(), Some(true)),
        "not our directory: a"
    );
    assert!(
        !search.can_match_relative_path("any".into(), None),
        "not our directory: a, and must be dir, still completely out of scope"
    );
    assert!(
        !search.can_match_relative_path("a/bei".into(), None),
        "not our directory: a/be"
    );
    assert!(!search.can_match_relative_path("a".into(), Some(false)), "must be dir");
    assert!(search.can_match_relative_path("a".into(), Some(true)));
    assert!(
        search.can_match_relative_path("a".into(), None),
        "now dir or not doesn't matter"
    );
    assert!(search.can_match_relative_path("a/be".into(), Some(true)));
    assert!(
        search.can_match_relative_path("a/be".into(), None),
        "dir doesn't matter anymore"
    );
    assert!(
        !search.can_match_relative_path("a/be".into(), Some(false)),
        "files can't match as prefix"
    );
    assert!(
        search.can_match_relative_path("a/be/file".into(), Some(false)),
        "files can match if they are part of the suffix"
    );

    assert!(
        !search.can_match_relative_path("a/b".into(), Some(false)),
        "can't match a/be"
    );
    assert!(
        !search.can_match_relative_path("a/b".into(), None),
        "still can't match a/be"
    );
    assert!(
        search
            .pattern_matching_relative_path("a/b".into(), None, &mut no_attrs)?
            .is_none(),
        "no match if it's not the whole pattern that matches"
    );
    assert!(
        !search.can_match_relative_path("a/b".into(), Some(true)),
        "can't match a/be, which must be directory"
    );

    Ok(())
}

#[test]
fn simplified_search_respects_ignore_case() -> TestResult {
    let search = gix_pathspec::Search::from_specs(pathspecs(&[":(icase)foo/**/bar"]), None, Path::new(""))?;
    assert!(search.can_match_relative_path("Foo".into(), None));
    assert!(search.can_match_relative_path("foo".into(), Some(true)));
    assert!(search.can_match_relative_path("FOO/".into(), Some(true)));

    Ok(())
}

#[test]
fn simplified_search_respects_all_excluded() -> TestResult {
    let search = gix_pathspec::Search::from_specs(
        pathspecs(&[":(exclude)a/file", ":(exclude)b/file"]),
        None,
        Path::new(""),
    )?;
    assert!(
        search.can_match_relative_path("b".into(), None),
        "non-trivial excludes are ignored in favor of false-positives"
    );
    assert!(
        search.can_match_relative_path("a".into(), None),
        "non-trivial excludes are ignored in favor of false-positives"
    );
    assert!(search.can_match_relative_path("c".into(), None));
    assert!(search.can_match_relative_path("c/".into(), None));

    Ok(())
}

#[test]
fn simplified_search_wildcards() -> TestResult {
    let search = gix_pathspec::Search::from_specs(pathspecs(&["**/a*"]), None, Path::new(""))?;
    assert!(
        search.can_match_relative_path("a".into(), None),
        "it can't determine it, so assume match"
    );
    assert!(search.can_match_relative_path("a/a".into(), Some(false)));
    assert!(search.can_match_relative_path("a/a.o".into(), Some(false)));
    assert!(
        search.can_match_relative_path("b-unrelated".into(), None),
        "this is also assumed to be a match, prefer false-positives over false-negatives"
    );
    Ok(())
}

#[test]
fn simplified_search_wildcards_simple() -> TestResult {
    let search = gix_pathspec::Search::from_specs(pathspecs(&["dir/*"]), None, Path::new(""))?;
    for is_dir in [None, Some(false), Some(true)] {
        assert!(
            !search.can_match_relative_path("a".into(), is_dir),
            "definitely out of bound"
        );
        assert!(
            !search.can_match_relative_path("di".into(), is_dir),
            "prefix is not enough"
        );
        assert_eq!(
            search.can_match_relative_path("dir".into(), is_dir),
            is_dir != Some(false),
            "only directories can contain a matching descendant"
        );
        assert!(
            search.can_match_relative_path("dir/file".into(), is_dir),
            "substrings can also match"
        );
    }

    Ok(())
}

#[test]
fn simplified_search_handles_nil() -> TestResult {
    let search = gix_pathspec::Search::from_specs(pathspecs(&[":"]), None, Path::new(""))?;
    assert!(search.can_match_relative_path("a".into(), None), "everything matches");
    assert!(search.can_match_relative_path("a".into(), Some(false)));
    assert!(search.can_match_relative_path("a".into(), Some(true)));
    assert!(search.can_match_relative_path("a/b".into(), Some(true)));

    let search = gix_pathspec::Search::from_specs(pathspecs(&[":(exclude)"]), None, Path::new(""))?;
    assert!(
        !search.can_match_relative_path("a".into(), None),
        "everything does not match"
    );
    assert!(!search.can_match_relative_path("a".into(), Some(false)));
    assert!(!search.can_match_relative_path("a".into(), Some(true)));
    assert!(!search.can_match_relative_path("a/b".into(), Some(true)));

    Ok(())
}

#[test]
fn traversal_prefixes_end_at_shared_directory_boundaries() -> TestResult {
    for patterns in [&["foo*/"][..], &["foo/", "foobar/"], &["foo/", "foobar*/"]] {
        let search = gix_pathspec::Search::from_specs(pathspecs(patterns), None, Path::new(""))?;
        assert_eq!(search.common_prefix(), "foo", "{patterns:?}");
        assert!(search.longest_common_directory()?.is_none(), "{patterns:?}");
        assert!(
            search.can_match_relative_path("foobar".into(), Some(true)),
            "{patterns:?}"
        );
    }

    let search = gix_pathspec::Search::from_specs(
        pathspecs(&[":(literal)nested*/file", ":(exclude,attr:keep)"]),
        None,
        Path::new(""),
    )?;
    assert_eq!(search.longest_common_directory()?, Some(Path::new("nested*").into()));
    assert!(search.can_match_relative_path("nested*".into(), Some(true)));
    assert!(search.could_exclude_in_directory("nested*".into()));
    Ok(())
}

#[test]
fn working_directory_prefixes_are_literal_in_globs() -> TestResult {
    for spec in ["*.tmp", ":(glob)*.tmp", ":(icase)*.TMP"] {
        let mut search = gix_pathspec::Search::from_specs(
            pathspecs(&[spec, ":(top)elsewhere"]),
            Some(Path::new("project[1]")),
            Path::new(""),
        )?;
        assert!(
            search.can_match_relative_path("project[1]".into(), Some(true)),
            "{spec} can match below the working directory"
        );
        assert!(
            !search.can_match_relative_path("project1".into(), Some(true)),
            "{spec} cannot match below the sibling directory"
        );
        for (path, expected) in [
            ("project[1]/local.tmp", Some(WildcardMatch)),
            ("project1/local.tmp", None),
            ("project[1]other/local.tmp", None),
        ] {
            assert_eq!(
                search
                    .pattern_matching_relative_path(path.into(), Some(false), &mut no_attrs)?
                    .map(|m| m.kind),
                expected,
                "{spec} on {path}"
            );
        }
    }
    for (spec, prefix) in [(":(glob).", "project[1]"), (":(glob)..", "project[1]/nested")] {
        let mut search = gix_pathspec::Search::from_specs(pathspecs(&[spec]), Some(Path::new(prefix)), Path::new(""))?;
        assert!(
            search
                .match_directory("project1".into(), &mut no_attrs)?
                .matched
                .is_none(),
            "the working-directory portion of {spec} is literal"
        );
        assert!(
            search
                .match_directory("project[1]".into(), &mut no_attrs)?
                .matched
                .is_some(),
            "{spec} selects the directory reached by resolving the dot component"
        );
    }
    Ok(())
}

#[test]
fn longest_common_directory_no_prefix() -> TestResult {
    let search = gix_pathspec::Search::from_specs(pathspecs(&["tests/a/", "tests/b/", ":!*.sh"]), None, Path::new(""))?;
    assert_eq!(search.common_prefix(), "tests/");
    assert_eq!(search.prefix_directory()?, Path::new(""));
    assert_eq!(
        search.longest_common_directory()?.expect("present").to_string_lossy(),
        "tests/",
        "trailing slashes are not stripped"
    );
    Ok(())
}

#[test]
fn longest_common_directory_with_prefix() -> TestResult {
    let search = gix_pathspec::Search::from_specs(
        pathspecs(&["tests/a/", "tests/b/", ":!*.sh"]),
        Some(Path::new("a/b")),
        Path::new(""),
    )?;
    assert_eq!(search.common_prefix(), "a/b/tests/");
    assert_eq!(
        search.prefix_directory()?.to_string_lossy(),
        "a/b",
        "trailing slashes are not contained"
    );
    assert_eq!(
        search.longest_common_directory()?.expect("present").to_string_lossy(),
        "a/b/tests/",
        "trailing slashes are present, they don't matter"
    );
    Ok(())
}

#[test]
fn init_with_exclude() -> TestResult {
    let search = gix_pathspec::Search::from_specs(pathspecs(&["tests/", ":!*.sh"]), None, Path::new(""))?;
    assert_eq!(search.patterns().count(), 2, "nothing artificial is added");
    assert!(
        search.patterns().next().expect("first of two").is_excluded(),
        "re-ordered so that excluded are first"
    );
    assert_eq!(search.common_prefix(), "tests");
    assert_eq!(
        search.prefix_directory()?,
        Path::new(""),
        "there was no prefix during initialization"
    );
    assert_eq!(
        search.longest_common_directory()?,
        Some(Path::new("tests").into()),
        "but this works here, and it should be tested"
    );
    assert!(
        search.can_match_relative_path("tests".into(), Some(true)),
        "prefix matches"
    );
    assert!(
        !search.can_match_relative_path("test".into(), Some(true)),
        "prefix can not be shorter"
    );
    assert!(!search.can_match_relative_path("outside-of-tests".into(), None));
    Ok(())
}

#[test]
fn no_pathspecs_respect_prefix() -> TestResult {
    let mut search = gix_pathspec::Search::from_specs([], Some(Path::new("a")), Path::new(""))?;
    assert_eq!(
        search.patterns().count(),
        1,
        "we get an artificial pattern to get the prefix"
    );
    assert!(
        search
            .pattern_matching_relative_path("hello".into(), None, &mut no_attrs)?
            .is_none(),
        "not the right prefix"
    );
    assert!(!search.can_match_relative_path("hello".into(), None));
    let m = search
        .pattern_matching_relative_path("a/b".into(), None, &mut no_attrs)?
        .expect("match");
    assert_eq!(
        m.pattern.prefix_directory(),
        "a",
        "the prefix directory matched verbatim"
    );
    assert_eq!(m.kind, Prefix, "the common path also works like a prefix");
    assert!(search.can_match_relative_path("a/".into(), Some(true)));
    assert!(search.can_match_relative_path("a".into(), Some(true)));
    assert!(!search.can_match_relative_path("a".into(), Some(false)));
    assert!(search.can_match_relative_path("a".into(), None), "simple prefix search");

    Ok(())
}

#[test]
fn prefixes_are_always_case_sensitive() -> TestResult {
    let path = gix_testtools::scripted_fixture_read_only("match_baseline_files.sh")?.join("paths");
    let items = baseline::parse_paths(path)?;

    for (spec, prefix, common_prefix, expected, expected_common_dir) in [
        (
            ":(icase)bar",
            "FOO",
            "FOO",
            &["FOO/BAR", "FOO/bAr", "FOO/bar"] as &[_],
            "FOO",
        ),
        (":(icase)bar", "F", "F", &[], "F"),
        (":(icase)bar", "FO", "FO", &[], "FO"),
        (":(icase)../bar", "fOo", "", &["BAR", "bAr", "bar"], ""),
        ("../bar", "fOo", "bar", &["bar"], ""),
        ("    ", "", "    ", &["    "], ""),    // whitespace can match verbatim
        ("  hi*", "", "  hi", &["  hi  "], ""), // whitespace can match with globs as well
        (":(icase)../bar", "fO", "", &["BAR", "bAr", "bar"], ""), // prefixes are virtual, and don't have to exist at all.
        (
            ":(icase)../foo/bar",
            "FOO",
            "",
            &[
                "FOO/BAR", "FOO/bAr", "FOO/bar", "fOo/BAR", "fOo/bAr", "fOo/bar", "foo/BAR", "foo/bAr", "foo/bar",
            ],
            "",
        ),
        ("../foo/bar", "FOO", "foo/bar", &["foo/bar"], ""),
        (
            ":(icase)../foo/../fOo/bar",
            "FOO",
            "",
            &[
                "FOO/BAR", "FOO/bAr", "FOO/bar", "fOo/BAR", "fOo/bAr", "fOo/bar", "foo/BAR", "foo/bAr", "foo/bar",
            ],
            "",
        ),
        ("../foo/../fOo/BAR", "FOO", "fOo/BAR", &["fOo/BAR"], ""),
    ] {
        let mut search = gix_pathspec::Search::from_specs(
            gix_pathspec::parse(spec.as_bytes(), Default::default()),
            Some(Path::new(prefix)),
            Path::new(""),
        )?;
        assert_eq!(search.common_prefix(), common_prefix, "{spec} {prefix}");
        assert_eq!(search.prefix_directory()?, Path::new(expected_common_dir));
        let actual: Vec<_> = items
            .iter()
            .filter(|relative_path| {
                search
                    .pattern_matching_relative_path(relative_path.as_str().into(), Some(false), &mut no_attrs)
                    .expect("no attributes to load")
                    .is_some()
            })
            .collect();
        assert_eq!(actual, expected, "{spec} {prefix}");
    }

    let search = gix_pathspec::Search::from_specs(
        gix_pathspec::parse(":(icase)bar".as_bytes(), Default::default()),
        Some(Path::new("FOO")),
        Path::new(""),
    )?;
    assert!(
        !search.can_match_relative_path("foo".into(), Some(true)),
        "icase does not apply to the prefix"
    );
    assert!(search.can_match_relative_path("FOO".into(), Some(true)));
    assert!(
        !search.can_match_relative_path("FOO/ba".into(), Some(true)),
        "a full match is needed"
    );
    assert!(search.can_match_relative_path("FOO/bar".into(), Some(true)));
    Ok(())
}

#[test]
fn common_prefix() -> TestResult {
    for (specs, prefix, expected_common_prefix, expected_common_dir) in [
        (&["foo/bar", ":(icase)foo/bar"] as &[_], None, "", ""),
        (&["foo/bar", "foo"], None, "foo", ""),
        (&["foo/bar/baz", "foo/bar/"], None, "foo/bar", ""), // directory trailing slashes are ignored, but that prefix shouldn't care anyway
        (&[":(icase)bar", ":(icase)bart"], Some("foo"), "foo", "foo"), // only case-sensitive portions count
        (&["bar", "bart"], Some("foo"), "foo/bar", "foo"),   // otherwise everything that matches counts
        (&["bar", "bart", "ba"], Some("foo"), "foo/ba", "foo"),
    ] {
        let search = gix_pathspec::Search::from_specs(
            specs
                .iter()
                .map(|s| gix_pathspec::parse(s.as_bytes(), Default::default()).expect("valid")),
            prefix.map(Path::new),
            Path::new(""),
        )?;
        assert_eq!(search.common_prefix(), expected_common_prefix, "{specs:?} {prefix:?}");
        assert_eq!(
            search.prefix_directory()?,
            Path::new(expected_common_dir),
            "{specs:?} {prefix:?}"
        );
    }
    Ok(())
}

#[test]
fn files() -> TestResult {
    baseline::run("file", false, baseline::files).map_err(Into::into)
}

fn pathspecs(input: &[&str]) -> Vec<gix_pathspec::Pattern> {
    input
        .iter()
        .map(|pattern| gix_pathspec::parse(pattern.as_bytes(), Default::default()).expect("known to be valid"))
        .collect()
}

mod baseline {
    use crate::Result;
    use std::path::{Path, PathBuf};

    use bstr::{BString, ByteSlice};

    pub struct Item {
        path: String,
        is_gitlink: bool,
    }

    pub fn run(
        name: &str,
        items_are_dirs: bool,
        init: impl FnOnce() -> Result<(PathBuf, Vec<Item>, Vec<Expected>)>,
    ) -> Result {
        let (root, items, expected) = init()?;
        let mut collection = Default::default();
        let attrs =
            gix_attributes::Search::new_globals(Some(root.join(".gitattributes")), &mut Vec::new(), &mut collection)?;
        let tests = expected.len();
        for expected in expected {
            let mut search =
                gix_pathspec::Search::from_specs(expected.pathspecs, expected.prefix.map(Path::new), Path::new(""))?;
            let mut actual = Vec::new();
            for item in &items {
                let path = item.path.as_str().into();
                let mut attributes =
                    |rela_path: &bstr::BStr, case, is_dir, out: &mut gix_attributes::search::Outcome| {
                        out.initialize(&collection);
                        attrs.pattern_matching_relative_path(rela_path, case, Some(is_dir), out);
                        Ok(())
                    };
                let matched = if items_are_dirs {
                    search.pattern_matching_relative_path(path, Some(true), &mut attributes)?
                } else {
                    search.pattern_matching_index_entry(path, item.is_gitlink, &mut attributes)?
                };
                if matched.is_some_and(|m| !m.is_excluded()) {
                    actual.push(item.path.clone());
                }
            }
            let matches_expectation = actual == expected.matches;
            assert_eq!(
                matches_expectation,
                expected.is_consistent,
                "{} (prefix {:?}) - {actual:?} == {:?}",
                search.patterns().map(|p| format!("{p}")).collect::<Vec<_>>().join(", "),
                expected.prefix,
                expected.matches
            );
        }
        eprintln!("{tests} {name} matches OK");
        Ok(())
    }

    #[derive(Debug)]
    pub struct Expected {
        pub pathspecs: Vec<gix_pathspec::Pattern>,
        pub matches: Vec<String>,
        pub prefix: Option<&'static str>,
        /// If true, this means that the baseline is different from what we get, and that our solution is consistent with the rules.
        pub is_consistent: bool,
    }

    pub fn parse_paths(path: PathBuf) -> std::io::Result<Vec<String>> {
        let buf = std::fs::read(path)?;
        Ok(buf.lines().map(BString::from).map(|s| s.to_string()).collect())
    }

    fn parse_blocks(input: &[u8], parse_matches: impl Fn(&[u8]) -> Vec<String>) -> Vec<Expected> {
        input
            .split(|b| *b == b';')
            .filter(|b| !b.is_empty())
            .map(move |block| {
                let mut lines = block.lines();
                let mut is_inconsistent = false;
                let pathspecs = lines
                    .next()
                    .expect("pathspec")
                    .split(|b| *b == b'+')
                    .filter(|spec| {
                        is_inconsistent = spec.as_bstr() == "git-inconsistency";
                        !is_inconsistent
                    })
                    .filter(|s| !s.trim().is_empty())
                    .map(|pathspec| gix_pathspec::parse(pathspec.trim(), Default::default()).expect("valid pathspec"))
                    .collect();
                Expected {
                    pathspecs,
                    matches: parse_matches(lines.as_bytes()),
                    prefix: None,
                    is_consistent: !is_inconsistent,
                }
            })
            .collect()
    }

    mod submodule {
        use bstr::ByteSlice;

        pub fn matches_from_status(input: &[u8]) -> impl Iterator<Item = (bool, String)> + '_ {
            input.lines().map(|line| {
                let matches = line[0] == b' ';
                assert_eq!(!matches, line[0] == b'-');
                let mut tokens = line[1..].split(|b| *b == b' ').skip(1);
                let path = tokens.next().expect("path").to_str().expect("valid UTF-8");
                (matches, path.to_owned())
            })
        }

        pub fn parse_expected(input: &[u8]) -> Vec<super::Expected> {
            super::parse_blocks(input, |block| {
                matches_from_status(block)
                    .filter_map(|(matches, module_path)| matches.then_some(module_path))
                    .collect()
            })
        }
    }

    mod files {
        use bstr::{BString, ByteSlice};
        pub fn parse_expected(input: &[u8]) -> Vec<super::Expected> {
            super::parse_blocks(input, |block| {
                block.lines().map(BString::from).map(|s| s.to_string()).collect()
            })
        }
    }

    pub fn directories() -> Result<(PathBuf, Vec<Item>, Vec<Expected>)> {
        let root = gix_testtools::scripted_fixture_read_only("match_baseline_dirs.sh")?.join("parent");
        let buf = std::fs::read(root.join("paths"))?;
        let items = submodule::matches_from_status(&buf)
            .map(|(_matches, path)| Item {
                path,
                is_gitlink: false,
            })
            .collect();
        let expected = submodule::parse_expected(&std::fs::read(root.join("baseline.git"))?);
        Ok((root, items, expected))
    }

    pub fn files() -> Result<(PathBuf, Vec<Item>, Vec<Expected>)> {
        let root = gix_testtools::scripted_fixture_read_only("match_baseline_files.sh")?;
        let gitlinks = parse_paths(root.join("gitlinks"))?;
        let items = parse_paths(root.join("paths"))?
            .into_iter()
            .map(|path| Item {
                is_gitlink: gitlinks.contains(&path),
                path,
            })
            .collect();
        let mut expected = files::parse_expected(&std::fs::read(root.join("baseline.git"))?);
        expected.extend(
            files::parse_expected(&std::fs::read(root.join("baseline-module.git"))?)
                .into_iter()
                .map(|case| Expected {
                    prefix: Some("module"),
                    ..case
                }),
        );
        Ok((root, items, expected))
    }
}

fn no_attrs(
    _: &BStr,
    _: gix_glob::pattern::Case,
    _: bool,
    _: &mut gix_attributes::search::Outcome,
) -> gix_error::Result<()> {
    unreachable!("must not be called")
}
