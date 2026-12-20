use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    fs::File,
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
    sync::atomic::Ordering,
};

#[cfg(windows)]
use crate::error::ResultExt;
use crate::error::{ErrorExt, bail, message};
use crate::{
    Repository, Result,
    bstr::{BStr, BString, ByteSlice},
    config::tree::{Core, gitoxide},
};
use gix_dir::{
    EntryRef,
    entry::{Kind, Status},
    walk::{Action, CachedDirectory, CachedEntryKind, Delegate, DirectoryCache, EmissionMode, IgnoredDirectories},
};
use gix_index::{
    entry::{Flags, Stat},
    extension::{
        UntrackedCache,
        untracked_cache::{Directory, OidStat},
    },
    fs::Metadata,
};

fn git_dir_flags(index: &gix_index::State, options: gix_dir::walk::Options<'_>, has_pathspec: bool) -> Option<u32> {
    (!index.is_sparse()
        && !has_pathspec
        && !options.recurse_repositories
        && options.emit_ignored.is_none()
        && options.ignored_directories == IgnoredDirectories::Opaque
        && !options.emit_tracked
        && !options.emit_pruned
        && !options.emit_empty_directories
        && !options.emit_collapsed
        && options.for_deletion.is_none()
        && !options.symlinks_to_directories_are_ignored_like_directories)
        .then_some(if options.emit_untracked == EmissionMode::CollapseDirectory {
            6
        } else {
            0
        })
}

const MIN_DIRS_FOR_PARALLEL_VALIDATION: usize = 1024;
const MAX_UNTRACKED_TYPE_PROBES_PER_DIRECTORY: usize = 8;

fn has_only_root_untracked_files(dirs: &[Directory]) -> bool {
    dirs.iter().enumerate().all(|(pos, dir)| {
        dir.stat().is_some()
            && !dir.check_only()
            && if pos == 0 {
                dir.untracked_entries().iter().all(|name| !name.ends_with(b"/"))
            } else {
                dir.untracked_entries().is_empty()
            }
    })
}

#[cfg(feature = "parallel")]
pub(in crate::status) fn can_reuse_tracked_directory_stats(
    index: &gix_index::State,
    options: &crate::status::index_worktree::Options,
    has_pathspec: bool,
) -> bool {
    let Some(dirwalk) = options.dirwalk_options.map(gix_dir::walk::Options::from) else {
        return false;
    };
    !dirwalk.classify_untracked_bare_repositories
        && index.untracked().is_some_and(|cache| {
            git_dir_flags(index, dirwalk, has_pathspec) == Some(cache.dir_flags())
                && (cfg!(target_os = "macos")
                    || (dirwalk.ignore_case
                        && cache.directories().len() >= MIN_DIRS_FOR_PARALLEL_VALIDATION
                        && has_only_root_untracked_files(cache.directories())))
                && supported_names(index, cache, dirwalk.precompose_unicode)
        })
}

impl super::Refresh {
    pub(in crate::status) fn cache_for_listing<'a>(
        refresh: Option<&'a Self>,
        index: &'a gix_index::State,
    ) -> Option<&'a UntrackedCache> {
        match refresh {
            Some(refresh) => refresh.untracked.as_ref(),
            None => index.untracked(),
        }
    }

    #[expect(clippy::too_many_arguments)]
    pub(in crate::status) fn cached_listing<'index>(
        refresh: Option<&mut Self>,
        repo: &Repository,
        index: &'index gix_index::State,
        lookup: Option<&gix_index::AccelerateLookup<'index>>,
        options: &crate::status::index_worktree::Options,
        has_pathspec: bool,
        fscache: bool,
        directory_stats: Option<&gix_status::DirectoryStats>,
    ) -> Result<Option<Box<dyn DirectoryCache + Sync>>> {
        let _span = gix_trace::detail!("gix::status::fsmonitor::cached_listing");
        let Some(cache) = Self::cache_for_listing(refresh.as_deref(), index) else {
            return Ok(None);
        };
        if repo
            .config
            .resolved
            .boolean_filter(gitoxide::Core::DISABLE_UNTRACKED_CACHE, repo.filter_config_section())?
            == Some(true)
        {
            return Ok(None);
        }
        let Some(mut dirwalk) = options.dirwalk_options.map(gix_dir::walk::Options::from) else {
            return Ok(None);
        };
        if git_dir_flags(index, dirwalk, has_pathspec) != Some(cache.dir_flags()) {
            gix_trace::debug!("untracked cache options differ from Git's cached walk");
            return Ok(None);
        }
        let monitor = refresh.as_deref().filter(|refresh| refresh.use_untracked);
        let trust_monitor = monitor.is_some();
        if !trust_monitor && !supported_names(index, cache, dirwalk.precompose_unicode) {
            return Ok(None);
        }
        // Skip listings we cannot reconstruct from the index while preserving Git's cache for writeback.
        let mut valid_listings: Vec<_> = cache.directories().iter().map(|dir| dir.stat().is_some()).collect();
        if let Some(monitor) = monitor {
            for (entry, valid) in index.entries().iter().zip(&monitor.valid) {
                if !valid.load(Ordering::Relaxed)
                    || entry
                        .flags
                        .intersects(gix_index::entry::Flags::SKIP_WORKTREE | gix_index::entry::Flags::ASSUME_VALID)
                    || (monitor.recheck_non_ascii_tracked && !entry.path(index).is_ascii())
                {
                    cache.for_each_affected_directory(entry.path(index), lookup.is_some(), |position| {
                        valid_listings[position] = false;
                    });
                }
            }
        }
        if !valid_listings.iter().any(|&valid| valid) {
            gix_trace::debug!("untracked cache has no valid directory listings; scanning directories");
            return Ok(None);
        }
        dirwalk.allow_untyped_untracked &= options.rewrites.is_none();
        let listing = listing(
            repo,
            index,
            cache,
            &valid_listings,
            lookup,
            trust_monitor,
            dirwalk,
            fscache,
            options.thread_pool.as_ref(),
            directory_stats,
        );
        match listing {
            Ok(Some(listing)) => {
                gix_trace::debug!(
                    cached_directories = listing.directories.len(),
                    "prepared untracked directory cache"
                );
                Ok(Some(Box::new(listing)))
            }
            Ok(None) => {
                gix_trace::debug!("precious ignore patterns differ from Git's cached rules; scanning directories");
                Ok(None)
            }
            Err(_err) => {
                gix_trace::debug!(reason = %_err, "untracked cache validation failed; scanning directories");
                if let Some(Self {
                    untracked: Some(cache),
                    changed,
                    ..
                }) = refresh.filter(|_| trust_monitor)
                {
                    *changed.get_mut() |= cache.invalidate_all();
                }
                Ok(None)
            }
        }
    }
}

