use std::{
    env,
    ffi::OsStr,
    path::{Path, PathBuf},
};

/// The successful probe at the directory where the upward search stopped.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum Probe {
    /// The directory itself was a Git directory, possibly named `.git`.
    Directory,
    /// Appending `.git` found a Git directory or a gitfile.
    DotGit,
}

impl Probe {
    /// Return whether the search matched a directory itself rather than its `.git` entry.
    /// This can be true even after ascending from the starting directory.
    pub fn is_direct(self) -> bool {
        self == Self::Directory
    }
}

/// The result of [`crate::upwards()`] or [`crate::upwards_opts()`], before converting the match
/// into a [repository path][crate::repository::Path].
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct Outcome {
    /// The matching Git directory or gitfile, relative to [`Options::current_dir`] if not absolute.
    pub candidate: PathBuf,
    /// The kind detected at `candidate`, including the target of a gitfile, if any.
    pub kind: crate::repository::Kind,
    /// How the search reached `candidate`.
    pub probe: Probe,
    /// The trust level obtained according to [`Options::trust`].
    pub trust: gix_sec::Trust,
}

impl Outcome {
    /// Convert the match into a repository path. A linked checkout's gitfile and its private
    /// Git directory can yield the same path despite having different [kinds][Self::kind].
    pub fn into_path(self) -> crate::repository::Path {
        crate::repository::Path::from_normalized_dot_git_dir(self.candidate, self.kind)
    }

    /// Return the Git directory and optional worktree directory of the discovered repository.
    pub fn into_repository_and_work_tree_directories(self) -> (PathBuf, Option<PathBuf>) {
        self.into_path().into_repository_and_work_tree_directories()
    }
}

/// A repository-discovery outcome that callers may handle separately from operational failures.
/// Missing repositories and search limits are classified as [`gix_error::Class::NotFound`].
/// Rejected trust is classified as [`gix_error::Class::PermissionDenied`].
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// No repository was found before reaching the root directory.
    NoGitRepository {
        /// The normalized starting path, preserving its native spelling.
        path: PathBuf,
    },
    /// No repository was found within the configured ceiling.
    NoGitRepositoryWithinCeiling {
        /// The normalized starting path.
        path: PathBuf,
        /// The number of parent steps from the starting path to the unsearched ceiling directory.
        ceiling_height: usize,
    },
    /// No repository was found on the starting filesystem.
    NoGitRepositoryWithinFs {
        /// The normalized starting path.
        path: PathBuf,
        /// The first directory on a different filesystem.
        limit: PathBuf,
    },
    /// A repository was found but did not meet the required trust level.
    NoTrustedGitRepository {
        /// The normalized starting path.
        path: PathBuf,
        /// The rejected repository candidate.
        candidate: PathBuf,
        /// The required trust level.
        required: gix_sec::Trust,
        /// The minimum ownership-derived trust of the paths checked by [`TrustPolicy::Required`].
        trust: gix_sec::Trust,
    },
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoGitRepository { path } => write!(
                f,
                "Could not find a git repository in \"{}\" or in any of its parents",
                path.display()
            ),
            Self::NoGitRepositoryWithinCeiling { path, ceiling_height } => write!(
                f,
                "Could not find a git repository in \"{}\" or in any of its parents within ceiling height of {ceiling_height}",
                path.display()
            ),
            Self::NoGitRepositoryWithinFs { path, limit } => write!(
                f,
                "Could not find a git repository in \"{}\" or in any of its parents within device limits below \"{}\"",
                path.display(),
                limit.display()
            ),
            Self::NoTrustedGitRepository { path, candidate, .. } => write!(
                f,
                "Could not find a trusted git repository in \"{}\" or in any of its parents, candidate at \"{}\" discarded",
                path.display(),
                candidate.display()
            ),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::NoGitRepository { .. }
            | Self::NoGitRepositoryWithinCeiling { .. }
            | Self::NoGitRepositoryWithinFs { .. } => Some(const { &gix_error::ClassificationMarker::NOT_FOUND }),
            Self::NoTrustedGitRepository { .. } => Some(const { &gix_error::ClassificationMarker::PERMISSION_DENIED }),
        }
    }
}

