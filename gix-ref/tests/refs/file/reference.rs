mod reflog {
    mod packed {
        use gix_ref::file::ReferenceExt;

        use crate::file;

        #[test]
        fn iter() -> gix_testtools::TestResult {
            let store = file::store_with_packed_refs()?;
            let r = store.find("main")?;
            assert_eq!(r.log_iter(&store).all()?.expect("log exists").count(), 1);
            assert!(r.log_exists(&store)?, "it exists if its readable");
            Ok(())
        }

        #[test]
        fn iter_rev() -> gix_testtools::TestResult {
            let store = file::store_with_packed_refs()?;
            let r = store.find("main")?;
            assert_eq!(r.log_iter(&store).rev()?.expect("log exists").count(), 1);
            Ok(())
        }
    }

    mod loose {
        use crate::file;

        #[test]
        fn iter() -> gix_testtools::TestResult {
            let store = file::store()?;
            let r = store.find_loose("HEAD")?;
            let mut buf = Vec::new();
            assert_eq!(r.log_iter(&store, &mut buf)?.expect("log exists").count(), 1);
            assert!(r.log_exists(&store)?, "it exists if its readable");
            Ok(())
        }

        #[test]
        fn iter_rev() -> gix_testtools::TestResult {
            let store = file::store()?;
            let r = store.find_loose("HEAD")?;
            let mut buf = [0u8; 256];
            assert_eq!(r.log_iter_rev(&store, &mut buf)?.expect("log exists").count(), 1);
            Ok(())
        }
    }
}

mod peel {
    use gix_error::Message;
    use gix_object::FindExt;
    use gix_ref::{Reference, file::ReferenceExt};

    use crate::{
        file,
        file::{EmptyCommit, store_with_packed_refs},
        hex_to_id,
    };

    #[test]
    fn one_level() -> gix_testtools::TestResult {
        let store = file::store()?;
        let r = store.find_loose("HEAD")?;
        assert_eq!(r.kind(), gix_ref::Kind::Symbolic, "there is something to peel");

        let nr = Reference::from(r).follow(&store).expect("exists")?;
        assert!(
            matches!(nr.target.to_ref(), gix_ref::TargetRef::Object(_)),
            "iteration peels a single level"
        );
        assert!(nr.follow(&store).is_none(), "end of iteration");
        assert_eq!(
            nr.target.to_ref(),
            gix_ref::TargetRef::Object(&hex_to_id("134385f6d781b7e97062102c6a483440bfda2a03")),
            "we still have the peeled target"
        );
        Ok(())
    }

    #[test]
    fn peel_with_packed_involvement() -> gix_testtools::TestResult {
        let store = store_with_packed_refs()?;
        let mut head: Reference = store.find_loose("HEAD")?.into();
        let expected = hex_to_id("134385f6d781b7e97062102c6a483440bfda2a03");
        assert_eq!(head.peel_to_id(&store, &EmptyCommit)?, expected);
        assert_eq!(head.target.try_id().map(ToOwned::to_owned), Some(expected));

        let mut head = store.find("dt1")?;
        assert_eq!(head.peel_to_id(&store, &gix_object::find::Never)?, expected);
        assert_eq!(head.target.into_id(), expected);
        Ok(())
    }

