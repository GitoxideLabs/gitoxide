use crate::Result;
use gix_hash::ObjectId;
use gix_object::{Exists, Find, FindExt, Write};
use gix_odb::{Header, store, store::iter::Ordering};
use gix_testtools::fixture_path;

use crate::{db, hex_to_id, hex_to_id_for_hash, odb_at, odb_fixture::write_with_mtime};

/// A syntactically valid object id matching the handle's own hash length, all bytes `0xaa`.
fn missing_id(handle: &gix_odb::Handle) -> ObjectId {
    ObjectId::from_hex("a".repeat(handle.store_ref().object_hash().len_in_hex()).as_bytes())
        .expect("valid hex of the store's hash length")
}

#[test]
fn decode_limits_are_configurable_and_default_to_none() -> Result {
    use gix_error::{Class, ResourceExhaustionKind};
    use gix_pack::data::DecodeLimits;

    let path = fixture_path("objects");
    let default_store = gix_odb::at(&path, gix_hash::Kind::Sha1)?;
    assert_eq!(
        default_store.store_ref().decode_limits(),
        DecodeLimits::default(),
        "plumbing stores default to no explicit limits"
    );

    let limits = DecodeLimits {
        max_entry_bytes: Some(1024),
        max_decode_workspace_bytes: Some(4),
    };
    let limited = gix_odb::at_opts(
        &path,
        gix_hash::Kind::Sha1,
        None,
        store::init::Options {
            decode_limits: limits,
            ..Default::default()
        },
    )?;
    assert_eq!(
        limited.store_ref().decode_limits(),
        limits,
        "both limits are configurable"
    );
    let reopened = gix_odb::Store::try_from(limited.store_ref())?;
    assert_eq!(reopened.decode_limits(), limits, "store conversion retains both limits");
    for id in [
        "37d4e6c5c48ba0d245164c4e10d5f41140cab980",
        "501b297447a8255d3533c6858bb692575cdefaa0",
    ] {
        let id = hex_to_id(id);
        let err = gix_object::Find::try_find(&limited, &id, &mut Vec::new())
            .expect_err("the shared decode workspace limit applies to packed and loose lookups");
        assert_eq!(
            err.dominant_class(),
            Some(Class::ResourceExhaustion(ResourceExhaustionKind::AllocationLimit)),
            "lookup propagates the decode workspace limit for {id}"
        );
    }
    Ok(())
}

fn all_orderings() -> [Ordering; 2] {
    [
        Ordering::PackLexicographicalThenLooseLexicographical,
        Ordering::PackAscendingOffsetThenLooseLexicographical,
    ]
}

#[test]
fn unallocatable_initial_slot_count_is_an_error() -> gix_error::TestResult {
    let result = gix_odb::Store::at_opts(
        fixture_path("objects"),
        gix_hash::Kind::Sha1,
        &mut std::iter::empty(),
        store::init::Options {
            slots: store::init::Slots::AsNeededByDiskState {
                multiplier: 1.0,
                minimum: usize::MAX,
            },
            ..Default::default()
        },
    );
    assert!(result.is_err(), "an impossible slot allocation returns an I/O error");
    Ok(())
}

#[derive(Debug, Copy, Clone)]
struct PackMetrics {
    objects: usize,
    packs: usize,
}

fn expected_pack_metrics(repo_dir: &std::path::Path) -> Result<PackMetrics> {
    let expected = std::fs::read_to_string(repo_dir.join("expected-count-objects"))?;
    let mut loose = None;
    let mut in_pack = None;
    let mut packs = None;

    for line in expected.lines() {
        if let Some(value) = line.strip_prefix("count: ") {
            loose = Some(value.parse::<usize>()?);
        } else if let Some(value) = line.strip_prefix("in-pack: ") {
            in_pack = Some(value.parse::<usize>()?);
        } else if let Some(value) = line.strip_prefix("packs: ") {
            packs = Some(value.parse::<usize>()?);
        }
    }

    Ok(PackMetrics {
        objects: loose.expect("count field") + in_pack.expect("in-pack field"),
        packs: packs.expect("packs field"),
    })
}

/// indices, multi-pack-index, loose odb
fn db_with_all_object_sources() -> Result<(gix_odb::Handle, gix_testtools::tempfile::TempDir)> {
    let objects_dir = gix_testtools::tempfile::tempdir()?;
    gix_testtools::copy_recursively_into_existing_dir(fixture_path("objects"), &objects_dir)?;

    let mut multi_pack_index = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(objects_dir.path().join("pack/multi-pack-index"))?;
    gix_odb::pack::multi_index::write_from_index_paths(
        vec![
            fixture_path("objects/pack/pack-a2bf8e71d8c18879e499335762dd95119d93d9f1.idx"),
            fixture_path("objects/pack/pack-c0438c19fb16422b6bbcce24387b3264416d485b.idx"),
        ],
        &mut multi_pack_index,
        &mut gix_utils::progress::Discard,
        &|| false,
        gix_odb::pack::multi_index::write::Options {
            object_hash: gix_hash::Kind::Sha1,
        },
    )?;
    Ok((gix_odb::at(objects_dir.path(), gix_hash::Kind::Sha1)?, objects_dir))
}

#[test]
fn stable_locations_distinguish_packs_with_colliding_path_crcs() -> gix_error::TestResult {
    use gix_pack::Find;

    let fixture = crate::scripted_fixture_read_only("make_pack_id_collision.sh")?;
    let objects_dir = fixture.join("objects");
    let mut handle = crate::odb_at(&objects_dir)?;
    handle.prevent_pack_unload();
    let object_hash = handle.store_ref().object_hash();
    let packs = [
        gix_pack::data::File::at(objects_dir.join("pack/pack-446fae5b7acbf932.pack"), object_hash)?,
        gix_pack::data::File::at(objects_dir.join("pack/pack-da48020c4b9ad19b.pack"), object_hash)?,
    ];
    assert_eq!(packs[0].id, packs[1].id, "the fixture reproduces a path-CRC collision");

    let mut locations = Vec::new();
    for pack in &packs {
        let index = gix_pack::index::File::at(pack.path().with_extension("idx"), object_hash)?;
        assert_eq!(index.num_objects(), 1, "each fixture pack has its own single blob");
        let object_id = index.oid_at_index(0).to_owned();
        let location = handle
            .location_by_oid(&object_id, &mut Vec::new())?
            .expect("the packed fixture object is present");
        locations.push((location, object_id));
    }
    assert_ne!(
        locations[0].0.pack_id, locations[1].0.pack_id,
        "locations identify distinct packs despite their colliding path CRCs"
    );
    for (pack, (location, object_id)) in packs.iter().zip(locations) {
        assert_eq!(
            handle.entry_by_location(&location).expect("the pack is retained").data,
            pack.entry_slice(location.entry_range(location.pack_offset))
                .expect("the location names a complete entry"),
            "a retained location returns bytes from its own pack"
        );
        assert_eq!(
            handle
                .pack_offsets_and_oid(location.pack_id)?
                .expect("the index is retained"),
            vec![(location.pack_offset, object_id)],
            "the retained index maps the location to the correct object"
        );
    }
    Ok(())
}

#[test]
fn explicit_invalidation_retries_repairs_with_unchanged_metadata() -> gix_testtools::TestResult {
    for (extension, use_multi_pack_index) in [("idx", false), ("pack", false), ("pack", true)] {
        let fixture = crate::scripted_fixture_writable("make_repo_multi_index.sh")?;
        gix_testtools::git(fixture.path(), "prune-packed")?;
        let objects_dir = fixture.path().join(".git/objects");
        let pack_dir = objects_dir.join("pack");
        let object_hash = gix_testtools::object_hash();
        let index_path = {
            let multi_index = gix_pack::multi_index::File::at(pack_dir.join("multi-pack-index"))?;
            pack_dir.join(
                multi_index
                    .index_names()
                    .first()
                    .expect("the fixture has packed objects"),
            )
        };
        let object_id = {
            let index = gix_pack::index::File::at(&index_path, object_hash)?;
            index.oid_at_index(0).to_owned()
        };
        let path = index_path.with_extension(extension);
        let original = std::fs::read(&path)?;
        let mtime = std::fs::metadata(&path)?.modified()?;
        let mut malformed = original.clone();
        // Both formats store their version at bytes 4..8; an unknown version fails before retaining a mapping.
        malformed[4..8].copy_from_slice(&u32::MAX.to_be_bytes());
        let mut permissions = std::fs::metadata(&path)?.permissions();
        #[expect(clippy::permissions_set_readonly_false, reason = "disposable fixture copy")]
        permissions.set_readonly(false);
        std::fs::set_permissions(&path, permissions)?;
        write_with_mtime(&path, &malformed, mtime)?;
        let failed_metadata = std::fs::metadata(&path)?;
        let mut handle = gix_odb::at_opts(
            objects_dir,
            object_hash,
            Vec::new(),
            store::init::Options {
                use_multi_pack_index,
                ..Default::default()
            },
        )?;
        handle.refresh = store::RefreshMode::AfterDuration(std::time::Duration::from_secs(60));
        let mut buffer = Vec::new();
        handle
            .find(&object_id, &mut buffer)
            .expect_err("the malformed file cannot load");

        write_with_mtime(&path, &original, mtime)?;
        let repaired_metadata = std::fs::metadata(&path)?;
        assert_eq!(
            repaired_metadata.len(),
            failed_metadata.len(),
            "repair preserves the file length"
        );
        assert_eq!(
            repaired_metadata.modified()?,
            failed_metadata.modified()?,
            "repair preserves the modification time"
        );
        let verified = gix_testtools::git_command(fixture.path())
            .arg("verify-pack")
            .arg(&index_path)
            .output()?;
        assert!(
            verified.status.success(),
            "Git verifies the repaired pack and index: {}",
            String::from_utf8_lossy(&verified.stderr)
        );
        handle
            .find(&object_id, &mut buffer)
            .expect_err("unchanged metadata retains the previous load error");
        let metrics = handle.store_ref().metrics();
        handle.store_ref().mark_disk_state_stale();
        assert_eq!(
            handle.store_ref().metrics(),
            metrics,
            "invalidation does not eagerly load files, scan the disk, or discard existing mappings"
        );
        let object = handle.find(&object_id, &mut buffer)?;
        assert_eq!(
            gix_object::compute_hash(object_hash, object.kind, object.data)?,
            object_id,
            "explicit invalidation makes the repaired object readable"
        );
        let loaded = handle.store_ref().metrics();
        handle.store_ref().mark_disk_state_stale();
        assert_eq!(
            handle.store_ref().metrics(),
            loaded,
            "loaded packs and indices remain mapped"
        );
    }
    Ok(())
}

