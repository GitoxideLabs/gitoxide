use gix_object::{CommitRef, CommitRefIter, TagRef, TagRefIter, bstr::ByteSlice, commit, tag};

#[test]
fn commits_use_gits_message_boundary() -> gix_testtools::TestResult {
    let root = gix_testtools::scripted_fixture_read_only("make_object_message_boundaries.sh")?;
    let hash_kind = crate::fixture_hash_kind();
    for name in ["commit-unseparated", "commit-at-eof", "commit-separated"] {
        let data = std::fs::read(root.join(name))?;
        let expected = std::fs::read(root.join(format!("{name}.message")))?;
        let expected = expected.strip_suffix(b"\n").expect("Git appends a record terminator");

        assert_eq!(CommitRef::from_bytes(&data, hash_kind)?.message, expected, "{name}");
        let iter = CommitRefIter::from_bytes(&data, hash_kind);
        assert_eq!(iter.message()?, expected, "{name}: message lookup");
        assert_eq!(
            iter.last().transpose()?,
            Some(commit::ref_iter::Token::Message(expected.as_bstr())),
            "{name}: last token contains the same message"
        );
    }
    Ok(())
}

#[test]
fn tags_use_gits_message_boundary() -> gix_testtools::TestResult {
    let root = gix_testtools::scripted_fixture_read_only("make_object_message_boundaries.sh")?;
    let hash_kind = crate::fixture_hash_kind();
    for name in ["tag-unseparated", "tag-separated", "tag-separator-only"] {
        let data = std::fs::read(root.join(name))?;
        let expected = std::fs::read(root.join(format!("{name}.message")))?;
        let expected = expected.strip_suffix(b"\n").expect("Git appends a record terminator");

        assert_eq!(TagRef::from_bytes(&data, hash_kind)?.message, expected, "{name}");
        assert_eq!(
            TagRefIter::from_bytes(&data, hash_kind).last().transpose()?,
            Some(tag::ref_iter::Token::Body {
                message: expected.as_bstr(),
                signature: None,
            }),
            "{name}: last token contains the same message"
        );
    }
    Ok(())
}

#[test]
fn commit_encoding_after_ignored_lines_matches_git() -> gix_testtools::TestResult {
    let root = gix_testtools::scripted_fixture_read_only("make_object_message_boundaries.sh")?;
    let data = std::fs::read(root.join("commit-separated"))?;
    let expected = std::fs::read(root.join("commit-separated.encoding"))?;
    let expected = expected
        .strip_suffix(b"\n")
        .expect("Git appends a record terminator")
        .as_bstr();
    let hash_kind = crate::fixture_hash_kind();
    let commit = CommitRef::from_bytes(&data, hash_kind)?;
    assert_eq!(commit.encoding, Some(expected), "Git uses the first declared encoding");
    assert_eq!(
        commit.extra_headers.first().map(|(name, _)| *name),
        Some(b"note".as_bstr()),
        "the other named fields remain extra headers"
    );
    let mut headers = CommitRefIter::from_bytes(&data, hash_kind).skip(3);
    assert_eq!(
        headers.next().transpose()?,
        Some(commit::ref_iter::Token::Encoding(expected)),
        "the iterator recognizes the first encoding field"
    );
    assert!(
        matches!(headers.next().transpose()?, Some(commit::ref_iter::Token::ExtraHeader((name, _))) if name == b"note"),
        "the iterator continues decoding extra fields"
    );
    assert_eq!(
        headers.next().transpose()?,
        Some(commit::ref_iter::Token::ExtraHeader((
            b"encoding".as_bstr(),
            b"UTF-8".as_bstr().into()
        ))),
        "a repeated encoding field leaves the first declaration in effect"
    );
    Ok(())
}
