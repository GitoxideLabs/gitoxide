use gix_error::{Result, bail, message, validation};
use std::cmp::Ordering;

use crate::{ChangeId, ObjectId, Prefix, change_id::ReverseHexDisplay, oid};

impl Prefix {
    /// The smallest allowed prefix length below which chances for collisions are too high even in small repositories.
    pub const MIN_HEX_LEN: usize = 4;

    /// Create a new instance by taking a full `id` as input and truncating it to `hex_len`.
    ///
    /// For instance, with `hex_len` of 7 the resulting prefix is 3.5 bytes, or 3 bytes and 4 bits
    /// wide, with all other bytes and bits set to zero.
    pub fn new(id: &oid, hex_len: usize) -> Result<Self> {
        if hex_len > id.kind().len_in_hex() {
            Err(message!(
                "An object of kind {} cannot be larger than {} in hex, but {hex_len} was requested",
                id.kind(),
                id.kind().len_in_hex()
            )
            .validation_error())
        } else if hex_len < Self::MIN_HEX_LEN {
            Err(message!(
                "The minimum hex length of a short object id is {}, got {hex_len}",
                Self::MIN_HEX_LEN
            )
            .validation_error())
        } else {
            let mut prefix = ObjectId::null(id.kind());
            let b = prefix.as_mut_slice();
            let copy_len = hex_len.div_ceil(2);
            b[..copy_len].copy_from_slice(&id.as_bytes()[..copy_len]);
            if hex_len % 2 == 1 {
                b[hex_len / 2] &= 0xf0;
            }

            Ok(Prefix { bytes: prefix, hex_len })
        }
    }

    /// Write this prefix into `buf` as lowercase hexadecimal characters and return the initialized portion.
    ///
    /// # Panics
    ///
    /// If `buf` is shorter than [`Self::hex_len()`].
    #[inline]
    #[must_use]
    pub fn hex_to_buf<'a>(&self, buf: &'a mut [u8]) -> &'a mut str {
        faster_hex::Hex::new(self.bytes.as_bytes())
            .leading_digits(self.hex_len)
            .encode_to(buf)
            .expect("buffer size must be at least `hex_len` bytes")
    }

    /// Write this prefix to `out` as lowercase hexadecimal characters.
    #[inline]
    pub fn write_hex_to(&self, out: &mut dyn std::io::Write) -> std::io::Result<()> {
        let mut buf = crate::Kind::hex_buf();
        out.write_all(self.hex_to_buf(&mut buf).as_bytes())
    }

    /// Returns the prefix as object id.
    ///
    /// Note that it may be deceptive to use given that it looks like a full
    /// object id, even though its post-prefix bytes/bits are set to zero.
    pub fn as_oid(&self) -> &oid {
        &self.bytes
    }

    /// Return the amount of hexadecimal characters that are set in the prefix.
    ///
    /// This gives the prefix a granularity of 4 bits.
    pub fn hex_len(&self) -> usize {
        self.hex_len
    }

    /// Provided with candidate id which is a full hash, determine how this prefix compares to it,
    /// only looking at the prefix bytes, ignoring everything behind that.
    ///
    /// If the candidate is shorter than this prefix, compare their shared digits and order the
    /// prefix after the candidate when those digits match.
    pub fn cmp_oid(&self, candidate: &oid) -> Ordering {
        let self_bytes = self.bytes.as_bytes();
        let candidate_bytes = candidate.as_bytes();
        if self.hex_len > self_bytes.len().min(candidate_bytes.len()) * 2 {
            // Compare all available bytes. A prefix that doesn't fit cannot be an exact match.
            return self_bytes.cmp(candidate_bytes).then(Ordering::Greater);
        }

        let common_len = self.hex_len / 2;
        match self_bytes[..common_len].cmp(&candidate_bytes[..common_len]) {
            Ordering::Equal if self.hex_len % 2 == 1 => {
                self_bytes[common_len].cmp(&(candidate_bytes[common_len] & 0xf0))
            }
            ordering => ordering,
        }
    }

    /// Create an instance from the given hexadecimal prefix `value`, e.g. `35e77c16` would yield a `Prefix` with `hex_len()` = 8.
    /// Note that the minimum hex length is `4` - use [`Self::from_hex_nonempty()`].
    pub fn from_hex(value: &str) -> Result<Self> {
        let hex_len = value.len();
        if hex_len < Self::MIN_HEX_LEN {
            bail!(validation(format!(
                "The minimum hex length of a short object id is {}, got {hex_len}",
                Self::MIN_HEX_LEN
            )));
        }
        Self::from_hex_nonempty(value)
    }

    /// Create an instance from the given hexadecimal prefix `value`, e.g. `35e` would yield a `Prefix` with `hex_len()` = 3.
    /// Note that this function supports all non-empty hex input - for a more typical implementation, use [`Self::from_hex()`].
    pub fn from_hex_nonempty(value: &str) -> Result<Self> {
        let hex_len = value.len();

        if hex_len > crate::Kind::longest().len_in_hex() {
            bail!(validation(format!(
                "An id cannot be larger than {} chars in hex, but {hex_len} was requested",
                crate::Kind::longest().len_in_hex()
            )));
        } else if hex_len == 0 {
            bail!(validation(format!(
                "The minimum hex length of a short object id is {}, got {hex_len}",
                Self::MIN_HEX_LEN
            )));
        }

        let kind = crate::Kind::from_hex_len(hex_len).expect("hex-len is already checked");
        let mut bytes = ObjectId::null(kind);
        let dst = &mut bytes.as_mut_slice()[..hex_len.div_ceil(2)];
        let decode_result = if hex_len.is_multiple_of(2) {
            faster_hex::hex_decode(value.as_bytes(), dst)
        } else {
            let mut hex = crate::Kind::hex_buf();
            hex[..hex_len].copy_from_slice(value.as_bytes());
            hex[hex_len] = b'0';
            faster_hex::hex_decode(&hex[..=hex_len], dst)
        };
        decode_result.map_err(|_| message("Invalid hex character").validation_error())?;

        Ok(Prefix { bytes, hex_len })
    }

    /// Create an instance from a reverse-hex prefix, requiring at least [`Self::MIN_HEX_LEN`] characters.
    pub fn from_reverse_hex(value: &str) -> Result<Self> {
        let hex_len = value.len();
        if hex_len < Self::MIN_HEX_LEN {
            bail!(validation(format!(
                "The minimum hex length of a short object id is {}, got {hex_len}",
                Self::MIN_HEX_LEN
            )));
        }
        Self::from_reverse_hex_nonempty(value)
    }

    /// Create an instance from a non-empty prefix written with JJ's reverse-hex alphabet.
    pub fn from_reverse_hex_nonempty(value: &str) -> Result<Self> {
        let hex_len = value.len();
        if hex_len > crate::Kind::longest().len_in_hex() {
            bail!(validation(format!(
                "An id cannot be larger than {} chars in hex, but {hex_len} was requested",
                crate::Kind::longest().len_in_hex()
            )));
        } else if hex_len == 0 {
            bail!(validation(format!(
                "The minimum hex length of a short object id is {}, got {hex_len}",
                Self::MIN_HEX_LEN
            )));
        }

        let mut hex = crate::Kind::hex_buf();
        crate::change_id::reverse_hex_to_hex(value.as_bytes(), &mut hex[..hex_len])
            .map_err(|()| message("Invalid hex character").validation_error())?;
        let hex = std::str::from_utf8(&hex[..hex_len]).expect("translated reverse hex is always ASCII");
        Self::from_hex_nonempty(hex)
    }

    /// Return a type which displays this prefix in JJ-compatible reverse-hex notation.
    #[gix_macros::unstable(since = "2026-08-12")]
    pub fn to_reverse_hex(&self) -> ReverseHexDisplay<'_> {
        ReverseHexDisplay::new(&self.bytes, self.hex_len)
    }
}

