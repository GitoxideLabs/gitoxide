use std::path::Path;

/// Credentials with a complete pair of authentication fields.
///
/// Username/password authentication and pre-encoded credentials are mutually exclusive.
/// Transports validate the field contents according to their protocol's requirements.
#[derive(PartialEq, Eq, Debug, Hash, Ord, PartialOrd, Clone)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Credentials {
    /// Authenticate with a username and password.
    UsernamePassword {
        /// The user's name.
        username: String,
        /// The user's password.
        password: String,
        /// An OAuth refresh token that may accompany the password. Treat it confidentially, just like the password.
        oauth_refresh_token: Option<String>,
    },
    /// Authenticate with a pre-encoded credential rather than a username and password.
    Encoded {
        /// The HTTP authentication scheme, such as `Bearer`.
        authtype: String,
        /// The secret, pre-encoded credential for `authtype`.
        credential: String,
        /// An OAuth refresh token that may accompany the credential. Treat it confidentially, just like the credential.
        oauth_refresh_token: Option<String>,
    },
}

/// Returns true if the given `path` is owned by the user who is executing the current process.
///
/// On Unix, when `root` checks a `path` owned by another user, it treats the path as owned if
/// `SUDO_UID` matches that user's ID.
///
/// On Windows, ownership requires a verified local volume. UNC paths are rejected before
/// accessing the file system. The home directory exception applies only on a local volume.
///
/// Note that this method is very specific to avoid having to deal with any operating system types.
pub fn is_path_owned_by_current_user(path: &Path) -> std::io::Result<bool> {
    impl_::is_path_owned_by_current_user(path)
}

/// Return whether `path` resolves to a regular file that the current user can execute.
///
/// Unix checks use `access(X_OK)` with the process's real user and group IDs, like Git's hook discovery.
/// Symlinks are followed. Windows and other platforms without Unix permission bits treat accessible regular files
/// as executable candidates. This does not inspect the executable format or interpreter.
/// Missing files, non-directories in the path, and permission denials return `false`; other I/O errors are returned.
/// The result is advisory: permissions or the file can change before execution, which must still handle errors.
pub fn is_path_executable_by_current_user(path: &Path) -> std::io::Result<bool> {
    use std::io::ErrorKind;
    match path.metadata() {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => return Ok(false),
        Err(err)
            if matches!(
                err.kind(),
                ErrorKind::NotFound | ErrorKind::NotADirectory | ErrorKind::PermissionDenied
            ) =>
        {
            return Ok(false);
        }
        Err(err) => return Err(err),
    }
    #[cfg(unix)]
    {
        use std::{ffi::CString, os::unix::ffi::OsStrExt};
        let path = CString::new(path.as_os_str().as_bytes())
            .map_err(|err| std::io::Error::new(ErrorKind::InvalidInput, err))?;
        // SAFETY: path is a valid, terminated C string, and access only inspects the named file.
        #[expect(unsafe_code)]
        let result = unsafe { libc::access(path.as_ptr(), libc::X_OK) };
        if result == 0 {
            return Ok(true);
        }
        let err = std::io::Error::last_os_error();
        match err.kind() {
            ErrorKind::NotFound | ErrorKind::NotADirectory | ErrorKind::PermissionDenied => Ok(false),
            _ => Err(err),
        }
    }
    #[cfg(not(unix))]
    Ok(true)
}

// Wasi doesn't have a concept of a user, so this is implicitly true.
#[cfg(target_os = "wasi")]
mod impl_ {
    pub fn is_path_owned_by_current_user(_path: &std::path::Path) -> std::io::Result<bool> {
        Ok(true)
    }
}

#[cfg(all(not(windows), not(target_os = "wasi")))]
mod impl_ {
    use std::path::Path;

    /// The user id of `root`, the only effective user id for which `SUDO_UID` is consulted.
    const ROOT_UID: u32 = 0;

    pub fn is_path_owned_by_current_user(path: &Path) -> std::io::Result<bool> {
        fn owner_from_path(path: &Path) -> std::io::Result<u32> {
            use std::os::unix::fs::MetadataExt;
            let meta = std::fs::symlink_metadata(path)?;
            Ok(meta.uid())
        }

        fn owner_of_current_process() -> std::io::Result<u32> {
            // SAFETY: there is no documented possibility for failure
            #[expect(unsafe_code)]
            let uid = unsafe { libc::geteuid() };
            Ok(uid)
        }

        let owner_of_path = owner_from_path(path)?;
        let owner_of_process = owner_of_current_process()?;
        Ok(is_owned_by(owner_of_path, owner_of_process, sudo_uid_from_env))
    }