#[test]
fn explicit_invalidation_recovers_a_failed_pack_in_a_retired_multi_index() -> gix_testtools::TestResult {
    use std::time::Duration;

    use gix_object::Find as _;

    let fixture = crate::scripted_fixture_writable("make_repo_multi_index.sh")?;
    let objects_dir = fixture.path().join(".git/objects");
    let pack_dir = objects_dir.join("pack");
    let multi_index_path = pack_dir.join("multi-pack-index");
    let object_hash = gix_testtools::object_hash();
    let index_path = {
        let multi_index = gix_pack::multi_index::File::at(&multi_index_path)?;
        pack_dir.join(
            multi_index
                .index_names()
                .first()
                .expect("the fixture has packed objects"),
        )
    };
    let object_id = {
        let index = gix_pack::index::File::at(&index_path, object_hash)?;
        index.oid_at_index(0).to_owned()
    };
    let pack_path = index_path.with_extension("pack");
    let original = std::fs::read(&pack_path)?;
    let mtime = std::fs::metadata(&pack_path)?.modified()?;
    let mut malformed = original.clone();
    malformed[4..8].copy_from_slice(&u32::MAX.to_be_bytes());
    let mut permissions = std::fs::metadata(&pack_path)?.permissions();
    #[expect(clippy::permissions_set_readonly_false, reason = "disposable fixture copy")]
    permissions.set_readonly(false);
    std::fs::set_permissions(&pack_path, permissions)?;
    write_with_mtime(&pack_path, &malformed, mtime)?;
    let handle = crate::odb_at(objects_dir)?;
    let mut buffer = Vec::new();
    handle
        .find(&object_id, &mut buffer)
        .expect_err("the old MIDX records the failed pack load");
    let mut current = handle.clone();
    current.refresh = store::RefreshMode::AfterAllIndicesLoaded;

    write_with_mtime(&pack_path, &original, mtime)?;
    handle
        .find(&object_id, &mut buffer)
        .expect_err("same-metadata repair keeps the old error cached");
    // A changed MIDX timestamp replaces its resource node even when its contents stay the same.
    let changed = std::fs::metadata(&multi_index_path)?.modified()? + Duration::from_secs(1);
    std::fs::File::options()
        .write(true)
        .open(&multi_index_path)?
        .set_modified(changed)?;
    let refreshes = handle.store_ref().metrics().num_refreshes;
    assert!(
        current.try_find(&missing_id(&current), &mut buffer)?.is_none(),
        "another handle refreshes the MIDX while looking for a missing object"
    );
    assert!(
        handle.store_ref().metrics().num_refreshes > refreshes,
        "the store replaced the MIDX resource after observing its changed timestamp"
    );

    handle.store_ref().mark_disk_state_stale();
    let object = handle.find(&object_id, &mut buffer)?;
    assert_eq!(
        gix_object::compute_hash(object_hash, object.kind, object.data)?,
        object_id,
        "the old handle leaves its retired MIDX node and reads the repaired pack"
    );
    Ok(())
}

#[test]
fn multi_index_access() -> gix_testtools::TestResult {
    let dir = crate::scripted_fixture_writable("make_repo_multi_index.sh")?;
    let expected = expected_pack_metrics(dir.path())?;
    let handle = crate::odb_at(dir.path().join(".git/objects"))?;

    assert_eq!(
        handle.store_ref().metrics(),
        gix_odb::store::Metrics {
            num_handles: 1,
            num_refreshes: 0,
            open_reachable_indices: 0,
            known_reachable_indices: 0,
            open_reachable_packs: 0,
            known_packs: 0,
            unused_slots: 32,
            loose_dbs: 0,
            unreachable_indices: 0,
            unreachable_packs: 0
        },
        "it starts out knowing nothing, it's completely lazy"
    );

    for order in all_orderings() {
        let mut count = 0;
        let mut buf = Vec::new();
        for oid in handle.iter()?.with_ordering(order) {
            let oid = oid?;
            assert!(handle.exists(&oid)?);
            let obj = handle.find(&oid, &mut buf)?;
            let hdr = handle.try_header(&oid)?.expect("exists");
            assert_eq!(hdr.kind(), obj.kind);
            assert_eq!(hdr.size(), obj.data.len() as u64);
            count += 1;
        }
        assert_eq!(count, expected.objects);
    }

    assert_eq!(
        handle.store_ref().metrics(),
        gix_odb::store::Metrics {
            num_handles: 1,
            num_refreshes: 1,
            open_reachable_indices: 1,
            known_reachable_indices: 1,
            open_reachable_packs: expected.packs,
            known_packs: expected.packs,
            unused_slots: 31,
            loose_dbs: 1,
            unreachable_indices: 0,
            unreachable_packs: 0
        },
        "it opened only a single multi-index and its pack - hard to see it's actually a multi-index as it's just one index anyway…"
    );

    let non_existing_to_trigger_refresh = missing_id(&handle);
    handle.exists(&non_existing_to_trigger_refresh)?;

    assert_eq!(
        handle.store_ref().metrics(),
        gix_odb::store::Metrics {
            num_handles: 1,
            num_refreshes: 2,
            open_reachable_indices: 1,
            known_reachable_indices: 1,
            open_reachable_packs: expected.packs,
            known_packs: expected.packs,
            unused_slots: 31,
            loose_dbs: 1,
            unreachable_indices: 0,
            unreachable_packs: 0
        },
        "A miss means just another refresh with no other change"
    );

    std::fs::File::options()
        .write(true)
        .open(handle.store_ref().path().join("pack/multi-pack-index"))?
        .set_modified(std::time::SystemTime::now())?;
    handle.exists(&non_existing_to_trigger_refresh)?;

    assert_eq!(
        handle.store_ref().metrics(),
        gix_odb::store::Metrics {
            num_handles: 1,
            num_refreshes: 3,
            open_reachable_indices: 1,
            known_reachable_indices: 1,
            open_reachable_packs: expected.packs,
            known_packs: expected.packs,
            unused_slots: 31,
            loose_dbs: 1,
            unreachable_indices: 0,
            unreachable_packs: 0
        },
        "touching an unchanged multi-pack index retains its slot and packs"
    );

    assert_eq!(handle.store_ref().structure()?.len(), 2);
    assert_eq!(
        handle.store_ref().alternate_db_paths()?.len(),
        0,
        "there are no alternates"
    );
    Ok(())
}

#[test]
fn multi_index_pack_locations_after_lazy_loading() -> gix_testtools::TestResult {
    use gix_odb::HeaderExt as _;
    use gix_pack::Find as _;

    let dir = crate::scripted_fixture_read_only("make_repo_multi_index.sh")?;
    let objects_dir = dir.join(".git/objects");
    let multi_index = gix_pack::multi_index::File::at(objects_dir.join("pack/multi-pack-index"))?;
    let mut object_ids = std::collections::BTreeMap::new();
    for entry in multi_index.iter() {
        let entry = entry?;
        object_ids.entry(entry.pack_index).or_insert(entry.oid);
    }
    for load_method in 0..3 {
        let mut handle = crate::odb_at(&objects_dir)?;
        handle.prevent_pack_unload();
        for (&pack_index, object_id) in &object_ids {
            let mut buf = Vec::new();
            match load_method {
                0 => {
                    handle.find(object_id, &mut buf)?;
                }
                1 => {
                    handle.header(object_id)?;
                }
                _ => {}
            }
            let location = handle
                .location_by_oid(object_id, &mut buf)?
                .expect("the MIDX object is packed");
            let pack_path = objects_dir
                .join("pack")
                .join(&multi_index.index_names()[pack_index as usize])
                .with_extension("pack");
            let pack = gix_pack::data::File::at(pack_path, gix_testtools::object_hash())?;
            assert_eq!(
                handle
                    .clone()
                    .entry_by_location(&location)
                    .expect("the clone retains the loaded pack")
                    .data,
                pack.entry_slice(location.entry_range(location.pack_offset))
                    .expect("the entry is in its component pack"),
                "every loading path preserves direct lookup of each MIDX component"
            );
            assert!(
                handle
                    .pack_offsets_and_oid(location.pack_id)?
                    .expect("the loaded pack has an index")
                    .iter()
                    .any(|(_, id)| id == object_id),
                "the pack ID also selects the correct MIDX entries"
            );
        }
    }
    Ok(())
}

