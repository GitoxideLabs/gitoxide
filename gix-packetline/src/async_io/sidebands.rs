use gix_error::Result;
use std::{
    future::Future,
    io,
    ops::Range,
    pin::Pin,
    task::{Context, Poll, ready},
};

use futures_io::{AsyncBufRead, AsyncRead};

use super::read::StreamingPeekableIter;
use crate::{BandRef, PacketLineRef, TextRef, U16_HEX_BYTES, read::ProgressAction};

type ReadLineResult<'a> = Option<std::io::Result<Result<PacketLineRef<'a>>>>;
/// An implementor of [`AsyncBufRead`] yielding packet lines on each call to `read_line()`.
/// It's also possible to hide the underlying packet lines using the [`Read`](AsyncRead) implementation which is useful
/// if they represent binary data, like the one of a pack file.
pub struct WithSidebands<'a, T, F>
where
    T: AsyncRead,
{
    state: State<'a, T>,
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
        if let State::Idle { parent: Some(parent) } = &mut self.state {
            parent.reset();
        }
    }
}

impl<'a, T> WithSidebands<'a, T, fn(bool, &[u8]) -> ProgressAction>
where
    T: AsyncRead,
{
    /// Create a new instance with the given provider as `parent`.
    pub fn new(parent: &'a mut StreamingPeekableIter<T>) -> Self {
        WithSidebands {
            state: State::Idle { parent: Some(parent) },
            handle_progress: None,
            raw_progress: false,
            pos: 0,
            cap: 0,
        }
    }
}

enum State<'a, T> {
    Idle {
        parent: Option<&'a mut StreamingPeekableIter<T>>,
    },
    ReadLine {
        read_line: Pin<Box<dyn Future<Output = ReadLineResult<'a>> + 'a>>,
        parent_inactive: Option<*mut StreamingPeekableIter<T>>,
    },
}

/// # SAFETY
/// It's safe because T is `Send` and we have a test that assures that our `StreamingPeekableIter` is `Send` as well,
/// hence the `*mut _` is `Send`.
/// `read_line` isn't send and we can't declare it as such as it forces `Send` in all places (BUT WHY IS THAT A PROBLEM, I don't recall).
/// However, it's only used when pinned and thus isn't actually sent anywhere, it's a secondary state of the future used after it was Send
/// to a thread possibly.
// TODO: Is it possible to declare it as it should be?
#[expect(unsafe_code)]
unsafe impl<T> Send for State<'_, T> where T: Send {}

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
            state: State::Idle { parent: Some(parent) },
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
            state: State::Idle { parent: Some(parent) },
            handle_progress: None,
            raw_progress: false,
            pos: 0,
            cap: 0,
        }
    }

    /// Forwards to the parent [`StreamingPeekableIter::reset_with()`](crate::read::StreamingPeekableIterState::reset_with()).
    pub fn reset_with(&mut self, delimiters: &'static [PacketLineRef<'static>]) {
        if let State::Idle { ref mut parent } = self.state {
            parent
                .as_mut()
                .expect("parent is always available if we are idle")
                .reset_with(delimiters);
        }
    }

    /// Forwards to the parent [`StreamingPeekableIterState::stopped_at()`](crate::read::StreamingPeekableIterState::stopped_at()).
    pub fn stopped_at(&self) -> Option<PacketLineRef<'static>> {
        match self.state {
            State::Idle { ref parent } => {
                parent
                    .as_ref()
                    .expect("parent is always available if we are idle")
                    .stopped_at
            }
            _ => None,
        }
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
        match self.state {
            State::Idle { ref mut parent } => match parent
                .as_mut()
                .expect("parent is always available if we are idle")
                .peek_line()
                .await
            {
                Some(Ok(Ok(PacketLineRef::Data(line)))) => Some(Ok(Ok(line))),
                Some(Ok(Err(err))) => Some(Ok(Err(err))),
                Some(Err(err)) => Some(Err(err)),
                _ => None,
            },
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
        match &mut self.state {
            State::Idle { parent: Some(parent) } => {
                assert_eq!(
                    self.cap, 0,
                    "we don't support partial buffers right now - read-line must be used consistently"
                );
                parent.read_line().await
            }
            _ => None,
        }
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
    fn poll_fill_buf(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<&[u8]>> {
        use futures_lite::FutureExt;
        {
            let this = self.as_mut().get_mut();
            if this.pos >= this.cap {
                let (ofs, cap) = loop {
                    match this.state {
                        State::Idle { ref mut parent } => {
                            let parent = parent.take().expect("parent to be present here");
                            let inactive = std::ptr::from_mut(parent);
                            // SAFETY: `inactive` was just created from `parent`, which is not used again.
                            // Deriving `read_line`'s mutable reference from `inactive` preserves Stacked/Tree
                            // Borrows provenance so `inactive` remains valid to re-borrow once `read_line`
                            // is dropped.
                            #[expect(unsafe_code)]
                            let read_line = unsafe { &mut *inactive }.read_line().boxed_local();
                            this.state = State::ReadLine {
                                read_line,
                                parent_inactive: Some(inactive),
                            }
                        }
                        State::ReadLine {
                            ref mut read_line,
                            ref mut parent_inactive,
                        } => {
                            let line = ready!(read_line.poll(cx));
                            // Reduce `line`, which borrows the parent's buffer, to plain offsets
                            // so that the borrow has ended before the parent is recovered below.
                            let next = next_action(line, this.handle_progress.is_some());

                            let parent_ptr = parent_inactive.take().expect("parent pointer always set");
                            // Drop the future before re-borrowing `parent_ptr`. Restore the parent
                            // before invoking the handler so the reader stays usable if it panics.
                            this.state = State::Idle { parent: None };
                            let State::Idle { parent } = &mut this.state else {
                                unreachable!("state was just set to idle");
                            };
                            // SAFETY: Both `line` and `read_line` are gone, so no reference derived from
                            // `parent_ptr` is live anymore. `read_line` borrowed through `parent_ptr`, which thus
                            // remained valid, and either the future or the reference in `Idle` is accessible,
                            // never both at the same time.
                            #[expect(unsafe_code)]
                            let parent = parent.insert(unsafe { &mut *parent_ptr });

                            match next? {
                                Next::Fill { ofs, cap } => break (ofs, cap),
                                Next::Progress { is_err, payload } => {
                                    let handle_progress =
                                        this.handle_progress.as_mut().expect("progress handler is set");
                                    let data = &parent.buf[payload];
                                    let text = if this.raw_progress { data } else { TextRef::from(data).0 };
                                    if handle_progress(is_err, text).is_break() {
                                        return Poll::Ready(Err(io::Error::other("interrupted by user")));
                                    }
                                }
                                Next::ReadLine => continue,
                            }
                        }
                    }
                };
                this.cap = cap + ofs;
                this.pos = ofs;
            }
        }
        let range = self.pos..self.cap;
        match &self.get_mut().state {
            State::Idle { parent } => Poll::Ready(Ok(&parent.as_ref().expect("parent always available").buf[range])),
            State::ReadLine { .. } => unreachable!("at least in theory"),
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    fn receiver<T: Send>(_i: T) {}

    /// We want to declare items containing pointers of `StreamingPeekableIter` `Send` as well, so it must be `Send` itself.
    #[test]
    fn streaming_peekable_iter_is_send() {
        receiver(StreamingPeekableIter::new(&[][..], &[], false));
    }

    #[test]
    fn state_is_send() {
        let mut s = StreamingPeekableIter::new(&[][..], &[], false);
        receiver(State::Idle { parent: Some(&mut s) });
    }
}
