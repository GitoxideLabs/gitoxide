use filetime::FileTime;

use gix_error::{Result, ResultExt, bail, corruption, message};

use crate::{Entry, State, Version, entry, extension};

mod entries;
///
pub mod header;

use crate::util::read_u32;

/// Options to define how to decode an index state [from bytes][State::from_bytes()].
#[derive(Debug, Default, Clone, Copy)]
pub struct Options {
    /// Limit the number of index decoding threads independently of status I/O workers.
    /// Use `Some(1)` for serial decoding. Both `Some(0)` and `None` use the number of logical cores.
    ///
    /// This applies to loading extensions in parallel to entries if the common EOIE extension is available.
    /// Entries can load in parallel with IEOT, or when a large V2 index has fixed-width entries.
    pub thread_limit: Option<usize>,
    /// Only load extensions in a separate thread when their size exceeds this many bytes.
    /// When entries could use all available threads, prioritize them unless the extensions
    /// are larger than one thread's share of the entries.
    pub min_extension_block_in_bytes_for_threading: usize,
    /// Set the expected hash of this index if we are read as part of a `link` extension.
    ///
    /// We will abort reading this file if it doesn't match.
    pub expected_checksum: Option<gix_hash::ObjectId>,
}

impl State {
    /// Decode an index state from `data` and store `timestamp` in the resulting instance for pass-through, assuming `object_hash`
    /// to be used through the file. Also return the stored hash over all bytes in `data` or `None` if none was written due to `index.skipHash`.
    pub fn from_bytes(
        data: &[u8],
        timestamp: FileTime,
        object_hash: gix_hash::Kind,
        _options @ Options {
            thread_limit,
            min_extension_block_in_bytes_for_threading,
            expected_checksum,
        }: Options,
    ) -> Result<(Self, Option<gix_hash::ObjectId>)> {
        let _span = gix_trace::detail!("gix_index::State::from_bytes()", options = ?_options);
        let (version, num_entries, post_header_data) = header::decode(data, object_hash)?;
        let start_of_extensions = extension::end_of_index_entry::decode(data, object_hash)?;
        if num_entries as usize > entries::max_entries_possible(data.len(), start_of_extensions, object_hash, version) {
            bail!(corruption(
                "Declared entry count exceeds possible entries for file size"
            ));
        }

        let mut num_threads = gix_parallel::num_threads(thread_limit);
        let path_backing_buffer_size = entries::estimate_path_storage_requirements_in_bytes(
            num_entries,
            data.len(),
            start_of_extensions,
            object_hash,
            version,
        );
        let uniform_entries = (num_threads > 1 && version == Version::V2 && num_entries >= 131_072)
            .then(|| {
                entries::uniform_v2(
                    post_header_data,
                    num_entries as usize,
                    object_hash.len_in_bytes(),
                    start_of_extensions.and_then(|offset| offset.checked_sub(header::SIZE)),
                    num_threads,
                )
            })
            .flatten();
        let (entries, ext, data) = match (uniform_entries, start_of_extensions) {
            (Some((entries, extensions)), _) => {
                let (ext, data) = extension::decode::all(extensions, object_hash)?;
                (entries, ext, data)
            }
            (None, Some(offset)) if num_threads > 1 => {
                let extensions_data = &data[offset..];
                let offsets = extension::index_entry_offset_table::find(extensions_data, object_hash)
                    .filter(|blocks| blocks.len() > 1);
                let spare_thread = offsets.as_ref().is_none_or(|blocks| blocks.len() < num_threads);
                let (entries, (ext, data)) = gix_parallel::threads(|scope| -> Result<_> {
                    let extension_loading = if extensions_data.len() > min_extension_block_in_bytes_for_threading
                        && (spare_thread || extensions_data.len() > offset / num_threads)
                    {
                        num_threads -= 1;
                        Some(
                            gix_parallel::build_thread()
                                .name("gix-index.from_bytes.load-extensions".into())
                                .spawn_scoped(
                                    scope,
                                    gix_trace::in_thread(|| extension::decode::all(extensions_data, object_hash)),
                                )
                                .or_raise(|| message("Could not start index extension decoder"))?,
                        )
                    } else {
                        None
                    };
                    let entries = match offsets.filter(|_| num_threads > 1) {
                        Some(blocks) => entries::parallel(
                            &data[..offset],
                            &blocks,
                            num_entries as usize,
                            object_hash,
                            version,
                            num_threads,
                        )?,
                        None => {
                            entries(
                                post_header_data,
                                path_backing_buffer_size,
                                num_entries,
                                object_hash,
                                version,
                            )?
                            .0
                        }
                    };
                    let extensions = match extension_loading {
                        Some(thread) => thread.join().expect("extension decoder did not panic")?,
                        None => extension::decode::all(extensions_data, object_hash)?,
                    };
                    Ok((entries, extensions))
                })?;
                (entries, ext, data)
            }
            (None, _) => {
                let (entries, data) = entries(
                    post_header_data,
                    path_backing_buffer_size,
                    num_entries,
                    object_hash,
                    version,
                )?;
                let (ext, data) = extension::decode::all(data, object_hash)?;
                (entries, ext, data)
            }
        };

        if data.len() != object_hash.len_in_bytes() {
            bail!(corruption(format!(
                "Index trailer should have been {} bytes long, but was {}",
                object_hash.len_in_bytes(),
                data.len()
            )));
        }

        let checksum = gix_hash::ObjectId::from_bytes_or_panic(data);
        let checksum = (!checksum.is_null()).then_some(checksum);
        if let Some((expected_checksum, actual_checksum)) = expected_checksum.zip(checksum) {
            actual_checksum
                .verify(&expected_checksum)
                .or_raise(|| message("Shared index checksum mismatch"))?;
        }
        let EntriesOutcome {
            entries,
            path_backing,
            mut is_sparse,
        } = entries;
        let extension::decode::Outcome {
            tree,
            link,
            resolve_undo,
            untracked,
            fs_monitor,
            is_sparse: is_sparse_from_ext, // a marker is needed in case there are no directories
            end_of_index,
            offset_table,
        } = ext;
        is_sparse |= is_sparse_from_ext;

        Ok((
            State {
                object_hash,
                timestamp,
                version,
                entries,
                path_backing,
                is_sparse,

                end_of_index_at_decode_time: end_of_index,
                offset_table_at_decode_time: offset_table,
                tree,
                link,
                resolve_undo,
                untracked,
                fs_monitor,
            },
            checksum,
        ))
    }
}

