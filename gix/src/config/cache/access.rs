use std::{path::PathBuf, time::Duration};

use gix_config::file::SectionFilter;
#[cfg(any(feature = "blob-diff", feature = "excludes", feature = "attributes"))]
use gix_error::ResultExt;
use gix_lock::acquire::Fail;

use crate::{
    Result, config,
    config::{
        Cache,
        cache::util::{ApplyLeniency, ApplyLeniencyDefaultValue},
        tree::{Core, Key},
    },
    remote,
    repository::identity,
};

/// Access
impl Cache {
    #[cfg(feature = "blob-diff")]
    pub(crate) fn diff_algorithm(&self) -> Result<gix_diff::blob::Algorithm> {
        use crate::config::{cache::util::ApplyLeniencyDefault, diff::algorithm::Error, tree::Diff};
        self.diff_algorithm
            .get_or_try_init(|| {
                let name = self
                    .resolved
                    .string(Diff::ALGORITHM)
                    .unwrap_or_else(|| Diff::ALGORITHM.default_value_or_panic().into());
                config::tree::Diff::ALGORITHM
                    .try_into_algorithm(name)
                    .or_else(|err| match err.downcast_any_ref::<Error>() {
                        Some(Error::Unimplemented { .. }) if self.lenient_config => {
                            Ok(gix_diff::blob::Algorithm::Histogram)
                        }
                        _ => Err(err),
                    })
                    .with_lenient_default(self.lenient_config)
            })
            .copied()
    }

    #[cfg(feature = "blob-diff")]
    pub(crate) fn diff_drivers(&self) -> Result<Vec<gix_diff::blob::Driver>> {
        use crate::config::cache::util::ApplyLeniencyDefault;
        let mut out = Vec::<gix_diff::blob::Driver>::new();
        for section in self
            .resolved
            .sections_by_name("diff")
            .into_iter()
            .flatten()
            .filter(|s| (self.filter_config_section)(s.meta()))
        {
            let Some(name) = section.header().subsection_name().filter(|n| !n.is_empty()) else {
                continue;
            };

            let driver = match out.iter_mut().find(|d| d.name == name) {
                Some(existing) => existing,
                None => {
                    out.push(gix_diff::blob::Driver {
                        name: name.into(),
                        ..Default::default()
                    });
                    out.last_mut().expect("just pushed")
                }
            };

            // Both keys set the same property, so their relative position matters.
            if let Some(key) = section
                .value_names()
                .filter(|key| key.eq_ignore_ascii_case("funcname") || key.eq_ignore_ascii_case("xfuncname"))
                .last()
            {
                let pattern = section.value(&key).ok_or_else(|| {
                    gix_error::message!("Missing value for 'diff.{}.{key}'", driver.name).validation_error()
                })?;
                driver.hunk_header = Some(gix_diff::blob::hunk_header::Definition {
                    pattern,
                    options: gix_diff::blob::hunk_header::Options {
                        syntax: if key.eq_ignore_ascii_case("xfuncname") {
                            gix_diff::blob::hunk_header::Syntax::Extended
                        } else {
                            gix_diff::blob::hunk_header::Syntax::Basic
                        },
                        case_insensitive: false,
                    },
                });
            }
            if let Some(binary) = section.value_implicit("binary") {
                driver.is_binary = config::tree::Diff::DRIVER_BINARY
                    .try_into_binary(binary)
                    .with_leniency(self.lenient_config)
                    .or_raise(|| gix_error::message!("Failed to parse value of 'diff.{}.binary'", driver.name))?;
            }
            if let Some(command) = section.value(config::tree::Diff::DRIVER_COMMAND.name) {
                driver.command = command.into();
            }
            if let Some(textconv) = section.value(config::tree::Diff::DRIVER_TEXTCONV.name) {
                driver.binary_to_text_command = textconv.into();
            }
            if let Some(algorithm) = section.value("algorithm") {
                driver.algorithm = config::tree::Diff::DRIVER_ALGORITHM
                    .try_into_algorithm(algorithm)
                    .or_else(|err| match err.downcast_any_ref::<config::diff::algorithm::Error>() {
                        Some(config::diff::algorithm::Error::Unimplemented { .. }) if self.lenient_config => {
                            Ok(gix_diff::blob::Algorithm::Histogram)
                        }
                        _ => Err(err),
                    })
                    .with_lenient_default(self.lenient_config)
                    .or_raise(|| gix_error::message!("Failed to parse value of 'diff.{}.algorithm'", driver.name))?
                    .into();
            }
        }
        Ok(out)
    }

