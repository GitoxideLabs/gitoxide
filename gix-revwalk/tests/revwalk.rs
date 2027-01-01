mod paint {
    use gix_hash::ObjectId;
    use gix_revwalk::{Graph, graph::Commit, paint::Queue};

    bitflags::bitflags! {
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
        struct Flags: u8 {
            const VISIBLE = 1;
            const HIDDEN = 2;
            const ENQUEUED = 4;
        }
    }

    #[test]
    fn only_symmetric_differences_defer_exclusions_by_topological_level() -> gix_error::TestResult {
        let dir = gix_testtools::scripted_fixture_read_only("make_paint_queue.sh")?;
        let cache =
            gix_commitgraph::Graph::from_info_dir(&dir.join(".git/objects/info"), gix_testtools::object_hash())?;
        let mut roots: Vec<_> = cache.iter_commits().collect();
        roots.sort_by_key(gix_commitgraph::file::Commit::committer_timestamp);
        let older = roots[0].id().to_owned();
        let newer = roots[1].id().to_owned();
        let both = Flags::VISIBLE | Flags::HIDDEN;
        for (mut queue, expected) in [
            (
                Queue::for_range(Some(&cache), false, Flags::HIDDEN, Flags::ENQUEUED),
                newer,
            ),
            (Queue::new(Some(&cache), false, both, Flags::ENQUEUED), older),
        ] {
            let mut graph = Graph::new(gix_object::find::Never, Some(&cache));
            queue.insert(&mut graph, older, Flags::VISIBLE)?;
            queue.insert(&mut graph, newer, both)?;
            assert_eq!(
                queue.pop(&mut graph).map(|(id, _, _)| id),
                Some(expected),
                "ranges follow corrected dates, but a shared root cannot reach the other root"
            );
        }
        Ok(())
    }

    #[test]
    fn equal_dates_keep_insertion_order_and_new_paint_does_not_spend_an_extra_step() -> gix_error::TestResult {
        let hash_len = gix_testtools::object_hash().len_in_bytes();
        let ids: Vec<_> = (1..=7)
            .map(|byte| ObjectId::from_bytes_or_panic(&vec![byte; hash_len]))
            .collect();
        for require_exact in [false, true] {
            let mut graph = Graph::new(gix_object::find::Never, None);
            let mut queue = Queue::for_range(None, require_exact, Flags::HIDDEN, Flags::ENQUEUED);
            for &commit_id in &ids {
                let commit = Commit {
                    parents: Default::default(),
                    commit_time: 0,
                    generation: None,
                    corrected_commit_date: None,
                    data: Flags::empty(),
                };
                graph.insert(commit_id, commit);
                queue.insert(&mut graph, commit_id, Flags::VISIBLE)?;
                assert!(
                    queue.insert(&mut graph, commit_id, Flags::HIDDEN)?,
                    "the visible commit becomes hidden"
                );
            }
            let actual: Vec<_> = std::iter::from_fn(|| queue.pop(&mut graph))
                .map(|(id, flags, _)| {
                    assert_eq!(
                        flags,
                        Flags::VISIBLE | Flags::HIDDEN,
                        "propagate both colors but not the queue bit"
                    );
                    id
                })
                .collect();
            let expected = if require_exact { &ids[..] } else { &ids[..5] };
            assert_eq!(
                actual, expected,
                "each commit consumes at most one step, exact={require_exact}"
            );
            assert!(queue.pop(&mut graph).is_none(), "the cutoff is terminal");
        }
        Ok(())
    }
}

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
}
