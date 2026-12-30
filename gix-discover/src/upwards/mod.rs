mod types;
pub use types::{Error, Options, Outcome, Probe, TrustPolicy};

mod util;

pub(crate) mod function {
    use std::{
        borrow::Cow,
        fs::Metadata,
        path::{Component, Path},
    };

    use gix_error::{Result, ResultExt, bail, message, validation};
    use gix_sec::Trust;

    use super::{Error, Options, Outcome, Probe, TrustPolicy};
    #[cfg(unix)]
    use crate::upwards::util::device_id;
    use crate::{
        DOT_GIT_DIR,
        is::{git_with_cwd, git_with_metadata},
        repository::Kind,
        upwards::util::{candidate_path, find_ceiling_height},
    };

    fn probe_repository(
        dir: &Path,
        metadata: Option<&Metadata>,
        cwd: &Path,
        resolved_base: Option<&Path>,
        dot_git_only: bool,
    ) -> Option<(Kind, Probe)> {
        if let Ok(kind) = git_with_cwd(&dir.join(DOT_GIT_DIR), cwd, resolved_base) {
            return Some((kind, Probe::DotGit));
        }
        if dot_git_only && !dir.ends_with(DOT_GIT_DIR) {
            return None;
        }
        let kind = match metadata {
            Some(metadata) => git_with_metadata(dir, metadata, cwd, None),
            None => git_with_cwd(dir, cwd, None),
        };
        kind.ok().map(|kind| (kind, Probe::Directory))
    }

    /// Search `directory` and its physical ancestors as in [`crate::upwards()`], using `options` to
    /// control the search limits, working directory and trust policy.
    ///
    /// [`Options::current_dir`] supplies the base for both relative inputs and relative results.
    /// Join returned paths to that same base before using them from another directory.
    /// A [ceiling][`Options::ceiling_dirs`] must be a strict ancestor of the resolved start.
    /// Discovery stops before probing the nearest such ancestor.
    ///
    /// [`Options::trust`] determines whether trust is [derived from ownership of all relevant repository paths][TrustPolicy::Required]
    /// or [supplied by the caller without ownership checks][TrustPolicy::Assume]. The returned trust is not
    /// necessarily derived only from the [matching candidate][Outcome::candidate]; see [`TrustPolicy`] for details.
    ///
    /// Fail if no valid-looking git repository could be found.
    /// Downcast to [`Error`] to distinguish a missing repository or a search limit from an untrusted candidate.
    /// Filesystem and other operational failures retain their original causes.
    pub fn discover_opts(directory: &Path, options: Options<'_>) -> Result<Outcome> {
        discover_opts_with_trust(directory, options, Trust::from_path_ownership)
    }

