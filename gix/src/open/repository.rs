use gix_config::file::Metadata;
use gix_error::{ErrorExt, ResultExt, bail, message, not_found, validation};
use gix_object::bstr::ByteSlice;
use gix_parallel::OwnShared;
use gix_path::RelativePath;
use gix_sec::Trust;
use std::path::Path;
use std::{borrow::Cow, collections::BTreeMap, ffi::OsStr, path::PathBuf};

use super::{Options, RelatedRepositoryKind, RepositoryTrust, related_repository_skipped};
use crate::{
    Error, Repository, Result, ThreadSafeRepository,
    bstr::BString,
    config,
    config::{
        cache::{interpolate_context, util::ApplyLeniencyDefaultValue},
        tree::{Core, Key, Safe, gitoxide},
    },
    open::Permissions,
};

fn not_a_repository(source: Error, path: PathBuf) -> Error {
    source.and_raise(message!("\"{}\" does not appear to be a git repository", path.display()).not_found())
}

impl ThreadSafeRepository {
    /// Open a git repository at the given `path`, possibly expanding it to `path/.git` if `path` is a work tree dir.
    pub fn open(path: impl Into<PathBuf>) -> Result<Self> {
        Self::open_opts(path, Options::default())
    }

    /// Open a git repository at the given `path`, possibly expanding it to `path/.git` if `path` is a work tree dir, and use
    /// `options` for fine-grained control.
    /// Empty `core.worktree` values include their bytes as `input` [metadata](gix_error::Error::metadata()).
    ///
    /// By default, initial trust comes from ownership of the candidate path (`path` or `path/.git`) before resolving
    /// a possible gitfile. Ownership checks of the resolved Git directory, common directory, and existing worktree
    /// can lower this level. Use [`Options::with_trust()`] to set the initial level or
    /// [`Options::with_enforced_trust()`] to set the final level.
    /// Use [`crate::discover()`] if options such as permissions should also be selected according to ownership.
    ///
    /// Repository roots and the selected index are anchored to the opening directory without canonicalization.
    /// See [`crate::Repository::index_path()`] for override resolution.
    ///
    /// ### Differences to `git2::Repository::open_ext()`
    ///
    /// Whereas `open_ext()` is the jack-of-all-trades that can do anything depending on its options, `gix` will always differentiate
    /// between discovering git repositories by searching, and opening a well-known repository by work tree or `.git` repository.
    ///
    /// Note that opening a repository for implementing custom hooks is also handle specifically in
    /// [`open_with_environment_overrides()`][Self::open_with_environment_overrides()].
    pub fn open_opts(path: impl Into<PathBuf>, options: Options) -> Result<Self> {
        Self::open_opts_inner(path.into(), options, None)
    }

    pub(crate) fn open_opts_inner(
        path: PathBuf,
        mut options: Options,
        related: Option<(&Repository, RelatedRepositoryKind)>,
    ) -> Result<Self> {
        let _span = gix_trace::coarse!("ThreadSafeRepository::open()");
        let (path, kind) = {
            let looks_like_dot_git_dir = path.ends_with(gix_discover::DOT_GIT_DIR);
            let maybe_git_repo_path = if !options.open_path_as_is && !looks_like_dot_git_dir {
                Some(path.join(gix_discover::DOT_GIT_DIR))
            } else {
                None
            };
            match maybe_git_repo_path {
                Some(candidate) => match gix_discover::is_git(&candidate) {
                    Ok(kind) => (candidate, kind),
                    Err(_) => match gix_discover::is_git(&path) {
                        Ok(kind) => (path, kind),
                        Err(err) => return Err(not_a_repository(err, path)),
                    },
                },
                None => match gix_discover::is_git(&path) {
                    Ok(kind) => (path, kind),
                    Err(err) => {
                        return Err(not_a_repository(err, path));
                    }
                },
            }
        };

        // To be altered later based on `core.precomposeUnicode`.
        let cwd = match options.current_dir.take() {
            Some(cwd) => cwd,
            None => gix_fs::current_dir(false).or_error()?,
        };
        let candidate_trust = options
            .git_dir_trust
            .is_none()
            .then(|| gix_sec::Trust::from_path_ownership(&path))
            .transpose()
            .or_error()?;
        let (git_dir, worktree_dir) = gix_discover::repository::Path::from_dot_git_dir(path.clone(), kind, &cwd)
            .expect("we have sanitized path with is_git()")
            .into_repository_and_work_tree_directories();
        let worktree_dir = options
            .reload_worktree
            .take()
            .map(|path| path.to_path_buf())
            .or(worktree_dir);
        if let Some(candidate_trust) = candidate_trust {
            // A linked worktree identifies only the common Git directory. Check any effective checkout after core.bare.
            let checkout = match related {
                Some((_, RelatedRepositoryKind::MainRepository)) => None,
                _ => worktree_dir.as_deref(),
            };
            options = options.with_trust(gix_discover::repository::trust(
                &git_dir,
                checkout,
                &cwd,
                (&path, Some(candidate_trust)),
            )?);
        }
        options.current_dir = Some(cwd);
        if let Some((parent, kind)) = related {
            options = options
                .configure_related_open(parent, kind, &git_dir, worktree_dir.as_deref())?
                .continue_value()
                .ok_or_else(|| related_repository_skipped(&git_dir))?;
        }
        ThreadSafeRepository::open_from_paths(git_dir, worktree_dir, options, None)
    }

