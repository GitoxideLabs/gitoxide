use std::{
    cell::UnsafeCell,
    collections::BTreeSet,
    ffi::{OsString, c_void},
    fs::File,
    io,
    mem::size_of,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
};

use windows_sys::Win32::{
    Foundation::{
        ERROR_CALL_NOT_IMPLEMENTED, ERROR_INVALID_FUNCTION, ERROR_INVALID_LEVEL, ERROR_INVALID_PARAMETER,
        ERROR_IO_PENDING, ERROR_NOT_FOUND, ERROR_NOT_SUPPORTED, HANDLE, INVALID_HANDLE_VALUE,
    },
    Globalization::{CSTR_EQUAL, CompareStringOrdinal},
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, CreateFileW, FILE_CASE_SENSITIVE_INFO, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OVERLAPPED, FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE_ATTRIBUTES, FILE_NOTIFY_CHANGE_CREATION,
        FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE,
        FILE_NOTIFY_CHANGE_SECURITY, FILE_NOTIFY_CHANGE_SIZE, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
        FILE_SHARE_WRITE, FileCaseSensitiveInfo, GetFileInformationByHandle, GetFileInformationByHandleEx,
        OPEN_EXISTING, ReadDirectoryChangesW, ReadDirectoryNotifyFullInformation,
    },
    System::{
        IO::{CancelIoEx, CreateIoCompletionPort, LPOVERLAPPED_COMPLETION_ROUTINE, OVERLAPPED},
        LibraryLoader::{GetModuleHandleA, GetProcAddress},
        SystemServices::FILE_CS_FLAG_CASE_SENSITIVE_DIR,
    },
};

use super::decode;
use crate::{Event, EventKind, EventScope, PathKind};

// Network directory notifications reject buffers larger than 64 KiB. u32 provides DWORD alignment.
const BUFFER_WORDS: usize = 16 * 1024;
const FILTER: u32 = FILE_NOTIFY_CHANGE_FILE_NAME
    | FILE_NOTIFY_CHANGE_DIR_NAME
    | FILE_NOTIFY_CHANGE_ATTRIBUTES
    | FILE_NOTIFY_CHANGE_SIZE
    | FILE_NOTIFY_CHANGE_LAST_WRITE
    | FILE_NOTIFY_CHANGE_CREATION
    | FILE_NOTIFY_CHANGE_SECURITY;

type ReadDirectoryChangesEx = unsafe extern "system" fn(
    HANDLE,
    *mut c_void,
    u32,
    i32,
    u32,
    *mut u32,
    *mut OVERLAPPED,
    LPOVERLAPPED_COMPLETION_ROUTINE,
    i32,
) -> i32;

fn read_directory_changes_ex() -> Option<ReadDirectoryChangesEx> {
    // SAFETY: Kernel32 is loaded for the lifetime of this process. Both names are
    // NUL-terminated and the function type matches the documented system ABI.
    unsafe {
        let module = GetModuleHandleA(c"kernel32.dll".as_ptr().cast());
        if module.is_null() {
            return None;
        }
        let proc = GetProcAddress(module, c"ReadDirectoryChangesExW".as_ptr().cast())?;
        Some(std::mem::transmute::<
            unsafe extern "system" fn() -> isize,
            ReadDirectoryChangesEx,
        >(proc))
    }
}

pub(super) struct Read {
    pub(super) path: PathBuf,
    scope: super::Scope,
    file: File,
    identity: (u32, u32, u32),
    case_sensitive: bool,
    children: BTreeSet<OsString>,
    // The kernel mutates these allocations while the worker inspects the remaining fields.
    buffer: Box<UnsafeCell<[u32; BUFFER_WORDS]>>,
    overlapped: Box<UnsafeCell<OVERLAPPED>>,
    full: Option<ReadDirectoryChangesEx>,
    pending: bool,
}

impl Read {
    pub(super) fn new(port: &OwnedHandle, key: usize, path: &Path, scope: super::Scope) -> io::Result<Self> {
        let file = open(path, true)?;
        let identity = identity(&file)?;
        let case_sensitive = case_sensitive(&file)?;
        // SAFETY: Both handles are live, and the nonzero key uniquely identifies this read's lifetime.
        if unsafe { CreateIoCompletionPort(file.as_raw_handle(), port.as_raw_handle(), key, 0) }.is_null() {
            return Err(io::Error::last_os_error());
        }
        let out = Self {
            path: path.to_owned(),
            scope,
            file,
            identity,
            case_sensitive,
            children: BTreeSet::new(),
            buffer: Box::new(UnsafeCell::new([0; BUFFER_WORDS])),
            overlapped: Box::new(UnsafeCell::new(OVERLAPPED::default())),
            full: read_directory_changes_ex(),
            pending: false,
        };
        out.check_root()?;
        Ok(out)
    }

