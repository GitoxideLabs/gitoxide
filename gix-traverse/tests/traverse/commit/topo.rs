use crate::Result;
use crate::hex_to_id;
use crate::util::{
    CountingFind, commit_graph, fixture, fixture_odb, named_fixture, parse_commit_names, rev_list_baseline,
    unseen_generation_fixture,
};
use gix_hash::{ObjectId, oid};
use gix_object::bstr::ByteSlice;
use gix_traverse::commit::{Parents, topo};
use std::{cell::Cell, path::PathBuf, rc::Rc};

fn odb() -> Result<gix_odb::Handle> {
    fixture_odb("make_repo_for_topo.sh")
}

fn fixture_dir() -> Result<PathBuf> {
    fixture("make_repo_for_topo.sh")
}

#[test]
fn predicates_prune_paths_and_run_once_per_visible_commit() -> gix_testtools::TestResult {
    let repo_dir = fixture_dir()?.join("hidden-ends");
    let odb = crate::util::odb_at(repo_dir.join(".git/objects"))?;
    let commits = parse_commit_names(&repo_dir)?;
    for sorting in [topo::Sorting::TopoOrder, topo::Sorting::DateOrder] {
        for (tips, expected) in [
            (vec![commits["visible"]], vec![commits["visible"]]),
            (
                vec![commits["visible"], commits["side3"]],
                ["visible", "side3", "side2", "side1", "base"]
                    .map(|name| commits[name])
                    .to_vec(),
            ),
        ] {
            for graph in [None, commit_graph(odb.store_ref())] {
                let mut calls = std::collections::HashMap::new();
                let actual = topo::Builder::from_iters(&odb, tips.clone(), None::<Vec<ObjectId>>)
                    .sorting(sorting)
                    .with_commit_graph(graph)
                    .with_predicate(|commit_id| {
                        *calls.entry(commit_id.to_owned()).or_insert(0) += 1;
                        commit_id != commits["merge"]
                    })
                    .build()?
                    .map(|item| item.map(|info| info.id))
                    .collect::<gix_error::Result<Vec<_>>>()?;
                assert_eq!(
                    actual, expected,
                    "another accepted path can still reach the pruned ancestry"
                );
                assert!(
                    calls.values().all(|&count| count == 1),
                    "each visible candidate is tested once"
                );
                assert!(
                    !calls.contains_key(&commits["main"]),
                    "a rejected merge does not visit its parents"
                );
            }
        }
    }
    Ok(())
}

#[test]
fn rejected_tips_and_parents_are_not_looked_up() -> gix_testtools::TestResult {
    let repo_dir = fixture_dir()?.join("hidden-ends");
    let odb = crate::util::odb_at(repo_dir.join(".git/objects"))?;
    let commits = parse_commit_names(&repo_dir)?;
    let missing_commit_id = ObjectId::null(gix_testtools::object_hash());
    let lookups = Rc::new(Cell::new(0));
    let actual = topo::Builder::from_iters(
        CountingFind {
            inner: &odb,
            lookups: Rc::clone(&lookups),
        },
        [missing_commit_id],
        None::<Vec<ObjectId>>,
    )
    .with_predicate(|_| false)
    .build()?
    .collect::<gix_error::Result<Vec<_>>>()?;
    assert!(actual.is_empty(), "rejecting a tip removes the whole path");
    assert_eq!(lookups.get(), 0, "a rejected tip need not exist");

    struct MissingParent<'a> {
        odb: &'a gix_odb::Handle,
        missing_commit_id: ObjectId,
    }
    impl gix_object::Find for MissingParent<'_> {
        fn try_find<'a>(
            &self,
            commit_id: &oid,
            buf: &'a mut Vec<u8>,
        ) -> gix_error::Result<Option<gix_object::Data<'a>>> {
            if commit_id == self.missing_commit_id {
                Ok(None)
            } else {
                gix_object::Find::try_find(self.odb, commit_id, buf)
            }
        }
    }
    let missing_parent = topo::Builder::from_iters(
        MissingParent {
            odb: &odb,
            missing_commit_id: commits["merge"],
        },
        [commits["visible"]],
        None::<Vec<ObjectId>>,
    )
    .build();
    assert!(missing_parent.is_err(), "parents that aren't rejected must exist");

    for sorting in [topo::Sorting::TopoOrder, topo::Sorting::DateOrder] {
        for hidden in [vec![], vec![commits["side3"]]] {
            let mut calls = std::collections::HashMap::new();
            let actual = topo::Builder::from_iters(
                MissingParent {
                    odb: &odb,
                    missing_commit_id: commits["merge"],
                },
                [commits["visible"]],
                Some(hidden),
            )
            .sorting(sorting)
            .with_predicate(|commit_id| {
                *calls.entry(commit_id.to_owned()).or_insert(0) += 1;
                commit_id != commits["merge"]
            })
            .build()?
            .collect::<gix_error::Result<Vec<_>>>()?;
            assert_eq!(actual.len(), 1, "the accepted tip survives a rejected missing parent");
            assert_eq!(actual[0].id, commits["visible"]);
            assert_eq!(
                actual[0].parent_ids.as_slice(),
                &[commits["merge"]],
                "metadata retains the original parent ID"
            );
            assert!(
                calls.values().all(|&count| count == 1),
                "hidden-frontier preparation and the main walk share predicate decisions"
            );
        }
    }
    Ok(())
}

#[test]
fn hidden_ancestry_ignores_the_visible_predicate() -> gix_testtools::TestResult {
    let repo_dir = fixture_dir()?.join("hidden-ends");
    let odb = crate::util::odb_at(repo_dir.join(".git/objects"))?;
    let commits = parse_commit_names(&repo_dir)?;
    for sorting in [topo::Sorting::TopoOrder, topo::Sorting::DateOrder] {
        for parents in [Parents::All, Parents::First] {
            let actual = traverse_with_predicate(
                [commits["visible"]],
                [commits["side3"]],
                &odb,
                sorting,
                parents,
                |commit_id| commit_id != commits["side2"],
            )?;
            assert_eq!(
                actual,
                ["visible", "merge", "main"].map(|name| commits[name]),
                "hidden painting crosses rejected commits too"
            );
        }
    }
    Ok(())
}