    /// Try to open a git repository in `fallback_directory` (can be worktree or `.git` directory) only if there is no override
    /// of the `gitdir` using git environment variables.
    ///
    /// Call `open_options_by_trust` with the ownership-derived trust level and corresponding opening defaults,
    /// as in [`Self::discover_opts()`]. Initial trust comes from the candidate path (`GIT_DIR` if set, otherwise
    /// `fallback_directory`) before resolving a possible gitfile. Ownership checks of the resolved Git directory,
    /// common directory, and inferred worktree can only lower that level, so a trusted target cannot upgrade an
    /// untrusted gitfile. An explicit trust setting returned by the callback is preserved. `GIT_WORK_TREE` is applied
    /// subject to the returned options during worktree selection, before the final worktree ownership check.
    ///
    /// Note that this will read various `GIT_*` environment variables to check for overrides, and is probably most useful when implementing
    /// custom hooks.
    /// Empty `core.worktree` values include their bytes as `input` [metadata](gix_error::Error::metadata()).
    // TODO: tests, with hooks, GIT_QUARANTINE for ref-log and transaction control (needs gix-sec support to remove write access in gix-ref)
    // TODO: The following vars should end up as overrides of the respective configuration values (see git-config).
    //       GIT_PROXY_SSL_CERT, GIT_PROXY_SSL_KEY, GIT_PROXY_SSL_CERT_PASSWORD_PROTECTED.
    //       GIT_PROXY_SSL_CAINFO, GIT_SSL_CIPHER_LIST, GIT_HTTP_MAX_REQUESTS, GIT_CURL_FTP_NO_EPSV,
    #[doc(alias = "open_from_env", alias = "git2")]
    pub fn open_with_environment_overrides(
        fallback_directory: impl Into<PathBuf>,
        open_options_by_trust: impl FnOnce(Options, Trust) -> Options,
    ) -> Result<Self> {
        Self::open_with_environment_and_options(fallback_directory, None, |trust| {
            Options::from_trust_callback(trust, open_options_by_trust)
        })
    }

    pub(crate) fn open_with_environment_and_options(
        fallback_directory: impl Into<PathBuf>,
        assumed_trust: Option<Trust>,
        open_options: impl FnOnce(Trust) -> Options,
    ) -> Result<Self> {
        let _span = gix_trace::coarse!("ThreadSafeRepository::open_with_environment_overrides()");
        let (path, path_kind): (PathBuf, _) = match std::env::var_os("GIT_DIR").map(PathBuf::from) {
            Some(git_dir) => gix_discover::is_git(&git_dir)
                .map_err(|err| not_a_repository(err, git_dir.clone()))
                .map(|kind| (git_dir, kind))?,
            None => {
                let fallback_directory = fallback_directory.into();
                gix_discover::is_git(&fallback_directory)
                    .map_err(|err| not_a_repository(err, fallback_directory.clone()))
                    .map(|kind| (fallback_directory, kind))?
            }
        };

        // To be altered later based on `core.precomposeUnicode`.
        let cwd = gix_fs::current_dir(false).or_error()?;
        let candidate_trust = assumed_trust
            .is_none()
            .then(|| Trust::from_path_ownership(&path))
            .transpose()
            .or_error()?;
        let (git_dir, worktree_dir) = gix_discover::repository::Path::from_dot_git_dir(path.clone(), path_kind, &cwd)
            .expect("we have sanitized path with is_git()")
            .into_repository_and_work_tree_directories();
        let git_dir_trust = match assumed_trust {
            Some(trust) => trust,
            None => gix_discover::repository::trust(&git_dir, worktree_dir.as_deref(), &cwd, (&path, candidate_trust))?,
        };
        let mut options = open_options(git_dir_trust);
        options.current_dir = Some(cwd);
        ThreadSafeRepository::open_from_paths(git_dir, worktree_dir, options, None)
    }

