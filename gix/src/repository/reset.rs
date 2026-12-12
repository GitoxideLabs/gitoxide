use std::path::Path;

use gix_error::{OptionExt, ResultExt, bail, message};
use gix_hash::ObjectId;
use gix_index::entry::Stage;
use gix_ref::{
    Target,
    transaction::{PreviousValue, RefEdit},
};

use crate::{
    Repository, Result,
    bstr::{BStr, BString},
};

/// The way a reset operation affects the index and the worktree, like the respective `git reset --<mode>` invocation.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Default)]
pub enum Mode {
    /// Move `HEAD` to the target commit only, leaving index and worktree untouched.
    ///
    /// Just like `git`, this fails if a merge is in progress or if the index is unmerged, like after a conflicted
    /// cherry-pick.
    Soft,
    /// Move `HEAD` to the target commit and rebuild the index from its tree, without touching the worktree.
    ///
    /// Unmerged entries, if present, are collapsed into a single entry per path from the target tree.
    #[default]
    Mixed,
    /// Move `HEAD`, rebuild the index from the target tree, and update all tracked files in the worktree to match it.
    ///
    /// Files that are tracked in the current index but absent from the target tree are deleted from the worktree,
    /// along with directories that become empty in the process, unless they contain untracked files.
    /// Untracked files are left alone, except when they are in the way of a tracked file, in which case they are
    /// overwritten, like `git` does.
    Hard,
}

/// The result of a successful reset operation as performed by [`Repository::reset()`].
#[derive(Debug)]
pub struct Outcome {
    /// The id of the commit that `HEAD` points to after the reset.
    pub target_id: ObjectId,
    /// The id that `HEAD` pointed to before the reset, or `None` if it was unborn.
    pub previous_head_id: Option<ObjectId>,
    /// The outcome of checking out all files of the target tree into the worktree, if [`Mode::Hard`] was requested.
    pub checkout: Option<gix_worktree_state::checkout::Outcome>,
    /// The amount of files deleted from the worktree because they are tracked, but absent from the target tree.
    ///
    /// This is zero unless [`Mode::Hard`] was requested.
    pub files_deleted: usize,
}