#[test]
fn multi_index_keep_open() -> gix_testtools::TestResult {
    let dir = crate::scripted_fixture_writable("make_repo_multi_index.sh")?;
    let expected = expected_pack_metrics(dir.path())?;
    let (stable_handle, handle) = {
        let mut stable_handle = crate::odb_at(dir.path().join(".git/objects"))?;
        let handle = stable_handle.clone();
        stable_handle.prevent_pack_unload();
        (stable_handle, handle)
    };
    let oid = handle.iter()?.next().expect("first oid")?;

    assert_eq!(
        handle.store_ref().metrics(),
        gix_odb::store::Metrics {
            num_handles: 2,
            num_refreshes: 1,
            open_reachable_indices: 1,
            known_reachable_indices: 1,
            open_reachable_packs: 0,
            known_packs: expected.packs,
            unused_slots: 31,
            loose_dbs: 1,
            unreachable_indices: 0,
            unreachable_packs: 0
        },
        "it opened the multi-pack index for iteration"
    );
    let mut buf = Vec::new();
    use gix_pack::Find;
    let location = stable_handle
        .location_by_oid(&oid, &mut buf)?
        .expect("oid exists and is packed");

    let midx_path = handle.store_ref().path().join("pack/multi-pack-index");
    let modified = midx_path.metadata()?.modified()?;
    gix_testtools::git(dir.path(), "commit --allow-empty -qm new-packed-commit")?;
    let new_oid = gix_testtools::git(dir.path(), "rev-parse HEAD")?;
    let new_oid = ObjectId::from_hex(new_oid.trim().as_bytes())?;
    gix_testtools::git(dir.path(), "repack -d")?;
    gix_testtools::git(dir.path(), "multi-pack-index write")?;
    std::fs::OpenOptions::new()
        .write(true)
        .open(&midx_path)?
        .set_modified(modified)?;

    let non_existing_to_trigger_refresh = missing_id(&handle);
    gix_object::Exists::exists(&handle, &non_existing_to_trigger_refresh)?;

    assert_eq!(
        handle.store_ref().metrics(),
        gix_odb::store::Metrics {
            num_handles: 2,
            num_refreshes: 3,
            open_reachable_indices: 1,
            known_reachable_indices: 1,
            open_reachable_packs: 0, /*no pack is open anymore at least as seen from the index*/
            known_packs: expected.packs + 1,
            unused_slots: 31,
            loose_dbs: 1,
            unreachable_indices: 0,
            unreachable_packs: 0
        },
        "the old catalog resources are retained only by the stable handle"
    );

    assert!(
        gix_odb::pack::Find::entry_by_location(&stable_handle, &location).is_some(),
        "the entry can still be found even though the location is invalid"
    );
    assert!(
        handle.exists(&new_oid)?,
        "a replacement multi-pack index with the same mtime exposes its new pack"
    );
    assert_eq!(handle.store_ref().structure()?.len(), 2);
    Ok(())
}

#[test]
fn a_reader_open_before_fetch_can_resolve_the_updated_remote_ref() -> gix_testtools::TestResult {
    use gix_pack::Find;

    let dir = crate::scripted_fixture_writable("make_remote_pack_update.sh")?;
    let client = dir.path().join("client");
    let mut handle = gix_odb::at_opts(
        client.join(".git/objects"),
        gix_testtools::object_hash(),
        [],
        store::init::Options {
            slots: store::init::Slots::AsNeededByDiskState {
                multiplier: 1.0,
                minimum: 1,
            },
            ..Default::default()
        },
    )?;
    let git = |args| gix_testtools::git(&client, args);
    let old_id = hex_to_id(git("rev-parse refs/remotes/origin/to-delete")?.trim());
    let mut buf = Vec::new();
    handle.prevent_pack_unload();
    let old_location = handle
        .location_by_oid(&old_id, &mut buf)?
        .expect("the first fetch made a pack");

    git("fetch --prune origin")?;
    let new_id = hex_to_id(git("rev-parse refs/remotes/origin/main")?.trim());
    assert_ne!(old_id, new_id, "the fetch advanced the surviving branch");
    assert_eq!(
        git("for-each-ref refs/remotes/origin/to-delete")?,
        "",
        "fetch pruned the branch deleted on the remote"
    );
    let commit = handle.find_commit(&new_id, &mut buf)?;
    assert_eq!(commit.message, "second\n", "the open reader can import the new tip");
    assert!(
        handle.entry_by_location(&old_location).is_some(),
        "adding a pack preserves the location returned before the fetch"
    );
    Ok(())
}

#[test]
fn an_object_in_a_pack_moved_by_an_external_process_can_be_found_from_a_stale_handle() -> gix_testtools::TestResult {
    let tmp = gix_testtools::tempfile::tempdir()?;
    let pack_dir = tmp.path().join("objects/pack");
    std::fs::create_dir_all(&pack_dir)?;
    gix_testtools::copy_recursively_into_existing_dir(fixture_path("objects/pack"), &pack_dir)?;

    // Keep only the biggest pack visible so the first lookup captures exactly the index that will be moved,
    // without opening its pack. Renaming the pair then models an external repack replacing an index in-place.
    for name in [
        "pack-11fdfa9e156ab73caae3b6da867192221f2089c2",
        "pack-a2bf8e71d8c18879e499335762dd95119d93d9f1",
    ] {
        let stem = pack_dir.join(name);
        std::fs::rename(
            stem.with_extension("idx"),
            stem.with_extension("idx.permanently-hidden"),
        )?;
        std::fs::rename(
            stem.with_extension("pack"),
            stem.with_extension("pack.permanently-hidden"),
        )?;
    }

    let stale_handle = gix_odb::at(tmp.path().join("objects"), gix_hash::Kind::Sha1)?;
    let id = hex_to_id("dd25c539efbb0ab018caa4cda2d133285634e9b5");
    assert!(
        stale_handle.exists(&id)?,
        "the soon-to-be-stale handle records the original index without loading its pack"
    );
    assert_eq!(
        stale_handle.store_ref().metrics().open_reachable_packs,
        0,
        "the pack must stay unloaded for load_pack() to exercise the cleared slot"
    );
    let refresh_handle = stale_handle.clone();

    let original = pack_dir.join("pack-c0438c19fb16422b6bbcce24387b3264416d485b");
    let moved = pack_dir.join("pack-moved-by-external-process");
    std::fs::rename(original.with_extension("idx"), moved.with_extension("idx"))?;
    std::fs::rename(original.with_extension("pack"), moved.with_extension("pack"))?;
    assert!(
        !refresh_handle.exists(&missing_id(&refresh_handle))?,
        "a miss refreshes the shared store after the pack pair moved"
    );

    let mut buf = Vec::new();
    assert_eq!(
        stale_handle.find(&id, &mut buf)?.kind,
        gix_object::Kind::Blob,
        "a stale pack id should trigger an index refresh and find the moved pack"
    );
    Ok(())
}

#[test]
fn automatic_index_slots_grow_without_invalidating_stable_handles() -> gix_testtools::TestResult {
    use gix_odb::store::init::{Options, Slots};

    for slots in [
        Slots::AsNeededByDiskState {
            multiplier: 1.0,
            minimum: 1,
        },
        Slots::Limit(1),
    ] {
        let tmp = gix_testtools::tempfile::tempdir()?;
        let pack_dir = tmp.path().join("pack");
        std::fs::create_dir(&pack_dir)?;
        let name = "pack-c0438c19fb16422b6bbcce24387b3264416d485b";
        for ext in ["idx", "pack"] {
            std::fs::copy(
                fixture_path(format!("objects/pack/{name}.{ext}")),
                pack_dir.join(format!("{name}.{ext}")),
            )?;
        }
        let handle = gix_odb::at_opts(
            tmp.path(),
            gix_hash::Kind::Sha1,
            Vec::new(),
            Options {
                slots,
                ..Default::default()
            },
        )?;
        let mut stable = handle.clone();
        stable.prevent_pack_unload();
        let object_id = hex_to_id("dd25c539efbb0ab018caa4cda2d133285634e9b5");
        let mut buf = Vec::new();
        let expected = stable.find(&object_id, &mut buf)?.data.to_owned();
        assert_eq!(handle.store_ref().metrics().known_reachable_indices, 1);

        for name in [
            "pack-11fdfa9e156ab73caae3b6da867192221f2089c2",
            "pack-a2bf8e71d8c18879e499335762dd95119d93d9f1",
        ] {
            for ext in ["idx", "pack"] {
                std::fs::copy(
                    fixture_path(format!("objects/pack/{name}.{ext}")),
                    pack_dir.join(format!("{name}.{ext}")),
                )?;
            }
        }
        let result = handle.try_find(&missing_id(&handle), &mut buf);
        match slots {
            Slots::Limit(_) => assert!(result.is_err(), "explicit capacity remains a hard limit"),
            Slots::Growable { .. } | Slots::AsNeededByDiskState { .. } => {
                assert!(result?.is_none());
                assert_eq!(handle.store_ref().metrics().known_reachable_indices, 3);
                assert_eq!(
                    stable.find(&object_id, &mut buf)?.data,
                    expected,
                    "growing slots preserves existing pack identities"
                );
            }
        }
    }
    Ok(())
}

#[test]
fn write() -> gix_testtools::TestResult {
    let dir = gix_testtools::tempfile::tempdir()?;
    let mut handle = odb_at(dir.path())?;
    // It should refresh once even if the refresh mode is never, just to initialize the index
    handle.refresh_never();

    let written_id = handle.write_buf(gix_object::Kind::Blob, b"hello world")?;
    assert_eq!(
        written_id,
        hex_to_id_for_hash(
            "95d09f2b10159347eece71399a7e2e907ea3df4f",
            "fee53a18d32820613c0527aa79be5cb30173c823a9b448fa4817767cc84c6f03"
        )
    );
    Ok(())
}

