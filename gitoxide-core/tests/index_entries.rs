use gitoxide_core::repository::index::{entries, entries::Options};

#[test]
fn directory_pathspecs_match_gitlinks() -> gix_testtools::TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let root = gix_testtools::scripted_fixture_read_only("index-entries.sh")?;
    for (cwd, specs, baseline) in [
        ("", &["module/", "regular/"][..], "expected"),
        ("", &[":(top)module/"][..], "expected-top"),
        ("", &[":(top)module//"][..], "expected-top-extra-slash"),
        ("", &["mo*/"][..], "expected-wildcard"),
        ("", &[":(exclude)mo*/"][..], "expected-exclusion"),
        ("", &[":(attr:tagged)module"][..], "expected-attributes"),
        ("module", &["./"][..], "expected-prefix"),
        ("module", &[":(icase)./"][..], "expected-icase-prefix"),
    ] {
        let _cwd = gix_testtools::set_current_dir(root.join(cwd))?;
        let repo = gix::open_opts(&root, gix::open::Options::isolated())?;
        let mut actual = Vec::new();
        entries(
            repo,
            specs.iter().map(|spec| (*spec).into()).collect(),
            &mut actual,
            std::io::sink(),
            Options {
                format: gitoxide_core::OutputFormat::Human,
                attributes: None,
                statistics: false,
                simple: true,
                recurse_submodules: false,
            },
        )?;
        let expected = std::fs::read(root.join(".git").join(baseline))?;
        assert_eq!(actual, expected, "index listing for {specs:?} agrees with Git");
    }
    Ok(())
}
