//! Restore or remove selected worktree paths via [`Repository::discard()`].

use std::collections::{BTreeMap, BTreeSet};

use gix_error::{OptionExt, ResultExt, bail, message, unsupported, validation};
use gix_index::entry::{Flags, Mode};
use gix_worktree::stack::state::attributes::Source;

use crate::{
    Repository, Result,
    bstr::{BStr, ByteSlice},
};

/// Describe the change to discard at a literal, worktree-relative Git path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change<'a> {
    /// Restore the worktree file from the stage-zero index entry.
    RestoreFromIndex(&'a BStr),
    /// Reset the index and worktree file to HEAD, removing it if absent from HEAD.
    RestoreFromHead(&'a BStr),
    /// Remove an untracked file or an intent-to-add entry and its worktree file.
    /// A trailing slash selects the eligible untracked contents of a directory.
    RemoveAddition(&'a BStr),
}

impl Repository {
    /// Discard the selected changes. An unborn HEAD is treated as an empty tree.
    /// A rename can be discarded by including both of its paths in `changes`.
    ///
    /// Checkout uses the target index as the attribute source for `.gitattributes` files this batch
    /// restores or removes. For other attribute files, checkout prefers the worktree copy.
    ///
    /// Acquire the index lock before resolving the changes and keep it until the operation completes.
    /// Paths that overlap a collapsed sparse directory are refused before discarding any change.
    /// Untracked removals follow the cleanup rules that protect ignored files and other checkouts.
    /// Tracked-file operations refuse submodules, skip-worktree entries, and directory obstructions.
    ///
    /// Distinct paths selected for restoration can refer to the same destination if the filesystem
    /// folds case or normalizes Unicode. One restore can overwrite another, and which one remains
    /// is unspecified. A file/directory conflict caused by an alias can make restoration fail.
    ///
    /// The caller must keep the worktree stable. Worktree changes made before a failure remain in effect.
    pub fn discard(&self, changes: &[Change<'_>]) -> Result<()> {
        if changes.is_empty() {
            return Ok(());
        }
        let repo = self.with_absolute_paths()?;
        let workdir = repo
            .workdir()
            .ok_or_raise(|| unsupported("Discard requires a worktree"))?;
        let index_path = repo.index_path();
        let mut lock = gix_lock::File::acquire(
            &index_path,
            gix_lock::acquire::Fail::Immediately,
            None,
            repo.config.shared_repository_permissions,
            Some(&gix_lock::acquire::resolve_symlink),
        )
        .or_raise(|| message("Could not acquire the index lock for discard"))?;
        let (skip_hash, decode) = repo.index_options()?;
        let mut index = gix_index::File::at_or_default(lock.resource_path(), repo.object_hash(), skip_hash, decode)?;
        if index.is_sparse() {
            let fs = repo.config.fs_capabilities(None)?;
            let paths = changes.iter().map(|&change| match change {
                Change::RestoreFromIndex(path) | Change::RestoreFromHead(path) | Change::RemoveAddition(path) => path,
            });
            if let Some(path) = index.path_overlapping_sparse_directory(paths, fs.ignore_case, fs.precompose_unicode) {
                bail!(unsupported(format!(
                    "Cannot discard {path:?} because it overlaps a collapsed directory in the sparse index"
                )));
            }
        }
        let head_tree = changes
            .iter()
            .any(|change| matches!(change, Change::RestoreFromHead(_)))
            .then(|| repo.head_tree_id_or_empty()?.object()?.try_into_tree())
            .transpose()?;
        let protect = repo.config.protect_options()?;
        let mut seen = BTreeSet::new();
        let mut edits = BTreeMap::new();
        let mut restore = Vec::new();
        let mut remove = Vec::new();
        let mut untracked = Vec::new();
        for &change in changes {
            let (path, directory) = match change {
                Change::RestoreFromIndex(path) | Change::RestoreFromHead(path) => (path, false),
                Change::RemoveAddition(path) => match path.strip_suffix(b"/") {
                    Some(path) => (path.as_bstr(), true),
                    None => (path, false),
                },
            };
            for component in path.split_str(b"/") {
                crate::validate::path::component(component.as_bstr(), None, protect)
                    .or_raise(|| validation(format!("Invalid discard path {path:?}")))?;
            }
            if !seen.insert(path) {
                bail!(validation(format!("More than one discard change at {path:?}")));
            }
            let indexed = index.entry_range(path).map(|range| &index.entries()[range]);
            if indexed.is_some_and(|entries| {
                entries
                    .iter()
                    .any(|entry| entry.mode.is_submodule() || entry.flags.contains(Flags::SKIP_WORKTREE))
            }) {
                bail!(unsupported(format!(
                    "Cannot discard a submodule or skip-worktree entry at {path:?}"
                )));
            }

            match change {
                Change::RestoreFromIndex(_) => restore.push(path),
                Change::RestoreFromHead(_) => {
                    let tree = head_tree.as_ref().expect("HEAD was resolved for all HEAD restorations");
                    let target = tree.lookup_entry(path.split_str(b"/"))?;
                    let target = target.map(|entry| (entry.id().detach(), Mode::from(entry.mode())));
                    match target {
                        Some((_, mode)) if mode.is_dir_for_pattern_matching() => {
                            bail!(unsupported(format!(
                                "Cannot discard a directory or submodule at {path:?}"
                            )));
                        }
                        Some(_) => restore.push(path),
                        None if indexed.is_some() => remove.push(path),
                        None => bail!(validation(format!("Nothing to restore at {path:?}"))),
                    }
                    edits.insert(path, target);
                }
                Change::RemoveAddition(raw) => match indexed {
                    Some([entry]) if !directory && entry.flags.contains(Flags::INTENT_TO_ADD) => {
                        edits.insert(path, None);
                        remove.push(path);
                    }
                    None => untracked.push((raw, path, directory)),
                    Some(_) => bail!(validation(format!(
                        "Discard expected an untracked addition at {path:?}"
                    ))),
                },
            }
        }

        let clean = repo.clean().literal_paths();
        let patterns = || untracked.iter().map(|&(raw, _, _)| raw);
        let cleanup = if untracked.is_empty() {
            None
        } else {
            for &(raw, _, directory) in &untracked {
                if directory && seen.range(raw..).next().is_some_and(|path| path.starts_with(raw)) {
                    bail!(validation(format!("Overlapping discard changes under {raw:?}")));
                }
            }
            let (workdir, outcome) = clean.scan(patterns(), Some(&index))?;
            for entry in outcome.entries() {
                let candidate = entry.rela_path.as_bstr();
                if !untracked.iter().any(|(raw, path, directory)| {
                    let is_dir = entry.disk_kind.is_some_and(|kind| kind.is_dir());
                    (candidate == *path && is_dir == *directory) || (*directory && candidate.starts_with(raw))
                }) {
                    bail!(validation(format!(
                        "Cleanup candidate {candidate:?} exceeds the requested discard scope"
                    )));
                }
            }
            Some((workdir, outcome))
        };

        let updated_worktree = !restore.is_empty() || !remove.is_empty();
        if updated_worktree {
            if !edits.is_empty() {
                index.remove_entries(|_, path, _| edits.contains_key(path));
                for (path, target) in edits {
                    if let Some((id, mode)) = target {
                        index.dangerously_push_entry(Default::default(), id, Flags::empty(), mode, path);
                    }
                }
                index.sort_entries();
            }
            // Check reused stats against the old index timestamp before checkout records fresh stats.
            index.invalidate_racy_stat();
            let objects = repo
                .objects
                .clone()
                .into_arc()
                .or_raise(|| message("Could not reopen the object database for discard"))?;
            let mut options = repo.checkout_options(Source::WorktreeThenIdMapping)?;
            if let Some((_, outcome)) = &cleanup {
                // Cleanup runs after checkout so restored ignore rules can protect untracked files.
                // Exclude only the worktree attributes that cleanup plans to remove.
                options
                    .attributes
                    .use_worktree_except_for(outcome.entries().map(|entry| entry.rela_path.as_bstr()));
            }
            gix_worktree_state::discard(&mut index, workdir, objects, &restore, &remove, options)?;
            index
                .write_to(
                    &mut lock,
                    gix_index::write::Options {
                        skip_hash,
                        ..Default::default()
                    },
                )
                .or_raise(|| message("Could not write the index after discard"))?;
            if let Some(method) = repo.config.fsync.method_for(crate::config::fsync::Components::INDEX) {
                lock.with_mut(|file| gix_fs::sync(file, method))
                    .or_raise(|| message("Could not sync the index after discard"))?;
            }
        }
        if let Some((workdir, outcome)) = cleanup {
            // Restoring tracked files can change the ignore rules for the selected untracked paths.
            if updated_worktree && outcome.entries().next().is_some() {
                let (current_workdir, current) = clean.scan(patterns(), Some(&index))?;
                if current_workdir != workdir {
                    bail!(validation("The worktree location changed during discard"));
                }
                let current = current.items();
                for entry in outcome.entries() {
                    if !current
                        .binary_search_by(|item| item.entry.rela_path.cmp(&entry.rela_path))
                        .is_ok_and(|pos| {
                            let current = &current[pos];
                            current.skip.is_none() && current.entry == *entry
                        })
                    {
                        bail!(validation(format!(
                            "Cleanup candidate {:?} changed during discard",
                            entry.rela_path
                        )));
                    }
                }
            }
            clean.remove_items(&workdir, &outcome, |_| Ok(()))?;
        }
        if updated_worktree {
            lock.commit_closed()
                .or_raise(|| message("Could not commit the index after discard"))?;
        }
        Ok(())
    }
}
