use crate::{
    config,
    config::tree::{Core, Key, Section, keys},
};

impl Core {
    /// The `core.abbrev` key.
    pub const ABBREV: Abbrev = Abbrev::new_with_validate("abbrev", &config::Tree::CORE, validate::Abbrev);
    /// The `core.bare` key.
    pub const BARE: keys::Boolean = keys::Boolean::new_boolean("bare", &config::Tree::CORE);
    /// The `core.bigFileThreshold` key.
    pub const BIG_FILE_THRESHOLD: keys::UnsignedInteger =
        keys::UnsignedInteger::new_unsigned_integer("bigFileThreshold", &config::Tree::CORE);
    /// The `core.compression` key.
    pub const COMPRESSION: keys::Compression = keys::Compression::new_compression("compression", &config::Tree::CORE);
    /// The `core.looseCompression` key.
    pub const LOOSE_COMPRESSION: keys::Compression =
        keys::Compression::new_compression("looseCompression", &config::Tree::CORE);
    /// The `core.checkStat` key.
    pub const CHECK_STAT: CheckStat =
        CheckStat::new_with_validate("checkStat", &config::Tree::CORE, validate::CheckStat);
    /// The `core.deltaBaseCacheLimit` key.
    pub const DELTA_BASE_CACHE_LIMIT: keys::UnsignedInteger =
        keys::UnsignedInteger::new_unsigned_integer("deltaBaseCacheLimit", &config::Tree::CORE)
            .with_environment_override("GIX_PACK_CACHE_MEMORY")
            .with_note("if unset, we default to a small 64 slot fixed-size cache that holds at most 64 full delta base objects of any size. Set to 0 to deactivate it entirely");
    /// The `core.disambiguate` key.
    pub const DISAMBIGUATE: Disambiguate =
        Disambiguate::new_with_validate("disambiguate", &config::Tree::CORE, validate::Disambiguate);
    /// The `core.editor` key.
    pub const EDITOR: keys::Program =
        keys::Program::new_program("editor", &config::Tree::CORE).with_environment_override("GIT_EDITOR");
    /// The `core.fileMode` key.
    pub const FILE_MODE: keys::Boolean = keys::Boolean::new_boolean("fileMode", &config::Tree::CORE);
    /// The `core.fsCache` key.
    pub const FS_CACHE: keys::Boolean = keys::Boolean::new_boolean("fsCache", &config::Tree::CORE);
    /// The `core.fsync` key.
    ///
    /// A comma-separated list of components to sync. Each assignment starts from platform defaults, as in Git.
    /// An empty value restores those defaults. A final `none` clears the starting set before applying additions.
    ///
    /// Gitoxide also accepts a leading `+` to start from the previous selection instead. For example,
    /// `+config,index` adds both components to an inherited policy. Unlike Git's component names, the
    /// Gitoxide extension `config` must be spelled out in full.
    /// The setting applies when writing loose objects, packs, pack indexes, multi-pack indexes,
    /// the worktree index, loose and packed references, and configuration files.
    pub const FSYNC: Fsync = Fsync::new_with_validate("fsync", &config::Tree::CORE, validate::Fsync)
        .with_default(b"")
        .with_deviation("Gitoxide adds `config` (exact name only) and a leading `+` to extend the previous selection.");
    /// The `core.fsyncMethod` key. Gitoxide performs a full sync for individual writes in `batch` mode.
    ///
    /// An additional `best-effort` value traces sync errors and allows the write to continue. A later
    /// `-best-effort` value restores error propagation, which is the default. The modifier and the
    /// method follow their own assignment order, so either can be set independently.
    pub const FSYNC_METHOD: FsyncMethod =
        FsyncMethod::new_with_validate("fsyncMethod", &config::Tree::CORE, validate::FsyncMethod)
            .with_note("Defaults to `writeout-only` on Apple platforms, `batch` on Windows, and `fsync` elsewhere.")
            .with_deviation("Gitoxide accepts additional `best-effort` and `-best-effort` values.");
    /// The `core.fsmonitor` boolean or hook command.
    pub const FS_MONITOR: keys::Any = keys::Any::new("fsmonitor", &config::Tree::CORE).with_deviation(
        "On Unix and Windows, status can query an already-running daemon through a user-owned IPC endpoint in a fully trusted repository when this key is unset.",
    );
    /// The `core.fsmonitorHookVersion` key, selecting hook protocol 1 or 2.
    pub const FS_MONITOR_HOOK_VERSION: keys::UnsignedInteger =
        keys::UnsignedInteger::new_unsigned_integer("fsmonitorHookVersion", &config::Tree::CORE);
    /// The `core.untrackedCache` boolean, or `keep` to retain an existing cache.
    pub const UNTRACKED_CACHE: keys::Any = keys::Any::new("untrackedCache", &config::Tree::CORE)
        .with_note("status reuses and repopulates existing Git caches; true also creates a missing cache");
    /// The `core.ignoreCase` key.
    pub const IGNORE_CASE: keys::Boolean = keys::Boolean::new_boolean("ignoreCase", &config::Tree::CORE);
    /// The `core.configLockTimeout` key.
    pub const CONFIG_LOCK_TIMEOUT: keys::LockTimeout =
        keys::LockTimeout::new_lock_timeout("configLockTimeout", &config::Tree::CORE);
    /// The `core.filesRefLockTimeout` key.
    pub const FILES_REF_LOCK_TIMEOUT: keys::LockTimeout =
        keys::LockTimeout::new_lock_timeout("filesRefLockTimeout", &config::Tree::CORE);
    /// The `core.packedRefsTimeout` key.
    pub const PACKED_REFS_TIMEOUT: keys::LockTimeout =
        keys::LockTimeout::new_lock_timeout("packedRefsTimeout", &config::Tree::CORE);
    /// The `core.multiPackIndex` key.
    pub const MULTIPACK_INDEX: keys::Boolean = keys::Boolean::new_boolean("multiPackIndex", &config::Tree::CORE);
    /// The `core.notesRef` key.
    pub const NOTES_REF: NotesRef =
        NotesRef::new_with_validate("notesRef", &config::Tree::CORE, keys::validate::FullNameRef::or_empty())
            .with_environment_override("GIT_NOTES_REF")
            .with_default(b"refs/notes/commits");
    /// The `core.logAllRefUpdates` key.
    pub const LOG_ALL_REF_UPDATES: LogAllRefUpdates =
        LogAllRefUpdates::new_with_validate("logAllRefUpdates", &config::Tree::CORE, validate::LogAllRefUpdates);
    /// The `core.precomposeUnicode` key.
    ///
    /// Needs application to use [`env::args_os`][crate::env::args_os()] to conform all input paths before they are used.
    pub const PRECOMPOSE_UNICODE: keys::Boolean = keys::Boolean::new_boolean("precomposeUnicode", &config::Tree::CORE)
        .with_note("application needs to conform all program input by using gix::env::args_os()");
    /// The `core.protectHFS` key.
    pub const PROTECT_HFS: keys::Boolean = keys::Boolean::new_boolean("protectHFS", &config::Tree::CORE);
    /// The `core.protectNTFS` key.
    pub const PROTECT_NTFS: keys::Boolean = keys::Boolean::new_boolean("protectNTFS", &config::Tree::CORE);
    /// The `core.repositoryFormatVersion` key.
    pub const REPOSITORY_FORMAT_VERSION: RepositoryFormatVersion = RepositoryFormatVersion::new_with_validate(
        "repositoryFormatVersion",
        &config::Tree::CORE,
        validate::RepositoryFormatVersion,
    );
    /// The `core.sharedRepository` key.
    ///
    /// On Unix, applies to repository data written during initialization and subsequent operations,
    /// including objects, references, reflogs, configuration, and the index. Checked-out files keep
    /// their ordinary umask-based permissions.
    pub const SHARED_REPOSITORY: SharedRepository =
        SharedRepository::new_with_validate("sharedRepository", &config::Tree::CORE, validate::SharedRepository);
    /// The `core.sparseCheckout` key.
    pub const SPARSE_CHECKOUT: keys::Boolean = keys::Boolean::new_boolean("sparseCheckout", &config::Tree::CORE);
    /// The `core.sparseCheckoutCone` key.
    pub const SPARSE_CHECKOUT_CONE: keys::Boolean =
        keys::Boolean::new_boolean("sparseCheckoutCone", &config::Tree::CORE);
    /// The `core.symlinks` key.
    pub const SYMLINKS: keys::Boolean = keys::Boolean::new_boolean("symlinks", &config::Tree::CORE);
    /// The `core.trustCTime` key.
    pub const TRUST_C_TIME: keys::Boolean = keys::Boolean::new_boolean("trustCTime", &config::Tree::CORE);
    /// The `core.worktree` key.
    pub const WORKTREE: keys::Any = keys::Any::new("worktree", &config::Tree::CORE)
        .with_environment_override("GIT_WORK_TREE")
        .with_deviation("Command-line overrides also work, and they act lie an environment override. If set in the git configuration file, relative paths are relative to it.");
    /// The `core.askPass` key.
    pub const ASKPASS: keys::Executable = keys::Executable::new_executable("askPass", &config::Tree::CORE)
        .with_environment_override("GIT_ASKPASS")
        .with_note("fallback is 'SSH_ASKPASS'");
    /// The `core.excludesFile` key.
    pub const EXCLUDES_FILE: keys::Path = keys::Path::new_path("excludesFile", &config::Tree::CORE);
    /// The `core.attributesFile` key.
    pub const ATTRIBUTES_FILE: keys::Path = keys::Path::new_path("attributesFile", &config::Tree::CORE).with_deviation(
        "During the initial clone checkout, Gitoxide checks and reads a relative `:(optional)` path \
             from the destination worktree root. Git checks from the invocation directory before entering \
             the worktree, then reads the selected path from the worktree root. Use an absolute path to \
             avoid this difference.",
    );
    /// The `core.sshCommand` key.
    pub const SSH_COMMAND: keys::Executable = keys::Executable::new_executable("sshCommand", &config::Tree::CORE)
        .with_environment_override("GIT_SSH_COMMAND");
    /// The `core.useNanosec` key.
    ///
    /// With `core.checkStat=minimal`, Gitoxide keeps whole-second racy checks so same-second edits
    /// can still be detected.
    /// Filesystem caveats are described in Git's [Racy Git documentation](https://github.com/git/git/blob/v2.98.0/Documentation/technical/racy-git.adoc).
    pub const USE_NANOSEC: keys::Boolean = keys::Boolean::new_boolean("useNanosec", &config::Tree::CORE)
        .with_default(b"false")
        .with_note("Use nanosecond precision for ctime and mtime. This can cause extra checks on filesystems with inconsistent subsecond timestamps");
    /// The `core.useReplaceRefs` key.
    pub const USE_REPLACE_REFS: keys::Boolean = keys::Boolean::new_boolean("useReplaceRefs", &config::Tree::CORE)
        .with_environment_override("GIT_NO_REPLACE_OBJECTS");
    /// The `core.commitGraph` key.
    pub const COMMIT_GRAPH: keys::Boolean = keys::Boolean::new_boolean("commitGraph", &config::Tree::CORE);
    /// The `core.safecrlf` key. A bare key rejects lossy round trips.
    #[cfg(feature = "attributes")]
    pub const SAFE_CRLF: SafeCrlf = SafeCrlf::new_with_validate("safecrlf", &config::Tree::CORE, validate::SafeCrlf);
    /// The `core.autocrlf` key. A bare key enables automatic line-ending conversion.
    #[cfg(feature = "attributes")]
    pub const AUTO_CRLF: AutoCrlf = AutoCrlf::new_with_validate("autocrlf", &config::Tree::CORE, validate::AutoCrlf);
    /// The `core.eol` key. A bare or unrecognized value resets the mode to the native default.
    #[cfg(feature = "attributes")]
    pub const EOL: Eol = Eol::new_with_validate("eol", &config::Tree::CORE, validate::Eol);
    /// The `core.checkRoundTripEncoding` key. Use an explicit empty value to disable the encoding checks.
    #[cfg(feature = "attributes")]
    pub const CHECK_ROUND_TRIP_ENCODING: CheckRoundTripEncoding = CheckRoundTripEncoding::new_with_validate(
        "checkRoundTripEncoding",
        &config::Tree::CORE,
        validate::CheckRoundTripEncoding,
    );
}

