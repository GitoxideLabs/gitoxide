use std::cmp::Ordering;

use gix_diff::index::source;
use gix_error::{Result, bail, message};
use gix_index::entry::{Flags, Mode, Stat, stat};
use gix_parallel::OwnShared;

use crate::bstr::BStr;

/// An exact index baseline in path and stage order, independent of an open repository.
pub(super) struct Snapshot {
    pub(super) tree: Tree,
    /// One fixed-size record per `tree.entries` record, in the same path and stage order.
    /// Keeping this index-only metadata separate lets the index and HEAD share identical
    /// object IDs and modes even when the index's stat cache is refreshed.
    ///
    /// [`Snapshot::changes()`] uses the flags to distinguish conflict stages and detect changes
    /// in how status treats an entry. Changes to stat data or its racy classification alone
    /// require rechecking the worktree without invalidating staged status.
    ///
    /// Each record stores the status flags and nine stat fields as little-endian `u32`s,
    /// followed by one byte indicating whether the entry was racy at the index timestamp.
    data: Vec<u8>,
}

/// The part common to a validated HEAD tree and the worktree index, in index order.
pub(super) struct Tree {
    /// One path per entry, repeated for each conflict stage and shared independently of `entries`.
    pub(super) paths: OwnShared<gix_index::PathList>,
    /// In `paths` order, each raw object ID is followed by a one-byte index into `MODES`
    /// or by `u8::MAX` and the noncanonical mode bits as a little-endian `u32`.
    pub(super) entries: OwnShared<Vec<u8>>,
    /// The hash algorithm determines how many bytes to read for each object ID in `entries`.
    object_hash: gix_hash::Kind,
}

const MODES: [Mode; 5] = [
    Mode::FILE,
    Mode::FILE_EXECUTABLE,
    Mode::SYMLINK,
    Mode::COMMIT,
    Mode::DIR,
];

impl Tree {
    pub(super) fn new(
        index: &gix_index::State,
        should_interrupt: &dyn Fn() -> bool,
        cache: Option<&crate::notify::PathCache>,
    ) -> Result<Self> {
        let object_hash = index.object_hash();
        let mut entries = Vec::with_capacity(index.entries().len() * (object_hash.len_in_bytes() + 1));
        for entry in index.entries() {
            entries.extend_from_slice(entry.id.as_slice());
            if let Some(code) = MODES.iter().position(|mode| *mode == entry.mode) {
                entries.push(code as u8);
            } else {
                // A worktree index can contain noncanonical modes. Preserve every bit.
                entries.push(u8::MAX);
                entries.extend_from_slice(&entry.mode.bits().to_le_bytes());
            }
        }
        entries.shrink_to_fit();
        let paths = gix_index::PathList::from_sorted(index.entries().iter().map(|entry| entry.path(index)))?;
        super::check_interrupted(should_interrupt)?;
        let paths = match cache {
            Some(cache) => cache.share(paths),
            None => OwnShared::new(paths),
        };
        Ok(Self {
            paths,
            entries: OwnShared::new(entries),
            object_hash,
        })
    }

    pub(super) fn share_entries_with(&mut self, other: &Self) {
        if self.object_hash == other.object_hash && self.entries == other.entries {
            self.entries = OwnShared::clone(&other.entries);
        }
    }

    fn records(&self) -> impl Iterator<Item = (&[u8], Mode)> {
        let mut cursor = Cursor { data: &self.entries };
        std::iter::from_fn(move || {
            if cursor.data.is_empty() {
                return None;
            }
            let id = cursor.take(self.object_hash.len_in_bytes());
            let code = cursor.take(1)[0];
            let mode = MODES
                .get(code as usize)
                .copied()
                .unwrap_or_else(|| Mode::from_bits_retain(cursor.u32()));
            Some((id, mode))
        })
    }

    /// Only validated HEAD trees can serve as unconflicted diff sources.
    pub(super) fn source<'a>(&'a self, should_interrupt: &'a dyn Fn() -> bool) -> HeadSource<'a> {
        HeadSource {
            tree: self,
            should_interrupt,
        }
    }
}

pub(super) struct HeadSource<'a> {
    tree: &'a Tree,
    should_interrupt: &'a dyn Fn() -> bool,
}

