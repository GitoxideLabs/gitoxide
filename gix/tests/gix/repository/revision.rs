use gix_testtools::TestResult;

#[test]
fn upstream_tracking_ref_names_match_git() -> TestResult {
    use gix::sec::Trust;

    let fixture = "make_head_upstream.sh";
    let direction = gix::remote::Direction::Fetch;
    for trust in [Trust::Full, Trust::Reduced] {
        for case in ["local", "mapped", "local-mapped"] {
            let repo =
                crate::util::named_subrepo_opts(fixture, case, crate::util::restricted().with_enforced_trust(trust))?;
            let head = repo.head_ref()?.expect("checked out branch");
            let tracking = head.remote_tracking_ref_name(direction).transpose()?;
            if trust == Trust::Reduced {
                assert_eq!(
                    tracking, None,
                    "the default filter rejects local tracking configuration"
                );
                assert!(
                    repo.rev_parse_single("@{upstream}").is_err(),
                    "the same filter applies to revspecs"
                );
                continue;
            }
            let expected = std::fs::read_to_string(repo.git_dir().join("upstream-baseline"))?;
            let name = tracking.expect("Git resolves an upstream");
            assert_eq!(
                name,
                expected.trim_end(),
                "{case} with {trust:?} trust: upstream matches Git"
            );
            assert_eq!(
                repo.rev_parse_single("@{upstream}")?,
                repo.find_reference(name.as_ref())?.peel_to_id()?,
                "{case} with {trust:?} trust: the revision selector resolves through the same lookup"
            );
            if case == "mapped" {
                assert!(
                    repo.find_remote("origin").is_err(),
                    "the fixture's malformed push URL prevents constructing the remote"
                );
            }
        }
    }

    let repo = crate::util::named_subrepo_opts(fixture, "excluded", crate::util::restricted())?;
    assert!(
        repo.branch_remote_tracking_ref_name("refs/heads/main".try_into()?, direction)
            .is_none(),
        "a negative fetch refspec can exclude a configured upstream"
    );
    let repo = crate::util::named_subrepo_opts(fixture, "gone", crate::util::restricted())?;
    assert_eq!(
        repo.branch_remote_tracking_ref_name("refs/heads/main".try_into()?, direction)
            .expect("the upstream is configured")?,
        "refs/tracking/topic",
        "the resolver returns the configured name even when the ref is missing"
    );
    Ok(())
}

#[test]
fn head_ahead_behind_counts_match_git_when_tracking_config_is_trusted() -> TestResult {
    use gix::{revision::plumbing::ahead_behind_counts::Outcome, sec::Trust};

    let fixture = "make_head_upstream.sh";
    for trust in [Trust::Full, Trust::Reduced] {
        for case in ["local", "mapped", "local-mapped"] {
            let repo =
                crate::util::named_subrepo_opts(fixture, case, crate::util::restricted().with_enforced_trust(trust))?;
            assert_eq!(repo.git_dir_trust(), trust, "test the intended trust level");
            let baseline = std::fs::read_to_string(repo.git_dir().join("ahead-behind-baseline"))?;
            let (ahead, behind) = baseline
                .trim_end()
                .split_once('\t')
                .expect("Git emits tab-separated counts");
            assert_eq!(
                repo.head_ahead_behind_counts(Default::default())?,
                (trust == Trust::Full).then_some(Outcome {
                    ahead: ahead.parse()?,
                    behind: behind.parse()?
                }),
                "{case} with {trust:?} trust: counts match Git only when the tracking config is allowed"
            );
        }
    }

    for case in ["excluded", "gone", "unconfigured", "unborn"] {
        let repo = crate::util::named_subrepo_opts(fixture, case, crate::util::restricted())?;
        assert_eq!(
            repo.head_ahead_behind_counts(Default::default())?,
            None,
            "{case}: no upstream to count"
        );
    }

    let repo = crate::util::named_subrepo_opts(
        fixture,
        "detached",
        crate::util::restricted().config_overrides(["branch.main.remote=.", "branch.main.merge=refs/heads/topic"]),
    )?;
    assert_eq!(
        repo.head_ahead_behind_counts(Default::default())?,
        None,
        "HEAD is detached"
    );
    assert_eq!(
        repo.find_reference("refs/heads/main")?
            .ahead_behind_counts(Default::default())?,
        Some(Outcome { ahead: 2, behind: 1 }),
        "a local branch can be compared with its upstream without checking it out"
    );

    let repo = crate::util::named_subrepo_opts(
        fixture,
        "mapped",
        crate::util::restricted().filter_config_section(|meta| meta.source != gix::config::Source::Local),
    )?;
    assert_eq!(
        repo.head_ahead_behind_counts(Default::default())?,
        None,
        "explicit section filters still apply"
    );

    let repo = crate::util::named_subrepo_opts(
        fixture,
        "mapped",
        crate::util::restricted().config_overrides(["remote.origin.fetch=refs/heads/**:refs/tracking/*"]),
    )?;
    assert!(
        repo.head_ahead_behind_counts(Default::default()).is_err(),
        "a malformed fetch refspec is an error"
    );
    Ok(())
}

