use gix_error::{ExnResult, Result, bail};
use std::{
    path::Path,
    slice::Chunks,
    sync::atomic::{AtomicUsize, Ordering},
};

use bstr::BStr;
use filetime::FileTime;
use gix_error::{ErrorExt, ResultExt, message};
use gix_filter::pipeline::{CrlfRoundTripCheck, convert::ToGitOutcome};
use gix_fs::symlink::Junctions;
use gix_object::FindExt;
use gix_parallel::{Reduce, ThreadPool};

#[cfg(windows)]
use crate::fscache::{CachedMetadata, FsCache};
use crate::index_as_worktree::types::ConflictIndexEntry;
use crate::{
    AtomicU64, EntryError, SymlinkCheck,
    index_as_worktree::{
        Change, Conflict, Context, EntryStatus, FsMonitor, Outcome, VisitEntry, traits,
        traits::{CompareBlobs, SubmoduleStatus, read_data::Stream},
        types::Options,
    },
};

/// Calculates the changes that need to be applied to an `index` to match the state of the `worktree` and makes them
/// observable in `collector`, along with information produced by `compare` which gets to see blobs that may have changes, and
/// `submodule` which can take a look at submodules in detail to produce status information (BASE version if its conflicting).
/// `options` are used to configure the operation.
///
/// Note `worktree` must be the root path of the worktree, not a path inside of the worktree.
/// On Windows, the scan treats junctions at indexed paths and their ancestors as directories, as Git for Windows does.
///
/// Note that `index` may require changes to be up-to-date with the working tree and avoid expensive computations by updating
/// respective entries with stat information from the worktree, and its timestamp is adjusted to the current time for which it
/// will be considered fresh. All changes that would be applied to the index are delegated to the caller, which receives these
/// as [`EntryStatus`].
/// The `pathspec` is used to determine which index entries to check for status in the first place.
///
/// `objects` is used to access the version of an object in the object database for direct comparison.
/// `should_interrupt` requests cancellation when it returns `true`. The outcome counts the entries
/// processed so far. Failures while checking an entry go to [`VisitEntry::visit_entry_error`],
/// unless the scan or the check was cancelled. A collector that continues after a failure must preserve
/// the index timestamp to keep racy entries detectable.
///
/// **It's important to note that the `index` should have its [timestamp updated](gix_index::State::set_timestamp()) with a timestamp
/// from just before making this call *if* [entries were updated](Outcome::entries_to_update)**
///
/// ### Note
///
/// Technically, this function does more as it also provides additional information, like whether a file has conflicts,
/// and files that were added with `git add` are shown as a special as well. It also provides updates to entry filesystem
/// stats like `git status` would if it had to determine the hash.
/// If that happened, the index should be written back after updating the entries with these updated stats, see [Outcome::skipped].
///
/// Thus, some care has to be taken to do the right thing when letting the index match the worktree by evaluating the changes observed
/// by the `collector`.
#[expect(clippy::too_many_arguments)]
pub fn index_as_worktree<'index, T, U, Find>(
    index: &'index gix_index::State,
    worktree: &Path,
    collector: &mut impl VisitEntry<'index, ContentChange = T, SubmoduleStatus = U>,
    compare: impl CompareBlobs<Output = T> + Send + Clone,
    submodule: impl SubmoduleStatus<Output = U> + Send + Clone,
    objects: Find,
    progress: &mut dyn gix_utils::progress::Progress,
    ctx: Context<'_>,
    should_interrupt: impl Fn() -> bool + Sync,
    options: Options,
) -> Result<Outcome>
where
    T: Send,
    U: Send,
    Find: gix_object::Find + Send + Clone,
{
    index_as_worktree_inner(
        index,
        worktree,
        collector,
        compare,
        submodule,
        objects,
        progress,
        ctx,
        should_interrupt,
        options,
        None,
    )
}