impl Section for Core {
    fn name(&self) -> &str {
        "core"
    }

    fn keys(&self) -> &[&dyn Key] {
        &[
            &Self::ABBREV,
            &Self::BARE,
            &Self::BIG_FILE_THRESHOLD,
            &Self::COMPRESSION,
            &Self::LOOSE_COMPRESSION,
            &Self::CHECK_STAT,
            &Self::DELTA_BASE_CACHE_LIMIT,
            &Self::DISAMBIGUATE,
            &Self::EDITOR,
            &Self::FILE_MODE,
            &Self::FS_CACHE,
            &Self::FSYNC,
            &Self::FSYNC_METHOD,
            &Self::FS_MONITOR,
            &Self::FS_MONITOR_HOOK_VERSION,
            &Self::UNTRACKED_CACHE,
            &Self::IGNORE_CASE,
            &Self::CONFIG_LOCK_TIMEOUT,
            &Self::FILES_REF_LOCK_TIMEOUT,
            &Self::PACKED_REFS_TIMEOUT,
            &Self::MULTIPACK_INDEX,
            &Self::NOTES_REF,
            &Self::LOG_ALL_REF_UPDATES,
            &Self::PRECOMPOSE_UNICODE,
            &Self::REPOSITORY_FORMAT_VERSION,
            &Self::SHARED_REPOSITORY,
            &Self::SPARSE_CHECKOUT,
            &Self::SPARSE_CHECKOUT_CONE,
            &Self::SYMLINKS,
            &Self::TRUST_C_TIME,
            &Self::WORKTREE,
            &Self::PROTECT_HFS,
            &Self::PROTECT_NTFS,
            &Self::ASKPASS,
            &Self::EXCLUDES_FILE,
            &Self::ATTRIBUTES_FILE,
            &Self::SSH_COMMAND,
            &Self::USE_NANOSEC,
            &Self::USE_REPLACE_REFS,
            &Self::COMMIT_GRAPH,
            #[cfg(feature = "attributes")]
            &Self::SAFE_CRLF,
            #[cfg(feature = "attributes")]
            &Self::AUTO_CRLF,
            #[cfg(feature = "attributes")]
            &Self::EOL,
            #[cfg(feature = "attributes")]
            &Self::CHECK_ROUND_TRIP_ENCODING,
        ]
    }
}

