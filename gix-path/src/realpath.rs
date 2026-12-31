use std::path::Path;

use gix_error::Result;

const MAX_SYMLINKS: u8 = 32;

type SymlinkVisitor<'a> = dyn FnMut(&Path) -> Result<()> + 'a;

/// How to resolve paths with [`realpath()`][crate::realpath()].
///
/// Start with [`Options::default()`] or [`Options::strict()`] and customize the options before
/// calling [`Options::resolve()`] or [`Options::resolve_relative()`].
#[must_use]
pub struct Options<'a> {
    max_symlinks: u8,
    allow_missing_parents: bool,
    visit_symlink: Option<&'a mut SymlinkVisitor<'a>>,
    precompose_unicode: bool,
}

impl Default for Options<'_> {
    fn default() -> Self {
        Options {
            max_symlinks: MAX_SYMLINKS,
            allow_missing_parents: true,
            visit_symlink: None,
            precompose_unicode: false,
        }
    }
}

impl<'a> Options<'a> {
    /// Require all but the final component to exist, like Git's `strbuf_realpath()`.
    pub fn strict() -> Self {
        Self::default().with_allow_missing_parents(false)
    }

    /// Set the maximum number of symlinks to follow in the component walker to `max_symlinks`.
    /// The default is 32. A different limit forces component-wise resolution even on Windows.
    pub fn with_max_symlinks(mut self, max_symlinks: u8) -> Self {
        self.max_symlinks = max_symlinks;
        self
    }

    /// If `allow_missing_parents` is true (the default), allow missing components anywhere, like
    /// Git's `strbuf_realpath_forgiving()`.
    /// If false, only the final component may be missing. A component followed by a separator,
    /// `.` or `..` is not final when walking components.
    pub fn with_allow_missing_parents(mut self, allow_missing_parents: bool) -> Self {
        self.allow_missing_parents = allow_missing_parents;
        self
    }

    /// Call `visit` before following each symlink, stopping if it returns an error.
    /// A visitor forces component-wise resolution on every platform and sees the original symlink
    /// spelling, before Unicode precomposition.
    pub fn with_symlink_visitor<'b>(self, visit: &'b mut dyn FnMut(&Path) -> Result<()>) -> Options<'b>
    where
        'a: 'b,
    {
        Options {
            visit_symlink: Some(visit),
            ..self
        }
    }

    /// If `precompose_unicode` is true, precompose Unicode in the resolved path for comparison
    /// with paths from repositories using `core.precomposeUnicode`. Disabled by default.
    pub fn with_precompose_unicode(mut self, precompose_unicode: bool) -> Self {
        self.precompose_unicode = precompose_unicode;
        self
    }
}

pub(crate) mod function {
    #[cfg(windows)]
    use bstr::ByteSlice;
    use gix_error::{Result, ResultExt, bail, validation};
    use std::io;
    use std::path::{
        Component::{CurDir, Normal, ParentDir, Prefix, RootDir},
        Path, PathBuf,
    };
    #[cfg(windows)]
    use std::{
        borrow::Cow,
        ffi::OsString,
        os::windows::ffi::{OsStrExt, OsStringExt},
        path::{Prefix as PathPrefix, PrefixComponent},
    };

    use super::Options;

    /// Resolve symlinks in a fully qualified `path`.
    /// For relative paths, use [`Options::resolve_relative()`] instead.
    /// The process working directory is not used as a fallback.
    ///
    /// By default, missing components are allowed, but other lookup errors are propagated.
    /// `.` and `..` are handled lexically without requiring the preceding component to be a
    /// directory. A `..` at the filesystem root leaves the root unchanged.
    ///
    /// On Windows, virtual drives like `1:` and `ä:` are recognized, treating invalid-name
    /// errors for them as missing components.
    ///
    /// Windows tries native whole-path resolution first. It can cancel parent components
    /// before following links, uses the operating system's link limit, and preserves the
    /// verbatim namespace of the input or the base it uses.
    ///
    /// Use [`Options::resolve()`] for strict resolution, a custom symlink limit, a visitor or
    /// Unicode precomposition.
    pub fn realpath(path: impl AsRef<Path>) -> Result<PathBuf> {
        Options::default().resolve(path)
    }