#[test]
fn first_parent_metadata_matches_the_traversed_edges() -> gix_testtools::TestResult {
    let repo_dir = fixture_dir()?.join("hidden-ends");
    let odb = crate::util::odb_at(repo_dir.join(".git/objects"))?;
    let commits = parse_commit_names(&repo_dir)?;
    for sorting in [topo::Sorting::TopoOrder, topo::Sorting::DateOrder] {
        for graph in [None, commit_graph(odb.store_ref())] {
            let actual = topo::Builder::from_iters(&odb, [commits["merge"]], None::<Vec<ObjectId>>)
                .sorting(sorting)
                .parents(Parents::First)
                .with_commit_graph(graph)
                .build()?
                .next()
                .expect("the merge starts the traversal")?;
            assert_eq!(
                actual.parent_ids.as_slice(),
                &[commits["main"]],
                "first-parent metadata excludes the merge's second parent"
            );
        }
    }
    Ok(())
}

#[test]
fn hidden_ends_exclude_tips_and_all_their_ancestors() -> gix_testtools::TestResult {
    use crate::util::{odb_at, parse_commit_names, rev_list_baseline};

    let repo_dir = fixture_dir()?.join("hidden-ends");
    let odb = odb_at(repo_dir.join(".git/objects"))?;
    let commits = parse_commit_names(&repo_dir)?;
    for (sorting, order) in [
        (topo::Sorting::TopoOrder, "topo-order"),
        (topo::Sorting::DateOrder, "date-order"),
    ] {
        for (parents, parent_mode) in [(Parents::All, "do-walk"), (Parents::First, "first-parent")] {
            for (tip_ref, tip_name) in [
                ("main", "merge"),
                ("side", "side3"),
                ("side2", "side2"),
                ("side1", "side1"),
                ("visible", "visible"),
            ] {
                let expected = rev_list_baseline(&repo_dir, &format!("{order}-{parent_mode}-{tip_ref}"))?;
                assert_eq!(
                    traverse_both([commits[tip_name]], [commits["merge"]], &odb, sorting, parents)?,
                    expected,
                    "--{order} --{parent_mode} {tip_ref} ^main must match Git"
                );
            }
        }
    }
    Ok(())
}

#[test]
fn late_hidden_marks_revisit_previously_explored_commits() -> gix_testtools::TestResult {
    use crate::util::{odb_at, parse_commit_names, rev_list_baseline};

    let repo_dir = fixture_dir()?.join("hidden-skewed");
    let odb = odb_at(repo_dir.join(".git/objects"))?;
    let commits = parse_commit_names(&repo_dir)?;
    for (sorting, order) in [
        (topo::Sorting::TopoOrder, "topo-order"),
        (topo::Sorting::DateOrder, "date-order"),
    ] {
        for (parents, parent_mode) in [(Parents::All, "do-walk"), (Parents::First, "first-parent")] {
            for (tips, ends, case) in [
                (
                    vec![commits["visible"], commits["side"]],
                    vec![commits["hidden"]],
                    "hidden",
                ),
                (vec![commits["visible"]], vec![], "visible"),
            ] {
                let expected = rev_list_baseline(&repo_dir, &format!("{order}-{parent_mode}-{case}"))?;
                assert_eq!(
                    traverse_both(tips, ends, &odb, sorting, parents)?,
                    expected,
                    "late hidden propagation and visible first-parent traversal must match Git: --{order} --{parent_mode}, {case}"
                );
            }
        }
    }
    Ok(())
}

#[test]
fn merged_visible_ranges_stop_near_hidden_boundaries() -> gix_testtools::TestResult {
    let (repo_dir, odb) = named_fixture("make_repo_for_hidden_bug.sh", "merged_visible_range")?;
    let commits = parse_commit_names(&repo_dir)?;
    for (sorting, order) in [
        (topo::Sorting::TopoOrder, "topo-order"),
        (topo::Sorting::DateOrder, "date-order"),
    ] {
        for (parents, parent_mode) in [(Parents::All, "do-walk"), (Parents::First, "first-parent")] {
            for (tip, tip_ref, max_lookups) in [("visible", "main", 100), ("visible-wide", "wide", 800)] {
                let baseline = rev_list_baseline(&repo_dir, &format!("{order}-{parent_mode}-{tip_ref}"))?;
                for graph in [None, commit_graph(odb.store_ref())] {
                    let lookups = Rc::new(Cell::new(0));
                    let actual = topo::Builder::from_iters(
                        CountingFind {
                            inner: &odb,
                            lookups: Rc::clone(&lookups),
                        },
                        [commits[tip]],
                        Some([commits["hidden"]]),
                    )
                    .sorting(sorting)
                    .parents(parents)
                    .with_commit_graph(graph)
                    .build()?
                    .map(|item| item.map(|info| info.id))
                    .collect::<gix_error::Result<Vec<_>>>()?;
                    assert_eq!(
                        actual, baseline,
                        "--{order} --{parent_mode} {tip_ref} ^hidden must match Git's ordering"
                    );
                    assert!(
                        lookups.get() <= max_lookups,
                        "{tip_ref} must avoid traversing the old hidden merge history: {} reads",
                        lookups.get()
                    );
                }
            }
        }
    }
    Ok(())
}

#[test]
fn hidden_lookahead_paints_loaded_ancestors() -> gix_testtools::TestResult {
    let (repo_dir, odb) = named_fixture("make_repo_for_hidden_bug.sh", "skewed_lookahead")?;
    let commits = parse_commit_names(&repo_dir)?;
    let baseline = rev_list_baseline(&repo_dir, "rev-list")?;
    for sorting in [topo::Sorting::TopoOrder, topo::Sorting::DateOrder] {
        for parents in [Parents::All, Parents::First] {
            assert_eq!(
                traverse_both([commits["visible"]], [commits["hidden"]], &odb, sorting, parents)?,
                baseline,
                "the date cutoff must not expose an already-loaded hidden root"
            );
        }
    }
    Ok(())
}

#[test]
fn empty_and_short_ranges_do_not_walk_shared_history() -> gix_testtools::TestResult {
    let (repo_dir, odb) = named_fixture("make_repo_for_hidden_bug.sh", "short_visible_range")?;
    let commits = parse_commit_names(&repo_dir)?;
    let baseline = rev_list_baseline(&repo_dir, "rev-list")?;
    for sorting in [topo::Sorting::TopoOrder, topo::Sorting::DateOrder] {
        for parents in [Parents::All, Parents::First] {
            for (tip, expected, max_lookups) in [
                (commits["visible"], baseline.as_slice(), 40),
                (commits["shared-63"], &[][..], 8),
            ] {
                for graph in [None, commit_graph(odb.store_ref())] {
                    let lookups = Rc::new(Cell::new(0));
                    let actual = topo::Builder::from_iters(
                        CountingFind {
                            inner: &odb,
                            lookups: Rc::clone(&lookups),
                        },
                        [tip],
                        Some([commits["shared-63"]]),
                    )
                    .sorting(sorting)
                    .parents(parents)
                    .with_commit_graph(graph)
                    .build()?
                    .map(|item| item.map(|info| info.id))
                    .collect::<gix_error::Result<Vec<_>>>()?;
                    assert_eq!(actual, expected, "the range excludes its hidden boundary");
                    assert!(
                        lookups.get() <= max_lookups,
                        "an empty or one-commit range must avoid the 64-commit shared history: {} reads",
                        lookups.get()
                    );
                }
            }
        }
    }
    Ok(())
}

