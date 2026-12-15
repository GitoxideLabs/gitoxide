use std::{cmp::Ordering, ops::Range};

use bstr::{BStr, ByteSlice, ByteVec};
use filetime::FileTime;
use hashbrown::HashTable;

use crate::{
    AccelerateLookup, DirectoryLookup, Entry, PathStorage, PathStorageRef, State, Version, entry,
    entry::{Stage, StageRaw},
    extension,
};

mod carry_over;

// TODO: integrate this somehow, somewhere, depending on later usage.
#[expect(dead_code, reason = "to be used for when we handle checkouts/resets better")]
mod sparse;

mod metadata;

/// General information and entries
impl State {
    /// Return the version used to store this state's information on disk.
    pub fn version(&self) -> Version {
        self.version
    }

    /// Returns time at which the state was created, indicating its freshness compared to other files on disk.
    pub fn timestamp(&self) -> FileTime {
        self.timestamp
    }

    /// Updates the timestamp of this state, indicating its freshness compared to other files on disk.
    ///
    /// Be careful about using this as setting a timestamp without correctly updating the index
    /// **will cause (file system) race conditions** see racy-git.txt in the git documentation
    /// for more details.
    pub fn set_timestamp(&mut self, timestamp: FileTime) {
        self.timestamp = timestamp;
    }

    /// Return the kind of hashes used in this instance.
    pub fn object_hash(&self) -> gix_hash::Kind {
        self.object_hash
    }