#[test]
fn alternate_dbs_query() -> gix_testtools::TestResult {
    let dir = crate::scripted_fixture_read_only("make_alternates_odb.sh")?;
    let handle = crate::odb_at(dir.join(".git/objects"))?;

    let blob_id = ObjectId::from_hex(std::fs::read(dir.join("nested-blob-id"))?.trim_ascii())?;
    assert_eq!(
        handle.find_blob(&blob_id, &mut Vec::new())?.data,
        std::fs::read(dir.join("nested-blob.git"))?,
        "the blob reachable only through the nested alternate matches Git's lookup"
    );
    let unreachable_blob_id = ObjectId::from_hex(std::fs::read(dir.join("unreachable-blob-id"))?.trim_ascii())?;
    let git_accepts_missing_detour = std::fs::read_to_string(dir.join("unreachable-blob.git-status"))?.trim() == "0";
    assert_eq!(
        gix_object::Find::try_find(&handle, &unreachable_blob_id, &mut Vec::new())?.is_some(),
        git_accepts_missing_detour,
        "lookup through the alternate containing a missing detour agrees with Git"
    );
    let mut expected = vec![gix_path::realpath(dir.join("object_source/.git/objects"))?];
    if git_accepts_missing_detour {
        expected.push(gix_path::realpath(
            dir.join("object_source/unreachable_source/objects"),
        )?);
    }
    expected.push(gix_path::realpath(dir.join("object_source/nested_source/objects"))?);
    assert_eq!(
        handle.store_ref().alternate_db_paths()?,
        expected,
        "each relative alternate is resolved from the objects directory that lists it and returned canonicalized"
    );
    Ok(())
}

#[test]
fn conversion_preserves_pack_location_access() -> gix_testtools::TestResult {
    use gix_pack::Find;

    let dir = crate::scripted_fixture_read_only("make_repo_multi_index.sh")?;
    let mut handle = crate::odb_at(dir.join(".git/objects"))?;
    let id = handle.iter()?.next().expect("the fixture contains packed objects")?;
    handle.prevent_pack_unload();
    let converted = handle.into_arc()?;
    let location = converted.location_by_oid(&id, &mut Vec::new())?;
    assert!(
        location.is_some(),
        "the converted handle permits pack location access without reconfiguration"
    );
    Ok(())
}

#[test]
fn object_replacement() -> gix_testtools::TestResult {
    let dir = crate::scripted_fixture_read_only("make_replaced_history.sh")?;
    let handle = crate::odb_at(dir.join(".git/objects"))?;
    let mut buf = Vec::new();
    let short_history_link = hex_to_id_for_hash(
        "434e5a872d6738d1fffd1e11e52a1840b73668c6",
        "c179086705a0bde4427fdb3ba08e69a4adb63ed8a403693d87f38797004861de",
    );
    let third_commit = handle.find_commit(&short_history_link, &mut buf)?;

    let orphan_of_new_history = hex_to_id_for_hash(
        "0703c317e28068f39834ae61e7ab941b7d672322",
        "cef644a397bdab210ac612ec4c37efa4c82b77a2d51e1fbc86327aa987b3eb7a",
    );
    assert_eq!(
        third_commit.parents().collect::<Vec<_>>(),
        vec![orphan_of_new_history],
        "no replacements are known by default, hence this is the replaced commit, not the replacement"
    );
    drop(third_commit);
    let hdr = handle.try_header(&short_history_link)?.expect("present");
    assert_eq!(hdr.kind(), gix_object::Kind::Commit);
    assert_eq!(
        handle.find(&short_history_link, &mut buf)?.data.len() as u64,
        hdr.size()
    );

    let orphan = handle.find_commit(&orphan_of_new_history, &mut buf)?;
    assert_eq!(orphan.parents.len(), 0);
    let hdr = handle.try_header(&orphan_of_new_history)?.expect("present");
    assert_eq!(hdr.kind(), gix_object::Kind::Commit);

    let long_history_tip = hex_to_id_for_hash(
        "71f537d9d78bf6ae89a29a17e54b95a914d3d2ef",
        "f4281801102775cb861f46ab1f285218691cb21000f9ae2abea8dd2c05556c6c",
    );
    let unrelated_mapping = (
        ObjectId::null(handle.store_ref().object_hash()),
        ObjectId::null(handle.store_ref().object_hash()),
    );

    let mut handle = gix_odb::at_opts(
        dir.join(".git/objects"),
        gix_testtools::object_hash(),
        vec![(short_history_link, long_history_tip), unrelated_mapping],
        Default::default(),
    )?;
    drop(orphan);

    let replaced = handle.find_commit(&short_history_link, &mut buf)?;
    let long_history_second_id = hex_to_id_for_hash(
        "753ccf815e7b69c9147db5bbf633fe5f7da24ad7",
        "169cd5b44271f67a6a75d23cc480456142ea348bf6fa769678afd4e277150643",
    );
    assert_eq!(
        replaced.parents().collect::<Vec<_>>(),
        vec![long_history_second_id],
        "replacements are applied by default when present"
    );
    let hdr = handle.try_header(&short_history_link)?.expect("present");
    assert_eq!(hdr.kind(), gix_object::Kind::Commit);
    drop(replaced);
    let converted = handle.clone().into_arc()?;
    assert_eq!(
        converted
            .find_commit(&short_history_link, &mut buf)?
            .parents()
            .collect::<Vec<_>>(),
        vec![long_history_second_id],
        "the converted handle still reads the replacement"
    );
    assert_eq!(
        handle.find(&short_history_link, &mut buf)?.data.len() as u64,
        hdr.size()
    );

    handle.ignore_replacements = true;
    let not_replaced = handle.find_commit(&short_history_link, &mut buf)?;
    assert_eq!(
        not_replaced.parents().collect::<Vec<_>>(),
        vec![orphan_of_new_history],
        "no replacements are made if explicitly disabled"
    );
    let hdr = handle.try_header(&short_history_link)?.expect("present");
    assert_eq!(hdr.kind(), gix_object::Kind::Commit);
    drop(not_replaced);
    assert_eq!(
        handle.find(&short_history_link, &mut buf)?.data.len() as u64,
        hdr.size()
    );

    let converted = handle.clone().into_arc()?;
    let commit = converted.find_commit(&short_history_link, &mut buf)?;
    assert_eq!(
        commit.parents().collect::<Vec<_>>(),
        vec![orphan_of_new_history],
        "the converted handle still reads the original object"
    );

    assert_eq!(
        handle.store_ref().replacements().collect::<Vec<_>>(),
        vec![unrelated_mapping, (short_history_link, long_history_tip)],
        "one can query the list of replacements"
    );

    // TODO: mapping to non-existing object (can happen if replace-refs are pushed but related history isn't fetched)
    Ok(())
}

#[test]
fn contains() -> gix_error::TestResult {
    let handle = db();

    assert!(handle.exists(&hex_to_id("37d4e6c5c48ba0d245164c4e10d5f41140cab980"))?); // loose object
    assert_eq!(
        handle.store_ref().metrics(),
        gix_odb::store::Metrics {
            num_handles: 1,
            num_refreshes: 1,
            open_reachable_indices: 0,
            known_reachable_indices: 3,
            open_reachable_packs: 0,
            known_packs: 3,
            unused_slots: 29,
            loose_dbs: 1,
            unreachable_indices: 0,
            unreachable_packs: 0
        },
        "it only refreshed the file list, yielding the loose db to find this object, but no pack was opened yet"
    );

    // pack c043, the biggest one
    assert!(handle.exists(&hex_to_id("dd25c539efbb0ab018caa4cda2d133285634e9b5"))?);

    assert_eq!(
        handle.store_ref().metrics(),
        gix_odb::store::Metrics {
            num_handles: 1,
            num_refreshes: 1,
            open_reachable_indices: 1,
            known_reachable_indices: 3,
            open_reachable_packs: 0,
            known_packs: 3,
            unused_slots: 29,
            loose_dbs: 1,
            unreachable_indices: 0,
            unreachable_packs: 0
        },
        "it loaded the biggest back only, which is the first in the list"
    );

    // pack, the smallest one
    // The new handle should make no difference.
    let mut new_handle = handle.clone();
    assert!(new_handle.exists(&hex_to_id("501b297447a8255d3533c6858bb692575cdefaa0"))?);
    assert_eq!(
        new_handle.store_ref().metrics(),
        gix_odb::store::Metrics {
            num_handles: 2,
            num_refreshes: 1,
            open_reachable_indices: 3,
            known_reachable_indices: 3,
            open_reachable_packs: 0,
            known_packs: 3,
            unused_slots: 29,
            loose_dbs: 1,
            unreachable_indices: 0,
            unreachable_packs: 0
        },
        "when asking for an object in the smallest pack, all in between packs are also loaded."
    );

    assert!(!new_handle.exists(&missing_id(&new_handle))?);
    assert_eq!(
        new_handle.store_ref().metrics(),
        gix_odb::store::Metrics {
            num_handles: 2,
            num_refreshes: 2,
            open_reachable_indices: 3,
            known_reachable_indices: 3,
            open_reachable_packs: 0,
            known_packs: 3,
            unused_slots: 29,
            loose_dbs: 1,
            unreachable_indices: 0,
            unreachable_packs: 0
        },
        "trigger refreshes each time there is an object miss"
    );

    new_handle.refresh_never();
    assert!(!new_handle.exists(&missing_id(&new_handle))?);
    assert_eq!(
        new_handle.store_ref().metrics(),
        gix_odb::store::Metrics {
            num_handles: 2,
            num_refreshes: 2,
            open_reachable_indices: 3,
            known_reachable_indices: 3,
            open_reachable_packs: 0,
            known_packs: 3,
            unused_slots: 29,
            loose_dbs: 1,
            unreachable_indices: 0,
            unreachable_packs: 0
        },
        "if no refreshes are allowed, there is no additional refresh"
    );

    assert_eq!(handle.store_ref().structure()?.len(), 4);
    Ok(())
}

