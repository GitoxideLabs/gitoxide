use gix_error::TestResult;
use gix_revision::{
    ahead_behind_counts,
    ahead_behind_counts::{Options, Outcome},
    graph::Generation,
};

use super::{baseline, graph_with_unrelated_commits, tag_commit_id};
use crate::odb_at;

#[test]
fn date_cutoff_matches_git_without_walking_the_shared_tail() -> TestResult {
    let root = gix_testtools::scripted_fixture_read_only("make_ahead_behind_cutoff_repo.sh")?;
    let odb = odb_at(root.join(".git/objects"))?;
    let commit_graph =
        gix_commitgraph::Graph::from_info_dir(&odb.store_ref().path().join("info"), odb.store_ref().object_hash())?;
    let exact = Outcome { ahead: 1, behind: 0 };
    for scenario in ["ordered", "skewed", "six", "seven", "backdated", "tied", "late"] {
        let base_commit_id = tag_commit_id(&root, &format!("{scenario}-base"))?;
        let tip_commit_id = tag_commit_id(&root, &format!("{scenario}-tip"))?;
        let mut graph = gix_revision::Graph::new(&odb, None);
        let counts = ahead_behind_counts(tip_commit_id, base_commit_id, &mut graph, Default::default())?;
        assert_eq!(
            format!("{}\t{}\n", counts.ahead, counts.behind),
            std::fs::read_to_string(root.join(format!("{scenario}.count")))?,
            "{scenario} history matches Git's graphless count"
        );
        if matches!(scenario, "ordered" | "skewed") {
            let old_commit_id = tag_commit_id(&root, &format!("{scenario}-old"))?;
            assert!(
                !graph.contains(&old_commit_id),
                "{scenario} history stops before loading the rest of the shared tail"
            );
        }
        assert_eq!(
            ahead_behind_counts(
                tip_commit_id,
                base_commit_id,
                &mut graph,
                Options { require_exact: true }
            )?,
            exact,
            "an exact graphless count still settles every reachable commit"
        );
        assert_eq!(
            ahead_behind_counts(tip_commit_id, base_commit_id, &mut graph, Default::default())?,
            counts,
            "the cutoff only paints commits encountered by the current walk"
        );
        if scenario == "seven" {
            assert_eq!(
                std::fs::read_to_string(root.join("seven.graph.count"))?,
                "2\t0\n",
                "Git counts the shared root even with a commit-graph"
            );
        }
        for options in [Options::default(), Options { require_exact: true }] {
            let mut graph = gix_revision::Graph::new(&odb, Some(&commit_graph));
            assert_eq!(
                ahead_behind_counts(tip_commit_id, base_commit_id, &mut graph, options)?,
                exact,
                "{scenario}: unlike Git's date cutoff, generations keep the count exact"
            );
            if scenario == "ordered" {
                assert_eq!(
                    graph.len(),
                    2,
                    "{options:?} stops at the shared parent without a merge-base pass"
                );
            }
        }
    }
    Ok(())
}

#[test]
fn counts_match_git() -> TestResult {
    let root = gix_testtools::scripted_fixture_read_only("make_merge_base_repos.sh")?;
    let odb = odb_at(root.join(".git/objects"))?;
    let mut samples = Vec::new();
    for baseline_path in baseline::expectation_paths(&root)? {
        for expected in baseline::parse_expectations(&baseline_path)? {
            let &[base_commit_id] = expected.others.as_slice() else {
                continue;
            };
            let expected_counts = expected.ahead_behind.expect("pairs have Git's recorded counts");
            samples.push((expected.first, base_commit_id, expected_counts, expected.plain_input));
        }
    }
    assert!(!samples.is_empty(), "the fixture must provide pairs of commits");
    for use_commit_graph in [false, true] {
        let commit_graph = use_commit_graph
            .then(|| {
                gix_commitgraph::Graph::from_info_dir(
                    &odb.store_ref().path().join("info"),
                    odb.store_ref().object_hash(),
                )
            })
            .transpose()?;
        let mut reused_graph = graph_with_unrelated_commits(&odb, commit_graph.as_ref());
        for (tip_commit_id, base_commit_id, expected, input) in &samples {
            let mut new_graph = gix_revision::Graph::new(&odb, commit_graph.as_ref());
            for (graph, graph_kind) in [(&mut new_graph, "new"), (&mut reused_graph, "reused")] {
                for options in [Options::default(), Options { require_exact: true }] {
                    assert_eq!(
                        ahead_behind_counts(*tip_commit_id, *base_commit_id, graph, options)?,
                        *expected,
                        "{input} with a {graph_kind} graph, commit-graph: {use_commit_graph}, {options:?}"
                    );
                }
            }
        }
    }
    Ok(())
}