/// How to obtain the [trust level][Outcome::trust] of a discovered repository.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum TrustPolicy {
    /// Derive trust from ownership via [`gix_sec::Trust::from_path_ownership()`] and require it to be at least
    /// the given level.
    ///
    /// The returned trust is the minimum across the repository candidate itself (a gitfile or git directory),
    /// its target git directory (if gitfile), the common directory referenced by `commondir` if present, and the worktree
    /// known from repository detection if it exists. A missing worktree is skipped. Other ownership errors
    /// reduce trust for the worktree and propagate for Git directories. A trusted target cannot upgrade an untrusted gitfile.
    ///
    /// This trust describes all checked paths, not just the [matching candidate][Outcome::candidate].
    /// The given level is only an acceptance threshold, not the
    /// returned value: `Required(Reduced)` can return `Full` when all checked paths are owned by the current user.
    /// If the minimum falls below the threshold, discovery fails with [`Error::NoTrustedGitRepository`].
    Required(gix_sec::Trust),
    /// Return the given trust level unchanged, without computing trust from ownership.
    ///
    /// This is a caller-supplied assertion of trust, not an ownership-derived result.
    Assume(gix_sec::Trust),
}

impl Default for TrustPolicy {
    fn default() -> Self {
        TrustPolicy::Required(gix_sec::Trust::Reduced)
    }
}

/// Options to help guide the [discovery][crate::upwards()] of repositories, along with their options
/// when instantiated.
pub struct Options<'a> {
    /// Determine how discovery obtains its returned trust level; see [`TrustPolicy`] for the checked paths
    /// and the distinction between an acceptance threshold and assumed trust.
    ///
    /// This defaults to [`Required(Reduced)`][TrustPolicy::Required] as our default settings are geared towards avoiding abuse.
    /// Set it to `Required(Full)` to only see repositories that [are owned by the current user][gix_sec::Trust::from_path_ownership()],
    /// or [`TrustPolicy::Assume`] to skip trust computation and return the given trust level.
    pub trust: TrustPolicy,
    /// When discovering a repository, ignore any repositories that are located in these directories or any of their parents.
    ///
    /// Entries are made absolute and lexically normalized, but symlinks are not resolved. They must therefore use the
    /// physical, symlink-resolved spelling of the directory to match the path traversed during discovery.
    ///
    /// Matching is case-sensitive. On Unix, discovery preserves the supplied case of ordinary path components
    /// instead of querying the filesystem for their spelling. On a case-insensitive volume, starting at `limit/sub`
    /// can therefore miss a ceiling named `Limit` where Git would stop. If `match_ceiling_dir_or_error` is false,
    /// discovery can then find a repository above that ceiling. Use consistent casing for both paths.
    ///
    /// Note that we ignore ceiling directories if the search directory is directly on top of one, which by default is an error
    /// if `match_ceiling_dir_or_error` is true, the default.
    pub ceiling_dirs: Vec<PathBuf>,
    /// If true, default true, and `ceiling_dirs` is not empty, we expect at least one ceiling directory to
    /// contain our search dir or else there will be an error.
    pub match_ceiling_dir_or_error: bool,
    /// if `true` avoid crossing filesystem boundaries.
    /// Only supported on Unix-like systems.
    // TODO: test on Linux
    // TODO: Handle WASI once https://github.com/rust-lang/rust/issues/71213 is resolved
    pub cross_fs: bool,
    /// If true, limit discovery to `.git` directories.
    ///
    /// This  will fail to find typical bare repositories, but would find them if they happen to be named `.git`.
    /// Use this option if repos with worktrees are the only kind of repositories you are interested in for
    /// optimal discovery performance.
    pub dot_git_only: bool,
    /// If set, use this absolute directory as the base for accessing and resolving relative paths.
    /// Relative paths returned by discovery are relative to this directory.
    ///
    /// If unset, the current working directory will be obtained automatically.
    /// Note that the path here might or might not contained decomposed unicode, which may end up in a path
    /// relevant us, like the git-dir or the worktree-dir. However, when opening the repository, it will
    /// change decomposed unicode to precomposed unicode based on the value of `core.precomposeUnicode`, and we
    /// don't have to deal with that value here just yet.
    pub current_dir: Option<&'a std::path::Path>,
}

