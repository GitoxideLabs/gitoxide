fn config_value_error(message: &'static str, input: &'static str) -> gix::Error {
    use gix_error::ErrorExt;
    gix_error::validation(message).with_input(input.as_bytes()).raise()
}

mod keys {
    use gix::config::tree::{Key, Section};
    use gix_object::bstr::{BStr, ByteSlice};
    use gix_testtools::TestResult;

    #[test]
    fn fsync_components() -> TestResult {
        use gix::config::{fsync::Components, tree::Core};

        for (value, expected) in [
            ("", Components::default()),
            ("none", Components::empty()),
            ("objects,none", Components::OBJECTS),
            ("derived-metadata,none", Components::DERIVED_METADATA),
            ("committed,none", Components::COMMITTED),
            ("added,none", Components::ADDED),
            ("config,none", Components::CONFIG),
            ("co,none", Components::COMMIT_GRAPH | Components::COMMITTED),
            ("+config", Components::default() | Components::CONFIG),
            ("all", Components::all()),
            ("pa,none", Components::PACK | Components::PACK_METADATA),
        ] {
            assert_eq!(Core::FSYNC.try_into_components(value)?, expected, "resolve {value:?}");
        }

        let platform = Components::default();
        assert!(platform.contains(Components::PACK), "packfiles are synced by default");
        assert_eq!(
            platform.contains(Components::LOOSE_OBJECT),
            cfg!(windows),
            "Windows also syncs loose objects by default"
        );
        assert!(!platform.contains(Components::CONFIG), "config sync is opt-in");

        let components = Core::FSYNC.try_into_components(" , -pack, config, ")?;
        assert!(
            !components.intersects(Components::PACK | Components::PACK_METADATA),
            "Git's prefix matching removes packfiles and pack metadata"
        );
        assert!(
            components.contains(Components::CONFIG),
            "add config to the remaining defaults"
        );
        assert!(
            Core::FSYNC
                .try_into_components("-pack,pack")?
                .contains(Components::PACK),
            "explicit additions apply after removals from the defaults"
        );
        assert!(
            Core::FSYNC.try_into_components("conf").is_err(),
            "the config extension cannot be abbreviated"
        );
        let err = Core::FSYNC
            .try_into_components("config,unknown")
            .expect_err("strict validation reports unknown components");
        crate::config::key::assert_config_error(&err, "core.fsync", Some(b"config,unknown".as_slice().into()), None);
        Ok(())
    }

    #[test]
    fn fsync_method() -> TestResult {
        use gix::{config::tree::Core, fs::FsyncMethod};

        for (value, expected) in [
            ("fsync", FsyncMethod::Fsync { best_effort: false }),
            ("writeout-only", FsyncMethod::WriteoutOnly { best_effort: false }),
            ("batch", FsyncMethod::Batch { best_effort: false }),
            ("best-effort", FsyncMethod::default().with_best_effort(true)),
            ("-best-effort", FsyncMethod::default()),
        ] {
            assert_eq!(Core::FSYNC_METHOD.try_into_method(value)?, expected, "parse {value:?}");
        }
        let err = Core::FSYNC_METHOD
            .try_into_method("unknown")
            .expect_err("unknown methods and modifiers are rejected");
        crate::config::key::assert_config_error(&err, "core.fsyncMethod", Some(b"unknown".as_slice().into()), None);
        Ok(())
    }

    #[test]
    fn string() -> TestResult {
        assert_eq!(gix::config::tree::Http::USER_AGENT.try_into_string("agent")?, "agent");
        assert!(gix::config::tree::Http::USER_AGENT.validate("agent".into()).is_ok());

        let invalid = b"\xF0\x80\x80".as_bstr();
        crate::config::key::assert_config_error(
            &gix::config::tree::Http::USER_AGENT
                .try_into_string(invalid)
                .expect_err("invalid configuration"),
            "http.userAgent",
            Some(b"\xF0\x80\x80".as_slice().into()),
            None,
        );
        assert!(gix::config::tree::Http::USER_AGENT.validate(invalid).is_err());

        Ok(())
    }

    #[test]
    fn any() {
        assert!(
            !gix::config::Tree.sections().is_empty(),
            "the root has at least one section"
        );
        assert_eq!(gix::config::Tree::AUTHOR.name(), "author");
        assert_eq!(gix::config::tree::Author.keys().len(), 2);
        assert_eq!(gix::config::tree::Author::NAME.name(), "name");
        assert_eq!(gix::config::tree::Author::EMAIL.name(), "email");
        assert_eq!(
            gix::config::tree::Author::NAME
                .validated_assignment("user".into())
                .unwrap(),
            "author.name=user"
        );
        assert_eq!(
            gix::config::tree::Author::NAME
                .validated_assignment("user".into())
                .unwrap(),
            "author.name=user"
        );
    }

    #[test]
    fn safe_bare_repository() -> TestResult {
        use gix::config::tree::Safe;

        let key = Safe::BARE_REPOSITORY;
        assert!(
            Safe.keys().iter().any(|k| k.name() == key.name()),
            "the safe section exposes bareRepository"
        );
        for value in ["all", "explicit"] {
            assert_eq!(
                key.validated_assignment(value.into())?,
                format!("safe.bareRepository={value}")
            );
        }
        for invalid in ["", "Explicit", "true"] {
            let err = key
                .validate(invalid.into())
                .expect_err("Git requires an exact policy name");
            crate::config::key::assert_config_error(&err, "safe.bareRepository", Some(invalid.as_bytes().into()), None);
        }
        Ok(())
    }

    #[test]
    fn default_values() {
        for (key, expected) in [
            (
                &gix::config::tree::Clone::DEFAULT_REMOTE_NAME as &dyn Key,
                BStr::new(b"origin"),
            ),
            (&gix::config::tree::Safe::BARE_REPOSITORY, BStr::new(b"all")),
            (&gix::config::tree::Core::NOTES_REF, BStr::new(b"refs/notes/commits")),
            (&gix::config::tree::Diff::ALGORITHM, BStr::new(b"myers")),
            (&gix::config::tree::Gpg::FORMAT, BStr::new(b"openpgp")),
            (&gix::config::tree::Gpg::PROGRAM, BStr::new(b"gpg")),
            (&gix::config::tree::gpg::OpenPgp::PROGRAM, BStr::new(b"gpg")),
            (&gix::config::tree::gpg::X509::PROGRAM, BStr::new(b"gpgsm")),
            (&gix::config::tree::gpg::Ssh::PROGRAM, BStr::new(b"ssh-keygen")),
            (&gix::config::tree::Commit::GPG_SIGN, BStr::new(b"false")),
            (&gix::config::tree::gitoxide::Core::SHALLOW_FILE, BStr::new(b"shallow")),
            (&gix::config::tree::gitoxide::Objects::REFRESH_AFTER, BStr::new(b"1000")),
            (
                &gix::config::tree::gitoxide::FsMonitor::CONNECT_RETRIES,
                BStr::new(b"100"),
            ),
            (
                &gix::config::tree::gitoxide::FsMonitor::CONNECT_RETRY_DELAY,
                BStr::new(b"50"),
            ),
            (
                &gix::config::tree::gitoxide::FsMonitor::SOCKET_TIMEOUT,
                BStr::new(b"30000"),
            ),
            (
                &gix::config::tree::gitoxide::FsMonitor::MAX_RESPONSE_SIZE,
                BStr::new(b"64m"),
            ),
            (
                &gix::config::tree::gitoxide::FsMonitor::FORCE_UPDATE_THRESHOLD,
                BStr::new(b"100"),
            ),
            (
                &gix::config::tree::gitoxide::Objects::REPLACE_REF_BASE,
                BStr::new(b"refs/replace/"),
            ),
        ] {
            assert_eq!(key.default_value(), Some(expected), "default for {key:?}");
            assert_eq!(key.default_value_or_panic(), expected, "default for {key:?}");
        }
        assert_eq!(gix::config::tree::Author::NAME.default_value(), None);
    }

    #[test]
    #[should_panic(expected = "BUG: default value must be set")]
    fn missing_default_panics() {
        let _ = gix::config::tree::Author::NAME.default_value_or_panic();
    }

    #[test]
    fn remote_name() {
        assert!(
            gix::config::tree::Remote::PUSH_DEFAULT
                .validate("origin".into())
                .is_ok()
        );
        assert!(
            gix::config::tree::Remote::PUSH_DEFAULT
                .validate("https://github.com/byron/gitoxide".into())
                .is_ok()
        );
    }

    #[test]
    fn unsigned_integer_validator_rejects_suffix_overflow() {
        use gix::config::tree::keys::{Validate, validate::UnsignedInteger};

        for input in ["9223372036854775807k", "-9223372036854775808G"] {
            let error = UnsignedInteger
                .validate(input.into())
                .expect_err("suffix multiplication must fit in i64");
            assert!(
                error.is_validation(),
                "the validator classifies suffix overflow without an outer key wrapper"
            );
            assert_eq!(
                error
                    .metadata()
                    .next()
                    .expect("the validator retains its input")
                    .get("input"),
                Some(&gix_error::MetadataValue::from(input.as_bytes())),
                "suffix overflow retains the original integer spelling"
            );
        }
    }

