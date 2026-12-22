use std::{
    ops::Deref,
    sync::{Arc, atomic::Ordering},
};

use gix_error::{Message, OptionExt, Result, ResultExt, bail, not_found};
use gix_pack::cache::DecodeEntry;

use crate::store::{
    handle::{self, IntraPackLookup},
    load_index,
    types::IndexAndPacks,
};

#[derive(Copy, Clone)]
pub(crate) struct DeltaBaseRecursion<'a> {
    pub depth: usize,
    pub original_id: &'a gix_hash::oid,
}

impl<'a> DeltaBaseRecursion<'a> {
    pub fn new(id: &'a gix_hash::oid) -> Self {
        Self {
            original_id: id,
            depth: 0,
        }
    }
    pub fn inc_depth(mut self) -> Self {
        self.depth += 1;
        self
    }
}

/// The raised error's [metadata](gix_error::Error::metadata()) `max_depth` (unsigned) and `object_id` (hex text) identify
/// the recursion limit and original object.
pub(super) fn delta_base_recursion_limit_error(max_depth: usize, object_id: &gix_hash::oid) -> Message {
    Message::new("Reached recursion limit while resolving ref delta bases")
        .with("max_depth", max_depth)
        .with("object_id", object_id.to_string())
}

/// The raised error's [metadata](gix_error::Error::metadata()) `base_id` and `object_id` (hex text) identify the delta
/// base and object being resolved.
pub(super) fn delta_base_lookup_error(base_id: &gix_hash::oid, object_id: &gix_hash::oid) -> Message {
    Message::new("Could not resolve delta base object")
        .with("base_id", base_id.to_string())
        .with("object_id", object_id.to_string())
}

