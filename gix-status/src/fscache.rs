//! **Windows-only** worktree metadata caching. During per-entry modification
//! checks, parent directories can be enumerated lazily so that
//! `index_as_worktree` can reuse stat results instead of issuing a per-file
//! `lstat`. This trade only pays off where per-file stat is expensive
//! and where the dirwalk returns basic stat information, so only on Windows.
//!
//! [`FsCache`] lazily enumerates parent directories in batches and keeps the results
//! in the status worker
//! that asked for them. It is not a long-lived cache: it is built during one
//! status call and discarded with the worker state. Lookups are transparent:
//! misses fall through to a live syscall, so cache misses affect speed only.
//! Cached entries retain normalized index stats and the filesystem's file type
//! so worktree checks can compare them directly.
//!
//! The Windows enumeration buffer is reused by the worker. If native
//! enumeration fails, use the standard-library iterator.

use std::{ops::Range, path::Path};

use bstr::{BStr, BString, ByteSlice};
use gix_index::entry::{Stat, stat::Time};

use crate::SymlinkCheck;

mod windows;

/// Direct entries in bytewise name order, with all names in one backing buffer.
#[derive(Default)]
struct DirectoryEntries {
    names: Vec<u8>,
    entries: Vec<NamedMetadata>,
    next: usize,
}

struct NamedMetadata {
    name: Range<usize>,
    metadata: CachedMetadata,
}

impl DirectoryEntries {
    fn push(&mut self, name: &[u8], metadata: CachedMetadata) {
        let start = self.names.len();
        self.names.extend_from_slice(name);
        self.entries.push(NamedMetadata {
            name: start..self.names.len(),
            metadata,
        });
    }

    fn finish(mut self) -> Option<Self> {
        let name = |item: &NamedMetadata| &self.names[item.name.clone()];
        if !self.entries.is_sorted_by(|left, right| name(left) < name(right)) {
            self.entries.sort_unstable_by(|left, right| name(left).cmp(name(right)));
            if !self.entries.is_sorted_by(|left, right| name(left) < name(right)) {
                // A directory modified during enumeration can have ambiguous entries.
                return None;
            }
        }
        Some(self)
    }

    fn get(&mut self, filename: &BStr) -> Option<&CachedMetadata> {
        let name = |item: &NamedMetadata| &self.names[item.name.clone()];
        let filename = filename.as_bytes();
        // Index checks usually walk a directory in name order. Missing paths,
        // gaps, and revisits can use the same sorted records for binary search.
        let position = if self.entries.get(self.next).is_some_and(|entry| name(entry) == filename) {
            self.next
        } else {
            self.entries.binary_search_by(|entry| name(entry).cmp(filename)).ok()?
        };
        self.next = position + 1;
        Some(&self.entries[position].metadata)
    }
}

/// The parts of directory entry metadata that status uses.
pub(crate) struct CachedMetadata {
    mtime: Time,
    ctime: Time,
    pub(crate) size: u64,
    pub(crate) file_type: FileType,
}

impl CachedMetadata {
    pub(crate) fn stat(&self) -> Stat {
        Stat {
            mtime: self.mtime,
            ctime: self.ctime,
            size: self.size as u32,
            ..Default::default()
        }
    }
}

pub(crate) enum FileType {
    File,
    Directory,
    Symlink,
    Other,
}

impl FileType {
    pub(crate) fn is_file(&self) -> bool {
        matches!(self, Self::File)
    }

    pub(crate) fn is_dir(&self) -> bool {
        matches!(self, Self::Directory)
    }

    pub(crate) fn is_symlink(&self) -> bool {
        matches!(self, Self::Symlink)
    }
}

impl From<std::fs::FileType> for FileType {
    fn from(kind: std::fs::FileType) -> Self {
        if kind.is_symlink() {
            Self::Symlink
        } else if kind.is_dir() {
            Self::Directory
        } else if kind.is_file() {
            Self::File
        } else {
            Self::Other
        }
    }
}

