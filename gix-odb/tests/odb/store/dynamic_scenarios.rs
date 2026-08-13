use gix_object::Find as _;
use gix_odb::Header as _;

use crate::support::assert_object_once;
use crate::{
    Result,
    odb_fixture::{Component, Database, OdbFixture, Pack},
};

fn assert_object(handle: &gix_odb::Handle, id: &gix_hash::oid) -> Result {
    crate::assert_with_handles(handle, |handle| assert_object_once(handle, id))
}

pub(crate) fn open(fixture: &OdbFixture, slots: u16) -> std::io::Result<gix_odb::Handle> {
    open_with_slots(fixture, gix_odb::store::init::Slots::Limit(slots))
}

fn open_with_slots(fixture: &OdbFixture, slots: gix_odb::store::init::Slots) -> std::io::Result<gix_odb::Handle> {
    gix_odb::at_opts(
        fixture.objects_dir(Database::Primary),
        fixture.manifest.object_hash,
        Vec::new(),
        gix_odb::store::init::Options {
            slots,
            ..Default::default()
        },
    )
}

pub(crate) fn assert_missing_once(handle: &gix_odb::Handle, id: &gix_hash::oid) -> Result {
    let mut buffer = Vec::new();
    if handle.try_find(id, &mut buffer)?.is_some() {
        return Err(std::io::Error::other(format!("object {id} is not reachable in the current fixture state")).into());
    }
    Ok(())
}

fn assert_missing(handle: &gix_odb::Handle, id: &gix_hash::oid) -> Result {
    crate::assert_with_handles(handle, |handle| assert_missing_once(handle, id))
}

struct HandleCohort {
    handles: Vec<gix_odb::Handle>,
}

impl HandleCohort {
    fn from(handle: &gix_odb::Handle) -> Result<Self> {
        Ok(HandleCohort {
            handles: (0..crate::test_threads()?).map(|_| handle.clone()).collect(),
        })
    }

    fn assert_object(&mut self, id: &gix_hash::oid) -> Result {
        self.assert(|handle| assert_object_once(handle, id))
    }

    fn assert_missing(&mut self, id: &gix_hash::oid) -> Result {
        self.assert(|handle| assert_missing_once(handle, id))
    }

    fn assert(&mut self, assertion: impl Fn(&gix_odb::Handle) -> Result + Sync) -> Result {
        crate::assert_cohort(&mut self.handles, assertion)
    }
}

#[test]
fn fixture_actions_build_a_valid_odb_from_empty() -> Result {
    let mut fixture = OdbFixture::from_script()?;
    assert!(fixture.is_valid(), "the empty object directories are valid");
    assert!(fixture.reachable_ids().is_empty(), "the active ODB starts empty");

    fixture.install_pack(Database::Primary, Pack::A)?;
    assert!(fixture.is_valid(), "a complete pack pair is valid");
    assert_eq!(
        fixture.reachable_ids().len(),
        fixture.manifest.pack(Pack::A).object_ids.len(),
        "the manifest describes every reachable object in the installed pack"
    );

    let handle = open(&fixture, 4)?;
    for id in &fixture.manifest.pack(Pack::A).object_ids {
        assert_object(&handle, id)?;
    }

    fixture.remove_pack(Database::Primary, Pack::A)?;
    assert!(
        fixture.is_valid(),
        "removing all components restores an empty valid ODB"
    );
    Ok(())
}

#[test]
fn stale_handles_interleave_pack_publication_and_removal() -> Result {
    let mut fixture = OdbFixture::from_script()?;
    fixture.install_pack(Database::Primary, Pack::A)?;
    let handle = open(&fixture, 8)?;
    let mut first = HandleCohort::from(&handle)?;
    let mut second = HandleCohort::from(&handle)?;
    let a = fixture.manifest.pack(Pack::A).object_ids[0];
    let b = fixture.manifest.pack(Pack::B).object_ids[0];
    first.assert_object(&a)?;

    fixture.publish(Database::Primary, Pack::B, Component::Pack)?;
    second.assert_missing(&b)?;
    fixture.publish(Database::Primary, Pack::B, Component::ReverseIndex)?;
    fixture.publish(Database::Primary, Pack::B, Component::Index)?;
    second.assert_object(&b)?;
    first.assert_object(&a)?;

    fixture.remove(Database::Primary, Pack::A, Component::Index)?;
    assert!(
        !fixture.is_valid(),
        "component-wise deletion exposes its intermediate state"
    );
    second.assert_missing(&fixture.manifest.missing_id())?;
    fixture.remove_pack(Database::Primary, Pack::A)?;
    assert!(fixture.is_valid(), "the completed removal is valid again");

    let current = open(&fixture, 8)?;
    assert_missing(&current, &a)?;
    first.assert_object(&b)?;
    Ok(())
}

