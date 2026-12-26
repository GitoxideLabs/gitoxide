use std::{
    hash::Hasher,
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
};

use bstr::{BStr, ByteSlice};
use gix_parallel::OnceCell;
use hashbrown::HashTable;

use crate::{AccelerateLookup, Entry, State};

pub(crate) struct Lookup<T> {
    probes: AtomicUsize,
    table: OnceCell<HashTable<T>>,
}

pub(crate) struct DirEntry {
    pos: usize,
    len: usize,
}

impl DirEntry {
    fn path<'a>(&self, index: &'a State) -> &'a [u8] {
        &index.entries[self.pos].path(index)[..self.len]
    }
}

fn hash(name: &[u8]) -> u64 {
    hash_from(fnv::FnvHasher::default(), name)
}

fn hash_from(mut hasher: fnv::FnvHasher, name: &[u8]) -> u64 {
    for b in name {
        hasher.write_u8(b.to_ascii_lowercase());
    }
    hasher.finish()
}

fn matches(a: &[u8], b: &[u8], ignore_case: bool) -> bool {
    a == b || (ignore_case && a.eq_ignore_ascii_case(b))
}

impl<T> Lookup<T> {
    pub(super) fn new() -> Self {
        Self {
            probes: AtomicUsize::new(0),
            table: OnceCell::new(),
        }
    }

    // Each partition looks at logarithmically many scattered entries. Limit this work to
    // a fraction of one sequential index scan before switching to the bulk table. Small
    // indexes go directly to hashing. Racing readers can overshoot this heuristic safely:
    // only the OnceCell publishes data. Err requests the table, not a negative result.
    fn probe(&self, index: &State, path: &BStr, ignore_case: bool, directory: bool) -> Result<Option<usize>, ()> {
        const ENTRIES_PER_PROBE: usize = 256;
        let mut entries = index.entries();
        let budget = (entries.len() / ENTRIES_PER_PROBE).saturating_sub(self.probes.load(Relaxed));
        let mut work = 0;
        while let Some(entry) = entries.first() {
            if work >= budget {
                return Err(());
            }
            let candidate = entry.path(index);
            work += 1;
            let common = candidate
                .iter()
                .zip(path.iter())
                .take_while(|(a, b)| a == b || (ignore_case && a.eq_ignore_ascii_case(b)))
                .count();
            if common == path.len() {
                let exact = candidate.len() == common;
                let found = if directory {
                    candidate.get(common) == Some(&b'/') || (exact && super::entry_is_dir(entry))
                } else {
                    exact
                };
                if found {
                    self.probes.fetch_add(work, Relaxed);
                    return Ok(Some(index.entries.len() - entries.len()));
                }
                if exact {
                    // A later conflict stage could still be a gitlink.
                    entries = &entries[1..];
                    continue;
                }
            }
            entries = &entries[1..];
            // Jump to the next possible spelling of the mismatching byte. If both
            // spellings sort before us, skip this exact prefix, not its case variants.
            let prefix = &candidate[..common];
            let next = path
                .get(common)
                .copied()
                .or(directory.then_some(b'/'))
                .and_then(|byte| {
                    let (lo, hi) = if ignore_case {
                        (byte.to_ascii_uppercase(), byte.to_ascii_lowercase())
                    } else {
                        (byte, byte)
                    };
                    [lo, hi]
                        .into_iter()
                        .find(|b| candidate.get(common).is_none_or(|got| got < b))
                });
            if next.is_none() && prefix.is_empty() {
                break;
            }
            let skip = entries.partition_point(|entry| {
                let name = entry.path(index);
                name.starts_with(prefix) && next.is_none_or(|byte| name.get(common).is_none_or(|&got| got < byte))
            });
            entries = &entries[skip..];
        }
        self.probes.fetch_add(work, Relaxed);
        Ok(None)
    }
}

impl<'a> AccelerateLookup<'a> {
    /// Finish building both tables for an exhaustive walk, reusing any table already built.
    /// This is a no-op if both are ready.
    pub fn prepare_all(&self) {
        // Only this path initializes both cells, always files before directories. Independent
        // promotion never waits on the other cell, even when racing with this call.
        self.files.table.get_or_init(|| {
            let mut files = None;
            self.dirs.table.get_or_init(|| {
                let (entries, dirs) = self.index.prepare_icase_tables::<true, true>();
                files = Some(entries);
                dirs
            });
            files.unwrap_or_else(|| self.index.prepare_icase_tables::<true, false>().0)
        });
        self.dirs
            .table
            .get_or_init(|| self.index.prepare_icase_tables::<false, true>().1);
    }

    pub(super) fn file(&self, path: &BStr, ignore_case: bool) -> Option<&'a Entry> {
        let index = self.index;
        let table = if let Some(table) = self.files.table.get() {
            table
        } else if let Ok(pos) = self.files.probe(index, path, ignore_case, false) {
            return pos.map(|pos| &index.entries[pos]);
        } else {
            self.files
                .table
                .get_or_init(|| index.prepare_icase_tables::<true, false>().0)
        };
        table
            .find(hash(path), |&pos| {
                matches(index.entries[pos].path(index), path, ignore_case)
            })
            .map(|&pos| &index.entries[pos])
    }

    pub(super) fn directory(&self, path: &BStr, ignore_case: bool) -> Option<&'a Entry> {
        let index = self.index;
        let table = if let Some(table) = self.dirs.table.get() {
            table
        } else if let Ok(pos) = self.dirs.probe(index, path, ignore_case, true) {
            return pos.map(|pos| &index.entries[pos]);
        } else {
            self.dirs
                .table
                .get_or_init(|| index.prepare_icase_tables::<false, true>().1)
        };
        // Unlike the pre-sized file table, directory rehashing can reorder case variants.
        table
            .iter_hash(hash(path))
            .filter(|dir| matches(dir.path(index), path, ignore_case))
            .min_by_key(|dir| dir.pos)
            .map(|dir| &index.entries[dir.pos])
    }
}

