use gix_error::{Result, ResultExt, validation};
use std::io::Write;

use crate::{State, Version, entry, extension, write::util::CountBytes};

/// A way to specify which of the optional extensions to write.
#[derive(Default, Debug, Copy, Clone)]
pub enum Extensions {
    /// Write all supported optional extensions, invalidating the tree-cache and untracked cache
    /// so Git recomputes them to match the current entries.
    #[default]
    All,
    /// Write all supported optional extensions as-is, assuming the tree-cache and untracked cache
    /// already match the current entries and worktree.
    AllUnconditionally,
    /// Only write the given optional extensions, with each extension being marked by a boolean flag.
    ///
    /// Like [`AllUnconditionally`](Self::AllUnconditionally), selected caches are written as-is
    /// and must already match the current entries and worktree.
    ///
    /// # Note: mandatory extensions
    ///
    /// Mandatory extensions, like `sdir` or other lower-case ones, may not be configured here as they need to be present
    /// or absent depending on the state of the index itself and for it to be valid.
    Given {
        /// Write the tree-cache extension, if present.
        tree_cache: bool,
        /// Write the untracked-cache extension, if present.
        untracked_cache: bool,
        /// Write the resolve-undo extension, if present, preserving the stages of resolved conflicts.
        resolve_undo: bool,
        /// Write the end-of-index-entry extension when the end offset fits in 32 bits.
        end_of_index_entry: bool,
    },
    /// Write no optional extension at all for what should be the smallest possible index
    None,
}

impl Extensions {
    /// Returns `Some(signature)` if it should be written out.
    pub fn should_write(&self, signature: extension::Signature) -> Option<extension::Signature> {
        match self {
            Extensions::None => None,
            Extensions::All | Extensions::AllUnconditionally => Some(signature),
            Extensions::Given {
                tree_cache,
                untracked_cache,
                resolve_undo,
                end_of_index_entry,
            } => match signature {
                extension::tree::SIGNATURE => tree_cache,
                extension::untracked_cache::SIGNATURE => untracked_cache,
                extension::resolve_undo::SIGNATURE => resolve_undo,
                extension::end_of_index_entry::SIGNATURE => end_of_index_entry,
                _ => &false,
            }
            .then(|| signature),
        }
    }
}

/// The options for use when [writing an index][State::write_to()].
///
/// Default options write either index V2 or V3 depending on the content of the entries and
/// all supported optional extensions, invalidating cache extensions.
#[derive(Debug, Default, Clone, Copy)]
pub struct Options {
    /// Configures which extensions to write.
    pub extensions: Extensions,
    /// Set the trailing hash of the produced index to all zeroes to save some time.
    ///
    /// This value is typically controlled by `index.skipHash` and is respected when the index is written
    /// via [`File::write()`](crate::File::write()) and [`File::write_to()`](crate::File::write_to()).
    /// Note that
    pub skip_hash: bool,
}

impl State {
    /// Serialize this instance to `out` with [`options`][Options].
    ///
    /// Cache extensions are invalidated when using [`Extensions::All`], and written as-is otherwise.
    /// This does not mutate the in-memory caches. See [`File::write()`](crate::File::write())
    /// for how to retain valid caches after changing entries.
    pub fn write_to(
        &self,
        out: impl std::io::Write,
        Options {
            extensions,
            skip_hash: _,
        }: Options,
    ) -> Result<Version> {
        let _span = gix_trace::detail!("gix_index::State::write()");
        let num_entries: u32 = self
            .entries()
            .len()
            .try_into()
            .expect("definitely not 4billion entries");
        let (version, removed_entries) = self.required_version_and_removed_entries();

        let mut write = CountBytes::new(out);
        let offset_to_entries =
            header(&mut write, version, num_entries - removed_entries).map_err(gix_hash::io::from_std_io)?;
        entries(&mut write, self, offset_to_entries).map_err(gix_hash::io::from_std_io)?;
        self.write_extensions(write, extensions, num_entries != 0)?;

        Ok(version)
    }

    fn write_extensions<T>(&self, mut write: CountBytes<T>, extensions: Extensions, has_entries: bool) -> Result
    where
        T: std::io::Write,
    {
        let invalidate = matches!(extensions, Extensions::All);
        type WriteExtFn<'a> = &'a dyn Fn(&mut dyn std::io::Write) -> Option<std::io::Result<extension::Signature>>;
        let writers: &[WriteExtFn<'_>] = &[
            &|write| {
                extensions
                    .should_write(extension::tree::SIGNATURE)
                    .and_then(|signature| {
                        self.tree()
                            .map(|tree| tree.write_to_inner(write, invalidate).map(|_| signature))
                    })
            },
            &|write| {
                extensions
                    .should_write(extension::resolve_undo::SIGNATURE)
                    .and_then(|signature| {
                        self.resolve_undo()
                            .map(|paths| extension::resolve_undo::write_to(paths, write).map(|_| signature))
                    })
            },
            &|write| {
                extensions
                    .should_write(extension::untracked_cache::SIGNATURE)
                    .and_then(|signature| {
                        self.untracked().map(|cache| {
                            cache
                                .write_to_inner(write, self.object_hash, invalidate)
                                .map(|_| signature)
                        })
                    })
            },
            &|write| {
                extensions
                    .should_write(extension::fs_monitor::SIGNATURE)
                    .and_then(|signature| {
                        self.fs_monitor()
                            .map(|monitor| monitor.write_to(write, self.entries()).map(|_| signature))
                    })
            },
            &|write| {
                self.is_sparse()
                    .then(|| extension::sparse::write_to(write).map(|_| extension::sparse::SIGNATURE))
            },
        ];

        let offset_to_extensions = write.count;
        let mut extension_toc = Vec::new();
        for write_ext in writers {
            let offset = write.count;
            if let Some(signature) = write_ext(&mut write).transpose().map_err(gix_hash::io::from_std_io)? {
                let ext_size = u32::try_from(write.count - offset - extension::MIN_SIZE as u64)
                    .or_raise(|| validation("Index extension size exceeds the 32-bit limit"))?;
                extension_toc.push((signature, ext_size));
            }
        }

        if has_entries
            && extensions
                .should_write(extension::end_of_index_entry::SIGNATURE)
                .is_some()
            && !extension_toc.is_empty()
            && let Ok(offset_to_extensions) = u32::try_from(offset_to_extensions)
        {
            extension::end_of_index_entry::write_to(
                write.inner,
                self.object_hash,
                offset_to_extensions,
                extension_toc,
            )?;
        }
        Ok(())
    }
}

