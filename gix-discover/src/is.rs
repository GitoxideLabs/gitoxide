use gix_error::Result;
use std::{borrow::Cow, ffi::OsStr, path::Path};

use gix_error::{ErrorExt, ResultExt, bail, message, not_found};

use crate::DOT_GIT_DIR;
use crate::path::RepositoryKind;

/// Returns true if the given `git_dir` seems to be a bare repository.
///
/// Please note that repositories without an index generally _look_ bare, even though they might also be uninitialized.
pub fn bare(git_dir_candidate: &Path) -> bool {
    !git_dir_candidate.ends_with(DOT_GIT_DIR) && !git_dir_candidate.join("index").exists()
}

/// Returns true if `git_dir` is located within a `.git/modules` directory, indicating it's a submodule clone.
#[deprecated(since = "0.47.0", note = "use path::repository_kind() instead")]
pub fn submodule_git_dir(git_dir: &Path) -> bool {
    crate::path::repository_kind(git_dir).is_some_and(|kind| matches!(kind, RepositoryKind::Submodule))
}

/// What constitutes a valid git repository, returning the guessed repository kind
/// purely based on the presence of files. Note that the git-config ultimately decides what's bare.
///
/// Returns the `Kind` of git directory that was passed, possibly alongside the supporting private worktree git dir.
///
/// Note that `.git` files are followed to a valid git directory, which then requires…
///
///   * …a valid head
///   * …an objects directory
///   * …a refs directory
///
/// This obtains filesystem metadata for `git_dir` before checking its repository layout.
pub fn git(git_dir: &Path) -> Result<crate::repository::Kind> {
    let git_dir_metadata = git_dir
        .metadata()
        .or_raise(|| message!("Could not retrieve metadata of \"{}\"", git_dir.display()))?;
    // precompose-unicode can't be known here, so we just default it to false, hoping it won't matter.
    let cwd = gix_fs::current_dir(false)
        .or_raise(|| message("Could not obtain current directory for resolving the \".\" repository path"))?;
    git_with_metadata(git_dir, &git_dir_metadata, &cwd, None)
}

pub(crate) fn git_with_cwd(
    git_dir: &Path,
    cwd: &Path,
    resolved_base: Option<&Path>,
) -> Result<crate::repository::Kind> {
    let git_dir_metadata = git_dir
        .metadata()
        .or_raise(|| message!("Could not retrieve metadata of \"{}\"", git_dir.display()))?;
    git_with_metadata(git_dir, &git_dir_metadata, cwd, resolved_base)
}

