mod graph {
    mod commit {
        use gix_testtools::size_ok;

        #[test]
        fn size_of_commit() {
            let actual = std::mem::size_of::<gix_revwalk::graph::Commit<()>>();
            let sha1 = 56;
            let sha256_extra = 16;
            let expected = sha1 + sha256_extra;
            assert!(
                size_ok(actual, expected),
                "We might see quite a lot of these, so they shouldn't grow unexpectedly: {actual} <~ {expected}"
            );
        }
    }

    mod reset_commit_data {
        use std::panic::{AssertUnwindSafe, catch_unwind};

        use gix_error::{ErrorExt, TestResult, message};
        use gix_hash::ObjectId;
        use gix_revwalk::graph::Commit;

        type Graph<'find> = gix_revwalk::Graph<'find, 'static, Commit<bool>>;

        #[test]
        fn changes_by_each_mutating_method_are_reset_selectively() -> TestResult {
            let history = LinearHistory::new(100);
            let commit_ids = &history.0;
            type Mutation<'a> = &'a dyn Fn(&mut Graph<'_>, usize) -> TestResult;
            let mutations: [(&str, Mutation<'_>); 8] = [
                ("insert()", &|graph, pos| {
                    graph.insert(commit_ids[pos], changed_commit());
                    Ok(())
                }),
                ("insert_data()", &|graph, pos| {
                    graph.insert_data(commit_ids[pos], |commit| commit.to_owned(|| true))?;
                    Ok(())
                }),
                ("insert_parents()", &|graph, pos| {
                    Ok(graph.insert_parents(
                        &commit_ids[pos + 1],
                        &mut |_parent_id, _time| changed_commit(),
                        &mut |_parent_id, parent| parent.data = true,
                        false,
                    )?)
                }),
                ("insert_parents_with_lookup()", &|graph, pos| {
                    Ok(graph.insert_parents_with_lookup(
                        &commit_ids[pos + 1],
                        &mut |_parent_id, parent, existing| {
                            if let Some(existing) = existing {
                                existing.data = true;
                            }
                            parent.to_owned(|| true)
                        },
                    )?)
                }),
                ("get_or_insert_commit_default()", &|graph, pos| {
                    graph.get_or_insert_commit_default(commit_ids[pos], || true, |data| *data = true)?;
                    Ok(())
                }),
                ("get_or_insert_commit()", &|graph, pos| {
                    let commit = graph.get_or_insert_commit(commit_ids[pos], |_data| {})?;
                    commit.expect("the commit exists").data = true;
                    Ok(())
                }),
                ("get_or_insert_full_commit()", &|graph, pos| {
                    graph.get_or_insert_full_commit(commit_ids[pos], |commit| commit.data = true)?;
                    Ok(())
                }),
                ("try_lookup_or_insert_default()", &|graph, pos| {
                    graph.try_lookup_or_insert_default(commit_ids[pos], changed_commit, |commit| {
                        commit.data = true;
                    })?;
                    Ok(())
                }),
            ];
            for (method, mutate) in mutations {
                for (pos, state) in [(0, "a new"), (50, "an existing")] {
                    let mut graph = unchanged_graph_without_first_commit(&history)?;
                    mutate(&mut graph, pos)?;
                    assert!(
                        graph.get(&commit_ids[pos]).is_some_and(|commit| commit.data),
                        "{method} changes the data of {state} commit"
                    );
                    assert_eq!(
                        count_resets(&mut graph),
                        1,
                        "{method} of {state} commit: only the changed commit is visited"
                    );
                    assert_all_unchanged(&graph, &history);
                }
            }

            let mut graph = unchanged_graph_without_first_commit(&history)?;
            graph.get_mut(&commit_ids[50]).expect("the commit is present").data = true;
            assert_eq!(
                count_resets(&mut graph),
                1,
                "get_mut(): only the changed commit is visited"
            );
            assert_all_unchanged(&graph, &history);
            assert_eq!(count_resets(&mut graph), 0, "there is nothing to do without changes");
            Ok(())
        }

        #[test]
        fn changes_are_reset_even_if_the_changing_method_fails() -> TestResult {
            let history = LinearHistory::new(100);
            let mut graph = unchanged_graph_without_first_commit(&history)?;
            let res = graph.insert_parents_with_lookup(&history.0[51], &mut |_parent_id, _parent, existing| {
                existing.expect("the parent is present").data = true;
                Err(message("failure after changing the parent").raise())
            });
            assert!(res.is_err(), "the failure is passed on: {res:?}");
            assert_eq!(
                count_resets(&mut graph),
                1,
                "the change is known even though the method failed"
            );
            assert_all_unchanged(&graph, &history);
            Ok(())
        }

        #[test]
        fn an_interrupted_reset_does_not_forget_the_remaining_changes() -> TestResult {
            let history = LinearHistory::new(100);
            let mut graph = unchanged_graph_without_first_commit(&history)?;
            for commit_id in &history.0[1..=2] {
                graph.get_mut(commit_id).expect("the commit is present").data = true;
            }
            let interrupted = catch_unwind(AssertUnwindSafe(|| graph.reset_commit_data(|_| panic!("stop"))));
            assert!(interrupted.is_err(), "the callback must run on changed data");
            let mut remaining = 0;
            graph.reset_commit_data(|changed| remaining += usize::from(changed));
            assert_eq!(remaining, 1, "only the value not taken before unwinding remains");
            assert_all_unchanged(&graph, &history);
            Ok(())
        }

        #[test]
        fn all_commits_are_reset_if_too_many_may_have_changed() -> TestResult {
            let history = LinearHistory::new(100);
            let mut graph = unchanged_graph_without_first_commit(&history)?;
            for commit_id in &history.0[1..] {
                graph.get_mut(commit_id).expect("the commit is present").data = true;
            }
            assert_eq!(
                count_resets(&mut graph),
                graph.len(),
                "tracking each change isn't worth it if most commits changed"
            );
            assert_all_unchanged(&graph, &history);

            graph.get_mut(&history.0[50]).expect("the commit is present").data = true;
            assert_eq!(
                count_resets(&mut graph),
                1,
                "changes are tracked anew after all commits were reset"
            );
            assert_all_unchanged(&graph, &history);

            graph.clear_commit_data(|data| *data = true);
            assert!(
                history.0[1..].iter().all(|commit_id| graph[commit_id].data),
                "clearing can set any value"
            );
            assert_eq!(
                count_resets(&mut graph),
                graph.len(),
                "clearing commit data may have changed each commit"
            );
            assert_all_unchanged(&graph, &history);

            graph.get_mut(&history.0[50]).expect("the commit is present").data = true;
            graph.clear();
            assert_eq!(count_resets(&mut graph), 0, "an empty graph has nothing to reset");
            Ok(())
        }

        fn count_resets(graph: &mut Graph<'_>) -> usize {
            let mut visits = 0;
            graph.reset_commit_data(|_| visits += 1);
            visits
        }

        fn assert_all_unchanged(graph: &Graph<'_>, history: &LinearHistory) {
            let commits: Vec<_> = history.0.iter().filter_map(|commit_id| graph.get(commit_id)).collect();
            assert_eq!(commits.len(), graph.len(), "all commits in the graph are checked");
            assert!(
                commits.iter().all(|commit| !commit.data),
                "the data of all commits is the default value after a reset: {graph:?}"
            );
        }

        fn changed_commit() -> Commit<bool> {
            Commit {
                parents: Default::default(),
                commit_time: 0,
                generation: None,
                corrected_commit_date: None,
                data: true,
            }
        }

        /// Return a graph with all commits of `history` but the first one, which remains to be inserted.
        /// Each commit is inserted with changed data that is then reset.
        fn unchanged_graph_without_first_commit(history: &LinearHistory) -> TestResult<Graph<'_>> {
            let mut graph = Graph::new(history, None);
            for commit_id in &history.0[1..] {
                graph.get_or_insert_commit_default(*commit_id, || true, |_data| {})?;
            }
            assert_eq!(count_resets(&mut graph), graph.len(), "each inserted commit is reset");
            assert_all_unchanged(&graph, history);
            Ok(graph)
        }

        /// An object database with the given commits, each having its predecessor as only parent.
        struct LinearHistory(Vec<ObjectId>);

        impl LinearHistory {
            fn new(num_commits: u8) -> Self {
                let hash_len = gix_testtools::object_hash().len_in_bytes();
                LinearHistory(
                    (1..=num_commits)
                        .map(|byte| ObjectId::from_bytes_or_panic(&vec![byte; hash_len]))
                        .collect(),
                )
            }
        }

        impl gix_object::Find for LinearHistory {
            fn try_find<'a>(
                &self,
                id: &gix_hash::oid,
                buffer: &'a mut Vec<u8>,
            ) -> gix_error::Result<Option<gix_object::Data<'a>>> {
                let Some(pos) = self.0.iter().position(|commit_id| *commit_id == id) else {
                    return Ok(None);
                };
                let tree_id = id.kind().null();
                let parent = pos
                    .checked_sub(1)
                    .map(|parent_pos| format!("parent {}\n", self.0[parent_pos]))
                    .unwrap_or_default();
                buffer.clear();
                buffer.extend_from_slice(
                    format!(
                        "tree {tree_id}
{parent}author a <a@example.com> 0 +0000
committer a <a@example.com> 0 +0000

"
                    )
                    .as_bytes(),
                );
                Ok(Some(gix_object::Data::new(buffer, gix_object::Kind::Commit, id.kind())))
            }
        }
    }

    use gix_commitgraph::Position;
    use gix_error::TestResult;
    use gix_hash::ObjectId;
    use gix_revwalk::{Graph, graph::Commit};

    /// A repository along with the id, committer time and parents of each of its commits, as seen by Git.
    struct Fixture {
        odb: gix_odb::Handle,
        /// It contains all commits but the most recent one, in two files.
        cache: gix_commitgraph::Graph,
        /// Like `cache`, but commits in its first file can't be found by their id.
        cache_without_lookup: gix_commitgraph::Graph,
        commits: Vec<(ObjectId, i64, Vec<ObjectId>)>,
    }

    impl Fixture {
        fn new() -> TestResult<Self> {
            let (root, ()) =
                gix_testtools::scripted_fixture_read_only_with_post("make_repo_with_commit_graph.sh", 1, |fixture| {
                    if let gix_testtools::FixtureState::Uninitialized(root) = fixture {
                        let graphs_dir = root.join("info-without-lookup/commit-graphs");
                        let chain = std::fs::read_to_string(graphs_dir.join("commit-graph-chain"))?;
                        let first_file = chain.lines().next().expect("the chain has two files");
                        let first_file = graphs_dir.join(format!("graph-{first_file}.graph"));
                        let mut data = std::fs::read(&first_file)?;
                        let table_end = 8 + usize::from(data[6]) * 12;
                        let fan_out = data[8..table_end]
                            .as_chunks::<12>()
                            .0
                            .iter()
                            .find(|entry| &entry[..4] == b"OIDF")
                            .expect("Git writes a fan-out chunk");
                        let fan_out_offset = usize::try_from(u64::from_be_bytes(fan_out[4..].try_into()?))?;
                        // Claim that all ids start with a null-byte, which leaves no place to search for other ids.
                        let (entries, num_commits) = data[fan_out_offset..][..256 * 4].split_at_mut(255 * 4);
                        for entry in entries.as_chunks_mut::<4>().0 {
                            entry.copy_from_slice(num_commits);
                        }
                        // Replace the read-only file rather than changing it.
                        let replacement = first_file.with_extension("replacement");
                        std::fs::write(&replacement, data)?;
                        gix_testtools::rename(replacement, first_file)?;
                    }
                    Ok(())
                })?;
            let objects_dir = root.join(".git/objects");
            let object_hash = gix_testtools::object_hash();
            let mut commits = Vec::new();
            for line in std::fs::read_to_string(root.join("commits.txt"))?.lines() {
                let mut fields = line.split(' ').filter(|field| !field.is_empty());
                let commit_id = ObjectId::from_hex(fields.next().expect("commit id").as_bytes())?;
                let commit_time = fields.next().expect("committer time").parse()?;
                let parents = fields
                    .map(|hex| ObjectId::from_hex(hex.as_bytes()))
                    .collect::<std::result::Result<_, _>>()?;
                commits.push((commit_id, commit_time, parents));
            }
            Ok(Fixture {
                odb: gix_odb::at(&objects_dir, object_hash)?,
                cache: gix_commitgraph::Graph::from_info_dir(&objects_dir.join("info"), object_hash)?,
                cache_without_lookup: gix_commitgraph::Graph::from_info_dir(
                    &root.join("info-without-lookup"),
                    object_hash,
                )?,
                commits,
            })
        }

        fn commit(&self, commit_id: &ObjectId) -> &(ObjectId, i64, Vec<ObjectId>) {
            self.commits
                .iter()
                .find(|(id, ..)| id == commit_id)
                .expect("all commits are known")
        }
    }

    #[test]
    fn get_or_insert_full_commit_at() -> TestResult {
        let fixture = Fixture::new()?;
        let (odb, cache) = (&fixture.odb, &fixture.cache);
        let num_commits = cache.num_commits();
        assert_eq!(
            num_commits as usize,
            fixture.commits.len() - 1,
            "only the tip is missing in the commit-graph"
        );

        let all_positions = (0..=num_commits).chain([u32::MAX]).map(|pos| Some(Position(pos)));
        for (commit_id, commit_time, parents) in &fixture.commits {
            let actual_pos = cache.lookup(commit_id);
            let mut graph: Graph<'_, '_, Commit<u8>> = Graph::new(odb, Some(cache));
            let expected = graph
                .get_or_insert_full_commit(*commit_id, |_| {})?
                .expect("present")
                .clone();
            assert_eq!(expected.parents.as_slice(), parents, "parents are the same as in Git");
            assert_eq!(expected.commit_time, *commit_time, "the time is the same as in Git");
            assert_eq!(
                expected.generation.is_some(),
                actual_pos.is_some(),
                "only the commit-graph provides generations"
            );
            let lazy_commit = graph.lookup(commit_id)?;
            assert_eq!(
                lazy_commit.generation_and_timestamp()?,
                (expected.generation, *commit_time),
                "generation and time are the same when read on demand"
            );
            assert_eq!(
                lazy_commit.corrected_commit_date()?,
                expected.corrected_commit_date.map(std::num::NonZeroU64::get),
                "the corrected commit date is the same when read on demand"
            );
            assert_eq!(
                expected.corrected_commit_date.is_some(),
                actual_pos.is_some(),
                "Git writes corrected commit dates by default"
            );

            for pos in all_positions.clone().chain([None]) {
                let mut graph: Graph<'_, '_, Commit<u8>> = Graph::new(odb, Some(cache));
                let mut new_pos = None;
                let commit = graph
                    .get_or_insert_full_commit_at(
                        *commit_id,
                        |_| pos,
                        |commit, pos| {
                            commit.data += 1;
                            new_pos = Some(pos);
                        },
                    )?
                    .expect("present");
                assert_eq!(
                    format!("{commit:?}"),
                    format!(
                        "{:?}",
                        Commit {
                            data: 1,
                            ..expected.clone()
                        }
                    ),
                    "the commit is the one named by its id, whatever {pos:?} refers to"
                );
                assert_eq!(
                    new_pos,
                    Some(actual_pos),
                    "new commits are passed with their actual position in the commit-graph, if they are in there"
                );

                let commit = graph
                    .get_or_insert_full_commit_at(
                        *commit_id,
                        |_| unreachable!("stored commits don't need a position"),
                        |commit, pos| {
                            commit.data += 1;
                            new_pos = Some(pos);
                        },
                    )?
                    .expect("still present");
                assert_eq!(commit.data, 2, "stored commits are updated as well");
                assert_eq!(
                    new_pos,
                    Some(None),
                    "the position of stored commits isn't known anymore"
                );
            }

            let mut graph: Graph<'_, '_, Commit<u8>> = Graph::new(odb, None);
            let mut new_pos = None;
            let commit = graph
                .get_or_insert_full_commit_at(
                    *commit_id,
                    |_| unreachable!("there is no commit-graph to have a position in"),
                    |_, pos| new_pos = Some(pos),
                )?
                .expect("present");
            assert_eq!(commit.generation, None, "the commit was read from the object database");
            assert_eq!(new_pos, Some(None), "without commit-graph, there is no position");
        }

        let mut graph: Graph<'_, '_, Commit<u8>> = Graph::new(odb, Some(cache));
        let missing_commit_id = ObjectId::null(gix_testtools::object_hash());
        for pos in all_positions.chain([None]) {
            let commit = graph.get_or_insert_full_commit_at(
                missing_commit_id,
                |_| pos,
                |_, _| unreachable!("there is no commit to update"),
            )?;
            assert!(commit.is_none(), "{pos:?} doesn't make a missing commit available");
        }
        assert!(graph.is_empty(), "missing commits aren't inserted");
        Ok(())
    }

    #[test]
    fn insert_parents() -> TestResult {
        let fixture = Fixture::new()?;
        for cache in [None, Some(&fixture.cache)] {
            for first_parent in [false, true] {
                let mut graph: Graph<'_, '_, i64> = Graph::new(&fixture.odb, cache);
                let mut seen = Vec::new();
                for (commit_id, _, parents) in &fixture.commits {
                    let mut expected = Vec::new();
                    for parent_id in parents.iter().take(if first_parent { 1 } else { usize::MAX }) {
                        let is_new = !seen.contains(parent_id);
                        seen.push(*parent_id);
                        expected.push((*parent_id, fixture.commit(parent_id).1, is_new));
                    }

                    let actual = std::cell::RefCell::new(Vec::new());
                    graph.insert_parents(
                        commit_id,
                        &mut |parent_id, parent_time| {
                            actual.borrow_mut().push((parent_id, parent_time, true));
                            parent_time
                        },
                        &mut |parent_id, parent_time| actual.borrow_mut().push((parent_id, *parent_time, false)),
                        first_parent,
                    )?;
                    assert_eq!(
                        actual.into_inner(),
                        expected,
                        "parents are inserted once in order, with their committer time (first-parent: {first_parent}, \
                         commit-graph: {})",
                        cache.is_some()
                    );
                }
            }
        }
        Ok(())
    }

    #[test]
    fn insert_parents_with_lookup() -> TestResult {
        let fixture = Fixture::new()?;
        for cache in [None, Some(&fixture.cache)] {
            let mut graph: Graph<'_, '_, i64> = Graph::new(&fixture.odb, cache);
            let mut seen = Vec::new();
            for (commit_id, _, parents) in &fixture.commits {
                let mut expected = Vec::new();
                for parent_id in parents {
                    let (_, parent_time, grandparents) = fixture.commit(parent_id);
                    let is_new = !seen.contains(parent_id);
                    seen.push(*parent_id);
                    expected.push((*parent_id, *parent_time, grandparents.clone(), cache.is_some(), is_new));
                }

                let mut actual = Vec::new();
                graph.insert_parents_with_lookup(commit_id, &mut |parent_id, parent, existing| {
                    let parent_time = parent.committer_timestamp()?;
                    actual.push((
                        parent_id,
                        parent_time,
                        parent.iter_parents().collect::<gix_error::Result<Vec<_>>>()?,
                        parent.generation().is_some(),
                        existing.is_none_or(|time| *time != parent_time),
                    ));
                    Ok::<_, gix_error::Error>(parent_time)
                })?;
                assert_eq!(
                    actual,
                    expected,
                    "each parent is passed in order with the data of its own commit, and inserted once \
                     (commit-graph: {})",
                    cache.is_some()
                );
            }
        }
        Ok(())
    }

    #[test]
    fn positions_make_searching_the_commit_graph_unnecessary() -> TestResult {
        let fixture = Fixture::new()?;
        let (cache, cache_without_lookup) = (&fixture.cache, &fixture.cache_without_lookup);
        let is_hidden = |commit_id: &ObjectId| {
            cache.lookup(commit_id).is_some() && cache_without_lookup.lookup(commit_id).is_none()
        };
        assert!(
            fixture
                .commits
                .iter()
                .filter(|(commit_id, ..)| is_hidden(commit_id))
                .count()
                > 3,
            "most commits of the first file can't be found by their id"
        );

        // Without object database, the commit-graph is the only source of commits.
        let mut graph: Graph<'_, '_, Commit<()>> = Graph::new(gix_object::find::Never, Some(cache_without_lookup));
        for (commit_id, _, parents) in fixture.commits.iter().filter(|(commit_id, ..)| is_hidden(commit_id)) {
            let commit = graph.get_or_insert_full_commit(*commit_id, |_| {})?;
            assert!(commit.is_none(), "the commit can't be found by its id");
            let pos = cache.lookup(commit_id);
            let commit = graph
                .get_or_insert_full_commit_at(
                    *commit_id,
                    |_| pos,
                    |_, new_pos| {
                        assert_eq!(new_pos, pos, "the position didn't change");
                    },
                )?
                .expect("found by position");
            assert_eq!(commit.parents.as_slice(), parents, "it's the commit with that id");
        }

        let (child_id, _, parents) = fixture
            .commits
            .iter()
            .find(|(commit_id, _, parents)| !is_hidden(commit_id) && parents.iter().any(is_hidden))
            .expect("a commit in the second file has parents in the first");
        let mut graph: Graph<'_, '_, i64> = Graph::new(gix_object::find::Never, Some(cache_without_lookup));
        graph.insert_parents(child_id, &mut |_, parent_time| parent_time, &mut |_, _| {}, false)?;
        let mut graph_with_lookup: Graph<'_, '_, i64> = Graph::new(gix_object::find::Never, Some(cache_without_lookup));
        graph_with_lookup.insert_parents_with_lookup(child_id, &mut |_, parent, _| parent.committer_timestamp())?;
        for parent_id in parents {
            for graph in [&graph, &graph_with_lookup] {
                assert_eq!(
                    graph.get(parent_id),
                    Some(&fixture.commit(parent_id).1),
                    "parents are found by position even if they can't be found by their id"
                );
            }
        }
        Ok(())
    }
}