    /// Initialize a repository from already resolved repository paths, loading configuration and creating its stores.
    ///
    /// This is the shared initialization step for opening, discovery, initialization, and worktree proxies.
    /// Unlike [`Self::open_opts()`], it does not probe for `path/.git` or resolve a worktree's `.git` file, so a proxy
    /// can open its private Git directory even when the checkout is inaccessible.
    ///
    /// `git_dir` is the private Git directory, containing this repository's `HEAD` and default index. `worktree_dir` is an
    /// optional, inferred checkout directory; configuration and environment overrides may replace or suppress it.
    /// `options` controls configuration and store initialization. Callers must already have set `options.git_dir_trust`
    /// and captured the opening CWD in `options.current_dir`; `options.open_path_as_is` is reset here.
    /// Submodule callers may retain the inferred checkout despite `core.bare=true` using the internal,
    /// one-shot `options.retain_inferred_worktree_when_bare` policy. Its ownership is checked normally.
    ///
    /// `known_common_dir` is the already resolved directory containing shared configuration, objects, and references,
    /// not the raw contents of a `commondir` file or a path relative to `git_dir`. Worktree proxies supply their parent
    /// repository's common directory, anchored to the parent's captured CWD, to reuse that known relationship without
    /// rereading `git_dir/commondir`. With `None`, read that file and resolve its contents relative to `git_dir`; if the
    /// file is absent, `git_dir` also serves as the common directory.
    ///
    /// Anchor repository paths to `options.current_dir` before constructing either store.
    pub(crate) fn open_from_paths(
        mut git_dir: PathBuf,
        mut worktree_dir: Option<PathBuf>,
        mut options: Options,
        known_common_dir: Option<PathBuf>,
    ) -> Result<Self> {
        let _span = gix_trace::detail!("open_from_paths()");
        options.open_path_as_is = false;
        let retain_inferred_worktree_when_bare = std::mem::take(&mut options.retain_inferred_worktree_when_bare);
        let Options {
            git_dir_trust,
            configure_related_repository: _,
            ref config_overrides_by_trust,
            object_store_slots,
            filter_config_section,
            lossy_config,
            lenient_config,
            bail_if_untrusted,
            discovered_directly,
            open_path_as_is: _,
            retain_inferred_worktree_when_bare: _,
            permissions:
                Permissions {
                    ref env,
                    config,
                    attributes,
                },
            ref api_config_overrides,
            ref cli_config_overrides,
            ref git_installation_config_path,
            ref system_config_path,
            use_repository_local_environment,
            current_dir: _,
            reload_worktree: _,
            #[cfg(all(unix, feature = "credentials"))]
                credential_cache_daemon: _,
        } = options;
        let mut git_dir_trust = git_dir_trust.expect("trust must be determined by now");
        if bail_if_untrusted && matches!(git_dir_trust, RepositoryTrust::Enforced(Trust::Reduced)) {
            return Err(message!(
                "Full trust is required to open \"{}\", but reduced trust was enforced",
                git_dir.display()
            )
            .permission_denied_error());
        }

        let current_dir = options
            .current_dir
            .as_deref()
            .expect("BUG: current_dir must be set by caller");
        let mut original = crate::types::OriginalPaths {
            git_dir: anchor(&mut git_dir, current_dir)?,
            ..Default::default()
        };
        let inferred_spelling = worktree_dir
            .as_mut()
            .map(|path| anchor(path, current_dir))
            .transpose()?
            .flatten();
        let load_protected_config = |options: &Options| {
            crate::config(None, options).or_raise(|| message("Protected configuration could not be loaded"))
        };
        let mut protected_config = (discovered_directly && matches!(git_dir_trust, RepositoryTrust::Precomputed(_)))
            .then(|| load_protected_config(&options))
            .transpose()?;
        let disallowed_bare = match &protected_config {
            Some(config) => implicit_bare_disallowed(config, &git_dir)?,
            None => false,
        };
        if disallowed_bare {
            if bail_if_untrusted {
                return Err(message!(
                    "Cannot use bare repository '{}' with safe.bareRepository=explicit",
                    git_dir.display()
                )
                .permission_denied_error());
            }
            git_dir_trust = RepositoryTrust::Precomputed(Trust::Reduced);
        }

        let mut common_dir = match known_common_dir {
            Some(common_dir) => Some(common_dir),
            None => gix_discover::path::from_plain_file(git_dir.join("commondir").as_ref())
                .transpose()
                .or_error()?
                .map(|cd| {
                    if let Some(relative) = original.git_dir.as_deref().filter(|_| cd.is_relative()) {
                        original.common_dir = Some(relative.join(&cd).into());
                    }
                    git_dir.join(cd)
                }),
        };
        if let Some(path) = common_dir.as_mut().filter(|path| path.is_relative()) {
            original.common_dir = anchor(path, current_dir)?;
        }
        let mut filter_config_section = filter_config_section.unwrap_or(config::section::is_trusted);
        let repo_config = config::cache::StageOne::new(
            common_dir.as_deref().unwrap_or(&git_dir),
            git_dir.as_ref(),
            git_dir_trust.level(),
            lossy_config,
            lenient_config,
        )
        .or_raise(|| message("Repository configuration could not be loaded"))?;

        if repo_config.precompose_unicode {
            git_dir = gix_utils::str::precompose_path(git_dir.into()).into_owned();
            if let Some(common_dir) = common_dir.as_mut()
                && let Cow::Owned(precomposed) = gix_utils::str::precompose_path((&*common_dir).into())
            {
                *common_dir = precomposed;
            }
            if let Some(worktree_dir) = worktree_dir.as_mut()
                && let Cow::Owned(precomposed) = gix_utils::str::precompose_path((&*worktree_dir).into())
            {
                *worktree_dir = precomposed;
            }
        }
        let common_dir_ref = common_dir.as_deref().unwrap_or(&git_dir);

        if repo_config.precompose_unicode
            && let Some(current_dir) = options.current_dir.as_mut()
            && let Cow::Owned(precomposed) = gix_utils::str::precompose_path((&*current_dir).into())
        {
            *current_dir = precomposed;
        }
        let current_dir = options
            .current_dir
            .as_deref()
            .expect("BUG: current_dir must be set by caller");

        let (mut refs, is_linked_worktree) = {
            let reflog = repo_config.reflog.unwrap_or(gix_ref::store::WriteReflog::Disable);
            let object_hash = repo_config.object_hash;
            let ref_store_init_opts = gix_ref::store::init::Options {
                write_reflog: reflog,
                precompose_unicode: repo_config.precompose_unicode,
                prohibit_windows_device_names: cfg!(windows),
            };
            // `commondir` (or the equivalent path supplied by a worktree proxy) identifies a private
            // Git directory backed by a shared store, regardless of how its parent directory is spelled.
            match &common_dir {
                Some(common_dir) => (
                    crate::RefStore::for_linked_worktree_opts(
                        git_dir.to_owned(),
                        common_dir.into(),
                        object_hash,
                        ref_store_init_opts,
                    ),
                    true,
                ),
                None => (
                    crate::RefStore::at_opts(git_dir.to_owned(), object_hash, ref_store_init_opts),
                    false,
                ),
            }
        };
        let head = refs.find("HEAD").ok();
        let git_install_dir = crate::path::install_dir().ok();
        let home = gix_path::env::home_dir().and_then(|home| env.home.check_opt(home));

        let mut resolved = repo_config
            .resolve(
                gix_config::file::includes::conditional::Context {
                    git_dir: Some(&git_dir),
                    current_dir: Some(current_dir),
                    branch_name: head.as_ref().and_then(|head| head.target.try_name()),
                    hostname: Some(&gix_config::file::includes::conditional::hostname),
                },
                git_install_dir.as_deref(),
                home.as_deref(),
                git_installation_config_path.as_deref(),
                system_config_path.as_deref(),
                *env,
                config,
                lenient_config,
                api_config_overrides,
                cli_config_overrides,
                use_repository_local_environment,
            )
            .or_raise(|| message("Repository configuration could not be loaded"))?;
        // Protected policy has no repository context. Without protected conditional includes, both loads agree.
        if protected_config.is_none()
            && config.includes
            && matches!(git_dir_trust, RepositoryTrust::Precomputed(_))
            && resolved
                .file
                .sections_by_name_and_filter("includeIf", Safe::directory_filter)
                .is_some_and(|mut sections| sections.next().is_some())
        {
            protected_config = Some(load_protected_config(&options)?);
        }
        let safety_config = protected_config.as_ref().unwrap_or(&resolved.file);
        let safe_dirs = match git_dir_trust {
            RepositoryTrust::Enforced(_) => Vec::new(),
            RepositoryTrust::Precomputed(_) => safety_config
                .strings_filter(Safe::DIRECTORY, Safe::directory_filter)
                .unwrap_or_default(),
        };
        let check_safe_directory = |path: &Path| {
            check_safe_directories(
                path,
                git_install_dir.as_deref(),
                current_dir,
                home.as_deref(),
                &safe_dirs,
            )
        };
        let is_safe = |path: &Path| !safe_dirs.is_empty() && check_safe_directory(path).is_ok();
        if !disallowed_bare
            && let RepositoryTrust::Precomputed(trust @ Trust::Reduced) = &mut git_dir_trust
            && (bail_if_untrusted || !safe_dirs.is_empty())
        {
            // Only a permitted GIT_WORK_TREE can override the inferred checkout before local config is trusted.
            let checkout = resolved.file.string_filter(Core::WORKTREE, |section| {
                section.source == gix_config::Source::EnvOverride && filter_config_section(section)
            });
            let checkout = checkout
                .map(|path| gix_path::normalize_saturating(gix_path::from_bstr(path)?, current_dir))
                .transpose()?;
            match check_safe_directory(checkout.as_deref().or(worktree_dir.as_deref()).unwrap_or(&git_dir)) {
                Ok(()) => *trust = Trust::Full,
                Err(err) if bail_if_untrusted => return Err(err),
                Err(_) => {}
            }
            update_repository_section_trust(&mut resolved.file, *trust, is_safe);
        }

        options.reload_worktree = worktree_dir
            .as_deref()
            .filter(|path| {
                !(is_linked_worktree || git_dir.ends_with(gix_discover::DOT_GIT_DIR) && git_dir.parent() == Some(*path))
            })
            .map(Into::into);
        let inferred_worktree_dir = worktree_dir;
        let worktree_dir = loop {
            let mut spelling = inferred_spelling.clone();
            let mut worktree_dir = inferred_worktree_dir.clone();
            let mut is_bare = resolved.is_bare;
            // Git's precedence is: GIT_WORK_TREE, core.bare, core.worktree, inferred worktree.
            let configured_worktree = resolved
                .file
                .raw_value_with_section_filter(Core::WORKTREE, |section| {
                    is_eligible_worktree_config_section(section, &git_dir, current_dir, &mut filter_config_section)
                })
                .ok()
                .map(|(value, section)| (value, section.meta().source));
            let worktree_from_environment = configured_worktree
                .as_ref()
                .is_some_and(|(_, source)| *source == gix_config::Source::EnvOverride);
            let may_use_configured_worktree = is_bare == Some(false) || worktree_from_environment;

            if let Some((worktree, source)) = configured_worktree.filter(|_| may_use_configured_worktree) {
                if worktree.is_empty() {
                    return Err(not_found("path is missing").and_raise(
                        validation("The path at the 'core.worktree' configuration could not be interpolated")
                            .with_input(worktree),
                    ));
                }
                // Git treats core.worktree as a literal path, without tilde or prefix interpolation.
                let worktree = gix_path::from_bstr(worktree.as_bstr())?.into_owned();
                let relative_to_git_dir = worktree.is_relative() && original.git_dir.is_some();
                let worktree = match source {
                    gix_config::Source::Env
                    | gix_config::Source::Cli
                    | gix_config::Source::Api
                    | gix_config::Source::EnvOverride => worktree,
                    _ => worktree_dir_from_repository_config(&git_dir, worktree, current_dir, refs.precompose_unicode),
                };
                let relative_checkout = relative_to_git_dir && worktree.starts_with(&git_dir);
                spelling = worktree.is_relative().then(|| worktree.as_path().into());
                worktree_dir = if worktree_from_environment {
                    Some(gix_path::normalize_saturating(worktree.into(), current_dir)?.into_owned())
                } else {
                    gix_path::normalize(worktree.into(), current_dir).map(Cow::into_owned)
                };
                if let Some(path) = worktree_dir.as_mut().filter(|path| path.is_relative()) {
                    *path = absolute_path(path, current_dir)?;
                }
                // A relative core.worktree is based at the Git directory. Display its resolved
                // checkout relative to the caller, not the unqualified configuration value.
                if relative_checkout && let Some(path) = &worktree_dir {
                    spelling = Some(gix_path::relativize_with_prefix(path, current_dir).as_ref().into());
                }
                #[allow(unused_variables, reason = "Used when tracing is enabled at compile time.")]
                if let Some(worktree_path) = worktree_dir.as_deref().filter(|wtd| !wtd.is_dir()) {
                    gix_trace::warn!(
                        "The configured worktree path \"{}\" is not a directory or doesn't exist - `core.worktree` may be misleading",
                        worktree_path.display()
                    );
                }
                if worktree_from_environment {
                    is_bare = Some(false);
                }
            } else if !lenient_config
                && is_bare == Some(false)
                && resolved
                    .file
                    .boolean_filter(Core::WORKTREE, |section| {
                        is_eligible_worktree_config_section(section, &git_dir, current_dir, &mut filter_config_section)
                    })
                    .or_raise(|| config::key::error(&Core::WORKTREE, "Invalid configuration value"))?
                    .is_some()
            {
                bail!(config::key::error(&Core::WORKTREE, "Invalid configuration value"));
            }

            // Without an explicit path, a non-bare `.git` directory implies its parent as worktree.
            if worktree_dir.is_none()
                && is_bare == Some(false)
                && refs.git_dir().file_name() == Some(OsStr::new(gix_discover::DOT_GIT_DIR))
            {
                worktree_dir = Some(git_dir.parent().expect("parent is always available").to_owned());
            }
            if is_bare == Some(true) && !is_linked_worktree {
                // Linked worktrees may inherit core.bare=true from their common repository.
                // Other checkouts are suppressed unless the caller is opening a submodule checkout.
                if retain_inferred_worktree_when_bare {
                    // Preserve the submodule checkout before checking its ownership, not after initialization.
                    if let Some(worktree) = worktree_dir.as_ref() {
                        _ = std::fs::read_dir(worktree).or_error()?;
                    }
                } else {
                    worktree_dir = None;
                }
            }

            // A configured checkout can differ from the one used to determine initial trust.
            if let RepositoryTrust::Precomputed(trust @ Trust::Full) = &mut git_dir_trust
                && let Some(worktree) = worktree_dir.as_deref()
                && !gix_sec::identity::is_path_owned_by_current_user(worktree).unwrap_or(false)
                && let Err(err) = check_safe_directory(worktree)
            {
                if bail_if_untrusted {
                    return Err(err);
                }
                *trust = Trust::Reduced;
                update_repository_section_trust(&mut resolved.file, Trust::Reduced, is_safe);
                // Consult core.worktree again with the final section trust.
                continue;
            }
            if worktree_dir.is_some() {
                original.work_tree = spelling;
            }
            resolved.is_bare = is_bare;
            break worktree_dir;
        };

        let trust = git_dir_trust.level();
        if let Some(configure) = config_overrides_by_trust {
            let overrides = configure(trust, &resolved.file)
                .or_raise(|| message("Could not compute repository trust configuration overrides"))?;
            if !overrides.is_empty() {
                config::overrides::append(&mut resolved.file, &overrides, gix_config::Source::Api, |_| {
                    Some("Applied by the repository opening trust policy".into())
                })
                .or_raise(|| message("Could not apply repository trust configuration overrides"))?;
            }
        } else if trust == Trust::Reduced {
            super::options::apply_reduced_trust_config(&mut resolved.file, filter_config_section, lenient_config)
                .or_raise(|| message("Could not apply default repository trust configuration overrides"))?;
        }

        let config = config::Cache::from_resolved(resolved, filter_config_section, *env, attributes, lenient_config)
            .or_raise(|| message("Repository configuration could not be loaded"))?;
        let use_on_windows = cfg!(windows);
        refs.prohibit_windows_device_names = gitoxide::Core::PROTECT_WINDOWS
            .enrich_error(
                config
                    .resolved
                    .boolean_filter(gitoxide::Core::PROTECT_WINDOWS, filter_config_section),
            )
            .with_lenient_default_value(lenient_config, Some(use_on_windows))?
            .unwrap_or(use_on_windows);

        let index_path = match config
            .resolved
            .raw_value_with_section_filter(gitoxide::Core::INDEX_FILE, filter_config_section)
            .ok()
        {
            Some((value, section)) => {
                gitoxide::Core::INDEX_FILE.validate(value.as_bstr())?;
                let path = gix_path::from_bstr(value)?;
                match section.meta().source {
                    gix_config::Source::EnvOverride => path.into_owned(),
                    _ => git_dir.join(path),
                }
            }
            None => git_dir.join("index"),
        };
        let index_path = absolute_path(&index_path, current_dir)?;

        refs.write_reflog = config::cache::util::reflog_or_default(config.reflog, worktree_dir.is_some());
        refs.shared_repository_permissions = config.shared_repository_permissions;
        refs.sync_method = config.fsync.method_for(config::fsync::Components::REFERENCE);
        refs.namespace.clone_from(&config.refs_namespace);
        let prefix = replacement_objects_refs_prefix(&config.resolved, lenient_config, filter_config_section)?;

        let replacements = match prefix {
            Some(prefix) => {
                let prefix: &RelativePath = prefix.as_bstr().try_into()?;

                Some(prefix).and_then(|prefix| {
                    let _span = gix_trace::detail!("find replacement objects");
                    let platform = refs.iter().ok()?;
                    let iter = platform.prefixed(prefix).ok()?;
                    let replacements = iter
                        .filter_map(std::result::Result::ok)
                        .filter_map(|r: gix_ref::Reference| {
                            let target = r.target.try_id()?.to_owned();
                            let source =
                                gix_hash::ObjectId::from_hex(r.name.as_bstr().strip_prefix(prefix.as_ref())?).ok()?;
                            Some((source, target))
                        })
                        .collect::<Vec<_>>();
                    Some(replacements)
                })
            }
            None => None,
        };
        let replacements = replacements.unwrap_or_default();
        let decode_limits =
            gitoxide::Objects::decode_limits(&config.resolved, trust, filter_config_section, lenient_config)?;
        let sync_method = config.fsync.method_for(config::fsync::Components::LOOSE_OBJECT);
        options.git_dir_trust = Some(git_dir_trust);

        Ok(ThreadSafeRepository {
            #[allow(clippy::needless_update, reason = "test-support adds a feature-gated field")]
            objects: OwnShared::new(
                gix_odb::Store::at_opts(
                    common_dir_ref.join("objects"),
                    config.object_hash,
                    &mut replacements.into_iter(),
                    gix_odb::store::init::Options {
                        slots: object_store_slots,
                        use_multi_pack_index: config.use_multi_pack_index,
                        loose_compression: config.loose_compression,
                        shared_repository_permissions: config.shared_repository_permissions,
                        sync_method,
                        decode_limits,
                        current_dir: current_dir.to_owned().into(),
                        ..Default::default()
                    },
                )
                .or_error()?
                .with_refresh(config.object_refresh_mode),
            ),
            common_dir,
            refs,
            work_tree: worktree_dir,
            original,
            index_path,
            config,
            // used when spawning new repositories off this one when following worktrees
            linked_worktree_options: options,
            #[cfg(feature = "index")]
            index: gix_fs::SharedFileSnapshotMut::new().into(),
            shallow_commits: gix_fs::SharedFileSnapshotMut::new().into(),
            #[cfg(feature = "attributes")]
            modules: gix_fs::SharedFileSnapshotMut::new().into(),
        })
    }
}

