use std::path::{Path, PathBuf};

use super::Probe;
use crate::DOT_GIT_DIR;

pub(super) fn candidate_path(
    mut candidate: PathBuf,
    directory: &Path,
    height: usize,
    probe: Probe,
    base: &Path,
    cwd: &Path,
    link_len: Option<u64>,
) -> PathBuf {
    // Compare checkouts, since distinct checkouts can share the same `.git`.
    let dot_git = candidate.ends_with(DOT_GIT_DIR);
    if dot_git {
        candidate.pop();
    }
    let steps = height + usize::from(dot_git && probe.is_direct());
    if let Some(logical) = gix_path::normalize(base.join(directory).into(), base)
        && let Some(spelling) = logical.ancestors().nth(steps)
        && spelling != candidate
        && same_directory(spelling, &candidate, link_len.filter(|_| steps == 0))
        // The checkout alias and a symlinked `.git` share one filesystem traversal limit.
        && (!dot_git || spelling.join(DOT_GIT_DIR).exists())
    {
        spelling.clone_into(&mut candidate);
    }
    if directory.is_relative() {
        let relative = gix_path::relativize_with_prefix(&candidate, base);
        // Lexical and physical parents can disagree above a symlinked working directory.
        if base == cwd || !relative.starts_with("..") {
            candidate = relative.into_owned();
        }
    }
    if dot_git {
        if candidate == Path::new(".") {
            candidate.clear();
        }
        candidate.push(DOT_GIT_DIR);
    }
    candidate
}

fn same_directory(spelling: &Path, checked: &Path, link_len: Option<u64>) -> bool {
    // Length only predicts whether re-reading the link can confirm the exact absolute path after trust checks.
    if link_len == Some(checked.as_os_str().len() as u64)
        && spelling
            .components()
            .as_path()
            .read_link()
            .is_ok_and(|target| target.as_os_str() == checked.as_os_str())
    {
        return true;
    }
    // Use the same case-preserving resolution as case-sensitive `gitdir:` includes.
    gix_path::realpath_strict(spelling, Path::new(""), gix_path::realpath::MAX_SYMLINKS)
        .is_ok_and(|path| path == checked)
}

/// Find the distance from the normalized `search_dir` to its nearest strict ancestor in `ceiling_dirs`.
/// Resolve relative paths against `cwd`.
pub(crate) fn find_ceiling_height(search_dir: &Path, ceiling_dirs: &[PathBuf], cwd: &Path) -> Option<usize> {
    ceiling_dirs
        .iter()
        .filter_map(|ceiling_dir| {
            let ceiling_dir = gix_path::strip_verbatim_prefix_on_windows(ceiling_dir);
            let mut ceiling_dir = gix_path::normalize(ceiling_dir.into(), cwd)?;
            if !ceiling_dir.is_absolute() {
                ceiling_dir = gix_path::normalize(cwd.join(ceiling_dir.as_ref()).into(), cwd)?;
            }
            search_dir
                .strip_prefix(ceiling_dir.as_ref())
                .ok()
                .map(|path_relative_to_ceiling| path_relative_to_ceiling.components().count())
                .filter(|height| *height > 0)
        })
        .min()
}

/// Returns the device ID of the directory.
#[cfg(target_os = "linux")]
pub(crate) fn device_id(m: &std::fs::Metadata) -> u64 {
    use std::os::linux::fs::MetadataExt;
    m.st_dev()
}

/// Returns the device ID of the directory.
#[cfg(all(unix, not(target_os = "linux")))]
pub(crate) fn device_id(m: &std::fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    m.dev()
}
