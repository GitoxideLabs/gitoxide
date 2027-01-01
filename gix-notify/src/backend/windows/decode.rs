use std::{
    collections::BTreeSet,
    ffi::{OsStr, OsString},
    io,
    mem::offset_of,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Component, Path, PathBuf},
};

use windows_sys::Win32::{
    Storage::FileSystem::{
        FILE_ACTION_ADDED, FILE_ACTION_MODIFIED, FILE_ACTION_REMOVED, FILE_ACTION_RENAMED_NEW_NAME,
        FILE_ACTION_RENAMED_OLD_NAME, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_NOTIFY_INFORMATION,
        GetLongPathNameW,
    },
    System::SystemServices::{
        FILE_NAME_FLAG_BOTH, FILE_NAME_FLAG_DOS, FILE_NAME_FLAG_HARDLINK, FILE_NAME_FLAG_NTFS,
        FILE_NOTIFY_FULL_INFORMATION,
    },
};

use crate::{EventKind, PathKind};

const FULL_NAME_LENGTH: usize = offset_of!(FILE_NOTIFY_FULL_INFORMATION, FileNameLength);
const FULL_NAME_FLAGS: usize = offset_of!(FILE_NOTIFY_FULL_INFORMATION, FileNameFlags);
const FULL_ATTRIBUTES: usize = offset_of!(FILE_NOTIFY_FULL_INFORMATION, FileAttributes);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Name {
    Long,
    Dos,
    Unknown,
}

#[derive(Debug)]
pub(super) struct Record {
    pub(super) path: PathBuf,
    pub(super) kind: EventKind,
    pub(super) path_kind: PathKind,
    pub(super) name: Name,
    pub(super) departed: bool,
}

/// Decode `bytes` relative to `directory` without assuming alignment. `full` selects
/// FILE_NOTIFY_FULL_INFORMATION instead of FILE_NOTIFY_INFORMATION.
pub(super) fn records(directory: &Path, mut bytes: &[u8], full: bool) -> io::Result<Vec<Record>> {
    let header_len = if full {
        offset_of!(FILE_NOTIFY_FULL_INFORMATION, FileName)
    } else {
        offset_of!(FILE_NOTIFY_INFORMATION, FileName)
    };
    let mut records = Vec::new();
    loop {
        let header = bytes.get(..header_len).ok_or_else(invalid)?;
        let word = |offset| {
            u32::from_le_bytes([
                header[offset],
                header[offset + 1],
                header[offset + 2],
                header[offset + 3],
            ])
        };
        // Both layouts begin with the same two DWORDs.
        let next = word(offset_of!(FILE_NOTIFY_INFORMATION, NextEntryOffset)) as usize;
        let action = word(offset_of!(FILE_NOTIFY_INFORMATION, Action));
        let kind = match action {
            FILE_ACTION_ADDED => EventKind::Create,
            FILE_ACTION_MODIFIED => EventKind::Modify,
            FILE_ACTION_REMOVED => EventKind::Remove,
            FILE_ACTION_RENAMED_OLD_NAME | FILE_ACTION_RENAMED_NEW_NAME => EventKind::Rename,
            _ => return Err(invalid()),
        };
        let (length, name, path_kind) = if full {
            let name = match u32::from(header[FULL_NAME_FLAGS]) {
                FILE_NAME_FLAG_NTFS | FILE_NAME_FLAG_BOTH | FILE_NAME_FLAG_HARDLINK => Name::Long,
                FILE_NAME_FLAG_DOS => Name::Dos,
                // NTFS reports FILE_NAME_FLAGS_UNSPECIFIED for both rename endpoints.
                _ => Name::Unknown,
            };
            let length = u16::from_le_bytes([header[FULL_NAME_LENGTH], header[FULL_NAME_LENGTH + 1]]);
            // NTFS can report a directory symlink's creation before setting its reparse
            // bit. Only use positive directory evidence for ordinary modifications.
            let attributes = word(FULL_ATTRIBUTES);
            let path_kind = if kind == EventKind::Modify
                && attributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT) == FILE_ATTRIBUTE_DIRECTORY
            {
                PathKind::Directory
            } else {
                PathKind::Any
            };
            (usize::from(length), name, path_kind)
        } else {
            (
                word(offset_of!(FILE_NOTIFY_INFORMATION, FileNameLength)) as usize,
                Name::Unknown,
                PathKind::Any,
            )
        };
        if length == 0 || !length.is_multiple_of(2) {
            return Err(invalid());
        }
        let end = header.len().checked_add(length).ok_or_else(invalid)?;
        let filename = bytes.get(header.len()..end).ok_or_else(invalid)?;
        let wide: Vec<_> = filename
            .as_chunks::<2>()
            .0
            .iter()
            .map(|unit| u16::from_le_bytes(*unit))
            .collect();
        if wide.contains(&0) {
            return Err(invalid());
        }
        let path = PathBuf::from(OsString::from_wide(&wide));
        if !path
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
        {
            return Err(invalid());
        }
        records.push(Record {
            path: directory.join(path),
            kind,
            path_kind,
            name,
            departed: matches!(action, FILE_ACTION_REMOVED | FILE_ACTION_RENAMED_OLD_NAME),
        });
        if next == 0 {
            return Ok(records);
        }
        if next < end {
            return Err(invalid());
        }
        bytes = bytes.get(next..).ok_or_else(invalid)?;
    }
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        gix_error::corruption("invalid Windows directory notification record"),
    )
}