#[expect(clippy::too_many_arguments)]
pub(crate) fn index_as_worktree_inner<'index, T, U, Find>(
    index: &'index gix_index::State,
    worktree: &Path,
    collector: &mut impl VisitEntry<'index, ContentChange = T, SubmoduleStatus = U>,
    compare: impl CompareBlobs<Output = T> + Send + Clone,
    submodule: impl SubmoduleStatus<Output = U> + Send + Clone,
    objects: Find,
    progress: &mut dyn gix_utils::progress::Progress,
    Context {
        pathspec,
        stack,
        filter,
        fsmonitor,
    }: Context<'_>,
    should_interrupt: impl Fn() -> bool + Sync,
    options: Options,
    directory_stats: Option<&gix_parallel::Mutable<crate::DirectoryStats>>,
) -> Result<Outcome>
where
    T: Send,
    U: Send,
    Find: gix_object::Find + Send + Clone,
{
    if fsmonitor.is_some_and(|monitor| monitor.valid.len() != index.entries().len()) {
        bail!(message("Filesystem-monitor validity must match the index entry count"));
    }
    // the order is absolutely critical here we use the old timestamp to detect racy index entries
    // (modified at or after the last index update) during the index update we then set those
    // entries size to 0 (see below) to ensure they keep showing up as racy and reset the timestamp.
    let timestamp = index.timestamp();
    let range = index
        .prefixed_entries_range(pathspec.common_prefix())
        .unwrap_or(0..index.entries().len());

    let (entries, path_backing) = (index.entries(), index.path_backing());
    let mut num_entries = entries.len();
    let entry_index_offset = range.start;
    let entries = &entries[range];
    // Small pathspec ranges are common in submodules. Aim for at least 500 entries per worker.
    const ENTRIES_PER_WORKER: usize = 500;
    let worker_limit = options
        .thread_pool
        .as_ref()
        .map_or(1, ThreadPool::size)
        .min((entries.len() / ENTRIES_PER_WORKER).max(1));
    let (chunk_size, _, workers) = gix_parallel::optimize_chunk_size_and_thread_limit(
        ENTRIES_PER_WORKER,
        entries.len().into(),
        Some(worker_limit),
        None,
    );
    let chunk_size =
        if cfg!(windows) && options.fscache && fsmonitor.is_none() && directory_stats.is_some() && workers > 1 {
            // The directory walk waits for these stats. Keep neighboring paths together so a worker
            // can reuse its directory listings and checked parents.
            chunk_size.max(entries.len().div_ceil(workers))
        } else {
            chunk_size
        };

    let _span = gix_trace::detail!(
        "gix_status::index_as_worktree",
        num_entries = entries.len(),
        chunk_size = chunk_size,
        workers = workers
    );

    let entries_skipped_by_common_prefix = num_entries - entries.len();
    let (skipped_by_pathspec, entries_to_update) = Default::default();
    let symlink_metadata_calls = AtomicUsize::new(0);
    let skipped_by_entry_flags = AtomicUsize::default();
    let (worktree_bytes, worktree_reads, odb_bytes, odb_reads, racy_clean) = Default::default();

    num_entries = entries.len();
    progress.init(entries.len().into(), gix_utils::progress::count("files"));
    let count = progress.counter();

    let new_state = {
        let options = &options;
        let skipped_by_pathspec = &skipped_by_pathspec;
        let entries_to_update = &entries_to_update;
        let (racy_clean, worktree_bytes) = (&racy_clean, &worktree_bytes);
        let (worktree_reads, odb_bytes, odb_reads) = (&worktree_reads, &odb_bytes, &odb_reads);
        move |_| {
            let mut path_stack = SymlinkCheck::new(worktree.into(), Junctions::Allow);
            if cfg!(target_os = "macos") && options.fscache && directory_stats.is_some() {
                path_stack.directory_stats = Some(Vec::new());
            }
            (
                State {
                    buf: Vec::new(),
                    buf2: Vec::new(),
                    attr_stack: stack,
                    worktree,
                    path_stack,
                    timestamp,
                    path_backing,
                    filter,
                    options,
                    fsmonitor,
                    #[cfg(windows)]
                    fscache: options.fscache.then(|| {
                        let mut cache = FsCache::new(worktree);
                        cache.paths.directory_stats = directory_stats.map(|_| Vec::new());
                        cache
                    }),

                    skipped_by_pathspec,
                    skipped_by_entry_flags: 0,
                    symlink_metadata_calls: 0,
                    metadata_permit: None,
                    entries_to_update,
                    racy_clean,
                    worktree_reads,
                    worktree_bytes,
                    odb_reads,
                    odb_bytes,
                },
                compare,
                submodule,
                objects,
                pathspec,
            )
        }
    };
    let interrupted = &should_interrupt;
    ThreadPool::in_parallel(
        options.thread_pool.as_ref(),
        OffsetIter {
            inner: entries.chunks(chunk_size),
            offset: entry_index_offset,
        }
        .take_while(|_| !interrupted()),
        workers,
        new_state,
        |(entry_offset, chunk_entries), (state, blobdiff, submdule, objects, pathspec)| {
            let all_entries = index.entries();
            let mut out = Vec::new();
            let mut idx = 0;
            let mut processed = 0;
            while let Some(entry) = chunk_entries.get(idx) {
                // Allow a cooperative early-out *within* a chunk: once `should_interrupt` is set
                // (e.g. by a caller that only needs to know whether *any* change exists, like
                // `Repository::is_dirty`), stop promptly instead of finishing the whole chunk.
                // Without this, an in-flight chunk would run to completion (~several hundred entries)
                // even after another worker already found the first change.
                if interrupted() {
                    break;
                }
                let absolute_entry_index = entry_offset + idx;
                if idx == 0 && entry.stage_raw() != 0 {
                    let offset = entry_offset.checked_sub(1).and_then(|prev_idx| {
                        let prev_entry = &all_entries[prev_idx];
                        let entry_path = entry.path_in(state.path_backing);
                        if prev_entry.stage_raw() == 0 || prev_entry.path_in(state.path_backing) != entry_path {
                            // prev_entry (in previous chunk) does not belong to our conflict
                            return None;
                        }
                        Conflict::try_from_entry(all_entries, state.path_backing, absolute_entry_index, entry_path)
                            .map(|(_conflict, offset, _entries)| offset)
                    });
                    if let Some(entries_to_skip_as_conflict_originates_in_previous_chunk) = offset {
                        // skip current entry as it's done, along with following conflict entries
                        idx += entries_to_skip_as_conflict_originates_in_previous_chunk + 1;
                        continue;
                    }
                }
                let skipped_before = state.skipped_by_entry_flags;
                let res = state.process(
                    all_entries,
                    entry,
                    absolute_entry_index,
                    pathspec,
                    blobdiff,
                    submdule,
                    objects,
                    &mut idx,
                );
                idx += 1;
                if state.skipped_by_entry_flags == skipped_before {
                    processed += 1;
                    // Keep reporting during slow chunks without contending on the counter for each cached stat.
                    if processed == 32 {
                        count.fetch_add(processed, Ordering::Relaxed);
                        processed = 0;
                    }
                }
                if let Some(res) = res {
                    out.push(res);
                }
            }
            state.metadata_permit = None;
            let metadata_calls = std::mem::take(&mut state.symlink_metadata_calls);
            if metadata_calls != 0 {
                symlink_metadata_calls.fetch_add(metadata_calls, Ordering::Relaxed);
            }
            let skipped = std::mem::take(&mut state.skipped_by_entry_flags);
            if skipped != 0 {
                skipped_by_entry_flags.fetch_add(skipped, Ordering::Relaxed);
            }
            if processed + skipped != 0 {
                count.fetch_add(processed + skipped, Ordering::Relaxed);
            }
            #[cfg(windows)]
            let observed = state
                .fscache
                .as_mut()
                .and_then(|cache| cache.paths.directory_stats.as_mut());
            #[cfg(not(windows))]
            let observed = state.path_stack.directory_stats.as_mut();
            if let (Some(directory_stats), Some(observed)) = (directory_stats, observed)
                && !observed.is_empty()
            {
                let mut stats = gix_parallel::lock(directory_stats);
                for (path, stat) in observed.drain(..) {
                    let previous = stats.0.entry(path).or_insert(Some(stat));
                    if *previous != Some(stat) {
                        *previous = None;
                    }
                }
            }
            out
        },
        ReduceChange {
            collector,
            entries: index.entries(),
            interrupted,
        },
    )?;

    Ok(Outcome {
        entries_to_process: num_entries,
        entries_processed: count.load(Ordering::Relaxed),
        entries_skipped_by_common_prefix,
        entries_skipped_by_pathspec: skipped_by_pathspec.load(Ordering::Relaxed),
        entries_skipped_by_entry_flags: skipped_by_entry_flags.load(Ordering::Relaxed),
        entries_to_update: entries_to_update.load(Ordering::Relaxed),
        symlink_metadata_calls: symlink_metadata_calls.load(Ordering::Relaxed),
        racy_clean: racy_clean.load(Ordering::Relaxed),
        worktree_files_read: worktree_reads.load(Ordering::Relaxed),
        worktree_bytes: worktree_bytes.load(Ordering::Relaxed),
        odb_objects_read: odb_reads.load(Ordering::Relaxed),
        odb_bytes: odb_bytes.load(Ordering::Relaxed),
    })
}

