/// The default amount of symlinks we may follow when resolving a path in [`realpath()`][crate::realpath()].
pub const MAX_SYMLINKS: u8 = 32;

pub(crate) mod function {
    #[cfg(windows)]
    use bstr::ByteSlice;
    use gix_error::{Result, ResultExt, bail, validation};
    use std::io;
    #[cfg(windows)]
    use std::path::Prefix as PathPrefix;
    use std::path::{
        Component::{CurDir, Normal, ParentDir, Prefix, RootDir},
        Path, PathBuf,
    };
    #[cfg(windows)]
    use std::{
        ffi::OsString,
        os::windows::ffi::{OsStrExt, OsStringExt},
    };

    use crate::realpath::MAX_SYMLINKS;

    /// Check each component of `path` and see if it is a symlink. If so, resolve it.
    /// Like Git's `strbuf_realpath_forgiving()`, allow missing components anywhere in the path,
    /// but propagate lookup errors other than [`io::ErrorKind::NotFound`].
    /// Windows invalid-name errors for virtual drive paths are treated as missing components.
    ///
    /// If `path` is relative, the current working directory is used to make it absolute. On Windows, drive-relative
    /// paths such as `C:repo` use the current directory on the specified drive.
    /// Note that the returned path will be verbatim, and repositories with `core.precomposeUnicode`
    /// set will probably want to precompose the paths unicode.
    pub fn realpath(path: impl AsRef<Path>) -> Result<PathBuf> {
        let path = path.as_ref();
        let cwd = path
            .is_relative()
            .then(std::env::current_dir)
            .unwrap_or_else(|| Ok(PathBuf::default()))
            .or_error()?;
        realpath_opts(path, &cwd, MAX_SYMLINKS)
    }

    /// The same as [`realpath()`], but allow to configure `max_symlinks` to configure how many symbolic links we are going to follow.
    /// This serves to avoid running into cycles or doing unreasonable amounts of work.
    ///
    /// `cwd` supplies the base for relative paths and should be absolute. On Windows, a drive-relative path uses
    /// `cwd` if its drive matches; otherwise Windows supplies that drive's current directory which queries
    /// the CWD from the operating system independently.
    /// Virtual drive prefixes created with `subst`, such as `1:` or `ä:`, are recognized too.
    pub fn realpath_opts(path: &Path, cwd: &Path, max_symlinks: u8) -> Result<PathBuf> {
        resolve(path, cwd, max_symlinks, true)
    }

    /// Like [`realpath_opts()`], but allow only the final component to be missing, as in Git's `strbuf_realpath()`.
    /// A component followed by a separator, `.` or `..` is not final. As in Git, `.` and `..` themselves
    /// are handled lexically and don't require the preceding component to be a directory.
    /// For paths relative to a directory, `cwd` must be an existing, canonical directory.
    pub fn realpath_strict(path: &Path, cwd: &Path, max_symlinks: u8) -> Result<PathBuf> {
        resolve(path, cwd, max_symlinks, false)
    }

    fn resolve(path: &Path, cwd: &Path, max_symlinks: u8, allow_missing_parents: bool) -> Result<PathBuf> {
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
        if path.as_os_str().is_empty() {
            bail!(validation("Empty is not a valid path"));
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
                    // For input `C:repo`, match bases like `C:\work` and `\\?\C:\work`, but not
                    // `D:\work` or `\\server\share\work`. This compares only the drive; a base like
                    // `C:work` also matches, so absolute-path validation follows below.
                    let same_drive = matches!(real_path.components().next(), Some(Prefix(base))
                        if matches!(base.kind(), PathPrefix::Disk(drive) | PathPrefix::VerbatimDisk(drive)
                            if prefix.kind() == PathPrefix::Disk(drive)));
                    if !same_drive || !real_path.is_absolute() {
                        // Resolve only the drive, preserving subsequent `..` for symlink resolution.
                        real_path = std::path::absolute(prefix.as_os_str()).or_error()?;
                    }
                }
                part @ (RootDir | Prefix(_)) => real_path.push(part),
                CurDir => {}
                ParentDir => {
                    #[cfg(windows)]
                    let at_virtual_root = virtual_drive_root.as_ref() == Some(&real_path);
                    #[cfg(not(windows))]
                    let at_virtual_root = false;
                    if at_virtual_root || !real_path.pop() {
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
