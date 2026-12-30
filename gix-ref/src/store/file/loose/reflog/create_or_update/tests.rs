use gix_actor::Signature;
use gix_date::parse::TimeBuf;
use gix_object::bstr::ByteSlice;
use gix_testtools::tempfile::TempDir;

use super::*;

use gix_testtools::{Result, TestResult};

static SHA1_TO_SHA256_HASHES: std::sync::LazyLock<std::collections::HashMap<&str, &str>> =
    std::sync::LazyLock::new(|| {
        [
            (
                "28ce6a8b26aa170e1de65536fe8abe1832bd3242",
                "28ce6a8b26aa170e1de65536fe8abe1832bd3242000000000000000000000000",
            ),
            (
                "0000000000000000000000111111111111111111",
                "0000000000000000000000111111111111111111000000000000000000000000",
            ),
        ]
        .into()
    });

/// Convert a hexadecimal SHA-1 hash or the corresponding SHA-256 hash into an `ObjectId` or
/// _panic_.
fn hex_to_id(hex: &str) -> gix_hash::ObjectId {
    match gix_testtools::object_hash() {
        gix_hash::Kind::Sha1 => gix_hash::ObjectId::from_hex(hex.as_bytes()).expect("40 bytes hex"),
        gix_hash::Kind::Sha256 => gix_hash::ObjectId::from_hex(
            SHA1_TO_SHA256_HASHES
                .get(hex)
                .unwrap_or_else(|| panic!("SHA-1 {hex} wasn't mapped to SHA-256 yet"))
                .as_bytes(),
        )
        .expect("64 bytes hex"),
        _ => unimplemented!(),
    }
}

fn empty_store(writemode: WriteReflog) -> Result<(TempDir, file::Store)> {
    let dir = TempDir::new()?;
    let store = file::Store::at_opts(
        dir.path().into(),
        gix_testtools::object_hash(),
        crate::store::init::Options {
            write_reflog: writemode,
            ..Default::default()
        },
    );
    Ok((dir, store))
}

fn reflog_lines(store: &file::Store, name: &str, buf: &mut Vec<u8>) -> Result<Vec<crate::log::Line>> {
    store
        .reflog_iter(name, buf)?
        .expect("existing reflog")
        .map(|l| l.map(crate::log::Line::from))
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(Into::into)
}

const WRITE_MODES: &[WriteReflog] = &[WriteReflog::Normal, WriteReflog::Disable, WriteReflog::Always];

#[test]
fn should_autocreate_is_unaffected_by_writemode() -> TestResult {
    let (_keep, store) = empty_store(WriteReflog::Disable)?;
    for should_create_name in &["HEAD", "refs/heads/main", "refs/remotes/any", "refs/notes/any"] {
        assert!(store.should_autocreate_reflog(Path::new(should_create_name)));
    }
    for should_not_create_name in &["FETCH_HEAD", "SOMETHING", "refs/special/this", "refs/tags/0.1.0"] {
        assert!(!store.should_autocreate_reflog(Path::new(should_not_create_name)));
    }
    Ok(())
}

