use std::path::Path;

use gix_lock::acquire::Fail;
use gix_object::bstr::ByteSlice;
use gix_ref::{
    file::Store,
    transaction::{PreviousValue, RefEdit},
};
use gix_testtools::fixture_path;

use crate::{file::store_with_packed_refs, packed::write_packed_refs_with};

const HASH_KIND: gix_hash::Kind = gix_hash::Kind::Sha1;

#[test]
#[cfg(any(unix, windows, target_os = "wasi"))]
fn cached_snapshot_is_reused_until_the_file_is_replaced() -> gix_testtools::TestResult {
    use std::{
        fs::{File, OpenOptions, rename},
        io::Write,
        time::{Duration, UNIX_EPOCH},
    };

    let object_hash = crate::fixture_hash_kind();
    let commit_id = crate::hex_to_id("134385f6d781b7e97062102c6a483440bfda2a03");
    let (dir, path) = write_packed_refs_with(format!("{commit_id} refs/heads/old\n").as_bytes())?;
    let modified = UNIX_EPOCH + Duration::from_secs(1_000_000_000);
    OpenOptions::new().write(true).open(&path)?.set_modified(modified)?;
    let store = gix_ref::file::Store::at(dir.path().into(), object_hash);
    let original = store.cached_packed_buffer()?.expect("packed-refs was written");
    let unchanged = store.cached_packed_buffer()?.expect("packed-refs is still present");
    assert!(
        std::ptr::eq(&**original, &**unchanged),
        "an unchanged packed-refs keeps the same snapshot"
    );

    let platform = store.iter()?;
    let mut old_iter = platform.all()?;
    drop((original, unchanged));
    // Keep the size unchanged where we can check file identity.
    let new_name = if cfg!(any(unix, windows)) {
        "refs/heads/new"
    } else {
        "refs/heads/replacement"
    };
    let replacement = path.with_extension("lock");
    let mut file = File::create(&replacement)?;
    writeln!(file, "{commit_id} {new_name}")?;
    file.set_modified(modified)?;
    drop(file);
    rename(replacement, &path)?;

    let updated = store.cached_packed_buffer()?.expect("the replacement is present");
    assert!(
        updated.try_find(new_name)?.is_some(),
        "an atomic replacement with the same modification time invalidates the cache"
    );
    assert_eq!(
        platform.all()?.next().expect("one packed ref")?.name,
        new_name,
        "a new iterator sees the replacement"
    );
    assert_eq!(
        old_iter.next().expect("one packed ref")?.name,
        "refs/heads/old",
        "an existing iterator retains its snapshot"
    );
    std::fs::remove_file(path)?;
    assert!(
        store.cached_packed_buffer()?.is_none(),
        "removing packed-refs clears the cache"
    );
    Ok(())
}

#[test]
fn sorted_buffer_works() {
    let store = store_with_packed_refs().unwrap();
    store.open_packed_buffer().unwrap();
}

#[test]
fn empty_buffers_should_not_exist_but_are_fine_to_open() -> gix_testtools::TestResult {
    let (_keep, path) = write_packed_refs_with(&[])?;
    assert_eq!(gix_ref::packed::Buffer::open(path, 512, HASH_KIND)?.iter()?.count(), 0);
    Ok(())
}

#[test]
fn unsorted_buffers_or_those_without_a_header_can_be_opened_and_searched() {
    for (fixture, cutoff) in [("without-header", 20u64), ("unsorted", 32 * 1024)] {
        let buffer = gix_ref::packed::Buffer::open(
            fixture_path(Path::new("packed-refs").join(fixture).to_str().expect("utf8")),
            cutoff,
            HASH_KIND,
        )
        .unwrap();
        for packed_ref in buffer.iter().unwrap().map(std::result::Result::unwrap) {
            let found_ref = buffer
                .find(packed_ref.name)
                .expect("ref can be found as buffer is sorted");
            assert_eq!(
                found_ref, packed_ref,
                "both reference are definitely equal, they are the same"
            );
        }
    }
}

#[test]
fn opening_without_a_sorted_trait_preserves_record_bytes() -> gix_error::TestResult {
    let commit_id = "1".repeat(HASH_KIND.len_in_hex());
    let tag_id = "2".repeat(HASH_KIND.len_in_hex());
    let branch = format!("{commit_id} refs/heads/main\r\n");
    let tag = format!("{tag_id} refs/tags/annotated\r\n^{commit_id}\r\n");
    let sorted = format!("{branch}{tag}");
    let header = "# pack-refs with: peeled \n";
    for (case, input, expected_traits) in [
        ("ordered, no header", sorted.clone(), "sorted"),
        ("ordered, no sorted trait", format!("{header}{sorted}"), "peeled sorted"),
        (
            "out of order, no sorted trait",
            format!("{header}{tag}{branch}"),
            "peeled sorted",
        ),
    ] {
        let (repo, path) = write_packed_refs_with(input.as_bytes())?;
        let store = Store::at(repo.path().to_owned(), HASH_KIND);
        let buffer = store.open_packed_buffer()?.expect("the fixture contains packed refs");
        assert_eq!(
            buffer.as_ref().as_bstr(),
            sorted.as_bytes().as_bstr(),
            "{case}: records are kept verbatim"
        );
        assert_eq!(
            buffer.find("refs/tags/annotated")?.object().to_string(),
            commit_id,
            "{case}: the peeled line stays with its tag and can be found"
        );

        store
            .transaction()
            .prepare(
                [RefEdit::delete("refs/heads/main".try_into()?, PreviousValue::MustExist)],
                Fail::Immediately,
                Fail::Immediately,
            )?
            .commit(None)?;
        let expected_header = format!("# pack-refs with: {expected_traits} \n");
        assert_eq!(
            std::fs::read_to_string(path)?.split_inclusive('\n').next(),
            Some(expected_header.as_str()),
            "{case}: the rewrite adds the sorted trait without changing peel coverage"
        );
    }
    Ok(())
}

#[test]
fn bogus_content_triggers_an_error() -> gix_testtools::TestResult {
    let packed_refs_data = b"starts with a bogus record, not a header anyway";
    let (_keep, path) = write_packed_refs_with(packed_refs_data)?;

    let err = gix_ref::packed::Buffer::open(path, 32, HASH_KIND).expect_err("malformed packed refs");
    insta::assert_debug_snapshot!(err, "bogus content triggers an error", @r#"
    Invalid packed reference, input="starts with a bogus record, not a header anyway", line=1

    Caused by:
        0: Malformed packed reference
    "#);
    assert!(err.is_corrupted());
    assert_eq!(
        err.metadata().next().expect("failed record")["input"],
        gix_error::MetadataValue::from(packed_refs_data.as_slice())
    );
    Ok(())
}
