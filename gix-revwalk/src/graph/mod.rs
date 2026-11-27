use std::{fmt::Formatter, ops::Index};

use gix_error::{Error, OptionExt, Result};
use gix_hash::oid;
use smallvec::SmallVec;

use crate::{CommitGraph, Graph};

/// A mapping between an object id and arbitrary data, and produced when calling [`Graph::detach()`].
pub type IdMap<T> = gix_hashtable::HashMap<gix_hash::ObjectId, T>;

///
pub mod commit;

use gix_date::SecondsSinceUnixEpoch;

pub use gix_commitgraph::Generation;

impl<T: std::fmt::Debug> std::fmt::Debug for Graph<'_, '_, T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(&self.map, f)
    }
}

impl<T: Default> Graph<'_, '_, T> {
    /// Lookup `id` without failing if the object doesn't exist or isn't a commit, and assure that `id` is inserted into our set.
    /// If it wasn't, associate it with the default value. Assure `update_data(data)` gets run.
    ///
    /// Return `Ok(Some(commit))` with a lazy commit handle after updating its associated data,
    /// or `Ok(None)` if the object doesn't exist or isn't a commit. Return an error if object lookup fails.
    /// Note that none of the data updates happen if there was no commit named `id`.
    pub fn try_lookup_or_insert(
        &mut self,
        id: gix_hash::ObjectId,
        update_data: impl FnOnce(&mut T),
    ) -> Result<Option<LazyCommit<'_, '_>>> {
        self.try_lookup_or_insert_default(id, T::default, update_data)
    }
}

/// Access and mutation
impl<T> Graph<'_, '_, T> {
    /// Return the optional commit-graph used to accelerate object access and provide generation data.
    pub fn commit_graph(&self) -> Option<&gix_commitgraph::Graph> {
        self.commit_graph.as_ref().map(CommitGraph::as_ref)
    }

    /// Consume this graph and recover its owned commit-graph, if any.
    /// Returns `None` for a borrowed commit-graph, which stays with its original owner.
    pub fn into_commit_graph(self) -> Option<gix_commitgraph::Graph> {
        match self.commit_graph {
            Some(CommitGraph::Owned(commit_graph)) => Some(commit_graph),
            Some(CommitGraph::Borrowed(_)) | None => None,
        }
    }

    /// Returns the amount of entries in the graph.
    pub fn len(&self) -> usize {
        self.map.len()
    }

    /// Returns `true` if there is no entry in the graph.
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// Returns true if `id` has data associated with it, meaning that we processed it already.
    pub fn contains(&self, id: &gix_hash::oid) -> bool {
        self.map.contains_key(id.as_ref())
    }

    /// Returns `Some(data)` with a reference to the data associated with `id`, or `None` if `id` isn't stored in the graph.
    pub fn get(&self, id: &gix_hash::oid) -> Option<&T> {
        self.map.get(id)
    }

    /// Returns `Some(data)` with a mutable reference to the data associated with `id`, or `None` if `id` isn't stored in the graph.
    pub fn get_mut(&mut self, id: &gix_hash::oid) -> Option<&mut T> {
        self.mark_dirty(id);
        self.map.get_mut(id)
    }

    /// Insert `id` into the graph and associate it with `value`, returning `Some(previous_value)` if `id` was already stored,
    /// or `None` if it was newly inserted.
    pub fn insert(&mut self, id: gix_hash::ObjectId, value: T) -> Option<T> {
        self.mark_dirty(&id);
        self.map.insert(id, value)
    }

    /// Insert `id` into the graph and associate it with the value returned by `make_data`.
    ///
    /// Return `Ok(Some(previous_value))` if `id` was already stored, or `Ok(None)` if it was newly inserted.
    /// Return an error if `id` doesn't exist or isn't a commit, object lookup fails, or `make_data` fails.
    pub fn insert_data<E>(
        &mut self,
        id: gix_hash::ObjectId,
        mut make_data: impl FnMut(LazyCommit<'_, '_>) -> std::result::Result<T, E>,
    ) -> std::result::Result<Option<T>, E>
    where
        E: From<Error>,
    {
        let value = make_data(self.lookup(&id).map_err(E::from)?)?;
        self.mark_dirty(&id);
        Ok(self.map.insert(id, value))
    }

