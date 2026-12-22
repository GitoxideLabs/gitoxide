use std::fs;

use bstr::ByteSlice;
use gix_object::{
    CommitRef,
    commit::{MessageRef, message::body::TrailerRef},
};

#[test]
fn subjects_bodies_and_trailers_match_git() -> gix_testtools::TestResult {
    let root = gix_testtools::scripted_fixture_read_only("make_commit_message_baselines.sh")?;
    let hash_kind = crate::fixture_hash_kind();
    for case in fs::read_dir(root.join("subjects"))? {
        let case = case?;
        let data = fs::read(case.path().join("commit"))?;
        let expected_subject = fs::read(case.path().join("subject"))?;
        let expected_body = fs::read(case.path().join("body"))?;
        let commit = CommitRef::from_bytes(&data, hash_kind)?;
        let message = commit.message();
        assert_eq!(
            commit.message_summary().as_ref(),
            expected_subject.as_bstr(),
            "{:?}: CommitRef::message_summary() agrees with Git's %s",
            case.file_name()
        );
        assert_eq!(
            message.summary().as_ref(),
            expected_subject.as_bstr(),
            "{:?}: MessageRef::summary() agrees with Git's %s",
            case.file_name()
        );
        assert_eq!(
            message.body,
            (!expected_body.is_empty()).then(|| expected_body.as_bstr()),
            "{:?}: MessageRef::body agrees with Git's %b",
            case.file_name()
        );
    }
    for case in fs::read_dir(root.join("trailers"))? {
        let case = case?;
        let input = fs::read(case.path().join("message"))?;
        let expected = fs::read(case.path().join("baseline"))?;
        let body = MessageRef::from_bytes(&input)
            .body()
            .expect("every trailer fixture has a body after its subject");
        let mut actual = Vec::new();
        for trailer in body.trailers() {
            actual.extend_from_slice(trailer.token);
            actual.extend_from_slice(b": ");
            actual.extend_from_slice(&trailer.value);
            actual.push(b'\n');
        }
        assert_eq!(
            actual.as_bstr(),
            expected.as_bstr(),
            "{:?}: parsed trailers agree with git interpret-trailers --parse",
            case.file_name()
        );
    }
    Ok(())
}

#[test]
fn only_title_no_trailing_newline() {
    let msg = MessageRef::from_bytes(b"hello there");
    assert_eq!(
        msg,
        MessageRef {
            title: b"hello there".as_bstr(),
            body: None
        }
    );
    assert_eq!(msg.summary().as_ref(), "hello there");
}

#[test]
fn title_and_body() {
    let msg = MessageRef::from_bytes(b"hello\n\nthere");
    assert_eq!(
        msg,
        MessageRef {
            title: b"hello".as_bstr(),
            body: Some("there".into())
        }
    );
    assert_eq!(msg.summary().as_ref(), "hello");
}

#[test]
fn title_and_body_inconsistent_newlines() {
    let msg = MessageRef::from_bytes(b"hello\n\r\nthere");
    assert_eq!(
        msg,
        MessageRef {
            title: b"hello".as_bstr(),
            body: Some("there".into())
        }
    );
    assert_eq!(msg.summary().as_ref(), "hello");
}

#[test]
fn only_title_trailing_newline_is_removed() {
    let msg = MessageRef::from_bytes(b"hello there\n");
    assert_eq!(
        msg,
        MessageRef {
            title: b"hello there".as_bstr(),
            body: None
        },
        "a bodyless title excludes its final LF"
    );
    assert_eq!(msg.summary().as_ref(), "hello there");
}

#[test]
fn only_title_trailing_windows_newline_is_removed() {
    let msg = MessageRef::from_bytes(b"hello there\r\n");
    assert_eq!(
        msg,
        MessageRef {
            title: b"hello there".as_bstr(),
            body: None
        },
        "a bodyless title excludes its final CRLF"
    );
    assert_eq!(msg.summary().as_ref(), "hello there");
}