#[test]
fn corrupt_commit_graph_parents_retry_the_current_commit() -> TestResult {
    use gix::revision::walk::Sorting;
    use gix::traverse::commit::simple::CommitTimeOrder;

    let (repo_path, ()) =
        gix_testtools::scripted_fixture_read_only_with_post("make_corrupt_commit_graph.sh", 1, |fixture| {
            if let gix_testtools::FixtureState::Uninitialized(path) = fixture {
                let repo = gix::open_opts(path, crate::util::restricted())?;
                let head_commit_id = repo.head_id()?;
                let graph = repo.commit_graph()?;
                let graph_path = repo.objects.store_ref().path().join("info/commit-graph");
                let mut data = std::fs::read(&graph_path)?;
                let table_end = 8 + usize::from(data[6]) * 12;
                let commit_data = data[8..table_end]
                    .as_chunks::<12>()
                    .0
                    .iter()
                    .find(|entry| &entry[..4] == b"CDAT")
                    .expect("Git writes a commit-data chunk");
                let hash_len = repo.object_hash().len_in_bytes();
                let parent_offset = usize::try_from(u64::from_be_bytes(commit_data[4..].try_into()?))?
                    + graph.lookup(head_commit_id).expect("the tip is in the graph").0 as usize * (hash_len + 16)
                    + hash_len;
                data[parent_offset..parent_offset + 4].copy_from_slice(&graph.num_commits().to_be_bytes());
                drop(graph);
                // Replace Git's read-only file rather than changing a live mapping.
                let replacement = graph_path.with_file_name("corrupt-commit-graph");
                std::fs::write(&replacement, data)?;
                gix_testtools::rename(replacement, graph_path)?;
                let git = gix_testtools::git_command(repo.path())
                    .args(["rev-list", "HEAD"])
                    .output()?;
                assert!(
                    !git.status.success(),
                    "Git rejects the out-of-range parent in the prepared graph"
                );
            }
            Ok(())
        })?;
    let repo = gix::open_opts(repo_path, crate::util::restricted())?;
    let head_commit_id = repo.head_id()?;
    assert_eq!(
        repo.commit_graph()?.num_commits(),
        2,
        "the corrupt graph remains readable and contains both commits"
    );

    for sorting in [
        Sorting::BreadthFirst,
        Sorting::ByCommitTime(CommitTimeOrder::NewestFirst),
        Sorting::ByCommitTime(CommitTimeOrder::OldestFirst),
        Sorting::ByCommitTimeCutoff {
            seconds: 0,
            order: CommitTimeOrder::NewestFirst,
        },
        Sorting::TopoOrder,
        Sorting::DateOrder,
    ] {
        for first_parent_only in [false, true] {
            let expected = repo.rev_walk([head_commit_id]).use_commit_graph(false).sorting(sorting);
            let actual = repo.rev_walk([head_commit_id]).use_commit_graph(true).sorting(sorting);
            let (expected, actual) = if first_parent_only {
                (expected.first_parent_only(), actual.first_parent_only())
            } else {
                (expected, actual)
            };
            let expected = expected
                .all()?
                .map(|info| info.map(|info| info.id))
                .collect::<gix::Result<Vec<_>>>()?;
            let actual = actual
                .all()?
                .map(|info| info.map(|info| info.id))
                .collect::<gix::Result<Vec<_>>>()?;
            assert_eq!(expected.len(), 2, "the fixture contains the tip and its parent");
            assert_eq!(
                actual, expected,
                "falling back from the commit-graph retains the popped commit and its ancestry"
            );
        }
    }
    Ok(())
}