#[test]
fn stale_handles_follow_multi_index_rewrites() -> Result {
    let mut fixture = OdbFixture::from_script()?;
    fixture.install_pack(Database::Primary, Pack::A)?;
    fixture.install_pack(Database::Primary, Pack::B)?;
    fixture.write_multi_index(Database::Primary, &[Pack::A, Pack::B])?;
    let handle = open(&fixture, 8)?;
    let mut first = HandleCohort::from(&handle)?;
    let mut second = HandleCohort::from(&handle)?;
    let a = fixture.manifest.pack(Pack::A).object_ids[0];
    let c = fixture.manifest.pack(Pack::C).object_ids[0];
    first.assert_object(&a)?;

    fixture.install_pack(Database::Primary, Pack::C)?;
    fixture.write_multi_index(Database::Primary, &[Pack::A, Pack::B, Pack::C])?;
    second.assert_object(&c)?;

    fixture.write_multi_index(Database::Primary, &[Pack::B, Pack::C])?;
    fixture.remove_pack(Database::Primary, Pack::A)?;
    second.assert_missing(&fixture.manifest.missing_id())?;
    let current = open(&fixture, 8)?;
    assert_missing(&current, &a)?;
    assert_object(&current, &c)?;
    Ok(())
}

#[test]
fn a_multi_index_subset_and_standalone_index_use_their_own_packs() -> Result {
    let mut fixture = OdbFixture::from_script()?;
    fixture.install_pack(Database::Primary, Pack::A)?;
    fixture.install_pack(Database::Primary, Pack::B)?;
    fixture.write_multi_index(Database::Primary, &[Pack::A])?;
    fixture.publish(Database::Alternate, Pack::A, Component::Index)?;
    fixture.publish(Database::Alternate, Pack::C, Component::Index)?;
    fixture.install_pack(Database::Alternate, Pack::B)?;
    fixture.write_multi_index(Database::Alternate, &[Pack::A, Pack::C])?;
    fixture.set_alternate(true)?;

    let handle = open(&fixture, 16)?;
    assert_object(&handle, &fixture.manifest.pack(Pack::A).object_ids[0])?;
    assert_object(&handle, &fixture.manifest.pack(Pack::B).object_ids[0])?;
    Ok(())
}

#[test]
fn alternates_can_change_while_handles_are_alive() -> Result {
    let mut fixture = OdbFixture::from_script()?;
    fixture.install_pack(Database::Alternate, Pack::C)?;
    let handle = open(&fixture, 8)?;
    let mut first = HandleCohort::from(&handle)?;
    let mut second = HandleCohort::from(&handle)?;
    let id = fixture.manifest.pack(Pack::C).object_ids[0];
    first.assert_missing(&id)?;

    fixture.set_alternate(true)?;
    second.assert_object(&id)?;

    fixture.set_alternate(false)?;
    second.assert_missing(&fixture.manifest.missing_id())?;
    let current = open(&fixture, 8)?;
    assert_missing(&current, &id)?;
    Ok(())
}

#[test]
fn malformed_index_can_be_restored_for_an_existing_handle() -> Result {
    let mut fixture = OdbFixture::from_script()?;
    fixture.install_pack(Database::Primary, Pack::A)?;
    fixture.corrupt_index(Database::Primary, Pack::A)?;
    assert!(!fixture.is_valid(), "the helper tracks the malformed component");
    let handle = open(&fixture, 4)?;
    let id = fixture.manifest.pack(Pack::A).object_ids[0];
    let mut buffer = Vec::new();
    handle
        .try_find(&id, &mut buffer)
        .expect_err("a malformed index is reported to the caller");

    fixture.publish(Database::Primary, Pack::A, Component::Index)?;
    assert!(fixture.is_valid(), "restoring the generated index makes the ODB valid");
    assert_missing(&handle, &fixture.manifest.missing_id())?;
    assert_object(&handle, &id)?;
    Ok(())
}

#[test]
fn a_missing_index_recovers_without_an_mtime_change() -> Result {
    let mut fixture = OdbFixture::from_script()?;
    fixture.install_pack(Database::Primary, Pack::A)?;
    let mut handle = open(&fixture, 4)?;
    handle.refresh_never();
    handle.store_ref().structure()?;

    let index_path = fixture.component_path(Database::Primary, Pack::A, Component::Index);
    let hidden_index_path = index_path.with_extension("hidden");
    let original_mtime = std::fs::metadata(&index_path)?.modified()?;
    let object_id = fixture.manifest.pack(Pack::A).object_ids[0];
    // Hide the index after discovery but before its first load, retaining its original timestamp.
    std::fs::rename(&index_path, &hidden_index_path)?;
    assert_missing(&handle, &object_id)?;
    std::fs::rename(&hidden_index_path, &index_path)?;
    assert_eq!(
        std::fs::metadata(&index_path)?.modified()?,
        original_mtime,
        "rediscovery must recover the same file without a timestamp change"
    );

    handle.refresh = gix_odb::store::RefreshMode::AfterAllIndicesLoaded;
    assert_object(&handle, &object_id)?;
    Ok(())
}

