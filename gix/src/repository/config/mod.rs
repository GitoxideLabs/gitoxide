use crate::{Result, bstr::ByteSlice, config};
use std::{collections::BTreeSet, ffi::OsString};

/// General Configuration
impl crate::Repository {
    /// Return the compression level used when writing loose objects.
    pub fn loose_compression(&self) -> gix_zlib::Compression {
        self.config.loose_compression
    }

    /// Return the effective compression level used when writing pack entries.
    pub fn pack_compression(&self) -> Result<gix_zlib::Compression> {
        config::cache::access::pack_compression(
            &self.config.resolved,
            self.config.lenient_config,
            self.filter_config_section(),
        )
    }

    /// Return the resolved `core.fsync` and `core.fsyncMethod` settings.
    pub fn fsync_settings(&self) -> config::fsync::Settings {
        self.config.fsync
    }

    /// Return a snapshot of the configuration as seen upon opening the repository.
    ///
    /// Use [`reload()`](Self::reload()) to refresh it from disk.
    pub fn config_snapshot(&self) -> config::Snapshot<'_> {
        config::Snapshot { repo: self }
    }

    /// Interpolate `path` supplied as a string, byte string, or [`config::Path`].
    ///
    /// Expand `~` and `~/` using the home directory permitted by this repository's environment
    /// permissions, `~user` using the platform's user lookup, and `%(prefix)/` using
    /// [`install_dir()`](Self::install_dir). Return an error for empty paths or unavailable expansion
    /// inputs, or if the resulting path cannot be represented natively.
    ///
    /// Relative paths remain relative; no canonicalization or filesystem existence checks are
    /// performed. A `:(optional)` prefix is stripped, but does not suppress errors or missing paths.
    /// To read a trusted configuration value and honor optional paths, use
    /// [`config::Snapshot::trusted_path()`] and resolve the returned [`config::TrustedPath`].
    pub fn interpolate_path(&self, path: impl Into<config::Path>) -> Result<std::path::PathBuf> {
        config::cache::util::interpolate_path(path.into(), self.options.permissions.env)
    }

    /// Return the path at which a configuration file is expected, selected by its source.
    ///
    /// [`Local`](config::Source::Local) selects `config` in the [`common_dir()`](Self::common_dir), and
    /// [`Worktree`](config::Source::Worktree) selects `config.worktree` in the [`git_dir()`](Self::git_dir),
    /// even if `extensions.worktreeConfig` is disabled. Other sources use the same path selection as [`crate::config_path()`]
    /// with this repository's [`open_options()`](Self::open_options), including their permissions and explicit paths.
    /// Relative paths are resolved against the current directory captured when this repository was opened.
    /// Sources without a physical file or a permitted path return an error.
    ///
    /// The file and its parent directories do not have to exist. No [configuration transaction](config::FileTransaction)
    /// is opened, no lock is acquired, and no directories are created. Pass the path to
    /// [`config_file_mut()`](Self::config_file_mut) to edit it.
    pub fn config_path(&self, source: config::Source) -> Result<std::path::PathBuf> {
        use config::Source;
        use gix_error::{OptionExt, bail, message};

        let path = match source {
            Source::Local => return Ok(self.common_dir().join("config")),
            Source::Worktree => return Ok(self.git_dir().join("config.worktree")),
            Source::GitInstallation | Source::System | Source::Git | Source::User => {
                let options = self.open_options();
                config::cache::source_path(
                    source,
                    options.git_installation_config_path.as_deref(),
                    options.system_config_path.as_deref(),
                    options.permissions.config,
                    &mut config::Cache::make_source_env(options.permissions.env),
                )
                .ok_or_raise(|| message!("Configuration source {source:?} has no available path with these options"))?
            }
            _ => {
                bail!("Configuration source {source:?} requires a repository or has no physical file");
            }
        };
        Ok(self.current_dir().join(path))
    }

    /// Lock and open `path` as one physical configuration file without expanding its includes.
    ///
    /// Relative paths are resolved against the current directory captured when this repository was opened. Dropping the
    /// returned transaction releases the lock and discards its changes. Committing it only updates the file; call
    /// [`reload()`](Self::reload()) explicitly to rebuild this repository from the changed configuration.
    pub fn config_file_mut(&self, path: impl Into<std::path::PathBuf>) -> Result<config::FileTransaction> {
        let path = path.into();
        let path = if path.is_absolute() {
            path
        } else {
            self.current_dir().join(path)
        };
        let lock_mode = self.config.config_lock_timeout()?;
        let sync_method = self.config.fsync.method_for(config::fsync::Components::CONFIG);
        config::FileTransaction::open(
            path,
            config::Source::Local,
            self.git_dir_trust(),
            lock_mode,
            self.config.shared_repository_permissions,
            sync_method,
        )
    }

    /// Return the editor program selected by Git's precedence rules.
    ///
    /// `GIT_EDITOR` takes precedence over `core.editor`. If the terminal isn't dumb, `VISUAL` is considered next,
    /// followed by `EDITOR`. If none are set, a bundled `vi` (or its `vim` implementation) is returned when available
    /// unless `TERM` is unset or `dumb`, in which case there is no usable editor.
    /// Return an error if the selected editor cannot be represented as a native program name.
    ///
    /// Use [`editor_command()`](Self::editor_command) to obtain a command prepared for execution.
    pub fn editor(&self) -> Result<Option<OsString>> {
        use crate::config::tree::{Core, Gitoxide};

        let config = self.config_snapshot();
        let terminal_is_dumb = config.string(Gitoxide::TERM).is_none_or(|terminal| terminal == "dumb");
        let mut editor = config.trusted_program(Core::EDITOR)?;
        if editor.is_none() && !terminal_is_dumb {
            editor = config.trusted_program(Gitoxide::VISUAL)?;
        }
        if editor.is_none() {
            editor = config.trusted_program(Gitoxide::EDITOR)?;
        }
        Ok(editor
            .or_else(|| {
                (!terminal_is_dumb).then(|| {
                    gix_path::env::installation_program("vi")
                        // Current Git for Windows versions provide `vi` as a shell script that delegates to `vim.exe`.
                        // Select the directly executable implementation when no `vi.exe` is installed.
                        .or_else(|| {
                            cfg!(windows)
                                .then(|| gix_path::env::installation_program("vim"))
                                .flatten()
                        })
                        .unwrap_or_else(|| "vi".into())
                        .into_os_string()
                })
            })
            .filter(|editor| !editor.is_empty()))
    }

    /// Return the prepared [`editor`](Self::editor) command.
    ///
    /// The returned command has repository context and inherited standard streams. Add the paths to edit as arguments
    /// before spawning it.
    #[cfg(feature = "command")]
    pub fn editor_command(&self) -> Result<Option<gix_command::Prepare>> {
        use std::{path::Path, process::Stdio};

        let Some(editor) = self.editor()? else {
            return Ok(None);
        };

        let mut command = gix_command::prepare(&editor);
        if editor.to_string_lossy().trim_ascii() == ":" {
            command = command.with_shell();
        } else if !Path::new(&editor).is_file() {
            command = command.command_may_be_shell_script();
        }
        Ok(Some(
            command
                .with_context(self.command_context()?)
                .stdin(Stdio::inherit())
                .stdout(Stdio::inherit())
                .stderr(Stdio::inherit()),
        ))
    }

    /// Prepare the trusted `core.pager` to display caller-provided output.
    ///
    /// The command uses Git's shell semantics, piped standard input, inherited output streams, and repository context.
    /// Return `None` when no pager is configured, or when an empty value or `cat` disables paging. The caller can then
    /// display the output itself. Write the diff or other output to the child's standard input and wait for completion;
    /// a broken pipe is normal when the user quits the pager early.
    #[cfg(feature = "command")]
    pub fn pager_command(&self) -> Result<Option<gix_command::Prepare>> {
        use std::process::Stdio;

        let Some(pager) = self.config_snapshot().trusted_program("core.pager")? else {
            return Ok(None);
        };
        if pager.is_empty() || pager == "cat" {
            return Ok(None);
        }
        Ok(Some(
            gix_command::prepare(pager)
                .command_may_be_shell_script_disallow_manual_argument_splitting()
                .with_context(self.command_context()?)
                .env("GIT_PAGER_IN_USE", "true")
                .stdin(Stdio::piped())
                .stdout(Stdio::inherit())
                .stderr(Stdio::inherit()),
        ))
    }

    /// Resolve all Git configuration needed to sign a commit with [`gix_object::Commit::sign()`].
    ///
    /// The returned plumbing options may be adjusted before use, for example to disable GPG pinentry by adding
    /// `--pinentry-mode=error` to `program_arguments`.
    /// `gpg.format`, `user.signingKey`, signing programs, and the fallback committer identity are read only from sections
    /// accepted by the configuration filter. Relative SSH key files use the worktree root, or the Git directory
    /// for bare repositories. Explicit relative program paths use [`Self::current_dir()`], while bare program
    /// names are looked up on `PATH`. For `:(optional)` bare names, the first matching file on `PATH`
    /// is used if environment permissions allow reading it. Otherwise the program setting is ignored.
    #[cfg(feature = "command")]
    pub fn commit_signing_options(&self) -> Result<gix_object::signature::sign::Options> {
        crate::commit::sign::signing_options(self)
    }

    /// Resolve all Git configuration needed to sign a commit if trusted `commit.gpgSign` enables signing.
    ///
    /// If signing is disabled, signer-specific configuration isn't resolved or validated.
    #[cfg(feature = "command")]
    pub fn commit_signing_options_if_enabled(&self) -> Result<Option<gix_object::signature::sign::Options>> {
        crate::commit::sign::signing_options_if_enabled(self)
    }

    /// Return a mutable snapshot of the configuration as seen upon opening the repository, starting a transaction.
    /// When the returned instance is dropped, it is applied in full, even if the reason for the drop is an error.
    ///
    /// Note that changes to the configuration are in-memory only and are observed only this instance
    /// of the [`Repository`](crate::Repository). Use [`reload()`](Self::reload()) to discard them and
    /// refresh the snapshot from disk.
    ///
    /// The decode workspace and pack entry size limits are fixed when the object database is opened.
    /// To change them, update the on-disk configuration and call [`reload()`](Self::reload()), or use
    /// [`reload_with()`](Self::reload_with()) with [`Options::config_overrides()`](crate::open::Options::config_overrides()).
    ///
    /// Values used to locate repository files are fixed when the repository is opened and aren't reapplied by
    /// committing changes here. This includes `core.worktree` and `gitoxide.core.indexFile`; `GIT_DIR` likewise
    /// cannot retarget an existing repository. Reload after changing persisted configuration or open another
    /// repository to change these locations.
    pub fn config_snapshot_mut(&mut self) -> config::SnapshotMut<'_> {
        let config = self.config.resolved.as_ref().clone();
        config::SnapshotMut {
            repo: Some(self),
            config,
        }
    }

    /// Return filesystem options from the repository configuration, with defaults for unset values.
    ///
    /// If the repository has a worktree but no usable `core.symlinks` value, this method probes symlink support
    /// when the Git directory isn't fully trusted or a custom configuration section filter is in use.
    /// The probe attempts to create and remove a temporary symlink at the worktree root.
    ///
    /// If the probe is skipped or cannot inspect or remove the symlink, use the platform default for symlink
    /// support. If it cannot create the symlink, report that symlinks are not supported.
    pub fn filesystem_options(&self) -> Result<gix_fs::Capabilities> {
        self.config.fs_capabilities(Some(self))
    }

    /// Return filesystem options on how to perform stat-checks, typically in relation to the index.
    ///
    /// Note that these values have not been [probed](gix_fs::Capabilities::probe()).
    #[cfg(feature = "index")]
    pub fn stat_options(&self) -> Result<gix_index::entry::stat::Options> {
        self.config.stat_options()
    }

    /// The options used to open the repository.
    pub fn open_options(&self) -> &crate::open::Options {
        &self.options
    }

    /// Return the big-file threshold above which Git will not perform a diff anymore or try to delta-diff packs,
    /// as configured by `core.bigFileThreshold`, or the default value.
    pub fn big_file_threshold(&self) -> Result<u64> {
        self.config.big_file_threshold()
    }

    /// Create a low-level parser for ignore patterns, for instance for use in [`excludes()`](crate::Repository::excludes()).
    ///
    /// Depending on the configuration, precious-file parsing in `.gitignore-files` is supported.
    /// This means that `$` prefixed files will be interpreted as precious, which is a backwards-incompatible change.
    #[cfg(feature = "excludes")]
    pub fn ignore_pattern_parser(&self) -> Result<gix_ignore::search::Ignore> {
        self.config.ignore_pattern_parser()
    }

    /// Obtain options for use when connecting via `ssh`.
    #[cfg(feature = "blocking-network-client")]
    pub fn ssh_connect_options(&self) -> Result<gix_protocol::transport::client::blocking_io::ssh::connect::Options> {
        use crate::config::{
            cache::util::ApplyLeniency,
            tree::{Core, Ssh, gitoxide},
        };

        let config = &self.config.resolved;
        let trusted = self.filter_config_section();
        let mut fallback_active = false;
        let ssh_command = config
            .string_filter(Core::SSH_COMMAND, trusted)
            .or_else(|| {
                fallback_active = true;
                config.string_filter(gitoxide::Ssh::COMMAND_WITHOUT_SHELL_FALLBACK, trusted)
            })
            .map(|cmd| gix_path::from_bstr(cmd).map(|cmd| cmd.into_owned().into()))
            .transpose()?;
        let opts = gix_protocol::transport::client::blocking_io::ssh::connect::Options {
            disallow_shell: fallback_active,
            command: ssh_command,
            kind: config
                .string_filter("ssh.variant", trusted)
                .and_then(|variant| Ssh::VARIANT.try_into_variant(variant).transpose())
                .transpose()
                .with_leniency(self.options.lenient_config)?,
        };
        Ok(opts)
    }

    /// Return the context to be passed to any spawned program that is supposed to interact with the repository, like
    /// hooks or filters. Absolute repository paths remain valid if the process changes its working directory.
    #[cfg(feature = "command")]
    pub fn command_context(&self) -> Result<gix_command::Context> {
        use crate::config::{cache::util::ApplyLeniency, tree::gitoxide};

        let pathspec_boolean = |key: &'static config::tree::keys::Boolean| {
            key.enrich_error(self.config.resolved.boolean_filter(key, self.filter_config_section()))
                .with_leniency(self.config.lenient_config)
        };

        Ok(gix_command::Context {
            stderr: {
                gitoxide::Core::EXTERNAL_COMMAND_STDERR
                    .enrich_error(self.config.resolved.boolean(gitoxide::Core::EXTERNAL_COMMAND_STDERR))
                    .with_leniency(self.config.lenient_config)?
                    .unwrap_or(true)
                    .into()
            },
            git_dir: Some(self.git_dir().to_owned()),
            worktree_dir: self.workdir().map(ToOwned::to_owned),
            no_replace_objects: config::shared::is_replace_refs_enabled(
                &self.config.resolved,
                self.config.lenient_config,
                self.filter_config_section(),
            )?
            .map(|enabled| !enabled),
            ref_namespace: self.refs.namespace.as_ref().map(|ns| ns.as_bstr().to_owned()),
            literal_pathspecs: pathspec_boolean(&gitoxide::Pathspec::LITERAL)?,
            glob_pathspecs: pathspec_boolean(&gitoxide::Pathspec::GLOB)?
                .or(pathspec_boolean(&gitoxide::Pathspec::NOGLOB)?),
            icase_pathspecs: pathspec_boolean(&gitoxide::Pathspec::ICASE)?,
        })
    }

    /// The kind of object hash the repository is configured to use.
    pub fn object_hash(&self) -> gix_hash::Kind {
        self.config.object_hash
    }

    /// Return the algorithm to perform diffs or merges with.
    ///
    /// In case of merges, a diff is performed under the hood in order to learn which hunks need merging.
    #[cfg(feature = "blob-diff")]
    pub fn diff_algorithm(&self) -> Result<gix_diff::blob::Algorithm> {
        self.config.diff_algorithm()
    }
}

