use gix_error::{Result, message};
use std::{hash, ops::Range};

use crate::{Kind, ObjectId, Prefix};

#[cfg(feature = "sha1")]
use crate::{EMPTY_BLOB_SHA1, EMPTY_TREE_SHA1, SIZE_OF_SHA1_DIGEST};

#[cfg(feature = "sha256")]
use crate::{EMPTY_BLOB_SHA256, EMPTY_TREE_SHA256, SIZE_OF_SHA256_DIGEST};

/// A hash identifying an object, usually borrowed from another value.
///
/// An `&oid` value is a reference to the bytes of an object hash. For example,
/// [`gix::Repository::find_commit`] takes an `&oid` to identify the commit, and
/// [`gix::Repository::tree_index_status`] takes an '&oid' to identify the tree to be
/// compared with the index.
///
/// The `oid` type itself is unsized, so functions work with `&oid`, rather than
/// using the type directly. Think of `&oid` as analogous to `&str`: it's a
/// wrapper around a `[u8]` byte slice that says how the bytes should be
/// interpreted.
///
/// An [`ObjectId`] dereferences to an `oid`. If you need to go in the other
/// direction, `ObjectId` implements `From<&oid>`.
///
/// [`gix::Repository::find_commit`]: ../gix/struct.Repository.html#method.find_commit
/// [`gix::Repository::tree_index_status`]: ../gix/struct.Repository.html#method.tree_index_status
///
/// # Future Proofing
///
/// In case we wish to support multiple hashes with the same length we cannot discriminate
/// using the slice length anymore. To make that work, we will use the high bits of the
/// internal `bytes` slice length (a fat pointer, pointing to data and its length in bytes)
/// to encode additional information. Before accessing or returning the bytes, a new adjusted
/// slice will be constructed, while the high bits will be used to help resolving the
/// hash [`kind()`][oid::kind()].
/// We expect to have quite a few bits available for such 'conflict resolution' as most hashes aren't longer
/// than 64 bytes.
#[derive(PartialEq, Eq, Ord, PartialOrd)]
#[repr(transparent)]
#[expect(non_camel_case_types, reason = "the name mirrors 'str'")]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct oid {
    bytes: [u8],
}

// False positive:
// Using an automatic implementation of `Hash` for `oid` would lead to
// it attempting to hash the length of the slice first. On 32 bit systems
// this can lead to issues with the custom `gix_hashtable` `Hasher` implementation,
// and it currently ends up being discarded there anyway.
impl hash::Hash for oid {
    fn hash<H: hash::Hasher>(&self, state: &mut H) {
        state.write(self.as_bytes());
    }
}

/// A utility able to format itself with the given number of characters in hex.
#[derive(PartialEq, Eq, Hash, Ord, PartialOrd)]
pub struct HexDisplay<'a> {
    inner: &'a oid,
    hex_len: usize,
}

impl std::fmt::Display for HexDisplay<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut hex = Kind::hex_buf();
        let hex = faster_hex::Hex::new(self.inner.as_bytes())
            .leading_digits(self.hex_len)
            .encode_to(&mut hex)
            .expect("buffer fits the longest supported hash kind");
        f.write_str(hex)
    }
}

impl std::fmt::Debug for HexDisplay<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "\"{self}\"")
    }
}

impl HexDisplay<'_> {
    pub(crate) fn eq_str(&self, other: &str) -> bool {
        let full_len = self.inner.as_bytes().len() * 2;
        let len = self.hex_len.min(full_len);
        if other.len() != len {
            return false;
        }
        if len == full_len {
            return self.inner.eq_str(other);
        }
        let mut hex = Kind::hex_buf();
        let hex = faster_hex::Hex::new(self.inner.as_bytes())
            .leading_digits(len)
            .encode_to(&mut hex)
            .expect("buffer fits the longest supported hash kind");
        hex == other
    }
}

// Keep this directional as truncated displays aren't uniquely identified by their text.
impl_partial_eq_str_one_way!(HexDisplay<'_>);

impl std::fmt::Debug for oid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}({})",
            match self.kind() {
                #[cfg(feature = "sha1")]
                Kind::Sha1 => "Sha1",
                #[cfg(feature = "sha256")]
                Kind::Sha256 => "Sha256",
            },
            self.to_hex(),
        )
    }
}

