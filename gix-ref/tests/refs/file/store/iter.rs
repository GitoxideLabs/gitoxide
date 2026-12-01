use crate::{
    file::{store, store_at, store_with_packed_refs},
    hex_to_id,
};
use gix_object::bstr::ByteSlice;

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "Needs filesystem that folds Unicode composition")]
fn emoji_parent_does_not_duplicate_precomposed_references() -> gix_testtools::TestResult {
    let tmp = gix_testtools::tempfile::tempdir()?;
    let root = tmp.path().join("📹");
    std::fs::create_dir_all(root.join("refs/heads"))?;
    let loose_commit_id = hex_to_id("1111111111111111111111111111111111111111");
    let packed_commit_id = hex_to_id("2222222222222222222222222222222222222222");
    std::fs::write(root.join("refs/heads/U\u{308}"), format!("{loose_commit_id}\n"))?;
    std::fs::write(root.join("packed-refs"), format!("{packed_commit_id} refs/heads/Ü\n"))?;
    let store = gix_ref::file::Store::at_opts(
        root,
        crate::fixture_hash_kind(),
        gix_ref::store::init::Options {
            precompose_unicode: true,
            ..Default::default()
        },
    );

    let refs = store.iter()?.all()?.collect::<std::result::Result<Vec<_>, _>>()?;
    assert_eq!(
        refs.len(),
        1,
        "the loose reference shadows its packed version even beneath an emoji parent"
    );
    assert_eq!(
        refs[0].name, "refs/heads/Ü",
        "reference names compose independently of the repository path"
    );
    assert_eq!(
        refs[0].target,
        gix_ref::Target::Object(loose_commit_id),
        "the loose reference takes precedence"
    );
    Ok(())
}

mod with_namespace {
    use gix_object::bstr::{BString, ByteSlice};

    use crate::file::{store_at, transaction::prepare_and_commit::empty_store};

    #[test]
    fn missing_refs_dir_yields_empty_iteration() -> gix_testtools::TestResult {
        let (_dir, store) = empty_store()?;
        assert_eq!(store.iter()?.all()?.count(), 0);
        assert_eq!(store.loose_iter()?.count(), 0);
        Ok(())
    }