#[test]
fn lookup() -> gix_error::TestResult {
    let mut handle = db();

    fn can_locate(db: &gix_odb::Handle, hex_id: &str) -> gix_error::TestResult {
        let id = hex_to_id(hex_id);
        assert!(db.exists(&id)?);

        let mut buf = Vec::new();
        let obj = db.find(&id, &mut buf).expect("exists");

        let hdr = db.try_header(&id)?.expect("exists");
        assert_eq!(obj.kind, hdr.kind());
        assert_eq!(obj.data.len() as u64, hdr.size());
        Ok(())
    }
    assert_eq!(
        handle.store_ref().metrics(),
        gix_odb::store::Metrics {
            num_handles: 1,
            num_refreshes: 0,
            open_reachable_indices: 0,
            known_reachable_indices: 0,
            open_reachable_packs: 0,
            known_packs: 0,
            unused_slots: 32,
            loose_dbs: 0,
            unreachable_indices: 0,
            unreachable_packs: 0
        },
        "nothing happened yet, the store is totally lazy"
    );

    // pack (in sort order inherent to the store)
    can_locate(&handle, "501b297447a8255d3533c6858bb692575cdefaa0")?; // pack 11fd
    can_locate(&handle, "4dac9989f96bc5b5b1263b582c08f0c5f0b58542")?; // pack a2bf
    can_locate(&handle, "dd25c539efbb0ab018caa4cda2d133285634e9b5")?; // pack c043

    let mut all_loaded = gix_odb::store::Metrics {
        num_handles: 1,
        num_refreshes: 1,
        open_reachable_indices: 3,
        known_reachable_indices: 3,
        open_reachable_packs: 3,
        known_packs: 3,
        unused_slots: 29,
        loose_dbs: 1,
        unreachable_indices: 0,
        unreachable_packs: 0,
    };
    assert_eq!(
        handle.store_ref().metrics(),
        all_loaded,
        "all packs and indices are loaded"
    );

    // Loose
    can_locate(&handle, "37d4e6c5c48ba0d245164c4e10d5f41140cab980")?;

    assert!(matches!(
        handle.refresh_mode(),
        store::RefreshMode::AfterAllIndicesLoaded
    ));
    assert!(!handle.exists(&missing_id(&handle))?);

    all_loaded.num_refreshes += 1;
    assert_eq!(
        handle.store_ref().metrics(),
        all_loaded,
        "it tried to refresh once to see if the missing object is there then"
    );

    handle.refresh_never();
    let previous_refresh_count = all_loaded.num_refreshes;
    assert!(!handle.exists(&missing_id(&handle))?);
    assert_eq!(
        handle.store_ref().metrics().num_refreshes,
        previous_refresh_count,
        "it didn't try to refresh the on-disk state after failing to find the object."
    );
    Ok(())
}

#[test]
fn contains_for_write_does_not_refresh() -> gix_error::TestResult {
    let handle = db();
    assert!(
        handle.contains_for_write(&hex_to_id("dd25c539efbb0ab018caa4cda2d133285634e9b5")),
        "the store still reads the object directory once and loads the indices it finds"
    );
    assert!(
        handle.contains_for_write(&hex_to_id("37d4e6c5c48ba0d245164c4e10d5f41140cab980")),
        "loose objects are found too"
    );

    let num_refreshes = handle.store_ref().metrics().num_refreshes;
    assert!(
        !handle.contains_for_write(&missing_id(&handle)),
        "an absent object can be written"
    );
    assert_eq!(
        handle.store_ref().metrics().num_refreshes,
        num_refreshes,
        "a miss doesn't look for new packs…"
    );

    assert!(!handle.exists(&missing_id(&handle))?);
    assert_eq!(
        handle.store_ref().metrics().num_refreshes,
        num_refreshes + 1,
        "…while `exists()` does, as the handle's refresh mode allows it"
    );
    Ok(())
}

fn assert_all_indices_loaded(handle: &gix_odb::Handle, num_refreshes: usize, open_reachable_indices: usize) {
    assert_eq!(
        handle.store_ref().metrics(),
        gix_odb::store::Metrics {
            num_handles: 1,
            num_refreshes,
            open_reachable_indices,
            known_reachable_indices: 2,
            open_reachable_packs: 0,
            known_packs: 3,
            unused_slots: 30,
            loose_dbs: 1,
            unreachable_indices: 0,
            unreachable_packs: 0
        },
        "all indices must be loaded and searched to assure unambiguous object ids"
    );
}

#[test]
fn packed_object_count_causes_all_indices_to_be_loaded() {
    let (handle, _tmp) = db_with_all_object_sources().unwrap();

    assert_eq!(handle.packed_object_count().unwrap(), 139);
    assert_all_indices_loaded(&handle, 1, 2);
}

/// A dynamic-store handle without the caches of [`gix_odb::Handle`] in front of it.
type StoreHandle = gix_odb::store::Handle<std::sync::Arc<gix_odb::Store>>;

/// The id of the pack whose index answers a lookup of `id` on `handle` first.
fn answering_pack_id(handle: &StoreHandle, id: &ObjectId) -> Result<gix_pack::data::Id> {
    Ok(gix_pack::Find::location_by_oid(handle, id, &mut Vec::new())?
        .expect("the fixture packs every object")
        .pack_id)
}

#[test]
fn a_hit_moves_its_index_to_the_front_and_keeps_the_others_in_order() -> Result {
    let dir = crate::scripted_fixture_read_only("make_overlapping_packs.sh")?;
    let blobs = std::fs::read_to_string(dir.join("blobs"))?;
    let blob_ids: std::collections::BTreeMap<_, _> = blobs
        .lines()
        .map(|line| line.split_once(' ').expect("each line holds a blob name and its id"))
        .collect();
    let blob_id = |name: &str| -> Result<ObjectId> { Ok(ObjectId::from_hex(blob_ids[name].as_bytes())?) };
    let shared_blob_id = blob_id("shared")?;

    let mut handle = crate::odb_at(dir.join(".git/objects"))?.into_arc()?.into_inner();
    // `location_by_oid()` (also used by `answering_pack_id()`) requires this mode to keep returned
    // pack locations valid; it asserts the mode even for this read-only fixture.
    handle.prevent_pack_unload();
    assert!(
        !gix_pack::Find::contains(&handle, gix_testtools::object_hash().null_ref())?,
        "a miss loads every index, so each clone below starts with all of them, biggest first"
    );
    assert_eq!(
        handle.store_ref().metrics().open_reachable_indices,
        10,
        "only the ten overlapping packs remain, not the temporary source pack"
    );
    // Every hit reorders the handle it ran on, so each pack is named through a clone of its own.
    let biggest_pack_id = answering_pack_id(&handle.clone(), &shared_blob_id)?;

    type Lookup = fn(&StoreHandle, &ObjectId) -> Result<bool>;
    let lookups: [(&str, Lookup); 4] = [
        ("contains", |handle, id| Ok(gix_pack::Find::contains(handle, id)?)),
        ("try_header", |handle, id| {
            Ok(gix_odb::Header::try_header(handle, id)?.is_some())
        }),
        ("try_find", |handle, id| {
            Ok(gix_pack::Find::try_find(handle, id, &mut Vec::new())?.is_some())
        }),
        ("location_by_oid", |handle, id| {
            Ok(gix_pack::Find::location_by_oid(handle, id, &mut Vec::new())?.is_some())
        }),
    ];
    // Both slots, as indices near the front are moved differently than those further back.
    for slot in [2, 9] {
        let only_in_slot_blob_id = blob_id(&format!("in-{slot}"))?;
        let also_in_front_blob_id = blob_id(&format!("in-{slot}-and-front"))?;
        let slot_pack_id = answering_pack_id(&handle.clone(), &only_in_slot_blob_id)?;
        assert_eq!(
            answering_pack_id(&handle.clone(), &also_in_front_blob_id)?,
            biggest_pack_id,
            "a new handle asks the biggest index before the one in slot {slot}"
        );
        for (name, lookup) in lookups {
            let handle = handle.clone();
            assert!(
                lookup(&handle, &only_in_slot_blob_id)?,
                "{name}: the index in slot {slot} holds the blob"
            );
            assert_eq!(
                answering_pack_id(&handle, &also_in_front_blob_id)?,
                slot_pack_id,
                "{name}: the index that answered from slot {slot} moved to the front"
            );
            assert_eq!(
                answering_pack_id(&handle, &shared_blob_id)?,
                biggest_pack_id,
                "{name}: the previous front index moved back by one slot, not to slot {slot}"
            );
        }
    }
    Ok(())
}

#[test]
fn a_ref_delta_lookup_keeps_its_pack_after_loading_the_base() -> gix_error::TestResult {
    delta_base_lookup_keeps_its_pack(false)
}

#[test]
fn a_ref_delta_header_keeps_its_pack_after_loading_the_base() -> gix_error::TestResult {
    delta_base_lookup_keeps_its_pack(true)
}