    #[test]
    fn unsigned_integer_validator_rejects_negative_values() {
        use gix::config::tree::keys::{Validate, validate::UnsignedInteger};

        for input in ["-1", "-1k", "-9223372036854775808"] {
            let error = UnsignedInteger
                .validate(input.into())
                .expect_err("negative values cannot be represented as usize");
            assert!(
                error.is_validation(),
                "the validator classifies target range failures without an outer key wrapper"
            );
            assert_eq!(
                error
                    .metadata()
                    .next()
                    .expect("the validator retains its input")
                    .get("input"),
                Some(&gix_error::MetadataValue::from(input.as_bytes())),
                "target range failures retain the original integer spelling"
            );
            assert!(
                error.downcast_any_ref::<std::num::TryFromIntError>().is_some(),
                "the validator preserves the concrete signed-to-unsigned conversion error"
            );
        }
    }

    #[test]
    fn integer_validation_preserves_parser_context() {
        use gix::config::tree::{Checkout, Core, Index, Pack, Protocol, gitoxide};

        for (key, name, environment) in [
            (
                &Core::DELTA_BASE_CACHE_LIMIT as &dyn Key,
                "core.deltaBaseCacheLimit",
                Some("GIX_PACK_CACHE_MEMORY"),
            ),
            (&Core::FILES_REF_LOCK_TIMEOUT, "core.filesRefLockTimeout", None),
            (&Core::COMPRESSION, "core.compression", None),
            (&gitoxide::Http::CONNECT_TIMEOUT, "gitoxide.http.connectTimeout", None),
            (&Checkout::WORKERS, "checkout.workers", None),
            (&Core::ABBREV, "core.abbrev", None),
            (&Core::REPOSITORY_FORMAT_VERSION, "core.repositoryFormatVersion", None),
            (&Index::THREADS, "index.threads", None),
            (&Pack::INDEX_VERSION, "pack.indexVersion", None),
            (&Protocol::VERSION, "protocol.version", None),
        ] {
            for input in [
                b"9223372036854775807k".as_bstr(),
                b"not an integer".as_bstr(),
                b"\xff".as_bstr(),
            ] {
                let error = key.validate(input).expect_err("invalid integers must be rejected");
                crate::config::key::assert_config_error(&error, name, Some(input.into()), environment);
                let parser_metadata = error.metadata().last().expect("the parser retains its input context");
                assert_eq!(
                    parser_metadata.get("input"),
                    Some(&gix_error::MetadataValue::from(input)),
                    "{name} preserves the parser's original input bytes"
                );
                assert!(
                    !parser_metadata.contains_key("key"),
                    "{name} retains the parser's metadata separately from key metadata"
                );
                if input == b"\xff".as_bstr() {
                    assert!(
                        error.downcast_any_ref::<std::str::Utf8Error>().is_some(),
                        "{name} retains the parser's concrete UTF-8 error"
                    );
                }
            }
        }
    }

