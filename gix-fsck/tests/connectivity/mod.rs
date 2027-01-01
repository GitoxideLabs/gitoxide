use gix_error::Result;
use gix_fsck::Connectivity;
use gix_hash::ObjectId;
use gix_hashtable::HashMap;
use gix_object::Kind;
use std::sync::LazyLock;

use crate::hex_to_id;

fn check_missing<'a>(repo_name: &str, commits: impl IntoIterator<Item = &'a ObjectId>) -> HashMap<ObjectId, Kind> {
    let db = {
        let fixture_path = gix_testtools::scripted_fixture_read_only("make_test_repos.sh")
            .expect("fixture path")
            .join(repo_name)
            .join(".git")
            .join("objects");
        let mut db = gix_odb::at(fixture_path, gix_testtools::object_hash()).expect("valid odb");
        db.refresh_never();
        db
    };

    let mut missing: HashMap<ObjectId, Kind> = HashMap::default();
    let record_missing_and_assert_no_duplicate = |oid: &ObjectId, kind: Kind| {
        missing.try_insert(*oid, kind).expect("no duplicate oid");
    };

    let mut check = Connectivity::new(db, record_missing_and_assert_no_duplicate);
    for commit in commits.into_iter() {
        check.check_commit(commit).expect("commit is present");
    }
    missing
}

fn hex_to_ids<'a>(hex_ids: impl IntoIterator<Item = &'a str>) -> Vec<ObjectId> {
    hex_ids.into_iter().map(hex_to_id).collect()
}

fn hex_to_objects<'a>(hex_ids: impl IntoIterator<Item = &'a str>, kind: Kind) -> HashMap<ObjectId, Kind> {
    hex_to_ids(hex_ids).into_iter().map(|id| (id, kind)).collect()
}

// Get a `&Vec<ObjectID` for each commit in the test fixture repository
fn all_commits() -> &'static [ObjectId] {
    static ALL_COMMITS: LazyLock<Vec<ObjectId>> = LazyLock::new(|| {
        hex_to_ids([
            "ebed23648b19484cb1f340c4ee04dda08479188a",
            "8ff6d0f8891c3cb22827be142cc64606121d47b3",
            "734c926856a328d1168ffd7088532e0d1ad19bbe",
        ])
    });
    &ALL_COMMITS
}

#[test]
fn no_missing() {
    // The "base" repo is the original, and has every object present
    assert_eq!(check_missing("base", all_commits()), HashMap::default());
}

#[test]
fn blob_existence_errors_are_not_missing_objects() -> gix_error::TestResult {
    struct CorruptExistence(gix_odb::Handle);

    impl gix_object::Find for CorruptExistence {
        fn try_find<'a>(&self, id: &gix_hash::oid, buffer: &'a mut Vec<u8>) -> Result<Option<gix_object::Data<'a>>> {
            gix_object::Find::try_find(&self.0, id, buffer)
        }
    }

    impl gix_object::Exists for CorruptExistence {
        fn exists(&self, _id: &gix_hash::oid) -> Result<bool> {
            Err(gix_error::message("index could not be loaded").corrupted_error())
        }
    }

    let objects = gix_testtools::scripted_fixture_read_only("make_test_repos.sh")?.join("base/.git/objects");
    let db = CorruptExistence(gix_odb::at(objects, gix_testtools::object_hash())?);
    let mut check = Connectivity::new(db, |_, _| panic!("lookup failures must not report missing objects"));
    for _ in 0..2 {
        let err = check
            .check_commit(&all_commits()[0])
            .expect_err("failed blob existence checks must stop checking, including on retry");
        assert!(
            err.is_corrupted(),
            "the original lookup error classification is preserved"
        );
        assert_eq!(
            err.to_string(),
            "index could not be loaded",
            "the lookup diagnostic is preserved"
        );
    }
    Ok(())
}