#[test]
fn missing_objects_info_does_not_prevent_merge_base() -> TestResult {
    for name in ["without-commit-graph", "missing-info"] {
        let repo = revision_query_repo(name)?;
        assert_eq!(
            repo.objects.store_ref().path().join("info").is_dir(),
            name == "without-commit-graph",
            "exercise both empty and absent objects/info directories"
        );
        assert!(
            repo.commit_graph_if_enabled()?.is_none(),
            "an empty or absent objects/info directory has no optional commit-graph"
        );
        let head_commit_id = repo.head_id()?;
        assert_eq!(
            repo.merge_base(head_commit_id, head_commit_id)?,
            Some(head_commit_id),
            "a commit is its own merge-base without a commit-graph"
        );
        let parent_commit_id = repo.rev_parse_single("HEAD^")?;
        assert_eq!(
            repo.merge_base(head_commit_id, parent_commit_id)?,
            Some(parent_commit_id),
            "merge-base can traverse history without a commit-graph"
        );
    }
    Ok(())
}

#[test]
fn merge_base_variants_find_common_ancestors() -> TestResult {
    let repo = crate::util::basic_repo()?;
    let head_commit_id = repo.head_id()?;
    let parent_commit_id = repo.rev_parse_single("HEAD^")?;
    let mut graph = repo.revision_graph_with_commit_graph(None)?;
    assert_eq!(
        repo.merge_base_with_graph(head_commit_id, parent_commit_id, &mut graph)?,
        Some(parent_commit_id),
        "a reusable graph finds the same ancestor as an ordinary pairwise traversal"
    );
    for bases in [
        repo.merge_bases_many(head_commit_id, &[parent_commit_id.into()])?,
        repo.merge_bases_many_with_graph(head_commit_id, &[parent_commit_id.into()], &mut graph)?,
    ] {
        assert_eq!(
            bases,
            [parent_commit_id],
            "many-base queries still return a list of bases"
        );
    }
    for (commit_ids, expected, description) in [
        (
            vec![head_commit_id, parent_commit_id, head_commit_id],
            Some(parent_commit_id),
            "related octopus inputs share their ancestor",
        ),
        (
            vec![head_commit_id],
            Some(head_commit_id),
            "a singleton octopus input is its own base",
        ),
        (Vec::new(), None, "empty octopus input has no base"),
    ] {
        assert_eq!(
            repo.merge_base_octopus(commit_ids.iter().copied())?,
            expected,
            "{description}"
        );
        assert_eq!(
            repo.merge_base_octopus_with_graph(commit_ids, &mut graph)?,
            expected,
            "{description}, including when reusing a graph"
        );
    }
    Ok(())
}

#[test]
fn unrelated_histories_have_no_merge_base() -> TestResult {
    let repo = revision_query_repo("without-commit-graph")?;
    let head_commit_id = repo.head_id()?;
    let unrelated_commit_id = repo.rev_parse_single("unrelated")?;
    let mut graph = repo.revision_graph_with_commit_graph(None)?;

    for base in [
        repo.merge_base(head_commit_id, unrelated_commit_id)?,
        repo.merge_base_with_graph(head_commit_id, unrelated_commit_id, &mut graph)?,
        repo.merge_base_octopus([head_commit_id, unrelated_commit_id])?,
        repo.merge_base_octopus_with_graph([head_commit_id, unrelated_commit_id], &mut graph)?,
    ] {
        assert_eq!(base, None, "unrelated histories are a successful query without a base");
    }
    for bases in [
        repo.merge_bases_many(head_commit_id, &[unrelated_commit_id.into()])?,
        repo.merge_bases_many_with_graph(head_commit_id, &[unrelated_commit_id.into()], &mut graph)?,
    ] {
        assert!(
            bases.is_empty(),
            "many-base queries succeed with an empty list for unrelated histories"
        );
    }
    Ok(())
}