/// The `core.notesRef` key.
pub type NotesRef = keys::Any<keys::validate::FullNameRef>;

/// The `core.checkStat` key.
pub type CheckStat = keys::Any<validate::CheckStat>;

/// The `core.abbrev` key.
pub type Abbrev = keys::Any<validate::Abbrev>;

/// The `core.logAllRefUpdates` key.
pub type LogAllRefUpdates = keys::Any<validate::LogAllRefUpdates>;

/// The `core.disambiguate` key.
pub type Disambiguate = keys::Any<validate::Disambiguate>;

/// The `core.repositoryFormatVersion` key.
pub type RepositoryFormatVersion = keys::Any<validate::RepositoryFormatVersion>;

/// The `core.sharedRepository` key.
pub type SharedRepository = keys::Any<validate::SharedRepository>;

/// The `core.fsync` key.
pub type Fsync = keys::Any<validate::Fsync>;

/// The `core.fsyncMethod` key.
pub type FsyncMethod = keys::Any<validate::FsyncMethod>;

#[cfg(feature = "attributes")]
mod filter {
    use super::validate;
    use crate::config::tree::keys;

    /// The `core.safecrlf` key.
    pub type SafeCrlf = keys::Any<validate::SafeCrlf>;

    /// The `core.autocrlf` key.
    pub type AutoCrlf = keys::Any<validate::AutoCrlf>;

