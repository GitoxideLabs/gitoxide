use bstr::{BStr, BString};
use gix_hash::ObjectId;

use crate::{
    entry,
    extension::{Signature, UntrackedCache},
    util::{read_u32, split_at_byte_exclusive, var_int},
};

impl UntrackedCache {
    /// Assemble a cache from a worktree identity, its global exclude files and its directory listings.
    ///
    /// Directories must be in depth-first order, starting with the root. Sub-directory indices
    /// must point to their children in name order.
    pub fn new(
        identifier: BString,
        info_exclude: Option<OidStat>,
        excludes_file: Option<OidStat>,
        dir_flags: u32,
        directories: Vec<Directory>,
    ) -> Self {
        Self {
            identifier,
            info_exclude,
            excludes_file,
            exclude_filename_per_dir: ".gitignore".into(),
            dir_flags,
            directories,
        }
    }

    pub(crate) fn invalidate_index_path(&mut self, path: &BStr) {
        if self.directories.is_empty() {
            return;
        }
        // Git's DIR_SHOW_OTHER_DIRECTORIES allows changed leaves to affect collapsed ancestor listings.
        let invalidate_ancestors = self.dir_flags & (1 << 1) != 0;
        let mut directory = 0;
        let mut components = path.split(|byte| *byte == b'/').peekable();
        while let Some(component) = components.next() {
            let last = components.peek().is_none();
            if invalidate_ancestors || last {
                self.invalidate_directory(directory, last && component == self.exclude_filename_per_dir.as_slice());
            }
            let child = self.directories[directory]
                .sub_directories
                .iter()
                .copied()
                .find(|child| self.directories[*child].name.as_slice() == component);
            match child {
                Some(child) if !last => directory = child,
                Some(child) => {
                    self.invalidate_directory(child, true);
                    break;
                }
                None => {
                    self.invalidate_directory(directory, false);
                    break;
                }
            }
        }
    }

    fn invalidate_directory(&mut self, index: usize, recursively: bool) {
        let directory = &mut self.directories[index];
        directory.invalidate();
        directory.check_only = false;
        if recursively {
            for position in 0..self.directories[index].sub_directories.len() {
                let child = self.directories[index].sub_directories[position];
                self.invalidate_directory(child, true);
            }
        }
    }

    /// Something identifying the location and machine that this cache is for.
    pub fn identifier(&self) -> &bstr::BStr {
        self.identifier.as_ref()
    }

    /// Stat and object id for the `.git/info/exclude` file, if available.
    pub fn info_exclude(&self) -> Option<&OidStat> {
        self.info_exclude.as_ref()
    }

    /// Stat and object id for the `core.excludesfile`, if available.
    pub fn excludes_file(&self) -> Option<&OidStat> {
        self.excludes_file.as_ref()
    }

    /// Usually `.gitignore`.
    pub fn exclude_filename_per_dir(&self) -> &bstr::BStr {
        self.exclude_filename_per_dir.as_ref()
    }

    /// The directory flags Git used while populating the cache.
    pub fn dir_flags(&self) -> u32 {
        self.dir_flags
    }

    /// A list of directories and sub-directories, with `directories[0]` being the root.
    pub fn directories(&self) -> &[Directory] {
        &self.directories
    }

    /// Invalidate all cached directory listings while retaining their structure and exclusion metadata.
    /// Return whether any cached data changed.
    pub fn invalidate_all(&mut self) -> bool {
        let mut changed = false;
        for directory in &mut self.directories {
            changed |= directory.invalidate();
        }
        changed
    }

    /// Invalidate listings whose directory mtime is in the same second as the index timestamp or later.
    /// Without a monitor checkpoint, do this before advancing the timestamp without rescanning those directories.
    pub fn invalidate_racy(&mut self, timestamp: filetime::FileTime) {
        for directory in &mut self.directories {
            if directory
                .stat()
                .is_some_and(|stat| stat.is_racy(timestamp, Default::default()))
            {
                directory.invalidate();
            }
        }
    }

    /// Invalidate the listing containing the repository-relative `path`, its ancestors, and any cached subtree at `path`.
    ///
    /// A trailing slash is optional. If `ignore_case`, match directory names ignoring ASCII case.
    /// Invalid relative paths and ambiguous case-insensitive matches conservatively invalidate the entire cache.
    /// Changes to inherited ignore rules require invalidating every affected descendant as well.
    /// Return whether any cached data changed.
    pub fn invalidate_path(&mut self, path: &BStr, ignore_case: bool) -> bool {
        let mut affected = smallvec::SmallVec::<[usize; 8]>::new();
        self.for_each_affected_directory(path, ignore_case, |position| affected.push(position));
        let mut changed = false;
        for position in affected {
            changed |= self.directories[position].invalidate();
        }
        changed
    }

