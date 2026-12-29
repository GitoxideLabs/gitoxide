/// The default symlink limit for the component walker in [`realpath()`][crate::realpath()].
pub const MAX_SYMLINKS: u8 = 32;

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

    use crate::realpath::MAX_SYMLINKS;

    type SymlinkVisitor<'a> = dyn FnMut(&Path) -> Result<()> + 'a;

    /// Make `path` absolute and resolve its symlinks.
    /// Like Git's `strbuf_realpath_forgiving()`, allow missing components anywhere in the path,
    /// but propagate lookup errors other than [`io::ErrorKind::NotFound`].
    /// A `..` component at the filesystem root leaves the root unchanged.
    /// Windows invalid-name errors for virtual drive paths are treated as missing components.
    ///
    /// If `path` is relative, the current working directory is used to make it absolute. On Windows, drive-relative
    /// paths such as `C:repo` use the current directory on the specified drive.
    ///
    /// Path resolution does not read Git configuration or precompose Unicode. On macOS, the resolved path can
    /// contain decomposed names, such as `e` followed by a combining acute accent instead of `é`.
    /// If the repository enables `core.precomposeUnicode`, use `gix_utils::str::precompose_path` on the result
    /// before comparing it with paths Git has precomposed.
    // TODO: remove this invocation in favor of just `realpath` that also takes all opts, as repository has its own cwd attached
    //       probably include unicode precompisition as well while at it, and consider unifying the spelling in case-insensitive cases
    pub fn realpath(path: impl AsRef<Path>) -> Result<PathBuf> {
        let path = path.as_ref();
        let cwd = path
            .is_relative()
            .then(std::env::current_dir)
            .unwrap_or_else(|| Ok(PathBuf::default()))
            .or_error()?;
        realpath_opts(path, &cwd, MAX_SYMLINKS)
    }

    /// Like [`realpath()`], but with an explicit `cwd` and limit on the number of symlinks followed.
    ///
    /// `cwd` supplies the base for relative paths and should be absolute. On Windows, a drive-relative path uses
    /// `cwd` if its drive matches; otherwise Windows supplies that drive's current directory which queries
    /// the CWD from the operating system independently.
    /// A drive-less rooted path such as `\repo` uses the root of `cwd` on Windows.
    /// Virtual drive prefixes created with `subst`, such as `1:` or `ä:`, are recognized too.
    ///
    /// On Windows with [`MAX_SYMLINKS`], try native whole-path resolution first, as Git for Windows does.
    /// The native lookup can cancel parent components before following links and uses the operating system's link
    /// limit. The component walker uses `max_symlinks` when the native lookup fails or a custom limit is supplied.
    /// Native resolution preserves the verbatim namespace of the input or the base it uses.
    pub fn realpath_opts(path: &Path, cwd: &Path, max_symlinks: u8) -> Result<PathBuf> {
        resolve(path, cwd, max_symlinks, true, None)
    }

    /// Like [`realpath_opts()`], calling `visit_symlink` on each symlink before following its target.
    /// This uses the component walker on every platform so the visitor can see each link.
    pub fn realpath_opts_visit_symlinks(
        path: &Path,
        cwd: &Path,
        max_symlinks: u8,
        mut visit_symlink: impl FnMut(&Path) -> Result<()>,
    ) -> Result<PathBuf> {
        resolve(path, cwd, max_symlinks, true, Some(&mut visit_symlink))
    }

    /// Like [`realpath_opts()`], but allow only the final component to be missing, as in Git's `strbuf_realpath()`.
    /// When walking components, one followed by a separator, `.` or `..` is not final. As in Git, `.` and `..`
    /// themselves are handled lexically and don't require the preceding component to be a directory.
    /// For paths relative to a directory, `cwd` must be an existing, canonical directory.
    pub fn realpath_strict(path: &Path, cwd: &Path, max_symlinks: u8) -> Result<PathBuf> {
        resolve(path, cwd, max_symlinks, false, None)
    }

    fn resolve(
        path: &Path,
        cwd: &Path,
        max_symlinks: u8,
        allow_missing_parents: bool,
        mut visit_symlink: Option<&mut SymlinkVisitor<'_>>,
    ) -> Result<PathBuf> {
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
        fn try_windows_realpath(path: &Path, cwd: &Path) -> Option<PathBuf> {
            fn windows_absolute_for_lookup(path: &Path, cwd: &Path) -> Option<PathBuf> {
                let mut components = path.components();
                let absolute = match components.next() {
                    Some(Prefix(prefix)) if matches!(prefix.kind(), PathPrefix::Disk(_)) && !path.has_root() => {
                        Cow::Owned(windows_drive_base(prefix, cwd).ok()?.join(components.as_path()))
                    }
                    Some(Prefix(_)) => Cow::Borrowed(path),
                    _ if cwd.is_absolute()
                        && crate::windows_drive_prefix(path.as_os_str().as_encoded_bytes().as_bstr()).is_none() =>
                    {
                        Cow::Owned(cwd.join(path))
                    }
                    // The component walker recognizes virtual drives that Rust's path APIs do not.
                    _ => return None,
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
                    return path.canonicalize();
                }
                let resolved = dunce::canonicalize(path)?;
                // Keep ordinary UNC spelling when it addresses the same path. Some names require the
                // verbatim namespace, which the round trip preserves in that case.
                if let Some(suffix) = resolved.to_str().and_then(|path| path.strip_prefix(r"\\?\UNC\")) {
                    let unc = PathBuf::from(format!(r"\\{suffix}"));
                    if unc.canonicalize().is_ok_and(|canonical| canonical == resolved) {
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

        if path.as_os_str().is_empty() {
            bail!(validation("Empty is not a valid path"));
        }
        #[cfg(windows)]
        if visit_symlink.is_none()
            && max_symlinks == MAX_SYMLINKS
            && let Some(resolved) = try_windows_realpath(path, cwd)
        {
            return Ok(resolved);
        }
        let mut real_path = PathBuf::new();
        if path.is_relative() {
            real_path.push(cwd);
        }

        let mut num_symlinks = 0;
        let mut path_backing: PathBuf;
        let mut components = path.components();
        let mut trailing_separator_or_dot = !allow_missing_parents && has_trailing_separator_or_dot(path);
        #[cfg(windows)]
        let mut parent_is_file = false;
        #[cfg(windows)]
        const ERROR_INVALID_NAME: i32 = 123;
        #[cfg(windows)]
        let virtual_drive_root = {
            let path_bytes = path.as_os_str().as_encoded_bytes().as_bstr();
            if let Some(prefix) = crate::windows_drive_prefix(path_bytes)
                .filter(|_| !matches!(components.clone().next(), Some(Prefix(_))))
            {
                // Rust only recognizes ASCII letters as drives, whereas Git also accepts virtual drives.
                let mut root = crate::from_bstr(prefix)?.into_owned();
                root.as_mut_os_string().push("\\");
                real_path = if path_bytes.get(prefix.len()).is_some_and(|b| matches!(b, b'/' | b'\\')) {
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
            }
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
