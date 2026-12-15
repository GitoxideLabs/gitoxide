//! Windows directory enumeration for the per-status metadata cache.

use std::{
    fs::OpenOptions,
    mem::offset_of,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
    ptr::{null, null_mut},
};

use gix_index::entry::{Stat, stat::Time};
use windows_sys::{
    Wdk::Storage::FileSystem::{FILE_FULL_DIR_INFORMATION, FileFullDirectoryInformation, NtQueryDirectoryFile},
    Win32::{
        Foundation::{STATUS_NO_MORE_FILES, STATUS_NO_SUCH_FILE, STATUS_SUCCESS},
        Storage::FileSystem::{
            FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_LIST_DIRECTORY, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        },
        System::IO::IO_STATUS_BLOCK,
    },
};

use super::{CachedMetadata, FileType};

const BUFFER_SIZE: usize = 64 * 1024;
const NAME_OFFSET: usize = offset_of!(FILE_FULL_DIR_INFORMATION, FileName);

#[repr(align(8))]
struct Buffer([u8; BUFFER_SIZE]);

#[derive(Default)]
pub(super) struct DirectoryReader {
    buffer: Option<Box<Buffer>>,
    name: String,
}

impl DirectoryReader {
    /// Enumerate a directory using a reusable buffer. The caller can discard
    /// partial results and use the standard-library iterator on failure.
    pub(super) fn read(&mut self, dir: &Path, mut entry: impl FnMut(&str, CachedMetadata)) -> Option<()> {
        let handle = OpenOptions::new()
            .access_mode(FILE_LIST_DIRECTORY)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(dir)
            .ok()?;
        let buffer = self.buffer.get_or_insert_with(|| Box::new(Buffer([0; BUFFER_SIZE])));
        loop {
            let mut status_block = IO_STATUS_BLOCK::default();
            // The handle is synchronous. The aligned output buffer and status
            // block remain writable for the entire call.
            #[allow(unsafe_code)]
            let status = unsafe {
                NtQueryDirectoryFile(
                    handle.as_raw_handle(),
                    null_mut(),
                    None,
                    null(),
                    &mut status_block,
                    buffer.0.as_mut_ptr().cast(),
                    BUFFER_SIZE as u32,
                    FileFullDirectoryInformation,
                    false,
                    null(),
                    false,
                )
            };
            match status {
                STATUS_NO_MORE_FILES | STATUS_NO_SUCH_FILE => return Some(()),
                STATUS_SUCCESS => {
                    let records = buffer.0.get(..status_block.Information)?;
                    if records.is_empty() {
                        return None;
                    }
                    read_records(records, &mut self.name, &mut entry)?;
                }
                _ => return None,
            }
        }
    }
}

fn read_records(mut records: &[u8], name: &mut String, mut entry: impl FnMut(&str, CachedMetadata)) -> Option<()> {
    loop {
        let next = u32::from_le_bytes(field(records, offset_of!(FILE_FULL_DIR_INFORMATION, NextEntryOffset))?) as usize;
        let record = if next == 0 { records } else { records.get(..next)? };
        let name_len =
            u32::from_le_bytes(field(record, offset_of!(FILE_FULL_DIR_INFORMATION, FileNameLength))?) as usize;
        // Windows returns byte lengths for UTF-16 names, excluding any terminator.
        if name_len == 0 || name_len % 2 != 0 {
            return None;
        }
        let raw_name = record.get(NAME_OFFSET..)?.get(..name_len)?;
        if raw_name != b".\0"
            && raw_name != b".\0.\0"
            && let Some(metadata) = metadata(record)?
            && decode_name(raw_name, name)
        {
            entry(name, metadata);
        }
        if next == 0 {
            return Some(());
        }
        records = records.get(next..)?;
    }
}

fn field<const N: usize>(record: &[u8], offset: usize) -> Option<[u8; N]> {
    record.get(offset..)?.first_chunk::<N>().copied()
}

fn decode_name(raw: &[u8], out: &mut String) -> bool {
    out.clear();
    let units = raw.chunks_exact(2).map(|unit| u16::from_le_bytes([unit[0], unit[1]]));
    for ch in char::decode_utf16(units) {
        let Ok(ch) = ch else { return false };
        out.push(ch);
    }
    true
}

fn metadata(record: &[u8]) -> Option<Option<CachedMetadata>> {
    let attributes = u32::from_le_bytes(field(record, offset_of!(FILE_FULL_DIR_INFORMATION, FileAttributes))?);
    let reparse_tag = u32::from_le_bytes(field(record, offset_of!(FILE_FULL_DIR_INFORMATION, EaSize))?);
    let file_type = if attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        // FILE_FULL_DIR_INFORMATION provides the tag in EaSize for reparse
        // points. A missing tag leaves this entry to the live metadata path.
        if reparse_tag == 0 {
            return Some(None);
        }
        // IsReparseTagNameSurrogate() covers symlinks and directory junctions.
        if reparse_tag & 0x2000_0000 != 0 {
            FileType::Symlink
        } else if attributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
            FileType::Directory
        } else {
            FileType::File
        }
    } else if attributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
        FileType::Directory
    } else {
        FileType::File
    };
    let size = i64::from_le_bytes(field(record, offset_of!(FILE_FULL_DIR_INFORMATION, EndOfFile))?);
    let mtime = i64::from_le_bytes(field(record, offset_of!(FILE_FULL_DIR_INFORMATION, LastWriteTime))?);
    let ctime = i64::from_le_bytes(field(record, offset_of!(FILE_FULL_DIR_INFORMATION, CreationTime))?);
    Some((|| {
        let size = u64::try_from(size).ok()?;
        let stat = Stat {
            mtime: index_time(mtime)?,
            ctime: index_time(ctime)?,
            size: size as u32,
            ..Default::default()
        };
        Some(CachedMetadata { stat, size, file_type })
    })())
}

fn index_time(ticks: i64) -> Option<Time> {
    // FILETIME represents 100 ns intervals since 1601. As in Stat::from_fs,
    // skip pre-epoch timestamps and retain the low 32 bits of Unix seconds.
    const UNIX_EPOCH: i64 = 116_444_736_000_000_000;
    let since_epoch = u64::try_from(ticks.checked_sub(UNIX_EPOCH)?).ok()?;
    Some(Time {
        secs: (since_epoch / 10_000_000) as u32,
        nsecs: ((since_epoch % 10_000_000) * 100) as u32,
    })
}