#[test]
fn counts_both_sides_after_one_side_is_exhausted() -> TestResult {
    let root = gix_testtools::scripted_fixture_read_only("make_merge_base_repos.sh")?;
    let odb = odb_at(root.join(".git/objects"))?;
    let commit_graph =
        gix_commitgraph::Graph::from_info_dir(&odb.store_ref().path().join("info"), odb.store_ref().object_hash())?;
    let pl_commit_id = tag_commit_id(&root, "PL")?;
    let c2_commit_id = tag_commit_id(&root, "C2")?;
    let l0_commit_id = tag_commit_id(&root, "L0")?;
    let mut graph = gix_revision::Graph::new(&odb, Some(&commit_graph));
    assert_eq!(
        ahead_behind_counts(pl_commit_id, c2_commit_id, &mut graph, Default::default())?,
        Outcome { ahead: 4, behind: 0 },
        "PL and its exclusive L chain must all be counted after the common C2 is found"
    );
    assert!(graph.contains(&l0_commit_id), "the entire exclusive L chain is visited");
    assert!(
        graph[&l0_commit_id].data.is_empty(),
        "counting leaves no traversal flags behind on exclusive commits"
    );
    assert_eq!(
        ahead_behind_counts(c2_commit_id, pl_commit_id, &mut graph, Default::default())?,
        Outcome { ahead: 0, behind: 4 },
        "swapping the tips swaps counts even when reusing the graph"
    );
    assert!(
        gix_revision::merge_base::is_ancestor(c2_commit_id, pl_commit_id, &mut graph)?,
        "the graph can also be reused for an ancestor check"
    );
    let mut graph = gix_revision::Graph::new(&odb, Some(&commit_graph));
    assert_eq!(
        ahead_behind_counts(
            tag_commit_id(&root, "A")?,
            tag_commit_id(&root, "B")?,
            &mut graph,
            Default::default()
        )?,
        Outcome { ahead: 1, behind: 0 },
        "only A is exclusive to A relative to its parent B"
    );
    assert!(
        !graph.contains(&tag_commit_id(&root, "C")?),
        "reliable generations let the walk stop before loading B's parents"
    );
    Ok(())
}

#[test]
fn tips_outside_the_commit_graph_restore_pruning_at_parents_in_it() -> TestResult {
    let root = gix_testtools::scripted_fixture_read_only("make_merge_base_repos.sh")?;
    let odb = odb_at(root.join(".git/objects"))?;
    let commit_graph =
        gix_commitgraph::Graph::from_info_dir(&odb.store_ref().path().join("info"), odb.store_ref().object_hash())?;
    let base_commit_id = tag_commit_id(&root, "A")?;
    let tip_commit_id = tag_commit_id(&root, "UNCACHED_A")?;
    assert!(
        commit_graph.lookup(base_commit_id).is_some(),
        "the parent is inside the commit-graph"
    );
    assert!(
        commit_graph.lookup(tip_commit_id).is_none(),
        "the new tip is outside the commit-graph"
    );
    let mut graph = gix_revision::Graph::new(&odb, Some(&commit_graph));
    for (tip, base, expected) in [
        (tip_commit_id, base_commit_id, Outcome { ahead: 1, behind: 0 }),
        (base_commit_id, tip_commit_id, Outcome { ahead: 0, behind: 1 }),
    ] {
        assert_eq!(
            ahead_behind_counts(tip, base, &mut graph, Default::default())?,
            expected,
            "only the child outside the commit-graph is exclusive"
        );
        assert_eq!(
            graph.len(),
            2,
            "traversal stops at the shared parent in the commit-graph, including with a reused graph"
        );
    }
    Ok(())
}