#[test]
fn failed_existence_retries_keep_completed_results() -> gix_error::TestResult {
    use std::cell::{Cell, RefCell};

    struct FailOnce {
        db: gix_odb::Handle,
        missing_seen: std::rc::Rc<Cell<bool>>,
        failed: Cell<bool>,
    }

    impl gix_object::Find for FailOnce {
        fn try_find<'a>(&self, id: &gix_hash::oid, buffer: &'a mut Vec<u8>) -> Result<Option<gix_object::Data<'a>>> {
            gix_object::Find::try_find(&self.db, id, buffer)
        }
    }

    impl gix_object::Exists for FailOnce {
        fn exists(&self, id: &gix_hash::oid) -> Result<bool> {
            if self.missing_seen.get() && !self.failed.replace(true) {
                Err(gix_error::message("index could not be loaded").corrupted_error())
            } else {
                gix_object::Exists::exists(&self.db, id)
            }
        }
    }

    let objects = gix_testtools::scripted_fixture_read_only("make_test_repos.sh")?.join("blobless/.git/objects");
    let mut db = gix_odb::at(objects, gix_testtools::object_hash())?;
    db.refresh_never();
    let missing_seen = std::rc::Rc::new(Cell::new(false));
    let db = FailOnce {
        db,
        missing_seen: missing_seen.clone(),
        failed: Cell::new(false),
    };
    let missing = RefCell::new(HashMap::default());
    let mut check = Connectivity::new(&db, |oid: &ObjectId, kind: Kind| {
        missing_seen.set(true);
        missing
            .borrow_mut()
            .try_insert(*oid, kind)
            .expect("no duplicate missing-object callback");
    });
    let err = all_commits()
        .iter()
        .find_map(|commit| check.check_commit(commit).err())
        .expect("the selected blob fails its first existence check");
    assert!(err.is_corrupted(), "the injected lookup failure is preserved");
    assert!(
        !missing.borrow().is_empty(),
        "the fixture reports a completed missing object before the injected error"
    );
    for commit in all_commits() {
        check.check_commit(commit)?;
    }
    drop(check);
    assert_eq!(
        missing.into_inner(),
        hex_to_objects(
            [
                "4cdeaab5b01f9a9fbbb2fb6c08404cf12b7bdab1",
                "c18147dc648481eeb65dc5e66628429a64843327",
            ],
            Kind::Blob,
        ),
        "the retry retains completed results and reports each missing object once"
    );
    Ok(())
}

#[test]
fn missing_trees_are_not_reported_again_during_retries() -> gix_error::TestResult {
    use std::cell::{Cell, RefCell};

    struct FailOnceAfterMissing {
        db: gix_odb::memory::Proxy<gix_object::find::Never>,
        missing_seen: std::rc::Rc<Cell<bool>>,
        sibling_tree_id: ObjectId,
        failed_tree: Cell<bool>,
        failed: Cell<bool>,
    }

    impl gix_object::Find for FailOnceAfterMissing {
        fn try_find<'a>(&self, id: &gix_hash::oid, buffer: &'a mut Vec<u8>) -> Result<Option<gix_object::Data<'a>>> {
            if id == self.sibling_tree_id && !self.failed_tree.replace(true) {
                Err(gix_error::message("tree data could not be read").corrupted_error())
            } else {
                gix_object::Find::try_find(&self.db, id, buffer)
            }
        }
    }

    impl gix_object::Exists for FailOnceAfterMissing {
        fn exists(&self, id: &gix_hash::oid) -> Result<bool> {
            if self.missing_seen.get() && !self.failed.replace(true) {
                Err(gix_error::message("index could not be loaded").corrupted_error())
            } else {
                gix_object::Exists::exists(&self.db, id)
            }
        }
    }

    use gix_object::Write as _;

    let db = gix_odb::memory::Proxy::new(gix_object::find::Never, gix_testtools::object_hash());
    let blob_id = db.write_buf(Kind::Blob, b"blob\n")?;
    let mut sibling_tree = b"100644 blob\0".to_vec();
    sibling_tree.extend_from_slice(blob_id.as_bytes());
    let sibling_tree_id = db.write_buf(Kind::Tree, &sibling_tree)?;
    let missing_tree_id = gix_object::compute_hash(gix_testtools::object_hash(), Kind::Tree, b"missing\n")?;
    let mut root_tree = b"40000 a-missing\0".to_vec();
    root_tree.extend_from_slice(missing_tree_id.as_bytes());
    root_tree.extend_from_slice(b"40000 z-sibling\0");
    root_tree.extend_from_slice(sibling_tree_id.as_bytes());
    let root_tree_id = db.write_buf(Kind::Tree, &root_tree)?;
    let commit = format!(
        "tree {root_tree_id}
author A <a@example.com> 0 +0000
committer A <a@example.com> 0 +0000

commit
"
    );
    let commit_id = db.write_buf(Kind::Commit, commit.as_bytes())?;

    let missing_seen = std::rc::Rc::new(Cell::new(false));
    let db = FailOnceAfterMissing {
        db,
        missing_seen: missing_seen.clone(),
        sibling_tree_id,
        failed_tree: Cell::new(false),
        failed: Cell::new(false),
    };
    let missing = RefCell::new(HashMap::default());
    let mut check = Connectivity::new(&db, |oid: &ObjectId, kind: Kind| {
        missing_seen.set(true);
        missing
            .borrow_mut()
            .try_insert(*oid, kind)
            .expect("no duplicate missing-object callback");
    });
    let err = check
        .check_commit(&commit_id)
        .expect_err("the sibling tree read fails after reporting the missing tree");
    assert!(err.is_corrupted(), "the tree lookup error is preserved");
    let err = check
        .check_commit(&commit_id)
        .expect_err("the blob check in the sibling subtree fails after reporting the missing tree");
    assert!(err.is_corrupted(), "the injected lookup failure is preserved");
    assert_eq!(
        missing.borrow().get(&missing_tree_id),
        Some(&Kind::Tree),
        "the missing-tree callback ran before the injected failure"
    );

    check.check_commit(&commit_id)?;
    drop(check);
    assert_eq!(
        missing.into_inner(),
        HashMap::from_iter([(missing_tree_id, Kind::Tree)]),
        "the retry checks the incomplete sibling without reporting the missing tree again"
    );
    Ok(())
}

