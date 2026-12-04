mod hex_output {
    use crate::hex_to_id;

    #[test]
    fn writes_only_the_significant_hex_digits() -> gix_testtools::TestResult {
        let prefix = gix_hash::Prefix::new(&hex_to_id("abcdefabcdefabcdefabcdefabcdefabcdefabcd"), 7)?;
        let mut buf = [0xa5; 10];
        assert_eq!(
            prefix.hex_to_buf(&mut buf),
            "abcdefa",
            "odd prefix encodes only the significant digits"
        );
        assert!(
            buf[7..].iter().all(|&b| b == 0xa5),
            "unused trailing bytes in the caller buffer remain untouched"
        );
        assert_eq!(prefix.to_string(), "abcdefa");

        let mut written = Vec::new();
        prefix.write_hex_to(&mut written)?;
        assert_eq!(written, b"abcdefa");

        for id_hex in [
            "0123456789abcdef123456789abcdef123456789",
            #[cfg(feature = "sha256")]
            "0123456789abcdef123456789abcdef1234567890123456789abcdef12345678",
        ] {
            let id = hex_to_id(id_hex);
            let empty = id.to_prefix(0..0);
            let mut empty_buf = [];
            assert_eq!(
                empty.hex_to_buf(&mut empty_buf),
                "",
                "empty prefix succeeds with an empty buffer"
            );

            for hex_len in gix_hash::Prefix::MIN_HEX_LEN..=id.kind().len_in_hex() {
                let prefix = gix_hash::Prefix::new(&id, hex_len)?;
                let expected = &id_hex[..hex_len];
                let mut exact = vec![0xa5; hex_len];
                assert_eq!(
                    prefix.hex_to_buf(&mut exact),
                    expected,
                    "prefix of length {hex_len} fits an exact-size buffer"
                );
                assert_eq!(
                    prefix.to_string(),
                    expected,
                    "Display matches hex_to_buf for prefix length {hex_len}"
                );
                assert!(prefix == expected, "prefix compares equal to its exact hex text");
            }
        }
        Ok(())
    }

    #[test]
    #[should_panic(expected = "buffer size must be at least `hex_len` bytes")]
    fn panics_when_buffer_is_too_small_for_odd_prefix() {
        let prefix = gix_hash::Prefix::new(&hex_to_id("abcdefabcdefabcdefabcdefabcdefabcdefabcd"), 7)
            .expect("valid prefix length");
        let mut too_small = [0; 6];
        let _ = prefix.hex_to_buf(&mut too_small);
    }
}

mod cmp_oid {
    use std::cmp::Ordering;

    use crate::hex_to_id;

    #[test]
    fn it_detects_inequality_sha1() {
        let prefix = gix_hash::Prefix::new(&hex_to_id("b920bbb055e1efb9080592a409d3975738b6efb3"), 7).unwrap();
        assert_eq!(
            prefix.cmp_oid(&hex_to_id("a920bbb055e1efb9080592a409d3975738b6efb3")),
            Ordering::Greater
        );
        assert_eq!(
            prefix.cmp_oid(&hex_to_id("b920bbf055e1efb9080592a409d3975738b6efb3")),
            Ordering::Less
        );
        assert_eq!(prefix.to_string(), "b920bbb");
    }

    #[test]
    #[cfg(feature = "sha256")]
    fn it_detects_inequality_sha256() {
        let prefix = gix_hash::Prefix::new(
            &hex_to_id("b920bbb055e1efb9080592a409d3975738b6efb338b6efb338b6efb338b6efb3"),
            7,
        )
        .unwrap();
        assert_eq!(
            prefix.cmp_oid(&hex_to_id(
                "a920bbb055e1efb9080592a409d3975738b6efb338b6efb338b6efb338b6efb3"
            )),
            Ordering::Greater
        );
        assert_eq!(
            prefix.cmp_oid(&hex_to_id(
                "b920bbf055e1efb9080592a409d3975738b6efb338b6efb338b6efb338b6efb3"
            )),
            Ordering::Less
        );
        assert_eq!(prefix.to_string(), "b920bbb");
    }

