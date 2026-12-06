use gix_error::Result;
use smallvec::SmallVec;

use gix_error::{OptionExt, ResourceExhaustionKind, ResultExt, bail, corruption, message, validation};

use crate::{
    cache, data,
    data::{
        File, delta,
        file::decode::{DeltaBaseUnresolved, allocation_error, decompress_into_slice, decompress_into_vec, try_resize},
    },
};

/// A return value of a resolve function, which given an [`ObjectId`][gix_hash::ObjectId] determines where an object can be found.
#[derive(Debug, PartialEq, Eq, Hash, Ord, PartialOrd, Clone)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ResolvedBase {
    /// Indicate an object is within this pack, at the given entry, and thus can be looked up locally.
    InPack(data::Entry),
    /// Indicates the object of `kind` was found outside of the pack, and its data was written into an output
    /// vector which now has a length of `end`.
    #[expect(missing_docs)]
    OutOfPack { kind: gix_object::Kind, end: usize },
}

#[derive(Debug)]
struct Delta {
    decompressed_size: usize,
    data_offset: data::Offset,
    header_size: usize,
    result_size: usize,
    compressed_size: usize,
}

/// Additional information and statistics about a successfully decoded object produced by [`File::decode_entry()`].
///
/// Useful to understand the effectiveness of the pack compression or the cost of decompression.
#[derive(Debug, PartialEq, Eq, Hash, Ord, PartialOrd, Clone)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Outcome {
    /// The kind of resolved object.
    pub kind: gix_object::Kind,
    /// The amount of deltas in the chain of objects that had to be resolved beforehand.
    ///
    /// This number is affected by the [`Cache`][cache::DecodeEntry] implementation, with cache hits shortening the
    /// delta chain accordingly
    pub num_deltas: u32,
    /// The decompressed size of this entry's payload, which may consist of delta instructions.
    pub decompressed_size: u64,
    /// The compressed size of this entry's payload, excluding its pack entry header.
    pub compressed_size: usize,
    /// The total size of the decoded object.
    pub object_size: u64,
}

impl Outcome {
    pub(crate) fn default_from_kind(kind: gix_object::Kind) -> Self {
        Self {
            kind,
            num_deltas: 0,
            decompressed_size: 0,
            compressed_size: 0,
            object_size: 0,
        }
    }
    fn from_object_entry(kind: gix_object::Kind, entry: &data::Entry, compressed_size: usize) -> Self {
        Self {
            kind,
            num_deltas: 0,
            decompressed_size: entry.decompressed_size,
            compressed_size,
            object_size: entry.decompressed_size,
        }
    }
}

