use std::{
    borrow::Cow,
    collections::HashMap,
    ffi::OsStr,
    fs, io,
    path::{Path, PathBuf},
    sync::Arc,
};

use gix::{
    NestedProgress, Progress, Result,
    error::{ErrorExt, Exn, ResultExt, bail, message},
    objs::bstr::{BStr, ByteSlice},
    path::{realpath, strip_verbatim_prefix_on_windows},
    progress,
    worktree::relocate,
};
use parking_lot::Mutex;

fn walk_threads(requested: Option<usize>) -> usize {
    requested.filter(|threads| *threads != 0).unwrap_or_else(|| {
        if cfg!(target_os = "macos") {
            4
        } else {
            std::thread::available_parallelism().map_or(1, usize::from)
        }
    })
}

#[derive(Default, Copy, Clone, Eq, PartialEq)]
pub enum Mode {
    Execute,
    #[default]
    Simulate,
}

pub fn find_git_repository_workdirs(
    root: impl AsRef<Path>,
    mut progress: impl Progress,
    debug: bool,
    threads: Option<usize>,
) -> impl Iterator<Item = (PathBuf, gix::repository::Kind)> {
    progress.init(None, progress::count("filesystem items"));

    #[derive(Debug, Clone, Copy)]
    struct RepoInfo {
        kind: gix::repository::Kind,
        is_bare: bool,
    }

    fn is_repository(path: &Path, is_dir: bool, is_file: bool) -> Option<RepoInfo> {
        // Can be git dir or worktree checkout (file)
        if path.file_name() != Some(OsStr::new(".git")) && path.extension() != Some(OsStr::new("git")) {
            return None;
        }

        if is_dir {
            if path.join("HEAD").is_file() && path.join("config").is_file() {
                gix::discover::is_git(path).ok().map(|discovered_kind| {
                    let is_bare = discovered_kind.is_bare();
                    let kind = match discovered_kind {
                        gix::discover::repository::Kind::PossiblyBare => gix::repository::Kind::Common,
                        gix::discover::repository::Kind::WorkTree { linked_git_dir: None } => {
                            gix::repository::Kind::Common
                        }
                        gix::discover::repository::Kind::WorkTree {
                            linked_git_dir: Some(_),
                        } => gix::repository::Kind::LinkedWorkTree,
                        gix::discover::repository::Kind::WorkTreeGitDir { .. } => gix::repository::Kind::LinkedWorkTree,
                        gix::discover::repository::Kind::Submodule { .. } => gix::repository::Kind::Submodule,
                        gix::discover::repository::Kind::SubmoduleGitDir => gix::repository::Kind::Submodule,
                    };
                    RepoInfo { kind, is_bare }
                })
            } else {
                None
            }
        } else if is_file {
            // git files are always linked worktrees
            Some(RepoInfo {
                kind: gix::repository::Kind::LinkedWorkTree,
                is_bare: false,
            })
        } else {
            None
        }
    }
    fn into_workdir(git_dir: PathBuf, info: &RepoInfo) -> PathBuf {
        if info.is_bare {
            git_dir
        } else {
            git_dir.parent().expect("git is never in the root").to_owned()
        }
    }

    fn repository_at(entry: &dua_core::Entry) -> Option<(PathBuf, RepoInfo)> {
        let path = entry.path();
        if let Some(info) = is_repository(&path, entry.file_type.is_dir(), entry.file_type.is_file()) {
            return Some((path, info));
        }
        let git_dir = path.join(".git");
        let metadata = git_dir.metadata().ok()?;
        is_repository(&git_dir, metadata.is_dir(), metadata.is_file()).map(|info| (git_dir, info))
    }

    let repositories = Arc::new(Mutex::new(HashMap::new()));
    let repositories_in_workers = Arc::clone(&repositories);
    dua_core::walk(
        root.as_ref(),
        walk_threads(threads),
        dua_core::Order::ParentFirst,
        dua_core::Options::default().skip_metadata(),
        move |entry| {
            let Some(repository) = repository_at(entry) else {
                return true;
            };
            let path = entry.path();
            repositories_in_workers.lock().insert(path, repository);
            false
        },
    )
    .inspect(move |entry| {
        if debug && let Ok(entry) = entry {
            eprintln!("{}", entry.path().display());
        }
    })
    .inspect(move |_| progress.inc())
    .filter_map(std::result::Result::ok)
    .filter_map(move |entry| {
        let path = entry.path();
        let repository = if entry.file_type.is_dir() {
            repositories.lock().remove(&path)
        } else {
            is_repository(&path, false, entry.file_type.is_file()).map(|info| (path, info))
        };
        repository.map(|(git_dir, info)| (into_workdir(git_dir, &info), info.kind))
    })
}