    /// Return the user id in `SUDO_UID`, or `None` if it is unset, empty, or not a user id.
    fn sudo_uid_from_env() -> Option<u32> {
        std::env::var_os("SUDO_UID").and_then(|value| value.to_str().and_then(|value| value.parse().ok()))
    }

    /// Return whether the owner of a path, `owner_of_path`, may be considered the current user, where
    /// `euid` is the effective user id of this process and `sudo_uid` reads the user id from `SUDO_UID`.
    ///
    /// Like Git, this reads `SUDO_UID` only when root checks a path owned by another user, so root keeps
    /// access to the repository of the user who invoked `sudo`. `SUDO_UID` is an ordinary environment variable
    /// that any process can set, and for every other `euid` honoring it would let the environment alone turn a
    /// path owned by somebody else into an owned one.
    fn is_owned_by(owner_of_path: u32, euid: u32, sudo_uid: impl FnOnce() -> Option<u32>) -> bool {
        if euid != ROOT_UID {
            return owner_of_path == euid;
        }
        owner_of_path == ROOT_UID || sudo_uid() == Some(owner_of_path)
    }

    #[cfg(test)]
    mod tests {
        use super::{ROOT_UID, is_owned_by};

        const USER: u32 = 1000;
        const OTHER_USER: u32 = 1001;

        #[test]
        fn sudo_uid_is_read_only_for_root_checking_another_users_path() {
            let unexpected_lookup = || panic!("`SUDO_UID` is only needed when `root` checks another user's path");
            assert!(
                is_owned_by(USER, USER, unexpected_lookup),
                "a path owned by the effective user is owned by the current user"
            );
            assert!(
                !is_owned_by(OTHER_USER, USER, unexpected_lookup),
                "a path owned by another user is not owned by the current user"
            );
            assert!(
                is_owned_by(ROOT_UID, ROOT_UID, unexpected_lookup),
                "`root` owns the paths it owns itself"
            );

            assert!(
                is_owned_by(USER, ROOT_UID, || Some(USER)),
                "`root` also owns the path of the user who invoked `sudo`"
            );
            assert!(
                !is_owned_by(OTHER_USER, ROOT_UID, || Some(USER)),
                "`root` does not own a path of a user who did not invoke `sudo`"
            );
            assert!(
                !is_owned_by(USER, ROOT_UID, || None),
                "without `SUDO_UID` there is no user whose paths `root` could adopt"
            );
        }
    }
}

