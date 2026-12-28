use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

use crate::error::{ErrorExt, ResultExt, bail, message, validation};
use gix_discover::DOT_GIT_DIR;
use gix_fs::SharedPermissions;

use crate::config::fsync::{Components, Settings};
use crate::{Error, Result};

fn io_error(source: std::io::Error, action: &str, path: &Path) -> Error {
    source.and_raise(message!("{action} at \"{}\"", path.display()))
}

/// The kind of repository to create.
#[derive(Debug, Copy, Clone)]
pub enum Kind {
    /// An empty repository with a `.git` folder, setup to contain files in its worktree.
    WithWorktree,
    /// A bare repository without a worktree.
    Bare,
}

const TPL_INFO_EXCLUDE: &[u8] = include_bytes!("assets/init/info/exclude");
const TPL_HOOKS_APPLYPATCH_MSG: &[u8] = include_bytes!("assets/init/hooks/applypatch-msg.sample");
const TPL_HOOKS_COMMIT_MSG: &[u8] = include_bytes!("assets/init/hooks/commit-msg.sample");
const TPL_HOOKS_FSMONITOR_WATCHMAN: &[u8] = include_bytes!("assets/init/hooks/fsmonitor-watchman.sample");
const TPL_HOOKS_POST_UPDATE: &[u8] = include_bytes!("assets/init/hooks/post-update.sample");
const TPL_HOOKS_PRE_APPLYPATCH: &[u8] = include_bytes!("assets/init/hooks/pre-applypatch.sample");
const TPL_HOOKS_PRE_COMMIT: &[u8] = include_bytes!("assets/init/hooks/pre-commit.sample");
const TPL_HOOKS_PRE_MERGE_COMMIT: &[u8] = include_bytes!("assets/init/hooks/pre-merge-commit.sample");
const TPL_HOOKS_PRE_PUSH: &[u8] = include_bytes!("assets/init/hooks/pre-push.sample");
const TPL_HOOKS_PRE_REBASE: &[u8] = include_bytes!("assets/init/hooks/pre-rebase.sample");
const TPL_HOOKS_PREPARE_COMMIT_MSG: &[u8] = include_bytes!("assets/init/hooks/prepare-commit-msg.sample");
const TPL_HOOKS_DOCS_URL: &[u8] = include_bytes!("assets/init/hooks/docs.url");
const TPL_DESCRIPTION: &[u8] = include_bytes!("assets/init/description");
const TPL_HEAD: &[u8] = include_bytes!("assets/init/HEAD");

struct PathCursor<'a>(&'a mut PathBuf);

struct NewDir<'a>(&'a mut PathBuf, SharedPermissions);

impl PathCursor<'_> {
    fn at(&mut self, component: &str) -> &Path {
        self.0.push(component);
        self.0.as_path()
    }
}

impl NewDir<'_> {
    fn at(self, component: &str) -> Result<Self> {
        self.0.push(component);
        create_dir(self.0, self.1)?;
        Ok(self)
    }
    fn as_mut(&mut self) -> &mut PathBuf {
        self.0
    }
}

impl Drop for NewDir<'_> {
    fn drop(&mut self) {
        self.0.pop();
    }
}

impl Drop for PathCursor<'_> {
    fn drop(&mut self) {
        self.0.pop();
    }
}

fn write_file(
    data: &[u8],
    path: &Path,
    shared_repository_permissions: SharedPermissions,
    sync_method: Option<gix_fs::FsyncMethod>,
) -> Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .append(false)
        .open(path)
        .map_err(|err| io_error(err, "Could not open data", path))?;
    file.write_all(data)
        .map_err(|err| io_error(err, "Could not write data", path))?;
    gix_fs::set_shared_repository_permissions(path, shared_repository_permissions)
        .map_err(|err| io_error(err, "Could not write data", path))?;
    if let Some(method) = sync_method {
        gix_fs::sync(&file, method).map_err(|err| io_error(err, "Could not sync data", path))?;
    }
    Ok(())
}

fn create_dir(p: &Path, shared_repository_permissions: SharedPermissions) -> Result<()> {
    gix_fs::dir::create::all(p, Default::default(), shared_repository_permissions)
        .map_err(|err| io_error(err, "Could not create directory", p))?;
    Ok(())
}

