//! A transaction for editing one physical configuration file.

use std::{
    io::Read,
    ops::{Deref, DerefMut},
};

use gix_error::{ErrorExt, ResultExt, bail, message};

use super::FileTransaction;
use crate::Result;

impl FileTransaction {
    pub(crate) fn open(
        path: std::path::PathBuf,
        source: gix_config::Source,
        trust: gix_sec::Trust,
        lock_mode: gix_lock::acquire::Fail,
        shared_repository_permissions: gix_fs::SharedPermissions,
        sync_method: Option<gix_fs::FsyncMethod>,
    ) -> Result<Self> {
        let mut lock = gix_lock::File::acquire(
            &path,
            lock_mode,
            None,
            shared_repository_permissions,
            Some(&gix_lock::acquire::resolve_symlink),
        )
        .or_raise(|| message("Could not acquire the lock for the configuration file"))?;
        let path = lock.resource_path();
        let config = match std::fs::File::open(&path) {
            Ok(mut file) => {
                let permissions = file
                    .metadata()
                    .or_raise(|| message!("Could not read metadata of the configuration file at {path:?}"))?
                    .permissions();
                lock.with_mut(|file| file.set_permissions(permissions))
                    .or_raise(|| message!("Could not write the configuration file at {path:?}"))?;
                let mut bytes = Vec::new();
                file.read_to_end(&mut bytes)
                    .or_raise(|| message!("Could not read the configuration file at {path:?}"))?;
                gix_config::File::from_bytes_no_includes(
                    &bytes,
                    gix_config::file::Metadata::from(source).at(path.clone()).with(trust),
                    Default::default(),
                )
                .or_raise(|| message!("Could not parse the configuration file at {path:?}"))?
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                gix_config::File::new(gix_config::file::Metadata::from(source).at(path).with(trust))
            }
            Err(err) => {
                bail!(err.and_raise(message!("Could not read the configuration file at {path:?}")));
            }
        };
        Ok(FileTransaction {
            lock,
            config,
            sync_method,
        })
    }

    /// Write this physical file atomically without changing any repository instance.
    /// Sync the lock file using `core.fsyncMethod` when `core.fsync` selects `config`.
    /// A sync or close error leaves the original file in place.
    pub fn commit(mut self) -> Result<()> {
        let path = self.lock.resource_path();
        self.config
            .write_to(&mut self.lock)
            .or_raise(|| message!("Could not write the configuration file at {path:?}"))?;
        if let Some(method) = self.sync_method {
            self.lock.with_mut(|file| gix_fs::sync(file, method)).or_raise(|| {
                message!("Could not sync the configuration file at {path:?}").with("path", path.as_path())
            })?;
        }
        self.lock
            .commit_closed()
            .or_raise(|| message("Could not commit the configuration file lock"))?;
        Ok(())
    }
}

/// Resolve Git's effective `core.sharedRepository` permission policy.
///
/// # Lookup peculiarities
///
/// The normal caller passes the repository's already-resolved configuration snapshot, not the physical file that
/// [`FileTransaction`] is about to edit. The snapshot contains expanded includes and configuration scopes in precedence
/// order. Consequently, changing `core.sharedRepository` through that transaction doesn't affect the permissions of the same
/// transaction; the repository must be reloaded before a later transaction observes the new value.
///
/// Section and key matching is ASCII-case-insensitive. Sections are visited in merged load order, but only when `filter`
/// accepts their metadata and the header is exactly `[core]`, without a subsection. Within each eligible section,
/// [`gix_config::file::SectionRef::value_implicit()`] selects the last `sharedRepository` entry. Sections without such an
/// entry are skipped, and the last value remaining across all eligible sections wins, matching Git's single-value config
/// lookup. Thus a later rejected section, `[core "subsection"]`, or `[core]` section without this key doesn't mask an
/// earlier accepted value.
///
/// An absent key means the default `umask` policy. A bare `sharedRepository` entry is different: it is an implicit boolean
/// `true`, equivalent to `group`.
///
/// Values are parsed by [`crate::config::tree::core::SharedRepository::try_into_shared_repository()`].
pub(crate) fn shared_repository_permissions(
    config: &gix_config::File,
    filter: fn(&gix_config::file::Metadata) -> bool,
) -> Result<gix_fs::SharedPermissions> {
    let value = config.sections_by_name_and_filter("core", filter).and_then(|sections| {
        sections
            .filter(|section| section.header().subsection_name().is_none())
            .filter_map(|section| section.value_implicit("sharedRepository"))
            .last()
    });
    let Some(value) = value else {
        return Ok(gix_fs::SharedPermissions::Umask);
    };
    crate::config::tree::Core::SHARED_REPOSITORY.try_into_shared_repository(value)
}

impl Deref for FileTransaction {
    type Target = gix_config::File;

    fn deref(&self) -> &Self::Target {
        &self.config
    }
}

impl DerefMut for FileTransaction {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.config
    }
}
