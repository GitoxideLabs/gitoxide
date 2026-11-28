use std::collections::{BTreeMap, HashMap, HashSet};

use bstr::{BStr, BString, ByteSlice};
use gix_diff::tree_with_rewrites::Change;

use super::path::Collected;

#[derive(Debug, Clone)]
pub(super) struct DirectoryRename {
    pub source: BString,
    pub destinations: nonempty::NonEmpty<BString>,
}

struct RelevantDirectory {
    removed_on_side: bool,
    for_self: bool,
}

/// Infer relevant removed directories' destinations from finalized file renames,
/// retaining ties and root destinations.
///
/// Mirrors Git's `merge-ort.c` and `diffcore-rename.c`: a removed directory is
/// self-relevant when the opposite side adds a non-tree entry directly inside it,
/// and ancestor-relevant when a removed ancestor is self-relevant. Self-relevant
/// directories accumulate votes from both direct and suffix-matching descendant
/// renames, while ancestor-relevant directories only receive votes from direct
/// child renames.
pub(super) fn infer(collected: &Collected, changes: &[Change], side: usize) -> Vec<DirectoryRename> {
    let mut renames = changes
        .iter()
        .filter_map(|change| match change {
            Change::Rewrite {
                source_location,
                location,
                entry_mode,
                copy: false,
                ..
            } if entry_mode.is_no_tree() => Some((source_location.as_bstr(), location.as_bstr())),
            _ => None,
        })
        .peekable();
    if renames.peek().is_none() {
        return Vec::new();
    }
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
        return Vec::new();
    }
    let mut relevant = HashMap::new();
    // Collected visits parents first. Relevance is inherited on *both* sides:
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
    let mut votes = BTreeMap::<&BStr, BTreeMap<&BStr, usize>>::new();
    for (source_location, location) in renames {
        let (Some((mut source, _)), Some((mut destination, _))) =
            (split_parent(source_location), split_parent(location))
        else {
            continue;
        };
        let mut direct = true;
        while let Some(directory) = relevant.get(source).filter(|dir| dir.removed_on_side) {
            if directory.for_self || direct {
                *votes.entry(source).or_default().entry(destination).or_default() += 1;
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
        .into_iter()
        .map(|(source, candidates)| {
            let maximum = candidates
                .values()
                .copied()
                .max()
                .expect("a removed directory has at least one rename vote");
            DirectoryRename {
                source: source.to_owned(),
                destinations: nonempty::NonEmpty::collect(
                    candidates
                        .into_iter()
                        .filter(|(_, count)| *count == maximum)
                        .map(|(destination, _)| destination.to_owned()),
                )
                .expect("at least one destination has the maximum vote count"),
            }
        })
        .collect()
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

#[cfg(test)]
mod tests {
    use bstr::{BStr, ByteSlice};
    use gix_error::TestResult;
    use gix_object::tree::EntryKind;

    use super::{Collected, infer};
    use crate::tree::function::path::Entry;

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
        let inferred = infer(&collected, &changes, 1);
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
            infer(&collected, &changes, 2).is_empty(),
            "directories retained by this side cannot become rename sources"
        );
        Ok(())
    }
}