#[test]
fn unseen_uncomputed_generation_orders_multiple_tips_like_git() -> gix_testtools::TestResult {
    // A's newer timestamp must not let it escape before its descendants H and Z.
    assert_unseen_generation_matches_git("short", &["A", "H"], &[], &["H", "Z", "A"])
}

#[test]
fn unseen_uncomputed_generation_hides_deep_ancestors_like_git() -> gix_testtools::TestResult {
    // H -> Z1 -> Z2 -> A needs hidden painting beyond a two-edge lookahead.
    assert_unseen_generation_matches_git("long", &["A"], &["H"], &[])
}

fn assert_unseen_generation_matches_git(
    repo_name: &str,
    tips: &[&str],
    ends: &[&str],
    expected: &[&str],
) -> gix_testtools::TestResult {
    let (repo_dir, odb) = unseen_generation_fixture(repo_name)?;
    let commits = parse_commit_names(&repo_dir)?;
    let load_graph =
        || gix_commitgraph::Graph::from_info_dir(&repo_dir.join(".git/objects/info"), gix_testtools::object_hash());
    let graph = load_graph()?;
    assert!(
        !graph.generation_order().topological().allows_cutoffs(),
        "the unseen middle layer prevents generation-ordered stopping"
    );
    let a = graph.commit_by_id(commits["A"]).expect("A is in the graph");
    let a_time = a.committer_timestamp();
    let root_generation = a.generation();
    assert_eq!(root_generation.get(), 1, "A retains its computed generation");
    for (name, commit_id) in &commits {
        let commit = graph.commit_by_id(*commit_id).expect("every commit is in the graph");
        assert_eq!(
            commit.generation(),
            if name.starts_with('Z') {
                gix_commitgraph::Generation::UNCOMPUTED
            } else {
                root_generation
            },
            "{name}: only the unseen middle layer has uncomputed generations"
        );
        assert!(
            name == "A" || a_time > commit.committer_timestamp(),
            "A is newer than all its descendants"
        );
    }
    let tip_commit_ids = tips.iter().map(|name| commits[*name]).collect::<Vec<_>>();
    let end_commit_ids = ends.iter().map(|name| commits[*name]).collect::<Vec<_>>();
    let expected = expected.iter().map(|name| commits[*name]).collect::<Vec<_>>();
    let revisions = tips
        .iter()
        .map(ToString::to_string)
        .chain(ends.iter().map(|name| format!("^{name}")))
        .collect::<Vec<_>>()
        .join(" ");
    for with_graph in [false, true] {
        for (sorting, order) in [
            (topo::Sorting::TopoOrder, "topo-order"),
            (topo::Sorting::DateOrder, "date-order"),
        ] {
            for (parents, parent_mode) in [(Parents::All, "do-walk"), (Parents::First, "first-parent")] {
                // Compare on the same patched chain, with Git's environment isolated by the shared helper.
                let output = gix_testtools::git(&repo_dir, &format!("rev-list --{order} --{parent_mode} {revisions}"))?;
                let baseline = output
                    .lines()
                    .map(|line| ObjectId::from_hex(line.as_bytes()))
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                assert_eq!(
                    baseline, expected,
                    "Git's --{order} --{parent_mode} {revisions} baseline"
                );
                let lookups = Rc::new(Cell::new(0));
                let actual = topo::Builder::from_iters(
                    CountingFind {
                        inner: &odb,
                        lookups: Rc::clone(&lookups),
                    },
                    tip_commit_ids.clone(),
                    (!ends.is_empty()).then(|| end_commit_ids.clone()),
                )
                .sorting(sorting)
                .parents(parents)
                .with_commit_graph(if with_graph { Some(load_graph()?) } else { None })
                .build()?
                .map(|item| item.map(|info| info.id))
                .collect::<gix_error::Result<Vec<_>>>()?;
                if with_graph {
                    assert_eq!(
                        lookups.get(),
                        0,
                        "uncomputed generations must not discard the fully populated commit-graph"
                    );
                }
                assert_eq!(
                    actual, baseline,
                    "{repo_name}, --{order} --{parent_mode} {revisions}, commit-graph: {with_graph}: unseen generations must not expose ancestors early"
                );
            }
        }
    }
    Ok(())
}

/// Return the `repo_name` repository with octopus merges inside and outside of a commit-graph that covers the
/// older half of the history. In `corrupt`, the octopus merge has an unreadable parent and a different graph timestamp.
fn octopus_fixture(repo_name: &str) -> gix_testtools::TestResult<(PathBuf, gix_odb::Handle)> {
    let (fixture_dir, ()) =
        gix_testtools::scripted_fixture_read_only_with_post("make_repo_for_topo_octopus.sh", 2, |fixture| {
            if let gix_testtools::FixtureState::Uninitialized(path) = fixture {
                let repo_dir = path.join("corrupt");
                let commits = parse_commit_names(&repo_dir)?;
                let graph_path = repo_dir.join(".git/objects/info/commit-graph");
                let file = gix_commitgraph::File::at(&graph_path)?;
                let octopus = file.lookup(commits["octo3"]).expect("the octopus is in the graph");
                let hash_len = file.object_hash().len_in_bytes();
                let mut data = std::fs::read(&graph_path)?;
                let table_end = 8 + usize::from(data[6]) * 12;
                let chunks = data[8..table_end].as_chunks::<12>().0;
                let chunk_offset = |name: &[u8; 4]| {
                    let entry = chunks
                        .iter()
                        .find(|entry| &entry[..4] == name)
                        .expect("the fixture has this chunk");
                    let offset = u64::from_be_bytes(entry[4..].try_into().expect("eight-byte chunk offset"));
                    usize::try_from(offset).expect("the fixture offset fits in usize")
                };
                let first_edge_offset = chunk_offset(b"EDGE");
                let date_offset = chunk_offset(b"CDAT") + octopus.0 as usize * (hash_len + 16) + hash_len + 12;
                // The last edge of a commit, pointing to a commit position that is far out of range.
                data[first_edge_offset..][..4].copy_from_slice(&0x80ff_ffff_u32.to_be_bytes());
                data[date_offset..][..4].copy_from_slice(&1_700_000_650_u32.to_be_bytes());
                // Replace Git's read-only file rather than changing a live mapping.
                let replacement = graph_path.with_file_name("corrupt-commit-graph");
                std::fs::write(&replacement, data)?;
                gix_testtools::rename(replacement, graph_path)?;
            }
            Ok(())
        })?;
    let repo_dir = fixture_dir.join(repo_name);
    let odb = crate::util::odb_at(repo_dir.join(".git/objects"))?;
    Ok((repo_dir, odb))
}