    /// Visit the positions in [the directory list](Self::directories) that would be invalidated by
    /// [a change at this path](Self::invalidate_path), leaving the cache intact.
    ///
    /// If the entire cache must be invalidated, positions already visited may be visited again.
    pub fn for_each_affected_directory(&self, path: &BStr, ignore_case: bool, mut visit: impl FnMut(usize)) {
        let path = path.strip_suffix(b"/").unwrap_or(path);
        if path.is_empty()
            || path
                .split(|byte| *byte == b'/')
                .any(|part| part.is_empty() || part == b"." || part == b"..")
        {
            (0..self.directories.len()).for_each(visit);
            return;
        }
        let mut directory_index = 0;
        for component in path.split(|byte| *byte == b'/') {
            let Some(directory) = self.directories.get(directory_index) else {
                return;
            };
            visit(directory_index);
            let children = &directory.sub_directories;
            let next = if ignore_case {
                let mut matches = children
                    .iter()
                    .copied()
                    .filter(|&index| self.directories[index].name.as_slice().eq_ignore_ascii_case(component));
                let first = matches.next();
                if matches.next().is_some() {
                    (0..self.directories.len()).for_each(visit);
                    return;
                }
                first
            } else {
                children
                    .binary_search_by(|&index| self.directories[index].name.as_slice().cmp(component))
                    .ok()
                    .map(|pos| children[pos])
            };
            let Some(next) = next else {
                return;
            };
            directory_index = next;
        }
        let mut pending = vec![directory_index];
        while let Some(index) = pending.pop() {
            if let Some(directory) = self.directories.get(index) {
                pending.extend_from_slice(&directory.sub_directories);
                visit(index);
            }
        }
    }

    /// Serialize this extension, including its header, using `object_hash` for every stored object id.
    ///
    /// Only restore a cache to an index after invalidating listings affected by index or monitor changes.
    pub fn write_to(&self, out: impl std::io::Write, object_hash: gix_hash::Kind) -> std::io::Result<()> {
        self.write_to_inner(out, object_hash, false)
    }

    pub(crate) fn write_to_inner(
        &self,
        mut out: impl std::io::Write,
        object_hash: gix_hash::Kind,
        invalidate: bool,
    ) -> std::io::Result<()> {
        let mut body = Vec::new();
        write_varint(&mut body, self.identifier.len());
        body.extend_from_slice(&self.identifier);
        write_stat(&mut body, self.info_exclude.as_ref().map(|value| value.stat));
        write_stat(&mut body, self.excludes_file.as_ref().map(|value| value.stat));
        body.extend_from_slice(&self.dir_flags.to_be_bytes());
        write_oid(&mut body, self.info_exclude.as_ref().map(|value| value.id), object_hash)?;
        write_oid(
            &mut body,
            self.excludes_file.as_ref().map(|value| value.id),
            object_hash,
        )?;
        body.extend_from_slice(&self.exclude_filename_per_dir);
        body.push(0);
        write_varint(&mut body, self.directories.len());
        if !self.directories.is_empty() {
            // Decoding stores directories in depth-first order; invalidation preserves that order.
            for directory in &self.directories {
                let untracked = if !invalidate {
                    directory.untracked_entries.as_slice()
                } else {
                    &[]
                };
                write_varint(&mut body, untracked.len());
                write_varint(&mut body, directory.sub_directories.len());
                body.extend_from_slice(&directory.name);
                body.push(0);
                for name in untracked {
                    body.extend_from_slice(name);
                    body.push(0);
                }
            }
            let predicates: [&dyn Fn(&Directory) -> bool; 3] = [
                &|directory| !invalidate && directory.stat.is_some(),
                &|directory| !invalidate && directory.check_only,
                &|directory| directory.exclude_file_oid.is_some(),
            ];
            for predicate in predicates {
                let bits: Vec<_> = self.directories.iter().map(predicate).collect();
                gix_bitmap::ewah::Vec::from_bits(&bits)
                    .ok_or_else(|| {
                        std::io::Error::new(std::io::ErrorKind::InvalidInput, "too many cached directories")
                    })?
                    .write_to(&mut body)?;
            }
            for directory in &self.directories {
                if !invalidate && let Some(stat) = directory.stat {
                    write_stat(&mut body, Some(stat));
                }
            }
            for directory in &self.directories {
                if let Some(id) = directory.exclude_file_oid {
                    write_oid(&mut body, Some(id), object_hash)?;
                }
            }
            body.push(0);
        }
        let size = u32::try_from(body.len()).map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "untracked cache extension exceeds u32::MAX",
            )
        })?;
        out.write_all(&SIGNATURE)?;
        out.write_all(&size.to_be_bytes())?;
        out.write_all(&body)
    }
}

