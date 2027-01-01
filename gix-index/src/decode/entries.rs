use std::ops::Range;

use bstr::ByteSlice;
use gix_error::{OptionExt, Result};

use crate::{
    Entry, Version,
    decode::header,
    entry,
    util::{read_u32, split_at_byte_exclusive, var_int},
};

/// a guess directly from git sources
pub const AVERAGE_V4_DELTA_PATH_LEN_IN_BYTES: usize = 80;

pub struct Outcome {
    pub is_sparse: bool,
}

fn entries_block_size_in_bytes(
    on_disk_size: usize,
    offset_to_extensions: Option<usize>,
    object_hash: gix_hash::Kind,
) -> usize {
    offset_to_extensions
        .unwrap_or_else(|| on_disk_size.saturating_sub(object_hash.len_in_bytes()))
        .saturating_sub(header::SIZE)
}

const fn on_disk_entry_sans_path(object_hash: gix_hash::Kind) -> usize {
    8 + // ctime
    8 + // mtime
    (4 * 6) + // various stat fields
    2 + // flag, ignore extended flag as we'd rather overallocate a bit
    object_hash.len_in_bytes()
}

/// Return a lower bound for the number of on-disk bytes one entry must occupy,
/// based on `object_hash` and `version`.
///
/// This is used to reject impossible entry counts and to cap estimates derived from untrusted data.
/// For V2/V3, entries are padded to 8-byte boundaries, so the fixed payload is rounded up to the
/// next multiple of 8. For V4, paths are delta-encoded, but each entry still
/// needs at least a one-byte strip-length varint plus the trailing NUL of the path suffix, hence
/// `size + 2`.
const fn min_entry_size_in_bytes(object_hash: gix_hash::Kind, version: Version) -> usize {
    let size = on_disk_entry_sans_path(object_hash);
    match version {
        Version::V2 | Version::V3 => size.next_multiple_of(8),
        Version::V4 => size + 2,
    }
}

/// Compute an upper bound for how many entries can physically fit into the on-disk entries block.
///
/// The entries block is the index payload after the header and before extensions or, if there are no
/// extensions, before the trailing checksum. We divide that byte budget by [`min_entry_size_in_bytes()`]
/// to obtain the largest plausible entry count for the declared index version. This is intentionally a
/// coarse upper bound used to reject corrupt headers that claim more entries than the remaining bytes
/// could possibly encode.
pub fn max_entries_possible(
    on_disk_size: usize,
    offset_to_extensions: Option<usize>,
    object_hash: gix_hash::Kind,
    version: Version,
) -> usize {
    entries_block_size_in_bytes(on_disk_size, offset_to_extensions, object_hash)
        / min_entry_size_in_bytes(object_hash, version)
}
pub fn estimate_path_storage_requirements_in_bytes(
    num_entries: u32,
    on_disk_size: usize,
    offset_to_extensions: Option<usize>,
    object_hash: gix_hash::Kind,
    version: Version,
) -> usize {
    let size_of_entries_block = entries_block_size_in_bytes(on_disk_size, offset_to_extensions, object_hash);
    match version {
        Version::V3 | Version::V2 => {
            // V2/V3 store full paths in the entries block, so whatever remains after subtracting the fixed
            // entry header portion is an upper bound for path bytes we may copy into memory.
            size_of_entries_block.saturating_sub(num_entries as usize * on_disk_entry_sans_path(object_hash))
        }
        Version::V4 => size_of_entries_block
            // V4 stores delta-compressed paths on disk. Subtract the minimum per-entry non-path payload to
            // validate how many on-disk bytes could plausibly remain for path suffixes at all.
            .saturating_sub(num_entries as usize * (on_disk_entry_sans_path(object_hash) + 2))
            // The in-memory backing stores expanded paths, so the on-disk remainder is not a good estimate by
            // itself. Keep the historic per-entry heuristic, but clamp it to what the entries block can plausibly
            // contain so corrupt entry counts cannot drive an excessive preallocation.
            .min(num_entries as usize * AVERAGE_V4_DELTA_PATH_LEN_IN_BYTES),
    }
}

