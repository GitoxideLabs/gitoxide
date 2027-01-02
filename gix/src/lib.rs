//! This crate provides the [`Repository`] abstraction which serves as a hub into all the functionality of git.
//!
//! It's powerful and won't sacrifice performance while still increasing convenience compared to using the sub-crates
//! individually. Sometimes it may hide complexity under the assumption that the performance difference doesn't matter
//! for all but the fewest tools out there, which would be using the underlying crates directly or file an issue.
//!
//! ## Example
//!
//! This is merely an introduction, for more see the respective [`Repository`] methods.
//! ```
//! # fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
//! # mod doctest { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/doctest.rs")); }
//! # let repo_dir = doctest::basic_repo_dir()?;
//! # let repo = doctest::open_repo(repo_dir)?;
//! let head = repo.head_commit()?;
//!
//! assert_eq!(repo.head_name()?.expect("born").shorten(), "main");
//! assert_eq!(head.decode()?.message, "c2\n");
//! assert_eq!(repo.head_tree_id()?, head.tree_id()?);
//! # Ok(()) }
//! ```
//!
//! ### The Trust Model
//!
//! By default, `gix` determines the initial [trust level](sec::Trust) by checking whether the repository
//! is owned by the current user. When opening a repository directly, use [`open::Options::with_trust()`]
//! to supply a trust level you have already determined. This skips the initial ownership check but still
//! considers `safe.directory` and the ownership of the final worktree. Pass `None` to use the default.
//!
//! With `safe.bareRepository=explicit` in system, global or command configuration, upward discovery
//! reduces trust for bare repositories even when owned by the current user or listed in `safe.directory`.
//! Strict discovery rejects these candidates before loading repository configuration. A reduced-trust `gix` handle
//! still supports inspecting references.
//! Git directories named `.git` or below `.git/modules` or `.git/worktrees` are exempt. Direct [`open()`]
//! and selection via `GIT_DIR` are explicit. The default, `all`, leaves ownership checks unchanged.
//! The `safe.bareRepository` and `safe.directory` policies are resolved without repository configuration or
//! repository context for conditional includes.
//!
//! Use [`open::Options::with_enforced_trust()`] only as an I/O optimization when you already know that
//! the repository and its configured worktree are trustworthy. It sets the final trust level, skipping
//! repository and worktree ownership checks, `safe.bareRepository` and `safe.directory` approval.
//!
//! Configuration sections carry their own trust level. Sensitive configuration reads, such as lookups
//! of executable paths, can filter out untrusted sources without rejecting the repository outright.
//! To reject repositories whose final trust level is [`Reduced`](sec::Trust::Reduced), set
//! [`open::Options::bail_if_untrusted()`] to `true`.
//!
//! ### The prelude and extensions
//!
//! With `use gix::prelude::*` you should be ready to go as it pulls in various extension traits to make functionality
//! available on objects that may use it.
//!
//! The method signatures are still complex and may require various arguments for configuration and cache control.
//!
//! Most extensions to existing objects provide an `obj_with_extension.attach(&repo).an_easier_version_of_a_method()` for simpler
//! call signatures.
//!
//! ### Errors
//!
//! Fallible APIs defined by this crate use [`Result<T>`], including iterator items and callbacks.
//! [`Error`] implements [`std::error::Error`] and preserves underlying causes, classifications, and diagnostic metadata.
//! Use [`Error::downcast_any_ref()`] to inspect concrete causes. Re-exported plumbing APIs and implementations of
//! external traits retain the error types required by those APIs.
//!
//! Applications can use `gix::Result` and `gix::Error` for their own errors as well. The [`error`] module re-exports
//! error helpers, extension traits, and macros, so no separate `gix-error` dependency is needed:
//!
//! ```
//! use gix::{Result, error::{ResultExt, message}};
//!
//! fn open_repository(path: impl Into<std::path::PathBuf>) -> Result<gix::Repository> {
//!     gix::open(path).or_raise(|| message("Could not open repository"))
//! }
//! ```
//!
//! ### `ThreadSafe` Mode
//!
//! By default, the [`Repository`] isn't `Sync` and thus can't be used in certain contexts which require the `Sync` trait.
//!
//! To help with this, convert it with [`Repository::into_sync()`] into a [`ThreadSafeRepository`].
//!
//! ### Object-Access Performance
//!
//! Accessing objects quickly is the bread-and-butter of working with git, right after accessing references. Hence it's vital
//! to understand which cache levels exist and how to leverage them.
//!
//! When accessing an object, the first cache that's queried is a  memory-capped LRU object cache, mapping their id to data and kind.
//! It has to be specifically enabled on a [`Repository`].
//! On miss, the object is looked up and if a pack is hit, there is a small fixed-size cache for delta-base objects.
//!
//! In scenarios where the same objects are accessed multiple times, the object cache can be useful and is to be configured specifically
//! using the [`Repository::object_cache_size()`] method.
//!
//! Use the `cache-efficiency-debug` cargo feature to learn how efficient the cache actually is - it's easy to end up with lowered
//! performance if the cache is not hit in 50% of the time.
//!
//! ### Terminology
//!
//! #### `WorkingTree` and `WorkTree`
//!
//! When reading the documentation of the canonical gix-worktree program one gets the impression work tree and working tree are used
//! interchangeably. We use the term _work tree_ only and try to do so consistently as its shorter and assumed to be the same.
//!
//! ### Plumbing Crates
//!
//! To make using  _sub-crates_ and their types easier, these are re-exported into the root of this crate. Here we list how to access nested plumbing
//! crates which are otherwise harder to discover:
//!
//! **`gix::`**
//! * [`odb`]
//!   * [`pack`][odb::pack]
//! * [`protocol`]
//!   * [`transport`][protocol::transport]
//!     * [`packetline`][protocol::transport::packetline]
//!
//! ### `libgit2` API to `gix`
//!
//! This doc-aliases are used to help finding methods under a possibly changed name. Just search in the docs.
//! Entering `git2` into the search field will also surface all methods with such annotations.
//!
//! What follows is a list of methods you might be missing, along with workarounds if available.
//! * [`git2::Repository::open_bare()`](https://docs.rs/git2/*/git2/struct.Repository.html#method.open_bare) ➡ ❌ - use [`open()`] and discard if it is not bare.
//! * [`git2::build::CheckoutBuilder::disable_filters()`](https://docs.rs/git2/*/git2/build/struct.CheckoutBuilder.html#method.disable_filters) ➡ ❌ *(filters are always applied during checkouts)*
//! * [`git2::Repository::submodule_status()`](https://docs.rs/git2/*/git2/struct.Repository.html#method.submodule_status) ➡ [`Submodule::state()`] - status provides more information and conveniences though, and an actual worktree status isn't performed.
//!
//! #### Integrity checks
//!
//! `git2` by default performs integrity checks via [`strict_hash_verification()`](https://docs.rs/git2/latest/git2/opts/fn.strict_hash_verification.html) and
//! [`strict_object_creation`](https://docs.rs/git2/latest/git2/opts/fn.strict_object_creation.html) which `gitoxide` *currently* **does not have**.
//!
//! ### Feature Flags
#![cfg_attr(
    all(doc, feature = "document-features"),
    doc = ::document_features::document_features!()
)]
#![cfg_attr(all(doc, feature = "document-features"), feature(doc_cfg))]
#![deny(missing_docs, unsafe_code)]

