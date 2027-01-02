use gix_hash::ObjectId;
use gix_object::{Find, WriteTo};
pub use gix_traverse::commit::simple::CommitTimeOrder;

use crate::{
    Repository, Result,
    error::{ResultExt, bail, message},
    ext::ObjectIdExt,
    revision,
};

/// Specify how to sort commits during a [revision::Walk] traversal.
///
/// ### Sample History
///
/// The following history will be referred to for explaining how the sort order works, with the number denoting the commit timestamp
/// (*their X-alignment doesn't matter*).
///
/// ```text
/// ---1----2----4----7 <- second parent of 8
///     \              \
///      3----5----6----8---
/// ```
#[derive(Default, Debug, Copy, Clone)]
pub enum Sorting {
    /// Commits are sorted as they are mentioned in the commit graph.
    ///
    /// In the *sample history* the order would be `8, 6, 7, 5, 4, 3, 2, 1`
    ///
    /// ### Note
    ///
    /// This is not to be confused with `git log/rev-list --topo-order`, which is notably different from
    /// as it avoids overlapping branches.
    #[default]
    BreadthFirst,
    /// Commits are sorted by their commit time in the order specified, either newest or oldest first.
    ///
    /// The sorting applies to all currently queued commit ids and thus is full.
    ///
    /// In the *sample history* the order would be `8, 7, 6, 5, 4, 3, 2, 1` for [`NewestFirst`](CommitTimeOrder::NewestFirst),
    /// or `1, 2, 3, 4, 5, 6, 7, 8` for [`OldestFirst`](CommitTimeOrder::OldestFirst).
    ///
    /// # Performance
    ///
    /// This mode benefits greatly from having an [object cache](crate::Repository::object_cache_size) configured
    /// to avoid having to look up each commit twice.
    ByCommitTime(CommitTimeOrder),
    /// This sorting is similar to [`ByCommitTime`](Sorting::ByCommitTimeCutoff), but adds a cutoff to not return commits older than
    /// a given time, stopping the iteration once no younger commits is queued to be traversed.
    ///
    /// As the query is usually repeated with different cutoff dates, this search mode benefits greatly from an object cache.
    ///
    /// In the *sample history* and a cut-off date of 4, the returned list of commits would be `8, 7, 6, 4`
    ByCommitTimeCutoff {
        /// The order in which to prioritize lookups
        order: CommitTimeOrder,
        /// The amount of seconds since unix epoch to use as cut-off time.
        seconds: gix_date::SecondsSinceUnixEpoch,
    },
    /// Show commits before their parents, keeping commits on a branch together where possible.
    ///
    /// This is equivalent to `git log --topo-order`. Without a commit graph, the visible history
    /// must be explored before the first commit can be returned.
    TopoOrder,
    /// Show commits before their parents, otherwise prioritizing newer commit times.
    ///
    /// This is equivalent to `git log --date-order` and requires the same preparation as [`Self::TopoOrder`].
    DateOrder,
}

impl Sorting {
    fn into_simple(self) -> Option<gix_traverse::commit::simple::Sorting> {
        Some(match self {
            Sorting::BreadthFirst => gix_traverse::commit::simple::Sorting::BreadthFirst,
            Sorting::ByCommitTime(order) => gix_traverse::commit::simple::Sorting::ByCommitTime(order),
            Sorting::ByCommitTimeCutoff { seconds, order } => {
                gix_traverse::commit::simple::Sorting::ByCommitTimeCutoff { order, seconds }
            }
            Sorting::TopoOrder | Sorting::DateOrder => return None,
        })
    }
}

impl From<gix_traverse::commit::topo::Sorting> for Sorting {
    fn from(sorting: gix_traverse::commit::topo::Sorting) -> Self {
        match sorting {
            gix_traverse::commit::topo::Sorting::TopoOrder => Sorting::TopoOrder,
            gix_traverse::commit::topo::Sorting::DateOrder => Sorting::DateOrder,
        }
    }
}