#[test]
fn a_pack_missing_on_first_access_is_shared_and_recovers() -> Result {
    let mut fixture = OdbFixture::from_script()?;
    fixture.install_pack(Database::Primary, Pack::A)?;
    let mut first = open(&fixture, 4)?;
    let mut second = first.clone();
    let strict = first.clone();
    first.refresh_never();
    second.refresh_never();
    assert_eq!(
        strict.packed_object_count()?,
        fixture.manifest.pack(Pack::A).object_ids.len() as u64,
        "loading the index does not require opening its pack"
    );

    let id = fixture.manifest.pack(Pack::A).object_ids[0];
    fixture.remove(Database::Primary, Pack::A, Component::Pack)?;
    assert_missing(&first, &id)?;
    assert_missing(&second, &id)?;
    assert_eq!(
        strict.store_ref().metrics().num_refreshes,
        1,
        "never-refresh handles share the missing pack state without scanning the directory"
    );

    fixture.publish(Database::Primary, Pack::A, Component::Pack)?;
    assert_missing(&strict, &fixture.manifest.missing_id())?;
    assert_object(&strict, &id)?;
    assert_object(&first, &id)?;
    assert_object(&second, &id)?;
    Ok(())
}

#[test]
fn a_loaded_index_recovers_after_its_pack_and_index_are_republished() -> Result {
    let mut fixture = OdbFixture::from_script()?;
    fixture.install_pack(Database::Primary, Pack::A)?;
    let mut stale = open(&fixture, 4)?;
    let current = stale.clone();
    stale.refresh_never();
    assert_eq!(
        current.packed_object_count()?,
        fixture.manifest.pack(Pack::A).object_ids.len() as u64,
        "the shared store loads the index before its files are replaced"
    );

    fixture.remove(Database::Primary, Pack::A, Component::Pack)?;
    let id = fixture.manifest.pack(Pack::A).object_ids[0];
    assert_missing(&stale, &id)?;
    fixture.publish(Database::Primary, Pack::A, Component::Index)?;
    fixture.publish(Database::Primary, Pack::A, Component::Pack)?;

    assert_missing(&current, &fixture.manifest.missing_id())?;
    assert_object(&current, &id)?;
    Ok(())
}

#[test]
fn slot_exhaustion_keeps_the_loaded_pack_usable() -> Result {
    let mut fixture = OdbFixture::from_script()?;
    fixture.install_pack(Database::Primary, Pack::A)?;
    let handle = open(&fixture, 1)?;
    let a = fixture.manifest.pack(Pack::A).object_ids[0];
    let b = fixture.manifest.pack(Pack::B).object_ids[0];
    assert_object(&handle, &a)?;

    fixture.install_pack(Database::Primary, Pack::B)?;
    let mut buffer = Vec::new();
    let err = handle
        .try_find(&b, &mut buffer)
        .expect_err("one slot cannot hold two indices");
    assert!(
        err.to_string().contains("slot"),
        "slot exhaustion is reported through the lookup error: {err}"
    );
    assert_object(&handle, &a)?;
    Ok(())
}

#[test]
fn integrity_verification_accepts_older_unchanged_slots() -> Result {
    let mut fixture = OdbFixture::from_script()?;
    fixture.install_pack(Database::Primary, Pack::A)?;
    fixture.install_pack(Database::Primary, Pack::B)?;
    let handle = open_with_slots(&fixture, gix_odb::store::init::Slots::Growable { initial: 2 })?;
    assert_eq!(
        handle.packed_object_count()?,
        (fixture.manifest.pack(Pack::A).object_ids.len() + fixture.manifest.pack(Pack::B).object_ids.len()) as u64,
        "both packs are present initially"
    );

    fixture.remove_pack(Database::Primary, Pack::A)?;
    fixture.install_pack(Database::Primary, Pack::C)?;
    assert_missing_once(&handle, &fixture.manifest.missing_id())?;
    let outcome =
        handle
            .store_ref()
            .verify_integrity(&mut gix_utils::progress::Discard, &|| false, Default::default())?;
    assert_eq!(
        outcome.index_statistics.len(),
        2,
        "replacing a pack in an occupied slot doesn't invalidate unchanged packs"
    );
    Ok(())
}