    #[cfg_attr(not(unix), allow(unused_variables))]
    fn discover_opts_with_trust(
        directory: &Path,
        Options {
            trust,
            ceiling_dirs,
            match_ceiling_dir_or_error,
            cross_fs,
            current_dir,
            dot_git_only,
        }: Options<'_>,
        trust_from_path: impl FnMut(&Path) -> std::io::Result<Trust>,
    ) -> Result<Outcome> {
        let cwd = match current_dir {
            Some(cwd) if !cwd.is_absolute() => bail!(validation("The current directory must be absolute")),
            Some(cwd) => Cow::Borrowed(gix_path::strip_verbatim_prefix_on_windows(cwd)),
            None => Cow::Owned(
                gix_fs::current_dir(false).or_raise(|| message("Could not obtain the current working directory"))?,
            ),
        };
        let directory = gix_path::strip_verbatim_prefix_on_windows(directory);
        let absolute = cwd.join(directory);
        let inaccessible = || message!("Failed to access directory '{}'", directory.display());
        // Trim trailing separators and `.` so the OS doesn't follow a final symlink before we see it.
        let dir_metadata = absolute
            .components()
            .as_path()
            .symlink_metadata()
            .or_raise(inaccessible)?;
        let link_len = dir_metadata.is_symlink().then_some(dir_metadata.len());
        let dir_metadata = if link_len.is_some() {
            absolute.metadata().or_raise(inaccessible)?
        } else {
            dir_metadata
        };
        if !dir_metadata.is_dir() {
            bail!(validation(format!(
                "Failed to access a directory, or path is not a directory: '{}'",
                directory.display()
            )));
        }

        // The process CWD is already physical. Resolve a supplied base once, before interpreting `..`.
        let resolve_start = || -> Result<_> {
            let base = if current_dir.is_some()
                && (directory.is_relative() || ceiling_dirs.iter().any(|path| path.is_relative()))
            {
                Cow::Owned(gix_path::realpath_opts(&cwd, &cwd, gix_path::realpath::MAX_SYMLINKS)?)
            } else {
                Cow::Borrowed(cwd.as_ref())
            };
            let start = if directory.as_os_str().is_empty() {
                base.to_path_buf()
            } else {
                gix_path::realpath_opts(directory, &base, gix_path::realpath::MAX_SYMLINKS)?
            };
            Ok((start, base))
        };
        // A final symlink can hide the name `.git` or change its inferred checkout.
        let resolve_first =
            link_len.is_some() || !ceiling_dirs.is_empty() || absolute.components().any(|c| c == Component::ParentDir);
        let (mut current, mut base) = if resolve_first {
            resolve_start()?
        } else {
            (absolute, Cow::Borrowed(cwd.as_ref()))
        };
        let max_height = find_ceiling_height(&current, &ceiling_dirs, &base);
        if !ceiling_dirs.is_empty() && max_height.is_none() && match_ceiling_dir_or_error {
            bail!(validation(
                "None of the passed ceiling directories prefixed the git-dir candidate, making them ineffective."
            ));
        }

        #[cfg(unix)]
        let initial_device = device_id(&dir_metadata);
        let mut metadata = Some(dir_metadata);
        let mut height = 0;
        let (kind, probe) = loop {
            let resolved_base = if resolve_first || height > 0 {
                Some(current.as_path())
            } else {
                current_dir.is_none().then_some(cwd.as_ref())
            };
            if let Some(found) = probe_repository(&current, metadata.as_ref(), &cwd, resolved_base, dot_git_only) {
                break found;
            }
            if height == 0 && !resolve_first {
                (current, base) = resolve_start()?;
            }
            if !current.pop() {
                bail!(Error::NoGitRepository {
                    path: directory.to_owned()
                });
            }
            height += 1;
            if Some(height) == max_height {
                bail!(Error::NoGitRepositoryWithinCeiling {
                    path: directory.to_owned(),
                    ceiling_height: height,
                });
            }

            metadata = None;
            #[cfg(unix)]
            if !cross_fs {
                let parent = current
                    .metadata()
                    .or_raise(|| message!("Failed to access directory '{}'", current.display()))?;
                if device_id(&parent) != initial_device {
                    bail!(Error::NoGitRepositoryWithinFs {
                        path: directory.to_owned(),
                        limit: current,
                    });
                }
                metadata = Some(parent);
            }
        };

        if probe == Probe::DotGit {
            current.push(DOT_GIT_DIR);
        }
        let trust = match trust {
            TrustPolicy::Assume(trust) => trust,
            TrustPolicy::Required(required) => {
                let git_dir = match &kind {
                    Kind::Submodule { git_dir }
                    | Kind::WorkTree {
                        linked_git_dir: Some(git_dir),
                    } => git_dir,
                    _ => &current,
                };
                let work_dir = match &kind {
                    Kind::WorkTree { .. } | Kind::Submodule { .. } => current.parent(),
                    Kind::WorkTreeGitDir { work_dir } => Some(work_dir.as_path()),
                    _ => None,
                };
                let trust =
                    crate::repository::trust_with(git_dir, work_dir, &cwd, (&current, None), None, trust_from_path)?;
                if trust < required {
                    bail!(Error::NoTrustedGitRepository {
                        path: directory.to_owned(),
                        candidate: current,
                        required,
                        trust,
                    });
                }
                trust
            }
        };
        let candidate = candidate_path(current, directory, height, probe, &base, &cwd, link_len);
        Ok(Outcome {
            candidate,
            resolved_current_dir: match base {
                Cow::Owned(path) => Some(path),
                Cow::Borrowed(_) => None,
            },
            kind,
            probe,
            trust,
        })
    }

    /// Search `directory` and its physical ancestors for a Git repository, checking each directory's
    /// `.git` entry before the directory itself. Return the successful probe and ownership-derived trust.
    ///
    /// Relative paths use the current working directory. As with `git -C`, a symlink leads to the
    /// target's parents. Discovery never changes the process working directory.
    ///
    /// The [candidate][Outcome::candidate] stays absolute for absolute input. For relative input it
    /// stays relative whenever the same checkout or bare repository can be addressed unambiguously.
    /// For example, starting in a worktree's `src` directory with `.` yields `../.git`, whereas
    /// starting in a bare repository's `objects` directory yields `..`. A symlink above a checkout
    /// can retain its original spelling. Paths read from repository metadata may be absolute.
    ///
    /// Use the filesystem's spelling of path components, including case and Unicode normalization.
    /// To limit filesystem lookups, discovery does not query the stored spelling of every component.
    /// Differences can affect recognition of `.git` and [ceiling matching][Options::ceiling_dirs].
    ///
    /// Uses default options with [`TrustPolicy::Required`] set to [`Trust::Reduced`]. The returned trust is the
    /// minimum ownership-derived trust of all paths described by that policy, not just the matching candidate,
    /// and can be [`Trust::Full`]. See [`crate::upwards_opts()`] to customize discovery and its trust policy.
    ///
    /// Fail if no valid-looking git repository could be found.
    pub fn discover(directory: &Path) -> Result<Outcome> {
        discover_opts(directory, Default::default())
    }

