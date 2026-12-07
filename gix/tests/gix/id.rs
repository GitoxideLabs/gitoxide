use gix_testtools::TestResult;
use std::cmp::Ordering;

use crate::util::hex_to_id;
use gix::{
    config::tree::{Core, Key},
    prelude::ObjectIdExt,
};
use gix_object::bstr::BString;

#[test]
fn prefix() -> TestResult {
    let repo = crate::repo("make_repo_with_fork_and_dates.sh")?.to_thread_local();
    let work_dir = repo.workdir().expect("non-bare");
    let id = hex_to_id("288e509293165cb5630d08f4185bdf2445bf6170").attach(&repo);
    let prefix = id.shorten()?;
    assert_eq!(prefix.cmp_oid(&id), Ordering::Equal);
    assert_eq!(prefix.hex_len(), 7, "preconfigured via core.abbrev default value");

    let repo = gix::open_opts(
        work_dir,
        gix::open::Options::isolated().config_overrides(Core::ABBREV.validated_assignment("5".into())),
    )
    .unwrap();
    let id = id.detach().attach(&repo);
    let prefix = id.shorten()?;
    assert_eq!(prefix.cmp_oid(&id), Ordering::Equal);
    assert_eq!(prefix.hex_len(), 5, "preconfigured via core.abbrev");

    assert!(
        gix::open_opts(
            work_dir,
            gix::open::Options::isolated().config_overrides(Some(BString::from("core.abbrev=invalid")))
        )
        .is_ok(),
        "By default gitoxide acts like `libgit2` here and we prefer to be lenient when possible"
    );

    let no_abbreviation = gix::open_opts(
        work_dir,
        gix::open::Options::isolated()
            .strict_config(true)
            .config_overrides(["core.abbrev="]),
    )?;
    assert_eq!(
        id.detach().attach(&no_abbreviation).shorten()?.hex_len(),
        no_abbreviation.object_hash().len_in_hex(),
        "an explicitly empty core.abbrev disables abbreviation"
    );

    let err = gix::open_opts(
        work_dir,
        gix::open::Options::isolated()
            .strict_config(true)
            .config_overrides(Some(BString::from("core.abbrev=invalid"))),
    )
    .expect_err("invalid core.abbrev must fail");
    assert!(
        err.is_validation(),
        "an invalid core.abbrev fails the open operation in strict config mode, emulating Git behavior"
    );
    let diagnostic = err
        .classify()
        .filter(|classification| classification.class() == gix_error::Class::Validation)
        .find_map(|classification| classification.error().downcast_ref::<gix_error::Message>())
        .expect("invalid abbreviations retain their validation diagnostic");
    if repo.object_hash() == gix_hash::Kind::Sha1 {
        insta::assert_debug_snapshot!(diagnostic, "invalid abbreviation lengths retain the configuration validation diagnostic", @r#"
        Message {
            message: "Invalid value for 'core.abbrev' = 'invalid'. It must be between 4 and 40",
            class: Validation,
        }
        "#);
    } else {
        insta::assert_debug_snapshot!(diagnostic, "invalid abbreviation lengths retain the configuration validation diagnostic", @r#"
        Message {
            message: "Invalid value for 'core.abbrev' = 'invalid'. It must be between 4 and 64",
            class: Validation,
        }
        "#);
    }
    Ok(())
}

#[test]
fn shortening_missing_object_is_not_found() -> TestResult {
    let directory = gix_testtools::tempfile::TempDir::new()?;
    let repo = crate::init_repo_isolated(directory.path(), gix::create::Kind::Bare)?.to_thread_local();
    let missing_blob_id = gix_hash::ObjectId::null(repo.object_hash()).attach(&repo);
    let err = missing_blob_id
        .shorten()
        .expect_err("the object is absent from this disposable repository");
    assert!(
        err.is_not_found(),
        "shortening a missing object requires obtaining that object"
    );
    Ok(())
}

#[test]
fn display_and_debug() -> TestResult {
    let expected = match gix_testtools::object_hash() {
        gix_hash::Kind::Sha1 => {
            "3189cd3cb0af8586c39a838aa3e54fd72a872a41 Sha1(3189cd3cb0af8586c39a838aa3e54fd72a872a41)"
        }
        gix_hash::Kind::Sha256 => {
            "735ec3eb1e74b0815da6d8aeca80ffbffdca25a2b624cc54d5d34caca9bc4dec Sha256(735ec3eb1e74b0815da6d8aeca80ffbffdca25a2b624cc54d5d34caca9bc4dec)"
        }
        _ => unimplemented!(),
    };

    let repo = crate::basic_repo()?;
    let id = repo.head_id()?;
    assert_eq!(format!("{id} {id:?}"), expected);
    Ok(())
}

#[test]
fn compares_with_text() -> TestResult {
    let repo = crate::basic_repo()?;
    let id = repo.head_id()?;
    let text = id.to_string();

    assert_eq!(id, text.as_str(), "an attached ID matches str");
    assert_eq!(text.as_str(), id, "str comparison is symmetric");
    assert_eq!(id, text, "an attached ID matches String");
    assert_eq!(text, id, "String comparison is symmetric");
    assert_ne!(id, "not an object ID", "invalid text does not match an attached ID");
    assert_ne!("not an object ID", id, "invalid-text comparison is symmetric");
    Ok(())
}

mod ancestors {
    use crate::util::hex_to_id;
    use gix::traverse::commit::Info;
    use gix_testtools::TestResult;

    #[test]
    fn all() -> TestResult {
        let repo = crate::repo("make_repo_with_fork_and_dates.sh")?.to_thread_local();
        let has_commit_graph = repo.commit_graph_if_enabled()?.is_some();
        for use_commit_graph in [false, true] {
            let head = repo.head()?.into_peeled_id()?;
            let commits_graph_order = head
                .ancestors()
                .use_commit_graph(use_commit_graph)
                .all()?
                .map(|c| c.map(gix::revision::walk::Info::detach))
                .collect::<std::result::Result<Vec<_>, _>>()?;
            assert_eq!(commits_graph_order.len(), 4, "need a specific amount of commits");
            if use_commit_graph && has_commit_graph {
                assert!(
                    commits_graph_order.iter().any(Info::is_commit_graph_backed),
                    "the walk reads some commits from the commit-graph"
                );
            } else {
                assert!(
                    commits_graph_order
                        .iter()
                        .all(|commit| !commit.is_commit_graph_backed()),
                    "the walk reads only from the object database"
                );
            }

            let commits_by_commit_date = head
                .ancestors()
                .use_commit_graph(!use_commit_graph)
                .sorting(gix::revision::walk::Sorting::ByCommitTime(Default::default()))
                .all()?
                .map(|c| c.map(gix::revision::walk::Info::detach))
                .collect::<std::result::Result<Vec<_>, _>>()?;
            assert_eq!(
                commits_by_commit_date.len(),
                4,
                "need a specific amount of commits, ordering doesn't affect that"
            );
            if !use_commit_graph && has_commit_graph {
                assert!(
                    commits_by_commit_date.iter().any(Info::is_commit_graph_backed),
                    "date sorting also reads some commits from the commit-graph"
                );
            } else {
                assert!(
                    commits_by_commit_date
                        .iter()
                        .all(|commit| !commit.is_commit_graph_backed()),
                    "date sorting also reads only from the object database when the graph is off or unavailable"
                );
            }
            assert_ne!(
                commits_by_commit_date, commits_graph_order,
                "these are ordered differently"
            );

            assert_eq!(
                head.ancestors()
                    .first_parent_only()
                    .use_commit_graph(use_commit_graph)
                    .all()?
                    .count(),
                3,
                "It skips merges this way."
            );
        }
        Ok(())
    }

    #[test]
    fn pre_epoch() -> TestResult {
        let repo = crate::repo("make_pre_epoch_repo.sh")?.to_thread_local();
        for use_commit_graph in [false, true] {
            let head = repo.head()?.into_peeled_id()?;
            let commits = head
                .ancestors()
                .sorting(gix::revision::walk::Sorting::ByCommitTime(Default::default())) // assure we have time set
                .use_commit_graph(use_commit_graph)
                .all()?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            assert_eq!(commits.len(), 1, "only one commit");

            let commit = &commits[0];
            assert_eq!(commit.id, hex_to_id("cfa5e6f7872c2f4fed7bd8c3f2732a37536d6912"));
            assert_eq!(commit.commit_time(), -5263747740);
        }
        Ok(())
    }

    #[test]
    fn prune_with_auto_cutoff() -> TestResult {
        let repo = crate::repo("make_repo_with_fork_and_dates.sh")?.to_thread_local();
        let head = repo.head()?.into_peeled_id()?;

        for use_commit_graph in [false, true] {
            let commits_graph_order = head
                .ancestors()
                .with_boundary(Some(hex_to_id("bcb05040a6925f2ff5e10d3ae1f9264f2e8c43ac")))
                .use_commit_graph(use_commit_graph)
                .all()?
                .map(|c| c.map(|c| c.id))
                .collect::<std::result::Result<Vec<_>, _>>()?;
            assert_eq!(
                commits_graph_order,
                &[hex_to_id("288e509293165cb5630d08f4185bdf2445bf6170")],
                "we ignore all but the first, and the cutoff takes care of that"
            );
        }
        Ok(())
    }

    #[test]
    fn filtered() -> TestResult {
        let repo = crate::repo("make_repo_with_fork_and_dates.sh")?.to_thread_local();
        let head = repo.head()?.into_peeled_id()?;

        for use_commit_graph in [false, true] {
            for sorting in [
                gix::revision::walk::Sorting::BreadthFirst,
                gix::revision::walk::Sorting::ByCommitTime(Default::default()),
                gix::revision::walk::Sorting::ByCommitTimeCutoff {
                    order: Default::default(),
                    seconds: 0,
                },
            ] {
                let commits_graph_order = head
                    .ancestors()
                    .sorting(sorting)
                    .use_commit_graph(use_commit_graph)
                    .selected(|id| {
                        let _assert_lifetime_works = &repo; // assure we can use repo here.
                        id != hex_to_id("9902e3c3e8f0c569b4ab295ddf473e6de763e1e7")
                            && id != hex_to_id("bcb05040a6925f2ff5e10d3ae1f9264f2e8c43ac")
                    })?
                    .map(|c| c.map(|c| c.id))
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                assert_eq!(
                    commits_graph_order,
                    &[hex_to_id("288e509293165cb5630d08f4185bdf2445bf6170")],
                    "we ignore all but the first"
                );
            }
        }
        Ok(())
    }
}