    pub(super) fn start(&mut self) -> io::Result<()> {
        if self.pending {
            return Err(io::Error::other("a directory notification read is already pending"));
        }
        loop {
            let file = self.file.as_raw_handle();
            let buffer = self.buffer.get().cast();
            let size = size_of::<[u32; BUFFER_WORDS]>() as u32;
            let recursive = self.scope.recursive.into();
            let overlapped = self.overlapped.get();
            // SAFETY: No read is pending. Both boxed allocations remain at fixed addresses until
            // Streams dequeues the completion, including after cancellation. UnsafeCell permits the
            // kernel's writes while the worker reads unrelated fields through shared references.
            let success = unsafe {
                overlapped.write(OVERLAPPED::default());
                match self.full {
                    Some(read) => read(
                        file,
                        buffer,
                        size,
                        recursive,
                        FILTER,
                        std::ptr::null_mut(),
                        overlapped,
                        None,
                        ReadDirectoryNotifyFullInformation,
                    ),
                    None => ReadDirectoryChangesW(
                        file,
                        buffer,
                        size,
                        recursive,
                        FILTER,
                        std::ptr::null_mut(),
                        overlapped,
                        None,
                    ),
                }
            } != 0;
            if !success {
                let error = io::Error::last_os_error();
                if self.fallback(&error) {
                    continue;
                }
                if error.raw_os_error() != Some(ERROR_IO_PENDING as i32) {
                    return Err(error);
                }
            }
            self.pending = true;
            return Ok(());
        }
    }

    // Older kernels may export ExW but reject the full information class. Support
    // also varies by filesystem, so only downgrade this handle, at most once.
    pub(super) fn fallback(&mut self, error: &io::Error) -> bool {
        matches!(
            error.raw_os_error().map(|code| code as u32),
            Some(
                ERROR_INVALID_FUNCTION
                    | ERROR_INVALID_LEVEL
                    | ERROR_INVALID_PARAMETER
                    | ERROR_NOT_SUPPORTED
                    | ERROR_CALL_NOT_IMPLEMENTED
            )
        ) && self.full.take().is_some()
    }

    pub(super) fn complete(&mut self) {
        self.pending = false;
    }

    pub(super) fn is_pending(&self) -> bool {
        self.pending
    }

    pub(super) fn cancel(&self) -> io::Result<()> {
        if self.pending {
            // SAFETY: The file and status block stay alive until Streams dequeues the completion.
            // Cancellation only requests completion; it never releases the kernel's pointers.
            if unsafe { CancelIoEx(self.file.as_raw_handle(), self.overlapped.get()) } == 0 {
                let error = io::Error::last_os_error();
                if error.raw_os_error() != Some(ERROR_NOT_FOUND as i32) {
                    return Err(error);
                }
            }
        }
        Ok(())
    }

    // Remember only immediate directory names. A later removal may arrive after the
    // name can no longer be expanded. Enumerate after arming so changes race neither
    // the initial baseline nor the name cache. Missing entries merely make events less precise.
    pub(super) fn remember_children(&mut self) {
        self.children.clear();
        if self.scope.directory
            && let Ok(entries) = std::fs::read_dir(&self.path)
        {
            self.children = entries
                .flatten()
                .filter_map(|entry| {
                    entry
                        .file_type()
                        .is_ok_and(|kind| kind.is_dir())
                        .then(|| entry.file_name())
                })
                .collect();
        }
    }

