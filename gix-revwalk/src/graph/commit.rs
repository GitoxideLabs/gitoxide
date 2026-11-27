use gix_date::SecondsSinceUnixEpoch;
use gix_error::{ErrorExt, Result, message};
use gix_error::{ResultExt, corruption};
use smallvec::SmallVec;

use super::LazyCommit;
use crate::graph::{Commit, Either, Generation};

impl<'graph, 'commit_graph> LazyCommit<'graph, 'commit_graph> {
    /// Return the ID of this commit's root tree.
    pub fn tree_id(&self) -> Result<gix_hash::ObjectId> {
        match &self.backing {
            Either::Left(buf) => gix_object::CommitRefIter::from_bytes(buf, self.object_hash).tree_id(),
            Either::Right((commit_graph, pos)) => Ok(commit_graph.commit_at(*pos).root_tree_id().into()),
        }
    }

    /// Return an iterator over the parents of this commit.
    pub fn iter_parents(&self) -> Parents<'graph, 'commit_graph> {
        let backing = match &self.backing {
            Either::Left(buf) => Either::Left(gix_object::CommitRefIter::from_bytes(buf, self.object_hash)),
            Either::Right((commit_graph, pos)) => {
                Either::Right((*commit_graph, commit_graph.commit_at(*pos).iter_parents()))
            }
        };
        Parents { backing }
    }

    /// Returns the timestamp at which this commit was created.
    ///
    /// This is the single-most important date for determining recency of commits.
    /// Note that this can only fail if the commit is backed by the object database *and* parsing fails.
    pub fn committer_timestamp(&self) -> Result<SecondsSinceUnixEpoch> {
        Ok(match &self.backing {
            Either::Left(buf) => gix_object::CommitRefIter::from_bytes(buf, self.object_hash)
                .committer()?
                .seconds(),
            Either::Right((commit_graph, pos)) => {
                commit_graph.commit_at(*pos).committer_timestamp() as SecondsSinceUnixEpoch
            } // a cast as we cannot represent the error and trying seems overkill
        })
    }

    /// Returns the generation of the commit if it is backed by a commit graph.
    pub fn generation(&self) -> Option<Generation> {
        match &self.backing {
            Either::Left(_) => None,
            Either::Right((commit_graph, pos)) => Some(commit_graph.commit_at(*pos).generation()),
        }
    }

    /// Return the corrected commit date if all layers of the backing commit graph provide it.
    ///
    /// This can fail if an overflow offset in the commit graph is malformed.
    pub fn corrected_commit_date(&self) -> Result<Option<u64>> {
        match &self.backing {
            Either::Right((commit_graph, pos)) if commit_graph.corrected_commit_dates_available() => {
                commit_graph.commit_at(*pos).corrected_commit_date()
            }
            _ => Ok(None),
        }
    }

    /// Returns the generation of the commit and its commit-time, either from the commit-graph if available, or parsed from the object buffer.
    pub fn generation_and_timestamp(&self) -> Result<(Option<Generation>, SecondsSinceUnixEpoch)> {
        Ok(match &self.backing {
            Either::Left(buf) => (
                None,
                gix_object::CommitRefIter::from_bytes(buf, self.object_hash)
                    .committer()?
                    .seconds(),
            ),
            Either::Right((commit_graph, pos)) => {
                let commit = commit_graph.commit_at(*pos);
                (
                    Some(commit.generation()),
                    // a cast as we cannot represent the error and trying seems overkill
                    commit.committer_timestamp() as SecondsSinceUnixEpoch,
                )
            }
        })
    }

    /// Convert ourselves into an owned version, which effectively detaches us from the underlying graph.
    /// Use `new_data()` to provide the `data` field for the owned `Commit`.
    pub fn to_owned<T>(&self, new_data: impl FnOnce() -> T) -> Result<Commit<T>> {
        let data = new_data();
        Ok(match &self.backing {
            Either::Left(buf) => {
                use gix_object::commit::ref_iter::Token;
                let iter = gix_object::CommitRefIter::from_bytes(buf, self.object_hash);
                let mut parents = SmallVec::default();
                let mut timestamp = None;
                for token in iter {
                    match token.or_raise(|| corruption("A commit could not be decoded during traversal"))? {
                        Token::Tree { .. } => {}
                        Token::Parent { id } => parents.push(id),
                        Token::Author { .. } => {}
                        Token::Committer { signature } => {
                            timestamp = Some(signature.seconds());
                            break;
                        }
                        _ => {
                            unreachable!(
                                "we break naturally after seeing the committer which is always at the same spot"
                            )
                        }
                    }
                }
                Commit {
                    parents,
                    commit_time: timestamp.unwrap_or_default(),
                    generation: None,
                    corrected_commit_date: None,
                    data,
                }
            }
            Either::Right((commit_graph, pos)) => {
                let mut parents = SmallVec::default();
                let commit = commit_graph.commit_at(*pos);
                for pos in commit.iter_parents() {
                    let pos =
                        pos.or_raise(|| corruption("Could not find commit position in graph when traversing parents"))?;
                    parents.push(commit_graph.id_at(pos).to_owned());
                }
                let actual = commit.committer_timestamp();
                Commit {
                    parents,
                    commit_time: SecondsSinceUnixEpoch::try_from(actual).or_raise(|| {
                        message!("Commit-graph time could not be presented as signed integer: {actual}").corrupted()
                    })?,
                    generation: Some(commit.generation()),
                    corrected_commit_date: if commit_graph.corrected_commit_dates_available() {
                        commit.corrected_commit_date()?.and_then(std::num::NonZeroU64::new)
                    } else {
                        None
                    },
                    data,
                }
            }
        })
    }
}

/// An iterator over the parents of a commit.
pub struct Parents<'graph, 'commit_graph> {
    backing: Either<
        gix_object::CommitRefIter<'graph>,
        (
            &'commit_graph gix_commitgraph::Graph,
            gix_commitgraph::file::commit::Parents<'commit_graph>,
        ),
    >,
}

impl Parents<'_, '_> {
    /// Like [`Iterator::next()`], but with the position of the parent if it was read from the commit-graph.
    pub(crate) fn next_with_pos(&mut self) -> Option<Result<(gix_hash::ObjectId, Option<gix_commitgraph::Position>)>> {
        match &mut self.backing {
            Either::Left(it) => {
                for token in it {
                    match token {
                        Ok(gix_object::commit::ref_iter::Token::Tree { .. }) => continue,
                        Ok(gix_object::commit::ref_iter::Token::Parent { id }) => return Some(Ok((id, None))),
                        Ok(_unused_token) => break,
                        Err(err) => {
                            return Some(Err(
                                err.and_raise(corruption("An error occurred when parsing commit parents"))
                            ));
                        }
                    }
                }
                None
            }
            Either::Right((commit_graph, it)) => it.next().map(|r| {
                r.map(|pos| (commit_graph.id_at(pos).to_owned(), Some(pos)))
                    .or_raise(|| corruption("An error occurred when parsing parents from the commit graph"))
            }),
        }
    }
}

impl Iterator for Parents<'_, '_> {
    type Item = Result<gix_hash::ObjectId>;

    fn next(&mut self) -> Option<Self::Item> {
        self.next_with_pos().map(|parent| parent.map(|(id, _pos)| id))
    }
}