pub(crate) fn git_with_metadata(
    git_dir: &Path,
    git_dir_metadata: &std::fs::Metadata,
    cwd: &Path,
    resolved_base: Option<&Path>,
) -> Result<crate::repository::Kind> {
    #[derive(Eq, PartialEq)]
    enum Kind {
        MaybeRepo,
        Submodule,
        LinkedWorkTreeDir,
        WorkTreeGitDir { work_dir: std::path::PathBuf },
    }

    let dot_git = if git_dir_metadata.is_file() {
        let private_git_dir = crate::path::from_gitdir_file(git_dir)?;
        // Resolution can otherwise erase an inaccessible component followed by `..`.
        private_git_dir
            .metadata()
            .or_raise(|| message!("Could not access gitfile target '{}'", private_git_dir.display()))?;
        // The Unix component walker can skip a known physical prefix. Keep Windows' native whole-path lookup.
        let (target, base) = if cfg!(unix)
            && let Some(base) = resolved_base
            && let Ok(suffix) = private_git_dir.strip_prefix(base)
            && !suffix.as_os_str().is_empty()
        {
            (suffix, base)
        } else {
            (private_git_dir.as_path(), cwd)
        };
        // Like Git's `read_gitfile_gently()`, resolve symlinks before interpreting `..`.
        let resolved = gix_path::realpath::Options::default().resolve_relative(target, base)?;
        let original = gix_path::normalize(private_git_dir.into(), cwd);
        Cow::Owned(match original {
            Some(path) if cwd.join(&path) == resolved => path.into_owned(),
            _ => resolved,
        })
    } else {
        Cow::Borrowed(git_dir)
    };

    {
        // Fast-path: avoid doing the complete search if HEAD is already not there.
        if !dot_git.join("HEAD").exists() {
            bail!(not_found("Missing HEAD at \".git/HEAD\""));
        }
        // We expect to be able to parse any ref-hash, so we shouldn't have to know the repos hash here.
        // With ref-table, the hash is probably stored as part of the ref-db itself, so we can handle it from there.
        // In other words, it's important not to fail on detached heads here because we guessed the hash kind wrongly.
        let refs = gix_ref::file::Store::at(dot_git.as_ref().into(), Default::default());
        match refs.find_loose("HEAD") {
            Ok(head) => {
                if head.name.as_bstr() != "HEAD" {
                    bail!("Expected HEAD at \".git/HEAD\", got \".git/{}\"".corrupted(), head.name);
                }
            }
            Err(err)
                if err
                    .downcast_any_ref::<gix_ref::file::find::ReferenceDecode>()
                    .is_some_and(|err| err.relative_path == Path::new("HEAD")) =>
            {
                // It's fine as long as the reference is found is `HEAD`.
            }
            Err(err) => {
                return Err(err.and_raise(message("Could not find a valid HEAD reference")));
            }
        }
    }

    let (common_dir, kind) = if git_dir_metadata.is_file() {
        let common_dir = dot_git.join("commondir");
        match crate::path::from_plain_file(&common_dir) {
            Some(Err(err)) => {
                return Err(err.and_raise(message!(
                    "The worktree's private repo's commondir file at \"{}\" is missing or could not be read",
                    common_dir.display()
                )));
            }
            Some(Ok(common_dir)) => {
                let common_dir = dot_git.join(common_dir);
                (Cow::Owned(common_dir), Kind::LinkedWorkTreeDir)
            }
            None => (dot_git.clone(), Kind::Submodule),
        }
    } else {
        let common_dir = dot_git.join("commondir");
        let worktree_and_common_dir = crate::path::from_plain_file(&common_dir)
            .and_then(std::result::Result::ok)
            .and_then(|cd| {
                crate::path::from_plain_file_relative_to_file(&dot_git.join("gitdir"))
                    .and_then(std::result::Result::ok)
                    .map(|worktree_gitfile| (crate::path::without_dot_git_dir(worktree_gitfile), cd))
            });
        match worktree_and_common_dir {
            Some((work_dir, common_dir)) => {
                let common_dir = dot_git.join(common_dir);
                (Cow::Owned(common_dir), Kind::WorkTreeGitDir { work_dir })
            }
            None => (dot_git.clone(), Kind::MaybeRepo),
        }
    };

    {
        let objects_path = common_dir.join("objects");
        if !objects_path.is_dir() {
            bail!(
                "Expected an objects directory at \"{}\"".not_found(),
                objects_path.display()
            );
        }
    }
    {
        let refs_path = common_dir.join("refs");
        if !refs_path.is_dir() {
            bail!("Expected a refs directory at \"{}\"".not_found(), refs_path.display());
        }
    }
    Ok(match kind {
        Kind::LinkedWorkTreeDir => crate::repository::Kind::WorkTree {
            linked_git_dir: Some(dot_git.into_owned()),
        },
        Kind::WorkTreeGitDir { work_dir } => crate::repository::Kind::WorkTreeGitDir { work_dir },
        Kind::Submodule => crate::repository::Kind::Submodule {
            git_dir: dot_git.into_owned(),
        },
        Kind::MaybeRepo => {
            let conformed_git_dir = if git_dir == Path::new(".") {
                gix_path::realpath::Options::default()
                    .resolve_relative(git_dir, cwd)
                    .map(Cow::Owned)
                    .unwrap_or(Cow::Borrowed(git_dir))
            } else {
                gix_path::normalize(git_dir.into(), cwd).unwrap_or(Cow::Borrowed(git_dir))
            };
            if bare(conformed_git_dir.as_ref()) || conformed_git_dir.extension() == Some(OsStr::new("git")) {
                crate::repository::Kind::PossiblyBare
            } else if crate::path::repository_kind(conformed_git_dir.as_ref())
                .is_some_and(|kind| matches!(kind, RepositoryKind::Submodule))
            {
                crate::repository::Kind::SubmoduleGitDir
            } else if conformed_git_dir.file_name() == Some(OsStr::new(DOT_GIT_DIR)) {
                crate::repository::Kind::WorkTree { linked_git_dir: None }
            } else {
                crate::repository::Kind::PossiblyBare
            }
        }
    })
}