fn supported_names(index: &gix_index::State, cache: &UntrackedCache, precompose_unicode: bool) -> bool {
    // UNTR has no record of the filename composition policy. On Windows, re-read
    // directories whose tracked leaf names are non-ASCII when using literal paths.
    (index.path_backing().is_ascii()
        || (cfg!(windows) && !precompose_unicode && non_ascii_paths_are_regular_entries_in_ascii_directories(index)))
        && has_ascii_names(cache)
}

pub(super) fn has_ascii_names(cache: &UntrackedCache) -> bool {
    cache
        .directories()
        .iter()
        .all(|dir| dir.name().is_ascii() && dir.untracked_entries().iter().all(|name| name.is_ascii()))
}

pub(super) fn non_ascii_paths_are_regular_entries_in_ascii_directories(index: &gix_index::State) -> bool {
    index.entries().iter().all(|entry| {
        let path = entry.path(index);
        path.is_ascii() || (!entry.mode.is_submodule() && split_path(path).0.is_ascii())
    })
}

struct Listing {
    directories: HashMap<BString, CachedDirectory>,
    filesystem: HashMap<BString, (Stat, CachedDirectory)>,
    typed: bool,
}

impl DirectoryCache for Listing {
    fn filesystem_directory(&self, path: &BStr, disk_path: &Path) -> Option<&CachedDirectory> {
        let (before, entries) = self.filesystem.get(path)?;
        // The writeback observer has now captured its own starting stat.
        (directory_stat(disk_path)? == *before).then_some(entries)
    }

    fn directory(&self, path: &BStr, disk_path: &Path) -> Option<Cow<'_, CachedDirectory>> {
        let dir = self.directories.get(path)?;
        if !self.typed {
            return Some(Cow::Borrowed(dir));
        }
        // UNTR cannot distinguish a regular file from a symlink. Resolve only visited
        // directories, preferring a single directory read for many unknown types.
        let unknown = |kind: &CachedEntryKind| *kind == CachedEntryKind::FileOrSymlink;
        match dir.entries.iter().filter(|(_, kind)| unknown(kind)).count() {
            0 => return Some(Cow::Borrowed(dir)),
            1..=MAX_UNTRACKED_TYPE_PROBES_PER_DIRECTORY => {}
            _ => return None,
        }
        let mut dir = dir.clone();
        for (name, kind) in &mut dir.entries {
            if unknown(kind) {
                let file = disk_path.join(crate::path::from_bstr(name.as_bstr()).ok()?);
                let actual = Kind::from(file.symlink_metadata().ok()?.file_type());
                if !matches!(actual, Kind::File | Kind::Symlink) {
                    return None;
                }
                *kind = actual.into();
            }
        }
        Some(Cow::Owned(dir))
    }
}

fn read_directory(root: &Path, path: &BStr) -> Option<CachedDirectory> {
    let dir = gix_fs::symlink::validate_relative_path(root, &gix_path::from_bstr(path).ok()?).ok()?;
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(dir).ok()? {
        let entry = entry.ok()?;
        let name = gix_path::try_os_str_into_bstr(entry.file_name().into())
            .ok()?
            .into_owned();
        entries.push((name, Kind::from(entry.file_type().ok()?).into()));
    }
    Some(CachedDirectory {
        entries,
        omitted_tracked: false,
    })
}