impl State {
    fn prepare_icase_tables<const FILES: bool, const DIRS: bool>(&self) -> (HashTable<usize>, HashTable<DirEntry>) {
        let _span = gix_trace::detail!(
            "prepare_icase_tables",
            entries = self.entries.len(),
            files = FILES,
            dirs = DIRS
        );
        let mut files = HashTable::with_capacity(if FILES { self.entries.len() } else { 0 });
        let mut dirs = HashTable::<DirEntry>::with_capacity(if DIRS { self.entries.len() / 20 } else { 0 });
        let dir_hash = |dir: &DirEntry| hash(dir.path(self));
        let mut previous_prefix = &[][..];
        let mut prefix_hash = fnv::FnvHasher::default().finish();
        for (pos, entry) in self.entries.iter().enumerate() {
            let path = entry.path(self);
            // Include the slash in the reusable hash state so hashing the basename gives
            // exactly the same result as hashing the complete repository-relative path.
            let (prefix, name) = path.split_at(path.rfind_byte(b'/').map_or(0, |slash| slash + 1));
            let changed = previous_prefix != prefix;
            if changed {
                previous_prefix = prefix;
                if FILES {
                    prefix_hash = hash(prefix);
                }
            }
            if FILES {
                let file_hash = hash_from(fnv::FnvHasher::with_key(prefix_hash), name);
                files.insert_unique(file_hash, pos, |&pos| hash(self.entries[pos].path(self)));
            }
            if !DIRS {
                continue;
            }
            if super::entry_is_dir(entry) {
                dirs.insert_unique(hash(path), DirEntry { pos, len: path.len() }, dir_hash);
            }
            if !changed || prefix.is_empty() {
                continue;
            }
            let mut len = prefix.len() - 1;
            loop {
                let dir = &path[..len];
                let hash = hash(dir);
                if dirs.find(hash, |d| d.path(self) == dir).is_some() {
                    break;
                }
                dirs.insert_unique(hash, DirEntry { pos, len }, dir_hash);
                let Some(end) = dir.rfind_byte(b'/') else { break };
                len = end;
            }
        }
        (files, dirs)
    }
}

#[cfg(test)]
mod tests {
    use crate::{State, entry::Mode};

    #[test]
    fn sparse_probes_and_bulk_tables_agree() {
        let hash = gix_testtools::object_hash();
        let mut index = State::new(hash);
        for (path, mode) in [
            ("A/child", Mode::FILE),
            ("A/other", Mode::FILE),
            ("B", Mode::FILE),
            ("B.ext", Mode::FILE),
            ("a/CHILD", Mode::FILE),
            ("a/sub", Mode::COMMIT),
            ("a/tree", Mode::DIR),
            ("b/leaf", Mode::FILE),
        ] {
            index.dangerously_push_entry(
                Default::default(),
                hash.null(),
                crate::entry::Flags::empty(),
                mode,
                path.into(),
            );
        }
        // A large unrelated subtree gives the sparse strategy room to run before promotion.
        for n in 0..8192 {
            index.dangerously_push_entry(
                Default::default(),
                hash.null(),
                crate::entry::Flags::empty(),
                Mode::FILE,
                format!("z/{n:04}").as_str().into(),
            );
        }
        index.sort_entries();
        let eager = index.prepare_icase_backing(crate::accelerate::Mode::Eager);
        assert!(eager.files.table.get().is_some() && eager.dirs.table.get().is_some());
        let bulk = index.prepare_icase_backing(crate::accelerate::Mode::Lazy);
        for _ in 0..64 {
            bulk.file("missing".into(), true);
        }
        assert!(bulk.files.table.get().is_some());
        assert!(
            bulk.dirs.table.get().is_none(),
            "file probes don't charge the directory budget"
        );
        bulk.prepare_all();
        assert!(
            bulk.dirs.table.get().is_some(),
            "promotion completes the directory table"
        );

        let dirs_first = index.prepare_icase_backing(crate::accelerate::Mode::Lazy);
        for _ in 0..64 {
            dirs_first.directory("missing".into(), true);
        }
        assert!(dirs_first.dirs.table.get().is_some());
        assert!(
            dirs_first.files.table.get().is_none(),
            "directory checks don't build the file table"
        );
        dirs_first.prepare_all();
        dirs_first.prepare_all();
        assert!(
            dirs_first.files.table.get().is_some(),
            "promotion completes the file table"
        );
        for path in [
            "A", "a", "a/child", "a/CHILD", "A/SUB", "a/tree", "B", "b", "B/LEAF", "B.", "missing", "Z/8191",
        ] {
            for fold in [false, true] {
                let sparse = index.prepare_icase_backing(crate::accelerate::Mode::Lazy);
                assert_eq!(
                    sparse.file(path.into(), fold),
                    bulk.file(path.into(), fold),
                    "file {path}, fold={fold}"
                );
                assert_eq!(
                    sparse.directory(path.into(), fold),
                    bulk.directory(path.into(), fold),
                    "directory {path}, fold={fold}"
                );
                for lookup in [&eager, &dirs_first] {
                    assert_eq!(lookup.file(path.into(), fold), bulk.file(path.into(), fold));
                    assert_eq!(lookup.directory(path.into(), fold), bulk.directory(path.into(), fold));
                }
                assert!(sparse.files.table.get().is_none(), "single file probe for {path}");
                assert!(sparse.dirs.table.get().is_none(), "single directory probe for {path}");
            }
        }
    }
}