impl Repository {
    /// Reset `HEAD` to the commit resolved by `spec`, and update index and worktree according to `mode`.
    ///
    /// `spec` is any revision specification resolvable by [`rev_parse_single()`](Self::rev_parse_single()),
    /// like `HEAD~1`, a branch name or a commit id, and it is recorded verbatim in the reflog of `HEAD`
    /// and of the branch it points to, just like `git` does. If `HEAD` was born, `ORIG_HEAD` is set to
    /// the id it pointed to before.
    ///
    /// In [`Mode::Mixed`] and [`Mode::Hard`], the index is rebuilt from the target tree while preserving stat
    /// data of entries whose id didn't change, so these don't show as modified. In [`Mode::Hard`], tracked files
    /// that the target tree doesn't contain are deleted from the worktree. A merge or conflicted index is
    /// cleared by these modes, and so is cherry-pick and revert state, while [`Mode::Soft`] fails if a merge is
    /// in progress or if the index is unmerged.
    ///
    /// # Deviations from `git`
    ///
    /// * [`Mode::Hard`] checks out *all* files of the target tree, not only those that changed relative to the
    ///   previous index. This is correct, but slower on large worktrees.
    /// * Pathspecs are not supported, the whole tree is always reset.
    /// * Sparse checkout patterns are ignored, all files of the target tree are present in index and worktree.
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    /// # mod doctest { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/doctest.rs")); }
    /// # let dir = doctest::tempdir()?;
    /// let repo = gix::init(dir.path())?;
    /// // An unborn `HEAD` cannot be resolved to a commit yet, so nothing can be reset to.
    /// assert!(repo.reset("HEAD", gix::repository::reset::Mode::Mixed).is_err());
    /// # Ok(()) }
    /// ```
    pub fn reset<'a>(&self, spec: impl Into<&'a BStr>, mode: Mode) -> Result<Outcome> {
        let _span = gix_trace::coarse!("Repository::reset()");
        let spec = spec.into();
        if mode == Mode::Soft
            && (matches!(self.state(), Some(crate::state::InProgress::Merge)) || index_has_unmerged_entries(self)?)
        {
            bail!("Cannot do a soft reset in the middle of a merge.".conflict());
        }
        let target_commit = self
            .rev_parse_single(spec)?
            .object()?
            .peel_to_commit()
            .or_raise(|| message!("Could not resolve {spec} to a commit").with_input(spec))?;
        let target_id = target_commit.id;
        let target_tree_id = target_commit.tree_id()?.detach();

        let head = self.head()?;
        let previous_head_id = head.id().map(crate::Id::detach);
        let reflog_message: BString = format!("reset: moving to {spec}").into();

        let (checkout, files_deleted) = if mode == Mode::Soft {
            (None, 0)
        } else {
            let workdir = self.workdir().ok_or_raise(|| {
                message!("A bare repository cannot have its index or worktree reset, use 'Soft' mode instead")
                    .validation()
            })?;
            // Like `git`, hold the index lock while the index and the worktree are modified, so a competing
            // process or a stale lock fails the reset before anything on disk is changed.
            let index_lock = gix_lock::File::acquire(
                self.index_path(),
                gix_lock::acquire::Fail::Immediately,
                None,
                self.config.shared_repository_permissions,
                None,
            )
            .or_raise(|| message!("Could not acquire lock for index file"))?;
            let mut index = self
                .index_from_tree(&target_tree_id)
                .or_raise(|| message!("Could not create an index from the tree of commit {target_id}"))?;
            let old = self.try_index()?;
            if let Some(old) = &old {
                index
                    .copy_metadata_from(old)
                    .or_raise(|| message!("Could not reuse index metadata while resetting to {target_id}"))?;
            }
            match mode {
                Mode::Mixed => {
                    write_index(&index, index_lock, target_id)?;
                    (None, 0)
                }
                Mode::Hard => {
                    let files_deleted = match &old {
                        Some(old) => remove_files_absent_from_target(workdir, old, &index)?,
                        None => 0,
                    };
                    let mut opts = self.checkout_options(gix_worktree::stack::state::attributes::Source::IdMapping)?;
                    opts.overwrite_existing = true;
                    let outcome = gix_worktree_state::checkout(
                        &mut index,
                        workdir,
                        self.objects
                            .clone()
                            .into_arc()
                            .or_raise(|| message!("Failed to reopen the object database for checkout"))?,
                        &gix_utils::progress::Discard,
                        &gix_utils::progress::Discard,
                        &crate::interrupt::is_triggered,
                        opts,
                    )?;
                    // The checkout reports interruption as success, so check for it before persisting anything.
                    if crate::interrupt::is_triggered() {
                        bail!("The reset was cancelled and could not complete".cancelled());
                    }
                    if !outcome.errors.is_empty() || !outcome.collisions.is_empty() {
                        bail!(
                            "Could not check out all files of commit {target_id}: {} error(s) and {} collision(s) were encountered",
                            outcome.errors.len(),
                            outcome.collisions.len()
                        );
                    }
                    write_index(&index, index_lock, target_id)?;
                    (Some(outcome), files_deleted)
                }
                Mode::Soft => unreachable!("handled above"),
            }
        };

        match head.referent_name() {
            Some(branch) => {
                let constraint = previous_head_id.map_or(PreviousValue::MustNotExist, |id| {
                    PreviousValue::MustExistAndMatch(Target::Object(id))
                });
                self.edit_reference(RefEdit::update(
                    branch.to_owned(),
                    Target::Object(target_id),
                    constraint,
                    reflog_message.clone(),
                ))?;
                // Like `git`, the movement of the branch is also recorded in `HEAD`'s reflog.
                self.refs.reflog_create_or_append(
                    head.name(),
                    previous_head_id,
                    &target_id,
                    self.committer().transpose()?,
                    reflog_message.as_ref(),
                    false,
                )?;
            }
            None => {
                self.edit_reference(RefEdit::update(
                    "HEAD".try_into().expect("HEAD is a valid reference name"),
                    Target::Object(target_id),
                    PreviousValue::MustExistAndMatch(Target::Object(
                        previous_head_id.expect("detached heads are always born"),
                    )),
                    reflog_message,
                ))?;
            }
        }
        if let Some(previous) = previous_head_id {
            std::fs::write(self.git_dir().join("ORIG_HEAD"), format!("{previous}\n"))
                .or_raise(|| message!("Could not write ORIG_HEAD while resetting to {target_id}"))?;
        }
        if mode != Mode::Soft {
            remove_merge_state(self)?;
        }

        Ok(Outcome {
            target_id,
            previous_head_id,
            checkout,
            files_deleted,
        })
    }
}

