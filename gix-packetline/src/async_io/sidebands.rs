use gix_error::Result;
use std::{
    future::Future,
    io,
    ops::Range,
    pin::Pin,
    task::{Context, Poll, ready},
};

use futures_io::{AsyncBufRead, AsyncRead};

use super::read::{PartialLine, StreamingPeekableIter};
use crate::{BandRef, PacketLineRef, TextRef, U16_HEX_BYTES, read::ProgressAction};

type ReadLineResult<'a> = Option<std::io::Result<Result<PacketLineRef<'a>>>>;
/// An implementor of [`AsyncBufRead`] yielding packet lines on each call to `read_line()`.
/// It's also possible to hide the underlying packet lines using the [`Read`](AsyncRead) implementation which is useful
/// if they represent binary data, like the one of a pack file.
///
/// # Cancellation
///
/// If an [`AsyncRead`] or [`AsyncBufRead`] operation is cancelled while a packet is being read,
/// the next read through the same adapter resumes that packet. Dropping the adapter instead
/// discards the partial read state and may leave the underlying reader in the middle of a packet.
pub struct WithSidebands<'a, T, F>
where
    T: AsyncRead,
{
    parent: &'a mut StreamingPeekableIter<T>,
    /// The state of the line that `poll_fill_buf()` is waiting for, or `None` if it isn't waiting.
    partial_line: Option<PartialLine>,
    handle_progress: Option<F>,
    raw_progress: bool,
    pos: usize,
    cap: usize,
}

impl<T, F> Drop for WithSidebands<'_, T, F>
where
    T: AsyncRead,
{
    fn drop(&mut self) {
        self.parent.reset();
    }
}

impl<'a, T> WithSidebands<'a, T, fn(bool, &[u8]) -> ProgressAction>
where
    T: AsyncRead,
{
    /// Create a new instance with the given provider as `parent`.
    pub fn new(parent: &'a mut StreamingPeekableIter<T>) -> Self {
        WithSidebands {
            parent,
            partial_line: None,
            handle_progress: None,
            raw_progress: false,
            pos: 0,
            cap: 0,
        }
    }
}