struct State<'a, 'b> {
    buf: Vec<u8>,
    buf2: Vec<u8>,
    timestamp: FileTime,
    worktree: &'a Path,
    /// Checks ancestors before obtaining leaf metadata, reusing the shared prefix between paths.
    path_stack: SymlinkCheck,
    /// This is the expensive stack that will need to check for `.gitattributes` files each time
    /// it changes directory. It's only used when we know we have to read a worktree file, which in turn
    /// requires attributes to drive the filter configuration.
    attr_stack: gix_worktree::Stack,
    filter: gix_filter::Pipeline,
    path_backing: &'b gix_index::PathStorageRef,
    options: &'a Options,
    fsmonitor: Option<FsMonitor<'a>>,
    /// Optional lazy worktree stats cache for faster status checks on Windows.
    /// Lookups happen before falling back to per-file syscalls.
    #[cfg(windows)]
    fscache: Option<FsCache>,

    skipped_by_pathspec: &'a AtomicUsize,
    skipped_by_entry_flags: usize,
    symlink_metadata_calls: usize,
    metadata_permit: Option<gix_parallel::MetadataPermit<'a>>,
    entries_to_update: &'a AtomicUsize,
    racy_clean: &'a AtomicUsize,
    worktree_bytes: &'a AtomicU64,
    worktree_reads: &'a AtomicUsize,
    odb_bytes: &'a AtomicU64,
    odb_reads: &'a AtomicUsize,
}

