pub(crate) mod convert_to_diffable {

    use gix_diff::blob::{
        ResourceKind, pipeline,
        pipeline::{Options, WorktreeRoots},
    };
    use gix_filter::{eol, eol::AutoCrlf, pipeline::CrlfRoundTripCheck};
    use gix_object::{bstr::ByteSlice, tree::EntryKind};
    use gix_testtools::TestResult;

    use crate::util::{insert, object_db};

    #[test]
    fn simple() -> TestResult {
        for mode in [
            pipeline::Mode::ToWorktreeAndBinaryToText,
            pipeline::Mode::ToGit,
            pipeline::Mode::ToGitUnlessBinaryToTextIsPresent,
        ] {
            let tmp = gix_testtools::tempfile::TempDir::new()?;
            let mut filter = gix_diff::blob::Pipeline::new(
                WorktreeRoots {
                    old_root: Some(tmp.path().to_owned()),
                    new_root: None,
                },
                gix_filter::Pipeline::new(Default::default(), gix_testtools::object_hash(), Default::default()),
                vec![],
                default_options(),
            );

            let does_not_matter = gix_hash::Kind::Sha1.null();
            let mut buf = Vec::new();
            let a_name = "a";
            let a_content = "a-content";
            std::fs::write(tmp.path().join(a_name), a_content.as_bytes())?;
            let out = filter.convert_to_diffable(
                Some(&does_not_matter),
                EntryKind::Blob,
                a_name.into(),
                ResourceKind::OldOrSource,
                &mut |_, _| {},
                &gix_object::find::Never,
                mode,
                &mut buf,
            )?;
            assert!(out.driver_index.is_none(), "there was no driver");
            assert_eq!(out.data, Some(pipeline::Data::Buffer { is_derived: false }));
            assert_eq!(buf.as_bstr(), a_content, "there is no transformations configured");

            let link_name = "link";
            gix_fs::symlink::create(a_name.as_ref(), &tmp.path().join(link_name))?;
            let out = filter.convert_to_diffable(
                Some(&does_not_matter),
                EntryKind::Link,
                link_name.into(),
                ResourceKind::OldOrSource,
                &mut |_, _| {},
                &gix_object::find::Never,
                mode,
                &mut buf,
            )?;

            assert!(out.driver_index.is_none());
            assert_eq!(out.data, Some(pipeline::Data::Buffer { is_derived: false }));
            assert_eq!(
                buf.as_bstr(),
                a_name,
                "links are just files with a different mode, with its content pointing to the target"
            );

            filter.options.fs.symlink = false;
            let err = filter
                .convert_to_diffable(
                    Some(&does_not_matter),
                    EntryKind::Link,
                    link_name.into(),
                    ResourceKind::OldOrSource,
                    &mut |_, _| {},
                    &gix_object::find::Never,
                    mode,
                    &mut buf,
                )
                .expect_err("the caller disabled symlinks but supplied a symlink resource");
            assert!(
                err.is_validation(),
                "the resource mode contradicts the configured capabilities"
            );
            assert_eq!(
                err.to_string(),
                "Entry at \"link\" is declared as symlink but symlinks are disabled via core.symlinks",
                "classification preserves the diagnostic"
            );
            filter.options.fs.symlink = true;
            drop(tmp);

            let db = object_db();
            let b_content = "b-content";
            let id = insert(&db, b_content)?;

            let out = filter.convert_to_diffable(
                Some(&id),
                EntryKind::Blob,
                a_name.into(),
                ResourceKind::NewOrDestination,
                &mut |_, _| {},
                &db,
                mode,
                &mut buf,
            )?;

            assert!(out.driver_index.is_none(), "there was no driver");
            assert_eq!(out.data, Some(pipeline::Data::Buffer { is_derived: false }));
            assert_eq!(buf.as_bstr(), b_content, "there is no transformations configured");
        }

        Ok(())
    }

    #[test]
    fn symlinks_use_the_default_driver_on_the_target_bytes() -> TestResult {
        let tmp = gix_testtools::tempfile::TempDir::new()?;
        std::fs::write(tmp.path().join("target"), b"file contents")?;
        gix_fs::symlink::create("target".as_ref(), &tmp.path().join("link"))?;
        let db = object_db();
        let blob_id = insert(&db, "target")?;
        let mut filter = gix_diff::blob::Pipeline::new(
            WorktreeRoots {
                old_root: Some(tmp.path().to_owned()),
                new_root: None,
            },
            gix_filter::Pipeline::new(Default::default(), gix_testtools::object_hash(), Default::default()),
            vec![gix_diff::blob::Driver {
                name: "default".into(),
                is_binary: Some(true),
                binary_to_text_command: Some("echo link; cat <".into()),
                ..Default::default()
            }],
            default_options(),
        );
        let mut buf = Vec::new();
        for kind in [ResourceKind::OldOrSource, ResourceKind::NewOrDestination] {
            for mode in [
                pipeline::Mode::ToGit,
                pipeline::Mode::ToWorktreeAndBinaryToText,
                pipeline::Mode::ToGitUnlessBinaryToTextIsPresent,
            ] {
                let out = filter.convert_to_diffable(
                    Some(&blob_id),
                    EntryKind::Link,
                    "link".into(),
                    kind,
                    &mut |_, _| {},
                    &db,
                    mode,
                    &mut buf,
                )?;
                assert_eq!(out.driver_index, Some(0), "{kind}: symlinks use the default driver");
                if mode == pipeline::Mode::ToGit {
                    assert_eq!(
                        out.data,
                        Some(pipeline::Data::Binary { size: 6 }),
                        "{kind}: raw mode honors binary=true"
                    );
                    assert!(buf.is_empty());
                } else {
                    assert_eq!(out.data, Some(pipeline::Data::Buffer { is_derived: true }));
                    assert_eq!(
                        buf.as_bstr(),
                        "link\ntarget",
                        "{kind}: textconv reads the link, not the file"
                    );
                }
            }
        }
        Ok(())
    }