    #[test]
    fn iteration_can_trivially_use_namespaces_as_prefixes() -> gix_testtools::TestResult {
        let store = store_at("make_namespaced_packed_ref_repository.sh")?;
        let packed = store.open_packed_buffer()?;

        let ns_two = gix_ref::namespace::expand("bar")?;
        let namespaced_refs = store
            .iter()?
            .prefixed(ns_two.as_bstr().try_into().unwrap())?
            .map(std::result::Result::unwrap)
            .map(|r: gix_ref::Reference| r.name)
            .collect::<Vec<_>>();
        let expected_namespaced_refs = vec![
            "refs/namespaces/bar/refs/heads/multi-link-target1",
            "refs/namespaces/bar/refs/multi-link",
            "refs/namespaces/bar/refs/remotes/origin/multi-link-target3",
            "refs/namespaces/bar/refs/tags/multi-link-target2",
        ];
        assert_eq!(namespaced_refs, expected_namespaced_refs);
        assert_eq!(
            store
                .loose_iter_prefixed(ns_two.as_bstr().try_into().unwrap())?
                .map(std::result::Result::unwrap)
                .collect::<Vec<_>>(),
            [
                "refs/namespaces/bar/refs/heads/multi-link-target1",
                "refs/namespaces/bar/refs/multi-link",
                "refs/namespaces/bar/refs/tags/multi-link-target2"
            ]
        );
        assert_eq!(
            packed
                .as_ref()
                .expect("present")
                .iter_prefixed(ns_two.as_bstr().to_owned())?
                .map(std::result::Result::unwrap)
                .collect::<Vec<_>>(),
            ["refs/namespaces/bar/refs/remotes/origin/multi-link-target3"]
        );
        for fullname in namespaced_refs {
            let reference = store.find(fullname.as_bstr())?;
            assert_eq!(
                reference.name, fullname,
                "it finds namespaced items by fully qualified name"
            );
            assert_eq!(
                store.find(fullname.as_bstr().splitn_str(2, b"/").nth(1).expect("name").as_bstr())?,
                fullname,
                "it will find namespaced items just by their shortened (but not shortest) name"
            );
            assert!(
                store
                    .try_find(reference.name_without_namespace(&ns_two).expect("namespaced"))?
                    .is_none(),
                "it won't find namespaced items by their full name without namespace"
            );
        }

        let ns_one = gix_ref::namespace::expand("foo")?;
        assert_eq!(
            store
                .iter()?
                .prefixed(ns_one.as_bstr().try_into().unwrap())?
                .map(std::result::Result::unwrap)
                .map(|r: gix_ref::Reference| (
                    r.name.as_bstr().to_owned(),
                    r.name_without_namespace(&ns_one)
                        .expect("stripping correct namespace always works")
                        .as_bstr()
                        .to_owned()
                ))
                .collect::<Vec<_>>(),
            vec![
                (BString::from("refs/namespaces/foo/refs/d1"), BString::from("refs/d1")),
                (
                    "refs/namespaces/foo/refs/remotes/origin/HEAD".into(),
                    "refs/remotes/origin/HEAD".into()
                ),
                (
                    "refs/namespaces/foo/refs/remotes/origin/main".into(),
                    "refs/remotes/origin/main".into()
                )
            ]
        );

        assert_eq!(
            store
                .iter()?
                .all()?
                .map(std::result::Result::unwrap)
                .filter_map(
                    |r: gix_ref::Reference| if r.name.as_bstr().starts_with_str("refs/namespaces") {
                        None
                    } else {
                        Some(r)
                    }
                )
                .collect::<Vec<_>>(),
            vec![
                "refs/heads/d1",
                "refs/heads/dt1",
                "refs/heads/main",
                "refs/tags/dt1",
                "refs/tags/t1"
            ],
            "we can find refs without namespace by manual filter, really just for testing purposes"
        );
        Ok(())
    }

    #[test]
    fn iteration_on_store_with_namespace_makes_namespace_transparent() -> gix_testtools::TestResult {
        let ns_two = gix_ref::namespace::expand("bar")?;
        let mut ns_store = {
            let mut s = store_at("make_namespaced_packed_ref_repository.sh")?;
            s.namespace = ns_two.clone().into();
            s
        };
        let packed = ns_store.open_packed_buffer()?;

        let expected_refs = vec![
            "refs/heads/multi-link-target1",
            "refs/multi-link",
            "refs/remotes/origin/multi-link-target3",
            "refs/tags/multi-link-target2",
        ];
        let ref_names = ns_store
            .iter()?
            .all()?
            .map(std::result::Result::unwrap)
            .map(|r: gix_ref::Reference| r.name)
            .collect::<Vec<_>>();
        assert_eq!(ref_names, expected_refs);

        for fullname in ref_names {
            assert_eq!(
                ns_store.find(fullname.as_bstr())?,
                fullname,
                "it finds namespaced items by fully qualified name, excluding namespace"
            );
            assert!(
                ns_store
                    .try_find(fullname.clone().prefix_namespace(&ns_two).as_ref())?
                    .is_none(),
                "it won't find namespaced items by their store-relative name with namespace"
            );
            assert_eq!(
                ns_store.find(fullname.as_bstr().splitn_str(2, b"/").nth(1).expect("name").as_bstr())?,
                fullname,
                "it finds partial names within the namespace"
            );
        }

        assert_eq!(
            packed
                .as_ref()
                .expect("present")
                .iter()?
                .map(std::result::Result::unwrap)
                .count(),
            8,
            "packed refs have no namespace support at all"
        );
        assert_eq!(
            ns_store
                .loose_iter()?
                .map(std::result::Result::unwrap)
                .collect::<Vec<_>>(),
            [
                "refs/heads/multi-link-target1",
                "refs/multi-link",
                "refs/tags/multi-link-target2",
            ],
            "loose iterators have namespace support as well"
        );

        {
            let prev = ns_store.namespace.take();
            assert_eq!(
                ns_store
                    .loose_iter()?
                    .map(std::result::Result::unwrap)
                    .collect::<Vec<_>>(),
                [
                    "refs/namespaces/bar/refs/heads/multi-link-target1",
                    "refs/namespaces/bar/refs/multi-link",
                    "refs/namespaces/bar/refs/tags/multi-link-target2",
                    "refs/namespaces/foo/refs/remotes/origin/HEAD"
                ],
                "we can iterate without namespaces as well"
            );
            ns_store.namespace = prev;
        }

        let ns_one = gix_ref::namespace::expand("foo")?;
        ns_store.namespace = ns_one.into();

        assert_eq!(
            ns_store
                .iter()?
                .all()?
                .map(std::result::Result::unwrap)
                .collect::<Vec<_>>(),
            vec!["refs/d1", "refs/remotes/origin/HEAD", "refs/remotes/origin/main"],
        );
        Ok(())
    }
}