const SORTINGS: [(topo::Sorting, &str); 2] = [
    (topo::Sorting::TopoOrder, "topo-order"),
    (topo::Sorting::DateOrder, "date-order"),
];
const PARENTS: [(Parents, &str); 2] = [(Parents::All, "do-walk"), (Parents::First, "first-parent")];

#[test]
fn octopus_merges_and_partial_commit_graphs_match_git() -> gix_testtools::TestResult {
    let (repo_dir, odb) = octopus_fixture("partial")?;
    let commits = parse_commit_names(&repo_dir)?;
    let names: std::collections::HashMap<_, _> = commits.iter().map(|(name, id)| (*id, name.as_str())).collect();
    let graph = commit_graph(odb.store_ref()).expect("the fixture has a commit-graph");
    assert_eq!(
        graph.num_commits(),
        8,
        "the graph covers only the older half of the history"
    );
    for (case, tips, ends) in [
        ("tip1", &["tip1"][..], &[][..]),
        ("tips", &["tip1", "tip2"], &[]),
        ("hidden-octo3", &["tip1", "tip2"], &["octo3"]),
        ("hidden-tip", &["tip1", "top_b"], &["top_b"]),
        ("dup", &["dup"], &[]),
    ] {
        for (sorting, order) in SORTINGS {
            for (parents, parent_mode) in PARENTS {
                let expected = rev_list_baseline(&repo_dir, &format!("{order}-{parent_mode}-{case}"))?;
                let first_only = matches!(parents, Parents::First);
                for with_graph in [false, true] {
                    let lookups = Rc::new(Cell::new(0));
                    let actual = topo::Builder::from_iters(
                        CountingFind {
                            inner: &odb,
                            lookups: Rc::clone(&lookups),
                        },
                        tips.iter().map(|name| commits[*name]),
                        Some(ends.iter().map(|name| commits[*name])),
                    )
                    .sorting(sorting)
                    .parents(parents)
                    .with_commit_graph(with_graph.then(|| commit_graph(odb.store_ref())).flatten())
                    .build()?
                    .collect::<gix_error::Result<Vec<_>>>()?;
                    let context = format!("--{order} --{parent_mode} {case}, commit-graph: {with_graph}");
                    assert_eq!(
                        actual.iter().map(|info| info.id).collect::<Vec<_>>(),
                        expected,
                        "{context}: the order matches Git"
                    );
                    for info in &actual {
                        assert_eq!(
                            info.generation.is_some(),
                            with_graph && graph.lookup(info.id).is_some(),
                            "{context}: only commits in the graph have a generation"
                        );
                        let all_parents: &[&str] = match names[&info.id] {
                            "octo3" => &["a1", "b1", "c1"],
                            "octo4" => &["top_a", "top_b", "top_c", "top_d"],
                            "dup" => &["tip1", "tip1"],
                            _ => continue,
                        };
                        assert_eq!(
                            info.parent_ids.iter().map(|id| names[id]).collect::<Vec<_>>(),
                            all_parents[..if first_only { 1 } else { all_parents.len() }],
                            "{context}: parents are complete and in order, no matter where they are read from"
                        );
                    }
                    if ends.is_empty() {
                        assert_eq!(
                            lookups.get(),
                            actual.iter().filter(|info| info.generation.is_none()).count(),
                            "{context}: commits outside of the graph are read once, those inside are never read"
                        );
                    }
                }
            }
        }
    }
    Ok(())
}

#[test]
fn corrupt_commit_graph_parents_are_read_from_the_odb() -> gix_testtools::TestResult {
    let (repo_dir, odb) = octopus_fixture("corrupt")?;
    let commits = parse_commit_names(&repo_dir)?;
    let graph = commit_graph(odb.store_ref()).expect("the corrupt graph remains readable");
    let mut graph_parents = graph
        .commit_by_id(commits["octo3"])
        .expect("octo3 is in the graph")
        .iter_parents();
    assert!(
        graph_parents.next().is_some_and(|parent| parent.is_ok()) && graph_parents.any(|parent| parent.is_err()),
        "only a later edge of the merge is corrupt"
    );
    for (sorting, order) in SORTINGS {
        for (parents, parent_mode) in PARENTS {
            let lookups = Rc::new(Cell::new(0));
            let actual = topo::Builder::from_iters(
                CountingFind {
                    inner: &odb,
                    lookups: Rc::clone(&lookups),
                },
                [commits["octo3"]],
                None::<Vec<ObjectId>>,
            )
            .sorting(sorting)
            .parents(parents)
            .with_commit_graph(commit_graph(odb.store_ref()))
            .build()?
            .collect::<gix_error::Result<Vec<_>>>()?;
            assert_eq!(
                actual.iter().map(|info| info.id).collect::<Vec<_>>(),
                rev_list_baseline(&repo_dir, &format!("{order}-{parent_mode}-octo3"))?,
                "--{order} --{parent_mode}: an unreadable side edge does not change the walk"
            );
            let all_parents = ["a1", "b1", "c1"].map(|name| commits[name]);
            let first_only = matches!(parents, Parents::First);
            assert_eq!(
                lookups.get() == 0,
                first_only,
                "only a walk that needs the unreadable edge must fall back to the object database"
            );
            assert_eq!(
                actual.iter().all(|info| info.generation.is_none()),
                !first_only,
                "after fallback, returned metadata comes from the object database"
            );
            assert_eq!(
                actual[0].commit_time,
                Some(if first_only { 1_700_000_650 } else { 1_700_000_600 }),
                "the merge uses its object timestamp once the graph is discarded"
            );
            assert_eq!(
                actual[0].parent_ids.as_slice(),
                &all_parents[..if first_only { 1 } else { 3 }],
                "--{order} --{parent_mode}: the merge reports the requested parents in order"
            );
        }
    }
    let mut selected = std::collections::HashSet::new();
    let late_fallback = topo::Builder::from_iters(&odb, [commits["left"], commits["right"]], None::<Vec<ObjectId>>)
        .sorting(topo::Sorting::TopoOrder)
        .with_commit_graph(Some(graph))
        .with_predicate(|id| {
            assert!(selected.insert(id.to_owned()), "fallback reuses the predicate decision");
            true
        })
        .build()?
        .collect::<gix_error::Result<Vec<_>>>()?;
    assert_eq!(
        late_fallback.iter().map(|info| info.id).collect::<Vec<_>>(),
        rev_list_baseline(&repo_dir, "late-fallback")?,
        "a fallback on one branch must count outstanding children on the other before emitting their common root"
    );
    let octopus = late_fallback
        .iter()
        .position(|info| info.id == commits["octo3"])
        .expect("the octopus merge is reachable");
    assert!(
        late_fallback[octopus..].iter().all(|info| info.generation.is_none()),
        "a late fallback also discards graph metadata on the remaining commits"
    );
    Ok(())
}