/// Options for use in [`into()`];
#[derive(Copy, Clone, Default)]
pub struct Options {
    /// Control whether the destination directory must be empty when creating a repository with a worktree.
    ///
    /// - `None` (default): initialize like Git and allow a non-empty destination directory, as long as no `.git`
    ///   directory is present.
    /// - `Some(true)`: require an empty destination directory.
    /// - `Some(false)`: explicitly allow initialization into a non-empty destination directory (still requires that no
    ///   `.git` directory is present).
    ///
    /// For clones, checkout failure cleanup is based on whether the destination was already present and non-empty before
    /// initialization began, not on this option alone. In particular, if the destination was empty or had to be created,
    /// cleanup may remove the entire destination, including the created `.git` directory. Preservation of the destination
    /// for inspection or manual cleanup is only guaranteed when the destination was non-empty before the clone started.
    ///
    /// Bare repositories always require an empty destination, regardless of this option.
    pub destination_must_be_empty: Option<bool>,
    /// If set, use these filesystem capabilities to populate the respective git-config fields.
    /// If `None`, the directory will be probed.
    pub fs_capabilities: Option<gix_fs::Capabilities>,
    /// If set to `Some(Sha256)`, write `extensions.objectFormat=sha256`.
    /// Otherwise, create a repository without an explicit object-format extension,
    /// which is interpreted as legacy SHA-1.
    /// In builds without SHA-1 support, `None` means SHA-256.
    ///
    /// If `None` (the default), [`ThreadSafeRepository::init_opts()`][crate::ThreadSafeRepository::init_opts()]
    /// will apply `init.defaultObjectFormat` or `GIT_DEFAULT_HASH` if set.
    pub object_hash: Option<gix_hash::Kind>,
}

fn default_object_hash() -> Option<gix_hash::Kind> {
    #[cfg(feature = "sha1")]
    {
        None
    }
    #[cfg(all(not(feature = "sha1"), feature = "sha256"))]
    {
        Some(gix_hash::Kind::Sha256)
    }
    #[cfg(all(not(feature = "sha1"), not(feature = "sha256")))]
    {
        unreachable!("hash support features are validated by gix-hash")
    }
}

/// Create a new `.git` repository of `kind` within the possibly non-existing `directory`
/// and return its path.
/// Note that this is a simple template-based initialization routine which should be accompanied with additional corrections
/// to respect git configuration, which is accomplished by [its callers][crate::ThreadSafeRepository::init_opts()]
/// that return a [Repository][crate::Repository].
/// This configuration-independent entry point leaves filesystem permissions to the process umask.
/// Rejected non-empty destinations or existing `.git` directories include the display-formatted path as `input` bytes
/// in
/// [metadata](gix_error::Error::metadata()).
pub fn into(directory: impl Into<PathBuf>, kind: Kind, options: Options) -> Result<gix_discover::repository::Path> {
    into_with_capabilities(directory, kind, options, SharedPermissions::Umask, Settings::default())
        .map(|(path, _)| path)
}

