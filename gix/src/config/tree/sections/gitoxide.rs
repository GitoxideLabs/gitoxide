use crate::{
    config,
    config::tree::{Gitoxide, Key, Section, keys},
};

impl Gitoxide {
    /// The `gitoxide.allow` section.
    pub const ALLOW: Allow = Allow;
    /// The `gitoxide.author` section.
    pub const AUTHOR: Author = Author;
    /// The `gitoxide.core` section.
    pub const CORE: Core = Core;
    /// The `gitoxide.commit` section.
    pub const COMMIT: Commit = Commit;
    /// The `gitoxide.committer` section.
    pub const COMMITTER: Committer = Committer;
    /// The `gitoxide.credentials` section.
    pub const CREDENTIALS: Credentials = Credentials;
    /// The `gitoxide.fsmonitor` section.
    pub const FS_MONITOR: FsMonitor = FsMonitor;
    /// The `gitoxide.http` section.
    pub const HTTP: Http = Http;
    /// The `gitoxide.https` section.
    pub const HTTPS: Https = Https;
    /// The `gitoxide.objects` section.
    pub const OBJECTS: Objects = Objects;
    /// The `gitoxide.ssh` section.
    pub const SSH: Ssh = Ssh;
    /// The `gitoxide.user` section.
    pub const USER: User = User;
    /// The `gitoxide.pathspec` section.
    pub const PATHSPEC: Pathspec = Pathspec;

    /// The `gitoxide.userAgent` Key.
    pub const USER_AGENT: keys::Any = keys::Any::new("userAgent", &config::Tree::GITOXIDE).with_note(
        "The user agent presented on the git protocol layer, serving as fallback for when no `http.userAgent` is set",
    );

    /// The `gitoxide.term` key. Mainly used for supporting building an editor command, Git style.
    pub const TERM: keys::Any = keys::Any::new("term", &config::Tree::GITOXIDE).with_environment_override("TERM");
    /// The `gitoxide.visual` key. Mainly used for supporting building an editor command, Git style.
    pub const VISUAL: keys::Program =
        keys::Program::new_program("visual", &config::Tree::GITOXIDE).with_environment_override("VISUAL");
    /// The `gitoxide.editor` key. Mainly used for supporting building an editor command, Git style.
    pub const EDITOR: keys::Program =
        keys::Program::new_program("editor", &config::Tree::GITOXIDE).with_environment_override("EDITOR");

    /// The `gitoxide.tracePacket` Key.
    pub const TRACE_PACKET: keys::Boolean = keys::Boolean::new_boolean("tracePacket", &config::Tree::GITOXIDE)
        .with_environment_override("GIT_TRACE_PACKET");
    /// The `gitoxide.parsePrecious` Key.
    pub const PARSE_PRECIOUS: keys::Boolean = keys::Boolean::new_boolean("parsePrecious", &config::Tree::GITOXIDE)
        .with_environment_override("GIX_PARSE_PRECIOUS");
}

impl Section for Gitoxide {
    fn name(&self) -> &str {
        "gitoxide"
    }

    fn keys(&self) -> &[&dyn Key] {
        &[
            &Self::USER_AGENT,
            &Self::TERM,
            &Self::VISUAL,
            &Self::EDITOR,
            &Self::TRACE_PACKET,
            &Self::PARSE_PRECIOUS,
        ]
    }

    fn sub_sections(&self) -> &[&dyn Section] {
        &[
            &Self::ALLOW,
            &Self::AUTHOR,
            &Self::CORE,
            &Self::COMMIT,
            &Self::COMMITTER,
            &Self::CREDENTIALS,
            &Self::FS_MONITOR,
            &Self::HTTP,
            &Self::HTTPS,
            &Self::OBJECTS,
            &Self::SSH,
            &Self::USER,
            &Self::PATHSPEC,
        ]
    }
}

mod subsections {
    use crate::{
        Result,
        bstr::ByteSlice,
        config::{
            Tree,
            tree::{Gitoxide, Key, Section, http, keys},
        },
    };

    /// The `gitoxide.fsmonitor` sub-section.
    ///
    /// Limits accept non-negative Git integers up to `i64::MAX`; counts and byte sizes must also fit in `usize`.
    #[derive(Copy, Clone, Default)]
    pub struct FsMonitor;

    impl FsMonitor {
        /// The default number of connection retries after the initial attempt.
        pub const CONNECT_RETRIES_DEFAULT: usize = 100;
        /// The default delay between connection retries, in milliseconds.
        pub const CONNECT_RETRY_DELAY_DEFAULT: u64 = 50;
        /// The default Unix socket read and write timeout, in milliseconds.
        pub const SOCKET_TIMEOUT_DEFAULT: u64 = 30_000;
        /// The default maximum combined daemon response payload, in bytes.
        pub const MAX_RESPONSE_SIZE_DEFAULT: usize = 64 * 1024 * 1024;

