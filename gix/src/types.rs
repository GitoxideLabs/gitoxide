use std::{
    cell::RefCell,
    path::{Path, PathBuf},
};

use gix_hash::ObjectId;
use gix_parallel::OwnShared;

use crate::{head, remote};

/// A worktree checkout containing the files of the repository in consumable form.
#[derive(Debug, Clone)]
pub struct Worktree<'repo> {
    pub(crate) parent: &'repo Repository,
    /// The root path of the checkout.
    pub(crate) path: &'repo std::path::Path,
}

/// The head reference, as created from looking at `.git/HEAD`, able to represent all of its possible states.
///
/// Note that like [`Reference`], this type's data is snapshot of persisted state on disk.
// TODO(api): align with `HeadOwned` and make every variant connected by introducing `FulLRefName<'repo>`
//            to have provide all ref-name based functionality directly.
#[derive(Clone)]
pub struct Head<'repo> {
    /// One of various possible states for the HEAD reference
    pub(crate) kind: head::Kind<'repo>,
    /// The owning repository.
    pub(crate) repo: &'repo Repository,
}

/// An owned snapshot of [`Head`] that does not borrow a repository.
#[derive(Debug, Clone)]
pub enum HeadOwned {
    /// The existing reference the symbolic HEAD points to.
    Symbolic(gix_ref::Reference),
    /// The yet-to-be-created reference the symbolic HEAD refers to.
    Unborn(gix_ref::FullName),
    /// HEAD points directly to an object, not to a symbolic reference.
    Detached {
        /// The object to which HEAD points.
        target: ObjectId,
        /// The final target after peeling tags, if already known.
        peeled: Option<ObjectId>,
    },
}

/// An [`ObjectId`] with access to a repository.
#[derive(Clone, Copy)]
pub struct Id<'repo> {
    /// The actual object id
    pub(crate) inner: ObjectId,
    /// The owning repository.
    pub(crate) repo: &'repo Repository,
}

/// A decoded object with a reference to its owning repository.
#[derive(Clone)]
pub struct Object<'repo> {
    /// The id of the object
    pub id: ObjectId,
    /// The kind of the object
    pub kind: gix_object::Kind,
    /// The fully decoded object data
    pub data: Vec<u8>,
    /// The owning repository.
    pub(crate) repo: &'repo Repository,
}

impl Drop for Object<'_> {
    fn drop(&mut self) {
        self.repo.reuse_buffer(&mut self.data);
    }
}

/// A blob along with access to its owning repository.
#[derive(Clone)]
pub struct Blob<'repo> {
    /// The id of the tree
    pub id: ObjectId,
    /// The blob's data.
    pub data: Vec<u8>,
    /// The owning repository.
    pub(crate) repo: &'repo Repository,
}

impl Drop for Blob<'_> {
    fn drop(&mut self) {
        self.repo.reuse_buffer(&mut self.data);
    }
}

/// A decoded tree object with access to its owning repository.
#[derive(Clone)]
pub struct Tree<'repo> {
    /// Thek[ id of the tree
    pub id: ObjectId,
    /// The fully decoded tree data
    pub data: Vec<u8>,
    /// The owning repository.
    pub(crate) repo: &'repo Repository,
}

impl Drop for Tree<'_> {
    fn drop(&mut self) {
        self.repo.reuse_buffer(&mut self.data);
    }
}

/// A decoded tag object with access to its owning repository.
#[derive(Clone)]
pub struct Tag<'repo> {
    /// The id of the tree
    pub id: ObjectId,
    /// The fully decoded tag data
    pub data: Vec<u8>,
    /// The owning repository.
    pub(crate) repo: &'repo Repository,
}

impl Drop for Tag<'_> {
    fn drop(&mut self) {
        self.repo.reuse_buffer(&mut self.data);
    }
}

/// A decoded commit object with access to its owning repository.
#[derive(Clone)]
pub struct Commit<'repo> {
    /// The id of the commit
    pub id: ObjectId,
    /// The fully decoded commit data
    pub data: Vec<u8>,
    /// The owning repository.
    pub(crate) repo: &'repo Repository,
}

impl Drop for Commit<'_> {
    fn drop(&mut self) {
        self.repo.reuse_buffer(&mut self.data);
    }
}

/// A detached, self-contained object, without access to its source repository.
///
/// Use it if an `ObjectRef` should be sent over thread boundaries or stored in collections.
#[derive(Clone)]
pub struct ObjectDetached {
    /// The id of the object
    pub id: ObjectId,
    /// The kind of the object
    pub kind: gix_object::Kind,
    /// The fully decoded object data
    pub data: Vec<u8>,
}