#[test]
fn only_title_preserves_bytes_other_than_the_final_newline() {
    for (input, title) in [
        (b"".as_slice(), b"".as_slice()),
        (b"\n", b""),
        (b"\r\n", b""),
        (b"hello\nthere\n", b"hello\nthere"),
        (b"hello\r\nthere\r\n", b"hello\r\nthere"),
        (b" \thello \t\n", b" \thello \t"),
        (b" \thello \t\r\n", b" \thello \t"),
        (b"hello\r", b"hello\r"),
        (b"hello\r\r\n", b"hello\r"),
        (b"hello\xff\n", b"hello\xff"),
    ] {
        assert_eq!(
            MessageRef::from_bytes(input),
            MessageRef {
                title: title.as_bstr(),
                body: None,
            },
            "only the final LF or CRLF is removed from {:?}",
            input.as_bstr()
        );
    }
}

#[test]
fn title_with_whitespace_and_body() {
    let msg = MessageRef::from_bytes(b"hello \t \r\n there\nanother line\n\nthe body\n\n");
    assert_eq!(msg.summary().as_ref(), "hello  there another line");
    assert_eq!(
        msg,
        MessageRef {
            title: b"hello \t \r\n there\nanother line".as_bstr(),
            body: Some(b"the body\n\n".as_bstr())
        }
    );
}

#[test]
fn title_with_more_whitespace_and_body() {
    let msg = MessageRef::from_bytes(b"hello \r\r\r\n there\nanother line\n\nthe body\n\n");
    assert_eq!(msg.summary().as_ref(), "hello  there another line");
    assert_eq!(
        msg,
        MessageRef {
            title: b"hello \r\r\r\n there\nanother line".as_bstr(),
            body: Some(b"the body\n\n".as_bstr())
        }
    );
}

#[test]
fn title_with_whitespace_and_body_windows_lineending() {
    let msg = MessageRef::from_bytes(b"hello \r\n \r\n there\nanother line\r\n\r\nthe body\n\r\n");
    assert_eq!(
        msg.summary().as_ref(),
        "hello",
        "a whitespace-only CRLF line ends the subject"
    );
    assert_eq!(
        msg,
        MessageRef {
            title: b"hello ".as_bstr(),
            body: Some(b" there\nanother line\r\n\r\nthe body\n\r\n".as_bstr())
        },
        "the title keeps its trailing space, and the body starts after the whitespace-only separator"
    );
}

#[test]
fn leading_blank_lines_are_not_part_of_the_title_or_body() {
    assert_eq!(
        MessageRef::from_bytes(b"\n \t\r\n  hello \n\t\n\n there\r\n"),
        MessageRef {
            title: b"  hello ".as_bstr(),
            body: Some(b" there\r\n".as_bstr()),
        },
        "blank lines are skipped without trimming the nonblank lines"
    );
}

#[test]
fn title_with_separator_and_empty_body() {
    let msg = MessageRef::from_bytes(b"hello\n\n");
    assert_eq!(msg.summary().as_ref(), "hello");
    assert_eq!(
        msg,
        MessageRef {
            title: b"hello".as_bstr(),
            body: None
        }
    );
}

#[test]
fn title_with_windows_separator_and_empty_body() {
    let msg = MessageRef::from_bytes(b"hello\r\n\r\n");
    assert_eq!(msg.summary().as_ref(), "hello");
    assert_eq!(
        msg,
        MessageRef {
            title: b"hello".as_bstr(),
            body: None
        }
    );
}

/// Via `MessageRef`: a subject-only message with a trailer immediately
/// after the blank line (the common case in the wild) must surface the
/// trailer through the public `MessageRef` API.
#[test]
fn trailer_as_sole_body_content() {
    let msg = MessageRef::from_bytes(b"Fix the thing\n\nSigned-off-by: Alice <alice@example.com>\n");
    let body = msg.body().expect("body is present");
    let trailers: Vec<_> = body.trailers().collect();
    assert_eq!(msg.title, "Fix the thing");
    assert_eq!(body.without_trailer(), "");
    assert_eq!(
        trailers,
        vec![TrailerRef {
            token: "Signed-off-by".into(),
            value: b"Alice <alice@example.com>".as_bstr().into(),
        }],
    );
}

