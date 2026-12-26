use std::sync::atomic::{AtomicBool, Ordering};

use crate::{
    Result,
    bstr::BStr,
    error::{OptionExt, ResultExt, ensure, message, unsupported},
    worktree::clean::Options,
};

impl crate::Repository {
    /// Remove untracked worktree files, symlinks and optionally directories, or preview their paths.
    ///
    /// Pathspecs are relative to the repository's current-directory prefix; no patterns select that
    /// prefix. Explicit patterns enable directory cleaning, like `git clean`. Results are sorted by
    /// worktree-relative path, with wholly removable directories collapsed into single entries.
    ///
    /// Tracked paths, precious entries, nested repositories (including bare ones and
    /// repositories inside ignored directories), the worktree root and the current directory are
    /// retained. Special files such as sockets also protect their enclosing directories from removal.
    /// Ignored expendable entries are included only with `options.ignored`. Symlink targets are never
    /// traversed or removed. Bare repositories and sparse indexes are unsupported.
    ///
    /// Execution locks the index before reading it and holds the lock through deletion, without
    /// writing the index. Callers must prevent concurrent worktree modifications. Interruption and
    /// I/O failures are errors; an error during deletion can leave some candidates already removed.
    pub fn clean_worktree(
        &self,
        patterns: impl IntoIterator<Item = impl AsRef<BStr>>,
        should_interrupt: &AtomicBool,
        options: Options,
    ) -> Result<Vec<gix_dir::Entry>> {
        let check = || should_interrupt.load(Ordering::Relaxed);
        ensure!(!check(), gix_error::cancelled("Worktree cleanup interrupted"));
        let repo = self.with_absolute_paths()?;
        repo.workdir()
            .ok_or_raise(|| unsupported("A working tree is required to clean"))?;
        let _lock = (!options.dry_run)
            .then(|| {
                gix_lock::File::acquire(
                    repo.index_path(),
                    gix_lock::acquire::Fail::Immediately,
                    None,
                    repo.config.shared_repository_permissions,
                    Some(&gix_lock::acquire::resolve_symlink),
                )
            })
            .transpose()
            .or_raise(|| message("Could not lock the index before cleaning the worktree"))?;
        let mut index = if repo.index_path().try_exists().or_error()? {
            repo.open_index()?
        } else {
            gix_index::File::from_state(gix_index::State::new(repo.object_hash()), repo.index_path())
        };
        ensure!(
            !index.is_sparse(),
            unsupported("Cannot clean a worktree with a sparse index")
        );
        // Cached type information must not turn a directory replaced by a symlink into a traversal.
        for entry in index.entries_mut() {
            entry
                .flags
                .remove(gix_index::entry::Flags::UPTODATE | gix_index::entry::Flags::ASSUME_VALID);
        }
        let clean = repo
            .clean()
            .protect_indexed_paths()
            .ignored(options.ignored)
            .directories(options.directories)
            .should_interrupt(&check);
        let (workdir, outcome) = clean.scan(patterns, Some(&index))?;
        if !options.dry_run {
            clean.remove_items(&workdir, &outcome, |_| Ok(()))?;
        }
        Ok(outcome.entries().cloned().collect())
    }
}