    /// Remove all data from the graph to start over.
    pub fn clear(&mut self) {
        self.map.clear();
        self.dirty_ids.clear();
    }

    /// Insert the parents of commit named `id` to the graph and associate new parents with data
    /// by calling `new_parent_data(parent_id, committer_timestamp)`, or update existing parents
    /// data with `update_existing(parent_id, &mut existing_data)`.
    /// If `first_parent` is `true`, only the first parent of commits will be looked at.
    ///
    /// Return `Ok(())` after processing the available parents, skipping objects that are missing or aren't commits.
    /// Return an error if `id` doesn't exist or isn't a commit, object lookup fails, or parent information cannot be decoded.
    pub fn insert_parents(
        &mut self,
        id: &gix_hash::oid,
        new_parent_data: &mut dyn FnMut(gix_hash::ObjectId, SecondsSinceUnixEpoch) -> T,
        update_existing: &mut dyn FnMut(gix_hash::ObjectId, &mut T),
        first_parent: bool,
    ) -> Result {
        let commit_graph = self.commit_graph.as_ref().map(CommitGraph::as_ref);
        let mut parents = lookup(id, &*self.find, commit_graph, &mut self.buf)?.iter_parents();
        while let Some(parent) = parents.next_with_pos() {
            let (parent_id, parent_pos) = parent?;
            mark_dirty(&mut self.dirty_ids, &mut self.all_dirty, self.map.len(), &parent_id);
            match self.map.entry(parent_id) {
                gix_hashtable::hash_map::Entry::Vacant(entry) => {
                    let parent =
                        match try_lookup(&parent_id, parent_pos, &*self.find, commit_graph, &mut self.parent_buf)? {
                            Some(p) => p,
                            None => continue, // skip missing objects, this is due to shallow clones for instance.
                        };

                    let parent_commit_date = parent.committer_timestamp().unwrap_or_default();
                    entry.insert(new_parent_data(parent_id, parent_commit_date));
                }
                gix_hashtable::hash_map::Entry::Occupied(mut entry) => {
                    update_existing(parent_id, entry.get_mut());
                }
            }
            if first_parent {
                break;
            }
        }
        Ok(())
    }

    /// Insert the parents of commit named `id` to the graph and associate new parents with data
    /// as produced by `parent_data(parent_id, parent_info, maybe-existing-data &mut T) -> T`, which is always
    /// provided the full parent commit information.
    /// It will be provided either existing data, along with complete information about the parent,
    /// and produces new data even though it's only used in case the parent isn't stored in the graph yet.
    ///
    /// Return `Ok(())` after processing the available parents, skipping objects that are missing or aren't commits.
    /// Return an error if `id` doesn't exist or isn't a commit, object lookup fails, parent information cannot be decoded,
    /// or `parent_data` fails.
    #[expect(clippy::type_complexity)]
    pub fn insert_parents_with_lookup<E>(
        &mut self,
        id: &gix_hash::oid,
        parent_data: &mut dyn FnMut(
            gix_hash::ObjectId,
            LazyCommit<'_, '_>,
            Option<&mut T>,
        ) -> std::result::Result<T, E>,
    ) -> std::result::Result<(), E>
    where
        E: From<Error>,
    {
        let commit_graph = self.commit_graph.as_ref().map(CommitGraph::as_ref);
        let mut parents = lookup(id, &*self.find, commit_graph, &mut self.buf)
            .map_err(E::from)?
            .iter_parents();
        while let Some(parent) = parents.next_with_pos() {
            let (parent_id, parent_pos) = parent.map_err(E::from)?;
            mark_dirty(&mut self.dirty_ids, &mut self.all_dirty, self.map.len(), &parent_id);
            let parent = match try_lookup(&parent_id, parent_pos, &*self.find, commit_graph, &mut self.parent_buf)
                .map_err(E::from)?
            {
                Some(p) => p,
                None => continue, // skip missing objects, this is due to shallow clones for instance.
            };

            match self.map.entry(parent_id) {
                gix_hashtable::hash_map::Entry::Vacant(entry) => {
                    entry.insert(parent_data(parent_id, parent, None)?);
                }
                gix_hashtable::hash_map::Entry::Occupied(mut entry) => {
                    parent_data(parent_id, parent, Some(entry.get_mut()))?;
                }
            }
        }
        Ok(())
    }