    #[test]
    #[cfg(all(feature = "sha1", feature = "sha256"))]
    fn it_detects_inequality_sha1_and_sha256() {
        let len = 7;
        let prefix_sha1 = gix_hash::Prefix::new(&hex_to_id("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"), len).unwrap();
        let prefix_sha256 = gix_hash::Prefix::new(
            &hex_to_id("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
            len,
        )
        .unwrap();
        assert_eq!(
            prefix_sha256.cmp(&prefix_sha1),
            Ordering::Greater,
            "prefixes of larger hashes are always larger"
        );
        assert_eq!(
            prefix_sha1.to_string(),
            prefix_sha256.to_string(),
            "even though they look the same"
        );
    }

    #[test]
    fn it_detects_equality_sha1() {
        let id = hex_to_id("a920bbb055e1efb9080592a409d3975738b6efb3");
        let prefix = gix_hash::Prefix::new(&id, 6).unwrap();
        assert_eq!(prefix.cmp_oid(&id), Ordering::Equal);
        assert_eq!(
            prefix.cmp_oid(&hex_to_id("a920bbffffffffffffffffffffffffffffffffff")),
            Ordering::Equal
        );
        assert_eq!(prefix.to_string(), "a920bb");
    }

    #[test]
    #[cfg(feature = "sha256")]
    fn it_detects_equality_sha256() {
        let id = hex_to_id("a920bbb055e1efb9080592a409d3975738b6efb338b6efb338b6efb338b6efb3");
        let prefix = gix_hash::Prefix::new(&id, 6).unwrap();
        assert_eq!(prefix.cmp_oid(&id), Ordering::Equal);

        let sha1 = hex_to_id("a920bbffffffffffffffffffffffffffffffffff");
        assert_eq!(
            prefix.cmp_oid(&sha1),
            Ordering::Equal,
            "cmp_oid specifies that it only looks at the prefix, ignoring everything past that.\
            This is why it compares against a sha1 as well, which shouldn't matter in practice."
        );

        let sha256 = hex_to_id("a920bbffffffffffffffffffffffffffffffffffffffffffffffffffffffffff");
        assert_eq!(prefix.cmp_oid(&sha256), Ordering::Equal);
        assert_eq!(prefix.to_string(), "a920bb");
    }

    #[test]
    #[cfg(all(feature = "sha1", feature = "sha256"))]
    fn sha256_prefix_longer_than_sha1_candidate() -> gix_testtools::TestResult {
        let id = hex_to_id("a920bbb055e1efb9080592a409d3975738b6efb3000000000000000000000000");
        let candidates = [
            hex_to_id("a920bbb055e1efb9080592a409d3975738b6efb2"),
            hex_to_id("a920bbb055e1efb9080592a409d3975738b6efb3"),
            hex_to_id("a920bbb055e1efb9080592a409d3975738b6efb4"),
        ];
        for hex_len in 41..=64 {
            let prefix = gix_hash::Prefix::new(&id, hex_len)?;
            assert_eq!(
                candidates.map(|id| prefix.cmp_oid(&id)),
                [Ordering::Greater, Ordering::Greater, Ordering::Less],
                "at {hex_len} digits, shared digits determine order; a tie sorts the longer prefix later"
            );
        }
        Ok(())
    }
}

mod new {
    use std::cmp::Ordering;

    use gix_hash::{Kind, ObjectId};

    use crate::hex_to_id;

    #[test]
    fn various_valid_inputs_sha1() {
        let oid_hex = "abcdefabcdefabcdefabcdefabcdefabcdefabcd";
        let oid = hex_to_id(oid_hex);

        for hex_len in 4..oid.kind().len_in_hex() {
            let mut expected = String::from(&oid_hex[..hex_len]);
            let num_of_zeros = oid.kind().len_in_hex() - hex_len;
            expected.extend(std::iter::repeat_n('0', num_of_zeros));
            let prefix = gix_hash::Prefix::new(&oid, hex_len).unwrap();
            assert_eq!(prefix.as_oid().to_hex().to_string(), expected, "{hex_len}");
            assert_eq!(prefix.hex_len(), hex_len);
            assert_eq!(prefix.cmp_oid(&oid), Ordering::Equal);
        }
    }

    #[test]
    #[cfg(feature = "sha256")]
    fn various_valid_inputs_sha256() {
        let oid_hex = "abcdefabcdefabcdefabcdefabcdefabcdefabcdedabcdedabcdedabcdedabcd";
        let oid = hex_to_id(oid_hex);

        for hex_len in 4..oid.kind().len_in_hex() {
            let mut expected = String::from(&oid_hex[..hex_len]);
            let num_of_zeros = oid.kind().len_in_hex() - hex_len;
            expected.extend(std::iter::repeat_n('0', num_of_zeros));
            let prefix = gix_hash::Prefix::new(&oid, hex_len).unwrap();
            assert_eq!(prefix.as_oid().to_hex().to_string(), expected, "{hex_len}");
            assert_eq!(prefix.hex_len(), hex_len);
            assert_eq!(prefix.cmp_oid(&oid), Ordering::Equal);
        }
    }