        /// The `gitoxide.fsmonitor.allowExternalCommands` key.
        ///
        /// Set to false to use only already-running daemons for status. Defaults to true,
        /// permitting configured hooks and daemon startup.
        pub const ALLOW_EXTERNAL_COMMANDS: keys::Boolean =
            keys::Boolean::new_boolean("allowExternalCommands", &Gitoxide::FS_MONITOR).with_default(b"true");

        /// The `gitoxide.fsmonitor.connectRetries` key.
        ///
        /// Retry at most this many times after starting the daemon or finding a busy Windows pipe.
        /// Defaults to 100; zero leaves only the initial connection attempt in either case.
        pub const CONNECT_RETRIES: keys::UnsignedInteger =
            keys::UnsignedInteger::new_unsigned_integer("connectRetries", &Gitoxide::FS_MONITOR).with_default(b"100");

        /// The `gitoxide.fsmonitor.connectRetryDelay` key.
        ///
        /// Delay between daemon connection retries, in milliseconds. Defaults to 50; zero retries immediately.
        pub const CONNECT_RETRY_DELAY: keys::UnsignedInteger =
            keys::UnsignedInteger::new_unsigned_integer("connectRetryDelay", &Gitoxide::FS_MONITOR).with_default(b"50");

        /// The `gitoxide.fsmonitor.socketTimeout` key.
        ///
        /// Timeout for each Unix socket read and write, in milliseconds. Defaults to 30000; zero disables
        /// the timeout. Windows named pipes retain synchronous blocking I/O regardless of this value.
        pub const SOCKET_TIMEOUT: keys::UnsignedInteger =
            keys::UnsignedInteger::new_unsigned_integer("socketTimeout", &Gitoxide::FS_MONITOR).with_default(b"30000");

        /// The `gitoxide.fsmonitor.maxResponseSize` key.
        ///
        /// Maximum combined daemon response payload, including the token, in bytes. Defaults to 64 MiB.
        /// Larger responses fall back to a full scan; zero rejects every nonempty payload.
        /// Git's `k`, `m` and `g` suffixes apply.
        pub const MAX_RESPONSE_SIZE: keys::UnsignedInteger =
            keys::UnsignedInteger::new_unsigned_integer("maxResponseSize", &Gitoxide::FS_MONITOR).with_default(b"64m");

        /// The default number of reported paths above which a checkpoint write is requested, matching Git.
        pub const FORCE_UPDATE_THRESHOLD_DEFAULT: usize = 100;
        /// The `gitoxide.fsmonitor.forceUpdateThreshold` key.
        ///
        /// Request index writeback when a successful incremental response contains more than this many paths.
        /// Counts include duplicate, untracked and ignored paths. Zero forces a write for every nonempty
        /// incremental response; token-only responses do not independently request a write.
        pub const FORCE_UPDATE_THRESHOLD: keys::UnsignedInteger =
            keys::UnsignedInteger::new_unsigned_integer("forceUpdateThreshold", &Gitoxide::FS_MONITOR)
                .with_default(b"100");
    }

    impl Section for FsMonitor {
        fn name(&self) -> &str {
            "fsmonitor"
        }

        fn keys(&self) -> &[&dyn Key] {
            &[
                &Self::ALLOW_EXTERNAL_COMMANDS,
                &Self::CONNECT_RETRIES,
                &Self::CONNECT_RETRY_DELAY,
                &Self::SOCKET_TIMEOUT,
                &Self::MAX_RESPONSE_SIZE,
                &Self::FORCE_UPDATE_THRESHOLD,
            ]
        }

        fn parent(&self) -> Option<&dyn Section> {
            Some(&Tree::GITOXIDE)
        }
    }

    /// The `Core` sub-section.
    #[derive(Copy, Clone, Default)]
    pub struct Core;

    /// The `gitoxide.core.refsNamespace` key.
    pub type RefsNamespace = keys::Any<super::validate::RefsNamespace>;
    /// A path to an alternate index file.
    pub type IndexFile = keys::Any<super::validate::NonEmptyPath>;

    impl RefsNamespace {
        /// Derive the negotiation algorithm identified by `name`, case-sensitively.
        pub fn try_into_refs_namespace(&'static self, name: impl gix_utils::AsBStr) -> Result<gix_ref::Namespace> {
            use gix_error::ResultExt;

            let name = name.as_bstr();
            gix_ref::namespace::expand(name.as_bstr())
                .or_raise(|| crate::config::key::error_with_value(self, "Invalid reference namespace", name))
        }
    }