/// Note that `data` must point to the beginning of the entries, right past the header.
pub fn chunk<'a>(
    mut data: &'a [u8],
    mut emit: impl FnMut(Entry),
    path_backing: &mut Vec<u8>,
    num_entries: u32,
    object_hash: gix_hash::Kind,
    version: Version,
) -> Result<(Outcome, &'a [u8])> {
    let mut is_sparse = false;
    let has_delta_paths = version == Version::V4;
    let mut prev_path = None;

    for idx in 0..num_entries {
        let (entry, remaining) = load_one(
            data,
            path_backing,
            object_hash.len_in_bytes(),
            has_delta_paths,
            prev_path,
        )
        .ok_or_raise(|| gix_error::message!("Could not parse entry at index {idx}").corrupted())?;

        data = remaining;
        is_sparse |= entry.mode.is_sparse();
        // TODO: entries are actually in an intrusive collection, with path as key. Could be set for us. This affects 'ignore_case' which we
        //       also don't yet handle but probably could, maybe even smartly with the collection.
        //       For now it's unclear to me how they access the index, they could iterate quickly, and have fast access by path.
        prev_path = Some(entry.path.clone());
        emit(entry);
    }

    Ok((Outcome { is_sparse }, data))
}

/// Decode contiguous groups of IEOT blocks, preserving the order of both entries and paths.
pub(super) fn parallel(
    data: &[u8],
    blocks: &[crate::extension::index_entry_offset_table::Offset],
    count: usize,
    object_hash: gix_hash::Kind,
    version: Version,
    threads: usize,
) -> Result<super::EntriesOutcome> {
    use gix_error::{ResultExt, bail, corruption, message};

    // Validate the partition before using the counts to divide uninitialized storage.
    let offset = |idx: usize| {
        blocks
            .get(idx)
            .map_or(data.len(), |b| b.from_beginning_of_file as usize)
    };
    let mut remaining = count;
    let min_size = min_entry_size_in_bytes(object_hash, version);
    for (idx, block) in blocks.iter().enumerate() {
        let n = block.num_entries as usize;
        if n == 0 || n > remaining {
            bail!(corruption("Invalid index offset table entry count"));
        }
        if offset(idx + 1).saturating_sub(offset(idx)) / min_size < n {
            bail!(corruption("Invalid index entry block range"));
        }
        remaining -= n;
    }
    if remaining != 0 || offset(0) != header::SIZE {
        bail!(corruption("Index offset table does not cover all entries"));
    }

    let mut entries = super::vec_with_capacity::<Entry>(count)?;
    const { assert!(!std::mem::needs_drop::<Entry>()) };
    let parts = gix_parallel::threads(|scope| -> Result<Vec<_>> {
        let mut workers = Vec::new();
        let mut start = 0;
        let mut slots = &mut entries.spare_capacity_mut()[..count];
        // Keep whole blocks together. V4 restarts prefix compression at every block.
        for id in 0..threads.min(blocks.len()) {
            let end = start + (blocks.len() - start).div_ceil(threads - id);
            let group = &blocks[start..end];
            let n = group.iter().map(|b| b.num_entries as usize).sum();
            let (records, rest) = slots.split_at_mut(n);
            slots = rest;
            let work = gix_trace::in_thread(move || -> Result<_> {
                let mut records = records.iter_mut();
                let path_capacity = match version {
                    Version::V4 => n.saturating_mul(AVERAGE_V4_DELTA_PATH_LEN_IN_BYTES),
                    Version::V2 | Version::V3 => offset(end) - offset(start) - n * on_disk_entry_sans_path(object_hash),
                };
                let mut path_backing = super::vec_with_capacity(path_capacity)?;
                let mut is_sparse = false;
                for (idx, block) in (start..end).zip(group) {
                    let input = &data[offset(idx)..offset(idx + 1)];
                    let (out, tail) = chunk(
                        input,
                        |entry| {
                            records.next().expect("one slot per declared entry").write(entry);
                        },
                        &mut path_backing,
                        block.num_entries,
                        object_hash,
                        version,
                    )?;
                    if !tail.is_empty() {
                        bail!(corruption("Index entry block has trailing bytes"));
                    }
                    is_sparse |= out.is_sparse;
                }
                assert_eq!(records.len(), 0);
                Ok((n, path_backing, is_sparse))
            });
            start = end;
            workers.push(
                gix_parallel::build_thread()
                    .name(format!("gix-index.read-entries.{id}"))
                    .spawn_scoped(scope, work)
                    .or_raise(|| message("Could not start index entry decoder"))?,
            );
        }
        assert!(slots.is_empty());
        workers
            .into_iter()
            .map(|worker| worker.join().expect("entry decoder did not panic"))
            .collect()
    })?;
    // SAFETY: the workers exhausted their entry slots and all returned successfully.
    #[allow(unsafe_code)]
    unsafe {
        entries.set_len(count);
    }
    // Only now do we know the exact expanded lengths. Copy paths and rebase
    // each worker's entries concurrently, keeping a single packed path buffer.
    let size = parts
        .iter()
        .try_fold(0usize, |len, (_, paths, _)| len.checked_add(paths.len()))
        .ok_or_raise(|| corruption("Index paths exceed address space"))?;
    let mut path_backing = super::vec_with_capacity::<u8>(size)?;
    let mut is_sparse = false;
    gix_parallel::threads(|scope| -> Result<()> {
        let mut records = entries.as_mut_slice();
        let mut paths = &mut path_backing.spare_capacity_mut()[..size];
        for (n, bytes, sparse) in parts {
            let offset = size - paths.len();
            let (dst, rest) = paths.split_at_mut(bytes.len());
            paths = rest;
            let (slots, rest) = records.split_at_mut(n);
            records = rest;
            is_sparse |= sparse;
            gix_parallel::build_thread()
                .spawn_scoped(
                    scope,
                    gix_trace::in_thread(move || {
                        dst.write_copy_of_slice(&bytes);
                        if offset != 0 {
                            for entry in slots {
                                entry.path.start += offset;
                                entry.path.end += offset;
                            }
                        }
                    }),
                )
                .or_raise(|| message("Could not start index entry merge"))?;
        }
        assert!(records.is_empty() && paths.is_empty());
        Ok(())
    })?;
    // SAFETY: both output slices were partitioned exactly and every worker filled its slices.
    #[allow(unsafe_code)]
    unsafe {
        path_backing.set_len(size);
    }
    Ok(super::EntriesOutcome {
        entries,
        path_backing,
        is_sparse,
    })
}