#[test]
fn missing_reflog_creates_it_even_if_similarly_named_empty_dir_exists_and_append_log_lines() -> TestResult {
    for mode in WRITE_MODES {
        let (_keep, store) = empty_store(*mode)?;
        let full_name_str = "refs/heads/main";
        let full_name: &FullNameRef = full_name_str.try_into()?;
        let new = hex_to_id("28ce6a8b26aa170e1de65536fe8abe1832bd3242");
        let committer = Signature {
            name: "committer".into(),
            email: "committer@example.com".into(),
            time: gix_date::parse_header("1234 +0800").unwrap(),
        };
        store.reflog_create_or_append(
            full_name,
            None,
            &new,
            committer.to_ref(&mut TimeBuf::default()).into(),
            b"the message".as_bstr(),
            false,
        )?;

        let mut buf = Vec::new();
        match mode {
            WriteReflog::Normal | WriteReflog::Always => {
                assert_eq!(
                    reflog_lines(&store, full_name_str, &mut buf)?,
                    vec![crate::log::Line {
                        previous_oid: gix_testtools::object_hash().null(),
                        new_oid: new,
                        signature: committer.clone(),
                        message: "the message".into()
                    }]
                );
                let previous = hex_to_id("0000000000000000000000111111111111111111");
                buf.clear();
                store.reflog_create_or_append(
                    full_name,
                    Some(previous),
                    &new,
                    committer.to_ref(&mut TimeBuf::default()).into(),
                    b"next message".as_bstr(),
                    false,
                )?;

                let lines = reflog_lines(&store, full_name_str, &mut buf)?;
                assert_eq!(lines.len(), 2, "now there is another line");
                assert_eq!(
                    lines.last().expect("non-empty"),
                    &crate::log::Line {
                        previous_oid: previous,
                        new_oid: new,
                        signature: committer.clone(),
                        message: "next message".into()
                    }
                );
            }
            WriteReflog::Disable => {
                assert!(
                    store.reflog_iter(full_name, &mut buf)?.is_none(),
                    "there is no logs in disabled mode"
                );
            }
        }

        // create onto existing directory
        let full_name_str = "refs/heads/other";
        let full_name: &FullNameRef = full_name_str.try_into()?;
        let reflog_path = store.reflog_path(full_name_str.try_into()?)?;
        let directory_in_place_of_reflog = reflog_path.join("empty-a").join("empty-b");
        std::fs::create_dir_all(directory_in_place_of_reflog)?;

        buf.clear();
        store.reflog_create_or_append(
            full_name,
            None,
            &new,
            committer.to_ref(&mut TimeBuf::default()).into(),
            b"more complicated reflog creation".as_bstr(),
            false,
        )?;

        match mode {
            WriteReflog::Normal | WriteReflog::Always => {
                assert_eq!(
                    reflog_lines(&store, full_name_str, &mut buf)?.len(),
                    1,
                    "reflog was written despite directory"
                );
                assert!(
                    reflog_path.is_file(),
                    "the empty directory was replaced with the reflog file"
                );
            }
            WriteReflog::Disable => {
                assert!(
                    store.reflog_iter(full_name_str, &mut buf)?.is_none(),
                    "reflog still doesn't exist"
                );
                assert!(
                    store.reflog_iter_rev(full_name_str, &mut buf)?.is_none(),
                    "reflog still doesn't exist"
                );
                assert!(reflog_path.is_dir(), "reflog directory wasn't touched");
            }
        }
    }
    Ok(())
}

