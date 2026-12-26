//! Text that is controlled by a repository must not reach the terminal with control characters in it.

use std::io;

use gitoxide_core::{
    OutputFormat, index,
    repository::{self, PathsOrPatterns},
};
use gix::bstr::BString;
use gix_testtools::TestResult;

fn repo() -> TestResult<gix::Repository> {
    let root = gix_testtools::scripted_fixture_read_only("control-characters.sh")?;
    Ok(gix::open_opts(root, gix::open::Options::isolated())?)
}

fn assert_plain_text(out: &[u8], expected: &str) {
    let out = String::from_utf8_lossy(out);
    assert!(out.contains(expected), "{expected:?} should be part of {out:?}");
    assert!(
        !out.contains(|c: char| c.is_control() && !matches!(c, '\n' | '\t')),
        "control characters should be escaped in {out:?}"
    );
}

#[test]
fn tree_entries() -> TestResult {
    for recursive in [false, true] {
        let repo = repo()?;
        let mut out = Vec::new();
        repository::tree::entries(repo, Some("HEAD~1"), recursive, false, OutputFormat::Human, &mut out)?;
        assert_plain_text(&out, r#" "ansi-\x1b[31m""#);
        assert_plain_text(&out, " ordinary\n");
    }
    Ok(())
}

#[test]
fn cat_tree() -> TestResult {
    let mut out = Vec::new();
    repository::cat(repo()?, "HEAD~1^{tree}", &mut out)?;
    assert_plain_text(&out, "\t\"ansi-\\x1b[31m\"\n");
    assert_plain_text(&out, "\tordinary\n");
    Ok(())
}

#[test]
fn log_title() -> TestResult {
    let mut out = Vec::new();
    repository::log::log(repo()?, &mut out, Vec::new(), repository::log::Options::default())?;
    assert_plain_text(&out, r#" "title-\x1b[31m""#);
    assert_plain_text(&out, " ordinary title\n");
    Ok(())
}

#[test]
fn tag_object_name() -> TestResult {
    let mut out = Vec::new();
    repository::tag::list(repo()?, &mut out, OutputFormat::Human)?;
    assert_plain_text(&out, r#"annotated [tag name: "name-\x1b[31m"]"#);
    Ok(())
}

#[test]
fn diff_tree() -> TestResult {
    let mut out = Vec::new();
    repository::diff::tree(repo()?, &mut out, "HEAD~1".into(), "HEAD".into())?;
    assert_plain_text(&out, r#"R: "ansi-\x1b[31m" -> renamed"#);
    Ok(())
}

#[test]
fn blame_source_file_name() -> TestResult {
    let mut out = Vec::new();
    repository::blame::blame_file(
        repo()?,
        "renamed".as_ref(),
        gix::blame::Options {
            rewrites: Some(gix::diff::Rewrites::default()),
            ..Default::default()
        },
        &mut out,
        None,
    )?;
    assert_plain_text(&out, r#" 1 "ansi-\x1b[31m" 1 content"#);
    Ok(())
}

#[test]
#[cfg(unix)] // On Windows, `status` rejects trees with such names.
fn status() -> TestResult {
    let mut out = Vec::new();
    repository::status::show(
        repo()?,
        Vec::new(),
        &mut out,
        io::sink(),
        gix::progress::Discard,
        repository::status::Options {
            format: repository::status::Format::Simplified,
            output_format: OutputFormat::Human,
            ignored: None,
            skip_ignored_directory_checks: false,
            submodules: None,
            thread_limit: None,
            statistics: false,
            ahead_behind: false,
            allow_write: false,
            index_worktree_renames: None,
            untracked: None,
        },
    )?;
    assert_plain_text(&out, r#" D  "kept-\x1b[31m""#);
    assert_plain_text(&out, " D  ordinary\n");
    Ok(())
}

#[test]
fn submodule_url() -> TestResult {
    let mut out = Vec::new();
    repository::submodule::list(repo()?, &mut out, OutputFormat::Human, None)?;
    assert_plain_text(&out, r#"["./url-\x1b[31m"]"#);
    Ok(())
}

#[test]
fn exclude_query() -> TestResult {
    let mut out = Vec::new();
    repository::exclude::query(
        repo()?,
        PathsOrPatterns::Paths(Box::new(std::iter::once(BString::from("pattern-\x1b[31m")))),
        &mut out,
        io::sink(),
        repository::exclude::query::Options {
            format: OutputFormat::Human,
            overrides: Vec::new(),
            show_ignore_patterns: false,
            statistics: false,
        },
    )?;
    assert_plain_text(&out, ".gitignore:1:\"pattern-\\x1b*\"\t\"pattern-\\x1b[31m\"\n");
    Ok(())
}

#[test]
fn attributes_query() -> TestResult {
    let mut out = Vec::new();
    repository::attributes::query(
        repo()?,
        PathsOrPatterns::Paths(Box::new(std::iter::once(BString::from("attribute-\x1b[31m")))),
        &mut out,
        io::sink(),
        repository::attributes::query::Options {
            format: OutputFormat::Human,
            statistics: false,
        },
    )?;
    assert_plain_text(
        &out,
        ".gitattributes:1:\"attribute-\\x1b*\"\t\"attribute-\\x1b[31m\"\t\"key=value-\\x1b[31m\"\n",
    );
    Ok(())
}

#[test]
fn checkout_error() -> TestResult {
    // `checkout_exclusive()` opens the repository again, with the configuration of the environment.
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let repo = repo()?;
    let dir = gix_testtools::tempfile::tempdir()?;
    let mut err = Vec::new();
    let result = index::checkout_exclusive(
        repo.git_dir().join("index-with-missing-object"),
        dir.path().join("checkout"),
        repo.workdir().map(ToOwned::to_owned),
        &mut err,
        gix::progress::Discard,
        &|| false,
        index::checkout_exclusive::Options {
            index: index::Options {
                object_hash: repo.object_hash(),
                format: OutputFormat::Human,
            },
            empty_files: false,
            keep_going: true,
            thread_limit: None,
        },
    );
    assert!(result.is_err(), "the object of an entry is missing");
    // The message contains the path as well.
    assert_plain_text(&err, r#""missing-\u{9b}31m": "object for checkout at "#);
    Ok(())
}

#[test]
#[cfg(unix)]
fn clean() -> TestResult {
    let root = gix_testtools::scripted_fixture_read_only("control-characters-worktree.sh")?;
    let mut out = Vec::new();
    let mut err = Vec::new();
    repository::clean(
        gix::open_opts(root, gix::open::Options::isolated())?,
        &mut out,
        &mut err,
        Vec::new(),
        repository::clean::Options {
            debug: true,
            statistics: false,
            format: OutputFormat::Human,
            execute: false,
            ignored: false,
            precious: false,
            directories: false,
            repositories: false,
            whole_ignored_directories: false,
            pathspec_matches_result: false,
        },
    )?;
    assert_plain_text(&out, r#"WOULD remove "untracked-\x1b[31m""#);
    assert_plain_text(&err, r#"DBG: skipped entry at "ignored-\x1b[31m" - show with -x"#);
    Ok(())
}