    #[test]
    fn invalid_resource_modes() -> gix_error::TestResult {
        let mut filter = gix_diff::blob::Pipeline::new(
            Default::default(),
            gix_filter::Pipeline::new(Default::default(), gix_testtools::object_hash(), Default::default()),
            vec![],
            default_options(),
        );
        for mode in [EntryKind::Tree, EntryKind::Commit] {
            let err = filter
                .convert_to_diffable(
                    Some(gix_hash::Kind::Sha1.null().as_ref()),
                    mode,
                    "a".into(),
                    ResourceKind::OldOrSource,
                    &mut |_, _| panic!("mode validation precedes attribute lookup"),
                    &gix_object::find::Never,
                    pipeline::Mode::ToGit,
                    &mut Vec::new(),
                )
                .expect_err("only files and symlinks can be converted to diffable resources");
            assert!(err.is_validation(), "these modes violate the pipeline's input contract");
            assert_eq!(
                err.to_string(),
                format!("Entry at \"a\" must be regular file or symlink, but was {mode:?}"),
                "classification preserves the diagnostic"
            );
        }
        Ok(())
    }

    #[test]
    fn binary_below_large_file_threshold() -> TestResult {
        let tmp = gix_testtools::tempfile::TempDir::new()?;
        let mut filter = gix_diff::blob::Pipeline::new(
            WorktreeRoots {
                old_root: None,
                new_root: Some(tmp.path().to_owned()),
            },
            gix_filter::Pipeline::new(Default::default(), gix_testtools::object_hash(), Default::default()),
            vec![],
            gix_diff::blob::pipeline::Options {
                large_file_threshold_bytes: 5,
                ..default_options()
            },
        );

        let does_not_matter = gix_hash::Kind::Sha1.null();
        let mut buf = Vec::new();
        let a_name = "a";
        let large_content = "a\0b";
        std::fs::write(tmp.path().join(a_name), large_content.as_bytes())?;
        let out = filter.convert_to_diffable(
            Some(&does_not_matter),
            EntryKind::BlobExecutable,
            a_name.into(),
            ResourceKind::NewOrDestination,
            &mut |_, _| {},
            &gix_object::find::Never,
            pipeline::Mode::default(),
            &mut buf,
        )?;
        assert!(out.driver_index.is_none(), "there was no driver");
        assert_eq!(out.data, Some(pipeline::Data::Binary { size: 3 }), "detected in buffer");
        assert_eq!(buf.len(), 0, "it should avoid querying that data in the first place");

        let db = object_db();
        let id = insert(&db, large_content)?;
        let out = filter.convert_to_diffable(
            Some(&id),
            EntryKind::Blob,
            a_name.into(),
            ResourceKind::OldOrSource,
            &mut |_, _| {},
            &db,
            pipeline::Mode::default(),
            &mut buf,
        )?;

        assert!(out.driver_index.is_none(), "there was no driver");
        assert_eq!(out.data, Some(pipeline::Data::Binary { size: 3 }));
        assert_eq!(buf.len(), 0, "it should avoid querying that data in the first place");

        Ok(())
    }

