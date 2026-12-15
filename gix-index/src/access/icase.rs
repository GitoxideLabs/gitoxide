use std::{
    hash::Hasher,
    sync::{
        OnceLock,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
};

use bstr::{BStr, ByteSlice};
use hashbrown::HashTable;

use crate::{AccelerateLookup, Entry, State};

pub(crate) struct Lookup<T> {
    probes: AtomicUsize,
    table: OnceLock<HashTable<T>>,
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
    let mut hasher = fnv::FnvHasher::default();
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
            table: OnceLock::new(),
        }
    }

    // Each partition looks at logarithmically many scattered entries. Limit this work to
    // a fraction of one sequential index scan before switching to the bulk table. Small
    // indexes go directly to hashing. Racing readers can overshoot this heuristic safely:
    // only the OnceLock publishes data. Err requests the table, not a negative result.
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
    pub(super) fn file(&self, path: &BStr, ignore_case: bool) -> Option<&'a Entry> {
        let index = self.index;
        let table = if let Some(table) = self.files.table.get() {
            table
        } else if let Ok(pos) = self.files.probe(index, path, ignore_case, false) {
            return pos.map(|pos| &index.entries[pos]);
        } else {
            self.files.table.get_or_init(|| index.prepare_icase_entries())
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
            self.dirs.table.get_or_init(|| index.prepare_icase_directories())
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
    fn prepare_icase_entries(&self) -> HashTable<usize> {
        let _span = gix_trace::detail!("prepare_icase_entries", entries = self.entries.len());
        let mut table = HashTable::with_capacity(self.entries.len());
        let file_hash = |pos: &usize| hash(self.entries[*pos].path(self));
        for pos in 0..self.entries.len() {
            table.insert_unique(file_hash(&pos), pos, file_hash);
        }
        table
    }

    fn prepare_icase_directories(&self) -> HashTable<DirEntry> {
        let _span = gix_trace::detail!("prepare_icase_directories", entries = self.entries.len());
        let mut table = HashTable::<DirEntry>::with_capacity(self.entries.len() / 20);
        let dir_hash = |dir: &DirEntry| hash(dir.path(self));
        let mut previous_parent = None;
        for (pos, entry) in self.entries.iter().enumerate() {
            let path = entry.path(self);
            if super::entry_is_dir(entry) {
                table.insert_unique(hash(path), DirEntry { pos, len: path.len() }, dir_hash);
            }
            let Some(mut len) = path.rfind_byte(b'/') else { continue };
            if previous_parent == Some(&path[..len]) {
                continue;
            }
            previous_parent = Some(&path[..len]);
            loop {
                let dir = &path[..len];
                let hash = hash(dir);
                if table.find(hash, |d| d.path(self) == dir).is_some() {
                    break;
                }
                table.insert_unique(hash, DirEntry { pos, len }, dir_hash);
                let Some(end) = dir.rfind_byte(b'/') else { break };
                len = end;
            }
        }
        table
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
        let bulk = index.prepare_icase_backing();
        for _ in 0..64 {
            bulk.file("missing".into(), true);
        }
        assert!(bulk.files.table.get().is_some());
        assert!(
            bulk.dirs.table.get().is_none(),
            "file probes don't charge the directory budget"
        );
        for _ in 0..64 {
            bulk.directory("missing".into(), true);
        }
        assert!(bulk.dirs.table.get().is_some());
        for path in [
            "A", "a", "a/child", "a/CHILD", "A/SUB", "a/tree", "B", "b", "B/LEAF", "B.", "missing", "Z/8191",
        ] {
            for fold in [false, true] {
                let sparse = index.prepare_icase_backing();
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
                assert!(sparse.files.table.get().is_none(), "single file probe for {path}");
                assert!(sparse.dirs.table.get().is_none(), "single directory probe for {path}");
            }
        }
    }
}