    #[cfg(feature = "merge")]
    pub(crate) fn merge_drivers(&self) -> Result<Vec<gix_merge::blob::Driver>> {
        let mut out = Vec::<gix_merge::blob::Driver>::new();
        for section in self
            .resolved
            .sections_by_name("merge")
            .into_iter()
            .flatten()
            .filter(|s| (self.filter_config_section)(s.meta()))
        {
            let Some(name) = section.header().subsection_name().filter(|n| !n.is_empty()) else {
                continue;
            };

            let driver = match out.iter_mut().find(|d| d.name == name) {
                Some(existing) => existing,
                None => {
                    out.push(gix_merge::blob::Driver {
                        name: name.into(),
                        display_name: name.into(),
                        ..Default::default()
                    });
                    out.last_mut().expect("just pushed")
                }
            };

            if let Some(command) = section.value(config::tree::Merge::DRIVER_COMMAND.name) {
                driver.command = command;
            }
            if let Some(recursive_name) = section.value(config::tree::Merge::DRIVER_RECURSIVE.name) {
                driver.recursive = Some(recursive_name);
            }
        }
        Ok(out)
    }

    #[cfg(feature = "blob-diff")]
    pub(crate) fn diff_pipeline_options(&self) -> Result<gix_diff::blob::pipeline::Options> {
        Ok(gix_diff::blob::pipeline::Options {
            large_file_threshold_bytes: self.big_file_threshold()?,
            fs: self.fs_capabilities(None)?,
        })
    }

    #[cfg(feature = "blob-diff")]
    pub(crate) fn diff_renames(&self) -> Result<(Option<gix_diff::Rewrites>, bool)> {
        self.diff_renames
            .get_or_try_init(|| crate::diff::new_rewrites(&self.resolved, self.lenient_config))
            .copied()
    }

    pub(crate) fn big_file_threshold(&self) -> Result<u64> {
        Ok(Core::BIG_FILE_THRESHOLD
            .try_into_u64(self.resolved.integer("core.bigFileThreshold"))
            .with_leniency(self.lenient_config)?
            .unwrap_or(512 * 1024 * 1024))
    }

    /// Returns a user agent for use with servers.
    #[cfg(any(feature = "async-network-client", feature = "blocking-network-client"))]
    pub(crate) fn user_agent_tuple(&self) -> (&'static str, Option<String>) {
        use config::tree::Gitoxide;
        let agent = self
            .user_agent
            .get_or_init(|| {
                self.resolved
                    .string(Gitoxide::USER_AGENT)
                    .map_or_else(|| crate::env::agent().into(), |s| s.to_string())
            })
            .to_owned();
        ("agent", Some(gix_protocol::agent(agent)))
    }

    /// Return `true` if packet-tracing is enabled. Lenient and defaults to `false`.
    #[cfg(any(feature = "async-network-client", feature = "blocking-network-client"))]
    pub(crate) fn trace_packet(&self) -> bool {
        use config::tree::Gitoxide;
        self.resolved
            .boolean(Gitoxide::TRACE_PACKET)
            .ok()
            .flatten()
            .unwrap_or_default()
    }

    pub(crate) fn personas(&self) -> &identity::Personas {
        self.personas
            .get_or_init(|| identity::Personas::from_config_and_env(&self.resolved, self.filter_config_section))
    }

    pub(crate) fn url_rewrite(&self) -> &remote::url::Rewrite {
        self.url_rewrite
            .get_or_init(|| remote::url::Rewrite::from_config(&self.resolved, self.filter_config_section))
    }

    #[cfg(any(feature = "blocking-network-client", feature = "async-network-client"))]
    pub(crate) fn url_scheme(&self) -> Result<&remote::url::SchemePermission> {
        self.url_scheme
            .get_or_try_init(|| remote::url::SchemePermission::from_config(&self.resolved, self.filter_config_section))
    }

    pub(crate) fn may_use_commit_graph(&self) -> Result<bool> {
        const DEFAULT: bool = true;
        Ok(Core::COMMIT_GRAPH
            .enrich_error(self.resolved.boolean("core.commitGraph"))
            .with_lenient_default_value(self.lenient_config, Some(DEFAULT))?
            .unwrap_or(DEFAULT))
    }