#[test]
fn no_packed_available_thus_no_iteration_possible() -> gix_testtools::TestResult {
    let store_without_packed = store()?;
    assert!(
        store_without_packed.open_packed_buffer()?.is_none(),
        "there is no packed refs in this store"
    );
    Ok(())
}

#[test]
fn packed_file_iter() -> gix_testtools::TestResult {
    let store = store_with_packed_refs()?;
    assert_eq!(store.open_packed_buffer()?.expect("pack available").iter()?.count(), 11);
    Ok(())
}

#[test]
fn pseudo_refs_iter() -> gix_testtools::TestResult {
    let store = store_at("make_pseudo_ref_repository.sh")?;

    let actual = store
        .iter_pseudo()?
        .map(std::result::Result::unwrap)
        .collect::<Vec<_>>();

    assert_eq!(actual, ["FETCH_HEAD", "HEAD", "JIRI_HEAD"]);
    Ok(())
}

#[test]
fn loose_iter_with_broken_refs() -> gix_testtools::TestResult {
    let store = store()?;

    let mut actual: Vec<_> = store.loose_iter()?.collect();
    assert_eq!(actual.len(), 18);
    actual.sort_by_key(std::result::Result::is_err);
    let first_error = actual
        .iter()
        .enumerate()
        .find_map(|(idx, r)| if r.is_err() { Some(idx) } else { None })
        .expect("there is an error");

    insta::assert_debug_snapshot!(first_error, "there is exactly one invalid item, and it didn't abort the iterator most importantly", @"17");
    insta::assert_debug_snapshot!(gix_testtools::redact_debug_snapshot(actual[first_error].as_ref().expect_err("unparsable ref"), &[(r"refs\broken", "refs/broken")]), "loose iter with broken refs", @r#"
    The reference at "refs/broken" could not be decoded

    Caused by:
        0: Reference content could not be parsed, input="notahexsha\n"
    "#);
    let ref_paths: Vec<_> = actual
        .drain(..first_error)
        .filter_map(std::result::Result::ok)
        .collect();

    assert_eq!(
        ref_paths,
        vec![
            "d1",
            "heads/A",
            "heads/d1",
            "heads/dt1",
            "heads/main",
            "heads/multi-link-target1",
            "loop-a",
            "loop-b",
            "multi-link",
            "prefix/feature-suffix",
            "prefix/feature/sub/dir/algo",
            "remotes/origin/HEAD",
            "remotes/origin/main",
            "remotes/origin/multi-link-target3",
            "tags/dt1",
            "tags/multi-link-target2",
            "tags/t1"
        ]
        .into_iter()
        .map(|p| format!("refs/{p}"))
        .collect::<Vec<_>>(),
        "all paths are as expected"
    );
    Ok(())
}

#[test]
fn loose_iter_with_prefix() -> gix_testtools::TestResult {
    let prefix_with_slash = b"refs/heads/";
    let actual = store()?
        .loose_iter_prefixed(prefix_with_slash.try_into().unwrap())?
        .collect::<std::result::Result<Vec<_>, _>>()?;

    assert_eq!(
        actual,
        [
            "refs/heads/A",
            "refs/heads/d1",
            "refs/heads/dt1",
            "refs/heads/main",
            "refs/heads/multi-link-target1",
        ],
        "all paths are as expected"
    );
    Ok(())
}

#[test]
fn loose_iter_with_partial_prefix_dir() -> gix_testtools::TestResult {
    let prefix_without_slash = b"refs/heads";
    let actual = store()?
        .loose_iter_prefixed(prefix_without_slash.try_into().unwrap())?
        .collect::<std::result::Result<Vec<_>, _>>()?;

    assert_eq!(
        actual,
        [
            "refs/heads/A",
            "refs/heads/d1",
            "refs/heads/dt1",
            "refs/heads/main",
            "refs/heads/multi-link-target1",
        ],
        "all paths are as expected"
    );
    Ok(())
}

#[test]
fn loose_iter_with_partial_prefix() -> gix_testtools::TestResult {
    let actual = store()?
        .loose_iter_prefixed(b"refs/heads/d".as_bstr().try_into().unwrap())?
        .collect::<std::result::Result<Vec<_>, _>>()?;

    assert_eq!(actual, ["refs/heads/d1", "refs/heads/dt1"], "all paths are as expected");
    Ok(())
}

#[test]
fn overlay_iter() -> gix_testtools::TestResult {
    use gix_ref::Target::*;

    let store = store_at("make_packed_ref_repository_for_overlay.sh")?;
    let ref_names = store
        .iter()?
        .all()?
        .map(|r| r.map(|r| (r.name.as_bstr().to_owned(), r.target)))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let c1 = hex_to_id("134385f6d781b7e97062102c6a483440bfda2a03");
    let c2 = hex_to_id("9902e3c3e8f0c569b4ab295ddf473e6de763e1e7");
    assert_eq!(
        ref_names,
        vec![
            (b"refs/heads/A".as_bstr().to_owned(), Object(c1)),
            (b"refs/heads/main".into(), Object(c1)),
            ("refs/heads/newer-as-loose".into(), Object(c2)),
            ("refs/prefix/feature-suffix".into(), Object(c1)),
            ("refs/prefix/feature/sub/dir/algo".into(), Object(c1)),
            (
                "refs/remotes/origin/HEAD".into(),
                Symbolic("refs/remotes/origin/main".try_into()?),
            ),
            ("refs/remotes/origin/main".into(), Object(c1)),
            (
                "refs/tags/tag-object".into(),
                Object(hex_to_id("b3109a7e51fc593f85b145a76c70ddd1d133fafd")),
            )
        ]
    );
    Ok(())
}

#[test]
fn overlay_iter_survives_refs_packed_and_deleted_while_iterating() -> gix_testtools::TestResult {
    use gix_ref::Target::*;

    let (dir, store) = crate::file::store_writable("make_ref_repository.sh")?;
    let main_id = store.find("main")?.target;
    gix_testtools::git(dir.path(), "branch z/topic")?;
    gix_testtools::git(dir.path(), "symbolic-ref refs/heads/z/keep refs/heads/main")?;
    let platform = store.iter()?;
    let prefix = b"refs/heads/".try_into()?;
    let mut iter = platform.prefixed(prefix)?;
    let first = iter.next().expect("refs/heads/ has loose refs")?;
    assert_eq!(
        first.name.as_bstr(),
        "refs/heads/A",
        "the first ref is read before its siblings are packed"
    );

    gix_testtools::git(dir.path(), "pack-refs --all --prune")?;
    gix_testtools::git(dir.path(), "update-ref -d refs/heads/d1")?;
    assert!(
        store.git_dir().join("refs/heads/z/keep").is_file(),
        "the symbolic ref keeps the nested directory present during pruning"
    );
    assert!(
        !store.git_dir().join("refs/heads/z/topic").exists(),
        "the nested branch moved to packed-refs"
    );

    let rest = iter
        .map(|r| r.map(|r| (r.name.as_bstr().to_owned(), r.target)))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    assert_eq!(
        rest,
        vec![
            (b"refs/heads/d1".as_bstr().to_owned(), main_id.clone()),
            (b"refs/heads/dt1".as_bstr().to_owned(), main_id.clone()),
            (b"refs/heads/main".into(), main_id.clone()),
            (
                "refs/heads/multi-link-target1".into(),
                Symbolic("refs/tags/multi-link-target2".try_into()?),
            ),
            ("refs/heads/z/keep".into(), Symbolic("refs/heads/main".try_into()?)),
            ("refs/heads/z/topic".into(), main_id),
        ],
        "the iterator retains the loose snapshot it took before packing and deletion"
    );

    let git_refs = gix_testtools::git(dir.path(), "for-each-ref --format=%(refname) refs/heads/")?;
    let current_refs = platform
        .prefixed(prefix)?
        .map(|r| r.map(|r| r.name.to_string()))
        .collect::<gix_error::Result<Vec<_>>>()?;
    assert_eq!(
        current_refs,
        git_refs.lines().collect::<Vec<_>>(),
        "a new iterator on the same platform sees the packed branches and the deletion"
    );
    Ok(())
}

#[test]
fn overlay_iter_reproduce_1850() -> gix_testtools::TestResult {
    let store = store_at("make_repo_for_1850_repro.sh")?;
    let ref_names = store
        .iter()?
        .all()?
        .map(|r| r.map(|r| (r.name.as_bstr().to_owned(), r.target)))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    if crate::fixture_hash_kind() != gix_hash::Kind::Sha1 {
        insta::assert_debug_snapshot!(gix_testtools::redact_debug_snapshot(&(ref_names), &[]), @r#"
        [
            (
                "refs/heads/ig-branch-remote",
                Object(
                    Oid(1),
                ),
            ),
            (
                "refs/heads/ig-inttest",
                Object(
                    Oid(2),
                ),
            ),
            (
                "refs/heads/ig-pr4021",
                Object(
                    Oid(3),
                ),
            ),
            (
                "refs/heads/ig/aliases",
                Object(
                    Oid(4),
                ),
            ),
            (
                "refs/heads/ig/cifail",
                Object(
                    Oid(5),
                ),
            ),
            (
                "refs/heads/ig/push-name",
                Object(
                    Oid(6),
                ),
            ),
        ]
        "#);
    } else {
        insta::assert_debug_snapshot!(gix_testtools::redact_debug_snapshot(&(ref_names), &[]), @r#"
        [
            (
                "refs/heads/ig-branch-remote",
                Object(
                    Oid(1),
                ),
            ),
            (
                "refs/heads/ig-inttest",
                Object(
                    Oid(2),
                ),
            ),
            (
                "refs/heads/ig-pr4021",
                Object(
                    Oid(3),
                ),
            ),
            (
                "refs/heads/ig/aliases",
                Object(
                    Oid(4),
                ),
            ),
            (
                "refs/heads/ig/cifail",
                Object(
                    Oid(5),
                ),
            ),
            (
                "refs/heads/ig/push-name",
                Object(
                    Oid(6),
                ),
            ),
        ]
        "#);
    }
    Ok(())
}

#[test]
fn overlay_iter_reproduce_1928() -> gix_testtools::TestResult {
    let store = store_at("make_repo_for_1928_repro.sh")?;
    let ref_names = store
        .iter()?
        .all()?
        .map(|r| r.map(|r| (r.name.as_bstr().to_owned(), r.target)))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    if crate::fixture_hash_kind() != gix_hash::Kind::Sha1 {
        assert_eq!(
            ref_names.iter().map(|(name, _)| name.to_string()).collect::<Vec<_>>(),
            vec!["refs/heads/a-", "refs/heads/a/b", "refs/heads/a0"]
        );
        return Ok(());
    }
    insta::assert_debug_snapshot!(gix_testtools::redact_debug_snapshot(&(ref_names), &[]), @r#"
    [
        (
            "refs/heads/a-",
            Object(
                Oid(1),
            ),
        ),
        (
            "refs/heads/a/b",
            Object(
                Oid(2),
            ),
        ),
        (
            "refs/heads/a0",
            Object(
                Oid(3),
            ),
        ),
    ]
    "#);
    Ok(())
}

#[test]
fn overlay_prefixed_iter() -> gix_testtools::TestResult {
    use gix_ref::Target::*;

    let store = store_at("make_packed_ref_repository_for_overlay.sh")?;
    let ref_names = store
        .iter()?
        .prefixed(b"refs/heads/".try_into().unwrap())?
        .map(|r| r.map(|r| (r.name.as_bstr().to_owned(), r.target)))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let c1 = hex_to_id("134385f6d781b7e97062102c6a483440bfda2a03");
    let c2 = hex_to_id("9902e3c3e8f0c569b4ab295ddf473e6de763e1e7");
    assert_eq!(
        ref_names,
        vec![
            (b"refs/heads/A".as_bstr().to_owned(), Object(c1)),
            (b"refs/heads/main".into(), Object(c1)),
            ("refs/heads/newer-as-loose".into(), Object(c2)),
        ]
    );
    Ok(())
}

#[test]
fn overlay_partial_prefix_iter() -> gix_testtools::TestResult {
    use gix_ref::Target::*;

    let store = store_at("make_packed_ref_repository_for_overlay.sh")?;
    let ref_names = store
        .iter()?
        .prefixed(b"refs/heads/m".try_into().unwrap())? // 'm' is partial
        .map(|r| r.map(|r| (r.name.as_bstr().to_owned(), r.target)))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let c1 = hex_to_id("134385f6d781b7e97062102c6a483440bfda2a03");
    assert_eq!(ref_names, vec![(b"refs/heads/main".as_bstr().to_owned(), Object(c1)),]);
    Ok(())
}

#[test]
/// The prefix `refs/d` should match `refs/d1` but not `refs/heads/d1`.
fn overlay_partial_prefix_iter_reproduce_1934() -> gix_testtools::TestResult {
    use gix_ref::Target::*;

    let store = store_at("make_ref_repository.sh")?;
    let c1 = hex_to_id("134385f6d781b7e97062102c6a483440bfda2a03");

    let ref_names = store
        .iter()?
        .prefixed(b"refs/d".try_into().unwrap())?
        .map(|r| r.map(|r| (r.name.as_bstr().to_owned(), r.target)))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    assert_eq!(
        ref_names,
        vec![("refs/d1".into(), Object(c1))],
        "Should not match `refs/heads/d1`"
    );
    Ok(())
}

#[test]
fn overlay_partial_prefix_iter_when_prefix_is_dir() -> gix_testtools::TestResult {
    // Test 'refs/prefix/' with and without trailing slash.
    use gix_ref::Target::*;

    let store = store_at("make_packed_ref_repository_for_overlay.sh")?;
    assert_eq!(store.is_pristine("refs/heads/main".try_into()?), Some(false));
    let c1 = hex_to_id("134385f6d781b7e97062102c6a483440bfda2a03");

    let ref_names = store
        .iter()?
        .prefixed(b"refs/prefix/feature".try_into().unwrap())?
        .map(|r| r.map(|r| (r.name.as_bstr().to_owned(), r.target)))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    assert_eq!(
        ref_names,
        vec![
            ("refs/prefix/feature-suffix".into(), Object(c1)),
            ("refs/prefix/feature/sub/dir/algo".into(), Object(c1)),
        ]
    );

    let ref_names = store
        .iter()?
        .prefixed(b"refs/prefix/feature/".try_into().unwrap())?
        .map(|r| r.map(|r| (r.name.as_bstr().to_owned(), r.target)))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    assert_eq!(
        ref_names,
        vec![("refs/prefix/feature/sub/dir/algo".into(), Object(c1)),]
    );

    Ok(())
}