fn delta_base_lookup_keeps_its_pack(read_header: bool) -> gix_error::TestResult {
    /// Write a pack with `blobs` and `fillers` more blobs of its own to `objects_dir`, along with a v1 index.
    /// A blob with a base is written as a `REF_DELTA` against the base's id, which the pack doesn't hold, like in a thin
    /// pack that was stored as it was received.
    fn write_pack(
        objects_dir: &std::path::Path,
        name: &str,
        blobs: &[(&[u8], Option<&[u8]>)],
        fillers: usize,
    ) -> Result<std::path::PathBuf> {
        use std::io::Write;

        use gix_pack::data;

        let object_hash = gix_testtools::object_hash();
        let blob_id = |blob: &[u8]| gix_object::compute_hash(object_hash, gix_object::Kind::Blob, blob);
        let fillers: Vec<_> = (0..fillers)
            .map(|i| format!("{name} filler {i}").into_bytes())
            .collect();
        let blobs = blobs
            .iter()
            .copied()
            .chain(fillers.iter().map(|blob| (blob.as_slice(), None)));

        let mut pack = data::header::encode(data::Version::V2, blobs.clone().count() as u32).to_vec();
        let mut index_entries = Vec::new();
        for (blob, base) in blobs {
            index_entries.push((blob_id(blob)?, pack.len() as u32));
            let entry_data = match base {
                None => {
                    data::entry::Header::Blob.write_to(blob.len() as u64, &mut pack)?;
                    blob.to_vec()
                }
                Some(base) => {
                    assert!(
                        base.len() < 0x80 && (1..0x80).contains(&blob.len()),
                        "both sizes and the one insert instruction fit into a byte each"
                    );
                    let delta = [[base.len() as u8, blob.len() as u8, blob.len() as u8].as_slice(), blob].concat();
                    data::entry::Header::RefDelta {
                        base_id: blob_id(base)?,
                    }
                    .write_to(delta.len() as u64, &mut pack)?;
                    delta
                }
            };
            let mut compressed = gix_zlib::stream::deflate::Write::new(Vec::new(), gix_zlib::Compression::DEFAULT);
            compressed.write_all(&entry_data)?;
            compressed.flush()?;
            pack.extend(compressed.into_inner());
        }
        let mut hasher = gix_hash::hasher(object_hash);
        hasher.update(&pack);
        let pack_id = hasher.try_finalize()?;
        pack.extend_from_slice(pack_id.as_slice());

        index_entries.sort();
        let mut index = Vec::new();
        for first_byte in 0..=255 {
            let count = index_entries
                .iter()
                .filter(|(id, _)| id.first_byte() <= first_byte)
                .count();
            index.extend_from_slice(&(count as u32).to_be_bytes());
        }
        for (id, pack_offset) in &index_entries {
            index.extend_from_slice(&pack_offset.to_be_bytes());
            index.extend_from_slice(id.as_slice());
        }
        index.extend_from_slice(pack_id.as_slice());
        let mut hasher = gix_hash::hasher(object_hash);
        hasher.update(&index);
        index.extend_from_slice(hasher.try_finalize()?.as_slice());

        let pack_dir = objects_dir.join("pack");
        std::fs::create_dir_all(&pack_dir)?;
        std::fs::write(pack_dir.join(format!("pack-{pack_id}.pack")), pack)?;
        let index_path = pack_dir.join(format!("pack-{pack_id}.idx"));
        std::fs::write(&index_path, index)?;
        Ok(index_path)
    }

    let object_hash = gix_testtools::object_hash();
    let blob_id = |blob: &[u8]| gix_object::compute_hash(object_hash, gix_object::Kind::Blob, blob);
    let (object, base) = (b"a delta".as_slice(), b"its base".as_slice());
    let other_base = b"a different base".as_slice();
    // `in_every_pack` is answered by the front index, and `next_to_the_base` tells the base's index from the other one.
    let (in_every_pack, next_to_the_base) = (b"in every pack".as_slice(), b"next to the base".as_slice());
    let variant = |delta_slot, duplicate_in_midx, duplicate_is_delta| {
        format!("delta-{delta_slot}-midx-{duplicate_in_midx}-duplicate-delta-{duplicate_is_delta}")
    };
    let (fixture, ()) = gix_testtools::rust_fixture_read_only("out-of-pack-delta", 2, |state| {
        if let gix_testtools::FixtureState::Uninitialized(path) = state {
            for delta_slot in [0, 1] {
                for (duplicate_in_midx, duplicate_is_delta) in [(false, false), (true, false), (true, true)] {
                    let dir = path.join(variant(delta_slot, duplicate_in_midx, duplicate_is_delta));
                    let mut other = vec![(in_every_pack, None), (next_to_the_base, None)];
                    if delta_slot == 0 {
                        other.push((object, None));
                    }
                    // Both standalone indices exceed the MIDX's size, so the base's index starts last.
                    let (delta_fillers, other_fillers) = if delta_slot == 0 { (80, 40) } else { (40, 80) };
                    write_pack(
                        &dir,
                        "delta",
                        &[(object, Some(base)), (in_every_pack, None)],
                        delta_fillers,
                    )?;
                    write_pack(&dir, "other", &other, other_fillers)?;
                    let base_index = write_pack(
                        &dir,
                        "base",
                        &[
                            (base, None),
                            (other_base, None),
                            (in_every_pack, None),
                            (next_to_the_base, None),
                        ],
                        0,
                    )?;
                    if duplicate_in_midx {
                        // Resolving the base opens only its pack, leaving the MIDX's duplicate object pack unloaded.
                        // A duplicate delta needs its own base; reusing the original delta's resolved base cannot decode it.
                        let duplicate_index = write_pack(
                            &dir,
                            "duplicate",
                            &[(object, duplicate_is_delta.then_some(other_base))],
                            0,
                        )?;
                        gix_pack::multi_index::write_from_index_paths(
                            vec![base_index, duplicate_index],
                            &mut std::fs::File::create(dir.join("pack/multi-pack-index"))?,
                            &mut gix_utils::progress::Discard,
                            &|| false,
                            gix_pack::multi_index::write::Options { object_hash },
                        )?;
                    }
                }
            }
        }
        Ok(())
    })?;

    for delta_slot in [1, 0] {
        for (duplicate_in_midx, duplicate_is_delta) in [(true, false), (true, true), (false, false)] {
            for load_all_indices in [true, false] {
                let dir = fixture.join(variant(delta_slot, duplicate_in_midx, duplicate_is_delta));
                let mut handle = std::sync::Arc::new(gix_odb::Store::at_opts(
                    dir,
                    object_hash,
                    &mut std::iter::empty(),
                    Default::default(),
                )?)
                .to_handle_arc();
                handle.prevent_pack_unload();
                if load_all_indices {
                    assert!(
                        !gix_pack::Find::contains(&handle, &ObjectId::null(object_hash))?,
                        "a miss loads every index"
                    );
                    assert_eq!(
                        handle.store_ref().metrics().open_reachable_indices,
                        3,
                        "the two standalone indices and the base's index are loaded"
                    );
                }
                assert_eq!(
                    handle.store_ref().metrics().open_reachable_packs,
                    0,
                    "each lookup starts with cold packs"
                );
                let actual_pack_id = if read_header {
                    let header =
                        gix_odb::Header::try_header(&handle, &blob_id(object)?)?.expect("the delta has a header");
                    assert_eq!(header.kind(), gix_object::Kind::Blob, "the delta reconstructs a blob");
                    assert_eq!(
                        header.size(),
                        object.len() as u64,
                        "the header describes the reconstructed object"
                    );
                    None
                } else {
                    let mut buffer = Vec::new();
                    let (data, location) = gix_pack::Find::try_find(&handle, &blob_id(object)?, &mut buffer)?
                        .expect("the delta resolves against its out-of-pack base");
                    assert_eq!(data.data, object, "the decoded bytes match the requested object");
                    Some(location.expect("the object is packed").pack_id)
                };
                if load_all_indices {
                    assert_eq!(
                        handle.store_ref().metrics().open_reachable_packs,
                        2,
                        "only the original delta and base packs were opened"
                    );
                    let delta_pack_id = answering_pack_id(&handle.clone(), &blob_id(b"delta filler 0")?)?;
                    let base_pack_id = answering_pack_id(&handle.clone(), &blob_id(base)?)?;
                    if let Some(actual_pack_id) = actual_pack_id {
                        assert_eq!(
                            actual_pack_id, delta_pack_id,
                            "decoding retains the original pack's location"
                        );
                    }
                    assert_eq!(
                        answering_pack_id(&handle, &blob_id(in_every_pack)?)?,
                        delta_pack_id,
                        "the original delta's index moves to the front after resolving its base"
                    );
                    assert_eq!(
                        answering_pack_id(&handle, &blob_id(next_to_the_base)?)?,
                        base_pack_id,
                        "the base's index comes second"
                    );
                }
            }
        }
    }
    Ok(())
}

mod disambiguate_prefix {
    use std::cmp::Ordering;

    use gix_odb::store::prefix::disambiguate::Candidate;

    use crate::{
        hex_to_id,
        store::dynamic::all_orderings,
        store::dynamic::{assert_all_indices_loaded, db_with_all_object_sources},
    };

    #[test]
    fn unambiguous_hex_lengths_yield_prefixes_of_exactly_the_given_length() -> gix_testtools::TestResult {
        let (mut handle, _tmp) = db_with_all_object_sources()?;
        handle.refresh.never();

        let hex_lengths = &[5, 7, 40];
        for order in all_orderings() {
            for (index, oid) in handle
                .iter()?
                .with_ordering(order)
                .map(std::result::Result::unwrap)
                .enumerate()
            {
                let hex_len = hex_lengths[index % hex_lengths.len()];
                let prefix = handle
                    .disambiguate_prefix(Candidate::new(oid, hex_len)?)?
                    .expect("object exists");
                assert_eq!(prefix.hex_len(), hex_len);
                assert_eq!(prefix.cmp_oid(&oid), Ordering::Equal);
            }
        }
        assert_all_indices_loaded(&handle, 1, 2);
        Ok(())
    }