    #[cfg(feature = "command")]
    pub(crate) fn may_sign_commits(&self) -> Result<bool> {
        use crate::config::tree::Commit;

        let default = gix_config::Boolean::try_from(Commit::GPG_SIGN.default_value_or_panic())
            .expect("commit.gpgSign default is a valid boolean")
            .0;
        Ok(Commit::GPG_SIGN
            .enrich_error(
                self.resolved
                    .boolean_filter(Commit::GPG_SIGN, self.filter_config_section),
            )
            .with_lenient_default_value(self.lenient_config, Some(default))?
            .unwrap_or(default))
    }

    /// Returns (file-timeout, pack-refs timeout)
    pub(crate) fn lock_timeout(&self) -> Result<(gix_lock::acquire::Fail, gix_lock::acquire::Fail)> {
        let mut out: [gix_lock::acquire::Fail; 2] = Default::default();
        for (idx, (key, default_ms)) in [(&Core::FILES_REF_LOCK_TIMEOUT, 100), (&Core::PACKED_REFS_TIMEOUT, 1000)]
            .into_iter()
            .enumerate()
        {
            out[idx] = key
                .try_into_lock_timeout(self.resolved.integer_filter(key, self.filter_config_section))
                .with_leniency(self.lenient_config)?
                .unwrap_or_else(|| Fail::AfterDurationWithBackoff(Duration::from_millis(default_ms)));
        }
        Ok((out[0], out[1]))
    }

    pub(crate) fn config_lock_timeout(&self) -> Result<gix_lock::acquire::Fail> {
        config_lock_timeout(&self.resolved, self.lenient_config, self.filter_config_section)
    }

    /// Select the global excludes file, observing configured candidates before optional-file checks and any fallback.
    /// Resolve both configured and fallback paths against `base_dir` (the worktree root, or the current directory in bare repositories), when given, before observation.
    #[cfg(feature = "excludes")]
    pub(crate) fn excludes_file(
        &self,
        base_dir: Option<&std::path::Path>,
        observe: &mut dyn FnMut(&std::path::Path),
    ) -> Result<Option<PathBuf>> {
        match trusted_file_path_with_observer(
            &self.resolved,
            Core::EXCLUDES_FILE,
            self.filter_config_section,
            self.lenient_config,
            self.environment,
            base_dir,
            observe,
        )
        .or_raise(|| gix_error::message("The value for `core.excludesFile` could not be read from configuration"))?
        {
            Some(path) => Ok(Some(path)),
            None => {
                let fallback = self.xdg_config_path("ignore").or_error()?.map(|path| match base_dir {
                    Some(base) => base.join(path),
                    None => path,
                });
                if let Some(path) = &fallback {
                    observe(path);
                }
                Ok(fallback)
            }
        }
    }

    /// A helper to obtain a file from trusted configuration at `section_name`, `subsection_name`, and `key`, which is interpolated
    /// if present.
    pub(crate) fn trusted_file_path(&self, key: impl gix_config::AsKey) -> Result<Option<PathBuf>> {
        trusted_file_path(
            &self.resolved,
            key,
            self.filter_config_section,
            self.lenient_config,
            self.environment,
        )
    }

    pub(crate) fn apply_leniency<T, E>(
        &self,
        res: std::result::Result<Option<T>, E>,
    ) -> std::result::Result<Option<T>, E> {
        res.with_leniency(self.lenient_config)
    }

    fn boolean(&self, full_key: &str, key: &'static config::tree::keys::Boolean, default: bool) -> Result<bool> {
        debug_assert_eq!(
            full_key,
            key.logical_name(),
            "BUG: key name and hardcoded name must match"
        );
        Ok(self.boolean_with_filter(key, |_| true)?.unwrap_or(default))
    }

    fn boolean_with_filter(
        &self,
        key: &'static config::tree::keys::Boolean,
        filter: impl SectionFilter,
    ) -> Result<Option<bool>> {
        self.apply_leniency(key.enrich_error(self.resolved.boolean_filter(key, filter)))
    }

