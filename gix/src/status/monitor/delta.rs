use std::cmp::Ordering;

use super::SnapshotEntry;

use crate::{
    bstr::BStr,
    status::{Item, index_worktree::Item as WorktreeItem},
};

/// Identity and sort order of a status [`Item`] across snapshots, independent of its metadata.
/// A tracked file replaced by a directory can have two worktree entries at the same path.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum ItemKey<'a> {
    /// A change between HEAD and the index.
    Staged(&'a BStr),
    /// A change between the index and the worktree, including its origin.
    Worktree(&'a BStr, Origin),
}

/// Which part of worktree status produced this item.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum Origin {
    /// A tracked entry compared with the index.
    Index,
    /// A directory walk entry or a rewrite discovered from it.
    Directory,
}

impl<'a> From<&'a Item> for ItemKey<'a> {
    fn from(item: &'a Item) -> Self {
        let path = item.location();
        match item {
            Item::TreeIndex(_) => Self::Staged(path),
            Item::IndexWorktree(WorktreeItem::Modification { .. }) => Self::Worktree(path, Origin::Index),
            Item::IndexWorktree(WorktreeItem::DirectoryContents { .. } | WorktreeItem::Rewrite { .. }) => {
                Self::Worktree(path, Origin::Directory)
            }
        }
    }
}

/// An exact change to an owned status [`Item`], identified by its [`ItemKey`].
///
/// [Worktree modifications](WorktreeItem::Modification) originate in the index;
/// [directory contents](WorktreeItem::DirectoryContents) and [rewrites](WorktreeItem::Rewrite) originate in
/// the directory walk. Replacing a tracked file with a directory can produce both at the same path.
/// Entry metadata is included. Content edits that keep items equal appear only in
/// [`Refresh::coverage()`](super::Refresh::coverage).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Change<'a> {
    /// An item appeared in the snapshot.
    Addition(&'a Item),
    /// An item disappeared from the snapshot.
    Deletion(&'a Item),
    /// An existing item's classification or metadata changed.
    Modification {
        /// The item from the previous successful snapshot.
        previous: &'a Item,
        /// The item in the current snapshot.
        current: &'a Item,
    },
}

pub(super) fn changes<'a>(
    previous: &'a [SnapshotEntry],
    current: &'a [SnapshotEntry],
) -> impl Iterator<Item = Change<'a>> {
    let mut previous = previous.iter().flatten().peekable();
    let mut current = current.iter().flatten().peekable();
    std::iter::from_fn(move || {
        loop {
            let order = match (previous.peek(), current.peek()) {
                (Some(a), Some(b)) => ItemKey::from(*a).cmp(&ItemKey::from(*b)),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => return None,
            };
            match order {
                Ordering::Less => return Some(Change::Deletion(previous.next()?)),
                Ordering::Greater => return Some(Change::Addition(current.next()?)),
                Ordering::Equal => {
                    let before = previous.next()?;
                    let after = current.next()?;
                    if before != after {
                        return Some(Change::Modification {
                            previous: before,
                            current: after,
                        });
                    }
                }
            }
        }
    })
}