impl gix_diff::index::Source for HeadSource<'_> {
    fn visit<'a>(
        &'a self,
        prefix: &BStr,
        cb: &mut dyn FnMut(source::Entry<'a, '_>) -> Result<gix_diff::index::Action>,
    ) -> Result<gix_diff::index::Action> {
        super::check_interrupted(self.should_interrupt)?;
        let mut paths = self.tree.paths.cursor();
        for (index, (id, mode)) in self.tree.records().enumerate() {
            let path = paths.next_path().expect("each compact tree entry has one path");
            if !path.starts_with(prefix) {
                if path > prefix {
                    break;
                }
                continue;
            }
            let action = cb(source::Entry {
                index,
                path: source::Path::Temporary(path),
                mode,
                id: gix_hash::oid::try_from_bytes(id)?,
            })?;
            if action.is_break() {
                return Ok(action);
            }
        }
        Ok(std::ops::ControlFlow::Continue(()))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Change {
    Addition(Mode),
    Deletion(Mode),
    Modification { previous: Mode, current: Mode },
    Stat,
}

impl Snapshot {
    pub fn new(
        index: &gix_index::State,
        stat_options: stat::Options,
        should_interrupt: &dyn Fn() -> bool,
        cache: &crate::notify::PathCache,
    ) -> Result<Self> {
        super::check_interrupted(should_interrupt)?;
        let record_size = 10 * size_of::<u32>() + 1;
        let mut data = Vec::with_capacity(index.entries().len() * record_size);
        for (position, entry) in index.entries().iter().enumerate() {
            validate_entry(index, position)?;
            for value in [
                status_flags(entry.flags).bits(),
                entry.stat.mtime.secs,
                entry.stat.mtime.nsecs,
                entry.stat.ctime.secs,
                entry.stat.ctime.nsecs,
                entry.stat.dev,
                entry.stat.ino,
                entry.stat.uid,
                entry.stat.gid,
                entry.stat.size,
            ] {
                data.extend_from_slice(&value.to_le_bytes());
            }
            // Configuration changes replace the baseline, so retain the racy result instead of the timestamp.
            data.push(u8::from(entry.stat.is_racy(index.timestamp(), stat_options)));
        }
        super::check_interrupted(should_interrupt)?;
        Ok(Self {
            tree: Tree::new(index, should_interrupt, Some(cache))?,
            data,
        })
    }

    pub fn changes(
        &self,
        index: &gix_index::State,
        stat_options: stat::Options,
        should_interrupt: &dyn Fn() -> bool,
        mut callback: impl FnMut(&BStr, Change),
    ) -> Result {
        super::check_interrupted(should_interrupt)?;
        let mut metadata = Cursor { data: &self.data };
        let mut cursor = self.tree.records().map(|(id, mode)| metadata.record(id, mode));
        let mut paths = self.tree.paths.cursor();
        let mut previous = paths.next_path().zip(cursor.next());
        let mut position = 0;
        loop {
            let current = index.entries().get(position);
            if current.is_some() {
                validate_entry(index, position)?;
            }
            match (&previous, current) {
                (None, None) => break,
                (Some((path, old)), Some(entry)) => {
                    let ordering = (*path)
                        .cmp(entry.path(index))
                        .then_with(|| old.flags.stage().cmp(&entry.stage()));
                    match ordering {
                        Ordering::Less => callback(path, Change::Deletion(old.mode)),
                        Ordering::Greater => callback(entry.path(index), Change::Addition(entry.mode)),
                        Ordering::Equal => {
                            if old.id != entry.id.as_slice()
                                || old.mode != entry.mode
                                || old.flags != status_flags(entry.flags)
                            {
                                callback(
                                    entry.path(index),
                                    Change::Modification {
                                        previous: old.mode,
                                        current: entry.mode,
                                    },
                                );
                            } else if old.stat != entry.stat
                                || old.racy != entry.stat.is_racy(index.timestamp(), stat_options)
                            {
                                callback(entry.path(index), Change::Stat);
                            }
                        }
                    }
                    if ordering != Ordering::Greater {
                        previous = paths.next_path().zip(cursor.next());
                    }
                    if ordering != Ordering::Less {
                        position += 1;
                    }
                }
                (Some((path, old)), None) => {
                    callback(path, Change::Deletion(old.mode));
                    previous = paths.next_path().zip(cursor.next());
                }
                (None, Some(entry)) => {
                    callback(entry.path(index), Change::Addition(entry.mode));
                    position += 1;
                }
            }
        }
        super::check_interrupted(should_interrupt)
    }
}

fn validate_entry(index: &gix_index::State, position: usize) -> Result {
    let entry = &index.entries()[position];
    let path = entry.path(index);
    if path.contains(&0) {
        bail!(message(
            "index paths must not contain NUL bytes for a compact status snapshot"
        ));
    }
    if entry.id.kind() != index.object_hash() {
        bail!(message(
            "index entry hash kind differs from its status snapshot's hash kind"
        ));
    }
    if let Some(previous) = position.checked_sub(1).map(|position| &index.entries()[position])
        && !previous.cmp(entry, index).is_lt()
    {
        bail!(message(
            "index entries must be strictly sorted by path and stage for a compact status snapshot"
        ));
    }
    Ok(())
}

fn status_flags(flags: Flags) -> Flags {
    flags
        & (Flags::STAGE_MASK
            | Flags::ASSUME_VALID
            | Flags::SKIP_WORKTREE
            | Flags::UPTODATE
            | Flags::FSMONITOR_VALID
            | Flags::INTENT_TO_ADD)
}

struct Record<'a> {
    id: &'a [u8],
    mode: Mode,
    flags: Flags,
    stat: Stat,
    racy: bool,
}

