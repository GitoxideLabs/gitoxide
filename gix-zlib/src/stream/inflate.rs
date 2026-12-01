//! Decompression support for reading zlib streams into caller-provided buffers.

use gix_error::ErrorExt;
use std::{io, io::BufRead};

use crate::{Decompress, FlushDecompress, Status};

/// Read bytes from `rd` and decompress them using `state` into a pre-allocated fitting buffer `dst`, returning the amount of bytes written.
pub fn read(rd: &mut impl BufRead, state: &mut Decompress, dst: &mut [u8]) -> io::Result<usize> {
    read_with_status(rd, state, dst, false).map(|(_, written)| written)
}

/// Decompress into `dst`, returning the final status and the number of bytes written.
///
/// When `finish_stream` is `false`, stop if the input runs out or `dst` fills. When it is `true`, keep going
/// while the decoder makes progress, even if `dst` is full, so it can consume the trailer without writing more output.
/// A stalled decoder can still return `Ok` without reaching [`Status::StreamEnd`]. Callers that require a complete
/// stream must check the returned status.
pub(crate) fn read_with_status(
    rd: &mut impl BufRead,
    state: &mut Decompress,
    mut dst: &mut [u8],
    finish_stream: bool,
) -> io::Result<(Status, usize)> {
    let mut total_written = 0;
    loop {
        let (written, consumed, ret, eof);
        {
            let input = rd.fill_buf()?;
            eof = input.is_empty();
            let before_out = state.total_out();
            let before_in = state.total_in();
            let flush = if eof {
                FlushDecompress::Finish
            } else {
                FlushDecompress::None
            };
            ret = state.decompress(input, dst, flush);
            written = (state.total_out() - before_out) as usize;
            total_written += written;
            dst = &mut dst[written..];
            consumed = (state.total_in() - before_in) as usize;
        }
        rd.consume(consumed);

        match ret {
            Ok(Status::StreamEnd) => return Ok((Status::StreamEnd, total_written)),
            Ok(status) if !finish_stream && (eof || dst.is_empty()) => return Ok((status, total_written)),
            Ok(status) if consumed == 0 && written == 0 => return Ok((status, total_written)),
            Ok(_) => continue,
            // Keep the underlying zlib error so callers can tell a checksum mismatch
            // (`incorrect data check`) apart from genuine stream corruption.
            Err(err) if err.is_resource_exhausted() => {
                return Err(io::Error::other(err));
            }
            Err(err) => {
                let cause = state.error_message().map_or_else(|| err.to_string(), String::from);
                let err = err.and_raise(gix_error::message!("corrupt deflate stream: {cause}").corrupted());
                return Err(io::Error::new(io::ErrorKind::InvalidInput, err));
            }
        }
    }
}

/// Reads zlib streams from a [`BufRead`] to learn their compressed and decompressed sizes,
/// without keeping the decompressed bytes.
#[cfg_attr(not(feature = "sirocco"), derive(Default))]
pub struct Measure {
    #[cfg(feature = "sirocco")]
    state: Box<sirocco::inflate::Scanner>,
    #[cfg(not(feature = "sirocco"))]
    state: Decompress,
}

#[cfg(feature = "sirocco")]
impl Default for Measure {
    fn default() -> Self {
        Self {
            state: Box::new(sirocco::inflate::Scanner::new(sirocco::Format::Zlib)),
        }
    }
}

impl Measure {
    /// Read one zlib stream from `rd`, leaving whatever follows it unread, and return
    /// `(decompressed_size, compressed_size)`.
    ///
    /// Pass `None` for an unbounded measurement. With `Some(max_len)`, exceeding `max_len` yields an
    /// [`InvalidInput`](io::ErrorKind::InvalidInput) error.
    ///
    /// If `rd` ends before the stream does, return an [`UnexpectedEof`](io::ErrorKind::UnexpectedEof) error,
    /// even if all decompressed bytes were produced before the trailer was truncated.
    ///
    /// With `sirocco`, this counts decoded symbols without producing output or checking Adler-32.
    pub fn read(&mut self, rd: &mut impl BufRead, max_len: Option<u64>) -> io::Result<(u64, u64)> {
        #[cfg(feature = "sirocco")]
        {
            self.state.set_max_len(max_len);
            let lengths = self.state.scan_reader(rd).map_err(|err| {
                if err.kind() != io::ErrorKind::InvalidData {
                    return err;
                }
                let cause = err.get_ref().and_then(|source| source.downcast_ref());
                let message = match (max_len, cause) {
                    (Some(limit), Some(sirocco::inflate::Error::InsufficientSpace)) => excess_output(limit),
                    (_, Some(_)) => gix_error::message("corrupt deflate stream"),
                    (_, None) => return err,
                };
                io::Error::new(io::ErrorKind::InvalidInput, err.and_raise(message.corrupted()))
            })?;
            Ok((lengths.decompressed, lengths.compressed))
        }
        #[cfg(not(feature = "sirocco"))]
        {
            self.state.reset();
            let limit = max_len.unwrap_or(u64::MAX);
            let mut buf = [0; 8 * 1024];
            let mut decompressed = 0;
            loop {
                let remaining = limit - decompressed;
                // One extra byte distinguishes an exact fit from a stream that exceeds the limit.
                let len = remaining.saturating_add(1).min(buf.len() as u64) as usize;
                let (status, n) = read_with_status(rd, &mut self.state, &mut buf[..len], false)?;
                let n = n as u64;
                if n > remaining {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        excess_output(limit).corrupted_error(),
                    ));
                }
                decompressed += n;
                if status == Status::StreamEnd {
                    return Ok((decompressed, self.state.total_in()));
                }
                if n == 0 {
                    return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "Incomplete zlib stream"));
                }
            }
        }
    }
}

fn excess_output(limit: u64) -> gix_error::Message {
    gix_error::message("zlib stream exceeds the allowed decompressed size").with("limit", limit)
}