fn implicit_bare_disallowed(config: &gix_config::File, git_dir: &Path) -> Result<bool> {
    let mut explicit = false;
    for value in config
        .strings_filter(Safe::BARE_REPOSITORY, Safe::directory_filter)
        .unwrap_or_default()
    {
        Safe::BARE_REPOSITORY.validate(value.as_bstr())?;
        explicit = value == "explicit";
    }
    if !explicit {
        // TODO(git3): change default to `true`
        return Ok(false);
    }
    // Git exempts .git itself and private directories under .git/{modules,worktrees}.
    // Like Git's getcwd(), use the stored case on case-insensitive filesystems.
    let path = gix_path::canonicalize(git_dir).or_error()?;
    Ok(!path.ends_with(gix_discover::DOT_GIT_DIR)
        && !path
            .ancestors()
            .skip(1)
            .any(|ancestor| ancestor.ends_with(".git/modules") || ancestor.ends_with(".git/worktrees")))
}

/// Apply the current repository `trust` to the resolved config's file metadata and repository-local sections.
///
/// Under reduced repository trust, a section still receives full trust if `is_safe` approves its source
/// file through protected configuration. Sections from non-repository sources keep their existing trust.
fn update_repository_section_trust(config: &mut gix_config::File, trust: Trust, is_safe: impl Fn(&Path) -> bool) {
    if config.meta().trust != trust {
        config.set_meta(config.meta().clone().with(trust));
    }
    let section_ids: Vec<_> = config.section_ids().collect();
    let mut safe_by_path = BTreeMap::new();
    for id in section_ids {
        let Some(mut section) = config.section_mut_by_id(id) else {
            continue;
        };
        let meta = section.meta();
        if meta.source.kind() != gix_config::source::Kind::Repository {
            continue;
        }
        let section_trust = if trust == Trust::Full
            || meta
                .path
                .as_deref()
                .is_some_and(|path| *safe_by_path.entry(path.to_owned()).or_insert_with(|| is_safe(path)))
        {
            Trust::Full
        } else {
            Trust::Reduced
        };
        if meta.trust != section_trust {
            section.set_trust(section_trust);
        }
    }
}