/// Thread-local, lazily populated worktree metadata cache.
///
/// Each lookup caches the entry's parent directory, keyed by the worktree
/// relative directory path. Directory entries are keyed by filename only. This
/// keeps the cache independent from pathspecs and excludes while avoiding a
/// live `lstat` for every tracked file in directories that have already been
/// enumerated.
pub struct FsCache {
    /// Verify parents before their first enumeration. Cached names can then be
    /// checked without reconstructing a disk path for each indexed file.
    paths: SymlinkCheck,
    reader: windows::DirectoryReader,
    pub(crate) directory_stats: Option<Vec<(BString, Stat)>>,
    /// Cache of direct directory listings, keyed by worktree-relative parent
    /// directory path.
    ///
    /// Keys use the same byte representation as index paths: forward slashes,
    /// no leading slash, and an empty key for the worktree root. Values are
    /// `Some(entries)` when that directory was enumerated successfully and
    /// `None` when enumeration failed, for example because the directory was
    /// removed or inaccessible. Caching failed enumerations prevents repeated
    /// directory-open attempts for multiple tracked entries in the same missing
    /// directory; callers still fall through to live per-file metadata and
    /// preserve correctness.
    ///
    /// `DirectoryEntries` itself is keyed only by direct filename, not by full
    /// worktree-relative path. This keeps each cached listing small and mirrors
    /// the Windows API result shape: first resolve the parent directory, then
    /// look up the requested basename in that listing.
    directories: hashbrown::HashMap<BString, Option<DirectoryEntries>>,
}

impl FsCache {
    /// Create an empty cache rooted at `worktree`.
    pub fn new(worktree: &Path) -> Self {
        FsCache {
            paths: SymlinkCheck::new(worktree.to_owned(), gix_fs::symlink::Junctions::Allow),
            reader: Default::default(),
            directory_stats: None,
            directories: Default::default(),
        }
    }

    /// Return cached metadata for `rela_path`, populating its parent directory
    /// on first use. `None` means the cache couldn't help and callers should
    /// fall back to a live `lstat`.
    pub(crate) fn get(&mut self, rela_path: &BStr) -> Option<&CachedMetadata> {
        let (dir, filename) = match rela_path.rfind_byte(b'/') {
            Some(pos) => (&rela_path[..pos], &rela_path[pos + 1..]),
            None => (BStr::new(b""), rela_path),
        };
        if filename.is_empty() {
            return None;
        }

        self.directories
            .entry_ref(dir)
            .or_insert_with(|| {
                let path = gix_path::from_bstr(rela_path).ok()?;
                let path = self
                    .paths
                    .verified_path_with(path.as_ref(), |relative, metadata| {
                        if let Some(stats) = self.directory_stats.as_mut()
                            && metadata.is_dir()
                            && let Ok(stat) = Stat::from_fs(&metadata.into())
                            && let Ok(path) = gix_path::into_bstr(relative)
                        {
                            stats.push((gix_path::to_unix_separators_on_windows(path).into_owned(), stat));
                        }
                    })
                    .ok()?;
                directory_entries(path.parent()?, &mut self.reader)
            })
            .as_mut()?
            .get(filename)
    }
}