    /// Return our entries
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }
    /// Return our path backing, the place which keeps all paths one after another, with entries storing only the range to access them.
    pub fn path_backing(&self) -> &PathStorageRef {
        &self.path_backing
    }

    /// Runs `filter_map` on all entries, returning an iterator over all paths along with the result of `filter_map`.
    pub fn entries_with_paths_by_filter_map<'a, T>(
        &'a self,
        mut filter_map: impl FnMut(&'a BStr, &Entry) -> Option<T> + 'a,
    ) -> impl Iterator<Item = (&'a BStr, T)> + 'a {
        self.entries.iter().filter_map(move |e| {
            let p = e.path(self);
            filter_map(p, e).map(|t| (p, t))
        })
    }
    /// Return mutable entries along with their path, as obtained from `backing`.
    pub fn entries_mut_with_paths_in<'state, 'backing>(
        &'state mut self,
        backing: &'backing PathStorageRef,
    ) -> impl Iterator<Item = (&'state mut Entry, &'backing BStr)> {
        self.tree = None;
        self.fs_monitor = None;
        self.untracked = None;
        self.entries.iter_mut().map(move |e| {
            let path = backing[e.path.clone()].as_bstr();
            (e, path)
        })
    }

    /// Find the entry index in [`entries()`][State::entries()] matching the given `path` and `stage`, or `None`.
    ///
    /// The `path` must use the repository-relative, slash-separated [`State`] path format.
    ///
    /// Use the index for accessing multiple stages if they exists, but at least the single matching entry.
    pub fn entry_index_by_path_and_stage(&self, path: &BStr, stage: entry::Stage) -> Option<usize> {
        let mut stage_cmp = Ordering::Equal;
        let idx = self
            .entries
            .binary_search_by(|e| {
                let res = e.path(self).cmp(path);
                if res.is_eq() {
                    stage_cmp = e.stage().cmp(&stage);
                }
                res
            })
            .ok()?;
        self.entry_index_by_idx_and_stage(path, idx, stage as StageRaw, stage_cmp)
    }

    /// Walk as far in `direction` as possible, with [`Ordering::Greater`] towards higher stages, and [`Ordering::Less`]
    /// towards lower stages, and return the lowest or highest seen stage.
    /// Return `None` if there is no greater or smaller stage.
    fn walk_entry_stages(&self, path: &BStr, base: usize, direction: Ordering) -> Option<usize> {
        match direction {
            Ordering::Greater => self
                .entries
                .get(base + 1..)?
                .iter()
                .enumerate()
                .take_while(|(_, e)| e.path(self) == path)
                .last()
                .map(|(idx, _)| base + 1 + idx),
            Ordering::Equal => Some(base),
            Ordering::Less => self.entries[..base]
                .iter()
                .enumerate()
                .rev()
                .take_while(|(_, e)| e.path(self) == path)
                .last()
                .map(|(idx, _)| idx),
        }
    }

    fn entry_index_by_idx_and_stage(
        &self,
        path: &BStr,
        idx: usize,
        wanted_stage: entry::StageRaw,
        stage_cmp: Ordering,
    ) -> Option<usize> {
        match stage_cmp {
            Ordering::Greater => self.entries[..idx]
                .iter()
                .enumerate()
                .rev()
                .take_while(|(_, e)| e.path(self) == path)
                .find_map(|(idx, e)| (e.stage_raw() == wanted_stage).then_some(idx)),
            Ordering::Equal => Some(idx),
            Ordering::Less => self
                .entries
                .get(idx + 1..)?
                .iter()
                .enumerate()
                .take_while(|(_, e)| e.path(self) == path)
                .find_map(|(ofs, e)| (e.stage_raw() == wanted_stage).then_some(idx + ofs + 1)),
        }
    }

    /// Return a data structure to help with case-insensitive lookups.
    ///
    /// The directory table also indexes root entries. Lookups inside directories build the full
    /// entry table on first use.
    pub fn prepare_icase_backing(&self) -> AccelerateLookup<'_> {
        AccelerateLookup {
            index: self,
            icase_entries: Default::default(),
            icase_dirs: Default::default(),
        }
    }

    fn prepare_icase_entries(&self, positions: impl ExactSizeIterator<Item = usize>) -> HashTable<usize> {
        let hash_path = |position: usize| AccelerateLookup::icase_hash(self.entries[position].path(self));
        let mut out = HashTable::with_capacity(positions.len());
        for position in positions {
            out.insert_unique(hash_path(position), position, |&position| hash_path(position));
        }
        out
    }

    fn prepare_icase_directories(&self) -> DirectoryLookup {
        let _span = gix_trace::detail!("prepare_icase_directories", entries = self.entries.len());
        let typical_entries_per_directory = 20; // WebKit has about 400k entries and 20k directories.
        let mut dirs = HashTable::<crate::DirEntry>::with_capacity(self.entries.len() / typical_entries_per_directory);
        let mut root_entries = Vec::new();
        let mut previous_parent = None;
        for (position, entry) in self.entries.iter().enumerate() {
            let path = entry.path(self);
            if entry_is_dir(entry) {
                dirs.insert_unique(
                    AccelerateLookup::icase_hash(path),
                    crate::DirEntry {
                        entry: position,
                        dir_end: entry.path.end,
                    },
                    |dir| AccelerateLookup::icase_hash(dir.path(self)),
                );
            }

            let Some(mut end) = path.rfind_byte(b'/') else {
                root_entries.push(position);
                continue;
            };
            let parent = path[..end].as_bstr();
            if previous_parent == Some(parent) {
                continue;
            }
            previous_parent = Some(parent);

            loop {
                let dir = path[..end].as_bstr();
                let hash = AccelerateLookup::icase_hash(dir);
                if dirs.find(hash, |candidate| candidate.path(self) == dir).is_some() {
                    break;
                }
                dirs.insert_unique(
                    hash,
                    crate::DirEntry {
                        entry: position,
                        dir_end: entry.path.start + end,
                    },
                    |dir| AccelerateLookup::icase_hash(dir.path(self)),
                );
                let Some(parent_end) = dir.rfind_byte(b'/') else {
                    break;
                };
                end = parent_end;
            }
        }
        gix_trace::debug!(directories = dirs.len(), "stored directories");
        DirectoryLookup {
            root_entries: self.prepare_icase_entries(root_entries.into_iter()),
            dirs,
        }
    }

    /// Return the entry at `path` that is at the lowest available stage, using `lookup` for acceleration.
    /// It must have been created from this instance, and was ideally kept up-to-date with it.
    ///
    /// The `path` must use the repository-relative, slash-separated [`State`] path format.
    ///
    /// If `ignore_case` is `true`, a case-insensitive (ASCII-folding only) search will be performed.
    pub fn entry_by_path_icase<'a>(
        &'a self,
        path: &BStr,
        ignore_case: bool,
        lookup: &AccelerateLookup<'a>,
    ) -> Option<&'a Entry> {
        let entries = if let Some(entries) = lookup.icase_entries.get() {
            entries
        } else if path.find_byte(b'/').is_none() {
            &lookup
                .icase_dirs
                .get_or_init(|| lookup.index.prepare_icase_directories())
                .root_entries
        } else {
            lookup.icase_entries.get_or_init(|| {
                let index = lookup.index;
                let _span = gix_trace::detail!("prepare_icase_entries", entries = index.entries.len());
                index.prepare_icase_entries(0..index.entries.len())
            })
        };
        entries
            .find(AccelerateLookup::icase_hash(path), |&position| {
                let entry_path = self.entries[position].path(self);
                if entry_path == path {
                    return true;
                }
                if !ignore_case {
                    return false;
                }
                entry_path.eq_ignore_ascii_case(path)
            })
            .map(|&position| &self.entries[position])
    }

    /// Return the entry (at any stage) that is inside `directory`, or `None`,
    /// or a directory itself like a submodule or sparse directory, using `lookup` for acceleration.
    ///
    /// The `directory` must use the repository-relative, slash-separated [`State`] path format.
    ///
    /// If `ignore_case` is set, a case-insensitive (ASCII-folding only) search will be performed.
    pub fn entry_closest_to_directory_or_directory_icase<'a>(
        &'a self,
        directory: &BStr,
        ignore_case: bool,
        lookup: &AccelerateLookup<'a>,
    ) -> Option<&'a Entry> {
        lookup
            .icase_dirs
            .get_or_init(|| lookup.index.prepare_icase_directories())
            .dirs
            .find(AccelerateLookup::icase_hash(directory), |dir| {
                let dir_path = dir.path(self);
                if dir_path == directory {
                    return true;
                }
                if !ignore_case {
                    return false;
                }
                dir_path.eq_ignore_ascii_case(directory)
            })
            .map(|dir| &self.entries[dir.entry])
    }

    /// Return the entry (at any stage) that is inside `directory`, or `None`,
    /// or that is a directory itself like a submodule or sparse directory.
    ///
    /// The `directory` must use the repository-relative, slash-separated [`State`] path format.
    ///
    /// Note that this is a *case-sensitive* search.
    pub fn entry_closest_to_directory_or_directory(&self, directory: &BStr) -> Option<&Entry> {
        let idx = match self.entry_index_by_path(directory) {
            Ok(idx) => {
                let entry = &self.entries[idx];
                return entry_is_dir(entry).then_some(entry);
            }
            Err(closest_idx) => closest_idx,
        };
        for entry in &self.entries[idx..] {
            let path = entry.path(self);
            if path.get(..directory.len())? != directory {
                break;
            }
            let dir_char = path.get(directory.len())?;
            if *dir_char > b'/' {
                break;
            }
            if *dir_char < b'/' {
                continue;
            }
            return Some(entry);
        }
        None
    }

    /// Check if `path` is a directory that contains entries in the index, or is a submodule.
    ///
    /// The `path` must use the repository-relative, slash-separated [`State`] path format.
    ///
    /// Returns `true` if there is at least one entry in the index whose path starts with `path/`,
    /// indicating that `path` is a directory containing indexed files.
    ///
    /// For example, if the index contains an entry at `dirname/file`, then calling this method
    /// with `dirname` would return `true`, but calling it with `dir` would return `false`.
    ///
    /// Note that this is a case-sensitive search.
    pub fn path_is_directory(&self, path: &BStr) -> bool {
        self.entry_closest_to_directory_or_directory(path).is_some()
    }

    /// Check if `path` is a directory that contains entries in the index or is a submodule,
    /// with optional case-insensitive matching.
    ///
    /// The `path` must use the repository-relative, slash-separated [`State`] path format.
    ///
    /// Returns `true` if there is at least one entry in the index whose path starts with `path/`,
    /// indicating that `path` is a directory containing indexed files.
    ///
    /// If `ignore_case` is `true`, a case-insensitive (ASCII-folding only) search will be performed.
    ///
    /// For example, if the index contains an entry at `dirname/file`, then calling this method
    /// with `dirname` (or `DirName` with `ignore_case = true`) would return `true`, but calling it
    /// with `dir` would return `false`.
    pub fn path_is_directory_icase<'a>(
        &'a self,
        path: &BStr,
        ignore_case: bool,
        lookup: &AccelerateLookup<'a>,
    ) -> bool {
        self.entry_closest_to_directory_or_directory_icase(path, ignore_case, lookup)
            .is_some()
    }

    /// Find the entry index in [`entries()[..upper_bound]`][State::entries()] matching the given `path` and `stage`,
    /// or `None`.
    ///
    /// The `path` must use the repository-relative, slash-separated [`State`] path format.
    ///
    /// Use the index for accessing multiple stages if they exists, but at least the single matching entry.
    ///
    /// # Panics
    ///
    /// If `upper_bound` is out of bounds of our entries array.
    pub fn entry_index_by_path_and_stage_bounded(
        &self,
        path: &BStr,
        stage: entry::Stage,
        upper_bound: usize,
    ) -> Option<usize> {
        self.entries[..upper_bound]
            .binary_search_by(|e| e.path(self).cmp(path).then_with(|| e.stage().cmp(&stage)))
            .ok()
    }

    /// Like [`entry_index_by_path_and_stage()`](State::entry_index_by_path_and_stage()),
    /// but returns the entry instead of the index.
    ///
    /// The `path` must use the repository-relative, slash-separated [`State`] path format.
    pub fn entry_by_path_and_stage(&self, path: &BStr, stage: entry::Stage) -> Option<&Entry> {
        self.entry_index_by_path_and_stage(path, stage)
            .map(|idx| &self.entries[idx])
    }

    /// Return the entry at `path` that is either at stage 0, or at stage 2 (ours) in case of a merge conflict.
    ///
    /// The `path` must use the repository-relative, slash-separated [`State`] path format.
    ///
    /// Using this method is more efficient in comparison to doing two searches, one for stage 0 and one for stage 2.
    pub fn entry_by_path(&self, path: &BStr) -> Option<&Entry> {
        let mut stage_at_index = 0;
        let idx = self
            .entries
            .binary_search_by(|e| {
                let res = e.path(self).cmp(path);
                if res.is_eq() {
                    stage_at_index = e.stage_raw();
                }
                res
            })
            .ok()?;
        let idx = if stage_at_index == 0 || stage_at_index == 2 {
            idx
        } else {
            self.entry_index_by_idx_and_stage(path, idx, Stage::Ours as StageRaw, stage_at_index.cmp(&2))?
        };
        Some(&self.entries[idx])
    }

    /// Return the index at `Ok(index)` where the entry matching `path` (in any stage) can be found, or return
    /// `Err(index)` to indicate the insertion position at which an entry with `path` would fit in.
    ///
    /// The `path` must use the repository-relative, slash-separated [`State`] path format.
    pub fn entry_index_by_path(&self, path: &BStr) -> Result<usize, usize> {
        self.entries.binary_search_by(|e| e.path(self).cmp(path))
    }

    /// Return one indexed path that conflicts with treating `file_path` as a leaf.
    ///
    /// A conflict is an entry at a proper ancestor of `file_path` or one whose path starts with
    /// `file_path/`. An exact match at `file_path` is not a conflict. Paths are compared literally,
    /// case-sensitively, and across all stages, regardless of entry flags.
    ///
    /// `file_path` must use the repository-relative, slash-separated [`State`] path format without
    /// a trailing slash. A collapsed sparse directory stored as `file_path/` counts as a conflict,
    /// but sparse directories are not expanded or treated as conflicting ancestors.
    pub fn file_directory_conflict(&self, file_path: &BStr) -> Option<&BStr> {
        let mut prefix = file_path.to_owned();
        prefix.push(b'/');
        if let Some(entry) = self
            .prefixed_entries(prefix.as_ref())
            .and_then(|entries| entries.first())
        {
            return Some(entry.path(self));
        }
        file_path.find_iter(b"/").find_map(|pos| {
            self.entry_index_by_path(file_path[..pos].as_bstr())
                .ok()
                .map(|idx| self.entry(idx).path(self))
        })
    }

    /// Return the slice of entries which all share the same `prefix`, or `None` if there isn't a single such entry.
    ///
    /// The `prefix` must use the repository-relative, slash-separated [`State`] path format.
    /// See [`prefixed_entries_range()`][Self::prefixed_entries_range()] for matching rules and directory prefixes.
    ///
    /// If `prefix` is empty, all entries are returned.
    pub fn prefixed_entries(&self, prefix: &BStr) -> Option<&[Entry]> {
        self.prefixed_entries_range(prefix).map(|range| &self.entries[range])
    }

    /// Return the range of entries which all share the same `prefix`, or `None` if there isn't a single such entry.
    ///
    /// The `prefix` must use the repository-relative, slash-separated [`State`] path format, without a leading `/` or `./`.
    /// Matching is case-sensitive and compares literal bytes without path normalization or glob interpretation.
    /// The prefix may end within a path component: `dir` also matches `dirname/file` and `dir.txt`.
    /// To match only entries inside a directory, include the trailing slash, for example `dir/`.
    ///
    /// If `prefix` is empty, the range will include all entries.
    pub fn prefixed_entries_range(&self, prefix: &BStr) -> Option<Range<usize>> {
        if prefix.is_empty() {
            return Some(0..self.entries.len());
        }
        let prefix_len = prefix.len();
        let mut low = self.entries.partition_point(|e| {
            e.path(self)
                .get(..prefix_len)
                .map_or_else(|| e.path(self) <= &prefix[..e.path.len()], |p| p < prefix)
        });
        let mut high =
            low + self.entries[low..].partition_point(|e| e.path(self).get(..prefix_len).is_some_and(|p| p <= prefix));

        let low_entry = &self.entries.get(low)?;
        if low_entry.stage_raw() != 0 {
            low = self
                .walk_entry_stages(low_entry.path(self), low, Ordering::Less)
                .unwrap_or(low);
        }
        if let Some(high_entry) = self.entries.get(high)
            && high_entry.stage_raw() != 0
        {
            high = self
                .walk_entry_stages(high_entry.path(self), high, Ordering::Less)
                .unwrap_or(high);
        }
        (low != high).then_some(low..high)
    }

    /// Return the entry at `idx` or _panic_ if the index is out of bounds.
    ///
    /// The `idx` is typically returned by [`entry_by_path_and_stage()`][State::entry_by_path_and_stage()].
    pub fn entry(&self, idx: usize) -> &Entry {
        &self.entries[idx]
    }

    /// Returns a boolean value indicating whether the index is sparse or not.
    ///
    /// An index is sparse if it contains at least one [`Mode::DIR`][entry::Mode::DIR] entry.
    pub fn is_sparse(&self) -> bool {
        self.is_sparse
    }

    /// Return the range of entries that exactly match the given `path`, in all available stages, or `None` if no entry with such
    /// path exists.
    ///
    /// The `path` must use the repository-relative, slash-separated [`State`] path format.
    ///
    /// The range can be used to access the respective entries via [`entries()`](Self::entries()) or [`entries_mut()](Self::entries_mut()).
    pub fn entry_range(&self, path: &BStr) -> Option<Range<usize>> {
        let mut stage_at_index = 0;
        let idx = self
            .entries
            .binary_search_by(|e| {
                let res = e.path(self).cmp(path);
                if res.is_eq() {
                    stage_at_index = e.stage_raw();
                }
                res
            })
            .ok()?;

        let (start, end) = (
            self.walk_entry_stages(path, idx, Ordering::Less).unwrap_or(idx),
            self.walk_entry_stages(path, idx, Ordering::Greater).unwrap_or(idx) + 1,
        );
        Some(start..end)
    }
}

