use gix_error::ErrorExt;
use gix_error::Result;
use std::{
    future::poll_fn,
    io,
    ops::{Deref, DerefMut},
    pin::Pin,
    task::{Context, Poll, ready},
};

use bstr::ByteSlice;
use futures_io::AsyncRead;

pub use super::sidebands::WithSidebands;
use crate::{
    MAX_LINE_LEN, PacketLineRef, U16_HEX_BYTES,
    decode::{self, PacketLineOrWantedSize},
    read::{ExhaustiveOutcome, ProgressAction, StreamingPeekableIterState},
};

/// Read pack lines one after another, without consuming more than needed from the underlying
/// [`AsyncRead`]. [`Flush`](PacketLineRef::Flush) lines cause the reader to stop producing lines forever,
/// leaving [`AsyncRead`] at the start of whatever comes next.
///
/// This implementation tries hard not to allocate at all which leads to quite some added complexity and plenty of extra memory copies.
pub struct StreamingPeekableIter<T> {
    pub(super) state: StreamingPeekableIterState<T>,
}

/// The read position and validated packet length, including the prefix, across polls.
#[derive(Default)]
pub(super) struct PartialLine {
    filled: usize,
    line_len: Option<usize>,
}

pub(super) enum Line {
    Data { line_len: usize },
    Flush,
    Delimiter,
    ResponseEnd,
}

impl Line {
    fn as_packet<'a>(&self, buf: &'a [u8]) -> PacketLineRef<'a> {
        match *self {
            Line::Data { line_len } => PacketLineRef::Data(&buf[U16_HEX_BYTES..line_len]),
            Line::Flush => PacketLineRef::Flush,
            Line::Delimiter => PacketLineRef::Delimiter,
            Line::ResponseEnd => PacketLineRef::ResponseEnd,
        }
    }
}

/// The outcome of [`StreamingPeekableIter::poll_fill_line()`], for use in [`StreamingPeekableIter::finish_line()`].
pub(super) enum FilledLine {
    /// There is no line as the iteration is done.
    Done,
    /// The line was peeked before and thus is known to be valid.
    Peeked,
    /// The line was read just now, if there was no error.
    Read(io::Result<Result<Line>>),
}

