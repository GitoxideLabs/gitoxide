use gix_error::Result;
use gix_error::{ResultExt, bail, corruption, message};

use crate::{Inflate, Status};

impl Default for Inflate {
    fn default() -> Self {
        Self {
            state: Box::new(sirocco::inflate::Decoder::new(sirocco::Format::Zlib)),
            done: false,
        }
    }
}

impl Inflate {
    /// Decompress the zlib stream at the start of `input` into `out`, returning `(status, consumed_in, written_out)`.
    ///
    /// Pass the complete compressed stream as `input`. Running out of input before the stream ends is an error.
    /// If the whole decompressed stream fits in `out`, the status is [`Status::StreamEnd`]. If `out` fills first,
    /// continue with [`Self::rest()`] using `&input[consumed_in..]` and `&out[..written_out]`.
    /// Requires a fresh instance or a call to [`Self::reset()`] before starting another stream.
    pub fn once(&mut self, input: &[u8], out: &mut [u8]) -> Result<(Status, usize, usize)> {
        self.decode(input, out)
    }

    fn decode(&mut self, input: &[u8], out: &mut [u8]) -> Result<(Status, usize, usize)> {
        let p = match self.state.decompress(input, out, true) {
            Err(sirocco::inflate::Error::BufferFull) => return Ok((Status::BufError, 0, 0)),
            result => result
                .map_err(sirocco_error)
                .or_raise(|| message("Could not decode zip stream"))?,
        };
        self.done = p.done;
        let status = if p.done { Status::StreamEnd } else { Status::Ok };
        Ok((status, p.consumed, p.output.len()))
    }

    /// Finish decompressing the zlib stream started by [`Self::once()`].
    ///
    /// Pass all remaining compressed bytes in `input`, starting at the first call's `consumed_in` offset.
    /// `prefix` contains exactly the bytes the first call wrote. `out` is cleared first and receives all
    /// decompressed bytes after the first `skip` bytes.
    ///
    /// `skip` must not exceed `prefix.len()`, and `len` must fit at least `prefix[skip..]`.
    /// Returns an error if the stream cannot reach its end, for example because the input is incomplete or the output
    /// would exceed `len` bytes.
    /// If the first call already finished the stream, `out` contains only `prefix[skip..]`, and `input` is unchanged.
    ///
    /// On success, returns `out.len()`, including the bytes copied from `prefix[skip..]`, and advances `input` past
    /// the end of the zlib stream, leaving any trailing bytes unread.
    pub fn rest(
        &mut self,
        input: &mut &[u8],
        prefix: &[u8],
        skip: usize,
        out: &mut Vec<u8>,
        len: usize,
    ) -> Result<usize> {
        out.clear();
        if self.done {
            out.extend_from_slice(&prefix[skip..]);
            return Ok(out.len());
        }
        // The decoder needs the output so far in front of where it writes.
        out.resize(skip + len, 0);
        out[..prefix.len()].copy_from_slice(prefix);
        let (status, consumed, written) = self.decode(input, out)?;
        *input = &input[consumed..];
        let output_len = prefix.len() + written - skip;
        out.drain(..skip);
        out.truncate(output_len);
        if status != Status::StreamEnd {
            bail!(corruption("Zlib stream did not reach its end"));
        }
        Ok(output_len)
    }

    /// Ready this instance for decoding another data stream.
    pub fn reset(&mut self) {
        self.state.reset();
        self.done = false;
    }
}

fn sirocco_error(err: sirocco::inflate::Error) -> gix_error::Error {
    match err {
        sirocco::inflate::Error::PresetDictionary => {
            message("Decompressing this input requires a dictionary").validation_error()
        }
        sirocco::inflate::Error::BadData | sirocco::inflate::Error::ChecksumMismatch => {
            message("Invalid input data").corrupted_error()
        }
        sirocco::inflate::Error::Truncated => message("Truncated input data").corrupted_error(),
        _ => message("stream error").into(),
    }
}
