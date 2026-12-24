use std::path::Path;

use gix_error::{Result, ResultExt, message};
use gix_index::PathList;
use gix_parallel::{Mutable, OwnShared, WeakShared, lock};

use crate::{
    Repository,
    bstr::{BStr, BString, ByteSlice},
};

/// Share identical path lists without keeping a discarded filter or baseline alive.
#[derive(Clone, Default)]
pub(crate) struct PathCache(OwnShared<Mutable<WeakShared<PathList>>>);

impl PathCache {
    pub(crate) fn share(&self, paths: PathList) -> OwnShared<PathList> {
        let mut last = lock(&self.0);
        if let Some(previous) = last.upgrade()
            && *previous == paths
        {
            return previous;
        }
        let paths = OwnShared::new(paths);
        *last = OwnShared::downgrade(&paths);
        paths
    }
}

pub(super) struct FileFilter {
    rules: gix_worktree::Stack,
    blobs: gix_odb::memory::Storage,
    /// Sorted keys for tracked paths, with sparse directories stored without a trailing slash.
    pub(super) tracked: OwnShared<PathList>,
    ignore_case: bool,
}

impl FileFilter {
    pub(super) fn new(
        repo: &Repository,
        root: &Path,
        index: &gix_index::State,
        ignore_case: bool,
        cache: &PathCache,
    ) -> Result<Self> {
        let rules = repo.exclude_stack(
            root,
            index,
            None,
            gix_worktree::stack::state::ignore::Source::WorktreeThenIdMappingIfNotSkipped,
        )?;
        let mut blobs = gix_odb::memory::Storage::default();
        for (_, id) in rules.id_mappings() {
            if let gix_hashtable::hash_map::Entry::Vacant(entry) = blobs.entry(*id) {
                entry.insert((gix_object::Kind::Blob, repo.find_blob(*id)?.take_data()));
            }
        }
        let tracked = cache.share(tracked_paths(index, ignore_case)?);
        Ok(Self {
            rules,
            blobs,
            tracked,
            ignore_case,
        })
    }

    pub(super) fn same_tracked_paths(&self, other: &Self) -> bool {
        self.tracked == other.tracked
    }

    pub(super) fn is_excluded(&mut self, path: &BStr, is_directory: bool) -> Result<bool> {
        use gix_index::entry::Mode;
        let mode = if is_directory { Mode::DIR } else { Mode::FILE };
        Ok(self
            .rules
            .at_entry(path, Some(mode), &self.blobs)
            .or_raise(|| message!("could not check ignore rules for {path}"))?
            .is_excluded())
    }

    pub(super) fn is_ignored(&mut self, path: &BStr) -> Result<bool> {
        if !self.is_excluded(path, false)? {
            return Ok(false);
        }
        let mut path = tracked_key(path, self.ignore_case);
        // An ancestor can be a sparse directory, or a tracked file recently replaced by a directory.
        let mut cursor = self.tracked.cursor();
        let mut tracked = |name: &[u8]| cursor.lower_bound(name) == Some(name.as_bstr());
        if tracked(path.as_slice()) || path.find_iter(b"/").any(|slash| tracked(&path[..slash])) {
            return Ok(false);
        }
        // A file replacing a tracked directory can invalidate all of its tracked descendants.
        path.push(b'/');
        Ok(!cursor
            .lower_bound(path.as_slice())
            .is_some_and(|entry| entry.starts_with(path.as_slice())))
    }
}

fn tracked_paths(index: &gix_index::State, ignore_case: bool) -> Result<PathList> {
    let entries = index.entries();
    // Only materialize keys for sorting when folding or stripping a slash can change their order.
    if entries.iter().any(|entry| {
        let path = entry.path(index);
        entry.mode.is_sparse() || may_need_decomposition(path) || ignore_case && path.iter().any(u8::is_ascii_uppercase)
    }) {
        let mut keys: Vec<_> = entries
            .iter()
            .map(|entry| {
                let mut path = tracked_key(entry.path(index), ignore_case);
                if entry.mode.is_sparse() && path.ends_with(b"/") {
                    path.pop();
                }
                path
            })
            .collect();
        keys.sort_unstable();
        keys.dedup();
        return PathList::from_sorted(keys.iter().map(|key| key.as_bstr()));
    }
    let mut previous = None;
    PathList::from_sorted(
        entries
            .iter()
            .map(|entry| entry.path(index))
            .filter(|&path| previous.replace(path) != Some(path)),
    )
}

/// macOS can report `path` in either Unicode spelling even with `core.precomposeUnicode` disabled.
fn may_need_decomposition(path: &BStr) -> bool {
    cfg!(target_os = "macos") && !path.is_ascii()
}

fn tracked_key(path: &BStr, ignore_case: bool) -> BString {
    let mut key = if may_need_decomposition(path)
        && let Ok(path) = path.to_str()
    {
        BString::from(gix_utils::str::decompose(path.into()).into_owned())
    } else {
        path.to_owned()
    };
    if ignore_case {
        key.make_ascii_lowercase();
    }
    key
}

#[test]
fn folded_keys_remain_sorted_and_unique_and_sparse_directories_lose_the_slash() -> gix_error::TestResult {
    use gix_index::entry::Mode;
    let mut index = gix_index::State::new(gix_hash::Kind::Sha1);
    for (path, mode) in [("Z", Mode::FILE), ("a/", Mode::DIR), ("z", Mode::FILE)] {
        index.dangerously_push_entry(
            Default::default(),
            gix_hash::ObjectId::null(index.object_hash()),
            gix_index::entry::Flags::empty(),
            mode,
            path.into(),
        );
    }
    let folded = tracked_paths(&index, true)?;
    let mut cursor = folded.cursor();
    assert_eq!(
        cursor.next_path(),
        Some(BStr::new("a")),
        "the sparse ancestor sorts first"
    );
    assert_eq!(cursor.next_path(), Some(BStr::new("z")), "ASCII aliases fold together");
    assert_eq!(cursor.next_path(), None, "one filter key covers both aliases");
    let literal = tracked_paths(&index, false)?;
    assert_eq!(
        literal.cursor().next_path(),
        Some(BStr::new("Z")),
        "case-sensitive spelling survives"
    );
    Ok(())
}