#[test]
fn failed_initial_scan_stays_visible_until_initialization_succeeds() -> gix_error::TestResult {
    let mut fixture = OdbFixture::from_script()?;
    fixture.install_pack(Database::Primary, Pack::A)?;
    fixture.install_pack(Database::Primary, Pack::B)?;
    let mut handle = open(&fixture, 1)?;
    handle.refresh_never();
    let missing_id = fixture.manifest.missing_id();
    let mut buffer = Vec::new();

    for _ in 0..2 {
        for error in [
            handle.store_ref().structure().err(),
            handle.store_ref().iter().err(),
            handle.try_find(&missing_id, &mut buffer).err(),
        ] {
            let error =
                error.expect("an incomplete catalog cannot report a successful structure, iteration, or lookup");
            assert!(
                error.to_string().contains("slot"),
                "slot exhaustion remains visible: {error}"
            );
        }
    }

    fixture.remove_pack(Database::Primary, Pack::B)?;
    assert_object(&handle, &fixture.manifest.pack(Pack::A).object_ids[0])?;
    assert_eq!(
        handle.store_ref().iter()?.count(),
        fixture.manifest.pack(Pack::A).object_ids.len(),
        "initialization succeeds once all remaining indices fit"
    );
    assert!(
        !handle.store_ref().structure()?.is_empty(),
        "the successful catalog describes its files"
    );
    Ok(())
}

#[test]
fn refresh_after_duration_is_shared_by_handles_until_the_deadline() -> Result {
    use std::{
        sync::{Arc, Mutex},
        time::{Duration, Instant},
    };

    let mut fixture = OdbFixture::from_script()?;
    let now = Arc::new(Mutex::new(Instant::now()));
    let debug = gix_odb::store::init::debug::Options::new(|_| {}).with_clock({
        let now = Arc::clone(&now);
        move || *now.lock().expect("the test clock isn't poisoned")
    });
    let mut first = gix_odb::at_opts(
        fixture.objects_dir(Database::Primary),
        fixture.manifest.object_hash,
        Vec::new(),
        gix_odb::store::init::Options {
            slots: gix_odb::store::init::Slots::Growable { initial: 1 },
            debug: Some(debug),
            ..Default::default()
        },
    )?;
    let refresh_after = Duration::from_secs(1);
    first.refresh = gix_odb::store::RefreshMode::AfterDuration(refresh_after);
    let second = first.clone();
    let id = fixture.manifest.pack(Pack::A).object_ids[0];

    assert_eq!(
        first.packed_object_count()?,
        0,
        "the empty store initializes without packed objects"
    );
    assert_eq!(
        first.store_ref().metrics().num_refreshes,
        1,
        "initialization scans the shared store once"
    );
    fixture.install_pack(Database::Primary, Pack::A)?;
    assert_object(&second, &id)?;
    assert_eq!(
        first.store_ref().metrics().num_refreshes,
        2,
        "initialization leaves the first miss-triggered refresh available to discover published objects"
    );
    assert_missing(&first, &fixture.manifest.missing_id())?;
    assert_eq!(
        first.store_ref().metrics().num_refreshes,
        2,
        "the other handle shares the freshness window established by the refresh"
    );
    fixture.install_pack(Database::Primary, Pack::B)?;
    let newly_published = fixture.manifest.pack(Pack::B).object_ids[0];
    assert_missing(&second, &newly_published)?;
    first.store_ref().mark_disk_state_stale();
    assert_object(&second, &newly_published)?;
    assert_eq!(
        first.store_ref().metrics().num_refreshes,
        3,
        "marking a known mutation stale makes the next lookup refresh without performing eager I/O"
    );

    {
        let mut now = now.lock().expect("the test clock isn't poisoned");
        *now += refresh_after;
    }
    assert_missing(&second, &fixture.manifest.missing_id())?;
    assert_eq!(
        first.store_ref().metrics().num_refreshes,
        4,
        "the first handle to miss at the deadline refreshes the shared store"
    );
    Ok(())
}

#[test]
fn newly_published_packs_bypass_the_refresh_deadline() -> Result {
    use std::time::Duration;

    let mut fixture = OdbFixture::from_script()?;
    let mut handle = open(&fixture, 1)?;
    handle.refresh = gix_odb::store::RefreshMode::AfterDuration(Duration::MAX);
    let missing_id = fixture.manifest.missing_id();
    assert_missing(&handle, &missing_id)?;
    let mut publisher = handle.clone();
    publisher.refresh = gix_odb::store::RefreshMode::AfterAllIndicesLoaded;
    let id = fixture.manifest.pack(Pack::A).object_ids[0];

    fixture.install_pack(Database::Primary, Pack::A)?;
    assert_object(&publisher, &id)?;
    assert_object(&handle, &id)?;
    Ok(())
}

