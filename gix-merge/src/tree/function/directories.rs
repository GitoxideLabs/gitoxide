use std::collections::{BTreeMap, HashMap, HashSet};

use bstr::{BStr, BString, ByteSlice};
use gix_diff::{rewrites::tracker::RenameHints, tree_with_rewrites::Change};

use super::path::Collected;
use crate::tree::DirectoryRenames;

#[derive(Debug, Clone)]
pub(super) struct DirectoryRename {
    pub source: BString,
    pub destinations: nonempty::NonEmpty<BString>,
}

struct RelevantDirectory {
    removed_on_side: bool,
    for_self: bool,
}

struct Votes {
    count: usize,
    first_pair: usize,
}

/// Directory rename relevance for one side of the merge.
///
///
/// Mirrors Git's `merge-ort.c` and `diffcore-rename.c`: a removed directory is
/// self-relevant when the opposite side adds a non-tree entry directly inside it,
/// and ancestor-relevant when a removed ancestor is self-relevant. Self-relevant
/// directories accumulate votes from both direct and suffix-matching descendant
/// renames, while ancestor-relevant directories only receive votes from direct
/// child renames.
pub(super) struct Relevance<'a> {
    directories: HashMap<&'a BStr, RelevantDirectory>,
    collected: &'a Collected,
    side: usize,
    mode: DirectoryRenames,
}

impl<'a> Relevance<'a> {
    pub(super) fn new(collected: &'a Collected, side: usize, mode: DirectoryRenames) -> Self {
        let mut relevance = Self {
            directories: HashMap::new(),
            collected,
            side,
            mode,
        };
        let added_in: HashSet<_> = collected
            .entries
            .iter()
            .filter(|(_, inputs)| {
                let [base, ours, theirs] = inputs.map(|entry| entry.is_some_and(|entry| entry.mode.is_no_tree()));
                !base && ours != theirs
            })
            .filter_map(|(name, _)| split_parent(collected.names[name.clone()].as_bstr()).map(|(parent, _)| parent))
            .collect();
        if added_in.is_empty() {
            return relevance;
        }
        let relevant = &mut relevance.directories;
        // Collected visits parents first. Relevance is inherited on both sides:
        // a child can disappear on both even if its parent disappeared on only one.
        for (name, inputs) in &collected.entries {
            let trees = inputs.map(|entry| entry.is_some_and(|entry| entry.mode.is_tree()));
            if !trees[0] || (trees[1] && trees[2]) {
                continue;
            }
            let path = collected.names[name.clone()].as_bstr();
            let for_self = added_in.contains(path);
            if for_self || split_parent(path).is_some_and(|(parent, _)| relevant.contains_key(parent)) {
                relevant.insert(
                    path,
                    RelevantDirectory {
                        removed_on_side: !trees[side],
                        for_self,
                    },
                );
            }
        }
        relevance
    }

    pub(super) fn is_empty(&self) -> bool {
        self.directories.is_empty()
    }
}