    #[test]
    fn unsigned_integer() {
        let mut diagnostics = Vec::new();
        let mut error_snapshots = Vec::new();
        for valid in ["0", "1", "100124", "0x10k", "010", "0b10", "-0G"] {
            assert!(
                gix::config::tree::Core::DELTA_BASE_CACHE_LIMIT
                    .validate(valid.into())
                    .is_ok(),
                "unsigned validation accepts Git integer syntax {valid}"
            );
        }

        for invalid in [-1, -100] {
            let err = gix::config::tree::Core::DELTA_BASE_CACHE_LIMIT
                .validate(invalid.to_string().as_str().into())
                .expect_err("negative values are not unsigned");
            error_snapshots.push(gix_testtools::redact_debug_snapshot(&(err), &[]));
            diagnostics.push(gix_testtools::redact_debug_snapshot(&err, &[]));
            assert!(
                err.downcast_any_ref::<std::num::TryFromIntError>().is_some(),
                "the signed-to-unsigned conversion failure remains available"
            );
            crate::config::key::assert_config_error(
                &err,
                "core.deltaBaseCacheLimit",
                Some(invalid.to_string().as_bytes().into()),
                Some("GIX_PACK_CACHE_MEMORY"),
            );
        }

        let out_of_bounds = ((i64::MAX as u64) + 1).to_string();
        let err = gix::config::tree::Core::DELTA_BASE_CACHE_LIMIT
            .validate(out_of_bounds.as_bytes().into())
            .expect_err("the value is larger than the config integer range");
        insta::assert_debug_snapshot!(err.probable_cause(), "unsigned integer", @r#"
        Message {
            message: "Integers needs to be positive or negative numbers which may have a suffix like 1k, 42, or 50G",
            class: Validation,
            values: {input: Bytes("9223372036854775808")},
        }
        "#);
        assert!(err.is_validation());
        insta::assert_debug_snapshot!(error_snapshots, "unsigned integer", @r#"
        [
            Invalid configuration value, environment_override="GIX_PACK_CACHE_MEMORY", key="core.deltaBaseCacheLimit"
            
            Caused by:
                0: integer is out of range for `usize`, input="-1"
                1: out of range integral type conversion attempted,
            Invalid configuration value, environment_override="GIX_PACK_CACHE_MEMORY", key="core.deltaBaseCacheLimit"
            
            Caused by:
                0: integer is out of range for `usize`, input="-100"
                1: out of range integral type conversion attempted,
        ]
        "#);
        insta::assert_debug_snapshot!(diagnostics, "unsigned integer", @r#"
        [
            Invalid configuration value, environment_override="GIX_PACK_CACHE_MEMORY", key="core.deltaBaseCacheLimit"
            
            Caused by:
                0: integer is out of range for `usize`, input="-1"
                1: out of range integral type conversion attempted,
            Invalid configuration value, environment_override="GIX_PACK_CACHE_MEMORY", key="core.deltaBaseCacheLimit"
            
            Caused by:
                0: integer is out of range for `usize`, input="-100"
                1: out of range integral type conversion attempted,
        ]
        "#);
    }
}

mod compression {
    use gix::config::tree::Key;

    #[test]
    fn validate_and_convert() -> gix_testtools::TestResult {
        for key in [
            &gix::config::tree::Core::COMPRESSION,
            &gix::config::tree::Core::LOOSE_COMPRESSION,
            &gix::config::tree::Pack::COMPRESSION,
        ] {
            for valid in -1..=9 {
                assert!(key.validate(valid.to_string().as_str().into()).is_ok());
            }
            for invalid in [-2, 10, 100] {
                assert!(key.validate(invalid.to_string().as_str().into()).is_err());
            }
        }

        assert_eq!(
            gix::config::tree::Core::COMPRESSION.try_into_compression(Ok(Some(-1)))?,
            Some(gix::zlib::Compression::DEFAULT)
        );
        assert_eq!(
            gix::config::tree::Core::COMPRESSION
                .try_into_compression(Ok(Some(1)))
                .unwrap(),
            Some(gix::zlib::Compression::BEST_SPEED)
        );
        assert_eq!(
            gix::config::tree::Pack::COMPRESSION
                .try_into_compression(Ok(Some(9)))
                .unwrap(),
            Some(gix::zlib::Compression::BEST)
        );
        assert!(
            gix::config::tree::Pack::COMPRESSION
                .try_into_compression(Ok(Some(10)))
                .is_err()
        );
        Ok(())
    }
}

mod branch {
    use gix::config::tree::{Branch, Key, branch};

    #[test]
    fn merge() -> gix_testtools::TestResult {
        assert!(branch::Merge::try_into_fullrefname("refs/heads/main").is_ok());
        assert!(branch::Merge::try_into_fullrefname("main").is_err());
        assert!(
            Branch::MERGE.validate("refs/heads/main".into()).is_ok(),
            "a fully qualified merge reference is valid"
        );
        assert!(
            Branch::MERGE.validate("main".into()).is_err(),
            "a partial merge reference is invalid"
        );
        assert!(
            Branch::MERGE.validate("".into()).is_err(),
            "a merge reference cannot be empty"
        );

        assert!(Branch::MERGE.full_name(None).is_err());
        assert_eq!(Branch::MERGE.full_name(Some("name".into()))?, "branch.name.merge");
        Ok(())
    }
}

mod ssh {
    #[cfg(feature = "blocking-network-client")]
    use gix_testtools::TestResult;
    #[test]
    #[cfg(feature = "blocking-network-client")]
    fn variant() -> TestResult {
        use gix::config::tree::Ssh;
        use gix_protocol::transport::client::blocking_io::ssh::ProgramKind;

        for (actual, expected) in [
            ("auto", None),
            ("ssh", Some(ProgramKind::Ssh)),
            ("simple", Some(ProgramKind::Simple)),
            ("plink", Some(ProgramKind::Plink)),
            ("putty", Some(ProgramKind::Putty)),
            ("tortoiseplink", Some(ProgramKind::TortoisePlink)),
        ] {
            assert_eq!(Ssh::VARIANT.try_into_variant(actual)?, expected);
        }

        crate::config::key::assert_config_error(
            &Ssh::VARIANT.try_into_variant("SSH").expect_err("invalid configuration"),
            "ssh.variant",
            Some("SSH".as_bytes().into()),
            Some("GIT_SSH_VARIANT"),
        );
        Ok(())
    }
}

#[cfg(feature = "status")]
mod status {
    use gix::{
        config::tree::{Key, Status},
        status::UntrackedFiles,
    };
    use gix_testtools::TestResult;

    #[test]
    fn default() -> TestResult {
        for (actual, expected) in [
            ("no", UntrackedFiles::None),
            ("NO", UntrackedFiles::None),
            ("false", UntrackedFiles::None),
            ("FaLsE", UntrackedFiles::None),
            ("off", UntrackedFiles::None),
            ("0", UntrackedFiles::None),
            ("", UntrackedFiles::None),
            ("normal", UntrackedFiles::Collapsed),
            ("true", UntrackedFiles::Collapsed),
            ("TrUe", UntrackedFiles::Collapsed),
            ("yes", UntrackedFiles::Collapsed),
            ("on", UntrackedFiles::Collapsed),
            ("1", UntrackedFiles::Collapsed),
            ("2", UntrackedFiles::Collapsed),
            ("-1", UntrackedFiles::Collapsed),
            ("all", UntrackedFiles::Files),
        ] {
            assert_eq!(
                Status::SHOW_UNTRACKED_FILES.try_into_show_untracked_files(actual)?,
                expected,
                "untracked files mode for {actual:?}"
            );
            assert!(
                Status::SHOW_UNTRACKED_FILES.validate(actual.into()).is_ok(),
                "the key validator accepts {actual:?}"
            );
        }

        crate::config::key::assert_config_error(
            &Status::SHOW_UNTRACKED_FILES
                .try_into_show_untracked_files("NORMAL")
                .expect_err("invalid configuration"),
            "status.showUntrackedFiles",
            Some("NORMAL".as_bytes().into()),
            None,
        );
        Ok(())
    }
}

mod push {
    use gix::{config::tree::Push, push};
    use gix_testtools::TestResult;

    #[test]
    fn default() -> TestResult {
        for (actual, expected) in [
            ("nothing", push::Default::Nothing),
            ("current", push::Default::Current),
            ("upstream", push::Default::Upstream),
            ("tracking", push::Default::Upstream),
            ("simple", push::Default::Simple),
            ("matching", push::Default::Matching),
        ] {
            assert_eq!(Push::DEFAULT.try_into_default(actual)?, expected);
        }

        crate::config::key::assert_config_error(
            &Push::DEFAULT
                .try_into_default("Nothing")
                .expect_err("invalid configuration"),
            "push.default",
            Some("Nothing".as_bytes().into()),
            None,
        );
        Ok(())
    }
}

mod fetch {

    use gix_testtools::TestResult;
    #[test]
    #[cfg(feature = "credentials")]
    fn algorithm() -> TestResult {
        use gix::{
            config::tree::{Fetch, Key},
            remote::fetch::negotiate::Algorithm,
        };

        for (actual, expected) in [
            ("noop", Algorithm::Noop),
            ("consecutive", Algorithm::Consecutive),
            ("skipping", Algorithm::Skipping),
            ("default", Algorithm::Consecutive), // actually, default can be Skipping of `feature.experimental` is true, but we don't deal with that yet until we implement `skipping`
        ] {
            assert_eq!(
                Fetch::NEGOTIATION_ALGORITHM.try_into_negotiation_algorithm(actual)?,
                expected
            );
            assert!(Fetch::NEGOTIATION_ALGORITHM.validate(actual.into()).is_ok());
        }
        crate::config::key::assert_config_error(
            &Fetch::NEGOTIATION_ALGORITHM
                .try_into_negotiation_algorithm("foo")
                .expect_err("invalid configuration"),
            "fetch.negotiationAlgorithm",
            Some("foo".as_bytes().into()),
            None,
        );
        Ok(())
    }

    #[test]
    #[cfg(feature = "attributes")]
    fn recurse_submodule() -> TestResult {
        use gix::{
            bstr::ByteSlice,
            config::tree::{Fetch, Key},
        };

        for (actual, expected) in [
            ("true", gix_submodule::config::FetchRecurse::Always),
            ("false", gix_submodule::config::FetchRecurse::Never),
            ("on-demand", gix_submodule::config::FetchRecurse::OnDemand),
        ] {
            assert_eq!(
                Fetch::RECURSE_SUBMODULES.try_into_recurse_submodules(
                    gix_config::Boolean::try_from(actual.as_bytes().as_bstr()).map(|b| Some(b.0))
                )?,
                Some(expected)
            );
            assert!(Fetch::RECURSE_SUBMODULES.validate(actual.into()).is_ok());
        }
        crate::config::key::assert_config_error(
            &Fetch::RECURSE_SUBMODULES
                .try_into_recurse_submodules(gix_config::Boolean::try_from(b"foo".as_bstr()).map(|b| Some(b.0)))
                .expect_err("invalid configuration"),
            "fetch.recurseSubmodules",
            Some("foo".as_bytes().into()),
            None,
        );
        assert_eq!(
            Fetch::RECURSE_SUBMODULES.try_into_recurse_submodules(Ok(None))?,
            None,
            "an unset configuration value remains unspecified"
        );
        Ok(())
    }
}

#[cfg(feature = "blob-diff")]
mod diff {
    use gix::{
        config::tree::{Diff, Key},
        diff::rename::Tracking,
    };
    use gix_diff::blob::Algorithm;
    use gix_testtools::TestResult;

    #[test]
    fn renames() -> TestResult {
        assert_eq!(Diff::RENAMES.try_into_renames(Ok(Some(true)))?, Some(Tracking::Renames));
        assert!(Diff::RENAMES.validate("1".into()).is_ok());
        assert_eq!(
            Diff::RENAMES.try_into_renames(Ok(Some(false)))?,
            Some(Tracking::Disabled)
        );
        assert!(Diff::RENAMES.validate("0".into()).is_ok());
        assert_eq!(
            Diff::RENAMES.try_into_renames(Err(crate::config::tree::config_value_error("err", "copy")))?,
            Some(Tracking::RenamesAndCopies)
        );
        assert!(Diff::RENAMES.validate("copy".into()).is_ok());
        assert_eq!(
            Diff::RENAMES.try_into_renames(Err(crate::config::tree::config_value_error("err", "copies")))?,
            Some(Tracking::RenamesAndCopies)
        );
        assert!(Diff::RENAMES.validate("copies".into()).is_ok());

        crate::config::key::assert_config_error(
            &Diff::RENAMES
                .try_into_renames(Err(crate::config::tree::config_value_error("err", "foo")))
                .expect_err("invalid configuration"),
            "diff.renames",
            Some("foo".as_bytes().into()),
            None,
        );
        Ok(())
    }

    #[test]
    fn renames_preserves_other_errors() {
        use gix_error::{ErrorExt, message};

        for context in [message("caller error"), message("caller error").with_input("copy")] {
            let expected = context.to_string();
            let source = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
            let err = Diff::RENAMES
                .try_into_renames(Err(source.and_raise(context)))
                .expect_err("caller errors without byte input are propagated");
            assert_eq!(
                err.error().to_string(),
                expected,
                "the caller's context and metadata are preserved"
            );
            assert!(
                err.downcast_any_ref::<std::io::Error>().is_some(),
                "the caller's original cause is preserved"
            );
        }
    }

    #[test]
    fn driver_binary() -> TestResult {
        assert_eq!(
            Diff::DRIVER_BINARY.try_into_binary(Some("auto"))?,
            None,
            "this is as good as not setting it, but it's a valid value that would fail if it was just a boolean. It's undocumented though…"
        );
        assert!(Diff::DRIVER_BINARY.validate("auto".into()).is_ok());

        for (actual, expected) in [
            (Some("true"), Some(true)),
            (Some("false"), Some(false)),
            (None, Some(true)),
        ] {
            assert_eq!(Diff::DRIVER_BINARY.try_into_binary(actual)?, expected);
            if let Some(value) = actual {
                assert!(Diff::DRIVER_BINARY.validate(value.into()).is_ok());
            }
        }

        crate::config::key::assert_config_error(
            &Diff::DRIVER_BINARY
                .try_into_binary(Some("something"))
                .expect_err("invalid configuration"),
            "diff.<driver>.binary",
            Some("something".as_bytes().into()),
            None,
        );
        assert!(Diff::DRIVER_BINARY.validate("foo".into()).is_err());
        Ok(())
    }

    #[test]
    fn algorithm() -> TestResult {
        for (actual, expected) in [
            ("myers", Algorithm::Myers),
            ("Myers", Algorithm::Myers),
            ("default", Algorithm::Myers),
            ("Default", Algorithm::Myers),
            ("minimal", Algorithm::MyersMinimal),
            ("histogram", Algorithm::Histogram),
        ] {
            assert_eq!(Diff::ALGORITHM.try_into_algorithm(actual)?, expected);
            assert!(Diff::ALGORITHM.validate(actual.into()).is_ok());
        }
        insta::assert_debug_snapshot!(Diff::ALGORITHM.try_into_algorithm("patience").expect_err("algorithm"), "algorithm", @"The 'patience' algorithm is not yet implemented");
        insta::assert_debug_snapshot!(Diff::ALGORITHM.try_into_algorithm("foo").expect_err("algorithm"), "algorithm", @"Unknown diff algorithm named 'foo'");
        Ok(())
    }
}

#[cfg(feature = "merge")]
mod merge {
    use gix::config::tree::{Key, Merge, Section};
    use gix::merge::tree::DirectoryRenames;
    use gix_merge::blob::builtin_driver::text::ConflictStyle;
    use gix_testtools::TestResult;

    #[test]
    fn directory_renames() -> TestResult {
        let key = &Merge::DIRECTORY_RENAMES;
        assert!(
            Merge.keys().iter().any(|key| key.name() == "directoryRenames"),
            "directory rename handling is registered in the merge section"
        );
        assert_eq!(
            key.try_into_directory_renames(Ok(None))?,
            DirectoryRenames::Conflict,
            "an absent key uses the schema's default"
        );
        for (value, expected) in [
            ("true", DirectoryRenames::Enabled),
            ("YES", DirectoryRenames::Enabled),
            ("on", DirectoryRenames::Enabled),
            ("1", DirectoryRenames::Enabled),
            ("false", DirectoryRenames::Disabled),
            ("NO", DirectoryRenames::Disabled),
            ("off", DirectoryRenames::Disabled),
            ("0", DirectoryRenames::Disabled),
            ("", DirectoryRenames::Disabled),
            ("conflict", DirectoryRenames::Conflict),
            ("CoNfLiCt", DirectoryRenames::Conflict),
        ] {
            let boolean = gix_config::Boolean::try_from(gix::bstr::BStr::new(value)).map(|b| Some(b.0));
            assert_eq!(
                key.try_into_directory_renames(boolean)?,
                expected,
                "{value} selects the expected mode"
            );
            key.validate(value.into())?;
        }
        for value in ["invalid", "copies"] {
            crate::config::key::assert_config_error(
                &key.validate(value.into())
                    .expect_err("the schema rejects invalid directory rename modes"),
                "merge.directoryRenames",
                Some(value.as_bytes().into()),
                None,
            );
        }
        Ok(())
    }

    #[test]
    fn directory_renames_preserves_other_errors() -> TestResult {
        use gix_error::{ErrorExt, message};

        for context in [message("caller error"), message("caller error").with_input("conflict")] {
            let expected = context.to_string();
            let source = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
            let err = Merge::DIRECTORY_RENAMES
                .try_into_directory_renames(Err(source.and_raise(context)))
                .expect_err("caller errors without byte input are propagated");
            assert_eq!(
                err.error().to_string(),
                expected,
                "the caller's context and metadata are preserved"
            );
            assert!(
                err.downcast_any_ref::<std::io::Error>().is_some(),
                "the caller's original cause is preserved"
            );
        }
        Ok(())
    }

    #[test]
    fn conflict_style() -> TestResult {
        for (actual, expected) in [
            ("merge", ConflictStyle::Merge),
            ("diff3", ConflictStyle::Diff3),
            ("zdiff3", ConflictStyle::ZealousDiff3),
        ] {
            assert_eq!(Merge::CONFLICT_STYLE.try_into_conflict_style(actual)?, expected);
            assert!(Merge::CONFLICT_STYLE.validate(actual.into()).is_ok());
        }
        crate::config::key::assert_config_error(
            &Merge::CONFLICT_STYLE
                .try_into_conflict_style("foo")
                .expect_err("invalid configuration"),
            "merge.conflictStyle",
            Some("foo".as_bytes().into()),
            None,
        );
        Ok(())
    }
}

mod core {
    use gix_testtools::TestResult;
    use std::time::Duration;

    use gix::config::tree::{Core, Key};
    use gix_lock::acquire::Fail;

    fn signed(value: i64) -> gix::Result<Option<i64>> {
        Ok(Some(value))
    }

    #[test]
    fn repository_format_version() -> TestResult {
        use gix::repository::FormatVersion;

        let key = &Core::REPOSITORY_FORMAT_VERSION;
        assert_eq!(
            FormatVersion::default(),
            FormatVersion::V0,
            "repositories default to v0"
        );
        assert_eq!(
            key.try_into_repository_format_version(Ok(None))?,
            None,
            "an absent version remains distinguishable from an explicit v0"
        );
        for (value, expected) in [
            ("0", FormatVersion::V0),
            ("1", FormatVersion::V1),
            ("+1", FormatVersion::V1),
            ("01", FormatVersion::V1),
            ("0x1", FormatVersion::V1),
            ("0k", FormatVersion::V0),
            ("0M", FormatVersion::V0),
            ("0G", FormatVersion::V0),
        ] {
            let input = format!("[core]\nrepositoryFormatVersion = {value}\n");
            let config = gix_config::File::try_from(input.as_str())?;
            assert_eq!(
                key.try_into_repository_format_version(config.integer(Core::REPOSITORY_FORMAT_VERSION))?,
                Some(expected),
                "Git integer spelling {value} selects the supported version"
            );
            assert!(key.validate(value.into()).is_ok(), "raw validation accepts {value}");
            assert_eq!(
                key.validated_assignment(value.into())?,
                format!("core.repositoryFormatVersion={value}"),
                "validated assignments preserve the accepted spelling"
            );
        }
        Ok(())
    }

    #[test]
    fn repository_format_version_rejects_unsupported_versions() {
        let key = &Core::REPOSITORY_FORMAT_VERSION;
        for (input, value) in [
            ("-9223372036854775808", i64::MIN),
            ("-1", -1),
            ("2", 2),
            ("4294967296", 1_i64 << 32),
            ("9223372036854775807", i64::MAX),
            ("1k", 1024),
            ("1M", 1024 * 1024),
            ("1G", 1024 * 1024 * 1024),
        ] {
            let err = key
                .try_into_repository_format_version(signed(value))
                .expect_err("only repository format versions 0 and 1 are supported");
            assert_eq!(err.is_validation(), value < 0, "negative versions are invalid input");
            assert_eq!(
                err.is_unsupported(),
                value > 1,
                "future versions require another reader"
            );
            let metadata = err.metadata().next().expect("the version error retains key and input");
            assert_eq!(
                metadata.get("key"),
                Some(&gix_error::MetadataValue::from("core.repositoryFormatVersion")),
                "the key remains identifiable"
            );
            assert_eq!(
                metadata.get("input"),
                Some(&gix_error::MetadataValue::from(value)),
                "the numeric version survives classification"
            );
            for result in [
                key.validate(input.into()),
                key.validated_assignment(input.into()).map(|_| ()),
            ] {
                let validation_err = result.expect_err("raw validation must reject unsupported versions too");
                assert_eq!(
                    validation_err.is_unsupported(),
                    value > 1,
                    "validation preserves capability classification"
                );
                assert_eq!(
                    validation_err.metadata().last(),
                    err.metadata().next(),
                    "validation and assignments retain the converter's numeric metadata for {input}"
                );
            }
        }
    }
    #[test]
    fn notes_ref_is_a_full_reference_or_empty() {
        assert!(
            Core::NOTES_REF.validate("refs/notes/review".into()).is_ok(),
            "a fully qualified notes reference is valid"
        );
        assert!(
            Core::NOTES_REF.validate("review".into()).is_err(),
            "a partial notes reference is invalid"
        );
        assert!(
            Core::NOTES_REF.validate("".into()).is_ok(),
            "an empty value disables the default notes reference"
        );
    }

    #[test]
    fn shared_repository() -> TestResult {
        use gix::fs::SharedPermissions::{Everybody, Explicit, Group, Umask};

        for (value, expected) in [
            (None, Group),
            (Some("umask"), Umask),
            (Some("false"), Umask),
            (Some("0"), Umask),
            (Some("group"), Group),
            (Some("true"), Group),
            (Some("1"), Group),
            (Some("all"), Everybody),
            (Some("world"), Everybody),
            (Some("everybody"), Everybody),
            (Some("2"), Everybody),
            (Some("0640"), Explicit(0o640)),
            (Some(" 0660"), Explicit(0o660)),
        ] {
            assert_eq!(
                Core::SHARED_REPOSITORY.try_into_shared_repository(value)?,
                expected,
                "value {value:?}"
            );
            if let Some(value) = value {
                assert!(Core::SHARED_REPOSITORY.validate(value.into()).is_ok());
            }
        }

        for value in ["0400", "invalid"] {
            crate::config::key::assert_config_error(
                &Core::SHARED_REPOSITORY
                    .try_into_shared_repository(Some(value))
                    .expect_err("invalid configuration"),
                "core.sharedRepository",
                Some(value.as_bytes().into()),
                None,
            );
            assert!(Core::SHARED_REPOSITORY.validate(value.into()).is_err());
        }
        Ok(())
    }

    #[test]
    fn timeouts() -> TestResult {
        assert_eq!(
            Core::FILES_REF_LOCK_TIMEOUT.try_into_lock_timeout(Ok(Some(0)))?,
            Some(Fail::Immediately)
        );
        assert!(Core::FILES_REF_LOCK_TIMEOUT.validate("0".into()).is_ok());
        assert_eq!(
            Core::FILES_REF_LOCK_TIMEOUT.try_into_lock_timeout(Ok(Some(-5)))?,
            Some(Fail::AfterDurationWithBackoff(Duration::from_secs(u64::MAX)))
        );
        assert!(Core::FILES_REF_LOCK_TIMEOUT.validate("-1".into()).is_ok());

        assert_eq!(
            Core::FILES_REF_LOCK_TIMEOUT.try_into_lock_timeout(Ok(Some(2500)))?,
            Some(Fail::AfterDurationWithBackoff(Duration::from_millis(2500)))
        );
        assert!(Core::FILES_REF_LOCK_TIMEOUT.validate("2500".into()).is_ok());
        crate::config::key::assert_config_error(
            &Core::FILES_REF_LOCK_TIMEOUT
                .try_into_lock_timeout(Err(crate::config::tree::config_value_error("err", "bogus")))
                .expect_err("invalid configuration"),
            "core.filesRefLockTimeout",
            Some("bogus".as_bytes().into()),
            None,
        );
        Ok(())
    }

    #[test]
    #[cfg(feature = "revision")]
    fn disambiguate() -> TestResult {
        use gix::revision::spec::parse::ObjectKindHint;
        for (value, expected) in [
            ("none", None),
            ("commit", Some(ObjectKindHint::Commit)),
            ("committish", Some(ObjectKindHint::Committish)),
            ("tree", Some(ObjectKindHint::Tree)),
            ("treeish", Some(ObjectKindHint::Treeish)),
            ("blob", Some(ObjectKindHint::Blob)),
        ] {
            assert_eq!(Core::DISAMBIGUATE.try_into_object_kind_hint(value).unwrap(), expected);
            assert!(Core::DISAMBIGUATE.validate(value.into()).is_ok());
        }
        crate::config::key::assert_config_error(
            &Core::DISAMBIGUATE
                .try_into_object_kind_hint("CommiT")
                .expect_err("invalid configuration"),
            "core.disambiguate",
            Some("CommiT".as_bytes().into()),
            None,
        );
        Ok(())
    }

    #[test]
    fn log_all_ref_updates() -> TestResult {
        assert_eq!(
            Core::LOG_ALL_REF_UPDATES.try_into_ref_updates(Ok(Some(true)))?,
            Some(gix_ref::store::WriteReflog::Normal)
        );
        assert!(Core::LOG_ALL_REF_UPDATES.validate("true".into()).is_ok());
        assert_eq!(
            Core::LOG_ALL_REF_UPDATES.try_into_ref_updates(Ok(Some(false)))?,
            Some(gix_ref::store::WriteReflog::Disable)
        );
        assert!(Core::LOG_ALL_REF_UPDATES.validate("0".into()).is_ok());
        let boolean = |value| gix_config::Boolean::try_from(value).map(|b| Some(b.0));
        assert_eq!(
            Core::LOG_ALL_REF_UPDATES.try_into_ref_updates(boolean("always"))?,
            Some(gix_ref::store::WriteReflog::Always)
        );
        assert!(Core::LOG_ALL_REF_UPDATES.validate("always".into()).is_ok());
        crate::config::key::assert_config_error(
            &Core::LOG_ALL_REF_UPDATES
                .try_into_ref_updates(boolean("invalid"))
                .expect_err("invalid configuration"),
            "core.logAllRefUpdates",
            Some("invalid".as_bytes().into()),
            None,
        );
        let err = Core::LOG_ALL_REF_UPDATES
            .validate("invalid".into())
            .expect_err("the value is neither a boolean nor 'always'");
        insta::assert_debug_snapshot!(gix_testtools::redact_debug_snapshot(&err, &[]), "log all ref updates", @r#"
        Invalid configuration value, key="core.logAllRefUpdates"

        Caused by:
            0: Invalid configuration value, key="core.logAllRefUpdates"
            1: Booleans need to be 'no', 'off', 'false', '' or 'yes', 'on', 'true' or any number, input="invalid"
        "#);
        assert!(err.is_validation());
        Ok(())
    }

    #[test]
    fn log_all_ref_updates_preserves_other_errors() {
        use gix_error::{ErrorExt, message};

        for context in [message("caller error"), message("caller error").with_input("always")] {
            let expected = context.to_string();
            let source = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
            let err = Core::LOG_ALL_REF_UPDATES
                .try_into_ref_updates(Err(source.and_raise(context)))
                .expect_err("caller errors without byte input are propagated");
            assert_eq!(
                err.error().to_string(),
                expected,
                "the caller's context and metadata are preserved"
            );
            assert!(
                err.downcast_any_ref::<std::io::Error>().is_some(),
                "the caller's original cause is preserved"
            );
        }
    }

    #[test]
    fn abbrev() -> TestResult {
        let object_hash = gix_hash::Kind::Sha1;
        assert_eq!(Core::ABBREV.try_into_abbreviation("4", object_hash)?, Some(4));
        for (input, expected) in [
            ("0x4", 4),
            ("010", 8),
            ("0b100", 4),
            ("40", 40),
            (" \t\n\r\x0b\x0c7", 7),
        ] {
            assert_eq!(
                Core::ABBREV.try_into_abbreviation(input, object_hash)?,
                Some(expected),
                "abbreviation lengths accept Git integer syntax within the existing range"
            );
        }
        assert_eq!(Core::ABBREV.try_into_abbreviation("auto", object_hash)?, None);

        assert_eq!(
            Core::ABBREV.try_into_abbreviation("AUto", object_hash)?,
            None,
            "case-insensitive"
        );
        assert_eq!(
            Core::ABBREV.try_into_abbreviation("false", object_hash)?,
            Some(object_hash.len_in_hex()),
            "turns abbreviations off entirely"
        );

        insta::assert_debug_snapshot!(Core::ABBREV
                .try_into_abbreviation("   ", object_hash)
                .expect_err("whitespace alone is not an abbreviation length"), "whitespace-only values retain the integer parse error", @r#"
        Invalid value for 'core.abbrev' = '   '. It must be between 4 and 40

        Caused by:
            0: Integers needs to be positive or negative numbers which may have a suffix like 1k, 42, or 50G, input="   "
        "#);
        for input in ["", "NO", "off"] {
            assert_eq!(
                Core::ABBREV.try_into_abbreviation(input, object_hash)?,
                Some(object_hash.len_in_hex()),
                "false values still disable abbreviation"
            );
        }
        for invalid in [
            "foo",
            "-1",
            "0",
            "0k",
            "3",
            "41",
            "1k",
            "9223372036854775807k",
            " auto ",
            "auto\u{a0}",
            " false",
            "7 ",
            "\u{a0}7",
        ] {
            assert!(
                Core::ABBREV.try_into_abbreviation(invalid, object_hash).is_err(),
                "invalid abbreviation {invalid:?} must not be accepted"
            );
        }
        Ok(())
    }

    #[test]
    fn delta_base_cache_limit() -> TestResult {
        assert_eq!(Core::DELTA_BASE_CACHE_LIMIT.try_into_usize(signed(1))?, Some(1));
        assert_eq!(Core::DELTA_BASE_CACHE_LIMIT.try_into_usize(signed(0))?, Some(0));
        assert!(Core::DELTA_BASE_CACHE_LIMIT.validate("0".into()).is_ok());
        assert!(Core::DELTA_BASE_CACHE_LIMIT.validate("1".into()).is_ok());
        crate::config::key::assert_config_error(
            &Core::DELTA_BASE_CACHE_LIMIT
                .try_into_usize(signed(-1))
                .expect_err("invalid configuration"),
            "core.deltaBaseCacheLimit",
            Some((-1_i64).into()),
            Some("GIX_PACK_CACHE_MEMORY"),
        );
        assert!(Core::DELTA_BASE_CACHE_LIMIT.validate("-1".into()).is_err());
        Ok(())
    }

    #[test]
    fn check_stat() -> TestResult {
        assert!(Core::CHECK_STAT.try_into_checkstat("default")?);
        assert!(!Core::CHECK_STAT.try_into_checkstat("minimal")?);
        crate::config::key::assert_config_error(
            &Core::CHECK_STAT
                .try_into_checkstat("normal")
                .expect_err("invalid configuration"),
            "core.checkStat",
            Some("normal".as_bytes().into()),
            None,
        );

        assert!(Core::CHECK_STAT.validate("default".into()).is_ok());
        assert!(Core::CHECK_STAT.validate("minimal".into()).is_ok());
        assert!(Core::CHECK_STAT.validate("foo".into()).is_err());
        Ok(())
    }

    #[test]
    #[cfg(feature = "attributes")]
    fn safecrlf() -> TestResult {
        for (value, expected) in [
            ("false", gix_filter::pipeline::CrlfRoundTripCheck::Skip),
            ("true", gix_filter::pipeline::CrlfRoundTripCheck::Fail),
            ("warn", gix_filter::pipeline::CrlfRoundTripCheck::Warn),
            ("WaRn", gix_filter::pipeline::CrlfRoundTripCheck::Warn),
        ] {
            assert_eq!(Core::SAFE_CRLF.try_into_safecrlf(value)?, expected);
            assert!(Core::SAFE_CRLF.validate(value.into()).is_ok());
        }
        crate::config::key::assert_config_error(
            &Core::SAFE_CRLF
                .try_into_safecrlf("invalid")
                .expect_err("invalid configuration"),
            "core.safecrlf",
            Some("invalid".as_bytes().into()),
            None,
        );
        Ok(())
    }

    #[test]
    #[cfg(feature = "attributes")]
    fn autocrlf() -> TestResult {
        for (value, expected) in [
            ("false", gix_filter::eol::AutoCrlf::Disabled),
            ("true", gix_filter::eol::AutoCrlf::Enabled),
            ("input", gix_filter::eol::AutoCrlf::Input),
            ("InPuT", gix_filter::eol::AutoCrlf::Input),
        ] {
            assert_eq!(Core::AUTO_CRLF.try_into_autocrlf(value)?, expected);
            assert!(Core::AUTO_CRLF.validate(value.into()).is_ok());
        }
        crate::config::key::assert_config_error(
            &Core::AUTO_CRLF
                .try_into_autocrlf("invalid")
                .expect_err("invalid configuration"),
            "core.autocrlf",
            Some("invalid".as_bytes().into()),
            None,
        );
        Ok(())
    }

    #[test]
    #[cfg(feature = "attributes")]
    fn eol() -> TestResult {
        for (value, expected) in [
            ("lf", gix_filter::eol::Mode::Lf),
            ("crlf", gix_filter::eol::Mode::CrLf),
            ("native", gix_filter::eol::Mode::default()),
            ("LF", gix_filter::eol::Mode::Lf),
            ("CrLf", gix_filter::eol::Mode::CrLf),
            ("NATIVE", gix_filter::eol::Mode::default()),
        ] {
            assert_eq!(Core::EOL.try_into_eol(value)?, expected);
            assert!(Core::EOL.validate(value.into()).is_ok());
        }
        crate::config::key::assert_config_error(
            &Core::EOL.try_into_eol("unknown").expect_err("invalid configuration"),
            "core.eol",
            Some("unknown".as_bytes().into()),
            None,
        );
        Ok(())
    }

    #[test]
    #[cfg(feature = "attributes")]
    fn check_round_trip_encoding() -> TestResult {
        for (value, expected) in [
            (Some("UTF-8 utf-16BE"), &["UTF-8", "utf-16BE"][..]),
            (Some("SHIFT-JIS,UTF-8"), &["SHIFT-JIS", "UTF-8"]),
            (Some("UTF-16LE, SHIFT-JIS"), &["UTF-16LE", "SHIFT-JIS"]),
            (Some("UTF-16LE\tSHIFT-JIS"), &["UTF-16LE", "SHIFT-JIS"]),
            (Some("UTF-16LE\r\nSHIFT-JIS"), &["UTF-16LE", "SHIFT-JIS"]),
            (Some("UTF-16LE\u{b}SHIFT-JIS"), &["UTF-16LE\u{b}SHIFT-JIS"]),
            (Some("UTF-16LE\u{c}SHIFT-JIS"), &["UTF-16LE\u{c}SHIFT-JIS"]),
            (Some("SOMETHING ELSE"), &["SOMETHING", "ELSE"]),
            (Some("UTF16LE"), &["UTF16LE"]),
            (Some(" , \t\r\n,"), &[]),
            (None, &["SHIFT-JIS"]),
        ] {
            assert_eq!(
                Core::CHECK_ROUND_TRIP_ENCODING.try_into_encodings(value)?,
                expected
                    .iter()
                    .copied()
                    .map(gix::bstr::BString::from)
                    .collect::<Vec<_>>(),
                "Git preserves labels and accepts comma, space, tab, CR and LF separators, excluding VT and FF"
            );
            if let Some(value) = value {
                assert!(
                    Core::CHECK_ROUND_TRIP_ENCODING.validate(value.into()).is_ok(),
                    "round-trip selection accepts unknown names without activating an encoding"
                );
            }
        }
        Ok(())
    }
}

mod index {
    use gix::config::tree::{Index, Key};
    use gix_testtools::TestResult;

    #[test]
    fn threads() -> TestResult {
        for (value, expected) in [
            ("false", 1),
            ("true", 0),
            ("", 1),
            ("off", 1),
            ("ON", 0),
            ("0", 0),
            ("1", 1),
            ("2", 2),
            ("12", 12),
            ("0k", 0),
            ("1k", 1024),
            ("0x10", 16),
            ("010", 8),
            ("0b10", 2),
            ("-1", 0),
            ("-1k", 0),
        ] {
            assert_eq!(
                Index::THREADS.try_into_index_threads(value)?,
                expected,
                "{value:?} retains its numeric or boolean meaning"
            );
            assert!(Index::THREADS.validate(value.into()).is_ok());
        }
        crate::config::key::assert_config_error(
            &Index::THREADS
                .try_into_index_threads("nothing")
                .expect_err("invalid configuration"),
            "index.threads",
            Some("nothing".as_bytes().into()),
            None,
        );
        Ok(())
    }
}

mod extensions {
    use gix::config::tree::{Extensions, Key};
    use gix_testtools::TestResult;

    #[test]
    fn object_format() -> TestResult {
        #[cfg(feature = "sha1")]
        {
            assert_eq!(
                Extensions::OBJECT_FORMAT.try_into_object_format("sha1")?,
                gix_hash::Kind::Sha1
            );
            assert_eq!(
                Extensions::OBJECT_FORMAT.try_into_object_format("SHA1")?,
                gix_hash::Kind::Sha1,
                "case-insensitive"
            );
            assert!(Extensions::OBJECT_FORMAT.validate("sha1".into()).is_ok());
        }
        #[cfg(feature = "sha256")]
        {
            assert_eq!(
                Extensions::OBJECT_FORMAT.try_into_object_format("sha256")?,
                gix_hash::Kind::Sha256
            );
            assert_eq!(
                Extensions::OBJECT_FORMAT.try_into_object_format("SHA256")?,
                gix_hash::Kind::Sha256,
                "case-insensitive"
            );
            assert!(Extensions::OBJECT_FORMAT.validate("sha256".into()).is_ok());
        }
        crate::config::key::assert_config_error(
            &Extensions::OBJECT_FORMAT
                .try_into_object_format("invalid")
                .expect_err("invalid configuration"),
            "extensions.objectFormat",
            Some("invalid".as_bytes().into()),
            None,
        );
        assert!(Extensions::OBJECT_FORMAT.validate("invalid".into()).is_err());
        assert!(
            Extensions::COMPAT_OBJECT_FORMAT.validate("invalid".into()).is_err(),
            "the compatibility extension also requires a known object format"
        );
        Ok(())
    }
}

mod init {
    use gix::config::tree::{Init, Key};

    /// Values are parsed like `extensions.objectFormat`, whose test covers the accepted names.
    #[test]
    fn default_object_format() {
        crate::config::key::assert_config_error(
            &Init::DEFAULT_OBJECT_FORMAT
                .try_into_object_format("invalid")
                .expect_err("invalid configuration"),
            "init.defaultObjectFormat",
            Some("invalid".as_bytes().into()),
            Some("GIT_DEFAULT_HASH"),
        );
        for err in [
            Init::DEFAULT_OBJECT_FORMAT
                .validate("invalid".into())
                .expect_err("invalid configuration"),
            Init::DEFAULT_OBJECT_FORMAT
                .validated_assignment("invalid".into())
                .expect_err("invalid assignment"),
        ] {
            crate::config::key::assert_config_error(
                &err,
                "init.defaultObjectFormat",
                Some("invalid".as_bytes().into()),
                Some("GIT_DEFAULT_HASH"),
            );
        }
    }
}

mod checkout {
    use gix::config::tree::{Checkout, Key};
    use gix_testtools::TestResult;

    fn int(value: i64) -> gix::Result<Option<i64>> {
        Ok(Some(value))
    }

    #[test]
    fn workers() -> TestResult {
        assert!(Checkout::WORKERS.validate("0".into()).is_ok());
        assert_eq!(Checkout::WORKERS.try_from_workers(int(0))?, Some(0));
        assert!(Checkout::WORKERS.validate("-1".into()).is_ok());
        assert_eq!(Checkout::WORKERS.try_from_workers(int(-1))?, Some(0));
        assert!(Checkout::WORKERS.validate("-2".into()).is_ok());
        assert!(Checkout::WORKERS.validate("3".into()).is_ok());
        assert_eq!(Checkout::WORKERS.try_from_workers(int(2))?, Some(2));
        Ok(())
    }
}

mod pack {
    use gix::config::tree::{Key, Pack};
    use gix_testtools::TestResult;

    #[test]
    fn index_version() -> TestResult {
        assert_eq!(
            Pack::INDEX_VERSION.try_into_index_version(Ok(Some(1)))?,
            Some(gix_pack::index::Version::V1)
        );
        assert!(Pack::INDEX_VERSION.validate("1".into()).is_ok());
        assert_eq!(
            Pack::INDEX_VERSION.try_into_index_version(Ok(Some(2)))?,
            Some(gix_pack::index::Version::V2)
        );
        assert!(Pack::INDEX_VERSION.validate("2".into()).is_ok());
        assert_eq!(
            Pack::INDEX_VERSION.try_into_index_version(Ok(None))?,
            None,
            "an unset key remains distinguishable from an explicitly configured version"
        );
        crate::config::key::assert_config_error(
            &Pack::INDEX_VERSION
                .try_into_index_version(Ok(Some(3)))
                .expect_err("invalid configuration"),
            "pack.indexVersion",
            Some(3_i64.into()),
            None,
        );
        assert!(Pack::INDEX_VERSION.validate("3".into()).is_err());
        assert!(Pack::INDEX_VERSION.validate("-1".into()).is_err());
        Ok(())
    }
}

mod protocol {
    use gix::config::tree::{Key, Protocol};
    #[cfg(any(feature = "blocking-network-client", feature = "async-network-client"))]
    use gix_testtools::TestResult;

    #[cfg(any(feature = "blocking-network-client", feature = "async-network-client"))]
    #[test]
    fn allow() -> TestResult {
        let mut error_snapshots = Vec::new();
        use gix::{config::tree::protocol, remote::url::scheme_permission::Allow};

        for (key, protocol_name_parameter) in [
            (&Protocol::ALLOW, None),
            (&protocol::NameParameter::ALLOW, Some("http")),
        ] {
            for (input, expected) in [
                ("always", Allow::Always),
                ("never", Allow::Never),
                ("user", Allow::User),
            ] {
                assert_eq!(key.try_into_allow(input, protocol_name_parameter)?, expected);
                assert!(key.validate(input.into()).is_ok());
            }
            let err = key
                .try_into_allow("User", protocol_name_parameter)
                .expect_err("protocol permissions are case-sensitive");
            assert_eq!(
                err.probable_cause().to_string(),
                r#"Unknown protocol permission "User", input="User""#,
                "the configuration context preserves the parser's error"
            );
            assert_eq!(
                err.metadata().next().expect("the parser retains its input")["input"],
                gix_error::MetadataValue::Bytes("User".into()),
                "the original input remains available through the error chain"
            );
            error_snapshots.push(gix_testtools::redact_debug_snapshot(&err.error(), &[]));
        }
        insta::assert_debug_snapshot!(error_snapshots, "allow", @r#"
        [
            Message {
                message: "The value \"User\" must be allow|deny|user in configuration key protocol.allow",
                class: Validation,
            },
            Message {
                message: "The value \"User\" must be allow|deny|user in configuration key protocol.http.allow",
                class: Validation,
            },
        ]
        "#);
        Ok(())
    }

    #[test]
    fn version() -> gix_testtools::TestResult {
        for valid in [0, 1, 2] {
            assert!(Protocol::VERSION.validate(valid.to_string().as_str().into()).is_ok());
        }

        let err = Protocol::VERSION
            .validate("5".into())
            .expect_err("protocol version 5 is unsupported");
        insta::assert_debug_snapshot!(err.probable_cause(), "version", @r#"
        Message {
            message: "protocol version 5 is unknown",
            class: Validation,
        }
        "#);
        assert!(err.is_validation());

        #[cfg(any(feature = "blocking-network-client", feature = "async-network-client"))]
        {
            for (valid, expected) in [
                (None, gix_protocol::transport::Protocol::V2),
                (Some(0), gix_protocol::transport::Protocol::V0),
                (Some(1), gix_protocol::transport::Protocol::V1),
                (Some(2), gix_protocol::transport::Protocol::V2),
            ] {
                assert_eq!(Protocol::VERSION.try_into_protocol_version(Ok(valid))?, expected);
            }

            crate::config::key::assert_config_error(
                &Protocol::VERSION
                    .try_into_protocol_version(Ok(Some(5)))
                    .expect_err("invalid configuration"),
                "protocol.version",
                Some(5_i64.into()),
                None,
            );
        }
        Ok(())
    }
}

mod gpg {
    use gix::{
        bstr::BStr,
        config::tree::{Gpg, Key, Section, gpg},
    };
    use gix_testtools::TestResult;

    #[test]
    fn format() -> TestResult {
        use gix_object::signature::Format;

        assert_eq!(
            Gpg::FORMAT.try_into_signature_format(None)?,
            Format::OpenPgp,
            "an unset format uses the key default"
        );
        assert_eq!(
            Gpg::FORMAT.try_into_signature_format(Some("ssh".into()))?,
            Format::Ssh,
            "explicit values are parsed by the signature format type"
        );
        Gpg::FORMAT.validated_assignment_fmt(&"ssh")?;
        for (value, unsupported) in [("open pgp", false), ("unknown", true)] {
            let err = Gpg::FORMAT
                .validate(value.into())
                .expect_err("the custom validator rejects invalid formats");
            assert_eq!(err.is_unsupported(), unsupported, "parser classification is preserved");
            assert_eq!(err.is_validation(), !unsupported, "parser classification is preserved");
            let metadata = err.metadata_merged();
            assert_eq!(
                metadata.get("key"),
                Some(&gix_error::MetadataValue::from("gpg.format")),
                "the key adds configuration context to the parser error"
            );
            assert_eq!(
                metadata.get("input"),
                Some(&gix_error::MetadataValue::from(value.as_bytes())),
                "the parser retains the original input"
            );
            crate::config::key::assert_input_occurrences(&err, value.into(), 1);
            assert!(
                Gpg::FORMAT.validated_assignment_fmt(&value).is_err(),
                "invalid formats cannot be assigned"
            );
        }
        Ok(())
    }

    #[test]
    fn keys_and_subsections_are_registered() {
        for (actual, expected) in [
            (Gpg::FORMAT.logical_name(), "gpg.format"),
            (Gpg::PROGRAM.logical_name(), "gpg.program"),
            (Gpg::MIN_TRUST_LEVEL.logical_name(), "gpg.minTrustLevel"),
            (gpg::OpenPgp::PROGRAM.logical_name(), "gpg.openpgp.program"),
            (gpg::X509::PROGRAM.logical_name(), "gpg.x509.program"),
            (gpg::Ssh::PROGRAM.logical_name(), "gpg.ssh.program"),
            (
                gpg::Ssh::DEFAULT_KEY_COMMAND.logical_name(),
                "gpg.ssh.defaultKeyCommand",
            ),
            (
                gpg::Ssh::ALLOWED_SIGNERS_FILE.logical_name(),
                "gpg.ssh.allowedSignersFile",
            ),
            (gpg::Ssh::REVOCATION_FILE.logical_name(), "gpg.ssh.revocationFile"),
        ] {
            assert_eq!(actual, expected);
        }
        assert_eq!(
            Gpg.sub_sections()
                .iter()
                .map(|section| section.name())
                .collect::<Vec<_>>(),
            ["openpgp", "x509", "ssh"]
        );
        for (key, expected) in [
            (&Gpg::PROGRAM as &dyn Key, BStr::new(b"gpg")),
            (&gpg::OpenPgp::PROGRAM, BStr::new(b"gpg")),
            (&gpg::X509::PROGRAM, BStr::new(b"gpgsm")),
            (&gpg::Ssh::PROGRAM, BStr::new(b"ssh-keygen")),
        ] {
            assert_eq!(key.default_value(), Some(expected), "default for {key:?}");
        }
        #[cfg(feature = "command")]
        for valid in ["undefined", "NEVER", "Marginal", "fully", "ultimate"] {
            assert!(
                Gpg::MIN_TRUST_LEVEL.validate(valid.into()).is_ok(),
                "Git accepts {valid} as a minimum trust level"
            );
        }
        for invalid in ["unknown", " ultimate ", "fully\u{a0}"] {
            assert!(
                Gpg::MIN_TRUST_LEVEL.validate(invalid.into()).is_err(),
                "Git rejects {invalid:?} as a minimum trust level"
            );
        }
    }
}

mod notes {
    use gix::config::tree::{Key, Notes};
    use gix_object::bstr::BString;
    use gix_testtools::TestResult;

    #[test]
    fn display_ref_metadata() {
        assert_eq!(Notes::DISPLAY_REF.logical_name(), "notes.displayRef");
        assert_eq!(
            Notes::DISPLAY_REF.the_environment_override(),
            "GIT_NOTES_DISPLAY_REF",
            "the key declares its corresponding environment variable"
        );
    }

    #[test]
    fn display_ref_parsing() -> TestResult {
        assert_eq!(
            Notes::DISPLAY_REF.try_into_display_refs(":refs/notes/review::refs/notes/*:")?,
            vec![BString::from("refs/notes/review"), BString::from("refs/notes/*")],
            "empty fields are ignored while literal and glob references retain their order"
        );
        Ok(())
    }

    #[test]
    fn display_ref_validation() {
        for valid in [
            "",
            "refs/notes/review",
            "refs/notes/*",
            "refs/notes/revie?",
            "refs/notes/[rs]eview",
            "refs/notes/review:refs/notes/*",
        ] {
            assert!(
                Notes::DISPLAY_REF.validate(valid.into()).is_ok(),
                "{valid} is a valid display-reference list"
            );
        }
        for invalid in ["review", "refs/notes/review:security", r"refs/notes/review\literal"] {
            assert!(
                Notes::DISPLAY_REF.validate(invalid.into()).is_err(),
                "{invalid} contains a reference that is neither fully qualified nor a glob"
            );
        }
    }
}

mod gitoxide {
    mod http {
        use gix_testtools::TestResult;
        use std::time::Duration;

        use gix::config::tree::{Key, gitoxide};

        #[test]
        fn connect_timeout() -> TestResult {
            assert_eq!(
                gitoxide::Http::CONNECT_TIMEOUT.validated_assignment_fmt(&Duration::from_secs(1).as_millis())?,
                "gitoxide.http.connectTimeout=1000"
            );
            Ok(())
        }
    }
    mod allow {
        use gix::config::tree::{Key, gitoxide};

        #[test]
        fn protocol_from_user() {
            for value in ["1", "true", "yes", "0", "false", "no"] {
                assert!(
                    gitoxide::Allow::PROTOCOL_FROM_USER.validate(value.into()).is_ok(),
                    "Git accepts {value} as a boolean"
                );
            }
            assert!(gitoxide::Allow::PROTOCOL_FROM_USER.validate("invalid".into()).is_err());
        }
    }
    mod commit {
        use gix::config::tree::{Key, gitoxide};

        #[test]
        fn author_and_committer_date() -> gix_testtools::TestResult {
            assert_eq!(
                gitoxide::Commit::AUTHOR_DATE.validated_assignment("Thu, 1 Aug 2022 12:45:06 +0800".into())?,
                "gitoxide.commit.authorDate=Thu, 1 Aug 2022 12:45:06 +0800"
            );
            assert_eq!(
                gitoxide::Commit::COMMITTER_DATE.validated_assignment("Thu, 1 Aug 2022 12:45:06 +0800".into())?,
                "gitoxide.commit.committerDate=Thu, 1 Aug 2022 12:45:06 +0800"
            );
            Ok(())
        }
    }
    mod author {
        use gix::config::tree::{Key, gitoxide};

        #[test]
        fn name_and_email_fallback() -> gix_testtools::TestResult {
            assert_eq!(
                gitoxide::Author::NAME_FALLBACK.validated_assignment("name".into())?,
                "gitoxide.author.nameFallback=name"
            );
            assert_eq!(
                gitoxide::Author::EMAIL_FALLBACK.validated_assignment("email".into())?,
                "gitoxide.author.emailFallback=email"
            );
            Ok(())
        }
    }
    mod committer {
        use gix::config::tree::{Key, gitoxide};

        #[test]
        fn name_and_email_fallback() -> gix_testtools::TestResult {
            assert_eq!(
                gitoxide::Committer::NAME_FALLBACK.validated_assignment("name".into())?,
                "gitoxide.committer.nameFallback=name"
            );
            assert_eq!(
                gitoxide::Committer::EMAIL_FALLBACK.validated_assignment("email".into())?,
                "gitoxide.committer.emailFallback=email"
            );
            Ok(())
        }
    }
    mod objects {
        use std::time::Duration;

        use gix::config::tree::{Key, gitoxide};
        use gix_testtools::TestResult;

        #[test]
        fn refresh_after() -> TestResult {
            assert_eq!(
                gitoxide::Objects::REFRESH_AFTER.validated_assignment_fmt(&Duration::from_secs(1).as_millis())?,
                "gitoxide.objects.refreshAfter=1000"
            );
            Ok(())
        }
    }
}

#[cfg(any(
    feature = "blocking-http-transport-reqwest",
    feature = "blocking-http-transport-curl"
))]
mod http {
    use gix::config::tree::{Http, Key};
    use gix_object::bstr::ByteSlice;
    use gix_testtools::TestResult;

    #[test]
    fn follow_redirects() -> TestResult {
        use gix_transport::client::blocking_io::http::options::FollowRedirects;
        assert_eq!(
            Http::FOLLOW_REDIRECTS.try_into_follow_redirects("initial", || unreachable!("no call"))?,
            FollowRedirects::Initial
        );
        for (actual, cb_val, expected) in [
            ("true", Ok(Some(true)), FollowRedirects::All),
            ("false", Ok(Some(false)), FollowRedirects::None),
            // even though this is uncommon, with leniency it's possible to force it to internally default
            ("true", Ok(None), FollowRedirects::Initial),
        ] {
            assert_eq!(
                Http::FOLLOW_REDIRECTS.try_into_follow_redirects(actual, || cb_val)?,
                expected
            );
            assert!(Http::FOLLOW_REDIRECTS.validate(actual.into()).is_ok());
        }

        let error = Http::FOLLOW_REDIRECTS
            .try_into_follow_redirects("something", || {
                Err(crate::config::tree::config_value_error("invalid", "something"))
            })
            .expect_err("invalid configuration");
        assert!(
            error
                .to_string()
                .starts_with("The follow redirects value must be 'initial', or boolean true or false"),
            "the converter supplies allowed-value guidance without relying on its caller"
        );
        crate::config::key::assert_config_error(
            &error,
            "http.followRedirects",
            Some("something".as_bytes().into()),
            None,
        );
        assert!(Http::FOLLOW_REDIRECTS.validate("foo".into()).is_err());
        Ok(())
    }

    #[test]
    fn extra_header() -> TestResult {
        assert_eq!(Http::EXTRA_HEADER.try_into_extra_header(vec!["a", "b"])?, ["a", "b"]);
        assert_eq!(
            Http::EXTRA_HEADER.try_into_extra_header(vec!["a", "b", "", "c", "d"])?,
            ["c", "d"]
        );

        assert!(Http::EXTRA_HEADER.validate("a".into()).is_ok());

        let invalid = b"\xF0\x80\x80";
        assert!(Http::EXTRA_HEADER.validate(invalid.as_bstr()).is_err());
        crate::config::key::assert_config_error(
            &Http::EXTRA_HEADER
                .try_into_extra_header(vec![invalid.as_bstr()])
                .expect_err("invalid configuration"),
            "http.extraHeader",
            Some(b"\xF0\x80\x80".as_slice().into()),
            None,
        );
        Ok(())
    }

    #[test]
    fn http_version() -> TestResult {
        use gix_transport::client::blocking_io::http::options::HttpVersion;

        for (actual, expected) in [("HTTP/1.1", HttpVersion::V1_1), ("HTTP/2", HttpVersion::V2)] {
            assert_eq!(Http::VERSION.try_into_http_version(actual)?, expected);
            assert!(Http::VERSION.validate(actual.into()).is_ok());
        }

        let error = Http::VERSION
            .try_into_http_version("invalid")
            .expect_err("invalid configuration");
        assert!(
            error
                .to_string()
                .starts_with("The HTTP version must be 'HTTP/2' or 'HTTP/1.1'"),
            "the converter supplies allowed-value guidance without relying on its caller"
        );
        crate::config::key::assert_config_error(&error, "http.version", Some("invalid".as_bytes().into()), None);
        assert!(Http::VERSION.validate("invalid".into()).is_err());
        Ok(())
    }

    #[test]
    fn ssl_version() -> TestResult {
        use gix_transport::client::blocking_io::http::options::SslVersion::*;

        for (actual, expected) in [
            ("default", Default),
            ("", Default),
            ("tlsv1", TlsV1),
            ("sslv2", SslV2),
            ("sslv3", SslV3),
            ("tlsv1.0", TlsV1_0),
            ("tlsv1.1", TlsV1_1),
            ("tlsv1.2", TlsV1_2),
            ("tlsv1.3", TlsV1_3),
        ] {
            assert_eq!(Http::SSL_VERSION.try_into_ssl_version(actual)?, expected);
            assert!(Http::SSL_VERSION.validate(actual.into()).is_ok());
        }

        crate::config::key::assert_config_error(
            &Http::SSL_VERSION
                .try_into_ssl_version("invalid")
                .expect_err("invalid configuration"),
            "http.sslVersion",
            Some("invalid".as_bytes().into()),
            Some("GIT_SSL_VERSION"),
        );
        assert!(Http::SSL_VERSION.validate("invalid".into()).is_err());
        Ok(())
    }

    #[test]
    fn proxy_auth_method() -> TestResult {
        use gix_transport::client::blocking_io::http::options::ProxyAuthMethod::*;
        for (actual, expected) in [
            ("anyauth", AnyAuth),
            ("basic", Basic),
            ("digest", Digest),
            ("negotiate", Negotiate),
            ("ntlm", Ntlm),
        ] {
            assert_eq!(Http::PROXY_AUTH_METHOD.try_into_proxy_auth_method(actual)?, expected);
            assert!(Http::PROXY_AUTH_METHOD.validate(actual.into()).is_ok());
        }

        crate::config::key::assert_config_error(
            &Http::PROXY_AUTH_METHOD
                .try_into_proxy_auth_method("invalid")
                .expect_err("invalid configuration"),
            "http.proxyAuthMethod",
            Some("invalid".as_bytes().into()),
            None,
        );
        assert!(Http::PROXY_AUTH_METHOD.validate("invalid".into()).is_err());
        Ok(())
    }
}

mod remote {
    use gix::{
        config::tree::{Key, Remote},
        remote,
    };
    use gix_testtools::TestResult;

    #[test]
    fn tag_opt() -> TestResult {
        assert_eq!(Remote::TAG_OPT.try_into_tag_opt("--tags")?, remote::fetch::Tags::All);
        assert!(Remote::TAG_OPT.validate("--tags".into()).is_ok());
        assert_eq!(
            Remote::TAG_OPT.try_into_tag_opt("--no-tags")?,
            remote::fetch::Tags::None
        );
        assert!(Remote::TAG_OPT.validate("--no-tags".into()).is_ok());

        crate::config::key::assert_config_error(
            &Remote::TAG_OPT
                .try_into_tag_opt("--unknown")
                .expect_err("invalid configuration"),
            "remote.<name>.tagOpt",
            Some("--unknown".as_bytes().into()),
            None,
        );
        Ok(())
    }

    #[test]
    fn url_and_push_url() {
        assert!(Remote::URL.try_into_url("http://example.org").is_ok());
        assert!(Remote::URL.validate("http://example.org".into()).is_ok());

        crate::config::key::assert_config_error(
            &Remote::URL.try_into_url("https://").expect_err("invalid configuration"),
            "remote.<name>.url",
            Some("https://".as_bytes().into()),
            None,
        );
        assert!(Remote::URL.validate("http://".into()).is_err());
    }

    #[test]
    fn refspecs() {
        let fetch_spec = "+refs/heads/*:refs/remotes/origin/*";
        assert!(
            Remote::FETCH
                .try_into_refspec(fetch_spec, gix_refspec::parse::Operation::Fetch)
                .is_ok()
        );
        assert!(Remote::FETCH.validate(fetch_spec.into()).is_ok());

        let push_spec = "HEAD:refs/heads/name";
        assert!(
            Remote::PUSH
                .try_into_refspec(push_spec, gix_refspec::parse::Operation::Push)
                .is_ok()
        );
        assert!(Remote::PUSH.validate(push_spec.into()).is_ok());

        let input = "*/*/*:refs/heads/*";
        for (name, error) in [
            (
                Remote::FETCH.logical_name(),
                Remote::FETCH.try_into_refspec(input, gix_refspec::parse::Operation::Fetch),
            ),
            (
                Remote::PUSH.logical_name(),
                Remote::PUSH.try_into_refspec(input, gix_refspec::parse::Operation::Push),
            ),
        ] {
            let error = error.expect_err("invalid configuration");
            assert_eq!(
                error.metadata().next().expect("the key retains the full refspec")["input"],
                gix_error::MetadataValue::from(input.as_bytes()),
                "caller metadata retains the full input even when the parser records only a pattern"
            );
            crate::config::key::assert_config_error(&error, &name, Some("*/*/*".as_bytes().into()), None);
        }
    }
}
