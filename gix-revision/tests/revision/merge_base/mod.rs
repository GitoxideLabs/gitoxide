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

/// Return the root of a repository with octopus merges whose commit-graph is a chain of two files.
/// In its copy in `info-without-lookup`, commits in the first file can't be found by their id.
fn octopus_merges_fixture() -> TestResult<std::path::PathBuf> {
    let (root, ()) =
        gix_testtools::scripted_fixture_read_only_with_post("make_repo_with_octopus_merges.sh", 1, |fixture| {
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
    Ok(root)
}

#[test]
fn octopus_merges_in_layered_commit_graph() -> TestResult {
    let root = octopus_merges_fixture()?;
    let odb = odb_at(root.join(".git/objects"))?;
    let cache =
        gix_commitgraph::Graph::from_info_dir(&odb.store_ref().path().join("info"), odb.store_ref().object_hash())?;
    let samples = baseline::parse_expectations(&root.join("all.baseline"))?;
    assert!(samples.len() > 100, "there are samples for all pairs of commits");
    for cache in [None, Some(&cache)] {
        let mut reused_graph = gix_revision::Graph::new(&odb, cache);
        for expected in &samples {
            let mut new_graph = gix_revision::Graph::new(&odb, cache);
            for (graph, graph_kind) in [(&mut new_graph, "new"), (&mut reused_graph, "reused")] {
                let sample = format!(
                    "{input} with a {graph_kind} graph, commit-graph: {use_commitgraph}",
                    input = expected.plain_input,
                    use_commitgraph = cache.is_some()
                );
                assert_eq!(
                    merge_base(expected.first, &expected.others, graph)?,
                    expected.bases,
                    "merge-bases of {sample}"
                );
                let &[other_commit_id] = expected.others.as_slice() else {
                    continue;
                };
                assert_eq!(
                    Some(gix_revision::ahead_behind_counts(
                        expected.first,
                        other_commit_id,
                        graph
                    )?),
                    expected.ahead_behind,
                    "ahead/behind counts of {sample}"
                );
                assert_eq!(
                    merge_base::is_ancestor(expected.first, other_commit_id, graph)?,
                    expected.bases == Some(nonempty::NonEmpty::new(expected.first)),
                    "ancestry of {sample}"
                );
            }
        }
    }
    Ok(())
}

#[test]
fn parents_in_commit_graph_are_found_by_position() -> TestResult {
    let root = octopus_merges_fixture()?;
    let odb = odb_at(root.join(".git/objects"))?;
    let cache =
        gix_commitgraph::Graph::from_info_dir(&root.join("info-without-lookup"), odb.store_ref().object_hash())?;
    let tip_commit_id = tag_commit_id(&root, "tip")?;
    let base_commit_id = tag_commit_id(&root, "root")?;
    let base_pos = (0..cache.num_commits())
        .map(gix_commitgraph::Position)
        .find(|pos| cache.id_at(*pos) == base_commit_id)
        .expect("the root is in the first file");
    // `three-parents` and `four-parents` share `c`. The second octopus must use its own extra edges
    // even when its third parent is already stored and only its fourth parent (`d`) needs a hint.
    let fourth_parent_id = tag_commit_id(&root, "d")?;
    let parent_commit_ids = [
        tag_commit_id(&root, "two-parents")?,
        tag_commit_id(&root, "c")?,
        fourth_parent_id,
    ];
    assert!(
        cache.lookup(fourth_parent_id).is_none(),
        "the fourth parent needs a position"
    );

    for walk in ["merge_base", "is_ancestor", "ahead_behind_counts"] {
        let mut graph = gix_revision::Graph::new(&odb, Some(&cache));
        // Start with the root's real generation even though this file's ID lookup was disabled.
        graph.get_or_insert_full_commit_at(base_commit_id, |_| Some(base_pos), |_, _| {})?;
        match walk {
            "merge_base" => assert_eq!(
                merge_base(tip_commit_id, &[base_commit_id], &mut graph)?,
                Some(nonempty::NonEmpty::new(base_commit_id)),
                "the base is an ancestor of the tip"
            ),
            "is_ancestor" => assert!(
                merge_base::is_ancestor(base_commit_id, tip_commit_id, &mut graph)?,
                "the base is an ancestor of the tip"
            ),
            _ => assert_eq!(
                gix_revision::ahead_behind_counts(tip_commit_id, base_commit_id, &mut graph)?,
                gix_revision::ahead_behind_counts::Outcome { ahead: 9, behind: 0 },
                "the tip reaches nine commits besides the root"
            ),
        }
        for parent_commit_id in &parent_commit_ids {
            assert!(
                graph
                    .get(parent_commit_id)
                    .is_some_and(|commit| commit.generation.is_some()),
                "{walk}: parent {parent_commit_id} was read from the commit-graph rather than the object database"
            );
        }
    }
    Ok(())
}

fn tag_commit_id(root: &std::path::Path, name: &str) -> TestResult<gix_hash::ObjectId> {
    Ok(gix_hash::ObjectId::from_hex(
        std::fs::read_to_string(root.join(".git/refs/tags").join(name))?
            .trim()
            .as_bytes(),
    )?)
}