    impl Core {
        /// The `gitoxide.core.defaultPackCacheMemoryLimit` key.
        pub const DEFAULT_PACK_CACHE_MEMORY_LIMIT: keys::UnsignedInteger =
            keys::UnsignedInteger::new_unsigned_integer("defaultPackCacheMemoryLimit", &Gitoxide::CORE).with_note(
                "If unset, we default to 96MB memory cap for the default 64 slot LRU cache for object deltas.",
            );
        /// The `gitoxide.core.useNsec` key.
        pub const USE_NSEC: keys::Boolean = keys::Boolean::new_boolean("useNsec", &Gitoxide::CORE)
            .with_note("A runtime version of the USE_NSEC build flag.");

        /// The `gitoxide.core.useStdev` key.
        pub const USE_STDEV: keys::Boolean = keys::Boolean::new_boolean("useStdev", &Gitoxide::CORE)
            .with_note("A runtime version of the USE_STDEV build flag.");

        /// Bypass the untracked cache for this run.
        pub const DISABLE_UNTRACKED_CACHE: keys::Boolean =
            keys::Boolean::new_boolean("disableUntrackedCache", &Gitoxide::CORE)
                .with_environment_override("GIT_DISABLE_UNTRACKED_CACHE");

        /// The `gitoxide.core.ioThreads` key limits shared status workers. Zero uses the logical core count.
        /// Index decoding uses `index.threads` independently.
        pub const IO_THREADS: keys::UnsignedInteger =
            keys::UnsignedInteger::new_unsigned_integer("ioThreads", &Gitoxide::CORE);

        /// The `gitoxide.core.optionalLocks` key controls optional writes such as refreshing the index during status.
        pub const OPTIONAL_LOCKS: keys::Boolean = keys::Boolean::new_boolean("optionalLocks", &Gitoxide::CORE)
            .with_default(b"true")
            .with_environment_override("GIT_OPTIONAL_LOCKS");

        /// The `gitoxide.core.protectWindows` key.
        pub const PROTECT_WINDOWS: keys::Boolean = keys::Boolean::new_boolean("protectWindows", &Gitoxide::CORE)
            .with_note("enable protections that are enabled by default on Windows");

        /// The `gitoxide.core.shallowFile` key.
        pub const SHALLOW_FILE: keys::Path = keys::Path::new_path("shallowFile", &Gitoxide::CORE)
            .with_default(b"shallow")
            .with_environment_override("GIT_SHALLOW_FILE")
            .with_note("Overrides the shallow boundary for read-only operations. Repository fetch does not support this override.")
            .with_deviation(
                "relative file paths will always be made relative to the git-common-dir, whereas `git` keeps them as is.",
            );

        /// The `gitoxide.core.indexFile` key, which selects an alternate index file.
        ///
        /// `GIT_INDEX_FILE` is mapped to this key when environment overrides are enabled and takes precedence over
        /// configured values. Relative configured paths use the private Git directory; relative `GIT_INDEX_FILE`
        /// values use the current directory captured when opening. The selected path is always made absolute,
        /// without canonicalization or requiring the file to exist. An empty value is invalid.
        pub const INDEX_FILE: IndexFile =
            keys::Any::new_with_validate("indexFile", &Gitoxide::CORE, super::validate::NonEmptyPath)
            .with_environment_override("GIT_INDEX_FILE")
            .with_deviation(
                "Git has no configuration key for an alternate index. Relative configured paths use the private Git directory. Relative GIT_INDEX_FILE values are anchored to the current directory captured when opening, whereas Git keeps them relative to the process's current directory on each use.",
            );

        /// The `gitoxide.core.filterProcessDelay` key (default `true`).
        ///
        /// It controls whether or not long running filter driver processes can use the 'delay' capability.
        pub const FILTER_PROCESS_DELAY: keys::Boolean =
            keys::Boolean::new_boolean("filterProcessDelay", &Gitoxide::CORE);

        /// The `gitoxide.core.externalCommandStderr` key (default `true`).
        ///
        /// If `true`, the default, `stderr` of worktree filter programs, or any other git-context bearing command
        /// invoked will be inherited.
        /// If `false`, it will be suppressed completely.
        pub const EXTERNAL_COMMAND_STDERR: keys::Boolean =
            keys::Boolean::new_boolean("externalCommandStderr", &Gitoxide::CORE)
                .with_environment_override("GIX_EXTERNAL_COMMAND_STDERR");

