use std::path::PathBuf;

use gix_error::{ErrorExt, Message, Result, ResultExt, corruption, message};

use crate::store_impl::packed;

impl AsRef<[u8]> for packed::Buffer {
    fn as_ref(&self) -> &[u8] {
        &self.data.as_ref()[self.offset..]
    }
}

impl AsRef<[u8]> for packed::Backing {
    fn as_ref(&self) -> &[u8] {
        match self {
            packed::Backing::InMemory(data) => data,
            packed::Backing::Mapped(map) => map,
        }
    }
}

/// Initialization
impl packed::Buffer {
    fn open_with_backing(mut backing: packed::Backing, path: PathBuf, object_hash: gix_hash::Kind) -> Result<Self> {
        let mut input = backing.as_ref();
        let header = if input.starts_with(b"#") {
            packed::decode::header(&mut input).map_err(|()| {
                corruption("The header could not be parsed, even though first line started with '#'").raise()
            })?
        } else {
            packed::decode::Header::default()
        };
        let mut offset = backing.as_ref().len() - input.len();
        if !header.sorted
            && let Some(sorted) = sort_if_needed(input, object_hash)?
        {
            backing = packed::Backing::InMemory(sorted);
            offset = 0;
        }
        Ok(packed::Buffer {
            offset,
            data: backing,
            path,
            object_hash,
            peeled: header.peeled,
        })
    }

    /// Open the file at `path`, parsing object ids as `object_hash`, and map it into memory if the file size is larger
    /// than `use_memory_map_if_larger_than_bytes`.
    ///
    /// In order to allow fast lookups and optimizations, the contents of the packed refs must be sorted.
    /// If the header doesn't declare them sorted, their order is checked and only out-of-order data is copied
    /// into a new, sorted memory buffer.
    ///
    /// I/O failures include [metadata](gix_error::Error::metadata()) `path` (native path), the packed-refs file.
    pub fn open(path: PathBuf, use_memory_map_if_larger_than_bytes: u64, object_hash: gix_hash::Kind) -> Result<Self> {
        let file = std::fs::File::open(&path)
            .or_raise(|| Message::new("Could not open packed refs").with("path", path.as_path()))?;
        Self::from_file(file, path, use_memory_map_if_larger_than_bytes, object_hash)
    }

    pub(in crate::store_impl) fn from_file(
        mut file: std::fs::File,
        path: PathBuf,
        use_memory_map_if_larger_than_bytes: u64,
        object_hash: gix_hash::Kind,
    ) -> Result<Self> {
        use std::io::Read;
        let backing = (|| -> std::io::Result<_> {
            Ok(if file.metadata()?.len() <= use_memory_map_if_larger_than_bytes {
                let mut data = Vec::new();
                file.read_to_end(&mut data)?;
                packed::Backing::InMemory(data)
            } else {
                packed::Backing::Mapped(
                    // SAFETY: Git replaces packed-refs rather than changing a mapped file in place.
                    #[expect(unsafe_code)]
                    unsafe {
                        memmap2::MmapOptions::new().map_copy_read_only(&file)?
                    },
                )
            })
        })()
        .or_raise(|| Message::new("Could not read packed refs").with("path", path.as_path()))?;
        Self::open_with_backing(backing, path, object_hash)
    }

    /// Open a buffer from `bytes`, which is the content of a typical `packed-refs` file, parsing object ids as
    /// `object_hash`.
    ///
    /// In order to allow fast lookups and optimizations, the contents of the packed refs must be sorted.
    /// If the header doesn't declare them sorted, their order is checked and they are sorted only if needed.
    pub fn from_bytes(bytes: &[u8], object_hash: gix_hash::Kind) -> Result<Self> {
        let backing = packed::Backing::InMemory(bytes.into());
        Self::open_with_backing(backing, PathBuf::from("<memory>"), object_hash)
    }
}

/// Return `Ok(None)` if the records are already sorted by refname (including empty input), so the caller
/// can keep the original backing. Return `Ok(Some(bytes))` if reordering was needed; the new buffer
/// contains the records copied verbatim in sorted order, without a header. Return `Err` for malformed input.
fn sort_if_needed(input: &[u8], object_hash: gix_hash::Kind) -> Result<Option<Vec<u8>>> {
    let mut iter = packed::Iter::new(input, object_hash)
        .or_raise(|| message("Could not iterate packed refs without the sorted trait"))?;
    let mut records = Vec::new();
    let mut ordered = true;
    while let Some(entry) = iter.next_with_record() {
        let (reference, record) = entry?;
        let name = reference.name.as_bstr();
        ordered = ordered && records.last().is_none_or(|(previous, _)| *previous <= name);
        records.push((name, record));
    }
    if ordered {
        return Ok(None);
    }

    records.sort_by_key(|(name, _)| *name);
    let mut sorted = Vec::with_capacity(input.len());
    for (_, record) in records {
        sorted.extend_from_slice(record);
    }
    Ok(Some(sorted))
}