/// Run a topo traversal with both commit-graph enabled and disabled to ensure consistency.
fn traverse_both(
    tips: impl IntoIterator<Item = ObjectId> + Clone,
    ends: impl IntoIterator<Item = ObjectId> + Clone,
    odb: &gix_odb::Handle,
    sorting: topo::Sorting,
    parents: Parents,
) -> Result<Vec<ObjectId>> {
    // Without commit graph
    let without_graph: Vec<_> = topo::Builder::from_iters(odb, tips.clone(), Some(ends.clone()))
        .sorting(sorting)
        .with_commit_graph(None)
        .parents(parents)
        .build()?
        .map(|res| res.map(|info| info.id))
        .collect::<std::result::Result<Vec<_>, _>>()?;

    // With commit graph
    let graph = commit_graph(odb.store_ref());
    let with_graph: Vec<_> = topo::Builder::from_iters(odb, tips, Some(ends))
        .sorting(sorting)
        .with_commit_graph(graph)
        .parents(parents)
        .build()?
        .map(|res| res.map(|info| info.id))
        .collect::<std::result::Result<Vec<_>, _>>()?;

    assert_eq!(
        without_graph, with_graph,
        "results must be consistent with and without commit-graph"
    );
    Ok(with_graph)
}

/// Run a topo traversal with a predicate filter.
fn traverse_with_predicate(
    tips: impl IntoIterator<Item = ObjectId> + Clone,
    ends: impl IntoIterator<Item = ObjectId> + Clone,
    odb: &gix_odb::Handle,
    sorting: topo::Sorting,
    parents: Parents,
    predicate: impl FnMut(&oid) -> bool + Clone,
) -> Result<Vec<ObjectId>> {
    // Without commit graph
    let without_graph: Vec<_> = topo::Builder::from_iters(odb, tips.clone(), Some(ends.clone()))
        .sorting(sorting)
        .with_commit_graph(None)
        .parents(parents)
        .with_predicate(predicate.clone())
        .build()?
        .map(|res| res.map(|info| info.id))
        .collect::<std::result::Result<Vec<_>, _>>()?;

    // With commit graph
    let graph = commit_graph(odb.store_ref());
    let with_graph: Vec<_> = topo::Builder::from_iters(odb, tips, Some(ends))
        .sorting(sorting)
        .with_commit_graph(graph)
        .parents(parents)
        .with_predicate(predicate)
        .build()?
        .map(|res| res.map(|info| info.id))
        .collect::<std::result::Result<Vec<_>, _>>()?;

    assert_eq!(
        without_graph, with_graph,
        "results must be consistent with and without commit-graph"
    );
    Ok(with_graph)
}

/// Read baseline file and parse expected commit hashes.
fn read_baseline(fixture_dir: &std::path::Path, name: &str) -> Result<Vec<String>> {
    let buf = std::fs::read(fixture_dir.join(format!("{name}.baseline")))?;
    Ok(buf.lines().map(|s| s.to_str().unwrap().to_string()).collect())
}

mod basic {
    use super::*;

    #[test]
    fn simple() -> gix_testtools::TestResult {
        let odb = odb()?;
        let tip = hex_to_id("62ed296d9986f50477e9f7b7e81cd0258939a43d");

        let expected = [
            "62ed296d9986f50477e9f7b7e81cd0258939a43d",
            "722bf6b8c3d9e3a11fa5100a02ed9b140e1d209c",
            "3be0c4c793c634c8fd95054345d4935d10a0879a",
            "2083b02a78e88b747e305b6ed3d5a861cf9fb73f",
            "302a5d0530ec688c241f32c2f2b61b964dd17bee",
            "d09384f312b03e4a1413160739805ff25e8fe99d",
            "22fbc169eeca3c9678fc7028aa80fad5ef49019f",
            "eeab3243aad67bc838fc4425f759453bf0b47785",
            "693c775700cf90bd158ee6e7f14dd1b7bd83a4ce",
            "33eb18340e4eaae3e3dcf80222b02f161cd3f966",
            "1a27cb1a26c9faed9f0d1975326fe51123ab01ed",
            "f1cce1b5c7efcdfa106e95caa6c45a2cae48a481",
            "945d8a360915631ad545e0cf04630d86d3d4eaa1",
            "a863c02247a6c5ba32dff5224459f52aa7f77f7b",
            "2f291881edfb0597493a52d26ea09dd7340ce507",
            "9c46b8765703273feb10a2ebd810e70b8e2ca44a",
            "fb3e21cf45b04b617011d2b30973f3e5ce60d0cd",
        ]
        .map(hex_to_id);

        let result = traverse_both([tip], [], &odb, topo::Sorting::TopoOrder, Parents::All)?;
        assert_eq!(result, expected);

        // Verify against baseline
        let baseline = read_baseline(&fixture_dir()?, "all-commits")?;
        let expected_strs: Vec<_> = expected.iter().map(std::string::ToString::to_string).collect();
        assert_eq!(expected_strs, baseline, "Baseline must match the expectation");

        Ok(())
    }

    #[test]
    fn duplicate_tips_are_ignored() -> gix_testtools::TestResult {
        let odb = odb()?;
        let tip = hex_to_id("62ed296d9986f50477e9f7b7e81cd0258939a43d");

        for sorting in [topo::Sorting::TopoOrder, topo::Sorting::DateOrder] {
            let expected = traverse_both([tip], [], &odb, sorting, Parents::All)?;
            let actual = traverse_both([tip, tip], [], &odb, sorting, Parents::All)?;
            assert_eq!(actual, expected, "duplicate tips must not affect the traversal");
        }
        Ok(())
    }