        /// The `gitoxide.core.refsNamespace` key.
        ///
        /// It selects the reference namespace used when opening or reloading a repository. Namespaces let multiple
        /// logical repositories share the same object database without exposing or overwriting each other's branches
        /// and tags. For example, in namespace `foo`, the logical reference `refs/heads/main` is read from and written
        /// to `refs/namespaces/foo/refs/heads/main`, with the namespace hidden from returned reference names.
        ///
        /// Only reference access is scoped; the object database, configuration, and worktree remain shared. If unset,
        /// references are accessed without a namespace. When repository-local environment variables are permitted,
        /// `GIT_NAMESPACE` overrides this key and accepts the same syntax. Slash-separated values form nested
        /// namespaces, so `foo/bar` expands to `refs/namespaces/foo/refs/namespaces/bar/`.
        pub const REFS_NAMESPACE: RefsNamespace =
            keys::Any::new_with_validate("refsNamespace", &Gitoxide::CORE, super::validate::RefsNamespace)
                .with_environment_override("GIT_NAMESPACE");
    }

    impl Section for Core {
        fn name(&self) -> &str {
            "core"
        }

        fn keys(&self) -> &[&dyn Key] {
            &[
                &Self::DEFAULT_PACK_CACHE_MEMORY_LIMIT,
                &Self::USE_NSEC,
                &Self::USE_STDEV,
                &Self::DISABLE_UNTRACKED_CACHE,
                &Self::IO_THREADS,
                &Self::OPTIONAL_LOCKS,
                &Self::SHALLOW_FILE,
                &Self::INDEX_FILE,
                &Self::PROTECT_WINDOWS,
                &Self::FILTER_PROCESS_DELAY,
                &Self::EXTERNAL_COMMAND_STDERR,
                &Self::REFS_NAMESPACE,
            ]
        }

        fn parent(&self) -> Option<&dyn Section> {
            Some(&Tree::GITOXIDE)
        }
    }

    /// The `Http` sub-section.
    #[derive(Copy, Clone, Default)]
    pub struct Http;

    impl Http {
        /// The `gitoxide.http.proxy` key.
        pub const PROXY: keys::String =
            keys::String::new_string("proxy", &Gitoxide::HTTP).with_environment_override("http_proxy");
        /// The `gitoxide.http.allProxy` key.
        pub const ALL_PROXY: keys::String = keys::String::new_string("allProxy", &Gitoxide::HTTP)
            .with_environment_override("all_proxy")
            .with_note("fallback environment is `ALL_PROXY`");
        /// The `gitoxide.http.verbose` key.
        ///
        /// If set, curl will be configured to log verbosely.
        pub const VERBOSE: keys::Boolean = keys::Boolean::new_boolean("verbose", &Gitoxide::HTTP)
            .with_environment_override("GIT_CURL_VERBOSE")
            .with_deviation("we parse it as boolean for convenience (infallible) but git only checks the presence");
        /// The `gitoxide.http.noProxy` key.
        pub const NO_PROXY: keys::String = keys::String::new_string("noProxy", &Gitoxide::HTTP)
            .with_environment_override("no_proxy")
            .with_note("fallback environment is `NO_PROXY`");
        /// The `gitoxide.http.connectTimeout` key.
        pub const CONNECT_TIMEOUT: keys::DurationInMilliseconds =
            keys::DurationInMilliseconds::new_duration("connectTimeout", &Gitoxide::HTTP).with_note(
                "entirely new, and in milliseconds, to describe how long to wait until a connection attempt is aborted",
            );
        /// The `gitoxide.http.sslVersionMin` key.
        pub const SSL_VERSION_MIN: http::SslVersion =
            http::SslVersion::new_ssl_version("sslVersionMin", &Gitoxide::HTTP).with_note(
                "entirely new to set the lower bound for the allowed ssl version range. Overwrites the min bound of `http.sslVersion` if set. Min and Max must be set to become effective.",
            );
        /// The `gitoxide.http.sslVersionMax` key.
        pub const SSL_VERSION_MAX: http::SslVersion =
            http::SslVersion::new_ssl_version("sslVersionMax", &Gitoxide::HTTP).with_note(
                "entirely new to set the upper bound for the allowed ssl version range. Overwrites the max bound of `http.sslVersion` if set. Min and Max must be set to become effective.",
            );
        /// The `gitoxide.http.sslNoVerify` key.
        ///
        /// If set, disable SSL verification. Using this is discouraged as it can lead to
        /// various security risks. An example where this may be needed is when an internal
        /// git server uses a self-signed certificate and the user accepts the associated security risks.
        pub const SSL_NO_VERIFY: keys::Boolean = keys::Boolean::new_boolean("sslNoVerify", &Gitoxide::HTTP)
            .with_environment_override("GIT_SSL_NO_VERIFY")
            .with_note("used to disable SSL verification. When this is enabled it takes priority over http.sslVerify");
        /// The `gitoxide.http.proxyAuthMethod` key.
        pub const PROXY_AUTH_METHOD: http::ProxyAuthMethod =
            http::ProxyAuthMethod::new_proxy_auth_method("proxyAuthMethod", &Gitoxide::HTTP)
                .with_environment_override("GIT_HTTP_PROXY_AUTHMETHOD");
    }