// Re-exports to make this a potential one-stop shop crate avoiding people from having to reference various crates themselves.
// This also means that their major version changes affect our major version, but that's alright as we directly expose their
// APIs/instances anyway.
pub use gix_actor as actor;
#[cfg(feature = "attributes")]
pub use gix_attributes as attrs;
#[cfg(feature = "blame")]
pub use gix_blame as blame;
#[cfg(feature = "command")]
pub use gix_command as command;
pub use gix_commitgraph as commitgraph;
#[cfg(feature = "credentials")]
pub use gix_credentials as credentials;
pub use gix_date as date;
#[cfg(feature = "dirwalk")]
pub use gix_dir as dir;
pub use gix_error as error;
/// Filesystem utilities re-exported from `gix-fs`.
#[gix_macros::unstable(since = "2023-04-16")]
pub use gix_fs as fs;
#[cfg(feature = "fsck")]
pub use gix_fsck as fsck;
#[cfg(feature = "fsmonitor")]
pub use gix_fsmonitor as fsmonitor;
pub use gix_glob as glob;
pub use gix_hash as hash;
pub use gix_hashtable as hashtable;
#[cfg(feature = "excludes")]
pub use gix_ignore as ignore;
#[doc(inline)]
#[cfg(feature = "index")]
pub use gix_index as index;
pub use gix_lock as lock;
#[cfg(feature = "credentials")]
pub use gix_negotiate as negotiate;
pub use gix_object as objs;
pub use gix_object::bstr;
pub use gix_odb as odb;
pub use gix_parallel as parallel;
use gix_parallel::OwnShared;
#[cfg(feature = "credentials")]
pub use gix_prompt as prompt;
pub use gix_protocol as protocol;
pub use gix_quote as quote;
pub use gix_ref as refs;
pub use gix_refspec as refspec;
pub use gix_revwalk as revwalk;
pub use gix_sec as sec;
pub use gix_tempfile as tempfile;
pub use gix_trace as trace;
pub use gix_traverse as traverse;
pub use gix_url as url;
#[doc(inline)]
pub use gix_url::Url;
pub use gix_utils as utils;
pub use gix_utils::progress::{Count, DynNestedProgress, NestedProgress, Progress};
pub use gix_validate as validate;
pub use gix_zlib as zlib;
pub use hash::{ObjectId, oid};

