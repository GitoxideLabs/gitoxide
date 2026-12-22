use gitoxide_core::{OutputFormat, repository::config};
use gix_testtools::TestResult;

#[test]
fn show_keeps_keys_and_include_comments_on_separate_lines() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only("config-show-includes.sh")?;
    let mut permissions = gix::open::Permissions::isolated();
    permissions.config.includes = true;
    let repo = gix::open_opts(
        fixture.as_path(),
        gix::open::Options::isolated().permissions(permissions),
    )?;
    let mut out = Vec::new();
    config::show(repo, Vec::new(), Vec::new(), OutputFormat::Human, &mut out)?;
    let output = String::from_utf8(out)?;
    assert!(
        output.lines().any(|line| line == "# Included comment"),
        "the included comment has its own line"
    );
    let parsed: gix::config::File = output.parse()?;
    for (key, file) in [("include.path", "expected-path"), ("include.marker", "expected-marker")] {
        assert_eq!(
            parsed.raw_value(key)?,
            std::fs::read_to_string(fixture.join(file))?.trim_end(),
            "config show output retains {key}"
        );
    }
    Ok(())
}