#[cfg(windows)]
mod impl_ {
    use std::{
        io, mem,
        mem::MaybeUninit,
        os::windows::{
            fs::OpenOptionsExt as _,
            io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle},
        },
        path::{Component, Path, Prefix},
        ptr,
    };

    macro_rules! error {
        ($msg:expr) => {{
            let inner = io::Error::last_os_error();
            error!(inner, $msg);
        }};
        ($inner:expr, $msg:expr) => {{
            return Err(io::Error::new($inner.kind(), format!("{}: {}", $msg, $inner)));
        }};
    }

    fn token_information(
        token: windows_sys::Win32::Foundation::HANDLE,
        class: i32,
        class_name: &'static str,
        subject: &'static str,
        path: &Path,
    ) -> io::Result<Vec<u8>> {
        use windows_sys::Win32::{
            Foundation::{ERROR_INSUFFICIENT_BUFFER, GetLastError},
            Security::GetTokenInformation,
        };

        #[expect(unsafe_code)]
        unsafe {
            let mut buffer_size = 36;
            let mut heap_buf = vec![0; 36];

            loop {
                if GetTokenInformation(
                    token,
                    class,
                    heap_buf.as_mut_ptr().cast(),
                    heap_buf.len() as _,
                    &mut buffer_size,
                ) != 0
                {
                    return Ok(heap_buf);
                }

                if GetLastError() != ERROR_INSUFFICIENT_BUFFER {
                    error!(format!(
                        "Couldn't acquire {class_name} for the {subject} while checking ownership of \"{}\"",
                        path.display()
                    ));
                }

                heap_buf.resize(buffer_size as _, 0);
            }
        }
    }

    /// Read a fixed-size token information record of type `T` with `GetTokenInformation`.
    ///
    /// Use this for token information classes whose result fits exactly into `T`.
    fn fixed_size_token_information<T: Copy>(
        token: windows_sys::Win32::Foundation::HANDLE,
        class: i32,
        class_name: &'static str,
        subject: &'static str,
        path: &Path,
    ) -> io::Result<T> {
        use windows_sys::Win32::Security::GetTokenInformation;

        #[expect(unsafe_code)]
        unsafe {
            let mut info = MaybeUninit::<T>::uninit();
            let mut returned_size = 0;
            if GetTokenInformation(
                token,
                class,
                info.as_mut_ptr().cast(),
                mem::size_of::<T>() as u32,
                &mut returned_size,
            ) == 0
            {
                error!(format!(
                    "Couldn't acquire {class_name} for the {subject} while checking ownership of \"{}\"",
                    path.display()
                ));
            }
            Ok(info.assume_init())
        }
    }

    fn is_unc_path(path: &Path) -> bool {
        let Some(Component::Prefix(prefix)) = path.components().next() else {
            return false;
        };
        match prefix.kind() {
            Prefix::UNC(..) | Prefix::VerbatimUNC(..) => true,
            // Win32 accepts the UNC namespace marker without regard to case.
            Prefix::Verbatim(name) => name.as_encoded_bytes().eq_ignore_ascii_case(b"UNC"),
            _ => false,
        }
    }

    pub fn is_path_owned_by_current_user(path: &Path) -> io::Result<bool> {
        use windows_sys::Win32::{
            Foundation::ERROR_INVALID_FUNCTION,
            Storage::FileSystem::{
                FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_NAME_OPENED, GetFinalPathNameByHandleW,
                READ_CONTROL, VOLUME_NAME_GUID,
            },
        };

        if is_unc_path(path) {
            return Ok(false);
        }
        if !path.exists() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("\"{}\" does not exist.", path.display()),
            ));
        }

        // Let Rust normalize the path, including extended-length paths, and inspect the final link itself.
        let file = match std::fs::OpenOptions::new()
            .access_mode(READ_CONTROL)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
        {
            Ok(file) => file,
            Err(err) if err.raw_os_error() == Some(ERROR_INVALID_FUNCTION as _) => return Ok(false),
            Err(err) => error!(
                err,
                format!("Couldn't open path \"{}\" to check ownership", path.display())
            ),
        };
        // Windows provides volume GUID paths only for mounted local volumes. Check the same handle
        // used for ownership so that mapped drives and aliases cannot hide a remote volume.
        // The required buffer size is enough to establish that a volume GUID path exists.
        let mut buffer = [0u16; 1];
        #[expect(unsafe_code)]
        // SAFETY: `file` owns the live handle, and the buffer holds one writable UTF-16 code unit.
        let has_local_volume = unsafe {
            GetFinalPathNameByHandleW(
                file.as_raw_handle(),
                buffer.as_mut_ptr(),
                1,
                FILE_NAME_OPENED | VOLUME_NAME_GUID,
            ) != 0
        };
        if !has_local_volume {
            return Ok(false);
        }

        let ownership = is_path_owned_by_current_token(path, &file);
        if matches!(ownership, Ok(true)) {
            return ownership;
        }

        // Home may be owned by someone else but is considered de-facto owned by the user.
        // Resolve aliases only as a fallback, avoiding a component-by-component filesystem scan
        // for the usual case of paths already owned by the current token.
        if let Some(home) = gix_path::env::home_dir()
            && let Ok(cwd) = path.is_relative().then(std::env::current_dir).transpose()
            && gix_path::realpath::Options::default()
                .resolve_relative(path, cwd.as_deref())
                .is_ok_and(|resolved| resolved == home)
        {
            return Ok(true);
        }
        ownership
    }

    fn is_path_owned_by_current_token(path: &Path, file: &std::fs::File) -> io::Result<bool> {
        use windows_sys::Win32::{
            Foundation::{ERROR_INVALID_FUNCTION, ERROR_SUCCESS, LocalFree},
            Security::{
                Authorization::{GetSecurityInfo, SE_FILE_OBJECT},
                CheckTokenMembership, EqualSid, IsWellKnownSid, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
                TOKEN_ELEVATION_TYPE, TOKEN_LINKED_TOKEN, TOKEN_QUERY, TOKEN_USER, TokenElevationType,
                TokenElevationTypeLimited, TokenLinkedToken, TokenUser, WinBuiltinAdministratorsSid,
            },
            System::Threading::{GetCurrentProcess, GetCurrentThread, OpenProcessToken, OpenThreadToken},
        };

        #[expect(unsafe_code)]
        unsafe {
            let (folder_owner, descriptor) = {
                let mut folder_owner = MaybeUninit::uninit();
                let mut pdescriptor = MaybeUninit::uninit();
                let result = GetSecurityInfo(
                    file.as_raw_handle(),
                    SE_FILE_OBJECT,
                    OWNER_SECURITY_INFORMATION,
                    folder_owner.as_mut_ptr(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    pdescriptor.as_mut_ptr(),
                );

                if result != ERROR_SUCCESS {
                    if result == ERROR_INVALID_FUNCTION {
                        // We cannot obtain security information, so we default to reduced trust
                        // (false) rather than failing completely.
                        return Ok(false);
                    }
                    let inner = io::Error::from_raw_os_error(result as _);
                    error!(
                        inner,
                        format!("Couldn't get security information for path \"{}\"", path.display())
                    );
                }

                (folder_owner.assume_init(), pdescriptor.assume_init())
            };

            struct Descriptor(PSECURITY_DESCRIPTOR);

            impl Drop for Descriptor {
                fn drop(&mut self) {
                    #[expect(unsafe_code)]
                    // SAFETY: syscall only invoked if we have a valid descriptor
                    unsafe {
                        LocalFree(self.0.cast());
                    }
                }
            }

            let _descriptor = Descriptor(descriptor);

            let token = {
                let mut token = MaybeUninit::uninit();

                // Use the current thread token if possible, otherwise open the process token
                if OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, 1, token.as_mut_ptr()) == 0
                    && OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, token.as_mut_ptr()) == 0
                {
                    error!(format!(
                        "Couldn't acquire a thread or process token while checking ownership of \"{}\"",
                        path.display()
                    ));
                }
                token.assume_init()
            };

            let _owned_token = OwnedHandle::from_raw_handle(token.cast());

            let user_info_buf = token_information(token, TokenUser, "TokenUser", "current token", path)?;
            let token_user_info = ptr::read_unaligned(user_info_buf.as_ptr().cast::<TOKEN_USER>());
            let token_user = token_user_info.User.Sid;

            if EqualSid(folder_owner, token_user) != 0 {
                return Ok(true);
            }

            // Admin-group owned folders are considered owned by the current user, if they are in the admin group.
            if IsWellKnownSid(folder_owner, WinBuiltinAdministratorsSid) == 0 {
                return Ok(false);
            }

            let mut is_member = 0;
            if CheckTokenMembership(std::ptr::null_mut(), folder_owner, &mut is_member) == 0 {
                error!(format!(
                    "Couldn't check whether the current token is in the Administrators group while checking ownership of \"{}\"",
                    path.display()
                ));
            }

            if is_member != 0 {
                return Ok(true);
            }

            let elevation_type = fixed_size_token_information::<TOKEN_ELEVATION_TYPE>(
                token,
                TokenElevationType,
                "TokenElevationType",
                "current token",
                path,
            )?;
            if elevation_type != TokenElevationTypeLimited {
                return Ok(false);
            }

            let linked_token_info = fixed_size_token_information::<TOKEN_LINKED_TOKEN>(
                token,
                TokenLinkedToken,
                "TokenLinkedToken",
                "limited current token",
                path,
            )?;
            let linked_token = linked_token_info.LinkedToken;
            let linked_token = OwnedHandle::from_raw_handle(linked_token.cast());

            let mut is_member = 0;
            if CheckTokenMembership(linked_token.as_raw_handle(), folder_owner, &mut is_member) == 0 {
                error!(format!(
                    "Couldn't check whether the linked elevated token is in the Administrators group while checking ownership of \"{}\"",
                    path.display()
                ));
            }

            Ok(is_member != 0)
        }
    }

    #[cfg(test)]
    mod tests {
        use std::path::Path;

        use super::is_unc_path;

        #[test]
        fn unc_paths_are_recognized_without_accessing_the_filesystem() {
            for path in [
                r"\\server\share\repo",
                "//server/share/repo",
                r"\\?\UNC\server\share\repo",
                r"\\?\unc\server\share\repo",
            ] {
                assert!(is_unc_path(Path::new(path)), "recognize UNC path {path:?}");
            }
            for path in [r"C:\repo", r"\\?\C:\repo", r"relative\repo"] {
                assert!(!is_unc_path(Path::new(path)), "preserve local path spelling {path:?}");
            }
        }
    }
}
