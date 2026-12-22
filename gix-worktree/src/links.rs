use std::{borrow::Cow, io, path::Path};

pub(crate) const GITDIR_PREFIX: &[u8] = b"gitdir: ";

/// Write a newline-terminated link to `target` from the directory `base`. Both paths must be absolute.
pub(crate) fn write(
    mut out: impl io::Write,
    target: &Path,
    base: &Path,
    relative: bool,
    prefix: &[u8],
) -> io::Result<()> {
    let value = link_path(target, base, relative);
    let value = gix_path::into_bstr(value.as_ref()).map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, err))?;
    let value = gix_path::to_unix_separators_on_windows(value);
    out.write_all(prefix)?;
    out.write_all(&value)?;
    out.write_all(b"\n")
}

/// Return the path to write into a linking file in the directory `base`, pointing to `target`.
/// Both inputs must be absolute. If `relative` is set and they share a filesystem root, compute the path
/// relative to `base`; otherwise return `target` unchanged, including across Windows drives or UNC shares.
/// This only manipulates path components and does not access the filesystem or resolve symbolic links.
fn link_path<'a>(target: &'a Path, base: &Path, relative: bool) -> Cow<'a, Path> {
    if relative {
        gix_path::relativize_with_prefix(target, base)
    } else {
        Cow::Borrowed(target)
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::link_path;
    use std::path::Path;

    #[test]
    fn relative_links_across_filesystem_roots_remain_absolute() {
        for (target, base) in [
            ("D:/worktree/.git", "C:/repo.git/worktrees/id"),
            ("//server/other/worktree/.git", "//server/share/repo.git/worktrees/id"),
        ] {
            assert_eq!(
                link_path(Path::new(target), Path::new(base), true).as_ref(),
                Path::new(target),
                "different drives or UNC shares cannot be linked with relative paths"
            );
        }
        assert_eq!(
            link_path(
                Path::new("C:/worktree/.git"),
                Path::new("C:/repo.git/worktrees/id"),
                true
            )
            .as_ref(),
            Path::new("../../../worktree/.git"),
            "paths on the same drive can be relative"
        );
    }
}