/// Try decoding separately validated V2 records in parallel when their encoded
/// widths and path lengths permit writing the output into disjoint slices.
pub(super) fn uniform_v2(
    data: &[u8],
    num_entries: usize,
    hash_len: usize,
    expected_entries_bytes: Option<usize>,
    num_threads: usize,
) -> Option<(super::EntriesOutcome, &[u8])> {
    let mut first_path = Vec::new();
    let (_, rest) = load_one(data, &mut first_path, hash_len, false, None)?;
    let name_len = first_path.len();
    if name_len == 0 {
        return None;
    }
    let width = data.len() - rest.len();
    let size = width.checked_mul(num_entries)?;
    let (encoded, extensions) = data.split_at_checked(size)?;
    if let Some(expected) = expected_entries_bytes {
        if expected != size {
            return None;
        }
    } else if extensions.len() != hash_len {
        // In a mixed-width index this guess usually lands inside the entries.
        // An optional extension starts with an uppercase signature and a size.
        let payload_size = u32::from_be_bytes(extensions.get(4..8)?.try_into().ok()?) as usize;
        if !extensions[0].is_ascii_uppercase() || payload_size > extensions.len().checked_sub(8 + hash_len)? {
            return None;
        }
    }

    let _span = gix_trace::detail!("decode_uniform_v2_entries");
    let threads = num_threads.min(8);
    let chunk_size = num_entries.div_ceil(threads);
    let paths_len = name_len.checked_mul(num_entries)?;
    let mut entries = super::vec_with_capacity::<Entry>(num_entries).ok()?;
    let mut path_backing = super::vec_with_capacity::<u8>(paths_len).ok()?;
    // An unsuccessful trial may leave slots initialized but outside the vector length.
    // Entry contains only inline data, so abandoning those slots needs no destructors.
    const { assert!(!std::mem::needs_drop::<Entry>()) };
    let is_sparse = gix_parallel::threads(|scope| {
        let mut workers = Vec::new();
        let slices = entries.spare_capacity_mut()[..num_entries]
            .chunks_mut(chunk_size)
            .zip(path_backing.spare_capacity_mut()[..paths_len].chunks_mut(chunk_size * name_len))
            .zip(encoded.chunks(chunk_size * width));
        for (id, ((records, paths), encoded)) in slices.enumerate() {
            workers.push(
                gix_parallel::build_thread()
                    .spawn_scoped(scope, move || {
                        let mut path = Vec::with_capacity(name_len);
                        let mut start = id * chunk_size * name_len;
                        let mut is_sparse = false;
                        for ((record, path_out), encoded) in records
                            .iter_mut()
                            .zip(paths.chunks_exact_mut(name_len))
                            .zip(encoded.chunks_exact(width))
                        {
                            path.clear();
                            let (mut entry, rest) = load_one(encoded, &mut path, hash_len, false, None)?;
                            if !rest.is_empty() || path.len() != name_len {
                                return None;
                            }
                            let end = start + name_len;
                            entry.path = start..end;
                            start = end;
                            is_sparse |= entry.mode.is_sparse();
                            record.write(entry);
                            path_out.write_copy_of_slice(&path);
                        }
                        Some(is_sparse)
                    })
                    .ok()?,
            );
        }
        let mut is_sparse = false;
        for worker in workers {
            is_sparse |= worker.join().ok()??;
        }
        Some(is_sparse)
    })?;
    // Each successful worker initialized its entire output slice. The chunk
    // counts agree because encoded entries and paths have proven uniform widths.
    #[allow(unsafe_code)]
    unsafe {
        entries.set_len(num_entries);
        path_backing.set_len(paths_len);
    }
    Some((
        super::EntriesOutcome {
            entries,
            path_backing,
            is_sparse,
        },
        extensions,
    ))
}