    #[test]
    fn one_end() -> gix_testtools::TestResult {
        let odb = odb()?;
        let tip = hex_to_id("62ed296d9986f50477e9f7b7e81cd0258939a43d");
        let end = hex_to_id("f1cce1b5c7efcdfa106e95caa6c45a2cae48a481");

        let expected = [
            "62ed296d9986f50477e9f7b7e81cd0258939a43d",
            "722bf6b8c3d9e3a11fa5100a02ed9b140e1d209c",
            "3be0c4c793c634c8fd95054345d4935d10a0879a",
            "2083b02a78e88b747e305b6ed3d5a861cf9fb73f",
            "302a5d0530ec688c241f32c2f2b61b964dd17bee",
            "d09384f312b03e4a1413160739805ff25e8fe99d",
            "22fbc169eeca3c9678fc7028aa80fad5ef49019f",
            "eeab3243aad67bc838fc4425f759453bf0b47785",
            "693c775700cf90bd158ee6e7f14dd1b7bd83a4ce",
            "33eb18340e4eaae3e3dcf80222b02f161cd3f966",
            "1a27cb1a26c9faed9f0d1975326fe51123ab01ed",
        ]
        .map(hex_to_id);

        let result = traverse_both([tip], [end], &odb, topo::Sorting::TopoOrder, Parents::All)?;
        assert_eq!(result, expected);
        Ok(())
    }

    #[test]
    fn empty_range() -> gix_testtools::TestResult {
        let odb = odb()?;
        let tip = hex_to_id("f1cce1b5c7efcdfa106e95caa6c45a2cae48a481");
        let end = hex_to_id("eeab3243aad67bc838fc4425f759453bf0b47785");

        let result = traverse_both([tip], [end], &odb, topo::Sorting::TopoOrder, Parents::All)?;
        assert!(result.is_empty());
        Ok(())
    }

    #[test]
    fn two_tips_two_ends() -> gix_testtools::TestResult {
        let odb = odb()?;
        let tips = [
            hex_to_id("d09384f312b03e4a1413160739805ff25e8fe99d"),
            hex_to_id("3be0c4c793c634c8fd95054345d4935d10a0879a"),
        ];
        let ends = [
            hex_to_id("1a27cb1a26c9faed9f0d1975326fe51123ab01ed"),
            hex_to_id("22fbc169eeca3c9678fc7028aa80fad5ef49019f"),
        ];

        let expected = [
            "3be0c4c793c634c8fd95054345d4935d10a0879a",
            "2083b02a78e88b747e305b6ed3d5a861cf9fb73f",
            "302a5d0530ec688c241f32c2f2b61b964dd17bee",
            "d09384f312b03e4a1413160739805ff25e8fe99d",
            "eeab3243aad67bc838fc4425f759453bf0b47785",
            "693c775700cf90bd158ee6e7f14dd1b7bd83a4ce",
            "33eb18340e4eaae3e3dcf80222b02f161cd3f966",
        ]
        .map(hex_to_id);

        let result = traverse_both(tips, ends, &odb, topo::Sorting::TopoOrder, Parents::All)?;
        assert_eq!(result, expected);
        Ok(())
    }

    #[test]
    fn predicate_prunes_ancestry() -> gix_testtools::TestResult {
        let odb = odb()?;
        let tip = hex_to_id("62ed296d9986f50477e9f7b7e81cd0258939a43d");
        let filter_out = hex_to_id("eeab3243aad67bc838fc4425f759453bf0b47785");

        let expected = [
            "62ed296d9986f50477e9f7b7e81cd0258939a43d",
            "722bf6b8c3d9e3a11fa5100a02ed9b140e1d209c",
            "3be0c4c793c634c8fd95054345d4935d10a0879a",
            "2083b02a78e88b747e305b6ed3d5a861cf9fb73f",
            "302a5d0530ec688c241f32c2f2b61b964dd17bee",
            "d09384f312b03e4a1413160739805ff25e8fe99d",
            "22fbc169eeca3c9678fc7028aa80fad5ef49019f",
            "f1cce1b5c7efcdfa106e95caa6c45a2cae48a481",
            "945d8a360915631ad545e0cf04630d86d3d4eaa1",
            "a863c02247a6c5ba32dff5224459f52aa7f77f7b",
            "2f291881edfb0597493a52d26ea09dd7340ce507",
            "9c46b8765703273feb10a2ebd810e70b8e2ca44a",
            "fb3e21cf45b04b617011d2b30973f3e5ce60d0cd",
        ]
        .map(hex_to_id);

        let result = traverse_with_predicate([tip], [], &odb, topo::Sorting::TopoOrder, Parents::All, move |oid| {
            oid != filter_out
        })?;
        assert_eq!(
            result, expected,
            "only another accepted path can reach the pruned ancestry"
        );
        Ok(())
    }

    #[test]
    fn end_along_first_parent() -> gix_testtools::TestResult {
        let odb = odb()?;
        let tip = hex_to_id("d09384f312b03e4a1413160739805ff25e8fe99d");
        let end = hex_to_id("33eb18340e4eaae3e3dcf80222b02f161cd3f966");

        let expected = [
            "d09384f312b03e4a1413160739805ff25e8fe99d",
            "22fbc169eeca3c9678fc7028aa80fad5ef49019f",
            "eeab3243aad67bc838fc4425f759453bf0b47785",
            "693c775700cf90bd158ee6e7f14dd1b7bd83a4ce",
        ]
        .map(hex_to_id);

        let result = traverse_both([tip], [end], &odb, topo::Sorting::TopoOrder, Parents::All)?;
        assert_eq!(result, expected);
        Ok(())
    }
}

mod first_parent {
    use super::*;

    #[test]
    fn basic() -> gix_testtools::TestResult {
        let odb = odb()?;
        let tip = hex_to_id("62ed296d9986f50477e9f7b7e81cd0258939a43d");

        let expected = [
            "62ed296d9986f50477e9f7b7e81cd0258939a43d",
            "722bf6b8c3d9e3a11fa5100a02ed9b140e1d209c",
            "d09384f312b03e4a1413160739805ff25e8fe99d",
            "eeab3243aad67bc838fc4425f759453bf0b47785",
            "693c775700cf90bd158ee6e7f14dd1b7bd83a4ce",
            "33eb18340e4eaae3e3dcf80222b02f161cd3f966",
            "1a27cb1a26c9faed9f0d1975326fe51123ab01ed",
            "f1cce1b5c7efcdfa106e95caa6c45a2cae48a481",
            "945d8a360915631ad545e0cf04630d86d3d4eaa1",
            "a863c02247a6c5ba32dff5224459f52aa7f77f7b",
            "2f291881edfb0597493a52d26ea09dd7340ce507",
            "9c46b8765703273feb10a2ebd810e70b8e2ca44a",
            "fb3e21cf45b04b617011d2b30973f3e5ce60d0cd",
        ]
        .map(hex_to_id);

        let result = traverse_both([tip], [], &odb, topo::Sorting::TopoOrder, Parents::First)?;
        assert_eq!(result, expected);

        // Verify against baseline
        let baseline = read_baseline(&fixture_dir()?, "first-parent")?;
        let expected_strs: Vec<_> = expected.iter().map(std::string::ToString::to_string).collect();
        assert_eq!(expected_strs, baseline, "Baseline must match the expectation");

        Ok(())
    }

