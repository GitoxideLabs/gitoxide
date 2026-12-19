use std::{io::Read, rc::Rc};

use crate::error::{ErrorExt, ResultExt, message};
use crate::{Repository, Result, submodule};
use gix_fs::FileOrSymlink;

/// Where to load `.gitmodules` from, in order of preference: a worktree snapshot,
/// an object ID from the index, or the `HEAD` tree, where the file may still be absent.
///
/// The loader and status monitor share this selection so the monitor can tell whether
/// a change to `HEAD` could affect submodule configuration without reading the tree.
enum ModulesSource {
    Worktree(submodule::ModulesSnapshot),
    Index(gix_hash::ObjectId),
    Head,
}

impl Repository {
    /// Open the `.gitmodules` file as present in the worktree, or return `None` if no such file is available.
    /// Symlinked worktree `.gitmodules` files are silently ignored so content outside the repository
    /// cannot become active submodule configuration by being linked into the worktree.
    /// Note that git configuration is also contributing to the result based on the current snapshot.
    /// Only sections accepted by the repository's configuration filter contribute overrides.
    ///
    /// Note that his method will not look in other places, like the index or the `HEAD` tree.
    pub fn open_modules_file(&self) -> Result<Option<gix_submodule::File>> {
        let path = match self.modules_path() {
            Some(path) => path,
            None => return Ok(None),
        };
        match gix_fs::open_read_only_no_follow(&path) {
            Ok(FileOrSymlink::File(file)) => self.read_modules_file(file, path).map(Some),
            Ok(FileOrSymlink::Symlink) => Ok(None),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err.and_raise(message("Could not open '.gitmodules' file"))),
        }
    }

    fn read_modules_file(&self, mut file: std::fs::File, path: std::path::PathBuf) -> Result<gix_submodule::File> {
        let mut buf = Vec::new();
        file.read_to_end(&mut buf)
            .or_raise(|| message("Could not read '.gitmodules' file"))?;
        self.modules_from_bytes(&buf, Some(path))
    }

    /// Return a shared [`.gitmodules` file](submodule::File) which is updated automatically if the in-memory snapshot
    /// has become stale as the underlying file on disk has changed. The snapshot based on the file on disk is shared across all
    /// clones of this repository.
    ///
    /// If a file on disk isn't present, we will try to load it from the index, and finally from the current tree.
    /// In the latter two cases, the result will not be cached in this repository instance as we can't detect freshness anymore,
    /// so time this method is called a new [modules file](submodule::ModulesSnapshot) will be created.
    ///
    /// Note that git configuration is also contributing to the result based on the current snapshot.
    pub fn modules(&self) -> Result<Option<submodule::ModulesSnapshot>> {
        let id = match self.modules_source()? {
            ModulesSource::Worktree(modules) => return Ok(Some(modules)),
            ModulesSource::Index(id) => id,
            ModulesSource::Head => {
                let Some(id) = self.head()?.try_peel_to_id()? else {
                    return Ok(None);
                };
                let tree = id.object()?.peel_to_commit()?.tree()?;
                let Some(entry) = tree.find_entry(submodule::MODULES_FILE) else {
                    return Ok(None);
                };
                entry.inner.oid.to_owned()
            }
        };
        Ok(Some(gix_parallel::OwnShared::new(
            self.modules_from_bytes(&self.find_object(id)?.data, None)?.into(),
        )))
    }

    #[cfg(feature = "status-monitor")]
    pub(crate) fn modules_depend_on_head(&self) -> Result<bool> {
        Ok(matches!(self.modules_source()?, ModulesSource::Head))
    }

    fn modules_source(&self) -> Result<ModulesSource> {
        if let Some(path) = self.modules_path()
            && let Some(modules) = self.modules.recent_snapshot(&path, gix_fs::Symlinks::Ignore, |file| {
                self.read_modules_file(file, path.clone()).map(Some)
            })?
        {
            return Ok(ModulesSource::Worktree(modules));
        }
        Ok(self
            .try_index()?
            .and_then(|index| {
                index
                    .entry_by_path(submodule::MODULES_FILE.into())
                    .map(|entry| entry.id)
            })
            .map_or(ModulesSource::Head, ModulesSource::Index))
    }

    fn modules_from_bytes(&self, bytes: &[u8], path: Option<std::path::PathBuf>) -> Result<gix_submodule::File> {
        gix_submodule::File::from_bytes(bytes, path, &self.trusted_submodule_config()?)
    }

    /// Copy the `[submodule]` and `[submodule "<name>"]` sections from the superproject's resolved config
    /// that pass its configured section filter.
    ///
    /// This keeps `.gitmodules` overrides and activation checks subject to the same trust policy.
    /// The returned config does not include values from `.gitmodules` itself.
    pub(crate) fn trusted_submodule_config(&self) -> Result<gix_config::File> {
        let mut config = gix_config::File::new(self.config.resolved.meta_owned());
        for section in self
            .config
            .resolved
            .sections_by_name_and_filter("submodule", self.filter_config_section())
            .into_iter()
            .flatten()
        {
            config.push_section(section.to_owned())?;
        }
        Ok(config)
    }

    /// Return the list of available submodules, or `None` if there is no submodule configuration.
    #[doc(alias = "git2")]
    pub fn submodules(&self) -> Result<Option<impl Iterator<Item = crate::Submodule<'_>>>> {
        let modules = match self.modules()? {
            None => return Ok(None),
            Some(m) => m,
        };
        let shared_state = Rc::new(submodule::SharedState::new(self, modules));
        Ok(Some(
            shared_state
                .modules
                .names()
                .map(ToOwned::to_owned)
                .collect::<Vec<_>>()
                .into_iter()
                .map(move |name| crate::Submodule {
                    state: shared_state.clone(),
                    name,
                }),
        ))
    }
}
