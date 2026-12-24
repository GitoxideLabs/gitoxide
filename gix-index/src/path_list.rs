//! Compact storage and lookup of sorted Git paths.

use bstr::{BStr, BString, ByteSlice};
use gix_error::{Result, bail, validation};

use crate::{
    PathList,
    util::{var_int, write_varint},
};

impl PathList {
    /// Store `paths` in the order given. Reject descending paths and embedded NULs,
    /// as NUL bytes delimit encoded path suffixes. Paths are otherwise not validated.
    pub fn from_sorted<'a>(paths: impl IntoIterator<Item = &'a BStr>) -> Result<Self> {
        let mut data = Vec::new();
        let mut first = Vec::new();
        let mut previous = BStr::new(b"");
        for (i, path) in paths.into_iter().enumerate() {
            if path < previous || path.contains(&0) {
                bail!(validation("index paths must be sorted and free of NUL bytes"));
            }
            let restart = i % 16 == 0;
            let common = if restart {
                0
            } else {
                previous.iter().zip(path.iter()).take_while(|(a, b)| a == b).count()
            };
            write_varint(&mut data, common);
            let start = data.len();
            data.extend_from_slice(&path[common..]);
            if restart {
                first.push(start..data.len());
            }
            data.push(0);
            previous = path;
        }
        data.shrink_to_fit();
        first.shrink_to_fit();
        Ok(Self { data, first })
    }

    /// Allocated bytes for the encoded paths and block offsets.
    pub fn storage_size(&self) -> usize {
        self.data.capacity() + self.first.capacity() * size_of::<std::ops::Range<usize>>()
    }

    /// Start before the first path, reusing a single buffer for subsequent reads.
    pub fn cursor(&self) -> Cursor<'_> {
        Cursor {
            list: self,
            rest: &self.data,
            path: BString::default(),
        }
    }
}

/// A reader for a [path list](PathList).
pub struct Cursor<'a> {
    list: &'a PathList,
    rest: &'a [u8],
    path: BString,
}

impl Cursor<'_> {
    /// Return the next path, or `None` at the end of the list.
    pub fn next_path(&mut self) -> Option<&BStr> {
        if self.rest.is_empty() {
            return None;
        }
        self.decode();
        Some(self.path.as_bstr())
    }

    /// Seek to and return the first path greater than or equal to `key`, or `None` past the end.
    pub fn lower_bound(&mut self, key: &[u8]) -> Option<&BStr> {
        let block = self
            .list
            .first
            .partition_point(|range| &self.list.data[range.clone()] < key);
        if block == 0 {
            self.rest = &self.list.data;
        } else {
            // A complete path always starts with a one-byte zero prefix length.
            self.rest = &self.list.data[self.list.first[block - 1].start - 1..];
        }
        while !self.rest.is_empty() {
            self.decode();
            if self.path.as_slice() >= key {
                return Some(self.path.as_bstr());
            }
        }
        None
    }

    fn decode(&mut self) {
        let (common, rest) = var_int(self.rest).expect("each path starts with an encoded prefix length");
        let end = rest.find_byte(0).expect("each path ends with a NUL");
        self.path.truncate(common as usize);
        self.path.extend_from_slice(&rest[..end]);
        self.rest = &rest[end + 1..];
    }
}