/// Conversion
impl oid {
    /// Try to create a shared object id from a slice of bytes representing a hash `digest`
    #[inline]
    pub fn try_from_bytes(digest: &[u8]) -> Result<&Self> {
        match digest.len() {
            #[cfg(feature = "sha1")]
            SIZE_OF_SHA1_DIGEST => Ok(Self::from_bytes(digest)),
            #[cfg(feature = "sha256")]
            SIZE_OF_SHA256_DIGEST => Ok(Self::from_bytes(digest)),
            len => Err(message!("Cannot instantiate git hash from a digest of length {len}").validation_error()),
        }
    }

    /// Create an `oid` from the input `value` slice without performing any length check.
    /// Use only once you are sure that `value` is a hash of valid length, or panics will occur on most uses.
    pub fn from_bytes_unchecked(value: &[u8]) -> &Self {
        Self::from_bytes(value)
    }

    /// Only from code that statically assures correct sizes using array conversions.
    #[inline]
    pub(crate) fn from_bytes(value: &[u8]) -> &Self {
        // SAFETY: `oid` is `#[repr(transparent)]` over `[u8]`, so both have the same layout, and the
        //         pointer cast keeps the slice length as metadata. The returned reference borrows `value`.
        //         An unexpected length is memory-safe; `kind()` panics on it.
        #[expect(unsafe_code)]
        unsafe {
            &*(std::ptr::from_ref::<[u8]>(value) as *const oid)
        }
    }
}

/// Access
impl oid {
    /// The kind of hash used for this instance.
    #[inline]
    pub fn kind(&self) -> Kind {
        Kind::from_len_in_bytes(self.bytes.len())
    }

    /// The first byte of the hash, commonly used to partition a set of object ids.
    #[inline]
    pub fn first_byte(&self) -> u8 {
        self.bytes[0]
    }

    /// Interpret this object id as raw byte slice.
    #[inline]
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Return a type which can display itself in hexadecimal form with the `len` amount of characters.
    #[gix_macros::unstable(since = "2021-12-21")]
    #[inline]
    pub fn to_hex_with_len(&self, len: usize) -> HexDisplay<'_> {
        HexDisplay {
            inner: self,
            hex_len: len,
        }
    }

    /// Return a type which displays this `oid` as hex in full.
    #[gix_macros::unstable(since = "2020-07-16")]
    #[inline]
    pub fn to_hex(&self) -> HexDisplay<'_> {
        HexDisplay {
            inner: self,
            hex_len: self.bytes.len() * 2,
        }
    }

    /// Return the bytes in `range` as a standalone, byte-aligned [`Prefix`].
    ///
    /// The range addresses raw hash bytes, not hexadecimal digits. Thus, each selected byte contributes two hexadecimal
    /// digits to the returned prefix. The selected bytes become the beginning of the prefix, independently of where they
    /// occurred in this object ID.
    ///
    /// # Panics
    ///
    /// If `range` is out of bounds or has its start after its end.
    #[inline]
    pub fn to_prefix(&self, range: Range<usize>) -> Prefix {
        let selected = &self.bytes[range];
        let mut bytes = ObjectId::null(self.kind());
        bytes.as_mut_slice()[..selected.len()].copy_from_slice(selected);
        Prefix {
            bytes,
            hex_len: selected.len() * 2,
        }
    }

    /// Write ourselves to the `out` in hexadecimal notation, returning the hex-string ready for display.
    ///
    /// # Panics
    ///
    /// If the buffer isn't big enough to hold twice as many bytes as the current binary size.
    #[inline]
    #[must_use]
    pub fn hex_to_buf<'a>(&self, buf: &'a mut [u8]) -> &'a mut str {
        let num_hex_bytes = self.bytes.len() * 2;
        faster_hex::hex_encode(&self.bytes, &mut buf[..num_hex_bytes])
            .expect("buffer size must be at least twice the hash digest size in bytes")
    }

    /// Write ourselves to `out` in hexadecimal notation.
    #[inline]
    pub fn write_hex_to(&self, out: &mut dyn std::io::Write) -> std::io::Result<()> {
        let mut hex = Kind::hex_buf();
        let hex_len = self.hex_to_buf(&mut hex).len();
        out.write_all(&hex[..hex_len])
    }

    pub(crate) fn eq_str(&self, other: &str) -> bool {
        if other.len() != self.bytes.len() * 2 {
            return false;
        }
        let mut hex = Kind::hex_buf();
        self.hex_to_buf(&mut hex) == other
    }

    /// Returns `true` if this hash consists of all null bytes.
    #[inline]
    #[doc(alias = "is_zero", alias = "git2")]
    pub fn is_null(&self) -> bool {
        match self.kind() {
            #[cfg(feature = "sha1")]
            Kind::Sha1 => &self.bytes == oid::null_sha1().as_bytes(),
            #[cfg(feature = "sha256")]
            Kind::Sha256 => &self.bytes == oid::null_sha256().as_bytes(),
        }
    }

    /// Returns `true` if this hash is equal to an empty blob.
    #[inline]
    pub fn is_empty_blob(&self) -> bool {
        match self.kind() {
            #[cfg(feature = "sha1")]
            Kind::Sha1 => &self.bytes == oid::empty_blob_sha1().as_bytes(),
            #[cfg(feature = "sha256")]
            Kind::Sha256 => &self.bytes == oid::empty_blob_sha256().as_bytes(),
        }
    }

    /// Returns `true` if this hash is equal to an empty tree.
    #[inline]
    pub fn is_empty_tree(&self) -> bool {
        match self.kind() {
            #[cfg(feature = "sha1")]
            Kind::Sha1 => &self.bytes == oid::empty_tree_sha1().as_bytes(),
            #[cfg(feature = "sha256")]
            Kind::Sha256 => &self.bytes == oid::empty_tree_sha256().as_bytes(),
        }
    }
}