pub(super) fn long_path(path: &Path) -> io::Result<PathBuf> {
    let input: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut output = vec![0; input.len()];
    loop {
        // SAFETY: The input is terminated and both buffers remain live for the native call.
        let length = unsafe { GetLongPathNameW(input.as_ptr(), output.as_mut_ptr(), output.len() as u32) };
        if length == 0 {
            return Err(io::Error::last_os_error());
        }
        if (length as usize) < output.len() {
            return Ok(PathBuf::from(OsString::from_wide(&output[..length as usize])));
        }
        output.resize(length as usize, 0);
    }
}

// Only rule out impossible 8.3 shapes. OEM encoding may restrict these lengths
// further, and neither casing nor a generated `~` suffix is required of an alias.
fn possible_dos_name(name: &OsStr) -> bool {
    let mut length = 0;
    let mut limit = 8;
    for unit in name.encode_wide() {
        if unit == u16::from(b'.') {
            if length == 0 || limit == 3 {
                return false;
            }
            length = 0;
            limit = 3;
        } else {
            length += 1;
            if length > limit {
                return false;
            }
        }
    }
    length != 0
}

/// Expand `path` within `directory`, returning a subtree invalidation at the first
/// ambiguous component. `name` describes only the leaf; `children` holds previously
/// observed long directory names immediately below the read root. For a `departed`
/// entry, today's lookup could resolve a replacement instead of the old name.
pub(super) fn long_path_or_parent(
    path: &Path,
    directory: &Path,
    name: Name,
    departed: bool,
    children: &BTreeSet<OsString>,
) -> io::Result<(PathBuf, bool)> {
    // Don't reinterpret a known long name as the alias of a replacement.
    let mut current = if departed || name == Name::Long {
        path.parent().ok_or_else(invalid)?
    } else {
        path
    };
    loop {
        match long_path(current) {
            Ok(mut resolved) => {
                // The alias might already have been reused as a literal name. Expanding
                // just its ancestors cannot establish which long entry changed.
                if name == Name::Dos && current == path && resolved.file_name() == path.file_name() {
                    resolved.pop();
                    return Ok((resolved, true));
                }
                let vanished = path.strip_prefix(current).expect("only parents of `path` are tried");
                let mut components = vanished.iter().peekable();
                while let Some(component) = components.next() {
                    let spelling = if components.peek().is_none() {
                        name
                    } else {
                        Name::Unknown
                    };
                    let ambiguous = match spelling {
                        Name::Long => false,
                        Name::Dos => true,
                        Name::Unknown => {
                            possible_dos_name(component) && !(resolved == directory && children.contains(component))
                        }
                    };
                    if ambiguous {
                        return Ok((resolved, true));
                    }
                    resolved.push(component);
                }
                return Ok((resolved, false));
            }
            // A delete-pending component can already be inaccessible before it disappears.
            // Treat it like a vanished name. Failure at the read's own root still propagates
            // to the worker.
            Err(error)
                if matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied)
                    && current != directory =>
            {
                current = current
                    .parent()
                    .filter(|parent| parent.starts_with(directory))
                    .ok_or(error)?;
            }
            Err(error) => return Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::windows::ffi::OsStrExt;

    use gix_error::ErrorExt;

    use super::*;

    #[test]
    fn resolves_native_aliases_and_rejects_missing_paths() -> gix_error::TestResult {
        use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;

        let directory = tempfile::tempdir()?;
        let children = BTreeSet::new();
        let root = directory.path().canonicalize()?;
        let path = root.join("a long filename for notifications.txt");
        std::fs::write(&path, b"tracked")?;
        let input: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: The input is terminated; a null output requests the required buffer size.
        let length = unsafe { GetShortPathNameW(input.as_ptr(), std::ptr::null_mut(), 0) };
        assert_ne!(length, 0, "the existing file has a native path spelling");
        let mut short = vec![0; length as usize];
        // SAFETY: Both buffers are live and the output has the requested capacity.
        let length = unsafe { GetShortPathNameW(input.as_ptr(), short.as_mut_ptr(), short.len() as u32) };
        assert_ne!(length, 0, "the native path spelling can be read");
        let short = PathBuf::from(OsString::from_wide(&short[..length as usize]));
        assert_eq!(
            long_path(&short)?,
            long_path(&path)?,
            "8.3 aliases, when enabled on the volume, resolve to the indexed long name"
        );
        // Native records supply descendant names relative to the canonical watched root.
        let short = root.join(short.file_name().expect("the existing file has a native filename"));
        assert_eq!(
            long_path_or_parent(&short, &root, Name::Unknown, false, &children)?,
            (long_path(&path)?, false),
            "resolving an existing alias preserves its exact event scope"
        );
        if short != path {
            assert_eq!(
                long_path_or_parent(&short, &root, Name::Dos, false, &children)?,
                (path.clone(), false),
                "a live DOS-only alias expands to its long spelling"
            );
        }
        std::fs::remove_file(&path)?;
        assert!(
            long_path(&short).is_err(),
            "a vanished alias cannot be resolved to an exact long filename"
        );
        for vanished in [
            "LONGNA~1.TXT",
            "PLAIN.TXT",
            "short",
            "abcdefgh.xyz",
            "äöü.txt",
            r"missing\database.sqlite-wal",
        ] {
            assert_eq!(
                long_path_or_parent(&root.join(vanished), &root, Name::Unknown, false, &children)?,
                (root.clone(), true),
                "vanished names widen to a surviving parent instead of publishing an unresolved alias"
            );
        }
        for vanished in ["database.sqlite-wal", "long~name", "file.extn", "a.b.c", ".gitignore"] {
            let vanished = root.join(vanished);
            assert_eq!(
                long_path_or_parent(&vanished, &root, Name::Unknown, false, &children)?,
                (vanished, false),
                "impossible DOS aliases retain their spelling even with `~`"
            );
        }
        let reused = root.join("PLAIN.TXT");
        std::fs::write(&reused, "literal replacement")?;
        assert_eq!(
            long_path_or_parent(&reused, &root, Name::Dos, false, &children)?,
            (root.clone(), true),
            "a literal replacement cannot explain a DOS-only notification"
        );
        for action in [FILE_ACTION_REMOVED, FILE_ACTION_RENAMED_OLD_NAME] {
            let decoded = records(&root, &full_record(action, 0, 0x80, "PLAIN.TXT"), true)?;
            let record = &decoded[0];
            assert_eq!(
                long_path_or_parent(&record.path, &root, record.name, record.departed, &children)?,
                (root.clone(), true),
                "a replacement cannot disambiguate the previous occupant's name"
            );
        }
        std::fs::remove_file(reused)?;
        std::fs::remove_dir(&root)?;
        assert!(
            long_path_or_parent(&path, &root, Name::Long, true, &children).is_err(),
            "losing the watched root still requires coverage recovery"
        );
        Ok(())
    }

    fn record(action: u32, name: &[u16]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend(0u32.to_le_bytes());
        out.extend(action.to_le_bytes());
        out.extend((name.len() as u32 * 2).to_le_bytes());
        out.extend(name.iter().flat_map(|unit| unit.to_le_bytes()));
        out
    }

    fn full_record(action: u32, attributes: u32, flags: u8, name: &str) -> Vec<u8> {
        let mut out = vec![0; offset_of!(FILE_NOTIFY_FULL_INFORMATION, FileName)];
        let action_offset = offset_of!(FILE_NOTIFY_FULL_INFORMATION, Action);
        out[action_offset..action_offset + 4].copy_from_slice(&action.to_le_bytes());
        out[FULL_ATTRIBUTES..FULL_ATTRIBUTES + 4].copy_from_slice(&attributes.to_le_bytes());
        out[FULL_NAME_LENGTH..FULL_NAME_FLAGS].copy_from_slice(&(name.encode_utf16().count() as u16 * 2).to_le_bytes());
        out[FULL_NAME_FLAGS] = flags;
        out.extend(name.encode_utf16().flat_map(u16::to_le_bytes));
        out
    }

    #[test]
    fn only_ordinary_directory_modifications_get_a_directory_hint() -> gix_error::TestResult {
        use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_ARCHIVE, FILE_ATTRIBUTE_HIDDEN};

        let root = Path::new(r"C:\watched");
        for (action, attributes, expected) in [
            (FILE_ACTION_MODIFIED, FILE_ATTRIBUTE_DIRECTORY, PathKind::Directory),
            (
                FILE_ACTION_MODIFIED,
                FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_HIDDEN,
                PathKind::Directory,
            ),
            (
                FILE_ACTION_MODIFIED,
                FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT,
                PathKind::Any,
            ),
            (FILE_ACTION_MODIFIED, FILE_ATTRIBUTE_ARCHIVE, PathKind::Any),
            (FILE_ACTION_MODIFIED, 0, PathKind::Any),
            (FILE_ACTION_MODIFIED, u32::MAX, PathKind::Any),
            (FILE_ACTION_ADDED, FILE_ATTRIBUTE_DIRECTORY, PathKind::Any),
            (FILE_ACTION_RENAMED_OLD_NAME, FILE_ATTRIBUTE_DIRECTORY, PathKind::Any),
            (FILE_ACTION_RENAMED_NEW_NAME, FILE_ATTRIBUTE_DIRECTORY, PathKind::Any),
            (FILE_ACTION_REMOVED, FILE_ATTRIBUTE_DIRECTORY, PathKind::Any),
        ] {
            let bytes = full_record(action, attributes, 0x80, "entry");
            let decoded = records(root, &bytes, true)?;
            assert_eq!(
                decoded[0].path_kind, expected,
                "action {action}, attributes {attributes:#x}"
            );
        }
        Ok(())
    }

    #[test]
    fn full_information_only_identifies_the_leaf() -> gix_error::TestResult {
        let directory = tempfile::tempdir()?;
        let root = directory.path().canonicalize()?;
        let children = BTreeSet::from([OsString::from("cached")]);
        for (flags, path, expected) in [
            (0x00, "PLAIN.TXT", "PLAIN.TXT"),       // Unpaired hard link.
            (0x01, "PLAIN.TXT", "PLAIN.TXT"),       // NTFS name of a pair.
            (0x03, "LONGNA~1.TXT", "LONGNA~1.TXT"), // Combined NTFS and DOS name.
            (0x02, "cached", ""),                   // A DOS-only flag overrides the directory cache.
            (0x80, "PLAIN.TXT", ""),
            (0x81, "PLAIN.TXT", ""), // Unknown combinations aren't evidence.
            (0x80, "database.sqlite-wal", "database.sqlite-wal"),
            (0x03, r"ALIAS\file", ""),
            (0x01, r"ALIAS\database.sqlite-wal", ""),
            (0x03, r"cached\file", r"cached\file"),
            (0x03, r"CACHED\file", ""), // Cache evidence is case exact.
            (0x80, r"cached\file", "cached"),
            (0x01, r"long-directory\ALIAS\database.sqlite-wal", "long-directory"),
        ] {
            let decoded = records(&root, &full_record(FILE_ACTION_REMOVED, 0, flags, path), true)?;
            let record = &decoded[0];
            assert_eq!(record.path, root.join(path), "full records retain the relative path");
            assert_eq!(
                long_path_or_parent(&record.path, &root, record.name, record.departed, &children)?,
                (root.join(expected), path != expected),
                "only proven components survive for {path:?} with flags {flags:#x}"
            );
        }
        Ok(())
    }

    #[test]
    fn validates_each_full_header_and_its_word_length() -> gix_error::TestResult {
        let root = Path::new(r"C:\watched");
        let mut bytes = full_record(FILE_ACTION_REMOVED, 0, 3, "x");
        for length in 0..bytes.len() {
            assert!(
                records(root, &bytes[..length], true).is_err(),
                "truncated full record: {length}"
            );
        }
        for length in [0u16, 1, u16::MAX] {
            let mut invalid = bytes.clone();
            invalid[FULL_NAME_LENGTH..FULL_NAME_FLAGS].copy_from_slice(&length.to_le_bytes());
            assert!(
                records(root, &invalid, true).is_err(),
                "invalid full name length: {length}"
            );
        }
        let next = bytes.len() as u32;
        bytes[..4].copy_from_slice(&next.to_le_bytes());
        bytes.extend(full_record(FILE_ACTION_REMOVED, 0, 2, "y"));
        let decoded = records(root, &bytes, true)?;
        assert_eq!(decoded[0].name, Name::Long, "the first name is combined");
        assert_eq!(
            decoded[1].name,
            Name::Dos,
            "an unaligned second record has its own flags"
        );
        bytes[..4].copy_from_slice(&(next - 1).to_le_bytes());
        assert!(records(root, &bytes, true).is_err(), "full records cannot overlap");
        Ok(())
    }

    #[test]
    fn decodes_each_action_and_preserves_rename_endpoints() -> gix_error::TestResult {
        let directory = Path::new(r"C:\watched");
        let mut bytes = Vec::new();
        let expected = [
            (FILE_ACTION_ADDED, EventKind::Create),
            (FILE_ACTION_MODIFIED, EventKind::Modify),
            (FILE_ACTION_REMOVED, EventKind::Remove),
            (FILE_ACTION_RENAMED_OLD_NAME, EventKind::Rename),
            (FILE_ACTION_RENAMED_NEW_NAME, EventKind::Rename),
        ];
        for (index, (action, _)) in expected.iter().enumerate() {
            let mut next = record(*action, &[b'a' as u16 + index as u16]);
            if index + 1 != expected.len() {
                // A 14-byte record deliberately leaves the following DWORDs unaligned.
                let length = next.len() as u32;
                next[..4].copy_from_slice(&length.to_le_bytes());
            }
            bytes.extend(next);
        }
        let decoded = records(directory, &bytes, false)?;
        assert_eq!(decoded.len(), expected.len(), "every native record is retained");
        for (index, (event, (_, kind))) in decoded.iter().zip(expected).enumerate() {
            assert_eq!(event.kind, kind, "both halves of a rename invalidate their paths");
            assert_eq!(event.name, Name::Unknown, "legacy records have no name flags");
            assert_eq!(event.path_kind, PathKind::Any, "legacy records carry no attributes");
            assert_eq!(
                event.path,
                directory.join(char::from(b'a' + index as u8).to_string()),
                "each native name is relative to its watched directory"
            );
        }
        Ok(())
    }

    #[test]
    fn preserves_utf16_names_including_unpaired_surrogates() -> gix_error::TestResult {
        let directory = Path::new(r"C:\watched");
        let name = [b'd' as u16, b'\\' as u16, 0x00e4, 0xd83d, 0xde80, 0xd800];
        let decoded = records(directory, &record(FILE_ACTION_ADDED, &name), false)?;
        let expected: Vec<_> = directory
            .as_os_str()
            .encode_wide()
            .chain([b'\\' as u16])
            .chain(name)
            .collect();
        assert_eq!(
            decoded[0].path.as_os_str().encode_wide().collect::<Vec<_>>(),
            expected,
            "native names must not pass through lossy Unicode conversion"
        );
        Ok(())
    }

    fn assert_corrupted(bytes: &[u8]) {
        let error = records(Path::new(r"C:\watched"), bytes, false)
            .expect_err("a malformed native record requires a rescan")
            .raise();
        assert!(
            error.is_corrupted(),
            "malformed native data is corruption, not caller input"
        );
        assert!(!error.is_validation(), "the caller does not supply native records");
        assert!(
            !error.is_retryable(),
            "decoding the same malformed record cannot repair it"
        );
        let native = error
            .downcast_any_ref::<io::Error>()
            .expect("the native error is retained");
        assert_eq!(
            native.kind(),
            io::ErrorKind::InvalidData,
            "the native error kind is unchanged"
        );
        assert_eq!(
            native.to_string(),
            "invalid Windows directory notification record",
            "the diagnostic is unchanged"
        );
    }

    #[test]
    fn rejects_truncated_or_inconsistent_records() -> gix_error::TestResult {
        let valid = record(FILE_ACTION_ADDED, &[b'a' as u16]);
        for length in 0..valid.len() {
            assert_corrupted(&valid[..length]);
        }
        for (offset, value) in [
            (0, 1u32),
            (0, 12),
            (0, 14),
            (0, u32::MAX),
            (4, 99),
            (8, 0),
            (8, 1),
            (8, u32::MAX),
        ] {
            let mut malformed = valid.clone();
            malformed[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
            assert_corrupted(&malformed);
        }
        Ok(())
    }

    #[test]
    fn rejects_paths_that_can_escape_the_watched_directory() -> gix_error::TestResult {
        for name in [
            r"..\outside",
            r"nested\..\outside",
            r"\absolute",
            r"C:\absolute",
            r"C:relative",
            ".",
            "nul\0name",
        ] {
            let wide: Vec<_> = name.encode_utf16().collect();
            assert_corrupted(&record(FILE_ACTION_ADDED, &wide));
        }
        Ok(())
    }
}