    pub(super) fn events(&mut self, bytes: u32) -> io::Result<Vec<Event>> {
        if self.pending {
            return Err(io::Error::other("a directory notification read is still pending"));
        }
        if bytes == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "directory notification buffer overflow",
            ));
        }
        if bytes as usize > size_of::<[u32; BUFFER_WORDS]>() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                gix_error::corruption("directory notification byte count exceeds its buffer"),
            ));
        }
        // SAFETY: The completed read no longer accesses this initialized allocation; the byte
        // count has been bounded by its size. Decoding copies all paths before the next native read.
        let buffer = unsafe { std::slice::from_raw_parts(self.buffer.get().cast::<u8>(), bytes as usize) };
        let records = decode::records(&self.path, buffer, self.full.is_some())?;
        self.resolve(records)
    }

    fn resolve(&mut self, records: Vec<decode::Record>) -> io::Result<Vec<Event>> {
        let mut events = Vec::with_capacity(records.len());
        let mut refresh_names = false;
        for decode::Record {
            path,
            kind,
            name,
            departed,
            mut path_kind,
        } in records
        {
            let (resolved, widened) = decode::long_path_or_parent(&path, &self.path, name, departed, &self.children)?;
            if widened {
                // An unresolved alias might have retired a cached long name.
                // Don't use stale evidence for later records in this buffer.
                if resolved == self.path && self.scope.directory {
                    self.children.clear();
                    refresh_names = true;
                }
                if self.scope.directory || resolved == self.path {
                    events.push(super::directory_event(resolved, EventKind::Modify));
                }
                continue;
            }
            // Widened parent invalidations above must reach file watches too: the
            // unresolved name may have been an alias of the watched file itself.
            if !self.scope.directory && !self.accepts_file(&resolved) {
                continue;
            }
            if self.scope.directory && path.parent() == Some(&self.path) {
                if departed
                    && let Some(name) = path.file_name()
                    && self.children.remove(name)
                {
                    path_kind = PathKind::Directory;
                }
                if !departed
                    && matches!(kind, EventKind::Create | EventKind::Rename)
                    && resolved.symlink_metadata().is_ok_and(|metadata| metadata.is_dir())
                    && let Some(name) = resolved.file_name()
                {
                    self.children.insert(name.to_owned());
                }
            }
            events.push(Event {
                paths: vec![resolved],
                kind,
                path_kind,
                // Changes to children also update the directory's own metadata.
                // The read reports affected children separately.
                scope: if kind == EventKind::Modify {
                    EventScope::Entry
                } else {
                    EventScope::Subtree
                },
            });
        }
        if refresh_names {
            self.remember_children();
        }
        Ok(events)
    }

    fn accepts_file(&self, path: &Path) -> bool {
        self.scope.files.iter().any(|file| {
            if self.case_sensitive {
                return file == path;
            }
            let file: Vec<_> = file.as_os_str().encode_wide().collect();
            let path: Vec<_> = path.as_os_str().encode_wide().collect();
            // SAFETY: These UTF-16 slices are live and Windows paths fit in i32 lengths. Ordinal
            // comparison follows Windows casing without lossy Unicode conversion or locale rules.
            unsafe {
                CompareStringOrdinal(file.as_ptr(), file.len() as i32, path.as_ptr(), path.len() as i32, 1)
                    == CSTR_EQUAL
            }
        })
    }

    pub(super) fn check_root(&self) -> io::Result<()> {
        if identity(&open(&self.path, false)?)? != self.identity {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                gix_error::conflict("watched directory was replaced"),
            ));
        }
        Ok(())
    }
}

fn open(path: &Path, notifications: bool) -> io::Result<File> {
    let path: Vec<_> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: The canonical path is NUL-terminated, and the returned handle is not inherited.
    let handle = unsafe {
        CreateFileW(
            path.as_ptr(),
            FILE_READ_ATTRIBUTES | if notifications { FILE_LIST_DIRECTORY } else { 0 },
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | if notifications { FILE_FLAG_OVERLAPPED } else { 0 },
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: CreateFileW transferred ownership of this unique handle.
    Ok(unsafe { File::from_raw_handle(handle) })
}

fn identity(file: &File) -> io::Result<(u32, u32, u32)> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: The handle and output structure remain valid for the synchronous query.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((info.dwVolumeSerialNumber, info.nFileIndexHigh, info.nFileIndexLow))
}

fn case_sensitive(file: &File) -> io::Result<bool> {
    let mut info = FILE_CASE_SENSITIVE_INFO::default();
    // SAFETY: The information class matches the output structure and its size.
    if unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileCaseSensitiveInfo,
            (&raw mut info).cast(),
            size_of::<FILE_CASE_SENSITIVE_INFO>() as u32,
        )
    } == 0
    {
        let error = io::Error::last_os_error();
        return match error.raw_os_error().map(|code| code as u32) {
            Some(code) if code == ERROR_INVALID_PARAMETER || code == ERROR_NOT_SUPPORTED => Ok(false),
            _ => Err(error),
        };
    }
    Ok(info.Flags & FILE_CS_FLAG_CASE_SENSITIVE_DIR != 0)
}

#[cfg(test)]
mod tests {
    use super::{
        super::{Scope, directory_event, tests::backend},
        *,
    };
    use decode::{Name, Record};

    fn record(path: &Path, kind: EventKind, name: Name) -> Record {
        Record {
            path: path.to_owned(),
            kind,
            name,
            departed: matches!(kind, EventKind::Remove | EventKind::Rename),
            path_kind: PathKind::Any,
        }
    }