pub use gix_error::{Error, Exn, ExnMessageResult, ExnResult, Result};

pub mod interrupt;

mod ext;
///
pub mod prelude;

#[cfg(feature = "excludes")]
mod attribute_stack;

///
pub mod path;

/// The standard type for a store to handle git references.
pub type RefStore = gix_ref::file::Store;
/// A handle for finding objects in an object database, abstracting away caches for thread-local use.
pub type OdbHandle = gix_odb::memory::Proxy<gix_odb::Handle>;
/// A handle for finding objects in an object database, abstracting away caches for moving across threads.
pub type OdbHandleArc = gix_odb::memory::Proxy<gix_odb::HandleArc>;

/// A way to access git configuration
pub(crate) type Config = OwnShared<gix_config::File>;

mod types;
#[cfg(any(feature = "excludes", feature = "attributes"))]
pub use types::AttributeStack;
pub use types::{
    Blob, Commit, Head, HeadOwned, Id, Object, ObjectDetached, Reference, Remote, Repository, Tag,
    ThreadSafeRepository, Tree, Worktree,
};
#[cfg(feature = "attributes")]
pub use types::{Pathspec, PathspecDetached, Submodule};

#[cfg(feature = "dirwalk")]
pub mod clean;
///
pub mod clone;
pub mod commit;
///
#[cfg(feature = "dirwalk")]
pub mod dirwalk;
#[cfg(feature = "worktree-mutation")]
pub mod discard;
pub mod head;
#[cfg(feature = "command")]
pub use gix_hook as hook;
pub mod id;
pub mod object;
#[cfg(feature = "attributes")]
pub mod pathspec;
pub mod reference;
pub mod repository;
#[cfg(feature = "attributes")]
pub mod submodule;
pub mod tag;

///
pub mod progress;
///
pub mod push;

///
pub mod diff;

///
#[cfg(feature = "merge")]
pub mod merge;

/// Try to open a git repository in `directory` and search upwards through its parents until one is found,
/// using default trust options which matters in case the found repository isn't owned by the current user.
///
/// For details, see [`ThreadSafeRepository::discover()`].
///
/// # Note
///
/// **The discovered repository might not be suitable for any operation that requires authentication with remotes**
/// as it doesn't see the relevant git configuration.
///
/// To achieve that, one has to [enable `git_binary` configuration](https://github.com/GitoxideLabs/gitoxide/blob/9723e1addf52cc336d59322de039ea0537cdca36/src/plumbing/main.rs#L86)
/// in the open-options and use [`ThreadSafeRepository::discover_opts()`] instead. Alternatively, it might be well-known
/// that the tool is going to run in a neatly configured environment without relying on bundled configuration.
///
/// # Examples
///
/// ```
/// # fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
/// # mod doctest { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/doctest.rs")); }
/// # let repo_dir = doctest::basic_repo_dir()?;
/// let repo = doctest::discover_repo(repo_dir.join("some/very/deeply/nested/subdir"))?;
///
/// assert_eq!(repo.kind(), gix::repository::Kind::Common);
/// assert_eq!(repo.head_name()?.expect("born").shorten(), "main");
/// assert!(repo.workdir_path("this").expect("non-bare").is_file());
/// # Ok(()) }
/// ```
pub fn discover(directory: impl AsRef<std::path::Path>) -> Result<Repository> {
    ThreadSafeRepository::discover(directory).map(Into::into)
}