/// Create an instance from the given hexadecimal prefix, e.g. `35e77c16` would yield a `Prefix`
/// with `hex_len()` = 8.
impl TryFrom<&str> for Prefix {
    type Error = gix_error::Error;

    fn try_from(value: &str) -> Result<Self> {
        Prefix::from_hex(value)
    }
}

impl std::fmt::Display for Prefix {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.bytes.to_hex_with_len(self.hex_len).fmt(f)
    }
}

impl Prefix {
    fn eq_str(&self, other: &str) -> bool {
        self.bytes.to_hex_with_len(self.hex_len).eq_str(other)
    }
}

// Keep this directional as the hash kind and unused suffix aren't uniquely identified by the displayed prefix.
impl_partial_eq_str_one_way!(Prefix);

impl From<ObjectId> for Prefix {
    fn from(oid: ObjectId) -> Self {
        Prefix {
            bytes: oid,
            hex_len: oid.kind().len_in_hex(),
        }
    }
}

impl From<ChangeId> for Prefix {
    fn from(change_id: ChangeId) -> Self {
        ObjectId::from(change_id).into()
    }
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for Prefix {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(serde::Deserialize)]
        #[serde(rename = "Prefix")]
        struct RawPrefix {
            bytes: ObjectId,
            hex_len: usize,
        }

        let RawPrefix { bytes, hex_len } = RawPrefix::deserialize(deserializer)?;
        let max_len = bytes.kind().len_in_hex();
        if hex_len > max_len {
            return Err(serde::de::Error::custom(format_args!(
                "A prefix of kind {} cannot be larger than {max_len} in hex, but {hex_len} was requested",
                bytes.kind()
            )));
        }
        Ok(Prefix { bytes, hex_len })
    }
}
