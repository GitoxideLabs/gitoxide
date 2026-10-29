use std::{
    env,
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    process::Command,
    sync::LazyLock,
};

use bstr::{BString, ByteSlice};

use super::git::{self, ConfigPaths};

mod auxiliary;
mod msys;
pub(in crate::env) mod registry;
mod scoop;

pub(super) const EXE_NAME: &str = "git.exe";

/// Try fixed paths before registry queries and directory scans, preferring common installers
/// within each cost tier. Each source is only probed after earlier candidates are exhausted.
fn alternative_locations<G: IntoIterator<Item = PathBuf>, M: IntoIterator<Item = PathBuf>>(
    var_os: impl Fn(&str) -> Option<std::ffi::OsString> + Copy,
    registered_git: impl FnOnce() -> G,
    registered_msys: impl FnOnce() -> M,
) -> impl Iterator<Item = PathBuf> {
    std::iter::once_with(move || locations_under_program_files(var_os))
        .flatten()
        .chain(std::iter::once_with(move || locations_under_package_managers(var_os)).flatten())
        .chain(std::iter::once_with(registered_git).flatten())
        .chain(locations_under_scoop_without_junctions(var_os))
        .chain(std::iter::once_with(registered_msys).flatten())
}

pub(super) fn alternative_executable() -> Option<&'static Path> {
    static EXECUTABLE: LazyLock<Option<PathBuf>> = LazyLock::new(|| {
        alternative_locations(
            |key| env::var_os(key),
            registry::git_for_windows_bins,
            registry::msys2_bins,
        )
        .map(|prefix| prefix.join(EXE_NAME))
        .find(|path| path.is_file())
    });
    EXECUTABLE.as_deref()
}

pub(in crate::env) fn locations_under_program_files<F>(mut var_os_func: F) -> Vec<PathBuf>
where
    F: FnMut(&str) -> Option<std::ffi::OsString>,
{
    // Should give a 64-bit program files path from a 32-bit or 64-bit process on a 64-bit system.
    let varname_64bit = "ProgramW6432";

    // Should give a 32-bit program files path from a 32-bit or 64-bit process on a 64-bit system.
    // This variable is x86-specific, but neither Git nor Rust target 32-bit ARM on Windows.
    let varname_x86 = "ProgramFiles(x86)";

    // Should give a 32-bit program files path on a 32-bit system. We also check this on a 64-bit
    // system, even though it *should* equal the process's architecture-specific variable, so that
    // we cover the case of a parent process that passes down an overly sanitized environment that
    // lacks the architecture-specific variable. On a 64-bit system, because parent and child
    // processes' architectures can be different, Windows sets the child's `ProgramFiles` variable
    // from whichever of the `ProgramW6432` or `ProgramFiles(x86)` variable corresponds to the
    // child's architecture. Only if the parent does not pass down the architecture-specific
    // variable corresponding to the child's architecture does the child receive its `ProgramFiles`
    // variable from `ProgramFiles` as passed down by the parent. But this behavior is not well
    // known. So the situation where a process only passes down `ProgramFiles` sometimes happens.
    let varname_current = "ProgramFiles";

    // Should give the user's local application data path on any system. If a user program files
    // directory exists for this user, then it should be the `Programs` subdirectory of this. If it
    // doesn't exist, or on a future or extremely strangely configured Windows setup where it is
    // somewhere else, it should still be safe to attempt to use it. (This differs from global
    // program files paths, which are usually subdirectories of the root of the system drive, which
    // limited user accounts can usually create their own arbitrarily named directories inside.)
    let varname_user_appdata_local = "LocalAppData";

    // Prefer native ARM64 over an emulated x86_64 executable when both are present.
    // For x86_64, Git for Windows 2.56 uses `ucrt64`; keep `mingw64` for older releases.
    let suffixes_64 = &[r"Git\clangarm64\bin", r"Git\ucrt64\bin", r"Git\mingw64\bin"][..];

    // 32-bit relative bin dirs. So far, this is only ever `mingw32`, not `clang32`.
    let suffixes_32 = &[r"Git\mingw32\bin"][..];

    // Whichever of the 64-bit or 32-bit relative bin better matches this process's architecture.
    // Unlike the system architecture, the process architecture is always known at compile time.
    #[cfg(target_pointer_width = "64")]
    let suffixes_current = suffixes_64;
    #[cfg(target_pointer_width = "32")]
    let suffixes_current = suffixes_32;

    // Bin dirs relative to a user's local application data directory. We try each architecture.
    let suffixes_user = &[
        r"Programs\Git\clangarm64\bin",
        r"Programs\Git\ucrt64\bin",
        r"Programs\Git\mingw64\bin",
        r"Programs\Git\mingw32\bin",
    ][..];

    let rules = [
        (varname_user_appdata_local, suffixes_user),
        (varname_64bit, suffixes_64),
        (varname_x86, suffixes_32),
        (varname_current, suffixes_current),
    ];

    let mut locations = vec![];

    for (varname, suffixes) in rules {
        let Some(program_files_dir) = var_os_func(varname).map(PathBuf::from).filter(|p| p.is_absolute()) else {
            // The environment variable is unset or somehow not an absolute path (e.g. an empty string).
            continue;
        };
        for suffix in suffixes {
            let location = program_files_dir.join(suffix);
            if !locations.contains(&location) {
                locations.push(location);
            }
        }
    }

    locations
}

