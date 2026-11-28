mod entries_to_bytes {
    use std::io::{self, Cursor};

    use gix_pack::data::{self, input};

    #[test]
    fn eager_write_error_ends_the_batch_without_polling_input_again() -> gix_error::TestResult {
        let object_hash = crate::object_hash();
        let entry = input::Entry::from_data_obj(
            &gix_object::Data {
                kind: gix_object::Kind::Blob,
                object_hash,
                data: b"blob",
            },
            data::header::SIZE as u64,
            gix_zlib::Compression::BEST_SPEED,
        )?;
        let input = std::iter::once(Ok(entry)).chain(std::iter::from_fn(|| {
            panic!("the producer must stop reading after a write error")
        }));
        let writer = input::EntriesToBytesIter::new(
            input,
            Cursor::new([0; data::header::SIZE]),
            data::Version::V2,
            object_hash,
            || false,
        );
        let mut eager = gix_parallel::EagerIter::new(writer, 5_000, 1);
        let err = eager
            .next()
            .expect("the partial batch contains the write error")
            .expect_err("the pack entry does not fit in the output");
        assert_eq!(
            err.downcast_any_ref::<io::Error>().map(io::Error::kind),
            Some(io::ErrorKind::WriteZero),
            "the background producer returns the original write failure"
        );
        assert!(eager.next().is_none(), "the producer yields the error once");
        Ok(())
    }

    #[test]
    fn empty_pack_finalization_error_is_yielded_once() {
        let mut writer = input::EntriesToBytesIter::new(
            std::iter::empty(),
            Cursor::new([]),
            data::Version::V2,
            crate::object_hash(),
            || false,
        );
        assert!(
            writer.next().is_some_and(|entry| entry.is_err()),
            "the pack header does not fit in the output"
        );
        assert!(writer.next().is_none(), "finalization is terminal even on failure");
    }
}

mod lookup_ref_delta_objects {

    use std::sync::atomic::{AtomicUsize, Ordering};

    use gix_hash::{ObjectId, oid};
    use gix_object::Data;
    use gix_pack::data::{entry::Header, input, input::LookupRefDeltaObjectsIter};

    use crate::hex_to_id;

    const D_A: &[u8] = b"a";
    const D_B: &[u8] = b"bb";
    const D_C: &[u8] = b"ccc";
    const D_D: &[u8] = b"dddd";

    fn base() -> Header {
        Header::Blob
    }
    fn delta_ofs(offset: u64) -> Header {
        Header::OfsDelta { base_distance: offset }
    }
    fn delta_ref(id: ObjectId) -> Header {
        Header::RefDelta { base_id: id }
    }

    fn extract_delta_offset(header: Header) -> u64 {
        match header {
            Header::OfsDelta { base_distance } => base_distance,
            _ => unreachable!("this is supposed to be an offset header, was {:?}", header),
        }
    }

    fn entry(header: Header, data: &'static [u8]) -> input::Entry {
        let obj = gix_object::Data {
            kind: header.as_kind().unwrap_or(gix_object::Kind::Blob),
            object_hash: gix_testtools::object_hash(),
            data,
        };
        let mut entry = input::Entry::from_data_obj(&obj, 0, gix_zlib::Compression::BEST_SPEED).expect("valid object");
        entry.header = header;
        entry.header_size = header.size(data.len() as u64) as u16;
        entry
    }

    fn compute_offsets(mut entries: Vec<input::Entry>) -> Vec<input::Entry> {
        let mut offset = 0;
        for entry in &mut entries {
            entry.pack_offset = offset;
            offset += entry.bytes_in_pack();
        }
        entries
    }

    fn validate_pack_offsets(entries: &[input::Entry]) {
        let mut offset = 0;
        for (eid, entry) in entries.iter().enumerate() {
            assert_eq!(entry.pack_offset, offset, "invalid pack offset for entry {eid}");
            offset += entry.bytes_in_pack();
        }
    }

    fn into_results_iter(entries: Vec<input::Entry>) -> impl ExactSizeIterator<Item = gix_error::Result<input::Entry>> {
        entries.into_iter().map(Ok)
    }

    /// The kind of entry to create with [`entries_from()`].
    enum Spec {
        Base,
        RefDelta(ObjectId),
        /// An offset delta pointing to the entry at the given index.
        OfsDelta(usize),
    }

    /// Create entries from `specs` and place them right behind the pack header, as offset deltas can't point into it.
    fn entries_from(specs: &[Spec]) -> Vec<input::Entry> {
        let mut entries = Vec::<input::Entry>::new();
        let mut offset = gix_pack::data::header::SIZE as u64;
        for spec in specs {
            let header = match *spec {
                Spec::Base => base(),
                Spec::RefDelta(base_id) => delta_ref(base_id),
                Spec::OfsDelta(base_index) => delta_ofs(offset - entries[base_index].pack_offset),
            };
            let mut entry = entry(header, D_A);
            entry.pack_offset = offset;
            offset += entry.bytes_in_pack();
            entries.push(entry);
        }
        entries
    }