    #[test]
    fn with_end() -> gix_testtools::TestResult {
        let odb = odb()?;
        let tip = hex_to_id("62ed296d9986f50477e9f7b7e81cd0258939a43d");
        let end = hex_to_id("f1cce1b5c7efcdfa106e95caa6c45a2cae48a481");

        let expected = [
            "62ed296d9986f50477e9f7b7e81cd0258939a43d",
            "722bf6b8c3d9e3a11fa5100a02ed9b140e1d209c",
            "d09384f312b03e4a1413160739805ff25e8fe99d",
            "eeab3243aad67bc838fc4425f759453bf0b47785",
            "693c775700cf90bd158ee6e7f14dd1b7bd83a4ce",
            "33eb18340e4eaae3e3dcf80222b02f161cd3f966",
            "1a27cb1a26c9faed9f0d1975326fe51123ab01ed",
        ]
        .map(hex_to_id);

        let result = traverse_both([tip], [end], &odb, topo::Sorting::TopoOrder, Parents::First)?;
        assert_eq!(result, expected);
        Ok(())
    }

    #[test]
    fn end_is_second_parent() -> gix_testtools::TestResult {
        let odb = odb()?;
        let tip = hex_to_id("62ed296d9986f50477e9f7b7e81cd0258939a43d");
        let end = hex_to_id("3be0c4c793c634c8fd95054345d4935d10a0879a");

        let expected = [
            "62ed296d9986f50477e9f7b7e81cd0258939a43d",
            "722bf6b8c3d9e3a11fa5100a02ed9b140e1d209c",
            "d09384f312b03e4a1413160739805ff25e8fe99d",
            "eeab3243aad67bc838fc4425f759453bf0b47785",
            "693c775700cf90bd158ee6e7f14dd1b7bd83a4ce",
            "33eb18340e4eaae3e3dcf80222b02f161cd3f966",
            "1a27cb1a26c9faed9f0d1975326fe51123ab01ed",
        ]
        .map(hex_to_id);

        let result = traverse_both([tip], [end], &odb, topo::Sorting::TopoOrder, Parents::First)?;
        assert_eq!(result, expected);
        Ok(())
    }
}

mod date_order {
    use super::*;

    #[test]
    fn with_ends() -> gix_testtools::TestResult {
        let odb = odb()?;
        // Same tip and end as basic::one_end() but the order should be different.
        let tip = hex_to_id("62ed296d9986f50477e9f7b7e81cd0258939a43d");
        let end = hex_to_id("f1cce1b5c7efcdfa106e95caa6c45a2cae48a481");

        let expected = [
            "62ed296d9986f50477e9f7b7e81cd0258939a43d",
            "722bf6b8c3d9e3a11fa5100a02ed9b140e1d209c",
            "3be0c4c793c634c8fd95054345d4935d10a0879a",
            "2083b02a78e88b747e305b6ed3d5a861cf9fb73f",
            "302a5d0530ec688c241f32c2f2b61b964dd17bee",
            "d09384f312b03e4a1413160739805ff25e8fe99d",
            "eeab3243aad67bc838fc4425f759453bf0b47785",
            "22fbc169eeca3c9678fc7028aa80fad5ef49019f",
            "693c775700cf90bd158ee6e7f14dd1b7bd83a4ce",
            "33eb18340e4eaae3e3dcf80222b02f161cd3f966",
            "1a27cb1a26c9faed9f0d1975326fe51123ab01ed",
        ]
        .map(hex_to_id);

        let result = traverse_both([tip], [end], &odb, topo::Sorting::DateOrder, Parents::All)?;
        assert_eq!(result, expected);

        // Verify against baseline
        let baseline = read_baseline(&fixture_dir()?, "date-order")?;
        let expected_strs: Vec<_> = expected.iter().map(std::string::ToString::to_string).collect();
        assert_eq!(expected_strs, baseline, "Baseline must match the expectation");

        Ok(())
    }
}

mod corrected_commit_dates {
    use super::*;
    use crate::util::{odb_at, parse_commit_names, rev_list_baseline};

    /// The commit-graphs of the fixture, along with whether all of their layers have corrected commit dates.
    const GRAPHS: [(&str, bool); 4] = [("v1", false), ("v2", true), ("split-v2", true), ("mixed", false)];

    /// Prepare two copies of the v2 graph: one with a broken parent edge and one with invalid date offsets.
    fn fixture_dir() -> gix_testtools::TestResult<PathBuf> {
        let (dir, ()) = gix_testtools::scripted_fixture_read_only_with_post(
            "make_repo_for_topo_corrected_dates.sh",
            3,
            |fixture| {
                if let gix_testtools::FixtureState::Uninitialized(dir) = fixture {
                    let mut data = std::fs::read(dir.join("v2/commit-graph"))?;
                    let chunks = data[8..][..usize::from(data[6]) * 12].as_chunks::<12>().0;
                    let offset = |id: &[u8; 4]| -> gix_testtools::Result<usize> {
                        let chunk = chunks.iter().find(|chunk| &chunk[..4] == id).expect("fixture chunk");
                        Ok(u64::from_be_bytes(chunk[4..].try_into()?).try_into()?)
                    };
                    let cache = gix_commitgraph::Graph::from_info_dir(&dir.join("v2"), gix_testtools::object_hash())?;
                    let commits = parse_commit_names(dir)?;
                    let top = cache.lookup(commits["top"]).expect("top is cached");
                    let root = cache.lookup(commits["m0"]).expect("m0 is cached");
                    let hash_len = gix_testtools::object_hash().len_in_bytes();
                    let parent_offset = offset(b"CDAT")? + top.0 as usize * (hash_len + 16) + hash_len;
                    let mut bad_parent = data.clone();
                    bad_parent[parent_offset..parent_offset + 4].copy_from_slice(&cache.num_commits().to_be_bytes());
                    std::fs::create_dir(dir.join("bad-parent"))?;
                    std::fs::write(dir.join("bad-parent/commit-graph"), bad_parent)?;

                    let dates = offset(b"GDA2")?;
                    let overflow = offset(b"GDO2")?;
                    // One tip points outside the overflow chunk, the other collides with the ODB priority.
                    data[dates + top.0 as usize * 4..][..4].copy_from_slice(&u32::MAX.to_be_bytes());
                    data[dates + root.0 as usize * 4..][..4].copy_from_slice(&0x8000_0000u32.to_be_bytes());
                    let root_offset = u64::MAX - cache.commit_at(root).committer_timestamp();
                    data[overflow..][..8].copy_from_slice(&root_offset.to_be_bytes());
                    std::fs::create_dir(dir.join("corrupt"))?;
                    std::fs::write(dir.join("corrupt/commit-graph"), data)?;
                }
                Ok(())
            },
        )?;
        Ok(dir)
    }

