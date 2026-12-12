use std::{
    io::Write,
    path::{Path, PathBuf},
};

use bstr::BStr;
use gix_error::{Result, ResultExt, message, validation};
use gix_filter::{
    driver::apply::MaybeDelayed,
    pipeline::convert::{ToWorktreeOutcome, to_worktree},
};
use gix_index::{Entry, entry::Stat};
use gix_object::FindExt;
use gix_worktree::Stack;
use io_close::Close;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Overwrite {
    No,
    Files,
    Any,
}

impl From<bool> for Overwrite {
    fn from(overwrite: bool) -> Self {
        if overwrite { Self::Any } else { Self::No }
    }
}

pub struct Context<'a, Find> {
    pub objects: &'a mut Find,
    pub path_cache: &'a mut Stack,
    pub filters: &'a mut gix_filter::Pipeline,
    pub buf: &'a mut Vec<u8>,
}

/// A delayed result of a long-running filter process, which is made available as stream.
pub struct DelayedFilteredStream<'a> {
    /// The key identifying the driver program
    pub key: gix_filter::driver::Key,
    /// Whether the filesystem supports executable bits.
    pub fs_supports_executable_bit: bool,
    /// The validated path on disk at which the file should be placed.
    pub validated_file_path: PathBuf,
    /// The entry to adjust with the file we will write.
    pub entry: &'a mut gix_index::Entry,
    /// The relative path at which the entry resides (for use when querying the delayed entry).
    pub entry_path: &'a BStr,
}

pub enum Outcome<'a> {
    /// The file was written.
    Written {
        /// The amount of written bytes.
        bytes: usize,
    },
    /// The will be ready later.
    Delayed(DelayedFilteredStream<'a>),
    /// A Windows symlink whose target type is not known yet.
    DelayedSymlink { entry: &'a mut Entry, entry_path: &'a BStr },
}

impl Outcome<'_> {
    /// Return ourselves as (in-memory) bytes if possible.
    pub fn as_bytes(&self) -> Option<usize> {
        match self {
            Outcome::Written { bytes } => Some(*bytes),
            Outcome::Delayed { .. } | Outcome::DelayedSymlink { .. } => None,
        }
    }
}

