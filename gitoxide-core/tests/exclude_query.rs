use gix::bstr::BString;
use gix_testtools::{TestResult, scripted_fixture_read_only};

use gitoxide_core::OutputFormat;
use gitoxide_core::repository::{PathsOrPatterns, exclude};

/// Query the fixture repository the way `gix exclude query` does, returning its output
/// along with whether at least one path was excluded, which the CLI turns into its
/// exit status.
fn query(repo: &gix::Repository, paths: &[&str]) -> gix::Result<(String, bool)> {
    let mut out = Vec::new();
    let any_match = exclude::query(
        repo.clone(),
        PathsOrPatterns::Patterns(paths.iter().map(|path| BString::from(*path)).collect()),
        &mut out,
        Vec::new(),
        exclude::query::Options {
            format: OutputFormat::Human,
            show_ignore_patterns: false,
            overrides: Vec::new(),
            statistics: false,
        },
    )?;
    Ok((
        String::from_utf8(out).expect("printed paths and patterns are valid UTF-8"),
        any_match,
    ))
}

/// The fixture script recorded `git check-ignore -v` for each scenario with
/// `core.quotePath=false` so non-ASCII paths stay unquoted, which is the form
/// `gix exclude query` prints them in. It left the byte-exact stdout in
/// `check-ignore-<scenario>.baseline` and the exit status - 1 means nothing
/// matched - in `check-ignore-<scenario>.status` next to the repository.
fn recorded_baseline(fixture: &std::path::Path, scenario: &str) -> TestResult<(String, i32)> {
    let stdout = std::fs::read_to_string(fixture.join(format!("check-ignore-{scenario}.baseline")))?;
    let status = std::fs::read_to_string(fixture.join(format!("check-ignore-{scenario}.status")))?;
    Ok((
        stdout,
        status
            .trim()
            .parse()
            .expect("the fixture records a valid git exit status"),
    ))
}

fn open_fixture_repo(fixture: &std::path::Path) -> gix::Result<gix::Repository> {
    gix::open_opts(fixture.join("repo"), gix::open::Options::isolated())
}

/// `git check-ignore` prints exclude sources relative to its working directory, while the
/// `gix` API hands out the absolute location the repository was opened with. Remove that
/// location, assembled with native separators so the comparison also works on Windows.
fn without_absolute_source(actual: String, repo_dir: &std::path::Path) -> String {
    let prefix = format!(
        "{}{}",
        repo_dir
            .canonicalize()
            .expect("fixture repositories always exist")
            .display(),
        std::path::MAIN_SEPARATOR
    );
    actual.replace(&prefix, "")
}

#[test]
fn matching_paths_are_reported_exactly_like_git_check_ignore() -> TestResult {
    let fixture = scripted_fixture_read_only("exclude_query.sh")?;
    let repo = open_fixture_repo(&fixture).expect("fixture repositories always open");

    let paths = [
        "ignored.txt",
        "untracked.txt",
        "tracked.txt",
        "ünïcode-dir/ünï file name.txt",
    ];
    let (expected, git_status) = recorded_baseline(&fixture, "mixed")?;
    assert_eq!(git_status, 0, "git reports the ignored path and exits successfully");
    let (actual, any_match) = query(&repo, &paths)?;
    assert_eq!(
        without_absolute_source(actual, &fixture.join("repo")),
        expected,
        "`gix exclude query` output must match the recorded `git check-ignore -v` bytes, \
        with sources spelled like Git's"
    );
    assert!(any_match, "an excluded path means the command exits with 0");
    Ok(())
}

#[test]
fn without_a_match_nothing_is_printed_and_the_exit_status_is_one() -> TestResult {
    let fixture = scripted_fixture_read_only("exclude_query.sh")?;
    let repo = open_fixture_repo(&fixture).expect("fixture repositories always open");

    let paths = ["untracked.txt", "ünïcode-dir/ünï file name.txt"];
    let (expected, git_status) = recorded_baseline(&fixture, "no-match")?;
    assert_eq!(git_status, 1, "git signals 'nothing excluded' with exit status 1");
    assert!(
        expected.is_empty(),
        "git prints nothing for non-matching paths unless `--non-matching` is given"
    );
    let (actual, any_match) = query(&repo, &paths)?;
    assert!(
        actual.is_empty(),
        "paths without a matching pattern must not be printed, like `git check-ignore`"
    );
    assert!(
        !any_match,
        "no excluded path must be reported so the CLI can exit with status 1"
    );
    Ok(())
}

#[test]
fn non_ascii_paths_are_reported_exactly_like_git_check_ignore() -> TestResult {
    let fixture = scripted_fixture_read_only("exclude_query.sh")?;
    let repo = open_fixture_repo(&fixture).expect("fixture repositories always open");

    let paths = ["ünïcode-dir/ünï file name.txt", "ünïcode-dir/debug.log"];
    let (expected, git_status) = recorded_baseline(&fixture, "non-ascii")?;
    assert_eq!(git_status, 0, "the ignored non-ASCII path makes git exit successfully");
    let (actual, any_match) = query(&repo, &paths)?;
    assert_eq!(
        without_absolute_source(actual, &fixture.join("repo")),
        expected,
        "non-ASCII paths must match the recorded `git check-ignore -v` bytes, \
        with sources spelled like Git's"
    );
    assert!(any_match, "the excluded non-ASCII path means the command exits with 0");
    Ok(())
}
