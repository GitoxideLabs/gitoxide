use std::{
    io,
    ops::Deref,
    path::{Path, PathBuf},
};

/// An existing path's native canonical spelling at the time of resolution by [`canonicalize()`].
/// This is a snapshot, not a guarantee of continued existence or unique filesystem identity.
/// Joining a component produces an ordinary [`PathBuf`] again.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct Canonical(PathBuf);

/// Obtain the canonical spelling of the absolute `path` using [`std::fs::canonicalize()`].
/// All components must exist. Relative inputs return [`io::ErrorKind::InvalidInput`] without
/// consulting the current directory. Native spelling is retained, including Windows verbatim prefixes.
/// For Git-style symlink resolution allowing missing components, use [`crate::realpath()`] instead.
pub fn canonicalize(path: impl AsRef<Path>) -> io::Result<Canonical> {
    let path = path.as_ref();
    if !path.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "An absolute path is required to obtain its canonical spelling",
        ));
    }
    path.canonicalize().map(Canonical)
}

impl Deref for Canonical {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for Canonical {
    fn as_ref(&self) -> &Path {
        self
    }
}

impl From<Canonical> for PathBuf {
    fn from(path: Canonical) -> Self {
        path.0
    }
}
