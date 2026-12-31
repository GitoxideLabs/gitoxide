use crate::links;
use bstr::ByteSlice;
use gix_error::{ErrorExt, Exn, OptionExt, Result, ResultExt, bail, ensure, message, validation};
use gix_path::strip_verbatim_prefix_on_windows;
use std::{
    ffi::OsStr,
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

/// Update the links of registered checkouts and call `move_repository` once to move `source` to `destination`.
/// Supply absolute, resolved paths. Moving a main checkout or bare repository moves `common_dir`
/// and updates all registered checkouts. Moving an unlocked linked checkout leaves `common_dir`
/// in place and updates only that checkout's `.git` file and its registration's `gitdir` backlink.
/// A linked checkout with submodule data in its private Git directory cannot be moved.
/// The callback receives `source` and `destination` unchanged, including any Windows verbatim prefixes,
/// and must leave the source in place on error. If moving the repository would also move a linked
/// checkout, return an error without calling `move_repository`.
///
/// When moving `common_dir`, if a linked checkout's `.git` file is missing, leave its registration
/// under `common_dir/worktrees/` unchanged for `git worktree prune` to remove later. If that checkout
/// is locked, fail instead: it may be on a temporarily disconnected drive.
///
/// Preserve relative links where possible and apply `shared_repository_permissions` to rewritten files.
/// On failure, attempt to restore the original links. This is not atomic: avoid concurrent modifications.
pub fn relocate(
    source: &Path,
    destination: &Path,
    move_repository: impl FnOnce(&Path, &Path) -> Result<()>,
    common_dir: &Path,
    shared_repository_permissions: gix_fs::SharedPermissions,
) -> Result<()> {
    let move_repository = || move_repository(source, destination);
    let source = strip_verbatim_prefix_on_windows(source);
    let common_dir = strip_verbatim_prefix_on_windows(common_dir);
    let destination = strip_verbatim_prefix_on_windows(destination);
    ensure!(
        source.is_absolute() && destination.is_absolute() && common_dir.is_absolute(),
        validation("Expected absolute relocation paths")
    );
    let mut locks = Vec::new();
    let new_common_dir = if common_dir == source {
        Some(destination.to_owned())
    } else {
        common_dir
            .strip_prefix(source)
            .ok()
            .map(|suffix| destination.join(suffix))
    };
    let mut found_source = false;
    let registrations = common_dir.join("worktrees");
    match fs::symlink_metadata(&registrations) {
        Ok(meta) => ensure!(
            meta.is_dir(),
            validation("Expected an actual worktree registrations directory").with("path", registrations.as_path())
        ),
        Err(err) if err.kind() == io::ErrorKind::NotFound && new_common_dir.is_some() => return move_repository(),
        Err(err) => return Err(err.raise()),
    }
    for entry in fs::read_dir(registrations).or_error()? {
        let entry = entry.or_error()?;
        let file_type = entry.file_type().or_error()?;
        let private_git_dir = entry.path();
        ensure!(
            !file_type.is_symlink(),
            validation("Cannot relocate a symbolic worktree registration").with("path", private_git_dir.as_path())
        );
        if !file_type.is_dir() {
            continue;
        }
        let Some(backlink) = WorktreeLink::read(private_git_dir.join("gitdir"))? else {
            continue;
        };
        let gitfile_path = backlink.parent().join(&backlink.target);
        ensure!(
            gitfile_path.file_name() == Some(OsStr::new(".git")),
            validation("The worktree backlink does not name a Git file").with("path", backlink.path.as_path())
        );
        let checkout = gix_path::realpath::Options::default().resolve_relative(
            gitfile_path.parent().expect("a worktree Git file has a parent"),
            backlink.parent(),
        )?;
        let checkout = strip_verbatim_prefix_on_windows(&checkout);
        if new_common_dir.is_none() && !checkout.starts_with(source) {
            continue;
        }
        let gitfile_path = checkout.join(".git");
        let Some(gitfile) = WorktreeLink::read(gitfile_path.clone())? else {
            ensure!(
                private_git_dir
                    .join("locked")
                    .symlink_metadata()
                    .is_err_and(|err| err.kind() == io::ErrorKind::NotFound),
                validation("Cannot repair the links of an unavailable, locked worktree")
                    .with("path", gitfile_path.as_path())
            );
            // Git leaves absent, unlocked registrations for pruning.
            continue;
        };
        ensure!(
            strip_verbatim_prefix_on_windows(&gitfile.resolve()?) == private_git_dir,
            validation("The checkout's Git file points to a different worktree").with("path", gitfile.path.as_path())
        );
        ensure!(
            !checkout.starts_with(source) || (new_common_dir.is_none() && checkout == source),
            validation("Cannot relocate a repository containing a linked worktree")
                .with("path", gitfile_path.as_path())
        );
        let commondir = WorktreeLink::read(private_git_dir.join("commondir"))?
            .ok_or_raise(|| validation("Missing worktree common directory").with("path", private_git_dir.as_path()))?;
        ensure!(
            strip_verbatim_prefix_on_windows(&commondir.resolve()?) == common_dir,
            validation("The worktree points to a different common directory").with("path", commondir.path.as_path())
        );
        let (new_private_dir, new_checkout) = if let Some(new_common_dir) = &new_common_dir {
            let new_private_dir = new_common_dir.join("worktrees").join(entry.file_name());
            locks.extend(commondir.stage(new_common_dir, &new_private_dir, b"", shared_repository_permissions)?);
            (new_private_dir, checkout)
        } else {
            ensure!(
                private_git_dir
                    .join("locked")
                    .symlink_metadata()
                    .is_err_and(|err| err.kind() == io::ErrorKind::NotFound),
                validation("Cannot relocate a locked worktree").with("path", checkout)
            );
            ensure!(
                !private_git_dir.join("modules").try_exists().or_error()?,
                validation("Cannot relocate a linked worktree with submodule data").with("path", checkout)
            );
            found_source = true;
            (private_git_dir, destination)
        };
        locks.extend(gitfile.stage(
            &new_private_dir,
            new_checkout,
            links::GITDIR_PREFIX,
            shared_repository_permissions,
        )?);
        locks.extend(backlink.stage(
            &new_checkout.join(".git"),
            &new_private_dir,
            b"",
            shared_repository_permissions,
        )?);
    }
    ensure!(
        new_common_dir.is_some() || found_source,
        validation("Source is not a registered linked worktree").with("path", source)
    );

    let mut installed = Vec::new();
    let result = (|| {
        for (lock, original) in locks {
            lock.commit()
                .or_raise(|| message("Failed to update worktree link").with("path", original.path.as_path()))?;
            installed.push(original);
        }
        move_repository()
    })();
    if let Err(err) = result {
        let mut errors = vec![err];
        for original in installed.into_iter().rev() {
            let path = original.path.clone();
            if let Err(err) = original.restore() {
                errors.push(err.and_raise(message("Failed to restore worktree link").with("path", path)));
            }
        }
        if errors.len() == 1 {
            return Err(errors.remove(0));
        }
        return Err(Exn::raise_all(errors, message("Relocation and worktree link restoration failed")).into());
    }
    Ok(())
}

struct WorktreeLink {
    path: PathBuf,
    contents: Vec<u8>,
    target: PathBuf,
    permissions: fs::Permissions,
    lock: gix_lock::File,
}

struct Original {
    path: PathBuf,
    replacement: Vec<u8>,
    contents: Vec<u8>,
    permissions: fs::Permissions,
}

fn lock(path: &Path) -> Result<gix_lock::File> {
    gix_lock::File::acquire_to_update_resource(path, gix_lock::acquire::Fail::Immediately, None, Default::default())
        .or_raise(|| message("Failed to lock worktree link").with("path", path))
}

impl WorktreeLink {
    fn read(path: PathBuf) -> Result<Option<Self>> {
        let meta = match fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(err) => {
                return Err(err.and_raise(message("Failed to inspect worktree link").with("path", path.as_path())));
            }
        };
        ensure!(
            meta.is_file() && meta.len() <= 64 * 1024,
            validation("Expected a regular worktree link file of at most 64 KiB").with("path", path.as_path())
        );
        let lock = lock(&path)?;
        let mut contents = Vec::new();
        let gix_fs::FileOrSymlink::File(file) = gix_fs::open_read_only_no_follow(&path).or_error()? else {
            bail!(validation("Cannot read a symbolic worktree link").with("path", path.as_path()));
        };
        file.take(meta.len() + 1)
            .read_to_end(&mut contents)
            .or_raise(|| message("Failed to read worktree link").with("path", path.as_path()))?;
        let target = if path.file_name() == Some(OsStr::new(".git")) {
            gix_discover::parse::gitdir(&contents)?
        } else {
            let bytes = contents.trim_end_with(|c| c.is_ascii() && gix_utils::git_is_space(c as u8));
            ensure!(
                !bytes.is_empty(),
                validation("Empty worktree link").with("path", path.as_path())
            );
            gix_path::from_bstr(bytes.as_bstr())?.into_owned()
        };
        Ok(Some(Self {
            path,
            contents,
            target,
            permissions: meta.permissions(),
            lock,
        }))
    }

    fn parent(&self) -> &Path {
        self.path.parent().expect("a worktree link is always in a directory")
    }

    fn resolve(&self) -> Result<PathBuf> {
        gix_path::realpath::Options::default().resolve_relative(&self.target, self.parent())
    }

    fn stage(
        mut self,
        target: &Path,
        base: &Path,
        prefix: &[u8],
        shared: gix_fs::SharedPermissions,
    ) -> Result<Option<(gix_lock::Marker, Original)>> {
        let mut replacement = Vec::new();
        links::write(&mut replacement, target, base, self.target.is_relative(), prefix).or_error()?;
        if replacement == self.contents {
            return Ok(None);
        }
        self.lock.write_all(&replacement).or_error()?;
        let permissions = gix_fs::adjust_shared_repository_permissions(self.permissions.clone(), shared);
        self.lock
            .with_mut(|file| file.set_permissions(permissions))
            .or_error()?;
        Ok(Some((
            self.lock.close().or_error()?,
            Original {
                path: self.path,
                replacement,
                contents: self.contents,
                permissions: self.permissions,
            },
        )))
    }
}

impl Original {
    fn restore(self) -> Result<()> {
        // Committing a lock releases it. A failed move must not undo a subsequent edit.
        let current =
            WorktreeLink::read(self.path)?.ok_or_raise(|| validation("Worktree link disappeared during relocation"))?;
        ensure!(
            current.contents == self.replacement,
            validation("Worktree link changed during relocation")
        );
        let mut lock = current.lock;
        lock.write_all(&self.contents).or_error()?;
        lock.with_mut(|file| file.set_permissions(self.permissions))
            .or_error()?;
        lock.commit_closed().or_error()?;
        Ok(())
    }
}