/// Write `index` through the `lock` taken at the start of the reset, which is then committed to become the new index.
fn write_index(index: &gix_index::File, mut lock: gix_lock::File, target_id: ObjectId) -> Result<()> {
    index
        .write_to(&mut lock, Default::default())
        .or_raise(|| message!("Could not write the index while resetting to {target_id}"))?;
    lock.commit()
        .map(|_| ())
        .or_raise(|| message!("Could not commit lock for index file"))
}

/// Return true if the index has unmerged entries, which can happen outside of merges, like after a conflicted
/// cherry-pick or revert.
fn index_has_unmerged_entries(repo: &Repository) -> Result<bool> {
    Ok(repo
        .try_index()?
        .is_some_and(|index| index.entries().iter().any(|entry| entry.stage() != Stage::Unconflicted)))
}

/// Delete all files of entries in `old` that don't have an unconflicted entry in `new`, and prune directories
/// that became empty in the process, without ever touching `workdir` itself or directories with remaining content.
/// Never follow symlinks in parent directories, so a tracked directory that was replaced by a link cannot cause
/// the deletion of files outside of the repository.
fn remove_files_absent_from_target(workdir: &Path, old: &gix_index::File, new: &gix_index::State) -> Result<usize> {
    let mut deleted = 0;
    let mut previous_path = None;
    for (path, _entry) in old.entries_with_paths_by_filter_map(|path, _entry| Some(path)) {
        if previous_path == Some(path) {
            // The same path can be present multiple times with different stages.
            continue;
        }
        previous_path = Some(path);
        if new.entry_by_path_and_stage(path, Stage::Unconflicted).is_some() {
            continue;
        }
        let relative = gix_path::from_bstr(path)
            .or_raise(|| message!("Could not convert the repository-relative path to a UTF-8 path"))?;
        // Never follow symlinks in parent directories: a tracked directory replaced by a link to the outside
        // could otherwise cause the deletion of files outside of the repository.
        let mut current = workdir.to_path_buf();
        let parents_are_real_directories = relative.parent().is_none_or(|parent| {
            parent.components().all(|component| {
                current.push(component);
                is_real_directory(&current)
            })
        });
        if !parents_are_real_directories {
            continue;
        }
        let file = workdir.join(relative.as_ref());
        // Tracked directories, like submodules, are kept as their state is managed separately.
        if std::fs::symlink_metadata(&file).is_ok_and(|md| md.is_dir()) {
            continue;
        }
        match std::fs::remove_file(&file) {
            Ok(()) => deleted += 1,
            // A missing file means the worktree is already ahead of the index.
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => {
                return Err(err).or_raise(|| message!("Could not delete {}", file.display()));
            }
        }
        let mut dir = file.parent();
        while let Some(directory) = dir.filter(|dir| *dir != workdir) {
            if std::fs::remove_dir(directory).is_err() {
                // The directory still has content, untracked or not, and is kept.
                break;
            }
            dir = directory.parent();
        }
    }
    Ok(deleted)
}

/// Return true if `path` is a directory that is not itself a symlink.
fn is_real_directory(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|md| md.is_dir())
}

/// Remove files that constitute merge, cherry-pick or revert state, like `git` does when resetting with any mode
/// but `--soft`.
fn remove_merge_state(repo: &Repository) -> Result<()> {
    for name in [
        "AUTO_MERGE",
        "CHERRY_PICK_HEAD",
        "MERGE_HEAD",
        "MERGE_MODE",
        "MERGE_MSG",
        "REVERT_HEAD",
    ] {
        let path = repo.git_dir().join(name);
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                return Err(err).or_raise(|| message!("Could not remove reset state at {}", path.display()));
            }
        }
    }
    Ok(())
}