impl super::Store {
    /// Resolve `pack_id` in the shared catalog when a handle's local and retained lookups miss.
    ///
    /// Search only slots reachable from the captured catalog, skipping slots with a newer generation.
    /// `use_pack` borrows the already-loaded pack and its matching index from the same pinned bundle,
    /// so they stay paired even if maintenance replaces the slot. Return `None` if the pair is
    /// unavailable, without loading files or refreshing the catalog.
    fn with_live_pack<T>(
        &self,
        pack_id: gix_pack::data::Id,
        use_pack: impl FnOnce(IntraPackLookup<'_>, &Arc<gix_pack::data::File>) -> T,
    ) -> Option<T> {
        let catalog = self.state.catalog.load();
        for &slot_id in &catalog.index.slot_indices {
            let slot = &catalog.slots[slot_id];
            // Pin the bundle before checking whether the slot was reused.
            let files = slot.files.load();
            if slot.generation.load(Ordering::SeqCst) > catalog.index.generation {
                continue;
            }
            match files.as_ref() {
                Some(IndexAndPacks::Index(bundle)) => {
                    if let Some(pack) = bundle.data.loaded().filter(|pack| pack.id == pack_id) {
                        return Some(use_pack(IntraPackLookup::Single(bundle.index.loaded()?), pack));
                    }
                }
                Some(IndexAndPacks::MultiIndex(bundle)) => {
                    if let Some((pack_index, pack)) = bundle.data.iter().enumerate().find_map(|(index, file)| {
                        file.loaded()
                            .filter(|pack| pack.id == pack_id)
                            .map(|pack| (index, pack))
                    }) {
                        let index = IntraPackLookup::Multi {
                            index: bundle.multi_index.loaded()?,
                            required_pack_index: pack_index as gix_pack::multi_index::PackIndex,
                        };
                        return Some(use_pack(index, pack));
                    }
                }
                None => {}
            }
        }
        None
    }
}

impl<S> super::Handle<S>
where
    S: Deref<Target = super::Store> + Clone,
{
    fn retain_pack(
        &self,
        index: &handle::IndexLookup,
        pack_index: Option<gix_pack::multi_index::PackIndex>,
        pack: Arc<gix_pack::data::File>,
    ) {
        let mut retained = self.retained_indices.lock();
        if let Some(known) = retained.iter_mut().find(|known| known.same_index(index)) {
            known.set_pack(pack_index, pack);
        } else {
            retained.push(index.clone());
        }
    }

    /// Delta resolution failures include [metadata](gix_error::Error::metadata()) `object_id` and `base_id` (hex text).
    /// Recursion limits include `object_id` (hex text) and `max_depth` (unsigned).
    fn try_find_cached_inner<'a, 'b>(
        &'b self,
        mut id: &'b gix_hash::oid,
        buffer: &'a mut Vec<u8>,
        inflate: &mut gix_zlib::Inflate,
        pack_cache: &mut dyn DecodeEntry,
        snapshot: &mut load_index::Snapshot,
        recursion: Option<DeltaBaseRecursion<'_>>,
    ) -> Result<Option<(gix_object::Data<'a>, Option<gix_pack::data::entry::Location>)>> {
        if let Some(r) = recursion {
            if r.depth >= self.max_recursion_depth {
                bail!(delta_base_recursion_limit_error(
                    self.max_recursion_depth,
                    r.original_id
                ));
            }
        } else if !self.ignore_replacements
            && let Ok(pos) = self
                .store
                .state
                .replacements
                .binary_search_by(|(map_this, _)| map_this.as_ref().cmp(id))
        {
            id = self.store.state.replacements[pos].1.as_ref();
        }

        let mut skip_loose = false;
        'outer: loop {
            let check_loose = !std::mem::take(&mut skip_loose);
            {
                let marker = snapshot.marker;
                'indices: for (mut idx, index) in snapshot.indices.iter_mut().enumerate() {
                    if let Some(handle::index_lookup::Outcome {
                        object_index:
                            handle::IndexForObjectInPack {
                                pack_index,
                                pack_offset,
                            },
                        index_file,
                        pack: possibly_pack,
                        pack_id_to_index,
                        retained,
                        slot,
                        slot_id,
                    }) = index.lookup(id)?
                    {
                        let pack_arc = match possibly_pack {
                            Some(pack) => pack,
                            None => match self
                                .store
                                .load_pack(slot, slot_id, pack_index, &index_file, marker)
                                .or_error()?
                            {
                                Some(pack) => {
                                    if let (Some(pack_ids), Some(pack_index)) = (pack_id_to_index, pack_index) {
                                        pack_ids.insert(pack.id, pack_index);
                                    }
                                    *possibly_pack = Some(pack);
                                    possibly_pack.as_mut().expect("just put it in")
                                }
                                None => {
                                    // The pack wasn't available anymore so we are supposed to try another round with a fresh index
                                    match self.store.load_one_index(self.index_ctx(marker).force_refresh())? {
                                        Some(new_snapshot) => {
                                            *snapshot = new_snapshot;
                                            self.clear_cache();
                                            continue 'outer;
                                        }
                                        None => continue 'indices,
                                    }
                                }
                            },
                        };
                        let pack = pack_arc.as_ref();
                        let pack_id = pack.id;
                        let object_hash = pack.object_hash();
                        let entry = pack.entry(pack_offset)?;
                        let header_size = entry.header_size();
                        let res = pack.decode_entry(
                            entry,
                            buffer,
                            inflate,
                            &|id, _out| {
                                index_file
                                    .pack_offset_by_id(id)?
                                    .map(|pack_offset| {
                                        pack.entry(pack_offset)
                                            .map(gix_pack::data::decode::entry::ResolvedBase::InPack)
                                    })
                                    .transpose()
                            },
                            pack_cache,
                        );
                        if matches!(self.token.as_ref(), Some(handle::Mode::KeepDeletedPacksAvailable)) && !*retained {
                            *retained = true;
                            let pack = Arc::clone(pack_arc);
                            self.retain_pack(index, pack_index, pack);
                        }
                        let res = match res {
                            Ok(r) => Ok((
                                gix_object::Data {
                                    kind: r.kind,
                                    object_hash,
                                    data: buffer.as_slice(),
                                },
                                Some(gix_pack::data::entry::Location {
                                    pack_id,
                                    pack_offset,
                                    entry_size: r.compressed_size + header_size,
                                }),
                            )),
                            Err(err) => {
                                let Some(base_id) = err
                                    .downcast_any_ref::<gix_pack::data::decode::DeltaBaseUnresolved>()
                                    .map(|err| err.0)
                                else {
                                    return Err(err);
                                };
                                // Only with multi-pack indices it's allowed to jump to refer to other packs within this
                                // multi-pack. Otherwise this would constitute a thin pack which is only allowed in transit.
                                // However, if we somehow end up with that, we will resolve it safely, even though we could
                                // avoid handling this case and error instead.

                                // Since this is a special case, we just allocate here to make it work. It's an actual delta-ref object
                                // which is sent by some servers that points to an object outside of the pack we are looking
                                // at right now. With the complexities of loading packs, we go into recursion here. Git itself
                                // doesn't do a cycle check, and we won't either but limit the recursive depth.
                                // The whole ordeal isn't as efficient as it could be due to memory allocation and
                                // later mem-copying when trying again.
                                let mut buf = Vec::new();
                                let context = || delta_base_lookup_error(&base_id, id);
                                let obj_kind = self
                                    .try_find_cached_inner(
                                        &base_id,
                                        &mut buf,
                                        inflate,
                                        pack_cache,
                                        snapshot,
                                        recursion
                                            .map(DeltaBaseRecursion::inc_depth)
                                            .or_else(|| DeltaBaseRecursion::new(id).into()),
                                    )
                                    .or_raise(context)?
                                    .ok_or_raise(|| {
                                        not_found("Could not resolve delta base object: delta base object is missing")
                                            .with("base_id", base_id.to_string())
                                            .with("object_id", id.to_string())
                                    })?
                                    .0
                                    .kind;
                                // A refreshed snapshot may reuse slots; retry through normal pack loading.
                                if snapshot.store_state_changed_since(marker) {
                                    continue 'outer;
                                }
                                // Base lookup can reorder indices; keep the original pack and delta representation.
                                idx = match snapshot.indices.iter().position(|index| index.slot_id == slot_id) {
                                    Some(idx) => idx,
                                    None => continue 'outer,
                                };
                                let Some(handle::index_lookup::Outcome {
                                    index_file,
                                    pack: Some(pack),
                                    ..
                                }) = snapshot.indices[idx].lookup(id)?
                                else {
                                    continue 'outer;
                                };
                                let entry = pack.entry(pack_offset)?;
                                let header_size = entry.header_size();
                                pack.decode_entry(
                                    entry,
                                    buffer,
                                    inflate,
                                    &|id, out| match index_file.pack_offset_by_id(id)? {
                                        Some(pack_offset) => pack
                                            .entry(pack_offset)
                                            .map(gix_pack::data::decode::entry::ResolvedBase::InPack)
                                            .map(Some),
                                        None => Ok((id == base_id).then(|| {
                                            out.resize(buf.len(), 0);
                                            out.copy_from_slice(buf.as_slice());
                                            gix_pack::data::decode::entry::ResolvedBase::OutOfPack {
                                                kind: obj_kind,
                                                end: out.len(),
                                            }
                                        })),
                                    },
                                    pack_cache,
                                )
                                .map(move |r| {
                                    (
                                        gix_object::Data {
                                            kind: r.kind,
                                            object_hash: pack.object_hash(),
                                            data: buffer.as_slice(),
                                        },
                                        Some(gix_pack::data::entry::Location {
                                            pack_id: pack.id,
                                            pack_offset,
                                            entry_size: r.compressed_size + header_size,
                                        }),
                                    )
                                })
                            }
                        }?;

                        snapshot.move_to_front(idx);
                        return Ok(Some(res));
                    }
                }
            }

            if check_loose {
                // TODO: remove this double-lookup once the borrow checker allows it.
                if let Some(lodb) = snapshot.index.loose_dbs.iter().find(|lodb| lodb.contains(id)) {
                    return lodb.try_find(id, buffer).map(|obj| obj.map(|obj| (obj, None)));
                }
            }

            match self.store.load_one_index(self.index_ctx(snapshot.marker))? {
                Some(new_snapshot) => {
                    skip_loose = snapshot.has_same_catalog(&new_snapshot);
                    *snapshot = new_snapshot;
                    self.clear_cache();
                }
                None => return Ok(None),
            }
        }
    }

    pub(crate) fn clear_cache(&self) {
        self.packed_object_count.borrow_mut().take();
    }

    /// Check whether `id` is present to avoid a redundant write, without triggering a pack refresh.
    /// This can still initialize the store and load known indices. Index-load and pack-location
    /// errors may result in `false`, allowing a redundant loose write.
    pub fn contains_for_write(&self, id: &gix_hash::oid) -> bool {
        self.contains_with_refresh_mode(id, super::RefreshMode::Never, true)
            .unwrap_or(false)
    }

    fn contains_with_refresh_mode(
        &self,
        id: &gix_hash::oid,
        refresh_mode: super::RefreshMode,
        ignore_index_errors: bool,
    ) -> Result<bool> {
        let mut snapshot = self.snapshot.borrow_mut();
        let mut skip_loose = false;
        loop {
            let check_loose = !std::mem::take(&mut skip_loose);
            for (idx, index) in snapshot.indices.iter().enumerate() {
                let contains = match index.contains(id) {
                    Ok(contains) => contains,
                    Err(_) if ignore_index_errors => false,
                    Err(err) => return Err(err),
                };
                if contains {
                    snapshot.move_to_front(idx);
                    return Ok(true);
                }
            }

            if check_loose && snapshot.index.loose_dbs.iter().any(|lodb| lodb.contains(id)) {
                return Ok(true);
            }

            match self.store.load_one_index(super::IndexCtx {
                refresh_mode,
                ..self.index_ctx(snapshot.marker)
            }) {
                Ok(Some(new_snapshot)) => {
                    skip_loose = snapshot.has_same_catalog(&new_snapshot);
                    *snapshot = new_snapshot;
                    self.clear_cache();
                }
                Ok(None) => return Ok(false), // nothing more to load, or our refresh mode doesn't allow disk refreshes
                Err(_) if ignore_index_errors => return Ok(false),
                Err(err) => return Err(err),
            }
        }
    }
}