#[test]
fn missing_blobs() {
    // The "blobless" repo is cloned with `--filter=blob:none`, and is missing one blob
    let expected = hex_to_objects(
        [
            "4cdeaab5b01f9a9fbbb2fb6c08404cf12b7bdab1",
            "c18147dc648481eeb65dc5e66628429a64843327",
        ],
        Kind::Blob,
    );
    assert_eq!(check_missing("blobless", all_commits()), expected);
}

#[test]
fn missing_trees() {
    // The "treeless" repo is cloned with `--filter=tree:0`, and is missing two trees
    // NOTE: This repo is also missing a blob, but we have no way of knowing that, as the tree referencing it is missing
    let expected = hex_to_objects(
        [
            "20317ffa7614f49b2702a057bf2833918ea9fd24",
            "fc264b3b6875a46e9031483aeb9994a1b897ffd3",
        ],
        Kind::Tree,
    );
    assert_eq!(check_missing("treeless", all_commits()), expected);
}

#[test]
fn transfer_checks_all_roots_and_only_skips_trusted_entries() -> gix_error::TestResult {
    use gix_object::FindExt;
    let fixture = gix_testtools::scripted_fixture_read_only("make_test_repos.sh")?;
    let open = |name: &str| gix_odb::at(fixture.join(name).join(".git/objects"), gix_testtools::object_hash());
    let db = open("base")?;
    let mut trees = Vec::new();
    for id in all_commits() {
        trees.push(db.find_commit(id, &mut Vec::new())?.tree());
    }
    for workers in [1, 4] {
        let pool = gix_parallel::ThreadPool::new(workers, None)?;
        for incremental in [false, true] {
            let tasks = trees
                .iter()
                .enumerate()
                .map(|(i, &id)| (id, trees.get(i + 1).copied().filter(|_| incremental)))
                .collect::<Vec<_>>();
            gix_fsck::check_trees(db.clone(), vec![], tasks.clone(), &pool, &|| false)?;
            for name in ["blobless", "treeless"] {
                let err = gix_fsck::check_trees(open(name)?, vec![], tasks.clone(), &pool, &|| false)
                    .expect_err("an incomplete ancestor invalidates the whole batch");
                assert!(err.is_not_found(), "{err:?}");
            }
            assert!(gix_fsck::check_trees(db.clone(), vec![], tasks, &pool, &|| true).is_err());
        }
        let tree_id = trees[1];
        let partial = open("blobless")?;
        gix_fsck::check_trees(partial.clone(), vec![tree_id], vec![(tree_id, None)], &pool, &|| false)?;
        gix_fsck::check_trees(partial, vec![], vec![(tree_id, Some(tree_id))], &pool, &|| false)?;
    }
    Ok(())
}