#[test]
fn is_ancestor_follows_parents_like_git() -> TestResult {
    let repo = revision_query_repo("without-commit-graph")?;
    let head_commit_id = repo.head_id()?;
    let parent_commit_id = repo.rev_parse_single("HEAD^")?;
    let unrelated_commit_id = repo.rev_parse_single("unrelated")?;
    let mut graph = repo.revision_graph_with_commit_graph(None)?;

    for (ancestor_commit_id, descendant_commit_id, expected, description) in [
        (
            parent_commit_id,
            head_commit_id,
            true,
            "a parent is an ancestor of its child",
        ),
        (
            head_commit_id,
            parent_commit_id,
            false,
            "a child isn't an ancestor of its parent",
        ),
        (
            head_commit_id,
            head_commit_id,
            true,
            "a commit is its own ancestor, as in Git",
        ),
        (
            unrelated_commit_id,
            head_commit_id,
            false,
            "commits of unrelated histories aren't ancestors of each other",
        ),
        (
            head_commit_id,
            unrelated_commit_id,
            false,
            "commits of unrelated histories aren't ancestors of each other, in either direction",
        ),
    ] {
        assert_eq!(
            repo.is_ancestor(ancestor_commit_id, descendant_commit_id)?,
            expected,
            "{description}"
        );
        assert_eq!(
            repo.is_ancestor_with_graph(ancestor_commit_id, descendant_commit_id, &mut graph)?,
            expected,
            "{description}, including when reusing a graph"
        );
    }
    Ok(())
}

#[test]
fn contains_matches_git_for_each_ref() -> TestResult {
    for view in [".", "without-commit-graph", "shallow", "replacements"] {
        let repo = crate::util::named_subrepo_opts(
            "make_revision_queries.sh",
            view,
            crate::util::restricted().config_overrides(["core.useReplaceRefs=true"]),
        )?;
        let mut graph = repo.revision_graph()?;
        assert_eq!(
            graph.commit_graph().is_some(),
            view == ".",
            "only full history uses the commit-graph automatically"
        );
        for target_spec in ["HEAD", "parent", "root", "unrelated", "HEAD"] {
            let mut target = repo.contains_target(repo.rev_parse_single(target_spec)?, &mut graph)?;
            let expected = std::fs::read_to_string(repo.git_dir().join(format!("contains-{target_spec}.baseline")))?;
            let references = repo.references()?;
            let mut matching = Vec::new();
            for reference in references.prefixed("refs/remotes/replacement/")? {
                let mut reference = reference?;
                let name = reference.name().to_string();
                if target.is_reachable_from(reference.peel_to_id()?)? {
                    matching.push(name);
                }
            }
            matching.sort();
            assert_eq!(
                matching,
                expected.lines().collect::<Vec<_>>(),
                "{view}: refs containing {target_spec} match Git when reusing the graph"
            );
        }
    }
    Ok(())
}

#[test]
fn ahead_behind_counts_match_git() -> TestResult {
    for (name, use_commit_graph) in [("without-commit-graph", false), (".", true)] {
        let repo = revision_query_repo(name)?;
        let commit_graph = repo.revision_graph::<()>()?.into_commit_graph();
        assert_eq!(
            commit_graph.is_some(),
            use_commit_graph,
            "the optional commit-graph can be recovered from the revision graph"
        );
        if let Some(commit_graph) = commit_graph.as_ref() {
            let borrowed = repo.revision_graph_with_commit_graph::<()>(Some(commit_graph))?;
            assert!(
                borrowed
                    .commit_graph()
                    .is_some_and(|graph| std::ptr::eq(graph, commit_graph)),
                "the explicit constructor uses the caller's commit-graph"
            );
            assert!(
                borrowed.into_commit_graph().is_none(),
                "a borrowed commit-graph cannot be taken out of the revision graph"
            );
            for name in ["divergent", "unrelated"] {
                assert!(
                    commit_graph.lookup(repo.rev_parse_single(name)?).is_none(),
                    "the fixture also exercises tips outside the commit-graph"
                );
            }
        }
        let graph = repo.revision_graph_with_commit_graph(None)?;
        assert!(
            graph.commit_graph().is_none(),
            "passing None skips commit-graph selection"
        );
        let mut graph = graph.with_owned_commit_graph(commit_graph);
        assert_history_queries_match_git(&repo, &mut graph, "history.baseline")?;
    }
    Ok(())
}