    /// The `core.eol` key.
    pub type Eol = keys::Any<validate::Eol>;

    /// The `core.checkRoundTripEncoding` key.
    pub type CheckRoundTripEncoding = keys::Any<validate::CheckRoundTripEncoding>;

    mod check_round_trip_encoding {
        use crate::{Result, bstr::BString, config::tree::core::CheckRoundTripEncoding};

        impl CheckRoundTripEncoding {
            /// Split `value` on commas or Git whitespace, preserving the original encoding names.
            ///
            /// If `None`, return Git's `SHIFT-JIS` default. Unknown names are accepted like in Git:
            /// they do not enable conversion, but merely select matching attributes for round-trip checks.
            pub fn try_into_encodings(&'static self, value: Option<impl gix_utils::AsBStr>) -> Result<Vec<BString>> {
                Ok(match value {
                    None => vec!["SHIFT-JIS".into()],
                    Some(value) => value
                        .as_bstr()
                        .split(|b| *b == b',' || gix_utils::git_is_space(*b))
                        .filter(|label| !label.is_empty())
                        .map(BString::from)
                        .collect(),
                })
            }
        }
    }

    mod eol {
        use gix_error::bail;

        use crate::{Result, config, config::tree::core::Eol};

        impl Eol {
            /// Validate and convert an explicit `value` into the default end-of-line mode, ignoring ASCII case.
            pub fn try_into_eol(&'static self, value: impl gix_utils::AsBStr) -> Result<gix_filter::eol::Mode> {
                let value = value.as_bstr();
                Ok(match value {
                    value if value.eq_ignore_ascii_case(b"lf") => gix_filter::eol::Mode::Lf,
                    value if value.eq_ignore_ascii_case(b"crlf") => gix_filter::eol::Mode::CrLf,
                    value if value.eq_ignore_ascii_case(b"native") => gix_filter::eol::Mode::default(),
                    _ => {
                        bail!(config::key::error_with_value(
                            self,
                            "Invalid configuration value",
                            value,
                        ));
                    }
                })
            }
        }
    }

