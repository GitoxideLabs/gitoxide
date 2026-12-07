use std::{mem::size_of, ops::Range};

use gix_error::{OptionExt, Result, bail, cancelled, message, validation};

use crate::{
    data,
    index::{self, EntryIndex, FAN_LEN, PrefixLookupResult},
};

const N32_SIZE: usize = size_of::<u32>();
const N64_SIZE: usize = size_of::<u64>();
const V1_HEADER_SIZE: usize = FAN_LEN * N32_SIZE;
const V2_HEADER_SIZE: usize = N32_SIZE * 2 + FAN_LEN * N32_SIZE;
const N32_HIGH_BIT: u32 = 1 << 31;

/// Represents an entry within a pack index file, effectively mapping object [`IDs`][gix_hash::ObjectId] to pack data file locations.
#[derive(PartialEq, Eq, Debug, Hash, Ord, PartialOrd, Clone)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Entry {
    /// The ID of the object
    pub oid: gix_hash::ObjectId,
    /// The offset to the object's header in the pack data file
    pub pack_offset: data::Offset,
    /// The CRC32 hash over all bytes of the pack data entry.
    ///
    /// This can be useful for direct copies of pack data entries from one pack to another with insurance there was no bit rot.
    /// _Note_: Only available in index version 2 or newer
    pub crc32: Option<u32>,
}

/// Iteration and access
impl<T> index::File<T>
where
    T: crate::FileData,
{
    /// Returns the object hash at the given index in our list of (sorted) sha1 hashes.
    /// The index ranges from 0 to `self.num_objects()`
    ///
    /// # Panics
    ///
    /// If `index` is out of bounds.
    #[inline]
    pub fn oid_at_index(&self, index: EntryIndex) -> &gix_hash::oid {
        let index = index as usize;
        let start = match self.version {
            index::Version::V2 => V2_HEADER_SIZE + index * self.hash_len,
            index::Version::V1 => V1_HEADER_SIZE + index * (N32_SIZE + self.hash_len) + N32_SIZE,
        };
        gix_hash::oid::from_bytes_unchecked(&self.data[start..][..self.hash_len])
    }

    /// Returns the offset into our pack data file at which to start reading the object at `index`.
    ///
    /// Returns an error if `index` is out of bounds or its large-offset reference is corrupt.
    pub fn pack_offset_at_index(&self, index: EntryIndex) -> Result<data::Offset> {
        if index >= self.num_objects {
            bail!(validation("Pack index entry index is out of bounds"));
        }
        let index = index as usize;
        match self.version {
            index::Version::V2 => {
                let start = self.offset_pack_offset_v2() + index * N32_SIZE;
                let offset = crate::read_u32(&self.data[start..][..N32_SIZE]);
                if offset & N32_HIGH_BIT == 0 {
                    return Ok(u64::from(offset));
                }
                let slot = (offset ^ N32_HIGH_BIT) as usize;
                self.large_offsets_v2()
                    .get(slot)
                    .map(|offset| u64::from_be_bytes(*offset))
                    .ok_or_raise(|| {
                        message!("Pack index entry {index} references missing large offset {slot}").corrupted()
                    })
            }
            index::Version::V1 => {
                let start = V1_HEADER_SIZE + index * (N32_SIZE + self.hash_len);
                Ok(u64::from(crate::read_u32(&self.data[start..][..N32_SIZE])))
            }
        }
    }

    /// Returns the CRC32 of the object at the given `index`.
    ///
    /// _Note_: These are always present for index version 2 or higher.
    /// # Panics
    ///
    /// If `index` is out of bounds.
    pub fn crc32_at_index(&self, index: EntryIndex) -> Option<u32> {
        let index = index as usize;
        match self.version {
            index::Version::V2 => {
                let start = self.offset_crc32_v2() + index * N32_SIZE;
                Some(crate::read_u32(&self.data[start..start + N32_SIZE]))
            }
            index::Version::V1 => None,
        }
    }

    /// Returns the `index` of the given hash for use with the [`oid_at_index()`][index::File::oid_at_index()],
    /// [`pack_offset_at_index()`][index::File::pack_offset_at_index()] or [`crc32_at_index()`][index::File::crc32_at_index()].
    pub fn lookup(&self, id: impl AsRef<gix_hash::oid>) -> Option<EntryIndex> {
        lookup(id.as_ref(), &self.fan, |idx| self.oid_at_index(idx))
    }

    /// Given a `prefix`, find an object that matches it uniquely within this index and return `Some(Ok(entry_index))`.
    /// If there is more than one object matching the object `Some(Err(())` is returned.
    ///
    /// Finally, if no object matches the index, the return value is `None`.
    ///
    /// Pass `candidates` to obtain the set of entry-indices matching `prefix`, with the same return value as
    /// one would have received if it remained `None`. It will be empty if no object matched the `prefix`.
    pub fn lookup_prefix(
        &self,
        prefix: gix_hash::Prefix,
        candidates: Option<&mut Range<EntryIndex>>,
    ) -> Option<PrefixLookupResult> {
        lookup_prefix(
            prefix,
            candidates,
            &self.fan,
            |idx| self.oid_at_index(idx),
            self.num_objects,
        )
    }

    /// Iterate over all entries in this index, reporting corrupt offset references as errors.
    pub fn iter(&self) -> impl Iterator<Item = Result<Entry>> + '_ {
        (0..self.num_objects).map(|index| {
            Ok(Entry {
                pack_offset: self.pack_offset_at_index(index)?,
                oid: self.oid_at_index(index).to_owned(),
                crc32: self.crc32_at_index(index),
            })
        })
    }

    /// Return a vector of ascending offsets into our respective pack data file.
    ///
    /// Useful to control an iteration over all pack entries in a cache-friendly way.
    ///
    /// Returns an error if any offset reference is corrupt or the offsets cannot be allocated.
    pub fn sorted_offsets(&self) -> Result<Vec<data::Offset>> {
        let mut offsets = crate::try_exact_vec(self.num_objects as usize)?;
        for index in 0..self.num_objects {
            offsets.push(self.pack_offset_at_index(index)?);
        }
        offsets.sort_unstable();
        Ok(offsets)
    }

    #[inline]
    fn offset_crc32_v2(&self) -> usize {
        V2_HEADER_SIZE + self.num_objects as usize * self.hash_len
    }

    #[inline]
    fn offset_pack_offset_v2(&self) -> usize {
        self.offset_crc32_v2() + self.num_objects as usize * N32_SIZE
    }

    #[inline]
    fn offset_pack_offset64_v2(&self) -> usize {
        self.offset_pack_offset_v2() + self.num_objects as usize * N32_SIZE
    }

    #[inline]
    fn large_offsets_v2(&self) -> &[[u8; N64_SIZE]] {
        let table_end = self.data.len() - 2 * self.hash_len;
        self.data[self.offset_pack_offset64_v2()..table_end]
            .as_chunks::<N64_SIZE>()
            .0
    }

    /// Check large-offset references and the correspondence between the two offset tables.
    pub(crate) fn verify_offsets(&self, should_interrupt: &dyn Fn() -> bool) -> Result {
        if should_interrupt() {
            bail!(cancelled("Interrupted"));
        }
        if self.version == index::Version::V2 {
            let offsets = &self.data[self.offset_pack_offset_v2()..self.offset_pack_offset64_v2()];
            let mut references = 0;
            for (index, offset) in offsets.as_chunks::<N32_SIZE>().0.iter().enumerate() {
                if index.is_multiple_of(10_000) && should_interrupt() {
                    bail!(cancelled("Interrupted"));
                }
                if crate::read_u32(offset) & N32_HIGH_BIT != 0 {
                    self.pack_offset_at_index(index as EntryIndex)?;
                    references += 1;
                }
            }
            let large_offsets = self.large_offsets_v2().len();
            if references != large_offsets {
                bail!("Pack index has {large_offsets} large offsets for {references} references".corrupted());
            }
        }
        Ok(())
    }
}