/// Check out an entry, retaining invalid path or symlink target bytes as `input`
/// [metadata](gix_error::Error::metadata()) if UTF-8 conversion fails.
#[cfg_attr(not(unix), allow(unused_variables))]
pub fn checkout<'entry, Find>(
    entry: &'entry mut Entry,
    entry_path: &'entry BStr,
    Context {
        objects,
        filters,
        path_cache,
        buf,
    }: Context<'_, Find>,
    crate::checkout::chunk::Options {
        fs: gix_fs::Capabilities {
            symlink,
            executable_bit,
            ..
        },
        destination_is_initially_empty,
        overwrite,
        filter_process_delay,
        delay_symlinks,
        ..
    }: crate::checkout::chunk::Options,
) -> Result<Outcome<'entry>>
where
    Find: gix_object::Find,
{
    let dest_relative = gix_path::from_bstr(entry_path)
        .or_raise(|| validation("Could not convert path to UTF8").with_input(entry_path))?;
    let path_cache = path_cache
        .at_path(dest_relative.as_ref(), Some(entry.mode), &*objects)
        .or_error()?;
    let dest = path_cache.path();

    let object_size = match entry.mode {
        gix_index::entry::Mode::FILE | gix_index::entry::Mode::FILE_EXECUTABLE => {
            let obj = (*objects).find_blob(&entry.id, buf).or_raise(|| {
                message!(
                    "object for checkout at {} could not be retrieved from object database",
                    dest.display()
                )
            })?;

            let filtered = filters.convert_to_worktree(
                obj.data,
                entry_path,
                &mut |_, attrs| {
                    path_cache.matching_attributes(attrs);
                },
                to_worktree::Options {
                    can_delay: filter_process_delay,
                    unknown_encoding: to_worktree::UnknownEncoding::Ignore,
                },
            )?;
            let (num_bytes, file, executable_bit_change) = match filtered {
                ToWorktreeOutcome::Unchanged(buf) | ToWorktreeOutcome::Buffer(buf) => {
                    let (mut file, flag) = open_file(
                        dest,
                        destination_is_initially_empty,
                        overwrite,
                        executable_bit,
                        entry.mode,
                    )
                    .or_error()?;
                    file.write_all(buf).or_error()?;
                    (buf.len(), file, flag)
                }
                ToWorktreeOutcome::Process(MaybeDelayed::Immediate(mut filtered)) => {
                    let (mut file, flag) = open_file(
                        dest,
                        destination_is_initially_empty,
                        overwrite,
                        executable_bit,
                        entry.mode,
                    )
                    .or_error()?;
                    let num_bytes = std::io::copy(&mut filtered, &mut file).or_error()? as usize;
                    (num_bytes, file, flag)
                }
                ToWorktreeOutcome::Process(MaybeDelayed::Delayed(key)) => {
                    return Ok(Outcome::Delayed(DelayedFilteredStream {
                        key,
                        fs_supports_executable_bit: executable_bit,
                        validated_file_path: dest.to_owned(),
                        entry,
                        entry_path,
                    }));
                }
            };

            // For possibly existing, overwritten files, we must change the file mode explicitly.
            finalize_entry(entry, file, num_bytes as u64, executable_bit_change)?;
            num_bytes
        }
        gix_index::entry::Mode::SYMLINK => {
            let obj = (*objects).find_blob(&entry.id, buf).or_raise(|| {
                message!(
                    "object for checkout at {} could not be retrieved from object database",
                    dest.display()
                )
            })?;
            if symlink {
                let symlink_destination = gix_path::to_native_path_on_windows(BStr::new(obj.data))
                    .or_raise(|| validation("Could not convert path to UTF8").with_input(obj.data))?;

                // Creating a symlink never follows the destination. Try first so a deferred
                // replacement leaves any existing entry intact until creation is ready.
                let create = |p: &Path| gix_fs::symlink::create(symlink_destination.as_ref(), p);
                let created = if delay_symlinks {
                    gix_fs::symlink::create_or_delay(symlink_destination.as_ref(), dest)
                } else {
                    create(dest).map(|()| true)
                }
                .or_else(|err| {
                    if overwrite != Overwrite::No && gix_fs::symlink::is_collision_error(&err) {
                        try_op_or_unlink(dest, overwrite, create).map(|()| true)
                    } else {
                        Err(err)
                    }
                })
                .or_error()?;
                if !created {
                    return Ok(Outcome::DelayedSymlink { entry, entry_path });
                }
            } else {
                let (mut file, _) =
                    open_file(dest, destination_is_initially_empty, overwrite, false, entry.mode).or_error()?;
                file.write_all(obj.data).or_error()?;
                file.close().or_error()?;
            }

            entry.stat = Stat::from_fs(&gix_index::fs::Metadata::from_path_no_follow(dest).or_error()?).or_error()?;
            obj.data.len()
        }
        gix_index::entry::Mode::DIR => {
            gix_trace::warn!(
                "Skipped sparse directory at \"{entry_path}\" ({id}) as it cannot yet be handled",
                id = entry.id
            );
            0
        }
        gix_index::entry::Mode::COMMIT => {
            gix_trace::warn!(
                "Skipped submodule at \"{entry_path}\" ({id}) as it cannot yet be handled",
                id = entry.id
            );
            0
        }
        _ => unreachable!(),
    };
    Ok(Outcome::Written { bytes: object_size })
}