#[expect(clippy::too_many_arguments)]
fn listing<'index>(
    repo: &Repository,
    index: &'index gix_index::State,
    cache: &UntrackedCache,
    valid_listings: &[bool],
    lookup: Option<&gix_index::AccelerateLookup<'index>>,
    trust_monitor: bool,
    dirwalk: gix_dir::walk::Options<'_>,
    fscache: bool,
    pool: Option<&gix_parallel::ThreadPool>,
    directory_stats: Option<&gix_status::DirectoryStats>,
) -> Result<Option<Listing>> {
    let stat_options = (!trust_monitor)
        .then(|| {
            let mut options = repo.stat_options()?;
            options.trust_ctime &= options.check_stat;
            Ok::<_, crate::Error>(options)
        })
        .transpose()?;
    let (root, identifier) = cache_identity(repo)?;
    if cache.identifier().split(|byte| *byte == 0).next() != Some(identifier.as_slice())
        || cache.exclude_filename_per_dir() != ".gitignore"
    {
        bail!(message("untracked cache belongs to another worktree or system"));
    }
    let global = repo.config.excludes_file(Some(repo.current_dir()), &mut |_| {})?;
    let support_precious = repo.config.ignore_pattern_parser()?.support_precious;
    if !validate_ignore(
        &repo.common_dir().join("info/exclude"),
        cache.info_exclude().map(|value| value.id),
        repo.object_hash(),
        support_precious,
    )? || !match global {
        Some(path) => validate_ignore(
            &path,
            cache.excludes_file().map(|value| value.id),
            repo.object_hash(),
            support_precious,
        )?,
        None if cache.excludes_file().is_none() => true,
        None => bail!(message("global ignore rules changed")),
    } {
        return Ok(None);
    }
    let directories_with_non_ascii_files: HashSet<_> = if !trust_monitor && !index.path_backing().is_ascii() {
        index
            .entries()
            .iter()
            .map(|entry| entry.path(index))
            .filter(|path| !path.is_ascii())
            .map(|path| split_path(path).0)
            .collect()
    } else {
        HashSet::new()
    };
    // Parents precede their children in UNTR. An invalid parent may still supply ignore rules to a valid child.
    let dirs = cache.directories();
    let mut needed = vec![false; dirs.len()];
    for (pos, dir) in dirs.iter().enumerate().rev() {
        needed[pos] = valid_listings[pos] || dir.sub_directories().iter().any(|&child| needed[child]);
    }
    let mut out = Listing {
        directories: HashMap::new(),
        filesystem: HashMap::new(),
        typed: !dirwalk.allow_untyped_untracked,
    };
    let only_root_files = !trust_monitor
        && dirwalk.ignore_case
        && !dirwalk.classify_untracked_bare_repositories
        && lookup.is_some()
        && has_only_root_untracked_files(dirs);
    let all_directories_valid = cfg!(windows)
        && only_root_files
        && dirs.len() >= MIN_DIRS_FOR_PARALLEL_VALIDATION
        && stat_options.is_some_and(|options| {
            let Some(pool) = pool else { return false };
            pool.size() > 1
                && validate_complete_cache(
                    &root,
                    dirs,
                    index,
                    options,
                    repo.object_hash(),
                    support_precious,
                    pool,
                    directory_stats,
                    &directories_with_non_ascii_files,
                )
        });
    let root_metadata = if fscache && only_root_files && !all_directories_valid && directory_stats.is_none() {
        root_directory_metadata(&root, dirs[0].sub_directories().len())
    } else {
        None
    };
    let mut _reused = 0usize;
    // Limit speculative reads to tracked parents that need a fresh listing anyway.
    let mut missing = Vec::new();
    let mut prefetch = |path: BString| {
        if cfg!(target_os = "macos")
            && let Some(stat) = directory_stats.and_then(|stats| stats.get(path.as_bstr()))
        {
            missing.push((path, stat, None));
        }
    };
    let mut deferred_spelling_checks = Vec::new();
    let mut parents = Vec::new();
    let mut pending = vec![(0, BString::default())];
    while let Some((position, path)) = pending.pop() {
        let dir = &dirs[position];
        if let Some(lookup) = lookup {
            if only_root_files {
                deferred_spelling_checks.push(path.clone());
            } else {
                verify_directory_spelling(index, lookup, path.as_bstr())?;
            }
        }
        if !needed[position] {
            prefetch(path);
            continue;
        }
        let disk_path = || crate::path::from_bstr(&path).map(|path| root.join(path));
        let valid = if all_directories_valid {
            true
        } else if let Some(options) = stat_options {
            let actual = if let Some(stat) = directory_stats.and_then(|stats| stats.get(path.as_bstr())) {
                _reused += 1;
                Some(stat)
            } else {
                let live;
                let metadata =
                    if let Some(metadata) = root_metadata.as_ref().and_then(|metadata| metadata.get(path.as_bstr())) {
                        metadata
                    } else {
                        let Ok(metadata) = Metadata::from_path_no_follow(&disk_path()?) else {
                            continue;
                        };
                        live = metadata;
                        &live
                    };
                if !metadata.is_dir() {
                    continue;
                }
                Stat::from_fs(metadata).ok()
            };
            dir.stat().is_some_and(|cached| {
                !cached.is_racy(index.timestamp(), options)
                    && actual.is_some_and(|actual| {
                        normalize_directory_stat(*cached).matches(&normalize_directory_stat(actual), options)
                    })
            })
        } else {
            valid_listings[position]
        };
        // A fresh directory in which Git observed no ignore file still has none.
        if !all_directories_valid
            && (!valid || dir.exclude_file_oid().is_some())
            && !validate_ignore(
                &disk_path()?.join(".gitignore"),
                dir.exclude_file_oid(),
                repo.object_hash(),
                support_precious,
            )?
        {
            return Ok(None);
        }
        for &child in dir.sub_directories() {
            let name = cache.directories()[child].name();
            if !component(name) {
                bail!(message("invalid cached directory name"));
            }
            pending.push((child, join(path.as_bstr(), name)));
        }
        if !valid
            || dir.check_only()
            || (!all_directories_valid && directories_with_non_ascii_files.contains(path.as_bstr()))
        {
            prefetch(path);
            continue;
        }
        let mut entries = Vec::new();
        let untracked = dir
            .untracked_entries()
            .iter()
            .map(|name| match name.strip_suffix(b"/") {
                Some(dir) => (dir.as_bstr(), Kind::Directory.into()),
                None => (name.as_bstr(), CachedEntryKind::FileOrSymlink),
            });
        let children = dir
            .sub_directories()
            .iter()
            .map(|&child| (dirs[child].name(), Kind::Directory.into()));
        for (name, kind) in untracked.chain(children) {
            if !component(name) {
                bail!(message("invalid cached entry name"));
            }
            entries.push((name.to_owned(), kind));
        }
        if !dir.sub_directories().is_empty() {
            parents.push(path.clone());
        }
        out.directories.insert(
            path,
            CachedDirectory {
                entries,
                ..Default::default()
            },
        );
    }
    if directory_stats.is_some() {
        gix_trace::debug!(reused = _reused, "reused tracked directory stats");
    }
    if only_root_files && out.directories.len() == dirs.len() && covers_index_directories(&out, index, &root) {
        // Status cannot collapse the worktree root. Once the whole cache is validated,
        // its empty descendants and their tracked entries cannot affect the result.
        let root = out
            .directories
            .get_mut(BStr::new(b""))
            .expect("a complete cache has a root");
        root.entries.sort_unstable();
        root.entries.dedup();
        if root.entries.windows(2).all(|pair| pair[0].0 != pair[1].0) {
            root.entries.retain(|(_, kind)| {
                matches!(
                    kind,
                    CachedEntryKind::FileOrSymlink | CachedEntryKind::Known(Kind::File | Kind::Symlink)
                )
            });
            root.omitted_tracked = true;
            out.directories.retain(|path, _| path.is_empty());
            gix_trace::debug!(
                validated_directories = dirs.len(),
                "reused complete untracked cache at the root"
            );
            return Ok(Some(out));
        }
    }
    if let Some(lookup) = lookup {
        for path in deferred_spelling_checks {
            verify_directory_spelling(index, lookup, path.as_bstr())?;
        }
    }
    // Only tracked directories need names. Once a listing has a confirmed tracked file, further
    // regular entries in that directory cannot change what the walk sees.
    let mut previous = b"".as_slice();
    let mut parent_with_tracked_file: Option<&[u8]> = None;
    for entry in index.entries() {
        let path = entry.path(index);
        if !entry.mode.is_submodule()
            && let Some(parent) = parent_with_tracked_file
            && let Some(name) = path.strip_prefix(parent)
            && !name.contains(&b'/')
            && !name.eq_ignore_ascii_case(b".git")
        {
            previous = path.as_ref();
            continue;
        }
        let mut end = path.len();
        loop {
            let start = path[..end].rfind_byte(b'/').map_or(0, |position| position + 1);
            let parent = path[..start.saturating_sub(1)].as_bstr();
            let name = path[start..end].as_bstr();
            if name.eq_ignore_ascii_case(b".git") {
                bail!(message("a pruned index path cannot establish a tracked directory"));
            }
            let directory = end != path.len() || entry.mode.is_submodule();
            if trust_monitor && !directory && start != 0 && previous.starts_with(&path[..start]) {
                break;
            }
            if let Some(dir) = out.directories.get_mut(parent)
                && (directory || !dir.omitted_tracked)
                && (trust_monitor
                    || (component(name)
                        && (directory
                            && directory_stats.is_some_and(|stats| stats.get(path[..end].as_bstr()).is_some())
                            || Metadata::from_path_no_follow(&root.join(crate::path::from_bstr(&path[..end])?))
                                .is_ok_and(|metadata| {
                                    if directory {
                                        metadata.is_dir()
                                    } else {
                                        metadata.is_file() || metadata.is_symlink()
                                    }
                                }))))
            {
                if directory {
                    dir.entries.push((name.to_owned(), Kind::Directory.into()));
                } else {
                    parent_with_tracked_file = Some(&path[..start]);
                }
                dir.omitted_tracked |= trust_monitor || end == path.len();
            }
            // Earlier entries covered this parent, but may not have added this child.
            if start != 0 && previous.starts_with(&path[..start]) {
                break;
            }
            if let Some(lookup) = lookup
                && let Some(entry) = index.entry_closest_to_directory_or_directory_icase(parent, true, lookup)
                && entry.path(index).get(..parent.len()) != Some(parent.as_ref())
            {
                bail!(message("index directory spellings differ"));
            }
            if start == 0 {
                break;
            }
            end = start - 1;
        }
        previous = path.as_ref();
    }
    out.directories.retain(|_, dir| {
        dir.entries.sort_unstable();
        dir.entries.dedup();
        // A non-directory can replace a directory that still has indexed descendants.
        !dir.entries.windows(2).any(|pair| pair[0].0 == pair[1].0)
    });
    // Children precede parents here. Once a tracked subtree has no remaining entries,
    // its parent's tracked marker represents it as well.
    for path in parents.into_iter().rev() {
        let Some(mut dir) = out.directories.remove(path.as_bstr()) else {
            continue;
        };
        if dir.omitted_tracked {
            let mut child_path = path.clone();
            if !child_path.is_empty() {
                child_path.push(b'/');
            }
            let prefix = child_path.len();
            dir.entries.retain(|(name, kind)| {
                if *kind != CachedEntryKind::Known(Kind::Directory) {
                    return true;
                }
                child_path.truncate(prefix);
                child_path.extend_from_slice(name);
                if out
                    .directories
                    .get(child_path.as_bstr())
                    .is_some_and(|child| child.omitted_tracked && child.entries.is_empty())
                {
                    out.directories.remove(child_path.as_bstr());
                    false
                } else {
                    true
                }
            });
        }
        out.directories.insert(path, dir);
    }
    if missing.len() > 1
        && let Some(pool) = pool.filter(|pool| pool.size() > 1)
    {
        pool.for_each(&mut missing, pool.size(), |(path, _, entries)| {
            *entries = read_directory(&root, path.as_bstr());
        });
        out.filesystem = missing
            .into_iter()
            .filter_map(|(path, stat, entries)| Some((path, (stat, entries?))))
            .collect();
        gix_trace::debug!(directories = out.filesystem.len(), "prefetched filesystem listings");
    }
    Ok(Some(out))
}

