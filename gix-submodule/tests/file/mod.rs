use gix_testtools::TestResult;

fn submodule(bytes: &str) -> gix_submodule::File {
    gix_submodule::File::from_bytes(bytes.as_bytes(), None, &Default::default()).expect("valid module")
}

#[test]
fn rejects_settings_from_lines_git_rejects() -> TestResult {
    for invalid in [
        "x url = ../evil",
        r#"[submodule "module"] x url = ../evil"#,
        "br#anch = main",
        "br #comment",
        "br;comment",
    ] {
        let input = format!(
            r#"[submodule "module"]
                path = module
                url = ../good
                {invalid}
            "#,
        );
        assert!(
            gix_submodule::File::from_bytes(input.as_bytes(), None, &Default::default()).is_err(),
            "invalid .gitmodules line {invalid:?} must prevent exposing any submodule settings"
        );
    }

    for input in [
        r#"[submodule "module"] url = ../good
            path = module
        "#,
        r#"[submodule "module"] shallow
            path = module
            url = ../good
        "#,
    ] {
        let modules = gix_submodule::File::from_bytes(input.as_bytes(), None, &Default::default())?;
        assert_eq!(
            modules.url("module".into())?.to_bstring(),
            "../good",
            "Git-compatible header-line settings and implicit booleans retain their URL"
        );
    }
    Ok(())
}

#[test]
fn legacy_names_can_be_used_for_lookup() -> TestResult {
    let mut modules = submodule(
        r#"
        [submodule.Foo]
            path = legacy
            url = https://example.com/legacy.git
        [submodule "foo"]
            path = merged
        [submodule "Foo"]
            path = modern
            url = https://example.com/modern.git
        "#,
    );
    assert_eq!(
        modules.names().map(ToOwned::to_owned).collect::<Vec<_>>(),
        ["foo", "Foo"],
        "legacy names are canonical and deduplicated with equivalent quoted names"
    );
    for name in modules.names() {
        assert!(modules.path(name).is_ok(), "every enumerated name resolves its path");
    }
    assert_eq!(
        modules.name_by_path("merged".into())?,
        Some("foo".into()),
        "legacy [submodule.Foo] and quoted [submodule \"foo\"] share the canonical name foo, so the later quoted section supplies the path merged"
    );
    modules.append_submodule_overrides(&gix_config::File::try_from(
        "
        [submodule.FOO]
            url = https://example.com/override.git
        ",
    )?)?;
    assert_eq!(
        modules.url("foo".into())?.to_bstring(),
        "https://example.com/override.git",
        "copied overrides use canonical names too"
    );
    Ok(())
}

mod is_active_platform {
    use crate::Result;
    use std::str::FromStr;

    fn module_file(name: &str) -> Result<gix_submodule::File> {
        let modules = gix_testtools::scripted_fixture_read_only("basic.sh")?
            .join(name)
            .join(".gitmodules");
        Ok(gix_submodule::File::from_bytes(
            std::fs::read(&modules)?.as_slice(),
            modules,
            &Default::default(),
        )?)
    }

    use bstr::{BStr, ByteSlice};

    fn multi_modules() -> Result<gix_submodule::File> {
        module_file("multiple")
    }