#[test]
fn folded_trailer_as_sole_body_content_via_message_ref() {
    let msg = MessageRef::from_bytes(b"Fix the thing\n\nAcked-by: Alice\n continuation line\n");
    let body = msg.body().expect("body is present");
    assert_eq!(msg.title, "Fix the thing");
    assert_eq!(body.without_trailer(), "");
    let trailers: Vec<_> = body.trailers().collect();
    assert_eq!(
        trailers,
        vec![TrailerRef {
            token: "Acked-by".into(),
            value: b"Alice continuation line".as_bstr().into(),
        }],
    );
}

mod body {
    use bstr::ByteSlice;
    use gix_object::commit::{
        MessageRef,
        message::{BodyRef, body::TrailerRef},
    };

    fn body(input: &str) -> BodyRef<'_> {
        BodyRef::from_bytes(input.as_bytes())
    }

    #[test]
    fn created_manually_is_the_same_as_through_message_ref() {
        assert_eq!(
            MessageRef {
                title: "title unused".into(),
                body: Some("hello".into()),
            }
            .body()
            .expect("present"),
            BodyRef::from_bytes("hello".as_bytes())
        );
    }

    #[test]
    fn no_trailer() {
        let input = "foo\nbar";
        assert_eq!(body(input).as_ref(), input);
        assert_eq!(body(input).without_trailer(), input);
    }

    #[test]
    fn no_trailer_after_a_few_paragraphs_empty_last_block() {
        let input = "foo\nbar\n\nbar\n\nbaz\n\n";
        assert_eq!(body(input).as_ref(), input);
    }

    #[test]
    fn no_trailer_after_a_few_paragraphs_empty_last_block_windows() {
        let input = "foo\nbar\n\nbar\n\nbaz\r\n\r\n";
        assert_eq!(body(input).as_ref(), input);
    }

    #[test]
    fn no_trailer_after_a_few_paragraphs() {
        let input = "foo\nbar\n\nbar\n\nbaz";
        assert_eq!(body(input).as_ref(), input);
    }

    #[test]
    fn single_trailer_after_a_few_paragraphs() {
        let input = "foo\nbar\n\nbar\n\nbaz\n\ntoken: value";
        let body = body(input);
        assert_eq!(body.as_ref(), "foo\nbar\n\nbar\n\nbaz");
        assert_eq!(
            body.trailers().collect::<Vec<_>>(),
            vec![TrailerRef {
                token: "token".into(),
                value: b"value".as_bstr().into()
            }]
        );
    }

    #[test]
    fn generic_trailers_mixed_with_prose_after_a_few_paragraphs_are_not_a_trailer_block() {
        let input = "foo\nbar\n\nbar\n\nbaz\n\na: b\ncannot parse this\r\nc: d\n";
        let body = body(input);
        assert_eq!(body.as_ref(), input);
        assert_eq!(body.trailers().collect::<Vec<_>>(), vec![]);
    }

    #[test]
    fn no_trailer_after_a_paragraph_windows() {
        let input = "foo\nbar\n\nbar\r\n\r\nbaz";
        assert_eq!(body(input).as_ref(), input);
    }

    /// A commit whose body is *only* trailers (no preceding body paragraph) should
    /// have its trailers detected, matching the behaviour of `git interpret-trailers`.
    ///
    /// This arises naturally when a commit message has a subject line followed
    /// immediately by trailers and no other body text, e.g.:
    ///
    /// ```text
    /// Fix the thing
    ///
    /// Signed-off-by: Alice <alice@example.com>
    /// ```
    ///
    /// The full message bytes are `"Fix the thing\n\nSigned-off-by: …"`.
    /// `MessageRef::from_bytes` splits at the first `\n\n`, yielding the body
    /// `"Signed-off-by: …"` — which contains no second `\n\n`.  Prior to this
    /// fix `BodyRef::from_bytes` therefore returned zero trailers for such
    /// messages, diverging from `git interpret-trailers --parse`.
    #[test]
    fn trailer_as_sole_body_content() {
        let input = "Signed-off-by: Alice <alice@example.com>\nCo-authored-by: Bob <bob@example.com>\nAssisted-by: Agent <agent@example.com>";
        let body = body(input);
        assert_eq!(
            body.trailers().collect::<Vec<_>>(),
            vec![
                TrailerRef {
                    token: "Signed-off-by".into(),
                    value: b"Alice <alice@example.com>".as_bstr().into(),
                },
                TrailerRef {
                    token: "Co-authored-by".into(),
                    value: b"Bob <bob@example.com>".as_bstr().into(),
                },
                TrailerRef {
                    token: "Assisted-by".into(),
                    value: b"Agent <agent@example.com>".as_bstr().into(),
                },
            ],
        );
        assert_eq!(
            body.trailers()
                .assisted_by()
                .map(|trailer| trailer.value)
                .collect::<Vec<_>>(),
            [b"Agent <agent@example.com>".as_bstr()],
            "assisted-by trailers have the same convenience filtering as co-authored-by"
        );
        assert_eq!(body.without_trailer(), "", "body-without-trailer must be empty");
    }

    /// Generic trailer-looking lines mixed with prose in the same paragraph do not
    /// form a trailer block without a recognized Git prefix.
    #[test]
    fn body_text_then_generic_trailer_without_blank_line_is_not_a_trailer() {
        let input = "some body text\ntoken: value";
        let body = body(input);
        assert_eq!(body.without_trailer(), input, "must be returned unchanged");
        assert_eq!(
            body.trailers().collect::<Vec<_>>(),
            vec![],
            "generic trailer-like lines are not enough to form a trailer block"
        );
    }

    /// Git recognizes `Signed-off-by` as a special trailer prefix, so a footer block
    /// that mixes prose with such trailers still parses even without an extra blank
    /// line inside the body.
    #[test]
    fn body_text_then_recognized_trailer_without_blank_line_is_a_trailer_block() {
        let input = "some body text\nSigned-off-by: Alice <alice@example.com>";
        let body = body(input);
        assert_eq!(body.without_trailer(), "", "the whole body is the trailer block");
        assert_eq!(
            body.trailers().collect::<Vec<_>>(),
            vec![TrailerRef {
                token: "Signed-off-by".into(),
                value: b"Alice <alice@example.com>".as_bstr().into(),
            }],
        );
    }

    /// A body whose first line looks like a trailer but whose subsequent
    /// lines are plain prose must not be treated as a trailer block.
    #[test]
    fn trailer_like_first_line_followed_by_prose_is_not_a_trailer() {
        let input = "Note: this is not a trailer despite the colon\nmore explanation";
        let body = body(input);
        assert_eq!(body.without_trailer(), input, "must be returned unchanged");
        assert_eq!(
            body.trailers().collect::<Vec<_>>(),
            vec![],
            "not a trailer block when non-trailer lines are present"
        );
    }

    #[test]
    fn trailer_as_sole_body_content_with_folded_value() {
        let input = "Acked-by: Alice\n continuation line";
        let body = body(input);
        assert_eq!(
            body.trailers().collect::<Vec<_>>(),
            vec![TrailerRef {
                token: "Acked-by".into(),
                value: b"Alice continuation line".as_bstr().into(),
            }],
        );
        assert_eq!(body.without_trailer(), "", "body-without-trailer must be empty");
    }

    #[test]
    fn trailer_as_sole_body_content_with_space_before_separator() {
        let input = "Acked-by : Alice";
        let body = body(input);
        assert_eq!(
            body.trailers().collect::<Vec<_>>(),
            vec![TrailerRef {
                token: "Acked-by".into(),
                value: b"Alice".as_bstr().into(),
            }],
        );
        assert_eq!(body.without_trailer(), "", "body-without-trailer must be empty");
    }

    #[test]
    fn mixed_footer_with_recognized_prefix_and_prose_is_a_trailer_block() {
        let input = "not a trailer\nSigned-off-by: Alice <alice@example.com>\nanother note\nSigned-off-by: Bob <bob@example.com>";
        let body = body(input);
        assert_eq!(
            body.trailers().collect::<Vec<_>>(),
            vec![
                TrailerRef {
                    token: "Signed-off-by".into(),
                    value: b"Alice <alice@example.com>".as_bstr().into(),
                },
                TrailerRef {
                    token: "Signed-off-by".into(),
                    value: b"Bob <bob@example.com>".as_bstr().into(),
                },
            ],
        );
        assert_eq!(
            body.without_trailer(),
            "",
            "the entire body is the trailer block, even though not everything can be parsed"
        );
    }

    #[test]
    fn message_blocks_preserve_raw_messages_and_group_contiguous_trailers() {
        let input = "body paragraph\n\nnot a trailer\n\
Signed-off-by: Alice <alice@example.com>\n\
Reviewed-by: Carol <carol@example.com>\n\
another note\r\n\
Signed-off-by: Bob <bob@example.com>\n\
\x20continuation";
        let body = body(input);
        let blocks = body.message_blocks().collect::<Vec<_>>();

        assert_eq!(
            blocks.len(),
            2,
            "prose between trailer runs starts another block: {:?}",
            blocks.iter().map(|block| block.message).collect::<Vec<_>>()
        );
        assert_eq!(
            blocks[0].message, "body paragraph\n\nnot a trailer\n",
            "message bytes and separator whitespace are preserved"
        );
        assert_eq!(
            blocks[0].trailers().collect::<Vec<_>>(),
            vec![
                TrailerRef {
                    token: "Signed-off-by".into(),
                    value: b"Alice <alice@example.com>".as_bstr().into(),
                },
                TrailerRef {
                    token: "Reviewed-by".into(),
                    value: b"Carol <carol@example.com>".as_bstr().into(),
                },
            ],
            "adjacent trailers share a block"
        );
        assert_eq!(
            blocks[1].message, "another note\r\n",
            "message line endings remain untouched"
        );
        assert_eq!(
            blocks[1].trailers().collect::<Vec<_>>(),
            vec![TrailerRef {
                token: "Signed-off-by".into(),
                value: b"Bob <bob@example.com> continuation".as_bstr().into(),
            }],
            "folded trailers remain handled by the existing iterator"
        );
    }

    #[test]
    fn message_blocks_find_embedded_generic_trailers_without_a_footer() -> gix_testtools::TestResult {
        let input = "Port the source commit.

Reqwest-Patch: 2b5434d5a674c02e9ad78b80b5d48a364b12c539
Reqwest-PR: https://github.com/seanmonstar/reqwest/pull/3123

Original source message:

perf(response): avoid copying the body again in `text()`
";
        for line_ending in ["\n", "\r\n"] {
            let input = input.replace('\n', line_ending);
            let body = body(&input);
            let blocks = body.message_blocks().collect::<Vec<_>>();

            assert_eq!(blocks.len(), 2, "embedded trailers separate the raw message portions");
            assert_eq!(
                blocks[0].message,
                format!("Port the source commit.{line_ending}{line_ending}"),
                "whitespace before the embedded trailers is preserved"
            );
            assert_eq!(
                blocks[0].trailers().collect::<Vec<_>>(),
                vec![
                    TrailerRef {
                        token: "Reqwest-Patch".into(),
                        value: b"2b5434d5a674c02e9ad78b80b5d48a364b12c539".as_bstr().into(),
                    },
                    TrailerRef {
                        token: "Reqwest-PR".into(),
                        value: b"https://github.com/seanmonstar/reqwest/pull/3123".as_bstr().into(),
                    },
                ],
                "embedded generic trailers remain adjacent"
            );
            assert_eq!(
                blocks[1].message,
                "
Original source message:

perf(response): avoid copying the body again in `text()`
"
                .replace('\n', line_ending),
                "later prose retains its original separators and line endings"
            );
            assert_eq!(blocks[1].trailers().count(), 0, "the last message has no trailers");
            assert_eq!(body.trailers().count(), 0, "Git-compatible parsing remains footer-only");
            assert_eq!(
                body.without_trailer(),
                input,
                "embedded trailers remain in the Git-compatible body"
            );
        }
        Ok(())
    }

    #[test]
    fn message_blocks_follow_git_trailer_rules_for_each_paragraph() -> gix_testtools::TestResult {
        let root = gix_testtools::scripted_fixture_read_only("make_message_trailers.sh")?;
        for paragraph in std::fs::read_dir(root.join("paragraphs"))? {
            let paragraph = paragraph?;
            let baseline = std::fs::read(root.join("baselines").join(paragraph.file_name()))?;
            let paragraph = std::fs::read(paragraph.path())?;
            let expected = BodyRef::from_bytes(&baseline).trailers().collect::<Vec<_>>();
            let body = BodyRef::from_bytes(&paragraph);
            assert_eq!(
                body.trailers().collect::<Vec<_>>(),
                expected,
                "footer parsing matches Git for {:?}",
                paragraph.as_bstr()
            );
            assert_eq!(
                body.message_blocks()
                    .flat_map(|block| block.trailers())
                    .collect::<Vec<_>>(),
                expected,
                "block parsing applies Git's paragraph heuristic to {:?}",
                paragraph.as_bstr()
            );

            let embedded = [b"intro\n\n".as_slice(), paragraph.as_slice(), b"\n\ntrailing prose"].concat();
            let body = BodyRef::from_bytes(&embedded);
            assert_eq!(body.trailers().count(), 0, "embedded groups aren't Git footer trailers");
            assert_eq!(
                body.without_trailer(),
                embedded.as_bstr(),
                "Git's body remains untouched"
            );
            assert_eq!(
                body.message_blocks()
                    .flat_map(|block| block.trailers())
                    .collect::<Vec<_>>(),
                expected,
                "embedding preserves Git's paragraph decision for {:?}",
                paragraph.as_bstr()
            );

            let with_footer = [embedded.as_slice(), b"\n\nFinal: footer"].concat();
            let body = BodyRef::from_bytes(&with_footer);
            let footer = TrailerRef {
                token: "Final".into(),
                value: b"footer".as_bstr().into(),
            };
            assert_eq!(
                body.trailers().collect::<Vec<_>>(),
                vec![footer.clone()],
                "only the final footer is exposed"
            );
            assert_eq!(
                body.without_trailer(),
                embedded.as_bstr(),
                "only the final footer is stripped"
            );
            let mut expected = expected;
            expected.push(footer);
            assert_eq!(
                body.message_blocks()
                    .flat_map(|block| block.trailers())
                    .collect::<Vec<_>>(),
                expected,
                "earlier groups remain visible when a final footer exists for {:?}",
                paragraph.as_bstr()
            );
        }
        Ok(())
    }

    #[test]
    fn message_blocks_use_the_whole_message_cutoff_for_the_footer() -> gix_testtools::TestResult {
        let root = gix_testtools::scripted_fixture_read_only("make_commit_message_baselines.sh")?;
        for name in ["conflicts_before_space_only_line", "above_retained_scissors"] {
            let case = root.join("trailers").join(name);
            let input = std::fs::read(case.join("message"))?;
            let baseline = std::fs::read(case.join("baseline"))?;
            let body = MessageRef::from_bytes(&input)
                .body()
                .expect("the fixture message has a body after its subject");
            let expected = BodyRef::from_bytes(&baseline).trailers().collect::<Vec<_>>();
            assert_eq!(
                body.message_blocks()
                    .flat_map(|block| block.trailers())
                    .collect::<Vec<_>>(),
                expected,
                "{name}: block parsing uses the same footer cutoff as Git"
            );
        }
        Ok(())
    }

    #[test]
    fn conflicts_below_trailers_are_neither_trailers_nor_body() {
        for input in [
            "body paragraph

Co-authored-by: Bob <bob@example.com>

# Conflicts:
#\tsrc/lib.rs
",
            "body paragraph

Co-authored-by: Bob <bob@example.com>

Conflicts:
\tsrc/lib.rs
",
        ] {
            let body = body(input);
            assert_eq!(
                body.trailers().collect::<Vec<_>>(),
                vec![TrailerRef {
                    token: "Co-authored-by".into(),
                    value: b"Bob <bob@example.com>".as_bstr().into(),
                }],
                "the list of conflicts doesn't hide the trailer, and isn't one itself"
            );
            assert_eq!(body.without_trailer(), "body paragraph");
        }
    }

    #[test]
    fn conflicts_without_trailers_remain_in_the_body() {
        for input in [
            "body paragraph

Conflicts:
\tsrc/lib.rs
",
            "body paragraph

(cherry picked from commit 0123456789012345678901234567890123456789)

# Conflicts:
#\tsrc/lib.rs
",
        ] {
            let body = body(input);
            assert_eq!(
                body.trailers().count(),
                0,
                "neither the cherry-pick marker nor the conflicts are key/value trailers"
            );
            assert_eq!(
                body.without_trailer(),
                input,
                "nothing is removed if there are no trailers"
            );
        }
    }

    #[test]
    fn recognized_prefix_footer_at_exactly_twenty_five_percent_is_a_trailer_block() {
        let input = "Signed-off-by: Alice <alice@example.com>\n\
not a trailer 1\n\
not a trailer 2\n\
not a trailer 3";
        let body = body(input);
        assert_eq!(body.without_trailer(), "", "the whole body is the trailer block");
        assert_eq!(
            body.trailers().collect::<Vec<_>>(),
            vec![TrailerRef {
                token: "Signed-off-by".into(),
                value: b"Alice <alice@example.com>".as_bstr().into(),
            }],
        );
    }

    #[test]
    fn recognized_prefix_footer_below_twenty_five_percent_is_not_a_trailer_block() {
        let input = "Signed-off-by: Alice <alice@example.com>\n\
not a trailer 1\n\
not a trailer 2\n\
not a trailer 3\n\
not a trailer 4";
        let body = body(input);
        assert_eq!(body.without_trailer(), input, "must be returned unchanged");
        assert_eq!(body.trailers().collect::<Vec<_>>(), vec![]);
    }

    #[test]
    fn mixed_footer_with_only_generic_trailers_and_prose_is_not_a_trailer_block() {
        let input = "a: b\nnot a trailer\nc: d";
        let body = body(input);
        assert_eq!(body.without_trailer(), input, "must be returned unchanged");
        assert_eq!(
            body.trailers().collect::<Vec<_>>(),
            vec![],
            "generic trailers mixed with prose do not form a trailer block"
        );
    }

    #[test]
    fn folded_trailer_after_body_paragraph() {
        let input = "body paragraph

Reviewed-by: \u{a0}Alice\u{a0}
Acked-by: Bob\x20\t
 \t\u{a0}continuation\x0c";
        let body = body(input);
        assert_eq!(body.without_trailer(), "body paragraph");
        assert_eq!(
            body.trailers().collect::<Vec<_>>(),
            vec![
                TrailerRef {
                    token: "Reviewed-by".into(),
                    value: "\u{a0}Alice\u{a0}".as_bytes().as_bstr().into(),
                },
                TrailerRef {
                    token: "Acked-by".into(),
                    value: "Bob \t \u{a0}continuation\x0c".as_bytes().as_bstr().into(),
                },
            ],
            "Git preserves non-Git whitespace and only collapses the newline and the following indentation"
        );
    }

    #[test]
    fn trailer_as_sole_body_content_with_folded_value_windows() {
        let input = "Acked-by: Alice\r\n continuation line\r\n";
        let body = body(input);
        assert_eq!(
            body.trailers().collect::<Vec<_>>(),
            vec![TrailerRef {
                token: "Acked-by".into(),
                value: b"Alice\r continuation line".as_bstr().into(),
            }],
            "Git preserves the carriage return before an internal newline"
        );
        assert_eq!(body.without_trailer(), "", "body-without-trailer must be empty");
    }
}

