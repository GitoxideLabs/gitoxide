use crate::{
    File, Source,
    file::{Metadata, init},
    path, source,
};
use gix_error::Result;
use std::{
    borrow::Cow,
    path::{Path, PathBuf},
};

/// Easy-instantiation of typical non-repository git configuration files with all configuration defaulting to typical values.
///
/// ### Limitations
///
/// `hostname` conditions work without a repository, but `gitdir` and `onbranch` lack repository context.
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
    /// Note that the file might [be empty][File::is_void()] in case no configuration file was found.
    pub fn from_globals() -> Result<File> {
        let home = gix_path::env::home_dir();
        Self::from_globals_with_includes(init::includes::Options::follow_without_conditional(home.as_deref()))
    }

    fn from_globals_with_includes(includes: init::includes::Options<'_>) -> Result<File> {
        let metas = [
            source::Kind::GitInstallation,
            source::Kind::System,
            source::Kind::Global,
        ]
        .iter()
        .flat_map(|kind| kind.sources())
        .filter_map(|source| {
            let path = source
                .storage_location(&mut gix_path::env::var)
                .and_then(|p| p.is_file().then_some(p));

            Metadata {
                path,
                source: *source,
                level: 0,
                trust: gix_sec::Trust::Full,
            }
            .into()
        });

        let options = init::Options {
            includes,
            ..Default::default()
        };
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
    /// canonical, absolute `current_dir` it is relative to. An absolute `dir` needs no `current_dir`.
    ///
    /// Includes will be resolved within limits as some information like the git installation directory is missing to interpolate
    /// paths with as well as git repository information like the branch name.
    pub fn from_git_dir(dir: PathBuf, current_dir: Option<&Path>) -> Result<File> {
        use gix_error::{OptionExt, ResultExt, message, validation};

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
        let source = Source::Local;
        let path = git_dir.join(
            source
                .storage_location(&mut gix_path::env::var)
                .expect("location available for local"),
        );
        let mut local = Self::from_path_no_includes(path, source)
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
                    ..Default::default()
                },
                init::includes::conditional::Context {
                    git_dir: Some(dir.as_path()),
                    current_dir,
                    branch_name: None,
                    hostname: Some(&init::includes::conditional::hostname),
                },
            ),
            ..Default::default()
        };

        let mut globals = Self::from_globals_with_includes(init::includes::Options::no_follow())
            .or_raise(|| message("Could not read global configuration"))?;
        globals
            .resolve_includes(options)
            .or_raise(|| message("Could not resolve includes in global configuration"))?;
        local
            .resolve_includes(options)
            .or_raise(|| message("Could not resolve includes in repository-local configuration"))?;

        globals.append(local)?;
        if let Some(mut worktree) = worktree {
            worktree
                .resolve_includes(options)
                .or_raise(|| message("Could not resolve includes in worktree configuration"))?;
            globals.append(worktree)?;
        }
        let environment =
            Self::from_environment_overrides().or_raise(|| message("Could not read environment configuration"))?;
        globals.append(environment)?;

        Ok(globals)
    }
}