#[test]
fn a_failed_refresh_does_not_renew_the_freshness_window() -> Result {
    use std::{
        sync::{Arc, Mutex},
        time::{Duration, Instant},
    };

    let mut fixture = OdbFixture::from_script()?;
    let now = Arc::new(Mutex::new(Instant::now()));
    let debug = gix_odb::store::init::debug::Options::new(|_| {}).with_clock({
        let now = Arc::clone(&now);
        move || *now.lock().expect("the test clock isn't poisoned")
    });
    let mut handle = gix_odb::at_opts(
        fixture.objects_dir(Database::Primary),
        fixture.manifest.object_hash,
        Vec::new(),
        gix_odb::store::init::Options {
            slots: gix_odb::store::init::Slots::Limit(1),
            debug: Some(debug),
            ..Default::default()
        },
    )?;
    let refresh_after = Duration::from_secs(1);
    handle.refresh = gix_odb::store::RefreshMode::AfterDuration(refresh_after);
    assert_eq!(
        handle.packed_object_count()?,
        0,
        "the empty store initializes without packed objects"
    );

    fixture.install_pack(Database::Primary, Pack::A)?;
    fixture.install_pack(Database::Primary, Pack::B)?;
    let mut buffer = Vec::new();
    handle
        .try_find(&fixture.manifest.missing_id(), &mut buffer)
        .expect_err("one slot cannot hold both newly discovered indices");
    assert_eq!(
        handle.store_ref().metrics().num_refreshes,
        2,
        "the failed refresh is attempted once"
    );

    fixture.remove_pack(Database::Primary, Pack::B)?;
    assert_object(&handle, &fixture.manifest.pack(Pack::A).object_ids[0])?;
    assert_eq!(
        handle.store_ref().metrics().num_refreshes,
        3,
        "the next lookup retries because failure did not renew freshness"
    );
    Ok(())
}

#[test]
fn a_missing_known_pack_bypasses_the_refresh_deadline() -> Result {
    use std::time::Duration;

    let mut fixture = OdbFixture::from_script()?;
    fixture.install_pack(Database::Primary, Pack::A)?;
    let mut handle = open(&fixture, 1)?;
    handle.refresh = gix_odb::store::RefreshMode::AfterDuration(Duration::MAX);
    let id = fixture.manifest.pack(Pack::A).object_ids[0];
    let missing_id = fixture.manifest.missing_id();
    assert_eq!(
        handle.packed_object_count()?,
        fixture.manifest.pack(Pack::A).object_ids.len() as u64,
        "the original index is loaded"
    );
    assert_missing(&handle, &missing_id)?;
    let metrics = handle.store_ref().metrics();
    assert_eq!(
        metrics.num_refreshes, 2,
        "a post-initialization refresh starts the cooldown"
    );
    assert_eq!(metrics.open_reachable_packs, 0, "the original pack remains unopened");

    // Model repacking by publishing the same objects at a new pack path without updating the handle.
    let original = fixture.component_path(Database::Primary, Pack::A, Component::Pack);
    let replacement = original.with_file_name("pack-replacement");
    std::fs::copy(original.with_extension("idx"), replacement.with_extension("idx"))?;
    std::fs::rename(original, replacement.with_extension("pack"))?;

    assert_missing(&handle, &missing_id)?;
    assert_eq!(
        handle.store_ref().metrics().num_refreshes,
        2,
        "an ordinary miss still honors the active cooldown"
    );
    assert_object(&handle, &id)?;
    assert_eq!(
        handle.store_ref().metrics().num_refreshes,
        3,
        "the missing known pack triggers a refresh that finds its replacement during the cooldown"
    );
    Ok(())
}

#[test]
fn a_midx_rewrite_does_not_require_a_spare_slot() -> Result {
    let mut fixture = OdbFixture::from_script()?;
    fixture.install_pack(Database::Primary, Pack::A)?;
    fixture.write_multi_index(Database::Primary, &[Pack::A])?;
    let handle = open(&fixture, 1)?;
    let id = fixture.manifest.pack(Pack::A).object_ids[0];
    assert_object(&handle, &id)?;

    fixture.write_multi_index(Database::Primary, &[Pack::A])?;
    assert_missing(&handle, &fixture.manifest.missing_id())?;
    assert_object(&handle, &id)?;
    assert_eq!(
        handle.store_ref().metrics().known_reachable_indices,
        1,
        "rewriting the only reachable index stays within the configured limit"
    );
    Ok(())
}

#[test]
fn slot_exhaustion_during_midx_rewrite_keeps_the_loaded_pack_usable() -> Result {
    let mut fixture = OdbFixture::from_script()?;
    fixture.install_pack(Database::Primary, Pack::A)?;
    let handle = open(&fixture, 1)?;
    let a = fixture.manifest.pack(Pack::A).object_ids[0];
    let b = fixture.manifest.pack(Pack::B).object_ids[9];
    assert_missing(&handle, &fixture.manifest.missing_id())?;

    fixture.install_pack(Database::Primary, Pack::B)?;
    fixture.write_multi_index(Database::Primary, &[Pack::A])?;
    let err = handle
        .try_header(&b)
        .expect_err("one slot cannot hold the MIDX and the remaining standalone index");
    assert!(
        err.to_string().contains("slot"),
        "slot exhaustion is reported through the header lookup error: {err}"
    );
    assert_object(&handle, &a)?;
    Ok(())
}