/// Search upwards from `directory` for a Git repository and open it with `open_options`, regardless of its trust level.
/// The search does not apply environment overrides to discovery.
///
/// [`discover::upwards::Options::trust`] determines whether a repository meets the search's trust requirements.
/// Use [`discover::upwards::TrustPolicy::Assume`] to skip ownership checks during the search.
/// Once a repository is found, its discovered trust is used as initial trust for opening unless overridden by
/// [`open::Options::with_trust()`] or [`open::Options::with_enforced_trust()`]. Unless trust is enforced,
/// opening still considers `safe.bareRepository`, `safe.directory` and the ownership of the final worktree.
pub fn discover_opts(
    directory: impl AsRef<std::path::Path>,
    options: discover::upwards::Options<'_>,
    open_options: open::Options,
) -> Result<Repository> {
    discover::discover_with_open_options(directory.as_ref(), options, open_options, false)
}

/// Open the repository selected by `GIT_DIR`, or search upwards from `directory`.
/// Like Git, ignore environment ceilings that are outside the ancestors of the starting directory.
///
/// For details, see [`ThreadSafeRepository::discover_with_environment_overrides_opts()`].
pub fn discover_with_environment_overrides(directory: impl AsRef<std::path::Path>) -> Result<Repository> {
    ThreadSafeRepository::discover_with_environment_overrides(directory).map(Into::into)
}

/// Open the repository selected by `GIT_DIR`, or search upwards from `directory`, using `open_options` in either case.
///
/// This honors the environment overrides described in [`ThreadSafeRepository::discover_with_environment_overrides_opts()`].
/// If `GIT_DIR` is set, there is no upward search and `options` do not apply. The selected repository is opened
/// using ownership-derived trust unless `open_options` supplies trust explicitly. Otherwise, trust follows the
/// same policy as [`discover_opts()`].
pub fn discover_with_environment_overrides_opts(
    directory: impl AsRef<std::path::Path>,
    options: discover::upwards::Options<'_>,
    open_options: open::Options,
) -> Result<Repository> {
    discover::discover_with_open_options(directory.as_ref(), options, open_options, true)
}

/// Try to open a git repository directly from the environment.
///
/// See [`ThreadSafeRepository::open_with_environment_overrides()`].
pub fn open_with_environment_overrides(directory: impl Into<std::path::PathBuf>) -> Result<Repository> {
    ThreadSafeRepository::open_with_environment_overrides(directory, |options, _| options).map(Into::into)
}

/// See [`ThreadSafeRepository::init()`], but returns a [`Repository`] instead.
///
/// # Examples
///
/// ```
/// # fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
/// # mod doctest { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/doctest.rs")); }
/// # let dir = doctest::tempdir()?;
/// let repo = gix::init(dir.path())?;
///
/// assert!(repo.git_dir().is_dir());
/// assert!(repo.head_name()?.is_some());
/// assert!(repo.head()?.is_unborn());
/// # Ok(()) }
/// ```
pub fn init(directory: impl AsRef<std::path::Path>) -> Result<Repository> {
    ThreadSafeRepository::init(directory, create::Kind::WithWorktree, create::Options::default()).map(Into::into)
}

/// See [`ThreadSafeRepository::init()`], but returns a [`Repository`] instead.
pub fn init_bare(directory: impl AsRef<std::path::Path>) -> Result<Repository> {
    ThreadSafeRepository::init(directory, create::Kind::Bare, create::Options::default()).map(Into::into)
}