    mod safecrlf {
        use gix_error::ResultExt;
        use gix_filter::pipeline::CrlfRoundTripCheck;

        use crate::{Result, config, config::tree::core::SafeCrlf};

        impl SafeCrlf {
            /// Convert an explicit `value` into the safe-crlf enumeration, if possible.
            pub fn try_into_safecrlf(&'static self, value: impl gix_utils::AsBStr) -> Result<CrlfRoundTripCheck> {
                self.try_into_safecrlf_implicit(Some(value))
            }

            pub(crate) fn try_into_safecrlf_implicit(
                &'static self,
                value: Option<impl gix_utils::AsBStr>,
            ) -> Result<CrlfRoundTripCheck> {
                let Some(value) = value else {
                    return Ok(CrlfRoundTripCheck::Fail);
                };
                let value = value.as_bstr();
                if value.eq_ignore_ascii_case(b"warn") {
                    return Ok(CrlfRoundTripCheck::Warn);
                }
                let value = gix_config::Boolean::try_from(value)
                    .or_raise(|| config::key::error(self, "Invalid configuration value"))?;
                Ok(if value.into() {
                    CrlfRoundTripCheck::Fail
                } else {
                    CrlfRoundTripCheck::Skip
                })
            }
        }
    }

    mod autocrlf {
        use gix_error::ResultExt;
        use gix_filter::eol;

        use crate::{Result, config, config::tree::core::AutoCrlf};

        impl AutoCrlf {
            /// Convert an explicit `value` into the auto-crlf enumeration, if possible.
            pub fn try_into_autocrlf(&'static self, value: impl gix_utils::AsBStr) -> Result<eol::AutoCrlf> {
                self.try_into_autocrlf_implicit(Some(value))
            }

            pub(crate) fn try_into_autocrlf_implicit(
                &'static self,
                value: Option<impl gix_utils::AsBStr>,
            ) -> Result<eol::AutoCrlf> {
                let Some(value) = value else {
                    return Ok(eol::AutoCrlf::Enabled);
                };
                let value = value.as_bstr();
                if value.eq_ignore_ascii_case(b"input") {
                    return Ok(eol::AutoCrlf::Input);
                }
                let value = gix_config::Boolean::try_from(value)
                    .or_raise(|| config::key::error(self, "Invalid configuration value"))?;
                Ok(if value.into() {
                    eol::AutoCrlf::Enabled
                } else {
                    eol::AutoCrlf::Disabled
                })
            }
        }
    }
}
#[cfg(feature = "attributes")]
pub use filter::*;