#[test]
#[ignore = "commit-graphs with corrected dates truncated by older Git are unsupported"]
fn nonmonotonic_corrected_dates_fall_back_to_topological_generations() -> TestResult {
    use gix::revision::walk::Sorting;

    let (path, ()) =
        gix_testtools::scripted_fixture_read_only_with_post("make_nonmonotonic_commit_graph.sh", 3, |fixture| {
            if let gix_testtools::FixtureState::Uninitialized(path) = fixture {
                let repo = gix::open_opts(path, crate::util::restricted())?;
                let graph = repo.commit_graph()?;
                let split_dir = repo.objects.store_ref().path().join("info/commit-graphs");
                let chain_path = split_dir.join("commit-graph-chain");
                let chain = std::fs::read_to_string(&chain_path)?;
                let mut layers = chain.lines();
                let base = layers.next().expect("Git wrote a base layer");
                let layer = layers.next().expect("Git wrote a layer above the base");
                let base_graph = gix_commitgraph::Graph::from_file(
                    &split_dir.join(format!("graph-{base}.graph")),
                    repo.object_hash(),
                )?;
                assert!(
                    base_graph.generation_order().uses_corrected_commit_dates(),
                    "a valid layer can use dates above u32::MAX"
                );
                let graph_path = split_dir.join(format!("graph-{layer}.graph"));
                let mut data = std::fs::read(&graph_path)?;
                let generation_data = data[8..][..usize::from(data[6]) * 12]
                    .as_chunks::<12>()
                    .0
                    .iter()
                    .find(|entry| &entry[..4] == b"GDA2")
                    .expect("Git wrote corrected commit dates");
                let start = usize::try_from(u64::from_be_bytes(generation_data[4..].try_into()?))?;
                // Force the dates an affected Git writes, even when the fixture runs with fixed Git.
                for name in ["child", "tip"] {
                    let commit = graph
                        .commit_by_id(repo.rev_parse_single(name)?)
                        .expect("commit is cached");
                    data[start + commit.position().0 as usize * 4..][..4].fill(0);
                }
                let trailer_offset = data.len() - repo.object_hash().len_in_bytes();
                let (contents, trailer) = data.split_at_mut(trailer_offset);
                let mut hasher = gix_hash::hasher(repo.object_hash());
                hasher.update(contents);
                let checksum = hasher.try_finalize()?;
                trailer.copy_from_slice(checksum.as_slice());
                if checksum != layer {
                    std::fs::write(split_dir.join(format!("graph-{checksum}.graph")), data)?;
                    let replacement = split_dir.join("new-chain");
                    std::fs::write(&replacement, format!("{base}\n{checksum}\n"))?;
                    gix_testtools::rename(replacement, chain_path)?;
                }
            }
            Ok(())
        })?;
    let repo = gix::open_opts(path, crate::util::restricted())?;
    let mut graph = repo.revision_graph()?;
    assert!(
        graph.commit_graph().is_some(),
        "the revision walks use the split commit-graph"
    );
    assert_history_queries_match_git(&repo, &mut graph, "history.baseline")?;

    let expected = std::fs::read_to_string(repo.git_dir().join("topo.baseline"))?;
    for sorting in [Sorting::TopoOrder, Sorting::DateOrder] {
        let actual = repo
            .rev_walk([repo.rev_parse_single("future")?, repo.rev_parse_single("tip")?])
            .sorting(sorting)
            .all()?
            .map(|info| {
                info.map(|info| {
                    assert!(
                        info.is_commit_graph_backed(),
                        "the walk still reads from the commit-graph"
                    );
                    info.id.to_string()
                })
            })
            .collect::<gix::Result<Vec<_>>>()?;
        assert_eq!(
            actual,
            expected.lines().collect::<Vec<_>>(),
            "{sorting:?} yields children before parents"
        );
    }
    Ok(())
}

#[test]
fn shallow_boundaries_stop_ancestry_and_counting_like_git() -> TestResult {
    let repo = revision_query_repo("shallow")?;
    let tip_commit_id = repo.head_id()?;
    assert!(
        repo.commit_graph_if_enabled()?.is_none(),
        "shallow history must not use the pre-shallow commit-graph automatically"
    );
    assert_eq!(
        repo.rev_walk([tip_commit_id]).all()?.count(),
        2,
        "rev-walk stops at the boundary"
    );
    assert_eq!(
        repo.merge_base(tip_commit_id, repo.rev_parse_single("root")?)?,
        None,
        "merge-base must not reach the older root that is still present on disk"
    );
    let mut graph = repo.revision_graph()?;
    assert_history_queries_match_git(&repo, &mut graph, "history.baseline")?;
    Ok(())
}

#[test]
fn unrelated_shallow_boundaries_are_not_decoded() -> TestResult {
    let repo = crate::named_repo("make_unrelated_shallow_boundary.sh")?;
    let mut graph = repo.revision_graph_with_commit_graph(None)?;
    assert_history_queries_match_git(&repo, &mut graph, "history.baseline")?;
    Ok(())
}