    /// Return the index of the entry that each offset delta in `entries` points to, after validating their pack offsets.
    fn base_indices(entries: &[input::Entry]) -> Vec<Option<usize>> {
        for pair in entries.windows(2) {
            assert_eq!(
                pair[1].pack_offset,
                pair[0].pack_offset + pair[0].bytes_in_pack(),
                "each entry starts where the previous one ends"
            );
        }
        entries
            .iter()
            .map(|entry| match entry.header {
                Header::OfsDelta { base_distance } => entry
                    .pack_offset
                    .checked_sub(base_distance)
                    .and_then(|base_offset| entries.iter().position(|e| e.pack_offset == base_offset)),
                _ => None,
            })
            .collect()
    }

    struct FindData<'a> {
        calls: &'a AtomicUsize,
        data: Option<&'a [u8]>,
    }

    impl<'a> FindData<'a> {
        fn new(data: impl Into<Option<&'a [u8]>>, calls: &'a AtomicUsize) -> Self {
            FindData {
                data: data.into(),
                calls,
            }
        }
    }

    impl gix_object::Find for FindData<'_> {
        fn try_find<'a>(&self, id: &oid, buf: &'a mut Vec<u8>) -> gix_error::Result<Option<Data<'a>>> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            if let Some(data) = self.data {
                buf.resize(data.len(), 0);
                buf.copy_from_slice(data);
                Ok(Some(gix_object::Data {
                    kind: gix_object::Kind::Blob,
                    object_hash: id.kind(),
                    data: buf.as_slice(),
                }))
            } else {
                Ok(None)
            }
        }
    }

    #[test]
    fn only_ref_deltas_are_handled() -> gix_testtools::TestResult {
        let input = compute_offsets(vec![entry(base(), D_A), entry(delta_ofs(100), D_B)]);
        let expected = input.clone();
        let actual = LookupRefDeltaObjectsIter::new(
            into_results_iter(input),
            gix_object::find::Never,
            gix_zlib::Compression::BEST_SPEED,
        )
        .collect::<std::result::Result<Vec<_>, _>>()?;
        assert_eq!(actual, expected, "it won't change the input at all");
        validate_pack_offsets(&actual);
        Ok(())
    }

    #[test]
    fn ref_deltas_have_their_base_injected_if_not_done_before_and_all_future_entries_are_offset() {
        let first_id = hex_to_id("0000000000000000000000000000000000000001");
        let second_id = hex_to_id("0000000000000000000000000000000000000002");
        let first = entry(delta_ref(first_id), D_A);

        let inserted_data = D_D;
        let mut inserted = entry(base(), inserted_data);
        let second = entry(delta_ref(second_id), D_B);
        let third_entry = entry(delta_ofs(second.bytes_in_pack()), D_C);
        let fourth_entry = entry(delta_ofs(third_entry.bytes_in_pack()), D_D);
        let fifth = entry(delta_ref(second_id), D_A);
        let input = compute_offsets(vec![first, second, third_entry, fourth_entry, fifth]);

        let calls = AtomicUsize::default();
        let input_entries = into_results_iter(input);
        let actual_size = input_entries.size_hint();
        let db = FindData::new(inserted_data, &calls);
        let iter = LookupRefDeltaObjectsIter::new(input_entries, &db, gix_zlib::Compression::BEST_SPEED);
        assert_eq!(
            iter.size_hint(),
            (actual_size.0, actual_size.1.map(|s| s * 2)),
            "size hints are estimated and the upper bound reflects the worst-case scenario for the amount of possible objects"
        );
        let actual = iter.collect::<std::result::Result<Vec<_>, _>>().unwrap();

        assert_eq!(calls.load(Ordering::Relaxed), 2, "there is only two objects to insert");
        assert_eq!(actual.len(), 7, "two object was inserted");

        assert_eq!(&actual[0], &inserted, "first object is inserted one");

        let altered = &actual[1];
        assert_eq!(
            extract_delta_offset(altered.header),
            inserted.bytes_in_pack(),
            "former first entry is now an offset delta pointing at the item before"
        );

        inserted.pack_offset = inserted.bytes_in_pack() + altered.bytes_in_pack();
        assert_eq!(&actual[2], &inserted, "third object is a newly inserted one, too");

        let altered = &actual[3];
        assert_eq!(
            extract_delta_offset(altered.header),
            inserted.bytes_in_pack(),
            "former second entry is now an offset delta pointing at the inserted item before"
        );

        let third = &actual[4];
        assert_eq!(
            extract_delta_offset(third.header),
            altered.bytes_in_pack(),
            "delta offset was adjusted to deal with change in size of predecessor(s)"
        );
        let fourth = &actual[5];
        assert_eq!(
            extract_delta_offset(fourth.header),
            third.bytes_in_pack(),
            "the fourth header base distance was adjusted accordingly"
        );

        let fifth = &actual[6];
        assert_eq!(
            fifth.pack_offset - extract_delta_offset(fifth.header),
            actual[2].pack_offset,
            "the fifth entry points exactly to the second inserted object, as objects are inserted only once"
        );

        validate_pack_offsets(&actual);
    }

    #[test]
    fn deltas_point_to_their_bases_after_many_size_changes() -> gix_testtools::TestResult {
        use Spec::*;
        for hash in [gix_hash::Kind::Sha1, gix_hash::Kind::Sha256] {
            let id = |byte: u8| ObjectId::from_bytes_or_panic(&[byte; 32][..hash.len_in_bytes()]);
            let (first_id, second_id) = (id(1), id(2));
            let input = entries_from(&[
                RefDelta(first_id), // preceded by its inserted base
                OfsDelta(0),        // the base is a rewritten ref-delta
                Base,
                RefDelta(second_id), // preceded by its inserted base
                OfsDelta(2),         // the base is located between both insertions
                RefDelta(first_id),  // reuses the first inserted base
                OfsDelta(1),         // the base is an offset delta between both insertions
                OfsDelta(5),         // the base is a ref-delta that only shrunk
                OfsDelta(7),         // the base is located behind all changes
                RefDelta(second_id), // reuses the second inserted base
            ]);
            let calls = AtomicUsize::default();
            let db = FindData::new(D_D, &calls);
            let actual =
                LookupRefDeltaObjectsIter::new(into_results_iter(input), &db, gix_zlib::Compression::BEST_SPEED)
                    .collect::<std::result::Result<Vec<_>, _>>()?;

            assert_eq!(
                calls.load(Ordering::Relaxed),
                2,
                "{hash}: each base is looked up and inserted only once"
            );
            #[rustfmt::skip]
            let expected = [
                None, Some(0), Some(1), None, None, Some(4), Some(3), Some(0), Some(2), Some(7), Some(9), Some(4),
            ];
            assert_eq!(
                base_indices(&actual),
                expected,
                "{hash}: ref-deltas point to their inserted base, offset deltas to the entry they pointed to initially"
            );
        }
        Ok(())
    }

    #[test]
    fn null_ids_are_looked_up_like_any_other_base() -> gix_testtools::TestResult {
        use Spec::*;
        let input = entries_from(&[
            RefDelta(hex_to_id("0000000000000000000000000000000000000001")),
            RefDelta(gix_hash::Kind::Sha1.null()),
        ]);
        let calls = AtomicUsize::default();
        let db = FindData::new(D_D, &calls);
        let actual = LookupRefDeltaObjectsIter::new(into_results_iter(input), &db, gix_zlib::Compression::BEST_SPEED)
            .collect::<std::result::Result<Vec<_>, _>>()?;

        assert_eq!(calls.load(Ordering::Relaxed), 2, "both bases are looked up");
        assert_eq!(
            base_indices(&actual),
            [None, Some(0), None, Some(2)],
            "each ref-delta points to its own inserted base"
        );
        Ok(())
    }

    #[test]
    fn invalid_ofs_delta_base_distance_is_reported_after_base_insertion() {
        let mut diagnostics = Vec::new();
        for distance in [0, u64::MAX] {
            let input = compute_offsets(vec![
                entry(delta_ref(gix_hash::Kind::Sha1.null()), D_A),
                entry(delta_ofs(distance), D_B),
            ]);
            let calls = AtomicUsize::default();
            let db = FindData::new(D_D, &calls);

            let result =
                LookupRefDeltaObjectsIter::new(into_results_iter(input), &db, gix_zlib::Compression::BEST_SPEED)
                    .collect::<std::result::Result<Vec<_>, _>>();

            let err = result.expect_err("zero and out-of-bounds base distances must be rejected");
            diagnostics.push(gix_testtools::redact_debug_snapshot(&err, &[]));
            assert!(
                err.is_corrupted(),
                "zero and out-of-bounds base distances are rejected as corrupt pack data"
            );
        }
        insta::assert_debug_snapshot!(diagnostics, "invalid ofs delta base distance is reported after base insertion", @"
        [
            The OFS_DELTA base distance 0 is invalid for pack offset 30,
            The OFS_DELTA base distance 18446744073709551615 is invalid for pack offset 30,
        ]
        ");
    }

    #[test]
    fn missing_bases_are_left_for_in_pack_resolution() {
        let input = compute_offsets(vec![
            entry(delta_ref(gix_hash::Kind::Sha1.null()), D_A),
            entry(base(), D_B),
        ]);
        let expected = input.clone();
        let calls = AtomicUsize::default();
        let db = FindData::new(None, &calls);
        let result = LookupRefDeltaObjectsIter::new(into_results_iter(input), &db, gix_zlib::Compression::BEST_SPEED)
            .collect::<std::result::Result<Vec<_>, _>>()
            .expect("missing objects may be in the pack itself");
        assert_eq!(calls.load(Ordering::Relaxed), 1, "it tries to lookup the object");
        assert_eq!(result, expected, "the unresolved ref-delta is unchanged");
    }

    #[test]
    fn inner_errors_are_passed_on() {
        use gix_error::ErrorExt;

        let object_id = gix_hash::Kind::Sha1.null();
        let input = vec![
            Ok(entry(base(), D_A)),
            Err(gix_error::not_found(format!("The object {object_id} could not be decoded or wasn't found")).raise()),
            Ok(entry(base(), D_B)),
        ];
        let actual = LookupRefDeltaObjectsIter::new(
            input.into_iter(),
            gix_object::find::Never,
            gix_zlib::Compression::BEST_SPEED,
        )
        .collect::<Vec<_>>();
        assert_eq!(
            actual[0].as_ref().expect("first entry passes through"),
            &entry(base(), D_A)
        );
        insta::assert_debug_snapshot!(gix_testtools::redact_debug_snapshot(&(actual[1]
                .as_ref()
                .expect_err("the inner error passes through")), &[]), "inner errors are passed on", @"The object Oid(1) could not be decoded or wasn't found");
        assert_eq!(
            actual[2].as_ref().expect("last entry passes through"),
            &entry(base(), D_B)
        );
    }

    #[test]
    fn size_hint_does_not_overflow() {
        struct MaxSizeHint;

        impl Iterator for MaxSizeHint {
            type Item = gix_error::Result<input::Entry>;

            fn next(&mut self) -> Option<Self::Item> {
                None
            }

            fn size_hint(&self) -> (usize, Option<usize>) {
                (usize::MAX, Some(usize::MAX))
            }
        }

        let iter =
            LookupRefDeltaObjectsIter::new(MaxSizeHint, gix_object::find::Never, gix_zlib::Compression::BEST_SPEED);
        assert_eq!(
            iter.size_hint(),
            (usize::MAX, Some(usize::MAX)),
            "doubling the upper bound must saturate"
        );
    }

    #[test]
    fn ofs_deltas_are_adjusted_if_size_changes_cancel_each_other_out() -> gix_error::TestResult {
        let hash_kind = gix_testtools::object_hash();
        let in_pack_base = entry(base(), D_C);
        let ref_delta = entry(delta_ref(hash_kind.null()), D_A);
        let ofs_delta = entry(delta_ofs(ref_delta.bytes_in_pack()), D_B);
        let mut unchanged_delta = entry(
            delta_ofs(in_pack_base.bytes_in_pack() + ref_delta.bytes_in_pack() + ofs_delta.bytes_in_pack()),
            D_D,
        );
        unchanged_delta.crc32 = None;
        let mut input = compute_offsets(vec![in_pack_base, ref_delta, ofs_delta, unchanged_delta]);
        for entry in &mut input {
            entry.pack_offset += gix_pack::data::header::SIZE as u64;
        }

        // Stored uncompressed, this base adds as many bytes as are saved by turning its ref-delta into an offset delta.
        let base_data = match hash_kind {
            #[cfg(feature = "sha1")]
            gix_hash::Kind::Sha1 => b"1234567".as_slice(),
            #[cfg(feature = "sha256")]
            gix_hash::Kind::Sha256 => b"123456789012345678".as_slice(),
            _ => unreachable!("unsupported hash kind: {hash_kind:?}"),
        };
        let calls = AtomicUsize::default();
        let db = FindData::new(base_data, &calls);
        let actual = LookupRefDeltaObjectsIter::new(into_results_iter(input.clone()), &db, gix_zlib::Compression::NONE)
            .collect::<std::result::Result<Vec<_>, _>>()?;

        assert_eq!(
            actual.len(),
            input.len() + 1,
            "external base was inserted before its delta"
        );
        assert_eq!(
            actual[3].pack_offset, input[2].pack_offset,
            "the offset delta does not move when the size changes before it cancel out"
        );
        assert_eq!(
            actual[3].pack_offset - extract_delta_offset(actual[3].header),
            actual[2].pack_offset,
            "the offset delta must still target the rewritten delta rather than the inserted base"
        );
        assert_eq!(
            actual[4], input[3],
            "the delta whose base and offset stay put keeps its original header and CRC state"
        );
        Ok(())
    }
}