/// Read direct entries, retaining usable results even if individual entries fail.
/// Missing names always fall through to live metadata in the status worker.
fn directory_entries(dir: &Path, reader: &mut windows::DirectoryReader) -> Option<DirectoryEntries> {
    let mut entries = DirectoryEntries::default();
    if reader
        .read(dir, |name, metadata| {
            entries.push(name.as_bytes(), metadata);
        })
        .is_some()
    {
        return entries.finish();
    }
    entries = DirectoryEntries::default();
    for entry in std::fs::read_dir(dir).ok()? {
        let Ok(entry) = entry else { continue };
        let Ok(filename) = entry.file_name().into_string() else {
            continue;
        };
        // On Windows this reuses the directory-enumeration result, without a
        // per-entry metadata syscall, and does not follow symlinks or junctions.
        let Ok(metadata) = entry.metadata() else { continue };
        let file_type = metadata.file_type().into();
        let size = metadata.len();
        // Use shared index normalization once per cached entry. Unusable
        // timestamps must take the live path and produce its usual errors.
        let Ok(stat) = gix_index::entry::Stat::from_fs(&metadata.into()) else {
            continue;
        };
        entries.push(
            filename.as_bytes(),
            CachedMetadata {
                mtime: stat.mtime,
                ctime: stat.ctime,
                size,
                file_type,
            },
        );
    }
    entries.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gix_error::TestResult;
    use std::{
        io::Write,
        os::windows::{
            ffi::OsStringExt,
            fs::{FileTimesExt, symlink_dir, symlink_file},
        },
        time::{Duration, UNIX_EPOCH},
    };
    use std::path::PathBuf;

    fn fixture() -> TestResult<PathBuf> {
        let (path, ()) = gix_testtools::scripted_fixture_read_only_with_post("fscache.sh", 4, |fixture| {
            if let gix_testtools::FixtureState::Uninitialized(path) = fixture {
                let wide = path.join("wide");
                std::fs::create_dir(&wide)?;
                for n in 0..300 {
                    std::fs::File::create(wide.join(format!("{}{n:03}", "a".repeat(110))))?;
                }
                std::fs::File::create(wide.join("café"))?;
                // Ensure mtime differs from creation time, including a subsecond component.
                std::fs::File::options()
                    .write(true)
                    .open(path.join("file"))?
                    .set_times(
                        std::fs::FileTimes::new()
                            .set_created(UNIX_EPOCH + Duration::new(1_600_000_000, 765_432_100))
                            .set_modified(UNIX_EPOCH + Duration::new(1_700_000_000, 123_456_700)),
                    )?;
                let mut before_epoch = std::fs::File::create(path.join("before-epoch"))?;
                before_epoch.write_all(b"old")?;
                before_epoch.set_modified(UNIX_EPOCH - Duration::from_secs(1))?;
                drop(before_epoch);
                std::fs::File::create(path.join("before-epoch-created"))?
                    .set_times(std::fs::FileTimes::new().set_created(UNIX_EPOCH - Duration::from_secs(1)))?;
                // Mark the empty file sparse before extending it, avoiding a 4-GiB allocation.
                // Windows fixture generation never creates archives of this logical size.
                let sparse_path = path.join("sparse");
                let sparse = std::fs::File::create(&sparse_path)?;
                let output = std::process::Command::new("fsutil.exe")
                    .args(["sparse", "setflag"])
                    .arg(&sparse_path)
                    .output()?;
                if output.status.success() {
                    sparse.set_len((1_u64 << 32) + 123)?;
                } else {
                    eprintln!("Skipping large-file comparison: sparse files unavailable: {output:?}");
                }
                std::fs::write(
                    path.join(std::ffi::OsString::from_wide(&[0xd800])),
                    b"unpaired surrogate",
                )?;
                for result in [
                    symlink_file("file", path.join("file-link")),
                    symlink_dir("directory", path.join("directory-link")),
                ] {
                    match result {
                        Ok(()) => {}
                        Err(err) if err.raw_os_error() == Some(1314) => {
                            eprintln!("Skipping symlink comparison: symlink creation requires a privilege");
                        }
                        Err(err) => return Err(err.into()),
                    }
                }
                let output = std::process::Command::new("cmd.exe")
                    .args(["/D", "/C", "mklink", "/J", "junction", "directory"])
                    .current_dir(path)
                    .output()?;
                assert!(output.status.success(), "junction creation failed: {output:?}");
            }
            Ok(())
        })?;
        Ok(path)
    }

    fn assert_matches_live(cache: &mut FsCache, name: &str) -> TestResult {
        let live = gix_index::fs::Metadata::from_path_no_follow(&cache.paths.inner.root().join(name))?;
        let cached = cache.get(name.as_bytes().as_bstr()).expect("fixture entry is cached");
        assert_eq!(
            cached.file_type.is_file(),
            live.is_file(),
            "regular file classification for {name}"
        );
        assert_eq!(
            cached.file_type.is_dir(),
            live.is_dir(),
            "directory classification for {name}"
        );
        assert_eq!(
            cached.file_type.is_symlink(),
            live.is_symlink(),
            "symlink classification for {name}"
        );
        assert_eq!(cached.size, live.len(), "full file size for {name}");
        assert_eq!(
            cached.stat(),
            gix_index::entry::Stat::from_fs(&live)?,
            "index size, mtime and creation time for {name}"
        );
        for mode in [
            gix_index::entry::Mode::FILE,
            gix_index::entry::Mode::FILE_EXECUTABLE,
            gix_index::entry::Mode::DIR,
            gix_index::entry::Mode::COMMIT,
            gix_index::entry::Mode::SYMLINK,
        ] {
            for has_symlinks in [false, true] {
                for executable_bit in [false, true] {
                    assert_eq!(
                        mode.change_to_match_fs_with_values(
                            cached.file_type.is_file(),
                            cached.file_type.is_dir(),
                            cached.file_type.is_symlink(),
                            false,
                            has_symlinks,
                            executable_bit,
                        ),
                        mode.change_to_match_fs(&live, has_symlinks, executable_bit),
                        "mode changes for {name} with {mode:?}, symlinks={has_symlinks}, executable_bit={executable_bit}"
                    );
                }
            }
        }
        Ok(())
    }

    #[test]
    fn lookups_use_exact_bytes_across_gaps_and_revisits() {
        let mut listing = DirectoryEntries::default();
        for (name, size) in [(b"b", 2), (b"a", 1), (b"B", 3), (b"z", 4)] {
            listing.push(
                name,
                CachedMetadata {
                    mtime: Time::default(),
                    ctime: Time::default(),
                    size,
                    file_type: FileType::File,
                },
            );
        }
        let mut listing = listing.finish().expect("names are distinct");
        for (name, size) in [(b"B", 3), (b"a", 1), (b"z", 4), (b"b", 2), (b"z", 4)] {
            assert_eq!(
                listing.get(name.as_bstr()).map(|entry| entry.size),
                Some(size),
                "look up the exact name"
            );
        }
        assert!(
            listing.get(b"A".as_bstr()).is_none(),
            "leave other spellings to live lookup"
        );
        listing.push(
            b"a",
            CachedMetadata {
                mtime: Time::default(),
                ctime: Time::default(),
                size: 5,
                file_type: FileType::File,
            },
        );
        assert!(listing.finish().is_none(), "duplicate names fall back to live metadata");
    }

    #[test]
    fn native_reader_consumes_multiple_batches() -> TestResult {
        let worktree = fixture()?;
        let mut reader = windows::DirectoryReader::default();
        let mut names = std::collections::BTreeSet::new();
        reader
            .read(&worktree.join("wide"), |name, metadata| {
                assert!(metadata.file_type.is_file(), "the native listing gives the type");
                names.insert(name.to_owned());
            })
            .expect("a Windows directory is readable without the fallback");
        assert_eq!(names.len(), 301, "the buffer is reused until enumeration completes");
        assert!(names.contains("café"), "the native listing decodes UTF-16 names");
        Ok(())
    }

    #[test]
    fn cached_metadata_matches_live() -> TestResult {
        let worktree = fixture()?;
        let mut cache = FsCache::new(&worktree);
        assert!(cache.directories.is_empty(), "construction does not enumerate");
        for name in ["file", "directory", "directory/file", "junction"] {
            assert_matches_live(&mut cache, name)?;
        }
        for name in ["file-link", "directory-link"] {
            if worktree.join(name).symlink_metadata().is_ok() {
                assert_matches_live(&mut cache, name)?;
                let stat = cache.get(name.as_bytes().as_bstr()).expect("link is cached");
                assert!(
                    stat.file_type.is_symlink() && !stat.file_type.is_dir(),
                    "links are never directories"
                );
            } else {
                eprintln!("Skipping {name} comparison: fixture could not create symlink (privilege required)");
            }
        }
        let stat = cache.get(b"file".as_bstr()).expect("file is cached").stat();
        assert_ne!(
            stat.ctime, stat.mtime,
            "ctime uses creation time, not modification time"
        );
        assert_eq!(stat.mtime.nsecs, 123_456_700, "subsecond precision is preserved");
        assert_eq!(
            stat.ctime.nsecs, 765_432_100,
            "creation-time subsecond precision is preserved"
        );
        assert_eq!(cache.directories.len(), 2, "only requested parents are enumerated");
        let junction = cache.get(b"junction".as_bstr()).expect("junction is cached");
        assert!(
            junction.file_type.is_symlink() && !junction.file_type.is_dir(),
            "junctions are symlinks, never directories"
        );
        Ok(())
    }

    #[test]
    fn unrepresentable_metadata_and_names_are_skipped() -> TestResult {
        let mut cache = FsCache::new(&fixture()?);
        for name in ["before-epoch", "before-epoch-created"] {
            assert!(
                cache.get(name.as_bytes().as_bstr()).is_none(),
                "pre-epoch timestamps must fall back, not saturate to zero: {name}"
            );
            let live = gix_index::fs::Metadata::from_path_no_follow(&cache.paths.inner.root().join(name))?;
            let err = gix_index::entry::Stat::from_fs(&live).expect_err("pre-epoch timestamps remain errors");
            assert_eq!(
                err.duration(),
                std::time::Duration::from_secs(1),
                "the original timestamp error survives"
            );
        }
        assert!(
            cache.get("\u{fffd}".as_bytes().as_bstr()).is_none(),
            "unpaired surrogates must not become replacement-character keys"
        );
        assert_matches_live(&mut cache, "file")?;
        Ok(())
    }

    #[test]
    fn full_size_is_preserved_beyond_the_index_limit() -> TestResult {
        let mut cache = FsCache::new(&fixture()?);
        let metadata = cache.get(b"sparse".as_bstr()).expect("sparse file is cached");
        if metadata.size == 0 {
            eprintln!("Skipping large-file comparison: fixture filesystem could not mark the file sparse");
            return Ok(());
        }
        assert_eq!(
            metadata.size,
            (1_u64 << 32) + 123,
            "full file size is available to content comparison"
        );
        assert_eq!(metadata.stat().size, 123, "only the index size is truncated");
        assert_matches_live(&mut cache, "sparse")
    }

    #[test]
    fn missing_entries_and_failed_enumerations_still_allow_live_metadata() -> TestResult {
        // This exercises writes after enumeration, so it needs a private writable fixture.
        let dir = gix_testtools::tempfile::tempdir()?;
        let mut cache = FsCache::new(dir.path());
        assert!(
            cache.get(b"file".as_bstr()).is_none(),
            "an absent entry misses the cache"
        );
        std::fs::write(dir.path().join("file"), b"new")?;
        assert!(
            cache.get(b"file".as_bstr()).is_none(),
            "a cached listing is not refreshed"
        );
        assert_eq!(
            gix_index::fs::Metadata::from_path_no_follow(&dir.path().join("file"))?.len(),
            3,
            "a cache miss must allow the live path to find a newly created entry"
        );

        assert!(
            cache.get(b"missing/file".as_bstr()).is_none(),
            "a missing parent cannot be enumerated"
        );
        assert!(
            cache
                .directories
                .get(b"missing".as_bstr())
                .expect("failed enumeration is cached")
                .is_none(),
            "failed enumeration remains cached separately from an empty listing"
        );
        std::fs::create_dir(dir.path().join("missing"))?;
        std::fs::write(dir.path().join("missing/file"), b"later")?;
        assert!(
            cache.get(b"missing/file".as_bstr()).is_none(),
            "failed enumeration is not retried"
        );
        assert_eq!(
            gix_index::fs::Metadata::from_path_no_follow(&dir.path().join("missing/file"))?.len(),
            5,
            "failed enumeration must still allow successful live metadata"
        );
        Ok(())
    }

    #[test]
    fn refuse_to_enumerate_through_a_junction() -> TestResult {
        let worktree = fixture()?;
        let mut cache = FsCache::new(&worktree);
        assert!(
            cache.get(b"junction/file".as_bstr()).is_none(),
            "a cache lookup must not follow a directory junction"
        );
        assert_matches_live(&mut cache, "directory/file")
    }

    #[test]
    fn differently_cased_names_miss_the_cache() -> TestResult {
        let worktree = fixture()?;
        let mut cache = FsCache::new(&worktree);
        assert!(cache.get(b"File".as_bstr()).is_none(), "cache keys match exact names");
        let live = gix_index::fs::Metadata::from_path_no_follow(&worktree.join("File"));
        match live {
            Ok(live) => assert_eq!(live.len(), 5, "case-insensitive filesystems resolve the live fallback"),
            Err(err) => assert_eq!(
                err.kind(),
                std::io::ErrorKind::NotFound,
                "case-sensitive filesystems retain their native result"
            ),
        }
        assert_matches_live(&mut cache, "file")?;
        Ok(())
    }
}