fn write_varint(out: &mut Vec<u8>, mut value: usize) {
    let mut bytes = [0; 10];
    let mut start = bytes.len() - 1;
    bytes[start] = (value & 0x7f) as u8;
    while value >= 0x80 {
        value = (value >> 7) - 1;
        start -= 1;
        bytes[start] = (value & 0x7f) as u8 | 0x80;
    }
    out.extend_from_slice(&bytes[start..]);
}

fn write_stat(out: &mut Vec<u8>, stat: Option<entry::Stat>) {
    let stat = stat.unwrap_or_default();
    for value in [
        stat.ctime.secs,
        stat.ctime.nsecs,
        stat.mtime.secs,
        stat.mtime.nsecs,
        stat.dev,
        stat.ino,
        stat.uid,
        stat.gid,
        stat.size,
    ] {
        out.extend_from_slice(&value.to_be_bytes());
    }
}

fn write_oid(out: &mut Vec<u8>, id: Option<ObjectId>, object_hash: gix_hash::Kind) -> std::io::Result<()> {
    let id = id.unwrap_or_else(|| object_hash.null());
    if id.kind() != object_hash {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "untracked cache object hash mismatch",
        ));
    }
    out.extend_from_slice(id.as_bytes());
    Ok(())
}

/// A structure to track filesystem stat information along with an object id, linking a worktree file with what's in our ODB.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OidStat {
    /// The file system stat information
    pub stat: entry::Stat,
    /// The id of the file in our ODB.
    pub id: ObjectId,
}

impl OidStat {
    /// The file system stat information.
    pub fn stat(&self) -> &entry::Stat {
        &self.stat
    }

    /// The id of the file in our ODB.
    pub fn id(&self) -> ObjectId {
        self.id
    }
}

/// A directory with information about its untracked files, and its sub-directories
#[derive(Clone, Debug)]
pub struct Directory {
    /// The directories name, or an empty string if this is the root directory.
    pub name: BString,
    /// Untracked files and directory names
    pub untracked_entries: Vec<BString>,
    /// Indices for sub-directories, ordered strictly by their names.
    pub sub_directories: Vec<usize>,

    /// The directories stat data, if available or valid // TODO: or is it the exclude file?
    pub stat: Option<entry::Stat>,
    /// The oid of a .gitignore file, if it exists
    pub exclude_file_oid: Option<ObjectId>,
    /// TODO: figure out what this really does
    pub check_only: bool,
}

impl Directory {
    fn invalidate(&mut self) -> bool {
        let changed = self.stat.take().is_some() || !self.untracked_entries.is_empty();
        self.untracked_entries.clear();
        changed
    }

    /// The directory name, or an empty string if this is the root directory.
    /// `/` is always used as path-separator.
    pub fn name(&self) -> &bstr::BStr {
        self.name.as_ref()
    }

    /// Untracked files and directory names.
    pub fn untracked_entries(&self) -> &[BString] {
        &self.untracked_entries
    }

    /// Indices for sub-directories, ordered strictly by their names.
    pub fn sub_directories(&self) -> &[usize] {
        &self.sub_directories
    }

    /// The directory stat data, if available and valid.
    pub fn stat(&self) -> Option<&entry::Stat> {
        self.stat.as_ref()
    }

    /// The oid of a `.gitignore` file, if it exists.
    pub fn exclude_file_oid(&self) -> Option<ObjectId> {
        self.exclude_file_oid
    }

    /// Whether Git marked this directory as check-only.
    pub fn check_only(&self) -> bool {
        self.check_only
    }
}

/// Only used as an indicator
pub const SIGNATURE: Signature = *b"UNTR";

