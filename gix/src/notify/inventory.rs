use std::{
    collections::{BTreeMap, HashSet},
    hash::{DefaultHasher, Hasher},
    path::{Path, PathBuf},
};

use gix_error::{ErrorExt, Result, ResultExt, message};
use gix_hashtable::hash_table::HashTable;

use gix_notify::Watch;

use super::{DependencyKind, InvalidationPath, Layout, same_path};
use crate::Repository;

pub(super) fn directory_lookup(paths: impl IntoIterator<Item = PathBuf>) -> HashTable<PathBuf> {
    let paths = paths.into_iter();
    let mut out = HashTable::with_capacity(paths.size_hint().0);
    for path in paths {
        out.insert_unique(path_hash(&path), path, |path| path_hash(path));
    }
    out
}

pub(super) fn path_hash(path: &Path) -> u64 {
    let mut hasher = DefaultHasher::new();
    // Like the index's icase lookup, fold hashes but resolve collisions using the current case rules.
    for component in path.components() {
        let bytes = component.as_os_str().as_encoded_bytes();
        hasher.write_usize(bytes.len());
        for byte in bytes {
            // Windows prefix components retain raw separators despite comparing by parsed prefix.
            let byte = if cfg!(windows) && *byte == b'\\' {
                b'/'
            } else {
                byte.to_ascii_lowercase()
            };
            hasher.write_u8(byte);
        }
    }
    hasher.finish()
}

pub(super) fn index_fingerprint(index: &gix_index::State) -> Result<gix_hash::ObjectId> {
    use gix_index::entry::Flags;

    // Ordinary staging does not change directory coverage. Trackedness is checked only at ignore boundaries.
    let mut hash = gix_hash::hasher(gix_hash::Kind::longest());
    for entry in index.entries() {
        let path = entry.path(index);
        let is_ignore = path
            .rsplit(|byte| *byte == b'/')
            .next()
            .is_some_and(|name| name.eq_ignore_ascii_case(b".gitignore"));
        if !is_ignore && !matches!(entry.mode, gix_index::entry::Mode::COMMIT | gix_index::entry::Mode::DIR) {
            continue;
        }
        let mut metadata = [0; 17];
        metadata[..8].copy_from_slice(&(path.len() as u64).to_le_bytes());
        metadata[8..12].copy_from_slice(&entry.mode.bits().to_le_bytes());
        metadata[12..16].copy_from_slice(
            &(entry.flags & (Flags::SKIP_WORKTREE | Flags::STAGE_MASK | Flags::ASSUME_VALID | Flags::UPTODATE))
                .bits()
                .to_le_bytes(),
        );
        metadata[16] = if is_ignore { entry.id.as_slice().len() as u8 } else { 0 };
        hash.update(&metadata);
        hash.update(path);
        // Ignore rules may come from the index; ordinary blob IDs and stat data don't affect coverage.
        if is_ignore {
            hash.update(entry.id.as_slice());
        }
    }
    hash.try_finalize()
}

fn watch_directory(layout: &Layout, watches: &mut BTreeMap<PathBuf, bool>, path: &Path, recursive: bool) {
    let mut candidate = path;
    let mut recursive = recursive;
    while layout.contains(candidate) {
        if candidate.is_dir() {
            watches
                .entry(candidate.to_owned())
                .and_modify(|value| *value |= recursive)
                .or_insert(recursive);
            return;
        }
        let Some(parent) = candidate.parent() else { return };
        candidate = parent;
        recursive = false;
    }
}

pub(super) fn watch_parent(layout: &Layout, watches: &mut BTreeMap<PathBuf, bool>, path: &Path) {
    if layout.contains(path)
        && let Some(parent) = path.parent()
    {
        watch_directory(layout, watches, parent, false);
    }
}