#[test]
fn replacements_disable_automatic_commit_graphs_like_git() -> TestResult {
    let repo = crate::util::named_subrepo_opts(
        "make_revision_queries.sh",
        "replacements",
        crate::util::restricted().config_overrides(["core.useReplaceRefs=true"]),
    )?;
    let tip_commit_id: gix::ObjectId = repo.head_id()?.into();
    let root_commit_id: gix::ObjectId = repo.rev_parse_single("root")?.into();
    assert!(
        repo.objects.store_ref().replacements().next().is_some(),
        "the repository object store has active replacements"
    );
    assert!(
        repo.commit_graph_if_enabled()?.is_none(),
        "replacement topology is incompatible with the commit-graph"
    );
    assert_history_queries_match_git(&repo, &mut repo.revision_graph()?, "history.baseline")?;
    let mut repo = repo;
    repo.objects.ignore_replacements = true;
    assert!(
        repo.commit_graph_if_enabled()?.is_some(),
        "ignored replacements allow the original commit-graph"
    );
    assert!(
        repo.is_ancestor(root_commit_id, tip_commit_id)?,
        "ignored replacements retain original ancestry"
    );
    assert_eq!(
        repo.ahead_behind_counts(tip_commit_id, root_commit_id, Default::default())?,
        gix::revision::plumbing::ahead_behind_counts::Outcome { ahead: 2, behind: 0 },
        "ignored replacements retain original counts"
    );
    let mut graph = repo.revision_graph()?;
    assert_history_queries_match_git(&repo, &mut graph, "unmodified-history.baseline")?;
    Ok(())
}

fn revision_query_repo(name: &str) -> TestResult<gix::Repository> {
    Ok(crate::util::named_subrepo_opts(
        "make_revision_queries.sh",
        name,
        crate::util::restricted(),
    )?)
}

fn assert_history_queries_match_git(
    repo: &gix::Repository,
    graph: &mut gix::revision::plumbing::Graph<
        '_,
        '_,
        gix::revwalk::graph::Commit<gix::revision::plumbing::merge_base::Flags>,
    >,
    baseline: &str,
) -> TestResult {
    use gix::revision::plumbing::ahead_behind_counts::Outcome;

    let baseline = std::fs::read_to_string(repo.git_dir().join(baseline))?;
    assert!(!baseline.is_empty(), "the fixture must provide Git's query results");
    for line in baseline.lines() {
        let [tip, base, status, ahead, behind]: [&str; 5] = line
            .split_whitespace()
            .collect::<Vec<_>>()
            .try_into()
            .expect("each baseline row contains two commit IDs, ancestry status, and two counts");
        let tip_commit_id = gix::ObjectId::from_hex(tip.as_bytes())?;
        let base_commit_id = gix::ObjectId::from_hex(base.as_bytes())?;
        assert!(
            matches!(status, "0" | "1"),
            "Git must answer the ancestry query: {line}"
        );
        let expected = status == "0";
        assert_eq!(
            repo.is_ancestor(base_commit_id, tip_commit_id)?,
            expected,
            "ancestry matches Git: {line}"
        );
        assert_eq!(
            repo.is_ancestor_with_graph(base_commit_id, tip_commit_id, graph)?,
            expected,
            "reused ancestry matches Git: {line}"
        );
        let expected = Outcome {
            ahead: ahead.parse()?,
            behind: behind.parse()?,
        };
        assert_eq!(
            repo.ahead_behind_counts(tip_commit_id, base_commit_id, Default::default())?,
            expected,
            "counts match Git: {line}"
        );
        assert_eq!(
            repo.ahead_behind_counts_with_graph(tip_commit_id, base_commit_id, graph, Default::default())?,
            expected,
            "reused counts match Git: {line}"
        );
    }
    Ok(())
}

#[test]
fn date() -> TestResult {
    let repo = crate::named_repo("make_rev_parse_repo.sh")?;
    let actual = repo
        .rev_parse_single("old@{20 years ago}")
        .expect("it returns the oldest possible rev when overshooting");
    assert_eq!(actual, "be2f093f0588eaeb71e1eff7451b18c2a9b1d765");

    let actual = repo
        .rev_parse_single("old@{1732184844}")
        .expect("it finds something in the middle");
    assert_eq!(
        actual, "b29405fe9147a3a366c4048fbe295ea04de40fa6",
        "It also figures out that we don't mean an index, but a date"
    );
    Ok(())
}