/// Information about a commit that we obtained naturally as part of the iteration.
#[derive(Debug, Clone)]
pub struct Info<'repo> {
    /// The detached id of the commit.
    pub id: gix_hash::ObjectId,
    /// All parent ids we have encountered. Note that these will be at most one if [`Parents::First`][gix_traverse::commit::Parents::First] is enabled.
    /// Shallow boundary commits have no traversal parents, even though [`Self::object()`] retains their stored parents.
    pub parent_ids: gix_traverse::commit::ParentIds,
    /// The raw v1 topological generation if this commit was read from a commit-graph.
    ///
    /// It may be uncomputed or capped. Use [`Self::ancestry_generation()`] for ancestry comparisons.
    pub generation: Option<gix_revwalk::graph::Generation>,
    /// The time at which the commit was created. It will only be `Some(_)` if the chosen traversal was
    /// taking dates into consideration.
    pub commit_time: Option<gix_date::SecondsSinceUnixEpoch>,

    ancestry_generation: Option<gix_commitgraph::AncestryGeneration>,
    repo: &'repo Repository,
}

/// Access
impl<'repo> Info<'repo> {
    /// Provide an attached version of our [`id`][Info::id] field.
    pub fn id(&self) -> crate::Id<'repo> {
        self.id.attach(self.repo)
    }

    /// Read the whole object from the object database.
    ///
    /// Note that this is an expensive operation which shouldn't be performed unless one needs more than parent ids
    /// and commit time.
    pub fn object(&self) -> Result<crate::Commit<'repo>> {
        Ok(self.id().object()?.into_commit())
    }

    /// Provide an iterator yielding attached versions of our [`parent_ids`][Info::parent_ids] field.
    pub fn parent_ids(&self) -> impl Iterator<Item = crate::Id<'repo>> + '_ {
        self.parent_ids.iter().map(|id| id.attach(self.repo))
    }

    /// Returns the commit-time of this commit.
    ///
    /// ### Panics
    ///
    /// If the iteration didn't obtain commit times, as with breadth-first traversal.
    pub fn commit_time(&self) -> gix_date::SecondsSinceUnixEpoch {
        self.commit_time.expect("traversal involving date caused it to be set")
    }

    /// Return the raw v1 topological generation, including uncomputed and capped values.
    /// Returns `None` if the commit was read from the object database.
    pub fn generation(&self) -> Option<gix_revwalk::graph::Generation> {
        self.generation
    }

    /// Return the ancestry key selected by the commit-graph used for this walk.
    ///
    /// The key uses v2 corrected dates if every graph layer has them. Otherwise, it uses a v1
    /// topological level only if the graph and the level are eligible for ancestry comparisons.
    /// Returns `None` for commits read from the object database or graph entries without a usable key.
    /// When v2 is selected, corrupt corrected dates cause traversal errors rather than a per-entry fallback to v1.
    ///
    /// Only [compare](gix_commitgraph::AncestryGeneration::compare) keys from the same valid
    /// commit-graph context. A commit with a lower key cannot reach one with a higher key, but
    /// a higher key does not prove ancestry.
    pub fn ancestry_generation(&self) -> Option<gix_commitgraph::AncestryGeneration> {
        self.ancestry_generation
    }

    /// Return the v2 corrected commit date if the ancestry key uses that measure.
    /// This graph-derived value may differ from the original committer timestamp.
    pub fn corrected_commit_date(&self) -> Option<gix_commitgraph::CorrectedCommitDate> {
        self.ancestry_generation()
            .and_then(gix_commitgraph::AncestryGeneration::corrected_commit_date)
    }

    /// Return whether the commit was read from a commit-graph, even if it lacks a usable ancestry key.
    pub fn is_commit_graph_backed(&self) -> bool {
        self.generation().is_some()
    }
}

/// Initialization and detachment
impl<'repo> Info<'repo> {
    /// Create a new instance that represents `info`, but is attached to `repo` as well.
    /// The ancestry key retains its original commit-graph context.
    pub fn new(info: gix_traverse::commit::Info, repo: &'repo Repository) -> Self {
        Info {
            id: info.id,
            parent_ids: info.parent_ids,
            generation: info.generation,
            commit_time: info.commit_time,
            ancestry_generation: info.ancestry_generation,
            repo,
        }
    }
    /// Consume this instance and remove the reference to the underlying repository, retaining the commit metadata.
    ///
    /// This is useful for sending instances across threads, for example.
    pub fn detach(self) -> gix_traverse::commit::Info {
        gix_traverse::commit::Info {
            id: self.id,
            parent_ids: self.parent_ids,
            generation: self.generation,
            commit_time: self.commit_time,
            ancestry_generation: self.ancestry_generation,
        }
    }
}