/// Confinement validation errors record `destination` (the resolved path) and `destination_root`
/// (the canonicalized allowed root) as path metadata.
fn handle(
    mode: Mode,
    git_workdir: &Path,
    cwd: &Path,
    canonicalized_destination: &Path,
    ignore_case: bool,
    origin_url: Option<&BStr>,
    progress: &mut impl Progress,
) -> Result<()> {
    fn to_relative(path: PathBuf) -> PathBuf {
        path.components()
            .skip_while(|c| c == &std::path::Component::RootDir)
            .collect()
    }

    let source = realpath::Options::default().resolve_relative(git_workdir, cwd)?;
    let source = strip_verbatim_prefix_on_windows(&source);
    if let Some(parent_repo_path) = source.ancestors().skip(1).find(|parent| {
        let gitfile = parent.join(".git");
        gitfile != source && gitfile.symlink_metadata().is_ok()
    }) {
        progress.fail(format!(
            "Skipping repository at \"{}\" as it is nested within repository \"{}\"",
            git_workdir.display(),
            parent_repo_path.display()
        ));
        return Ok(());
    }

    let dot_git = source.join(".git");
    let common_dir = match fs::symlink_metadata(&dot_git) {
        Ok(meta) if meta.is_dir() => dot_git,
        Ok(_) => return Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => source.to_owned(),
        Err(err) => return Err(err.and_raise(message("Failed to inspect Git directory").with("path", dot_git))),
    };

    let config = gix::config::File::from_path_no_includes(common_dir.join("config"), gix::config::Source::Local)
        .or_raise(|| message("Failed to read repository configuration"))?;
    let Some(origin) = origin_url
        .map(Cow::Borrowed)
        .or_else(|| config.string("remote.origin.url").map(Cow::Owned))
    else {
        progress.info(format!(
            "Skipping repository {:?} without 'origin' remote",
            git_workdir.display()
        ));
        return Ok(());
    };
    let url = gix_url::Url::from_bytes(origin.as_ref()).or_raise(|| message("Failed to read repository origin URL"))?;
    if url.path.is_empty() {
        progress.info(format!(
            "Skipping repository at \"{}\" whose remote does not have a path: {}",
            git_workdir.display(),
            url.to_bstring()
        ));
        return Ok(());
    }

    let is_bare = gix::discover::is_bare(&common_dir);
    let destination_for_url = |url: &gix_url::Url| -> Result<Option<PathBuf>> {
        let Some(host) = url.host().filter(|_| !url.path.is_empty()) else {
            return Ok(None);
        };
        let mut path = gix_url::expand_path(None, url.path.as_bstr())?;
        if !is_bare && path.extension().is_some_and(|ext| ext == "git") {
            path.set_extension("");
        }
        Ok(Some(canonicalized_destination.join(host).join(to_relative(path))))
    };
    let Some(destination) =
        destination_for_url(&url).or_raise(|| message("Failed to expand repository origin URL path"))?
    else {
        return Ok(());
    };

    // Unlike canonicalize(), realpath also resolves existing symlinks when the destination leaf
    // does not exist yet. Check confinement before creating directories or moving the repository.
    let destination_metadata = std::fs::symlink_metadata(&destination);
    let destination = realpath::Options::default()
        .resolve_relative(&destination, canonicalized_destination)
        .or_raise(|| message("Failed to resolve repository destination").with("destination", destination.as_path()))?;
    let destination = strip_verbatim_prefix_on_windows(&destination);
    if !destination.starts_with(canonicalized_destination) || destination == canonicalized_destination {
        bail!(
            "the origin URL resolves outside the repository destination"
                .validation()
                .with("destination", destination)
                .with("destination_root", canonicalized_destination)
        );
    }

    let is_current_location =
        |candidate: &Path| source == candidate || ignore_case && same_existing_location(source, candidate);
    if destination_metadata.is_ok() && is_current_location(destination) {
        return Ok(());
    }
    if (ignore_case || source.starts_with(canonicalized_destination))
        && origin_url.is_none()
        && config
            .sections_by_name("remote")
            .into_iter()
            .flatten()
            .filter(|section| section.header().subsection_name().is_some())
            .flat_map(|section| section.values("url"))
            .filter(|url| url.as_bstr() != origin.as_ref())
            .filter_map(|url| gix_url::Url::from_bytes(url.as_bstr()).ok())
            .filter_map(|url| destination_for_url(&url).ok().flatten())
            .filter_map(|path| {
                realpath::Options::default()
                    .resolve_relative(path, canonicalized_destination)
                    .ok()
            })
            .any(|path| {
                let path = strip_verbatim_prefix_on_windows(&path);
                path != canonicalized_destination
                    && path.starts_with(canonicalized_destination)
                    && is_current_location(path)
            })
    {
        return Ok(());
    }

    match destination_metadata {
        Ok(_) => {
            progress.info(format!(
                "Skipping repository \"{}\": destination \"{}\" already exists",
                git_workdir.display(),
                destination.display()
            ));
            return Ok(());
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => {
            return Err(
                err.and_raise(message("Failed to inspect repository destination").with("destination", destination))
            );
        }
    }
    match mode {
        Mode::Simulate => progress.info(format!(
            "WOULD move {} to {}",
            git_workdir.display(),
            destination.display()
        )),
        Mode::Execute => {
            let permissions = config
                .string_implicit("core.sharedRepository")
                .map(|value| gix::config::tree::Core::SHARED_REPOSITORY.try_into_shared_repository(value))
                .transpose()?
                .unwrap_or_default();
            relocate(
                source,
                destination,
                |from, to| move_repository(from, to, canonicalized_destination),
                &common_dir,
                permissions,
            )?;
            progress.done(format!("Moving {} to {}", git_workdir.display(), destination.display()));
        }
    }
    Ok(())
}

#[cfg(unix)]
fn same_existing_location(left: &Path, right: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;

    let (Ok(left), Ok(right)) = (fs::metadata(left), fs::metadata(right)) else {
        return false;
    };
    left.ino() != 0 && (left.dev(), left.ino()) == (right.dev(), right.ino())
}

#[cfg(not(unix))]
fn same_existing_location(left: &Path, right: &Path) -> bool {
    gix::path::canonicalize(left).is_ok_and(|left| gix::path::canonicalize(right).is_ok_and(|right| left == right))
}

fn move_repository(source: &Path, destination: &Path, destination_root: &Path) -> Result<()> {
    let move_error = || {
        message("Failed to move repository")
            .with("source", source)
            .with("destination", destination)
    };
    let create_parent = || {
        std::fs::create_dir_all(destination.parent().expect("repo destination is not the root"))
            .or_raise(|| message("Failed to create repository destination directory").with("destination", destination))
    };
    let rename = |from: &Path| match fs::symlink_metadata(destination) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => fs::rename(from, destination).or_error(),
        Err(err) => Err(err.raise()),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "Repository destination appeared during relocation",
        )
        .raise()),
    };
    if destination.starts_with(source) {
        let mut tempdir = tempfile::tempdir_in(destination_root).or_raise(|| {
            message("Failed to create temporary relocation directory").with("destination_root", destination_root)
        })?;
        let tempdest = tempdir
            .path()
            .join(destination.file_name().expect("repo destination is not the root"));
        std::fs::rename(source, &tempdest).or_raise(|| {
            message("Failed to stage repository for relocation")
                .with("source", source)
                .with("destination", tempdest.as_path())
        })?;
        // After the first move, cleanup must never delete the only remaining repository copy on failure.
        tempdir.disable_cleanup(true);
        if let Err(err) = create_parent().and_then(|()| rename(&tempdest)) {
            let restore = || -> io::Result<()> {
                for path in destination
                    .ancestors()
                    .skip(1)
                    .take_while(|path| path.starts_with(source))
                {
                    match fs::remove_dir(path) {
                        Ok(()) => {}
                        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                        Err(err) => return Err(err),
                    }
                }
                fs::rename(&tempdest, source)
            };
            if let Err(restore_err) = restore() {
                return Err(Exn::raise_all(
                    [err, restore_err.raise()],
                    move_error().with("recovery", tempdest.as_path()),
                )
                .into());
            }
            tempdir.disable_cleanup(false);
            return Err(err.and_raise(move_error()));
        }
        tempdir.disable_cleanup(false);
    } else {
        create_parent()?;
        rename(source).or_raise(move_error)?;
    }
    Ok(())
}