pub(in crate::env) fn locations_under_scoop(
    var_os: impl FnMut(&str) -> Option<std::ffi::OsString>,
) -> impl Iterator<Item = PathBuf> {
    scoop_roots(var_os).map(|root| root.join("apps/git/current/cmd"))
}

fn locations_under_scoop_without_junctions(
    var_os: impl Fn(&str) -> Option<std::ffi::OsString>,
) -> impl Iterator<Item = PathBuf> {
    scoop_roots(var_os).filter_map(|root| {
        let app = root.join("apps/git");
        // Enumerating retained versions is more expensive than all fixed-path probes.
        (!app.join("current/cmd").join(EXE_NAME).is_file())
            .then(|| scoop_version_without_junction(&app))
            .flatten()
    })
}

fn scoop_roots(mut var_os: impl FnMut(&str) -> Option<std::ffi::OsString>) -> impl Iterator<Item = PathBuf> {
    let mut absolute = move |name| var_os(name).map(PathBuf::from).filter(|path| path.is_absolute());
    [("SCOOP", "USERPROFILE"), ("SCOOP_GLOBAL", "ProgramData")]
        .into_iter()
        .filter_map(move |(variable, default_base)| {
            absolute(variable).or_else(|| absolute(default_base).map(|base| base.join("scoop")))
        })
}

fn scoop_version_without_junction(app: &Path) -> Option<PathBuf> {
    // Scoop's Select-CurrentVersion/Get-InstalledVersion uses install-marker timestamps,
    // not version ordering. A completed downgrade can be newer than a retained upgrade.
    std::fs::read_dir(app)
        .ok()?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().to_str()?.to_ascii_lowercase();
            if name == "current" || (name.starts_with('_') && name.contains(".old")) {
                return None;
            }
            let directory = entry.path();
            let modified = ["scoop-install.json", "install.json"]
                .iter()
                .filter_map(|marker| std::fs::metadata(directory.join(marker)).ok())
                .filter(std::fs::Metadata::is_file)
                .filter_map(|metadata| metadata.modified().ok())
                .min()?;
            Some((modified, directory))
        })
        .max()
        .map(|(_, directory)| directory.join("cmd"))
}

pub(in crate::env) fn locations_under_package_managers(
    mut var_os: impl FnMut(&str) -> Option<std::ffi::OsString>,
) -> impl Iterator<Item = PathBuf> {
    // Honor a known Git root, including the one Scoop exports, before guessing package roots.
    // These are all fixed paths, ordered by expected prevalence within the cheap tier.
    let root = var_os("GIT_INSTALL_ROOT")
        .map(PathBuf::from)
        .filter(|root| root.is_absolute());
    root.as_ref().map(|root| root.join("cmd")).into_iter().chain(
        std::iter::once_with(move || {
            let mut locations: Vec<_> = locations_from_env(
                &mut var_os,
                [
                    ("LocalAppData", "Microsoft/WinGet/Links"),
                    ("ProgramW6432", "WinGet/Links"),
                    ("ProgramFiles", "WinGet/Links"),
                    ("ChocolateyToolsLocation", "git/cmd"),
                ],
            )
            .collect();
            locations.extend(locations_under_scoop(&mut var_os));
            // Only an active Conda/Mamba environment participates.
            locations.extend(locations_from_env(&mut var_os, [("CONDA_PREFIX", "Library/bin")]));
            locations.extend(root.map(|root| root.join("usr/bin")));
            locations
        })
        .flatten(),
    )
}