/// A platform to traverse the revision graph by adding starting points as well as points which shouldn't be crossed,
/// returned by [`Repository::rev_walk()`].
///
/// **Note that we automatically leverage the commitgraph data structure**, but if you know that additional information like
/// author or commit messages will be required of *all* commits traversed here, it should be better to avoid trying to load it
/// by [turning commit-graph support off][Platform::use_commit_graph()]. This certainly is a micro-optimization though.
pub struct Platform<'repo, 'cache> {
    repo: &'repo Repository,
    pub(crate) tips: Vec<ObjectId>,
    pub(crate) hidden: Vec<ObjectId>,
    pub(crate) boundary: Vec<ObjectId>,
    pub(crate) sorting: Sorting,
    pub(crate) parents: gix_traverse::commit::Parents,
    pub(crate) use_commit_graph: Option<bool>,
    pub(crate) commit_graph: Option<gix_commitgraph::Graph>,
    require_exact: bool,
    hidden_cache: Option<&'cache mut Cache<'repo>>,
}

/// Reusable state for revision walks on one repository handle, created by [`Repository::rev_walk_cache()`].
///
/// Currently, [`Platform::with_cache()`] speeds up repeated breadth-first walks with hidden
/// commits by reusing commit metadata both when computing the hidden frontier and when walking
/// visible commits. The first compatible walk also pins the optional on-disk commit-graph so it
/// need not be reopened for later walks.
///
/// Tips, exclusions, exactness, the first-parent setting, and predicates can vary between walks: paint flags,
/// the hidden frontier, and predicate decisions are not cached. Other traversal modes currently
/// bypass the cache. Retained metadata grows with the number of distinct commits seen by the batch.
pub struct Cache<'repo> {
    repo: &'repo Repository,
    commit_graph: gix_parallel::OnceCell<Option<SharedCommitGraph>>,
    metadata: CommitMetadata,
    metadata_source: MetadataSource,
}

type CommitMetadata = gix_revwalk::graph::IdMap<gix_revwalk::graph::Commit<()>>;

/// Shared ownership of an open commit-graph. Cloning the handle keeps the same file mappings alive.
/// Create one with `SharedCommitGraph::new(repo.commit_graph()?)`.
pub type SharedCommitGraph = gix_parallel::OwnShared<gix_commitgraph::Graph>;

/// The source of cached commit metadata, used to decide whether another walk can reuse it.
#[derive(Default, PartialEq, Eq)]
enum MetadataSource {
    /// No graph was enabled or available. Metadata comes from objects and has no generation numbers.
    #[default]
    ObjectDatabase,
    /// Use the repository graph pinned by the cache, falling back to objects for commits it does not cover.
    RepositoryGraph,
    /// Use a caller-supplied graph for one walk. Its snapshot identity is not tracked, so metadata
    /// is never reused across walks that supply a graph, even when both supply the same snapshot.
    SuppliedGraph,
}

impl<'repo> Cache<'repo> {
    pub(crate) fn new(repo: &'repo Repository) -> Self {
        Cache {
            repo,
            commit_graph: Default::default(),
            metadata: Default::default(),
            metadata_source: Default::default(),
        }
    }

    fn prepare(
        &mut self,
        use_disk_graph: bool,
        supplied_graph: Option<gix_commitgraph::Graph>,
    ) -> (&mut CommitMetadata, Option<SharedCommitGraph>) {
        let has_supplied_graph = supplied_graph.is_some();
        let graph = supplied_graph.map(SharedCommitGraph::new).or_else(|| {
            if use_disk_graph {
                self.commit_graph
                    .get_or_init(|| self.repo.commit_graph().ok().map(SharedCommitGraph::new))
                    .clone()
            } else {
                None
            }
        });
        let source = if has_supplied_graph {
            MetadataSource::SuppliedGraph
        } else if graph.is_some() {
            MetadataSource::RepositoryGraph
        } else {
            MetadataSource::ObjectDatabase
        };
        // Cached generation availability must match the graph selected for this walk.
        if self.metadata_source != source || has_supplied_graph {
            self.metadata.clear();
        }
        self.metadata_source = source;
        (&mut self.metadata, graph)
    }
}

impl<'repo> Platform<'repo, 'repo> {
    pub(crate) fn new(tips: impl IntoIterator<Item = impl Into<ObjectId>>, repo: &'repo Repository) -> Self {
        revision::walk::Platform {
            repo,
            tips: tips.into_iter().map(Into::into).collect(),
            hidden: Vec::new(),
            sorting: Default::default(),
            parents: Default::default(),
            use_commit_graph: None,
            commit_graph: None,
            boundary: Vec::new(),
            require_exact: false,
            hidden_cache: None,
        }
    }
}

