use gitoxide_core::repository::clean::{FindRepository, Options};
use gix_testtools::TestResult;

#[test]
fn default_cleanup_keeps_untracked_directories_outside_its_scope() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let fixture = gix_testtools::scripted_fixture_read_only("clean.sh")?;
    for (cwd, baseline) in [
        ("", "clean"),
        ("tracked", "clean-tracked"),
        ("untracked", "clean-untracked"),
    ] {
        let _cwd = gix_testtools::set_current_dir(fixture.join(cwd))?;
        let repo = gix::open_opts(&fixture, gix::open::Options::isolated())?;
        let mut out = Vec::new();
        gitoxide_core::repository::clean(
            repo,
            &mut out,
            &mut Vec::new(),
            Vec::new(),
            Options {
                debug: false,
                format: gitoxide_core::OutputFormat::Human,
                execute: false,
                ignored: false,
                precious: false,
                directories: false,
                repositories: false,
                pathspec_matches_result: false,
                skip_hidden_repositories: None,
                find_untracked_repositories: FindRepository::NonBare,
            },
        )?;
        let actual = String::from_utf8(out)?;
        let actual: Vec<_> = actual
            .lines()
            .map(|line| line.trim_end().replacen("WOULD remove", "Would remove", 1))
            .collect();
        let expected = std::fs::read_to_string(fixture.join(".git").join(baseline))?;
        assert_eq!(
            actual,
            expected.lines().collect::<Vec<_>>(),
            "ordinary cleanup matches Git with neither -d nor pathspecs from {cwd:?}"
        );
    }
    Ok(())
}
