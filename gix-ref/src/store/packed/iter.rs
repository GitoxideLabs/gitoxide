use gix_error::{ErrorExt, Message, Result, corruption};

use gix_object::bstr::{BStr, BString, ByteSlice};

use crate::store_impl::{packed, packed::decode};

/// packed-refs specific functionality
impl packed::Buffer {
    /// Return an iterator of references stored in this packed refs buffer, ordered by reference name.
    /// Header failures include [metadata](gix_error::Error::metadata()) `input` (bytes), the first line without its
    /// newline.
    ///
    /// # Note
    ///
    /// There is no namespace support in packed iterators. It can be emulated using `iter_prefixed(…)`.
    pub fn iter(&self) -> Result<packed::Iter<'_>> {
        packed::Iter::new(self.as_ref(), self.object_hash)
    }

    /// Return an iterator yielding only references matching the given prefix, ordered by reference name.
    /// Header failures include [metadata](gix_error::Error::metadata()) `input` (bytes), the first selected line without
    /// its newline.
    pub fn iter_prefixed(&self, prefix: BString) -> Result<packed::Iter<'_>> {
        Ok(packed::Iter {
            data: self.as_ref(),
            object_hash: self.object_hash,
            cursor: self.iter_cursor(Some(prefix.as_bstr()))?,
            prefix: Some(prefix),
        })
    }

    pub(crate) fn iter_cursor(&self, prefix: Option<&BStr>) -> Result<Cursor> {
        let offset = prefix.map_or(0, |prefix| self.binary_search_by(prefix).unwrap_or_else(|(_, pos)| pos));
        Cursor::new(self.as_ref(), offset)
    }

    pub(crate) fn next_at(&self, cursor: &mut Cursor, prefix: Option<&BStr>) -> Option<Result<packed::Reference<'_>>> {
        cursor.next(self.as_ref(), self.object_hash, prefix)
    }
}

impl<'a> Iterator for packed::Iter<'a> {
    type Item = Result<packed::Reference<'a>>;

    /// Decode failures include [metadata](gix_error::Error::metadata()) `line` (one-based line number within this
    /// iterator's input) and `input` (line bytes).
    fn next(&mut self) -> Option<Self::Item> {
        self.cursor.next(
            self.data,
            self.object_hash,
            self.prefix.as_ref().map(|prefix| prefix.as_bstr()),
        )
    }
}

/// The iteration position is independent of the backing buffer so an iterator can own its snapshot.
pub(crate) struct Cursor {
    offset: usize,
    current_line: usize,
}

impl Cursor {
    fn new(data: &[u8], mut offset: usize) -> Result<Self> {
        let mut current_line = 1;
        let mut input = &data[offset..];
        if input.first() == Some(&b'#') {
            let start = input;
            decode::header(&mut input).map_err(|()| {
                corruption("Invalid packed reference header")
                    .with_input(start.lines().next().unwrap_or(start))
                    .raise()
            })?;
            offset += start.len() - input.len();
            current_line += 1;
        }
        Ok(Self { offset, current_line })
    }

    fn next<'a>(
        &mut self,
        data: &'a [u8],
        object_hash: gix_hash::Kind,
        prefix: Option<&BStr>,
    ) -> Option<Result<packed::Reference<'a>>> {
        let start = &data[self.offset..];
        if start.is_empty() {
            return None;
        }

        let mut input = start;
        match decode::reference(&mut input, object_hash) {
            Ok(reference) => {
                self.offset += start.len() - input.len();
                self.current_line += 1 + usize::from(reference.object.is_some());
                if prefix.is_some_and(|prefix| !reference.name.as_bstr().starts_with_str(prefix)) {
                    self.offset = data.len();
                    return None;
                }
                Some(Ok(reference))
            }
            Err(err) => {
                let (failed_line, next) = start
                    .find_byte(b'\n')
                    .map_or((start, &[][..]), |pos| start.split_at(pos + 1));
                self.offset += start.len() - next.len();
                let line_number = self.current_line;
                self.current_line += 1;

                Some(Err(err.and_raise(
                    Message::new("Invalid packed reference")
                        .with_input(failed_line.strip_suffix(b"\n").unwrap_or(failed_line))
                        .with("line", line_number),
                )))
            }
        }
    }
}

impl<'a> packed::Iter<'a> {
    /// Return a new iterator after successfully parsing the possibly existing first line of the given `packed` refs buffer,
    /// parsing object ids as `object_hash`.
    /// Header failures include [metadata](gix_error::Error::metadata()) `input` (bytes), the first line without its
    /// newline.
    pub fn new(packed: &'a [u8], object_hash: gix_hash::Kind) -> Result<Self> {
        Ok(packed::Iter {
            data: packed,
            object_hash,
            cursor: Cursor::new(packed, 0)?,
            prefix: None,
        })
    }

    /// Like [`Iterator::next()`], but also return the record's raw bytes, including its optional peeled line and line endings.
    pub(in crate::store_impl::packed) fn next_with_record(
        &mut self,
    ) -> Option<Result<(packed::Reference<'a>, &'a [u8])>> {
        let start = self.cursor.offset;
        let item = self.next()?;
        Some(item.map(|reference| (reference, &self.data[start..self.cursor.offset])))
    }
}