    /// Turn ourselves into the underlying graph structure, which is a mere mapping between object ids and their data.
    pub fn detach(self) -> IdMap<T> {
        self.map
    }

    /// Remember that the data of `id` may change, to be called before inserting it or handing out mutable access to it.
    fn mark_dirty(&mut self, id: &gix_hash::oid) {
        mark_dirty(&mut self.dirty_ids, &mut self.all_dirty, self.map.len(), id);
    }
}

fn mark_dirty(dirty_ids: &mut Vec<gix_hash::ObjectId>, all_dirty: &mut bool, len: usize, id: &gix_hash::oid) {
    if *all_dirty || dirty_ids.last().is_some_and(|last| *last == id) {
        return;
    }
    // Visiting all entries in order is as fast as looking up more than an eighth of them individually.
    if dirty_ids.len() < len / 8 {
        dirty_ids.push(id.to_owned());
    } else {
        *all_dirty = true;
    }
}

/// Initialization
impl<'find, 'commit_graph, T> Graph<'find, 'commit_graph, T> {
    /// Create a new instance with `objects` to retrieve commits and optionally `commit_graph` to accelerate commit access.
    ///
    /// ### Performance
    ///
    /// `find` should be optimized to access the same object repeatedly, ideally with an object cache to keep the last couple of
    /// most recently used commits.
    /// Furthermore, **none-existing commits should not trigger the pack-db to be refreshed.** Otherwise, performance may be sub-optimal
    /// in shallow repositories as running into non-existing commits will trigger a refresh of the `packs` directory.
    pub fn new(
        objects: impl gix_object::Find + 'find,
        commit_graph: Option<&'commit_graph gix_commitgraph::Graph>,
    ) -> Self {
        Graph {
            find: Box::new(objects),
            commit_graph: commit_graph.map(CommitGraph::Borrowed),
            map: gix_hashtable::HashMap::default(),
            dirty_ids: Vec::new(),
            all_dirty: false,
            buf: Vec::new(),
            parent_buf: Vec::new(),
        }
    }

    /// Use an owned commit-graph instead of borrowing one. Pass `None` to remove the commit-graph.
    /// Discards previously stored commit data, which may describe a different graph.
    pub fn with_owned_commit_graph(self, commit_graph: Option<gix_commitgraph::Graph>) -> Graph<'find, 'static, T> {
        let Graph {
            find,
            mut map,
            buf,
            parent_buf,
            ..
        } = self;
        map.clear();
        Graph {
            find,
            commit_graph: commit_graph.map(CommitGraph::Owned),
            map,
            dirty_ids: Vec::new(),
            all_dirty: false,
            buf,
            parent_buf,
        }
    }
}

/// Commit based methods
impl<T> Graph<'_, '_, Commit<T>> {
    /// Lookup `id` in the graph, but insert it if it's not yet present by looking it up without failing if the commit doesn't exist.
    /// Call `new_data()` to obtain data for a newly inserted commit.
    /// `update_data(data)` gets run either on existing or on new data.
    ///
    /// Return `Ok(Some(commit))` with a mutable reference to the stored commit after updating its data,
    /// or `Ok(None)` if `id` isn't stored in the graph and the object doesn't exist or isn't a commit.
    /// Return an error if looking up or decoding a newly inserted commit fails.
    /// Note that none of the data updates happen if no commit was found.
    pub fn get_or_insert_commit_default(
        &mut self,
        id: gix_hash::ObjectId,
        new_data: impl FnOnce() -> T,
        update_data: impl FnOnce(&mut T),
    ) -> Result<Option<&mut Commit<T>>> {
        self.mark_dirty(&id);
        Ok(Some(match self.map.entry(id) {
            gix_hashtable::hash_map::Entry::Vacant(entry) => {
                let res = try_lookup(
                    &id,
                    None,
                    &*self.find,
                    self.commit_graph.as_ref().map(CommitGraph::as_ref),
                    &mut self.buf,
                )?;
                let commit = match res {
                    None => return Ok(None),
                    Some(commit) => commit,
                };
                let mut commit = commit.to_owned(new_data)?;
                update_data(&mut commit.data);
                entry.insert(commit)
            }
            gix_hashtable::hash_map::Entry::Occupied(entry) => {
                let commit = entry.into_mut();
                update_data(&mut commit.data);
                commit
            }
        }))
    }

