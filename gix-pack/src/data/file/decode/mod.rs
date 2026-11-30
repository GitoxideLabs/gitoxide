use gix_error::{OptionExt, ResourceExhaustionKind, Result, ResultExt, bail, corruption, message};

use crate::data::{DecodeLimits, Entry};

///
pub mod entry;
///
pub mod header;

/// Convert a declared size to the host's buffer size type without truncation.
pub(crate) fn decoded_size(size: u64) -> Result<usize> {
    usize::try_from(size).or_raise(|| allocation_error(ResourceExhaustionKind::AllocationFailure))
}

impl DecodeLimits {
    /// Reject a workspace requiring `size` payload bytes if it exceeds [`Self::max_decode_workspace_bytes`].
    pub fn check_workspace_size(self, size: u64) -> Result<()> {
        check_size("Decode workspace", size, self.max_decode_workspace_bytes)
    }

    pub(crate) fn check_entry(self, entry: &Entry) -> Result<()> {
        check_size("Pack entry", entry.decompressed_size, self.max_entry_bytes)
    }

    pub(crate) fn entry_size(self, entry: &Entry) -> Result<usize> {
        self.check_entry(entry)?;
        decoded_size(entry.decompressed_size)
    }

    /// Check and return the combined size of the required payload buffers.
    pub(crate) fn workspace_size(self, sizes: &[usize]) -> Result<usize> {
        let size = sizes
            .iter()
            .try_fold(0usize, |sum, &size| sum.checked_add(size))
            .ok_or_raise(|| allocation_error(ResourceExhaustionKind::AllocationFailure))?;
        self.check_workspace_size(size as u64)?;
        Ok(size)
    }
}

fn check_size(what: &str, size: u64, limit: Option<u64>) -> Result<()> {
    if let Some(limit) = limit
        && size > limit
    {
        bail!(
            message!("{what} size exceeds the configured limit")
                .with("size", size)
                .with("limit", limit)
                .allocation_limit()
        );
    }
    Ok(())
}

/// Decode one complete stream into a reusable vector of the exact output size.
pub(crate) fn decompress_into_vec(
    input: &[u8],
    inflate: &mut gix_zlib::Inflate,
    size: usize,
    out: &mut Vec<u8>,
) -> Result<usize> {
    try_resize(out, size)?;
    decompress_into_slice(input, inflate, out)
}

/// Decode a complete stream that must produce exactly `out.len()` bytes.
pub(crate) fn decompress_into_slice(input: &[u8], inflate: &mut gix_zlib::Inflate, out: &mut [u8]) -> Result<usize> {
    inflate.reset();
    let (status, consumed, written) = inflate
        .once(input, out)
        .or_raise(|| message("Failed to decompress pack entry"))?;
    if status != gix_zlib::Status::StreamEnd || written != out.len() {
        bail!(corruption(
            "Pack entry is truncated: pack entry decompressed size does not match entry header",
        ));
    }
    Ok(consumed)
}

/// Reserve fallibly before growing the output buffer.
pub(crate) fn try_resize(out: &mut Vec<u8>, len: usize) -> Result {
    let additional = len.saturating_sub(out.len());
    out.try_reserve(additional)
        .or_raise(|| allocation_error(ResourceExhaustionKind::AllocationFailure))?;
    out.resize(len, 0);
    Ok(())
}

/// Brent's cycle detection keeps one exponentially spaced checkpoint instead of allocating
/// a visited-offset set on every header or object lookup.
struct DeltaCycle {
    checkpoint: u64,
    distance: usize,
    interval: usize,
}

impl DeltaCycle {
    fn new(offset: u64) -> Self {
        Self {
            checkpoint: offset,
            distance: 0,
            interval: 1,
        }
    }

    fn check(&mut self, offset: u64) -> Result {
        if offset == self.checkpoint {
            bail!(gix_error::corruption("A pack delta chain contains a cycle"));
        }
        self.distance += 1;
        if self.distance == self.interval {
            self.checkpoint = offset;
            self.interval = self.interval.saturating_mul(2);
            self.distance = 0;
        }
        Ok(())
    }
}

/// A ref-delta base that could not be resolved.
///
/// Its source is a classification-only [`gix_error::ClassificationMarker`].
/// Use [`gix_error::classify()`] or `is_not_found()` on [`gix_error::Exn`] and [`gix_error::Error`] to check the
/// classification, without depending on the concrete diagnostic type. Downcast to this type for the base object ID.
#[derive(Debug)]
pub struct DeltaBaseUnresolved(
    /// The object ID named by the ref-delta.
    pub gix_hash::ObjectId,
);

impl std::fmt::Display for DeltaBaseUnresolved {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "A delta chain could not be followed as the ref base with id {} could not be found",
            self.0
        )
    }
}

impl std::error::Error for DeltaBaseUnresolved {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(const { &gix_error::ClassificationMarker::NOT_FOUND })
    }
}

#[cold]
pub(super) fn allocation_error(kind: gix_error::ResourceExhaustionKind) -> gix_error::Message {
    gix_error::resource_exhaustion(kind, "Entry too large to fit in memory")
}