    #[test]
    fn live_modifications_report_only_ordinary_directories() -> gix_error::TestResult {
        use super::super::{Watch, collect_ready, tests::streams};
        use std::{
            os::windows::fs::{OpenOptionsExt, symlink_dir},
            time::{Duration, SystemTime},
        };
        use windows_sys::Win32::{
            Foundation::ERROR_PRIVILEGE_NOT_HELD,
            Storage::FileSystem::{FILE_FLAG_OPEN_REPARSE_POINT, FILE_WRITE_ATTRIBUTES},
        };

        let directory = tempfile::tempdir()?;
        let root = directory.path().canonicalize()?;
        let nested = root.join("directory");
        let file = root.join("file");
        let link = root.join("link");
        std::fs::create_dir(&nested)?;
        std::fs::write(&file, "baseline")?;
        let mut entries = vec![(&nested, true), (&file, false)];
        match symlink_dir(&nested, &link) {
            Ok(()) => entries.push((&link, false)),
            Err(err)
                if err.raw_os_error() == Some(ERROR_PRIVILEGE_NOT_HELD as i32)
                    || err.kind() == io::ErrorKind::Unsupported => {}
            Err(err) => return Err(err.into()),
        }
        let mut streams = streams()?;
        streams.install(&[Watch {
            path: root,
            recursive: false,
        }])?;
        let full = streams
            .reads
            .values()
            .next()
            .expect("one directory read")
            .full
            .is_some();
        for (path, ordinary_directory) in entries {
            // Change the link's metadata, not the target directory's.
            File::options()
                .access_mode(FILE_WRITE_ATTRIBUTES)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
                .open(path)?
                .set_modified(SystemTime::UNIX_EPOCH)?;
            let (events, loss) = collect_ready(Duration::from_secs(5), crate::Options::default(), |timeout| {
                streams.receive(timeout)
            })?;
            assert_eq!(loss, None, "a metadata update does not lose coverage");
            let expected = if full && ordinary_directory {
                PathKind::Directory
            } else {
                PathKind::Any
            };
            assert!(
                events.iter().any(|event| event.kind == EventKind::Modify
                    && event.scope == EventScope::Entry
                    && event.path_kind == expected
                    && event.paths.contains(path)),
                "expected {expected:?} entry modification for {path:?}: {events:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn file_filters_keep_ambiguous_invalidations_but_not_known_siblings() -> gix_error::TestResult {
        let directory = tempfile::tempdir()?;
        let root = directory.path().canonicalize()?;
        let backend = backend()?;
        let file = root.join("database.sqlite");
        let mut read = Read::new(
            &backend.port,
            1,
            &root,
            Scope {
                files: vec![file.clone()],
                ..Scope::default()
            },
        )?;
        let sibling = root.join("other.txt");
        let wal = root.join("database.sqlite-wal");
        std::fs::write(&sibling, "live sibling")?;
        assert!(
            read.resolve(vec![record(&sibling, EventKind::Modify, Name::Unknown)])?
                .is_empty(),
            "an existing sibling can be resolved even without name flags"
        );
        std::fs::remove_file(&sibling)?;
        let parent = directory_event(root, EventKind::Modify);
        for (path, kind, name, widen) in [
            (&sibling, EventKind::Remove, Name::Long, false),
            (&sibling, EventKind::Remove, Name::Unknown, true),
            (&sibling, EventKind::Rename, Name::Unknown, true),
            (&sibling, EventKind::Modify, Name::Dos, true),
            (&sibling, EventKind::Remove, Name::Dos, true),
            (&wal, EventKind::Remove, Name::Unknown, false),
        ] {
            let events = read.resolve(vec![record(path, kind, name)])?;
            let expected = if widen { std::slice::from_ref(&parent) } else { &[] };
            assert_eq!(events, expected, "{kind:?} of {path:?} with {name:?} spelling");
        }
        assert_eq!(
            read.resolve(vec![record(&file, EventKind::Remove, Name::Unknown)])?,
            [Event {
                paths: vec![file],
                kind: EventKind::Remove,
                scope: EventScope::Subtree,
                path_kind: PathKind::Any,
            }],
            "a vanished database name remains exact even without flags"
        );
        Ok(())
    }

    #[test]
    fn ambiguous_removals_retire_directory_evidence_in_the_same_buffer() -> gix_error::TestResult {
        let directory = tempfile::tempdir()?;
        let root = directory.path().canonicalize()?;
        let backend = backend()?;
        let mut read = Read::new(&backend.port, 1, &root, Scope::directory(true))?;
        read.children.insert("cached".into());
        let events = read.resolve(vec![
            record(&root.join("cached"), EventKind::Modify, Name::Unknown),
            record(&root.join("ALIAS"), EventKind::Remove, Name::Unknown),
            record(&root.join("cached"), EventKind::Remove, Name::Unknown),
        ])?;
        assert_eq!(
            events[0].scope,
            EventScope::Entry,
            "the cached spelling allows an exact modification"
        );
        let parent = directory_event(root, EventKind::Modify);
        assert_eq!(
            events[1..],
            [parent.clone(), parent],
            "an unknown alias may have retired the cached name"
        );
        Ok(())
    }
}
