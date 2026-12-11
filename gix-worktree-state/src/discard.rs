use std::{
    collections::BTreeSet,
    fs, io,
    path::{Path, PathBuf},
};

use bstr::{BStr, ByteSlice};
use gix_error::{OptionExt, Result, ResultExt, bail, message, unsupported, validation};
use gix_index::entry::{Flags, Mode, Stage};
use gix_utils::progress::Discard;

/// Restore or remove selected worktree files and symlinks.
///
/// The caller prepares `index` to describe the desired state, including the entries used to resolve
/// attributes. This function updates stat information only for restored entries; the caller is
/// responsible for persisting the index.
///
/// `workdir` is the root of the worktree. The paths in `restore` and `remove` are literal Git paths
/// relative to that root. `objects` supplies the blobs needed to restore entries and resolve attributes.
///
/// Selected paths must be disjoint from every collapsed sparse directory. Each path in `restore`
/// must have a stage-zero entry for a regular file or symlink in `index`.
/// Each path in `remove` must be absent from `index`. Missing worktree files are ignored during
/// removal, and the caller is responsible for determining which paths are safe to remove.
///
/// Distinct restore paths can refer to the same destination if the filesystem folds case or
/// normalizes Unicode. One restore can overwrite the other, with no guarantee which remains.
/// A file/directory conflict caused by an alias can make discard fail after earlier worktree changes.
///
/// `options` configures path validation and checkout behavior, including filesystem capabilities,
/// attributes, and filters. This function sets `destination_is_initially_empty`, `overwrite_existing`,
/// and `keep_going` to `false`, but can still replace existing files or symlinks at `restore` paths.
///
/// Directories, special files, and symbolic links in leading components cannot be replaced. Keep the
/// index and worktree stable during the operation. Files already changed remain changed on failure.
pub fn discard<Find>(
    index: &mut gix_index::State,
    workdir: &Path,
    objects: Find,
    restore: &[&BStr],
    remove: &[&BStr],
    mut options: crate::checkout::Options,
) -> Result<()>
where
    Find: gix_object::Find + Send + Clone,
{
    if let Some(path) = index.path_overlapping_sparse_directory(
        restore.iter().chain(remove).copied(),
        options.fs.ignore_case,
        options.fs.precompose_unicode,
    ) {
        bail!(unsupported(format!(
            "Cannot discard {path:?} because it overlaps a collapsed directory in the sparse index"
        )));
    }
    for &path in restore {
        let entry = index
            .entry_by_path_and_stage(path, Stage::Unconflicted)
            .ok_or_raise(|| validation(format!("Discard requires a stage-zero index entry at {path:?}")))?;
        if !matches!(entry.mode, Mode::FILE | Mode::FILE_EXECUTABLE | Mode::SYMLINK)
            || entry
                .flags
                .intersects(Flags::SKIP_WORKTREE | Flags::INTENT_TO_ADD | Flags::REMOVE)
        {
            bail!(unsupported(format!("Cannot restore index entry at {path:?}")));
        }
        let mut prefix = path.to_owned();
        prefix.push(b'/');
        if index.prefixed_entries(prefix.as_ref()).is_some()
            || path
                .iter()
                .enumerate()
                .filter(|(_, byte)| **byte == b'/')
                .any(|(pos, _)| index.entry_range(path[..pos].as_bstr()).is_some())
        {
            bail!(validation(format!("Index file/directory conflict at {path:?}")));
        }
        checked_path(workdir, path, Some(entry.mode), options.validate)?;
    }
    let removals = remove
        .iter()
        .map(|&path| {
            if index.entry_range(path).is_some() {
                bail!(validation(format!("Discard cannot remove an indexed path at {path:?}")));
            }
            checked_path(workdir, path, None, options.validate)
        })
        .collect::<Result<Vec<_>>>()?;
    for path in removals {
        remove_file(&path).or_raise(|| message!("Could not remove {path:?} during discard"))?;
    }
    if !restore.is_empty() {
        options
            .attributes
            .use_worktree_except_for(restore.iter().chain(remove).copied());
        options.overwrite_existing = false;
        options.destination_is_initially_empty = false;
        options.keep_going = false;
        let selected = restore.iter().copied().collect::<BTreeSet<_>>();
        let outcome = crate::checkout::function::checkout_with_selection(
            index,
            workdir,
            objects,
            &Discard,
            &Discard,
            &|| false,
            options,
            Some(&selected),
        )?;
        if let Some(collision) = outcome.collisions.first() {
            bail!(validation(format!(
                "Could not restore {:?} during discard",
                collision.path
            )));
        }
    }
    Ok(())
}

fn checked_path(
    workdir: &Path,
    path: &BStr,
    mode: Option<Mode>,
    validate: gix_worktree::validate::path::component::Options,
) -> Result<PathBuf> {
    use gix_worktree::validate::path::{component, component::Mode::Symlink};

    let mut components = path.split_str(b"/").peekable();
    while let Some(c) = components.next() {
        component(
            c.as_bstr(),
            (components.peek().is_none() && mode == Some(Mode::SYMLINK)).then_some(Symlink),
            validate,
        )
        .or_raise(|| validation(format!("Invalid discard path {path:?}")))?;
    }
    let relative = gix_path::from_bstr(path)?;
    let parent = relative
        .parent()
        .ok_or_raise(|| validation(format!("Expected a relative file path for discard, got {path:?}")))?;
    gix_fs::symlink::validate_relative_path(workdir, parent)?;
    let path = workdir.join(relative);
    file_type(&path).or_raise(|| message!("Could not discard {path:?}"))?;
    Ok(path)
}

pub(crate) fn remove_file(path: &Path) -> io::Result<()> {
    match file_type(path)? {
        Some(kind) if kind.is_symlink() => gix_fs::symlink::remove(path),
        Some(_) => fs::remove_file(path),
        None => Ok(()),
    }
}

fn file_type(path: &Path) -> io::Result<Option<fs::FileType>> {
    match path.symlink_metadata() {
        Ok(meta) if meta.is_file() || meta.file_type().is_symlink() => Ok(Some(meta.file_type())),
        Ok(_) => Err(io::Error::other("expected a regular file or symlink")),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}
