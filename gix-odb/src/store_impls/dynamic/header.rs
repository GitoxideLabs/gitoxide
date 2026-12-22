use gix_error::Result;
use std::ops::Deref;

use gix_error::{OptionExt, ResultExt, bail, not_found};

use gix_hash::oid;

use crate::{
    find::Header,
    store::{
        find::{DeltaBaseRecursion, delta_base_lookup_error, delta_base_recursion_limit_error},
        handle, load_index,
    },
};

impl<S> super::Handle<S>
where
    S: Deref<Target = super::Store> + Clone,
{
    /// Delta resolution failures include [metadata](gix_error::Error::metadata()) `object_id` and `base_id` (hex text).
    /// Recursion limits include `object_id` (hex text) and `max_depth` (unsigned).
    pub(crate) fn try_header_inner<'b, const RETRY: bool>(
        &'b self,
        mut id: &'b gix_hash::oid,
        inflate: &mut gix_zlib::Inflate,
        snapshot: &mut load_index::Snapshot,
        recursion: Option<&DeltaBaseRecursion<'_>>,
        mut retry: Option<&mut Option<load_index::IndexCursor>>,
    ) -> Result<Option<Header>> {
        if !RETRY {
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
        }

        'outer: loop {
            let mut cursor = if RETRY {
                retry.as_deref_mut().and_then(Option::take)
            } else {
                None
            };
            let check_loose = cursor.is_none();
            let marker = snapshot.marker;
            load_index::scan_indices!(cursor, snapshot.indices, iter_mut,
                'indices: for (mut idx, index) => {
                    if let Some(handle::index_lookup::Outcome {
                        object_index:
                            handle::IndexForObjectInPack {
                                pack_index,
                                pack_offset,
                            },
                        index_file,
                        pack: possibly_pack,
                        pack_id_to_index,
                        retained: _,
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
                                    possibly_pack.as_deref().expect("just put it in")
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
                        let res = pack.decode_header(entry, inflate, &|id| {
                            index_file
                                .pack_offset_by_id(id)?
                                .map(|pack_offset| {
                                    pack.entry(pack_offset)
                                        .map(gix_pack::data::decode::header::ResolvedBase::InPack)
                                })
                                .transpose()
                        });
                        let res = match res {
                            Ok(header) => header.into(),
                            Err(err) => {
                                let Some((resolved_idx, header)) = self.resolve_header_delta(
                                    id,
                                    inflate,
                                    snapshot,
                                    recursion,
                                    (marker, slot_id, pack_offset),
                                    err,
                                )? else {
                                    continue 'outer;
                                };
                                idx = resolved_idx;
                                header
                            }
                        };

                        snapshot.move_to_front(idx);
                        return Ok(Some(res));
                    }
                }
            );

            if check_loose {
                for lodb in snapshot.index.loose_dbs.iter() {
                    if let Some(header) = lodb.try_header(id)? {
                        return Ok(Some(header.into()));
                    }
                }
            }

            match self.store.load_one_index(self.index_ctx(snapshot.marker))? {
                Some(new_snapshot) => {
                    let mut cursor = snapshot.resume_after_miss(new_snapshot);
                    self.clear_cache();
                    if RETRY && let Some(retry) = retry.as_deref_mut() {
                        *retry = cursor;
                    } else if cursor.is_some() {
                        return self.try_header_inner::<true>(id, inflate, snapshot, recursion, Some(&mut cursor));
                    }
                }
                None => return Ok(None),
            }
        }
    }

    #[cold]
    fn resolve_header_delta(
        &self,
        id: &oid,
        inflate: &mut gix_zlib::Inflate,
        snapshot: &mut load_index::Snapshot,
        recursion: Option<&DeltaBaseRecursion<'_>>,
        (marker, slot_id, pack_offset): (super::types::SlotIndexMarker, usize, u64),
        err: gix_error::Error,
    ) -> Result<Option<(usize, Header)>> {
        let Some(base_id) = err
            .downcast_any_ref::<gix_pack::data::decode::DeltaBaseUnresolved>()
            .map(|err| err.0)
        else {
            return Err(err);
        };
        // Also resolve out-of-pack bases in a standalone thin pack if one made it onto disk.
        let base_recursion = recursion
            .copied()
            .map_or_else(|| DeltaBaseRecursion::new(id), DeltaBaseRecursion::inc_depth);
        let hdr = self
            .try_header_inner::<false>(&base_id, inflate, snapshot, Some(&base_recursion), None)
            .or_raise(|| delta_base_lookup_error(&base_id, id))?
            .ok_or_raise(|| {
                not_found("Could not resolve delta base object: delta base object is missing")
                    .with("base_id", base_id.to_string())
                    .with("object_id", id.to_string())
            })?;
        // A refreshed snapshot may reuse slots; retry through normal pack loading.
        if snapshot.store_state_changed_since(marker) {
            return Ok(None);
        }
        // Base lookup can reorder indices; keep the original pack and delta representation.
        let Some(idx) = snapshot.indices.iter().position(|index| index.slot_id == slot_id) else {
            return Ok(None);
        };
        let Some(handle::index_lookup::Outcome {
            index_file,
            pack: Some(pack),
            ..
        }) = snapshot.indices[idx].lookup(id)?
        else {
            return Ok(None);
        };
        let entry = pack.entry(pack_offset)?;
        let header = pack.decode_header(entry, inflate, &|id| match index_file.pack_offset_by_id(id)? {
            Some(pack_offset) => pack
                .entry(pack_offset)
                .map(gix_pack::data::decode::header::ResolvedBase::InPack)
                .map(Some),
            None => Ok(
                (id == base_id).then(|| gix_pack::data::decode::header::ResolvedBase::OutOfPack {
                    kind: hdr.kind(),
                    num_deltas: hdr.num_deltas(),
                }),
            ),
        })?;
        Ok(Some((idx, header.into())))
    }
}

impl<S> crate::Header for super::Handle<S>
where
    S: Deref<Target = super::Store> + Clone,
{
    fn try_header(&self, id: &oid) -> Result<Option<Header>> {
        let mut snapshot = self.snapshot.borrow_mut();
        let mut inflate = self.inflate.borrow_mut();
        self.try_header_inner::<false>(id, &mut inflate, &mut snapshot, None, None)
    }
}