/// Validate disjoint subtrees concurrently, reading each parent before its children.
/// A stale directory or an incompatible ignore file leaves validation to the regular walk.
#[expect(clippy::too_many_arguments)]
fn validate_complete_cache(
    root: &Path,
    dirs: &[Directory],
    index: &gix_index::State,
    options: gix_index::entry::stat::Options,
    hash: gix_hash::Kind,
    support_precious: bool,
    pool: &gix_parallel::ThreadPool,
    directory_stats: Option<&gix_status::DirectoryStats>,
    directories_with_non_ascii_files: &HashSet<&BStr>,
) -> bool {
    let timestamp = index.timestamp();
    let live_lookups = std::sync::atomic::AtomicUsize::default();
    let rechecked_listings = std::sync::atomic::AtomicUsize::default();
    let validate = |position: usize, path: &BStr| {
        let dir = &dirs[position];
        let disk_path = || crate::path::from_bstr(path).ok().map(|path| root.join(path));
        dir.stat().is_some_and(|cached| {
            if cached.is_racy(timestamp, options) {
                return false;
            }
            let actual = directory_stats
                .and_then(|stats| stats.get(path))
                .map(normalize_directory_stat)
                .or_else(|| {
                    if directory_stats.is_some() {
                        live_lookups.fetch_add(1, Ordering::Relaxed);
                    }
                    directory_stat(&disk_path()?)
                });
            actual.is_some_and(|actual| {
                let cached = normalize_directory_stat(*cached);
                let stat_matches = cached.matches(&actual, options);
                if stat_matches && !directories_with_non_ascii_files.contains(path) {
                    return true;
                }
                let can_recheck = stat_matches
                    || (directory_stats.is_some()
                        && !path.is_empty()
                        && cached.ctime == actual.ctime
                        && cached.mtime < actual.mtime
                        && !actual.is_racy(timestamp, options)
                        && rechecked_listings.fetch_add(1, Ordering::Relaxed) < 8);
                can_recheck
                    && disk_path().is_some_and(|disk_path| {
                        recheck_tracked_listing(&disk_path, path, dir, dirs, index).is_some()
                            && directory_stat(&disk_path) == Some(actual)
                            && validate_ignore(
                                &disk_path.join(".gitignore"),
                                dir.exclude_file_oid(),
                                hash,
                                support_precious,
                            )
                            .is_ok_and(|matches| matches)
                    })
            })
        }) && (dir.exclude_file_oid().is_none()
            || disk_path().is_some_and(|disk_path| {
                validate_ignore(
                    &disk_path.join(".gitignore"),
                    dir.exclude_file_oid(),
                    hash,
                    support_precious,
                )
                .is_ok_and(|matches| matches)
            }))
    };
    let children = |position: usize, path: BString| {
        dirs[position].sub_directories().iter().map(move |&child| {
            let name = dirs[child].name();
            component(name).then(|| (child, join(path.as_bstr(), name))).ok_or(())
        })
    };
    // A few subtrees per worker give the scheduler work even when most of the
    // directories are under just one of the worktree's top-level directories.
    let mut frontier = VecDeque::from([(0, BString::default())]);
    while frontier.len() < pool.size() * 8 {
        let Some((position, path)) = frontier.pop_front() else {
            return true;
        };
        if !validate(position, path.as_bstr()) {
            return false;
        }
        for child in children(position, path) {
            let Ok(child) = child else { return false };
            frontier.push_back(child);
        }
    }
    let valid = std::sync::atomic::AtomicBool::new(true);
    pool.for_each(frontier.make_contiguous(), pool.size(), |subtree| {
        let mut pending = vec![std::mem::take(subtree)];
        while let Some((position, path)) = pending.pop() {
            if !valid.load(Ordering::Relaxed) || !validate(position, path.as_bstr()) {
                valid.store(false, Ordering::Relaxed);
                return;
            }
            for child in children(position, path) {
                let Ok(child) = child else {
                    valid.store(false, Ordering::Relaxed);
                    return;
                };
                pending.push(child);
            }
        }
    });
    if directory_stats.is_some() {
        gix_trace::debug!(
            live_directory_lookups = live_lookups.load(Ordering::Relaxed),
            rechecked_listings = rechecked_listings.load(Ordering::Relaxed),
            "validated directory metadata"
        );
    }
    valid.into_inner()
}

