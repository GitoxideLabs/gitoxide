//! Compression state and a [`std::io::Write`] adapter for producing zlib streams.

use crate::Compression;

mod sirocco_backend;
use sirocco_backend::Backend;

/// A utility to zlib compress anything that is written via its [Write][std::io::Write] implementation.
///
/// Be sure to call `flush()` when done to finalize the deflate stream.
pub struct Write<W> {
    backend: Backend,
    compression: Compression,
    inner: W,
}

impl<W> Clone for Write<W>
where
    W: Clone,
{
    fn clone(&self) -> Self {
        Write {
            backend: Backend::new(self.compression),
            compression: self.compression,
            inner: self.inner.clone(),
        }
    }
}

/// Implementations that need access to the private fields of the public writer adapter.
mod impls {
    use std::io;

    use crate::Compression;
    use crate::stream::deflate::{self, Backend};

    impl<W> deflate::Write<W>
    where
        W: io::Write,
    {
        /// Create a new instance writing bytes compressed with `level` to `inner`.
        pub fn new(inner: W, level: Compression) -> deflate::Write<W> {
            deflate::Write {
                backend: Backend::new(level),
                compression: level,
                inner,
            }
        }

        /// Reset the compressor, starting a new compression stream.
        ///
        /// That way multiple streams can be written to the same inner writer.
        pub fn reset(&mut self) {
            self.backend.reset();
        }

        /// Consume `self` and return the inner writer.
        pub fn into_inner(self) -> W {
            self.inner
        }
    }

    impl<W: io::Write> io::Write for deflate::Write<W> {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.backend.write(&mut self.inner, buf)
        }

        fn flush(&mut self) -> io::Result<()> {
            self.backend.finish(&mut self.inner)
        }
    }
}
