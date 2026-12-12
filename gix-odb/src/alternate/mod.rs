//! A file with directories of other git object databases to use when reading objects.
//!
//! This inherently makes alternates read-only.
//!
//! An alternate file in `<git-dir>/objects/info/alternates` can look as follows:
//!
//! ```text
//! # a comment, empty lines are also allowed
//! # relative paths resolve from the objects directory containing this file
//! ../../../other-repo/.git/objects
//! /absolute/path/to/repo/.git/objects
//!
//! "/a/ansi-c-quoted/path/with/tabs\t/.git/objects"
//! ```
//!
//! Based on the [canonical implementation](https://github.com/git/git/blob/v2.51.0/odb.c#L142-L190).
use gix_error::Result;
use std::{fs, io, path::PathBuf};

use gix_error::{ErrorExt, Message, ResultExt, bail};
use gix_path::realpath::MAX_SYMLINKS;

mod parse;
pub use parse::parse;

/// An alternate object directory points back into the chain being resolved.
#[derive(Debug)]
pub struct Cycle {
    /// Canonical object directories in traversal order, with an implicit link from the last to the first.
    pub paths: Vec<PathBuf>,
}

impl std::fmt::Display for Cycle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Alternates form a cycle")?;
        for path in &self.paths {
            write!(f, " -> {}", path.display())?;
        }
        Ok(())
    }
}

impl std::error::Error for Cycle {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(const { &gix_error::ClassificationMarker::CORRUPTION })
    }
}

/// Resolve the alternate object directories listed in `objects_directory/info/alternates` and any
/// nested alternates into canonical paths. Resolve relative entries from the canonical object directory
/// that lists them. Use `current_dir` to make a relative `objects_directory` absolute.
/// On Windows, drive-less rooted entries such as `\cache\objects` also use the drive of `current_dir`.
/// Skip alternate entries that cannot be resolved to an existing directory.
/// If no alternate object database was resolved, the resulting `Vec` is empty (it is not an error
/// if there are no alternates).
/// An object directory that was resolved before is skipped, and it is an error if an alternate points back
/// into the chain of directories that is currently being followed, as that would form a cycle.
/// Read and parse failures include [metadata](gix_error::Error::metadata()) `path` (native path), the alternates file.
/// Cycles retain their canonical directory chain in [`Cycle`].
pub fn resolve(objects_directory: PathBuf, current_dir: &std::path::Path) -> Result<Vec<PathBuf>> {
    let objects_directory = gix_path::realpath_opts(&objects_directory, current_dir, MAX_SYMLINKS)?;
    let mut dirs = vec![(None, objects_directory)];
    let mut seen = Vec::new();
    while let Some((parent_idx, dir)) = dirs.pop() {
        if let Some(seen_idx) = seen.iter().position(|(seen_dir, _)| *seen_dir == dir) {
            if let Some(parent_idx) = parent_idx
                && chain(&seen, parent_idx).any(|ancestor| ancestor == seen_idx)
            {
                let mut cycle: Vec<_> = chain(&seen, parent_idx)
                    .take_while(|ancestor| *ancestor != seen_idx)
                    .map(|idx| seen[idx].0.clone())
                    .collect();
                cycle.push(seen[seen_idx].0.clone());
                cycle.reverse();
                bail!(Cycle { paths: cycle });
            }
            continue;
        }
        let idx = seen.len();
        let path = dir.join("info").join("alternates");
        match fs::read(&path) {
            Ok(input) => {
                for path in parse(&input)
                    .or_raise(|| Message::new("Could not parse alternates").with("path", path))?
                    .into_iter()
                    .rev()
                {
                    let base = if path.has_root() { current_dir } else { &dir };
                    if let Ok(path) = gix_path::realpath_strict(&path, base, MAX_SYMLINKS)
                        && path.is_dir()
                    {
                        dirs.push((Some(idx), path));
                    }
                }
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => {
                bail!(err.and_raise(Message::new("Could not read alternates").with("path", path)));
            }
        }
        seen.push((dir, parent_idx));
    }
    Ok(seen
        .into_iter()
        .skip(1 /* primary object directory */)
        .map(|(dir, _)| dir)
        .collect())
}

/// Yield `idx` and the indices of all directories it was reached through, starting at `idx`.
fn chain(seen: &[(PathBuf, Option<usize>)], idx: usize) -> impl Iterator<Item = usize> + '_ {
    let mut next = Some(idx);
    std::iter::from_fn(move || {
        let idx = next?;
        next = seen[idx].1;
        Some(idx)
    })
}