impl RenameHints for Relevance<'_> {
    fn basename_destination_dirs<'path>(
        &self,
        exact: &[(&'path BStr, &'path BStr)],
    ) -> HashMap<&'path BStr, &'path BStr> {
        self.votes(exact.iter().copied())
            .into_iter()
            .filter_map(|(source, candidates)| {
                let (&first, winner) = candidates.iter().max_by_key(|(_, vote)| vote.count)?;
                let highest = winner.count;
                if candidates
                    .values()
                    .filter(|vote| vote.count == highest)
                    .nth(1)
                    .is_none()
                {
                    return Some((source, first));
                }
                // Git uses the first highest count in its hashmap's iteration order.
                let mut paths: Vec<_> = candidates.keys().copied().collect();
                paths.sort_unstable_by_key(|path| candidates[path].first_pair);
                let ranks = git_hashmap_order(&paths);
                let (destination, _) = paths
                    .into_iter()
                    .zip(ranks)
                    .filter(|(path, _)| candidates[path].count == highest)
                    .min_by_key(|(_, rank)| *rank)?;
                Some((source, destination))
            })
            .collect()
    }

    fn filter_inexact_sources(&self, matched: &[(&BStr, &BStr)], remaining: &mut [(&BStr, bool)]) {
        if self.mode == DirectoryRenames::Disabled {
            return;
        }
        let votes = self.votes(matched.iter().copied());
        if votes.is_empty() {
            return;
        }
        let mut pending = HashMap::<&BStr, usize>::new();
        for &(source, _) in remaining.iter() {
            for (directory, info) in self.removed_ancestors(source) {
                if info.for_self {
                    *pending.entry(directory).or_default() += 1;
                }
            }
        }
        // The leading destination is settled when every remaining source could vote for the runner-up and still lose.
        let settled: HashSet<_> = votes
            .into_iter()
            .filter_map(|(directory, candidates)| {
                let &remaining = pending.get(directory)?;
                let (mut first, mut second) = (0, 0);
                for Votes { count, .. } in candidates.into_values() {
                    if count > first {
                        (first, second) = (count, first);
                    } else {
                        second = second.max(count);
                    }
                }
                (first - second > remaining).then_some(directory)
            })
            .collect();
        if settled.is_empty() {
            return;
        }
        let unchanged: HashSet<_> = self
            .collected
            .entries
            .iter()
            .filter(|(_, inputs)| {
                inputs[0] == inputs[3 - self.side]
                    && inputs[0].is_some_and(|entry| entry.mode.is_no_tree())
                    && inputs[self.side].is_none_or(|entry| entry.mode.is_tree())
            })
            .map(|(name, _)| self.collected.names[name.clone()].as_bstr())
            .collect();
        for (source, keep) in remaining {
            if unchanged.contains(*source) {
                let mut self_relevant = self
                    .removed_ancestors(source)
                    .filter(|(_, directory)| directory.for_self)
                    .peekable();
                *keep =
                    self_relevant.peek().is_none() || self_relevant.any(|(directory, _)| !settled.contains(directory));
            }
        }
    }
}

impl Relevance<'_> {
    fn removed_ancestors<'source>(
        &self,
        mut path: &'source BStr,
    ) -> impl Iterator<Item = (&'source BStr, &RelevantDirectory)> {
        std::iter::from_fn(move || {
            let (parent, _) = split_parent(path)?;
            let directory = self.directories.get(parent).filter(|dir| dir.removed_on_side)?;
            path = parent;
            Some((parent, directory))
        })
    }

    fn votes<'path>(
        &self,
        renames: impl IntoIterator<Item = (&'path BStr, &'path BStr)>,
    ) -> BTreeMap<&'path BStr, BTreeMap<&'path BStr, Votes>> {
        let mut votes = BTreeMap::<&BStr, BTreeMap<&BStr, Votes>>::new();
        for (first_pair, (source_location, location)) in renames.into_iter().enumerate() {
            let (Some((mut source, _)), Some((mut destination, _))) =
                (split_parent(source_location), split_parent(location))
            else {
                continue;
            };
            let mut direct = true;
            while let Some(directory) = self.directories.get(source).filter(|dir| dir.removed_on_side) {
                if directory.for_self || direct {
                    votes
                        .entry(source)
                        .or_default()
                        .entry(destination)
                        .or_insert(Votes { count: 0, first_pair })
                        .count += 1;
                }
                direct = false;
                let (Some((source_parent, source_name)), Some((destination_parent, destination_name))) =
                    (split_parent(source), split_parent(destination))
                else {
                    break;
                };
                // Ancestors receive votes only when the relative directory suffixes agree.
                if source_name != destination_name {
                    break;
                }
                (source, destination) = (source_parent, destination_parent);
            }
        }
        votes
    }

    /// Infer destinations from finalized file renames, retaining ties and root destinations.
    pub(super) fn infer(&self, changes: &[Change]) -> Vec<DirectoryRename> {
        let renames = changes.iter().filter_map(|change| match change {
            Change::Rewrite {
                source_location,
                location,
                entry_mode,
                copy: false,
                ..
            } if entry_mode.is_no_tree() => Some((source_location.as_bstr(), location.as_bstr())),
            _ => None,
        });
        self.votes(renames)
            .into_iter()
            .map(|(source, candidates)| {
                let maximum = candidates
                    .values()
                    .map(|vote| vote.count)
                    .max()
                    .expect("a removed directory has at least one rename vote");
                DirectoryRename {
                    source: source.to_owned(),
                    destinations: nonempty::NonEmpty::collect(
                        candidates
                            .into_iter()
                            .filter(|(_, vote)| vote.count == maximum)
                            .map(|(destination, _)| destination.to_owned()),
                    )
                    .expect("at least one destination has the maximum vote count"),
                }
            })
            .collect()
    }
}

