use gix_error::{ErrorExt, Result};
use smallvec::SmallVec;

use crate::{BStr, ByteSlice, CommitRef, parse};

/// Read the optional encoding at the first named field after the committer.
pub(super) fn encoding<'a>(i: &mut &'a [u8]) -> Result<Option<&'a BStr>> {
    if parse::next_header_name_end(i)?.is_some_and(|end| &i[..end] == b"encoding") {
        parse::header_field(i, b"encoding", |value| Ok(value.as_bstr())).map(Some)
    } else {
        Ok(None)
    }
}

/// Parse the commit message after the header/message separator.
///
/// Typical input starts with the blank-line separator before the message, for
/// example `\nsubject\n\nbody\n`. The returned message excludes that first
/// separator newline and borrows all remaining bytes from `i`. An empty
/// suffix means the commit ended with a complete header line and has no message.
///
/// On success, `i` is advanced to the empty suffix as commits end with a message.
pub fn message<'a>(i: &mut &'a [u8]) -> Result<&'a BStr> {
    if i.is_empty() {
        Ok(i.as_bstr())
    } else if let Some(rest) = i.strip_prefix(parse::NL) {
        *i = &[];
        Ok(rest.as_bstr())
    } else {
        Err(crate::decode::empty_error().raise())
    }
}

/// Parse a complete commit object body.
///
/// Typical input starts with `tree <hex>\n`, followed by zero or more
/// `parent <hex>\n` headers, then `author <signature>\n` and
/// `committer <signature>\n`. An optional `encoding <name>\n` header and any
/// number of extra single-line or multi-line headers may follow. The commit
/// message begins after the first empty line. If the last header line ends
/// in LF at EOF, the message is empty.
///
/// On success, the returned [`CommitRef`] borrows fields from `i` where
/// possible, and `i` is advanced to the empty suffix. Extra single-line header
/// values are borrowed, while multi-line header values are unfolded into owned
/// buffers.
///
/// This parser is not transactional as a whole: if a later required field or
/// the final message parse fails, `i` may already have been advanced past
/// earlier successfully parsed fields.
pub fn commit<'a>(i: &mut &'a [u8], object_hash: gix_hash::Kind) -> Result<CommitRef<'a>> {
    commit_with_signed_data(i, object_hash).map(|(commit, _)| commit)
}

pub(super) fn commit_with_signed_data<'a>(
    i: &mut &'a [u8],
    object_hash: gix_hash::Kind,
) -> Result<(CommitRef<'a>, Option<crate::signature::SignedData<'a>>)> {
    let data = *i;
    let mut signature_range = None;
    let tree = parse::header_field(i, b"tree", |value| parse::hex_hash(value, object_hash))?;

    let mut parents = SmallVec::new();
    loop {
        let before = *i;
        match parse::header_field(i, b"parent", |value| parse::hex_hash(value, object_hash)) {
            Ok(parent) => parents.push(parent),
            Err(_) => {
                *i = before;
                break;
            }
        }
    }

    let author = parse::header_field(i, b"author", parse::signature_raw)?;
    let committer = parse::header_field(i, b"committer", parse::signature_raw)?;

    let encoding = encoding(i)?;
    let mut extra_headers = Vec::new();
    loop {
        let start = data.len() - i.len();
        let Some((name, value)) = parse::next_header_field(i)? else {
            break;
        };
        if signature_range.is_none() && name == super::signature_field_name(object_hash) {
            signature_range = Some(start..data.len() - i.len());
        }
        extra_headers.push((name, value.unfold()));
    }

    let message = message(i)?;
    gix_error::ensure!(i.is_empty(), crate::decode::empty_error());

    Ok((
        CommitRef {
            tree,
            parents,
            author,
            committer,
            encoding,
            message,
            extra_headers,
        },
        signature_range.map(|range| crate::signature::SignedData::new(data, range)),
    ))
}