    #[test]
    fn returns_disambiguated_prefixes_when_needed() {
        let (handle, _tmp) = db_with_all_object_sources().unwrap();
        let id = hex_to_id("a7065b5e971a6d8b55875d8cf634a3a37202ab23");
        let prefix = handle
            .disambiguate_prefix(Candidate::new(id, 4).unwrap())
            .unwrap()
            .expect("object exists");

        assert_eq!(prefix.hex_len(), 5, "the hex_len was increased to disambiguate");
        assert_eq!(prefix.cmp_oid(&id), Ordering::Equal);
        assert_all_indices_loaded(&handle, 2, 2);
    }

    #[test]
    fn no_work_is_done_for_unambiguous_potential_prefixes() {
        let (handle, _tmp) = db_with_all_object_sources().unwrap();
        let id = hex_to_id("a7065b5e971a6d8b55875d8cf634a3a37202ab23");
        let potential_prefix = Candidate::new(id, 40).unwrap();
        assert_eq!(
            handle
                .disambiguate_prefix(potential_prefix)
                .unwrap()
                .expect("object exists"),
            potential_prefix.to_prefix(),
        );

        assert_eq!(
            handle.store_ref().metrics(),
            gix_odb::store::Metrics {
                num_handles: 1,
                num_refreshes: 1,
                open_reachable_indices: 1,
                known_reachable_indices: 2,
                known_packs: 3,
                unused_slots: 30,
                loose_dbs: 1,
                ..Default::default()
            },
            "early bailout, without doing any real work except for a contains() check"
        );
    }

    #[test]
    fn returns_none_if_id_does_not_exist() {
        let (handle, _tmp) = db_with_all_object_sources().unwrap();
        let null = gix_hash::ObjectId::null(gix_hash::Kind::Sha1);
        assert!(
            handle
                .disambiguate_prefix(Candidate::new(null, 7).unwrap())
                .unwrap()
                .is_none()
        );
        assert_all_indices_loaded(&handle, 2, 2);
    }
}

mod iter {
    use gix_odb::store::iter::Ordering;

    use crate::{
        db,
        store::dynamic::{all_orderings, db_with_all_object_sources},
    };

    #[test]
    fn iteration_ordering_is_effective() -> gix_testtools::TestResult {
        assert_eq!(all_orderings().len(), 2, "new orderings cause this test to be reviewed");
        for (handle, _tmp) in [db_with_all_object_sources().map(|(a, b)| (a, Some(b)))?, (db(), None)] {
            let (mut a, mut b): (Vec<_>, Vec<_>) = (
                handle
                    .iter()?
                    .with_ordering(Ordering::PackLexicographicalThenLooseLexicographical)
                    .map(std::result::Result::unwrap)
                    .collect(),
                handle
                    .iter()?
                    .with_ordering(Ordering::PackAscendingOffsetThenLooseLexicographical)
                    .map(std::result::Result::unwrap)
                    .collect(),
            );
            assert_eq!(a.len(), b.len(), "count isn't affected by ordering");
            assert_ne!(a, b, "ordering is different");

            a.sort();
            b.sort();
            assert_eq!(a, b, "both sets contain the same object ids");
        }
        Ok(())
    }
}

mod lookup_prefix {
    use std::collections::HashSet;

    use maplit::hashset;

    use crate::{
        hex_to_id,
        store::dynamic::all_orderings,
        store::dynamic::{assert_all_indices_loaded, db_with_all_object_sources},
    };

    #[test]
    fn mixed_packed_and_loose_ambiguity_matches_git() -> gix_testtools::TestResult {
        let fixture = gix_testtools::scripted_fixture_read_only("make_prefix_lookup_repos.sh")?;
        for object_hash in [gix_hash::Kind::Sha1, gix_hash::Kind::Sha256] {
            let root = fixture.join(object_hash.to_string());
            let handle = gix_odb::at(root.join(".git/objects"), object_hash)?;
            let expected: HashSet<_> = std::fs::read_to_string(root.join("mixed.git"))?
                .lines()
                .map(|line| gix_hash::ObjectId::from_hex(line.as_bytes()))
                .collect::<Result<_, _>>()?;
            for mut candidates in [None, Some(HashSet::default())] {
                assert_eq!(
                    handle.lookup_prefix(gix_hash::Prefix::from_hex("dead")?, candidates.as_mut())?,
                    Some(Err(())),
                    "{object_hash}: a packed candidate must not hide a loose candidate"
                );
                if let Some(candidates) = candidates {
                    assert_eq!(candidates, expected, "all packed and loose candidates match Git");
                }
            }
        }
        Ok(())
    }

    #[test]
    fn returns_none_for_prefixes_without_any_match() {
        let (handle, _tmp) = db_with_all_object_sources().unwrap();
        let prefix = gix_hash::Prefix::new(&gix_hash::ObjectId::null(gix_hash::Kind::Sha1), 7).unwrap();
        assert!(handle.lookup_prefix(prefix, None).unwrap().is_none());
        assert_all_indices_loaded(&handle, 2, 2);

        let mut candidates = HashSet::default();
        assert!(handle.lookup_prefix(prefix, Some(&mut candidates)).unwrap().is_none());
        assert!(candidates.is_empty(), "no candidates available here either");
        assert_all_indices_loaded(&handle, 3, 2);
    }

    #[test]
    fn returns_some_err_for_prefixes_with_more_than_one_match() {
        let (handle, _tmp) = db_with_all_object_sources().unwrap();
        let input_id = hex_to_id("a7065b5e971a6d8b55875d8cf634a3a37202ab23");
        let prefix = gix_hash::Prefix::new(&input_id, 4).unwrap();
        assert_eq!(
            handle.lookup_prefix(prefix, None).unwrap(),
            Some(Err(())),
            "there are two objects with that prefix"
        );
        assert_all_indices_loaded(&handle, 1, 1);

        let mut candidates = HashSet::default();
        assert_eq!(
            handle.lookup_prefix(prefix, Some(&mut candidates)).unwrap(),
            Some(Err(())),
            "the error is the same"
        );
        assert_eq!(
            candidates,
            hashset! {input_id, hex_to_id("a706d7cd20fc8ce71489f34b50cf01011c104193")},
            "all candidates are returned though"
        );
        assert_all_indices_loaded(&handle, 2, 2);
    }

    #[test]
    fn iterable_objects_can_be_looked_up_with_varying_prefix_lengths() -> gix_testtools::TestResult {
        let (mut handle, _tmp) = db_with_all_object_sources()?;
        handle.refresh.never();

        let hex_lengths = &[5, 7, 40];
        for order in all_orderings() {
            for (index, oid) in handle
                .iter()?
                .with_ordering(order)
                .map(std::result::Result::unwrap)
                .enumerate()
            {
                for mut candidates in [None, Some(HashSet::default())] {
                    let hex_len = hex_lengths[index % hex_lengths.len()];
                    let prefix = gix_hash::Prefix::new(&oid, hex_len)?;
                    assert_eq!(
                        handle
                            .lookup_prefix(prefix, candidates.as_mut())?
                            .expect("object exists")
                            .expect("unambiguous"),
                        oid
                    );
                    if let Some(candidates) = candidates {
                        assert_eq!(candidates, hashset! {oid});
                    }
                }
            }
        }
        assert_all_indices_loaded(&handle, 1, 2);
        Ok(())
    }
}

#[test]
fn missing_objects_triggers_everything_is_loaded() -> gix_error::TestResult {
    let handle = db();
    assert!(!handle.exists(&missing_id(&handle))?);

    assert_eq!(
        handle.store_ref().metrics(),
        gix_odb::store::Metrics {
            num_handles: 1,
            num_refreshes: 2,
            open_reachable_indices: 3,
            known_reachable_indices: 3,
            open_reachable_packs: 0,
            known_packs: 3,
            unused_slots: 29,
            loose_dbs: 1,
            unreachable_indices: 0,
            unreachable_packs: 0
        },
        "first refresh triggered by on-disk check, second refresh triggered to see if something changed, contains() only sees indices"
    );

    let mut buf = Vec::new();
    assert!(handle.find(&missing_id(&handle), &mut buf).is_err());

    assert_eq!(
        handle.store_ref().metrics(),
        gix_odb::store::Metrics {
            num_handles: 1,
            num_refreshes: 3,
            open_reachable_indices: 3,
            known_reachable_indices: 3,
            open_reachable_packs: 0,
            known_packs: 3,
            unused_slots: 29,
            loose_dbs: 1,
            unreachable_indices: 0,
            unreachable_packs: 0
        },
        "there are still no packs opened as no index contained the object"
    );
    Ok(())
}

#[test]
fn iterate_over_a_bunch_of_loose_and_packed_objects() -> gix_testtools::TestResult {
    let (db, _tmp) = db_with_all_object_sources()?;
    for order in all_orderings() {
        let iter = db.iter()?.with_ordering(order);
        assert_eq!(
            iter.size_hint(),
            (139, None),
            "we only count packs and have no upper bound"
        );
        assert_eq!(iter.count(), 146, "it sees the correct amount of objects");
        for id in db.iter()? {
            assert!(db.exists(&id?)?, "each object exists");
        }
    }
    Ok(())
}