type StatusResult<'index, T, U> =
    ExnResult<(&'index gix_index::Entry, usize, &'index BStr, EntryStatus<T, U>), EntryError>;

impl<'index> State<'_, 'index> {
    #[expect(clippy::too_many_arguments)]
    fn process<T, U, Find>(
        &mut self,
        entries: &'index [gix_index::Entry],
        entry: &'index gix_index::Entry,
        entry_index: usize,
        pathspec: &mut gix_pathspec::Search,
        diff: &mut impl CompareBlobs<Output = T>,
        submodule: &mut impl SubmoduleStatus<Output = U>,
        objects: &Find,
        outer_entry_index: &mut usize,
    ) -> Option<StatusResult<'index, T, U>>
    where
        Find: gix_object::Find,
    {
        let can_use_fsmonitor = entry.stage_raw() == 0
            && !entry.mode.is_submodule()
            && !entry.flags.contains(gix_index::entry::Flags::INTENT_TO_ADD);
        let fsmonitor_valid = self.fsmonitor.and_then(|monitor| monitor.valid.get(entry_index));
        if entry.flags.intersects(
            gix_index::entry::Flags::UPTODATE
                | gix_index::entry::Flags::SKIP_WORKTREE
                | gix_index::entry::Flags::ASSUME_VALID,
        ) || (can_use_fsmonitor && fsmonitor_valid.is_some_and(|valid| valid.load(Ordering::Relaxed)))
        {
            self.skipped_by_entry_flags += 1;
            return None;
        }
        let path = entry.path_in(self.path_backing);
        let is_excluded = match pathspec.pattern_matching_relative_path(
            path,
            Some(entry.mode.is_submodule()),
            &mut |relative_path, _, is_dir, out| {
                self.attr_stack.collect_attributes(relative_path, is_dir, objects, out)
            },
        ) {
            Ok(matched) => matched.is_none_or(|m| m.is_excluded()),
            Err(err) => {
                return Some(Err(err.and_raise_typed(EntryError::at(
                    self.worktree,
                    path,
                    Some(entry_index),
                    "match pathspec",
                ))));
            }
        };

        if is_excluded {
            self.skipped_by_pathspec.fetch_add(1, Ordering::Relaxed);
            return None;
        }
        let status = if entry.stage_raw() != 0 {
            Ok(
                Conflict::try_from_entry(entries, self.path_backing, entry_index, path).map(
                    |(conflict, offset, entries)| {
                        *outer_entry_index += offset; // let out loop skip over entries related to the conflict
                        EntryStatus::Conflict {
                            summary: conflict,
                            entries: Box::new({
                                let mut a: [Option<ConflictIndexEntry>; 3] = Default::default();
                                let src = entries.into_iter().map(|e| e.map(ConflictIndexEntry::from));
                                for (a, b) in a.iter_mut().zip(src) {
                                    *a = b;
                                }
                                a
                            }),
                        }
                    },
                ),
            )
        } else {
            self.compute_status(entry, entry_index, path, diff, submodule, objects)
        };
        if can_use_fsmonitor
            && matches!(status, Ok(None | Some(EntryStatus::NeedsUpdate(_))))
            && let Some(monitor) = self.fsmonitor
        {
            monitor.valid[entry_index].store(true, Ordering::Relaxed);
            monitor.changed.store(true, Ordering::Relaxed);
        }
        status
            .transpose()
            .map(|res| res.map(|status| (entry, entry_index, path, status)))
    }

    /// # On how racy-git is handled here
    ///
    /// Basically the racy detection is a safety mechanism that ensures we can always just compare the stat
    /// information between index and worktree and if they match we don't need to look at the content.
    /// This usually just works but if a file updates quickly we could run into the following situation:
    ///
    /// * save file version `A` from disk into worktree (git add)
    /// * file is changed so fast that the mtime doesn't change - *we only looks at seconds by default*
    /// * file contents change but file-size stays the same, so `"foo" -> "bar"` has the same size but different content
    ///
    /// Now both `mtime` and `size`, and all other stat information, is the same but the file has actually changed.
    /// This case is called *racily clean*. *The file should show up as changed but due to a data race it doesn't.*
    /// This is the racy git problem.
    ///
    /// To solve this we do the following trick: Whenever we modify the index, which includes `git status`, we save the
    /// current timestamp before the modification starts. This timestamp fundamentally represents a checkpoint of sorts.
    /// We "promise" ourselves that after the modification finishes all entries modified before this timestamp have the
    /// racy git problem resolved.
    ///
    /// So now when we modify the index we must resolve the racy git problem somehow. To do that we only need to look at
    /// unchanged entries. Changed entries are not interesting since they are already showing up as changed anyway so there
    /// isn't really a race-condition to worry about. This also explains why removing the `return` here doesn't have an apparent effect.
    /// This entire branch here is just the optimization of "don't even look at index entries where the stat hasn't changed".
    /// If we don't have this optimization the result shouldn't change, our status implementation will just be super slow :D
    ///
    /// We calculate whether this change is `racy_clean`, so if the last `timestamp` is before or the same as the `mtime` of the entry
    /// which is what `new_stat.is_racy(..)` does in the branch, and only if we are sure that there is no race condition
    /// do we `return` early. Since we don't `return` early we just do a full content comparison below,
    /// which always yields the correct result, there is no race condition there.
    ///
    /// If a file showed up as racily clean and didn't change then we don't need to do anything. After this status check is
    /// complete and the file won't show up as racily clean anymore, since it's mtime is now before the new timestamp.
    /// However, if the file did actually change then we really ran into one of those rare race conditions in that case we,
    /// and git does the same, set the size of the file in the index to 0. This will always make the file show up as changed.
    /// This adds the need to treat all files of size 0 in the index as changed. This is not quite right of course because 0 sized files
    /// could be entirely valid and unchanged. Therefore this only applies if the oid doesn't match the oid of an empty file,
    /// which is a constant.
    ///
    /// Adapted from [here](https://github.com/GitoxideLabs/gitoxide/pull/805#discussion_r1164676777).
    fn compute_status<T, U, Find>(
        &mut self,
        entry: &gix_index::Entry,
        entry_index: usize,
        rela_path: &BStr,
        diff: &mut impl CompareBlobs<Output = T>,
        submodule: &mut impl SubmoduleStatus<Output = U>,
        objects: &Find,
    ) -> ExnResult<Option<EntryStatus<T, U>>, EntryError>
    where
        Find: gix_object::Find,
    {
        let failure = |operation| EntryError::at(self.worktree, rela_path, Some(entry_index), operation);
        // Acquire metadata. On Windows we consult the cached metadata first and
        // only fall back to a syscall on miss; on other platforms per-file
        // `lstat` is already fast, so we just do the syscall directly.
        #[cfg(windows)]
        let cached = self.fscache.as_mut().and_then(|c| c.get(rela_path));
        #[cfg(windows)]
        let cached = cached.map(WorktreeMetadata::Cached);
        #[cfg(not(windows))]
        let cached = None;
        let live;
        let (metadata, verified_path) = if let Some(cached) = cached {
            (cached, None)
        } else {
            // Amortize one reservation across consecutive live lookups in a chunk.
            // Monitor hits require no reservation. Never hold one across nested work.
            if self.metadata_permit.is_none()
                && let Some(pool) = &self.options.thread_pool
            {
                self.metadata_permit = Some(pool.acquire_metadata());
            }
            let Some(path) = verified_worktree_path(&mut self.path_stack, rela_path, failure)? else {
                return Ok(Some(Change::Removed.into()));
            };
            self.symlink_metadata_calls += 1;
            live = match gix_index::fs::Metadata::from_path_no_follow(path) {
                Ok(md) => md,
                Err(err) if gix_fs::io_err::is_not_found(err.kind(), err.raw_os_error()) => {
                    return Ok(Some(Change::Removed.into()));
                }
                Err(err) => return Err(err.and_raise_typed(failure("read worktree metadata"))),
            };
            (WorktreeMetadata::Live(&live), Some(path))
        };

        // Handle directory: index entries are normally only for files/symlinks.
        // If a file turned into a directory it was removed.
        // The only exception here are submodules which are part of the index despite being directories.
        let is_dir = metadata.is_dir();
        #[cfg(windows)]
        let (is_dir, verified_path) = if !is_dir && metadata.is_symlink() {
            let path = match verified_path {
                Some(path) => path,
                None => match verified_worktree_path(&mut self.path_stack, rela_path, failure)? {
                    Some(path) => path,
                    None => return Ok(Some(Change::Removed.into())),
                },
            };
            (gix_fs::symlink::is_directory_junction(path), Some(path))
        } else {
            (is_dir, verified_path)
        };
        if is_dir {
            if entry.mode.is_submodule() {
                if verified_path.is_none()
                    && verified_worktree_path(&mut self.path_stack, rela_path, failure)?.is_none()
                {
                    return Ok(Some(Change::Removed.into()));
                }
                self.metadata_permit = None;
                let status = submodule
                    .status(entry, rela_path, self.options.thread_pool.as_ref())
                    .or_raise_typed(|| failure("determine submodule status"))?;
                return Ok(status.map(|status| Change::SubmoduleModification(status).into()));
            } else {
                return Ok(Some(Change::Removed.into()));
            }
        }

        if entry.flags.contains(gix_index::entry::Flags::INTENT_TO_ADD) {
            return Ok(Some(EntryStatus::IntentToAdd));
        }

        let new_stat = metadata
            .stat()
            .or_raise(|| message("The clock was off when reading file metadata"))
            .or_raise_typed(|| failure("read worktree timestamp"))?;

        let mode_change = metadata.mode_change(entry.mode, &self.options.fs);
        let executable_bit_changed = match mode_change {
            Some(gix_index::entry::mode::Change::Type { new_mode }) => {
                return Ok(Some(
                    Change::Type {
                        worktree_mode: new_mode,
                    }
                    .into(),
                ));
            }
            Some(gix_index::entry::mode::Change::ExecutableBit) => true,
            None => false,
        };

        // We implement racy-git. See racy-git.txt in the git documentation for detailed documentation.
        //
        // A file is racy if:
        // 1. Its `mtime` is at or after the last index timestamp and its entry stat information
        //   matches the on-disk file, but the file contents are actually modified
        // 2. Its size is 0 (set after detecting a file was racy previously)
        //
        // The first case is detected below by checking the timestamp if the file is marked unmodified.
        // The second case is usually detected either because the on-disk file is not empty, hence
        // the basic stat match fails, or by checking whether the size doesn't fit the oid.
        let mut racy_clean = false;
        if !executable_bit_changed
            && new_stat.matches(&entry.stat, self.options.stat)
            // A smudged size of zero can match a file that was truncated after it was staged.
            && (entry.stat.size == 0) == entry.id.is_empty_blob()
        {
            racy_clean = new_stat.is_racy(self.timestamp, self.options.stat);
            if !racy_clean {
                return Ok(None);
            } else {
                self.racy_clean.fetch_add(1, Ordering::Relaxed);
            }
        }

        self.metadata_permit = None;
        let worktree_path = match verified_path {
            Some(path) => path,
            None => match verified_worktree_path(&mut self.path_stack, rela_path, failure)? {
                Some(path) => path,
                None => return Ok(Some(Change::Removed.into())),
            },
        };
        self.buf.clear();
        self.buf2.clear();
        let file_size_bytes = if cfg!(windows) && metadata.is_symlink() {
            // symlinks on Windows seem to have a length of zero, so just pretend
            // they have the correct length to avoid short-cutting, and enforce a full buffer check.
            u64::from(entry.stat.size)
        } else {
            metadata.len()
        };
        #[cfg(windows)]
        let mut new_stat = new_stat;
        let fetch_data = ReadDataImpl {
            buf: &mut self.buf,
            path: worktree_path,
            rela_path,
            entry,
            file_len: file_size_bytes,
            filter: &mut self.filter,
            attr_stack: &mut self.attr_stack,
            core_symlinks:
            // If this is legitimately a symlink, then pretend symlinks are enabled as the option seems stale.
            // Otherwise, respect the option.
            if metadata.is_symlink()
                && entry.mode.to_tree_entry_mode().map(|m| m.kind()) == Some(gix_object::tree::EntryKind::Link)
            {
                true
            } else {
                self.options.fs.symlink
            },
            id: &entry.id,
            objects,
            worktree_reads: self.worktree_reads,
            worktree_bytes: self.worktree_bytes,
            odb_reads: self.odb_reads,
            #[cfg(windows)]
            symlink_size: &mut new_stat.size,
            odb_bytes: self.odb_bytes,
        };
        let content_change = diff
            .compare_blobs(entry, file_size_bytes, fetch_data, &mut self.buf2)
            .or_raise_typed(|| failure("compare worktree file"))?;
        // This file is racy clean! Set the size to 0 so we keep detecting this as the file is updated.
        if content_change.is_some() || executable_bit_changed {
            let set_entry_stat_size_zero = content_change.is_some() && racy_clean;
            Ok(Some(
                Change::Modification {
                    executable_bit_changed,
                    content_change,
                    set_entry_stat_size_zero,
                }
                .into(),
            ))
        } else if racy_clean || new_stat != entry.stat {
            self.entries_to_update.fetch_add(1, Ordering::Relaxed);
            Ok(Some(EntryStatus::NeedsUpdate(new_stat)))
        } else {
            Ok(None)
        }
    }
}

