use gix_error::TestResult;
use gix_revision::{graph::Generation, merge_base};

use crate::odb_at;

mod ahead_behind_counts;
mod baseline;
mod contains;
mod corrected_dates;
mod is_ancestor;
mod octopus;

#[test]
fn lookup_failures_retain_their_causes() {
    let mut error_snapshots = Vec::new();
    use gix_error::ErrorExt;

    struct FailingLookup(std::io::ErrorKind);

    impl gix_object::Find for FailingLookup {
        fn try_find<'a>(
            &self,
            _id: &gix_hash::oid,
            _buffer: &'a mut Vec<u8>,
        ) -> gix_error::Result<Option<gix_object::Data<'a>>> {
            Err(std::io::Error::from(self.0).raise())
        }
    }

    for kind in [std::io::ErrorKind::NotFound, std::io::ErrorKind::TimedOut] {
        let mut graph = gix_revision::Graph::new(FailingLookup(kind), None);
        let hash = gix_testtools::object_hash();
        let err = merge_base(hash.null(), &[hash.empty_blob()], &mut graph)
            .expect_err("the custom object store always fails");
        error_snapshots.push(gix_testtools::redact_debug_snapshot(&(err), &[]));
        assert_eq!(
            err.downcast_any_ref::<std::io::Error>().map(std::io::Error::kind),
            Some(kind),
            "merge-base context preserves the concrete lookup failure"
        );
        assert_eq!(err.is_not_found(), kind == std::io::ErrorKind::NotFound);
        assert_eq!(err.can_retry(), kind == std::io::ErrorKind::TimedOut);
    }
    insta::assert_debug_snapshot!(error_snapshots, "lookup failures retain their causes", @"
    [
        could not insert commit into graph
        
        Caused by:
            0: entity not found,
        could not insert commit into graph
        
        Caused by:
            0: timed out,
    ]
    ");
}

#[test]
fn validate() -> TestResult {
    let root = gix_testtools::scripted_fixture_read_only("make_merge_base_repos.sh")?;
    let mut count = 0;
    let odb = odb_at(root.join(".git/objects"))?;
    for baseline_path in baseline::expectation_paths(&root)? {
        count += 1;
        for use_commit_graph in [false, true] {
            let commit_graph = use_commit_graph
                .then(|| {
                    gix_commitgraph::Graph::from_info_dir(
                        &odb.store_ref().path().join("info"),
                        odb.store_ref().object_hash(),
                    )
                })
                .transpose()?;
            for expected in baseline::parse_expectations(&baseline_path)? {
                let mut graph = gix_revision::Graph::new(&odb, commit_graph.as_ref());
                let actual = merge_base(expected.first, &expected.others, &mut graph)?;
                assert_eq!(
                    actual,
                    expected.bases,
                    "sample {file:?}:{input}",
                    file = baseline_path.with_extension("").file_name(),
                    input = expected.plain_input
                );
            }
            let mut graph = graph_with_unrelated_commits(&odb, commit_graph.as_ref());
            for expected in baseline::parse_expectations(&baseline_path)? {
                let actual = merge_base(expected.first, &expected.others, &mut graph)?;
                assert_eq!(
                    actual,
                    expected.bases,
                    "sample (reused graph) {file:?}:{input}",
                    file = baseline_path.with_extension("").file_name(),
                    input = expected.plain_input
                );
            }
        }
    }
    assert_ne!(count, 0, "there must be at least one baseline");
    Ok(())
}

#[test]
fn exhausted_side_skips_unrelated_history() -> TestResult {
    let root = gix_testtools::scripted_fixture_read_only("make_merge_base_repos.sh")?;
    let odb = odb_at(root.join(".git/objects"))?;
    let tip_commit_id = tag_commit_id(&root, "PL")?;
    let base_commit_id = tag_commit_id(&root, "C2")?;
    let unrelated_commit_id = tag_commit_id(&root, "L0")?;

    // PL merges the C and L chains. Once C2 is found, the rest of L cannot
    // provide another merge base, even though its queued commits are not stale.
    for use_commit_graph in [false, true] {
        let commit_graph = use_commit_graph
            .then(|| {
                gix_commitgraph::Graph::from_info_dir(
                    &odb.store_ref().path().join("info"),
                    odb.store_ref().object_hash(),
                )
            })
            .transpose()?;
        for (first_commit_id, other_commit_id) in [(tip_commit_id, base_commit_id), (base_commit_id, tip_commit_id)] {
            let mut graph = gix_revision::Graph::new(&odb, commit_graph.as_ref());
            for others in [
                &[other_commit_id][..],
                &[other_commit_id, other_commit_id][..],
                &[other_commit_id][..],
            ] {
                assert_eq!(
                    merge_base(first_commit_id, others, &mut graph)?,
                    Some(nonempty::NonEmpty::new(base_commit_id)),
                    "the pending common ancestor survives side exhaustion, duplicates, and graph reuse"
                );
                assert_eq!(
                    graph.contains(&unrelated_commit_id),
                    !use_commit_graph,
                    "only reliable generation ordering lets the walk skip the unrelated L0 ancestor"
                );
            }
        }
    }
    Ok(())
}

