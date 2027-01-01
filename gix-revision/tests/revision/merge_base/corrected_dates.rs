use gix_error::TestResult;
use gix_revision::{ahead_behind_counts, ahead_behind_counts::Outcome, merge_base, merge_base::is_ancestor};

use super::{baseline, tag_commit_id};
use crate::odb_at;

/// The commit-graphs of the fixture, along with whether all of their layers have corrected commit dates.
const GRAPHS: [(&str, bool); 4] = [("v1", false), ("v2", true), ("split-v2", true), ("mixed", false)];

fn fixture() -> TestResult<(std::path::PathBuf, gix_odb::Handle)> {
    let root = gix_testtools::scripted_fixture_read_only("make_merge_base_repo_with_corrected_dates.sh")?;
    let odb = odb_at(root.join(".git/objects"))?;
    Ok((root, odb))
}

fn commit_graph(root: &std::path::Path, name: &str) -> TestResult<gix_commitgraph::Graph> {
    Ok(gix_commitgraph::Graph::from_info_dir(
        &root.join(name),
        gix_testtools::object_hash(),
    )?)
}

#[test]
fn all_kinds_of_commit_graphs_match_git() -> TestResult {
    let (root, odb) = fixture()?;
    let expectations = baseline::parse_expectations(&root.join("pairs.baseline"))?;
    assert_ne!(expectations.len(), 0, "there must be pairs of commits to check");
    for graph_name in [None].into_iter().chain(GRAPHS.map(|(name, _)| Some(name))) {
        let cache = graph_name.map(|name| commit_graph(&root, name)).transpose()?;
        let mut reused_graph = gix_revision::Graph::new(&odb, cache.as_ref());
        for expected in &expectations {
            let other_commit_id = expected.others[0];
            let mut new_graph = gix_revision::Graph::new(&odb, cache.as_ref());
            for (graph, graph_kind) in [(&mut new_graph, "new"), (&mut reused_graph, "reused")] {
                let case = format!(
                    "{input} with a {graph_kind} graph, commit-graph: {graph_name:?}",
                    input = expected.plain_input
                );
                assert_eq!(
                    is_ancestor(expected.first, other_commit_id, graph)?,
                    expected.bases == Some(nonempty::NonEmpty::new(expected.first)),
                    "is-ancestor {case}"
                );
                assert_eq!(
                    Some(ahead_behind_counts(
                        expected.first,
                        other_commit_id,
                        graph,
                        Default::default()
                    )?),
                    expected.ahead_behind,
                    "ahead-behind {case}"
                );
                assert_eq!(
                    merge_base(expected.first, &[other_commit_id], graph)?,
                    expected.bases,
                    "merge-base {case}"
                );
            }
        }
    }
    Ok(())
}

