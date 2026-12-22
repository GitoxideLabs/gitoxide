use std::borrow::Cow;

use gix_utils::git_is_space;

use crate::{
    CommitRef,
    bstr::{BStr, ByteSlice, ByteVec},
    commit::MessageRef,
};

///
pub mod body;
mod decode;

impl<'a> CommitRef<'a> {
    /// Return exactly the same message as [`MessageRef::summary()`].
    pub fn message_summary(&self) -> Cow<'a, BStr> {
        summary(self.message)
    }

    /// Return an iterator over message trailers as obtained from the last paragraph of the commit message.
    /// Maybe empty.
    pub fn message_trailers(&self) -> body::Trailers<'a> {
        MessageRef::from_bytes(self.message)
            .body()
            .map_or(body::Trailers { cursor: &[] }, |body| body.trailers())
    }
}

/// Convenience methods
impl<'a> CommitRef<'a> {
    /// Get an iterator over all `Signed-off-by` trailers in the commit message.
    /// This is useful for finding who signed off on the commit.
    pub fn signed_off_by_trailers(&self) -> impl Iterator<Item = body::TrailerRef<'a>> {
        self.message_trailers().signed_off_by()
    }

    /// Get an iterator over `Co-authored-by` trailers in the commit message.
    /// This is useful for squashed commits that contain multiple authors.
    pub fn co_authored_by_trailers(&self) -> impl Iterator<Item = body::TrailerRef<'a>> {
        self.message_trailers().co_authored_by()
    }

    /// Get an iterator over `Assisted-by` trailers in the commit message.
    /// This is useful for identifying agents that assisted with a commit.
    pub fn assisted_by_trailers(&self) -> impl Iterator<Item = body::TrailerRef<'a>> {
        self.message_trailers().assisted_by()
    }

    /// Get all authors mentioned in `Signed-off-by` and `Co-authored-by` trailers.
    /// This is useful for squashed commits that contain multiple authors.
    /// Returns a Vec of author strings that can include both signers and co-authors.
    pub fn author_trailers(&self) -> impl Iterator<Item = body::TrailerRef<'a>> {
        self.message_trailers().authors()
    }

    /// Get an iterator over all attribution-related trailers
    /// (`Signed-off-by,` `Co-authored-by`, `Assisted-by`, `Acked-by`, `Reviewed-by`, `Tested-by`).
    /// This provides a comprehensive view of everyone who contributed to or reviewed the commit.
    /// Note that the same name may occur multiple times, it's not a unified list.
    pub fn attribution_trailers(&self) -> impl Iterator<Item = body::TrailerRef<'a>> {
        self.message_trailers().attributions()
    }
}

impl<'a> MessageRef<'a> {
    /// Parse `input` into its first nonblank paragraph and the remaining body.
    ///
    /// Leading blank lines and blank lines between the title and body are skipped.
    pub fn from_bytes(input: &'a [u8]) -> Self {
        let (title, body) = decode::message_title_and_body(input);
        MessageRef { title, body }
    }

    /// Produce a short commit summary like `git log --format=%s`.
    ///
    /// Skip leading blank lines, then join the lines up to the next blank line with a single space.
    /// Remove only trailing Git whitespace from each line, preserving indentation and non-ASCII whitespace.
    pub fn summary(&self) -> Cow<'a, BStr> {
        let title = summary(self.title);
        if title.is_empty() {
            self.body.map_or(title, summary)
        } else {
            title
        }
    }

    /// Further parse the body into non-trailer and trailers, which can be iterated from the returned [`BodyRef`].
    pub fn body(&self) -> Option<BodyRef<'a>> {
        self.body.map(|b| BodyRef::from_bytes(b))
    }
}

pub(crate) fn summary(message: &BStr) -> Cow<'_, BStr> {
    let mut lines = message
        .lines()
        .map(|line| line.trim_end_with(|c| c.is_ascii() && git_is_space(c as u8)))
        .skip_while(|line| line.is_empty())
        .take_while(|line| !line.is_empty());

    let mut subject = Cow::Borrowed(lines.next().unwrap_or_default().as_bstr());
    for line in lines {
        let subject = subject.to_mut();
        subject.push_byte(b' ');
        subject.extend_from_slice(line);
    }
    subject
}

/// A reference to a message body, further parsed to only contain the non-trailer parts.
///
/// See [git-interpret-trailers](https://git-scm.com/docs/git-interpret-trailers) for more information
/// on what constitutes trailers and not that this implementation is only good for typical sign-off footer or key-value parsing.
///
/// [`BodyRef::trailers()`] reads the footer. [`BodyRef::message_blocks()`] also finds trailers in
/// embedded paragraphs.
#[derive(PartialEq, Eq, Debug, Hash, Ord, PartialOrd, Clone, Copy)]
pub struct BodyRef<'a> {
    body: &'a BStr,
    trailer_start: usize,
    trailer_end: usize,
}