    /// For each stored commit, call `clear` on its data.
    ///
    /// Prefer [`reset_commit_data(drop)`](Self::reset_commit_data()) if `clear` merely assigns the default value
    /// and changes are made through mutable access to the graph.
    pub fn clear_commit_data(&mut self, mut clear: impl FnMut(&mut T)) {
        self.all_dirty = true;
        self.map.values_mut().for_each(|c| clear(&mut c.data));
    }
}

/// Commit based methods
impl<T: Default> Graph<'_, '_, Commit<T>> {
    /// Replace the data of commits inserted or mutably accessed since the last reset with `T::default()`,
    /// passing the old values to `consume`. Pass `drop` to discard them. This keeps resets cheap when a traversal
    /// uses only a few of the cached commits.
    ///
    /// `consume` may also receive default values, even repeatedly for the same commit. Changes made through shared
    /// references by means of interior mutability go unnoticed; use [`clear_commit_data()`](Self::clear_commit_data())
    /// to visit every commit exactly once.
    pub fn reset_commit_data(&mut self, mut consume: impl FnMut(T)) {
        // If defaulting or consuming data panics, the next reset must revisit every commit.
        let mut reset = |commit: &mut Commit<T>| consume(std::mem::take(&mut commit.data));
        if std::mem::replace(&mut self.all_dirty, true) {
            self.dirty_ids.clear();
            self.map.values_mut().for_each(reset);
        } else {
            for id in self.dirty_ids.drain(..) {
                if let Some(commit) = self.map.get_mut(&id) {
                    reset(commit);
                }
            }
        }
        self.all_dirty = false;
    }

    /// Lookup `id` in the graph, but insert it if it's not yet present by looking it up without failing if the commit doesn't exist.
    /// Newly inserted commits are populated with default data.
    /// `update_data(data)` gets run either on existing or on new data.
    ///
    /// Return `Ok(Some(commit))` with a mutable reference to the stored commit after updating its data,
    /// or `Ok(None)` if `id` isn't stored in the graph and the object doesn't exist or isn't a commit.
    /// Return an error if looking up or decoding a newly inserted commit fails.
    /// Note that none of the data updates happen if no commit was found.
    ///
    /// If only commit data is desired without the need for attaching custom data, use
    /// [`try_lookup(id).to_owned()`][Graph::try_lookup()] instead.
    pub fn get_or_insert_commit(
        &mut self,
        id: gix_hash::ObjectId,
        update_data: impl FnOnce(&mut T),
    ) -> Result<Option<&mut Commit<T>>> {
        self.get_or_insert_commit_default(id, T::default, update_data)
    }

    /// Lookup `id` in the graph, but insert it if it's not yet present by looking it up without failing if the commit doesn't exist.
    /// `update_commit(commit)` gets run either on existing or on new data.
    ///
    /// Return `Ok(Some(commit))` with a mutable reference to the stored commit after updating it,
    /// or `Ok(None)` if `id` isn't stored in the graph and the object doesn't exist or isn't a commit.
    /// Return an error if looking up or decoding a newly inserted commit fails.
    /// Note that none of the data updates happen if no commit was found.
    pub fn get_or_insert_full_commit(
        &mut self,
        id: gix_hash::ObjectId,
        update_commit: impl FnOnce(&mut Commit<T>),
    ) -> Result<Option<&mut Commit<T>>> {
        self.get_or_insert_full_commit_at(id, |_| None, |commit, _pos| update_commit(commit))
    }