impl AccelerateLookup<'_> {
    fn icase_hash(data: &BStr) -> u64 {
        use std::hash::Hasher;
        let mut hasher = fnv::FnvHasher::default();
        for b in data.as_bytes() {
            hasher.write_u8(b.to_ascii_lowercase());
        }
        hasher.finish()
    }
}

/// Mutation
impl State {
    /// After usage of the storage obtained by [`take_path_backing()`][Self::take_path_backing()], return it here.
    /// Note that it must not be empty.
    pub fn return_path_backing(&mut self, backing: PathStorage) {
        debug_assert!(
            self.path_backing.is_empty(),
            "BUG: return path backing only after taking it, once"
        );
        self.tree = None;
        self.fs_monitor = None;
        self.untracked = None;
        self.path_backing = backing;
    }

    /// Return mutable entries in a slice.
    pub fn entries_mut(&mut self) -> &mut [Entry] {
        self.tree = None;
        self.fs_monitor = None;
        self.untracked = None;
        &mut self.entries
    }

    /// Return a writable slice to entries and read-access to their path storage at the same time.
    pub fn entries_mut_and_pathbacking(&mut self) -> (&mut [Entry], &PathStorageRef) {
        self.tree = None;
        self.fs_monitor = None;
        self.untracked = None;
        (&mut self.entries, &self.path_backing)
    }