/// Non-IO methods
impl<T> StreamingPeekableIter<T>
where
    T: AsyncRead + Unpin,
{
    /// Return a new instance from `read` which will stop decoding packet lines when receiving one of the given `delimiters`.
    /// If `trace` is `true`, all packetlines received or sent will be passed to the facilities of the `gix-trace` crate.
    pub fn new(read: T, delimiters: &'static [PacketLineRef<'static>], trace: bool) -> Self {
        Self {
            state: StreamingPeekableIterState::new(read, delimiters, trace),
        }
    }

    /// Read from `reader` until `buf` is full, with `filled` being the amount of bytes in it that are already read.
    fn poll_read_exact(
        reader: &mut T,
        buf: &mut [u8],
        filled: &mut usize,
        cx: &mut Context<'_>,
    ) -> Poll<io::Result<()>> {
        while *filled < buf.len() {
            let unfilled = &mut buf[*filled..];
            let num_read = ready!(Pin::new(&mut *reader).poll_read(cx, unfilled))?;
            assert!(
                num_read <= unfilled.len(),
                "`reader` returned more bytes than requested"
            );
            if num_read == 0 {
                return Poll::Ready(Err(io::ErrorKind::UnexpectedEof.into()));
            }
            *filled += num_read;
        }
        Poll::Ready(Ok(()))
    }

    /// Read a single packet line including its prefix from `reader` into the beginning of `buf`.
    ///
    /// Start with a default `partial`. On [`Poll::Pending`], pass the same `buf` and `partial` again to continue the line.
    fn poll_read_line_inner(
        reader: &mut T,
        buf: &mut [u8],
        partial: &mut PartialLine,
        cx: &mut Context<'_>,
    ) -> Poll<io::Result<Result<Line>>> {
        let line_len = if let Some(line_len) = partial.line_len {
            line_len
        } else {
            if buf.len() < U16_HEX_BYTES {
                return Poll::Ready(Ok(Err(decode::not_enough_data(U16_HEX_BYTES - buf.len()).raise())));
            }
            let prefix = &mut buf[..U16_HEX_BYTES];
            ready!(Self::poll_read_exact(reader, prefix, &mut partial.filled, cx))?;
            let line_len = match decode::hex_prefix(prefix) {
                Ok(PacketLineOrWantedSize::Wanted(data_len)) => usize::from(data_len) + U16_HEX_BYTES,
                Ok(PacketLineOrWantedSize::Line(line)) => {
                    let line = match line {
                        PacketLineRef::Flush => Line::Flush,
                        PacketLineRef::Delimiter => Line::Delimiter,
                        PacketLineRef::ResponseEnd => Line::ResponseEnd,
                        PacketLineRef::Data(_) => {
                            unreachable!("prefixes only decode to control packets or data lengths")
                        }
                    };
                    return Poll::Ready(Ok(Ok(line)));
                }
                Err(err) => return Poll::Ready(Ok(Err(err))),
            };
            if line_len > buf.len() {
                return Poll::Ready(Ok(Err(decode::data_length_limit_exceeded(line_len).validation_error())));
            }
            partial.line_len = Some(line_len);
            line_len
        };

        ready!(Self::poll_read_exact(
            reader,
            &mut buf[..line_len],
            &mut partial.filled,
            cx
        ))?;
        Poll::Ready(Ok(Ok(Line::Data { line_len })))
    }

    /// Determine what to return for a `line` that was just read into `buf`.
    fn check_line<'a>(
        line: io::Result<Result<Line>>,
        buf: &'a mut Vec<u8>,
        delimiters: &[PacketLineRef<'static>],
        fail_on_err_lines: bool,
        buf_resize: bool,
        trace: bool,
    ) -> ExhaustiveOutcome<'a> {
        (
            false,
            None,
            Some(match line {
                Ok(Ok(read)) => {
                    let line = read.as_packet(buf);
                    if trace {
                        match line {
                            #[allow(unused_variables, reason = "Used when tracing is enabled at compile time.")]
                            PacketLineRef::Data(d) => {
                                gix_trace::trace!("<< {}", d.as_bstr().trim().as_bstr());
                            }
                            PacketLineRef::Flush => {
                                gix_trace::trace!("<< FLUSH");
                            }
                            PacketLineRef::Delimiter => {
                                gix_trace::trace!("<< DELIM");
                            }
                            PacketLineRef::ResponseEnd => {
                                gix_trace::trace!("<< RESPONSE_END");
                            }
                        }
                    }
                    if delimiters.contains(&line) {
                        let stopped_at = delimiters.iter().find(|l| **l == line).copied();
                        buf.clear();
                        return (true, stopped_at, None);
                    } else if fail_on_err_lines && let Some(err) = line.check_error() {
                        let err = err.0.as_bstr().to_owned();
                        buf.clear();
                        return (
                            true,
                            None,
                            Some(Err(io::Error::other(crate::read::Error { message: err }))),
                        );
                    }
                    if buf_resize {
                        buf.truncate(line.as_slice().map_or(U16_HEX_BYTES, |s| s.len() + U16_HEX_BYTES));
                    }
                    // Borrow again after any buffer mutation.
                    Ok(Ok(read.as_packet(buf)))
                }
                Ok(Err(err)) => {
                    buf.clear();
                    Ok(Err(err))
                }
                Err(err) => {
                    buf.clear();
                    Err(err)
                }
            }),
        )
    }

    /// Read a packet line into the internal buffer and return it.
    ///
    /// Returns `None` if the end of iteration is reached because of one of the following:
    ///
    ///  * natural EOF
    ///  * ERR packet line encountered if [`fail_on_err_lines()`](StreamingPeekableIterState::fail_on_err_lines()) is true.
    ///  * A `delimiter` packet line encountered
    pub async fn read_line(&mut self) -> Option<io::Result<Result<PacketLineRef<'_>>>> {
        let mut partial = PartialLine::default();
        let line = poll_fn(|cx| self.poll_fill_line(&mut partial, cx)).await;
        self.finish_line(line)
    }

    /// The part of [`read_line()`](Self::read_line()) that performs IO, to be followed by [`finish_line()`](Self::finish_line()).
    ///
    /// Start with a default `partial`. On [`Poll::Pending`], pass it again to continue the line.
    pub(super) fn poll_fill_line(&mut self, partial: &mut PartialLine, cx: &mut Context<'_>) -> Poll<FilledLine> {
        let state = &mut self.state;
        if state.is_done {
            return Poll::Ready(FilledLine::Done);
        }
        if !state.peek_buf.is_empty() {
            std::mem::swap(&mut state.peek_buf, &mut state.buf);
            state.peek_buf.clear();
            return Poll::Ready(FilledLine::Peeked);
        }
        if state.buf.len() != MAX_LINE_LEN {
            state.buf.resize(MAX_LINE_LEN, 0);
        }
        Self::poll_read_line_inner(&mut state.read, &mut state.buf, partial, cx).map(FilledLine::Read)
    }

    /// Update our state according to `line` and return it.
    pub(super) fn finish_line(&mut self, line: FilledLine) -> Option<io::Result<Result<PacketLineRef<'_>>>> {
        let state = &mut self.state;
        let line = match line {
            FilledLine::Done => return None,
            FilledLine::Peeked => {
                return Some(Ok(Ok(crate::decode(&state.buf).expect("only valid data in peek buf"))));
            }
            FilledLine::Read(line) => line,
        };
        let (is_done, stopped_at, res) = Self::check_line(
            line,
            &mut state.buf,
            state.delimiters,
            state.fail_on_err_lines,
            false,
            state.trace,
        );
        state.is_done = is_done;
        state.stopped_at = stopped_at;
        res
    }

    /// Peek the next packet line without consuming it. Returns `None` if a stop-packet or an error
    /// was encountered.
    ///
    /// Multiple calls to peek will return the same packet line, if there is one.
    pub async fn peek_line(&mut self) -> Option<io::Result<Result<PacketLineRef<'_>>>> {
        let state = &mut self.state;
        if state.is_done {
            return None;
        }
        if state.peek_buf.is_empty() {
            state.peek_buf.resize(MAX_LINE_LEN, 0);
            let mut partial = PartialLine::default();
            let line =
                poll_fn(|cx| Self::poll_read_line_inner(&mut state.read, &mut state.peek_buf, &mut partial, cx)).await;
            let (is_done, stopped_at, res) = Self::check_line(
                line,
                &mut state.peek_buf,
                state.delimiters,
                state.fail_on_err_lines,
                true,
                state.trace,
            );
            state.is_done = is_done;
            state.stopped_at = stopped_at;
            res
        } else {
            Some(Ok(Ok(crate::decode(&state.peek_buf).expect("only valid data here"))))
        }
    }

    /// Same as [`as_read_with_sidebands(…)`](StreamingPeekableIter::as_read_with_sidebands()), but for channels without side band support.
    ///
    /// Due to the preconfigured function type this method can be called without 'turbofish'.
    #[expect(clippy::type_complexity)]
    pub fn as_read(&mut self) -> WithSidebands<'_, T, fn(bool, &[u8]) -> ProgressAction> {
        WithSidebands::new(self)
    }

    /// Return this instance as implementor of [`Read`](io::Read) assuming sidebands to be used in all received packet lines.
    /// Each invocation of [`read_line()`](io::BufRead::read_line()) returns a packet line.
    ///
    /// Progress or error information will be passed to the given `handle_progress(is_error, text)` function, with `is_error: bool`
    /// being true in case the `text` is to be interpreted as error.
    ///
    /// _Please note_ that sidebands need to be negotiated with the server.
    pub fn as_read_with_sidebands<F: FnMut(bool, &[u8]) -> ProgressAction + Unpin>(
        &mut self,
        handle_progress: F,
    ) -> WithSidebands<'_, T, F> {
        WithSidebands::with_progress_handler(self, handle_progress)
    }

    /// Same as [`as_read_with_sidebands(…)`](StreamingPeekableIter::as_read_with_sidebands()), but for channels without side band support.
    ///
    /// The type parameter `F` needs to be configured for this method to be callable using the 'turbofish' operator.
    /// Use [`as_read()`](StreamingPeekableIter::as_read()).
    pub fn as_read_without_sidebands<F: FnMut(bool, &[u8]) -> ProgressAction + Unpin>(
        &mut self,
    ) -> WithSidebands<'_, T, F> {
        WithSidebands::without_progress_handler(self)
    }
}

impl<T> StreamingPeekableIter<T> {
    /// Return the inner read
    pub fn into_inner(self) -> T {
        self.state.read
    }
}

impl<T> Deref for StreamingPeekableIter<T> {
    type Target = StreamingPeekableIterState<T>;
    fn deref(&self) -> &Self::Target {
        &self.state
    }
}

impl<T> DerefMut for StreamingPeekableIter<T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.state
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resume_and_finish_use_the_validated_length() -> gix_error::TestResult {
        let mut reader = StreamingPeekableIter::new(&b"x"[..], &[], false);
        // Resume with the saved length and an unreadable prefix in the buffer.
        let mut partial = PartialLine {
            filled: U16_HEX_BYTES,
            line_len: Some(U16_HEX_BYTES + 1),
        };
        let mut cx = Context::from_waker(std::task::Waker::noop());
        let Poll::Ready(line) = reader.poll_fill_line(&mut partial, &mut cx) else {
            panic!("an in-memory read should complete immediately");
        };
        assert_eq!(
            reader.finish_line(line).expect("a completed data packet")??,
            PacketLineRef::Data(b"x"),
            "the saved length is enough to resume and return the packet"
        );
        Ok(())
    }
}