impl<'a, T, F> WithSidebands<'a, T, F>
where
    T: AsyncRead + Unpin,
    F: FnMut(bool, &[u8]) -> ProgressAction + Unpin,
{
    /// Create a new instance with the given `parent` provider and the `handle_progress` function.
    ///
    /// Progress or error information will be passed to the given `handle_progress(is_error, text)` function, with `is_error: bool`
    /// being true in case the `text` is to be interpreted as error.
    pub fn with_progress_handler(parent: &'a mut StreamingPeekableIter<T>, handle_progress: F) -> Self {
        WithSidebands {
            parent,
            partial_line: None,
            handle_progress: Some(handle_progress),
            raw_progress: false,
            pos: 0,
            cap: 0,
        }
    }

    /// Create a sideband reader forwarding packet payloads unchanged, including trailing newlines.
    pub fn with_raw_progress_handler(parent: &'a mut StreamingPeekableIter<T>, handle_progress: F) -> Self {
        let mut reader = Self::with_progress_handler(parent, handle_progress);
        reader.raw_progress = true;
        reader
    }

    /// Create a new instance without a progress handler.
    pub fn without_progress_handler(parent: &'a mut StreamingPeekableIter<T>) -> Self {
        WithSidebands {
            parent,
            partial_line: None,
            handle_progress: None,
            raw_progress: false,
            pos: 0,
            cap: 0,
        }
    }

    /// Forwards to the parent [`StreamingPeekableIter::reset_with()`](crate::read::StreamingPeekableIterState::reset_with()).
    pub fn reset_with(&mut self, delimiters: &'static [PacketLineRef<'static>]) {
        if self.partial_line.is_none() {
            self.parent.reset_with(delimiters);
        }
    }

    /// Forwards to the parent [`StreamingPeekableIterState::stopped_at()`](crate::read::StreamingPeekableIterState::stopped_at()).
    pub fn stopped_at(&self) -> Option<PacketLineRef<'static>> {
        self.parent.stopped_at
    }

    /// Set or unset the progress handler.
    pub fn set_progress_handler(&mut self, handle_progress: Option<F>) {
        self.handle_progress = handle_progress;
        self.raw_progress = false;
    }

    /// Set a handler receiving unchanged progress/error payload bytes, including trailing newlines.
    pub fn set_progress_handler_raw(&mut self, handle_progress: Option<F>) {
        self.handle_progress = handle_progress;
        self.raw_progress = true;
    }

    /// Effectively forwards to the parent [`StreamingPeekableIter::peek_line()`], allowing to see what would be returned
    /// next on a call to `read_line()`.
    ///
    /// # Warning
    ///
    /// This skips all sideband handling and may return an unprocessed line with sidebands still contained in it.
    pub async fn peek_data_line(&mut self) -> Option<std::io::Result<Result<&[u8]>>> {
        if self.partial_line.is_some() {
            return None;
        }
        match self.parent.peek_line().await {
            Some(Ok(Ok(PacketLineRef::Data(line)))) => Some(Ok(Ok(line))),
            Some(Ok(Err(err))) => Some(Ok(Err(err))),
            Some(Err(err)) => Some(Err(err)),
            _ => None,
        }
    }

    /// Read a packet line as string line.
    pub fn read_line_to_string<'b>(&'b mut self, buf: &'b mut String) -> ReadLineFuture<'a, 'b, T, F> {
        ReadLineFuture { parent: self, buf }
    }

    /// Read a packet line from the underlying packet reader, returning empty lines if a stop-packetline was reached.
    ///
    /// # Warning
    ///
    /// This skips all sideband handling and may return an unprocessed line with sidebands still contained in it.
    pub async fn read_data_line(&mut self) -> Option<std::io::Result<Result<PacketLineRef<'_>>>> {
        if self.partial_line.is_some() {
            return None;
        }
        assert_eq!(
            self.cap, 0,
            "we don't support partial buffers right now - read-line must be used consistently"
        );
        self.parent.read_line().await
    }
}

#[expect(
    dead_code,
    reason = "the manual future is implemented but no public operation currently constructs it, or… maybe it needs specific feature toggles?"
)]
pub struct ReadDataLineFuture<'a, 'b, T: AsyncRead, F> {
    parent: &'b mut WithSidebands<'a, T, F>,
    buf: &'b mut Vec<u8>,
}

impl<T, F> Future for ReadDataLineFuture<'_, '_, T, F>
where
    T: AsyncRead + Unpin,
    F: FnMut(bool, &[u8]) -> ProgressAction + Unpin,
{
    type Output = std::io::Result<usize>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        assert_eq!(
            self.parent.cap, 0,
            "we don't support partial buffers right now - read-line must be used consistently"
        );
        let Self { buf, parent } = &mut *self;
        let line = ready!(Pin::new(parent).poll_fill_buf(cx))?;
        buf.clear();
        buf.extend_from_slice(line);
        let bytes = line.len();
        self.parent.cap = 0;
        Poll::Ready(Ok(bytes))
    }
}

/// The future returned by [`WithSidebands::read_line_to_string()`].
pub struct ReadLineFuture<'a, 'b, T: AsyncRead, F> {
    parent: &'b mut WithSidebands<'a, T, F>,
    buf: &'b mut String,
}

impl<T, F> Future for ReadLineFuture<'_, '_, T, F>
where
    T: AsyncRead + Unpin,
    F: FnMut(bool, &[u8]) -> ProgressAction + Unpin,
{
    type Output = std::io::Result<usize>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        assert_eq!(
            self.parent.cap, 0,
            "we don't support partial buffers right now - read-line must be used consistently"
        );
        let Self { buf, parent } = &mut *self;
        let line = std::str::from_utf8(ready!(Pin::new(parent).poll_fill_buf(cx))?).map_err(std::io::Error::other)?;
        buf.clear();
        buf.push_str(line);
        let bytes = line.len();
        self.parent.cap = 0;
        Poll::Ready(Ok(bytes))
    }
}

