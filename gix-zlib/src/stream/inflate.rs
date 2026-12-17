//! Measure the compressed and decompressed lengths of zlib streams.

use gix_error::ErrorExt;
use std::{io, io::BufRead};

/// Reads zlib streams from a [`BufRead`] to learn their compressed and decompressed sizes,
/// without keeping the decompressed bytes.
pub struct Measure {
    state: MeasureState,
}

enum MeasureState {
    Scan(Box<sirocco::inflate::Scanner>),
    Check {
        decoder: Box<sirocco::inflate::Decoder>,
        buffer: Box<[u8]>,
    },
}

impl Default for Measure {
    fn default() -> Self {
        Self {
            state: MeasureState::Scan(Box::new(sirocco::inflate::Scanner::new(sirocco::Format::Zlib))),
        }
    }
}

impl Measure {
    /// Create a measurer that decompresses into a bounded scratch buffer and validates the Adler-32 checksum.
    pub fn with_checksum() -> Self {
        Self {
            state: MeasureState::Check {
                decoder: Box::new(sirocco::inflate::Decoder::new(sirocco::Format::Zlib)),
                // Keep the 32 KiB of history that DEFLATE can refer to plus room for new output.
                buffer: vec![0; 40 * 1024].into_boxed_slice(),
            },
        }
    }

    /// Read one zlib stream from `rd`, leaving whatever follows it unread, and return
    /// `(decompressed_size, compressed_size)`.
    ///
    /// Pass `None` for an unbounded measurement. With `Some(max_len)`, exceeding `max_len` yields an
    /// [`InvalidInput`](io::ErrorKind::InvalidInput) error.
    ///
    /// If `rd` ends before the stream does, return an [`UnexpectedEof`](io::ErrorKind::UnexpectedEof) error,
    /// even if all decompressed bytes were produced before the trailer was truncated.
    ///
    /// By default, measurement scans the stream without producing output or checking Adler-32.
    /// Use [`Self::with_checksum()`] to validate the checksum.
    pub fn read(&mut self, rd: &mut impl BufRead, max_len: Option<u64>) -> io::Result<(u64, u64)> {
        match &mut self.state {
            MeasureState::Scan(state) => {
                state.set_max_len(max_len);
                let lengths = state.scan_reader(rd).map_err(|err| {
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
            MeasureState::Check { decoder, buffer } => read_checked(rd, decoder, buffer, max_len),
        }
    }
}

fn read_checked(
    rd: &mut impl BufRead,
    decoder: &mut sirocco::inflate::Decoder,
    buffer: &mut [u8],
    max_len: Option<u64>,
) -> io::Result<(u64, u64)> {
    decoder.reset();
    let limit = max_len.unwrap_or(u64::MAX);
    let mut compressed = 0;
    let mut buffered = 0;
    loop {
        let input = rd.fill_buf()?;
        let remaining = limit - decoder.total_out();
        // One extra byte distinguishes an exact fit from a stream that exceeds the limit.
        let space = remaining.saturating_add(1).min((buffer.len() - buffered) as u64) as usize;
        let progress = decoder
            .decompress(input, &mut buffer[..buffered + space], input.is_empty())
            .map_err(|err| match err {
                sirocco::inflate::Error::Truncated => io::Error::new(io::ErrorKind::UnexpectedEof, err),
                _ => io::Error::new(
                    io::ErrorKind::InvalidInput,
                    err.and_raise(gix_error::corruption("corrupt deflate stream")),
                ),
            })?;
        rd.consume(progress.consumed);
        compressed += progress.consumed as u64;
        let decompressed = decoder.total_out();
        if decompressed > limit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                excess_output(limit).corrupted_error(),
            ));
        }
        if progress.done {
            return Ok((decompressed, compressed));
        }
        buffered += progress.output.len();
        if progress.full {
            buffered -= decoder.make_room(buffer);
        }
    }
}

fn excess_output(limit: u64) -> gix_error::Message {
    gix_error::message("zlib stream exceeds the allowed decompressed size").with("limit", limit)
}
