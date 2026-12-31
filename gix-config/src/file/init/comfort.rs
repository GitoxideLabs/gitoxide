use crate::{
    File, Source,
    file::{Metadata, init},
    path, source,
};
use gix_error::{Result, ResultExt, message};
use std::{
    borrow::Cow,
    path::{Path, PathBuf},
};

/// Easy-instantiation of typical non-repository git configuration files with all configuration defaulting to typical values.
///
/// ### Limitations
///
/// `hostname` conditions work without a repository. Conditions that require a repository are skipped
/// when loading global configuration on its own.
///
/// Also note that relevant information to interpolate paths will be obtained from the environment or other
/// source on unix.
impl File {
    /// Open all global configuration files which involves the following sources:
    ///
    /// * [git-installation](source::Kind::GitInstallation)
    /// * [system](source::Kind::System)
    /// * [globals](source::Kind::Global)
    ///
    /// which excludes repository local configuration, as well as override-configuration from environment variables.
    ///
    /// Relative source paths use the working directory captured when loading starts. Relative includes
    /// are resolved from the directory of the including file.
    ///
    /// Note that the file might [be empty][File::is_void()] in case no configuration file was found.
    pub fn from_globals() -> Result<File> {
        let home = gix_path::env::home_dir();
        Self::from_globals_with_options(
            &current_dir_for_globals()?,
            init::Options {
                includes: init::includes::Options::follow_without_conditional(home.as_deref()),
                ..Default::default()
            },
        )
    }

    fn from_globals_with_options<'a>(current_dir: &'a Path, mut options: init::Options<'a>) -> Result<File> {
        options.includes.conditional.current_dir = Some(current_dir);
        let mut metas = Vec::new();
        for &source in [
            source::Kind::GitInstallation,
            source::Kind::System,
            source::Kind::Global,
        ]
        .iter()
        .flat_map(|kind| kind.sources())
        {
            let Some(path) = source.storage_location(&mut gix_path::env::var) else {
                continue;
            };
            let path = init::includes::anchor_config_path(path, Some(current_dir))?;
            if path.is_file() {
                metas.push(Metadata::from(source).at(path));
            }
        }

        File::from_paths_metadata(metas, options).map(Option::unwrap_or_default)
    }

    /// Generates a config from `GIT_CONFIG_*` environment variables and return a possibly empty `File`.
    /// A typical use of this is to [`append`][File::append()] this configuration to another one with lower
    /// precedence to obtain overrides.
    ///
    /// See [`git-config`'s documentation] for more information on the environment variables in question.
    ///
    /// [`git-config`'s documentation]: https://git-scm.com/docs/git-config#Documentation/git-config.txt-GITCONFIGCOUNT
    pub fn from_environment_overrides() -> Result<File> {
        let home = gix_path::env::home_dir();
        let options = init::Options {
            includes: init::includes::Options::follow_without_conditional(home.as_deref()),
            ..Default::default()
        };

        File::from_env(options).map(Option::unwrap_or_default)
    }
}

/// An easy way to provide complete configuration for a repository.
impl File {
    /// This configuration type includes the following sources, in order of precedence:
    ///
    /// - globals
    /// - repository-local by loading `dir`/config
    /// - worktree by loading `dir`/config.worktree
    /// - environment
    ///
    /// `dir` is the `.git` directory, not the configuration file. For a relative `dir`, supply the
    /// canonical, absolute `current_dir` it is relative to. When supplied, `current_dir` also anchors
    /// relative global configuration paths, such as a relative `GIT_CONFIG_GLOBAL`. Otherwise,
    /// global configuration uses the process working directory.
    ///
    /// Includes are resolved together so remote URL conditions can look ahead across sources.
    /// The Git installation directory and branch name are unavailable during resolution.
    pub fn from_git_dir(dir: PathBuf, current_dir: Option<&Path>) -> Result<File> {
        use gix_error::{OptionExt, validation};

        let git_dir = if dir.is_absolute() {
            Cow::Borrowed(dir.as_path())
        } else {
            Cow::Owned(
                current_dir
                    .filter(|cwd| cwd.is_absolute())
                    .map(|cwd| cwd.join(&dir))
                    .filter(|path| path.is_absolute())
                    .ok_or_raise(|| {
                        validation("A relative git directory must be anchored to an absolute current directory")
                    })?,
            )
        };
        let current_dir = match current_dir {
            Some(dir) => Cow::Borrowed(dir),
            None => Cow::Owned(current_dir_for_globals()?),
        };
        let source = Source::Local;
        let path = git_dir.join(
            source
                .storage_location(&mut gix_path::env::var)
                .expect("location available for local"),
        );
        let local = Self::from_path_no_includes(path, source)
            .or_raise(|| message("Could not read repository-local configuration"))?;

        let worktree = match local.boolean("extensions.worktreeConfig") {
            Ok(Some(worktree_config)) => worktree_config.then(|| {
                let source = Source::Worktree;
                let path = git_dir.join(
                    source
                        .storage_location(&mut gix_path::env::var)
                        .expect("location available for worktree"),
                );
                Self::from_path_no_includes(path, source)
            }),
            _ => None,
        }
        .transpose()
        .or_raise(|| message("Could not read worktree configuration"))?;

        let home = gix_path::env::home_dir();
        let options = init::Options {
            includes: init::includes::Options::follow(
                path::interpolate::Context {
                    home_dir: home.as_deref(),
                    home_for_user: Some(path::interpolate::home_for_user),
                    git_install_dir: None,
                },
                init::includes::conditional::Context {
                    git_dir: Some(dir.as_path()),
                    current_dir: Some(&current_dir),
                    branch_name: None,
                    hostname: Some(&init::includes::conditional::hostname),
                },
            ),
            ..Default::default()
        };

        let mut globals = Self::from_globals_with_options(&current_dir, Default::default())
            .or_raise(|| message("Could not read global configuration"))?;
        globals.append(local)?;
        if let Some(worktree) = worktree {
            globals.append(worktree)?;
        }
        if let Some(environment) =
            Self::from_env(Default::default()).or_raise(|| message("Could not read environment configuration"))?
        {
            globals.append(environment)?;
        }
        globals
            .resolve_includes(options)
            .or_raise(|| message("Could not resolve includes in repository configuration"))?;
        Ok(globals)
    }
}

fn current_dir_for_globals() -> Result<PathBuf> {
    std::env::current_dir().or_raise(|| message("Could not obtain the working directory for global configuration"))
}
