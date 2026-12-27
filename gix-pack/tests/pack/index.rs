const SHA1_SIZE: usize = gix_hash::Kind::Sha1.len_in_bytes();

use std::sync::atomic::{AtomicUsize, Ordering};

use gix_object::{self as object};
use gix_odb::pack;

use crate::{
    INDEX_V1, PACK_FOR_INDEX_V1, SMALL_PACK, SMALL_PACK_INDEX, fixture_path, leaked_fixture_bytes, pack_from_memory_at,
};

fn memory_backed_index(at: &str) -> gix_pack::index::File<&'static [u8]> {
    let (data, path) = leaked_fixture_bytes(fixture_path(at));
    gix_pack::index::File::from_data(data, path, gix_hash::Kind::Sha1).expect("valid index file")
}

mod fuzzed;

#[test]
fn lookup_and_iteration_agree_with_git_generated_large_offsets() -> gix_testtools::TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only_with_args("make_large_offset_index.sh", [SMALL_PACK])?;
    let large_offsets = fixture.join("large-offsets.idx");
    let small = fixture_path(SMALL_PACK_INDEX);
    let expected = gix_pack::index::File::at(&small, gix_hash::Kind::Sha1)?;
    assert_eq!(
        large_offsets.metadata()?.len(),
        small.metadata()?.len() + 8 * u64::from(expected.num_objects() - 1),
        "Git encoded all but the first offset in the 64-bit table"
    );
    let index = gix_pack::index::File::at(&large_offsets, gix_hash::Kind::Sha1)?;
    assert_eq!(
        index.num_objects(),
        expected.num_objects(),
        "same objects in both indices"
    );
    for (actual, expected) in index.iter().zip(expected.iter()) {
        let expected = expected?;
        assert_eq!(actual?, expected, "large and small encodings resolve to the same entry");
        let entry_index = index.lookup(expected.oid).expect("object is in both indices");
        assert_eq!(index.pack_offset_at_index(entry_index)?, expected.pack_offset);
    }
    assert_eq!(index.sorted_offsets()?, expected.sorted_offsets()?);
    assert!(
        index
            .pack_offset_at_index(index.num_objects())
            .expect_err("entry past the end")
            .is_validation(),
        "an out-of-bounds entry index is a caller error"
    );
    Ok(())
}

#[test]
fn unsupported_version_is_classified() -> gix_testtools::TestResult {
    let mut data = std::fs::read(fixture_path(SMALL_PACK_INDEX))?;
    data[4..8].copy_from_slice(&3u32.to_be_bytes());
    let err = gix_pack::index::File::from_data(data, "unsupported.idx".into(), gix_hash::Kind::Sha1)
        .err()
        .expect("the v2 signature requests an unsupported index version");
    assert!(err.is_unsupported(), "another pack-index implementation is required");
    assert!(
        !err.is_validation() && !err.is_corrupted(),
        "unknown versions are not malformed input"
    );
    Ok(())
}

mod version {
    mod v1 {
        use gix_pack::index;

        use crate::{INDEX_V1, fixture_path};

        #[test]
        fn lookup() -> gix_testtools::TestResult {
            let object_hash = gix_hash::Kind::Sha1;
            let file = index::File::at(fixture_path(INDEX_V1), object_hash)?;
            for (id, desired_index, assertion) in &[
                (&b"036bd66fe9b6591e959e6df51160e636ab1a682e"[..], Some(0), "first"),
                (b"f7f791d96b9a34ef0f08db4b007c5309b9adc3d6", Some(65), "close to last"),
                (b"ffffffffffffffffffffffffffffffffffffffff", None, "not in pack"),
            ] {
                assert_eq!(
                    file.lookup(gix_hash::ObjectId::from_hex(id)?),
                    *desired_index,
                    "{assertion}",
                );
            }
            for (entry_index, entry) in file.iter().enumerate() {
                let entry = entry?;
                for mut candidates in [None, Some(0..0)] {
                    let index = file.lookup(entry.oid).expect("id present");
                    assert_eq!(entry.oid.as_ref(), file.oid_at_index(index));
                    assert_eq!(entry.pack_offset, file.pack_offset_at_index(index)?);
                    assert_eq!(entry.crc32, file.crc32_at_index(index));

                    let hex_len = (entry_index % object_hash.len_in_hex()).max(7);
                    let prefix = gix_hash::Prefix::new(&entry.oid, hex_len)?;
                    assert_eq!(
                        file.lookup_prefix(prefix, candidates.as_mut())
                            .expect("object exists")
                            .expect("non-ambiguous"),
                        index
                    );
                    if let Some(candidates) = candidates {
                        assert_eq!(candidates, index..index + 1);
                    }
                }
            }
            Ok(())
        }
    }