/// Note that this works only because we assume to not race ourselves when symlinks are involved, and we do this by
/// delaying symlink creation to the end and will always do that sequentially.
/// Other actors replacing leading path components with symlinks can still race these operations.
///
/// Without overwrite permission, the worktree stack delegate rejects terminal symlinks for incremental checkout,
/// while checkout into an empty destination uses exclusive creation.
/// With overwrite permission, Windows checks here instead so a symlink is only removed once the replacement operation is ready.
/// Other platforms rely on no-follow operations and inspect the path only after a collision.
fn try_op_or_unlink<T>(
    path: &Path,
    overwrite: Overwrite,
    op: impl Fn(&Path) -> std::io::Result<T>,
) -> std::io::Result<T> {
    if overwrite == Overwrite::No {
        return op(path);
    }

    #[cfg(windows)]
    {
        match std::fs::symlink_metadata(path) {
            Ok(meta) if meta.file_type().is_symlink() => {
                gix_fs::symlink::remove(path)?;
            }
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
    }

    match op(path) {
        Ok(res) => Ok(res),
        Err(err) if gix_fs::symlink::is_collision_error(&err) => {
            if overwrite == Overwrite::Files {
                crate::discard::remove_file(path)?;
            } else {
                try_unlink_path_recursively(path, &std::fs::symlink_metadata(path)?)?;
            }
            op(path)
        }
        Err(err) => Err(err),
    }
}

fn try_unlink_path_recursively(path: &Path, path_meta: &std::fs::Metadata) -> std::io::Result<()> {
    if path_meta.is_dir() {
        std::fs::remove_dir_all(path)
    } else if path_meta.file_type().is_symlink() {
        gix_fs::symlink::remove(path)
    } else {
        std::fs::remove_file(path)
    }
}

fn open_options(destination_is_initially_empty: bool, overwrite_existing: bool) -> std::fs::OpenOptions {
    let mut options = gix_fs::open_options_no_follow();
    options
        .create_new(destination_is_initially_empty && !overwrite_existing)
        .create(!destination_is_initially_empty || overwrite_existing)
        .write(true)
        // Windows returns a reparse point handle, so open_file() must validate it before truncation.
        .truncate(!cfg!(windows));
    options
}

#[cfg_attr(not(unix), allow(unused_variables))]
pub(crate) fn open_file(
    path: &Path,
    destination_is_initially_empty: bool,
    overwrite: Overwrite,
    fs_supports_executable_bit: bool,
    entry_mode: gix_index::entry::Mode,
) -> std::io::Result<(std::fs::File, ExecutableBitChange)> {
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut options = open_options(
        destination_is_initially_empty || overwrite == Overwrite::Files,
        overwrite == Overwrite::Any,
    );
    #[cfg(unix)]
    let needs_executable_bit = fs_supports_executable_bit && entry_mode == gix_index::entry::Mode::FILE_EXECUTABLE;
    #[cfg(unix)]
    let executable_bit_change =
        if overwrite == Overwrite::Files || needs_executable_bit && destination_is_initially_empty {
            use std::os::unix::fs::OpenOptionsExt;
            if entry_mode == gix_index::entry::Mode::FILE_EXECUTABLE {
                // Apply the umask when creating the file exclusively.
                options.mode(0o777);
            }
            ExecutableBitChange::NoChange
        } else if !fs_supports_executable_bit || destination_is_initially_empty {
            ExecutableBitChange::NoChange
        } else if needs_executable_bit {
            ExecutableBitChange::Set
        } else {
            ExecutableBitChange::Remove
        };
    #[cfg(not(unix))]
    let executable_bit_change = ExecutableBitChange::NoChange;
    try_op_or_unlink(path, overwrite, |p| {
        let file = options.open(p)?;
        #[cfg(windows)]
        if !destination_is_initially_empty || overwrite == Overwrite::Any {
            // Exclusive creation cannot open an existing symlink and needs no truncation.
            // Nonexclusive opens must reject the handle before changing its contents.
            if file.metadata()?.file_type().is_symlink() {
                return Err(std::io::ErrorKind::AlreadyExists.into());
            }
            file.set_len(0)?;
        }
        Ok(file)
    })
    .map(|f| (f, executable_bit_change))
}

/// Close `file` and store its stats in `entry`, possibly adjusting whether `file` is executable.
///
/// `desired_bytes` is the amount of bytes Git thinks the file should have after writing.
pub(crate) fn finalize_entry(
    entry: &mut gix_index::Entry,
    file: std::fs::File,
    desired_bytes: u64,
    #[cfg_attr(not(unix), allow(unused_variables))] executable_bit_change: ExecutableBitChange,
) -> Result {
    // For possibly existing, overwritten files, we must change the file mode explicitly to match the index.
    #[cfg(unix)]
    match executable_bit_change {
        ExecutableBitChange::NoChange => {}
        ExecutableBitChange::Set => adjust_executable_bits(&file, true).or_error()?,
        ExecutableBitChange::Remove => adjust_executable_bits(&file, false).or_error()?,
    }

    let md = &gix_index::fs::Metadata::from_file(&file).or_error()?;
    // A last sanity check: if the file wasn't truncated upon opening, which is good in case something
    // goes wrong during writing, not everything is lost, then after writing the file is smaller than it was
    // before, it needs truncation. We do that here.
    let needs_truncation = md.len() > desired_bytes;
    if needs_truncation {
        file.set_len(desired_bytes).or_error()?;
    }
    // NOTE: we don't call `file.sync_all()` here knowing that some filesystems don't handle this well.
    //       revisit this once there is a bug to fix.
    entry.stat = Stat::from_fs(md).or_error()?;
    file.close().or_error()?;
    Ok(())
}

/// Use `fstat` and, if needed, `fchmod` on a file descriptor to adjust whether a regular file is executable.
///
/// See `adjust_mode_executable_bits` for the exact details of how the mode is transformed.
#[cfg(unix)]
fn adjust_executable_bits(file: &std::fs::File, executable: bool) -> std::io::Result<()> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let old_mode = file.metadata()?.mode();
    let new_mode = adjust_mode_executable_bits(old_mode, executable);
    if old_mode & 0o7777 != new_mode {
        file.set_permissions(std::fs::Permissions::from_mode(new_mode))?;
    }
    Ok(())
}