    /// Resolve filesystem capabilities from configuration, optionally probing the worktree for symlink support.
    ///
    /// Pass `None` even if a repository is available when the caller does not use `symlink` (for example,
    /// when it only needs case sensitivity or Unicode normalization), or when it must not write to the
    /// worktree. The probe creates and removes a temporary symlink. A usable `core.symlinks` setting
    /// still takes precedence when probing is disabled.
    ///
    /// If the configuration filter leaves no usable `core.symlinks` value, probe only when `probe_worktree`
    /// supplies a repository with a worktree and either its Git directory is not fully trusted or a custom
    /// configuration section filter is set. If the probe is skipped or returns an error, use the platform
    /// default for symlink support. An unsuccessful attempt to create the temporary symlink reports no support.
    pub(crate) fn fs_capabilities(&self, probe_worktree: Option<&crate::Repository>) -> Result<gix_fs::Capabilities> {
        Ok(gix_fs::Capabilities {
            precompose_unicode: self.boolean("core.precomposeUnicode", &Core::PRECOMPOSE_UNICODE, false)?,
            ignore_case: self.boolean("core.ignoreCase", &Core::IGNORE_CASE, false)?,
            executable_bit: self.boolean("core.fileMode", &Core::FILE_MODE, true)?,
            symlink: self
                .boolean_with_filter(&Core::SYMLINKS, self.filter_config_section)?
                .unwrap_or_else(|| {
                    probe_worktree
                        .filter(|repo| {
                            repo.git_dir_trust() != gix_sec::Trust::Full || repo.options.filter_config_section.is_some()
                        })
                        .and_then(|repo| {
                            let dir = repo.workdir()?;
                            gix_fs::Capabilities::probe_symlink(&repo.current_dir().join(dir)).ok()
                        })
                        .unwrap_or_else(|| gix_fs::Capabilities::default().symlink)
                }),
        })
    }

    #[cfg(feature = "index")]
    pub(crate) fn stat_options(&self) -> Result<gix_index::entry::stat::Options> {
        use crate::config::tree::gitoxide;
        Ok(gix_index::entry::stat::Options {
            trust_ctime: self.boolean("core.trustCTime", &Core::TRUST_C_TIME, true)?,
            use_nsec: self.boolean("gitoxide.core.useNsec", &gitoxide::Core::USE_NSEC, false)?,
            use_stdev: self.boolean("gitoxide.core.useStdev", &gitoxide::Core::USE_STDEV, false)?,
            check_stat: self
                .apply_leniency(
                    self.resolved
                        .string(Core::CHECK_STAT)
                        .map(|v| Core::CHECK_STAT.try_into_checkstat(v))
                        .transpose(),
                )?
                .unwrap_or(true),
        })
    }

    pub(crate) fn protect_options(&self) -> Result<gix_validate::path::component::Options> {
        const IS_WINDOWS: bool = cfg!(windows);
        const IS_MACOS: bool = cfg!(target_os = "macos");
        const ALWAYS_ON_FOR_SAFETY: bool = true;
        Ok(gix_validate::path::component::Options {
            protect_windows: config::tree::gitoxide::Core::PROTECT_WINDOWS
                .enrich_error(self.resolved.boolean_filter(
                    config::tree::gitoxide::Core::PROTECT_WINDOWS,
                    self.filter_config_section,
                ))
                .with_lenient_default_value(self.lenient_config, Some(IS_WINDOWS))?
                .unwrap_or(IS_WINDOWS),
            protect_hfs: config::tree::Core::PROTECT_HFS
                .enrich_error(
                    self.resolved
                        .boolean_filter(config::tree::Core::PROTECT_HFS, self.filter_config_section),
                )
                .with_lenient_default_value(self.lenient_config, Some(IS_MACOS))?
                .unwrap_or(IS_MACOS),
            protect_ntfs: config::tree::Core::PROTECT_NTFS
                .enrich_error(
                    self.resolved
                        .boolean_filter(config::tree::Core::PROTECT_NTFS, self.filter_config_section),
                )
                .with_lenient_default_value(self.lenient_config, Some(ALWAYS_ON_FOR_SAFETY))?
                .unwrap_or(ALWAYS_ON_FOR_SAFETY),
        })
    }