mod repository_format_version {
    use gix_error::{ResultExt, bail};

    use crate::{Result, config, config::tree::core::RepositoryFormatVersion, repository::FormatVersion};

    impl RepositoryFormatVersion {
        /// Convert an integer into a supported repository format version, preserving an absent value as `None`.
        ///
        /// Only versions `0` and `1` are supported. If absent, callers can use [`FormatVersion::default()`].
        /// Negative versions are invalid input; future versions are classified as [`gix_error::Class::Unsupported`].
        pub fn try_into_repository_format_version(
            &'static self,
            value: Result<Option<i64>>,
        ) -> Result<Option<FormatVersion>> {
            let Some(value) = value.or_raise(|| config::key::error(self, "Invalid repository format version"))? else {
                return Ok(None);
            };
            Ok(Some(match value {
                0 => FormatVersion::V0,
                1 => FormatVersion::V1,
                _ => {
                    let error = config::key::error_with_value(
                        self,
                        "Unsupported repository format version; only versions 0 and 1 are supported",
                        value,
                    );
                    bail!(if value > 1 { error.unsupported() } else { error });
                }
            }))
        }
    }
}

mod shared_repository {
    use gix_error::ResultExt;
    use gix_fs::SharedPermissions::{self, Everybody, Explicit, Group, Umask};

    use crate::{Result, bstr::ByteSlice, config, config::tree::core::SharedRepository};

    impl SharedRepository {
        /// Parse `value` as Git's `core.sharedRepository` permission policy.
        ///
        /// `None` represents a bare key and is treated as boolean `true`, equivalent to `group`.
        pub fn try_into_shared_repository(
            &'static self,
            value: Option<impl gix_utils::AsBStr>,
        ) -> Result<SharedPermissions> {
            let Some(value) = value else { return Ok(Group) };
            let value = value.as_bstr();
            match value.as_bytes() {
                b"umask" => return Ok(Umask),
                b"group" => return Ok(Group),
                b"all" | b"world" | b"everybody" => return Ok(Everybody),
                _ => {}
            }

            if let Some(mode) = value.to_str().ok().and_then(|value| {
                u32::from_str_radix(value.trim_start_matches([' ', '\t', '\n', '\x0b', '\x0c', '\r']), 8).ok()
            }) {
                return match mode {
                    0 => Ok(Umask),
                    1 => Ok(Group),
                    2 => Ok(Everybody),
                    mode if mode & 0o600 == 0o600 => Ok(Explicit(mode & 0o666)),
                    _ => Err(
                        config::key::error_with_value(self, "Invalid configuration value", value).validation_error(),
                    ),
                };
            }

            gix_config::Boolean::try_from(value)
                .map(|value| if value.0 { Group } else { Umask })
                .or_raise(|| config::key::error(self, "Invalid configuration value"))
        }
    }
}

#[cfg(feature = "revision")]
mod disambiguate {
    use gix_error::bail;

    use crate::{
        Result, bstr::ByteSlice, config, config::tree::core::Disambiguate, revision::spec::parse::ObjectKindHint,
    };

    impl Disambiguate {
        /// Convert a disambiguation marker into the respective enum.
        pub fn try_into_object_kind_hint(
            &'static self,
            value: impl gix_utils::AsBStr,
        ) -> Result<Option<ObjectKindHint>> {
            let value = value.as_bstr();
            let hint = match value.as_bstr().as_bytes() {
                b"none" => return Ok(None),
                b"commit" => ObjectKindHint::Commit,
                b"committish" => ObjectKindHint::Committish,
                b"tree" => ObjectKindHint::Tree,
                b"treeish" => ObjectKindHint::Treeish,
                b"blob" => ObjectKindHint::Blob,
                _ => {
                    bail!(config::key::error_with_value(
                        self,
                        "Invalid configuration value",
                        value,
                    ));
                }
            };
            Ok(Some(hint))
        }
    }
}

mod log_all_ref_updates {
    use crate::error::{ErrorExt, MetadataValue};
    use crate::{Result, config, config::tree::core::LogAllRefUpdates};

