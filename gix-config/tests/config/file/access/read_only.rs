use crate::TestResult;
use std::fs;

use bstr::{BString, ByteSlice};
use gix_config::{
    Boolean, Color, File, Integer, color,
    file::{Metadata, SectionFilter, init},
    integer, path,
};

use crate::file::bstring;

fn lookup_error(err: gix_config::lookup::Error<gix_error::Error>) -> gix_error::Error {
    err.into_error()
}

#[test]
fn typed_lookup_errors_can_be_erased() -> TestResult {
    let mut error_snapshots = Vec::new();
    use gix_error::ResultExt;

    let config = File::try_from("[core]\nvalue = invalid\n")?;
    for result in [
        config.value::<Boolean>("core.value").map(|_| ()),
        config.value::<Integer>("core.value").map(|_| ()),
        config.value::<Color>("core.value").map(|_| ()),
        config.values::<Boolean>("core.value").map(|_| ()),
        config.values::<Integer>("core.value").map(|_| ()),
        config.values::<Color>("core.value").map(|_| ()),
    ] {
        let err = result
            .map_err(gix_config::lookup::Error::into_error)
            .or_erased()
            .expect_err("invalid typed values must fail conversion")
            .into_error();
        error_snapshots.push(gix_testtools::redact_debug_snapshot(&(err), &[]));
        assert!(err.is_validation(), "erasure retains the conversion error");
    }
    let err = config
        .value::<Boolean>("core.missing")
        .expect_err("the key does not exist")
        .into_error();
    insta::assert_debug_snapshot!(err, "erasure retains missing-value classification", @"The key does not exist in the requested section");
    assert!(err.is_not_found(), "erasure retains missing-value classification");
    insta::assert_debug_snapshot!(error_snapshots, "typed lookup errors can be erased", @r#"
    [
        Booleans need to be 'no', 'off', 'false', '' or 'yes', 'on', 'true' or any number, input="invalid",
        Integers needs to be positive or negative numbers which may have a suffix like 1k, 42, or 50G, input="invalid",
        Colors are specific color values and their attributes, like 'brightred', or 'blue', input="invalid",
        Booleans need to be 'no', 'off', 'false', '' or 'yes', 'on', 'true' or any number, input="invalid",
        Integers needs to be positive or negative numbers which may have a suffix like 1k, 42, or 50G, input="invalid",
        Colors are specific color values and their attributes, like 'brightred', or 'blue', input="invalid",
    ]
    "#);
    Ok(())
}

#[test]
fn string_implicit_distinguishes_missing_implicit_and_explicit_values() -> TestResult {
    for lossy in [false, true] {
        let config = File::from_bytes_no_includes(
            br#"
            [core]
                implicit
                empty =
                quoted = ""
                value = "hello world"
            "#,
            Metadata::api(),
            init::Options {
                lossy,
                ..Default::default()
            },
        )?;
        assert_eq!(config.string_implicit("core.missing"), None, "a missing key is absent");
        assert_eq!(config.string_implicit("missing.value"), None,);
        assert_eq!(config.string_implicit("core.missing.value"), None,);
        assert_eq!(config.string_implicit("invalid"), None, "invalid keys are absent");
        assert_eq!(
            config.string_implicit("core.implicit"),
            Some(None),
            "an implicit value is present without value bytes"
        );
        for key in ["core.empty", "core.quoted"] {
            assert_eq!(
                config.string_implicit(key),
                Some(Some(bstring(""))),
                "explicit empty values are distinct from implicit values"
            );
        }
        assert_eq!(
            config.string_implicit("core.value"),
            Some(Some(bstring("hello world"))),
            "explicit values are normalized"
        );
    }
    Ok(())
}

#[test]
fn strings_implicit_preserves_occurrences_in_order() -> TestResult {
    for lossy in [false, true] {
        let config = File::from_bytes_no_includes(
            br#"
            [core]
                value = first
                value
                unrelated = ignored
                value =
            [core "named"]
                value = ignored
            [core]
                VALUE = "hello \
world"
                value
            "#,
            Metadata::api(),
            init::Options {
                lossy,
                ..Default::default()
            },
        )?;
        assert_eq!(
            config.strings_implicit("CORE.VALUE"),
            Some(vec![
                Some(bstring("first")),
                None,
                Some(bstring("")),
                Some(bstring("hello world")),
                None
            ]),
            "matching sections contribute normalized values in order, preserving each implicit occurrence"
        );
        assert_eq!(
            config.strings("core.value"),
            Some(vec![
                bstring("first"),
                bstring(""),
                bstring(""),
                bstring("hello world"),
                bstring("")
            ]),
            "the existing plural lookup still represents implicit entries as empty strings"
        );
        assert_eq!(config.strings_implicit("core.missing"), None, "no matching occurrences");
        assert_eq!(config.strings_implicit("invalid"), None, "invalid keys are absent");
    }
    Ok(())
}

#[test]
fn string_implicit_respects_precedence_and_subsections() -> TestResult {
    for (input, expected) in [
        (
            "
            [core]
                value = first
                value
            ",
            None,
        ),
        (
            "
            [core]
                value
                value = last
            ",
            Some("last"),
        ),
        (
            "
            [core]
                value = first
            [core]
                value
            ",
            None,
        ),
        (
            "
            [core]
                value
            [core]
                value = last
            ",
            Some("last"),
        ),
        (
            "
            [core]
                value
            [core]
                value =
            ",
            Some(""),
        ),
    ] {
        let config = File::try_from(
            format!(
                r#"
                {input}
                [core]
                    other = ignored
                [CORE "named"]
                    VALUE = subsection
                "#
            )
            .as_str(),
        )?;
        assert_eq!(
            config.string_implicit("CORE.VALUE"),
            Some(expected.map(bstring)),
            "the last occurrence wins, even if implicit; sections without the key and named subsections are skipped"
        );
        assert_eq!(
            config.string_implicit_by(String::from("core"), None, String::from("value")),
            Some(expected.map(bstring)),
            "component lookups accept owned names and resolve only sections without a subsection"
        );
        assert_eq!(
            config.string_implicit_by("core", "named", "value"),
            Some(Some(bstring("subsection"))),
            "named subsections are resolved independently"
        );
        assert_eq!(
            config.string_implicit("core.Named.value"),
            None,
            "subsection names remain case-sensitive"
        );
    }
    Ok(())
}

#[test]
fn implicit_strings_filter_section_metadata() -> TestResult {
    fn lookup(config: &File, filter: impl SectionFilter) -> Option<Option<BString>> {
        config.string_implicit_filter("core.value", filter)
    }

    let mut config = File::try_from(
        "
        [core]
            value = first
        ",
    )?;
    config.append(File::from_bytes_no_includes(
        b"
        [core]
            value =
            value
        [core]
            other = ignored
        ",
        Metadata::from(gix_config::Source::Local),
        Default::default(),
    )?)?;
    assert_eq!(
        config.string_implicit_filter("core.value", |_| true),
        Some(None),
        "an accepted implicit value overrides earlier explicit values"
    );
    let mut rejected = false;
    assert_eq!(
        lookup(&config, |meta| {
            let accept = meta.source == gix_config::Source::Api;
            rejected |= !accept;
            accept
        }),
        Some(Some(bstring("first"))),
        "a rejected implicit value does not hide an earlier accepted value"
    );
    assert!(rejected, "the stateful filter observed a rejected section");
    assert_eq!(
        config.string_implicit_filter_by("core", None, "value", |meta| meta.source == gix_config::Source::Api),
        Some(Some(bstring("first"))),
        "component lookups use the same metadata filter"
    );
    assert_eq!(
        config.string_implicit_filter_by("core", None, "value", |meta| meta.source == gix_config::Source::Local),
        Some(None),
        "component lookups retain accepted implicit values"
    );
    assert_eq!(
        config.string_implicit_filter("core.value", |_| false),
        None,
        "rejecting all sections makes the key absent"
    );
    assert_eq!(
        config.string_implicit_filter("core.missing", |_| true),
        None,
        "accepted sections without the key do not produce a value"
    );
    assert_eq!(
        config.strings_implicit_filter("core.value", |meta| meta.source == gix_config::Source::Api),
        Some(vec![Some(bstring("first"))]),
        "plural lookups exclude occurrences in rejected sections"
    );
    assert_eq!(
        config.strings_implicit_filter_by("core", None, "value", |meta| meta.source == gix_config::Source::Local),
        Some(vec![Some(bstring("")), None]),
        "component lookups preserve the order of accepted empty and implicit values"
    );
    assert_eq!(
        config.strings_implicit_filter("core.value", |_| false),
        None,
        "rejecting all sections makes the plural lookup absent"
    );
    Ok(())
}

#[test]
fn integer_accessors_apply_suffixes() -> TestResult {
    let config = File::try_from("[core]\nvalue = -2k\nvalue = 0x10m\n")?;
    assert_eq!(
        config.integer("core.value")?,
        Some(16 * 1024 * 1024),
        "single-value access parses and multiplies the last value"
    );
    assert_eq!(
        config.integers("core.value")?,
        Some(vec![-2048, 16 * 1024 * 1024]),
        "multi-value access parses and multiplies every value"
    );
    assert_eq!(config.integer("core.missing")?, None, "missing values are still absent");
    assert_eq!(config.integers("core.missing")?, None, "missing lists are still absent");
    assert_eq!(
        config.integer_filter("core.value", |_| false)?,
        None,
        "single-value access still respects metadata filters"
    );
    assert_eq!(
        config.integers_filter("core.value", |_| false)?,
        None,
        "multi-value access still respects metadata filters"
    );
    Ok(())
}

#[test]
fn integer_accessors_retain_classification_and_input() -> TestResult {
    for input in [
        b"invalid".as_slice(),
        b"9223372036854775808",
        b"8589934592g",
        b"-8589934593g",
        b"\xff",
    ] {
        let mut bytes = b"[core]\nvalue = 1\nvalue = ".to_vec();
        bytes.extend_from_slice(input);
        let config = File::from_bytes_no_includes(&bytes, Metadata::api(), Default::default())?;
        for err in [
            config.integer("core.value").expect_err("the last integer is invalid"),
            config
                .integers("core.value")
                .expect_err("one of the integers is invalid"),
        ] {
            assert!(err.is_validation(), "integer accessors preserve parser classification");
            assert_eq!(
                err.metadata().find_map(|metadata| metadata.get("input")),
                Some(&gix_error::MetadataValue::Bytes(input.into())),
                "integer accessors retain the original invalid value bytes"
            );
        }
    }
    Ok(())
}

#[test]
fn parsed_section_header_legacy_check_uses_backing_buffer() -> TestResult {
    let config = File::try_from(
        "[remote.origin]\n\turl = https://example.com\n[remote \"upstream\"]\n\turl = https://example.com\n",
    )?;
    let sections = config.sections().collect::<Vec<_>>();

    assert!(sections[0].header().is_legacy());
    assert!(!sections[1].header().is_legacy());

    Ok(())
}

#[test]
fn subsection_names_distinguish_lookup_keys_from_original_spelling() -> TestResult {
    for (input, canonical, original) in [
        ("[remote.Origin]", Some("origin"), Some("Origin")),
        ("[remote.origin]", Some("origin"), Some("origin")),
        (r#"[remote "Origin"]"#, Some("Origin"), Some("Origin")),
        (
            r#"[remote "escaped\"Origin"]"#,
            Some("escaped\"Origin"),
            Some("escaped\"Origin"),
        ),
        ("[remote.]", Some(""), Some("")),
        (r#"[remote ""]"#, Some(""), Some("")),
        ("[remote]", None, None),
    ] {
        let config = File::try_from(input)?;
        let header = config.sections().next().expect("one parsed header").header();
        assert_eq!(
            header.subsection_name(),
            canonical.map(|name| name.as_bytes().as_bstr()),
            "lookup names follow Git's legacy and quoted case rules for {input}"
        );
        assert_eq!(
            header.subsection_name_original(),
            original.map(|name| name.as_bytes().as_bstr()),
            "original names preserve legacy case and decode quoted escapes for {input}"
        );
        assert_eq!(
            header.to_bstring(),
            input,
            "serialization preserves the exact header syntax"
        );
    }
    Ok(())
}

#[test]
fn legacy_subsection_is_looked_up_in_lower_case() -> TestResult {
    let config = File::try_from(
        r#"
        [Remote.Origin]
            url = https://example.com
        "#,
    )?;

    let header = config.sections().next().expect("one section").header();
    assert_eq!(
        header.subsection_name(),
        Some("origin".into()),
        "lookup consumers receive a borrowed canonical name"
    );
    assert_eq!(
        config.section("remote", header.subsection_name())?.value("url"),
        Some("https://example.com".into()),
        "the established name accessor can be passed directly to a lookup"
    );
    assert_eq!(
        header.to_bstring(),
        "[Remote.Origin]",
        "serialization retains legacy spelling"
    );

    assert_eq!(
        config.string("remote.origin.url").map(|url| url.to_string()),
        Some("https://example.com".to_string()),
        "git turns legacy subsection names into lower case"
    );
    assert_eq!(
        config.string("remote.Origin.url").map(|url| url.to_string()),
        None,
        "git compares subsection names case-sensitively, also after turning legacy ones into lower case"
    );
    assert_eq!(
        config
            .sections()
            .next()
            .expect("one section")
            .header()
            .subsection_name_original()
            .map(ToString::to_string),
        Some("Origin".to_string()),
        "the original case is kept"
    );
    Ok(())
}

/// Asserts we can cast into all variants of our type
#[test]
fn get_value_for_all_provided_values() -> TestResult {
    let config = r#"
        [core]
            other-quoted = "hello"
        [core]
            bool-explicit = false
            bool-implicit
            integer-no-prefix = 10
            integer-prefix = 10g
            color = brightgreen red \
            bold
            other = hello world
            other-quoted = "hello world"
            location = ~/tmp
            location-quoted = "~/quoted"
            empty-implicit
            empty-equals = 
            empty-explicit = ""
    "#;
    for lossy in [false, true] {
        let config = File::from_bytes_no_includes(
            config.as_bytes(),
            Metadata::api(),
            init::Options {
                lossy,
                ..Default::default()
            },
        )?;

        assert!(!config.value::<Boolean>("core.bool-explicit").map_err(lookup_error)?.0);
        assert!(!config.boolean("core.bool-explicit")?.expect("exists"));
        assert!(!config.boolean("core.bool-explicit")?.expect("exists"));

        assert!(
            config.value::<Boolean>("core.bool-implicit").is_err(),
            "this cannot work like in git as the original value isn't there for us"
        );
        assert!(
            config.boolean("core.bool-implicit")?.expect("present"),
            "implicit booleans resolve to being true"
        );
        assert_eq!(
            config.string("core.bool-implicit"),
            None,
            "unset values are not present"
        );
        assert_eq!(
            config.string("core.empty-implicit"),
            None,
            "mere presence is at most a boolean"
        );
        assert_eq!(
            config.path("core.empty-implicit"),
            None,
            "mere presence is at most a boolean"
        );
        assert_eq!(
            config.string("core.empty-equals"),
            Some(bstring("")),
            "mere presence with equal sign is always the empty implicit string"
        );
        assert!(config.path("core.empty-equals").is_some(), "this is an empty path…");
        assert_eq!(
            config.string("core.empty-explicit"),
            Some(bstring("")),
            "and so is an explicit empty string"
        );
        assert!(
            config.path("core.empty-explicit").is_some(),
            "and so is an explicit empty path"
        );
        assert_eq!(
            config.strings("core.bool-implicit").expect("present"),
            &[bstring("")],
            "unset values show up as empty within a string array"
        );
        assert_eq!(config.strings("core.bool-implicit").expect("present"), &[bstring("")]);

        assert_eq!(config.string("doesn't.exist"), None);

        assert_eq!(
            config
                .value::<Integer>("core.integer-no-prefix")
                .map_err(lookup_error)?,
            Integer {
                value: 10,
                suffix: None
            }
        );

        assert_eq!(
            config
                .value::<Integer>("core.integer-no-prefix")
                .map_err(lookup_error)?,
            Integer {
                value: 10,
                suffix: None
            }
        );

        assert_eq!(
            config.value::<Integer>("core.integer-prefix").map_err(lookup_error)?,
            Integer {
                value: 10,
                suffix: Some(integer::Suffix::Gibi),
            }
        );

        assert_eq!(
            config.value::<Color>("core.color").map_err(lookup_error)?,
            Color {
                foreground: Some(color::Name::BrightGreen),
                background: Some(color::Name::Red),
                attributes: color::Attribute::BOLD
            }
        );

        {
            let string = config.value::<BString>("core.other")?;
            assert_eq!(string, bstring("hello world"));
        }

        assert_eq!(config.string("core.other-quoted").unwrap(), bstring("hello world"));

        {
            let strings = config.strings("core.other-quoted").unwrap();
            assert_eq!(strings, vec![bstring("hello"), bstring("hello world")]);
        }

        {
            let value = config.string("core.other").expect("present");
            assert_eq!(value, "hello world");
        }
        assert_eq!(config.string("core.other-quoted").expect("present"), "hello world");

        {
            let actual = config.value::<gix_config::Path>("core.location")?;
            assert_eq!(&*actual, "~/tmp", "no interpolation occurs when querying a path");

            let home = std::env::current_dir()?;
            let expected = home.join("tmp");
            assert_eq!(
                actual
                    .interpolate(path::interpolate::Context {
                        home_dir: home.as_path().into(),
                        ..Default::default()
                    })
                    .unwrap(),
                expected
            );
        }

        let actual = config.path("core.location").expect("present");
        assert_eq!(&*actual, "~/tmp");
        let actual = config.path("core.location").expect("present");
        assert_eq!(&*actual, "~/tmp");

        let actual = config.path("core.location-quoted").expect("present");
        assert_eq!(&*actual, "~/quoted");

        let actual = config.value::<gix_config::Path>("core.location-quoted")?;
        assert_eq!(&*actual, "~/quoted", "but the path is unquoted");
    }

    Ok(())
}

#[test]
fn get_value_looks_up_all_sections_before_failing() -> TestResult {
    let config = r#"
        [core]
            bool-explicit = false
            bool-implicit = false
        [core]
            bool-implicit
    "#;

    let file = File::try_from(config)?;

    // Checks that we check the last entry first still
    assert!(
        !file.value::<Boolean>("core.bool-implicit").map_err(lookup_error)?.0,
        "implicit bool is invisible to `value` and boolean is the only value we want. Would have to special case it."
    );
    assert!(
        file.boolean("core.bool-implicit")?.expect("present"),
        "correct handling of booleans is implemented specifically"
    );

    assert!(
        !file.value::<Boolean>("core.bool-explicit").map_err(lookup_error)?.0,
        "explicit values always work"
    );

    Ok(())
}

#[test]
fn interpreted_values_can_be_returned_with_their_sections() -> TestResult {
    let file = File::try_from(
        "[core]\n\
         a=1\n\
         a=2\n\
         [core]\n\
         a=3\n",
    )?;
    let section_ids: Vec<_> = file.sections().map(|section| section.id()).collect();

    let (value, section) = file.value_with_section::<Integer>("core.a").map_err(lookup_error)?;
    assert_eq!(value.value, 3);
    assert_eq!(section.id(), section_ids[1]);

    let values = file.values_with_sections::<Integer>("core.a").map_err(lookup_error)?;
    let actual: Vec<_> = values
        .into_iter()
        .map(|(value, section)| (value.value, section.id()))
        .collect();
    assert_eq!(actual, [(1, section_ids[0]), (2, section_ids[0]), (3, section_ids[1])]);

    let (value, section) = file
        .value_with_section_by::<Integer>("core", None, "a")
        .map_err(lookup_error)?;
    assert_eq!((value.value, section.id()), (3, section_ids[1]));
    assert_eq!(
        file.values_with_sections_by::<Integer>("core", None, "a")
            .map_err(lookup_error)?
            .len(),
        3
    );
    Ok(())
}

#[test]
fn section_names_are_case_insensitive() -> TestResult {
    let config = "[core] a=true";
    let file = File::try_from(config)?;
    assert_eq!(
        file.value::<Boolean>("core.a").map_err(lookup_error)?,
        file.value::<Boolean>("CORE.a").map_err(lookup_error)?
    );

    Ok(())
}

#[test]
fn value_names_are_case_insensitive() -> TestResult {
    let config = "[core]
        a = true
        A = false";
    let file = File::try_from(config)?;
    assert_eq!(file.values::<Boolean>("core.a").map_err(lookup_error)?.len(), 2);
    assert_eq!(
        file.value::<Boolean>("core.a").map_err(lookup_error)?,
        file.value::<Boolean>("core.A").map_err(lookup_error)?
    );

    Ok(())
}

#[test]
fn section_value_access_is_case_insensitive() -> TestResult {
    let file = File::try_from("[core]\nMixedCase = one\nMIXEDCASE = two")?;
    let section = file.section("core", None)?;

    assert_eq!(section.values("mixedcase"), vec![bstring("one"), bstring("two")]);
    assert_eq!(section.value("mIxEdCaSe"), Some(bstring("two")));
    assert!(section.contains_value_name("mixedcase"));
    Ok(())
}

#[test]
fn single_section() {
    let config = File::try_from("[core]\na=b\nc").unwrap();
    let first_value = config.string("core.a").unwrap();
    assert_eq!(first_value, bstring("b"));

    assert!(
        config.raw_value("core.c").is_err(),
        "value is considered false as it is without '=', so it's like not present"
    );

    assert!(
        config.boolean("core.c").expect("present").unwrap(),
        "asking for a boolean is true true, as per git rules"
    );
}

#[test]
fn sections_by_name() -> TestResult {
    let config = r#"
    [core]
        repositoryformatversion = 0
        filemode = true
        bare = false
        logallrefupdates = true
    [remote "origin"]
        url = git@github.com:GitoxideLabs/gitoxide.git
        fetch = +refs/heads/*:refs/remotes/origin/*
    "#;

    let config = File::try_from(config)?;
    let value = config.string_by("remote", Some("origin".into()), "url").unwrap();
    assert_eq!(value, bstring("git@github.com:GitoxideLabs/gitoxide.git"));
    Ok(())
}

#[test]
fn sections_by_name_ignores_subsections_and_preserves_file_order() -> TestResult {
    let config = File::try_from(
        "[remote] marker=plain\n\
         [other] marker=unrelated\n\
         [REMOTE \"origin\"] marker=origin\n\
         [remote \"upstream\"] marker=upstream\n\
         [remote] marker=last\n",
    )?;

    let markers: Vec<_> = config
        .sections_by_name("Remote")
        .expect("remote sections exist case-insensitively")
        .map(|section| section.value("marker").expect("each matching section has a marker"))
        .collect();
    assert_eq!(
        markers,
        [
            bstring("plain"),
            bstring("origin"),
            bstring("upstream"),
            bstring("last")
        ],
        "plain and subsection sections are returned in file order"
    );
    Ok(())
}

#[test]
fn unknown_section() -> TestResult {
    let config = File::default();
    let err = config.section("missing", None).unwrap_err();
    assert!(err.is_not_found());
    insta::assert_debug_snapshot!(err, "unknown section", @"The requested section does not exist");

    let config = r#"
    [present]
        key = false
    "#;
    let mut config = File::try_from(config)?;
    let err = config.section("present", Some("subsection".into())).unwrap_err();
    assert!(err.is_not_found());
    insta::assert_debug_snapshot!(err, "unknown section", @"The requested subsection does not exist");

    config.set_raw_value_by("present", "subsection", "key", "value")?;
    assert!(config.section("present", Some("subsection".into())).is_ok());

    config.set_raw_value_by("new", "subsection", "key", "value")?;
    assert!(config.section("new", Some("subsection".into())).is_ok());

    for id in config.sections_and_ids().map(|(_, id)| id).collect::<Vec<_>>() {
        assert!(config.remove_section_by_id(id).is_some());
    }
    let err = config.section("present", None).unwrap_err();
    assert!(err.is_not_found());
    insta::assert_debug_snapshot!(err, "unknown section", @"The requested section does not exist");

    Ok(())
}

#[test]
fn multi_line_value_plain() {
    let config = r#"
[alias]
   save = !git status \
        && git add -A \
        && git commit -m \"$1\" \
        && git push -f \
        && git log -1 \
        && :            # comment
    "#;

    let config = File::try_from(config).unwrap();

    let expected = r#"!git status         && git add -A         && git commit -m "$1"         && git push -f         && git log -1         && :"#;
    assert_eq!(config.raw_value("alias.save").unwrap(), expected);
    assert_eq!(config.string("alias.save").unwrap(), expected);
}

#[test]
fn complex_quoted_values() {
    let config = r#"
    [core]
            escape-sequence = "hi\nho\n\tthere\bi\\\" \""
"#;
    let config = File::try_from(config).unwrap();
    let expected = "hi\nho\n\tthere\x08i\\\" \"";
    assert_eq!(
        config.raw_value("core.escape-sequence").unwrap(),
        expected,
        "raw_value is normalized; `\\b` is the backspace character (0x08)"
    );
    assert_eq!(
        config.string("core.escape-sequence").unwrap(),
        expected,
        "…and so is the comfort API"
    );
}

#[test]
fn multi_line_value_outer_quotes_unescaped_inner_quotes() {
    let config = r#"
[alias]
   save = "!f() { \
           git status; \
           git add -A; \
           git commit -m "$1"; \
           git push -f; \
           git log -1;  \
        }; \
        f;  \
        unset f"
"#;
    let config = File::try_from(config).unwrap();
    let expected = r#"!f() {            git status;            git add -A;            git commit -m $1;            git push -f;            git log -1;          };         f;          unset f"#;
    assert_eq!(config.raw_value("alias.save").unwrap(), expected);
}

#[test]
fn multi_line_value_outer_quotes_escaped_inner_quotes() {
    let config = r#"
[alias]
   save = "!f() { \
           git status; \
           git add -A; \
           git commit -m \"$1\"; \
           git push -f; \
           git log -1;  \
        }; \
        f;  \
        unset f"
"#;
    let config = File::try_from(config).unwrap();
    let expected = r#"!f() {            git status;            git add -A;            git commit -m "$1";            git push -f;            git log -1;          };         f;          unset f"#;
    assert_eq!(config.raw_value("alias.save").unwrap(), expected);
}

#[test]
fn multi_line_value_with_empty_continuation_line() {
    for config in [
        "[core]\n\tk = abc\\\n\n",
        "[core]\n\tk = abc\\\n; comment\n",
        "[core]\n\tk = abc\\\n",
        "[core]\n\tk = abc\\",
        "[core]\n\tk = abc\\\n\n[other]\n",
        "[core]\r\n\tk = abc\\\r\n",
    ] {
        let file = File::try_from(config).unwrap();
        assert_eq!(
            file.raw_values("core.k").unwrap(),
            vec![bstring("abc")],
            "Git reports only `abc` for {config}, as a continuation line that is empty ends the value"
        );
    }

    let config = "[core]\n\tk = abc\\\n\tk = def\n";
    let file = File::try_from(config).unwrap();
    assert_eq!(
        file.raw_value("core.k").unwrap(),
        bstring("abc\tk = def"),
        "Git reports one value, `abc\tk = def`, for {config}, as the next line continues the first value"
    );
}

#[test]
fn multi_line_value_starting_on_a_continuation_line_is_not_indented() -> gix_testtools::TestResult {
    let baseline = crate::scripted_fixture_read_only("make_value_whitespace_baseline.sh")?;
    let baseline = fs::read(baseline.join("baseline.git"))?;
    let baseline = baseline
        .strip_suffix(b"\0")
        .expect("Git's non-empty baseline must end in NUL");

    let mut records = baseline.split(|byte| *byte == 0);
    // Before v2.45 Git replaced literal HT characters in a continued value with spaces, which is
    // why its recorded value for a continuation line indented with a tab is not the value Git
    // reads today. Only that record is unusable there, so the others stay under test.
    let skip_tab_corruption = *gix_testtools::GIT_BASH_VERSION < (2, 45, 0);
    while let Some(description) = records.next() {
        let description = std::str::from_utf8(description)?;
        let config = records.next().expect("each description must be followed by a config");
        let expected = records.next().expect("each config must be followed by Git's value");
        if skip_tab_corruption && description == "indentation-after-content" {
            continue;
        }
        let expected = BString::from(expected);
        let file = File::try_from(config.as_bstr())?;
        assert_eq!(
            file.raw_value("core.k")?,
            expected,
            "gix-config must agree with Git for {description}: {config:?}"
        );
        assert_eq!(
            file.to_bstring(),
            config,
            "semantic whitespace handling must preserve the original bytes for {description}: {config:?}"
        );
    }
    Ok(())
}

#[test]
fn overrides_with_implicit_booleans_work_in_single_section() -> gix_testtools::TestResult {
    let config = r#"
        [a]
            b = false
            b
        "#;
    let config = File::try_from(config)?;
    assert_eq!(config.boolean("a.b")?, Some(true), "empty implicit booleans ");
    Ok(())
}

#[test]
fn implicit_booleans_may_be_followed_by_whitespace() -> TestResult {
    for config in [
        "[a]\n\tb \n",
        "[a]\n\tb\t\n",
        "[a]\n\tb  \n",
        "[a]\n\tb \t \n",
        "[a]\n\tb ",
        "[a]\n\tb \r\n",
        "[a]\n\tb\n",
    ] {
        let file = File::try_from(config)?;
        assert_eq!(
            file.boolean("a.b")?,
            Some(true),
            "Git sees no separator in {config}, so the value is an implicit boolean and thus true"
        );
        assert_eq!(
            file.string("a.b"),
            None,
            "implicit booleans have no value of their own, no matter the whitespace that follows them"
        );
    }

    for config in ["[a]\n\tb =\n", "[a]\n\tb = \n", "[a]\n\tb=\"\"\n", "[a]\n\tb ="] {
        let file = File::try_from(config)?;
        assert_eq!(
            file.boolean("a.b")?,
            Some(false),
            "a separator in {config} makes the value explicitly empty, and an empty value is false"
        );
        assert_eq!(
            file.string("a.b"),
            Some(bstring("")),
            "an explicitly empty value is the empty string"
        );
    }

    Ok(())
}

#[test]
fn overrides_with_implicit_booleans_work_across_sections() -> gix_testtools::TestResult {
    let config = r#"
        [a]
            b = false
        [a]
            b
        "#;
    let config = File::try_from(config)?;
    assert_eq!(config.boolean("a.b")?, Some(true), "empty implicit booleans ");
    Ok(())
}

#[test]
fn section_body_iteration_preserves_implicit_values_and_normalizes_explicit_values() -> TestResult {
    let file = File::try_from(
        r#"[core]
    repeated
    repeated =
    repeated = ""
    Escaped = "a\n\tb\\\""
    continued = one\
two
    # A second implicit value
    repeated
"#,
    )?;
    let body = file.section("core", None)?.body();
    let expected = vec![
        ("repeated".to_owned(), None),
        ("repeated".to_owned(), Some(BString::default())),
        ("repeated".to_owned(), Some(BString::default())),
        ("Escaped".to_owned(), Some(BString::from("a\n\tb\\\""))),
        ("continued".to_owned(), Some(BString::from("onetwo"))),
        ("repeated".to_owned(), None),
    ];
    let mut actual = body.into_iter_implicit();
    assert_eq!(
        actual.by_ref().collect::<Vec<_>>(),
        expected,
        "iteration retains key spelling, duplicates, and implicit values while decoding explicit values"
    );
    assert!(actual.next().is_none(), "the iterator stays exhausted");
    assert_eq!(
        body.into_iter().collect::<Vec<_>>(),
        expected
            .into_iter()
            .map(|(key, value)| (key, value.unwrap_or_default()))
            .collect::<Vec<_>>(),
        "ordinary iteration retains its existing implicit-as-empty behavior"
    );
    Ok(())
}