    /// Collect everything needed to checkout files into a worktree.
    /// Note that some of the options being returned will be defaulted so safe settings, the caller might have to override them
    /// depending on the use-case.
    #[cfg(feature = "worktree-mutation")]
    pub(crate) fn checkout_options(
        &self,
        repo: &crate::Repository,
        attributes_source: gix_worktree::stack::state::attributes::Source,
    ) -> Result<gix_worktree_state::checkout::Options> {
        use crate::config::tree::gitoxide;
        let thread_limit = self.apply_leniency(
            crate::config::tree::Checkout::WORKERS.try_from_workers(
                self.resolved
                    .integer_filter("checkout.workers", self.filter_config_section),
            ),
        )?;
        let capabilities = repo.filesystem_options()?;
        let filters = {
            let mut filters = gix_filter::Pipeline::new(
                repo.command_context()?,
                repo.object_hash(),
                crate::filter::Pipeline::options(repo)?,
            );
            if let Ok(mut head) = repo.head() {
                let ctx = filters.driver_context_mut();
                ctx.ref_name = head.referent_name().map(|name| name.as_bstr().to_owned());
                ctx.treeish = head.peel_to_commit().ok().map(|commit| commit.id);
            }
            filters
        };
        let filter_process_delay = if self.boolean(
            "gitoxide.core.filterProcessDelay",
            &gitoxide::Core::FILTER_PROCESS_DELAY,
            true,
        )? {
            gix_filter::driver::apply::Delay::Allow
        } else {
            gix_filter::driver::apply::Delay::Forbid
        };
        Ok(gix_worktree_state::checkout::Options {
            filter_process_delay,
            validate: self.protect_options()?,
            filters,
            attributes: self
                .assemble_attribute_globals(
                    &repo.current_dir().join(repo.common_dir()),
                    &repo.pattern_file_base(),
                    attributes_source,
                    self.attributes,
                )?
                .0,
            fs: capabilities,
            thread_limit,
            destination_is_initially_empty: false,
            overwrite_existing: false,
            keep_going: false,
            stat_options: self.stat_options()?,
        })
    }

    #[cfg(feature = "excludes")]
    pub(crate) fn ignore_pattern_parser(&self) -> Result<gix_ignore::search::Ignore> {
        Ok(gix_ignore::search::Ignore {
            support_precious: self.boolean("gitoxide.parsePrecious", &config::tree::Gitoxide::PARSE_PRECIOUS, false)?,
        })
    }

    /// Assemble global excludes, including `$GIT_COMMON_DIR/info/exclude`, with `common_dir` used as is.
    /// Relative global exclude files are resolved against `base_dir`.
    #[cfg(feature = "excludes")]
    pub(crate) fn assemble_exclude_globals(
        &self,
        common_dir: &std::path::Path,
        base_dir: &std::path::Path,
        overrides: Option<gix_ignore::Search>,
        source: gix_worktree::stack::state::ignore::Source,
        buf: &mut Vec<u8>,
    ) -> Result<gix_worktree::stack::state::Ignore> {
        let excludes_file = self.excludes_file(Some(base_dir), &mut |_| {})?;
        let parse_ignore = self.ignore_pattern_parser()?;
        Ok(gix_worktree::stack::state::Ignore::new(
            overrides.unwrap_or_default(),
            gix_ignore::Search::from_git_dir(common_dir, excludes_file, buf, parse_ignore)
                .or_raise(|| gix_error::message("Could not read repository exclude"))?,
            None,
            source,
            parse_ignore,
        ))
    }

    /// Assemble global attributes, including `$GIT_COMMON_DIR/info/attributes`, with `common_dir` used as is.
    /// Relative global attribute files are resolved against `base_dir`.
    #[cfg(feature = "attributes")]
    pub(crate) fn assemble_attribute_globals(
        &self,
        common_dir: &std::path::Path,
        base_dir: &std::path::Path,
        source: gix_worktree::stack::state::attributes::Source,
        attributes: crate::open::permissions::Attributes,
    ) -> Result<(gix_worktree::stack::state::Attributes, Vec<u8>)> {
        let attribute_files = self
            .attribute_global_paths(attributes, Some(base_dir), &mut |_| {})?
            .into_iter()
            .flatten();
        let info_attributes_path = common_dir.join("info").join("attributes");
        let mut buf = Vec::new();
        let mut collection = gix_attributes::search::MetadataCollection::default();
        let state = gix_worktree::stack::state::Attributes::new(
            gix_attributes::Search::new_globals(attribute_files, &mut buf, &mut collection)
                .or_raise(|| gix_error::message("An attribute file could not be read"))?,
            Some(info_attributes_path),
            source,
            collection,
        );
        Ok((state, buf))
    }