    /// Return mutable entries along with their paths in an iterator.
    pub fn entries_mut_with_paths(&mut self) -> impl Iterator<Item = (&mut Entry, &BStr)> {
        self.tree = None;
        self.fs_monitor = None;
        self.untracked = None;
        let paths = &self.path_backing;
        self.entries.iter_mut().map(move |e| {
            let path = paths[e.path.clone()].as_bstr();
            (e, path)
        })
    }

    /// Return all parts that relate to entries, which includes path storage.
    ///
    /// This can be useful for obtaining a standalone, boxable iterator
    pub fn into_entries(self) -> (Vec<Entry>, PathStorage) {
        (self.entries, self.path_backing)
    }

    /// Sometimes it's needed to remove the path backing to allow certain mutation to happen in the state while supporting reading the entry's
    /// path.
    pub fn take_path_backing(&mut self) -> PathStorage {
        assert_eq!(
            self.entries.is_empty(),
            self.path_backing.is_empty(),
            "BUG: cannot take out backing multiple times"
        );
        self.tree = None;
        self.fs_monitor = None;
        self.untracked = None;
        std::mem::take(&mut self.path_backing)
    }

    /// Like [`entry_index_by_path_and_stage()`][State::entry_index_by_path_and_stage()],
    /// but returns the mutable entry instead of the index.
    ///
    /// The `path` must use the repository-relative, slash-separated [`State`] path format.
    pub fn entry_mut_by_path_and_stage(&mut self, path: &BStr, stage: entry::Stage) -> Option<&mut Entry> {
        self.tree = None;
        self.fs_monitor = None;
        self.untracked = None;
        self.entry_index_by_path_and_stage(path, stage)
            .map(|idx| &mut self.entries[idx])
    }