impl<'repo> Platform<'repo, '_> {
    /// Return the owning repository.
    pub fn repo(&self) -> &'repo Repository {
        self.repo
    }
}

/// Create-time builder methods
impl<'repo> Platform<'repo, '_> {
    /// Set the sort mode for commits. [`Repository::rev_walk()`] defaults to [`Sorting::BreadthFirst`].
    pub fn sorting(mut self, sorting: Sorting) -> Self {
        self.sorting = sorting;
        self
    }

    /// Only traverse the first parent of the commit graph.
    pub fn first_parent_only(mut self) -> Self {
        self.parents = gix_traverse::commit::Parents::First;
        self
    }

    /// Allow using the commitgraph, if present, if `toggle` is `true`, or disallow it with `false`. Set it to `None` to leave
    /// control over this to the configuration of `core.commitGraph` (the default).
    ///
    /// Errors when loading the graph lead to falling back to the object database, the commit-graph is optional.
    /// Active object replacements and shallow boundaries prevent automatic loading because the graph may contain
    /// different parents. An enabled graph supplied with [`Self::with_commit_graph()`] is still used.
    pub fn use_commit_graph(mut self, toggle: impl Into<Option<bool>>) -> Self {
        self.use_commit_graph = toggle.into();
        self
    }

    /// Set or unset the commit-graph to use when [`Self::use_commit_graph()`] or `core.commitGraph` enables it.
    ///
    /// If `graph` is `None`, the walk uses automatic graph selection as described by [`Self::use_commit_graph()`].
    /// [`use_commit_graph(false)`][Self::use_commit_graph()] disables even an explicitly supplied graph.
    /// A supplied graph takes precedence over object replacements and shallow boundaries for commits it covers.
    /// Lookups that fall back to the object database still honor replacements and shallow boundaries.
    pub fn with_commit_graph(mut self, graph: Option<gix_commitgraph::Graph>) -> Self {
        self.commit_graph = graph;
        self
    }

    /// Don't cross the given `ids` (commits) during traversal.
    ///
    /// Most callers should prefer [`Self::with_hidden()`] instead, which implements Git-style exclusions like
    /// `^branch-to-not-list` by excluding the given commits and all their ancestors, even when reachable along another path,
    /// without changing the sorting.
    ///
    /// Note that this forces the [sorting](Self::sorting()) to [`ByCommitTimeCutoff`](Sorting::ByCommitTimeCutoff)
    /// configured with the oldest available commit time, ensuring that no commits older than the oldest of `ids` will be returned either.
    /// Also note that commits that can't be accessed or are missing are simply ignored for the purpose of obtaining the cutoff date.
    ///
    /// If this is not desired, [set the sorting](Self::sorting()) to something else right after this call.
    pub fn with_boundary(mut self, ids: impl IntoIterator<Item = impl Into<ObjectId>>) -> Self {
        let (mut cutoff, order) = match self.sorting {
            Sorting::ByCommitTimeCutoff { seconds, order } => (Some(seconds), order),
            Sorting::ByCommitTime(order) => (None, order),
            Sorting::BreadthFirst | Sorting::TopoOrder | Sorting::DateOrder => (None, CommitTimeOrder::default()),
        };
        for id in ids.into_iter() {
            let id = id.into();
            if !self.boundary.contains(&id) {
                if let Some(time) = self.repo.find_commit(id).ok().and_then(|c| c.time().ok())
                    && (cutoff.is_none() || cutoff > Some(time.seconds))
                {
                    cutoff = time.seconds.into();
                }
                self.boundary.push(id);
            }
        }

        if let Some(cutoff) = cutoff {
            self.sorting = Sorting::ByCommitTimeCutoff { seconds: cutoff, order }
        }
        self
    }

    /// Don't cross the given `tips` (commits) during traversal or return them, and also don't return any of their ancestors.
    ///
    /// This allows achieving revspecs like `^branch-to-not-list`, where the commit behind that name would be passed as `ids`.
    ///
    /// In other words, each of the `tips` acts like a starting point for an iteration that will paint commits as unwanted, and
    /// wanted commits cannot cross it.
    ///
    /// The side effect of this is that commits can't be returned immediately as one still has to wait and see if they may be unwanted later.
    /// This makes traversals with hidden commits more costly, with a chance to traverse all commits if the hidden and non-hidden commits are disjoint.
    /// Use [`Self::with_cache()`] to reuse commit metadata across repeated breadth-first walks.
    /// With a commit-graph, exclusions are exact. Without one, Git's date heuristic can leave hidden
    /// ancestors visible under clock skew. Use [`Self::require_exact()`] to disable it.
    pub fn with_hidden(mut self, tips: impl IntoIterator<Item = impl Into<ObjectId>>) -> Self {
        self.hidden = tips.into_iter().map(Into::into).collect();
        self
    }

    /// If `require_exact` is true, follow hidden ancestry without relying on commit dates even when
    /// no commit-graph is available. This can require visiting all available ancestors.
    ///
    /// This only affects [`Self::with_hidden()`], not explicit date cutoffs set by [`Self::sorting()`]
    /// or [`Self::with_boundary()`]. The default is `false`.
    pub fn require_exact(mut self, require_exact: bool) -> Self {
        self.require_exact = require_exact;
        self
    }

    /// Attach a [cache](Cache) to this walk, or pass `None` to remove it.
    ///
    /// Create `cache` with [`Repository::rev_walk_cache()`] and release each walk and its attached
    /// results before reusing it. Currently the cache speeds up breadth-first walks with hidden tips.
    /// Walks without hidden tips, or with boundaries, other sort orders, shallow history, or active
    /// replacements, use the regular traversal without changing the cache.
    ///
    /// To reuse metadata across walks, leave [`Self::with_commit_graph()`] unset and let the cache
    /// retain the repository's commit-graph when enabled. An explicitly supplied graph, if used,
    /// clears the cached metadata before the walk, even if it is the same graph as before.
    ///
    /// ```
    /// # fn visit(repo: &gix::Repository, tips: &[gix::ObjectId], base: gix::ObjectId) -> gix::Result<()> {
    /// let mut cache = repo.rev_walk_cache();
    /// for &tip in tips {
    ///     let ids = repo
    ///         .rev_walk([tip])
    ///         .with_hidden([base])
    ///         .with_cache(&mut cache)
    ///         .all()?
    ///         .map(|info| info.map(|info| info.id))
    ///         .collect::<gix::Result<Vec<_>>>()?;
    ///     // Use the detached IDs for this tip.
    ///     # let _ = ids;
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn with_cache<'cache>(self, cache: impl Into<Option<&'cache mut Cache<'repo>>>) -> Platform<'repo, 'cache> {
        Platform {
            repo: self.repo,
            tips: self.tips,
            hidden: self.hidden,
            boundary: self.boundary,
            sorting: self.sorting,
            parents: self.parents,
            use_commit_graph: self.use_commit_graph,
            commit_graph: self.commit_graph,
            require_exact: self.require_exact,
            hidden_cache: cache.into(),
        }
    }
}