// Windows enumeration used by Git's fscache may return an older mtime than a direct stat.
// Prove that the listing still contributes no untracked paths before using the complete-cache shortcut.
fn recheck_tracked_listing(
    disk_path: &Path,
    path: &BStr,
    dir: &Directory,
    dirs: &[Directory],
    index: &gix_index::State,
) -> Option<()> {
    let mut children = Vec::new();
    for (position, entry) in std::fs::read_dir(disk_path).ok()?.enumerate() {
        if position == 256 {
            return None;
        }
        let entry = entry.ok()?;
        let kind = entry.file_type().ok()?;
        let name = entry.file_name().into_string().ok()?;
        let name = name.as_bytes().as_bstr();
        if !component(name) || name.eq_ignore_ascii_case(b".git") {
            return None;
        }
        if kind.is_dir() {
            children.push(name.to_owned());
        } else if !(kind.is_file() || kind.is_symlink()) || index.entry_by_path(join(path, name).as_bstr()).is_none() {
            return None;
        }
    }
    children.sort_unstable();
    children
        .iter()
        .map(|name| name.as_bstr())
        .eq(dir.sub_directories().iter().map(|&position| dirs[position].name()))
        .then_some(())
}

// On Windows, enumeration supplies metadata for direct children. Bound the work
// if the root also contains many files omitted from the untracked cache.
#[cfg(windows)]
fn root_directory_metadata(root: &Path, subdirectories: usize) -> Option<HashMap<BString, Metadata>> {
    if subdirectories < 32 {
        return None;
    }
    let _span = gix_trace::detail!("stat_root");
    let Ok(entries) = root.read_dir() else {
        return None;
    };
    let mut out = HashMap::with_capacity(subdirectories);
    for entry in entries.take(subdirectories.saturating_mul(2)).flatten() {
        if entry.file_type().is_ok_and(|kind| kind.is_dir())
            && let Ok(name) = entry.file_name().into_string()
            && let Ok(metadata) = entry.metadata()
        {
            out.insert(name.into(), Metadata::from(metadata));
        }
    }
    gix_trace::debug!(
        directories = out.len(),
        "reused metadata from one worktree-root enumeration"
    );
    Some(out)
}

#[cfg(not(windows))]
fn root_directory_metadata(_root: &Path, _subdirectories: usize) -> Option<HashMap<BString, Metadata>> {
    None
}

fn verify_directory_spelling<'index>(
    index: &'index gix_index::State,
    lookup: &gix_index::AccelerateLookup<'index>,
    path: &BStr,
) -> Result<()> {
    if let Some(entry) = index.entry_closest_to_directory_or_directory_icase(path, true, lookup)
        && entry.path(index).get(..path.len()) != Some(path.as_ref())
    {
        bail!(message("cached directory spelling differs from the index"));
    }
    Ok(())
}

fn covers_index_directories(listing: &Listing, index: &gix_index::State, root: &Path) -> bool {
    // A cache with two spellings for one directory cannot establish the case-insensitive walk's topology.
    let mut folded = HashSet::with_capacity(listing.directories.len());
    if !listing
        .directories
        .keys()
        .all(|path| folded.insert(path.to_ascii_lowercase()))
    {
        return false;
    }
    let mut last_parent = None;
    for entry in index.entries() {
        if entry.mode.is_submodule()
            || entry.stage_raw() != 0
            || entry.flags.intersects(Flags::SKIP_WORKTREE | Flags::INTENT_TO_ADD)
        {
            return false;
        }
        let (parent, _) = split_path(entry.path(index));
        if last_parent == Some(parent) {
            continue;
        }
        if !listing.directories.contains_key(parent) {
            return false;
        }
        last_parent = Some(parent);
    }
    // The partial-listing contract requires an existing tracked file before it can omit tracked entries.
    index.entries().first().is_some_and(|entry| {
        let path = entry.path(index);
        let (_, name) = split_path(path);
        component(name)
            && !name.eq_ignore_ascii_case(b".git")
            && crate::path::from_bstr(path).is_ok_and(|path| {
                Metadata::from_path_no_follow(&root.join(path))
                    .is_ok_and(|metadata| metadata.is_file() || metadata.is_symlink())
            })
    })
}