    impl Section for Http {
        fn name(&self) -> &str {
            "http"
        }

        fn keys(&self) -> &[&dyn Key] {
            &[
                &Self::PROXY,
                &Self::ALL_PROXY,
                &Self::VERBOSE,
                &Self::NO_PROXY,
                &Self::CONNECT_TIMEOUT,
                &Self::SSL_VERSION_MIN,
                &Self::SSL_VERSION_MAX,
                &Self::SSL_NO_VERIFY,
                &Self::PROXY_AUTH_METHOD,
            ]
        }

        fn parent(&self) -> Option<&dyn Section> {
            Some(&Tree::GITOXIDE)
        }
    }

    /// The `Https` sub-section.
    #[derive(Copy, Clone, Default)]
    pub struct Https;

    impl Https {
        /// The `gitoxide.https.proxy` key.
        pub const PROXY: keys::String = keys::String::new_string("proxy", &Gitoxide::HTTPS)
            .with_environment_override("HTTPS_PROXY")
            .with_note("fallback environment variable is `https_proxy`");
    }

    impl Section for Https {
        fn name(&self) -> &str {
            "https"
        }

        fn keys(&self) -> &[&dyn Key] {
            &[&Self::PROXY]
        }

        fn parent(&self) -> Option<&dyn Section> {
            Some(&Tree::GITOXIDE)
        }
    }

    /// The `allow` sub-section.
    #[derive(Copy, Clone, Default)]
    pub struct Allow;

    /// The `gitoxide.allow.protocolFromUser` key.
    pub type ProtocolFromUser = keys::Boolean;

    impl Allow {
        /// The `gitoxide.allow.protocol` key, mapped from `GIT_ALLOW_PROTOCOL`.
        pub const PROTOCOL: keys::Any =
            keys::Any::new("protocol", &Gitoxide::ALLOW).with_environment_override("GIT_ALLOW_PROTOCOL");
        /// The `gitoxide.allow.protocolFromUser` key.
        pub const PROTOCOL_FROM_USER: ProtocolFromUser =
            ProtocolFromUser::new_boolean("protocolFromUser", &Gitoxide::ALLOW)
                .with_environment_override("GIT_PROTOCOL_FROM_USER");
    }

    impl Section for Allow {
        fn name(&self) -> &str {
            "allow"
        }

        fn keys(&self) -> &[&dyn Key] {
            &[&Self::PROTOCOL, &Self::PROTOCOL_FROM_USER]
        }

        fn parent(&self) -> Option<&dyn Section> {
            Some(&Tree::GITOXIDE)
        }
    }

    /// The `author` sub-section.
    #[derive(Copy, Clone, Default)]
    pub struct Author;

    impl Author {
        /// The `gitoxide.author.nameFallback` key, used after `author.name` and `user.name`.
        pub const NAME_FALLBACK: keys::Any = keys::Any::new("nameFallback", &Gitoxide::AUTHOR);
        /// The `gitoxide.author.emailFallback` key, used after `author.email` and `user.email`.
        pub const EMAIL_FALLBACK: keys::Any = keys::Any::new("emailFallback", &Gitoxide::AUTHOR);
    }

    impl Section for Author {
        fn name(&self) -> &str {
            "author"
        }

        fn keys(&self) -> &[&dyn Key] {
            &[&Self::NAME_FALLBACK, &Self::EMAIL_FALLBACK]
        }

        fn parent(&self) -> Option<&dyn Section> {
            Some(&Tree::GITOXIDE)
        }
    }

    /// The `user` sub-section.
    #[derive(Copy, Clone, Default)]
    pub struct User;

    impl User {
        /// The `gitoxide.user.emailFallback` key, populated from `EMAIL`.
        ///
        /// It is tried after `user.email` and before author- or committer-specific fallbacks.
        pub const EMAIL_FALLBACK: keys::Any =
            keys::Any::new("emailFallback", &Gitoxide::USER).with_environment_override("EMAIL");
    }

    impl Section for User {
        fn name(&self) -> &str {
            "user"
        }