mod summary {
    use std::borrow::Cow;

    use gix_actor::SignatureRef;
    use gix_object::{
        CommitRef,
        bstr::{BStr, ByteSlice},
        commit::MessageRef,
    };

    fn summary(input: &[u8]) -> Cow<'_, BStr> {
        let summary = MessageRef::from_bytes(input).summary();
        let actor = SignatureRef {
            name: "name".into(),
            email: "email".into(),
            time: "0 0000",
        };
        let commit = CommitRef {
            tree: "tree".into(),
            parents: Default::default(),
            author: "name <email> 0 0000".as_bytes().as_bstr(),
            committer: "name <email> 0 0000".as_bytes().as_bstr(),
            encoding: None,
            message: input.as_bstr(),
            extra_headers: vec![],
        };
        assert_eq!(
            commit.message_summary(),
            summary,
            "both versions create the same result"
        );
        assert_eq!(commit.author().unwrap(), actor);
        assert_eq!(commit.committer().unwrap(), actor);
        summary
    }

    #[test]
    fn no_newline_yields_the_message_itself() {
        let input = b"hello world".as_bstr();
        assert_eq!(summary(input), Cow::Borrowed(input));
    }

    #[test]
    fn trailing_newlines_and_whitespace_are_trimmed() {
        let input = b"hello world \t\r\n \n";
        assert_eq!(summary(input), Cow::Borrowed(b"hello world".as_bstr()));
    }

    #[test]
    fn prefixed_newlines_and_whitespace_are_trimmed() {
        let input = b" \t\r\n \nhello world";
        assert_eq!(summary(input), Cow::Borrowed(b"hello world".as_bstr()));
        let input = b"

  hello world\t";
        assert_eq!(
            summary(input),
            b"  hello world".as_bstr(),
            "leading blank lines are skipped, but the first content line keeps its indentation"
        );
    }

    #[test]
    fn whitespace_up_to_a_newline_is_collapsed_into_a_space() {
        let input = b" \t\r\n \nhello\r\nworld \t\r\n \n";
        assert_eq!(summary(input), Cow::Borrowed(b"hello world".as_bstr()));
    }

    #[test]
    fn whitespace_without_newlines_is_ignored_except_for_leading_and_trailing_whitespace() {
        let input = b" \t\r\n \nhello \t \rworld \t\r\n \n";
        assert_eq!(summary(input), Cow::Borrowed(b"hello \t \rworld".as_bstr()));
    }

    #[test]
    fn lines_separated_by_double_newlines_are_subjects() {
        let input = b" \t\r\n \nhello\t \r\nworld \t\r \nfoo\n\nsomething else we ignore";
        assert_eq!(summary(input), Cow::Borrowed(b"hello world foo".as_bstr()));
        let input = "hello\u{a0}\t
 world\x0c
\t
not part of the subject";
        assert_eq!(
            summary(input.as_bytes()),
            "hello\u{a0}  world\x0c".as_bytes().as_bstr(),
            "the first Git-blank line ends the subject; NBSP and form feed are content"
        );
    }
}
