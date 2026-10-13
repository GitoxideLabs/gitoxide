use gix_error::Result;
use std::{borrow::Cow, path::PathBuf};

use bstr::{BStr, BString, ByteSlice};
use gix_error::{ErrorExt, OptionExt, ResultExt, ensure, message, not_found, validation};

use crate::Path;

/// Types and functions used when expanding Git configuration paths.
pub mod interpolate {
    use std::path::PathBuf;

    /// Options for interpolating paths with [`Path::interpolate()`][crate::Path::interpolate()].
    #[derive(Clone, Copy)]
    pub struct Context<'a> {
        /// The location where gitoxide or git is installed. If `None`, `%(prefix)` in paths will cause an error.
        pub git_install_dir: Option<&'a std::path::Path>,
        /// The home directory of the current user. If `None`, `~/` in paths will cause an error.
        pub home_dir: Option<&'a std::path::Path>,
        /// A function returning the home directory of a given user.
        /// If `None`, `~name` or `~name/` in paths will cause an error.
        pub home_for_user: Option<fn(&str) -> Option<PathBuf>>,
    }

    impl Default for Context<'_> {
        fn default() -> Self {
            Context {
                git_install_dir: None,
                home_dir: None,
                home_for_user: Some(home_for_user),
            }
        }
    }

    /// Obtain the home directory for the given user `name` or return `None` if the user wasn't found,
    /// the lookup exceeded the buffer limit, or any other error occurred.
    /// It can be used as `home_for_user` parameter in [`Path::interpolate()`][crate::Path::interpolate()].
    /// Returns `None` on Windows, Android, and WebAssembly targets other than Emscripten.
    #[cfg_attr(windows, allow(unused_variables))]
    #[cfg_attr(all(target_family = "wasm", not(target_os = "emscripten")), allow(unused_variables))]
    pub fn home_for_user(name: &str) -> Option<PathBuf> {
        #[cfg(not(any(
            target_os = "android",
            target_os = "windows",
            all(target_family = "wasm", not(target_os = "emscripten"))
        )))]
        {
            const MAX_BUF_LEN: usize = 1024 * 1024;
            let cname = std::ffi::CString::new(name).ok()?;
            // `getpwnam_r` writes into buffers of ours: `getpwnam` returns a pointer into a buffer every
            // caller shares, which another thread's lookup can overwrite, or on musl free, while we read it.
            // Redox's relibc returns -1 instead of ERANGE for short buffers. Start at the cap
            // there so we don't need to inspect errno to decide whether to retry.
            let initial_buf_len = if cfg!(target_os = "redox") { MAX_BUF_LEN } else { 1024 };
            let mut buf = vec![0 as libc::c_char; initial_buf_len];
            loop {
                // SAFETY: `passwd` is plain old data, for which all zeroes is a valid value.
                #[expect(unsafe_code)]
                let mut pwd: libc::passwd = unsafe { std::mem::zeroed() };
                let mut result: *mut libc::passwd = std::ptr::null_mut();
                // SAFETY: `cname` is NUL-terminated, and `pwd`, `buf` (of `buf.len()` bytes) and `result`
                //         are valid for writes for the duration of the call.
                #[expect(unsafe_code)]
                let rc =
                    unsafe { libc::getpwnam_r(cname.as_ptr(), &mut pwd, buf.as_mut_ptr(), buf.len(), &mut result) };
                if rc == libc::ERANGE {
                    // Some backends, such as OpenBSD NIS, return `ERANGE` for invalid account data
                    // regardless of buffer size.
                    let len = buf.len().checked_mul(2)?;
                    if len > MAX_BUF_LEN {
                        return None;
                    }
                    buf.try_reserve_exact(len - buf.len()).ok()?;
                    buf.resize(len, 0);
                    continue;
                }
                if rc != 0 || result.is_null() {
                    return None;
                }
                use std::os::unix::ffi::OsStrExt;
                // SAFETY: on success, `pw_dir` points to a NUL-terminated string within `buf`, which outlives it.
                #[expect(unsafe_code)]
                let cstr = unsafe { std::ffi::CStr::from_ptr(pwd.pw_dir) };
                return Some(std::ffi::OsStr::from_bytes(cstr.to_bytes()).into());
            }
        }
        #[cfg(any(
            target_os = "android",
            target_os = "windows",
            all(target_family = "wasm", not(target_os = "emscripten"))
        ))]
        {
            None
        }
    }
}

impl std::ops::Deref for Path {
    type Target = BStr;

    fn deref(&self) -> &Self::Target {
        self.value.as_bstr()
    }
}

impl AsRef<[u8]> for Path {
    fn as_ref(&self) -> &[u8] {
        self.value.as_ref()
    }
}

impl AsRef<BStr> for Path {
    fn as_ref(&self) -> &BStr {
        self.value.as_bstr()
    }
}