#[test]
fn non_empty_reflog_directory_preserves_open_error_context() -> TestResult {
    let (_keep, store) = empty_store(WriteReflog::Normal)?;
    let name: &FullNameRef = "refs/heads/main".try_into()?;
    let path = store.reflog_path(name)?;
    std::fs::create_dir_all(&path)?;
    std::fs::write(path.join("keep"), b"not an empty directory")?;

    let err = store
        .reflog_create_or_append(
            name,
            None,
            &gix_testtools::object_hash().null(),
            None,
            b"update".as_bstr(),
            false,
        )
        .expect_err("a non-empty directory cannot be replaced with a reflog");
    insta::assert_debug_snapshot!(gix_testtools::redact_debug_snapshot(&(err), &[(&(store.git_dir()).to_string_lossy(), "<git-dir>")]), "the conflicting directory exists", @r#"
    Could not open reflog for appending, path="<git-dir>/logs/refs/heads/main"

    Caused by:
        0: I/O error (Other)
        1: Directory not empty
    "#);
    let details = err.metadata().next().expect("reflog open context");
    assert!(
        err.downcast_any_ref::<gix_error::Message>().is_some(),
        "reflog open context retains its message type"
    );
    assert_eq!(details.len(), 1, "open context contains only the path");
    assert_eq!(
        details["path"],
        gix_error::MetadataValue::Path(path),
        "the reflog path remains a native path"
    );
    assert!(
        err.downcast_any_ref::<std::io::Error>().is_some(),
        "the directory removal error remains accessible"
    );
    assert!(!err.is_not_found(), "the conflicting directory exists");
    assert!(
        !err.is_corrupted(),
        "a directory collision does not imply corrupt reflog contents"
    );
    Ok(())
}

#[test]
fn reflog_write_normalizes_committer_name_and_email_like_git() -> TestResult {
    let (_keep, store) = empty_store(WriteReflog::Always)?;
    let full_name_str = "refs/heads/main";
    let full_name: &FullNameRef = full_name_str.try_into()?;
    let new = hex_to_id("28ce6a8b26aa170e1de65536fe8abe1832bd3242");
    let committer = Signature {
        name: "  committer\n  ".into(),
        email: "  committer@example.com\n  ".into(),
        time: gix_date::parse_header("1234 +0800").unwrap(),
    };

    store.reflog_create_or_append(
        full_name,
        None,
        &new,
        committer.to_ref(&mut TimeBuf::default()).into(),
        b"the message".as_bstr(),
        false,
    )?;

    let mut buf = Vec::new();
    assert_eq!(
        reflog_lines(&store, full_name_str, &mut buf)?,
        vec![crate::log::Line {
            previous_oid: gix_testtools::object_hash().null(),
            new_oid: new,
            signature: Signature {
                name: "committer".into(),
                email: "committer@example.com".into(),
                time: gix_date::parse_header("1234 +0800").unwrap(),
            },
            message: "the message".into()
        }],
        "it trimmed whitespace as basic fix for slightly malformed signatures"
    );
    Ok(())
}

/// The expectations were recorded with `git update-ref -m <message> --create-reflog`, which passes
/// the message through Git's `copy_reflog_msg()` in `refs.c`. Note that Git's notion of whitespace
/// excludes the vertical tab and the form feed, which it leaves in place.
#[test]
fn reflog_write_normalizes_the_message_like_git() -> TestResult {
    for (message, expected) in [
        (&b"plain"[..], &b"plain"[..]),
        (b"a  b", b"a b"),
        (b"  leading", b"leading"),
        (b"trailing  ", b"trailing"),
        (b"a\tb", b"a b"),
        (b"a\n\nb", b"a b"),
        (b"\n\nstart", b"start"),
        (b"a\rb", b"a b"),
        (b"a\x0bb\x0cc", b"a\x0bb\x0cc"),
        (b" \t ", b""),
    ] {
        let (_keep, store) = empty_store(WriteReflog::Always)?;
        let full_name_str = "refs/heads/main";
        let full_name: &FullNameRef = full_name_str.try_into()?;
        let new = hex_to_id("28ce6a8b26aa170e1de65536fe8abe1832bd3242");
        let committer = Signature {
            name: "committer".into(),
            email: "committer@example.com".into(),
            time: gix_date::parse_header("1234 +0800").unwrap(),
        };

        store.reflog_create_or_append(
            full_name,
            None,
            &new,
            committer.to_ref(&mut TimeBuf::default()).into(),
            message.as_bstr(),
            false,
        )?;

        let mut buf = Vec::new();
        let lines = reflog_lines(&store, full_name_str, &mut buf)?;
        assert_eq!(
            lines.len(),
            1,
            "a message never contributes entries of its own, here {:?}",
            message.as_bstr()
        );
        assert_eq!(
            lines[0].message,
            expected.as_bstr(),
            "runs of whitespace collapse into a single space, with leading and trailing whitespace removed"
        );
    }
    Ok(())
}

#[test]
fn a_message_with_a_newline_cannot_forge_a_reflog_entry() -> TestResult {
    let (_keep, store) = empty_store(WriteReflog::Always)?;
    let full_name_str = "refs/heads/main";
    let full_name: &FullNameRef = full_name_str.try_into()?;
    let new = hex_to_id("28ce6a8b26aa170e1de65536fe8abe1832bd3242");
    let forged = hex_to_id("0000000000000000000000111111111111111111");
    let committer = Signature {
        name: "committer".into(),
        email: "committer@example.com".into(),
        time: gix_date::parse_header("1234 +0800").unwrap(),
    };
    // A URL like this one reaches the reflog through `clone: from <url>`.
    let message = format!(
        "clone: from https://example.com/\n{null} {forged} evil <evil@example.com> 1234 +0800\tforged",
        null = gix_testtools::object_hash().null()
    );

    store.reflog_create_or_append(
        full_name,
        None,
        &new,
        committer.to_ref(&mut TimeBuf::default()).into(),
        message.as_bytes().as_bstr(),
        false,
    )?;

    let mut buf = Vec::new();
    let lines = reflog_lines(&store, full_name_str, &mut buf)?;
    assert_eq!(lines.len(), 1, "the forged entry did not become a reflog entry");
    assert_eq!(lines[0].new_oid, new, "the only entry is the one that was requested");
    Ok(())
}