/// Create a platform for configuring a bare clone from `url` to the local `path`, using default options for opening it (but
/// amended with using configuration from the git installation to ensure all authentication options are honored).
///
/// Like `git clone --bare`, branches are stored in `refs/heads/`, with no default fetch refspec,
/// remote-tracking `HEAD`, or branch upstream configuration. For a non-bare clone without checkout
/// (like `git clone --no-checkout`), use [`prepare_clone()`] followed by `PrepareFetch::fetch_only()`
/// with the `blocking-network-client` or `async-network-client-async-std` feature enabled.
/// This creates `path/.git` and fetches the repository without populating the working tree.
///
/// See [`clone::PrepareFetch::new()`] for a function to take full control over all options.
pub fn prepare_clone_bare(
    url: impl gix_utils::AsBStr,
    path: impl AsRef<std::path::Path>,
) -> Result<clone::PrepareFetch> {
    clone::PrepareFetch::new(
        url,
        path,
        create::Kind::Bare,
        create::Options::default(),
        open_opts_with_git_binary_config(),
    )
}

/// Create a platform for configuring a clone with main working tree from `url` to the local `path`, using default options for opening it
/// (but amended with using configuration from the git installation to ensure all authentication options are honored).
///
/// See [`clone::PrepareFetch::new()`] for a function to take full control over all options.
pub fn prepare_clone(url: impl gix_utils::AsBStr, path: impl AsRef<std::path::Path>) -> Result<clone::PrepareFetch> {
    clone::PrepareFetch::new(
        url,
        path,
        create::Kind::WithWorktree,
        create::Options::default(),
        open_opts_with_git_binary_config(),
    )
}

fn open_opts_with_git_binary_config() -> open::Options {
    let mut opts = open::Options::default_for_level(gix_sec::Trust::Full);
    opts.permissions.config.git_binary = true;
    opts
}

/// See [`ThreadSafeRepository::open()`], but returns a [`Repository`] instead.
///
/// # Examples
///
/// ```
/// # fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
/// # mod doctest { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/doctest.rs")); }
/// # let repo_dir = doctest::basic_repo_dir()?;
/// let repo = doctest::open_repo(repo_dir)?;
///
/// assert_eq!(repo.head_name()?.expect("born").shorten(), "main");
/// assert_eq!(repo.head_commit()?.decode()?.message, "c2\n");
/// # Ok(()) }
/// ```
#[doc(alias = "git2")]
pub fn open(directory: impl Into<std::path::PathBuf>) -> Result<Repository> {
    ThreadSafeRepository::open(directory).map(Into::into)
}

/// See [`ThreadSafeRepository::open_opts()`], but returns a [`Repository`] instead.
#[doc(alias = "open_ext", alias = "git2")]
pub fn open_opts(directory: impl Into<std::path::PathBuf>, options: open::Options) -> Result<Repository> {
    ThreadSafeRepository::open_opts(directory, options).map(Into::into)
}

/// Load configuration available without an existing repository, using the configuration-related portions of `options`.
///
/// `git_dir` supplies context for `includeIf.gitdir` conditions and does not have to exist. Without it, these
/// conditions aren't matched. Repository-local and branch-dependent configuration isn't available at this stage.
/// Relative source paths use the working directory captured in `options` or the current directory at
/// the time of the call. Relative includes are resolved from the directory of the including file.
pub fn config(git_dir: Option<&std::path::Path>, options: &open::Options) -> Result<config::File> {
    use gix_error::{ResultExt, message};

    let current_dir = (options.current_dir.is_none() && options.permissions.config.includes)
        .then(|| gix_fs::current_dir(false))
        .transpose()
        .or_raise(|| message("Could not obtain the current directory"))?;
    let environment = options.permissions.env;
    let git_install_dir = path::install_dir().ok();
    let home = gix_path::env::home_dir().and_then(|home| environment.home.check_opt(home));
    config::cache::load(
        None,
        &mut Vec::new(),
        gix_config::file::includes::conditional::Context {
            git_dir,
            current_dir: options.current_dir.as_deref().or(current_dir.as_deref()),
            branch_name: None,
            hostname: Some(&gix_config::file::includes::conditional::hostname),
        },
        git_install_dir.as_deref(),
        home.as_deref(),
        options.git_installation_config_path.as_deref(),
        options.system_config_path.as_deref(),
        environment,
        options.permissions.config,
        options.lossy_config,
        options.lenient_config,
        &options.api_config_overrides,
        &options.cli_config_overrides,
        options.use_repository_local_environment,
        &mut |_| {},
    )
}