pub(crate) fn lookup_prefix<'a>(
    prefix: gix_hash::Prefix,
    candidates: Option<&mut Range<EntryIndex>>,
    fan: &[u32; FAN_LEN],
    oid_at_index: impl Fn(EntryIndex) -> &'a gix_hash::oid,
    num_objects: u32,
) -> Option<PrefixLookupResult> {
    use std::cmp::Ordering::Equal;
    // The head holds the first 16 hex characters, only longer prefixes need to look at more than that.
    let head_mask = |hex_len| match hex_len {
        0..16 => !(u64::MAX >> (hex_len * 4)),
        _ => u64::MAX,
    };
    let hex_len = prefix.hex_len().min(16);
    // Like `Prefix::cmp_oid()`, ignore whole trailing bytes on both sides, and the candidate's low nibble for odd lengths.
    let prefix_head = head(prefix.as_oid()) & head_mask(hex_len.next_multiple_of(2));
    let head_mask = head_mask(hex_len);
    let cmp = |other: &gix_hash::oid| match prefix_head.cmp(&(head(other) & head_mask)) {
        Equal if prefix.hex_len() > 16 => prefix.cmp_oid(other),
        ord => ord,
    };

    let Some(mid) = search(prefix.as_oid(), fan, &oid_at_index, cmp) else {
        if let Some(candidates) = candidates {
            *candidates = 0..0;
        }
        return None;
    };
    match candidates {
        Some(candidates) => {
            let first_past_entry = ((0..mid).rev())
                .take_while(|prev| cmp(oid_at_index(*prev)) == Equal)
                .last();

            let last_future_entry = ((mid + 1)..num_objects)
                .take_while(|next| cmp(oid_at_index(*next)) == Equal)
                .last();

            *candidates = match (first_past_entry, last_future_entry) {
                (Some(first), Some(last)) => first..last + 1,
                (Some(first), None) => first..mid + 1,
                (None, Some(last)) => mid..last + 1,
                (None, None) => mid..mid + 1,
            };

            if candidates.len() > 1 {
                Some(Err(()))
            } else {
                Some(Ok(mid))
            }
        }
        None => {
            let next = mid + 1;
            if next < num_objects && cmp(oid_at_index(next)) == Equal {
                return Some(Err(()));
            }
            if mid != 0 && cmp(oid_at_index(mid - 1)) == Equal {
                return Some(Err(()));
            }
            Some(Ok(mid))
        }
    }
}