enum WorktreeMetadata<'a> {
    Live(&'a gix_index::fs::Metadata),
    #[cfg(windows)]
    Cached(&'a CachedMetadata),
}

impl WorktreeMetadata<'_> {
    fn is_dir(&self) -> bool {
        match self {
            Self::Live(metadata) => metadata.is_dir(),
            #[cfg(windows)]
            Self::Cached(metadata) => metadata.file_type.is_dir(),
        }
    }

    fn is_symlink(&self) -> bool {
        match self {
            Self::Live(metadata) => metadata.is_symlink(),
            #[cfg(windows)]
            Self::Cached(metadata) => metadata.file_type.is_symlink(),
        }
    }

    fn len(&self) -> u64 {
        match self {
            Self::Live(metadata) => metadata.len(),
            #[cfg(windows)]
            Self::Cached(metadata) => metadata.size,
        }
    }

    fn stat(&self) -> std::result::Result<gix_index::entry::Stat, std::time::SystemTimeError> {
        match self {
            Self::Live(metadata) => gix_index::entry::Stat::from_fs(metadata),
            #[cfg(windows)]
            Self::Cached(metadata) => Ok(metadata.stat()),
        }
    }

    fn mode_change(
        &self,
        mode: gix_index::entry::Mode,
        caps: &gix_fs::Capabilities,
    ) -> Option<gix_index::entry::mode::Change> {
        match self {
            Self::Live(metadata) => mode.change_to_match_fs(metadata, caps.symlink, caps.executable_bit),
            #[cfg(windows)]
            Self::Cached(metadata) => mode.change_to_match_fs_with_values(
                metadata.file_type.is_file(),
                metadata.file_type.is_dir(),
                metadata.file_type.is_symlink(),
                false,
                caps.symlink,
                caps.executable_bit,
            ),
        }
    }
}