fn split_parent(path: &BStr) -> Option<(&BStr, &BStr)> {
    if path.is_empty() {
        return None;
    }
    Some(match path.rfind_byte(b'/') {
        Some(slash) => (path[..slash].as_bstr(), path[slash + 1..].as_bstr()),
        None => (b"".as_bstr(), path),
    })
}

/// Git's `hashmap` iteration ranks for paths in insertion order, used to break rename ties.
pub(super) fn git_hashmap_order(paths: &[&BStr]) -> Vec<usize> {
    if paths.len() < 2 {
        return vec![0; paths.len()];
    }
    let hashes: Vec<_> = paths
        .iter()
        .map(|path| {
            path.iter().fold(0x811c9dc5_u32, |hash, byte| {
                hash.wrapping_mul(0x01000193) ^ u32::from(*byte)
            }) as usize
        })
        .collect();
    let mut buckets = vec![Vec::new(); 64];
    for index in 0..paths.len() {
        let bucket = hashes[index] & (buckets.len() - 1);
        buckets[bucket].push(index);
        if index + 1 > buckets.len() * 80 / 100 {
            let size = buckets.len() * 4;
            let old = std::mem::replace(&mut buckets, vec![Vec::new(); size]);
            for chain in old {
                for index in chain.into_iter().rev() {
                    buckets[hashes[index] & (size - 1)].push(index);
                }
            }
        }
    }
    let mut order = vec![0; paths.len()];
    for (position, index) in buckets
        .into_iter()
        .flat_map(|chain| chain.into_iter().rev())
        .enumerate()
    {
        order[index] = position;
    }
    order
}

#[cfg(test)]
mod tests {
    use bstr::{BStr, ByteSlice};
    use gix_error::TestResult;
    use gix_object::tree::EntryKind;

    use super::{Collected, DirectoryRenames, Relevance};
    use crate::tree::function::path::Entry;

    mod git_hashmap_order {
        use bstr::BStr;
        use gix_error::TestResult;

        use super::super::git_hashmap_order;

        #[test]
        fn visits_buckets_in_order_and_prepends_collisions() -> TestResult {
            let paths = ["a", "b", "a$", ""].map(BStr::new);
            assert_eq!(
                git_hashmap_order(&paths),
                [3, 1, 2, 0],
                "the root and b are in earlier buckets, and a$ precedes a in their shared bucket"
            );
            Ok(())
        }

        #[test]
        fn rehashes_on_the_fifty_second_insertion() -> TestResult {
            // All keys share bucket 62 initially. After growing to 256 buckets, `!`
            // stays in 62, the `a` keys move to 126, and `kb` moves to 254.
            let colliding: Vec<_> = (0..51).map(|n| format!("a{}", "$".repeat(n))).collect();
            let paths: Vec<_> = ["kb", "!"]
                .into_iter()
                .chain(colliding.iter().map(String::as_str))
                .map(BStr::new)
                .collect();

            assert_eq!(
                git_hashmap_order(&paths[..51]),
                (0..51).rev().collect::<Vec<_>>(),
                "51 entries still form one chain in reverse insertion order"
            );
            assert_eq!(
                git_hashmap_order(&paths[..52]),
                [51, 0].into_iter().chain(1..51).collect::<Vec<_>>(),
                "rehashing splits the bucket and reverses the chain, including the insertion that triggered growth"
            );
            assert_eq!(
                git_hashmap_order(&paths),
                [52, 0].into_iter().chain(2..52).chain([1]).collect::<Vec<_>>(),
                "the next insertion prepends to the rehashed chain without reordering the existing entries"
            );
            Ok(())
        }
    }