        fn keys(&self) -> &[&dyn Key] {
            &[&Self::EMAIL_FALLBACK]
        }

        fn parent(&self) -> Option<&dyn Section> {
            Some(&Tree::GITOXIDE)
        }
    }

    /// The `ssh` sub-section.
    #[derive(Copy, Clone, Default)]
    pub struct Ssh;

    impl Ssh {
        /// The `gitoxide.ssh.commandWithoutShellFallback` key.
        pub const COMMAND_WITHOUT_SHELL_FALLBACK: keys::Executable =
            keys::Executable::new_executable("commandWithoutShellFallback", &Gitoxide::SSH)
                .with_environment_override("GIT_SSH")
                .with_note("is always executed without shell and treated as fallback");
    }

    impl Section for Ssh {
        fn name(&self) -> &str {
            "ssh"
        }

        fn keys(&self) -> &[&dyn Key] {
            &[&Self::COMMAND_WITHOUT_SHELL_FALLBACK]
        }

        fn parent(&self) -> Option<&dyn Section> {
            Some(&Tree::GITOXIDE)
        }
    }

    /// The `pathspec` sub-section.
    #[derive(Copy, Clone, Default)]
    pub struct Pathspec;

    impl Pathspec {
        /// The `gitoxide.pathspec.glob` key.
        pub const GLOB: keys::Boolean = keys::Boolean::new_boolean("glob", &Gitoxide::PATHSPEC)
            .with_environment_override("GIT_GLOB_PATHSPECS")
            .with_note("pathspec wildcards don't match the slash character, then needing '**' to get past them");
        /// The `gitoxide.pathspec.noglob` key.
        pub const NOGLOB: keys::Boolean = keys::Boolean::new_boolean("noglob", &Gitoxide::PATHSPEC)
            .with_environment_override("GIT_NOGLOB_PATHSPECS")
            .with_note("Enable literal matching for glob patterns, effectively disabling globbing");
        /// The `gitoxide.pathspec.literal` key.
        pub const LITERAL: keys::Boolean = keys::Boolean::new_boolean("literal", &Gitoxide::PATHSPEC)
            .with_environment_override("GIT_LITERAL_PATHSPECS")
            .with_note("Make the entire spec used verbatim, the only way to get ':()name' verbatim for instance");
        /// The `gitoxide.pathspec.icase` key.
        pub const ICASE: keys::Boolean = keys::Boolean::new_boolean("icase", &Gitoxide::PATHSPEC)
            .with_environment_override("GIT_ICASE_PATHSPECS")
            .with_note("Compare string in a case-insensitive manner");
        /// The `gitoxide.pathspec.inheritIgnoreCase` key, defaulting to `true` if unspecified.
        /// If set, pathspecs will automatically be match case-insensitively if the underlying filesystem is configured that way.
        pub const INHERIT_IGNORE_CASE: keys::Boolean =
            keys::Boolean::new_boolean("inheritIgnoreCase", &Gitoxide::PATHSPEC)
                .with_note("Inherit `core.ignoreCase` for defaults in pathspecs");
        /// The default value for `gitoxide.pathspec.inheritIgnoreCase`.
        pub const INHERIT_IGNORE_CASE_DEFAULT: bool = true;
    }

    impl Section for Pathspec {
        fn name(&self) -> &str {
            "pathspec"
        }

        fn keys(&self) -> &[&dyn Key] {
            &[
                &Self::GLOB,
                &Self::NOGLOB,
                &Self::LITERAL,
                &Self::ICASE,
                &Self::INHERIT_IGNORE_CASE,
            ]
        }

        fn parent(&self) -> Option<&dyn Section> {
            Some(&Tree::GITOXIDE)
        }
    }

    /// The `objects` sub-section.
    #[derive(Copy, Clone, Default)]
    pub struct Objects;

    impl Objects {
        /// The `gitoxide.objects.cacheLimit` key.
        ///
        /// Sets the memory limit in bytes for caching fully decoded Git objects, separate from the
        /// pack delta-base cache (`core.deltaBaseCacheLimit`). Git size suffixes are accepted, for
        /// example `16m` for 16 MiB.
        ///
        /// The cache is disabled if this key is unset or set to `0`. Use `GIX_OBJECT_CACHE_MEMORY`
        /// to override the configured value.
        pub const CACHE_LIMIT: keys::UnsignedInteger =
            keys::UnsignedInteger::new_unsigned_integer("cacheLimit", &Gitoxide::OBJECTS)
                .with_note("If unset or 0, there is no object cache")
                .with_environment_override("GIX_OBJECT_CACHE_MEMORY");