/// Return the path at which a configuration file is expected without a repository, selected by its source.
///
/// Supported sources are [`GitInstallation`](config::Source::GitInstallation), [`System`](config::Source::System),
/// [`Git`](config::Source::Git) (the XDG Git configuration), and [`User`](config::Source::User).
/// Path selection honors the configuration permissions, environment permissions and explicit paths in `options`,
/// just like [`config()`]. Disabled sources and sources without an available path return an error.
/// Relative paths use the current directory captured in `options` or the current directory when called.
///
/// With a repository, use [`Repository::config_path()`] to also resolve local and worktree configuration paths.
///
/// Use this to inspect, prepare or load the file before calling [`config_mut()`]. The file and its parent directories
/// do not have to exist. No configuration transaction is opened, no lock is acquired, and no directories are created.
/// Discovering the Git installation path, or the system path on Windows, may invoke Git.
pub fn config_path(source: config::Source, options: &open::Options) -> Result<std::path::PathBuf> {
    use gix_error::{OptionExt, ResultExt, bail, message};

    if !matches!(
        source,
        config::Source::GitInstallation | config::Source::System | config::Source::Git | config::Source::User
    ) {
        bail!("Configuration source {source:?} requires a repository or has no physical file");
    }
    let path = config::cache::source_path(
        source,
        options.git_installation_config_path.as_deref(),
        options.system_config_path.as_deref(),
        options.permissions.config,
        &mut config::Cache::make_source_env(options.permissions.env),
    )
    .ok_or_raise(|| message!("Configuration source {source:?} has no available path with these options"))?;
    Ok(match options.current_dir.as_deref() {
        _ if path.is_absolute() => path,
        Some(cwd) => cwd.join(path),
        None => std::env::current_dir()
            .or_raise(|| message("Could not obtain the current directory for a relative configuration path"))?
            .join(path),
    })
}

/// Lock and open one configuration file available without a repository, selected by its source.
///
/// The path is selected by [`config_path()`], which can be used to inspect or prepare the file before opening it.
///
/// The lock timeout comes from `core.configLockTimeout` in [`config(None, options)`](config()), honoring section filtering
/// and leniency, and defaults to one second. Includes and runtime overrides can affect the timeout, but the returned file
/// contains only the selected physical file, parsed strictly and losslessly even with `lossy_config` enabled.
///
/// Missing files start empty; their parent directories must already exist. Existing file permissions are preserved, and
/// new files apply `core.sharedRepository` from the same resolved configuration, honoring section filtering.
/// Invalid sharing policies return an error.
/// Dropping the transaction discards edits and releases its lock; [`commit()`](config::FileTransaction::commit()) writes
/// the file atomically without updating existing repository instances.
///
/// ```no_run
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let mut file = gix::config_mut(gix::config::Source::User, &gix::open::Options::default())?;
/// file.set_raw_value("user.name", "Ada Lovelace")?;
/// file.commit()?;
/// # Ok(()) }
/// ```
pub fn config_mut(source: config::Source, options: &open::Options) -> Result<config::FileTransaction> {
    use gix_error::{ResultExt, message};

    let path = config_path(source, options)?;
    let resolved = config(None, options).or_raise(|| message("Could not load global configuration"))?;
    let filter = options.filter_config_section.unwrap_or(config::section::is_trusted);
    let lock_mode = config::cache::access::config_lock_timeout(&resolved, options.lenient_config, filter)?;
    let shared_repository_permissions = config::file_mut::shared_repository_permissions(&resolved, filter)?;
    let sync_method = config::fsync::config_file_method(&resolved, options.lenient_config, filter)?;
    config::FileTransaction::open(
        path,
        source,
        gix_sec::Trust::Full,
        lock_mode,
        shared_repository_permissions,
        sync_method,
    )
}

///
pub mod create;

///
pub mod open;

///
pub mod config;

///
#[cfg(feature = "mailmap")]
pub mod mailmap;

///
#[cfg(feature = "notes")]
pub mod note;

///
pub mod worktree;

pub mod revision;

#[cfg(feature = "revision")]
pub mod contains;

#[cfg(feature = "attributes")]
pub mod filter;

///
pub mod remote;

///
pub mod init;

/// Not to be confused with 'status'.
pub mod state;

///
#[cfg(feature = "status")]
pub mod status;

#[cfg(feature = "notify")]
pub mod notify;

///
pub mod shallow;

///
pub mod discover;

pub mod env;