    #[cfg(test)]
    mod tests {
        use super::{Options, Trust, TrustPolicy, discover_opts_with_trust};

        #[cfg(unix)]
        #[test]
        fn a_retargeted_symlink_cannot_replace_the_checked_repository() -> gix_testtools::TestResult {
            use std::os::unix::fs::symlink;

            let root = gix_testtools::scripted_fixture_read_only("make_ownership_repos.sh")?;
            let dir = tempfile::tempdir()?;
            for (name, other) in [("worktree", "bare"), ("bare", "worktree")] {
                let target = root.join(name).canonicalize()?;
                let link = dir.path().join(name);
                symlink(&target, &link)?;
                let unchanged = discover_opts_with_trust(&link, Options::default(), |_| Ok(Trust::Full))?;
                assert_eq!(
                    unchanged.into_path().as_ref(),
                    link,
                    "retain a link to the checked target"
                );
                let outcome = discover_opts_with_trust(&link, Options::default(), |path| {
                    assert!(path.starts_with(&target), "ownership is checked on the target");
                    if path == target {
                        std::fs::remove_file(&link)?;
                        symlink(root.join(other), &link)?;
                    }
                    Ok(Trust::Full)
                })?;
                assert_eq!(
                    outcome.into_path().as_ref(),
                    target,
                    "the returned path still names the checked repository"
                );
            }
            Ok(())
        }

        #[test]
        fn ownership_checks_skip_identical_candidate_and_git_directory() -> gix_testtools::TestResult {
            let root = gix_testtools::scripted_fixture_read_only("make_ownership_repos.sh")?;
            for (name, bare) in [("worktree", false), ("bare", true)] {
                let repository = root.join(name);
                let git_dir = if bare {
                    repository.clone()
                } else {
                    repository.join(".git")
                };
                let mut expected_paths = vec![git_dir];
                if !bare {
                    expected_paths.push(repository.clone());
                }
                let mut checked_paths = Vec::new();
                let outcome = discover_opts_with_trust(&repository, Options::default(), |path| {
                    checked_paths.push(path.to_path_buf());
                    Ok(Trust::Reduced)
                })?;
                assert_eq!(
                    checked_paths, expected_paths,
                    "{name} discovery checks each distinct repository path exactly once"
                );
                assert_eq!(
                    outcome.trust,
                    Trust::Reduced,
                    "skipping a duplicate must preserve ownership-derived trust"
                );
            }
            Ok(())
        }

        #[test]
        fn ownership_of_every_linked_repository_path_limits_trust() -> gix_testtools::TestResult {
            let root = gix_testtools::scripted_fixture_read_only("make_linked_ownership_repo.sh")?;
            let main = root.join("main");
            let worktree = root.join("linked");

            for foreign_path in [
                worktree.clone(),
                worktree.join(".git"),
                main.join(".git/worktrees/linked"),
                main.join(".git"),
            ] {
                let foreign_path = foreign_path.canonicalize()?;
                let mut ownership = |path: &std::path::Path| {
                    Ok(if path.canonicalize()? == foreign_path {
                        Trust::Reduced
                    } else {
                        Trust::Full
                    })
                };
                let outcome = discover_opts_with_trust(&worktree, Options::default(), &mut ownership)?;
                assert_eq!(
                    outcome.trust,
                    Trust::Reduced,
                    "untrusted {} must constrain discovery",
                    foreign_path.display()
                );
                assert!(
                    discover_opts_with_trust(
                        &worktree,
                        Options {
                            trust: TrustPolicy::Required(Trust::Full),
                            ..Options::default()
                        },
                        &mut ownership,
                    )
                    .is_err(),
                    "requiring full trust rejects every untrusted link in the repository paths"
                );
            }
            let outcome = discover_opts_with_trust(
                &worktree,
                Options {
                    trust: TrustPolicy::Assume(Trust::Full),
                    ..Options::default()
                },
                |_| panic!("explicit trust overrides must not inspect ownership"),
            )?;
            assert_eq!(
                outcome.trust,
                Trust::Full,
                "explicit trust overrides remain authoritative"
            );
            Ok(())
        }
    }
}