struct EntriesOutcome {
    pub entries: Vec<Entry>,
    pub path_backing: Vec<u8>,
    pub is_sparse: bool,
}

fn vec_with_capacity<T>(capacity: usize) -> Result<Vec<T>> {
    let mut vec = Vec::new();
    vec.try_reserve(capacity)
        .or_raise(|| message("Index data would require more memory than can be reserved").allocation_failure())?;
    Ok(vec)
}

fn entries(
    post_header_data: &[u8],
    path_backing_buffer_size: usize,
    num_entries: u32,
    object_hash: gix_hash::Kind,
    version: Version,
) -> Result<(EntriesOutcome, &[u8])> {
    let mut entries = vec_with_capacity(num_entries as usize)?;
    let mut path_backing = vec_with_capacity(path_backing_buffer_size)?;
    entries::chunk(
        post_header_data,
        |entry| entries.push(entry),
        &mut path_backing,
        num_entries,
        object_hash,
        version,
    )
    .map(|(entries::Outcome { is_sparse }, data): (entries::Outcome, &[u8])| {
        (
            EntriesOutcome {
                entries,
                path_backing,
                is_sparse,
            },
            data,
        )
    })
}

pub(crate) fn stat(data: &[u8]) -> Option<(entry::Stat, &[u8])> {
    let (ctime_secs, data) = read_u32(data)?;
    let (ctime_nsecs, data) = read_u32(data)?;
    let (mtime_secs, data) = read_u32(data)?;
    let (mtime_nsecs, data) = read_u32(data)?;
    let (dev, data) = read_u32(data)?;
    let (ino, data) = read_u32(data)?;
    let (uid, data) = read_u32(data)?;
    let (gid, data) = read_u32(data)?;
    let (size, data) = read_u32(data)?;
    Some((
        entry::Stat {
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
        data,
    ))
}