fn locations_from_env(
    mut var_os: impl FnMut(&str) -> Option<std::ffi::OsString>,
    roots: impl IntoIterator<Item = (&'static str, &'static str)>,
) -> impl Iterator<Item = PathBuf> {
    roots.into_iter().filter_map(move |(variable, suffix)| {
        var_os(variable)
            .map(PathBuf::from)
            .filter(|root| root.is_absolute())
            .map(|root| root.join(suffix))
    })
}

struct Executable {
    path: PathBuf,
    from_path: bool,
}

impl Executable {
    fn invocation(&self) -> &Path {
        if self.from_path {
            Path::new(EXE_NAME)
        } else {
            &self.path
        }
    }
}

fn find_executable(path: Option<&std::ffi::OsStr>, fallback: impl FnOnce() -> Option<PathBuf>) -> Option<Executable> {
    path.into_iter()
        .flat_map(env::split_paths)
        .map(|prefix| prefix.join(EXE_NAME))
        .find(|path| path.is_file())
        .map(|path| (path, true))
        .or_else(|| fallback().map(|path| (path, false)))
        .and_then(|(path, from_path)| {
            std::path::absolute(path)
                .ok()
                .map(|path| Executable { path, from_path })
        })
}

fn executable() -> Option<&'static Executable> {
    static EXECUTABLE: LazyLock<Option<Executable>> = LazyLock::new(|| {
        find_executable(env::var_os("PATH").as_deref(), || {
            alternative_executable().map(ToOwned::to_owned)
        })
    });
    EXECUTABLE.as_ref()
}

/// Resolve the selected executable for layout detection, preserving its original invocation.
pub(super) fn exe_path() -> Option<&'static Path> {
    static PATH: LazyLock<Option<PathBuf>> = LazyLock::new(|| {
        let path = &executable()?.path;
        let path = if std::fs::symlink_metadata(path).ok()?.file_type().is_symlink() {
            // WinGet's Links directory points into the selected portable package, potentially
            // at a custom installation root. Follow links rather than searching other packages.
            crate::realpath(path).ok()?
        } else {
            path.clone()
        };
        match scoop::target(&path) {
            Some(target) => crate::realpath::Options::default()
                .resolve_relative(target, path.parent())
                .ok(),
            None => Some(path),
        }
    });
    PATH.as_deref()
}

pub(super) fn exe_invocation() -> &'static Path {
    executable().map_or(Path::new(EXE_NAME), Executable::invocation)
}

/// MSYS Git uses Unix paths. Bind conversion and companion lookup to its own runtime.
pub(super) fn msys_bin() -> Option<&'static Path> {
    static BIN: LazyLock<Option<&'static Path>> = LazyLock::new(|| msys_bin_at(exe_path()?));
    *BIN
}

/// The pacman Git package uses this compiled path, translated by its own mount table.
pub(super) fn msys_core_dir() -> Option<PathBuf> {
    let core = &msys::paths()?.core;
    core.is_dir().then(|| core.clone())
}

fn msys_bin_at(executable: &Path) -> Option<&Path> {
    let bin = executable.parent()?;
    let mut components = bin.components().rev();
    let is_msys_bin = [b"bin", b"usr"].into_iter().all(|name| {
        components
            .next()
            .is_some_and(|component| component.as_os_str().as_encoded_bytes().eq_ignore_ascii_case(name))
    });
    (bin.is_absolute() && is_msys_bin && bin.join("msys-2.0.dll").is_file() && bin.join("cygpath.exe").is_file())
        .then_some(bin)
}

/// Convert paths emitted by MSYS Git to paths usable by native Windows callers.
#[cfg(test)]
pub(super) fn native_path(path: &Path) -> Option<PathBuf> {
    native_path_with(path, msys_bin)
}

#[cfg(test)]
fn native_path_with<'a>(path: &Path, msys_bin: impl FnOnce() -> Option<&'a Path>) -> Option<PathBuf> {
    if path.is_absolute() || !path.as_os_str().as_encoded_bytes().starts_with(b"/") {
        return Some(path.to_owned());
    }
    if let Some(bin) = msys_bin() {
        return native_paths(bin, [path]).map(|[path]| path);
    }
    Some(path.to_owned())
}

fn native_paths<const N: usize>(bin: &Path, paths: [&Path; N]) -> Option<[PathBuf; N]> {
    use std::os::windows::process::CommandExt;
    let output = Command::new(bin.join("cygpath.exe"))
        .args(["-am", "--"])
        .args(paths)
        .creation_flags(0x08000000) // CREATE_NO_WINDOW
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    parse_native_paths(&output.stdout)
}