fn cache_identity(repo: &Repository) -> Result<(PathBuf, BString)> {
    let root = crate::path::realpath_opts(
        repo.workdir().expect("status has a worktree"),
        repo.current_dir(),
        crate::path::realpath::MAX_SYMLINKS,
    )?;
    // Git for Windows resolves worktree aliases through a file handle, including short DOS paths.
    #[cfg(windows)]
    let root = root.canonicalize().or_error()?;
    let system = match std::env::consts::OS {
        "linux" | "android" => "Linux",
        "macos" | "ios" | "tvos" | "watchos" | "visionos" => "Darwin",
        "windows" => "Windows",
        "freebsd" => "FreeBSD",
        "openbsd" => "OpenBSD",
        "netbsd" => "NetBSD",
        "dragonfly" => "DragonFly",
        "solaris" | "illumos" => "SunOS",
        _ => bail!(message("unsupported untracked cache system identity")),
    };
    let mut identifier: BString = "Location ".into();
    let root_bytes = crate::path::to_unix_separators_on_windows(crate::path::into_bstr(root.clone())?);
    #[cfg(windows)]
    let root_bytes: BString = if let Some(unc) = root_bytes.strip_prefix(b"//?/UNC/") {
        [b"//".as_slice(), unc].concat().into()
    } else {
        root_bytes.strip_prefix(b"//?/").unwrap_or(&root_bytes).into()
    };
    identifier.extend_from_slice(&root_bytes);
    identifier.extend_from_slice(b", system ");
    identifier.extend_from_slice(system.as_bytes());
    Ok((root, identifier))
}

fn component(name: &BStr) -> bool {
    if cfg!(windows) {
        // Cached names are joined to native paths for stat and file-type checks.
        gix_validate::path::component(
            name,
            None,
            gix_validate::path::component::Options {
                protect_windows: true,
                protect_hfs: false,
                protect_ntfs: true,
            },
        )
        .is_ok()
    } else {
        !name.is_empty() && name != "." && name != ".." && !name.contains(&b'/') && !name.contains(&b'\\')
    }
}

fn join(parent: &BStr, name: &BStr) -> BString {
    let mut path = parent.to_owned();
    if !path.is_empty() {
        path.push(b'/');
    }
    path.extend_from_slice(name);
    path
}

fn validate_ignore(
    path: &Path,
    expected: Option<gix_hash::ObjectId>,
    hash: gix_hash::Kind,
    support_precious: bool,
) -> Result<bool> {
    let mut bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound && expected.is_none() => return Ok(true),
        Err(err) => return Err(err.raise()),
    };
    let Some(expected) = expected else {
        if bytes.is_empty() {
            return Ok(true);
        }
        bail!(message!("Ignore rules changed at '{}'", path.display()));
    };
    if gix_object::compute_hash(hash, gix_object::Kind::Blob, &bytes)? != expected {
        // Git's ignore parser appends a newline before hashing files read from disk.
        if !bytes.is_empty() {
            bytes.push(b'\n');
        }
        if gix_object::compute_hash(hash, gix_object::Kind::Blob, &bytes)? != expected {
            bail!(message!("Ignore rules changed at '{}'", path.display()));
        }
    }
    // Incompatible parser settings skip reuse without invalidating Git's unchanged cache.
    Ok(!support_precious || gix_ignore::parse(&bytes, true).eq(gix_ignore::parse(&bytes, false)))
}

/// Collect Git-compatible listings from directories read during a walk.
pub(in crate::status) struct Builder<'index> {
    root: PathBuf,
    identifier: BString,
    info_exclude: PathBuf,
    excludes_file: Option<PathBuf>,
    info_snapshot: Option<OidStat>,
    global_snapshot: Option<OidStat>,
    object_hash: gix_hash::Kind,
    support_precious: bool,
    flags: u32,
    create: bool,
    previous: Option<&'index UntrackedCache>,
    directories: BTreeMap<BString, ObservedDirectory>,
}

struct ObservedDirectory {
    stat: Option<Stat>,
    ignore: Option<OidStat>,
    untracked: Vec<BString>,
    children: Vec<BString>,
}

impl<'index> Builder<'index> {
    pub(in crate::status) fn new(
        repo: &Repository,
        index: &gix_index::State,
        options: &crate::status::index_worktree::Options,
        has_pathspec: bool,
        allow_create: bool,
        previous: Option<&'index UntrackedCache>,
    ) -> Option<Self> {
        let config = &repo.config.resolved;
        let trusted = repo.filter_config_section();
        let configured = config.boolean_filter(Core::UNTRACKED_CACHE, trusted).ok().flatten();
        let create = allow_create && (configured == Some(true) || index.untracked().is_some());
        if configured == Some(false)
            || !create && previous.is_none()
            || config
                .boolean_filter(gitoxide::Core::DISABLE_UNTRACKED_CACHE, trusted)
                .ok()
                == Some(Some(true))
        {
            return None;
        }
        let dirwalk = options.dirwalk_options?;
        let flags = git_dir_flags(
            index,
            dirwalk.into(),
            has_pathspec || dirwalk.empty_patterns_match_prefix,
        )?;
        if index.untracked().is_some_and(|cache| cache.dir_flags() != flags) {
            return None;
        }
        // A missing sparse-checkout ignore file may be read from the index by the walk.
        if index
            .entries()
            .iter()
            .any(|entry| entry.flags.contains(Flags::SKIP_WORKTREE) && split_path(entry.path(index)).1 == ".gitignore")
        {
            return None;
        }
        let (root, mut identifier) = cache_identity(repo).ok()?;
        identifier.push(0);
        let info_exclude = repo.current_dir().join(repo.common_dir()).join("info/exclude");
        let excludes_file = repo.config.excludes_file(Some(repo.current_dir()), &mut |_| {}).ok()?;
        let object_hash = repo.object_hash();
        let support_precious = repo.config.ignore_pattern_parser().ok()?.support_precious;
        let info_snapshot = ignore_snapshot(&info_exclude, object_hash, support_precious, true)?;
        let global_snapshot = match excludes_file.as_deref() {
            Some(path) => ignore_snapshot(path, object_hash, support_precious, true)?,
            None => None,
        };
        let previous = previous.filter(|cache| {
            cache.identifier().split(|byte| *byte == 0).next() == Some(&identifier[..identifier.len() - 1])
                && cache.exclude_filename_per_dir() == ".gitignore"
                && cache.info_exclude().map(OidStat::id) == info_snapshot.as_ref().map(OidStat::id)
                && cache.excludes_file().map(OidStat::id) == global_snapshot.as_ref().map(OidStat::id)
        });
        if !create && previous.is_none() {
            return None;
        }
        Some(Self {
            root,
            identifier,
            info_exclude,
            excludes_file,
            info_snapshot,
            global_snapshot,
            object_hash,
            support_precious,
            flags,
            create,
            previous,
            directories: BTreeMap::new(),
        })
    }