/// Methods for creating special-case `oid`s (null, empty blob, empty tree)
impl oid {
    /// Returns a SHA1 digest with all bytes being initialized to zero.
    #[inline]
    #[cfg(feature = "sha1")]
    pub(crate) fn null_sha1() -> &'static Self {
        oid::from_bytes([0u8; SIZE_OF_SHA1_DIGEST].as_ref())
    }

    /// Returns a SHA256 digest with all bytes being initialized to zero.
    #[inline]
    #[cfg(feature = "sha256")]
    pub(crate) fn null_sha256() -> &'static Self {
        oid::from_bytes([0u8; SIZE_OF_SHA256_DIGEST].as_ref())
    }

    /// Returns an `oid` representing the SHA1 hash of an empty blob.
    #[inline]
    #[cfg(feature = "sha1")]
    pub(crate) fn empty_blob_sha1() -> &'static Self {
        oid::from_bytes(EMPTY_BLOB_SHA1)
    }

    /// Returns an `oid` representing the SHA256 hash of an empty blob.
    #[inline]
    #[cfg(feature = "sha256")]
    pub(crate) fn empty_blob_sha256() -> &'static Self {
        oid::from_bytes(EMPTY_BLOB_SHA256)
    }

    /// Returns an `oid` representing the SHA1 hash of an empty tree.
    #[inline]
    #[cfg(feature = "sha1")]
    pub(crate) fn empty_tree_sha1() -> &'static Self {
        oid::from_bytes(EMPTY_TREE_SHA1)
    }

    /// Returns an `oid` representing the SHA256 hash of an empty tree.
    #[inline]
    #[cfg(feature = "sha256")]
    pub(crate) fn empty_tree_sha256() -> &'static Self {
        oid::from_bytes(EMPTY_TREE_SHA256)
    }
}

impl AsRef<oid> for &oid {
    fn as_ref(&self) -> &oid {
        self
    }
}

impl<'a> TryFrom<&'a [u8]> for &'a oid {
    type Error = gix_error::Error;

    fn try_from(value: &'a [u8]) -> Result<Self> {
        oid::try_from_bytes(value)
    }
}

