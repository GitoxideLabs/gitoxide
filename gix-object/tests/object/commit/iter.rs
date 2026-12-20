use gix_object::{CommitRefIter, bstr::ByteSlice, commit::ref_iter::Token};

use crate::{
    commit::{LONG_MESSAGE, MERGE_TAG, SIGNATURE},
    fixture_name, hex_to_id, linus_signature, signature,
};

#[test]
fn newline_right_after_signature_multiline_header() -> gix_testtools::TestResult {
    let data = fixture_name("commit", "signed-whitespace.txt");
    let tokens = CommitRefIter::from_bytes(&data, gix_hash::Kind::Sha1).collect::<std::result::Result<Vec<_>, _>>()?;
    assert_eq!(tokens.len(), 7, "mainly a parsing exercise");
    match tokens.last().expect("there are tokens") {
        Token::Message(msg) => {
            assert!(msg.starts_with(b"Rollup"));
        }
        _ => unreachable!(),
    }
    Ok(())
}

#[test]
fn signed_with_encoding() -> gix_testtools::TestResult {
    let input = fixture_name("commit", "signed-with-encoding.txt");
    let iter = CommitRefIter::from_bytes(&input, gix_hash::Kind::Sha1);
    assert_eq!(
        iter.collect::<std::result::Result<Vec<_>, _>>()?,
        vec![
            Token::Tree {
                id: hex_to_id("1973afa74d87b2bb73fa884aaaa8752aec43ea88")
            },
            Token::Parent {
                id: hex_to_id("79c51cc86923e2b8ca0ee5c4eb75e48027133f9a")
            },
            Token::Author {
                signature: signature("1592448995 +0800")
            },
            Token::Committer {
                signature: signature("1592449083 +0800")
            },
            Token::Encoding(b"ISO-8859-1".as_bstr()),
            Token::ExtraHeader((b"gpgsig".as_bstr(), SIGNATURE.as_bytes().as_bstr().into())),
            Token::Message(b"encoding & sig".as_bstr()),
        ]
    );

    assert_eq!(iter.author().ok(), Some(signature("1592448995 +0800")));
    assert_eq!(iter.committer().ok(), Some(signature("1592449083 +0800")));
    Ok(())
}

#[test]
fn whitespace() -> gix_testtools::TestResult {
    assert_eq!(
        CommitRefIter::from_bytes(&fixture_name("commit", "whitespace.txt"), gix_hash::Kind::Sha1)
            .collect::<std::result::Result<Vec<_>, _>>()?,
        vec![
            Token::Tree {
                id: hex_to_id("9bed6275068a0575243ba8409253e61af81ab2ff")
            },
            Token::Parent {
                id: hex_to_id("26b4df046d1776c123ac69d918f5aec247b58cc6")
            },
            Token::Author {
                signature: signature("1592448450 +0800")
            },
            Token::Committer {
                signature: signature("1592448450 +0800")
            },
            Token::Message(b" nl".as_bstr())
        ]
    );
    Ok(())
}

#[test]
fn unsigned() -> gix_testtools::TestResult {
    assert_eq!(
        CommitRefIter::from_bytes(&fixture_name("commit", "unsigned.txt"), gix_hash::Kind::Sha1)
            .collect::<std::result::Result<Vec<_>, _>>()?,
        vec![
            Token::Tree {
                id: hex_to_id("1b2dfb4ac5e42080b682fc676e9738c94ce6d54d")
            },
            Token::Author {
                signature: signature("1592437401 +0800")
            },
            Token::Committer {
                signature: signature("1592437401 +0800")
            },
            Token::Message(b"without sig".as_bstr())
        ]
    );
    Ok(())
}

#[test]
fn signed_singleline() -> gix_testtools::TestResult {
    assert_eq!(
        CommitRefIter::from_bytes(&fixture_name("commit", "signed-singleline.txt"), gix_hash::Kind::Sha1)
            .collect::<std::result::Result<Vec<_>, _>>()?,
        vec![
            Token::Tree {
                id: hex_to_id("00fc39317701176e326974ce44f5bd545a32ec0b")
            },
            Token::Parent {
                id: hex_to_id("09d8d3a12e161a7f6afb522dbe8900a9c09bce06")
            },
            Token::Author {
                signature: signature("1592391367 +0800")
            },
            Token::Committer {
                signature: signature("1592391367 +0800")
            },
            Token::ExtraHeader((b"gpgsig".as_bstr(), b"magic:signature".as_bstr().into())),
            Token::Message(b"update tasks\n".as_bstr()),
        ]
    );
    assert_eq!(
        CommitRefIter::from_bytes(&fixture_name("commit", "signed-singleline.txt"), gix_hash::Kind::Sha1)
            .parent_ids()
            .collect::<Vec<_>>(),
        vec!["09d8d3a12e161a7f6afb522dbe8900a9c09bce06"]
    );
    Ok(())
}

