use std::path::PathBuf;

use gix_error::{ResultExt, bail, validation};
#[cfg(feature = "async-network-client")]
use gix_transport::client::async_io::Transport;
#[cfg(feature = "blocking-network-client")]
use gix_transport::client::blocking_io::Transport;
use gix_utils::AsBStr;

use crate::{
    Result,
    bstr::{BStr, BString},
    remote::{self, url::Location},
};

type ConfigureRemoteFn = Box<dyn FnMut(crate::Remote<'_>) -> Result<crate::Remote<'_>>>;
#[cfg(any(feature = "async-network-client", feature = "blocking-network-client"))]
type ConfigureConnectionFn = Box<dyn FnMut(&mut remote::Connection<'_, '_, '_, Box<dyn Transport + Send>>) -> Result>;

/// Infer a single directory name for a clone from the original spelling of a URL or local repository path.
///
/// Use [`gix_url::Url::repository_basename()`], append `.git` for bare clones, then collapse whitespace and
/// control characters. Empty or unsafe names are rejected.
///
/// # Deviation
///
/// Unlike Git, this never falls back to the host and rejects inferred names that alias `.git` on NTFS or HFS+.
/// Specify a destination explicitly in these cases.
pub fn destination_from_url(url: impl AsBStr, kind: crate::create::Kind) -> Result<PathBuf> {
    let url = gix_url::parse(url)?;
    let Some(name) = url.repository_basename() else {
        bail!(validation(
            "Could not infer a clone destination directory. Specify a destination explicitly"
        ));
    };

    let mut name = name.to_vec();
    if matches!(kind, crate::create::Kind::Bare) {
        name.extend_from_slice(b".git");
    }
    let destination = crate::bstr::join(b" ", name.split(|&byte| byte <= b' ').filter(|part| !part.is_empty()));
    gix_validate::path::component(
        destination.as_bstr(),
        None,
        gix_validate::path::component::Options {
            protect_windows: cfg!(windows),
            ..Default::default()
        },
    )
    .or_raise(|| validation("Refusing unsafe clone destination directory. Specify a destination explicitly"))?;
    gix_path::from_bstring(destination)
}

/// A utility to collect configuration on how to fetch from a remote and initiate a fetch operation. It will delete the newly
/// created repository on when dropped without successfully finishing a fetch.
#[must_use]
pub struct PrepareFetch {
    /// A freshly initialized repository which is owned by us, or `None` if it was handed to the user
    repo: Option<crate::Repository>,
    /// The explicit remote name for the clone. If `None`, use `clone.defaultRemoteName`, or `origin` if that key is unset.
    /// The value read from `clone.defaultRemoteName` must be a valid symbolic remote name; otherwise the fetch fails.
    remote_name: Option<remote::Name>,
    /// Additional config `values` that are applied in-memory before starting the fetch process.
    config_overrides: Vec<BString>,
    /// A function to configure a remote prior to fetching a pack.
    configure_remote: Option<ConfigureRemoteFn>,
    /// A function to configure a connection before using it.
    #[cfg(any(feature = "async-network-client", feature = "blocking-network-client"))]
    configure_connection: Option<ConfigureConnectionFn>,
    /// Options for preparing a fetch operation.
    #[cfg(any(feature = "async-network-client", feature = "blocking-network-client"))]
    fetch_options: remote::ref_map::Options,
    /// The clone source, retaining the spelling used for URL rewrites and config.
    #[cfg_attr(not(feature = "blocking-network-client"), allow(dead_code))]
    url: Location,
    /// How to handle shallow clones
    #[cfg_attr(not(feature = "blocking-network-client"), allow(dead_code))]
    shallow: remote::fetch::Shallow,
    /// The name of the reference to fetch. If `None`, the reference pointed to by `HEAD` will be checked out.
    #[cfg_attr(not(feature = "blocking-network-client"), allow(dead_code))]
    ref_name: Option<gix_ref::PartialName>,
    /// The single revision to fetch and check out with a detached `HEAD`.
    #[cfg_attr(not(feature = "blocking-network-client"), allow(dead_code))]
    revision: Option<gix_refspec::RefSpec>,
    /// If `true`, drop removes the entire worktree. Otherwise leave it alone.
    remove_worktree_on_drop: bool,
}

/// Errors returned by [`PrepareFetch::with_revision()`].
pub mod with_revision {
    /// An invalid revision for a single-revision clone.
    #[derive(Debug)]
    #[expect(missing_docs)]
    pub enum Error {
        Parse(gix_error::Error),
        Invalid { revision: crate::bstr::BString },
    }

    impl std::fmt::Display for Error {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            match self {
                Error::Parse(err) => err.fmt(f),
                Error::Invalid { revision } => write!(
                    f,
                    "A clone revision must be HEAD, a full reference name, or a full object ID, got {revision:?}"
                ),
            }
        }
    }

    impl std::error::Error for Error {
        fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
            match self {
                Error::Parse(err) => Some(err),
                Error::Invalid { .. } => Some(const { &gix_error::ClassificationMarker::VALIDATION }),
            }
        }
    }

    impl From<gix_error::Exn<gix_error::Message>> for Error {
        fn from(err: gix_error::Exn<gix_error::Message>) -> Self {
            Error::Parse(err.into_error())
        }
    }
}

