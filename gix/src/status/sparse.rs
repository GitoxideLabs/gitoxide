use gix_index::entry::Flags;

use crate::{
    Repository, Result,
    bstr::{BStr, ByteSlice},
    error::{ResultExt, message},
};

pub(super) fn worktree_index(repo: &Repository, index: &gix_index::File) -> Result<Option<gix_index::File>> {
    let Some(workdir) = repo.workdir().filter(|_| index.is_sparse()) else {
        return Ok(None);
    };
    let mut check = gix_status::SymlinkCheck::new(workdir.to_owned(), gix_fs::symlink::Junctions::Allow);
    let mut present = Vec::new();
    for entry in index.entries() {
        if entry.mode.is_sparse() || entry.flags.contains(Flags::SKIP_WORKTREE) {
            let path = entry.path(index);
            if path_present(&mut check, path.strip_suffix(b"/").unwrap_or(path).as_bstr())? {
                present.push((path, entry.mode.is_sparse()));
            }
        }
    }
    if present.is_empty() {
        return Ok(None);
    }

    let mut expanded = index
        .expanded_sparse(repo, repo.config.protect_options()?)?
        .into_owned();
    let ranges: Vec<_> = present
        .into_iter()
        .filter_map(|(path, is_directory)| {
            if is_directory {
                expanded.prefixed_entries_range(path)
            } else {
                expanded.entry_range(path)
            }
        })
        .collect();

    let (entries, paths) = expanded.entries_mut_and_pathbacking();
    for range in ranges {
        for entry in &mut entries[range] {
            if entry.flags.contains(Flags::SKIP_WORKTREE) && path_present(&mut check, entry.path_in(paths))? {
                entry.flags.remove(Flags::SKIP_WORKTREE);
            }
        }
    }
    Ok(Some(gix_index::File::from_state(expanded, index.path())))
}

fn path_present(check: &mut gix_status::SymlinkCheck, path: &BStr) -> Result<bool> {
    match check
        .verified_path(gix_path::from_bstr(path)?.as_ref())
        .and_then(std::fs::symlink_metadata)
    {
        Ok(_) => Ok(true),
        Err(err)
            if gix_fs::io_err::is_not_found(err.kind(), err.raw_os_error())
                || err
                    .get_ref()
                    .and_then(|err| err.downcast_ref::<gix_error::Message>())
                    .is_some_and(|err| gix_error::classify(err).is_validation()) =>
        {
            Ok(false)
        }
        Err(err) => Err(err).or_raise(|| message!("Could not inspect sparse worktree path {path:?}")),
    }
}