/// Anchor a relative `path` in place at `current_dir`, returning its spelling for display.
pub(crate) fn anchor(path: &mut PathBuf, current_dir: &Path) -> Result<Option<OwnShared<Path>>> {
    if path.is_absolute() {
        return Ok(None);
    }
    let absolute = absolute_path(path, current_dir)?;
    Ok(Some(std::mem::replace(path, absolute).into()))
}

/// Anchor `path` lexically to the captured `current_dir`, without requiring it to exist.
fn absolute_path(path: &Path, current_dir: &Path) -> Result<PathBuf> {
    let absolute = current_dir.join(path);
    if !absolute.is_absolute() {
        bail!(validation(format!(
            "Cannot make path '{}' absolute using captured directory '{}'",
            path.display(),
            current_dir.display()
        )));
    }
    Ok(absolute)
}

/// Return whether `section` may provide `core.worktree` while opening `git_dir`.
///
/// The section must pass the caller's trust filter. `GIT_WORK_TREE` has no configuration-file
/// path and is accepted directly; all other values must come from within this repository to keep
/// a parent repository's `core.worktree` from leaking into submodules.
fn is_eligible_worktree_config_section(
    section: &Metadata,
    git_dir: &Path,
    current_dir: &Path,
    filter_config_section: &mut fn(&Metadata) -> bool,
) -> bool {
    if !filter_config_section(section) {
        return false;
    }
    if section.source == gix_config::Source::EnvOverride {
        return true;
    }
    // Compare normalized paths without changing symlink-sensitive filesystem path spelling.
    let Some(git_dir) = gix_path::normalize(git_dir.into(), current_dir) else {
        return false;
    };
    section
        .path
        .as_deref()
        .and_then(|path| gix_path::normalize(current_dir.join(path).into(), current_dir))
        .is_some_and(|config_path| config_path.starts_with(git_dir))
}