    #[test]
    fn votes_preserve_suffixes_ties_root_and_existing_destinations() -> TestResult {
        let tree = Entry {
            mode: EntryKind::Tree.into(),
            id: gix_testtools::object_hash().null(),
        };
        let leaf = Entry {
            mode: EntryKind::Blob.into(),
            ..tree
        };
        let mut collected = Collected::default();
        let mut push_entry = |path: &str, inputs: [Option<Entry>; 3]| {
            let start = collected.names.len();
            collected.names.extend_from_slice(path.as_bytes());
            collected.entries.push((start..collected.names.len(), inputs));
        };
        for (path, side) in [
            ("old", None),
            ("old/sub", None),
            ("old/left", None),
            ("old/mid", None),
            ("old/mid/deep", None),
            ("top", None),
            ("stay", Some(tree)),
            ("stay/sub", None),
            ("stay/ignored", None),
            ("replaced", Some(leaf)),
        ] {
            push_entry(path, [Some(tree), side, Some(tree)]);
        }
        for path in [
            "old/added",
            "top/added",
            "stay/added",
            "stay/sub/added",
            "replaced/added",
        ] {
            push_entry(path, [None, None, Some(leaf)]);
        }
        let rename = |source: &str, destination: &str, copy| super::Change::Rewrite {
            source_location: source.into(),
            source_entry_mode: leaf.mode,
            source_id: leaf.id,
            source_relation: None,
            entry_mode: leaf.mode,
            id: leaf.id,
            location: destination.into(),
            relation: None,
            similarity: None,
            copy,
        };
        let changes = [
            rename("old/sub/a", "new/sub/b", false),
            rename("old/sub/c", "new/sub/d", false),
            rename("old/sub/e", "left/sub/e", false),
            rename("old/left/a", "new/right/a", false),
            rename("old/mid/deep/a", "other/deep/a", false),
            rename("top/a", "a", false),
            rename("top/b", "right/b", false),
            rename("top/c", "extra/c", true),
            rename("stay/sub/a", "new/sub/a", false),
            rename("stay/ignored/a", "left/a", false),
            rename("stay/ignored/b", "right/b", false),
            rename("replaced/a", "existing/a", false),
        ];
        let inferred = Relevance::new(&collected, 1, DirectoryRenames::Enabled).infer(&changes);
        let destinations: Vec<_> = inferred
            .iter()
            .map(|directory| {
                (
                    directory.source.as_bstr(),
                    directory
                        .destinations
                        .iter()
                        .map(|path| path.as_bstr())
                        .collect::<Vec<_>>(),
                )
            })
            .collect();
        assert_eq!(
            destinations,
            vec![
                (BStr::new("old"), vec![BStr::new("new")]),
                (BStr::new("old/left"), vec![BStr::new("new/right")]),
                (BStr::new("old/mid/deep"), vec![BStr::new("other/deep")]),
                (BStr::new("old/sub"), vec![BStr::new("new/sub")]),
                (BStr::new("replaced"), vec![BStr::new("existing")]),
                (BStr::new("stay/sub"), vec![BStr::new("new/sub")]),
                (BStr::new("top"), vec![BStr::new(""), BStr::new("right")]),
            ],
            "file renames vote for self-relevant removed ancestors with matching suffixes and direct ancestor-relevant children; surviving ancestors and indirect ancestor-relevant directories do not collect votes"
        );
        assert!(
            Relevance::new(&collected, 2, DirectoryRenames::Enabled)
                .infer(&changes)
                .is_empty(),
            "directories retained by this side cannot become rename sources"
        );
        Ok(())
    }
}