    /// Push a new entry containing `stat`, `id`, `flags` and `mode` and `path` to the end of our storage, without performing
    /// any sanity checks. This means it's possible to push a new entry to the same path on the same stage and even after sorting
    /// the entries lookups may still return the wrong one of them unless the correct binary search criteria is chosen.
    ///
    /// The `path` must use the repository-relative, slash-separated [`State`] path format.
    ///
    /// Note that this *is likely* to break invariants that will prevent further lookups by path unless
    /// [`entry_index_by_path_and_stage_bounded()`][State::entry_index_by_path_and_stage_bounded()] is used with
    /// the `upper_bound` being the amount of entries before the first call to this method.
    ///
    /// Alternatively, make sure to call [`sort_entries()`][State::sort_entries()] before entry lookup by path to restore
    /// the invariant.
    pub fn dangerously_push_entry(
        &mut self,
        stat: entry::Stat,
        id: gix_hash::ObjectId,
        flags: entry::Flags,
        mode: entry::Mode,
        path: &BStr,
    ) {
        self.tree = None;
        self.fs_monitor = None;
        self.untracked = None;
        let path = {
            let path_start = self.path_backing.len();
            self.path_backing.push_str(path);
            path_start..self.path_backing.len()
        };

        self.entries.push(Entry {
            stat,
            id,
            flags,
            mode,
            path,
        });
    }