    #[test]
    fn packed_tags_without_a_peeled_id_use_the_object_finder() -> gix_testtools::TestResult {
        for repo in ["fully-peeled", "peeled", "no-header"] {
            let store = file::named_store_at("make_packed_refs_with_peel_traits.sh", repo)?;
            let commit_id = store.find("refs/heads/main")?.target.into_id();
            let odb = file::odb_at(store.git_dir().join("objects"))?;
            let found = store.find("refs/tags/annotated")?;
            let iterated = store
                .iter()?
                .prefixed(b"refs/tags/".try_into()?)?
                .next()
                .expect("the only tag is packed")?;
            for (source, mut tag) in [("lookup", found), ("iteration", iterated)] {
                assert_eq!(
                    tag.peel_to_id(&store, &odb)?,
                    commit_id,
                    "{repo}: {source} peels the annotated tag through the object finder"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn peel_one_level_with_pack() -> gix_testtools::TestResult {
        let store = store_with_packed_refs()?;

        let mut head = store.find("dt1")?;
        assert_eq!(
            head.target.try_id().map(ToOwned::to_owned),
            Some(hex_to_id("4c3f4cce493d7beb45012e478021b5f65295e5a3"))
        );
        assert_eq!(
            head.kind(),
            gix_ref::Kind::Object,
            "its peeled, but does have another step to peel to…"
        );
        let final_stop = hex_to_id("134385f6d781b7e97062102c6a483440bfda2a03");
        assert_eq!(head.peeled, Some(final_stop), "…it knows its peeled object");

        assert_eq!(
            head.follow(&store).transpose()?,
            None,
            "but following doesn't do that, only real peeling does"
        );

        head.peel_to_id(&store, &EmptyCommit)?;
        assert_eq!(
            head.target.try_id().map(ToOwned::to_owned),
            Some(final_stop),
            "packed refs are always peeled (at least the ones we choose to read)"
        );
        assert_eq!(head.kind(), gix_ref::Kind::Object, "it's terminally peeled now");
        assert_eq!(
            head.follow(&store).transpose()?,
            None,
            "following doesn't change anything"
        );
        Ok(())
    }

    #[test]
    fn to_id_multi_hop() -> gix_testtools::TestResult {
        let store = file::store()?;
        let mut r: Reference = store.find_loose("multi-link")?.into();
        assert_eq!(r.kind(), gix_ref::Kind::Symbolic, "there is something to peel");

        let commit = hex_to_id("134385f6d781b7e97062102c6a483440bfda2a03");
        assert_eq!(r.peel_to_id(&store, &EmptyCommit)?, commit);
        assert_eq!(r, "refs/remotes/origin/multi-link-target3");

        let mut r: Reference = store.find_loose("dt1")?.into();
        assert_eq!(
            r.peel_to_id(&store, &EmptyCommit)?,
            hex_to_id("4c3f4cce493d7beb45012e478021b5f65295e5a3"),
            "points to a tag object without actual object lookup"
        );

        let odb = crate::file::odb_at(store.git_dir().join("objects"))?;
        let mut r: Reference = store.find_loose("dt1")?.into();
        assert_eq!(r.peel_to_id(&store, &odb)?, commit, "points to the commit with lookup");

        Ok(())
    }

    #[test]
    fn to_id_long_jump() -> gix_testtools::TestResult {
        for packed in [None, Some("packed")] {
            let store = file::store_at_with_args("make_multi_hop_ref.sh", packed)?;
            let odb = crate::file::odb_at(store.git_dir().join("objects"))?;

            let mut r: Reference = store.find("multi-hop")?;
            let commit_id = hex_to_id("134385f6d781b7e97062102c6a483440bfda2a03");
            assert_eq!(
                r.peel_to_id(&store, &odb)?,
                commit_id,
                "{packed:?}: peeling walks the resolved tag chain to the commit"
            );
            assert_eq!(r.peeled, Some(commit_id));
            assert_eq!(
                r.target.try_id(),
                Some(commit_id.as_ref()),
                "peeling updates the resolved reference to point to the commit"
            );

            let mut buf = Vec::new();
            let obj = odb.find(&commit_id, &mut buf)?;
            assert_eq!(obj.kind, gix_object::Kind::Commit, "always peeled to the first non-tag");

            let mut r: Reference = store.find("multi-hop")?;
            let tag_id = r.follow_to_object_packed(&store, store.cached_packed_buffer()?.as_ref().map(|p| &***p))?;
            let obj = odb.find(&tag_id, &mut buf)?;
            assert_eq!(obj.kind, gix_object::Kind::Tag, "the first direct object target");
            assert_eq!(
                obj.decode()?.into_tag().expect("tag").name,
                "dt2",
                "this is the first annotated tag, which points at dt1"
            );
            let mut r: Reference = store.find("multi-hop2")?;
            let other_tag_id =
                r.follow_to_object_packed(&store, store.cached_packed_buffer()?.as_ref().map(|p| &***p))?;
            assert_eq!(other_tag_id, tag_id, "it can follow with multiple hops as well");
        }
        Ok(())
    }

    #[test]
    fn symbolic_refs_peel_with_the_finders_replacement_settings() -> gix_testtools::TestResult {
        for (mode, packed_with_replacement) in [("replaced", false), ("packed-with-replacement", true)] {
            let store = file::store_at_with_args("make_multi_hop_ref.sh", [mode])?;
            let baseline = |name| -> gix_testtools::TestResult<gix_hash::ObjectId> {
                let hex = std::fs::read_to_string(store.git_dir().with_file_name(name))?;
                Ok(gix_hash::ObjectId::from_hex(hex.trim().as_bytes())?)
            };
            let original_commit_id = baseline("original-peeled")?;
            let replaced_commit_id = baseline("replaced-peeled")?;
            assert_ne!(
                original_commit_id, replaced_commit_id,
                "the replacement changes the peel"
            );

            let tag = store.find("refs/tags/dt2")?;
            let packed_commit_id = if packed_with_replacement {
                replaced_commit_id
            } else {
                original_commit_id
            };
            assert_eq!(
                tag.peeled,
                Some(packed_commit_id),
                "{mode}: the packed peel reflects the replacement settings at packing time"
            );

            let tag_id = tag.target.into_id();
            let replacement_tag_id = store.find("refs/tags/replacement")?.target.into_id();
            let open_odb = |replacement: Option<gix_hash::ObjectId>| {
                gix_odb::at_opts(
                    store.git_dir().join("objects"),
                    tag_id.kind(),
                    replacement.map(|id| (tag_id, id)),
                    Default::default(),
                )
            };
            for (replacement, ignore, expected_commit_id) in [
                (Some(replacement_tag_id), false, replaced_commit_id),
                (Some(replacement_tag_id), true, original_commit_id),
                (None, false, original_commit_id),
            ] {
                let mut odb = open_odb(replacement)?;
                odb.ignore_replacements = ignore;
                assert_eq!(
                    store.find("refs/multi-hop")?.peel_to_id(&store, &odb)?,
                    expected_commit_id,
                    "{mode}: peeling agrees with Git for {replacement:?} and ignore_replacements={ignore}"
                );
            }

            let odb = open_odb(Some(tag_id.kind().null()))?;
            let mut alias = store.find("refs/multi-hop")?;
            for _ in 0..2 {
                let err = alias
                    .peel_to_id(&store, &odb)
                    .expect_err("the replacement object is missing");
                assert!(
                    err.is_not_found(),
                    "{mode}: the packed peel cannot hide a missing replacement"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn to_id_cycle() -> gix_testtools::TestResult {
        let store = file::store()?;
        let mut r: Reference = store.find_loose("loop-a")?.into();
        assert_eq!(r.kind(), gix_ref::Kind::Symbolic, "there is something to peel");
        assert_eq!(r, "refs/loop-a");

        let err = r.peel_to_id(&store, &gix_object::find::Never).expect_err("cyclic refs");
        insta::assert_debug_snapshot!(gix_testtools::redact_debug_snapshot(&(err), &[(&(store.git_dir()).to_string_lossy(), "<git-dir>")]), "a symbolic cycle is corruption", @r#"Aborting symbolic reference cycle, path="<git-dir>/refs/loop-a""#);
        assert!(err.is_corrupted(), "a symbolic cycle is corruption");
        assert_eq!(err.iter_errors().count(), 1, "a cycle does not need a synthetic cause");
        let details = err.metadata().next().expect("cycle details");
        assert_eq!(
            err.downcast_any_ref::<Message>().expect("cycle diagnostic").class,
            Some(gix_error::Class::Corruption),
            "the diagnostic itself classifies the cycle"
        );
        assert_eq!(
            details["path"],
            gix_error::MetadataValue::from(store.git_dir().join("refs/loop-a")),
            "the path that closes the cycle remains available"
        );
        assert!(
            err.probable_cause().is::<Message>(),
            "the cycle diagnostic itself is the probable cause"
        );
        assert_eq!(r, "refs/loop-a", "the ref is not changed on error");

        let mut r: Reference = store.find_loose("loop-a")?.into();
        let err = r
            .follow_to_object_packed(&store, store.cached_packed_buffer()?.as_ref().map(|p| &***p))
            .expect_err("the symbolic references form a cycle");
        insta::assert_debug_snapshot!(gix_testtools::redact_debug_snapshot(&(err), &[(&(store.git_dir()).to_string_lossy(), "<git-dir>")]), "following also reports the cycle", @r#"Aborting symbolic reference cycle, path="<git-dir>/refs/loop-a""#);
        assert!(err.is_corrupted(), "following also reports the cycle");
        Ok(())
    }
}

mod parse {
    mod invalid {
        use gix_ref::file::loose::Reference;

        macro_rules! mktest {
            ($name:ident, $input:literal, $err:literal) => {
                #[test]
                fn $name() {
                    use std::convert::TryInto;
                    let err = Reference::try_from_path(
                        "HEAD".try_into().expect("this is a valid name"),
                        $input,
                        gix_hash::Kind::Sha1,
                    )
                    .expect_err("the loose reference content is invalid or unsupported");
                    assert_eq!(
                        err.is_unsupported(),
                        $input.as_slice() == b"ref: refs/heads/.invalid\n",
                        "only the reftable placeholder calls for a different storage backend"
                    );
                    assert_eq!(
                        err.metadata().next().expect("decode context")["input"],
                        gix_error::MetadataValue::from($input.as_slice()),
                        "the original contents remain available"
                    );
                    assert!(
                        err.iter_errors()
                            .any(|cause| cause.to_string().contains($err)),
                        "the error identifies why decoding failed: {err}"
                    );
                }
            };
        }

        mktest!(hex_id, b"foobar", "Reference content could not be parsed");
        mktest!(ref_tag, b"reff: hello", "Reference content could not be parsed");
        mktest!(
            reftable_placeholder,
            b"ref: refs/heads/.invalid\n",
            "This reference uses an unsupported storage backend, such as reftable"
        );
        mktest!(
            other_invalid_symbolic_target,
            b"ref: refs/heads/.invalid-other\n",
            "Invalid symbolic reference target"
        );
        mktest!(
            sha256_sized_id_for_sha1,
            b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n",
            "Reference content could not be parsed"
        );
        mktest!(
            trailing_garbage_after_id,
            b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaextra",
            "Reference content could not be parsed"
        );
    }
    mod valid {
        use gix_object::bstr::ByteSlice;
        use gix_ref::file::loose::Reference;

        use crate::sha1_hex_to_id;

        macro_rules! mktest {
            ($name:ident, $input:literal, $kind:path, $id:expr, $ref:expr) => {
                #[test]
                fn $name() {
                    use std::convert::TryInto;
                    let reference = Reference::try_from_path(
                        "HEAD".try_into().expect("valid static name"),
                        $input,
                        gix_hash::Kind::Sha1,
                    )
                    .unwrap();
                    assert_eq!(reference.kind(), $kind);
                    assert_eq!(reference.target.to_ref().try_id(), $id);
                    assert_eq!(
                        reference.target.to_ref().try_name().map(|n| n.as_bstr()),
                        $ref
                    );
                }
            };
        }

        mktest!(
            peeled,
            b"c5241b835b93af497cda80ce0dceb8f49800df1c\n",
            gix_ref::Kind::Object,
            Some(sha1_hex_to_id("c5241b835b93af497cda80ce0dceb8f49800df1c").as_ref()),
            None
        );

        mktest!(
            peeled_uppercase,
            b"C5241B835B93AF497CDA80CE0DCEB8F49800DF1C\n",
            gix_ref::Kind::Object,
            Some(sha1_hex_to_id("c5241b835b93af497cda80ce0dceb8f49800df1c").as_ref()),
            None
        );

        mktest!(
            symbolic,
            b"ref: refs/heads/main\n",
            gix_ref::Kind::Symbolic,
            None,
            Some(b"refs/heads/main".as_bstr())
        );

        mktest!(
            symbolic_more_than_one_space,
            b"ref:        refs/foobar\n",
            gix_ref::Kind::Symbolic,
            None,
            Some(b"refs/foobar".as_bstr())
        );

        #[test]
        fn symbolic_ignores_nul_suffix_like_git() {
            use std::convert::TryInto;

            let reference = Reference::try_from_path(
                "HEAD".try_into().expect("valid static name"),
                b"ref: refs/heads/main\0hidden-head-metadata",
                gix_hash::Kind::Sha1,
            )
            .expect("Git ignores bytes past the first NUL in symbolic ref files, so this parses as well");
            assert_eq!(
                reference.kind(),
                gix_ref::Kind::Symbolic,
                "the ref is still symbolic despite ignored trailing metadata"
            );
            assert_eq!(
                reference.target.to_ref().try_name().map(gix_ref::FullNameRef::as_bstr),
                Some(b"refs/heads/main".as_bstr()),
                "only the target before the first NUL is used"
            );
        }

        #[test]
        fn peeled_sha256() {
            use std::convert::TryInto;

            let input = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
            let reference = Reference::try_from_path(
                "HEAD".try_into().expect("valid static name"),
                input.as_bytes(),
                gix_hash::Kind::Sha256,
            )
            .unwrap();
            assert_eq!(reference.kind(), gix_ref::Kind::Object);
            let target_id = reference.target.to_ref().try_id().expect("non-symbolic").to_owned();
            assert_eq!(target_id.kind(), gix_hash::Kind::Sha256);
            assert_eq!(target_id, input);
        }
    }
}
