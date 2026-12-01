use gix_error::Result;
use gix_error::{ResultExt, bail, corruption, message};

#[cfg(not(feature = "sirocco"))]
use crate::FlushDecompress;
use crate::{Inflate, Status};

#[cfg(feature = "sirocco")]
impl Default for Inflate {
    fn default() -> Self {
        Self {
            state: Box::new(sirocco::inflate::Decoder::new(sirocco::Format::Zlib)),
            sirocco_done: false,
        }
    }
}

impl Inflate {
    /// Decompress the zlib stream at the start of `input` into `out`, returning `(status, consumed_in, written_out)`.
    ///
    /// If `out` can hold the whole decompressed stream, the status is [`Status::StreamEnd`]. Otherwise this behaves
    /// like [`Self::prefix()`]. This may take multiple backend calls if the input or output exceeds the backend's limit.
    /// Cannot be run multiple times without [resetting](Self::reset()) in between.
    pub fn once(&mut self, input: &[u8], out: &mut [u8]) -> Result<(Status, usize, usize)> {
        #[cfg(not(feature = "sirocco"))]
        {
            // zlib-rs uses u32-sized input and output windows for each call.
            self.once_with_limit(input, out, u32::MAX as usize)
        }
        #[cfg(feature = "sirocco")]
        self.prefix(input, out)
    }

    #[cfg(not(feature = "sirocco"))]
    fn once_with_limit(&mut self, input: &[u8], out: &mut [u8], limit: usize) -> Result<(Status, usize, usize)> {
        if input.len().max(out.len()) <= limit {
            return self.prefix(input, out);
        }

        let (mut consumed, mut written) = (0usize, 0usize);
        loop {
            let input_end = consumed.saturating_add(limit).min(input.len());
            let output_end = written.saturating_add(limit).min(out.len());
            let (status, read, produced) = self.prefix(&input[consumed..input_end], &mut out[written..output_end])?;
            consumed += read;
            written += produced;
            if status == Status::StreamEnd || (read == 0 && produced == 0) {
                return Ok((status, consumed, written));
            }
        }
    }

    /// Decompress as much of the zlib stream at the start of `input` as fits into `out` in a single step,
    /// returning `(status, consumed_in, written_out)`.
    ///
    /// Requires a fresh instance or a call to [`Self::reset()`] before starting another stream.
    /// The decompression can be continued with [`Self::rest()`].
    pub fn prefix(&mut self, input: &[u8], out: &mut [u8]) -> Result<(Status, usize, usize)> {
        #[cfg(feature = "sirocco")]
        {
            let p = self
                .state
                .decompress(input, out, true)
                .map_err(sirocco_error)
                .or_raise(|| message("Could not decode zip stream"))?;
            self.sirocco_done = p.done;
            let status = if p.done { Status::StreamEnd } else { Status::Ok };
            Ok((status, p.consumed, p.output.len()))
        }
        #[cfg(not(feature = "sirocco"))]
        {
            let before_in = self.state.total_in();
            let before_out = self.state.total_out();
            let status = self
                .state
                .decompress(input, out, FlushDecompress::None)
                .or_raise(|| message("Could not decode zip stream"))?;
            Ok((
                status,
                (self.state.total_in() - before_in) as usize,
                (self.state.total_out() - before_out) as usize,
            ))
        }
    }

    /// Finish decompressing the zlib stream that [`Self::prefix()`] started, using `input` after the bytes it consumed.
    ///
    /// `prefix` is what `prefix()` wrote. `out` is cleared first and receives all decompressed bytes after the first
    /// `skip` bytes.
    ///
    /// `skip` must not exceed `prefix.len()`, and `len` must fit at least `prefix[skip..]`.
    /// Returns an error if the stream cannot reach its end, for example because the input is incomplete or the output
    /// would exceed `len` bytes.
    /// If `prefix()` already finished the stream, `out` contains only `prefix[skip..]`, and `input` is unchanged.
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
        #[cfg(feature = "sirocco")]
        let (done, written) = {
            if self.sirocco_done {
                out.extend_from_slice(&prefix[skip..]);
                return Ok(out.len());
            }
            // The decoder needs the output so far in front of where it writes.
            out.resize(skip + len, 0);
            out[..prefix.len()].copy_from_slice(prefix);
            let p = self
                .state
                .decompress(input, out, true)
                .map_err(sirocco_error)
                .or_raise(|| message("Could not decode zip stream"))?;
            self.sirocco_done = p.done;
            *input = &input[p.consumed..];
            let n = prefix.len() + p.output.len() - skip;
            out.drain(..skip);
            out.truncate(n);
            (self.sirocco_done, n)
        };
        #[cfg(not(feature = "sirocco"))]
        let (done, written) = {
            out.resize(len, 0);
            let held = prefix.len() - skip;
            out[..held].copy_from_slice(&prefix[skip..]);
            let (status, n) = crate::stream::inflate::read_with_status(input, &mut self.state, &mut out[held..], true)
                .or_raise(|| message("Could not decode zip stream"))?;
            out.truncate(held + n);
            (status == Status::StreamEnd, held + n)
        };
        if !done {
            bail!(corruption("Zlib stream did not reach its end"));
        }
        Ok(written)
    }

    /// Ready this instance for decoding another data stream.
    pub fn reset(&mut self) {
        self.state.reset();
        #[cfg(feature = "sirocco")]
        {
            self.sirocco_done = false;
        }
    }
}

/// The error `zlib-rs` would report for a `sirocco` one.
#[cfg(feature = "sirocco")]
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

#[cfg(all(test, not(feature = "sirocco")))]
mod tests {
    use std::io::Write as _;

    use super::{Inflate, Status};

    #[test]
    fn once_continues_across_backend_limits() -> gix_error::TestResult {
        let payload = [b'a'; 128];
        for expected in [payload.as_slice(), b""] {
            let mut writer = crate::stream::deflate::Write::new(Vec::new(), crate::Compression::DEFAULT);
            writer.write_all(expected)?;
            writer.flush()?;
            let mut input = writer.into_inner();
            let stream_len = input.len();
            input.extend_from_slice(b"trailing bytes");
            for limit in [1, 7, 64] {
                let mut inflate = Inflate::default();
                let mut out = vec![0; expected.len()];
                assert_eq!(
                    inflate.once_with_limit(&input, &mut out, limit)?,
                    (Status::StreamEnd, stream_len, expected.len()),
                    "the decoder finishes the first stream across capped calls"
                );
                assert_eq!(out, expected, "all output bytes are retained across calls");

                inflate.reset();
                let (status, _, _) = inflate.once_with_limit(&input[..stream_len - 1], &mut out, limit)?;
                assert_ne!(
                    status,
                    Status::StreamEnd,
                    "an incomplete trailer cannot finish the stream"
                );
            }
        }
        Ok(())
    }
}