#[test]
fn a_multi_index_can_replace_a_standalone_index_in_the_same_slot() -> Result {
    let mut fixture = OdbFixture::from_script()?;
    fixture.install_pack(Database::Primary, Pack::A)?;
    let handle = open(&fixture, 1)?;
    let id = fixture.manifest.pack(Pack::A).object_ids[0];
    assert_eq!(
        handle.packed_object_count()?,
        fixture.manifest.pack(Pack::A).object_ids.len() as u64,
        "the standalone index is loaded without opening its pack"
    );

    fixture.remove(Database::Primary, Pack::A, Component::Pack)?;
    fixture.write_multi_index(Database::Primary, &[Pack::A])?;
    assert_missing(&handle, &id)?;

    fixture.publish(Database::Primary, Pack::A, Component::Pack)?;
    assert_object(&handle, &id)?;
    Ok(())
}

#[test]
fn copied_stores_preserve_slot_growth_policy() -> Result {
    use gix_odb::store::init::Slots;

    for slots in [
        Slots::Growable { initial: 0 },
        Slots::Growable { initial: 1 },
        Slots::AsNeededByDiskState {
            multiplier: 1.0,
            minimum: 0,
        },
        Slots::Limit(0),
        Slots::Limit(1),
    ] {
        let mut fixture = OdbFixture::from_script()?;
        let source = open_with_slots(&fixture, slots)?;
        let copy = std::sync::Arc::new(gix_odb::Store::try_from(source.store_ref())?).to_cache_arc();
        let converted = source.into_arc()?;
        for (pack_index, pack) in [Pack::A, Pack::B].into_iter().enumerate() {
            fixture.install_pack(Database::Primary, pack)?;
            let object_id = fixture.manifest.pack(pack).object_ids[0];
            for handle in [&copy, &converted] {
                let mut buffer = Vec::new();
                let result = handle.try_find(&object_id, &mut buffer);
                if matches!(slots, Slots::Limit(limit) if pack_index >= usize::from(limit)) {
                    let err = result.expect_err("copying preserves an explicit slot limit");
                    assert!(
                        err.to_string().contains("slot"),
                        "the limit causes slot exhaustion: {err}"
                    );
                } else {
                    assert!(result?.is_some(), "a copied {slots:?} store can discover the new pack");
                }
            }
        }
    }
    Ok(())
}

#[test]
fn growable_slots_expand_without_invalidating_existing_handles() -> Result {
    let mut fixture = OdbFixture::from_script()?;
    let handle = open_with_slots(&fixture, gix_odb::store::init::Slots::Growable { initial: 1 })?;
    let mut first = HandleCohort::from(&handle)?;
    let mut second = HandleCohort::from(&handle)?;
    let mut stable = handle.clone();
    stable.prevent_pack_unload();
    assert_eq!(
        handle.store_ref().metrics().num_refreshes,
        0,
        "opening a growable store does not scan the pack directory"
    );

    fixture.install_pack(Database::Primary, Pack::A)?;
    let a = fixture.manifest.pack(Pack::A).object_ids[0];
    first.assert_object(&a)?;
    let mut buffer = Vec::new();
    let location = gix_odb::pack::Find::location_by_oid(&stable, &a, &mut buffer)?
        .expect("the stable handle locates the first pack");

    fixture.install_pack(Database::Primary, Pack::B)?;
    fixture.install_pack(Database::Primary, Pack::C)?;
    let b = fixture.manifest.pack(Pack::B).object_ids[0];
    let c = fixture.manifest.pack(Pack::C).object_ids[0];
    second.assert_object(&c)?;
    first.assert_object(&b)?;
    assert_object(&stable, &a)?;
    assert!(
        gix_odb::pack::Find::entry_by_location(&stable, &location).is_some(),
        "growing the slot map preserves stable pack locations"
    );
    assert_eq!(
        handle.store_ref().metrics().known_reachable_indices,
        3,
        "all standalone indices are represented after growth"
    );
    Ok(())
}