    pub(in crate::status) fn finish(
        mut self,
        walk: &gix_dir::walk::Outcome,
        index: &gix_index::State,
    ) -> Option<UntrackedCache> {
        let repair = walk.cached_dir_listings != 0;
        let can_write = if repair { self.previous.is_some() } else { self.create };
        if self.directories.is_empty() || walk.read_dir_errors != 0 || !can_write {
            return None;
        }
        if ignore_snapshot(&self.info_exclude, self.object_hash, self.support_precious, true)? != self.info_snapshot
            || match self.excludes_file.as_deref() {
                Some(path) => {
                    ignore_snapshot(path, self.object_hash, self.support_precious, true)? != self.global_snapshot
                }
                None => false,
            }
        {
            return None;
        }

        if repair {
            return self.finish_repair(index);
        }
        let mut observed: Vec<_> = std::mem::take(&mut self.directories).into_iter().collect();
        observed.sort_unstable_by(|(left, _), (right, _)| left.split_str(b"/").cmp(right.split_str(b"/")));
        let mut offsets = BTreeMap::<BString, usize>::new();
        let mut directories = Vec::<Directory>::with_capacity(observed.len());
        for (path, mut directory) in observed {
            if !self.listing_is_current(path.as_bstr(), &directory)? || directory.stat.is_none() {
                directory.stat = None;
                directory.untracked.clear();
            } else {
                directory.untracked.sort_unstable();
            }
            let position = directories.len();
            if !path.is_empty() {
                let parent = *offsets.get(split_path(path.as_bstr()).0)?;
                directories.get_mut(parent)?.sub_directories.push(position);
            }
            directories.push(Directory {
                name: split_path(path.as_bstr()).1.to_owned(),
                untracked_entries: directory.untracked,
                sub_directories: Vec::new(),
                stat: directory.stat,
                exclude_file_oid: directory.ignore.map(|ignore| ignore.id),
                check_only: false,
            });
            offsets.insert(path, position);
        }
        directories.iter().any(|directory| directory.stat.is_some()).then(|| {
            UntrackedCache::new(
                self.identifier,
                self.info_snapshot,
                self.global_snapshot,
                self.flags,
                directories,
            )
        })
    }

    fn listing_is_current(&self, path: &BStr, directory: &ObservedDirectory) -> Option<bool> {
        let disk_path = self.root.join(gix_path::from_bstr(path).ok()?);
        if ignore_snapshot(
            &disk_path.join(".gitignore"),
            self.object_hash,
            self.support_precious,
            false,
        )? != directory.ignore
        {
            return None;
        }
        Some(directory_stat(&disk_path) == directory.stat)
    }

    fn finish_repair(mut self, index: &gix_index::State) -> Option<UntrackedCache> {
        let previous = self.previous?;
        let old_dirs = previous.directories();
        let mut updates = Vec::new();
        for (path, mut observed) in std::mem::take(&mut self.directories) {
            let Some(stat) = observed.stat else { continue };
            let Some(position) = directory_position(old_dirs, path.as_bstr()) else {
                continue;
            };
            let old = &old_dirs[position];
            observed.children.sort_unstable();
            // Keep the original topology. An opaque or renamed subtree needs a complete walk to rebuild it.
            if old.exclude_file_oid() != observed.ignore.as_ref().map(OidStat::id)
                || !old
                    .sub_directories()
                    .iter()
                    .map(|&child| old_dirs[child].name())
                    .eq(observed.children.iter().map(|name| name.as_bstr()))
            {
                continue;
            }
            observed.untracked.sort_unstable();
            if (old.stat() != Some(&stat) || old.check_only() || old.untracked_entries() != observed.untracked)
                && self.listing_is_current(path.as_bstr(), &observed)?
            {
                updates.push((position, stat, observed.untracked));
            }
        }
        if updates.is_empty() {
            return None;
        }
        let mut retained = previous.clone();
        // The write advances the index timestamp. Only newly read directories can keep racy stats.
        retained.invalidate_racy(index.timestamp());
        let mut directories = retained.directories().to_vec();
        for (position, stat, untracked) in updates {
            let directory = &mut directories[position];
            directory.stat = Some(stat);
            directory.untracked_entries = untracked;
            directory.check_only = false;
        }
        Some(UntrackedCache::new(
            retained.identifier().to_owned(),
            retained.info_exclude().cloned(),
            retained.excludes_file().cloned(),
            retained.dir_flags(),
            directories,
        ))
    }
}

