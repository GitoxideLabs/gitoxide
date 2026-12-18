#![cfg(feature = "serde")]

use gitoxide_core::repository::index::{entries, entries::Options};

#[test]
fn json_separates_emitted_index_entries() -> gix_testtools::TestResult {
    let root = gix_testtools::scripted_fixture_read_only("index-entries-json.sh")?;
    for (specs, expected) in [
        (&["first", "other"][..], &["first"][..]),
        (&[][..], &["first", "later"][..]),
        (&["other"][..], &[][..]),
    ] {
        let repo = gix::open_opts(&root, gix::open::Options::isolated())?;
        let mut out = Vec::new();
        entries(
            repo,
            specs.iter().map(|spec| (*spec).into()).collect(),
            &mut out,
            std::io::sink(),
            Options {
                format: gitoxide_core::OutputFormat::Json,
                attributes: None,
                statistics: false,
                simple: true,
                recurse_submodules: false,
            },
        )?;
        let entries: Vec<serde_json::Value> = serde_json::from_slice(&out)?;
        let paths: Vec<_> = entries.iter().map(|entry| entry["path"].as_str()).collect();
        assert!(
            paths.into_iter().eq(expected.iter().copied().map(Some)),
            "JSON includes exactly the paths for {specs:?}"
        );
    }
    Ok(())
}