/// Return the worktree directory implied by the `core.worktree` value `wt_path` from repository-owned
/// configuration, resolved against `git_dir`.
///
/// Git resolves symlinks in the `.git` directory before interpreting relative worktree paths, which matters
/// when the `.git` directory itself is reached through a symlink: traversing `..` from the symlink and from
/// its target yields different directories. When both ways of resolving `wt_path` denote the same directory
/// on disk, however - for instance if only an ancestor of the repository is a symlink, like the temporary
/// directory on macOS - prefer the symlink-preserving path so all paths of the opened repository remain
/// consistent with the path the repository was opened with.
/// On Windows, drive-less rooted paths use the drive of `current_dir`.
/// Apply `precompose_unicode` when comparing resolved paths with `git_dir`.
fn worktree_dir_from_repository_config(
    git_dir: &Path,
    wt_path: PathBuf,
    current_dir: &Path,
    precompose_unicode: bool,
) -> PathBuf {
    let options = || gix_path::realpath::Options::default().with_precompose_unicode(precompose_unicode);
    if wt_path.is_absolute() {
        return wt_path;
    }
    if wt_path.has_root() {
        return current_dir.join(wt_path);
    }
    let logical_git_dir = gix_path::normalize(git_dir.into(), current_dir);
    let symlink_preserving = git_dir.join(&wt_path);
    let real_git_dir = match (options().resolve(git_dir), logical_git_dir) {
        (Ok(real_git_dir), Some(logical_git_dir)) if real_git_dir != logical_git_dir => real_git_dir,
        // There is no symlink to account for - keep existing paths stable.
        _ => return symlink_preserving,
    };
    let resolved = real_git_dir.join(&wt_path);
    let denotes_same_directory = gix_path::normalize(Cow::Borrowed(symlink_preserving.as_path()), current_dir)
        .and_then(|normalized| options().resolve(normalized).ok())
        .zip(options().resolve(&resolved).ok())
        .is_some_and(|(symlink_preserving, resolved)| symlink_preserving == resolved);
    if denotes_same_directory {
        symlink_preserving
    } else {
        resolved
    }
}