impl<S> gix_pack::Find for super::Handle<S>
where
    S: Deref<Target = super::Store> + Clone,
{
    fn contains(&self, id: &gix_hash::oid) -> Result<bool> {
        self.contains_with_refresh_mode(id, self.refresh, false)
    }

    fn try_find_cached<'a>(
        &self,
        id: &gix_hash::oid,
        buffer: &'a mut Vec<u8>,
        pack_cache: &mut dyn DecodeEntry,
    ) -> Result<Option<(gix_object::Data<'a>, Option<gix_pack::data::entry::Location>)>> {
        let mut snapshot = self.snapshot.borrow_mut();
        let mut inflate = self.inflate.borrow_mut();
        self.try_find_cached_inner(id, buffer, &mut inflate, pack_cache, &mut snapshot, None)
    }

    fn location_by_oid(
        &self,
        id: &gix_hash::oid,
        buf: &mut Vec<u8>,
    ) -> Result<Option<gix_pack::data::entry::Location>> {
        assert!(
            matches!(self.token.as_ref(), Some(handle::Mode::KeepDeletedPacksAvailable)),
            "BUG: handle must be configured to `prevent_pack_unload()` before using this method"
        );

        assert!(
            self.store_ref().state.replacements.is_empty() || self.ignore_replacements,
            "Everything related to packing must not use replacements. These are not used here, but it should be turned off for good measure."
        );

        let mut snapshot = self.snapshot.borrow_mut();
        let mut inflate = self.inflate.borrow_mut();
        'outer: loop {
            {
                let marker = snapshot.marker;
                'indices: for (idx, index) in snapshot.indices.iter_mut().enumerate() {
                    if let Some(handle::index_lookup::Outcome {
                        object_index:
                            handle::IndexForObjectInPack {
                                pack_index,
                                pack_offset,
                            },
                        index_file,
                        pack: possibly_pack,
                        pack_id_to_index,
                        retained,
                        slot,
                        slot_id,
                    }) = index.lookup(id)?
                    {
                        let pack = match possibly_pack {
                            Some(pack) => pack,
                            None => match self
                                .store
                                .load_pack(slot, slot_id, pack_index, &index_file, marker)
                                .or_error()?
                            {
                                Some(pack) => {
                                    if let (Some(pack_ids), Some(pack_index)) = (pack_id_to_index, pack_index) {
                                        pack_ids.insert(pack.id, pack_index);
                                    }
                                    *possibly_pack = Some(pack);
                                    possibly_pack.as_mut().expect("just put it in")
                                }
                                None => {
                                    // The pack wasn't available anymore so we are supposed to try another round with a fresh index
                                    match self.store.load_one_index(self.index_ctx(marker).force_refresh())? {
                                        Some(new_snapshot) => {
                                            *snapshot = new_snapshot;
                                            self.clear_cache();
                                            continue 'outer;
                                        }
                                        None => continue 'indices,
                                    }
                                }
                            },
                        };
                        let entry = pack.entry(pack_offset)?;

                        let entry_size_past_header = pack.decompress_entry_into(&entry, &mut inflate, buf)?;
                        let location = gix_pack::data::entry::Location {
                            pack_id: pack.id,
                            pack_offset,
                            entry_size: entry.header_size() + entry_size_past_header,
                        };
                        if !*retained {
                            *retained = true;
                            let pack = Arc::clone(pack);
                            self.retain_pack(index, pack_index, pack);
                        }

                        snapshot.move_to_front(idx);
                        return Ok(Some(location));
                    }
                }
            }

            {
                let Some(new_snapshot) = self.store.load_one_index(self.index_ctx(snapshot.marker))? else {
                    return Ok(None);
                };
                *snapshot = new_snapshot;
                self.clear_cache();
            }
        }
    }

    fn pack_offsets_and_oid(&self, pack_id: u32) -> Result<Option<Vec<(gix_pack::data::Offset, gix_hash::ObjectId)>>> {
        assert!(
            matches!(self.token.as_ref(), Some(handle::Mode::KeepDeletedPacksAvailable)),
            "BUG: handle must be configured to `prevent_pack_unload()` before using this method"
        );
        loop {
            let snapshot = self.snapshot.borrow();
            {
                for index in &snapshot.indices {
                    if let Some(iter) = index.iter(pack_id) {
                        return iter
                            .map(|e| e.map(|e| (e.pack_offset, e.oid)))
                            .collect::<Result<Vec<_>>>()
                            .map(Some);
                    }
                }
                let retained = self
                    .retained_indices
                    .lock()
                    .iter()
                    .find(|index| index.pack(pack_id).is_some())
                    .cloned();
                if let Some(iter) = retained.as_ref().and_then(|index| index.iter(pack_id)) {
                    return iter
                        .map(|e| e.map(|e| (e.pack_offset, e.oid)))
                        .collect::<Result<Vec<_>>>()
                        .map(Some);
                }
                if let Some(offsets) = self.store.with_live_pack(pack_id, |index, _| {
                    index
                        .iter()
                        .map(|e| e.map(|e| (e.pack_offset, e.oid)))
                        .collect::<Result<Vec<_>>>()
                }) {
                    return offsets.map(Some);
                }
            }

            {
                let Some(new_snapshot) = self.store.load_one_index(self.index_ctx(snapshot.marker))? else {
                    return Ok(None);
                };
                drop(snapshot);
                *self.snapshot.borrow_mut() = new_snapshot;
            }
        }
    }

    fn entry_by_location(&self, location: &gix_pack::data::entry::Location) -> Option<gix_pack::find::Entry> {
        assert!(
            matches!(self.token.as_ref(), Some(handle::Mode::KeepDeletedPacksAvailable)),
            "BUG: handle must be configured to `prevent_pack_unload()` before using this method"
        );
        let pack = self
            .snapshot
            .borrow()
            .indices
            .iter()
            .find_map(|index| index.pack(location.pack_id).cloned())
            .or_else(|| {
                self.retained_indices
                    .lock()
                    .iter()
                    .find_map(|index| index.pack(location.pack_id).cloned())
            })
            .or_else(|| self.store.with_live_pack(location.pack_id, |_, pack| Arc::clone(pack)))?;
        pack.entry_slice(location.entry_range(location.pack_offset))
            .map(|data| gix_pack::find::Entry {
                data: data.to_owned(),
                version: pack.version(),
            })
    }
}