struct ReduceChange<'a, 'index, T: VisitEntry<'index>> {
    collector: &'a mut T,
    entries: &'index [gix_index::Entry],
    interrupted: &'a dyn Fn() -> bool,
}

impl<'index, T, U, C: VisitEntry<'index, ContentChange = T, SubmoduleStatus = U>> Reduce
    for ReduceChange<'_, 'index, C>
{
    type Input = Vec<StatusResult<'index, T, U>>;

    type FeedProduce = ();

    type Output = ();

    type Error = gix_error::Error;

    fn feed(&mut self, items: Self::Input) -> Result<Self::FeedProduce> {
        for item in items {
            let (entry, entry_index, path, status) = match item {
                Ok(record) => record,
                Err(err) if !err.is_cancelled() && !(self.interrupted)() => {
                    self.collector.visit_entry_error(err)?;
                    continue;
                }
                Err(err) => return Err(err.into()),
            };
            self.collector
                .visit_entry(self.entries, entry, entry_index, path, status);
        }
        Ok(())
    }

    fn finalize(self) -> Result<Self::Output> {
        Ok(())
    }
}

struct ReadDataImpl<'a, Find>
where
    Find: gix_object::Find,
{
    buf: &'a mut Vec<u8>,
    path: &'a Path,
    rela_path: &'a BStr,
    file_len: u64,
    entry: &'a gix_index::Entry,
    filter: &'a mut gix_filter::Pipeline,
    attr_stack: &'a mut gix_worktree::Stack,
    core_symlinks: bool,
    id: &'a gix_hash::oid,
    objects: Find,
    worktree_bytes: &'a AtomicU64,
    worktree_reads: &'a AtomicUsize,
    odb_bytes: &'a AtomicU64,
    odb_reads: &'a AtomicUsize,
    #[cfg(windows)]
    symlink_size: &'a mut u32,
}