/// Instantiation
impl PrepareFetch {
    /// Create a new repository at `path` with `create_opts` which is ready to clone from `url`, possibly after making additional adjustments to
    /// configuration and settings.
    /// Initialization honors template settings as described in [`ThreadSafeRepository::init_opts()`][crate::ThreadSafeRepository::init_opts()].
    ///
    /// Pass the original URL bytes: rewrite rules match this spelling, and clone saves it in the remote's config.
    /// A bare filesystem path is first made absolute without resolving symlinks for matching and saving.
    /// Convert native paths with [`crate::path::into_bstr()`].
    ///
    /// [`Kind::Bare`][crate::create::Kind::Bare] uses Git's bare-clone branch layout and omits the default fetch and upstream
    /// configuration. [`Kind::WithWorktree`][crate::create::Kind::WithWorktree] with `fetch_only()` clones without a checkout.
    /// Explicit refspecs supplied through [`Self::configure_remote()`] are still honored and persisted.
    /// For bare clones that callback receives no default refspecs; leaving it empty uses the bare
    /// branch mapping for the initial fetch only.
    ///
    /// Note that this is merely a handle to perform the actual connection to the remote, and if any of it fails the freshly initialized repository
    /// will be removed automatically as soon as this instance drops.
    ///
    /// # Deviation
    ///
    /// Unlike `git clone`, repository-local environment overrides such as `GIT_WORK_TREE` and `GIT_INDEX_FILE` are ignored.
    /// This prevents cloning from a Git hook from writing the clone's index or files into the caller's repository.
    /// Editor and notes preferences (`GIT_EDITOR` and `GIT_NOTES_REF`) are still honored.
    ///
    /// Similar to `git`, a missing user name and email configuration is not terminal and we will fill it in with dummy values. However,
    /// instead of deriving values from the system, ours are hardcoded to indicate what happened.
    pub fn new(
        url: impl AsBStr,
        path: impl AsRef<std::path::Path>,
        kind: crate::create::Kind,
        create_opts: crate::create::Options,
        open_opts: crate::open::Options,
    ) -> Result<Self> {
        Self::new_inner(url.as_bstr(), path.as_ref(), kind, create_opts, open_opts)
    }
    fn new_inner(
        input: &BStr,
        path: &std::path::Path,
        kind: crate::create::Kind,
        mut create_opts: crate::create::Options,
        open_opts: crate::open::Options,
    ) -> Result<Self> {
        let mut url = gix_url::parse(input)?;
        // Keep inherited repository paths from redirecting this clone into the caller's repository.
        let mut open_opts = open_opts.without_repository_environment_overrides();

        if create_opts.destination_must_be_empty.is_none() {
            create_opts.destination_must_be_empty = Some(true);
        }

        let git_dir = match kind {
            crate::create::Kind::WithWorktree => path.join(gix_discover::DOT_GIT_DIR),
            crate::create::Kind::Bare => path.to_owned(),
        };
        let config = crate::config(Some(&git_dir), &open_opts)?;
        if crate::config::cache::util::config_bool_opt(
            &config,
            &crate::config::tree::Core::SYMLINKS,
            "core.symlinks",
            open_opts.lenient_config,
        )? == Some(false)
        {
            open_opts.api_config_overrides.push("core.symlinks=false".into());
        }

        // Capture this before init_opts creates `.git`, otherwise the check below would see our own files.
        let remove_worktree_on_drop = match std::fs::read_dir(path) {
            Ok(mut entries) => entries.next().is_none(),
            // Non-existent destinations will be created by init_opts.
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => true,
            // If we can't verify emptiness, keep cleanup conservative and leave the destination untouched.
            Err(_) => false,
        };

        // Clones adopt the remote's object format, so `init.defaultObjectFormat` doesn't apply.
        let mut repo =
            crate::ThreadSafeRepository::create_and_open(path, kind, create_opts, open_opts)?.to_thread_local();
        let current_dir = repo.options.current_dir_or_empty();
        let original = if url.scheme == gix_url::Scheme::File
            && url.serialize_alternative_form
            && !gix_path::is_absolute(gix_path::from_byte_slice(input)?)
        {
            let prefix = gix_path::to_unix_separators_on_windows(gix_path::into_bstr(current_dir)?);
            gix_path::join_bstr_unix_pathsep(prefix, input).into_owned()
        } else {
            input.to_owned()
        };
        url.canonicalize(current_dir).or_raise(|| {
            gix_error::message!(
                "Failed to turn the relative file url {:?} into an absolute one",
                url.to_bstring()
            )
        })?;
        repo.committer_or_set_generic_fallback()?;
        Ok(PrepareFetch {
            url: Location::new(original, url),
            #[cfg(any(feature = "async-network-client", feature = "blocking-network-client"))]
            fetch_options: Default::default(),
            repo: Some(repo),
            config_overrides: Vec::new(),
            remote_name: None,
            configure_remote: None,
            #[cfg(any(feature = "async-network-client", feature = "blocking-network-client"))]
            configure_connection: None,
            shallow: remote::fetch::Shallow::NoChange,
            ref_name: None,
            revision: None,
            remove_worktree_on_drop,
        })
    }
}