    impl LogAllRefUpdates {
        /// Returns the mode for ref-updates as parsed from `value`. If `value` is not a boolean, we try
        /// to interpret the string value instead. For correctness, this two step process is necessary as
        /// the interpretation of booleans in special in `git-config`, i.e. we can't just treat it as string.
        pub fn try_into_ref_updates(
            &'static self,
            value: Result<Option<bool>>,
        ) -> Result<Option<gix_ref::store::WriteReflog>> {
            match value {
                Ok(Some(bool)) => Ok(Some(if bool {
                    gix_ref::store::WriteReflog::Normal
                } else {
                    gix_ref::store::WriteReflog::Disable
                })),
                Err(err) => {
                    let Some(MetadataValue::Bytes(value)) = err.metadata().find_map(|metadata| metadata.get("input"))
                    else {
                        return Err(err);
                    };
                    if value.eq_ignore_ascii_case(b"always") {
                        Ok(Some(gix_ref::store::WriteReflog::Always))
                    } else {
                        let context = config::key::error(self, "Invalid configuration value");
                        Err(err.and_raise(context))
                    }
                }
                Ok(None) => Ok(None),
            }
        }
    }
}

mod check_stat {
    use gix_error::bail;

    use crate::{Result, bstr::ByteSlice, config, config::tree::core::CheckStat};

    impl CheckStat {
        /// Returns true if the full set of stat entries should be checked, and it's just as lenient as git.
        pub fn try_into_checkstat(&'static self, value: impl gix_utils::AsBStr) -> Result<bool> {
            let value = value.as_bstr();
            Ok(match value.as_bstr().as_bytes() {
                b"minimal" => false,
                b"default" => true,
                _ => {
                    bail!(config::key::error_with_value(
                        self,
                        "Invalid configuration value",
                        value,
                    ));
                }
            })
        }
    }
}

mod abbrev {
    use gix_error::ResultExt;

    use crate::{Result, config::tree::core::Abbrev};

    impl Abbrev {
        /// Convert the given `hex_len_str` into the amount of characters that a short hash should have.
        /// If `None` is returned, the correct value can be determined based on the amount of objects in the repo.
        pub fn try_into_abbreviation(
            &'static self,
            hex_len_str: impl gix_utils::AsBStr,
            object_hash: gix_hash::Kind,
        ) -> Result<Option<usize>> {
            let hex_len_str = hex_len_str.as_bstr();
            let max = object_hash.len_in_hex();
            let invalid = || {
                gix_error::message!("Invalid value for 'core.abbrev' = '{hex_len_str}'. It must be between 4 and {max}")
                    .validation_error()
            };
            if hex_len_str.eq_ignore_ascii_case(b"auto") {
                return Ok(None);
            }
            if let Some(gix_config::Boolean(false)) = gix_config::Boolean::from_text(hex_len_str) {
                return Ok(Some(max));
            }

            let value = gix_config::Integer::from_bytes::<usize>(hex_len_str).or_raise(invalid)?;
            if !(4..=max).contains(&value) {
                return Err(invalid());
            }
            Ok(Some(value))
        }
    }
}

/// Validation for `core` configuration keys.
pub mod validate {
    use crate::{Result, bstr::BStr, config::tree::keys};

    /// Validate values for [`super::RepositoryFormatVersion`].
    #[derive(Clone, Copy)]
    pub struct RepositoryFormatVersion;
    impl keys::Validate for RepositoryFormatVersion {
        fn validate(&self, value: &BStr) -> Result {
            super::Core::REPOSITORY_FORMAT_VERSION
                .try_into_repository_format_version(gix_config::Integer::from_bytes::<i64>(value).map(Some))?;
            Ok(())
        }
    }

    /// Validate values for [`super::Disambiguate`].
    #[derive(Clone, Copy)]
    pub struct Disambiguate;
    impl keys::Validate for Disambiguate {
        fn validate(&self, _value: &BStr) -> Result {
            #[cfg(feature = "revision")]
            super::Core::DISAMBIGUATE.try_into_object_kind_hint(_value)?;
            Ok(())
        }
    }