    mod v2 {
        use gix_pack::index;

        use crate::{INDEX_V2, fixture_path};

        #[test]
        fn lookup() -> gix_testtools::TestResult {
            let object_hash = gix_hash::Kind::Sha1;
            let file = index::File::at(fixture_path(INDEX_V2), object_hash)?;
            for (id, expected, assertion_message, hex_len) in [
                (&b"0ead45fc727edcf5cadca25ef922284f32bb6fc1"[..], Some(0), "first", 4),
                (b"e800b9c207e17f9b11e321cc1fba5dfe08af4222", Some(29), "last", 40),
                (b"ffffffffffffffffffffffffffffffffffffffff", None, "not in pack", 7),
            ] {
                for mut candidates in [None, Some(1..1)] {
                    let id = gix_hash::ObjectId::from_hex(id)?;
                    assert_eq!(file.lookup(id), expected, "{assertion_message}");
                    assert_eq!(
                        file.lookup_prefix(gix_hash::Prefix::new(&id, hex_len)?, candidates.as_mut()),
                        expected.map(Ok)
                    );
                    if let Some(candidates) = candidates {
                        match expected {
                            Some(expected) => assert_eq!(candidates, expected..expected + 1),
                            None => assert_eq!(candidates, 0..0),
                        }
                    }
                }
            }
            for (entry_index, entry) in file.iter().enumerate() {
                let entry = entry?;
                for mut candidates in [None, Some(0..0)] {
                    let index = file.lookup(entry.oid).expect("id present");
                    assert_eq!(entry.oid.as_ref(), file.oid_at_index(index));
                    assert_eq!(entry.pack_offset, file.pack_offset_at_index(index)?);
                    assert_eq!(entry.crc32, file.crc32_at_index(index), "{index} {entry:?}");

                    let hex_len = (entry_index % object_hash.len_in_hex()).max(7);
                    let prefix = gix_hash::Prefix::new(&entry.oid, hex_len)?;
                    assert_eq!(
                        file.lookup_prefix(prefix, candidates.as_mut())
                            .expect("object exists")
                            .expect("non-ambiguous"),
                        index
                    );
                    if let Some(candidates) = candidates {
                        assert_eq!(candidates, index..index + 1);
                    }
                }
            }
            Ok(())
        }

        #[test]
        fn lookup_prefix_longer_than_index_hash() -> gix_testtools::TestResult {
            let file = index::File::at(fixture_path(INDEX_V2), gix_hash::Kind::Sha1)?;
            let prefix = gix_hash::Prefix::from_hex(&format!("{}0", file.oid_at_index(0)))?;
            let mut candidates = 1..2;
            assert_eq!(
                file.lookup_prefix(prefix, Some(&mut candidates)),
                None,
                "a prefix longer than a SHA-1 object ID cannot match, even if it starts with that ID"
            );
            assert_eq!(
                candidates,
                0..0,
                "a lookup with no match clears the supplied candidate range"
            );
            Ok(())
        }
    }

    #[cfg(feature = "parallel")]
    mod any {
        use crate::Result;
        use std::{fs, io};

        use gix_odb::pack;
        use gix_pack::{data::input, index};
        use gix_utils::progress;

        use crate::{INDEX_V2, V2_PACKS_AND_INDICES, fixture_path};

        fn slice_map(entry: gix_pack::data::EntryRange, map: &memmap2::Mmap) -> Option<&[u8]> {
            map.get(entry.start as usize..entry.end as usize)
        }

