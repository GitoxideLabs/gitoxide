use gix::{blame::Start, bstr::BString};
use gix_testtools::TestResult;
use std::num::NonZero;

#[test]
fn automatically_ignores_formatting_commits() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only("make_blame_ignore_revs_repo.sh")?;
    let expected = std::fs::read_to_string(fixture.join("ignored"))?;
    let raw = std::fs::read_to_string(fixture.join("raw"))?;
    for name in ["worktree", "bare.git"] {
        let repo = gix::open_opts(fixture.join(name), crate::restricted())?;
        let formatted_commit_id = repo.find_reference("refs/tags/formatted")?.id().detach();
        let outcome = repo.blame_file(
            "sample.txt".into(),
            Start::Commit(formatted_commit_id),
            Default::default(),
        )?;
        assert_eq!(
            attributed_commits(&outcome),
            expected,
            "{name} attributes both lines to their original commits"
        );

        let mut contents = outcome.blob;
        contents.extend_from_slice(b"uncommitted\n");
        let edited = repo.blame_file(
            "sample.txt".into(),
            Start::Contents {
                first_suspect: formatted_commit_id,
                contents: contents.into(),
            },
            Default::default(),
        )?;
        let uncommitted_id = formatted_commit_id.kind().null();
        assert_eq!(
            attributed_commits(&edited),
            format!("{expected}{uncommitted_id}\n"),
            "buffer edits retain their own attribution"
        );
    }

    for name in ["missing", "symlink", "bare-symlink.git"] {
        if name == "symlink"
            && !fixture
                .join("symlink/.git-blame-ignore-revs")
                .symlink_metadata()?
                .is_symlink()
        {
            continue;
        }
        let repo = gix::open_opts(fixture.join(name), crate::restricted())?;
        let outcome = repo.blame_file(
            "sample.txt".into(),
            Start::Commit(repo.head_id()?.detach()),
            Default::default(),
        )?;
        assert_eq!(attributed_commits(&outcome), raw, "{name} has no default list to read");
    }
    Ok(())
}

#[test]
fn abbreviated_ignore_revs_can_be_bypassed() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only("make_blame_ignore_revs_repo.sh")?;
    let git_status = std::fs::read_to_string(fixture.join("abbreviated-status"))?;
    assert_ne!(git_status.trim(), "0", "Git rejects abbreviated object IDs in the list");
    let raw = std::fs::read_to_string(fixture.join("raw"))?;
    let repo = gix::open_opts(fixture.join("abbreviated"), crate::restricted())?;
    let head_commit_id = repo.head_id()?.detach();
    let error = repo
        .blame_file("sample.txt".into(), Start::Commit(head_commit_id), Default::default())
        .expect_err("an abbreviated ID is invalid");
    assert!(
        error.to_string().contains(".git-blame-ignore-revs"),
        "the error identifies the file: {error}"
    );

    let outcome = repo.blame_file(
        "sample.txt".into(),
        Start::Commit(head_commit_id),
        gix::repository::blame_file::Options {
            skip_ignore_revs_file: true,
            ..Default::default()
        },
    )?;
    assert_eq!(
        attributed_commits(&outcome),
        raw,
        "skipping the invalid list restores raw attribution"
    );
    Ok(())
}

fn attributed_commits(outcome: &gix::blame::Outcome) -> String {
    use std::fmt::Write;

    let mut commits = String::new();
    for entry in &outcome.entries {
        for _ in 0..entry.len.get() {
            writeln!(commits, "{}", entry.commit_id).expect("writing to a String cannot fail");
        }
    }
    commits
}

#[test]
fn simple() -> TestResult {
    let repo = crate::named_repo("make_blame_repo.sh")?;

    let commit_id = repo.head_id()?.detach();
    let outcome = repo.blame_file("simple.txt".into(), Start::Commit(commit_id), Default::default())?;

    assert_eq!(outcome.entries.len(), 4);
    assert!(
        outcome.previous_revision(&outcome.entries[0]).is_none(),
        "the root has no parent"
    );
    let previous = outcome
        .previous_revision(&outcome.entries[3])
        .expect("line four modified the file");
    assert_eq!(
        previous.commit_id, outcome.entries[2].commit_id,
        "the preceding commit contained line three"
    );
    assert_eq!(previous.path, "simple.txt", "the file kept its path");

    let edited = repo.blame_file(
        "simple.txt".into(),
        Start::Contents {
            first_suspect: commit_id,
            contents: b"line 1
line 2
line 3
new line
"
            .as_slice()
            .into(),
        },
        Default::default(),
    )?;
    assert!(edited.entries[3].commit_id.is_null(), "the replacement is uncommitted");
    assert!(
        edited.previous_revision(&edited.entries[3]).is_none(),
        "an uncommitted line has no previous revision"
    );

    Ok(())
}

#[test]
fn with_options() -> TestResult {
    let repo = crate::named_repo("make_blame_repo.sh")?;

    let options = gix::repository::blame_file::Options {
        ranges: gix::blame::BlameRanges::from_one_based_inclusive_range(1..=2)?,
        ..Default::default()
    };

    let outcome = repo.blame_file("simple.txt".into(), Start::Commit(repo.head_id()?.detach()), options)?;

    assert_eq!(outcome.entries.len(), 2);

    let entries_with_lines: Vec<_> = outcome.entries_with_lines().collect();

    assert!(matches!(
        entries_with_lines.as_slice(),
        &[
            (
                gix::blame::BlameEntry {
                    start_in_blamed_file: 0,
                    start_in_source_file: 0,
                    source_file_name: None,
                    ..
                },
                _,
            ),
            (
                gix::blame::BlameEntry {
                    start_in_blamed_file: 1,
                    start_in_source_file: 1,
                    source_file_name: None,
                    ..
                },
                _,
            )
        ]
    ));

    assert_eq!(entries_with_lines[0].0.len, NonZero::new(1).unwrap());
    assert_eq!(entries_with_lines[1].0.len, NonZero::new(1).unwrap());

    assert_eq!(entries_with_lines[0].1, vec![BString::new("line 1\n".into())]);
    assert_eq!(entries_with_lines[1].1, vec![BString::new("line 2\n".into())]);

    Ok(())
}