pub(super) fn metadata_watches(
    layout: &Layout,
    worktree_filter: Option<&[PathBuf]>,
    ignore_case: bool,
) -> Result<BTreeMap<PathBuf, bool>> {
    let mut out = BTreeMap::new();
    for root in [&layout.git_dir, &layout.common_dir] {
        watch_directory(layout, &mut out, root, false);
        watch_directory(layout, &mut out, &root.join("refs"), true);
        // Keep both storage layouts observable across backend switches. Stacks are flat, and
        // watching their directory covers tables.list replacement and table compaction.
        watch_directory(layout, &mut out, &root.join("reftable"), false);
    }
    // Git removes these administrative entries even when the linked worktree is outside our roots.
    let worktrees = layout.common_dir.join("worktrees");
    watch_directory(layout, &mut out, &worktrees, false);
    match std::fs::read_dir(&worktrees) {
        Ok(entries) => {
            for entry in entries {
                let entry = entry.or_raise(|| message("could not read a linked-worktree administrative entry"))?;
                if worktree_filter
                    .is_some_and(|paths| !paths.iter().any(|path| same_path(path, &entry.path(), ignore_case)))
                {
                    continue;
                }
                if entry
                    .file_type()
                    .or_raise(|| message!("could not inspect linked-worktree directory {}", entry.path().display()))?
                    .is_dir()
                {
                    // Also cover incomplete worktrees before their gitdir file is created.
                    watch_directory(layout, &mut out, &entry.path(), false);
                    // A table-backed HEAD never updates the loose HEAD placeholder.
                    watch_directory(layout, &mut out, &entry.path().join("reftable"), false);
                }
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(err.and_raise(message!("could not list linked worktrees in {}", worktrees.display()))),
    }
    merge_watches(&mut out, private_metadata_watches(layout));
    Ok(out)
}

pub(super) fn additional_watches(paths: &[InvalidationPath]) -> Result<BTreeMap<PathBuf, bool>> {
    let mut watches = BTreeMap::new();
    for dependency in paths {
        for candidate in dependency.path.ancestors() {
            match std::fs::metadata(candidate) {
                Ok(metadata) if metadata.is_dir() => {
                    let recursive = candidate == dependency.path;
                    watches
                        .entry(candidate.to_owned())
                        .and_modify(|mode| *mode |= recursive)
                        .or_insert(recursive);
                    if !recursive {
                        break;
                    }
                }
                Ok(_) if candidate == dependency.path => {}
                // Some filesystems report a missing child rather than NotADirectory for a blocked path.
                Ok(_) => {
                    return Err(
                        std::io::Error::from(std::io::ErrorKind::NotADirectory).and_raise(message!(
                            "cannot watch {} because {} is not a directory",
                            dependency.path.display(),
                            candidate.display()
                        )),
                    );
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => {
                    return Err(err.and_raise(message!(
                        "could not inspect additional monitor path {}",
                        candidate.display()
                    )));
                }
            }
        }
    }
    Ok(watches)
}

pub(super) fn merge_watches(into: &mut BTreeMap<PathBuf, bool>, watches: BTreeMap<PathBuf, bool>) {
    for (path, recursive) in watches {
        into.entry(path)
            .and_modify(|mode| *mode |= recursive)
            .or_insert(recursive);
    }
}

/// Per-checkout metadata and dependencies, without rediscovering shared worktree membership.
pub(super) fn private_metadata_watches(layout: &Layout) -> BTreeMap<PathBuf, bool> {
    let mut out = BTreeMap::new();
    watch_directory(layout, &mut out, &layout.git_dir, false);
    watch_directory(layout, &mut out, &layout.git_dir.join("refs"), true);
    watch_directory(layout, &mut out, &layout.git_dir.join("reftable"), false);
    for name in ["rebase-apply", "rebase-merge", "sequencer"] {
        watch_directory(layout, &mut out, &layout.git_dir.join(name), true);
    }
    for dependency in &layout.dependencies {
        watch_parent(layout, &mut out, &dependency.path);
    }
    if let Some(root) = &layout.worktree {
        watch_directory(layout, &mut out, root, false);
    }
    out
}

/// Only the shallow administrative dependencies needed to keep ignore-aware coverage current.
pub(super) fn dependency_watches(layout: &Layout) -> BTreeMap<PathBuf, bool> {
    let mut out = BTreeMap::new();
    for root in [&layout.git_dir, &layout.common_dir] {
        watch_directory(layout, &mut out, root, false);
        // Mirror loose HEAD dependencies without reading refs or discovering other worktrees.
        watch_directory(layout, &mut out, &root.join("reftable"), false);
    }
    for dependency in &layout.dependencies {
        if dependency.kind != DependencyKind::Attributes {
            watch_parent(layout, &mut out, &dependency.path);
        }
    }
    watch_parent(layout, &mut out, &layout.index);
    if let Some(root) = &layout.worktree {
        watch_directory(layout, &mut out, root, false);
    }
    out
}

pub(super) fn recursive_root_watch(root: &Path) -> Result<Watch> {
    let path = gix_path::canonicalize(root)
        .map(Into::into)
        .or_raise(|| message!("could not resolve worktree notification root {}", root.display()))?;
    Ok(Watch { path, recursive: true })
}

#[derive(Default)]
pub(super) struct Directories {
    root: PathBuf,
    pub(super) files: Option<Box<super::excludes::FileFilter>>,
    pub watches: BTreeMap<PathBuf, bool>,
    pub repositories: HashSet<PathBuf>,
    /// Known directory names, with whether their descendants have been discovered.
    pub paths: BTreeMap<PathBuf, bool>,
    ignored: std::collections::BTreeSet<crate::bstr::BString>,
    excluded: HashSet<PathBuf>,
    pub(super) disk_repositories: HashSet<PathBuf>,
    /// Members of `paths` that explicit directory watches leave out until their parent reports a change.
    unsearchable: HashSet<PathBuf>,
    #[cfg(test)]
    pub read_dir_calls: u32,
    recursive: HashSet<PathBuf>,
    changed: HashSet<PathBuf>,
    local: bool,
    error: Option<gix_error::Error>,
}

impl gix_dir::walk::Delegate for Directories {
    fn should_interrupt(&self) -> bool {
        false
    }

    fn emit(&mut self, _: gix_dir::EntryRef<'_>, _: Option<gix_dir::entry::Status>) -> gix_dir::walk::Action {
        if self.error.is_some() {
            std::ops::ControlFlow::Break(())
        } else {
            std::ops::ControlFlow::Continue(())
        }
    }

    fn can_recurse(&mut self, entry: gix_dir::EntryRef<'_>, recurse: bool) -> bool {
        if self.error.is_some() {
            return false;
        }
        let repository_sentinel = !entry.rela_path.is_empty()
            && entry.disk_kind == Some(gix_dir::entry::Kind::Repository)
            && matches!(
                entry.status,
                gix_dir::entry::Status::Tracked | gix_dir::entry::Status::Untracked
            );
        let path = match gix_path::from_bstr(entry.rela_path.as_ref()) {
            Ok(path) => self.root.join(path),
            Err(err) => {
                self.error = Some(err);
                return false;
            }
        };
        // A local shallow update collects only the changed subtrees. Traverse
        // their ancestors for classification without replacing ancestor records.
        if self.local && !path.ancestors().any(|parent| self.changed.contains(parent)) {
            return recurse && self.changed.iter().any(|changed| changed.starts_with(&path));
        }
        if entry.property != Some(gix_dir::entry::Property::DotGit) {
            self.paths
                .entry(path.clone())
                .and_modify(|seen| *seen |= recurse)
                .or_insert(recurse);
        }
        if repository_sentinel && path.join(".git").symlink_metadata().is_ok() {
            self.disk_repositories.insert(path.clone());
        }
        if recurse
            && path != self.root
            && path.ancestors().any(|parent| self.recursive.contains(parent))
            && !self
                .changed
                .iter()
                .any(|changed| changed.starts_with(&path) || path.starts_with(changed))
        {
            return false;
        }
        recurse
    }

    /// Remember directories without permission to search them. Status can't access anything in them either.
    ///
    /// Other directories that can't be listed fail once they are watched, as status still sees their tracked files.
    fn visit_error(
        &mut self,
        path: &Path,
        operation: gix_dir::walk::Operation<'_>,
        error: gix_error::Error,
    ) -> Result<()> {
        use gix_dir::walk::Operation;
        let directory = match operation {
            Operation::ReadDirectory { .. } => Some(path),
            Operation::ClassifyEntry { .. } => path.parent(),
            _ => None,
        };
        // Looking up `.` needs permission to search the directory, but not to list it.
        if let Some(directory) = directory
            && directory
                .join(".")
                .symlink_metadata()
                .is_err_and(|err| err.kind() == std::io::ErrorKind::PermissionDenied)
        {
            self.unsearchable.insert(directory.to_owned());
            return Ok(());
        }
        match operation {
            Operation::ReadDirectory { .. } => Ok(()),
            _ => Err(error),
        }
    }
}

pub(super) struct Index<'a> {
    state: &'a gix_index::State,
    lookup: Option<gix_index::AccelerateLookup<'a>>,
}

impl<'a> Index<'a> {
    pub(super) fn new(state: &'a gix_index::State, ignore_case: bool) -> Self {
        Self {
            state,
            lookup: ignore_case.then(|| state.prepare_icase_backing(gix_index::accelerate::Mode::Lazy)),
        }
    }

    fn tracks_directory(&self, path: &crate::bstr::BStr) -> bool {
        match &self.lookup {
            Some(lookup) => self.state.path_is_directory_icase(path, true, lookup),
            None => self.state.path_is_directory(path),
        }
    }
}

pub(super) fn worktree_directories(repo: &Repository, index: &Index<'_>) -> Result<Directories> {
    if let Some(lookup) = &index.lookup {
        lookup.prepare_all();
    }
    worktree_directories_reusing(repo, index, None, &HashSet::new())
}

pub(super) fn worktree_directories_reusing(
    repo: &Repository,
    index: &Index<'_>,
    previous: Option<&Directories>,
    changed: &HashSet<PathBuf>,
) -> Result<Directories> {
    let root = repo
        .workdir()
        .ok_or_else(|| message("cannot enumerate a bare worktree").raise())?;
    let caps = repo
        .config
        .fs_capabilities(None)
        .or_raise(|| message("could not read filesystem options"))?;
    let root = super::repository_path(root, caps.precompose_unicode)?;
    let root = root.as_path();
    let mut excludes = repo
        .excludes(
            index.state,
            None,
            gix_worktree::stack::state::ignore::Source::WorktreeThenIdMappingIfNotSkipped,
        )
        .or_raise(|| message("could not prepare ignore rules for filesystem monitoring"))?;
    // Watch coverage is independent of command-line/environment pathspec settings.
    let mut pathspec = gix_pathspec::Search::from_specs(std::iter::empty(), None, root)
        .or_raise(|| message("could not prepare unrestricted monitor pathspec"))?;
    let git_dir = super::repository_path(repo.git_dir(), caps.precompose_unicode)?;

    let mut directories = Directories {
        root: root.to_owned(),
        files: None,
        watches: BTreeMap::from([(root.to_owned(), false)]),
        repositories: HashSet::new(),
        paths: previous.map_or_else(BTreeMap::new, |previous| previous.paths.clone()),
        ignored: Default::default(),
        excluded: Default::default(),
        disk_repositories: previous.map_or_else(HashSet::new, |previous| previous.disk_repositories.clone()),
        unsearchable: previous.map_or_else(HashSet::new, |previous| previous.unsearchable.clone()),
        #[cfg(test)]
        read_dir_calls: 0,
        recursive: previous
            .into_iter()
            .flat_map(|previous| &previous.watches)
            .filter(|(_, recursive)| **recursive)
            .map(|(path, _)| path.clone())
            .collect(),
        changed: changed.clone(),
        local: previous.is_none() && !changed.is_empty(),
        error: None,
    };
    directories
        .paths
        .retain(|path, _| !changed.iter().any(|changed| path.starts_with(changed)));
    directories
        .disk_repositories
        .retain(|path| !changed.iter().any(|changed| path.starts_with(changed)));
    directories
        .unsearchable
        .retain(|path| !changed.iter().any(|changed| path.starts_with(changed)));
    let result = gix_dir::walk(
        root,
        gix_dir::walk::Context {
            git_dir_realpath: &git_dir,
            current_dir: repo.current_dir(),
            index: index.state,
            ignore_case_index_lookup: index.lookup.as_ref(),
            pathspec: &mut pathspec,
            pathspec_attributes: &mut |_, _, _, _| Ok(()),
            excludes: Some(&mut excludes.inner),
            objects: &repo.objects,
            explicit_traversal_root: Some(root),
        },
        gix_dir::walk::Options {
            precompose_unicode: caps.precompose_unicode,
            ignore_case: caps.ignore_case,
            ..Default::default()
        },
        &mut directories,
    );
    if let Some(err) = directories.error.take() {
        return Err(err.and_raise(message(
            "could not represent a directory path for filesystem monitoring",
        )));
    }
    let _walk = result.or_raise(|| message("could not enumerate directories for filesystem monitoring"))?;
    directories.recheck(repo, index)?;
    #[cfg(test)]
    {
        directories.read_dir_calls = _walk.0.read_dir_calls;
    }
    directories.recursive.clear();
    directories.changed.clear();
    Ok(directories)
}

impl Directories {
    /// Update explicit directory watches when rules and index coverage are unchanged.
    /// The caller supplies complete invalidation scopes under retained shallow parents.
    pub(super) fn refresh_shallow(
        &mut self,
        repo: &Repository,
        index: &Index<'_>,
        changed: &HashSet<PathBuf>,
    ) -> Result {
        let update = worktree_directories_reusing(repo, index, None, changed)?;
        let affected = |path: &Path| path.ancestors().any(|ancestor| changed.contains(ancestor));
        if self.watches.values().any(|recursive| *recursive) {
            self.watches = self.watches_for_backend(false);
        }
        self.watches.retain(|path, _| !affected(path));
        self.watches.extend(update.watches_for_backend(false));
        self.paths.retain(|path, _| !affected(path));
        self.paths.extend(update.paths);
        self.disk_repositories.retain(|path| !affected(path));
        self.disk_repositories.extend(update.disk_repositories);
        self.unsearchable.retain(|path| !affected(path));
        self.unsearchable.extend(update.unsearchable);
        self.repositories.retain(|path| !affected(path));
        self.repositories.extend(update.repositories);
        self.excluded.retain(|path| !affected(path));
        self.excluded.extend(update.excluded);
        self.ignored.retain(|path| {
            !affected(
                &self
                    .root
                    .join(gix_path::from_byte_slice(path.as_slice()).expect("inventory paths came from the worktree")),
            )
        });
        self.ignored.extend(update.ignored);
        #[cfg(test)]
        {
            self.read_dir_calls = update.read_dir_calls;
        }
        Ok(())
    }

    /// Reuse the discovery walk's directory list when the backend would otherwise walk it again.
    pub(super) fn watches_for_backend(&self, native_recursive: bool) -> BTreeMap<PathBuf, bool> {
        if native_recursive || !self.watches.values().any(|recursive| *recursive) {
            return self.watches.clone();
        }
        self.paths
            .keys()
            .filter(|path| !self.unsearchable.contains(*path))
            .filter(|path| {
                self.watches.contains_key(*path)
                    || path
                        .ancestors()
                        .skip(1)
                        .any(|parent| self.watches.get(parent) == Some(&true))
            })
            .map(|path| (path.clone(), false))
            .collect()
    }

    pub(super) fn index_fingerprint(&self, index: &Index<'_>) -> Result<gix_hash::ObjectId> {
        let mut hash = gix_hash::hasher(gix_hash::Kind::longest());
        hash.update(index_fingerprint(index.state)?.as_slice());
        for path in &self.ignored {
            let tracked = index.tracks_directory(path.as_ref());
            hash.update(&(path.len() as u64).to_le_bytes());
            hash.update(path);
            hash.update(&[u8::from(tracked)]);
        }
        hash.try_finalize()
    }

    /// Re-evaluate known directories without enumerating their contents. Reenabled subtrees need
    /// local discovery because their contents could change while they were not watched.
    pub(super) fn recheck(&mut self, repo: &Repository, index: &Index<'_>) -> Result<HashSet<PathBuf>> {
        #[cfg(test)]
        {
            self.read_dir_calls = 0;
        }
        let ignore_case = index.lookup.is_some();
        let mut excludes = repo.excludes(
            index.state,
            None,
            gix_worktree::stack::state::ignore::Source::WorktreeThenIdMappingIfNotSkipped,
        )?;
        self.watches = BTreeMap::from([(self.root.clone(), false)]);
        self.ignored.clear();
        let previously_excluded = std::mem::take(&mut self.excluded);
        self.repositories = self.disk_repositories.clone();
        let mut gitlinks = Vec::new();
        let mut sparse = Vec::new();
        for entry in index
            .state
            .entries()
            .iter()
            .filter(|entry| matches!(entry.mode, gix_index::entry::Mode::COMMIT | gix_index::entry::Mode::DIR))
        {
            let path = self.root.join(gix_path::from_bstr(entry.path(index.state))?);
            if entry.mode == gix_index::entry::Mode::COMMIT {
                gitlinks.push(path);
            } else if entry.flags.contains(gix_index::entry::Flags::SKIP_WORKTREE) {
                sparse.push(path);
            }
        }
        let gitlinks = directory_lookup(gitlinks);
        let sparse = directory_lookup(sparse);
        let mut discover = HashSet::new();
        for (path, discovered) in &self.paths {
            if path == &self.root
                || path
                    .ancestors()
                    .skip(1)
                    .any(|parent| self.excluded.contains(parent) || self.repositories.contains(parent))
            {
                continue;
            }
            let relative = gix_path::into_bstr(
                path.strip_prefix(&self.root)
                    .expect("inventory paths are inside the root"),
            )?;
            let relative = gix_path::to_unix_separators_on_windows(relative);
            let ignored = excludes
                .at_entry(relative.as_ref(), Some(gix_index::entry::Mode::DIR))?
                .is_excluded();
            let tracked = ignored && index.tracks_directory(relative.as_ref());
            if ignored {
                self.ignored.insert(relative.into_owned());
            }
            let is_gitlink = gitlinks
                .find(path_hash(path), |gitlink| super::same_path(gitlink, path, ignore_case))
                .is_some();
            let excluded = ignored && !tracked
                || sparse
                    .find(path_hash(path), |directory| {
                        super::same_path(directory, path, ignore_case)
                    })
                    .is_some();
            if excluded {
                self.excluded.insert(path.clone());
            } else {
                if is_gitlink {
                    self.repositories.insert(path.clone());
                }
                self.watches
                    .entry(path.clone())
                    .or_insert(!self.repositories.contains(path));
                if (!discovered || previously_excluded.contains(path)) && !self.repositories.contains(path) {
                    discover.insert(path.clone());
                }
            }
            if excluded || self.repositories.contains(path) {
                for parent in path
                    .ancestors()
                    .skip(1)
                    .take_while(|parent| parent.starts_with(&self.root))
                {
                    self.watches.insert(parent.to_owned(), false);
                }
            }
        }
        let watches = std::mem::take(&mut self.watches);
        self.watches = watches
            .iter()
            .filter(|(path, _)| {
                !path
                    .ancestors()
                    .skip(1)
                    .any(|parent| watches.get(parent) == Some(&true))
            })
            .map(|(path, recursive)| (path.clone(), *recursive))
            .collect();
        Ok(discover)
    }
}