/// A reference that points to an object or reference, with access to its source repository.
///
/// Note that these are snapshots and won't recognize if they are stale.
/// Equality, ordering, and hashing use the underlying reference's name, target, and cached peeled ID,
/// not the repository. Comparisons with [`gix_ref::Reference`] use the same fields; comparisons with
/// names or strings use only the name.
///
/// Access the underlying reference through [`inner()`](Self::inner) and [`inner_mut()`](Self::inner_mut).
/// Use [`detach()`](Self::detach) to take ownership of it.
/// Dropping a reference allows the repository to reuse its name and symbolic target storage.
pub struct Reference<'repo> {
    pub(crate) inner: Option<gix_ref::Reference>,
    pub(crate) name_from_freelist: bool,
    pub(crate) symbolic_target_from_freelist: bool,
    /// The owning repository.
    pub(crate) repo: &'repo Repository,
}

/// A thread-local handle to interact with a repository from a single thread.
///
/// It is `Send`, but **not** `Sync` - for the latter you can convert it using
/// [`Repository::into_sync()`].
///
/// Note that it clones itself so that it is empty, requiring the user to configure each clone separately, specifically
/// and explicitly. This is to have the fastest-possible default configuration available by default, but allow
/// those who experiment with workloads to get speed boosts of 2x or more.
///
/// ### `Send` only with `parallel` feature
///
/// When built with `default-features = false`, this type is **not** `Send`.
/// The minimal feature set to activate `Send` is `features = ["parallel"]`.
pub struct Repository {
    /// The reference store. If replaced, its Git directory and any separate common directory
    /// must remain absolute and point to the same directories selected when opening this repository.
    pub refs: crate::RefStore,
    /// The object database. If replaced, its root must remain absolute and point to the same
    /// object directory selected when opening this repository.
    pub objects: crate::OdbHandle,

    /// The worktree selected when the repository was opened, or `None` for a bare repository.
    pub(crate) work_tree: Option<PathBuf>,
    pub(crate) original: OriginalPaths,
    /// The index selected when the repository was opened, including any `gitoxide.core.indexFile` override.
    pub(crate) index_path: PathBuf,
    /// The path to the resolved common directory if this is a linked worktree repository or it is otherwise set.
    pub(crate) common_dir: Option<PathBuf>,
    /// A free-list of reusable backing buffers
    pub(crate) bufs: Option<RefCell<Vec<Vec<u8>>>>,
    /// A pre-assembled selection of often-accessed configuration values for quick access.
    pub(crate) config: crate::config::Cache,
    /// the options obtained when instantiating this repository.
    ///
    /// Particularly useful when following linked worktrees and instantiating new equally configured worktree repositories.
    pub(crate) options: crate::open::Options,
    #[cfg(feature = "index")]
    pub(crate) index: crate::worktree::IndexStorage,
    #[cfg(feature = "attributes")]
    pub(crate) modules: crate::submodule::ModulesFileStorage,
    pub(crate) shallow_commits: crate::shallow::CommitsStorage,
}

/// An instance with access to everything a git repository entails, best imagined as container implementing `Sync + Send` for _most_
/// for system resources required to interact with a `git` repository which are loaded in once the instance is created.
///
/// Use this type to reference it in a threaded context for creation the creation of a thread-local [`Repositories`][Repository].
///
/// Note that this type purposefully isn't very useful until it is converted into a thread-local repository with `to_thread_local()`,
/// it's merely meant to be able to exist in a `Sync` context.
///
/// Note that it can also cheaply be cloned, and it will retain references to all contained resources.
///
/// ### `Send` only with `parallel` feature
///
/// When built with `default-features = false`, this type is **not** `Send`.
/// The minimal feature set to activate `Send` is `features = ["parallel"]`.
pub struct ThreadSafeRepository {
    /// The reference store. If replaced, its Git directory and any separate common directory
    /// must remain absolute and point to the same directories selected when opening this repository.
    pub refs: crate::RefStore,
    /// The object database. If replaced, its root must remain absolute and point to the same
    /// object directory selected when opening this repository.
    pub objects: gix_parallel::OwnShared<gix_odb::Store>,
    /// The path to the worktree at which to find checked out files
    pub(crate) work_tree: Option<PathBuf>,
    pub(crate) original: OriginalPaths,
    /// The path to the index selected when the repository was opened.
    pub(crate) index_path: PathBuf,
    /// The path to the common directory if this is a linked worktree repository or it is otherwise set.
    pub(crate) common_dir: Option<PathBuf>,
    pub(crate) config: crate::config::Cache,
    /// options obtained when instantiating this repository for use when following linked worktrees.
    pub(crate) linked_worktree_options: crate::open::Options,
    /// The index of this instances worktree.
    #[cfg(feature = "index")]
    pub(crate) index: crate::worktree::IndexStorage,
    #[cfg(feature = "attributes")]
    pub(crate) modules: crate::submodule::ModulesFileStorage,
    pub(crate) shallow_commits: crate::shallow::CommitsStorage,
}