/// Find all working directories in the given `source_dir` and print them to `out` while providing `progress`.
pub fn discover<P: NestedProgress>(
    source_dir: impl AsRef<Path>,
    mut out: impl std::io::Write,
    mut progress: P,
    debug: bool,
    threads: Option<usize>,
) -> Result<()> {
    let mut repositories =
        find_git_repository_workdirs(source_dir, progress.add_child("Searching repositories"), debug, threads)
            .collect::<Vec<_>>();
    repositories.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    for (git_workdir, _kind) in repositories {
        writeln!(&mut out, "{}", git_workdir.display()).or_error()?;
    }
    Ok(())
}

/// Relocate repositories under `source_dir` to paths derived from their origin URLs below `destination`.
///
/// A repository already at the location matching any of its configured remote fetch URLs stays in place.
/// The destination root's filesystem determines whether differently cased paths can match an existing checkout.
/// Skip destinations that already exist, preserving both paths, in execution and simulation modes.
/// Linked worktrees keep their locations. A repository containing one of its linked checkouts also stays in place.
/// Simulation assumes worktree links can be updated and does not inspect or lock them.
/// When a repository moves, update its linked checkouts' Git files and their registrations in the common Git directory.
/// Link updates and the move are not atomic. On failure, the organizer attempts to restore the original links.
/// If interrupted, it may leave links pointing at the wrong location. Run `git worktree repair` from the
/// main checkout after locating the repository.
///
/// Errors retain per-repository causes and `repository` path metadata, including validation classifications and
/// the `destination` and `destination_root` path metadata for origin URLs that resolve outside the allowed root.
/// Move failures identify `source` and `destination`. If restoration after a staged move fails, the repository
/// remains in the temporary directory identified by `recovery`.
pub fn run<P: NestedProgress>(
    mode: Mode,
    source_dir: impl AsRef<Path>,
    destination: impl AsRef<Path>,
    progress: P,
    threads: Option<usize>,
) -> Result<()> {
    run_with_origin_override(mode, source_dir, destination, progress, threads, None)
}