    fn assume_valid_active_state<'a>(
        module: &'a gix_submodule::File,
        config: &'a gix_config::File,
        defaults: gix_pathspec::Defaults,
    ) -> Result<Vec<(&'a str, bool)>> {
        assume_valid_active_state_with_attrs(module, config, defaults, |_, _, _, _| {
            unreachable!("shouldn't be called")
        })
    }

    fn assume_valid_active_state_with_attrs<'a>(
        module: &'a gix_submodule::File,
        config: &'a gix_config::File,
        defaults: gix_pathspec::Defaults,
        mut attributes: impl FnMut(
            &BStr,
            gix_pathspec::attributes::glob::pattern::Case,
            bool,
            &mut gix_pathspec::attributes::search::Outcome,
        ) -> gix_error::Result<()>
        + 'a,
    ) -> Result<Vec<(&'a str, bool)>> {
        let mut platform = module.is_active_platform(config, defaults)?;
        Ok(module
            .names()
            .map(|name| {
                (
                    name.to_str().expect("valid"),
                    platform
                        .is_active(module, config, name, &mut attributes)
                        .expect("valid"),
                )
            })
            .collect())
    }

    #[test]
    fn without_submodule_in_index() -> gix_testtools::TestResult {
        let module = module_file("not-a-submodule")?;
        assert_eq!(
            module.names().map(ToOwned::to_owned).collect::<Vec<_>>(),
            ["submodule"],
            "entries can be read"
        );
        Ok(())
    }

    #[test]
    fn without_any_additional_settings_all_are_inactive_if_they_have_a_url() -> gix_testtools::TestResult {
        let module = multi_modules()?;
        assert_eq!(
            assume_valid_active_state(&module, &Default::default(), Default::default())?,
            &[
                ("submodule", false),
                ("a/b", false),
                (".a/..c", false),
                (r"a/d\", false),
                (r"a\e", false)
            ]
        );
        Ok(())
    }

    #[test]
    fn submodules_with_active_config_are_considered_active_or_inactive() -> gix_testtools::TestResult {
        let module = multi_modules()?;
        assert_eq!(
            assume_valid_active_state(
                &module,
                &gix_config::File::from_str(
                    "[submodule.submodule]\n active = 0\n url = set \n[submodule \"a/b\"]\n active = false \n url = set \n[submodule \".a/..c\"] active = 1"
                )?,
                Default::default()
            )?,
            &[
                ("submodule", false),
                ("a/b", false),
                (".a/..c", true),
                (r"a/d\", false),
                (r"a\e", false)
            ]
        );
        Ok(())
    }

    #[test]
    fn submodules_with_active_config_override_pathspecs() -> gix_testtools::TestResult {
        let module = multi_modules()?;
        assert_eq!(
            assume_valid_active_state(
                &module,
                &gix_config::File::from_str(
                    "[submodule.submodule]\n active = 0\n[submodule]\n active = *\n[submodule]\n active = :!a*"
                )?,
                Default::default()
            )?,
            &[
                ("submodule", false),
                ("a/b", false),
                (".a/..c", false),
                (r"a/d\", false),
                (r"a\e", false)
            ],
            r"`.a/..c` is excluded as well as its path is `a\c`"
        );
        Ok(())
    }

    #[test]
    fn pathspecs_matter_even_if_they_do_not_match() -> gix_testtools::TestResult {
        let module = multi_modules()?;
        assert_eq!(
            assume_valid_active_state(
                &module,
                &gix_config::File::from_str("[submodule]\n active = submodule ")?,
                Default::default()
            )?,
            &[
                ("submodule", true),
                ("a/b", false),
                (".a/..c", false),
                (r"a/d\", false),
                (r"a\e", false)
            ]
        );
        assert_eq!(
            assume_valid_active_state(
                &module,
                &gix_config::File::from_str("[submodule]\n active = :!submodule ")?,
                Default::default()
            )?,
            &[
                ("submodule", false),
                ("a/b", true),
                (".a/..c", true),
                (r"a/d\", true),
                (r"a\e", true)
            ]
        );
        Ok(())
    }

    #[test]
    fn pathspecs_match_the_path_instead_of_the_name() -> gix_testtools::TestResult {
        let root = gix_testtools::scripted_fixture_read_only("active-by-path.sh")?.join("clone");
        let module =
            gix_submodule::File::from_bytes(&std::fs::read(root.join(".gitmodules"))?, None, &Default::default())?;
        let config = gix_config::File::from_bytes_no_includes(
            &std::fs::read(root.join("config"))?,
            gix_config::file::Metadata::default(),
            Default::default(),
        )?;
        let baseline = std::fs::read_to_string(root.join("baseline.git"))?;
        let expected: Vec<_> = module
            .names()
            .map(|name| {
                let name = name.to_str().expect("valid");
                (
                    name,
                    baseline.lines().any(|line| line == format!("submodule.{name}.url")),
                )
            })
            .collect();
        assert_eq!(
            expected,
            &[
                ("docs", true),
                ("libs/two", false),
                ("libs/three", false),
                ("excluded", true)
            ],
            "Git selects submodules by path"
        );
        assert_eq!(
            assume_valid_active_state(&module, &config, Default::default())?,
            expected,
            "the active state is the same as in Git"
        );
        Ok(())
    }

    #[test]
    fn submodules_without_a_valid_path_cannot_match_pathspecs() -> gix_testtools::TestResult {
        let module = super::submodule(
            r#"
            [submodule "missing"]
                url = ../source
            [submodule "invalid"]
                path = ../outside
            "#,
        );
        let config = gix_config::File::from_str(
            r#"
            [submodule]
                active = .
            [submodule "missing"]
                url = ../source
            "#,
        )?;
        let mut platform = module.is_active_platform(&config, Default::default())?;
        let mut attributes = |_: &BStr, _, _, _: &mut _| unreachable!("shouldn't be called");
        assert!(
            !platform.is_active(&module, &config, "missing".into(), &mut attributes)?,
            "there is no path to match, and the URL doesn't matter if `submodule.active` is set"
        );
        assert!(
            platform
                .is_active(&module, &config, "invalid".into(), &mut attributes)
                .expect_err("invalid paths aren't matched")
                .is_validation(),
            "the same error as when accessing the path"
        );
        Ok(())
    }
}

mod path {

    use crate::file::submodule;

    fn submodule_path(value: &str) -> gix_error::Error {
        let module = submodule(&format!("[submodule.a]\npath = {value}"));
        module.path("a".into()).unwrap_err()
    }

    #[test]
    fn valid() -> gix_testtools::TestResult {
        let module = submodule("[submodule.a]\n path = relative/path/submodule");
        assert_eq!(module.path("a".into())?, "relative/path/submodule");
        assert_eq!(
            module.try_path("a".into())?,
            Some("relative/path/submodule".into()),
            "optional access preserves the configured path"
        );
        Ok(())
    }

    #[test]
    fn missing_path_is_optional_but_remains_required_by_path() -> gix_testtools::TestResult {
        let module = submodule("[submodule.a]\n");
        for name in ["a", "unknown"] {
            assert_eq!(module.try_path(name.into())?, None, "absent path fields are optional");
            assert!(
                module
                    .path(name.into())
                    .expect_err("path() requires the field")
                    .is_validation(),
                "strict access continues to report a missing field"
            );
        }
        Ok(())
    }

    #[test]
    fn optional_path_rejects_invalid_values() -> gix_testtools::TestResult {
        for field in ["path", "path =", "path = /outside", "path = ../outside"]
            .into_iter()
            .chain(cfg!(windows).then_some("path = C:outside"))
        {
            let module = submodule(&format!(
                "[submodule.a]
                    {field}
                "
            ));
            let err = module
                .try_path("a".into())
                .expect_err("present but invalid paths are errors");
            assert!(
                err.is_validation(),
                "{field}: validation errors must not become missing paths"
            );
            assert_eq!(
                err.to_string(),
                module
                    .path("a".into())
                    .expect_err("strict access also rejects the path")
                    .to_string(),
                "{field}: both accessors retain the same validation diagnostic"
            );
        }
        Ok(())
    }

    #[test]
    fn name_by_path_skips_missing_fields_but_propagates_invalid_ones() -> gix_testtools::TestResult {
        for field in [
            "url = ./unused",
            "path",
            "path =",
            "path = /outside",
            "path = ../outside",
        ] {
            let module = submodule(&format!(
                "[submodule.unrelated]
                    {field}
                [submodule.module]
                    path = module
                "
            ));
            let found = module.name_by_path("module".into());
            if field.starts_with("url") {
                assert_eq!(
                    found?,
                    Some("module".into()),
                    "pathless sections do not obstruct lookup"
                );
                assert_eq!(
                    module.name_by_path("unknown".into())?,
                    None,
                    "unmatched paths are absent"
                );
            } else {
                assert!(
                    found.expect_err("invalid paths must not be skipped").is_validation(),
                    "{field}: lookup preserves validation errors"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn validate_upon_retrieval() {
        let mut message_diagnostics = Vec::new();
        let absolute = submodule_path(if cfg!(windows) {
            r"c:\\hello"
        } else {
            r"/definitely/absolute\\"
        });
        insta::assert_debug_snapshot!(gix_testtools::redact_debug_snapshot(&absolute.error(), &[(if cfg!(windows) { r"c:\hello" } else { r"/definitely/absolute\" }, "<absolute-path>")]), "validate upon retrieval", @r#"
        Message {
            message: "The path of submodule 'a' needs to be relative",
            class: Validation,
            values: {input: Bytes("<absolute-path>")},
        }
        "#);
        insta::assert_debug_snapshot!(submodule_path("").error(), "validate upon retrieval", @r#"
        Message {
            message: "The submodule 'a' was missing its 'path' field or it was empty",
            class: Validation,
        }
        "#);
        insta::assert_debug_snapshot!(submodule_path("../attack").error(), "validate upon retrieval", @r#"
        Message {
            message: "The path would lead outside of the repository worktree",
            class: Validation,
            values: {input: Bytes("../attack")},
        }
        "#);

        {
            let module = submodule("[submodule.a]\n path");
            message_diagnostics.push(gix_testtools::redact_debug_snapshot(
                &(module.path("a".into()).expect_err("the input must be rejected")),
                &[],
            ));
        }

        {
            let module = submodule("[submodule.a]\n");
            message_diagnostics.push(gix_testtools::redact_debug_snapshot(
                &(module.path("a".into()).expect_err("the input must be rejected")),
                &[],
            ));
        }
        insta::assert_debug_snapshot!(message_diagnostics, "validate upon retrieval", @"
        [
            The submodule 'a' was missing its 'path' field or it was empty,
            The submodule 'a' was missing its 'path' field or it was empty,
        ]
        ");
    }
}

mod url {

    use crate::file::submodule;

    fn submodule_url(value: &str) -> gix_error::Error {
        let module = submodule(&format!("[submodule.a]\nurl = {value}"));
        module.url("a".into()).unwrap_err()
    }

    #[test]
    fn valid() -> gix_testtools::TestResult {
        let module = submodule("[submodule.a]\n url = path-to-repo");
        assert_eq!(module.url("a".into())?.to_bstring(), "path-to-repo");
        Ok(())
    }

    #[test]
    fn validate_upon_retrieval() {
        let mut message_diagnostics = Vec::new();
        insta::assert_debug_snapshot!(submodule_url(""), "validate upon retrieval", @"The submodule 'a' was missing its 'url' field or it was empty");
        {
            let module = submodule("[submodule.a]\n url");
            message_diagnostics.push(gix_testtools::redact_debug_snapshot(
                &(module.url("a".into()).expect_err("the input must be rejected").error()),
                &[],
            ));
        }

        {
            let module = submodule("[submodule.a]\n");
            message_diagnostics.push(gix_testtools::redact_debug_snapshot(
                &(module.url("a".into()).expect_err("the input must be rejected").error()),
                &[],
            ));
        }

        insta::assert_debug_snapshot!(submodule_url("file://"), "validate upon retrieval", @r#"
        The url of submodule 'a' could not be parsed, input="file://"

        Caused by:
            0: URL does not specify a path to a repository, input="file://"
        "#);
        insta::assert_debug_snapshot!(message_diagnostics, "validate upon retrieval", @r#"
        [
            Message {
                message: "The submodule 'a' was missing its 'url' field or it was empty",
                class: Validation,
            },
            Message {
                message: "The submodule 'a' was missing its 'url' field or it was empty",
                class: Validation,
            },
        ]
        "#);
    }
}

mod update {
    use std::str::FromStr;

    use gix_submodule::config::Update;

    use crate::file::submodule;

    fn submodule_update(value: &str) -> gix_error::Error {
        let module = submodule(&format!("[submodule.a]\nupdate = {value}"));
        module.update("a".into()).unwrap_err()
    }

    #[test]
    fn default() {
        assert_eq!(Update::default(), Update::Checkout, "as defined in the docs");
    }

    #[test]
    fn valid() -> gix_testtools::TestResult {
        for (valid, expected) in [
            ("checkout", Update::Checkout),
            ("rebase", Update::Rebase),
            ("merge", Update::Merge),
            ("none", Update::None),
        ] {
            let module = submodule(&format!("[submodule.a]\n update = {valid}"));
            assert_eq!(module.update("a".into())?.expect("present"), expected);
        }
        Ok(())
    }

    #[test]
    fn valid_in_overrides() -> gix_testtools::TestResult {
        let mut module = submodule("[submodule.a]\n update = merge");
        let repo_config = gix_config::File::from_str("[submodule.a]\n update = !dangerous")?;
        let prev_names = module.names().map(ToOwned::to_owned).collect::<Vec<_>>();
        module.append_submodule_overrides(&repo_config)?;

        assert_eq!(
            module.update("a".into())?.expect("present"),
            Update::Command("dangerous".into()),
            "overridden values are picked up and make commands possible - these are local"
        );
        assert_eq!(
            module.names().map(ToOwned::to_owned).collect::<Vec<_>>(),
            prev_names,
            "Appending more configuration sections doesn't affect name listing"
        );
        Ok(())
    }

    #[test]
    fn validate_upon_retrieval() {
        insta::assert_debug_snapshot!(submodule_update("").error(), "validate upon retrieval", @r#"
        Message {
            message: "The 'update' field of submodule 'a' was invalid",
            class: Validation,
            values: {input: Bytes("")},
        }
        "#);
        insta::assert_debug_snapshot!(submodule_update("bogus").error(), "validate upon retrieval", @r#"
        Message {
            message: "The 'update' field of submodule 'a' was invalid",
            class: Validation,
            values: {input: Bytes("bogus")},
        }
        "#);
        insta::assert_debug_snapshot!(submodule_update("!dangerous").error(), "forbidden unless it's an override", @r#"
        Message {
            message: "The 'update' field of submodule 'a' tried to set a command to be shared",
            class: Validation,
            values: {input: Bytes("dangerous")},
        }
        "#);
    }

    /// Reproducer for GHSA-f26g-jm89-4g65 and GHSA-97pq-9mjg-9fcj: `.gitmodules` may carry
    /// `submodule.<name>.update = !command`, while a same-named local section without the winning
    /// `update` value makes `File::update()` treat the command as trusted and expose it as
    /// `Update::Command`.
    #[test]
    fn modules_command_is_authorized_by_unrelated_same_named_override() -> gix_testtools::TestResult {
        let mut module = submodule("[submodule.a]\n update = !dangerous");
        let repo_config = gix_config::File::from_str("[submodule.a]\n url = trusted-local-override")?;
        module
            .append_submodule_overrides(&repo_config)
            .expect("the fixture fits into the backing buffer");

        let err = module.update("a".into()).expect_err("the shared command is invalid");
        let err = err
            .downcast_any_ref::<gix_error::Message>()
            .expect("the validation message is retained");
        assert_eq!(
            err.values.get("input"),
            Some(&gix_error::MetadataValue::from(b"dangerous".as_slice()))
        );
        insta::assert_debug_snapshot!(err, "a same-named local section must not authorize a command that still originates from .gitmodules", @r#"
        Message {
            message: "The 'update' field of submodule 'a' tried to set a command to be shared",
            class: Validation,
            values: {input: Bytes("dangerous")},
        }
        "#);
        Ok(())
    }
}

mod fetch_recurse {
    use gix_submodule::config::FetchRecurse;

    use crate::file::submodule;

    #[test]
    fn default() {
        assert_eq!(
            FetchRecurse::default(),
            FetchRecurse::OnDemand,
            "as defined in git codebase actually"
        );
    }

    #[test]
    fn valid() -> gix_testtools::TestResult {
        for (valid, expected) in [
            ("yes", FetchRecurse::Always),
            ("true", FetchRecurse::Always),
            ("", FetchRecurse::Never),
            ("no", FetchRecurse::Never),
            ("false", FetchRecurse::Never),
            ("on-demand", FetchRecurse::OnDemand),
        ] {
            let module = submodule(&format!("[submodule.a]\n fetchRecurseSubmodules = {valid}"));
            assert_eq!(module.fetch_recurse("a".into())?.expect("present"), expected);
        }
        let module = submodule("[submodule.a]\n fetchRecurseSubmodules");
        assert_eq!(
            module.fetch_recurse("a".into())?.expect("present"),
            FetchRecurse::Always,
            "no value means true, which means to always recurse"
        );
        Ok(())
    }

    #[test]
    fn validate_upon_retrieval() -> gix_testtools::TestResult {
        for invalid in ["foo", "ney", "On-demand"] {
            let module = submodule(&format!("[submodule.a]\n fetchRecurseSubmodules = \"{invalid}\""));
            assert!(module.fetch_recurse("a".into()).is_err());
        }
        Ok(())
    }
}

mod ignore {
    use gix_submodule::config::Ignore;
    use gix_testtools::TestResult;

    use crate::file::submodule;

    #[test]
    fn default() {
        assert_eq!(Ignore::default(), Ignore::None, "as defined in the docs");
    }

    #[test]
    fn valid() -> TestResult {
        for (valid, expected) in [
            ("all", Ignore::All),
            ("dirty", Ignore::Dirty),
            ("untracked", Ignore::Untracked),
            ("none", Ignore::None),
        ] {
            let module = submodule(&format!("[submodule.a]\n ignore = {valid}"));
            assert_eq!(module.ignore("a".into())?.expect("present"), expected);
        }
        let module = submodule("[submodule.a]\n ignore");
        assert!(
            module.ignore("a".into())?.is_none(),
            "no value is interpreted as non-existing string, hence the caller will see None"
        );
        Ok(())
    }

    #[test]
    fn validate_upon_retrieval() -> TestResult {
        for invalid in ["All", ""] {
            let module = submodule(&format!("[submodule.a]\n ignore = \"{invalid}\""));
            assert!(module.ignore("a".into()).is_err());
        }
        Ok(())
    }
}

mod branch {
    use gix_submodule::config::Branch;
    use gix_testtools::TestResult;

    use crate::file::submodule;

    #[test]
    fn valid() -> TestResult {
        for (valid, expected) in [
            (".", Branch::CurrentInSuperproject),
            ("", Branch::Name("HEAD".into())),
            ("master", Branch::Name("master".into())),
            ("feature/a", Branch::Name("feature/a".into())),
            (
                "abcde12345abcde12345abcde12345abcde12345",
                Branch::Name("abcde12345abcde12345abcde12345abcde12345".into()),
            ),
        ] {
            let module = submodule(&format!("[submodule.a]\n branch = {valid}"));
            assert_eq!(module.branch("a".into())?.expect("present"), expected);
        }
        let module = submodule("[submodule.a]\n branch");
        assert!(
            module.branch("a".into())?.is_none(),
            "no value implies it's not set, but the caller will then default"
        );
        Ok(())
    }

    #[test]
    fn validate_upon_retrieval() -> TestResult {
        let module = submodule("[submodule.a]\n branch = /invalid");
        assert!(module.branch("a".into()).is_err());
        Ok(())
    }
}

#[test]
fn shallow() -> TestResult {
    let module = submodule("[submodule.a]\n shallow");
    assert_eq!(
        module.shallow("a".into())?,
        Some(true),
        "shallow is a simple boolean without anything special (yet)"
    );
    Ok(())
}

mod append_submodule_overrides {
    use gix_testtools::TestResult;
    use std::str::FromStr;

    use crate::file::submodule;

    #[test]
    fn overrides_preserve_their_section_metadata() -> TestResult {
        use gix_config::{Source, file::Metadata};

        let mut module = submodule(
            "[submodule.a]
                url = from-module
                update = checkout",
        );
        let mut config = gix_config::File::new(Metadata::from(Source::Local).at("repository.config"));
        config
            .new_section("submodule", "a")?
            .push("url", Some("local".into()))?;
        config
            .new_section_with_meta("submodule", "a", Metadata::from(Source::User).at("user.config"))?
            .push("update", Some("!trusted".into()))?;
        config
            .new_section_with_meta("submodule", "other", Metadata::api())?
            .push("url", Some("api".into()))?;
        module.append_submodule_overrides(&config)?;
        assert_eq!(
            module.names().collect::<Vec<_>>(),
            ["a"],
            "API overrides do not define new modules"
        );
        for (key, source, path) in [
            ("submodule.a.url", Source::Local, "repository.config"),
            ("submodule.a.update", Source::User, "user.config"),
        ] {
            let (_, section) = module.config().raw_value_with_section_filter(key, |_| true)?;
            assert_eq!(section.meta().source, source, "each winning value keeps its own origin");
            assert_eq!(
                section.meta().path.as_deref(),
                Some(std::path::Path::new(path)),
                "source paths survive merging"
            );
        }
        Ok(())
    }

    #[test]
    fn last_of_multiple_values_wins() -> TestResult {
        let mut module = submodule("[submodule.a] url = from-module");
        let repo_config = gix_config::File::from_str(
            "[submodule.a]\n url = a\n url = b\n ignore = x\n [submodule.a]\n url = c\n[submodule.b] url = not-relevant",
        )?;
        module.append_submodule_overrides(&repo_config)?;
        Ok(())
    }
}

mod baseline;

#[test]
fn non_utf8_names_preserve_all_configuration_lookups() -> TestResult {
    use bstr::ByteSlice;
    use gix_submodule::config::{Branch, FetchRecurse, Ignore, Update};

    let name = b"raw-\xff".as_bstr();
    let bytes = b"[submodule \"raw-\xff\"]\npath = deps/raw\nurl = ../source\nupdate = rebase\nbranch = topic\nfetchRecurseSubmodules = on-demand\nignore = untracked\nshallow = true\n";
    let file = gix_submodule::File::from_bytes(bytes, None, &Default::default())?;
    assert_eq!(file.names().collect::<Vec<_>>(), [name], "names retain their bytes");
    assert_eq!(
        file.path(name)?,
        "deps/raw",
        "paths are looked up with the literal name"
    );
    assert_eq!(file.url(name)?.to_bstring(), "../source");
    assert_eq!(file.update(name)?, Some(Update::Rebase));
    assert_eq!(file.branch(name)?, Some(Branch::Name("topic".into())));
    assert_eq!(file.fetch_recurse(name)?, Some(FetchRecurse::OnDemand));
    assert_eq!(file.ignore(name)?, Some(Ignore::Untracked));
    assert_eq!(file.shallow(name)?, Some(true));
    assert_eq!(file.name_by_path("deps/raw".into())?, Some(name));

    let config = gix_config::File::from_bytes_no_includes(
        b"[submodule \"raw-\xff\"]
active = true
url = ../override
",
        gix_config::file::Metadata::default(),
        Default::default(),
    )?;
    let mut active = file.is_active_platform(&config, Default::default())?;
    assert!(
        active.is_active(&file, &config, name, &mut |_, _, _, _| Ok(()))?,
        "explicit activity uses the literal submodule name"
    );
    Ok(())
}
