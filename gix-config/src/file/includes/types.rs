use crate::path::interpolate;

/// Options to handle includes, like `include.path` or `includeIf.<condition>.path`,
#[derive(Clone, Copy)]
pub struct Options<'a> {
    /// The maximum allowed length of the file include chain built by following nested resolve_includes where base level is depth = 0.
    pub max_depth: u8,
    /// When max depth is exceeded while following nested includes,
    /// return an error if true or silently stop following resolve_includes.
    ///
    /// Setting this value to false allows to read configuration with cycles,
    /// which otherwise always results in an error.
    pub err_on_max_depth_exceeded: bool,
    /// If true, default false, failing to interpolate paths will result in an error.
    ///
    /// This also applies to paths in conditional include patterns. If false, patterns with missing
    /// interpolation context or unknown users are matched unchanged, while such include paths are skipped.
    pub err_on_interpolation_failure: bool,
    /// If true, default true, configuration not originating from a path will cause errors when trying to resolve
    /// relative include paths (which would require the including configuration's path).
    pub err_on_missing_config_path: bool,
    /// Allow missing parent directories when resolving the Git directory for `gitdir` and `gitdir/i` conditions.
    /// Defaults to false. Enable this when loading configuration for a repository that has not been created yet.
    pub allow_missing_git_dir_parents: bool,
    /// When set, a `hasconfig` condition considers a value only if the filter accepts the source of the
    /// include directive and the source of that value, in that order.
    pub hasconfig_source_filter: Option<fn(crate::Source, crate::Source) -> bool>,
    /// Used during path interpolation, both for include paths before trying to read the file, and for
    /// paths used in conditional `gitdir` includes.
    pub interpolate: interpolate::Context<'a>,

    /// Additional context for conditional includes to work.
    pub conditional: conditional::Context<'a>,
}

impl<'a> Options<'a> {
    /// Provide options to never follow include directives at all.
    pub fn no_follow() -> Self {
        Options {
            max_depth: 0,
            err_on_max_depth_exceeded: false,
            err_on_interpolation_failure: false,
            err_on_missing_config_path: false,
            allow_missing_git_dir_parents: false,
            hasconfig_source_filter: None,
            interpolate: Default::default(),
            conditional: Default::default(),
        }
    }
    /// Provide options to follow includes like git does, provided the required `conditional` and `interpolate` contexts
    /// to support `gitdir`, `onbranch` and `hostname` based `includeIf` directives as well as standard `include.path` resolution.
    /// Note that the follow-mode is `git`-style, following at most 10 indirections while
    /// producing an error if the depth is exceeded.
    pub fn follow(interpolate: interpolate::Context<'a>, conditional: conditional::Context<'a>) -> Self {
        Options {
            max_depth: 10,
            err_on_max_depth_exceeded: true,
            err_on_interpolation_failure: false,
            err_on_missing_config_path: true,
            allow_missing_git_dir_parents: false,
            hasconfig_source_filter: None,
            interpolate,
            conditional,
        }
    }

    /// For use with `follow` type options, cause failure if an include path couldn't be interpolated or the depth limit is exceeded.
    pub fn strict(mut self) -> Self {
        self.err_on_interpolation_failure = true;
        self.err_on_max_depth_exceeded = true;
        self.err_on_missing_config_path = true;
        self
    }

    /// Like [`follow`][Options::follow()], but without repository context for `gitdir` and `onbranch` conditions.
    /// Uses the system hostname for `hostname` conditions and the default lookup for `~username/` paths.
    /// `home_dir` is required to resolve `~/` paths.
    /// Note that `%(prefix)` paths cannot be interpolated with this configuration, use [`follow()`][Options::follow()]
    /// instead for complete control.
    pub fn follow_without_conditional(home_dir: Option<&'a std::path::Path>) -> Self {
        Options {
            max_depth: 10,
            err_on_max_depth_exceeded: true,
            err_on_interpolation_failure: false,
            err_on_missing_config_path: true,
            allow_missing_git_dir_parents: false,
            hasconfig_source_filter: None,
            interpolate: interpolate::Context {
                git_install_dir: None,
                home_dir,
                home_for_user: Some(interpolate::home_for_user),
            },
            conditional: conditional::Context {
                hostname: Some(&conditional::hostname),
                ..Default::default()
            },
        }
    }

    /// Set the context used for interpolation when interpolating paths to include as well as the paths
    /// in `gitdir` conditional includes.
    pub fn interpolate_with(mut self, context: interpolate::Context<'a>) -> Self {
        self.interpolate = context;
        self
    }
}

impl Default for Options<'_> {
    fn default() -> Self {
        Self::no_follow()
    }
}

///
pub mod conditional {
    use bstr::BString;
    use gix_error::Result;

    /// Options to handle conditional includes like `includeIf.<condition>.path`.
    #[derive(Clone, Copy, Default)]
    pub struct Context<'a> {
        /// The location of the .git directory. If `None`, `gitdir` conditions cause an error.
        ///
        /// Used for conditional includes, e.g. `includeIf.gitdir:…` or `includeIf:gitdir/i…`.
        pub git_dir: Option<&'a std::path::Path>,
        /// The canonical working directory to use when `git_dir` is relative. Must be absolute.
        /// Not needed for an absolute `git_dir`.
        pub current_dir: Option<&'a std::path::Path>,
        /// The name of the branch that is currently checked out. If `None`, `onbranch` conditions cause an error.
        ///
        /// Used for conditional includes, e.g. `includeIf.onbranch:main.…`
        pub branch_name: Option<&'a gix_ref::FullNameRef>,
        /// Called at most once per include traversal, on the first `hostname` condition.
        /// Nested includes share the result. If unset or the callback fails, no `hostname` condition matches.
        /// Use [`hostname()`] to query the operating system like Git does.
        pub hostname: Option<&'a (dyn Fn() -> Result<BString> + Sync)>,
    }

    /// Obtain the system hostname, which may be short or fully qualified.
    /// Run `git var GIT_HOSTNAME` to see the hostname Git uses.
    /// Returns the OS error on lookup failure or [`gix_error::Class::Unsupported`] on unsupported platforms.
    pub fn hostname() -> Result<BString> {
        let mut hostname = [0; 256];
        super::super::read_hostname(&mut hostname)?;
        // A truncated hostname can be returned without a terminator.
        let end = hostname
            .iter()
            .position(|&byte| byte == 0)
            .unwrap_or(hostname.len() - 1);
        Ok(hostname[..end].into())
    }
}
