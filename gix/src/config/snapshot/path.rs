use std::{borrow::Cow, path::Path};

use crate::{
    Result, config,
    error::{ResultExt, bail, message, validation},
};

/// Dereferencing borrows the interpolated path as-is. See [`Self::as_path()`] for how to resolve
/// relative paths and handle `:(optional)` before accessing the filesystem.
impl std::ops::Deref for config::TrustedPath<'_> {
    type Target = Path;

    fn deref(&self) -> &Self::Target {
        self.as_path()
    }
}

impl config::TrustedPath<'_> {
    /// Return whether the configured value had the `:(optional)` prefix, without probing the filesystem.
    pub fn is_optional(&self) -> bool {
        self.is_optional
    }

    /// Borrow the interpolated path without resolving it against a base or checking whether it exists.
    /// The `:(optional)` prefix is stripped and reported separately by [`Self::is_optional()`].
    ///
    /// Resolve relative paths against the directory appropriate for the setting before checking or opening
    /// the file. Otherwise the process's current directory determines which file you access. If the path is
    /// optional, treat a missing target as an absent setting and propagate other I/O errors.
    /// Use [`Self::to_absolute_path_with_bases()`] to apply these rules automatically.
    pub fn as_path(&self) -> &Path {
        &self.value
    }

    /// Resolve this path against the [current directory captured when opening the repository](crate::Repository::current_dir()).
    /// See [`Self::to_absolute_path_with_bases()`] for how optional paths and errors are handled.
    pub fn to_absolute_path(&self) -> Result<Option<Cow<'_, Path>>> {
        self.to_absolute_path_with_bases([self.current_dir])
    }

    /// Resolve this path against `bases` in order, anchoring relative bases to [`crate::Repository::current_dir()`].
    /// Absolute paths are borrowed and ignore `bases`. A relative path requires at least one base.
    /// Paths are not canonicalized.
    ///
    /// Ordinary paths use the first base without checking existence. For `:(optional)` paths, return the first
    /// existing candidate, `None` if all candidates are missing, or an error if existence cannot be determined.
    pub fn to_absolute_path_with_bases(
        &self,
        bases: impl IntoIterator<Item = impl AsRef<Path>>,
    ) -> Result<Option<Cow<'_, Path>>> {
        if self.value.is_absolute() {
            return Ok(self.accepts(&self.value)?.then_some(Cow::Borrowed(&self.value)));
        }
        let mut bases = bases.into_iter().peekable();
        if bases.peek().is_none() {
            bail!(validation(
                "A relative configuration path requires at least one base directory"
            ));
        }
        for base in bases {
            let mut path = self.current_dir.join(base);
            path.push(&self.value);
            if !path.is_absolute() {
                bail!(validation("Could not make the configured path absolute"));
            }
            if self.accepts(&path)? {
                return Ok(Some(Cow::Owned(path)));
            }
        }
        Ok(None)
    }

    fn accepts(&self, path: &Path) -> Result<bool> {
        if !self.is_optional {
            return Ok(true);
        }
        path.try_exists()
            .or_raise(|| message!("Could not check optional configuration path '{}'", path.display()))
    }

    #[cfg(feature = "command")]
    pub(crate) fn into_program(self, environment: gix_sec::Permission) -> Result<Option<std::path::PathBuf>> {
        if self.value.file_name() != Some(self.value.as_os_str()) {
            return Ok(self.to_absolute_path()?.map(Cow::into_owned));
        }
        // Leave normal command lookup to the launcher. Only optional names need a filesystem probe.
        if !self.is_optional {
            return Ok(Some(self.value));
        }
        let Some(search_path) = environment.check_opt("PATH").and_then(std::env::var_os) else {
            return Ok(None);
        };
        let mut bases = std::env::split_paths(&search_path)
            .filter(|dir| !dir.as_os_str().is_empty())
            .peekable();
        if bases.peek().is_none() {
            return Ok(None);
        }
        Ok(self.to_absolute_path_with_bases(bases)?.map(Cow::into_owned))
    }
}
