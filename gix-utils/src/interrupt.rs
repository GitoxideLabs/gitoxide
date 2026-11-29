//! Utilities to cause interruptions in common traits, like Read/Write and Iterator.
use std::io;

/// A wrapper for an inner iterator which will check for interruptions on each iteration, stopping the iteration when
/// that is requested.
pub struct Iter<I, Interrupt> {
    /// The actual iterator to yield elements from.
    pub inner: I,
    should_interrupt: Interrupt,
}

impl<I, Interrupt> Iter<I, Interrupt>
where
    I: Iterator,
    Interrupt: FnMut() -> bool,
{
    /// Create a new iterator over `inner` which checks for interruptions on each iteration by calling `should_interrupt`.
    ///
    /// Note that this means the consumer of the iterator data should also be able to access `should_interrupt` and
    /// consider it when producing the final result to avoid claiming success even though the operation is only partially
    /// complete.
    pub fn new(inner: I, should_interrupt: Interrupt) -> Self {
        Iter {
            inner,
            should_interrupt,
        }
    }
}

impl<I, Interrupt> Iterator for Iter<I, Interrupt>
where
    I: Iterator,
    Interrupt: FnMut() -> bool,
{
    type Item = I::Item;

    fn next(&mut self) -> Option<Self::Item> {
        if (self.should_interrupt)() {
            return None;
        }
        self.inner.next()
    }
}

/// A wrapper for an inner iterator which will check for interruptions on each iteration.
pub struct IterWithErr<I, EFN, Interrupt> {
    /// The actual iterator to yield elements from.
    pub inner: I,
    make_err: Option<EFN>,
    should_interrupt: Interrupt,
}

impl<I, EFN, E, Interrupt> IterWithErr<I, EFN, Interrupt>
where
    I: Iterator,
    Interrupt: FnMut() -> bool,
    EFN: FnOnce() -> E,
{
    /// Create a new iterator over `inner` which checks for interruptions on each iteration and calls `make_err()` to
    /// signal an interruption happened, causing no further items to be iterated from that point on.
    pub fn new(inner: I, make_err: EFN, should_interrupt: Interrupt) -> Self {
        IterWithErr {
            inner,
            make_err: Some(make_err),
            should_interrupt,
        }
    }
}

impl<I, EFN, E, Interrupt> Iterator for IterWithErr<I, EFN, Interrupt>
where
    I: Iterator,
    Interrupt: FnMut() -> bool,
    EFN: FnOnce() -> E,
{
    type Item = Result<I::Item, E>;

    fn next(&mut self) -> Option<Self::Item> {
        self.make_err.as_ref()?;
        if (self.should_interrupt)() {
            return self.make_err.take().map(|f| Err(f()));
        }
        match self.inner.next() {
            Some(next) => Some(Ok(next)),
            None => {
                self.make_err = None;
                None
            }
        }
    }
}

/// A wrapper for implementers of [`std::io::Read`] or [`std::io::BufRead`] with interrupt support.
///
/// It fails a [read][std::io::Read::read] while an interrupt was requested.
pub struct Read<R, Interrupt> {
    /// The actual implementor of [`std::io::Read`] to which interrupt support will be added.
    pub inner: R,
    /// A predicate that requests cancellation when it returns `true`.
    pub should_interrupt: Interrupt,
}

impl<R, Interrupt> io::Read for Read<R, Interrupt>
where
    R: io::Read,
    Interrupt: FnMut() -> bool,
{
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if (self.should_interrupt)() {
            return Err(std::io::Error::other(gix_error::cancelled("Interrupted")));
        }
        self.inner.read(buf)
    }
}

impl<R, Interrupt> io::BufRead for Read<R, Interrupt>
where
    R: io::BufRead,
    Interrupt: FnMut() -> bool,
{
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        self.inner.fill_buf()
    }

    fn consume(&mut self, amt: usize) {
        self.inner.consume(amt);
    }
}

/// A wrapper for implementers of [`std::io::Write`] with interrupt checks on each write call.
///
/// It fails a [write][std::io::Write::write] while an interrupt was requested.
pub struct Write<W, Interrupt> {
    /// The actual implementor of [`std::io::Write`] to which interrupt support will be added.
    pub inner: W,
    /// A predicate that requests cancellation when it returns `true`.
    pub should_interrupt: Interrupt,
}

impl<W, Interrupt> io::Write for Write<W, Interrupt>
where
    W: std::io::Write,
    Interrupt: FnMut() -> bool,
{
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if (self.should_interrupt)() {
            return Err(std::io::Error::other(gix_error::cancelled("Interrupted")));
        }
        self.inner.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        // Don't interrupt here, allow flushes to happen to prefer disk consistency.
        self.inner.flush()
    }
}

impl<W, Interrupt> io::Seek for Write<W, Interrupt>
where
    W: std::io::Seek,
{
    fn seek(&mut self, pos: io::SeekFrom) -> io::Result<u64> {
        self.inner.seek(pos)
    }
}