    #[test]
    fn errors_if_hex_len_is_longer_than_oid_len_in_hex() {
        let kind = Kind::Sha1;
        insta::assert_debug_snapshot!(gix_hash::Prefix::new(&ObjectId::null(kind), kind.len_in_hex() + 1)
                .expect_err("errors if hex len is longer than oid len in hex"), "errors if hex len is longer than oid len in hex", @"An object of kind sha1 cannot be larger than 40 in hex, but 41 was requested");
    }

    #[test]
    fn errors_if_hex_len_is_too_short() {
        let kind = Kind::Sha1;
        insta::assert_debug_snapshot!(gix_hash::Prefix::new(&ObjectId::null(kind), 3).expect_err("errors if hex len is too short"), "errors if hex len is too short", @"The minimum hex length of a short object id is 4, got 3");
    }
}

mod try_from {
    use std::cmp::Ordering;

    use gix_hash::Prefix;

    use crate::hex_to_id;

    #[test]
    fn id_6_chars() {
        let oid_hex = "abcdefabcdefabcdefabcdefabcdefabcdefabcd";
        let input = "abcdef";

        let expected = hex_to_id(oid_hex);
        let actual = Prefix::try_from(input).expect("No errors");
        assert_eq!(actual.cmp_oid(&expected), Ordering::Equal);
    }

    #[test]
    fn id_7_chars() {
        let oid_hex = "abcdefabcdefabcdefabcdefabcdefabcdefabcd";
        let input = "abcdefa";

        let expected = hex_to_id(oid_hex);
        let actual = Prefix::try_from(input).expect("No errors");
        assert_eq!(actual.cmp_oid(&expected), Ordering::Equal);
    }
    #[test]
    fn id_to_short() {
        let input = "ab";
        let actual = Prefix::try_from(input).unwrap_err();
        assert_eq!(
            actual.to_string(),
            "The minimum hex length of a short object id is 4, got 2"
        );
    }

    #[test]
    #[cfg(all(not(feature = "sha256"), feature = "sha1"))]
    fn id_too_long() {
        let input = "abcdefabcdefabcdefabcdefabcdefabcdefabcd123123123123123123";
        let actual = Prefix::try_from(input).unwrap_err();
        assert_eq!(
            actual.to_string(),
            "An id cannot be larger than 40 chars in hex, but 58 was requested"
        );
    }

    #[test]
    fn id_always_too_long() {
        let input = "abcdefabcdefabcdefabcdefabcdefabcdefabcd123123123123123123123123123123";
        let actual = Prefix::try_from(input).unwrap_err();
        assert_eq!(
            actual.to_string(),
            format!(
                "An id cannot be larger than {} chars in hex, but 70 was requested",
                gix_hash::Kind::longest().len_in_hex()
            )
        );
    }

    #[test]
    fn invalid_chars() {
        let input = "abcdfOsd";
        let actual = Prefix::try_from(input).unwrap_err();
        assert_eq!(actual.to_string(), "Invalid hex character");
    }
}

mod from_hex_nonempty {
    use std::cmp::Ordering;

    use gix_hash::Prefix;

    use crate::hex_to_id;

    #[test]
    fn id_6_chars() {
        let oid_hex = "abcdefabcdefabcdefabcdefabcdefabcdefabcd";
        let input = "abcdef";

        let expected = hex_to_id(oid_hex);
        let actual = Prefix::from_hex_nonempty(input).expect("No errors");
        assert_eq!(actual.cmp_oid(&expected), Ordering::Equal);
    }

    #[test]
    fn id_7_chars() {
        let oid_hex = "abcdefabcdefabcdefabcdefabcdefabcdefabcd";
        let input = "abcdefa";

        let expected = hex_to_id(oid_hex);
        let actual = Prefix::from_hex_nonempty(input).expect("No errors");
        assert_eq!(actual.cmp_oid(&expected), Ordering::Equal);
    }