/// A utility to collect configuration on how to perform a checkout into a working tree.
/// Dropping it before [`Self::main_worktree()`] returns `Ok` deletes an initially empty clone destination.
/// Interruption alone returns `Ok` with the fetched repository and a partial checkout outcome; callers must check
/// the interrupt flag to determine whether checkout completed. The repository and partial worktree are retained
/// so checkout can be completed without fetching again. Destinations with pre-existing files are always retained.
#[must_use]
#[cfg(feature = "worktree-mutation")]
#[derive(Debug)]
pub struct PrepareCheckout {
    /// A freshly initialized repository owned by us, or `None` once returned to the caller, including after interruption.
    pub(self) repo: Option<crate::Repository>,
    /// If `true`, drop removes the entire worktree. Otherwise leave it alone.
    pub(self) remove_worktree_on_drop: bool,
    /// Literal environment overrides for checkout filter children.
    pub(self) command_environment: Vec<(std::ffi::OsString, std::ffi::OsString)>,
}

fn cleanup_clone_destination_on_drop(repo: &crate::Repository, remove_worktree_on_drop: bool) {
    let path_to_remove = if remove_worktree_on_drop {
        Some(repo.workdir().unwrap_or_else(|| repo.path()))
    } else {
        // The destination held pre-existing user files. Leave everything, including the `.git` we created,
        // so the user can inspect or clean up the partially cloned repository with Git tooling.
        None
    };
    if let Some(path_to_remove) = path_to_remove {
        std::fs::remove_dir_all(path_to_remove).ok();
    }
}

// This module encapsulates functionality that works with both feature toggles. Can be combined with `fetch`
// once async and clone are a thing.
#[cfg(any(feature = "async-network-client", feature = "blocking-network-client"))]
mod access_feat {
    use super::Transport;
    use crate::Result;
    use crate::clone::PrepareFetch;

    /// Builder
    impl PrepareFetch {
        /// Set a callback to use for configuring the connection to use right before connecting to the remote.
        ///
        /// It is most commonly used for custom configuration.
        // TODO: tests
        pub fn configure_connection(
            mut self,
            f: impl FnMut(&mut crate::remote::Connection<'_, '_, '_, Box<dyn Transport + Send>>) -> Result + 'static,
        ) -> Self {
            self.configure_connection = Some(Box::new(f));
            self
        }

        /// Set additional options to adjust parts of the fetch operation that are not affected by the git configuration.
        pub fn with_fetch_options(mut self, opts: crate::remote::ref_map::Options) -> Self {
            self.fetch_options = opts;
            self
        }
    }
}

///
#[cfg(any(feature = "async-network-client-async-std", feature = "blocking-network-client"))]
pub mod fetch;

mod access;

///
#[cfg(feature = "worktree-mutation")]
pub mod checkout;