    /// Like [`get_or_insert_full_commit()`](Self::get_or_insert_full_commit()), but if `id` isn't stored yet
    /// and a [commit-graph](Self::commit_graph()) is available, call `pos(commit_graph)` for a position hint.
    /// A matching position avoids searching for `id`. A missing, out-of-bounds or mismatched hint uses the usual lookup.
    ///
    /// `update_commit(commit, pos)` also receives the position of `commit` in the commit-graph if it was just read
    /// from there. It's `None` if `commit` was already stored or isn't part of the commit-graph.
    /// With it, the [positions of its parents](gix_commitgraph::file::Commit::iter_parents()) are known when
    /// inserting them.
    pub fn get_or_insert_full_commit_at(
        &mut self,
        id: gix_hash::ObjectId,
        pos: impl FnOnce(&gix_commitgraph::Graph) -> Option<gix_commitgraph::Position>,
        update_commit: impl FnOnce(&mut Commit<T>, Option<gix_commitgraph::Position>),
    ) -> Result<Option<&mut Commit<T>>> {
        self.mark_dirty(&id);
        let commit_graph = self.commit_graph.as_ref().map(CommitGraph::as_ref);
        Ok(Some(match self.map.entry(id) {
            gix_hashtable::hash_map::Entry::Vacant(entry) => {
                // The position can be anything, but `try_lookup()` relies on it.
                let pos = commit_graph
                    .and_then(|cache| pos(cache).filter(|pos| pos.0 < cache.num_commits() && cache.id_at(*pos) == id));
                let res = try_lookup(&id, pos, &*self.find, commit_graph, &mut self.buf)?;
                let commit = match res {
                    None => return Ok(None),
                    Some(commit) => commit,
                };
                let pos = match commit.backing {
                    Either::Left(_) => None,
                    Either::Right((_, pos)) => Some(pos),
                };
                let mut commit = commit.to_owned(T::default)?;
                update_commit(&mut commit, pos);
                entry.insert(commit)
            }
            gix_hashtable::hash_map::Entry::Occupied(entry) => {
                let commit = entry.into_mut();
                update_commit(commit, None);
                commit
            }
        }))
    }
}

/// Lazy commit access
impl<T> Graph<'_, '_, T> {
    /// Lookup `id` without failing if the commit doesn't exist or `id` isn't a commit,
    /// and assure that `id` is inserted into our set
    /// with a `default` value assigned to it.
    /// `update_data(data)` gets run either on existing or on new data.
    ///
    /// Return `Ok(Some(commit))` with a lazy commit handle after updating its associated data,
    /// or `Ok(None)` if the object doesn't exist or isn't a commit. Return an error if object lookup fails.
    /// Note that none of the data updates happen if no commit was found.
    ///
    /// If only commit data is desired without the need for attaching custom data, use
    /// [`try_lookup(id)`][Graph::try_lookup()] instead.
    pub fn try_lookup_or_insert_default(
        &mut self,
        id: gix_hash::ObjectId,
        default: impl FnOnce() -> T,
        update_data: impl FnOnce(&mut T),
    ) -> Result<Option<LazyCommit<'_, '_>>> {
        self.mark_dirty(&id);
        let res = try_lookup(
            &id,
            None,
            &*self.find,
            self.commit_graph.as_ref().map(CommitGraph::as_ref),
            &mut self.buf,
        )?;
        Ok(res.inspect(|_commit| match self.map.entry(id) {
            gix_hashtable::hash_map::Entry::Vacant(entry) => {
                let mut data = default();
                update_data(&mut data);
                entry.insert(data);
            }
            gix_hashtable::hash_map::Entry::Occupied(mut entry) => {
                update_data(entry.get_mut());
            }
        }))
    }

    /// Try to lookup `id` and return `Ok(Some(commit))` with a lazy commit handle for accessing its data,
    /// or `Ok(None)` if the object doesn't exist or isn't a commit. Return an error if object lookup fails.
    ///
    /// It's possible that commits don't exist if the repository is shallow.
    pub fn try_lookup(&mut self, id: &gix_hash::oid) -> Result<Option<LazyCommit<'_, '_>>> {
        try_lookup(
            id,
            None,
            &*self.find,
            self.commit_graph.as_ref().map(CommitGraph::as_ref),
            &mut self.buf,
        )
    }