    /// Select attribute files in precedence order, observing candidates before optional-file checks and any fallback.
    /// Resolve relative paths against `base_dir`, when given, before observing or returning them.
    #[cfg(feature = "attributes")]
    pub(crate) fn attribute_global_paths(
        &self,
        attributes: crate::open::permissions::Attributes,
        base_dir: Option<&std::path::Path>,
        observe: &mut dyn FnMut(&std::path::Path),
    ) -> Result<[Option<PathBuf>; 3]> {
        use gix_attributes::Source;
        let with_base = |path| match base_dir {
            Some(base) => base.join(path),
            None => path,
        };
        let configured_or_user_attributes = match trusted_file_path_with_observer(
            &self.resolved,
            Core::ATTRIBUTES_FILE,
            self.filter_config_section,
            self.lenient_config,
            self.environment,
            base_dir,
            observe,
        )
        .or_raise(|| {
            gix_error::message("Failed to interpolate the attribute file configured at `core.attributesFile`")
        })? {
            Some(attributes) => Some(attributes),
            None if attributes.git => self.xdg_config_path("attributes").ok().flatten().map(with_base),
            None => None,
        };
        let [installation, system] = [Source::GitInstallation, Source::System].map(|source| {
            let allowed = match source {
                Source::GitInstallation => attributes.git_binary,
                Source::System => attributes.system,
                Source::Git | Source::Local => unreachable!("we don't offer turning this off right now"),
            };
            allowed
                .then(|| source.storage_location(&mut Self::make_source_env(self.environment)))
                .flatten()
                .map(with_base)
        });
        let paths = [installation, system, configured_or_user_attributes];
        for path in paths.iter().flatten() {
            observe(path);
        }
        Ok(paths)
    }

    #[cfg(feature = "attributes")]
    pub(crate) fn pathspec_defaults(&self) -> Result<gix_pathspec::Defaults> {
        use crate::config::tree::gitoxide;
        let mut conversion_error = None;
        let res = gix_pathspec::Defaults::from_environment(&mut |name| {
            let key = [
                &gitoxide::Pathspec::ICASE,
                &gitoxide::Pathspec::GLOB,
                &gitoxide::Pathspec::NOGLOB,
                &gitoxide::Pathspec::LITERAL,
            ]
            .iter()
            .find(|key| key.environment_override().expect("set") == name)
            .expect("we must know all possible input variable names");

            let value = self.resolved.string_filter(key, self.filter_config_section)?;
            match gix_path::from_bstr(value) {
                Ok(value) => Some(value.into_owned().into()),
                Err(err) => {
                    conversion_error.get_or_insert(err);
                    None
                }
            }
        });
        let res = conversion_error.map_or(res, Err);
        if res.is_err() && self.lenient_config {
            Ok(gix_pathspec::Defaults::default())
        } else {
            res.or_raise(|| gix_error::message("Invalid pathspec configuration"))
        }
    }

    #[cfg(any(feature = "attributes", feature = "excludes"))]
    pub(crate) fn xdg_config_path(
        &self,
        resource_file_name: &str,
    ) -> std::result::Result<Option<PathBuf>, gix_sec::permission::Error<PathBuf>> {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(|path| (PathBuf::from(path), &self.environment.xdg_config_home))
            .or_else(|| {
                gix_path::env::home_dir().map(|mut p| {
                    (
                        {
                            p.push(".config");
                            p
                        },
                        &self.environment.home,
                    )
                })
            })
            .and_then(|(base, permission)| {
                let resource = base.join("git").join(resource_file_name);
                permission.check(resource).transpose()
            })
            .transpose()
    }
}

pub(crate) fn config_lock_timeout(
    config: &gix_config::File,
    lenient: bool,
    filter_config_section: fn(&gix_config::file::Metadata) -> bool,
) -> Result<Fail> {
    Core::CONFIG_LOCK_TIMEOUT
        .try_into_lock_timeout(config.integer_filter(Core::CONFIG_LOCK_TIMEOUT, filter_config_section))
        .with_leniency(lenient)
        .map(|value| value.unwrap_or_else(|| Fail::from(Duration::from_millis(1000))))
}

