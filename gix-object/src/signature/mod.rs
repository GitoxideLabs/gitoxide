//! Discover Git object signatures and, with the `signature` feature, sign and verify objects using external programs.

use std::ops::Range;

use bstr::{BStr, BString, ByteSlice};
use gix_error::Result;

/// Object signing with external-program options.
#[cfg(feature = "signature")]
pub mod sign;
/// Object signature verification with external-program options.
#[cfg(feature = "signature")]
pub mod verify;

#[cfg(feature = "signature")]
fn ssh_path_argument(path: &std::path::Path) -> Result<std::path::PathBuf> {
    // The mixed `C:/…` form works with native Windows and Git for Windows' MSYS OpenSSH.
    gix_path::from_bstring(gix_path::to_unix_separators_on_windows(gix_path::into_bstr(path)?).into_owned())
}

/// A borrowed armored signature and its detected format.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SignatureRef<'a> {
    /// The signature format detected from the armor marker.
    pub format: Format,
    /// The complete armored signature, from its marker through end of object.
    pub data: &'a BStr,
}

/// Exact object bytes covered by a [signature](SignatureRef).
#[derive(PartialEq, Eq, Debug, Hash, Clone)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SignedData<'a> {
    data: &'a [u8],
    excluded: Range<usize>,
    #[cfg_attr(feature = "serde", serde(default, skip_serializing_if = "Vec::is_empty"))]
    additional_excluded: Vec<Range<usize>>,
}

impl<'a> SignedData<'a> {
    pub(crate) fn new(data: &'a [u8], excluded: Range<usize>) -> Self {
        SignedData {
            data,
            excluded,
            additional_excluded: Vec::new(),
        }
    }

    /// Exclusion ranges must be sorted, disjoint, and within `data`.
    pub(crate) fn excluding(data: &'a [u8], ranges: impl IntoIterator<Item = Range<usize>>) -> Option<Self> {
        let mut ranges = ranges.into_iter();
        Some(SignedData {
            data,
            excluded: ranges.next()?,
            additional_excluded: ranges.collect(),
        })
    }

    pub(crate) fn segments(&self) -> impl Iterator<Item = &[u8]> {
        let mut start = 0;
        let end = self.additional_excluded.last().unwrap_or(&self.excluded).end;
        std::iter::once(&self.excluded)
            .chain(&self.additional_excluded)
            .map(move |range| {
                let segment = &self.data[start..range.start];
                start = range.end;
                segment
            })
            .chain(std::iter::once(&self.data[end..]))
    }

    /// Return an exact copy of the bytes covered by the signature.
    pub fn to_bstring(&self) -> BString {
        self.segments().collect()
    }
}

impl From<SignedData<'_>> for BString {
    fn from(value: SignedData<'_>) -> Self {
        value.to_bstring()
    }
}

/// Find the last supported armor marker at a line boundary, matching Git's `parse_signed_buffer()`.
pub(crate) fn find(data: &[u8]) -> Option<(usize, Format)> {
    let mut found = None;
    let mut offset = 0;
    while offset < data.len() {
        if let Some(format) = Format::from_signature(&data[offset..]) {
            found = Some((offset, format));
        }
        offset = data[offset..]
            .find_byte(b'\n')
            .map_or(data.len(), |newline| offset + newline + 1);
    }
    found
}

/// A Git-supported signature format.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Format {
    /// An OpenPGP signature made with `gpg` by default.
    OpenPgp,
    /// An X.509 signature made with `gpgsm` by default.
    X509,
    /// An SSH signature made with `ssh-keygen` by default.
    Ssh,
}

impl Format {
    /// Parse a case-insensitive format name, ignoring surrounding whitespace.
    /// Unknown names are unsupported; empty or malformed names are validation failures.
    pub fn parse(value: &BStr) -> Result<Self> {
        use gix_error::{bail, validation};

        let trimmed = value.trim();
        if trimmed.eq_ignore_ascii_case(b"openpgp") {
            Ok(Self::OpenPgp)
        } else if trimmed.eq_ignore_ascii_case(b"x509") {
            Ok(Self::X509)
        } else if trimmed.eq_ignore_ascii_case(b"ssh") {
            Ok(Self::Ssh)
        } else {
            let error = validation("Unsupported signature format").with_input(value);
            let is_format_name = !trimmed.is_empty()
                && trimmed
                    .iter()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'));
            bail!(if is_format_name { error.unsupported() } else { error });
        }
    }

    /// Detect the format from the signature's armor header, or return `None` if it is unsupported.
    pub fn from_signature(signature: &[u8]) -> Option<Self> {
        if signature.starts_with(b"-----BEGIN PGP SIGNATURE-----")
            || signature.starts_with(b"-----BEGIN PGP MESSAGE-----")
        {
            Some(Format::OpenPgp)
        } else if signature.starts_with(b"-----BEGIN SIGNED MESSAGE-----") {
            Some(Format::X509)
        } else if signature.starts_with(b"-----BEGIN SSH SIGNATURE-----") {
            Some(Format::Ssh)
        } else {
            None
        }
    }
}
