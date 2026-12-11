use super::{parse_commit_names, sorting_variants};
use crate::util::{CORRECTED_DATE_GRAPHS, assert_commit_graph_metadata, corrected_dates_fixture, odb_at};
use gix_commitgraph::Graph;
use gix_traverse::commit::{Info, Simple};

#[test]
fn direct_walks_report_graph_metadata_without_changing_order() -> gix_testtools::TestResult {
    let dir = corrected_dates_fixture()?;
    let odb = odb_at(dir.join(".git/objects"))?;
    let commits = parse_commit_names(&dir)?;
    let tips = [commits["uncached"]];
    let ids_and_times = |info: &Info| (info.id, info.commit_time);
    for sorting in sorting_variants() {
        let without_graph = Simple::new(tips, &odb)
            .sorting(sorting)?
            .collect::<gix_error::Result<Vec<_>>>()?;
        for info in &without_graph {
            assert_commit_graph_metadata(info, None, "without a commit-graph")?;
        }
        let expected = without_graph.iter().map(ids_and_times).collect::<Vec<_>>();
        for (name, _) in CORRECTED_DATE_GRAPHS {
            let graph = Graph::from_info_dir(&dir.join(name), gix_testtools::object_hash())?;
            let actual = Simple::new(tips, &odb)
                .sorting(sorting)?
                .with_commit_graph(Some(&graph))
                .collect::<gix_error::Result<Vec<_>>>()?;
            let context = format!("{name}, {sorting:?}");
            assert_eq!(
                actual.iter().map(ids_and_times).collect::<Vec<_>>(),
                expected,
                "{context}: neither yield order nor committer timestamps depend on the generation measure"
            );
            for info in &actual {
                assert_commit_graph_metadata(info, Some(&graph), &context)?;
            }
        }
    }
    Ok(())
}

#[test]
fn corrupt_corrected_dates_are_errors() -> gix_testtools::TestResult {
    let dir = corrected_dates_fixture()?;
    let odb = odb_at(dir.join(".git/objects"))?;
    let commits = parse_commit_names(&dir)?;
    let graph = Graph::from_info_dir(&dir.join("corrupt"), gix_testtools::object_hash())?;
    for tip in ["top", "m0"] {
        for sorting in sorting_variants() {
            let err = Simple::new([commits[tip]], &odb)
                .sorting(sorting)?
                .with_commit_graph(Some(&graph))
                .next()
                .expect("the tip produces a traversal result")
                .expect_err("an unusable corrected date must not fall back or yield incomplete metadata");
            assert!(
                err.is_corrupted(),
                "{tip}, {sorting:?}: an invalid date is corruption: {err}"
            );
        }
    }
    Ok(())
}