/// Produce the iterator
impl<'repo: 'cache, 'cache> Platform<'repo, 'cache> {
    /// For each commit, let `filter` return `true` if it and its parents should be included in the traversal, or `false`
    /// if the traversal should exclude it and its ancestry entirely.
    ///
    /// An ancestor can still be reached along another included path. The predicate is called at
    /// most once per commit, and its call order depends on the traversal. Use [`Self::all()`] for no pruning.
    pub fn selected(self, mut filter: impl FnMut(&gix_hash::oid) -> bool + 'cache) -> Result<revision::Walk<'cache>> {
        let Platform {
            repo,
            tips,
            sorting,
            parents,
            use_commit_graph,
            commit_graph,
            mut boundary,
            hidden,
            require_exact,
            hidden_cache,
        } = self;
        if hidden_cache
            .as_ref()
            .is_some_and(|cache| !std::ptr::eq(repo, cache.repo))
        {
            bail!(message("The hidden walk cache belongs to a different repository handle").validation());
        }
        boundary.sort();
        let objects = Objects {
            repo,
            shallow: repo.shallow_commits()?,
        };
        let unmodified = objects.shallow.is_none() && !repo.has_object_replacements();
        let graph_enabled = (unmodified || commit_graph.is_some())
            && use_commit_graph.map_or_else(|| repo.config.may_use_commit_graph(), Ok)?;
        let use_disk_graph = unmodified && graph_enabled;
        let supplied_graph = commit_graph.filter(|_| graph_enabled);
        let has_boundary = !boundary.is_empty();
        let filter = move |id: &gix_hash::oid| filter(id) && boundary.binary_search(&id.to_owned()).is_err();
        if let Some(cache) = hidden_cache
            && !hidden.is_empty()
            && matches!(sorting, Sorting::BreadthFirst)
            && !has_boundary
            && unmodified
        {
            let (metadata, graph) = cache.prepare(use_disk_graph, supplied_graph);
            let inner = gix_traverse::commit::Simple::filtered(tips, objects, filter)
                .parents(parents)
                .with_commit_graph(graph)
                .require_exact(require_exact)
                .hide_with_cache(hidden, metadata)?;
            return Ok(revision::Walk {
                repo,
                inner: Box::new(inner),
            });
        }

        let commit_graph = supplied_graph.or_else(|| if use_disk_graph { repo.commit_graph().ok() } else { None });
        let inner: Box<dyn Iterator<Item = Result<gix_traverse::commit::Info>> + 'cache> =
            if let Some(simple_sorting) = sorting.into_simple() {
                Box::new(
                    gix_traverse::commit::Simple::filtered(tips, objects, filter)
                        .sorting(simple_sorting)?
                        .parents(parents)
                        .with_commit_graph(commit_graph)
                        .require_exact(require_exact)
                        .hide(hidden)?,
                )
            } else {
                Box::new(
                    gix_traverse::commit::topo::Builder::from_iters(objects, tips, Some(hidden))
                        .sorting(match sorting {
                            Sorting::TopoOrder => gix_traverse::commit::topo::Sorting::TopoOrder,
                            _ => gix_traverse::commit::topo::Sorting::DateOrder,
                        })
                        .parents(parents)
                        .with_commit_graph(commit_graph)
                        .require_exact(require_exact)
                        .with_predicate(filter)
                        .build()?,
                )
            };
        Ok(revision::Walk { repo, inner })
    }

    /// Return an iterator to traverse all commits reachable as configured by the [Platform].
    ///
    /// # Performance
    ///
    /// It's highly recommended to set an [`object cache`](Repository::object_cache_size()) on the parent repo
    /// to greatly speed up performance if the returned id is supposed to be looked up right after.
    pub fn all(self) -> Result<revision::Walk<'cache>> {
        self.selected(|_| true)
    }
}