#[test]
fn error_handling() -> gix_testtools::TestResult {
    let data = fixture_name("commit", "unsigned.txt");
    let iter = CommitRefIter::from_bytes(&data[..data.len() / 2], gix_hash::Kind::Sha1);
    let tokens = iter.collect::<Vec<_>>();
    assert!(
        tokens.last().expect("at least the errored token").is_err(),
        "errors are propagated and none is returned from that point on"
    );
    Ok(())
}

#[test]
fn message_preserves_extra_header_validation() -> gix_testtools::TestResult {
    let data = fixture_name("commit", "signed-singleline.txt");
    let header_start = data.find(b"gpgsig ").expect("the fixture contains a signature");
    let with_headers = |suffix: &[u8]| {
        let mut input = data[..header_start].to_vec();
        input.extend_from_slice(suffix);
        input
    };
    let unterminated = b"gpgsig first line
 unterminated";

    // A line that is no header field is still part of the header block, even right after a continuation line: Git skips
    // every such line, `git hash-object` writes the object with its fsck checks turned on, and `git fsck --strict` has
    // nothing to say about it. Token parsing and `message()` agree on that.
    let input = with_headers(
        b"gpgsig first line
 continuation
missing-separator

message
",
    );
    let mut messages = Vec::new();
    for token in CommitRefIter::from_bytes(&input, gix_hash::Kind::Sha1) {
        if let Token::Message(message) = token? {
            messages.push(message);
        }
    }
    assert_eq!(
        messages,
        vec![b"message\n".as_bstr()],
        "token parsing skips a line that is no header field and yields the message"
    );
    assert_eq!(
        CommitRefIter::from_bytes(&input, gix_hash::Kind::Sha1).message()?,
        b"message\n".as_bstr(),
        "message lookup agrees with token parsing"
    );

    let input = with_headers(unterminated);
    let iter = CommitRefIter::from_bytes(&input, gix_hash::Kind::Sha1);
    let mut tokens = iter;
    let token_error = tokens
        .find_map(std::result::Result::err)
        .expect("token parsing rejects the truncated header");
    let message_error = iter.message().expect_err("message lookup rejects the truncated header");
    assert!(message_error.is_validation(), "malformed headers are validation errors");
    assert_eq!(
        message_error.to_string(),
        token_error.to_string(),
        "both paths report the same error"
    );

    let input = with_headers(unterminated);
    let mut iter = CommitRefIter::from_bytes(&input, gix_hash::Kind::Sha1).skip(4);
    assert_eq!(
        iter.next().expect("a token preceding the malformed continuation")?,
        Token::ExtraHeader((b"gpgsig".as_bstr(), b"first line".as_bstr().into())),
        "an unterminated continuation leaves the first line as a single-line token"
    );
    assert!(
        iter.next().expect("a result for the continuation").is_err(),
        "the unterminated line is rejected on the next iteration"
    );

    let data = with_headers(
        b"gpgsig first line
 continuation
",
    );
    assert!(
        CommitRefIter::from_bytes(&data, gix_hash::Kind::Sha1)
            .message()?
            .is_empty(),
        "ending at a complete header preserves the empty-message result"
    );
    Ok(())
}

#[test]
fn mergetag() -> gix_testtools::TestResult {
    let input = fixture_name("commit", "mergetag.txt");
    let iter = CommitRefIter::from_bytes(&input, gix_hash::Kind::Sha1);
    assert_eq!(
        iter.collect::<std::result::Result<Vec<_>, _>>()?,
        vec![
            Token::Tree {
                id: hex_to_id("1c61918031bf2c7fab9e17dde3c52a6a9884fcb5")
            },
            Token::Parent {
                id: hex_to_id("44ebe016df3aad96e3be8f95ec52397728dd7701")
            },
            Token::Parent {
                id: hex_to_id("8d485da0ddee79d0e6713405694253d401e41b93")
            },
            Token::Author {
                signature: linus_signature("1591996221 -0700")
            },
            Token::Committer {
                signature: linus_signature("1591996221 -0700")
            },
            Token::ExtraHeader((b"mergetag".as_bstr(), MERGE_TAG.as_bytes().as_bstr().into())),
            Token::Message(LONG_MESSAGE.into()),
        ]
    );
    assert_eq!(
        iter.parent_ids().collect::<Vec<_>>(),
        vec![
            "44ebe016df3aad96e3be8f95ec52397728dd7701",
            "8d485da0ddee79d0e6713405694253d401e41b93"
        ]
    );
    assert_eq!(iter.message().ok(), Some(LONG_MESSAGE.into()));
    Ok(())
}

mod method {
    use gix_object::CommitRefIter;

    use crate::{fixture_name, hex_to_id, signature};