    #[test]
    fn above_large_file_threshold() -> TestResult {
        let tmp = gix_testtools::tempfile::TempDir::new()?;
        let mut filter = gix_diff::blob::Pipeline::new(
            WorktreeRoots {
                old_root: None,
                new_root: Some(tmp.path().to_owned()),
            },
            gix_filter::Pipeline::new(Default::default(), gix_testtools::object_hash(), Default::default()),
            vec![],
            gix_diff::blob::pipeline::Options {
                large_file_threshold_bytes: 4,
                ..default_options()
            },
        );

        let does_not_matter = gix_hash::Kind::Sha1.null();
        let mut buf = Vec::new();
        let a_name = "a";
        let large_content = "hello";
        std::fs::write(tmp.path().join(a_name), large_content.as_bytes())?;
        let out = filter.convert_to_diffable(
            Some(&does_not_matter),
            EntryKind::BlobExecutable,
            a_name.into(),
            ResourceKind::NewOrDestination,
            &mut |_, _| {},
            &gix_object::find::Never,
            pipeline::Mode::default(),
            &mut buf,
        )?;
        assert!(out.driver_index.is_none(), "there was no driver");
        assert_eq!(out.data, Some(pipeline::Data::Binary { size: 5 }));
        assert_eq!(buf.len(), 0, "it should avoid querying that data in the first place");

        // On windows, this test fails as it needs the link target to exist, and it was
        // hard to make it exist with a relative path, strangely enough.
        // For worktree checkouts, this works, that's all that matters for now.
        if !cfg!(windows) {
            let link_name = "link";
            gix_fs::symlink::create(large_content.as_ref(), &tmp.path().join(link_name))?;
            let out = filter.convert_to_diffable(
                Some(&does_not_matter),
                EntryKind::Link,
                link_name.into(),
                ResourceKind::NewOrDestination,
                &mut |_, _| {},
                &gix_object::find::Never,
                pipeline::Mode::default(),
                &mut buf,
            )?;

            assert!(out.driver_index.is_none());
            assert_eq!(
                out.data,
                Some(pipeline::Data::Buffer { is_derived: false }),
                "links are always read and never considered large"
            );
            assert_eq!(buf.as_bstr(), large_content);
        }
        drop(tmp);

        let db = object_db();
        let id = insert(&db, large_content)?;

        let out = filter.convert_to_diffable(
            Some(&id),
            EntryKind::Blob,
            a_name.into(),
            ResourceKind::OldOrSource,
            &mut |_, _| {},
            &db,
            pipeline::Mode::default(),
            &mut buf,
        )?;

        assert!(out.driver_index.is_none(), "there was no driver");
        assert_eq!(out.data, Some(pipeline::Data::Binary { size: 5 }));
        assert_eq!(buf.len(), 0, "it should avoid querying that data in the first place");

        Ok(())
    }

    #[test]
    fn non_existing() -> TestResult {
        let tmp = gix_testtools::tempfile::TempDir::new()?;
        let mut filter = gix_diff::blob::Pipeline::new(
            WorktreeRoots {
                old_root: Some(tmp.path().to_owned()),
                new_root: None,
            },
            gix_filter::Pipeline::new(Default::default(), gix_testtools::object_hash(), Default::default()),
            vec![],
            default_options(),
        );

        let null = gix_hash::Kind::Sha1.null();
        let mut buf = vec![1];
        let a_name = "a";
        assert!(
            !tmp.path().join(a_name).exists(),
            "precondition: worktree file doesn't exist"
        );
        let out = filter.convert_to_diffable(
            Some(&null),
            EntryKind::Blob,
            a_name.into(),
            ResourceKind::OldOrSource,
            &mut |_, _| {},
            &gix_object::find::Never,
            pipeline::Mode::default(),
            &mut buf,
        )?;
        assert!(out.driver_index.is_none(), "there was no driver");
        assert_eq!(out.data, None);
        assert_eq!(buf.len(), 0, "always cleared");

        buf.push(1);
        let out = filter.convert_to_diffable(
            Some(&null),
            EntryKind::Link,
            "link".into(),
            ResourceKind::OldOrSource,
            &mut |_, _| {},
            &gix_object::find::Never,
            pipeline::Mode::default(),
            &mut buf,
        )?;
        assert!(out.driver_index.is_none());
        assert_eq!(out.data, None);
        assert_eq!(buf.len(), 0, "always cleared");

        drop(tmp);

        buf.push(1);
        let out = filter.convert_to_diffable(
            Some(&null),
            EntryKind::Blob,
            a_name.into(),
            ResourceKind::NewOrDestination,
            &mut |_, _| {},
            &gix_object::find::Never,
            pipeline::Mode::default(),
            &mut buf,
        )?;

        assert!(out.driver_index.is_none(), "there was no driver");
        assert_eq!(out.data, None);
        assert_eq!(buf.len(), 0, "it's always cleared before any potential use");

        Ok(())
    }