// Make shallow commits roots whenever a traversal reads them.
pub(crate) struct Objects<'repo> {
    pub(crate) repo: &'repo Repository,
    pub(crate) shallow: Option<crate::shallow::Commits>,
}

impl<'repo> Objects<'repo> {
    fn is_shallow(&self, id: &gix_hash::oid) -> bool {
        self.shallow
            .as_ref()
            .is_some_and(|commits| commits.binary_search(&id.to_owned()).is_ok())
    }

    #[cfg(feature = "revision")]
    pub(crate) fn parent_ids(&self, commit: &crate::Commit<'repo>) -> impl Iterator<Item = crate::Id<'repo>> {
        let shallow = self.is_shallow(&commit.id);
        commit.parent_ids().take_while(move |_| !shallow)
    }
}

impl Find for Objects<'_> {
    fn try_find<'a>(&self, id: &gix_hash::oid, buffer: &'a mut Vec<u8>) -> Result<Option<gix_object::Data<'a>>> {
        if !self.is_shallow(id) {
            return self.repo.objects.try_find(id, buffer);
        }
        let Some(data) = self.repo.objects.try_find(id, buffer)? else {
            return Ok(None);
        };
        let (kind, object_hash) = (data.kind, data.object_hash);
        if kind.is_commit() {
            let mut commit = gix_object::CommitRef::from_bytes(data.data, object_hash)?;
            commit.parents.clear();
            let mut shallow_data = Vec::new();
            commit.write_to(&mut shallow_data).or_error()?;
            drop(commit);
            *buffer = shallow_data;
        }
        Ok(Some(gix_object::Data {
            kind,
            object_hash,
            data: buffer,
        }))
    }
}

pub(crate) mod iter_impl {
    use crate::Result;

    /// The iterator returned by [`crate::revision::walk::Platform::all()`].
    pub struct Walk<'repo> {
        pub(super) repo: &'repo crate::Repository,
        pub(crate) inner: Box<dyn Iterator<Item = Result<gix_traverse::commit::Info>> + 'repo>,
    }

    impl<'repo> Walk<'repo> {
        /// Return the owning repository.
        pub fn repo(&self) -> &'repo crate::Repository {
            self.repo
        }
    }

    impl<'repo> Iterator for Walk<'repo> {
        type Item = Result<super::Info<'repo>>;

        fn next(&mut self) -> Option<Self::Item> {
            self.inner
                .next()
                .map(|res| res.map(|info| super::Info::new(info, self.repo)))
        }
    }
}