    /// Unconditionally sort entries as needed to perform lookups quickly.
    pub fn sort_entries(&mut self) {
        self.tree = None;
        self.fs_monitor = None;
        self.untracked = None;
        let path_backing = &self.path_backing;
        self.entries.sort_by(|a, b| {
            Entry::cmp_filepaths(a.path_in(path_backing), b.path_in(path_backing))
                .then_with(|| a.stage().cmp(&b.stage()))
        });
    }

    /// Similar to [`sort_entries()`][State::sort_entries()], but applies `compare` after comparing
    /// by path and stage as a third criteria.
    pub fn sort_entries_by(&mut self, mut compare: impl FnMut(&Entry, &Entry) -> Ordering) {
        self.tree = None;
        self.fs_monitor = None;
        self.untracked = None;
        let path_backing = &self.path_backing;
        self.entries.sort_by(|a, b| {
            Entry::cmp_filepaths(a.path_in(path_backing), b.path_in(path_backing))
                .then_with(|| a.stage().cmp(&b.stage()))
                .then_with(|| compare(a, b))
        });
    }

    /// Physically remove all entries for which `should_remove(idx, path, entry)` returns `true`, traversing them from first to last.
    ///
    /// Note that the memory used for the removed entries paths is not freed, as it's append-only, and
    /// that some extensions might refer to paths which are now deleted.
    ///
    /// ### Performance
    ///
    /// To implement this operation typically, one would rather add [entry::Flags::REMOVE] to each entry to remove
    /// them when [writing the index](Self::write_to()).
    pub fn remove_entries(&mut self, mut should_remove: impl FnMut(usize, &BStr, &mut Entry) -> bool) {
        self.tree = None;
        self.fs_monitor = None;
        self.untracked = None;
        let mut index = 0;
        let paths = &self.path_backing;
        self.entries.retain_mut(|e| {
            let path = e.path_in(paths);
            let res = !should_remove(index, path, e);
            index += 1;
            res
        });
    }