    #[test]
    fn worktree_filter() -> TestResult {
        let tmp = gix_testtools::tempfile::TempDir::new()?;
        let filter = gix_filter::Pipeline::new(
            Default::default(),
            gix_testtools::object_hash(),
            gix_filter::pipeline::Options {
                eol_config: eol::Configuration {
                    auto_crlf: AutoCrlf::Enabled,
                    ..Default::default()
                },
                ..Default::default()
            },
        );
        let mut filter = gix_diff::blob::Pipeline::new(
            WorktreeRoots {
                old_root: Some(tmp.path().to_owned()),
                new_root: None,
            },
            filter,
            vec![],
            default_options(),
        );

        let does_not_matter = gix_hash::Kind::Sha1.null();
        let mut buf = Vec::new();
        let a_name = "a";
        let a_content = "a-content\n";
        std::fs::write(tmp.path().join(a_name), a_content.as_bytes())?;
        let out = filter.convert_to_diffable(
            Some(&does_not_matter),
            EntryKind::Blob,
            a_name.into(),
            ResourceKind::OldOrSource,
            &mut |_, _| {},
            &gix_object::find::Never,
            pipeline::Mode::default(),
            &mut buf,
        )?;
        assert!(out.driver_index.is_none(), "there was no driver");
        assert_eq!(out.data, Some(pipeline::Data::Buffer { is_derived: false }));
        assert_eq!(
            buf.as_bstr(),
            a_content,
            "worktree files are assumed to be filtered already, and are verbatim"
        );

        let b_name = "b";
        let b_content = "a\r\nb";
        std::fs::write(tmp.path().join(b_name), b_content.as_bytes())?;
        let out = filter.convert_to_diffable(
            Some(&does_not_matter),
            EntryKind::Blob,
            b_name.into(),
            ResourceKind::OldOrSource,
            &mut |_, _| {},
            &gix_object::find::Never,
            pipeline::Mode::ToGit,
            &mut buf,
        )?;
        assert!(out.driver_index.is_none(), "there was no driver");
        assert_eq!(out.data, Some(pipeline::Data::Buffer { is_derived: false }));
        assert_eq!(
            buf.as_bstr(),
            "a\nb",
            "worktree files are converted back to git if the mode needs it"
        );

        // On windows, this test fails as it needs the link target to exist, and it's kind of impossible
        // to test what we want to test apparently.
        if !cfg!(windows) {
            let link_name = "link";
            let link_content = "hello\n";
            gix_fs::symlink::create(link_content.as_ref(), &tmp.path().join(link_name))?;
            let out = filter.convert_to_diffable(
                Some(&does_not_matter),
                EntryKind::Link,
                link_name.into(),
                ResourceKind::OldOrSource,
                &mut |_, _| {},
                &gix_object::find::Never,
                pipeline::Mode::default(),
                &mut buf,
            )?;

            assert!(out.driver_index.is_none());
            assert_eq!(out.data, Some(pipeline::Data::Buffer { is_derived: false }));
            assert_eq!(
                buf.as_bstr(),
                link_content,
                "links aren't put through worktree filters, otherwise it would have its newlines replaced"
            );
        }
        drop(tmp);

        let db = object_db();
        let b_content = "b-content\n";
        let id = insert(&db, b_content)?;

        let out = filter.convert_to_diffable(
            Some(&id),
            EntryKind::Blob,
            a_name.into(),
            ResourceKind::NewOrDestination,
            &mut |_, _| {},
            &db,
            pipeline::Mode::default(),
            &mut buf,
        )?;

        assert!(out.driver_index.is_none(), "there was no driver");
        assert_eq!(out.data, Some(pipeline::Data::Buffer { is_derived: false }));
        assert_eq!(buf.as_bstr(), "b-content\r\n", "LF to CRLF by worktree filtering");

        let db = object_db();
        let b_content = "b\n";
        let id = insert(&db, b_content)?;
        let out = filter.convert_to_diffable(
            Some(&id),
            EntryKind::Blob,
            a_name.into(),
            ResourceKind::NewOrDestination,
            &mut |_, _| {},
            &db,
            pipeline::Mode::ToGit,
            &mut buf,
        )?;

        assert!(out.driver_index.is_none(), "there was no driver");
        assert_eq!(out.data, Some(pipeline::Data::Buffer { is_derived: false }));
        assert_eq!(buf.as_bstr(), "b\n", "no filtering was performed at all");

        Ok(())
    }

    #[test]
    fn worktree_filter_skips_null_id_lookups() -> TestResult {
        let tmp = gix_testtools::tempfile::TempDir::new()?;
        std::fs::write(tmp.path().join("a"), "worktree\r\n")?;
        let mut filter = gix_diff::blob::Pipeline::new(
            WorktreeRoots {
                old_root: None,
                new_root: Some(tmp.path().to_owned()),
            },
            gix_filter::Pipeline::new(
                Default::default(),
                gix_testtools::object_hash(),
                gix_filter::pipeline::Options {
                    crlf_roundtrip_check: CrlfRoundTripCheck::Fail,
                    eol_config: eol::Configuration {
                        auto_crlf: AutoCrlf::Input,
                        ..Default::default()
                    },
                    ..Default::default()
                },
            ),
            vec![],
            default_options(),
        );
        let objects = object_db();
        let index_id = insert(&objects, "index\r\n")?;
        let mut buf = Vec::new();
        for mode in [pipeline::Mode::ToGit, pipeline::Mode::ToGitUnlessBinaryToTextIsPresent] {
            for (id, expected) in [
                (crate::fixture_hash_kind().null(), "worktree\n"),
                (index_id, "worktree\r\n"),
            ] {
                let objects: &dyn gix_object::FindObjectOrHeader = if id.is_null() {
                    &gix_object::find::Never::panic_on_access()
                } else {
                    &objects
                };
                let out = filter.convert_to_diffable(
                    Some(&id),
                    EntryKind::Blob,
                    "a".into(),
                    ResourceKind::NewOrDestination,
                    &mut |_, _| {},
                    objects,
                    mode,
                    &mut buf,
                )?;
                assert_eq!(
                    out.data,
                    Some(pipeline::Data::Buffer { is_derived: false }),
                    "diff can read worktree contents even when safecrlf would reject staging them"
                );
                assert_eq!(
                    buf.as_bstr(),
                    expected,
                    "only a known index object can prevent CRLF normalization"
                );
            }
        }
        assert_eq!(
            filter.worktree_filter.options_mut().crlf_roundtrip_check,
            CrlfRoundTripCheck::Fail,
            "diff leaves the configured policy in place for other callers"
        );
        Ok(())
    }