#[test]
fn an_uncomputed_layer_disables_topological_cutoffs_even_for_computed_tips() -> TestResult {
    let hash = gix_testtools::object_hash();
    let (root, ()) = gix_testtools::scripted_fixture_read_only_with_post(
        "make_merge_base_repo_with_corrected_dates.sh",
        2,
        |fixture| {
            if let gix_testtools::FixtureState::Uninitialized(root) = fixture {
                // Only the upper layer uses uncomputed levels. Its base still has computed levels for the mainline.
                let source = root.join("mixed/commit-graphs");
                let dir = root.join("uncomputed/commit-graphs");
                std::fs::create_dir_all(&dir)?;
                let chain = std::fs::read_to_string(source.join("commit-graph-chain"))?;
                let (base, top) = chain.trim_end().rsplit_once('\n').expect("the fixture has two layers");
                let base_name = format!("graph-{base}.graph");
                std::fs::copy(source.join(&base_name), dir.join(base_name))?;
                let mut data = std::fs::read(source.join(format!("graph-{top}.graph")))?;
                let mut toc = data[8..].as_chunks::<12>().0.iter().take(usize::from(data[6]) + 1);
                let cdat = toc.find(|entry| &entry[..4] == b"CDAT").expect("commit data chunk");
                let next = toc.next().expect("the table ends with a sentinel offset");
                let start = usize::try_from(u64::from_be_bytes(cdat[4..].try_into()?))?;
                let end = usize::try_from(u64::from_be_bytes(next[4..].try_into()?))?;
                let hash_len = hash.len_in_bytes();
                // Clear the 30-bit generation in each CDAT record without changing its timestamp.
                for entry in data[start..end].chunks_exact_mut(hash_len + 16) {
                    let generation_and_time = &mut entry[hash_len + 8..hash_len + 12];
                    generation_and_time[..3].fill(0);
                    generation_and_time[3] &= 3;
                }
                let checksum_offset = data.len() - hash_len;
                let mut hasher = gix_hash::hasher(hash);
                hasher.update(&data[..checksum_offset]);
                let checksum = hasher.try_finalize()?;
                data[checksum_offset..].copy_from_slice(checksum.as_slice());
                std::fs::write(dir.join(format!("graph-{checksum}.graph")), data)?;
                std::fs::write(
                    dir.join("commit-graph-chain"),
                    format!(
                        "{base}
{checksum}
"
                    ),
                )?;
            }
            Ok(())
        },
    )?;
    let odb = odb_at(root.join(".git/objects"))?;
    let cache = commit_graph(&root, "uncomputed")?;
    let m0_commit_id = tag_commit_id(&root, "m0")?;
    let m10_commit_id = tag_commit_id(&root, "m10")?;
    let m18_commit_id = tag_commit_id(&root, "m18")?;
    let m19_commit_id = tag_commit_id(&root, "m19")?;
    for commit_id in [m10_commit_id, m19_commit_id] {
        assert!(
            cache
                .commit_by_id(commit_id)
                .expect("the mainline is in the base layer")
                .generation()
                .is_reliable(),
            "the tips have usable levels in isolation"
        );
    }
    let mut graph = gix_revision::Graph::new(&odb, Some(&cache));
    assert!(
        !is_ancestor(m19_commit_id, m10_commit_id, &mut graph)?,
        "a descendant cannot be an ancestor"
    );
    assert!(
        graph.contains(&m18_commit_id),
        "an uncomputed layer disables the generation comparison between the input tips"
    );
    let mut graph = gix_revision::Graph::new(&odb, Some(&cache));
    assert_eq!(
        ahead_behind_counts(m19_commit_id, m10_commit_id, &mut graph, Default::default())?,
        Outcome { ahead: 9, behind: 0 },
        "only the mainline above m10 is exclusive"
    );
    assert!(
        graph.contains(&m0_commit_id),
        "an uncomputed layer disables stopping once only shared history remains"
    );
    let mut graph = gix_revision::Graph::new(&odb, Some(&cache));
    let mut query = gix_revision::contains::Query::<()>::new(m19_commit_id, &mut graph)?;
    assert!(!query.contains(m10_commit_id)?, "m10 does not reach its descendant");
    assert!(
        graph.contains(&m0_commit_id),
        "containment also searches past a computed level in a chain with an uncomputed layer"
    );
    Ok(())
}

#[test]
fn recent_commits_do_not_walk_old_history() -> TestResult {
    let (root, odb) = fixture()?;
    let m10_commit_id = tag_commit_id(&root, "m10")?;
    let m18_commit_id = tag_commit_id(&root, "m18")?;
    let m19_commit_id = tag_commit_id(&root, "m19")?;
    let s2_commit_id = tag_commit_id(&root, "s2")?;
    let s3_commit_id = tag_commit_id(&root, "s3")?;
    let top_commit_id = tag_commit_id(&root, "top")?;
    for (graph_name, has_corrected_dates) in GRAPHS {
        let cache = commit_graph(&root, graph_name)?;
        assert_eq!(
            cache.generation_order().uses_corrected_commit_dates(),
            has_corrected_dates,
            "{graph_name}: corrected commit dates are only usable if all layers have them"
        );
        let new_graph = || gix_revision::Graph::new(&odb, Some(&cache));

        let mut graph = new_graph();
        assert!(
            !is_ancestor(s3_commit_id, m19_commit_id, &mut graph)?,
            "the side branch isn't merged into m19"
        );
        assert_eq!(
            graph.contains(&m18_commit_id),
            !has_corrected_dates,
            "{graph_name}: s3 has a lower topological generation than m19, but a higher corrected commit date \
             which answers without visiting the parents of m19"
        );

        let mut graph = new_graph();
        assert!(
            !is_ancestor(m19_commit_id, s3_commit_id, &mut graph)?,
            "the side branch forks off m0"
        );
        assert_eq!(
            graph.len(),
            2,
            "{graph_name}: m19 has a lower corrected commit date than s3, but a higher topological generation \
             which still answers without visiting any parent"
        );

        let mut graph = new_graph();
        assert!(
            is_ancestor(m10_commit_id, top_commit_id, &mut graph)?,
            "top builds on the mainline"
        );
        assert!(
            !graph.contains(&s2_commit_id),
            "{graph_name}: s3 has a higher corrected commit date than m10, but a lower topological generation \
             which still tells that it can't reach m10 without visiting its parents"
        );

        let mut graph = new_graph();
        assert!(
            !is_ancestor(tag_commit_id(&root, "s0")?, tag_commit_id(&root, "m20")?, &mut graph)?,
            "m20 doesn't merge the side branch"
        );
        assert_eq!(
            graph.contains(&m18_commit_id),
            !has_corrected_dates,
            "{graph_name}: the mainline below m20 is older than s0, but has a higher topological generation"
        );

        let mut graph = new_graph();
        assert_eq!(
            ahead_behind_counts(
                tag_commit_id(&root, "merge")?,
                tag_commit_id(&root, "merge1")?,
                &mut graph,
                Default::default(),
            )?,
            Outcome { ahead: 3, behind: 1 },
            "merge has s2 and s3 on top of merge1"
        );
        assert_eq!(
            graph.contains(&m10_commit_id),
            !has_corrected_dates,
            "{graph_name}: the shared mainline has higher topological generations than the side branch, \
             and is visited first unless ordered by corrected commit date"
        );

        let mut graph = new_graph();
        assert_eq!(
            ahead_behind_counts(
                tag_commit_id(&root, "merge")?,
                tag_commit_id(&root, "merge-m20")?,
                &mut graph,
                Default::default(),
            )?,
            Outcome { ahead: 1, behind: 2 },
            "each merge is exclusive and merge-m20 adds m20"
        );
        assert_eq!(
            graph.len(),
            5,
            "{graph_name}: the shared s3 has a higher corrected date than m20, but its level is too low to reach m20"
        );

        let mut graph = new_graph();
        assert_eq!(
            merge_base(tag_commit_id(&root, "A")?, &[tag_commit_id(&root, "B")?], &mut graph)?,
            Some(nonempty::nonempty![s3_commit_id, m19_commit_id]),
            "A and B merge the same commits in different order"
        );
        assert_eq!(
            graph.contains(&m10_commit_id),
            !has_corrected_dates,
            "{graph_name}: s3 is found after all commits with a higher generation, which is most of the mainline \
             by topological generation, but none of it by corrected commit date"
        );

        let mut graph = new_graph();
        assert_eq!(
            merge_base(
                tag_commit_id(&root, "uncached2")?,
                &[tag_commit_id(&root, "m20")?],
                &mut graph
            )?,
            Some(nonempty::NonEmpty::new(m19_commit_id)),
            "m20 continues the mainline that top merges the side branch into"
        );
        assert!(
            !graph.contains(&m10_commit_id),
            "{graph_name}: commits outside of the commit-graph are visited first, so the walk still ends \
             once the side of m20 has nothing left but ancestors of m19"
        );
    }
    Ok(())
}