pub(crate) fn into_with_capabilities(
    directory: impl Into<PathBuf>,
    kind: Kind,
    Options {
        fs_capabilities,
        destination_must_be_empty,
        object_hash,
    }: Options,
    shared_repository_permissions: SharedPermissions,
    fsync: Settings,
) -> Result<(gix_discover::repository::Path, gix_fs::Capabilities)> {
    let mut dot_git = directory.into();
    let bare = matches!(kind, Kind::Bare);
    let object_hash = object_hash.or_else(default_object_hash);

    if bare || destination_must_be_empty.unwrap_or(false) {
        let num_entries_in_dot_git = fs::read_dir(&dot_git)
            .or_else(|err| {
                if err.kind() == std::io::ErrorKind::NotFound {
                    fs::create_dir_all(&dot_git).and_then(|_| fs::read_dir(&dot_git))
                } else {
                    Err(err)
                }
            })
            .map_err(|err| io_error(err, "Could not open data", &dot_git))?
            .count();
        if num_entries_in_dot_git != 0 {
            bail!(
                validation("Refusing to initialize the non-empty directory as")
                    .with_input(dot_git.display().to_string().into_bytes())
            );
        }
    }

    if !bare {
        dot_git.push(DOT_GIT_DIR);

        if dot_git.is_dir() {
            bail!(
                validation("Refusing to initialize an existing directory")
                    .with_input(dot_git.display().to_string().into_bytes())
            );
        }
    }
    // Git leaves destination ancestors at their umask modes, then shares the Git root before creating children.
    fs::create_dir_all(&dot_git).map_err(|err| io_error(err, "Could not create directory", &dot_git))?;
    gix_fs::set_shared_repository_permissions(&dot_git, shared_repository_permissions)
        .map_err(|err| io_error(err, "Could not create directory", &dot_git))?;

    {
        let mut cursor = NewDir(&mut dot_git, shared_repository_permissions).at("info")?;
        write_file(
            TPL_INFO_EXCLUDE,
            PathCursor(cursor.as_mut()).at("exclude"),
            shared_repository_permissions,
            None,
        )?;
    }

    {
        let mut cursor = NewDir(&mut dot_git, shared_repository_permissions).at("hooks")?;
        for (tpl, filename) in &[
            (TPL_HOOKS_DOCS_URL, "docs.url"),
            (TPL_HOOKS_PREPARE_COMMIT_MSG, "prepare-commit-msg.sample"),
            (TPL_HOOKS_PRE_REBASE, "pre-rebase.sample"),
            (TPL_HOOKS_PRE_PUSH, "pre-push.sample"),
            (TPL_HOOKS_PRE_COMMIT, "pre-commit.sample"),
            (TPL_HOOKS_PRE_MERGE_COMMIT, "pre-merge-commit.sample"),
            (TPL_HOOKS_PRE_APPLYPATCH, "pre-applypatch.sample"),
            (TPL_HOOKS_POST_UPDATE, "post-update.sample"),
            (TPL_HOOKS_FSMONITOR_WATCHMAN, "fsmonitor-watchman.sample"),
            (TPL_HOOKS_COMMIT_MSG, "commit-msg.sample"),
            (TPL_HOOKS_APPLYPATCH_MSG, "applypatch-msg.sample"),
        ] {
            write_file(
                tpl,
                PathCursor(cursor.as_mut()).at(filename),
                shared_repository_permissions,
                None,
            )?;
        }
    }

    {
        let mut cursor = NewDir(&mut dot_git, shared_repository_permissions).at("objects")?;
        create_dir(PathCursor(cursor.as_mut()).at("info"), shared_repository_permissions)?;
        create_dir(PathCursor(cursor.as_mut()).at("pack"), shared_repository_permissions)?;
    }

    {
        let mut cursor = NewDir(&mut dot_git, shared_repository_permissions).at("refs")?;
        create_dir(PathCursor(cursor.as_mut()).at("heads"), shared_repository_permissions)?;
        create_dir(PathCursor(cursor.as_mut()).at("tags"), shared_repository_permissions)?;
    }

    for (tpl, filename, sync_method) in [
        (TPL_HEAD, "HEAD", fsync.method_for(Components::REFERENCE)),
        (TPL_DESCRIPTION, "description", None),
    ] {
        write_file(
            tpl,
            PathCursor(&mut dot_git).at(filename),
            shared_repository_permissions,
            sync_method,
        )?;
    }

    let caps = {
        let (mut config_file, config_path) = {
            let mut cursor = PathCursor(&mut dot_git);
            let config_path = cursor.at("config");
            (
                fs::File::create(config_path).map_err(|err| io_error(err, "Could not create data", config_path))?,
                config_path.to_owned(),
            )
        };
        let mut config = gix_config::File::default();
        let caps = {
            let caps = fs_capabilities.unwrap_or_else(|| gix_fs::Capabilities::probe(&dot_git));
            let mut core = config.new_section("core", None).expect("valid section name");

            core.push("filemode", bool(caps.executable_bit))?;
            core.push("bare", bool(bare))?;
            core.push("logallrefupdates", bool(!bare))?;
            if !caps.symlink {
                core.push("symlinks", bool(false))?;
            }
            core.push("ignorecase", bool(caps.ignore_case))?;
            core.push("precomposeunicode", bool(caps.precompose_unicode))?;
            let shared_repository = match shared_repository_permissions {
                SharedPermissions::Umask => None,
                SharedPermissions::Group => Some("1".to_owned()),
                SharedPermissions::Everybody => Some("2".to_owned()),
                SharedPermissions::Explicit(mode) => Some(format!("0{mode:o}")),
            };
            if let Some(value) = shared_repository {
                core.push("sharedrepository", value)?;
            }

            match object_hash {
                #[cfg(feature = "sha256")]
                Some(gix_hash::Kind::Sha256) => {
                    core.push("repositoryformatversion", "1")?;

                    let mut extensions = config.new_section("extensions", None).expect("valid section name");
                    extensions.push("objectformat", gix_hash::Kind::Sha256.to_string())?;
                }
                _ => {
                    core.push("repositoryformatversion", "0")?;
                }
            }

            caps
        };
        config_file
            .write_all(&config.to_bstring())
            .map_err(|err| io_error(err, "Could not write data", &config_path))?;
        gix_fs::set_shared_repository_permissions(&config_path, shared_repository_permissions)
            .map_err(|err| io_error(err, "Could not write data", &config_path))?;
        if let Some(method) = fsync.method_for(Components::CONFIG) {
            gix_fs::sync(&config_file, method).map_err(|err| io_error(err, "Could not sync data", &config_path))?;
        }
        caps
    };

    Ok((
        gix_discover::repository::Path::from_dot_git_dir(
            dot_git,
            if bare {
                gix_discover::repository::Kind::PossiblyBare
            } else {
                gix_discover::repository::Kind::WorkTree { linked_git_dir: None }
            },
            &gix_fs::current_dir(caps.precompose_unicode)
                .or_raise(|| message("Could not obtain the current directory"))?,
        )
        .expect("by now the `dot_git` dir is valid as we have accessed it"),
        caps,
    ))
}

fn bool(v: bool) -> &'static str {
    match v {
        true => "true",
        false => "false",
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn default_object_hash_matches_available_hash_support() {
        let object_hash = super::default_object_hash();
        #[cfg(feature = "sha1")]
        assert_eq!(
            object_hash, None,
            "SHA1-capable builds keep Git's implicit legacy object format"
        );
        #[cfg(all(not(feature = "sha1"), feature = "sha256"))]
        assert_eq!(
            object_hash,
            Some(gix_hash::Kind::Sha256),
            "SHA256-only builds must initialize repositories that can be reopened"
        );
    }
}