        /// The `gitoxide.objects.maxDecodeWorkspaceBytes` key.
        ///
        /// Caps required decoded payload bytes, not allocated capacity or total memory. For a loose
        /// object, this is the inflated payload. Pack lookup counts one payload for a direct entry
        /// or a cache hit for the requested object, or two slots sized for the largest object in the
        /// resolved delta chain plus all its inflated instructions. Delta-tree traversal counts the
        /// inflated root payload or the parent, inflated instructions, and result of one delta task.
        /// See [`gix_pack::data::DecodeLimits::max_decode_workspace_bytes`] for details.
        ///
        /// A value of 0 disables the limit. If unset, the limit is 64 MiB with reduced trust and absent with full trust.
        /// Git size suffixes are accepted. This setting is independent of `gitoxide.objects.maxPackEntryBytes`
        /// and `core.bigFileThreshold`.
        pub const MAX_DECODE_WORKSPACE_BYTES: keys::UnsignedInteger =
            keys::UnsignedInteger::new_unsigned_integer("maxDecodeWorkspaceBytes", &Gitoxide::OBJECTS);

        /// The `gitoxide.objects.maxPackEntryBytes` key.
        ///
        /// Caps the inflated bytes of each pack entry, including a delta's instructions.
        /// A value of 0 disables the limit. If unset, the limit is 64 MiB with reduced trust and absent with full trust.
        /// Git size suffixes are accepted.
        pub const MAX_PACK_ENTRY_BYTES: keys::UnsignedInteger =
            keys::UnsignedInteger::new_unsigned_integer("maxPackEntryBytes", &Gitoxide::OBJECTS);

        /// Resolve decode workspace and pack entry size limits from configuration overrides alone.
        ///
        /// `trust` sets the default for each limit not specified in `overrides`: 64 MiB for
        /// [`gix_sec::Trust::Reduced`] and no limit for [`gix_sec::Trust::Full`].
        ///
        /// `overrides` contains configuration assignments in `key=value` form,
        /// which are trusted at either trust level.
        pub fn decode_limits_from_overrides(
            trust: gix_sec::Trust,
            overrides: &[crate::bstr::BString],
        ) -> crate::Result<gix_pack::data::DecodeLimits> {
            let source = gix_config::Source::Api;
            let mut config = gix_config::File::new(gix_config::file::Metadata::from(source));
            crate::config::overrides::append(&mut config, overrides, source, |_| None)?;
            Self::decode_limits(&config, trust, crate::config::section::is_trusted, false)
        }

        pub(crate) fn decode_limits(
            config: &gix_config::File,
            trust: gix_sec::Trust,
            filter: fn(&gix_config::file::Metadata) -> bool,
            lenient: bool,
        ) -> crate::Result<gix_pack::data::DecodeLimits> {
            use crate::config::cache::util::ApplyLeniency;

            let fallback = (trust == gix_sec::Trust::Reduced).then_some(64 * 1024 * 1024);
            let limit = |key: &'static keys::UnsignedInteger| {
                key.try_into_u64(config.integer_filter(*key, filter))
                    .with_leniency(lenient)
                    .map(|configured| configured.or(fallback).filter(|size| *size != 0))
            };
            Ok(gix_pack::data::DecodeLimits {
                max_entry_bytes: limit(&Self::MAX_PACK_ENTRY_BYTES)?,
                max_decode_workspace_bytes: limit(&Self::MAX_DECODE_WORKSPACE_BYTES)?,
            })
        }