impl Delegate for Builder<'_> {
    fn should_interrupt(&self) -> bool {
        false
    }

    fn can_recurse(&mut self, entry: EntryRef<'_>, recurse: bool) -> bool {
        let path = entry.rela_path.as_ref();
        let (parent, name) = split_path(path);
        if !path.is_empty()
            && !name.eq_ignore_ascii_case(b".git")
            && let Some(parent) = self.directories.get_mut(parent)
        {
            // shortcut: leave parents of collapsed or opaque subtrees uncached, until their check-only listings can be recorded.
            if recurse && can_record_directory(&entry, name, self.flags) {
                if self.previous.is_some() {
                    parent.children.push(name.to_owned());
                }
            } else {
                parent.stat = None;
            }
        }
        recurse
    }

    fn will_read_directory(&mut self, entry: EntryRef<'_>) {
        let path = entry.rela_path.as_ref();
        let (parent, name) = split_path(path);
        if !path.is_empty()
            && (!can_record_directory(&entry, name, self.flags)
                || self.previous.is_none() && !self.directories.contains_key(parent))
        {
            return;
        }
        let snapshot = gix_path::from_bstr(path).ok().and_then(|path| {
            let dir = self.root.join(path);
            let stat = directory_stat(&dir)?;
            let exclude = ignore_snapshot(&dir.join(".gitignore"), self.object_hash, self.support_precious, false)?;
            Some((stat, exclude))
        });
        if let Some((stat, ignore)) = snapshot {
            self.directories.insert(
                path.to_owned(),
                ObservedDirectory {
                    stat: Some(stat),
                    ignore,
                    untracked: Vec::new(),
                    children: Vec::new(),
                },
            );
        } else if let Some(parent) = self.directories.get_mut(parent) {
            parent.stat = None;
        }
    }

    fn emit(&mut self, entry: EntryRef<'_>, _collapsed_directory_status: Option<Status>) -> Action {
        if entry.status == Status::Untracked {
            let (parent, name) = split_path(entry.rela_path.as_ref());
            if let Some(directory) = self.directories.get_mut(parent) {
                if matches!(entry.disk_kind, Some(Kind::File | Kind::Symlink)) && component(name) && name.is_ascii() {
                    directory.untracked.push(name.to_owned());
                } else {
                    directory.stat = None;
                }
            }
        }
        std::ops::ControlFlow::Continue(())
    }
}

fn can_record_directory(entry: &EntryRef<'_>, name: &BStr, flags: u32) -> bool {
    entry.disk_kind == Some(Kind::Directory)
        && (entry.status == Status::Tracked && entry.index_kind == Some(Kind::Directory) || flags == 0)
        && component(name)
        && name.is_ascii()
}

fn directory_position(dirs: &[Directory], path: &BStr) -> Option<usize> {
    if path.is_empty() {
        return (!dirs.is_empty()).then_some(0);
    }
    path.split_str(b"/").try_fold(0, |parent, name| {
        let children = dirs.get(parent)?.sub_directories();
        let index = children
            .binary_search_by(|&child| dirs[child].name().cmp(name.as_bstr()))
            .ok()?;
        Some(children[index])
    })
}

fn split_path(path: &BStr) -> (&BStr, &BStr) {
    path.rfind_byte(b'/').map_or_else(
        || ("".into(), path),
        |slash| (path[..slash].as_bstr(), path[slash + 1..].as_bstr()),
    )
}

fn directory_stat(dir: &Path) -> Option<Stat> {
    let metadata = Metadata::from_path_no_follow(dir).ok()?;
    metadata
        .is_dir()
        .then(|| Stat::from_fs(&metadata).ok().map(normalize_directory_stat))
        .flatten()
}

fn normalize_directory_stat(mut stat: Stat) -> Stat {
    // Git for Windows records a zero size for directories, even if NTFS reports a nonzero size.
    if cfg!(windows) {
        stat.size = 0;
    }
    stat
}

fn ignore_snapshot(
    path: &Path,
    hash: gix_hash::Kind,
    support_precious: bool,
    follow_symlinks: bool,
) -> Option<Option<OidStat>> {
    let metadata = match if follow_symlinks {
        path.metadata()
    } else {
        path.symlink_metadata()
    } {
        Ok(metadata) => metadata,
        Err(err) if err.kind() == ErrorKind::NotFound => return Some(None),
        Err(_) => return None,
    };
    if !follow_symlinks && metadata.is_symlink() {
        return Some(None);
    }
    if !metadata.is_file() {
        return None;
    }
    let file = if follow_symlinks {
        File::open(path).ok()?
    } else {
        match gix_fs::open_read_only_no_follow(path).ok()? {
            gix_fs::FileOrSymlink::File(file) => file,
            gix_fs::FileOrSymlink::Symlink => return Some(None),
        }
    };
    let stat = Stat::from_fs(&Metadata::from_file(&file).ok()?).ok()?;
    let mut bytes = Vec::new();
    file.take(metadata.len().saturating_add(1))
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 != metadata.len()
        || support_precious && !gix_ignore::parse(&bytes, true).eq(gix_ignore::parse(&bytes, false))
    {
        return None;
    }
    // Git adds a newline before hashing a non-empty ignore file it reads from disk.
    if !bytes.is_empty() {
        bytes.push(b'\n');
    }
    let id = gix_object::compute_hash(hash, gix_object::Kind::Blob, &bytes).ok()?;
    Some(Some(OidStat { stat, id }))
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "macos")]
    #[test]
    fn prefetched_entries_must_still_match_the_directory() -> gix_error::TestResult {
        use super::*;
        let dir = gix_testtools::tempfile::tempdir()?;
        let disk = dir.path().join("tracked");
        std::fs::create_dir(&disk)?;
        let path = BStr::new("tracked");
        let before = directory_stat(&disk).expect("a directory stat");
        let entries = read_directory(dir.path(), path).expect("a complete listing");
        let listing = Listing {
            directories: HashMap::new(),
            filesystem: HashMap::from([(path.to_owned(), (before, entries))]),
            typed: true,
        };
        assert!(listing.filesystem_directory(path, &disk).is_some());
        std::fs::rename(&disk, dir.path().join("old"))?;
        std::fs::create_dir(&disk)?;
        assert!(
            listing.filesystem_directory(path, &disk).is_none(),
            "a replacement needs a fresh read"
        );
        std::os::unix::fs::symlink("tracked", dir.path().join("link"))?;
        assert!(
            read_directory(dir.path(), "link".into()).is_none(),
            "never prefetch through a symlink"
        );
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn cached_names_are_windows_path_components() -> gix_error::TestResult {
        assert!(super::component("entry".into()), "a bare filename can be reused");
        for name in ["C:entry", "entry:stream"] {
            assert!(
                !super::component(name.into()),
                "{name} must be a plain filename before a metadata lookup"
            );
        }
        Ok(())
    }
}
