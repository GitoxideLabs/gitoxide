use std::fs;

use bstr::{BString, ByteSlice};
use gix_object::{
    CommitRef, CommitRefIter, TagRef, TagRefIter, commit::ref_iter::Token as CommitToken,
    tag::ref_iter::Token as TagToken,
};

#[test]
fn header_block_without_empty_line_is_read_like_git_does() -> gix_testtools::TestResult {
    let root = gix_testtools::scripted_fixture_read_only("make_header_block_objects.sh")?;
    let hash_kind = crate::fixture_hash_kind();
    for case in fs::read_dir(root.join("commits"))? {
        let case = case?;
        let name = case.file_name();
        let data = fs::read(case.path().join("commit"))?;
        let expected = fs::read(case.path().join("message"))?;
        // `git for-each-ref --format` ends every entry with a newline.
        let expected_message = expected.strip_suffix(b"\n").unwrap_or(&expected);
        let expected_extra_headers: Vec<(&[u8], &[u8])> = match name.to_string_lossy().as_ref() {
            "continuation_indented_with_a_tab" => vec![(b"gpgsig", b"-----BEGIN PGP SIGNATURE-----")],
            "header_field_after_skipped_line" => vec![(b"last", b"value")],
            "extra_header_at_end" => vec![(b"custom", b"value")],
            _ => vec![],
        };

        let commit = CommitRef::from_bytes(&data, hash_kind)?;
        assert_eq!(
            commit.message,
            expected_message.as_bstr(),
            "{name:?}: CommitRef::message agrees with Git's %(contents)"
        );
        assert_eq!(
            commit.tree(),
            gix_hash::ObjectId::empty_tree(hash_kind),
            "{name:?}: the tree is decoded"
        );
        assert_eq!(
            commit
                .extra_headers
                .iter()
                .map(|(name, value)| (name.as_bytes(), value.as_bytes()))
                .collect::<Vec<_>>(),
            expected_extra_headers,
            "{name:?}: header fields stay, lines that are none don't become ones"
        );

        let mut iter = CommitRefIter::from_bytes(&data, hash_kind);
        assert_eq!(
            iter.tree_id()?,
            gix_hash::ObjectId::empty_tree(hash_kind),
            "{name:?}: the iterator decodes the tree"
        );
        let messages = iter
            .collect::<std::result::Result<Vec<_>, _>>()?
            .into_iter()
            .filter_map(|token| match token {
                CommitToken::Message(message) => Some(message),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            messages,
            vec![expected_message.as_bstr()],
            "{name:?}: the iterator decodes every token and yields exactly one message, Git's %(contents), even when it is empty"
        );
        assert_eq!(
            CommitRefIter::from_bytes(&data, hash_kind).message()?,
            expected_message.as_bstr(),
            "{name:?}: CommitRefIter::message agrees with Git's %(contents)"
        );
    }
    for case in fs::read_dir(root.join("tags"))? {
        let case = case?;
        let name = case.file_name();
        let data = fs::read(case.path().join("tag"))?;
        let expected = fs::read(case.path().join("message"))?;
        // `git for-each-ref --format` ends every entry with a newline.
        let expected_message = expected.strip_suffix(b"\n").unwrap_or(&expected);

        let tag = TagRef::from_bytes(&data, hash_kind)?;
        assert_eq!(
            tag.message,
            expected_message.as_bstr(),
            "{name:?}: TagRef::message agrees with Git's %(contents)"
        );
        assert_eq!(
            tag.name,
            name.as_encoded_bytes().as_bstr(),
            "{name:?}: the tag is named after its case"
        );
        assert_eq!(
            tag.tagger()?.expect("a tagger").email,
            b"t@example.com".as_bstr(),
            "{name:?}: the first tagger is the one Git uses"
        );

        let messages = TagRefIter::from_bytes(&data, hash_kind)
            .collect::<std::result::Result<Vec<_>, _>>()?
            .into_iter()
            .filter_map(|token| match token {
                TagToken::Body { message, .. } => Some(message),
                _ => None,
            })
            .collect::<Vec<_>>();
        // `TagRefIter` yields tokens only while data is left, so a tag that ends with its last header has no `Body`
        // token; `TagRef` above still reports an empty message for it, as Git does.
        let expected_messages = if name.to_string_lossy() == "ends_with_headers" {
            vec![]
        } else {
            vec![expected_message.as_bstr()]
        };
        assert_eq!(
            messages, expected_messages,
            "{name:?}: TagRefIter decodes every token and agrees with Git's %(contents)"
        );
        assert_eq!(
            TagRefIter::from_bytes(&data, hash_kind)
                .tagger()?
                .expect("a tagger")
                .email,
            b"t@example.com".as_bstr(),
            "{name:?}: the iterator uses the first tagger as well"
        );
    }
    Ok(())
}

#[test]
fn skipped_header_lines_stay_in_the_signed_payload() -> gix_testtools::TestResult {
    let mut data = b"tree 4b825dc642cb6eb9a060e54bf8d69288fbee4904\n\
author A <a@example.com> 1 +0000\n\
committer C <c@example.com> 1 +0000\n"
        .to_vec();
    data.extend_from_slice(b"stray\n");
    let signature_start = data.len();
    data.extend_from_slice(b"gpgsig -----BEGIN SSH SIGNATURE-----\n abcd\n -----END SSH SIGNATURE-----\n");
    let signature_end = data.len();
    data.extend_from_slice(b"\nmessage\n");

    let (signature, signed) =
        CommitRefIter::signature(&data, gix_hash::Kind::Sha1)?.expect("the gpgsig header is found");
    assert_eq!(
        signature,
        b"-----BEGIN SSH SIGNATURE-----\nabcd\n-----END SSH SIGNATURE-----\n".as_bstr(),
        "the signature value excludes the field name and unfolds continuation lines"
    );
    let mut expected = data[..signature_start].to_vec();
    expected.extend_from_slice(&data[signature_end..]);
    assert_eq!(
        signed.to_bstring(),
        BString::from(expected),
        "only the gpgsig header itself is excluded, as in Git's parse_buffer_signed_by_header(): the skipped line stays in the payload"
    );
    Ok(())
}

#[test]
fn many_skipped_header_lines_do_not_recurse_per_line() -> gix_testtools::TestResult {
    let mut data = b"tree 4b825dc642cb6eb9a060e54bf8d69288fbee4904\n\
author A <a@example.com> 1 +0000\n\
committer C <c@example.com> 1 +0000\n"
        .to_vec();
    for _ in 0..50_000 {
        data.extend_from_slice(b"stray\n");
    }
    const GPGSIG: &[u8] = b"gpgsig -----BEGIN SSH SIGNATURE-----\n abcd\n -----END SSH SIGNATURE-----\n";
    data.extend_from_slice(GPGSIG);
    data.extend_from_slice(b"\nmessage\n");

    let tokens = CommitRefIter::from_bytes(&data, gix_hash::Kind::Sha1).collect::<std::result::Result<Vec<_>, _>>()?;
    assert_eq!(
        tokens.len(),
        5,
        "tree, author, committer, the extra header and the message"
    );
    assert_eq!(
        tokens
            .iter()
            .filter(|token| matches!(token, CommitToken::ExtraHeader(_)))
            .count(),
        1,
        "the skipped lines yield no tokens, leaving only the gpgsig header after them"
    );
    assert_eq!(
        CommitRefIter::from_bytes(&data, gix_hash::Kind::Sha1).message()?,
        b"message\n".as_bstr(),
        "the message fast path consumes the same object"
    );
    let (_, signed) = CommitRefIter::signature(&data, gix_hash::Kind::Sha1)?.expect("gpgsig present");
    assert_eq!(
        signed.to_bstring().len(),
        data.len() - GPGSIG.len(),
        "the signed payload excludes the signature header but none of the skipped lines"
    );
    Ok(())
}

#[test]
fn a_parsing_error_ends_the_iterator() {
    let header = b"tree 4b825dc642cb6eb9a060e54bf8d69288fbee4904\n\
author A <a@example.com> 1 +0000\n\
committer C <c@example.com> 1 +0000\n";
    for suffix in [b"encoding UTF-8".as_slice(), b"custom value".as_slice()] {
        let mut data = header.to_vec();
        data.extend_from_slice(suffix);
        let mut failures = 0;
        for token in CommitRefIter::from_bytes(&data, gix_hash::Kind::Sha1) {
            if token.is_err() {
                assert_eq!(failures, 0, "{suffix:?}: only the error itself is reported");
                failures += 1;
            } else {
                assert_eq!(failures, 0, "{suffix:?}: no token may follow the parsing error");
            }
        }
        assert_eq!(failures, 1, "{suffix:?}: the object is rejected");
        assert!(
            matches!(
                CommitRefIter::from_bytes(&data, gix_hash::Kind::Sha1).last(),
                Some(Err(_))
            ),
            "{suffix:?}: the error is the last item, no empty message follows it"
        );
    }
}
