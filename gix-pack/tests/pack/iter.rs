use gix_odb::pack;
use gix_testtools::size_ok;

#[test]
fn size_of_entry() {
    let actual = std::mem::size_of::<pack::data::input::Entry>();
    let sha1 = 104;
    let sha256_extra = 32;
    let expected = sha1 + sha256_extra;
    assert!(
        size_ok(actual, expected),
        "let's keep the size in check as we have many of them: {actual} <~ {expected}"
    );
}

mod new_from_header {

    use std::{fs, io::Write as _};

    use gix_odb::{
        pack,
        pack::data::input::{EntryDataMode, Mode},
    };

    use crate::{SMALL_PACK, V2_PACKS_AND_INDICES, fixture_path};

    #[test]
    fn header_encode() -> gix_testtools::TestResult {
        for (_, data_file) in V2_PACKS_AND_INDICES {
            let data = fs::read(fixture_path(data_file))?;
            for entry in pack::data::input::BytesToEntriesIter::new_from_header(
                std::io::BufReader::new(data.as_slice()),
                Mode::AsIs,
                EntryDataMode::Ignore,
                gix_hash::Kind::Sha1,
            )? {
                let entry = entry?;

                let mut buf = Vec::<u8>::new();
                entry.header.write_to(entry.decompressed_size, &mut buf)?;
                let new_entry = pack::data::Entry::from_bytes(&buf, entry.pack_offset, gix_hash::Kind::Sha1)?;

                assert_eq!(
                    new_entry.header_size(),
                    buf.len(),
                    "it should consume all provided bytes"
                );
                assert_eq!(
                    new_entry.decompressed_size, entry.decompressed_size,
                    "decoded size must match"
                );
                assert_eq!(new_entry.header, entry.header, "headers match after roundtrip");
            }
        }
        Ok(())
    }

    #[test]
    fn generic_iteration() -> gix_testtools::TestResult {
        for compression_mode in &[
            EntryDataMode::Ignore,
            EntryDataMode::Keep,
            EntryDataMode::Crc32,
            EntryDataMode::KeepAndCrc32,
        ] {
            for trailer_mode in &[Mode::AsIs, Mode::Verify, Mode::Restore] {
                let mut iter = pack::data::input::BytesToEntriesIter::new_from_header(
                    std::io::BufReader::new(fs::File::open(fixture_path(SMALL_PACK))?),
                    *trailer_mode,
                    *compression_mode,
                    gix_hash::Kind::Sha1,
                )?;

                let num_objects = iter.len();
                assert_eq!(iter.version(), pack::data::Version::V2);
                assert_eq!(num_objects, 42);
                assert_eq!(iter.by_ref().take(42 - 1).count(), num_objects - 1);
                assert_eq!(iter.len(), 1);
                let entry = iter.next().expect("last object")?;
                assert_eq!(
                    entry.trailer.expect("trailer id"),
                    pack::data::File::at(fixture_path(SMALL_PACK), gix_hash::Kind::Sha1)?.checksum(),
                    "last object contains the trailer - a hash over all bytes in the pack"
                );
                assert_eq!(iter.len(), 0);

                assert_eq!(entry.crc32.is_none(), !compression_mode.crc32());
                assert_eq!(entry.compressed.is_none(), !compression_mode.keep());
                if compression_mode.crc32() {
                    assert_eq!(entry.crc32.expect("crc32 computed"), 3627824263);
                }
                if compression_mode.keep() {
                    assert_eq!(
                        entry
                            .compressed
                            .expect("bytes present when keeping compressed bytes")
                            .len(),
                        46
                    );
                }
            }
        }
        Ok(())
    }

    #[test]
    fn oversized_inflated_entry_is_rejected() -> gix_testtools::TestResult {
        let object_hash = gix_hash::Kind::Sha1;
        let declared_size = 8;
        let mut data = pack::data::header::encode(pack::data::Version::V2, 1).to_vec();
        pack::data::entry::Header::Blob.write_to(declared_size, &mut data)?;
        let mut compress = gix_zlib::stream::deflate::Write::new(Vec::new(), gix_zlib::Compression::NONE);
        compress.write_all(b"A blob larger than the declared entry size.")?;
        compress.flush()?;
        data.extend(compress.into_inner());
        let mut hash = gix_hash::hasher(object_hash);
        hash.update(&data);
        data.extend_from_slice(hash.try_finalize()?.as_slice());

        let mut entries = pack::data::input::BytesToEntriesIter::new_from_header(
            data.as_slice(),
            Mode::Verify,
            EntryDataMode::KeepAndCrc32,
            object_hash,
        )?
        .with_decode_limits(pack::data::DecodeLimits {
            max_entry_bytes: Some(declared_size),

            ..Default::default()
        });
        let err = entries
            .next()
            .transpose()
            .expect_err("the blob exceeds its declared size");
        assert!(err.is_corrupted(), "excess output makes the entry invalid");
        assert!(entries.next().is_none(), "an oversized stream ends iteration");
        Ok(())
    }