    impl Options<'_> {
        /// Resolve a fully qualified `path` like [`realpath()`], with these options.
        pub fn resolve(self, path: impl AsRef<Path>) -> Result<PathBuf> {
            self.resolve_relative(path, None)
        }

        /// Resolve `path` like [`realpath()`], making it absolute against `cwd` if it is relative.
        /// Supply a canonical, absolute `cwd` because it is used as-is. A relative `cwd` is rejected
        /// even when `path` is absolute. Passing `None` requires a fully qualified `path`, just like
        /// [`Self::resolve()`].
        ///
        /// On Windows, a drive-relative path like `C:repo` uses `cwd` if its drive matches;
        /// otherwise Windows supplies that drive's current directory. A drive-less rooted path
        /// like `\repo` uses the root of `cwd`.
        pub fn resolve_relative<'cwd>(
            self,
            path: impl AsRef<Path>,
            cwd: impl Into<Option<&'cwd Path>>,
        ) -> Result<PathBuf> {
            let cwd = cwd.into();
            if cwd.is_some_and(Path::is_relative) {
                bail!(validation("The current directory must be absolute"));
            }
            let precompose_unicode = self.precompose_unicode;
            let resolved = resolve_inner(path.as_ref(), cwd, self)?;
            Ok(if precompose_unicode {
                gix_utils::str::precompose_path(resolved.into()).into_owned()
            } else {
                resolved
            })
        }
    }

    fn resolve_inner(path: &Path, cwd: Option<&Path>, options: Options<'_>) -> Result<PathBuf> {
        fn has_trailing_separator_or_dot(path: &Path) -> bool {
            // Components drops trailing separators and non-leading `.` components.
            matches!(
                path.as_os_str()
                    .as_encoded_bytes()
                    .rsplit(|&byte| std::path::is_separator(char::from(byte)))
                    .next(),
                Some(b"" | b".")
            )
        }
        #[cfg(windows)]
        fn windows_drive_base<'a>(prefix: PrefixComponent<'_>, cwd: &'a Path) -> io::Result<Cow<'a, Path>> {
            let same_drive = matches!(cwd.components().next(), Some(Prefix(base))
                if matches!(base.kind(), PathPrefix::Disk(drive) | PathPrefix::VerbatimDisk(drive)
                    if prefix.kind() == PathPrefix::Disk(drive)));
            if cwd.is_absolute() && same_drive {
                Ok(Cow::Borrowed(cwd))
            } else {
                std::path::absolute(prefix.as_os_str()).map(Cow::Owned)
            }
        }

        #[cfg(windows)]
        fn try_windows_realpath(path: &Path, cwd: Option<&Path>) -> Option<PathBuf> {
            fn windows_absolute_for_lookup(path: &Path, cwd: Option<&Path>) -> Option<PathBuf> {
                let mut components = path.components();
                let absolute = match components.next() {
                    Some(Prefix(prefix)) if matches!(prefix.kind(), PathPrefix::Disk(_)) && !path.has_root() => {
                        Cow::Owned(windows_drive_base(prefix, cwd?).ok()?.join(components.as_path()))
                    }
                    Some(Prefix(_)) => Cow::Borrowed(path),
                    _ => Cow::Owned(cwd?.join(path)),
                };
                let mut components = absolute.components();
                let Some(Prefix(prefix)) = components.next() else {
                    return None;
                };
                match prefix.kind() {
                    PathPrefix::Disk(_) | PathPrefix::UNC(_, _) => std::path::absolute(&absolute).ok(),
                    PathPrefix::VerbatimDisk(_) | PathPrefix::VerbatimUNC(_, _) => {
                        if components
                            .clone()
                            .any(|component| matches!(component, CurDir | ParentDir))
                        {
                            // Win32 leaves verbatim paths unchanged. Joining from the prefix normalizes dot
                            // components without losing names that require the verbatim namespace.
                            let mut normalized = PathBuf::from(prefix.as_os_str());
                            normalized.push(components.as_path());
                            return Some(normalized);
                        }
                        Some(absolute.into_owned())
                    }
                    _ => None,
                }
            }

            fn windows_canonicalize(path: &Path) -> io::Result<PathBuf> {
                if matches!(path.components().next(), Some(Prefix(prefix)) if prefix.kind().is_verbatim()) {
                    return crate::canonicalize(path).map(Into::into);
                }
                let resolved = dunce::canonicalize(path)?;
                // Keep ordinary UNC spelling when it addresses the same path. Some names require the
                // verbatim namespace, which the round trip preserves in that case.
                if let Some(suffix) = resolved.to_str().and_then(|path| path.strip_prefix(r"\\?\UNC\")) {
                    let unc = PathBuf::from(format!(r"\\{suffix}"));
                    if crate::canonicalize(&unc).is_ok_and(|canonical| canonical.as_ref() == resolved) {
                        return Ok(unc);
                    }
                }
                Ok(resolved)
            }

            const ERROR_FILE_NOT_FOUND: i32 = 2;
            let absolute = windows_absolute_for_lookup(path, cwd)?;
            match windows_canonicalize(&absolute) {
                Ok(resolved) => Some(resolved),
                Err(err)
                    if err.raw_os_error() == Some(ERROR_FILE_NOT_FOUND)
                        && !has_trailing_separator_or_dot(path)
                        && absolute
                            .symlink_metadata()
                            .is_err_and(|err| err.kind() == io::ErrorKind::NotFound) =>
                {
                    // Resolve a genuinely missing leaf through its parent. A dangling link must be
                    // expanded by the component walker instead.
                    let leaf = path.file_name()?;
                    let parent = windows_canonicalize(absolute.parent()?).ok()?;
                    parent.is_dir().then(|| parent.join(leaf))
                }
                Err(_) => None,
            }
        }

        let Options {
            max_symlinks,
            allow_missing_parents,
            mut visit_symlink,
            ..
        } = options;
        if path.as_os_str().is_empty() {
            bail!(validation("Empty is not a valid path"));
        }
        let mut components = path.components();
        #[cfg(windows)]
        let virtual_drive = {
            let path_bytes = path.as_os_str().as_encoded_bytes().as_bstr();
            crate::windows_drive_prefix(path_bytes)
                .filter(|_| !matches!(components.clone().next(), Some(Prefix(_))))
                .map(|prefix| (prefix, matches!(path_bytes.get(prefix.len()), Some(b'/' | b'\\'))))
        };
        let needs_cwd = path.is_relative();
        #[cfg(windows)]
        let needs_cwd = needs_cwd && !virtual_drive.is_some_and(|(_, rooted)| rooted);
        let cwd = cwd.filter(|_| needs_cwd);
        if needs_cwd && cwd.is_none() {
            bail!(validation("A current directory is required to resolve a relative path"));
        }
        #[cfg(windows)]
        if visit_symlink.is_none()
            && max_symlinks == super::MAX_SYMLINKS
            && virtual_drive.is_none()
            && let Some(resolved) = try_windows_realpath(path, cwd)
        {
            return Ok(resolved);
        }
        let mut real_path = cwd.map_or_else(PathBuf::new, Path::to_path_buf);

        let mut num_symlinks = 0;
        let mut path_backing: PathBuf;
        let mut trailing_separator_or_dot = !allow_missing_parents && has_trailing_separator_or_dot(path);
        #[cfg(windows)]
        let mut parent_is_file = false;
        #[cfg(windows)]
        const ERROR_INVALID_NAME: i32 = 123;
        #[cfg(windows)]
        let virtual_drive_root = if let Some((prefix, rooted)) = virtual_drive {
            // Rust only recognizes ASCII letters as drives, whereas Git also accepts virtual drives.
            let mut root = crate::from_bstr(prefix)?.into_owned();
            root.as_mut_os_string().push("\\");
            real_path = if rooted {
                root.clone()
            } else {
                std::path::absolute(crate::from_bstr(prefix)?.as_ref()).or_error()?
            };
            if let Some(Normal(first)) = components.next() {
                let prefix_len = crate::from_bstr(prefix)?.as_os_str().encode_wide().count();
                let suffix: Vec<_> = first.encode_wide().skip(prefix_len).collect();
                path_backing = PathBuf::from(OsString::from_wide(&suffix));
                path_backing.extend(components);
                components = path_backing.components();
            }
            Some(root)
        } else {
            None
        };
        const MAX_SYMLINK_CHECKS: usize = 2048;
        let mut symlink_checks = 0;
        while let Some(component) = components.next() {
            match component {
                #[cfg(windows)]
                Prefix(prefix)
                    if matches!(prefix.kind(), PathPrefix::Disk(_)) && components.clone().next() != Some(RootDir) =>
                {
                    if let Cow::Owned(base) = windows_drive_base(prefix, &real_path).or_error()? {
                        // Resolve only the drive, preserving subsequent `..` for symlink resolution.
                        real_path = base;
                    }
                }
                part @ (RootDir | Prefix(_)) => real_path.push(part),
                CurDir => {}
                ParentDir => {
                    #[cfg(windows)]
                    let at_virtual_root = virtual_drive_root.as_ref() == Some(&real_path);
                    #[cfg(not(windows))]
                    let at_virtual_root = false;
                    if at_virtual_root || (!real_path.pop() && real_path.is_relative()) {
                        bail!(validation(
                            "Ran out of path components while following parent component '..'",
                        ));
                    }
                    #[cfg(windows)]
                    {
                        parent_is_file = false;
                    }
                }
                Normal(part) => {
                    real_path.push(part);
                    symlink_checks += 1;
                    let missing_allowed =
                        allow_missing_parents || (!trailing_separator_or_dot && components.clone().next().is_none());
                    let is_symlink = match std::fs::symlink_metadata(&real_path) {
                        Ok(metadata) => {
                            let is_symlink = metadata.is_symlink();
                            #[cfg(windows)]
                            {
                                parent_is_file = !is_symlink && !metadata.is_dir();
                            }
                            is_symlink
                        }
                        Err(err) if err.kind() == io::ErrorKind::NotFound => {
                            // Windows can report a child of a regular file as missing. Git
                            // distinguishes this from a genuinely missing path in its lstat shim.
                            #[cfg(windows)]
                            if parent_is_file {
                                bail!(io::Error::from(io::ErrorKind::NotADirectory));
                            }
                            if !missing_allowed {
                                bail!(err);
                            }
                            false
                        }
                        #[cfg(windows)]
                        Err(err)
                            if missing_allowed
                                && !parent_is_file
                                && virtual_drive_root.is_some()
                                && err.raw_os_error() == Some(ERROR_INVALID_NAME) =>
                        {
                            // Git's Windows lstat shim reports this as ENOENT.
                            false
                        }
                        Err(err) => bail!(err),
                    };
                    if is_symlink {
                        num_symlinks += 1;
                        if num_symlinks > max_symlinks {
                            bail!(validation(format!(
                                "The maximum allowed number {max_symlinks} of symlinks in path is exceeded"
                            )));
                        }
                        let mut link_destination = std::fs::read_link(real_path.as_path()).or_error()?;
                        if let Some(visit_symlink) = visit_symlink.as_mut() {
                            visit_symlink(&real_path)?;
                        }
                        if link_destination.is_absolute() {
                            // pushing absolute path to real_path resets it to the pushed absolute path
                        } else {
                            assert!(real_path.pop(), "we just pushed a component");
                        }
                        if !allow_missing_parents && missing_allowed {
                            trailing_separator_or_dot = has_trailing_separator_or_dot(&link_destination);
                        }
                        #[cfg(windows)]
                        if matches!(link_destination.components().next(), Some(Prefix(p)) if p.kind().is_verbatim()) {
                            // PathBuf::push normalizes verbatim paths, which could cancel a component
                            // followed by `..` before we have looked it up.
                            for component in components.by_ref() {
                                link_destination.as_mut_os_string().push(r"\");
                                link_destination.as_mut_os_string().push(component.as_os_str());
                            }
                        }
                        link_destination.extend(components);
                        path_backing = link_destination;
                        components = path_backing.components();
                    }
                    if symlink_checks > MAX_SYMLINK_CHECKS {
                        bail!(
                            "Cannot resolve symlinks in path with more than {MAX_SYMLINK_CHECKS} components (takes too long)"
                                .validation()
                        );
                    }
                }
            }
        }
        Ok(real_path)
    }
}