struct Cursor<'a> {
    data: &'a [u8],
}

impl<'a> Cursor<'a> {
    fn record(&mut self, id: &'a [u8], mode: Mode) -> Record<'a> {
        let flags = Flags::from_bits_retain(self.u32());
        let stat = Stat {
            mtime: stat::Time {
                secs: self.u32(),
                nsecs: self.u32(),
            },
            ctime: stat::Time {
                secs: self.u32(),
                nsecs: self.u32(),
            },
            dev: self.u32(),
            ino: self.u32(),
            uid: self.u32(),
            gid: self.u32(),
            size: self.u32(),
        };
        let racy = self.take(1)[0] != 0;
        Record {
            id,
            mode,
            flags,
            stat,
            racy,
        }
    }

    fn take(&mut self, length: usize) -> &'a [u8] {
        let (data, rest) = self
            .data
            .split_at_checked(length)
            .expect("snapshot records were serialized with their complete fixed-width fields");
        self.data = rest;
        data
    }

    fn u32(&mut self) -> u32 {
        u32::from_le_bytes(self.take(4).try_into().expect("four bytes encode one u32"))
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, UNIX_EPOCH};

    use gix_error::TestResult;

    use super::*;
    use crate::bstr::{BString, ByteSlice};

    fn state(paths: &[&[u8]]) -> gix_index::State {
        let mut index = gix_index::State::new(gix_hash::Kind::Sha1);
        index.set_timestamp((UNIX_EPOCH + Duration::from_secs(10)).into());
        for path in paths {
            index.dangerously_push_entry(
                Stat::default(),
                gix_hash::ObjectId::null(gix_hash::Kind::Sha1),
                Flags::empty(),
                Mode::FILE,
                path.as_bstr(),
            );
        }
        index.sort_entries();
        index
    }

    fn changes(previous: &gix_index::State, current: &gix_index::State) -> TestResult<Vec<(BString, Change)>> {
        let mut out = Vec::new();
        Snapshot::new(previous, stat::Options::default(), &|| false, &Default::default())?.changes(
            current,
            stat::Options::default(),
            &|| false,
            |path, change| out.push((path.to_owned(), change)),
        )?;
        Ok(out)
    }

    #[test]
    fn compact_tree_streams_all_leaf_modes_and_raw_paths() -> TestResult {
        let mut tree = state(&[b"file", b"run", b"sub", b"\xfflink"]);
        for (i, mode) in [Mode::FILE, Mode::FILE_EXECUTABLE, Mode::COMMIT, Mode::SYMLINK]
            .into_iter()
            .enumerate()
        {
            tree.entries_mut()[i].mode = mode;
            tree.entries_mut()[i].id = gix_hash::ObjectId::try_from(&[i as u8; 20][..])?;
        }
        let compact = Tree::new(&tree, &|| false, None)?;
        assert_eq!(
            compact.entries.len(),
            4 * 21,
            "each tree leaf needs only a SHA-1 digest and a mode byte"
        );
        use gix_diff::index::Source;
        assert!(
            compact
                .source(&|| true)
                .visit("".into(), &mut |_| unreachable!())
                .is_err(),
            "cancellation stops traversal"
        );
        assert_source_matches(&compact, &tree)?;
        let mut positions = Vec::new();
        let action = compact.source(&|| false).visit("su".into(), &mut |entry| {
            positions.push(entry.index);
            Ok(std::ops::ControlFlow::Continue(()))
        })?;
        assert!(action.is_continue());
        assert_eq!(positions, [2], "prefix filtering preserves absolute positions");
        Ok(())
    }