#[test]
fn unreliable_generations_do_not_allow_side_exhaustion() -> TestResult {
    let root = gix_testtools::scripted_fixture_read_only("make_merge_base_repos.sh")?;
    let odb = odb_at(root.join(".git/objects"))?;
    // G and H share B, but clock skew visits B's ancestor E first. Missing,
    // zero, or saturated generations cannot prevent an exhausted color from returning.
    // Zero represents a legacy commit-graph without computed generations.
    let first_commit_id = tag_commit_id(&root, "G")?;
    let other_commit_id = tag_commit_id(&root, "H")?;
    let base_commit_id = tag_commit_id(&root, "B")?;
    for generation in [None, Some(Generation::UNCOMPUTED), Some(Generation::MAX)] {
        let mut graph = gix_revision::Graph::new(&odb, None);
        for name in ["A", "B", "C", "D", "E", "F", "G", "H"] {
            graph.get_or_insert_full_commit(tag_commit_id(&root, name)?, |commit| {
                commit.generation = generation;
            })?;
        }
        for (first_commit_id, other_commit_id) in
            [(first_commit_id, other_commit_id), (other_commit_id, first_commit_id)]
        {
            assert_eq!(
                merge_base(first_commit_id, &[other_commit_id, other_commit_id], &mut graph)?,
                Some(nonempty::NonEmpty::new(base_commit_id)),
                "generation {generation:?} requires finishing the date-ordered walk despite temporary side exhaustion"
            );
        }
    }
    Ok(())
}

#[test]
fn redundant_candidates_are_removed_through_any_parent() -> TestResult {
    for mode in ["equal", "skewed"] {
        let root = gix_testtools::scripted_fixture_read_only_with_args("make_redundant_merge_base_repo.sh", [mode])?;
        let odb = odb_at(root.join(".git/objects"))?;
        let mut graph = graph_with_unrelated_commits(&odb, None);
        let g_commit_id = tag_commit_id(&root, "G")?;
        let h_commit_id = tag_commit_id(&root, "H")?;
        let expected = std::fs::read_to_string(root.join("merge-bases"))?;
        let expected_commit_id = gix_hash::ObjectId::from_hex(expected.trim().as_bytes())?;
        for (first_commit_id, other_commit_id) in [(g_commit_id, h_commit_id), (h_commit_id, g_commit_id)] {
            assert_eq!(
                merge_base(first_commit_id, &[other_commit_id], &mut graph)?,
                Some(nonempty::NonEmpty::new(expected_commit_id)),
                "E is reachable from B and is not a merge base despite {mode} timestamps"
            );
        }
    }
    Ok(())
}

#[test]
fn independent_uncached_bases_skip_shared_history() -> TestResult {
    let root =
        gix_testtools::scripted_fixture_read_only_with_args("make_redundant_merge_base_repo.sh", ["criss-cross"])?;
    let odb = odb_at(root.join(".git/objects"))?;
    let g_commit_id = tag_commit_id(&root, "G")?;
    let h_commit_id = tag_commit_id(&root, "H")?;
    let commit_graph =
        gix_commitgraph::Graph::from_info_dir(&root.join(".git/objects/info"), gix_testtools::object_hash())?;
    let expected = std::fs::read_to_string(root.join("merge-bases"))?
        .lines()
        .map(|line| gix_hash::ObjectId::from_hex(line.as_bytes()))
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(
        expected.len(),
        2,
        "the criss-cross history has two independent merge bases"
    );
    for (cache, unvisited) in [(None, "SIDE_ROOT"), (Some(&commit_graph), "SIDE")] {
        let mut graph = gix_revision::Graph::new(&odb, cache);
        let unvisited_commit_id = tag_commit_id(&root, unvisited)?;
        for (first_commit_id, other_commit_id) in [(g_commit_id, h_commit_id), (h_commit_id, g_commit_id)] {
            assert_eq!(
                merge_base(first_commit_id, &[other_commit_id], &mut graph)?.map(Vec::from),
                Some(expected.clone()),
                "both bases are returned in Git's order, including when the graph is reused"
            );
            assert!(
                !graph.contains(&unvisited_commit_id),
                "the walk stops before visiting {unvisited}"
            );
        }
    }
    Ok(())
}

/// Return a graph to reuse across traversals which already holds many unrelated commits. That way, traversing the small
/// histories of the fixture changes only a fraction of its commits as is typical for reused graphs, which then reset
/// only these instead of all commits.
fn graph_with_unrelated_commits<'find, 'cache>(
    odb: &'find gix_odb::Handle,
    cache: Option<&'cache gix_commitgraph::Graph>,
) -> gix_revision::Graph<'find, 'cache, gix_revision::graph::Commit<merge_base::Flags>> {
    let mut graph = gix_revision::Graph::new(odb, cache);
    let mut commit_id = gix_testtools::object_hash().null();
    for unrelated in 1..=1000_u16 {
        commit_id.as_mut_slice()[..2].copy_from_slice(&unrelated.to_be_bytes());
        graph.insert(
            commit_id,
            gix_revision::graph::Commit {
                parents: Default::default(),
                commit_time: 0,
                generation: None,
                corrected_commit_date: None,
                data: merge_base::Flags::empty(),
            },
        );
    }
    graph
}

fn tag_commit_id(root: &std::path::Path, name: &str) -> TestResult<gix_hash::ObjectId> {
    Ok(gix_hash::ObjectId::from_hex(
        std::fs::read_to_string(root.join(".git/refs/tags").join(name))?
            .trim()
            .as_bytes(),
    )?)
}