mod branch;
mod remote;
#[cfg(any(feature = "blocking-network-client", feature = "async-network-client"))]
mod transport;

impl crate::Repository {
    /// Replace the configuration section filter and return the updated repository handle.
    ///
    /// Configuration caches are refreshed without reopening the repository, loading additional config files or
    /// includes, or changing the repository's trust level.
    ///
    /// The filter replaces, rather than augments, the existing one.
    ///
    /// # Security
    ///
    /// Before admitting sections that the default filter would reject, see the security warning in
    /// [`Options::with_enforced_trust()`](crate::open::Options::with_enforced_trust()).
    #[doc(alias = "trust override")]
    pub fn with_config_section_filter(mut self, filter: fn(&gix_config::file::Metadata) -> bool) -> Result<Self> {
        self.options.filter_config_section = Some(filter);
        self.config.filter_config_section = filter;
        let config = self.config.resolved.clone();
        self.reread_values_and_clear_caches_replacing_config(config)?;
        Ok(self)
    }

    pub(crate) fn filter_config_section(&self) -> fn(&gix_config::file::Metadata) -> bool {
        self.options
            .filter_config_section
            .unwrap_or(config::section::is_trusted)
    }

    fn subsection_str_names_of<'a>(&'a self, header_name: &'a str) -> BTreeSet<&'a str> {
        self.config
            .resolved
            .sections_by_name(header_name)
            .map(|it| {
                let filter = self.filter_config_section();
                it.filter(move |s| filter(s.meta()))
                    .filter_map(|section| section.header().subsection_name().and_then(|b| b.to_str().ok()))
                    .collect()
            })
            .unwrap_or_default()
    }
}