        #[test]
        fn write_to_stream() -> gix_testtools::TestResult {
            fn assert_index_write(
                mode: &input::Mode,
                compressed: &input::EntryDataMode,
                index_path: &&str,
                data_path: &&str,
            ) -> Result {
                let mut pack_iter = pack::data::input::BytesToEntriesIter::new_from_header(
                    io::BufReader::new(fs::File::open(fixture_path(data_path))?),
                    *mode,
                    *compressed,
                    gix_hash::Kind::Sha1,
                )?;

                let mut actual = Vec::<u8>::new();
                let desired_kind = pack::index::Version::default();
                let num_objects = pack_iter.len() as u32;
                let pack_version = pack_iter.version();
                let outcome = pack::index::write_data_iter_to_stream(
                    desired_kind,
                    || {
                        let file = std::fs::File::open(fixture_path(data_path))?;
                        let map = unsafe { memmap2::MmapOptions::new().map_copy_read_only(&file)? };
                        Ok((slice_map, map))
                    },
                    &mut pack_iter,
                    None,
                    &mut progress::Discard,
                    &mut actual,
                    &|| false,
                    gix_hash::Kind::Sha1,
                    pack_version,
                    Default::default(),
                )?;

                assert_eq!(
                    outcome.pack_size,
                    fs::metadata(fixture_path(data_path))?.len(),
                    "the pack size includes the header and trailer"
                );
                let expected = fs::read(fixture_path(index_path))?;
                let end_of_header = 4 * 2;
                assert_eq!(&actual[..end_of_header], &expected[..end_of_header], "header");
                let end_of_fanout_table = end_of_header + 256 * 4;
                assert_eq!(
                    &actual[end_of_header..end_of_fanout_table],
                    &expected[end_of_header..end_of_fanout_table],
                    "fan out table"
                );
                let end_of_ids = end_of_fanout_table + 20 * num_objects as usize;
                assert_eq!(
                    &actual[end_of_fanout_table..end_of_ids],
                    &expected[end_of_fanout_table..end_of_ids],
                    "hashes: sha1"
                );
                let end_of_crc32 = end_of_ids + 4 * num_objects as usize;
                assert_eq!(
                    &actual[end_of_ids..end_of_crc32],
                    &expected[end_of_ids..end_of_crc32],
                    "crc32"
                );
                let end_of_offsets = end_of_crc32 + 4 * num_objects as usize;
                assert_eq!(
                    &actual[end_of_crc32..end_of_offsets],
                    &expected[end_of_crc32..end_of_offsets],
                    "offsets"
                );
                let end_of_pack_hash = end_of_offsets + 20;
                assert_eq!(
                    &actual[end_of_offsets..end_of_pack_hash],
                    &expected[end_of_offsets..end_of_pack_hash],
                    "offsets"
                );
                let end_of_index_hash = end_of_pack_hash + 20;
                assert_eq!(
                    &actual[end_of_pack_hash..end_of_index_hash],
                    &expected[end_of_pack_hash..end_of_index_hash],
                    "index hash"
                );
                assert_eq!(
                    actual, expected,
                    "we should be writing a bit-exact version of the original V2 index"
                );
                assert_eq!(
                    outcome.num_objects, num_objects,
                    "it wrote the entire iterator worth of entries"
                );
                assert_eq!(outcome.index_version, desired_kind);
                assert_eq!(
                    outcome.index_hash,
                    gix_hash::ObjectId::try_from(&expected[end_of_pack_hash..end_of_index_hash])?
                );
                Ok(())
            }
            for mode in &[input::Mode::AsIs, input::Mode::Verify, input::Mode::Restore] {
                for compressed in &[input::EntryDataMode::Crc32, input::EntryDataMode::KeepAndCrc32] {
                    for (index_path, data_path) in V2_PACKS_AND_INDICES {
                        assert_index_write(mode, compressed, index_path, data_path)?;
                    }
                }
            }
            Ok(())
        }

        #[test]
        fn lookup_missing() {
            let file = index::File::at(fixture_path(INDEX_V2), gix_hash::Kind::Sha1).unwrap();
            let prefix = gix_hash::Prefix::new(&gix_hash::Kind::Sha1.null(), 7).unwrap();
            assert!(file.lookup_prefix(prefix, None).is_none());

            let mut candidates = 1..1;
            assert!(file.lookup_prefix(prefix, Some(&mut candidates)).is_none());
            assert_eq!(candidates, 0..0);
        }
    }
}

