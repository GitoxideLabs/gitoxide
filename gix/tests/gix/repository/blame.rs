use gix::bstr::BString;
use gix_testtools::TestResult;
use std::num::NonZero;

#[test]
fn simple() -> TestResult {
    let repo = crate::named_repo("make_blame_repo.sh")?;

    let suspect = repo.head_id()?;
    let outcome = repo.blame_file("simple.txt".into(), suspect, Default::default())?;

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

    Ok(())
}

#[test]
fn with_options() -> TestResult {
    let repo = crate::named_repo("make_blame_repo.sh")?;

    let options = gix::repository::blame_file::Options {
        ranges: gix::blame::BlameRanges::from_one_based_inclusive_range(1..=2)?,
        ..Default::default()
    };

    let suspect = repo.head_id()?;
    let outcome = repo.blame_file("simple.txt".into(), suspect, options)?;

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
