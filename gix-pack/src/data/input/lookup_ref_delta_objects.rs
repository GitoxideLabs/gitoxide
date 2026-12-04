use gix_error::Result;
use gix_hash::ObjectId;

use crate::data::{entry::Header, input};

/// An iterator to complete thin packs by inserting externally available base objects on the fly.
///
/// Each base found through `lookup` is inserted before its first dependent delta. References to inserted bases
/// become offset deltas, and subsequent pack offsets and base distances are adjusted accordingly.
/// Bases not found externally remain ref-deltas for in-pack resolution by
/// [`crate::index::write_data_iter_to_stream`], which supports forward references and attaches children as bases resolve.
/// A base found neither externally nor in the pack causes indexing to fail.
///
/// Base lookup failures are yielded as errors without ending iteration.
pub struct LookupRefDeltaObjectsIter<I, Find> {
    /// The inner iterator whose entries we will resolve.
    pub inner: I,
    lookup: Find,
    /// The compression level to use when deflating resolved base objects into entries.
    compression: gix_zlib::Compression,
    /// The cached delta to provide next time we are called, it's the delta to go with the base we just resolved in its place.
    next_delta: Option<input::Entry>,
    /// Changes to entry sizes in order of their original pack offsets.
    inserted_entry_length_at_offset: Vec<Change>,
    /// The cumulative shift after all changes so far.
    inserted_entries_length_in_bytes: i64,
    buf: Vec<u8>,
}

impl<I, Find> LookupRefDeltaObjectsIter<I, Find>
where
    I: Iterator<Item = Result<input::Entry>>,
    Find: gix_object::Find,
{
    /// Create a new instance wrapping `iter` and using `lookup` as function to retrieve objects that will serve as bases
    /// for ref deltas seen while traversing `iter`, deflating them with `compression`.
    pub fn new(iter: I, lookup: Find, compression: gix_zlib::Compression) -> Self {
        LookupRefDeltaObjectsIter {
            inner: iter,
            lookup,
            compression,
            inserted_entry_length_at_offset: Vec::new(),
            inserted_entries_length_in_bytes: 0,
            next_delta: None,
            buf: Vec::new(),
        }
    }

    fn shifted_pack_offset(&self, pack_offset: u64) -> u64 {
        let new_ofs = pack_offset as i64 + self.inserted_entries_length_in_bytes;
        new_ofs.try_into().expect("offset value is never becomes negative")
    }

    /// positive `size_change` values mean an object grew or was more commonly, was inserted. Negative values
    /// mean the object shrunk, usually because there header changed from ref-deltas to ofs deltas.
    fn track_change(&mut self, shifted_pack_offset: u64, pack_offset: u64, size_change: i64, oid: Option<ObjectId>) {
        if size_change == 0 {
            return;
        }
        self.inserted_entries_length_in_bytes += size_change;
        self.inserted_entry_length_at_offset.push(Change {
            shifted_pack_offset,
            pack_offset,
            shift_after: self.inserted_entries_length_in_bytes,
            oid: oid.unwrap_or_else(||
                // NOTE: this value acts as sentinel and the actual hash kind doesn't matter.
                gix_hash::Kind::shortest().null()),
        });
    }

    /// Move `entry` from its input offset to its rewritten offset and encode or update its `OFS_DELTA` header.
    ///
    /// The caller supplies `base_distance` in the rewritten pack: the delta's shifted start minus
    /// its base's shifted start. Moving an unchanged entry doesn't affect its CRC. A changed header
    /// requires a new CRC, and any change in its encoded length shifts subsequent entries.
    fn shift_entry_and_point_to_base_by_offset(&mut self, entry: &mut input::Entry, base_distance: u64) {
        let pack_offset = entry.pack_offset;
        entry.pack_offset = self.shifted_pack_offset(pack_offset);
        let header = Header::OfsDelta { base_distance };
        let header_size = header.size(entry.decompressed_size) as u16;
        if entry.header == header && entry.header_size == header_size {
            return;
        }

        let change = i64::from(header_size) - i64::from(entry.header_size);
        entry.header = header;
        entry.header_size = header_size;
        entry.crc32 = Some(entry.compute_crc32());
        self.track_change(entry.pack_offset, pack_offset, change, None);
    }
}