/// Note that `prev_path` is only useful if the version is V4
fn load_one<'a>(
    data: &'a [u8],
    path_backing: &mut Vec<u8>,
    hash_len: usize,
    has_delta_paths: bool,
    prev_path: Option<Range<usize>>,
) -> Option<(Entry, &'a [u8])> {
    let input_len = data.len();
    let (ctime_secs, data) = read_u32(data)?;
    let (ctime_nsecs, data) = read_u32(data)?;
    let (mtime_secs, data) = read_u32(data)?;
    let (mtime_nsecs, data) = read_u32(data)?;
    let (dev, data) = read_u32(data)?;
    let (ino, data) = read_u32(data)?;
    let (mode, data) = read_u32(data)?;
    let (uid, data) = read_u32(data)?;
    let (gid, data) = read_u32(data)?;
    let (size, data) = read_u32(data)?;
    let (hash, data) = data.split_at_checked(hash_len)?;
    let (flags, data) = read_u16(data)?;
    let flags = entry::at_rest::Flags::from_bits_retain(flags);
    let (flags, data) = if flags.contains(entry::at_rest::Flags::EXTENDED) {
        let (extended_flags, data) = read_u16(data)?;
        let extended_flags = entry::at_rest::FlagsExtended::from_bits(extended_flags)?;
        let extended_flags = extended_flags.to_flags()?;
        (flags.to_memory() | extended_flags, data)
    } else {
        (flags.to_memory(), data)
    };

    let start = path_backing.len();
    let data = if has_delta_paths {
        let (strip_len, data) = var_int(data)?;
        if let Some(prev_path) = prev_path {
            let end = prev_path.end.checked_sub(strip_len.try_into().ok()?)?;
            if end < prev_path.start {
                return None;
            }
            path_backing.extend_from_within(prev_path.start..end);
        }

        let (path, data) = split_at_byte_exclusive(data, 0)?;
        path_backing.extend_from_slice(path);

        data
    } else {
        let path_len = if flags.contains(entry::Flags::PATH_LEN) {
            data.find_byte(0)?
        } else {
            (flags.bits() & entry::Flags::PATH_LEN.bits()) as usize
        };
        let (path, data) = data.split_at_checked(path_len)?;
        // The terminator counts toward the 1–8 bytes of entry-relative padding.
        let padding_len = 8 - (input_len - data.len()) % 8;
        let data = data.get(padding_len..)?;

        // TODO(perf): for some reason, this causes tremendous `memmove` time even though the backing
        //             has enough capacity most of the time.
        path_backing.extend_from_slice(path);
        data
    };
    let path_range = start..path_backing.len();

    Some((
        Entry {
            stat: entry::Stat {
                ctime: entry::stat::Time {
                    secs: ctime_secs,
                    nsecs: ctime_nsecs,
                },
                mtime: entry::stat::Time {
                    secs: mtime_secs,
                    nsecs: mtime_nsecs,
                },
                dev,
                ino,
                uid,
                gid,
                size,
            },
            id: gix_hash::ObjectId::from_bytes_or_panic(hash),
            flags: flags & !entry::Flags::PATH_LEN,
            // This forces us to add the bits we need before being able to use them.
            mode: entry::Mode::from_bits_truncate(mode),
            path: path_range,
        },
        data,
    ))
}