    fn assert_source_matches(compact: &Tree, tree: &gix_index::State) -> TestResult {
        use gix_diff::index::Source;
        let mut count = 0;
        let action = compact.source(&|| false).visit("".into(), &mut |entry| {
            let expected = &tree.entries()[count];
            assert_eq!(entry.index, count);
            assert_eq!(entry.path.as_ref(), expected.path(tree));
            assert_eq!(entry.mode, expected.mode);
            assert_eq!(entry.id, expected.id.as_ref());
            count += 1;
            Ok(std::ops::ControlFlow::Continue(()))
        })?;
        assert!(action.is_continue());
        assert_eq!(count, tree.entries().len());
        Ok(())
    }

    #[test]
    fn only_identical_paths_share_storage_across_index_versions() -> TestResult {
        let cache = Default::default();
        let capture = |index: &gix_index::State| Snapshot::new(index, stat::Options::default(), &|| false, &cache);
        let mut index = state(&[b"file"]);
        let before = capture(&index)?;
        index.entries_mut()[0].stat.size += 1;
        let after = capture(&index)?;
        assert!(
            OwnShared::ptr_eq(&before.tree.paths, &after.tree.paths),
            "stat updates reuse the paths"
        );
        assert_ne!(before.data, after.data, "the baseline metadata remains independent");
        let renamed = capture(&state(&[b"File"]))?;
        assert!(
            !OwnShared::ptr_eq(&before.tree.paths, &renamed.tree.paths),
            "case-only changes retain both spellings"
        );
        assert_eq!(
            before.tree.paths.cursor().next_path(),
            Some(BStr::new("file")),
            "the old snapshot is immutable"
        );
        let weak = OwnShared::downgrade(&renamed.tree.paths);
        drop(renamed);
        assert!(weak.upgrade().is_none(), "the checkout does not retain unused paths");
        Ok(())
    }

    #[test]
    fn additions_deletions_and_content_changes_are_exact() -> TestResult {
        let previous = state(&[b"a", b"c", b"d"]);
        let mut current = state(&[b"b", b"c", b"d"]);
        current.entries_mut()[1].id = gix_hash::ObjectId::try_from(&[1; 20][..])?;
        assert_eq!(
            changes(&previous, &current)?,
            [
                ("a".into(), Change::Deletion(Mode::FILE)),
                ("b".into(), Change::Addition(Mode::FILE)),
                (
                    "c".into(),
                    Change::Modification {
                        previous: Mode::FILE,
                        current: Mode::FILE
                    }
                ),
            ],
            "unchanged entries are omitted while both sides of a replacement are retained"
        );
        Ok(())
    }

    #[test]
    fn conflict_stages_are_not_discarded() -> TestResult {
        let mut previous = state(&[b"conflict", b"conflict", b"conflict"]);
        for (entry, stage) in previous.entries_mut().iter_mut().zip([
            gix_index::entry::Stage::Base,
            gix_index::entry::Stage::Ours,
            gix_index::entry::Stage::Theirs,
        ]) {
            entry.flags = Flags::from_stage(stage);
        }
        let current = state(&[b"conflict"]);
        let actual = changes(&previous, &current)?;
        assert_eq!(
            actual.len(),
            4,
            "all three conflict removals and the resolved entry are reported"
        );
        assert!(
            actual
                .iter()
                .all(|(path, change)| path == "conflict" && *change != Change::Stat),
            "every conflict-stage transition invalidates the same staged path"
        );
        Ok(())
    }