impl<I, Find> Iterator for LookupRefDeltaObjectsIter<I, Find>
where
    I: Iterator<Item = Result<input::Entry>>,
    Find: gix_object::Find,
{
    type Item = Result<input::Entry>;

    fn next(&mut self) -> Option<Self::Item> {
        if let Some(delta) = self.next_delta.take() {
            return Some(Ok(delta));
        }
        match self.inner.next() {
            Some(Ok(mut entry)) => match entry.header {
                Header::RefDelta { base_id } => {
                    match self.inserted_entry_length_at_offset.iter().rfind(|e| e.oid == base_id) {
                        None => {
                            let base_entry = match self.lookup.try_find(&base_id, &mut self.buf) {
                                Err(err) => return Some(Err(err)),
                                Ok(Some(obj)) => {
                                    let current_pack_offset = entry.pack_offset;
                                    let mut entry = match input::Entry::from_data_obj(&obj, 0, self.compression) {
                                        Ok(e) => e,
                                        Err(err) => return Some(Err(err)),
                                    };
                                    entry.pack_offset = self.shifted_pack_offset(current_pack_offset);
                                    self.track_change(
                                        entry.pack_offset,
                                        current_pack_offset,
                                        entry.bytes_in_pack() as i64,
                                        Some(base_id),
                                    );
                                    entry
                                }
                                Ok(None) => {
                                    entry.pack_offset = self.shifted_pack_offset(entry.pack_offset);
                                    return Some(Ok(entry));
                                }
                            };

                            {
                                self.shift_entry_and_point_to_base_by_offset(&mut entry, base_entry.bytes_in_pack());
                                self.next_delta = Some(entry);
                            }
                            Some(Ok(base_entry))
                        }
                        Some(base_entry) => {
                            let base_distance =
                                self.shifted_pack_offset(entry.pack_offset) - base_entry.shifted_pack_offset;
                            self.shift_entry_and_point_to_base_by_offset(&mut entry, base_distance);
                            Some(Ok(entry))
                        }
                    }
                }
                _ => {
                    // Size changes may cancel each other out, so their sum can be zero even though entries have moved.
                    if !self.inserted_entry_length_at_offset.is_empty() {
                        if let Header::OfsDelta { base_distance } = entry.header {
                            // We have to find the new distance based on the previous distance to the base, using the absolute
                            // pack offset computed from it as stored in `base_pack_offset`.
                            let Some(base_pack_offset) =
                                Header::verified_base_pack_offset(entry.pack_offset, base_distance)
                            else {
                                return Some(Err(gix_error::message!(
                                    "The OFS_DELTA base distance {base_distance} is invalid for pack offset {}",
                                    entry.pack_offset
                                )
                                .corrupted_error()));
                            };
                            match self
                                .inserted_entry_length_at_offset
                                .binary_search_by_key(&base_pack_offset, |c| c.pack_offset)
                            {
                                Ok(index) => {
                                    let index = {
                                        let maybe_index_of_actual_entry = index + 1;
                                        self.inserted_entry_length_at_offset
                                            .get(maybe_index_of_actual_entry)
                                            .and_then(|c| {
                                                (c.pack_offset == base_pack_offset)
                                                    .then_some(maybe_index_of_actual_entry)
                                            })
                                            .unwrap_or(index)
                                    };
                                    let new_distance = self
                                        .shifted_pack_offset(entry.pack_offset)
                                        .checked_sub(self.inserted_entry_length_at_offset[index].shifted_pack_offset)
                                        .expect("a base that is behind us in the pack");
                                    self.shift_entry_and_point_to_base_by_offset(&mut entry, new_distance);
                                }
                                Err(index) => {
                                    let shift_at_base = self.inserted_entry_length_at_offset[..index]
                                        .last()
                                        .map_or(0, |change| change.shift_after);
                                    let change_since_offset = self.inserted_entries_length_in_bytes - shift_at_base;
                                    let new_distance: u64 = {
                                        (base_distance as i64 + change_since_offset)
                                            .try_into()
                                            .expect("it still points behind us")
                                    };
                                    self.shift_entry_and_point_to_base_by_offset(&mut entry, new_distance);
                                }
                            }
                        } else {
                            // Offset this entry by all changes (positive or negative) that we saw thus far.
                            entry.pack_offset = self.shifted_pack_offset(entry.pack_offset);
                        }
                    }
                    Some(Ok(entry))
                }
            },
            other => other,
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let (min, max) = self.inner.size_hint();
        (min, max.map(|max| max.saturating_mul(2)))
    }
}

#[derive(Debug)]
struct Change {
    /// The original pack offset as mentioned in the entry we saw. This is used to find this as base object if deltas refer to it by
    /// old offset.
    pack_offset: u64,
    /// The new pack offset that is the shifted location of the pack entry in the pack.
    shifted_pack_offset: u64,
    /// The cumulative shift after this change.
    shift_after: i64,
    /// The object id of the entry responsible for the change, or null if it's an entry just for tracking an insertion.
    oid: ObjectId,
}