    #[test]
    fn version_3_is_accepted() -> gix_testtools::TestResult {
        let mut data = fs::read(fixture_path(SMALL_PACK))?;
        data[4..8].copy_from_slice(&3u32.to_be_bytes());

        let iter = pack::data::input::BytesToEntriesIter::new_from_header(
            std::io::BufReader::new(data.as_slice()),
            Mode::AsIs,
            EntryDataMode::Ignore,
            gix_hash::Kind::Sha1,
        )?;
        assert_eq!(
            iter.version(),
            pack::data::Version::V3,
            "Git accepts pack version 3 with the version 2 entry layout"
        );
        assert_eq!(
            iter.collect::<std::result::Result<Vec<_>, _>>()?.len(),
            42,
            "all entries should be readable"
        );
        Ok(())
    }

    #[test]
    fn verify_and_restore_with_missing_or_invalid_trailers() -> gix_testtools::TestResult {
        let mut pack = fs::read(fixture_path(SMALL_PACK))?;
        let pack_end = pack.len() - gix_hash::Kind::Sha1.len_in_bytes();
        let mut iter = pack::data::input::BytesToEntriesIter::new_from_header(
            std::io::BufReader::new(&pack[..pack_end]),
            Mode::Restore,
            EntryDataMode::Ignore,
            gix_hash::Kind::Sha1,
        )?;
        let num_objects = iter.len();
        assert_eq!(iter.by_ref().take(42 - 1).count(), num_objects - 1);
        assert_eq!(
            iter.next().expect("last object")?.trailer.expect("trailer id"),
            pack::data::File::at(fixture_path(SMALL_PACK), gix_hash::Kind::Sha1)?.checksum(),
            "the correct checksum should be restored"
        );

        let iter = pack::data::input::BytesToEntriesIter::new_from_header(
            std::io::BufReader::new(&pack[..pack_end - 1]),
            Mode::Restore,
            EntryDataMode::Ignore,
            gix_hash::Kind::Sha1,
        )?;
        assert_eq!(
            iter.collect::<gix_error::Result<Vec<_>>>()?.len(),
            num_objects - 1,
            "the last entry is not recoverable when its own zlib trailer is incomplete"
        );

        pack[pack_end - 1] ^= 0xff;
        let iter = pack::data::input::BytesToEntriesIter::new_from_header(
            std::io::BufReader::new(pack.as_slice()),
            Mode::Restore,
            EntryDataMode::Ignore,
            gix_hash::Kind::Sha1,
        )?;
        assert_eq!(
            iter.collect::<gix_error::Result<Vec<_>>>()?.len(),
            num_objects - 1,
            "the last entry is not recoverable when its zlib checksum is invalid"
        );

        let mut hash = gix_hash::hasher(gix_hash::Kind::Sha1);
        hash.update(&pack[..pack_end]);
        pack[pack_end..].copy_from_slice(hash.try_finalize()?.as_slice());
        let iter = pack::data::input::BytesToEntriesIter::new_from_header(
            pack.as_slice(),
            Mode::Verify,
            EntryDataMode::Ignore,
            gix_hash::Kind::Sha1,
        )?;
        let err = iter
            .collect::<gix_error::Result<Vec<_>>>()
            .expect_err("a valid pack hash cannot make an entry with a bad checksum valid");
        assert!(err.is_corrupted(), "an invalid member checksum counts as corruption");

        #[cfg(not(target_arch = "wasm32"))]
        {
            let err = pack::Bundle::write_to_directory(
                &mut pack.as_slice(),
                None::<&std::path::Path>,
                &mut gix_utils::progress::Discard,
                &|| false,
                None::<gix_object::find::Never>,
                gix_hash::Kind::Sha1,
                pack::bundle::write::Options::default(),
            )
            .expect_err("pack indexing must reject a bad member checksum during decoding");
            assert!(
                err.is_corrupted(),
                "pack indexing identifies corruption during decoding"
            );
        }
        Ok(())
    }

    #[test]
    fn restore_partial_pack() -> gix_testtools::TestResult {
        let pack = fs::read(fixture_path(SMALL_PACK))?;
        let mut iter = pack::data::input::BytesToEntriesIter::new_from_header(
            std::io::BufReader::new(&pack[..pack.len() / 2]),
            Mode::Restore,
            EntryDataMode::Ignore,
            gix_hash::Kind::Sha1,
        )?;
        let mut num_objects = 0;
        for entry in iter.by_ref() {
            let entry = entry?;
            num_objects += 1;
            assert!(
                entry.trailer.is_some(),
                "every entry has a trailer as we don't know when an object will fail - thus we never fail"
            );
        }
        assert_eq!(num_objects, 12);
        assert_eq!(
            iter.len(),
            0,
            "it will never return any more objects (right now), so nothing is left"
        );
        Ok(())
    }
}