    fn graph(dir: &std::path::Path, name: &str) -> gix_testtools::TestResult<gix_commitgraph::Graph> {
        Ok(gix_commitgraph::Graph::from_info_dir(
            &dir.join(name),
            gix_testtools::object_hash(),
        )?)
    }

    #[test]
    fn all_kinds_of_commit_graphs_match_git() -> gix_testtools::TestResult {
        let dir = fixture_dir()?;
        let odb = odb_at(dir.join(".git/objects"))?;
        let commits = parse_commit_names(&dir)?;
        for (sorting, order) in [
            (topo::Sorting::TopoOrder, "topo-order"),
            (topo::Sorting::DateOrder, "date-order"),
        ] {
            for (parents, parent_mode) in [(Parents::All, "do-walk"), (Parents::First, "first-parent")] {
                for (case, tips, ends) in [
                    ("uncached", &["uncached"][..], &[][..]),
                    ("all", &["uncached", "alt"], &[]),
                    ("top-without-m10", &["top"], &["m10"]),
                    ("uncached-without-s1", &["uncached"], &["s1"]),
                    ("skewed-alt-without-merge", &["skewed", "alt"], &["merge"]),
                ] {
                    let expected = rev_list_baseline(&dir, &format!("{order}-{parent_mode}-{case}"))?;
                    for (graph_name, has_corrected_dates) in GRAPHS {
                        let graph = graph(&dir, graph_name)?;
                        assert_eq!(
                            graph.generation_order().uses_corrected_commit_dates(),
                            has_corrected_dates,
                            "{graph_name}: corrected commit dates are only usable if all layers have them"
                        );
                        let generations: std::collections::HashMap<_, _> = graph
                            .iter_commits()
                            .map(|commit| (commit.id().to_owned(), commit.generation()))
                            .collect();
                        let actual = topo::Builder::from_iters(
                            &odb,
                            tips.iter().map(|name| commits[*name]),
                            Some(ends.iter().map(|name| commits[*name])),
                        )
                        .sorting(sorting)
                        .parents(parents)
                        .with_commit_graph(Some(graph))
                        .build()?
                        .collect::<gix_error::Result<Vec<_>>>()?;
                        assert_eq!(
                            actual.iter().map(|info| info.id).collect::<Vec<_>>(),
                            expected,
                            "{graph_name}: --{order} --{parent_mode} {case} must match Git"
                        );
                        for info in actual {
                            assert_eq!(
                                info.generation,
                                generations.get(&info.id).copied(),
                                "{graph_name}: the generation remains topological, and is unset outside of the commit-graph"
                            );
                        }
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn recent_commits_do_not_walk_old_history() -> gix_testtools::TestResult {
        let dir = fixture_dir()?;
        let odb = odb_at(dir.join(".git/objects"))?;
        let commits = parse_commit_names(&dir)?;
        for (sorting, order) in [
            (topo::Sorting::TopoOrder, "topo-order"),
            (topo::Sorting::DateOrder, "date-order"),
        ] {
            let expected = rev_list_baseline(&dir, &format!("{order}-do-walk-uncached"))?;
            for (graph_name, has_corrected_dates) in GRAPHS {
                let mut seen = std::collections::HashSet::new();
                let actual = topo::Builder::from_iters(&odb, [commits["uncached"]], None::<Vec<ObjectId>>)
                    .sorting(sorting)
                    .with_commit_graph(Some(graph(&dir, graph_name)?))
                    .with_predicate(|commit_id| {
                        seen.insert(commit_id.to_owned());
                        true
                    })
                    .build()?
                    .take(3)
                    .map(|info| info.map(|info| info.id))
                    .collect::<gix_error::Result<Vec<_>>>()?;
                assert_eq!(
                    actual,
                    expected[..3],
                    "{graph_name}: --{order} -n 3 uncached must match Git"
                );
                assert_eq!(
                    seen.contains(&commits["m10"]),
                    !has_corrected_dates,
                    "{graph_name}: the side branch has lower topological generations than most of the mainline, \
                     but only higher corrected commit dates"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn dropping_the_graph_mid_walk_preserves_topological_order() -> gix_testtools::TestResult {
        let dir = fixture_dir()?;
        let odb = odb_at(dir.join(".git/objects"))?;
        let actual = topo::Builder::from_iters(&odb, [parse_commit_names(&dir)?["uncached"]], None::<Vec<ObjectId>>)
            .sorting(topo::Sorting::TopoOrder)
            .with_commit_graph(Some(graph(&dir, "bad-parent")?))
            .build()?
            .map(|info| info.map(|info| info.id))
            .collect::<gix_error::Result<Vec<_>>>()?;
        assert_eq!(
            actual,
            rev_list_baseline(&dir, "topo-order-do-walk-uncached")?,
            "after falling back to the object database, queued corrected dates must no longer limit the walk"
        );
        Ok(())
    }

    #[test]
    fn corrupt_dates_are_errors() -> gix_testtools::TestResult {
        let dir = fixture_dir()?;
        let odb = odb_at(dir.join(".git/objects"))?;
        let commits = parse_commit_names(&dir)?;
        for tip in ["top", "m0"] {
            let err = topo::Builder::from_iters(&odb, [commits[tip]], None::<Vec<ObjectId>>)
                .with_commit_graph(Some(graph(&dir, "corrupt")?))
                .build()
                .err()
                .expect("the corrected commit date of the tip is unusable");
            assert!(
                err.is_corrupted(),
                "{tip}: invalid dates must not limit the walk: {err}"
            );
        }
        Ok(())
    }
}