#[test]
fn unreliable_generations_do_not_double_count() -> TestResult {
    let root = gix_testtools::scripted_fixture_read_only("make_merge_base_repos.sh")?;
    let odb = odb_at(root.join(".git/objects"))?;
    let commit_graph =
        gix_commitgraph::Graph::from_info_dir(&odb.store_ref().path().join("info"), odb.store_ref().object_hash())?;
    for generation in [None, Some(Generation::UNCOMPUTED), Some(Generation::MAX)] {
        for use_commit_graph in [false, true] {
            let mut graph = gix_revision::Graph::new(&odb, use_commit_graph.then_some(&commit_graph));
            for name in ["A", "B", "C", "D", "E", "F", "G", "H", "PL"] {
                graph.get_or_insert_full_commit(tag_commit_id(&root, name)?, |commit| {
                    commit.generation = generation;
                })?;
            }
            for (tip, base, expected) in [
                ("G", "H", Outcome { ahead: 1, behind: 3 }),
                ("E", "H", Outcome { ahead: 0, behind: 6 }),
                ("PL", "PR", Outcome { ahead: 4, behind: 4 }),
            ] {
                assert_eq!(
                    ahead_behind_counts(
                        tag_commit_id(&root, tip)?,
                        tag_commit_id(&root, base)?,
                        &mut graph,
                        Options { require_exact: true }
                    )?,
                    expected,
                    "{tip}...{base} with generation {generation:?}, commit-graph: {use_commit_graph}"
                );
            }
        }
    }
    Ok(())
}

#[test]
fn invalid_inputs_are_errors_even_when_equal() -> TestResult {
    let root = gix_testtools::scripted_fixture_read_only("make_merge_base_repos.sh")?;
    let odb = odb_at(root.join(".git/objects"))?;
    let tip_commit_id = tag_commit_id(&root, "PL")?;
    let hash = gix_testtools::object_hash();
    let mut graph = gix_revision::Graph::new(&odb, None);
    for invalid_commit_id in [hash.null(), hash.empty_tree()] {
        for (tip, base) in [
            (invalid_commit_id, invalid_commit_id),
            (tip_commit_id, invalid_commit_id),
            (invalid_commit_id, tip_commit_id),
        ] {
            assert!(
                ahead_behind_counts(tip, base, &mut graph, Default::default()).is_err(),
                "both input commits must be validated, including the equality shortcut"
            );
        }
    }
    Ok(())
}

#[test]
fn missing_parents_end_history_but_lookup_failures_are_errors() -> TestResult {
    use gix_error::ErrorExt;

    struct ParentLookup<'a> {
        odb: &'a gix_odb::Handle,
        parent_commit_id: gix_hash::ObjectId,
        failure: Option<std::io::ErrorKind>,
    }

    impl gix_object::Find for ParentLookup<'_> {
        fn try_find<'a>(
            &self,
            commit_id: &gix_hash::oid,
            buffer: &'a mut Vec<u8>,
        ) -> gix_error::Result<Option<gix_object::Data<'a>>> {
            if commit_id == self.parent_commit_id {
                return match self.failure {
                    Some(kind) => Err(std::io::Error::from(kind).raise()),
                    None => Ok(None),
                };
            }
            self.odb.try_find(commit_id, buffer)
        }
    }

    let root = gix_testtools::scripted_fixture_read_only("make_merge_base_repos.sh")?;
    let odb = odb_at(root.join(".git/objects"))?;
    for failure in [None, Some(std::io::ErrorKind::TimedOut)] {
        let mut graph = gix_revision::Graph::new(
            ParentLookup {
                odb: &odb,
                parent_commit_id: tag_commit_id(&root, "B")?,
                failure,
            },
            None,
        );
        let actual = ahead_behind_counts(
            tag_commit_id(&root, "A")?,
            tag_commit_id(&root, "DA")?,
            &mut graph,
            Default::default(),
        );
        if let Some(kind) = failure {
            let err = actual.expect_err("parent lookup failures must be propagated");
            assert_eq!(
                err.downcast_any_ref::<std::io::Error>().map(std::io::Error::kind),
                Some(kind),
                "traversal context retains the concrete lookup error"
            );
            assert!(err.can_retry(), "a parent lookup timeout remains retryable");
        } else {
            assert_eq!(
                actual?,
                Outcome { ahead: 1, behind: 1 },
                "only available commits are counted when a parent is missing"
            );
        }
    }
    Ok(())
}