#[test]
fn reaching_the_ancestor_ends_the_walk() -> TestResult {
    let (root, odb) = fixture()?;
    let s3_commit_id = tag_commit_id(&root, "s3")?;
    let top_commit_id = tag_commit_id(&root, "top")?;
    let m18_commit_id = tag_commit_id(&root, "m18")?;
    for graph_name in [None].into_iter().chain(GRAPHS.map(|(name, _)| Some(name))) {
        let cache = graph_name.map(|name| commit_graph(&root, name)).transpose()?;
        let mut graph = gix_revision::Graph::new(&odb, cache.as_ref());
        assert!(
            is_ancestor(s3_commit_id, top_commit_id, &mut graph)?,
            "top's parent merges s3 into m19"
        );
        assert!(
            !graph.contains(&m18_commit_id),
            "commit-graph {graph_name:?}: m19 is visible when s3 is seen, but its parents are never visited"
        );
    }
    Ok(())
}

#[test]
fn missing_corrected_dates_are_ignored() -> TestResult {
    let (root, odb) = fixture()?;
    let cache = commit_graph(&root, "v2")?;
    let top_commit_id = tag_commit_id(&root, "top")?;
    let m19_commit_id = tag_commit_id(&root, "m19")?;
    let m0_commit_id = tag_commit_id(&root, "m0")?;
    // A missing date cannot prove anything about ancestry, but its commit is still in the commit-graph.
    for names in [&["s3", "alt", "top"][..], &["s3", "s2", "alt", "s1"], &["m0"]] {
        let mut graph = gix_revision::Graph::new(&odb, Some(&cache));
        for name in names {
            graph.get_or_insert_full_commit(tag_commit_id(&root, name)?, |commit| {
                commit.corrected_commit_date = None;
            })?;
        }
        for (ancestor, expected) in [("s3", true), ("alt", false), ("m0", true)] {
            assert_eq!(
                is_ancestor(tag_commit_id(&root, ancestor)?, top_commit_id, &mut graph)?,
                expected,
                "{ancestor} as ancestor of top is decided by traversal with no corrected commit dates for {names:?}"
            );
        }
        assert_eq!(
            ahead_behind_counts(top_commit_id, m19_commit_id, &mut graph, Default::default())?,
            Outcome { ahead: 6, behind: 0 },
            "top, merge, and the four commits on the side branch are exclusive despite missing dates"
        );
        assert_eq!(
            merge_base(top_commit_id, &[m0_commit_id, m19_commit_id], &mut graph)?,
            Some(nonempty::NonEmpty::new(m19_commit_id)),
            "the walk from m19 must eliminate its ancestor m0 even if m0 has no usable lower bound"
        );
    }
    Ok(())
}