/// A remote which represents a way to interact with hosts for remote clones of the parent repository.
#[derive(Debug, Clone, PartialEq)]
pub struct Remote<'repo> {
    /// The exact remote configuration subsection, if this remote is named.
    pub(crate) name: Option<remote::ConfiguredName>,
    /// The urls of the hosts to talk to for fetching, in configuration order.
    pub(crate) urls: Vec<remote::url::Location>,
    /// Whether `urls` holds a fallback derived from the subsection rather than an explicit fetch URL.
    pub(crate) fetch_url_from_subsection: bool,
    /// Push URLs generated by `pushInsteadOf` from matching fetch URLs when no explicit push URL is configured.
    pub(crate) url_push_aliases: Vec<gix_url::Url>,
    /// The explicit urls to use specifically for pushing, in configuration order.
    pub(crate) push_urls: Vec<remote::url::Location>,
    /// Refspecs for use when fetching.
    pub(crate) fetch_specs: Vec<gix_refspec::RefSpec>,
    /// Refspecs for use when pushing.
    pub(crate) push_specs: Vec<gix_refspec::RefSpec>,
    /// Tell us what to do with tags when fetched.
    pub(crate) fetch_tags: remote::fetch::Tags,
    /// Per-operation environment passed to transport, credential, and receive-hook children.
    pub(crate) command_environment: Vec<(std::ffi::OsString, std::ffi::OsString)>,
    pub(crate) working_dir: Option<std::path::PathBuf>,
    // /// Delete local tracking branches that don't exist on the remote anymore.
    // pub(crate) prune: bool,
    // /// Delete tags that don't exist on the remote anymore, equivalent to pruning the refspec `refs/tags/*:refs/tags/*`.
    // pub(crate) prune_tags: bool,
    /// The owning repository.
    pub(crate) repo: &'repo Repository,
}

/// A remote without access to its source repository.
///
/// It's needed to allow flipping the underlying repository object hash.
/// Git solves this by carefully partially initialising the repository,
/// but doing this (including the transformation) seems easier.
#[derive(Debug, Clone, PartialEq)]
#[cfg(any(feature = "blocking-network-client", feature = "async-network-client"))]
pub(crate) struct RemoteDetached {
    /// The exact remote configuration subsection, if this remote is named.
    pub(crate) name: Option<remote::ConfiguredName>,
    /// The urls of the hosts to talk to for fetching, in configuration order.
    pub(crate) urls: Vec<remote::url::Location>,
    /// Refspecs for use when fetching.
    pub(crate) fetch_specs: Vec<gix_refspec::RefSpec>,
    /// Tell us what to do with tags when fetched.
    pub(crate) fetch_tags: remote::fetch::Tags,
    /// Per-operation environment passed to transport, credential, and receive-hook children.
    pub(crate) command_environment: Vec<(std::ffi::OsString, std::ffi::OsString)>,
    pub(crate) working_dir: Option<std::path::PathBuf>,
}

/// A utility to make matching against pathspecs simple.
///
/// Note that to perform pathspec matching, attribute access might need to be provided. For that, we use our own
/// and argue that the implementation is only going to incur costs for it when a pathspec matches *and* has attributes.
/// Should this potential duplication of effort to maintain attribute state be unacceptable, the user may fall back
/// to the underlying plumbing.
#[derive(Clone)]
#[cfg(feature = "attributes")]
pub struct Pathspec<'repo> {
    /// The owning repository.
    pub(crate) repo: &'repo Repository,
    /// The cache to power attribute access. It's only initialized if we have a pattern with attributes.
    pub(crate) stack: Option<gix_worktree::Stack>,
    /// The prepared search to use for checking matches.
    pub(crate) search: gix_pathspec::Search,
}

/// Like [`Pathspec`], but without a Repository reference and with minimal API.
#[derive(Clone)]
#[cfg(feature = "attributes")]
pub struct PathspecDetached {
    /// The cache to power attribute access. It's only initialized if we have a pattern with attributes.
    pub stack: Option<gix_worktree::Stack>,
    /// The prepared search to use for checking matches.
    pub search: gix_pathspec::Search,
    /// A thread-safe version of an ODB.
    pub odb: crate::OdbHandleArc,
}

/// A stand-in for the submodule of a particular name.
#[derive(Clone)]
#[cfg(feature = "attributes")]
pub struct Submodule<'repo> {
    pub(crate) state: std::rc::Rc<crate::submodule::SharedState<'repo>>,
    pub(crate) name: crate::bstr::BString,
}

/// A utility to access `.gitattributes` and `.gitignore` information efficiently.
#[cfg(any(feature = "attributes", feature = "excludes"))]
pub struct AttributeStack<'repo> {
    /// The owning repository.
    pub(crate) repo: &'repo Repository,
    pub(crate) inner: gix_worktree::Stack,
}

/// Only relative spellings need separate storage. Never use these for filesystem access.
#[derive(Clone, Default)]
pub(crate) struct OriginalPaths {
    pub git_dir: Option<OwnShared<Path>>,
    pub common_dir: Option<OwnShared<Path>>,
    pub work_tree: Option<OwnShared<Path>>,
}