#[inline]
fn read_u16(data: &[u8]) -> Option<(u16, &[u8])> {
    data.split_at_checked(2)
        .map(|(num, data)| (u16::from_be_bytes(num.try_into().unwrap()), data))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_offset_tables_cannot_leave_uninitialized_entries() {
        use crate::extension::index_entry_offset_table::Offset;

        let hash = gix_testtools::object_hash();
        let width = min_entry_size_in_bytes(hash, Version::V2);
        let data = vec![0; header::SIZE + 2 * width + 1];
        let block = |start: usize, num_entries| Offset {
            from_beginning_of_file: start as u32,
            num_entries,
        };
        let first = block(header::SIZE, 1);
        let second = header::SIZE + width;
        for invalid in [
            block(second, 0),
            block(second, u32::MAX),
            block(second - 1, 1),
            block(second + 1, 1),
            block(data.len() + 1, 1),
        ] {
            assert!(
                parallel(&data, &[first, invalid], 2, hash, Version::V2, 2).is_err(),
                "reject {invalid:?}"
            );
        }
        assert!(
            parallel(&data, &[first, block(second, 1)], 3, hash, Version::V2, 2).is_err(),
            "all declared entries need a block"
        );
    }

    #[test]
    fn uniform_records_match_serial_decoding_and_reject_mixed_paths() -> gix_testtools::TestResult {
        let object_hash = gix_testtools::object_hash();
        let hash_len = object_hash.len_in_bytes();
        let encoded = |paths: &[&[u8]]| {
            let mut data = Vec::new();
            for (n, path) in paths.iter().enumerate() {
                let start = data.len();
                data.extend_from_slice(&[0; 40]);
                data[start + 24..start + 28].copy_from_slice(&0o100644_u32.to_be_bytes());
                data[start + 8..start + 12].copy_from_slice(&(n as u32).to_be_bytes());
                data.resize(data.len() + hash_len, n as u8);
                data.extend_from_slice(&(path.len() as u16).to_be_bytes());
                data.extend_from_slice(path);
                let width = (data.len() - start + 1).next_multiple_of(8);
                data.resize(start + width, 0);
            }
            data.resize(data.len() + hash_len, 0);
            data
        };
        let sample = encoded(&[b"d/first", b"d/other", b"e/first", b"e/other", b"f/first"]);
        let (parallel, trailing) = uniform_v2(&sample, 5, hash_len, None, 2).expect("all records have equal widths");
        let mut serial_entries = Vec::new();
        let mut serial_paths = Vec::new();
        let (serial, serial_trailing) = chunk(
            &sample,
            |e| serial_entries.push(e),
            &mut serial_paths,
            5,
            object_hash,
            Version::V2,
        )?;
        assert_eq!(parallel.entries, serial_entries, "all entries and path ranges agree");
        assert_eq!(parallel.path_backing, serial_paths, "path backing is contiguous");
        assert_eq!(parallel.is_sparse, serial.is_sparse, "sparse detection is preserved");
        assert_eq!(
            trailing, serial_trailing,
            "both decoders consume the entire entry block"
        );

        let mixed = encoded(&[b"d/first", b"d/short", b"e/longer", b"e/other", b"f/first"]);
        assert!(
            uniform_v2(&mixed, 5, hash_len, None, 2).is_none(),
            "a different path length rejects the trial even when the padded entry width matches"
        );
        Ok(())
    }
}