impl From<BString> for Path {
    fn from(mut value: BString) -> Self {
        /// The prefix used to mark a path as optional in Git configuration files.
        const OPTIONAL_PREFIX: &[u8] = b":(optional)";

        if value.starts_with(OPTIONAL_PREFIX) {
            value.drain(..OPTIONAL_PREFIX.len());
            Path {
                value,
                is_optional: true,
            }
        } else {
            Path {
                value,
                is_optional: false,
            }
        }
    }
}

impl From<Cow<'_, BStr>> for Path {
    fn from(value: Cow<'_, BStr>) -> Self {
        Path::from(value.into_owned())
    }
}

impl From<&BStr> for Path {
    fn from(value: &BStr) -> Self {
        Path::from(value.to_owned())
    }
}

impl From<&str> for Path {
    fn from(value: &str) -> Self {
        Path::from(BString::from(value))
    }
}

impl Path {
    /// Interpolates this path into a path usable on the file system.
    ///
    /// If this path starts with `~/` or `~` or `~user` or `%(prefix)/`
    ///  - `~` or `~/` is expanded to the value of `home_dir`. The caller can use the [dirs](https://crates.io/crates/dirs) crate to obtain it.
    ///    If it is required but not set, an error is produced.
    ///  - `~user` or `~user/` to the specified user’s home directory, e.g `~alice` might get expanded to `/home/alice` on linux, but requires
    ///    the `home_for_user` function to be provided.
    ///  - `%(prefix)/` is expanded to the location where `gitoxide` is installed.
    ///    This location is not known at compile time and therefore need to be
    ///    optionally provided by the caller through `git_install_dir`.
    ///
    /// Any other, non-empty path value is returned unchanged and error is returned in case of an empty path value or if the required
    /// input wasn't provided.
    /// UTF-8 conversion failures include the invalid path or username bytes as `input`
    /// [metadata](gix_error::Error::metadata()).
    pub fn interpolate(
        self,
        interpolate::Context {
            git_install_dir,
            home_dir,
            home_for_user,
        }: interpolate::Context<'_>,
    ) -> Result<PathBuf> {
        ensure!(!self.is_empty(), not_found("path is missing"));

        const PREFIX: &[u8] = b"%(prefix)/";
        if self.starts_with(PREFIX) {
            let git_install_dir = git_install_dir.ok_or_raise(|| not_found("git install dir is missing"))?;
            let (_prefix, path_without_trailing_slash) = self.split_at(PREFIX.len());
            let path_without_trailing_slash = gix_path::from_bstring(path_without_trailing_slash).or_raise(|| {
                validation("Ill-formed UTF-8 in path past %(prefix)").with_input(path_without_trailing_slash)
            })?;
            Ok(git_install_dir.join(path_without_trailing_slash))
        } else if let Some(val) = self.strip_prefix(b"~") {
            let (username, path) = match val.split_once_str(b"/") {
                Some((username, path)) => (username, Some(path)),
                None => (val, None),
            };
            let (mut home, what) = if username.is_empty() {
                (
                    home_dir.ok_or_raise(|| not_found("home dir is missing"))?.to_path_buf(),
                    "path past ~/",
                )
            } else {
                (
                    Self::home_for_username(
                        username,
                        home_for_user.ok_or_raise(|| not_found("home for user lookup is missing"))?,
                    )?,
                    "path past ~user/",
                )
            };
            if let Some(path) = path {
                home.push(
                    gix_path::from_byte_slice(path)
                        .or_raise(|| validation(format!("Ill-formed UTF-8 in {what}")).with_input(path))?,
                );
            }
            Ok(home)
        } else {
            Ok(gix_path::from_bstr(self.value.as_bstr())?.into_owned())
        }
    }

    /// Interpolate this path, omitting it if it is optional and its target does not exist.
    ///
    /// Optional paths are inspected after [`interpolate()`][Self::interpolate()], following symlinks.
    /// Relative paths are inspected from the process's current directory and remain relative in the result.
    /// Required paths are returned without inspecting the filesystem. Empty paths are accepted here,
    /// unlike by [`interpolate()`][Self::interpolate()], and are omitted only when optional.
    ///
    /// Only missing targets are omitted. Other filesystem failures retain their [`std::io::Error`]
    /// as a cause, while interpolation errors are propagated unchanged.
    pub fn resolve(self, context: interpolate::Context<'_>) -> Result<Option<PathBuf>> {
        if self.is_empty() {
            return Ok((!self.is_optional).then(PathBuf::new));
        }
        let is_optional = self.is_optional;
        let path = self.interpolate(context)?;
        if is_optional {
            match path.metadata() {
                Ok(_) => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(err) => {
                    return Err(err.and_raise(message!(
                        "Could not inspect optional configuration path '{}'",
                        path.display()
                    )));
                }
            }
        }
        Ok(Some(path))
    }

    fn home_for_username(username: &[u8], home_for_user: fn(&str) -> Option<PathBuf>) -> Result<PathBuf> {
        let username = std::str::from_utf8(username)
            .or_raise(|| validation("Ill-formed UTF-8 in username").with_input(username))?;
        home_for_user(username).ok_or_raise(|| not_found("pwd user info is missing"))
    }
}