    /// Physically remove the entry at `index`, or panic if the entry didn't exist.
    ///
    /// This call is typically made after looking up `index`, so it's clear that it will not panic.
    ///
    /// Note that the memory used for the removed entries paths is not freed, as it's append-only, and
    /// that some extensions might refer to paths which are now deleted.
    pub fn remove_entry_at_index(&mut self, index: usize) -> Entry {
        self.tree = None;
        self.fs_monitor = None;
        self.untracked = None;
        self.entries.remove(index)
    }
}

/// Extensions
impl State {
    /// Access the `tree` extension, which is removed by mutable entry or path access.
    pub fn tree(&self) -> Option<&extension::Tree> {
        self.tree.as_ref()
    }
    /// Mutably access the `tree` extension. Cached tree IDs and counts must continue to describe the entries.
    pub fn tree_mut(&mut self) -> Option<&mut extension::Tree> {
        self.tree.as_mut()
    }
    /// Remove the `tree` extension.
    pub fn remove_tree(&mut self) -> Option<extension::Tree> {
        self.tree.take()
    }
    /// Replace the tree cache and return the previous one.
    ///
    /// Callers must ensure cached tree IDs and entry counts describe the current entries.
    /// Mutable entry or path access discards this cache; restoring it is safe after changes
    /// limited to stat information or flags that do not affect staged content.
    pub fn set_tree(&mut self, tree: Option<extension::Tree>) -> Option<extension::Tree> {
        std::mem::replace(&mut self.tree, tree)
    }
    /// Access the `link` extension.
    pub fn link(&self) -> Option<&extension::Link> {
        self.link.as_ref()
    }
    /// Obtain the resolve-undo extension.
    pub fn resolve_undo(&self) -> Option<&extension::resolve_undo::Paths> {
        self.resolve_undo.as_ref()
    }
    /// Remove the resolve-undo extension.
    pub fn remove_resolve_undo(&mut self) -> Option<extension::resolve_undo::Paths> {
        self.resolve_undo.take()
    }
    /// Obtain the untracked extension, which is removed by mutable entry or path access and monitor checkpoint changes.
    pub fn untracked(&self) -> Option<&extension::UntrackedCache> {
        self.untracked.as_ref()
    }
    /// Replace the untracked cache and return the previous one.
    ///
    /// Entry and path mutations, and changes to the filesystem monitor checkpoint, discard this cache.
    /// Callers restoring it afterwards must invalidate listings affected by those changes first.
    pub fn set_untracked(&mut self, cache: Option<extension::UntrackedCache>) -> Option<extension::UntrackedCache> {
        std::mem::replace(&mut self.untracked, cache)
    }
    /// Obtain the fsmonitor extension, which is removed by mutable entry or path access.
    pub fn fs_monitor(&self) -> Option<&extension::FsMonitor> {
        self.fs_monitor.as_ref()
    }
    /// Set the filesystem monitor checkpoint, recording validity from current entry flags.
    ///
    /// Set [`entry::Flags::FSMONITOR_VALID`] only for files confirmed unchanged after querying
    /// the monitor. The bitmap is rebuilt from these flags when writing, so removed or reordered
    /// entries cannot leave stale bitmap positions behind. Passing `None` removes the extension.
    pub fn set_fs_monitor_token(&mut self, token: Option<extension::fs_monitor::Token>) {
        if token.as_ref() != self.fs_monitor.as_ref().map(extension::FsMonitor::token) {
            self.untracked = None;
        }
        self.fs_monitor = token.map(|token| extension::FsMonitor::from_entries(token, &self.entries));
    }
    /// Return `true` if the end-of-index extension was present when decoding this index.
    pub fn had_end_of_index_marker(&self) -> bool {
        self.end_of_index_at_decode_time
    }
    /// Return `true` if the offset-table extension was present when decoding this index.
    pub fn had_offset_table(&self) -> bool {
        self.offset_table_at_decode_time
    }
}