    #[test]
    fn id_2_chars_and_less() {
        let oid_hex = "abcdefabcdefabcdefabcdefabcdefabcdefabcd";

        let oid = hex_to_id(oid_hex);
        let actual = Prefix::from_hex_nonempty("ab").expect("no errors");
        assert_eq!(actual.cmp_oid(&oid), Ordering::Equal);

        let actual = Prefix::from_hex_nonempty("a").expect("no errors");
        assert_eq!(actual.cmp_oid(&oid), Ordering::Equal);
    }

    #[test]
    fn id_empty() {
        let input = "";
        let actual = Prefix::from_hex_nonempty(input).unwrap_err();
        assert_eq!(
            actual.to_string(),
            "The minimum hex length of a short object id is 4, got 0"
        );
    }

    #[test]
    #[cfg(all(not(feature = "sha256"), feature = "sha1"))]
    fn id_too_long() {
        let input = "abcdefabcdefabcdefabcdefabcdefabcdefabcd123123123123123123";
        let actual = Prefix::from_hex_nonempty(input).unwrap_err();
        assert_eq!(
            actual.to_string(),
            "An id cannot be larger than 40 chars in hex, but 58 was requested"
        );
    }

    #[test]
    fn id_always_too_long() {
        let input = "abcdefabcdefabcdefabcdefabcdefabcdefabcd123123123123123123123123123123";
        let actual = Prefix::from_hex_nonempty(input).unwrap_err();
        assert_eq!(
            actual.to_string(),
            format!(
                "An id cannot be larger than {} chars in hex, but 70 was requested",
                gix_hash::Kind::longest().len_in_hex()
            )
        );
    }
}

mod reverse_hex {
    use std::cmp::Ordering;

    use gix_hash::{ChangeId, Prefix};

    #[test]
    fn matches_change_ids_at_odd_nibbles() -> gix_testtools::TestResult {
        let full = "zzyxwvutsrqponmlkzyxwvutsrqponmlkzyxwvut";
        let change_id = ChangeId::from_reverse_hex(full.as_bytes())?;
        let prefix = Prefix::from_reverse_hex_nonempty("zzy")?;

        assert_eq!(prefix.cmp_oid(&change_id), Ordering::Equal, "zzy matches zzyx...");
        assert_eq!(prefix.to_reverse_hex().to_string(), "zzy");
        assert_eq!(Prefix::from(change_id).to_reverse_hex().to_string(), full);
        Ok(())
    }

    #[test]
    fn validates_reverse_hex_like_forward_hex() -> gix_testtools::TestResult {
        insta::assert_debug_snapshot!(Prefix::from_reverse_hex("zzy")
                .expect_err("three digits are below the safe minimum"), "validates reverse hex like forward hex", @"The minimum hex length of a short object id is 4, got 3");
        let prefix = Prefix::from_reverse_hex("ZZYX")?;
        assert_eq!(
            prefix.to_reverse_hex().to_string(),
            "zzyx",
            "output is canonical lowercase"
        );
        insta::assert_debug_snapshot!(Prefix::from_reverse_hex_nonempty("jj")
                .expect_err("j is outside the reverse alphabet"), "validates reverse hex like forward hex", @"Invalid hex character");
        Ok(())
    }
}

#[cfg(feature = "serde")]
#[test]
fn serde_rejects_lengths_beyond_digest_and_preserves_short_prefixes() -> gix_error::TestResult {
    use gix_hash::{Kind, ObjectId, Prefix};

    for id_hex in [
        #[cfg(feature = "sha1")]
        "0123456789abcdef123456789abcdef123456789",
        #[cfg(feature = "sha256")]
        "0123456789abcdef123456789abcdef1234567890123456789abcdef12345678",
    ] {
        let id = ObjectId::from_hex(id_hex.as_bytes())?;
        let max_len = id_hex.len();
        let raw_prefix = |hex_len| serde_json::json!({ "bytes": id, "hex_len": hex_len });
        let mut buf = Kind::hex_buf();

        for hex_len in [0, 1, 3, 7, max_len] {
            let prefix: Prefix = serde_json::from_value(raw_prefix(hex_len))?;
            assert_eq!(prefix.hex_len(), hex_len, "deserialization preserves the length");
            assert_eq!(
                prefix.hex_to_buf(&mut buf),
                &id_hex[..hex_len],
                "the deserialized prefix renders exactly {hex_len} digits"
            );
        }

        serde_json::from_value::<Prefix>(raw_prefix(max_len + 1))
            .expect_err("a prefix cannot be longer than its digest");
    }
    Ok(())
}