/// Like [`run()`], using the supplied `origin_url` for every repository's destination and location check.
pub fn run_with_origin_override<P: NestedProgress>(
    mode: Mode,
    source_dir: impl AsRef<Path>,
    destination: impl AsRef<Path>,
    mut progress: P,
    threads: Option<usize>,
    origin_url: Option<&BStr>,
) -> Result<()> {
    let mut errors = Vec::new();
    let cwd = std::env::current_dir().or_error()?;
    let destination = realpath::Options::strict()
        .resolve_relative(destination.as_ref(), cwd.as_path())
        .or_raise(|| {
            message("Failed to resolve repository destination root").with("destination_root", destination.as_ref())
        })?;
    let destination = strip_verbatim_prefix_on_windows(&destination);
    let ignore_case = gix::fs::Capabilities::probe_dir(destination).ignore_case;
    let mut repositories =
        find_git_repository_workdirs(source_dir, progress.add_child("Searching repositories"), false, threads)
            .filter_map(|(path, kind)| (kind == gix::repository::Kind::Common).then_some(path))
            .collect::<Vec<_>>();
    repositories.sort_unstable();
    for path_to_move in repositories {
        if let Err(err) = handle(
            mode,
            &path_to_move,
            &cwd,
            destination,
            ignore_case,
            origin_url,
            &mut progress,
        ) {
            progress.fail(format!(
                "Failed to organize repository {:?}: {}",
                path_to_move.display(),
                err
            ));
            errors.push(err.and_raise(message("Failed to organize repository").with("repository", path_to_move)));
        }
    }

    if !errors.is_empty() {
        let num_errors = errors.len();
        let repositories = if num_errors == 1 { "repository" } else { "repositories" };
        Err(Exn::raise_all(errors, message!("Failed to organize {num_errors} {repositories}")).into())
    } else {
        Ok(())
    }
}