fn entry_is_dir(entry: &Entry) -> bool {
    entry.mode.is_sparse() || entry.mode.is_submodule()
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use bstr::ByteSlice;

    use super::{State, entry};

    #[test]
    fn case_insensitive_tables_are_built_on_demand() {
        let hash = gix_testtools::object_hash();
        let mut index = State::new(hash);
        for (path, mode) in [
            ("Root", entry::Mode::FILE),
            ("dir/Sub/entry", entry::Mode::FILE),
            ("dir/item", entry::Mode::FILE),
        ] {
            index.dangerously_push_entry(
                Default::default(),
                hash.null(),
                entry::Flags::empty(),
                mode,
                path.into(),
            );
        }
        index.sort_entries();

        let lookup = index.prepare_icase_backing();
        assert!(lookup.icase_dirs.get().is_none());
        assert!(lookup.icase_entries.get().is_none());

        let dir = index
            .entry_closest_to_directory_or_directory_icase("DIR".into(), true, &lookup)
            .expect("the directory has indexed entries");
        assert!(dir.path(&index).starts_with(b"dir/"));
        let root = index
            .entry_by_path_icase("root".into(), true, &lookup)
            .expect("root entries are available with the directory table");
        assert_eq!(root.path(&index), b"Root".as_bstr());
        assert!(lookup.icase_entries.get().is_none());

        let nested = index
            .entry_by_path_icase("DIR/ITEM".into(), true, &lookup)
            .expect("a nested lookup builds the full table");
        assert_eq!(nested.path(&index), b"dir/item".as_bstr());
        assert!(lookup.icase_entries.get().is_some());
    }

    #[test]
    fn entry_by_path_with_conflicting_file() {
        let file = PathBuf::from("tests")
            .join("fixtures")
            .join(Path::new("loose_index").join("conflicting-file.git-index"));
        let file = crate::File::at(file, gix_hash::Kind::Sha1, false, Default::default()).expect("valid file");
        assert_eq!(
            file.entries().len(),
            3,
            "we have a set of conflict entries for a single file"
        );
        for idx in 0..3 {
            for wanted_stage in 1..=3 {
                let actual_idx = file
                    .entry_index_by_idx_and_stage(
                        "file".into(),
                        idx,
                        wanted_stage,
                        (idx + 1).cmp(&(wanted_stage as usize)),
                    )
                    .expect("found");
                assert_eq!(
                    actual_idx + 1,
                    wanted_stage as usize,
                    "the index and stage have a relation, and that is upheld if we search correctly"
                );
            }
        }
    }
}