/// Decompression of objects
impl<T> File<T>
where
    T: crate::FileData,
{
    /// Decompress the given `entry` into `out` and return the amount of bytes read from the pack data.
    /// Note that `inflate` is not reset after usage, but will be reset before using it.
    ///
    /// _Note_ that this method does not resolve deltified objects, but merely decompresses their content
    /// `out` is expected to be large enough to hold `entry.size` bytes.
    pub fn decompress_entry(
        &self,
        entry: &data::Entry,
        inflate: &mut gix_zlib::Inflate,
        out: &mut [u8],
    ) -> Result<usize> {
        let size = self.decode_limits.entry_size(entry)?;
        self.decode_limits.workspace_size(&[size])?;
        if out.len() < size {
            bail!(validation("Output buffer is too small for the decompressed entry"));
        }
        decompress_into_slice(self.entry_data(entry.data_offset)?, inflate, &mut out[..size])
    }

    /// Replace `out` with the entry's decompressed bytes, returning the number of compressed bytes read.
    ///
    /// Checks [`Self::decode_limits()`] before reserving space and validates the stream against the entry header.
    /// For a delta entry, the output contains delta instructions.
    pub fn decompress_entry_into(
        &self,
        entry: &data::Entry,
        inflate: &mut gix_zlib::Inflate,
        out: &mut Vec<u8>,
    ) -> Result<usize> {
        let size = self.decode_limits.entry_size(entry)?;
        self.decode_limits.workspace_size(&[size])?;
        decompress_into_vec(self.entry_data(entry.data_offset)?, inflate, size, out)
    }

    /// Obtain the [`Entry`][crate::data::Entry] at the given `offset` into the pack.
    ///
    /// The `offset` is typically obtained from the pack index file.
    pub fn entry(&self, offset: data::Offset) -> Result<data::Entry> {
        let pack_offset: usize = offset.try_into().expect("offset representable by machine");
        if pack_offset > self.data.len() {
            bail!(corruption(
                "Pack entry is truncated: an entry offset pointing beyond pack data"
            ));
        }

        let object_data = &self.data[pack_offset..];
        data::Entry::from_bytes(object_data, offset, self.object_hash)
    }

    /// Read a bounded prefix for delta header probing. Use [`Self::decompress_entry()`] or
    /// [`Self::decompress_entry_into()`] to validate an entire stream.
    pub(crate) fn decompress_entry_from_data_offset_unchecked(
        &self,
        data_offset: data::Offset,
        inflate: &mut gix_zlib::Inflate,
        out: &mut [u8],
    ) -> Result<(gix_zlib::Status, usize, usize)> {
        let input = self.entry_data(data_offset)?;
        inflate.reset();
        inflate
            .prefix(input, out)
            .or_raise(|| message("Failed to decompress pack entry"))
    }

    /// Return the pack data starting at `data_offset` and ending before the pack trailer.
    fn entry_data(&self, data_offset: data::Offset) -> Result<&[u8]> {
        let end = self.pack_end();
        let offset = usize::try_from(data_offset)
            .ok()
            .filter(|&offset| offset < end)
            .ok_or_raise(|| corruption("Pack entry is truncated: an entry data offset pointing beyond pack data"))?;
        Ok(&self.data[offset..end])
    }

    /// Decode an entry, resolving delta's as needed, while growing the `out` vector if there is not enough
    /// space to hold the result object.
    ///
    /// Each inflated entry and reconstructed object is subject to [`Self::decode_limits()`].
    ///
    /// The `entry` determines which object to decode, and is commonly obtained with the help of a pack index file or through pack iteration.
    /// `inflate` will be used for decompressing entries, and will not be reset after usage, but before first using it.
    ///
    /// `resolve` is a function to lookup objects with the given [`ObjectId`][gix_hash::ObjectId], in case the full object id is used to refer to
    /// a base object, instead of an in-pack offset. Return `Ok(None)` if the base could not be found;
    /// lookup errors are propagated unchanged instead of being treated as missing bases.
    ///
    /// `delta_cache` is a mechanism to avoid looking up base objects multiple times when decompressing multiple objects in a row.
    /// Use a [Noop-Cache][cache::Never] to disable caching all together at the cost of repeating work.
    #[expect(clippy::type_complexity)] // Keep the fallible resolver's arguments and result explicit.
    pub fn decode_entry(
        &self,
        entry: data::Entry,
        out: &mut Vec<u8>,
        inflate: &mut gix_zlib::Inflate,
        resolve: &dyn Fn(&gix_hash::oid, &mut Vec<u8>) -> Result<Option<ResolvedBase>>,
        delta_cache: &mut dyn cache::DecodeEntry,
    ) -> Result<Outcome> {
        use crate::data::entry::Header::*;
        match entry.header {
            Tree | Blob | Commit | Tag => self.decompress_entry_into(&entry, inflate, out).map(|consumed_input| {
                Outcome::from_object_entry(
                    entry.header.as_kind().expect("a non-delta entry"),
                    &entry,
                    consumed_input,
                )
            }),
            OfsDelta { .. } | RefDelta { .. } => self.resolve_deltas(entry, resolve, inflate, out, delta_cache),
        }
    }

    /// resolve: technically, this shouldn't ever be required as stored local packs don't refer to objects by id
    /// that are outside of the pack. Unless, of course, the ref refers to an object within this pack, which means
    /// it's very, very large as 20bytes are smaller than the corresponding MSB encoded number
    #[expect(clippy::type_complexity)] // Match the public decoder's resolver signature.
    fn resolve_deltas(
        &self,
        last: data::Entry,
        resolve: &dyn Fn(&gix_hash::oid, &mut Vec<u8>) -> Result<Option<ResolvedBase>>,
        inflate: &mut gix_zlib::Inflate,
        out: &mut Vec<u8>,
        cache: &mut dyn cache::DecodeEntry,
    ) -> Result<Outcome> {
        // all deltas, from the one that produces the desired object (first) to the oldest at the end of the chain
        let mut chain = SmallVec::<[Delta; 10]>::default();
        let first_entry = last.clone();
        let mut cursor = last;
        let mut cycle = super::DeltaCycle::new(cursor.data_offset);
        let mut resolved_base = None;

        // Find the first full base, either an undeltified object in the pack or a reference to another object.
        loop {
            let decompressed_size = self.decode_limits.entry_size(&cursor)?;
            if let Some(cache_id) = self.cache_id
                && let Some((kind, packed_size)) = cache.get(cache_id, cursor.data_offset, out)
            {
                if chain.is_empty() {
                    return Ok(Outcome {
                        object_size: out.len() as u64,
                        ..Outcome::from_object_entry(kind, &first_entry, packed_size)
                    });
                }
                resolved_base = Some((kind, out.len()));
                break;
            }
            if !cursor.header.is_delta() {
                break;
            }
            chain
                .try_reserve(1)
                .map_err(|_| allocation_error(ResourceExhaustionKind::AllocationFailure))
                .or_error()?;
            chain.push(Delta {
                decompressed_size,
                data_offset: cursor.data_offset,
                header_size: 0,
                result_size: 0,
                compressed_size: 0,
            });
            use crate::data::entry::Header;
            cursor = match cursor.header {
                Header::OfsDelta { base_distance } => {
                    let offset = cursor
                        .checked_base_pack_offset(base_distance)
                        .ok_or_else(|| {
                            corruption("Pack entry is truncated: an ofs-delta base distance pointing before pack start")
                        })
                        .or_error()?;
                    self.entry(offset)?
                }
                Header::RefDelta { base_id } => match resolve(base_id.as_ref(), out)? {
                    Some(ResolvedBase::InPack(entry)) => entry,
                    Some(ResolvedBase::OutOfPack { end, kind }) => {
                        resolved_base = Some((kind, end));
                        break;
                    }
                    None => bail!(DeltaBaseUnresolved(base_id)),
                },
                _ => unreachable!("cursor.is_delta() only allows deltas here"),
            };
            cycle.check(cursor.data_offset)?;
        }

        let (object_kind, base_entry) = match resolved_base {
            Some((kind, end)) => {
                if end > out.len() {
                    bail!(validation("Resolved delta base exceeds the output buffer"));
                }

                out.truncate(end);
                (kind, None)
            }
            None => (cursor.header.as_kind().expect("a non-delta base entry"), Some(&cursor)),
        };
        let consumed_input = self.apply_deltas(&mut chain, base_entry, inflate, out, cache, object_kind)?;
        Ok(Outcome {
            kind: object_kind,
            // A cache hit can cut the chain short. Disable the cache to get the full count.
            num_deltas: chain.len() as u32,
            decompressed_size: first_entry.decompressed_size,
            compressed_size: consumed_input,
            object_size: out.len() as u64,
        })
    }

    /// Reconstruct the requested object in `out` and return the compressed bytes consumed by its delta stream.
    ///
    /// `chain` is nonempty and ordered from the requested delta back toward its base. If `base_entry`
    /// is `None`, `out` already contains the decoded base from the cache or resolver.
    /// `kind` is the base object's kind, which all reconstructed objects inherit.
    ///
    /// If the pack has a cache ID, write the newly inflated in-pack base and each reconstructed
    /// delta result (including the requested object) to `cache` as fully decoded object bytes,
    /// not inflated delta instructions. Each record is keyed by the pack's cache ID and the
    /// entry's data offset and also stores `kind` and the compressed size of that entry's own
    /// stream. `resolve_deltas` reads these records to skip decoding cached entries and their bases.
    ///
    /// Stage the inflated deltas to read their result sizes, then move them behind two slots each
    /// sized for the largest object in the chain. Check the workspace limit before each growth step.
    /// The layout of `out`, from offset zero to its current length, is:
    ///
    /// ```text
    /// Staged, in-pack base:        [ inflated deltas ]  (base not yet inflated)
    /// Staged, cached/external:     [ base ][ inflated deltas ]
    ///
    /// Ready to apply, either:    [ front: base   ][ back: scratch ][ inflated deltas ]
    /// After an even delta count: [ front: result ][ back: scratch ][ inflated deltas ]
    /// After an odd delta count:  [ front: scratch][ back: result  ][ inflated deltas ]
    ///
    /// On return: [ result ]  (workspace capacity retained)
    /// ```
    ///
    /// Apply deltas from oldest to newest, alternating slots. Only an odd number of applied deltas
    /// needs a final object copy from back to front before truncating `out` to the result length.
    fn apply_deltas(
        &self,
        chain: &mut [Delta],
        base_entry: Option<&data::Entry>,
        inflate: &mut gix_zlib::Inflate,
        out: &mut Vec<u8>,
        cache: &mut dyn cache::DecodeEntry,
        kind: gix_object::Kind,
    ) -> Result<usize> {
        let limits = self.decode_limits;
        let (base_size, staging_start) = match base_entry {
            Some(entry) => (limits.entry_size(entry)?, 0),
            None => (out.len(), out.len()),
        };
        let instructions_size = chain
            .iter()
            .try_fold(0usize, |sum, delta| sum.checked_add(delta.decompressed_size))
            .ok_or_raise(|| allocation_error(ResourceExhaustionKind::AllocationFailure))?;

        // Stage the instructions after any cached or external base. Even before reading their result sizes,
        // we know the final arena needs at least two base-sized slots and all of the instructions.
        limits.workspace_size(&[base_size, base_size, instructions_size])?;
        let staging_end = staging_start + instructions_size;
        try_resize(out, staging_end)?;
        let mut staged = &mut out[staging_start..staging_end];
        let mut expected_base_size = base_size;
        let mut slot_size = base_size;
        let mut consumed = 0;
        for delta in chain.iter_mut().rev() {
            let (payload, rest) = staged.split_at_mut(delta.decompressed_size);
            consumed = decompress_into_slice(self.entry_data(delta.data_offset)?, inflate, payload)?;
            delta.compressed_size = consumed;
            let (result_size, commands) = delta::instructions(payload, expected_base_size)?;
            delta.header_size = payload.len() - commands.len();
            delta.result_size = result_size;
            expected_base_size = result_size;
            slot_size = slot_size.max(result_size);
            staged = rest;
        }

        // Keep the entire arena in `out` so the next decode can reuse it. Move the instructions out of
        // the way before filling the base slot, then alternate the slots for each successive result.
        let workspace_size = limits.workspace_size(&[slot_size, slot_size, instructions_size])?;
        let slots_end = workspace_size - instructions_size;
        try_resize(out, workspace_size)?;
        out.copy_within(staging_start..staging_end, slots_end);
        if let Some(entry) = base_entry {
            let base = &mut out[..base_size];
            let compressed_size = decompress_into_slice(self.entry_data(entry.data_offset)?, inflate, base)?;
            if let Some(cache_id) = self.cache_id {
                cache.put(cache_id, entry.data_offset, base, kind, compressed_size);
            }
        }
        let (slots, instructions) = out.split_at_mut(slots_end);
        let mut instructions: &[u8] = instructions;
        let (mut src, mut dst) = slots.split_at_mut(slot_size);
        let mut size = base_size;
        for delta in chain.iter().rev() {
            let (payload, rest) = instructions.split_at(delta.decompressed_size);
            delta::apply(
                &src[..size],
                &mut dst[..delta.result_size],
                &payload[delta.header_size..],
            )?;
            if let Some(cache_id) = self.cache_id {
                cache.put(
                    cache_id,
                    delta.data_offset,
                    &dst[..delta.result_size],
                    kind,
                    delta.compressed_size,
                );
            }
            std::mem::swap(&mut src, &mut dst);
            size = delta.result_size;
            instructions = rest;
        }
        if chain.len() % 2 == 1 {
            out.copy_within(slot_size..slot_size + size, 0);
        }
        out.truncate(size);
        Ok(consumed)
    }
}

#[cfg(test)]
mod tests {
    use gix_testtools::size_ok;

    use super::*;

    #[test]
    fn size_of_decode_entry_outcome() {
        let actual = std::mem::size_of::<Outcome>();
        let expected = 32;
        assert!(
            size_ok(actual, expected),
            "this shouldn't change without use noticing as it's returned a lot: {actual} <~ {expected}"
        );
    }
}