#[test]
fn making_a_stale_handle_stable_discards_invalid_pack_ids() -> Result {
    let mut fixture = OdbFixture::from_script()?;
    fixture.install_pack(Database::Primary, Pack::A)?;
    let current = open(&fixture, 1)?;
    let id = fixture.manifest.pack(Pack::A).object_ids[0];
    assert_object(&current, &id)?;
    let mut stable = current.clone();

    fixture.write_multi_index(Database::Primary, &[Pack::A])?;
    assert_missing(&current, &fixture.manifest.missing_id())?;

    stable.prevent_pack_unload();
    let mut buffer = Vec::new();
    let location = gix_odb::pack::Find::location_by_oid(&stable, &id, &mut buffer)?
        .expect("the stable handle locates the object through the current MIDX");
    assert!(
        gix_odb::pack::Find::location_by_oid(&stable, &fixture.manifest.pack(Pack::C).object_ids[0], &mut buffer)?
            .is_none(),
        "a miss may refresh the stable handle without invalidating its location"
    );
    assert!(
        gix_odb::pack::Find::entry_by_location(&stable, &location).is_some(),
        "the location obtained after stability was enabled remains valid"
    );
    Ok(())
}

#[test]
fn a_midx_rewrite_does_not_reuse_a_stable_standalone_pack_id() -> Result {
    let mut fixture = OdbFixture::from_script()?;
    fixture.install_pack(Database::Primary, Pack::A)?;
    fixture.install_pack(Database::Primary, Pack::B)?;
    fixture.write_multi_index(Database::Primary, &[Pack::A])?;
    let mut stable = open(&fixture, 2)?;
    stable.prevent_pack_unload();
    let mut buffer = Vec::new();
    let b = fixture.manifest.pack(Pack::B).object_ids[0];
    let location = gix_odb::pack::Find::location_by_oid(&stable, &b, &mut buffer)?
        .expect("the standalone pack is available before the MIDX absorbs it");

    fixture.write_multi_index(Database::Primary, &[Pack::A, Pack::B])?;
    assert!(
        gix_odb::pack::Find::location_by_oid(&stable, &fixture.manifest.pack(Pack::C).object_ids[0], &mut buffer)?
            .is_none(),
        "the missing object remains absent after the rewrite"
    );
    assert!(
        gix_odb::pack::Find::entry_by_location(&stable, &location).is_some(),
        "the standalone pack ID remains mapped after the failed rewrite"
    );
    Ok(())
}

#[test]
fn pack_generation_copies_entries_retained_by_the_counting_clone() -> Result {
    use gix_pack::data::output::{count::objects, entry};
    use gix_parallel::Finalize as _;
    use gix_utils::progress::Discard;

    for use_multi_index in [false, true] {
        let mut fixture = OdbFixture::from_script()?;
        fixture.install_pack(Database::Primary, Pack::A)?;
        if use_multi_index {
            fixture.write_multi_index(Database::Primary, &[Pack::A])?;
        }
        let store = std::sync::Arc::new(gix_odb::Store::at_opts(
            fixture.objects_dir(Database::Primary),
            fixture.manifest.object_hash,
            &mut std::iter::empty(),
            gix_odb::store::init::Options {
                use_multi_pack_index: use_multi_index,
                ..Default::default()
            },
        )?);
        let mut writer = store.to_cache_arc();
        writer.prevent_pack_unload();
        let object_id = fixture.manifest.pack(Pack::A).object_ids[0];
        let (counts, _) = objects(
            writer.clone(),
            Box::new(std::iter::once(Ok(object_id))),
            &Discard,
            &|| false,
            objects::Options {
                thread_limit: Some(1),
                ..Default::default()
            },
        )?;

        fixture.remove_pack(Database::Primary, Pack::A)?;
        if use_multi_index {
            fixture.remove_multi_index(Database::Primary)?;
        }
        let mut buffer = Vec::new();
        assert!(
            writer.try_find(&fixture.manifest.missing_id(), &mut buffer)?.is_none(),
            "a miss refreshes the writer after maintenance"
        );
        assert!(
            writer.try_find(&object_id, &mut buffer)?.is_none(),
            "the source object is no longer visible to normal lookups"
        );

        let mut entries = entry::iter_from_counts(
            counts,
            writer,
            Box::new(Discard),
            entry::iter_from_counts::Options {
                thread_limit: Some(1),
                ..Default::default()
            },
        )?;
        for chunk in entries.by_ref() {
            chunk?;
        }
        assert_eq!(
            entries.finalize()?.objects_copied_from_pack,
            1,
            "the writer copies the entry from the pack retained by the counting clone: multi={use_multi_index}"
        );
    }
    Ok(())
}