impl<S> gix_object::Find for super::Handle<S>
where
    S: Deref<Target = super::Store> + Clone,
    Self: gix_pack::Find,
{
    fn try_find<'a>(&self, id: &gix_hash::oid, buffer: &'a mut Vec<u8>) -> Result<Option<gix_object::Data<'a>>> {
        gix_pack::Find::try_find(self, id, buffer).map(|t| t.map(|t| t.0))
    }
}

impl<S> gix_object::FindHeader for super::Handle<S>
where
    S: Deref<Target = super::Store> + Clone,
{
    fn try_header(&self, id: &gix_hash::oid) -> Result<Option<gix_object::Header>> {
        let mut snapshot = self.snapshot.borrow_mut();
        let mut inflate = self.inflate.borrow_mut();
        self.try_header_inner(id, &mut inflate, &mut snapshot, None)
            .map(|maybe_header| {
                maybe_header.map(|hdr| gix_object::Header {
                    kind: hdr.kind(),
                    size: hdr.size(),
                })
            })
    }
}

impl<S> gix_object::Exists for super::Handle<S>
where
    S: Deref<Target = super::Store> + Clone,
    Self: gix_pack::Find,
{
    fn exists(&self, id: &gix_hash::oid) -> Result<bool> {
        gix_pack::Find::contains(self, id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gix_pack::Find;

    #[test]
    fn local_pack_entries_do_not_lock_shared_retention() -> gix_error::TestResult {
        let fixture = gix_testtools::scripted_fixture_read_only_needs_archive("make_repo_multi_index.sh")?;
        let objects_dir = fixture.join(".git/objects");
        let index = gix_pack::multi_index::File::at(objects_dir.join("pack/multi-pack-index"))?;
        let object_id = index.oid_at_index(0).to_owned();
        for use_multi_pack_index in [false, true] {
            let store = Arc::new(crate::Store::at_opts(
                objects_dir.clone(),
                index.object_hash(),
                &mut std::iter::empty(),
                crate::store::init::Options {
                    use_multi_pack_index,
                    ..Default::default()
                },
            )?);
            let mut parent = store.to_handle_arc();
            parent.prevent_pack_unload();
            let location = parent
                .location_by_oid(&object_id, &mut Vec::new())?
                .expect("the fixture object is packed");
            let expected = parent.entry_by_location(&location).expect("the pack is retained").data;
            for handle in [parent.clone(), parent] {
                let location = location.clone();
                let retained = Arc::clone(&handle.retained_indices);
                let lock = retained.lock();
                let (sender, receiver) = std::sync::mpsc::channel();
                let worker = std::thread::spawn(move || {
                    sender
                        .send(handle.entry_by_location(&location).map(|entry| entry.data))
                        .expect("the test waits for the local entry lookup");
                });
                let result = receiver.recv_timeout(std::time::Duration::from_secs(5));
                drop(lock);
                worker.join().expect("the entry lookup worker does not panic");
                assert_eq!(
                    result.expect("a local pack lookup does not wait for shared retention"),
                    Some(expected.clone()),
                    "the local snapshot supplies the correct bytes for parent and cloned handles"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn warm_stable_lookups_do_not_lock_retention() -> gix_error::TestResult {
        let fixture = gix_testtools::scripted_fixture_read_only_needs_archive("make_repo_multi_index.sh")?;
        let objects_dir = fixture.join(".git/objects");
        let multi_index = gix_pack::multi_index::File::at(objects_dir.join("pack/multi-pack-index"))?;
        let object_id = multi_index
            .iter()
            .next()
            .expect("the fixture contains packed objects")?
            .oid;

        for use_multi_pack_index in [false, true] {
            let store = Arc::new(crate::Store::at_opts(
                objects_dir.clone(),
                multi_index.object_hash(),
                &mut std::iter::empty(),
                crate::store::init::Options {
                    use_multi_pack_index,
                    ..Default::default()
                },
            )?);
            let mut parent = store.to_handle_arc();
            parent.prevent_pack_unload();
            for handle in [parent.clone(), parent] {
                let location = handle
                    .location_by_oid(&object_id, &mut Vec::new())?
                    .expect("the stable handle locates the fixture object");
                let retained = Arc::clone(&handle.retained_indices);
                let lock = retained.lock();
                let (sender, receiver) = std::sync::mpsc::channel();
                let worker = std::thread::spawn(move || {
                    let mut buffer = Vec::new();
                    let found = Find::try_find(&handle, &object_id, &mut buffer)
                        .expect("warm lookup succeeds")
                        .expect("the packed object is available")
                        .1
                        .expect("the object has a pack location");
                    assert_eq!(found, location, "a warm object lookup preserves the pack location");
                    assert_eq!(
                        handle
                            .location_by_oid(&object_id, &mut buffer)
                            .expect("warm location lookup succeeds"),
                        Some(location),
                        "a warm location lookup preserves the pack location"
                    );
                    sender.send(()).expect("the test waits for both warm lookups");
                });
                let completed = receiver.recv_timeout(std::time::Duration::from_secs(5));
                drop(lock);
                worker.join().expect("the lookup worker does not panic");
                assert!(
                    completed.is_ok(),
                    "warm lookups finish while another worker holds the retention lock"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn stable_handles_retain_one_lookup_per_multi_index() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_read_only_needs_archive("make_repo_multi_index.sh")?;
        let objects_dir = fixture.join(".git/objects");
        let multi_index = gix_pack::multi_index::File::at(objects_dir.join("pack/multi-pack-index"))?;
        let mut object_ids = vec![None; multi_index.num_indices() as usize];
        for entry in multi_index.iter() {
            let entry = entry?;
            object_ids[entry.pack_index as usize].get_or_insert(entry.oid);
        }
        assert!(
            object_ids.len() > 1,
            "the fixture exercises incremental MIDX pack loading"
        );

        for use_find in [false, true] {
            let store = Arc::new(crate::Store::at_opts(
                objects_dir.clone(),
                multi_index.object_hash(),
                &mut std::iter::empty(),
                Default::default(),
            )?);
            let mut handle = store.to_handle_arc();
            handle.prevent_pack_unload();
            for (pack_number, object_id) in object_ids.iter().enumerate() {
                let object_id = object_id.expect("each fixture pack contributes objects to the MIDX");
                let mut buffer = Vec::new();
                let location = if use_find {
                    Find::try_find(&handle, &object_id, &mut buffer)?.and_then(|(_, location)| location)
                } else {
                    handle.location_by_oid(&object_id, &mut buffer)?
                };
                assert!(location.is_some(), "the next MIDX pack is available");
                let retained = handle.retained_indices.lock();
                assert_eq!(
                    retained.len(),
                    1,
                    "loading another pack does not duplicate the MIDX lookup"
                );
                let handle::SingleOrMultiIndex::Multi { data, .. } = &retained[0].file else {
                    panic!("the fixture is accessed through its MIDX");
                };
                assert_eq!(
                    data.iter().flatten().count(),
                    pack_number + 1,
                    "the single retained lookup accumulates each loaded pack"
                );
            }
        }
        Ok(())
    }
}
