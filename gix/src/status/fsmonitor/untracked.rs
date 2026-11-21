use std::{path::Path, sync::atomic::Ordering};

#[cfg(windows)]
use crate::error::ResultExt;
use crate::error::{ErrorExt, bail, message};
use crate::{
    Repository, Result,
    bstr::{BStr, BString, ByteSlice},
    config::tree::gitoxide,
};
use gix_dir::{
    entry::Kind,
    walk::{CachedDirectory, CachedEntryKind, CachedListing, EmissionMode},
};
use gix_index::{entry::Stat, extension::UntrackedCache, fs::Metadata};

impl super::Refresh {
    pub(in crate::status) fn cached_listing<'index>(
        mut refresh: Option<&mut Self>,
        repo: &Repository,
        index: &'index gix_index::State,
        lookup: Option<&gix_index::AccelerateLookup<'index>>,
        options: crate::status::index_worktree::Options,
        has_pathspec: bool,
    ) -> Result<Option<CachedListing>> {
        let _span = gix_trace::detail!("gix::status::fsmonitor::cached_listing");
        let Some(cache_flags) = (match refresh.as_deref() {
            Some(refresh) => refresh.untracked.as_ref(),
            None => index.untracked(),
        })
        .map(UntrackedCache::dir_flags) else {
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
        let Some(dirwalk) = options.dirwalk_options.map(gix_dir::walk::Options::from) else {
            return Ok(None);
        };
        let flags = if dirwalk.emit_untracked == EmissionMode::CollapseDirectory {
            6
        } else {
            0
        };
        if index.is_sparse()
            || cache_flags != flags
            || has_pathspec
            || dirwalk.recurse_repositories
            || dirwalk.emit_ignored.is_some()
            || dirwalk.emit_tracked
            || dirwalk.emit_pruned
            || dirwalk.emit_empty_directories
            || dirwalk.emit_collapsed.is_some()
            || dirwalk.for_deletion.is_some()
            || dirwalk.symlinks_to_directories_are_ignored_like_directories
        {
            gix_trace::debug!("untracked cache options differ from Git's cached walk");
            return Ok(None);
        }
        let (cache, trust_monitor) = match refresh.as_deref_mut() {
            Some(Self {
                untracked: Some(cache),
                use_untracked,
                valid,
                changed,
                ..
            }) => {
                if *use_untracked {
                    // An uncertain tracked entry must not create a phantom child in a cached listing.
                    for (entry, valid) in index.entries().iter().zip(valid) {
                        if !valid.load(Ordering::Relaxed)
                            || entry.flags.intersects(
                                gix_index::entry::Flags::SKIP_WORKTREE | gix_index::entry::Flags::ASSUME_VALID,
                            )
                        {
                            *changed.get_mut() |= cache.invalidate_path(entry.path(index), lookup.is_some());
                        }
                    }
                }
                (&*cache, *use_untracked)
            }
            Some(_) => return Ok(None),
            None => {
                let Some(cache) = index.untracked() else {
                    return Ok(None);
                };
                (cache, false)
            }
        };
        if !trust_monitor && !supported_names(index, cache) {
            return Ok(None);
        }
        if cache.directories().iter().all(|dir| dir.stat().is_none()) {
            gix_trace::debug!("untracked cache has no valid directory listings; scanning directories");
            return Ok(None);
        }
        let listing = listing(
            repo,
            index,
            cache,
            lookup,
            trust_monitor,
            dirwalk.allow_untyped_untracked && options.rewrites.is_none(),
        );
        match listing {
            Ok(Some(listing)) => {
                gix_trace::debug!(
                    cached_directories = listing.directories.len(),
                    "prepared untracked directory cache"
                );
                Ok(Some(listing))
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

pub(super) fn supported_names(index: &gix_index::State, cache: &UntrackedCache) -> bool {
    // shortcut: UNTR does not record filename composition, reuse non-ASCII names once that policy can be validated.
    index.entries().iter().all(|entry| entry.path(index).is_ascii())
        && cache
            .directories()
            .iter()
            .all(|dir| dir.name().is_ascii() && dir.untracked_entries().iter().all(|name| name.is_ascii()))
}

fn listing<'index>(
    repo: &Repository,
    index: &'index gix_index::State,
    cache: &UntrackedCache,
    lookup: Option<&gix_index::AccelerateLookup<'index>>,
    trust_monitor: bool,
    allow_untyped: bool,
) -> Result<Option<CachedListing>> {
    let stat_options = (!trust_monitor)
        .then(|| {
            let mut options = repo.stat_options()?;
            options.trust_ctime &= options.check_stat;
            Ok::<_, crate::Error>(options)
        })
        .transpose()?;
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
    // Parents precede their children in UNTR. An invalid parent may still supply ignore rules to a valid child.
    let dirs = cache.directories();
    let mut needed = vec![false; dirs.len()];
    for (pos, dir) in dirs.iter().enumerate().rev() {
        needed[pos] = dir.stat().is_some() || dir.sub_directories().iter().any(|&child| needed[child]);
    }
    let mut out = CachedListing::default();
    let mut parents = Vec::new();
    let mut pending = vec![(0, BString::default())];
    while let Some((position, path)) = pending.pop() {
        let dir = &dirs[position];
        if let Some(lookup) = lookup
            && let Some(entry) = index.entry_closest_to_directory_or_directory_icase(path.as_bstr(), true, lookup)
            && entry.path(index).get(..path.len()) != Some(path.as_slice())
        {
            bail!(message("cached directory spelling differs from the index"));
        }
        if !needed[position] {
            continue;
        }
        let disk_path = || crate::path::from_bstr(&path).map(|path| root.join(path));
        let valid = if let Some(options) = stat_options {
            let Ok(metadata) = Metadata::from_path_no_follow(&disk_path()?) else {
                continue;
            };
            if !metadata.is_dir() {
                continue;
            }
            dir.stat().is_some_and(|cached| {
                !cached.is_racy(index.timestamp(), options)
                    && Stat::from_fs(&metadata).is_ok_and(|actual| cached.matches(&actual, options))
            })
        } else {
            dir.stat().is_some()
        };
        if (!valid || dir.exclude_file_oid().is_some() || stat_options.is_some())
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
            || (!allow_untyped && dir.untracked_entries().iter().any(|name| !name.ends_with(b"/")))
        {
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
    // Only tracked directories need names. A confirmed tracked file prevents collapsing its ancestors.
    let mut previous = b"".as_slice();
    for entry in index.entries() {
        let path = entry.path(index);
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
                        && Metadata::from_path_no_follow(&root.join(crate::path::from_bstr(&path[..end])?)).is_ok_and(
                            |metadata| {
                                if directory {
                                    metadata.is_dir()
                                } else {
                                    metadata.is_file() || metadata.is_symlink()
                                }
                            },
                        )))
            {
                if directory {
                    dir.entries.push((name.to_owned(), Kind::Directory.into()));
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
    Ok(Some(out))
}

fn component(name: &BStr) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(&b'/') && !name.contains(&b'\\')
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