    #[test]
    fn tree_id() -> gix_testtools::TestResult {
        let input = fixture_name("commit", "unsigned.txt");
        let iter = CommitRefIter::from_bytes(&input, gix_hash::Kind::Sha1);
        assert_eq!(
            iter.clone().tree_id().ok(),
            Some(hex_to_id("1b2dfb4ac5e42080b682fc676e9738c94ce6d54d"))
        );
        assert_eq!(
            iter.signatures().collect::<Vec<_>>(),
            vec![signature("1592437401 +0800"), signature("1592437401 +0800")]
        );
        assert_eq!(iter.parent_ids().count(), 0);
        Ok(())
    }

    #[test]
    fn signatures() -> gix_testtools::TestResult {
        let input = fixture_name("commit", "unsigned.txt");
        let iter = CommitRefIter::from_bytes(&input, gix_hash::Kind::Sha1);
        assert_eq!(
            iter.signatures().collect::<Vec<_>>(),
            vec![signature("1592437401 +0800"), signature("1592437401 +0800")]
        );
        assert_eq!(iter.author().ok(), Some(signature("1592437401 +0800")));
        assert_eq!(iter.committer().ok(), Some(signature("1592437401 +0800")));
        assert_eq!(
            iter.author().ok(),
            Some(signature("1592437401 +0800")),
            "it's not consuming"
        );
        Ok(())
    }

    mod signature {
        use crate::Result;
        use bstr::{BStr, BString, ByteSlice};
        use gix_object::CommitRefIter;

        use crate::{
            commit::{OTHER_SIGNATURE, SIGNATURE},
            fixture_name,
        };

        fn validate<'a>(
            fixture: &str,
            expected_signature: impl Into<&'a BStr>,
            signature_lines: std::ops::RangeInclusive<usize>,
        ) -> Result {
            let expected_signature = expected_signature.into();
            let fixture_data = fixture_name("commit", fixture);

            let (actual_signature, actual_signed_data) =
                CommitRefIter::signature(&fixture_data, gix_hash::Kind::Sha1)?.expect("sig present");
            let expected_signed_data: BString = fixture_data
                .lines_with_terminator()
                .enumerate()
                .filter_map(|(i, line)| (!signature_lines.contains(&i)).then_some(line))
                .collect();

            assert_eq!(actual_signed_data.to_bstring(), expected_signed_data);
            assert_eq!(actual_signature, expected_signature);

            Ok(())
        }

        #[test]
        fn single_line() -> gix_testtools::TestResult {
            Ok(validate("signed-singleline.txt", b"magic:signature", 4..=4)?)
        }

        #[test]
        fn signed() -> gix_testtools::TestResult {
            Ok(validate("signed.txt", b"-----BEGIN PGP SIGNATURE-----\n\niQEzBAABCAAdFiEEdjYp/sh4j8NRKLX27gKdHl60AwAFAl7p9tgACgkQ7gKdHl60\nAwBpegf+KQciv9AOIN7+yPmowecGxBnSfpKWTDzFxnyGR8dq63SpWT8WEKG5mf3a\nG6iUqpsDWaMHlzihaMKRvgRpZxFRbjnNPFBj6F4RRqfE+5R7k6DRSLUV5PqnsdSH\nuccfIDWi1imhsm7AaP5trwl1t+83U2JhHqPcPVFLMODYwWeO6NLR/JCzGSTQRa8t\nRgaVMKI19O/fge5OT5Ua8D47VKEhsJX0LfmkP5RfZQ8JJvNd40TupqKRdlv0sAzP\nya7NXkSHXCavHNR6kA+KpWxn900UoGK8/IDlwU6MeOkpPVawb3NFMqnc7KJDaC2p\nSMzpuEG8LTrCx2YSpHNLqHyzvQ1CZA==\n=5ITV\n-----END PGP SIGNATURE-----\n", 4..=14)?)
        }

        #[test]
        fn with_encoding() -> gix_testtools::TestResult {
            Ok(validate("signed-with-encoding.txt", SIGNATURE, 5..=15)?)
        }

        #[test]
        fn msg_footer() -> gix_testtools::TestResult {
            Ok(validate("message-with-footer.txt", b"-----BEGIN PGP SIGNATURE-----\n\niHUEABYIAB0WIQSuZwcGWSQItmusNgR5URpSUCnwXQUCYT7xpAAKCRB5URpSUCnw\nXWB3AP9q323HlxnI8MyqszNOeYDwa7Y3yEZaUM2y/IRjz+z4YQEAq0yr1Syt3mrK\nOSFCqL2vDm3uStP+vF31f6FnzayhNg0=\n=Mhpp\n-----END PGP SIGNATURE-----\n", 4..=10)?)
        }

        #[test]
        fn whitespace() -> gix_testtools::TestResult {
            Ok(validate("signed-whitespace.txt", OTHER_SIGNATURE, 5..=15)?)
        }
    }
}