impl Default for Options<'_> {
    fn default() -> Self {
        Options {
            trust: TrustPolicy::default(),
            ceiling_dirs: vec![],
            match_ceiling_dir_or_error: true,
            cross_fs: false,
            dot_git_only: false,
            current_dir: None,
        }
    }
}

impl Options<'_> {
    /// Loads discovery options overrides from the environment.
    ///
    /// The environment variables are:
    /// - `GIT_CEILING_DIRECTORIES` for `ceiling_dirs`
    ///
    /// Note that `GIT_DISCOVERY_ACROSS_FILESYSTEM` for `cross_fs` is **not** read,
    /// as it requires parsing of `git-config` style boolean values.
    // TODO: test
    pub fn apply_environment(mut self) -> Self {
        let name = "GIT_CEILING_DIRECTORIES";
        if let Some(ceiling_dirs) = env::var_os(name) {
            self.ceiling_dirs = parse_ceiling_dirs(&ceiling_dirs);
        }
        self
    }
}

/// Parse absolute paths from `ceiling_dirs`, separated by `:` on Unix and `;` on Windows.
/// Until the first empty entry, resolve each path as Git does and discard it if resolution fails.
pub(crate) fn parse_ceiling_dirs(ceiling_dirs: &OsStr) -> Vec<PathBuf> {
    let mut should_normalize = true;
    let mut out = Vec::new();
    for ceiling_dir in std::env::split_paths(ceiling_dirs) {
        if ceiling_dir.as_os_str().is_empty() {
            should_normalize = false;
            continue;
        }

        // Only absolute paths are allowed
        if ceiling_dir.is_relative() {
            continue;
        }

        if !should_normalize {
            out.push(ceiling_dir);
        } else if let Ok(dir) = gix_path::realpath_strict(&ceiling_dir, Path::new(""), gix_path::realpath::MAX_SYMLINKS)
        {
            out.push(dir);
        }
    }
    out
}

#[cfg(test)]
mod tests {

    #[test]
    #[cfg(unix)]
    fn parse_ceiling_dirs_from_environment_format() -> gix_testtools::TestResult {
        use std::{fs, os::unix::fs::symlink};

        use super::*;

        // Setup filesystem
        let dir = tempfile::tempdir()?;
        let direct_path = dir.path().join("direct");
        let symlink_path = dir.path().join("symlink");
        fs::create_dir(&direct_path)?;
        symlink(&direct_path, &symlink_path)?;

        // Parse & build ceiling dirs string
        let symlink_str = symlink_path.to_str().expect("symlink path is valid utf8");
        let ceiling_dir_string =
            format!("{symlink_str}:relative:{symlink_str}/missing/..:{symlink_str}/missing::{symlink_str}");
        let ceiling_dirs = parse_ceiling_dirs(OsStr::new(ceiling_dir_string.as_str()));

        let resolved = symlink_path.canonicalize()?;
        assert_eq!(
            ceiling_dirs,
            [resolved.clone(), resolved.join("missing"), symlink_path],
            "discard relative paths and missing parents, allow a missing leaf, and stop resolving after an empty entry"
        );

        dir.close()?;
        Ok(())
    }

    #[test]
    #[cfg(windows)]
    fn parse_ceiling_dirs_from_environment_format() -> gix_testtools::TestResult {
        use std::{fs, os::windows::fs::symlink_dir};

        use super::*;

        // Setup filesystem
        let dir = tempfile::tempdir()?;
        let direct_path = dir.path().join("direct");
        let symlink_path = dir.path().join("symlink");
        fs::create_dir(&direct_path)?;
        symlink_dir(&direct_path, &symlink_path)?;

        // Parse & build ceiling dirs string
        let symlink_str = symlink_path.to_str().expect("symlink path is valid utf8");
        let ceiling_dir_string = format!("{symlink_str};relative;;{symlink_str}");
        let ceiling_dirs = parse_ceiling_dirs(OsStr::new(ceiling_dir_string.as_str()));

        assert_eq!(ceiling_dirs.len(), 2, "Relative path is discarded");
        assert_eq!(
            ceiling_dirs[0],
            gix_path::realpath(&direct_path)?,
            "Symlinks are resolved"
        );
        assert_eq!(
            ceiling_dirs[1], symlink_path,
            "Symlink are not resolved after empty item"
        );

        dir.close()?;
        Ok(())
    }
}