impl State {
    /// Return the version needed to store all entries, along with the number of entries that are removed when writing.
    fn required_version_and_removed_entries(&self) -> (Version, u32) {
        let (mut version, mut removed_entries) = (Version::V2, 0);
        for entry in &self.entries {
            if entry.flags.contains(entry::Flags::EXTENDED) {
                version = Version::V3;
            }
            if entry.flags.contains(entry::Flags::REMOVE) {
                removed_entries += 1;
            }
        }
        (version, removed_entries)
    }
}

fn header<T: std::io::Write>(out: &mut CountBytes<T>, version: Version, num_entries: u32) -> std::io::Result<u64> {
    let version = match version {
        Version::V2 => 2_u32.to_be_bytes(),
        Version::V3 => 3_u32.to_be_bytes(),
        Version::V4 => 4_u32.to_be_bytes(),
    };

    let mut header = [0; crate::decode::header::SIZE];
    header[..4].copy_from_slice(crate::decode::header::SIGNATURE);
    header[4..8].copy_from_slice(&version);
    header[8..].copy_from_slice(&num_entries.to_be_bytes());
    out.write_all(&header)?;

    Ok(out.count)
}

fn entries<T: std::io::Write>(out: &mut CountBytes<T>, state: &State, header_size: u64) -> std::io::Result<()> {
    for entry in state.entries() {
        if entry.flags.contains(entry::Flags::REMOVE) {
            continue;
        }
        entry.write_to(&mut *out, state)?;
        match (out.count - header_size) % 8 {
            0 => {}
            n => {
                let eight_null_bytes = [0u8; 8];
                out.write_all(&eight_null_bytes[n as usize..])?;
            }
        }
    }

    Ok(())
}

mod util {
    pub struct CountBytes<T> {
        pub count: u64,
        pub inner: T,
    }

    impl<T> CountBytes<T>
    where
        T: std::io::Write,
    {
        pub fn new(inner: T) -> Self {
            CountBytes { inner, count: 0 }
        }
    }

    impl<T> std::io::Write for CountBytes<T>
    where
        T: std::io::Write,
    {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            let written = self.inner.write(buf)?;
            self.count = self
                .count
                .checked_add(written as u64)
                .ok_or_else(|| std::io::Error::other("Index size exceeds the 64-bit byte count"))?;
            Ok(written)
        }

        fn write_all(&mut self, buf: &[u8]) -> std::io::Result<()> {
            let count = self
                .count
                .checked_add(buf.len() as u64)
                .ok_or_else(|| std::io::Error::other("Index size exceeds the 64-bit byte count"))?;
            self.inner.write_all(buf)?;
            self.count = count;
            Ok(())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            self.inner.flush()
        }
    }

    #[test]
    fn writes_track_offsets_beyond_u32() -> gix_error::TestResult {
        use std::io::Write;
        let mut out = CountBytes {
            count: u64::from(u32::MAX) - 1,
            inner: Vec::new(),
        };
        out.write_all(b"ab")?;
        assert_eq!(out.write(b"c")?, 1, "a single write also succeeds past 4 GiB");
        assert_eq!(out.count, u64::from(u32::MAX) + 2, "the count keeps its high bits");
        assert_eq!(out.inner, b"abc", "all bytes reach the sink");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eoie_depends_on_the_start_of_extensions() -> gix_error::TestResult {
        let object_hash = gix_testtools::object_hash();
        let mut state = State::new(object_hash);
        state.is_sparse = true;

        let sdir = b"sdir\0\0\0\0";
        let mut with_eoie = sdir.to_vec();
        extension::end_of_index_entry::write_to(
            &mut with_eoie,
            object_hash,
            u32::MAX,
            [(extension::sparse::SIGNATURE, 0)],
        )?;
        for (count, expected) in [
            (u64::from(u32::MAX), with_eoie.as_slice()),
            (u64::from(u32::MAX) + 1, sdir.as_slice()),
        ] {
            let mut out = Vec::new();
            state.write_extensions(CountBytes { count, inner: &mut out }, Extensions::All, true)?;
            assert_eq!(
                out, expected,
                "only EOIE depends on whether the offset {count} fits in u32, so not fittings just means no EOIE is written"
            );
        }
        Ok(())
    }
}