        /// The `gitoxide.objects.refreshAfter` key.
        pub const REFRESH_AFTER: keys::DurationInMilliseconds =
            keys::DurationInMilliseconds::new_duration("refreshAfter", &Gitoxide::OBJECTS)
                .with_default(b"1000")
                .with_note(
                    "The minimum age of the last successful object database refresh before another object miss may refresh it, in milliseconds; 0 refreshes strictly on every miss",
                );
        /// The `gitoxide.objects.replaceRefBase` key.
        ///
        /// The ref name prefix used to find replacement objects when opening a repository. The part
        /// of the ref name after the prefix is the original object's hexadecimal ID, and the ref
        /// points to the replacement object.
        ///
        /// Defaults to `refs/replace/` and can be overridden with `GIT_REPLACE_REF_BASE`. This key
        /// is ignored when replacement refs are disabled.
        pub const REPLACE_REF_BASE: keys::Any = keys::Any::new("replaceRefBase", &Gitoxide::OBJECTS)
            .with_default(b"refs/replace/")
            .with_environment_override("GIT_REPLACE_REF_BASE");
    }

    impl Section for Objects {
        fn name(&self) -> &str {
            "objects"
        }

        fn keys(&self) -> &[&dyn Key] {
            &[
                &Self::CACHE_LIMIT,
                &Self::MAX_DECODE_WORKSPACE_BYTES,
                &Self::MAX_PACK_ENTRY_BYTES,
                &Self::REFRESH_AFTER,
                &Self::REPLACE_REF_BASE,
            ]
        }

        fn parent(&self) -> Option<&dyn Section> {
            Some(&Tree::GITOXIDE)
        }
    }

    /// The `committer` sub-section.
    #[derive(Copy, Clone, Default)]
    pub struct Committer;

    impl Committer {
        /// The `gitoxide.committer.nameFallback` key.
        ///
        /// It is tried after `committer.name` and `user.name`.
        pub const NAME_FALLBACK: keys::Any = keys::Any::new("nameFallback", &Gitoxide::COMMITTER);
        /// The `gitoxide.committer.emailFallback` key.
        ///
        /// It is tried after `committer.email` and `user.email`.
        pub const EMAIL_FALLBACK: keys::Any = keys::Any::new("emailFallback", &Gitoxide::COMMITTER);
    }

    impl Section for Committer {
        fn name(&self) -> &str {
            "committer"
        }

        fn keys(&self) -> &[&dyn Key] {
            &[&Self::NAME_FALLBACK, &Self::EMAIL_FALLBACK]
        }

        fn parent(&self) -> Option<&dyn Section> {
            Some(&Tree::GITOXIDE)
        }
    }

    /// The `credentials` sub-section.
    #[derive(Copy, Clone, Default)]
    pub struct Credentials;
    impl Credentials {
        /// The `gitoxide.credentials.terminalPrompt` key.
        pub const TERMINAL_PROMPT: keys::Boolean = keys::Boolean::new_boolean("terminalPrompt", &Gitoxide::CREDENTIALS)
            .with_note("This is a custom addition to provide an alternative to the respective environment variable.")
            .with_environment_override("GIT_TERMINAL_PROMPT");

        /// The `gitoxide.credentials.helperStderr` key to control what happens with the credential helpers `stderr`.
        ///
        /// If `true`, the default, `stderr` of credential helper programs will be inherited, just like with `git`.
        /// If `false`, will be suppressed completely.
        pub const HELPER_STDERR: keys::Boolean = keys::Boolean::new_boolean("helperStderr", &Gitoxide::CREDENTIALS)
            .with_environment_override("GIX_CREDENTIALS_HELPER_STDERR");
    }

    impl Section for Credentials {
        fn name(&self) -> &str {
            "credentials"
        }

        fn keys(&self) -> &[&dyn Key] {
            &[&Self::TERMINAL_PROMPT, &Self::HELPER_STDERR]
        }

        fn parent(&self) -> Option<&dyn Section> {
            Some(&Tree::GITOXIDE)
        }
    }

    /// The `commit` sub-section.
    #[derive(Copy, Clone, Default)]
    pub struct Commit;

    impl Commit {
        /// The `gitoxide.commit.authorDate` key.
        pub const AUTHOR_DATE: keys::Any =
            keys::Any::new("authorDate", &Gitoxide::COMMIT).with_environment_override("GIT_AUTHOR_DATE");
        /// The `gitoxide.commit.committerDate` key.
        pub const COMMITTER_DATE: keys::Any =
            keys::Any::new("committerDate", &Gitoxide::COMMIT).with_environment_override("GIT_COMMITTER_DATE");
    }

    impl Section for Commit {
        fn name(&self) -> &str {
            "commit"
        }

        fn keys(&self) -> &[&dyn Key] {
            &[]
        }

        fn parent(&self) -> Option<&dyn Section> {
            Some(&Tree::GITOXIDE)
        }
    }
}
pub use subsections::{
    Allow, Author, Commit, Committer, Core, Credentials, FsMonitor, Http, Https, Objects, Pathspec, Ssh, User,
};

pub mod validate {
    use gix_error::bail;

    use crate::{Result, bstr::BStr, config::tree::keys::Validate};

    #[derive(Clone, Copy)]
    pub struct RefsNamespace;
    impl Validate for RefsNamespace {
        fn validate(&self, value: &BStr) -> Result {
            super::Core::REFS_NAMESPACE.try_into_refs_namespace(value)?;
            Ok(())
        }
    }

    #[derive(Clone, Copy)]
    pub struct NonEmptyPath;
    impl Validate for NonEmptyPath {
        fn validate(&self, value: &BStr) -> Result {
            if value.is_empty() {
                bail!(gix_error::validation("index file path must not be empty"));
            }
            Ok(())
        }
    }
}