pub(crate) fn lookup<'a>(
    id: &gix_hash::oid,
    fan: &[u32; FAN_LEN],
    oid_at_index: impl Fn(EntryIndex) -> &'a gix_hash::oid,
) -> Option<EntryIndex> {
    let id_head = head(id);
    search(id, fan, oid_at_index, |other| {
        id_head.cmp(&head(other)).then_with(|| id.cmp(other))
    })
}

/// Return the first 8 bytes of `id` as integer, which sorts like these bytes but is much faster to compare.
#[inline]
fn head(id: &gix_hash::oid) -> u64 {
    crate::read_u64(&id.as_bytes()[..8])
}

/// Return the index of an object in the fan-out bucket of `id` for which `cmp` returns `Equal`.
/// `cmp` tells how `id`, or a prefix of it, compares to the object id it is called with.
fn search<'a>(
    id: &gix_hash::oid,
    fan: &[u32; FAN_LEN],
    oid_at_index: impl Fn(EntryIndex) -> &'a gix_hash::oid,
    cmp: impl Fn(&gix_hash::oid) -> std::cmp::Ordering,
) -> Option<EntryIndex> {
    use std::cmp::Ordering::*;
    /// Stop predicting positions after that many steps to stay logarithmic if object ids aren't uniformly distributed.
    const MAX_INTERPOLATION_STEPS: usize = 8;
    /// Bisecting is at least as fast once there are no more objects than that.
    const MIN_INTERPOLATION_LEN: u32 = 8;

    let first_byte = id.first_byte() as usize;
    let mut upper_bound = fan[first_byte];
    let mut lower_bound = if first_byte != 0 { fan[first_byte - 1] } else { 0 };

    // Object ids are uniformly distributed, so the number of objects between two of them is predictable from
    // their keys, the four bytes following the first byte, which is the same for all objects in the bucket.
    // It's the number of objects in the bucket times the difference of the keys as fraction of all `2^32` keys.
    // Following these predictions typically finds one of a million objects in 4 steps, where bisecting takes 11.
    let key = |id: &gix_hash::oid| (head(id) >> 24) & 0xffff_ffff;
    let (id_key, bucket_len) = (key(id), u64::from(upper_bound - lower_bound));
    let objects_between = |other_key: u64| ((bucket_len * id_key.abs_diff(other_key)) >> 32) as u32;

    let mut expected = lower_bound + objects_between(0);
    for _ in 0..MAX_INTERPOLATION_STEPS {
        if upper_bound - lower_bound <= MIN_INTERPOLATION_LEN {
            break;
        }
        let mid = expected.clamp(lower_bound, upper_bound - 1);
        let mid_id = oid_at_index(mid);
        let mid_key = key(mid_id);
        let skip = objects_between(mid_key);
        match cmp(mid_id) {
            Less => (upper_bound, expected) = (mid, mid.saturating_sub(skip).saturating_sub(1)),
            Equal => return Some(mid),
            Greater => (lower_bound, expected) = (mid + 1, (mid + 1).saturating_add(skip)),
        }
        if mid_key == id_key {
            // The key can't distinguish these IDs, so predicting again would only move one entry.
            break;
        }
    }

    // Bisect using indices
    while lower_bound < upper_bound {
        let mid = u32::midpoint(lower_bound, upper_bound);
        match cmp(oid_at_index(mid)) {
            Less => upper_bound = mid,
            Equal => return Some(mid),
            Greater => lower_bound = mid + 1,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::{FAN_LEN, lookup};

    #[test]
    fn lookup_bisects_when_the_interpolation_keys_match() {
        let count = 300u32;
        let ids: Vec<_> = (0..count)
            .map(|position| {
                let mut id = gix_hash::Kind::Sha1.null();
                id.as_mut_slice()[8..12].copy_from_slice(&position.to_be_bytes());
                id
            })
            .collect();
        let fan = [count; FAN_LEN];

        for (position, id) in (0..count).zip(&ids) {
            let probes = Cell::new(0);
            let found = lookup(id, &fan, |index| {
                probes.set(probes.get() + 1);
                &ids[index as usize]
            });
            assert_eq!(found, Some(position), "lookup still finds each ID in the cluster");
            assert!(
                probes.get() <= 10,
                "one prediction and at most nine bisection probes suffice"
            );
        }
    }
}