#[cfg(all(test, windows))]
#[test]
fn rooted_core_worktree_uses_the_current_drive() -> gix_error::TestResult {
    assert_eq!(
        worktree_dir_from_repository_config(
            Path::new(r"D:\repo\.git"),
            PathBuf::from(r"\checkout"),
            Path::new(r"C:\cwd"),
            false,
        ),
        Path::new(r"C:\checkout"),
        "a drive-less rooted worktree is resolved from the current drive"
    );
    Ok(())
}

fn replacement_objects_refs_prefix(
    config: &gix_config::File,
    lenient: bool,
    filter_config_section: fn(&gix_config::file::Metadata) -> bool,
) -> Result<Option<BString>> {
    let is_enabled = config::shared::is_replace_refs_enabled(config, lenient, filter_config_section)?.unwrap_or(true);

    if !is_enabled {
        return Ok(None);
    }

    let ref_base = {
        let key = "gitoxide.objects.replaceRefBase";
        debug_assert_eq!(gitoxide::Objects::REPLACE_REF_BASE.logical_name(), key);
        config
            .string_filter(key, filter_config_section)
            .unwrap_or_else(|| gitoxide::Objects::REPLACE_REF_BASE.default_value_or_panic().into())
    };
    Ok(Some(ref_base))
}