#[test]
fn auto_refresh_with_and_without_id_stability() -> gix_testtools::TestResult {
    let tmp = gix_testtools::tempfile::TempDir::new()?;
    assert!(
        gix_testtools::git_command(tmp.path())
            .arg("init")
            .arg("--bare")
            .status()?
            .success(),
        "git should work"
    );
    gix_testtools::copy_recursively_into_existing_dir(fixture_path("objects/pack"), tmp.path().join("objects/pack"))?;
    let hide_pack = |name: &str| {
        let stem = tmp.path().join("objects/pack").join(name);
        std::fs::rename(stem.with_extension("idx"), stem.with_extension("idx.bak")).unwrap();
        std::fs::rename(stem.with_extension("pack"), stem.with_extension("pack.bak")).unwrap();
    };
    let unhide_pack = |name: &str| {
        let stem = tmp.path().join("objects/pack").join(name);
        std::fs::rename(stem.with_extension("idx.bak"), stem.with_extension("idx")).unwrap();
        std::fs::rename(stem.with_extension("pack.bak"), stem.with_extension("pack")).unwrap();
    };
    hide_pack("pack-11fdfa9e156ab73caae3b6da867192221f2089c2");
    hide_pack("pack-a2bf8e71d8c18879e499335762dd95119d93d9f1");

    let handle = gix_odb::at(tmp.path().join("objects"), gix_hash::Kind::Sha1)?;
    let mut buf = Vec::new();
    assert!(
        handle
            .find(&hex_to_id("dd25c539efbb0ab018caa4cda2d133285634e9b5"), &mut buf)
            .is_ok(),
        "can find object in existing pack at pack-c0438c19fb16422b6bbcce24387b3264416d485b.idx"
    );
    assert_eq!(
        handle.store_ref().metrics(),
        gix_odb::store::Metrics {
            num_handles: 1,
            num_refreshes: 1,
            open_reachable_indices: 1,
            known_reachable_indices: 1,
            open_reachable_packs: 1,
            known_packs: 1,
            unused_slots: 31,
            loose_dbs: 1,
            unreachable_indices: 0,
            unreachable_packs: 0
        },
        "one pack was opened"
    );

    hide_pack("pack-c0438c19fb16422b6bbcce24387b3264416d485b");
    unhide_pack("pack-11fdfa9e156ab73caae3b6da867192221f2089c2");
    assert!(
        handle
            .find(&hex_to_id("501b297447a8255d3533c6858bb692575cdefaa0"), &mut buf)
            .is_ok(),
        "now finding the object in the new pack"
    );
    assert_eq!(
        handle.store_ref().metrics(),
        gix_odb::store::Metrics {
            num_handles: 1,
            num_refreshes: 2,
            open_reachable_indices: 1,
            known_reachable_indices: 1,
            open_reachable_packs: 1,
            known_packs: 1,
            unused_slots: 31,
            loose_dbs: 1,
            unreachable_indices: 0,
            unreachable_packs: 0
        },
        "the old pack was removed, the new was loaded"
    );

    {
        use gix_pack::Find;
        let mut stable_handle = handle.clone();
        stable_handle.prevent_pack_unload();
        let location = stable_handle
            .location_by_oid(&hex_to_id("501b297447a8255d3533c6858bb692575cdefaa0"), &mut buf)?
            .expect("object exists");
        assert!(
            stable_handle.entry_by_location(&location).is_some(),
            "entries can be found by location as the pack is definitely still loaded, the index didn't change"
        );

        hide_pack("pack-11fdfa9e156ab73caae3b6da867192221f2089c2");
        unhide_pack("pack-a2bf8e71d8c18879e499335762dd95119d93d9f1");

        assert!(
            stable_handle
                .location_by_oid(&hex_to_id("4dac9989f96bc5b5b1263b582c08f0c5f0b58542"), &mut buf)?
                .is_some(),
            "it finds the object in the newly unhidden pack, which also triggers a refresh providing it with new indices"
        );
        assert_eq!(
            handle.store_ref().metrics(),
            gix_odb::store::Metrics {
                num_handles: 2,
                num_refreshes: 3,
                open_reachable_indices: 1,
                known_reachable_indices: 1,
                open_reachable_packs: 1,
                known_packs: 1,
                unused_slots: 31,
                loose_dbs: 1,
                unreachable_indices: 0,
                unreachable_packs: 0
            },
            "the removed pack is retained by the stable handle, not the store"
        );
        assert!(
            stable_handle.entry_by_location(&location).is_some(),
            "it finds the old removed location (still loaded) on the old id, it's still cached in the handle, too"
        );
        assert!(
            stable_handle.pack_offsets_and_oid(location.pack_id)?.is_some(),
            "the index describing the removed pack is retained along with its data"
        );
        let cloned_stable_handle = stable_handle.clone();
        assert!(
            cloned_stable_handle.entry_by_location(&location).is_some(),
            "handles without any internal cache also work"
        );
        assert!(
            cloned_stable_handle.pack_offsets_and_oid(location.pack_id)?.is_some(),
            "clones retain enough index information to consume an existing location"
        );
    }

    hide_pack("pack-a2bf8e71d8c18879e499335762dd95119d93d9f1");
    unhide_pack("pack-c0438c19fb16422b6bbcce24387b3264416d485b");

    assert!(
        handle
            .find(&hex_to_id("dd25c539efbb0ab018caa4cda2d133285634e9b5"), &mut buf)
            .is_ok(),
        "new pack is loaded, previously loaded is forgotten, lack of cache triggers refresh"
    );
    assert_eq!(
        handle.store_ref().metrics(),
        gix_odb::store::Metrics {
            num_handles: 1,
            num_refreshes: 4,
            open_reachable_indices: 1,
            known_reachable_indices: 1,
            open_reachable_packs: 1,
            known_packs: 1,
            unused_slots: 31,
            loose_dbs: 1,
            unreachable_indices: 0,
            unreachable_packs: 0
        },
        "the store can immediately reclaim slots after stable handles release their retained resources"
    );
    Ok(())
}

mod verify {

    use gix_testtools::fixture_path;
    use gix_utils::progress;

    use crate::store::dynamic::db;

    #[test]
    fn integrity() {
        let handle = db();
        let outcome = handle
            .store_ref()
            .verify_integrity(&mut progress::Discard, &|| false, Default::default())
            .unwrap();
        assert_eq!(outcome.index_statistics.len(), 3, "there are only three packs to check");
        assert_eq!(
            outcome.index_statistics[0].path,
            fixture_path("objects/pack/pack-c0438c19fb16422b6bbcce24387b3264416d485b.idx")
        );
        assert_eq!(
            outcome.index_statistics[1].path,
            fixture_path("objects/pack/pack-a2bf8e71d8c18879e499335762dd95119d93d9f1.idx")
        );
        assert_eq!(
            outcome.index_statistics[2].path,
            fixture_path("objects/pack/pack-11fdfa9e156ab73caae3b6da867192221f2089c2.idx")
        );
        assert_eq!(
            outcome.loose_object_stores,
            vec![gix_odb::store::verify::integrity::LooseObjectStatistics {
                path: fixture_path("objects"),
                statistics: gix_odb::loose::verify::integrity::Statistics { num_objects: 7 }
            }]
        );

        assert_eq!(
            handle.store_ref().metrics(),
            gix_odb::store::Metrics {
                num_handles: 1,
                num_refreshes: 1,
                open_reachable_indices: 0,
                known_reachable_indices: 3,
                open_reachable_packs: 0,
                known_packs: 3,
                unused_slots: 29,
                loose_dbs: 1,
                unreachable_indices: 0,
                unreachable_packs: 0
            },
            "verification only discovers files on disk but won't cause them to be opened permanently"
        );
    }
}

#[test]
#[cfg(unix)]
fn sharing_changes_apply_to_open_databases_without_affecting_other_handles() -> crate::Result {
    use gix_object::Write;
    use gix_odb::pack::Find;
    use std::{fs, os::unix::fs::PermissionsExt};

    for mask in [0o022, 0o077] {
        if !gix_testtools::run_with_umask(mask)? {
            continue;
        }
        let dir = gix_testtools::tempfile::tempdir()?;
        let mut db = gix_odb::at_opts(
            dir.path(),
            gix_testtools::object_hash(),
            None,
            gix_odb::store::init::Options {
                shared_repository_permissions: gix_fs::SharedPermissions::Explicit(0o640),
                ..Default::default()
            },
        )?;
        assert!(
            !db.contains(gix_testtools::object_hash().null_ref())?,
            "a lookup opens the loose database before policy changes"
        );
        let other = db.clone();
        let path =
            |id: &gix_hash::oid| gix_odb::loose::Store::at(dir.path(), gix_testtools::object_hash()).object_path(id);
        for mode in [0o660, 0o600] {
            db.shared_repository_permissions = gix_fs::SharedPermissions::Explicit(mode);
            let data = format!("object with permissions {mode:o}");
            let blob_id =
                gix_object::compute_hash(gix_testtools::object_hash(), gix_object::Kind::Blob, data.as_bytes())?;
            db.write_buf_with_known_id(gix_object::Kind::Blob, data.as_bytes(), blob_id)?;
            assert_eq!(
                fs::metadata(path(&blob_id))?.permissions().mode() & 0o777,
                mode & !0o222,
                "already-open databases use the current handle policy"
            );
        }
        let blob_id = other.write_buf(gix_object::Kind::Blob, b"other handle")?;
        assert_eq!(
            fs::metadata(path(&blob_id))?.permissions().mode() & 0o777,
            0o440,
            "a cloned handle retains its policy despite shared loose-store snapshots"
        );
        db.shared_repository_permissions = gix_fs::SharedPermissions::Explicit(0o644);
        let converted = db.into_inner().into_arc()?;
        let blob_id = converted.write_buf(gix_object::Kind::Blob, b"converted handle")?;
        assert_eq!(
            fs::metadata(path(&blob_id))?.permissions().mode() & 0o777,
            0o444,
            "conversion to an Arc-backed store retains the current handle policy"
        );
    }
    Ok(())
}