fn parse_native_paths<const N: usize>(stdout: &[u8]) -> Option<[PathBuf; N]> {
    stdout
        .strip_suffix(b"\n")?
        .split(|byte| *byte == b'\n')
        .map(|line| {
            let path = line.to_path().ok()?;
            path.is_absolute().then(|| path.to_owned())
        })
        .collect::<Option<Vec<_>>>()?
        .try_into()
        .ok()
}

fn system_prefix_from_core_dir<F>(core_dir_func: F) -> Option<PathBuf>
where
    F: Fn() -> Option<&'static Path>,
{
    core_dir_func()?
        .ancestors()
        .find(|path| path.file_name() == Some(OsStr::new("libexec")) || path.ends_with("usr/lib"))?
        .parent()
        .filter(|prefix| !prefix.as_os_str().is_empty())
        .map(Path::to_path_buf)
}

pub(in crate::env) fn system_prefix_from_exepath_var<F>(mut var_os_func: F) -> Option<PathBuf>
where
    F: FnMut(&str) -> Option<OsString>,
{
    // Only attempt this optimization if the `EXEPATH` variable is set to an absolute path.
    let root = var_os_func("EXEPATH").map(PathBuf::from).filter(|r| r.is_absolute())?;
    unambiguous_runtime_prefix(&root)
}

/// Like [`system_prefix_from_exepath_var()`], but for Git for Windows' `cmd` and `bin` launchers.
///
/// The installer puts `<root>/cmd` into `PATH`, so this is the `git.exe` that shells other than Git
/// Bash find, and these don't have `EXEPATH` set.
/// Chocolatey portable and Conda/Mamba instead expose `bin`, with `cmd` alongside it.
fn system_prefix_from_git_launcher(executable: &Path) -> Option<PathBuf> {
    let directory = executable.parent().filter(|_| executable.is_absolute())?;
    let root = directory.parent()?;
    let name = directory.file_name()?;
    (name.eq_ignore_ascii_case("cmd") || (name.eq_ignore_ascii_case("bin") && root.join("cmd/git.exe").is_file()))
        .then(|| unambiguous_runtime_prefix(root))
        .flatten()
}

/// A runtime binary selects its own prefix even if other runtimes are installed alongside it.
pub(in crate::env) fn system_prefix_from_git_executable(executable: &Path) -> Option<PathBuf> {
    let bin = executable.parent().filter(|_| executable.is_absolute())?;
    let prefix = bin.parent()?;
    if bin.file_name()?.eq_ignore_ascii_case("bin")
        && ["clangarm64", "ucrt64", "mingw64", "mingw32"].iter().any(|name| {
            prefix
                .file_name()
                .is_some_and(|component| component.eq_ignore_ascii_case(name))
        })
    {
        return Some(prefix.to_owned());
    }
    system_prefix_from_git_launcher(executable)
}

/// Identify a runtime from its directory, using `bin/git.exe` to disambiguate mixed layouts.
fn unambiguous_runtime_prefix(root: &Path) -> Option<PathBuf> {
    let mut candidates = ["clangarm64", "ucrt64", "mingw64", "mingw32"]
        .iter()
        .map(|component| root.join(component))
        .filter(|candidate| candidate.is_dir())
        .peekable();

    let path = candidates.next()?;
    if candidates.peek().is_none() {
        return Some(path);
    }
    // Git for Windows 2.56 ships Credential Manager under `mingw64` even in a UCRT64 installation.
    let mut runtimes = std::iter::once(path)
        .chain(candidates)
        .filter(|prefix| prefix.join("bin/git.exe").is_file());
    let runtime = runtimes.next()?;
    runtimes.next().is_none().then_some(runtime)
}

/// Return the system prefix if it can be told from the environment, which is much faster than running Git.
fn system_prefix_without_running_git() -> Option<PathBuf> {
    // Read EXEPATH when each public API first needs it, independently of the cached executable.
    system_prefix_from_exepath_var(|key| std::env::var_os(key)).or_else(|| {
        exec_path_override()
            .is_none()
            .then(prefix_from_selected_installation)
            .flatten()
    })
}

fn system_prefix_from_git_in_path() -> Option<&'static Path> {
    static PREFIX: LazyLock<Option<PathBuf>> = LazyLock::new(|| system_prefix_from_git_executable(exe_path()?));
    PREFIX.as_deref()
}