    /// Lookup `id` and return `Ok(commit)` with a lazy commit handle.
    /// Return an error if the object doesn't exist or isn't a commit, or if object lookup fails.
    pub fn lookup(&mut self, id: &gix_hash::oid) -> Result<LazyCommit<'_, '_>> {
        lookup(
            id,
            &*self.find,
            self.commit_graph.as_ref().map(CommitGraph::as_ref),
            &mut self.buf,
        )
    }
}

fn lookup<'graph, 'commit_graph>(
    id: &gix_hash::oid,
    objects: &dyn gix_object::Find,
    commit_graph: Option<&'commit_graph gix_commitgraph::Graph>,
    buf: &'graph mut Vec<u8>,
) -> Result<LazyCommit<'graph, 'commit_graph>> {
    try_lookup(id, None, objects, commit_graph, buf)?
        .ok_or_raise(|| gix_error::message!("An object with id {id} could not be found").not_found())
}

/// `pos` must be the position of `id` in `commit_graph` if it is set, which avoids searching for `id` there.
fn try_lookup<'graph, 'commit_graph>(
    id: &gix_hash::oid,
    pos: Option<gix_commitgraph::Position>,
    objects: &dyn gix_object::Find,
    commit_graph: Option<&'commit_graph gix_commitgraph::Graph>,
    buf: &'graph mut Vec<u8>,
) -> Result<Option<LazyCommit<'graph, 'commit_graph>>> {
    if let Some(commit_graph) = commit_graph
        && let Some(pos) = pos.or_else(|| commit_graph.lookup(id))
    {
        return Ok(Some(LazyCommit {
            object_hash: id.kind(),
            backing: Either::Right((commit_graph, pos)),
        }));
    }
    Ok(match objects.try_find(id, buf)? {
        Some(data) => data.kind.is_commit().then_some(LazyCommit {
            object_hash: data.object_hash,
            backing: Either::Left(buf),
        }),
        None => None,
    })
}

impl<'a, T> Index<&'a gix_hash::oid> for Graph<'_, '_, T> {
    type Output = T;

    fn index(&self, index: &'a oid) -> &Self::Output {
        &self.map[index]
    }
}

/// A commit that contains all information we can obtain through the commit-graph, which is typically enough to fuel any graph iteration.
pub struct Commit<T> {
    /// The parents of the commit.
    pub parents: SmallVec<[gix_hash::ObjectId; 1]>,
    /// The time at which the commit was created.
    pub commit_time: SecondsSinceUnixEpoch,
    /// The generation of the commit, if read from a commit-graph, including uncomputed or capped values.
    pub generation: Option<Generation>,
    /// The corrected commit date (generation version 2), if every commit-graph layer provides it.
    ///
    /// Unlike the timestamp, this value is strictly greater than the value of each parent.
    /// Git reserves zero for unavailable generation data.
    pub corrected_commit_date: Option<std::num::NonZeroU64>,
    /// Any kind of data to associate with this commit.
    pub data: T,
}

impl<T> std::fmt::Debug for Commit<T>
where
    T: std::fmt::Debug,
{
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Commit")
            .field("parents", &self.parents)
            .field("commit_time", &self.commit_time)
            .field("generation", &self.generation)
            .field("corrected_commit_date", &self.corrected_commit_date)
            .field("data", &self.data)
            .finish()
    }
}

impl<T> Clone for Commit<T>
where
    T: Clone,
{
    fn clone(&self) -> Self {
        Commit {
            parents: self.parents.clone(),
            commit_time: self.commit_time,
            generation: self.generation,
            corrected_commit_date: self.corrected_commit_date,
            data: self.data.clone(),
        }
    }
}

/// A commit that provides access to graph-related information, on demand.
///
/// The owned version of this type is called [`Commit`] and can be obtained by calling [`LazyCommit::to_owned()`].
pub struct LazyCommit<'graph, 'commit_graph> {
    object_hash: gix_hash::Kind,
    backing: Either<&'graph [u8], (&'commit_graph gix_commitgraph::Graph, gix_commitgraph::Position)>,
}

enum Either<T, U> {
    Left(T),
    Right(U),
}