impl<'a, Find> traits::ReadData<'a> for ReadDataImpl<'a, Find>
where
    Find: gix_object::Find,
{
    fn requires_content_comparison(&mut self) -> Result<bool> {
        if self.core_symlinks && self.entry.mode == gix_index::entry::Mode::SYMLINK {
            return Ok(false);
        }
        self.filter.must_apply_clean_filter(|attrs| {
            self.attr_stack
                .at_entry(self.rela_path, Some(self.entry.mode), &self.objects)
                .or_raise(|| message("Could not load attributes for worktree file"))?
                .matching_attributes(attrs);
            Ok(())
        })
    }

    fn read_blob(self) -> Result<&'a [u8]> {
        self.objects
            .find_blob(self.id, self.buf)
            .or_raise(|| message("Failed to obtain blob from object database"))
            .map(|b| {
                self.odb_reads.fetch_add(1, Ordering::Relaxed);
                self.odb_bytes.fetch_add(b.data.len() as u64, Ordering::Relaxed);
                b.data
            })
    }

    fn stream_worktree_file(self) -> Result<Stream<'a>> {
        self.buf.clear();
        // symlinks are only stored as actual symlinks if the FS supports it otherwise they are just
        // normal files with their content equal to the linked path (so can be read normally)
        //
        let is_symlink = self.entry.mode == gix_index::entry::Mode::SYMLINK;
        // TODO: what to do about precompose unicode and ignore_case for symlinks
        let out = if is_symlink && self.core_symlinks {
            let symlink_path = gix_path::to_unix_separators_on_windows(gix_path::into_bstr(
                std::fs::read_link(self.path).or_raise(|| message("Could not read symbolic link"))?,
            )?);
            self.buf.extend_from_slice(&symlink_path);
            // Git for Windows saves the encoded target length in the index.
            #[cfg(windows)]
            {
                *self.symlink_size = symlink_path.len() as u32;
            }
            self.worktree_bytes.fetch_add(self.buf.len() as u64, Ordering::Relaxed);
            Stream {
                inner: ToGitOutcome::Buffer(self.buf),
                bytes: None,
                len: None,
            }
        } else {
            self.buf.clear();
            let platform = self
                .attr_stack
                .at_entry(self.rela_path, Some(self.entry.mode), &self.objects)
                .or_raise(|| message("Could not load attributes for worktree file"))?;
            let file = std::fs::File::open(self.path).or_raise(|| message("Could not open worktree file"))?;
            let out = self
                .filter
                .convert_to_git_with_crlf_check(
                    file,
                    gix_path::from_bstr(self.rela_path)?.as_ref(),
                    &mut |_path, attrs| {
                        platform.matching_attributes(attrs);
                    },
                    &mut |buf| self.objects.find_blob(self.id, buf).map(|_| Some(())),
                    CrlfRoundTripCheck::Skip,
                )
                .or_raise(|| message("Could not convert worktree file to Git format"))?;
            let len = match out {
                ToGitOutcome::Unchanged(_) => Some(self.file_len),
                ToGitOutcome::Process(_) | ToGitOutcome::Buffer(_) => None,
            };
            Stream {
                inner: out,
                bytes: Some(self.worktree_bytes),
                len,
            }
        };

        self.worktree_reads.fetch_add(1, Ordering::Relaxed);
        Ok(out)
    }
}