    #[test]
    fn binary_by_buffer_inspection() -> TestResult {
        let tmp = gix_testtools::tempfile::TempDir::new()?;
        let root = crate::scripted_fixture_read_only("make_blob_repo.sh")?;
        let mut attributes = crate::blob::new_attributes_stack(root);
        let mut filter = gix_diff::blob::Pipeline::new(
            WorktreeRoots {
                old_root: Some(tmp.path().to_owned()),
                new_root: None,
            },
            gix_filter::Pipeline::new(Default::default(), gix_testtools::object_hash(), Default::default()),
            vec![gix_diff::blob::Driver {
                name: "c".into(),
                binary_to_text_command: Some(r"printf '\0'; cat <".into()),
                ..Default::default()
            }],
            default_options(),
        );

        let does_not_matter = gix_hash::Kind::Sha1.null();
        let mut buf = Vec::new();
        let a_name = "a";
        let a_content = "a\0b";
        std::fs::write(tmp.path().join(a_name), a_content.as_bytes())?;
        let out = filter.convert_to_diffable(
            Some(&does_not_matter),
            EntryKind::Blob,
            a_name.into(),
            ResourceKind::OldOrSource,
            &mut |_, _| {},
            &gix_object::find::Never,
            pipeline::Mode::default(),
            &mut buf,
        )?;
        assert!(out.driver_index.is_none(), "there was no driver");
        assert_eq!(out.data, Some(pipeline::Data::Binary { size: 3 }));
        assert_eq!(buf.len(), 0, "binary files aren't stored, even if we read them");

        // LINK with null-bytes can't be created, and generally we ignore a lot of checks on links
        // for good reason. Hard to test.
        drop(tmp);

        let db = object_db();
        let b_content = "b-co\0ntent\n";
        let id = insert(&db, b_content)?;

        let out = filter.convert_to_diffable(
            Some(&id),
            EntryKind::Blob,
            a_name.into(),
            ResourceKind::NewOrDestination,
            &mut |_, _| {},
            &db,
            pipeline::Mode::default(),
            &mut buf,
        )?;

        assert!(out.driver_index.is_none(), "there was no driver");
        assert_eq!(out.data, Some(pipeline::Data::Binary { size: 11 }));
        assert_eq!(buf.len(), 0, "buffers are cleared even if we read them");

        let platform = attributes.at_entry("c", None, &gix_object::find::Never)?;

        let id = insert(&db, "b")?;
        let out = filter.convert_to_diffable(
            Some(&id),
            EntryKind::Blob,
            "c".into(),
            ResourceKind::NewOrDestination,
            &mut |_, out| {
                let _ = platform.matching_attributes(out);
            },
            &db,
            pipeline::Mode::default(),
            &mut buf,
        )?;

        assert_eq!(out.driver_index, Some(0));
        assert_eq!(out.data, Some(pipeline::Data::Buffer { is_derived: true }));
        assert_eq!(
            buf.as_bstr(),
            "\0b",
            "if binary-text-conversion is set, we don't care if it outputs null-bytes, let everything pass"
        );

        Ok(())
    }

    #[test]
    fn failing_textconv_is_unclassified() -> gix_error::TestResult {
        let root = crate::scripted_fixture_read_only("make_blob_repo.sh")?;
        let mut attributes = crate::blob::new_attributes_stack(&root);
        let mut filter = gix_diff::blob::Pipeline::new(
            WorktreeRoots {
                old_root: Some(root),
                new_root: None,
            },
            gix_filter::Pipeline::new(Default::default(), gix_testtools::object_hash(), Default::default()),
            vec![gix_diff::blob::Driver {
                name: "a".into(),
                binary_to_text_command: Some("echo textconv-failure >&2; false".into()),
                ..Default::default()
            }],
            default_options(),
        );
        let entry = attributes.at_entry("a", None, &gix_object::find::Never)?;
        let err = filter
            .convert_to_diffable(
                Some(gix_hash::Kind::Sha1.null().as_ref()),
                EntryKind::Blob,
                "a".into(),
                ResourceKind::OldOrSource,
                &mut |_, out| {
                    let _ = entry.matching_attributes(out);
                },
                &gix_object::find::Never,
                pipeline::Mode::ToWorktreeAndBinaryToText,
                &mut Vec::new(),
            )
            .expect_err("the text conversion command exits unsuccessfully");
        assert!(
            err.classify().next().is_none(),
            "a subprocess failure alone does not establish invalid input, corruption, or retryability"
        );
        let diagnostic = err
            .iter_errors()
            .find_map(|err| err.downcast_ref::<gix_error::Message>())
            .expect("the conversion failure has a diagnostic message");
        assert!(
            diagnostic.message.starts_with("Binary-to-text conversion ") && diagnostic.message.ends_with(" failed"),
            "the conversion failure identifies the command and entry without repeating stderr"
        );
        assert_eq!(
            diagnostic.values.get("stderr"),
            Some(&gix_error::MetadataValue::from(b"textconv-failure\n".to_vec())),
            "the driver's stderr is retained in metadata"
        );
        Ok(())
    }

