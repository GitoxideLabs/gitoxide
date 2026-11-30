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
mod serde_deserialize {
    use serde::Deserialize as _;
    use serde::de::{self, IntoDeserializer as _, value::Error as ValueError};

    use gix_hash::{ObjectId, Prefix};

    struct ObjectIdDeserializer(ObjectId);

    impl<'de> de::Deserializer<'de> for ObjectIdDeserializer {
        type Error = ValueError;

        fn deserialize_any<V: de::Visitor<'de>>(self, _visitor: V) -> Result<V::Value, Self::Error> {
            Err(de::Error::custom("expected enum"))
        }

        fn deserialize_enum<V: de::Visitor<'de>>(
            self,
            _name: &'static str,
            _variants: &'static [&'static str],
            visitor: V,
        ) -> Result<V::Value, Self::Error> {
            visitor.visit_enum(self)
        }

        serde::forward_to_deserialize_any! {
            bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
            bytes byte_buf option unit unit_struct newtype_struct seq tuple
            tuple_struct map struct identifier ignored_any
        }
    }

    impl<'de> de::EnumAccess<'de> for ObjectIdDeserializer {
        type Error = ValueError;
        type Variant = Self;

        fn variant_seed<V: de::DeserializeSeed<'de>>(self, seed: V) -> Result<(V::Value, Self::Variant), Self::Error> {
            let name = match self.0.kind() {
                #[cfg(feature = "sha1")]
                gix_hash::Kind::Sha1 => "Sha1",
                #[cfg(feature = "sha256")]
                gix_hash::Kind::Sha256 => "Sha256",
                other => unreachable!("unsupported hash kind: {other:?}"),
            };
            let variant = seed.deserialize(name.into_deserializer())?;
            Ok((variant, self))
        }
    }

    impl<'de> de::VariantAccess<'de> for ObjectIdDeserializer {
        type Error = ValueError;

        fn unit_variant(self) -> Result<(), Self::Error> {
            Err(de::Error::custom("expected newtype variant"))
        }

        fn newtype_variant_seed<T: de::DeserializeSeed<'de>>(self, seed: T) -> Result<T::Value, Self::Error> {
            seed.deserialize(de::value::SeqDeserializer::new(self.0.as_slice().iter().copied()))
        }

        fn tuple_variant<V: de::Visitor<'de>>(self, _len: usize, _visitor: V) -> Result<V::Value, Self::Error> {
            Err(de::Error::custom("expected newtype variant"))
        }

        fn struct_variant<V: de::Visitor<'de>>(
            self,
            _fields: &'static [&'static str],
            _visitor: V,
        ) -> Result<V::Value, Self::Error> {
            Err(de::Error::custom("expected newtype variant"))
        }
    }

    struct PrefixDeserializer {
        bytes: ObjectId,
        hex_len: usize,
    }

    struct PrefixMapAccess {
        bytes: Option<ObjectId>,
        hex_len: Option<usize>,
        next_field: u8,
    }

    impl<'de> de::MapAccess<'de> for PrefixMapAccess {
        type Error = ValueError;

        fn next_key_seed<K: de::DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>, Self::Error> {
            match self.next_field {
                0 => {
                    self.next_field = 1;
                    seed.deserialize("bytes".into_deserializer()).map(Some)
                }
                1 => {
                    self.next_field = 2;
                    seed.deserialize("hex_len".into_deserializer()).map(Some)
                }
                _ => Ok(None),
            }
        }

        fn next_value_seed<V: de::DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, Self::Error> {
            match self.next_field {
                1 => seed.deserialize(ObjectIdDeserializer(self.bytes.take().expect("bytes field once"))),
                2 => seed.deserialize(self.hex_len.take().expect("hex_len field once").into_deserializer()),
                _ => Err(de::Error::custom("unexpected map field")),
            }
        }
    }

    impl<'de> de::Deserializer<'de> for PrefixDeserializer {
        type Error = ValueError;

        fn deserialize_any<V: de::Visitor<'de>>(self, _visitor: V) -> Result<V::Value, Self::Error> {
            Err(de::Error::custom("expected Prefix struct"))
        }

        fn deserialize_struct<V: de::Visitor<'de>>(
            self,
            name: &'static str,
            _fields: &'static [&'static str],
            visitor: V,
        ) -> Result<V::Value, Self::Error> {
            assert_eq!(
                name, "Prefix",
                "deserialization must preserve the canonical Prefix struct name"
            );
            visitor.visit_map(PrefixMapAccess {
                bytes: Some(self.bytes),
                hex_len: Some(self.hex_len),
                next_field: 0,
            })
        }

        serde::forward_to_deserialize_any! {
            bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
            bytes byte_buf option unit unit_struct newtype_struct seq tuple
            tuple_struct map enum identifier ignored_any
        }
    }

    #[test]
    fn rejects_lengths_beyond_digest_and_preserves_short_prefixes() -> gix_testtools::TestResult {
        for id_hex in [
            #[cfg(feature = "sha1")]
            "0123456789abcdef123456789abcdef123456789",
            #[cfg(feature = "sha256")]
            "0123456789abcdef123456789abcdef1234567890123456789abcdef12345678",
        ] {
            let id = ObjectId::from_hex(id_hex.as_bytes())?;
            let max_len = id.kind().len_in_hex();

            for hex_len in [0, 1, 3, 7, max_len] {
                let prefix = Prefix::deserialize(PrefixDeserializer { bytes: id, hex_len })?;
                assert_eq!(
                    prefix.hex_len(),
                    hex_len,
                    "deserialized prefix preserves valid hex_len {hex_len}"
                );
                let mut buf = gix_hash::Kind::hex_buf();
                assert_eq!(
                    prefix.hex_to_buf(&mut buf),
                    &id_hex[..hex_len],
                    "hex_to_buf outputs exactly {hex_len} digits for deserialized prefix"
                );
            }

            let invalid = Prefix::deserialize(PrefixDeserializer {
                bytes: id,
                hex_len: max_len + 1,
            });
            assert!(
                invalid.is_err(),
                "deserialization must reject hex_len {} exceeding digest max {max_len}",
                max_len + 1
            );
        }
        Ok(())
    }
}