fn compression(
    config: &gix_config::File,
    lenient: bool,
    filter_config_section: fn(&gix_config::file::Metadata) -> bool,
    key: &'static config::tree::keys::Compression,
    default: gix_zlib::Compression,
) -> Result<gix_zlib::Compression> {
    let level = match key
        .try_into_compression(config.integer_filter(key, filter_config_section))
        .with_leniency(lenient)?
    {
        Some(level) => Some(level),
        None => Core::COMPRESSION
            .try_into_compression(config.integer_filter(Core::COMPRESSION, filter_config_section))
            .with_leniency(lenient)?,
    };
    Ok(level.unwrap_or(default))
}

pub(crate) fn loose_compression(
    config: &gix_config::File,
    lenient: bool,
    filter_config_section: fn(&gix_config::file::Metadata) -> bool,
) -> Result<gix_zlib::Compression> {
    compression(
        config,
        lenient,
        filter_config_section,
        &config::tree::Core::LOOSE_COMPRESSION,
        gix_zlib::Compression::BEST_SPEED,
    )
}

pub(crate) fn pack_compression(
    config: &gix_config::File,
    lenient: bool,
    filter_config_section: fn(&gix_config::file::Metadata) -> bool,
) -> Result<gix_zlib::Compression> {
    compression(
        config,
        lenient,
        filter_config_section,
        &config::tree::Pack::COMPRESSION,
        gix_zlib::Compression::DEFAULT,
    )
}

pub(crate) fn trusted_file_path(
    config: &gix_config::File,
    key: impl gix_config::AsKey,
    filter: impl SectionFilter,
    lenient_config: bool,
    environment: crate::open::permissions::Environment,
) -> Result<Option<PathBuf>> {
    trusted_file_path_with_observer(config, key, filter, lenient_config, environment, None, &mut |_| {})
}

/// Read the path at `key` from `config`, considering only sections accepted by `filter`, and interpolate it.
/// `environment` controls permission to use the home directory during interpolation; `lenient_config`
/// allows empty values to be ignored.
///
/// If `current_dir` is `Some`, join the interpolated path to this absolute, repository-captured directory
/// before checking an optional path's metadata. Absolute paths remain unchanged, and no canonicalization
/// is performed. With `None`, relative paths remain relative and metadata checks use the process's CWD.
///
/// Call `observe` once with the interpolated path, joined to `current_dir` if provided, before checking
/// optional-path metadata. This includes optional paths whose metadata cannot be read, allowing callers
/// to track them even when this function returns `None`. Missing or filtered-out values, ignored empty
/// values, and interpolation failures do not invoke `observe`.
///
/// Return `None` for missing or filtered-out values, ignored empty values, or optional paths whose metadata
/// cannot be read. Return an error if interpolation fails.
fn trusted_file_path_with_observer(
    config: &gix_config::File,
    key: impl gix_config::AsKey,
    filter: impl SectionFilter,
    lenient_config: bool,
    environment: crate::open::permissions::Environment,
    current_dir: Option<&std::path::Path>,
    observe: &mut dyn FnMut(&std::path::Path),
) -> Result<Option<PathBuf>> {
    let Some(path) = config.path_filter(key, filter) else {
        return Ok(None);
    };

    if lenient_config && path.is_empty() {
        let _key = key.as_key();
        gix_trace::info!(
            "Ignored empty path at {section_name}.{subsection_name:?}.{name} due to lenient configuration",
            section_name = _key.section_name,
            subsection_name = _key.subsection_name,
            name = _key.value_name
        );
        return Ok(None);
    }

    let is_optional = path.is_optional;
    let path = super::util::interpolate_path(path, environment)?;
    let path = match current_dir {
        Some(base) => base.join(path),
        None => path,
    };
    observe(&path);
    if is_optional {
        // As opposed to Git, for a lack of the right error variant, we ignore everything that can't
        // be stat'ed, instead of just checking if it doesn't exist via error code.
        if path.metadata().is_err() {
            return Ok(None);
        }
    }
    Ok(Some(path))
}

pub(crate) fn home_dir(environment: crate::open::permissions::Environment) -> Option<PathBuf> {
    gix_path::env::home_dir().and_then(|path| environment.home.check_opt(path))
}