    #[test]
    fn modes_and_flags_invalidate_status() -> TestResult {
        let previous = state(&[b"tracked"]);
        for flag in [
            Flags::ASSUME_VALID,
            Flags::SKIP_WORKTREE,
            Flags::INTENT_TO_ADD,
            Flags::FSMONITOR_VALID,
            Flags::UPTODATE,
        ] {
            let mut current = previous.clone();
            current.entries_mut()[0].flags = flag;
            assert_eq!(
                changes(&previous, &current)?,
                [(
                    "tracked".into(),
                    Change::Modification {
                        previous: Mode::FILE,
                        current: Mode::FILE
                    }
                )],
                "{flag:?} changes status eligibility even when object IDs match"
            );
        }
        let mut unusual = previous.clone();
        unusual.entries_mut()[0].mode = Mode::from_bits_retain(0o100664);
        assert!(
            changes(&unusual, &unusual)?.is_empty(),
            "noncanonical index modes round-trip exactly"
        );
        let mut current = previous.clone();
        current.entries_mut()[0].mode = Mode::COMMIT;
        assert_eq!(
            changes(&previous, &current)?,
            [(
                "tracked".into(),
                Change::Modification {
                    previous: Mode::FILE,
                    current: Mode::COMMIT
                }
            )],
            "the caller can recognize transitions into submodule topology"
        );
        Ok(())
    }

    #[test]
    fn storage_flags_do_not_invalidate_status_or_change_the_baseline() -> TestResult {
        let previous = state(&[b"tracked"]);
        let mut current = previous.clone();
        current.entries_mut()[0].flags = Flags::from_bits_retain(7) | Flags::EXTENDED;
        assert!(
            changes(&previous, &current)?.is_empty(),
            "path-length and extended-storage markers do not affect status"
        );
        assert_eq!(
            Snapshot::new(&previous, stat::Options::default(), &|| false, &Default::default())?.data,
            Snapshot::new(&current, stat::Options::default(), &|| false, &Default::default())?.data,
            "representation bookkeeping is excluded from the retained semantic baseline"
        );
        Ok(())
    }

    #[test]
    fn every_stat_field_is_preserved_without_staged_invalidation() -> TestResult {
        let previous = state(&[b"tracked"]);
        for field in 0..9 {
            let mut current = previous.clone();
            let stat = &mut current.entries_mut()[0].stat;
            match field {
                0 => stat.mtime.secs = 1,
                1 => stat.mtime.nsecs = 1,
                2 => stat.ctime.secs = 1,
                3 => stat.ctime.nsecs = 1,
                4 => stat.dev = 1,
                5 => stat.ino = 1,
                6 => stat.uid = 1,
                7 => stat.gid = 1,
                8 => stat.size = 1,
                _ => unreachable!("the loop covers the nine stat fields"),
            }
            assert_eq!(
                changes(&previous, &current)?,
                [("tracked".into(), Change::Stat)],
                "stat field {field} refreshes worktree metadata without changing staged content"
            );
        }
        Ok(())
    }

    #[test]
    fn timestamp_changes_refresh_only_changed_racy_classifications() -> TestResult {
        let mut previous = state(&[b"stable", b"racy"]);
        previous.entries_mut()[0].stat.mtime.secs = 5;
        let mut current = previous.clone();
        current.set_timestamp((UNIX_EPOCH + Duration::from_secs(5)).into());
        assert_eq!(
            changes(&previous, &current)?,
            [("racy".into(), Change::Stat)],
            "an unchanged entry still needs checking when the index timestamp makes it racy"
        );
        assert_eq!(
            changes(&current, &previous)?,
            [("racy".into(), Change::Stat)],
            "leaving the racy window also refreshes the path"
        );
        Ok(())
    }

    #[test]
    fn paths_preserve_bytes_and_share_long_prefixes() -> TestResult {
        let mut first = vec![0xff; 65_536];
        first.extend_from_slice(b"/first");
        let mut second = vec![0xff; 65_536];
        second.extend_from_slice(b"/second");
        let previous = state(&[&first, &second]);
        let snapshot = Snapshot::new(&previous, stat::Options::default(), &|| false, &Default::default())?;
        assert!(
            snapshot.data.len() + snapshot.tree.entries.len() + snapshot.tree.paths.storage_size() < 65_536 + 180,
            "shared byte prefixes are stored once, with 62 metadata bytes per SHA-1 entry"
        );
        assert!(
            changes(&previous, &previous)?.is_empty(),
            "byte paths survive exact roundtrips"
        );
        let mut current = previous.clone();
        current.entries_mut()[1].stat.size = 1;
        assert_eq!(
            changes(&previous, &current)?,
            [(second.into(), Change::Stat)],
            "paths beyond u16-length prefixes are reconstructed without Unicode conversion"
        );
        Ok(())
    }