    #[test]
    fn diff_attribute_binary_detection_matches_git() -> TestResult {
        let root = crate::scripted_fixture_read_only("make_diff_attributes.sh")?;
        let mut attributes = crate::blob::new_attributes_stack(&root);
        let db = object_db();
        let blob_id = insert(&db, "a\0b\n")?;
        let mut buf = Vec::new();
        for baseline in ["auto", "default"] {
            let mut drivers = vec![gix_diff::blob::Driver {
                name: "custom".into(),
                is_binary: Some(true),
                ..Default::default()
            }];
            if baseline == "default" {
                drivers.push(gix_diff::blob::Driver {
                    name: "default".into(),
                    is_binary: Some(false),
                    ..Default::default()
                });
            }
            let mut filter = gix_diff::blob::Pipeline::new(
                WorktreeRoots {
                    old_root: Some(root.clone()),
                    new_root: None,
                },
                gix_filter::Pipeline::new(Default::default(), gix_testtools::object_hash(), Default::default()),
                drivers,
                default_options(),
            );
            let numstat = std::fs::read_to_string(root.join(baseline))?;
            assert_eq!(numstat.lines().count(), 7, "each attribute case has a Git baseline");
            for line in numstat.lines() {
                let (counts, path) = line.rsplit_once('\t').expect("numstat includes the path");
                let entry = attributes.at_entry(path, None, &gix_object::find::Never)?;
                for kind in [ResourceKind::OldOrSource, ResourceKind::NewOrDestination] {
                    let out = filter.convert_to_diffable(
                        Some(&blob_id),
                        EntryKind::Blob,
                        path.into(),
                        kind,
                        &mut |_, out| {
                            entry.matching_attributes(out);
                        },
                        &db,
                        pipeline::Mode::ToGit,
                        &mut buf,
                    )?;
                    let expected = if counts == "-\t-" {
                        pipeline::Data::Binary { size: 4 }
                    } else {
                        pipeline::Data::Buffer { is_derived: false }
                    };
                    assert_eq!(out.data, Some(expected), "{baseline}: {kind} {path}");
                }
            }
        }
        Ok(())
    }