/// Decode an untracked cache extension from `data`, assuming object hashes are of type `object_hash`.
pub fn decode(data: &[u8], object_hash: gix_hash::Kind) -> Option<UntrackedCache> {
    if data.last().is_none_or(|b| *b != 0) {
        return None;
    }
    let (identifier_len, data) = var_int(data)?;
    let (identifier, data) = data.split_at_checked(identifier_len.try_into().ok()?)?;

    // The on-disk layout matches git's `ondisk_untracked_cache` struct
    // https://github.com/git/git/blob/2855562ca6a9c6b0e7bc780b050c1e83c9fcfbd0/dir.c#L3582-L3586
    // https://github.com/git/git/blob/2855562ca6a9c6b0e7bc780b050c1e83c9fcfbd0/dir.c#L3668-L3722
    //   info_exclude_stat  (36 bytes)
    //   excludes_file_stat (36 bytes)
    //   dir_flags          ( 4 bytes)
    //   info_exclude hash  (hash_len bytes)
    //   excludes_file hash (hash_len bytes)
    //   exclude_per_dir    (NUL-terminated)
    let hash_len = object_hash.len_in_bytes();
    let (info_exclude_stat, data) = crate::decode::stat(data)?;
    let (excludes_file_stat, data) = crate::decode::stat(data)?;
    let (dir_flags, data) = read_u32(data)?;
    let (info_exclude_hash, data) = data.split_at_checked(hash_len)?;
    let (excludes_file_hash, data) = data.split_at_checked(hash_len)?;
    let info_exclude = OidStat {
        stat: info_exclude_stat,
        id: ObjectId::from_bytes_or_panic(info_exclude_hash),
    };
    let excludes_file = OidStat {
        stat: excludes_file_stat,
        id: ObjectId::from_bytes_or_panic(excludes_file_hash),
    };
    let (exclude_filename_per_dir, data) = split_at_byte_exclusive(data, 0)?;

    let (num_directory_blocks, data) = var_int(data)?;

    let mut res = UntrackedCache {
        identifier: identifier.into(),
        info_exclude: (!info_exclude.id.is_null()).then_some(info_exclude),
        excludes_file: (!excludes_file.id.is_null()).then_some(excludes_file),
        exclude_filename_per_dir: exclude_filename_per_dir.into(),
        dir_flags,
        directories: Vec::new(),
    };
    if num_directory_blocks == 0 {
        return data.is_empty().then_some(res);
    }

    let num_directory_blocks: usize = num_directory_blocks.try_into().ok()?;
    if num_directory_blocks > data.len() {
        return None;
    }
    let directories = &mut res.directories;
    directories.try_reserve(num_directory_blocks).ok()?;

    let data = decode_directory_block(data, directories)?;
    if directories.len() != num_directory_blocks {
        return None;
    }
    let (valid, data) = gix_bitmap::ewah::decode(data).ok()?;
    let (check_only, data) = gix_bitmap::ewah::decode(data).ok()?;
    let (hash_valid, mut data) = gix_bitmap::ewah::decode(data).ok()?;

    if valid.num_bits() > num_directory_blocks
        || check_only.num_bits() > num_directory_blocks
        || hash_valid.num_bits() > num_directory_blocks
    {
        return None;
    }

    check_only.for_each_set_bit(|index| {
        let directory = directories.get_mut(index)?;
        directory.check_only = true;
        Some(())
    })?;
    valid.for_each_set_bit(|index| {
        let directory = directories.get_mut(index)?;
        let (stat, rest) = crate::decode::stat(data)?;
        directory.stat = stat.into();
        data = rest;
        Some(())
    })?;
    hash_valid.for_each_set_bit(|index| {
        let directory = directories.get_mut(index)?;
        let (hash, rest) = data.split_at_checked(hash_len)?;
        data = rest;
        directory.exclude_file_oid = ObjectId::from_bytes_or_panic(hash).into();
        Some(())
    })?;

    // null-byte checked in the beginning
    if data.len() != 1 {
        return None;
    }
    res.into()
}