impl ToOwned for oid {
    type Owned = ObjectId;

    fn to_owned(&self) -> Self::Owned {
        match self.kind() {
            #[cfg(feature = "sha1")]
            Kind::Sha1 => ObjectId::Sha1(self.bytes.try_into().expect("no bug in hash detection")),
            #[cfg(feature = "sha256")]
            Kind::Sha256 => ObjectId::Sha256(self.bytes.try_into().expect("no bug in hash detection")),
        }
    }
}

#[cfg(feature = "sha1")]
impl<'a> From<&'a [u8; SIZE_OF_SHA1_DIGEST]> for &'a oid {
    fn from(v: &'a [u8; SIZE_OF_SHA1_DIGEST]) -> Self {
        oid::from_bytes(v.as_ref())
    }
}

#[cfg(feature = "sha256")]
impl<'a> From<&'a [u8; SIZE_OF_SHA256_DIGEST]> for &'a oid {
    fn from(v: &'a [u8; SIZE_OF_SHA256_DIGEST]) -> Self {
        oid::from_bytes(v.as_ref())
    }
}

impl std::fmt::Display for &oid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut buf = Kind::hex_buf();
        f.write_str(self.hex_to_buf(&mut buf))
    }
}

impl PartialEq<ObjectId> for &oid {
    fn eq(&self, other: &ObjectId) -> bool {
        *self == other.as_ref()
    }
}

impl PartialEq<String> for &oid {
    fn eq(&self, other: &String) -> bool {
        self.eq_str(other)
    }
}

impl PartialEq<&oid> for String {
    fn eq(&self, other: &&oid) -> bool {
        other.eq_str(self)
    }
}

impl_partial_eq_str!(oid);

/// Manually created from a version that uses a slice, and we forcefully try to convert it into a borrowed array of the desired size
/// Could be improved by fitting this into serde.
/// Unfortunately the `serde::Deserialize` derive wouldn't work for borrowed arrays.
#[cfg(feature = "serde")]
impl<'de: 'a, 'a> serde::Deserialize<'de> for &'a oid {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, <D as serde::Deserializer<'de>>::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct __Visitor<'de: 'a, 'a> {
            marker: std::marker::PhantomData<&'a oid>,
            lifetime: std::marker::PhantomData<&'de ()>,
        }
        impl<'de: 'a, 'a> serde::de::Visitor<'de> for __Visitor<'de, 'a> {
            type Value = &'a oid;
            fn expecting(&self, __formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                std::fmt::Formatter::write_str(__formatter, "tuple struct Digest")
            }
            #[inline]
            fn visit_newtype_struct<__E>(self, __e: __E) -> std::result::Result<Self::Value, __E::Error>
            where
                __E: serde::Deserializer<'de>,
            {
                let __field0: &'a [u8] = match <&'a [u8] as serde::Deserialize>::deserialize(__e) {
                    Ok(__val) => __val,
                    Err(__err) => {
                        return Err(__err);
                    }
                };
                Ok(oid::try_from_bytes(__field0).expect("hash of known length"))
            }
            #[inline]
            fn visit_seq<__A>(self, mut __seq: __A) -> std::result::Result<Self::Value, __A::Error>
            where
                __A: serde::de::SeqAccess<'de>,
            {
                let __field0 = match match serde::de::SeqAccess::next_element::<&'a [u8]>(&mut __seq) {
                    Ok(__val) => __val,
                    Err(__err) => {
                        return Err(__err);
                    }
                } {
                    Some(__value) => __value,
                    None => {
                        return Err(serde::de::Error::invalid_length(
                            0usize,
                            &"tuple struct Digest with 1 element",
                        ));
                    }
                };
                Ok(oid::try_from_bytes(__field0).expect("hash of known length"))
            }
        }
        serde::Deserializer::deserialize_newtype_struct(
            deserializer,
            "Digest",
            __Visitor {
                marker: std::marker::PhantomData::<&'a oid>,
                lifetime: std::marker::PhantomData,
            },
        )
    }
}