struct OffsetIter<'a, T> {
    inner: Chunks<'a, T>,
    offset: usize,
}

impl<'a, T> Iterator for OffsetIter<'a, T> {
    type Item = (usize, &'a [T]);

    fn next(&mut self) -> Option<Self::Item> {
        let block = self.inner.next()?;
        let offset = self.offset;
        self.offset += block.len();
        Some((offset, block))
    }
}

impl Conflict {
    /// Return the two-letter unmerged status code used by `git status --short` and `--porcelain=v1`.
    pub const fn as_str(&self) -> &'static str {
        match self {
            Conflict::BothDeleted => "DD",
            Conflict::AddedByUs => "AU",
            Conflict::DeletedByThem => "UD",
            Conflict::AddedByThem => "UA",
            Conflict::DeletedByUs => "DU",
            Conflict::BothAdded => "AA",
            Conflict::BothModified => "UU",
        }
    }

    /// Given `entries` and `path_backing` obtained from an [index](gix_index::State), inspect up to three consecutive
    /// conflict-stage entries starting at `start_index` whose path equals `entry_path`.
    ///
    /// Returns `(conflict, num_extra_entries, entries_by_stage)`, where:
    ///
    /// * `conflict` describes the conflict formed by the matching stages (this instance).
    /// * `num_extra_entries` is the number of matching entries after the one at `start_index`.
    /// * `entries_by_stage` contains base, ours, and theirs at indexes 0, 1, and 2 respectively; absent stages are `None`.
    ///
    /// Returns `None` if no matching conflict entry is found at `start_index`.
    pub fn try_from_entry<'entry>(
        entries: &'entry [gix_index::Entry],
        path_backing: &gix_index::PathStorageRef,
        start_index: usize,
        entry_path: &BStr,
    ) -> Option<(Self, usize, [Option<&'entry gix_index::Entry>; 3])> {
        use Conflict::*;
        let mut mask = None::<u8>;
        let mut seen: [Option<&gix_index::Entry>; 3] = Default::default();

        let mut num_consumed_entries = 0_usize;
        for entry in entries
            .get(start_index..(start_index + 3).min(entries.len()))
            .unwrap_or_default()
        {
            let stage = entry.stage_raw();
            if stage == 0 || entry.path_in(path_backing) != entry_path {
                break;
            }
            // This could be `1 << (stage - 1)` but let's be specific.
            *mask.get_or_insert(0) |= match stage {
                1 => 0b001,
                2 => 0b010,
                3 => 0b100,
                _ => 0,
            };
            seen[stage as usize - 1] = Some(entry);
            num_consumed_entries += 1;
        }
        // It's always assumed we consume one entry, so deduct it.
        num_consumed_entries = num_consumed_entries.saturating_sub(1);

        mask.map(|mask| {
            (
                match mask {
                    0b001 => BothDeleted,
                    0b010 => AddedByUs,
                    0b011 => DeletedByThem,
                    0b100 => AddedByThem,
                    0b101 => DeletedByUs,
                    0b110 => BothAdded,
                    0b111 => BothModified,
                    _ => unreachable!("BUG: bitshifts and typical entry layout doesn't allow for more"),
                },
                num_consumed_entries,
                seen,
            )
        })
    }
}

fn verified_worktree_path<'a>(
    stack: &'a mut SymlinkCheck,
    rela_path: &BStr,
    failure: impl Fn(&'static str) -> EntryError,
) -> ExnResult<Option<&'a Path>, EntryError> {
    let relative = gix_path::from_byte_slice(rela_path).or_raise_typed(|| failure("decode index path"))?;
    match stack.verified_path(relative) {
        Ok(_) => Ok(Some(stack.inner.current())),
        Err(err) if crate::stack::is_symlink_step_error(&err) => Ok(None),
        Err(err) if gix_fs::io_err::is_not_found(err.kind(), err.raw_os_error()) => Ok(None),
        Err(err) => Err(err.and_raise_typed(failure("access worktree path"))),
    }
}