/// What `poll_fill_buf()` does once a line was read.
enum Next {
    /// Make `cap` bytes of the parent's buffer available, starting at `ofs`. Both are zero once the stream ended.
    Fill { ofs: usize, cap: usize },
    /// Pass the payload in the parent's buffer to the progress handler.
    Progress { is_err: bool, payload: Range<usize> },
    /// The line held no data, read the next one.
    ReadLine,
}

/// Determine what to do with `line` after its borrow of the parent's buffer ends.
fn next_action(line: ReadLineResult<'_>, decode_sidebands: bool) -> io::Result<Next> {
    let Some(line) = line else {
        return Ok(Next::Fill { ofs: 0, cap: 0 });
    };
    let line = line?.map_err(io::Error::other)?;
    if !decode_sidebands {
        let data = line
            .as_slice()
            .ok_or_else(|| io::Error::other("encountered non-data line in a data-line only context"))?;
        if data.is_empty() {
            return Ok(Next::ReadLine);
        }
        return Ok(Next::Fill {
            ofs: U16_HEX_BYTES,
            cap: data.len(),
        });
    }

    const BAND_PAYLOAD_START: usize = U16_HEX_BYTES + 1 /* encoded band */;
    let (is_err, data) = match line.decode_band().map_err(io::Error::other)? {
        BandRef::Data([]) => return Ok(Next::ReadLine),
        BandRef::Data(d) => {
            return Ok(Next::Fill {
                ofs: BAND_PAYLOAD_START,
                cap: d.len(),
            });
        }
        BandRef::Progress(d) => (false, d),
        BandRef::Error(d) => (true, d),
    };
    Ok(Next::Progress {
        is_err,
        payload: BAND_PAYLOAD_START..BAND_PAYLOAD_START + data.len(),
    })
}

impl<T, F> AsyncBufRead for WithSidebands<'_, T, F>
where
    T: AsyncRead + Unpin,
    F: FnMut(bool, &[u8]) -> ProgressAction + Unpin,
{
    fn poll_fill_buf(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<&[u8]>> {
        let this = self.get_mut();
        if this.pos >= this.cap {
            let (ofs, cap) = loop {
                let line = ready!(
                    this.parent
                        .poll_fill_line(this.partial_line.get_or_insert_default(), cx)
                );
                // Do this before invoking the handler so the reader stays usable if it panics.
                this.partial_line = None;

                match next_action(this.parent.finish_line(line), this.handle_progress.is_some())? {
                    Next::Fill { ofs, cap } => break (ofs, cap),
                    Next::Progress { is_err, payload } => {
                        let handle_progress = this.handle_progress.as_mut().expect("progress handler is set");
                        let data = &this.parent.buf[payload];
                        let text = if this.raw_progress { data } else { TextRef::from(data).0 };
                        if handle_progress(is_err, text).is_break() {
                            return Poll::Ready(Err(io::Error::other("interrupted by user")));
                        }
                    }
                    Next::ReadLine => {}
                }
            };
            this.cap = cap + ofs;
            this.pos = ofs;
        }
        Poll::Ready(Ok(&this.parent.buf[this.pos..this.cap]))
    }

    fn consume(self: Pin<&mut Self>, amt: usize) {
        let this = self.get_mut();
        this.pos = std::cmp::min(this.pos + amt, this.cap);
    }
}

impl<T, F> AsyncRead for WithSidebands<'_, T, F>
where
    T: AsyncRead + Unpin,
    F: FnMut(bool, &[u8]) -> ProgressAction + Unpin,
{
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut [u8]) -> Poll<std::io::Result<usize>> {
        use std::io::Read;
        let mut rem = ready!(self.as_mut().poll_fill_buf(cx))?;
        let nread = rem.read(buf)?;
        self.consume(nread);
        Poll::Ready(Ok(nread))
    }
}