/// Given the st_mode of a regular file, compute the mode with executable bits safely adjusted.
///
/// When making a file executable, this adds executable bits for whoever has read bits already. When making a file
/// non-executable, it removes all executable bits. It doesn't use the umask. Set-user-ID and set-group-ID bits are
/// unset for safety. The sticky bit is also unset.
///
/// This returns only mode bits, not file type. The return value can be used in chmod or fchmod.
#[cfg(any(unix, test))]
fn adjust_mode_executable_bits(mut mode: u32, executable: bool) -> u32 {
    assert_eq!(mode & 0o170000, 0o100000, "bug in caller if not from a regular file");
    mode &= 0o777; // Clear type, non-rwx mode bits (setuid, setgid, sticky).
    if executable {
        mode |= (mode & 0o444) >> 2; // Let readers also execute.
    } else {
        mode &= !0o111;
    }
    mode
}

#[derive(Clone, Copy)]
pub(crate) enum ExecutableBitChange {
    NoChange,
    #[cfg(unix)]
    Set,
    #[cfg(unix)]
    Remove,
}

#[cfg(test)]
mod tests {
    #[test]
    #[cfg(windows)]
    fn forced_operations_never_receive_terminal_symlinks() -> gix_testtools::TestResult {
        let dir = gix_testtools::tempfile::tempdir()?;
        let target = dir.path().join("target");
        let link = dir.path().join("link");
        std::fs::write(&target, b"untouched")?;
        std::os::windows::fs::symlink_file(&target, &link)?;
        super::try_op_or_unlink(&link, super::Overwrite::Any, |path| {
            match path.symlink_metadata() {
                Ok(meta) => assert!(
                    !meta.file_type().is_symlink(),
                    "the operation must not receive a symlink"
                ),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    insta::allow_duplicates! {
                        insta::assert_debug_snapshot!(gix_testtools::redact_debug_snapshot(&err, &[]), "forced checkout removes the terminal symlink before invoking the operation", @"NotFound");
                    }
                }
                Err(err) => return Err(err),
            }
            Ok(())
        })?;
        assert_eq!(
            std::fs::read(&target)?,
            b"untouched",
            "the symlink target must stay unchanged"
        );
        Ok(())
    }

    #[test]
    #[cfg(any(windows, unix))]
    fn nonexclusive_open_defers_truncation_until_handle_validation() -> gix_testtools::TestResult {
        use std::io::Write;

        #[cfg(target_os = "macos")]
        assert_eq!(
            super::super::Options::new(gix_filter::Pipeline::new(
                Default::default(),
                gix_testtools::object_hash(),
                Default::default(),
            ))
            .thread_limit(),
            Some(gix_parallel::num_threads(None).min(4)),
            "automatic macOS checkout uses at most four workers"
        );

        let dir = gix_testtools::tempfile::tempdir()?;
        let path = dir.path().join("file");
        let original_contents = b"longer original contents";
        for (destination_is_initially_empty, overwrite_existing) in [(false, false), (false, true), (true, true)] {
            std::fs::write(&path, original_contents)?;
            let file = super::open_options(destination_is_initially_empty, overwrite_existing).open(&path)?;
            assert_eq!(
                file.metadata()?.len(),
                if cfg!(windows) {
                    original_contents.len() as u64
                } else {
                    0
                },
                "Windows defers truncation until handle validation; Unix truncates during the no-follow open"
            );
            drop(file);
            std::fs::write(&path, original_contents)?;

            let (mut file, _) = super::open_file(
                &path,
                destination_is_initially_empty,
                overwrite_existing.into(),
                false,
                gix_index::entry::Mode::FILE,
            )?;
            assert_eq!(file.metadata()?.len(), 0, "validated regular files must be truncated");
            file.write_all(b"new")?;
            drop(file);
            assert_eq!(std::fs::read(&path)?, b"new", "old trailing contents must not survive");
        }
        Ok(())
    }

    #[test]
    #[cfg(any(windows, unix))]
    fn terminal_symlinks_created_after_precheck_are_rejected_or_replaced() -> gix_testtools::TestResult {
        use std::{
            io::Write,
            sync::atomic::{AtomicUsize, Ordering},
        };

        let dir = gix_testtools::tempfile::tempdir()?;
        if !gix_fs::Capabilities::probe_dir(dir.path()).symlink {
            return Ok(());
        }
        for overwrite_existing in [false, true] {
            for target_exists in [false, true] {
                let case = gix_testtools::tempfile::tempdir_in(dir.path())?;
                let target = case.path().join("target");
                let link = case.path().join("link");
                if target_exists {
                    std::fs::write(&target, b"untouched")?;
                }
                let attempts = AtomicUsize::new(0);
                let result = super::try_op_or_unlink(&link, overwrite_existing.into(), |path| {
                    // Insert the link just before opening, after Windows' forced-checkout precheck.
                    // Unix has no precheck: O_NOFOLLOW must reject the link during the open itself.
                    if attempts.fetch_add(1, Ordering::Relaxed) == 0 {
                        gix_fs::symlink::create(&target, path)?;
                    }
                    super::open_file(path, false, super::Overwrite::No, false, gix_index::entry::Mode::FILE)
                        .map(|(file, _)| file)
                });

                if overwrite_existing {
                    let mut file = result?;
                    assert!(
                        file.metadata()?.is_file(),
                        "the retried open must return a regular file"
                    );
                    file.write_all(b"replacement")?;
                    drop(file);
                    assert_eq!(
                        attempts.load(Ordering::Relaxed),
                        2,
                        "the collision must trigger one retry"
                    );
                    assert!(
                        link.symlink_metadata()?.is_file(),
                        "forced checkout must replace the link"
                    );
                    assert_eq!(std::fs::read(&link)?, b"replacement", "only the replacement is written");
                } else {
                    let err = result.expect_err("a terminal symlink must be rejected before truncation or writing");
                    assert!(
                        gix_fs::symlink::is_collision_error(&err),
                        "Unix no-follow errors and Windows rejected handles must be recognized as collisions: {err}"
                    );
                    #[cfg(windows)]
                    assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists, "symlinks are collisions");
                    assert_eq!(
                        attempts.load(Ordering::Relaxed),
                        1,
                        "non-forced checkout must not retry"
                    );
                    assert_eq!(
                        std::fs::read_link(&link)?,
                        target,
                        "the rejected link must remain unchanged"
                    );
                }
                if target_exists {
                    assert_eq!(
                        std::fs::read(&target)?,
                        b"untouched",
                        "the target must not be truncated or written"
                    );
                } else {
                    assert!(
                        !target.try_exists()?,
                        "opening a dangling link must not create its target"
                    );
                }
            }
        }
        Ok(())
    }

    #[test]
    fn let_readers_execute() {
        let cases = [
            // Common cases:
            (0o100755, 0o755),
            (0o100644, 0o755),
            (0o100750, 0o750),
            (0o100640, 0o750),
            (0o100700, 0o700),
            (0o100600, 0o700),
            (0o100775, 0o775),
            (0o100664, 0o775),
            (0o100770, 0o770),
            (0o100660, 0o770),
            (0o100764, 0o775),
            (0o100760, 0o770),
            // Less common:
            (0o100674, 0o775),
            (0o100670, 0o770),
            (0o100000, 0o000),
            (0o100400, 0o500),
            (0o100440, 0o550),
            (0o100444, 0o555),
            (0o100462, 0o572),
            (0o100242, 0o252),
            (0o100167, 0o177),
            // With set-user-ID, set-group-ID, and sticky bits:
            (0o104755, 0o755),
            (0o104644, 0o755),
            (0o102755, 0o755),
            (0o102644, 0o755),
            (0o101755, 0o755),
            (0o101644, 0o755),
            (0o106755, 0o755),
            (0o106644, 0o755),
            (0o104750, 0o750),
            (0o104640, 0o750),
            (0o102750, 0o750),
            (0o102640, 0o750),
            (0o101750, 0o750),
            (0o101640, 0o750),
            (0o106750, 0o750),
            (0o106640, 0o750),
            (0o107644, 0o755),
            (0o107000, 0o000),
            (0o106400, 0o500),
            (0o102462, 0o572),
        ];
        for (st_mode, expected) in cases {
            let actual = super::adjust_mode_executable_bits(st_mode, true);
            assert_eq!(
                actual, expected,
                "{st_mode:06o} should become {expected:04o}, became {actual:04o}"
            );
        }
    }

    #[test]
    fn no_one_executes() {
        let cases = [
            (0o100755, 0o644),
            (0o100750, 0o640),
            (0o100700, 0o600),
            (0o100111, 0o000),
            (0o100571, 0o460),
            (0o107755, 0o644),
        ];
        for (st_mode, expected) in cases {
            let actual = super::adjust_mode_executable_bits(st_mode, false);
            assert_eq!(
                actual, expected,
                "{st_mode:06o} should become {expected:04o}, became {actual:04o}"
            );
        }
    }

    #[test]
    #[should_panic]
    fn let_readers_execute_panics_on_directory() {
        super::adjust_mode_executable_bits(0o040644, true);
    }

    #[test]
    #[should_panic]
    fn let_readers_execute_should_panic_on_symlink() {
        super::adjust_mode_executable_bits(0o120644, true);
    }
}