#[test]
fn traverse_with_index_and_forward_ref_deltas() {
    let index = index::File::at(
        fixture_path("objects/pack-with-forward-delta/pack-0bb5bc1e3d864c617c2539445c832ccdd531cd4e.idx"),
        Default::default(),
    )
    .unwrap();
    let data = pack::data::File::at(index.path().with_extension("pack"), Default::default()).unwrap();
    let count = AtomicUsize::new(0);
    let _it_should_work = index
        .traverse_with_index(
            &data,
            |_, _, _, _| {
                count.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
            &mut progress::Discard,
            &|| false,
            index::traverse::with_index::Options::default(),
        )
        .unwrap();
    assert_eq!(count.load(Ordering::SeqCst), 9, "we traverse all objects");
}

#[test]
fn tree_from_filtered_offsets_traverses_and_caps_speculative_allocation() -> gix_testtools::TestResult {
    use gix_pack::cache::delta::traverse;

    struct LargeUpperBound(std::ops::Range<usize>);

    impl Iterator for LargeUpperBound {
        type Item = usize;

        fn next(&mut self) -> Option<Self::Item> {
            self.0.next()
        }

        fn size_hint(&self) -> (usize, Option<usize>) {
            (0, Some(usize::MAX))
        }
    }

    let object_hash = gix_hash::Kind::Sha1;
    let data = pack::data::File::at(fixture_path(SMALL_PACK), object_hash)?;
    let index = index::File::at(fixture_path(SMALL_PACK_INDEX), object_hash)?;
    let sorted_offsets = index.sorted_offsets()?;
    let first_offset = sorted_offsets[0];
    let first_entry_end = sorted_offsets[1];
    for count in [0, 1] {
        let offsets = LargeUpperBound(0..count).map(|_| first_offset);
        let mut visited = 0;
        let offsets = offsets.inspect(|_| visited += 1);
        let tree = gix_pack::cache::delta::Tree::from_offsets_in_pack(
            data.path(),
            offsets,
            &|offset| *offset,
            &|_| Ok(None),
            &mut progress::Discard,
            &|| false,
            object_hash,
        )?;
        assert_eq!(
            visited, count,
            "the upper size hint must not reject entries before iteration"
        );
        let outcome = tree.traverse(
            |slice, data| data.entry_slice(slice),
            &data,
            data.pack_end() as u64,
            |offset, _, context| {
                assert_eq!(context.entry.pack_offset(), *offset, "the selected object is visited");
                assert_eq!(
                    context.entry_end, first_entry_end,
                    "the inspector receives the physical end of the entry"
                );
                Ok(())
            },
            traverse::Options {
                object_progress: Box::new(progress::Discard),
                size_progress: &mut progress::Discard,
                thread_limit: Some(1),
                should_interrupt: &|| false,
                object_hash,
            },
        )?;
        assert_eq!(outcome.roots.len(), count, "only selected base objects were traversed");
    }
    Ok(())
}

#[test]
fn from_memory_backing_supports_verification_and_traversal() {
    use gix_utils::progress;

    let index = memory_backed_index(SMALL_PACK_INDEX);
    let data = pack_from_memory_at(SMALL_PACK);
    assert_eq!(
        index.verify_checksum(&mut progress::Discard, &|| false).unwrap(),
        index.index_checksum()
    );
    assert_eq!(
        data.verify_checksum(&mut progress::Discard, &|| false).unwrap(),
        data.checksum()
    );

    let count = AtomicUsize::new(0);
    index
        .traverse_with_index(
            &data,
            |_, _, _, _| {
                count.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
            &mut progress::Discard,
            &|| false,
            gix_pack::index::traverse::with_index::Options::default(),
        )
        .unwrap();
    assert_eq!(count.load(Ordering::SeqCst), index.num_objects() as usize);
}

use gix_pack::{cache, data::decode::entry::Outcome, index};
use gix_utils::progress;
use maplit::btreemap;

use crate::{INDEX_V2, PACK_FOR_INDEX_V2};

static ALGORITHMS: &[index::traverse::Algorithm] = &[
    index::traverse::Algorithm::Lookup,
    index::traverse::Algorithm::DeltaTreeLookup,
];

static MODES: &[index::verify::Mode] = &[
    index::verify::Mode::HashCrc32,
    index::verify::Mode::HashCrc32Decode,
    index::verify::Mode::HashCrc32DecodeEncode,
];

#[test]
fn empty_pack_statistics() -> gix_error::TestResult {
    for version in ["1", "2"] {
        let fixture = gix_testtools::scripted_fixture_read_only_with_args("make_empty_pack.sh", [version])?;
        let path = fixture.join("empty.pack");
        let bundle = pack::Bundle::at(&path, crate::object_hash())?;
        let expected = index::traverse::Statistics {
            pack_size: path.metadata()?.len(),
            ..Default::default()
        };
        for &traversal in ALGORITHMS {
            let outcome = bundle.verify_integrity(
                &mut progress::Discard,
                &|| false,
                index::verify::integrity::Options {
                    traversal,
                    ..Default::default()
                },
            )?;
            assert_eq!(outcome.pack_traverse_outcome, expected, "only the pack size is nonzero");
        }
    }
    Ok(())
}

#[test]
fn pack_lookup() -> gix_testtools::TestResult {
    for (index_path, pack_path, stats) in &[
        (
            INDEX_V2,
            PACK_FOR_INDEX_V2,
            index::traverse::Statistics {
                average: Outcome {
                    kind: object::Kind::Tree,
                    num_deltas: 1,
                    decompressed_size: 3456,
                    compressed_size: 1725,
                    object_size: 9621,
                },
                objects_per_chain_length: btreemap! {
                    0 => 18,
                    1 => 4,
                    2 => 3,
                    3 => 1,
                    4 => 2,
                    5 => 1,
                    6 => 1,
                },
                total_compressed_entries_size: 51753,
                total_decompressed_entries_size: 103701,
                total_object_size: 288658,
                num_commits: 10,
                num_blobs: 5,
                num_tags: 0,
                num_trees: 15,
                pack_size: 51875,
            },
        ),
        (
            INDEX_V1,
            PACK_FOR_INDEX_V1,
            index::traverse::Statistics {
                average: Outcome {
                    kind: object::Kind::Tree,
                    num_deltas: 0,
                    decompressed_size: 1982,
                    compressed_size: 729,
                    object_size: 2093,
                },
                objects_per_chain_length: btreemap! {
                    0 => 64,
                    1 => 3
                },
                total_compressed_entries_size: 48867,
                total_decompressed_entries_size: 132823,
                total_object_size: 140243,
                num_commits: 2,
                num_blobs: 63,
                num_tags: 0,
                num_trees: 2,
                pack_size: 49113,
            },
        ),
        (
            SMALL_PACK_INDEX,
            SMALL_PACK,
            index::traverse::Statistics {
                average: Outcome {
                    kind: object::Kind::Tree,
                    num_deltas: 0,
                    decompressed_size: 118,
                    compressed_size: 85,
                    object_size: 293,
                },
                objects_per_chain_length: btreemap! {
                    0 => 30,
                    1 => 6,
                    2 => 6,
                },
                total_compressed_entries_size: 3604,
                total_decompressed_entries_size: 4997,
                total_object_size: 12307,
                num_commits: 14,
                num_blobs: 14,
                num_tags: 0,
                num_trees: 14,
                pack_size: 3732,
            },
        ),
    ] {
        let idx = index::File::at(fixture_path(index_path), gix_hash::Kind::Sha1)?;
        let pack = pack::data::File::at(fixture_path(pack_path), gix_hash::Kind::Sha1)?;

        assert_eq!(pack.version(), pack::data::Version::V2);
        assert_eq!(pack.num_objects(), idx.num_objects());
        for algo in ALGORITHMS {
            for mode in MODES {
                assert_eq!(
                    idx.verify_integrity(
                        Some(gix_pack::index::verify::PackContext {
                            data: &pack,
                            options: gix_pack::index::verify::integrity::Options {
                                verify_mode: *mode,
                                traversal: *algo,
                                make_pack_lookup_cache: || cache::Never,
                                thread_limit: None,
                            }
                        }),
                        &mut progress::Discard,
                        &|| false
                    )
                    .map(|o| (o.actual_index_checksum, o.pack_traverse_statistics))?,
                    (idx.index_checksum(), Some(stats.to_owned())),
                    "{algo:?} -> {mode:?}"
                );
            }
        }
        let num_objects = stats
            .objects_per_chain_length
            .values()
            .map(|v| *v as usize)
            .sum::<usize>();
        let sorted_offsets = idx.sorted_offsets()?;
        assert_eq!(num_objects, sorted_offsets.len());
        for idx_entry in idx.iter() {
            let idx_entry = idx_entry?;
            let pack_entry = pack.entry(idx_entry.pack_offset)?;
            assert_ne!(pack_entry.data_offset, idx_entry.pack_offset);
            assert!(sorted_offsets.binary_search(&idx_entry.pack_offset).is_ok());
        }
        for (entry, offset_from_index) in pack.streaming_iter()?.zip(sorted_offsets.iter().copied()) {
            let entry = entry?;
            assert_eq!(
                entry.pack_offset, offset_from_index,
                "iteration should yield the same pack offsets as the index"
            );

            let mut buf = vec![0u8; entry.decompressed_size as usize];
            let pack_entry = pack.entry(offset_from_index)?;
            assert_eq!(
                pack_entry.pack_offset(),
                entry.pack_offset,
                "index entry offset and computed pack offset must match"
            );
            let consumed = pack.decompress_entry(&pack_entry, &mut Default::default(), &mut buf)?;
            assert_eq!(
                consumed as u64, entry.compressed_size,
                "random access and streaming must consume the same number of compressed bytes"
            );

            let next_offset_index = sorted_offsets
                .binary_search(&entry.pack_offset)
                .expect("correct offset")
                + 1;
            let next_offset = if next_offset_index == sorted_offsets.len() {
                (pack.data_len() - SHA1_SIZE) as u64
            } else {
                sorted_offsets[next_offset_index]
            };
            assert_eq!(
                entry
                    .compressed
                    .expect("bytes present in default configuration of streaming iter")
                    .len() as u64,
                next_offset - entry.pack_offset - u64::from(entry.header_size),
                "we get the compressed bytes region after the head to the next entry"
            );
        }
    }
    Ok(())
}

#[test]
fn iter() -> gix_testtools::TestResult {
    for (path, kind, num_objects, index_checksum, pack_checksum) in [
        (
            INDEX_V1,
            index::Version::V1,
            67,
            "5a2b20ef73ffe911178532df86232b64830cb536",
            "7ebaef998897d903e6e6b6763d3a6ec4dc5b845b",
        ),
        (
            INDEX_V2,
            index::Version::V2,
            30,
            "560eba66e6b391eb83efc3ec9fc8a3087788911c",
            "f1cd3cc7bc63a4a2b357a475a58ad49b40355470",
        ),
        (
            SMALL_PACK_INDEX,
            index::Version::V2,
            42,
            "544a7204a55f6e9cacccf8f6e191ea8f83575de3",
            "0f3ea84cd1bba10c2a03d736a460635082833e59",
        ),
    ] {
        let idx = index::File::at(fixture_path(path), gix_hash::Kind::Sha1)?;
        assert_eq!(idx.version(), kind);
        assert_eq!(idx.num_objects(), num_objects);
        assert_eq!(
            idx.verify_integrity(
                None::<gix_pack::index::verify::PackContext<'_, fn() -> cache::Never>>,
                &mut progress::Discard,
                &|| false
            )
            .map(|o| (o.actual_index_checksum, o.pack_traverse_statistics))?,
            (idx.index_checksum(), None)
        );
        assert_eq!(idx.index_checksum(), index_checksum);
        assert_eq!(idx.pack_checksum(), pack_checksum);
        assert_eq!(idx.iter().count(), num_objects as usize);
    }
    Ok(())
}

/// Fixture indices have only a few objects per fan-out bucket, so these indices are created in memory
/// to have lookups predict the position of objects in large buckets.
mod large_buckets {
    use std::cmp::Ordering;

    use gix_hash::{Kind, ObjectId, Prefix};
    use gix_pack::index;

    /// Return an id of `first_byte`, the four bytes of `key` that positions are predicted from, and `tail`.
    fn id(object_hash: Kind, first_byte: u8, key: u32, tail: u64) -> ObjectId {
        let mut bytes = [0; 32];
        bytes[0] = first_byte;
        bytes[1..5].copy_from_slice(&key.to_be_bytes());
        bytes[5..13].copy_from_slice(&tail.to_be_bytes());
        ObjectId::from_bytes_or_panic(&bytes[..object_hash.len_in_bytes()])
    }

    /// Return a V1 and a V2 index of `ids` in the given order, which has to be sorted for lookups to work.
    fn indices(ids: &[ObjectId], object_hash: Kind) -> gix_testtools::TestResult<[index::File<Vec<u8>>; 2]> {
        let fan: Vec<u8> = (0..=u8::MAX)
            .flat_map(|first_byte| {
                let count = ids.iter().filter(|id| id.first_byte() <= first_byte).count();
                (count as u32).to_be_bytes()
            })
            .collect();
        let offsets = || (0..ids.len() as u32).map(u32::to_be_bytes);
        let checksums = vec![0; 2 * object_hash.len_in_bytes()];

        let mut v1 = fan.clone();
        for (offset, id) in offsets().zip(ids) {
            v1.extend(offset);
            v1.extend_from_slice(id.as_slice());
        }
        v1.extend(&checksums);

        let mut v2 = b"\xfftOc\0\0\0\x02".to_vec();
        v2.extend(fan);
        v2.extend(ids.iter().flat_map(ObjectId::as_slice));
        v2.extend(vec![0; 4 * ids.len()]);
        v2.extend(offsets().flatten());
        v2.extend(&checksums);

        let open = |data| index::File::from_data(data, "in-memory.idx".into(), object_hash);
        Ok([open(v1)?, open(v2)?])
    }

    /// Assert that `file` finds the same objects by `prefix` as a bisection of the sorted `ids` does.
    fn assert_lookup_prefix(file: &index::File<Vec<u8>>, ids: &[ObjectId], prefix: Prefix) {
        let start = ids.partition_point(|id| prefix.cmp_oid(id) == Ordering::Greater) as u32;
        let end = ids.partition_point(|id| prefix.cmp_oid(id) != Ordering::Less) as u32;
        let (expected, expected_candidates) = match end - start {
            0 => (None, 0..0),
            1 => (Some(Ok(start)), start..end),
            _ => (Some(Err(())), start..end),
        };

        assert_eq!(
            file.lookup_prefix(prefix, None),
            expected,
            "{prefix} without candidates"
        );
        let mut candidates = u32::MAX..u32::MAX;
        assert_eq!(
            file.lookup_prefix(prefix, Some(&mut candidates)),
            expected,
            "{prefix} with candidates"
        );
        assert_eq!(candidates, expected_candidates, "{prefix} matches these objects");
    }

    /// Assert that V1 and V2 indices find all of `ids`, also by prefix, and nothing else.
    fn assert_lookups(mut ids: Vec<ObjectId>, object_hash: Kind) -> gix_testtools::TestResult {
        ids.sort();
        for file in indices(&ids, object_hash)? {
            for (idx, id) in ids.iter().enumerate() {
                assert_eq!(file.lookup(id), Some(idx as u32), "{id} is found where it is stored");

                // It's next to `id`, but has a different key and isn't in the index as only it has a last byte.
                let mut absent = *id;
                absent.as_mut_slice()[4] ^= 1;
                absent.as_mut_slice()[object_hash.len_in_bytes() - 1] = 1;
                assert_eq!(file.lookup(absent), None, "{absent} isn't in the index");

                for hex_len in [4, 7, 8, 15, 16, 17, 24, 25, object_hash.len_in_hex()] {
                    assert_lookup_prefix(&file, &ids, Prefix::new(id, hex_len)?);
                    assert_lookup_prefix(&file, &ids, Prefix::new(&absent, hex_len)?);
                }
            }
        }
        Ok(())
    }

    #[test]
    fn uniformly_distributed_ids() -> gix_testtools::TestResult {
        for object_hash in [Kind::Sha1, Kind::Sha256] {
            let mut state = 0x9e3779b97f4a7c15_u64;
            let mut random = || {
                state = state
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                state >> 32
            };
            // The last bucket is the large one to see that lookups stay within the index.
            let mut ids: Vec<_> = (0..2000)
                .map(|_| id(object_hash, 0xff, random() as u32, random() << 32 | random()))
                .collect();
            ids.extend([0, u32::MAX].map(|key| id(object_hash, 0xff, key, 0)));
            ids.extend([0x00, 0xf0, 0xfe].map(|first_byte| id(object_hash, first_byte, random() as u32, 0)));
            assert_lookups(ids.clone(), object_hash)?;

            // Prefixes without a complete first byte are only looked up in the bucket they'd have if padded with zero.
            ids.sort();
            for file in indices(&ids, object_hash)? {
                assert_lookup_prefix(&file, &ids, ids[0].to_prefix(0..0));
                for short_hex in ["f", "ff", "ff8"] {
                    assert_lookup_prefix(&file, &ids, Prefix::from_hex_nonempty(short_hex)?);
                }

                let other_hash_id = match object_hash {
                    Kind::Sha1 => id(Kind::Sha256, 0xff, 0, 0),
                    _ => id(Kind::Sha1, 0xff, 0, 0),
                };
                assert_eq!(
                    file.lookup(other_hash_id),
                    None,
                    "ids of another hash aren't found even if they are a prefix or an extension of one that is"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn prefix_lookup_ignores_bytes_beyond_the_prefix() -> gix_testtools::TestResult {
        let id = id(Kind::Sha1, 0xff, 0x1230_5678, 0);
        for file in indices(&[id], id.kind())? {
            for hex_len in [4, 5] {
                // Deserialized prefixes need not have zeroes in the unused bytes of the object id.
                let prefix = serde_json::from_value(serde_json::json!({ "bytes": id, "hex_len": hex_len }))?;
                assert_lookup_prefix(&file, &[id], prefix);
            }
        }
        Ok(())
    }

    #[test]
    fn clustered_ids() -> gix_testtools::TestResult {
        for object_hash in [Kind::Sha1, Kind::Sha256] {
            let same_key = (0..300).map(|tail| id(object_hash, 0x10, 0x1234_5678, tail));
            let same_first_16_hex_chars = (0..16).map(|nibble| id(object_hash, 0x20, 0x1234_5678, nibble << 36));
            let low_keys_with_outlier =
                (0..300)
                    .map(|key| id(object_hash, 0x30, key, 0))
                    .chain([id(object_hash, 0x30, u32::MAX, 0)]);
            let high_keys_with_outlier =
                (0..300)
                    .map(|key| id(object_hash, 0x40, u32::MAX - key, 0))
                    .chain([id(object_hash, 0x40, 0, 0)]);
            assert_lookups(
                same_key
                    .chain(same_first_16_hex_chars)
                    .chain(low_keys_with_outlier)
                    .chain(high_keys_with_outlier)
                    .collect(),
                object_hash,
            )?;
        }
        Ok(())
    }

    #[test]
    fn unsorted_ids_do_not_panic_or_loop_forever() -> gix_testtools::TestResult {
        let object_hash = Kind::Sha1;
        // Buckets hold ids with any of these first bytes, whose keys thus don't match their order either.
        let ids: Vec<_> = (0..1000u32)
            .map(|n| {
                id(
                    object_hash,
                    [0x10, 0x42, 0x90][n as usize % 3],
                    n.wrapping_mul(0x9e37_79b9),
                    0,
                )
            })
            .collect();
        for file in indices(&ids, object_hash)? {
            for id in &ids {
                // Corrupt indices may or may not find objects.
                file.lookup(id);
                file.lookup_prefix(Prefix::new(id, 7)?, Some(&mut (0..0)));
            }
        }
        Ok(())
    }
}
