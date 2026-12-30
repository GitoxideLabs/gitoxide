use std::borrow::Cow;

use gix_hash::ObjectId;
use gix_object::bstr::{BStr, BString, ByteSlice};

/// A parsed ref log line that can be changed
#[derive(PartialEq, Eq, Debug, Hash, Ord, PartialOrd, Clone)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Line {
    /// The previous object id. Can be a null-sha to indicate this is a line for a new ref.
    pub previous_oid: ObjectId,
    /// The new object id. Can be a null-sha to indicate this ref is being deleted.
    pub new_oid: ObjectId,
    /// The signature of the currently configured committer.
    pub signature: gix_actor::Signature,
    /// The message providing details about the operation performed in this log line.
    pub message: BString,
}

/// Return `message` in the form Git's `copy_reflog_msg()` produces, so it cannot span more than the
/// single reflog line it belongs to.
///
/// Each run of whitespace in `message` collapses into one space, and leading and trailing
/// whitespace is removed. The result is empty if `message` is empty or is whitespace only, and like
/// Git, writers then omit the message separator as well.
pub(crate) fn normalize_message(message: &BStr) -> Cow<'_, BStr> {
    if is_normalized(message) {
        return Cow::Borrowed(message);
    }
    let mut out = BString::default();
    let mut previous_was_space = true;
    for &byte in message.iter() {
        let is_space = gix_utils::git_is_space(byte);
        if is_space && previous_was_space {
            continue;
        }
        previous_was_space = is_space;
        out.push(if is_space { b' ' } else { byte });
    }
    if out.last() == Some(&b' ') {
        out.pop();
    }
    Cow::Owned(out)
}

/// Return `true` if `message` is already what [`normalize_message()`] would produce.
fn is_normalized(message: &BStr) -> bool {
    !message
        .iter()
        .any(|&byte| gix_utils::git_is_space(byte) && byte != b' ')
        && !message.contains_str("  ")
        && !message.starts_with(b" ")
        && !message.ends_with(b" ")
}