fn exec_path_override() -> Option<OsString> {
    env::var_os("GIT_EXEC_PATH").filter(|path| !path.is_empty())
}

fn helper_dir_in_path() -> Option<&'static Path> {
    static CORE: LazyLock<Option<PathBuf>> = LazyLock::new(|| {
        let cwd = env::current_dir().ok()?;
        env::split_paths(&env::var_os("PATH")?)
            .map(|directory| cwd.join(directory))
            // Once an executable is selected, only its resolved layout can describe its helpers.
            .take_while(|directory| !directory.join(EXE_NAME).is_file())
            .find_map(|directory| super::installation::core_from_bin(&directory))
    });
    CORE.as_deref()
}

fn prefix_from_selected_installation() -> Option<PathBuf> {
    system_prefix_from_core_dir(helper_dir_in_path).or_else(|| system_prefix_from_git_in_path().map(ToOwned::to_owned))
}

pub(super) fn core_dir() -> Option<PathBuf> {
    if let Some(path) = exec_path_override() {
        return Some(env::current_dir().ok()?.join(path));
    }
    if let Some(core) = helper_dir_in_path() {
        return Some(core.to_owned());
    }
    if let Some(core) = system_prefix_from_git_in_path()
        .map(|prefix| prefix.join("libexec/git-core"))
        .filter(|core| core.is_dir())
    {
        // Git emits forward slashes, which companion-program lookup also preserves.
        return Some(
            crate::from_bstr(crate::to_unix_separators(crate::into_bstr(core).ok()?))
                .ok()?
                .into_owned(),
        );
    }
    msys_core_dir()
}

pub(super) fn config_paths_without_git() -> Option<ConfigPaths> {
    if let Some(config) = system_prefix_from_exepath_var(|key| std::env::var_os(key))
        .or_else(prefix_from_selected_installation)
        .map(|prefix| config_path_from_system_prefix(&prefix))
        // Older Git for Windows uses mingw*/etc/gitconfig and ProgramData/Git/config.
        // A runtime directory alone cannot establish the modern configuration layout.
        .filter(|config| config.is_file())
    {
        let system_config = crate::os_string_into_bstring(config.into()).ok();
        return Some(ConfigPaths {
            installation: system_config.clone(),
            installation_is_system: true,
            system: system_config,
        });
    }
    config_paths_from_msys()
}

fn config_paths_from_msys() -> Option<ConfigPaths> {
    // /etc can be mounted separately from /usr, and the system path is valid even when absent.
    let config = &msys::paths()?.config;
    let exists = config.is_file();
    let config = crate::into_bstr(config).ok()?.into_owned();
    Some(ConfigPaths {
        installation: exists.then(|| config.clone()),
        installation_is_system: exists,
        system: Some(config),
    })
}

/// Return Git for Windows' system configuration path beside its runtime prefix.
fn config_path_from_system_prefix(prefix: &Path) -> PathBuf {
    prefix.parent().unwrap_or(prefix).join("etc/gitconfig")
}

pub(super) fn system_prefix() -> Option<&'static Path> {
    static PREFIX: LazyLock<Option<PathBuf>> =
        LazyLock::new(|| system_prefix_without_running_git().or_else(|| system_prefix_from_core_dir(super::core_dir)));
    PREFIX.as_deref()
}

pub(super) fn system_config() -> Option<&'static Path> {
    let _span = gix_trace::detail!("gix_path::git::system_config_path()");
    static FALLBACK: LazyLock<Option<BString>> = LazyLock::new(|| {
        system_prefix_from_exepath_var(|key| std::env::var_os(key))
            .or_else(prefix_from_selected_installation)
            .map(|prefix| config_path_from_system_prefix(&prefix))
            .and_then(|path| crate::os_string_into_bstring(path.into()).ok())
    });
    git::GIT_CONFIG_PATHS
        .system
        .as_ref()
        .or_else(|| FALLBACK.as_ref())
        .and_then(|path| crate::from_byte_slice(path).ok())
}

pub(super) fn shell() -> super::Shell {
    let shell = auxiliary::find_git_associated_windows_executable_with_fallback("sh");
    super::Shell {
        program: shell.program,
        needs_posix_mode: shell.is_shim,
    }
}

pub(super) fn associated_program(name: &str) -> Option<PathBuf> {
    auxiliary::find_git_associated_windows_executable(name).map(|executable| executable.program.into())
}

#[cfg(test)]
mod tests;