fn decode_directory_block<'a>(data: &'a [u8], directories: &mut Vec<Directory>) -> Option<&'a [u8]> {
    let (num_untracked, data) = var_int(data)?;
    let (num_dirs, data) = var_int(data)?;
    let (name, mut data) = split_at_byte_exclusive(data, 0)?;
    // Untracked names are encoded as `name\0name\0...`, and we assume names are non-empty:
    // `a\0b\0` is 4 bytes for 2 entries, so each entry needs at least 2 bytes.
    let max_entries_from_remaining_data = data.len() / 2;
    let num_untracked: usize = num_untracked.try_into().ok()?;
    let num_dirs: usize = num_dirs.try_into().ok()?;
    if num_untracked > max_entries_from_remaining_data || num_dirs > max_entries_from_remaining_data {
        return None;
    }
    let mut untracked_entries = Vec::<BString>::new();
    untracked_entries.try_reserve(num_untracked).ok()?;
    for _ in 0..num_untracked {
        let (name, rest) = split_at_byte_exclusive(data, 0)?;
        data = rest;
        untracked_entries.push(name.into());
    }

    let index = directories.len();
    directories.push(Directory {
        name: name.into(),
        untracked_entries,
        sub_directories: {
            let mut sub_directories = Vec::new();
            sub_directories.try_reserve(num_dirs).ok()?;
            sub_directories
        },
        // the following are set later through their bitmaps
        stat: None,
        exclude_file_oid: None,
        check_only: false,
    });

    for _ in 0..num_dirs {
        let subdir_index = directories.len();
        let rest = decode_directory_block(data, directories)?;
        data = rest;
        if directories[index]
            .sub_directories
            .last()
            .is_some_and(|&previous| directories[previous].name >= directories[subdir_index].name)
        {
            return None;
        }
        directories[index].sub_directories.push(subdir_index);
    }

    data.into()
}

#[cfg(test)]
mod tests {
    #[test]
    fn directory_invalidation_respects_collapsed_listings_and_unknown_children() -> gix_error::TestResult {
        let directory = |name: &str, sub_directories| super::Directory {
            name: name.into(),
            untracked_entries: vec!["untracked".into()],
            sub_directories,
            stat: Some(Default::default()),
            exclude_file_oid: None,
            check_only: true,
        };
        for dir_flags in [0, 6] {
            let mut cache = super::UntrackedCache {
                identifier: Default::default(),
                info_exclude: None,
                excludes_file: None,
                exclude_filename_per_dir: ".gitignore".into(),
                dir_flags,
                directories: vec![
                    directory("", vec![1, 2]),
                    directory("affected", Vec::new()),
                    directory("sibling", Vec::new()),
                ],
            };
            let mut ambiguous = cache.clone();
            ambiguous.directories[1].name = "Sibling".into();
            assert!(ambiguous.invalidate_path("sibling/file".into(), true));
            assert!(
                ambiguous.directories.iter().all(|dir| dir.stat.is_none()),
                "both spellings must be scanned even if one matches exactly"
            );
            cache.invalidate_index_path("affected/file".into());
            assert_eq!(
                cache.directories[0].stat.is_some(),
                dir_flags == 0,
                "only collapsed listings require invalidating known ancestors"
            );
            assert!(
                cache.directories[1].stat.is_none()
                    && cache.directories[1].untracked_entries.is_empty()
                    && !cache.directories[1].check_only,
                "the changed directory is invalidated"
            );
            assert!(
                cache.directories[2].stat.is_some()
                    && !cache.directories[2].untracked_entries.is_empty()
                    && cache.directories[2].check_only,
                "unaffected sibling caches are retained"
            );
            cache.invalidate_index_path("new/file".into());
            assert!(
                cache.directories[0].stat.is_none(),
                "an unknown directory invalidates its deepest cached ancestor"
            );
            assert!(
                cache.directories[2].stat.is_some(),
                "unknown children do not discard unaffected siblings"
            );
        }
        Ok(())
    }

    #[test]
    fn varints_cover_single_byte_and_multi_byte_boundaries() -> gix_error::TestResult {
        for (value, expected) in [
            (0, &[0][..]),
            (127, &[127][..]),
            (128, &[0x80, 0][..]),
            (255, &[0x80, 127][..]),
            (256, &[0x81, 0][..]),
        ] {
            let mut data = Vec::new();
            super::write_varint(&mut data, value);
            assert_eq!(data, expected, "UNTR uses Git's offset-style varint encoding");
        }
        for value in [16383, 16384, u32::MAX as usize, usize::MAX] {
            let mut data = Vec::new();
            super::write_varint(&mut data, value);
            let (decoded, rest) = crate::util::var_int(&data).expect("the encoded value fits in a u64");
            assert_eq!(decoded, value as u64, "larger counts retain every bit");
            assert!(rest.is_empty(), "the entire encoded count is consumed");
        }
        Ok(())
    }
}