fn check_safe_directories(
    path_to_test: &std::path::Path,
    git_install_dir: Option<&std::path::Path>,
    current_dir: &std::path::Path,
    home: Option<&std::path::Path>,
    safe_dirs: &[BString],
) -> Result<()> {
    let mut is_safe = false;
    let path_to_test = gix_path::realpath::Options::strict()
        .resolve_relative(path_to_test, current_dir)
        .or_raise(|| {
            message!("Could not resolve '{}' for safe.directory", path_to_test.display()).permission_denied()
        })?;
    let path_to_test = gix_path::strip_verbatim_prefix_on_windows(&path_to_test);
    for safe_dir in safe_dirs {
        let safe_dir = safe_dir.as_bstr();
        if safe_dir == "*" {
            is_safe = true;
            continue;
        }
        if safe_dir.is_empty() {
            is_safe = false;
            continue;
        }
        if !is_safe {
            let mut safe_dir =
                match gix_config::Path::from(safe_dir).interpolate(interpolate_context(git_install_dir, home)) {
                    Ok(path) => path,
                    Err(_) => gix_path::from_bstr(safe_dir)?.into_owned(),
                };
            if !safe_dir.is_absolute() && safe_dir.as_os_str() != "." {
                gix_trace::warn!(
                    "safe.directory \"{safe_dir}\" not absolute",
                    safe_dir = safe_dir.display()
                );
                continue;
            }
            // The wildcard is a pattern component and Windows rejects it in filesystem paths.
            let wildcard = safe_dir.ends_with("*");
            if wildcard {
                safe_dir.pop();
            }
            let Ok(safe_dir) = gix_path::realpath::Options::strict().resolve_relative(safe_dir, current_dir) else {
                continue;
            };
            let safe_dir = gix_path::strip_verbatim_prefix_on_windows(&safe_dir);
            if wildcard {
                if path_to_test
                    .strip_prefix(safe_dir)
                    .is_ok_and(|relative| !relative.as_os_str().is_empty())
                {
                    is_safe = true;
                }
            } else if safe_dir == path_to_test {
                is_safe = true;
            }
        }
    }
    if is_safe {
        Ok(())
    } else {
        Err(message!(
            "The git directory at \"{}\" is considered unsafe as it's not owned by the current user.",
            path_to_test.display()
        )
        .permission_denied_error())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn wildcard_requires_a_resolvable_candidate() -> gix_testtools::TestResult {
        let cwd = gix_testtools::scripted_fixture_read_only("make_repository_trust.sh")?;
        let err = super::check_safe_directories("absent/repo".as_ref(), None, &cwd, None, &["*".into()])
            .expect_err("even a wildcard requires the repository parent to resolve");
        assert!(err.is_permission_denied(), "unresolved candidates are unsafe: {err:?}");
        Ok(())
    }
}