#[test]
fn independent_stable_handles_resolve_live_pack_locations() -> Result {
    use gix_pack::Find;

    let fixture = gix_testtools::scripted_fixture_read_only("make_repo_multi_index.sh")?;
    let objects_dir = fixture.join(".git/objects");
    let index = gix_pack::multi_index::File::at(objects_dir.join("pack/multi-pack-index"))?;
    let object_id = index.oid_at_index(0);
    for use_multi_pack_index in [false, true] {
        let store = std::sync::Arc::new(gix_odb::Store::at_opts(
            objects_dir.clone(),
            index.object_hash(),
            &mut std::iter::empty(),
            gix_odb::store::init::Options {
                use_multi_pack_index,
                ..Default::default()
            },
        )?);
        let mut consumer = store.to_handle_arc();
        consumer.prevent_pack_unload();
        assert!(
            consumer.packed_object_count()? > 0,
            "the consumer loads the index before another handle maps the pack"
        );

        let mut producer = store.to_handle_arc();
        producer.prevent_pack_unload();
        let location = producer
            .location_by_oid(object_id, &mut Vec::new())?
            .expect("the fixture object is packed");
        assert!(
            consumer.entry_by_location(&location).is_some(),
            "the consumer reads entries from the pack mapped by the producer: multi={use_multi_pack_index}"
        );
        assert!(
            consumer
                .pack_offsets_and_oid(location.pack_id)?
                .expect("the shared index is available")
                .contains(&(location.pack_offset, object_id.to_owned())),
            "the consumer resolves offsets through the shared index: multi={use_multi_pack_index}"
        );
    }
    Ok(())
}

#[test]
fn a_stable_location_keeps_a_deleted_midx_pack_available_across_refresh() -> Result {
    let mut fixture = OdbFixture::from_script()?;
    fixture.publish(Database::Primary, Pack::A, Component::Pack)?;
    fixture.publish(Database::Primary, Pack::A, Component::Index)?;
    fixture.write_multi_index(Database::Primary, &[Pack::A])?;
    let mut stable = open(&fixture, 16)?;
    stable.prevent_pack_unload();
    let mut buffer = Vec::new();
    let id = fixture.manifest.pack(Pack::A).object_ids[0];
    let location = gix_odb::pack::Find::location_by_oid(&stable, &id, &mut buffer)?
        .expect("the stable handle locates the object through the MIDX");

    fixture.remove(Database::Primary, Pack::A, Component::Pack)?;
    assert!(
        gix_odb::pack::Find::location_by_oid(&stable, &fixture.manifest.pack(Pack::C).object_ids[0], &mut buffer)?
            .is_none(),
        "a lookup miss refreshes the stable handle after the pack was deleted"
    );

    assert!(
        gix_odb::pack::Find::entry_by_location(&stable, &location).is_some(),
        "the deleted pack remains available by its previously returned location"
    );
    Ok(())
}

#[test]
fn iteration_objects_are_readable_after_an_unchanged_index_gets_its_pack_back() -> Result {
    let mut fixture = OdbFixture::from_script()?;
    fixture.install_pack(Database::Primary, Pack::A)?;
    let current = open(&fixture, 4)?;
    let mut stale = current.clone();
    stale.refresh_never();
    assert_eq!(
        current.packed_object_count()?,
        fixture.manifest.pack(Pack::A).object_ids.len() as u64,
        "the shared store loads the index before its pack disappears"
    );

    fixture.remove(Database::Primary, Pack::A, Component::Pack)?;
    let id = fixture.manifest.pack(Pack::A).object_ids[0];
    assert_missing(&stale, &id)?;
    fixture.publish(Database::Primary, Pack::A, Component::Pack)?;

    for id in current.iter()? {
        assert_object(&current, &id?)?;
    }
    Ok(())
}

#[test]
fn a_multi_index_with_a_missing_pack_does_not_refresh_forever() -> Result {
    let mut fixture = OdbFixture::from_script()?;
    fixture.publish(Database::Primary, Pack::A, Component::Index)?;
    fixture.install_pack(Database::Primary, Pack::B)?;
    fixture.write_multi_index(Database::Primary, &[Pack::A, Pack::B])?;
    let handle = open(&fixture, 4)?;

    assert_missing(&handle, &fixture.manifest.pack(Pack::A).object_ids[0])?;
    assert_object(&handle, &fixture.manifest.pack(Pack::B).object_ids[0])?;
    Ok(())
}

#[test]
fn disk_sized_slots_can_grow_beyond_the_opening_estimate() -> Result {
    let mut fixture = OdbFixture::from_script()?;
    let handle = open_with_slots(
        &fixture,
        gix_odb::store::init::Slots::AsNeededByDiskState {
            multiplier: 1.0,
            minimum: 1,
        },
    )?;

    fixture.install_pack(Database::Primary, Pack::A)?;
    fixture.install_pack(Database::Primary, Pack::B)?;
    assert_object(&handle, &fixture.manifest.pack(Pack::B).object_ids[0])?;
    assert_eq!(
        handle.store_ref().metrics().known_reachable_indices,
        2,
        "a disk-sized store grows when later maintenance adds more indices than estimated"
    );
    Ok(())
}