    #[test]
    fn representative_paths_retain_less_than_two_thirds_of_a_native_index() -> TestResult {
        let paths: Vec<_> = (0..10_000)
            .map(|position| {
                format!(
                    "crates/component_{:03}/src/module_{:03}/file_{:04}.rs",
                    position / 1000,
                    position / 100 % 10,
                    position % 100
                )
            })
            .collect();
        let index = state(&paths.iter().map(String::as_bytes).collect::<Vec<_>>());
        let snapshot = Snapshot::new(&index, stat::Options::default(), &|| false, &Default::default())?;
        let retained = snapshot.data.capacity() + snapshot.tree.entries.capacity() + snapshot.tree.paths.storage_size();
        let native = std::mem::size_of_val(index.entries()) + index.path_backing().len();
        eprintln!(
            "status index baseline: {retained} retained bytes for {} paths, versus {native} native index bytes ({:.1}% reduction)",
            index.entries().len(),
            100.0 * (1.0 - retained as f64 / native as f64)
        );
        assert!(
            retained * 3 < native * 2,
            "realistic directory prefixes reduce allocated baseline memory by more than one third"
        );
        Ok(())
    }

    #[test]
    fn invalid_input_and_cancellation_do_not_produce_a_baseline() -> TestResult {
        let mut index = state(&[b"a", b"b"]);
        let cancelled = std::cell::Cell::new(true);
        let should_interrupt = || cancelled.get();
        let cache = Default::default();
        let capture =
            |index: &gix_index::State| Snapshot::new(index, stat::Options::default(), &should_interrupt, &cache);
        assert!(
            capture(&index).is_err(),
            "interrupted setup returns no partial baseline"
        );
        cancelled.set(false);
        index.entries_mut().swap(0, 1);
        assert!(
            capture(&index).is_err(),
            "an unsorted index cannot silently hide additions or removals"
        );
        assert!(
            capture(&state(&[b"invalid\0path"])).is_err(),
            "NUL cannot be confused with the private path terminator"
        );
        let snapshot = capture(&state(&[]))?;
        let duplicate = state(&[b"duplicate", b"duplicate"]);
        assert!(
            capture(&duplicate).is_err(),
            "a baseline cannot contain duplicate path-and-stage identities"
        );
        assert!(
            snapshot
                .changes(&duplicate, stat::Options::default(), &should_interrupt, |_, _| {})
                .is_err(),
            "incoming index entries must also have unique path-and-stage identities"
        );
        let mut visited = 0;
        assert!(
            snapshot
                .changes(
                    &state(&[b"a", b"b"]),
                    stat::Options::default(),
                    &should_interrupt,
                    |_, _| {
                        visited += 1;
                        cancelled.set(true);
                    }
                )
                .is_err(),
            "cancellation during comparison is reported before returning success"
        );
        assert_eq!(visited, 2, "comparison checks cancellation only at its boundaries");
        Ok(())
    }

    #[cfg(feature = "sha256")]
    #[test]
    fn sha256_preserves_the_entire_object_id() -> TestResult {
        let mut previous = gix_index::State::new(gix_hash::Kind::Sha256);
        previous.dangerously_push_entry(
            Stat::default(),
            gix_hash::ObjectId::null(gix_hash::Kind::Sha256),
            Flags::empty(),
            Mode::FILE,
            b"tracked".as_bstr(),
        );
        let mut current = previous.clone();
        let mut bytes = [0; 32];
        bytes[31] = 1;
        current.entries_mut()[0].id = gix_hash::ObjectId::try_from(&bytes[..])?;
        let compact = Tree::new(&current, &|| false, None)?;
        assert_source_matches(&compact, &current)?;
        assert_eq!(
            changes(&previous, &current)?,
            [(
                "tracked".into(),
                Change::Modification {
                    previous: Mode::FILE,
                    current: Mode::FILE
                }
            )],
            "changes beyond the SHA-1 prefix cannot be lost"
        );
        Ok(())
    }
}
