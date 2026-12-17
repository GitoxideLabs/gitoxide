use gix_error::Result;
use std::{cmp::Ordering, collections::HashSet};

use gix_error::{Message, OptionExt, ResultExt, bail, corruption, message};

use crate::store_impls::loose::{HEADER_MAX_SIZE, Store};

/// Object lookup
impl Store {
    /// Returns true if the given id is contained in our repository.
    pub fn contains(&self, id: &gix_hash::oid) -> bool {
        debug_assert_eq!(self.object_hash, id.kind());
        self.object_path(id).is_file()
    }

    /// Given a `prefix`, find an object that matches it uniquely within this loose object
    /// database as `Ok(Some(Ok(<oid>)))`.
    /// If there is more than one object matching the object `Ok(Some(Err(()))` is returned.
    ///
    /// Finally, if no object matches, the return value is `Ok(None)`.
    ///
    /// The outer `Result` is to indicate errors during file system traversal.
    ///
    /// Pass `candidates` to obtain the set of all object ids matching `prefix`, with the same return value as
    /// one would have received if it remained `None`.
    pub fn lookup_prefix(
        &self,
        prefix: gix_hash::Prefix,
        mut candidates: Option<&mut HashSet<gix_hash::ObjectId>>,
    ) -> std::result::Result<Option<crate::store::prefix::lookup::Outcome>, crate::loose::iter::Error> {
        if prefix.hex_len() > self.object_hash.len_in_hex() {
            return Ok(None);
        }
        let single_directory_iter = crate::loose::Iter {
            inner: gix_fs::walkdir_new(&self.path.join(prefix.as_oid().to_hex_with_len(2).to_string()), false)
                .min_depth(1)
                .max_depth(1)
                .follow_links(false)
                .into_iter(),
            hash_hex_len: self.object_hash.len_in_hex(),
        };
        let mut candidate = None;
        for oid in single_directory_iter {
            let oid = match oid {
                Ok(oid) => oid,
                Err(err) => {
                    return match err.io_error() {
                        Some(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
                        None | Some(_) => Err(err),
                    };
                }
            };
            if prefix.cmp_oid(&oid) == Ordering::Equal {
                match &mut candidates {
                    Some(candidates) => {
                        candidates.insert(oid);
                    }
                    None => {
                        if candidate.is_some() {
                            return Ok(Some(Err(())));
                        }
                        candidate = Some(oid);
                    }
                }
            }
        }

        match &mut candidates {
            Some(candidates) => match candidates.len() {
                0 => Ok(None),
                1 => Ok(candidates.iter().next().copied().map(Ok)),
                _ => Ok(Some(Err(()))),
            },
            None => Ok(candidate.map(Ok)),
        }
    }

    /// Return the object identified by the given [`ObjectId`][gix_hash::ObjectId] if present in this database,
    /// writing its raw data into the given `out` buffer after checking the decode workspace limit.
    /// The zlib stream must produce exactly the declared body size and consume the entire loose object file.
    ///
    /// Returns `Err` if there was an error locating or reading the object. Returns `Ok<None>` if
    /// there was no such object.
    /// Failures include [metadata](gix_error::Error::metadata()) `path` (native path), the loose object file.
    pub fn try_find<'a>(&self, id: &gix_hash::oid, out: &'a mut Vec<u8>) -> Result<Option<gix_object::Data<'a>>> {
        debug_assert_eq!(self.object_hash, id.kind());
        self.find_inner(id, out)
            .or_raise(|| Message::new("Could not read loose object").with("path", self.object_path(id)))
    }

    /// Return only the decompressed size of the object and its kind without fully reading it into memory as tuple of `(size, kind)`.
    /// Returns `None` if `id` does not exist in the database.
    /// Failures include [metadata](gix_error::Error::metadata()) `path` (native path), the loose object file.
    pub fn try_header(&self, id: &gix_hash::oid) -> Result<Option<(u64, gix_object::Kind)>> {
        let path = self.object_path(id);
        let context = || Message::new("Could not read loose object header").with("path", path.as_path());
        let map = match self.map_loose_object(&path).or_raise(context)? {
            Some(map) => map,
            None => return Ok(None),
        };
        let mut header = [0_u8; HEADER_MAX_SIZE];
        let mut inflate = gix_zlib::Inflate::default();
        let (status, _consumed_in, consumed_out) = inflate.once(&map, &mut header).or_raise(context)?;

        if status == gix_zlib::Status::BufError {
            bail!(
                corruption(
                    "Could not read loose object header: the zlib status indicated an error, status was 'BufError'",
                )
                .with("path", path.as_path())
            );
        }
        let (kind, size, _header_size) = gix_object::decode::loose_header(&header[..consumed_out]).or_raise(context)?;
        Ok(Some((size, kind)))
    }

    /// Size mismatches retain [metadata](gix_error::Error::metadata()) `actual` and `expected` (unsigned inflated byte counts).
    fn find_inner<'a>(&self, id: &gix_hash::oid, out: &'a mut Vec<u8>) -> Result<Option<gix_object::Data<'a>>> {
        let path = self.object_path(id);
        let map = match self.map_loose_object(&path)? {
            Some(map) => map,
            None => return Ok(None),
        };
        let mut header = [0_u8; HEADER_MAX_SIZE];

        let mut inflate = gix_zlib::Inflate::default();
        let (status, consumed_in, consumed_out) = inflate.once(&map, &mut header)?;
        if status == gix_zlib::Status::BufError {
            bail!(corruption("The zlib status indicated an error, status was 'BufError'"));
        }
        if status != gix_zlib::Status::StreamEnd && consumed_out < header.len() {
            bail!(corruption("Zlib stream did not reach its end"));
        }

        let (kind, size, header_size) = gix_object::decode::loose_header(&header[..consumed_out])?;
        let body_prefix = &header[header_size..consumed_out];
        let prefix_size = body_prefix.len() as u64;
        if prefix_size > size || (status == gix_zlib::Status::StreamEnd && prefix_size != size) {
            return Err(size_mismatch(prefix_size, size));
        }

        gix_pack::data::DecodeLimits {
            max_decode_workspace_bytes: self.max_decode_workspace_bytes,
            ..Default::default()
        }
        .check_workspace_size(size)?;
        let allocation_error = || message!("Cannot store loose object of {size} bytes in memory").allocation_failure();
        let mut input = &map[consumed_in..];
        out.clear();
        if status == gix_zlib::Status::StreamEnd {
            out.try_reserve(body_prefix.len()).or_raise(allocation_error)?;
            out.extend_from_slice(body_prefix);
        } else {
            let body_len = usize::try_from(size).or_raise(allocation_error)?;
            // The decoder needs the header in its output buffer to resume inflation.
            let buffer_len = body_len.checked_add(header_size).ok_or_raise(allocation_error)?;
            out.try_reserve(buffer_len).or_raise(allocation_error)?;
            let actual = inflate.rest(&mut input, &header[..consumed_out], header_size, out, body_len)?;
            if actual != body_len {
                return Err(size_mismatch(actual as u64, size));
            }
        }
        if !input.is_empty() {
            bail!(corruption("Garbage at end of loose object"));
        }
        Ok(Some(gix_object::Data {
            kind,
            object_hash: id.kind(),
            data: out,
        }))
    }

    fn map_loose_object(&self, path: &std::path::Path) -> Result<Option<memmap2::Mmap>> {
        let map = match mmap::read_only(path) {
            Ok(map) => map,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => bail!(err),
        };
        if map.is_empty() {
            bail!(gix_error::corruption("Empty loose object file"));
        }
        Ok(Some(map))
    }
}

mod mmap {
    use std::path::Path;

    pub fn read_only(path: &Path) -> std::io::Result<memmap2::Mmap> {
        let file = std::fs::File::open(path)?;
        // SAFETY: we have to take the risk of somebody changing the file underneath. Git never writes into the same file.
        #[allow(unsafe_code)]
        unsafe {
            memmap2::MmapOptions::new().map_copy_read_only(&file)
        }
    }
}

/// Report invalid inflation sizes in [metadata](gix_error::Error::metadata()) `actual` and `expected` (unsigned byte
/// counts).
fn size_mismatch(actual: u64, expected: u64) -> gix_error::Error {
    gix_error::message("Loose object size mismatch: invalid size of inflated loose object")
        .with("actual", actual)
        .with("expected", expected)
        .corrupted_error()
}