    /// Validate values for [`super::LogAllRefUpdates`].
    #[derive(Clone, Copy)]
    pub struct LogAllRefUpdates;
    impl keys::Validate for LogAllRefUpdates {
        fn validate(&self, value: &BStr) -> Result {
            super::Core::LOG_ALL_REF_UPDATES
                .try_into_ref_updates(gix_config::Boolean::try_from(value).map(|b| Some(b.0)))?;
            Ok(())
        }
    }

    /// Validate values for [`super::CheckStat`].
    #[derive(Clone, Copy)]
    pub struct CheckStat;
    impl keys::Validate for CheckStat {
        fn validate(&self, value: &BStr) -> Result {
            super::Core::CHECK_STAT.try_into_checkstat(value)?;
            Ok(())
        }
    }

    /// Validate values for [`super::Abbrev`].
    #[derive(Clone, Copy)]
    pub struct Abbrev;
    impl keys::Validate for Abbrev {
        fn validate(&self, value: &BStr) -> Result {
            // The keys::Validate trait API doesn't take a hash kind, and passing one through
            // would touch ~50 impl sites. The repo-aware check with the actual hash runs in
            // config::cache::util::parse_core_abbrev, so here we just use Kind::longest()
            // to allow the most permissive upper bound.
            super::Core::ABBREV.try_into_abbreviation(value, gix_hash::Kind::longest())?;
            Ok(())
        }
    }

    /// Validate values for [`super::SharedRepository`].
    #[derive(Clone, Copy)]
    pub struct SharedRepository;
    impl keys::Validate for SharedRepository {
        fn validate(&self, value: &BStr) -> Result {
            super::Core::SHARED_REPOSITORY.try_into_shared_repository(Some(value))?;
            Ok(())
        }
    }

    /// Validate values for [`super::Fsync`].
    #[derive(Clone, Copy)]
    pub struct Fsync;
    impl keys::Validate for Fsync {
        fn validate(&self, value: &BStr) -> Result {
            super::Core::FSYNC.try_into_components(value)?;
            Ok(())
        }
    }

    /// Validate values for [`super::FsyncMethod`].
    #[derive(Clone, Copy)]
    pub struct FsyncMethod;
    impl keys::Validate for FsyncMethod {
        fn validate(&self, value: &BStr) -> Result {
            super::Core::FSYNC_METHOD.try_into_method(value)?;
            Ok(())
        }
    }

    /// Validate values for [`super::SafeCrlf`].
    #[cfg(feature = "attributes")]
    #[derive(Clone, Copy)]
    pub struct SafeCrlf;
    #[cfg(feature = "attributes")]
    impl keys::Validate for SafeCrlf {
        fn validate(&self, value: &BStr) -> Result {
            super::Core::SAFE_CRLF.try_into_safecrlf(value)?;
            Ok(())
        }
    }

    /// Validate values for [`super::AutoCrlf`].
    #[cfg(feature = "attributes")]
    #[derive(Clone, Copy)]
    pub struct AutoCrlf;
    #[cfg(feature = "attributes")]
    impl keys::Validate for AutoCrlf {
        fn validate(&self, value: &BStr) -> Result {
            super::Core::AUTO_CRLF.try_into_autocrlf(value)?;
            Ok(())
        }
    }

    /// Validate values for [`super::Eol`].
    #[cfg(feature = "attributes")]
    #[derive(Clone, Copy)]
    pub struct Eol;
    #[cfg(feature = "attributes")]
    impl keys::Validate for Eol {
        fn validate(&self, value: &BStr) -> Result {
            super::Core::EOL.try_into_eol(value)?;
            Ok(())
        }
    }

    /// Validate values for [`super::CheckRoundTripEncoding`].
    #[cfg(feature = "attributes")]
    #[derive(Clone, Copy)]
    pub struct CheckRoundTripEncoding;
    #[cfg(feature = "attributes")]
    impl keys::Validate for CheckRoundTripEncoding {
        fn validate(&self, value: &BStr) -> Result {
            super::Core::CHECK_ROUND_TRIP_ENCODING.try_into_encodings(Some(value))?;
            Ok(())
        }
    }
}