    #[test]
    fn with_driver() -> TestResult {
        let root = crate::scripted_fixture_read_only("make_blob_repo.sh")?;
        let command = "echo to-text; cat <";
        let mut attributes = crate::blob::new_attributes_stack(&root);
        let mut filter = gix_diff::blob::Pipeline::new(
            WorktreeRoots {
                old_root: Some(root.clone()),
                new_root: None,
            },
            gix_filter::Pipeline::new(Default::default(), gix_testtools::object_hash(), Default::default()),
            vec![
                gix_diff::blob::Driver {
                    name: "a".into(),
                    binary_to_text_command: Some(command.into()),
                    ..Default::default()
                },
                gix_diff::blob::Driver {
                    name: "b".into(),
                    is_binary: Some(true),
                    ..Default::default()
                },
                gix_diff::blob::Driver {
                    name: "c".into(),
                    binary_to_text_command: Some(command.into()),
                    is_binary: Some(true),
                    ..Default::default()
                },
                gix_diff::blob::Driver {
                    name: "d".into(),
                    binary_to_text_command: Some(command.into()),
                    ..Default::default()
                },
                gix_diff::blob::Driver {
                    name: "missing".into(),
                    ..Default::default()
                },
            ],
            default_options(),
        );

        let db = object_db();
        let null = gix_hash::Kind::Sha1.null();
        let mut buf = Vec::new();
        let platform = attributes.at_entry("a", None, &gix_object::find::Never)?;
        let worktree_modes = [
            pipeline::Mode::ToWorktreeAndBinaryToText,
            pipeline::Mode::ToGitUnlessBinaryToTextIsPresent,
        ];
        let all_modes = [
            pipeline::Mode::ToGit,
            pipeline::Mode::ToWorktreeAndBinaryToText,
            pipeline::Mode::ToGitUnlessBinaryToTextIsPresent,
        ];
        for mode in worktree_modes {
            let out = filter.convert_to_diffable(
                Some(&null),
                EntryKind::Blob,
                "a".into(),
                ResourceKind::OldOrSource,
                &mut |_, out| {
                    let _ = platform.matching_attributes(out);
                },
                &gix_object::find::Never,
                mode,
                &mut buf,
            )?;
            assert_eq!(out.driver_index, Some(0));
            assert_eq!(
                out.data,
                Some(pipeline::Data::Buffer {
                    is_derived: !matches!(mode, pipeline::Mode::ToGit)
                })
            );
            assert_eq!(buf.as_bstr(), "to-text\na\n", "filter was applied");
        }

        let out = filter.convert_to_diffable(
            Some(&null),
            EntryKind::Blob,
            "a".into(),
            ResourceKind::OldOrSource,
            &mut |_, out| {
                let _ = platform.matching_attributes(out);
            },
            &gix_object::find::Never,
            pipeline::Mode::ToGit,
            &mut buf,
        )?;
        assert_eq!(out.driver_index, Some(0));
        assert_eq!(out.data, Some(pipeline::Data::Buffer { is_derived: false }));
        assert_eq!(buf.as_bstr(), "a\n", "unconditionally use git according to mode");

        let id = insert(&db, "a\n")?;
        for mode in worktree_modes {
            let out = filter.convert_to_diffable(
                Some(&id),
                EntryKind::Blob,
                "a".into(),
                ResourceKind::NewOrDestination,
                &mut |_, out| {
                    let _ = platform.matching_attributes(out);
                },
                &db,
                mode,
                &mut buf,
            )?;
            assert_eq!(out.driver_index, Some(0));
            assert_eq!(out.data, Some(pipeline::Data::Buffer { is_derived: true }));
            assert_eq!(buf.as_bstr(), "to-text\na\n", "filter was applied");
        }

        let out = filter.convert_to_diffable(
            Some(&id),
            EntryKind::Blob,
            "a".into(),
            ResourceKind::NewOrDestination,
            &mut |_, out| {
                let _ = platform.matching_attributes(out);
            },
            &db,
            pipeline::Mode::ToGit,
            &mut buf,
        )?;
        assert_eq!(out.driver_index, Some(0));
        assert_eq!(out.data, Some(pipeline::Data::Buffer { is_derived: false }));
        assert_eq!(
            buf.as_bstr(),
            "a\n",
            "no filter was applied in this mode, also when using the ODB"
        );

        for mode in all_modes {
            let platform = attributes.at_entry("missing", None, &gix_object::find::Never)?;
            buf.push(1);
            let out = filter.convert_to_diffable(
                Some(&null),
                EntryKind::Blob,
                "missing".into(), /* does not actually exist */
                ResourceKind::OldOrSource,
                &mut |_, out| {
                    let _ = platform.matching_attributes(out);
                },
                &gix_object::find::Never,
                mode,
                &mut buf,
            )?;
            assert_eq!(out.driver_index, Some(4), "despite missing, we get driver information");
            assert_eq!(out.data, None);
            assert_eq!(buf.len(), 0, "always cleared");

            buf.push(1);
            let out = filter.convert_to_diffable(
                Some(&null),
                EntryKind::Blob,
                "missing".into(), /* does not actually exist */
                ResourceKind::NewOrDestination,
                &mut |_, out| {
                    let _ = platform.matching_attributes(out);
                },
                &gix_object::find::Never,
                mode,
                &mut buf,
            )?;
            assert_eq!(out.driver_index, Some(4), "despite missing, we get driver information");
            assert_eq!(out.data, None);
            assert_eq!(buf.len(), 0, "always cleared");

            buf.push(1);
            let id = insert(&db, "link-target")?;
            let link = attributes.at_entry("c", None, &gix_object::find::Never)?;
            let out = filter.convert_to_diffable(
                Some(&id),
                EntryKind::Link,
                "c".into(),
                ResourceKind::NewOrDestination,
                &mut |_, out| {
                    let _ = link.matching_attributes(out);
                },
                &db,
                mode,
                &mut buf,
            )?;
            assert_eq!(out.driver_index, None, "symlinks ignore path-specific diff drivers");
            assert_eq!(out.data, Some(pipeline::Data::Buffer { is_derived: false }));
            assert_eq!(
                buf.as_bstr(),
                "link-target",
                "no matter what, links always look the same."
            );
        }

        let platform = attributes.at_entry("b", None, &gix_object::find::Never)?;
        for mode in all_modes {
            buf.push(1);
            let out = filter.convert_to_diffable(
                Some(&null),
                EntryKind::Blob,
                "b".into(),
                ResourceKind::OldOrSource,
                &mut |_, out| {
                    let _ = platform.matching_attributes(out);
                },
                &gix_object::find::Never,
                mode,
                &mut buf,
            )?;

            assert_eq!(out.driver_index, Some(1));
            assert_eq!(
                out.data,
                Some(pipeline::Data::Binary { size: 2 }),
                "binary value comes from driver, and it's always respected with worktree source"
            );
            assert_eq!(buf.len(), 0, "it's always cleared before any potential use");
        }

        let id = insert(&db, "b\n")?;
        for mode in all_modes {
            buf.push(1);
            let out = filter.convert_to_diffable(
                Some(&id),
                EntryKind::Blob,
                "b".into(),
                ResourceKind::NewOrDestination,
                &mut |_, out| {
                    let _ = platform.matching_attributes(out);
                },
                &db,
                mode,
                &mut buf,
            )?;

            assert_eq!(out.driver_index, Some(1));
            assert_eq!(
                out.data,
                Some(pipeline::Data::Binary { size: 2 }),
                "binary value comes from driver, and it's always respected with DB source"
            );
            assert_eq!(buf.len(), 0, "it's always cleared before any potential use");
        }

        let platform = attributes.at_entry("c", None, &gix_object::find::Never)?;
        for mode in worktree_modes {
            let out = filter.convert_to_diffable(
                Some(&null),
                EntryKind::Blob,
                "c".into(),
                ResourceKind::OldOrSource,
                &mut |_, out| {
                    let _ = platform.matching_attributes(out);
                },
                &gix_object::find::Never,
                mode,
                &mut buf,
            )?;
            assert_eq!(out.driver_index, Some(2));
            assert_eq!(
                out.data,
                Some(pipeline::Data::Buffer {
                    is_derived: !matches!(mode, pipeline::Mode::ToGit)
                })
            );
            assert_eq!(
                buf.as_bstr(),
                "to-text\nc\n",
                "filter was applied, it overrides binary=true"
            );
        }

        let id = insert(&db, "c\n")?;
        for mode in worktree_modes {
            let out = filter.convert_to_diffable(
                Some(&id),
                EntryKind::Blob,
                "c".into(),
                ResourceKind::NewOrDestination,
                &mut |_, out| {
                    let _ = platform.matching_attributes(out);
                },
                &db,
                mode,
                &mut buf,
            )?;
            assert_eq!(out.driver_index, Some(2));
            assert_eq!(out.data, Some(pipeline::Data::Buffer { is_derived: true }));
            assert_eq!(
                buf.as_bstr(),
                "to-text\nc\n",
                "filter was applied, it overrides binary=true"
            );
        }

        let platform = attributes.at_entry("unset", None, &gix_object::find::Never)?;
        for mode in all_modes {
            let out = filter.convert_to_diffable(
                Some(&null),
                EntryKind::Blob,
                "unset".into(),
                ResourceKind::OldOrSource,
                &mut |_, out| {
                    let _ = platform.matching_attributes(out);
                },
                &gix_object::find::Never,
                mode,
                &mut buf,
            )?;
            assert_eq!(
                out.driver_index, None,
                "no driver is associated, as `diff` is explicitly unset"
            );
            assert_eq!(
                out.data,
                Some(pipeline::Data::Binary { size: 6 }),
                "unset counts as binary"
            );
            assert_eq!(buf.len(), 0);
        }

        let id = insert(&db, "unset\n")?;
        for mode in all_modes {
            let out = filter.convert_to_diffable(
                Some(&id),
                EntryKind::Blob,
                "unset".into(),
                ResourceKind::NewOrDestination,
                &mut |_, out| {
                    let _ = platform.matching_attributes(out);
                },
                &db,
                mode,
                &mut buf,
            )?;
            assert_eq!(
                out.driver_index, None,
                "no driver is associated, as `diff` is explicitly unset"
            );
            assert_eq!(
                out.data,
                Some(pipeline::Data::Binary { size: 6 }),
                "unset counts as binary"
            );
            assert_eq!(buf.len(), 0);
        }

        let platform = attributes.at_entry("d", None, &gix_object::find::Never)?;
        let id = insert(&db, "d-in-db")?;
        for mode in worktree_modes {
            let out = filter.convert_to_diffable(
                Some(&null),
                EntryKind::Blob,
                "d".into(),
                ResourceKind::OldOrSource,
                &mut |_, out| {
                    let _ = platform.matching_attributes(out);
                },
                &gix_object::find::Never,
                mode,
                &mut buf,
            )?;
            assert_eq!(out.driver_index, Some(3));
            assert_eq!(
                out.data,
                Some(pipeline::Data::Buffer {
                    is_derived: !matches!(mode, pipeline::Mode::ToGit)
                })
            );
            assert_eq!(
                buf.as_bstr(),
                "to-text\nd\n",
                "the worktree + text conversion was triggered for worktree source"
            );

            let out = filter.convert_to_diffable(
                Some(&id),
                EntryKind::Blob,
                "d".into(),
                ResourceKind::NewOrDestination,
                &mut |_, out| {
                    let _ = platform.matching_attributes(out);
                },
                &db,
                mode,
                &mut buf,
            )?;
            assert_eq!(out.driver_index, Some(3));
            assert_eq!(out.data, Some(pipeline::Data::Buffer { is_derived: true }));
            assert_eq!(
                buf.as_bstr(),
                "to-text\nd-in-db",
                "the worktree + text conversion was triggered for db source"
            );
        }

        let platform = attributes.at_entry("e-no-attr", None, &gix_object::find::Never)?;
        let out = filter.convert_to_diffable(
            Some(&null),
            EntryKind::Blob,
            "e-no-attr".into(),
            ResourceKind::OldOrSource,
            &mut |_, out| {
                let _ = platform.matching_attributes(out);
            },
            &gix_object::find::Never,
            pipeline::Mode::ToGitUnlessBinaryToTextIsPresent,
            &mut buf,
        )?;
        assert_eq!(out.driver_index, None);
        assert_eq!(out.data, Some(pipeline::Data::Buffer { is_derived: false }));
        assert_eq!(
            buf.as_bstr(),
            "e\n",
            "no text filter, so git conversion was applied for worktree source"
        );

        let id = insert(&db, "e-in-db")?;
        let out = filter.convert_to_diffable(
            Some(&id),
            EntryKind::Blob,
            "e-no-attr".into(),
            ResourceKind::NewOrDestination,
            &mut |_, out| {
                let _ = platform.matching_attributes(out);
            },
            &db,
            pipeline::Mode::ToGitUnlessBinaryToTextIsPresent,
            &mut buf,
        )?;
        assert_eq!(out.driver_index, None);
        assert_eq!(out.data, Some(pipeline::Data::Buffer { is_derived: false }));
        assert_eq!(
            buf.as_bstr(),
            "e-in-db",
            "no text filter, so git conversion was applied for ODB source"
        );

        Ok(())
    }

    pub(crate) fn default_options() -> Options {
        Options {
            large_file_threshold_bytes: 0,
            fs: gix_fs::Capabilities {
                precompose_unicode: false,
                ignore_case: false,
                executable_bit: true,
                symlink: true,
            },
        }
    }
}
