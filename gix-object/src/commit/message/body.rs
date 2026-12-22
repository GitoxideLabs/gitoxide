use std::{borrow::Cow, ops::Deref, sync::LazyLock};

use gix_utils::git_is_space;

use crate::{
    bstr::{BStr, BString, ByteSlice, ByteVec, Finder},
    commit::message::BodyRef,
};

/// An iterator over trailers as parsed from a commit message body.
///
/// lines with parsing failures will be skipped
pub struct Trailers<'a> {
    pub(crate) cursor: &'a [u8],
}

/// An iterator over raw message portions and the contiguous trailers following each one.
pub struct MessageBlocks<'a> {
    cursor: &'a [u8],
    paragraph_end: usize,
    search_end: usize,
}

/// A raw message portion and the contiguous trailers following it.
pub struct MessageBlock<'a> {
    /// The message bytes, including their original whitespace and line endings.
    pub message: &'a BStr,
    trailers: &'a [u8],
}

/// A trailer as parsed from the commit message body.
#[derive(PartialEq, Eq, Debug, Hash, Ord, PartialOrd, Clone)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct TrailerRef<'a> {
    /// The name of the trailer, like "Signed-off-by", up to the separator `: `.
    #[cfg_attr(feature = "serde", serde(borrow))]
    pub token: &'a BStr,
    /// The value right after the separator `: `, with leading and trailing Git whitespace trimmed.
    /// Multi-line values are unfolded to match `git interpret-trailers --parse`, which is when
    /// this field is [`Cow::Owned`].
    #[cfg_attr(feature = "serde", serde(borrow))]
    pub value: Cow<'a, BStr>,
}

#[derive(Clone, Copy)]
/// A physical line in the original message body.
///
/// `text` has its trailing line ending removed for parsing, while `start`
/// points to the first byte of that line in the original `body` slice.
struct Line<'a> {
    /// The line contents without a trailing `\n` or `\r\n`.
    text: &'a [u8],
    /// Byte offset of the start of this line in the original body buffer.
    start: usize,
}

/// Windows or linux line endings are supported here.
fn trim_line_ending(mut line: &[u8]) -> &[u8] {
    if let Some(stripped) = line.strip_suffix(b"\n") {
        line = stripped;
        if let Some(stripped) = line.strip_suffix(b"\r") {
            line = stripped;
        }
    } else if let Some(stripped) = line.strip_suffix(b"\r") {
        line = stripped;
    }
    line
}

/// Split `input` into physical lines, from last to first, while keeping enough
/// information to map parser decisions back to the original byte slice.
///
/// This is different from using plain `.lines()` because trailer block detection
/// needs normalized line contents for parsing *and* exact byte offsets to slice
/// the original body at the eventual trailer boundary.
fn lines_rev(input: &[u8]) -> impl Iterator<Item = Line<'_>> {
    let mut end = input.len();
    input.lines_with_terminator().rev().map(move |raw| {
        end -= raw.len();
        Line {
            text: trim_line_ending(raw),
            start: end,
        }
    })
}

/// Find the byte position of a Git trailer separator in `line`.
///
/// This recognizes the `:` that terminates a trailer token like `Acked-by: Alice`
/// as well as the looser Git form with optional Git whitespace before the separator,
/// like `Acked-by : Alice`.
fn find_separator(line: &[u8]) -> Option<usize> {
    let mut whitespace_found = false;
    for (idx, byte) in line.iter().copied().enumerate() {
        if byte == b':' {
            return Some(idx);
        }
        if !whitespace_found && (byte.is_ascii_alphanumeric() || byte == b'-') {
            continue;
        }
        if idx != 0 && git_is_space(byte) {
            whitespace_found = true;
            continue;
        }
        break;
    }
    None
}

/// Parse a single physical trailer line.
///
/// Returns `None` if `line` is not a valid trailer line at all.
///
/// Returns `Some((token, separator_offset))` if parsing succeeds, where `token`
/// is the normalized trailer token as a `BStr` and `separator_offset` is the
/// byte offset of the `:` separator in the original `line`. Callers use that
/// offset to slice out the raw value bytes, potentially including following
/// continuation lines.
fn parse_trailer_line(line: &[u8]) -> Option<(&BStr, usize)> {
    if line.first().copied().is_some_and(git_is_space) {
        return None;
    }
    let separator = find_separator(line)?;
    (separator > 0).then_some((line[..separator].trim_end_with(is_git_whitespace).as_bstr(), separator))
}

fn is_blank_line(line: &[u8]) -> bool {
    line.iter().copied().all(git_is_space)
}

/// Return `true` if Git considers `line` a comment, assuming the default `core.commentChar`.
fn is_comment_line(line: &[u8]) -> bool {
    line.starts_with(b"#")
}

fn is_git_whitespace(c: char) -> bool {
    c.is_ascii() && git_is_space(c as u8)
}

/// Turn a raw trailer value, possibly spanning multiple physical lines, into
/// the unfolded value Git would expose for parsing.
///
/// A single-line value is returned borrowed. If continuation lines are present,
/// embedded newlines and leading continuation whitespace are collapsed into
/// single spaces and the unfolded value is returned owned.
fn unfold_value(value: &[u8]) -> Cow<'_, BStr> {
    let mut remaining = value.trim_with(is_git_whitespace);
    if remaining.find_byte(b'\n').is_none() {
        return Cow::Borrowed(remaining.as_bstr());
    }

    let mut out = BString::default();
    while let Some(newline) = remaining.find_byte(b'\n') {
        out.extend_from_slice(&remaining[..newline]);
        out.push_byte(b' ');
        remaining = remaining[newline + 1..].trim_start_with(is_git_whitespace);
    }
    out.extend_from_slice(remaining);
    Cow::Owned(out)
}

struct TrailerLine<'a> {
    token: &'a BStr,
    separator: usize,
    len: usize,
}

fn trailer_at_start(cursor: &[u8]) -> Option<TrailerLine<'_>> {
    let line = cursor.lines_with_terminator().next()?;
    let (token, separator) = parse_trailer_line(trim_line_ending(line))?;
    let mut len = line.len();
    let mut rest = &cursor[len..];
    while let Some(next_line) = rest.lines_with_terminator().next() {
        let next_text = trim_line_ending(next_line);
        if is_blank_line(next_text) || !next_text.first().copied().is_some_and(git_is_space) {
            break;
        }
        len += next_line.len();
        rest = &rest[next_line.len()..];
    }
    Some(TrailerLine { token, separator, len })
}

/// Find the end of the part of `body` in which Git looks for trailers.
///
/// Git ignores what may be left at the end of a message when concluding a merge or cherry-pick with
/// conflicts, which are comments, empty lines, and the `Conflicts:` list that older versions of Git
/// didn't turn into comments.
fn trailer_search_end(body: &[u8]) -> usize {
    let mut pos = body.len();
    let mut end = pos;
    // Indented lines are only ignored if they turn out to be below a `Conflicts:` line.
    let mut end_of_indented_lines = None;
    for line in body.lines_with_terminator().rev() {
        let line_end = pos;
        pos -= line.len();
        if line == b"Conflicts:\n" {
            end = pos;
            end_of_indented_lines = None;
        } else if line.starts_with(b"\t") {
            end_of_indented_lines = end_of_indented_lines.or(Some(line_end));
        } else if line == b"\n" || is_comment_line(line) {
            if end_of_indented_lines.is_none() {
                end = pos;
            }
        } else {
            break;
        }
    }
    end_of_indented_lines.unwrap_or(end)
}

/// Find the start of the trailer block after the caller cuts off any ignored suffix.
///
/// Returns `None` unless the trailing paragraph satisfies Git's trailer-block heuristic and
/// contains a parseable trailer. The returned offset includes preceding paragraph separators.
///
/// Internally this mirrors Git's backward scan: skip comments, count trailer lines,
/// non-trailer lines, continuation lines, and whether a recognized built-in
/// prefix was seen, then apply the "all trailers" or recognized-prefix / 25%
/// rule to the last paragraph of the body.
fn trailer_block_start(body: &[u8]) -> Option<usize> {
    /// Git accepts the trailing paragraph either if it is made entirely of
    /// trailers, or if it contains at least one recognized built-in trailer
    /// prefix and at least 25% of the paragraph consists of trailer lines.
    fn accepts_as_trailer_block(recognized_prefix: bool, trailer_lines: usize, non_trailer_lines: usize) -> bool {
        (trailer_lines > 0 && non_trailer_lines == 0) || (recognized_prefix && trailer_lines * 3 >= non_trailer_lines)
    }

    let mut lines = lines_rev(body);
    let mut start = 0;
    let mut recognized_prefix = false;
    let mut saw_trailer = false;
    let mut trailer_lines = 0usize;
    let mut non_trailer_lines = 0usize;
    let mut possible_continuation_lines = 0usize;
    let mut saw_non_blank_line = false;

    while let Some(line) = lines.next() {
        if is_comment_line(line.text) {
            non_trailer_lines += possible_continuation_lines;
            possible_continuation_lines = 0;
            continue;
        }

        if is_blank_line(line.text) {
            if !saw_non_blank_line {
                continue;
            }
            start = lines.next().map_or(0, |prev| prev.start + prev.text.len());
            break;
        }

        saw_non_blank_line = true;
        // Both built-in prefixes count toward Git's 25% heuristic, but only a sign-off is a key/value trailer.
        let cherry_pick = line.text.starts_with(b"(cherry picked from commit ");
        let recognized = cherry_pick || line.text.starts_with(b"Signed-off-by: ");
        if recognized || parse_trailer_line(line.text).is_some() {
            trailer_lines += 1;
            possible_continuation_lines = 0;
            recognized_prefix |= recognized;
            saw_trailer |= !cherry_pick;
            continue;
        }

        if line.text.first().copied().is_some_and(git_is_space) {
            possible_continuation_lines += 1;
            continue;
        }

        non_trailer_lines += 1 + possible_continuation_lines;
        possible_continuation_lines = 0;
    }

    non_trailer_lines += possible_continuation_lines;
    (saw_trailer && accepts_as_trailer_block(recognized_prefix, trailer_lines, non_trailer_lines)).then_some(start)
}

impl<'a> Iterator for Trailers<'a> {
    type Item = TrailerRef<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        while !self.cursor.is_empty() {
            if let Some(trailer) = trailer_at_start(self.cursor) {
                let value = unfold_value(&self.cursor[trailer.separator + 1..trailer.len]);
                self.cursor = &self.cursor[trailer.len..];
                return Some(TrailerRef {
                    token: trailer.token,
                    value,
                });
            }
            let consumed = self.cursor.lines_with_terminator().next()?.len();
            self.cursor = &self.cursor[consumed..];
        }
        None
    }
}

impl<'a> Iterator for MessageBlocks<'a> {
    type Item = MessageBlock<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.cursor.is_empty() {
            return None;
        }

        let mut message_len = 0;
        while message_len < self.search_end {
            if message_len == self.paragraph_end {
                for line in self.cursor[message_len..self.search_end].lines_with_terminator() {
                    self.paragraph_end += line.len();
                    if is_blank_line(trim_line_ending(line)) {
                        break;
                    }
                }
                let paragraph = &self.cursor[message_len..self.paragraph_end];
                let end = if self.paragraph_end == self.search_end {
                    paragraph.len()
                } else {
                    trailer_search_end(paragraph)
                };
                if trailer_block_start(&paragraph[..end]).is_none() {
                    message_len = self.paragraph_end;
                    continue;
                }
                self.paragraph_end = message_len + end;
            }
            if trailer_at_start(&self.cursor[message_len..self.paragraph_end]).is_some() {
                break;
            }
            message_len += self.cursor[message_len..].lines_with_terminator().next()?.len();
        }

        if message_len == self.search_end {
            return Some(MessageBlock {
                message: std::mem::take(&mut self.cursor).as_bstr(),
                trailers: &[],
            });
        }
        let trailer_start = message_len;
        while let Some(trailer) = trailer_at_start(&self.cursor[message_len..self.paragraph_end]) {
            message_len += trailer.len;
        }
        let block_len = message_len;
        let block = MessageBlock {
            message: self.cursor[..trailer_start].as_bstr(),
            trailers: &self.cursor[trailer_start..block_len],
        };
        self.cursor = &self.cursor[block_len..];
        self.paragraph_end -= block_len;
        self.search_end -= block_len;
        Some(block)
    }
}

impl<'a> MessageBlock<'a> {
    /// Return the continuously parseable trailers immediately following [`message`](MessageBlock::message).
    pub fn trailers(&self) -> Trailers<'a> {
        Trailers { cursor: self.trailers }
    }
}

impl<'a> BodyRef<'a> {
    /// Parse `body` bytes into the trailer and the actual body.
    pub fn from_bytes(body: &'a [u8]) -> Self {
        const SCISSORS: &[u8] = b"\n# ------------------------ >8 ------------------------";
        // Preprocessing this long, repetitive marker can cost more than parsing the entire body.
        static FINDER: LazyLock<Finder<'static>> = LazyLock::new(|| Finder::new(SCISSORS));
        let message_end = if body.starts_with(&SCISSORS[1..]) {
            0
        } else {
            FINDER.find(body).map_or(body.len(), |newline| newline + 1)
        };
        let trailer_end = trailer_search_end(&body[..message_end]);
        BodyRef {
            body: body.as_bstr(),
            trailer_start: trailer_block_start(&body[..trailer_end]).unwrap_or(trailer_end),
            trailer_end,
        }
    }

    /// Returns the body with the trailers stripped, along with any comments or `Conflicts:` list below them.
    /// If no trailers are parsed, returns the entire body.
    ///
    /// You can iterate trailers with the [`trailers()`][BodyRef::trailers()] method.
    pub fn without_trailer(&self) -> &'a BStr {
        if self.trailer_start == self.trailer_end {
            self.body
        } else {
            self.body[..self.trailer_start].as_bstr()
        }
    }

    /// Return an iterator over the trailers parsed from the last paragraph of the body. Maybe empty.
    ///
    /// Like Git, ignore a retained scissors line and the text below it, as well as trailing `#` comments
    /// and the list of `Conflicts:` that can be below the trailers.
    pub fn trailers(&self) -> Trailers<'a> {
        Trailers {
            cursor: &self.body[self.trailer_start..self.trailer_end],
        }
    }

    /// Return the entire body as raw message portions, each followed by a continuously parseable trailer run.
    ///
    /// Message bytes aren't trimmed or normalized. Each paragraph uses Git's trailer-block heuristic,
    /// including embedded paragraphs that [`trailers()`](BodyRef::trailers) does not consider.
    /// The final paragraph uses the same whole-message cutoff as [`trailers()`](BodyRef::trailers).
    /// Trailer-like lines in rejected paragraphs and text past the cutoff remain part of the message.
    pub fn message_blocks(&self) -> MessageBlocks<'a> {
        // The footer heuristic skips blank and comment lines until it reaches the final paragraph.
        let search_end = lines_rev(&self.body[..self.trailer_end])
            .take_while(|line| is_blank_line(line.text) || is_comment_line(line.text))
            .last()
            .map_or(self.trailer_end, |line| line.start);
        MessageBlocks {
            cursor: self.body,
            paragraph_end: 0,
            search_end,
        }
    }
}

impl AsRef<BStr> for BodyRef<'_> {
    fn as_ref(&self) -> &BStr {
        self.without_trailer()
    }
}

impl Deref for BodyRef<'_> {
    type Target = BStr;

    fn deref(&self) -> &Self::Target {
        self.without_trailer()
    }
}

/// Convenience methods
impl TrailerRef<'_> {
    /// Check if this trailer is a `Signed-off-by` trailer (case-insensitive).
    pub fn is_signed_off_by(&self) -> bool {
        self.token.eq_ignore_ascii_case(b"Signed-off-by")
    }

    /// Check if this trailer is a `Co-authored-by` trailer (case-insensitive).
    pub fn is_co_authored_by(&self) -> bool {
        self.token.eq_ignore_ascii_case(b"Co-authored-by")
    }

    /// Check if this trailer is an `Assisted-by` trailer (case-insensitive).
    pub fn is_assisted_by(&self) -> bool {
        self.token.eq_ignore_ascii_case(b"Assisted-by")
    }

    /// Check if this trailer is an `Acked-by` trailer (case-insensitive).
    pub fn is_acked_by(&self) -> bool {
        self.token.eq_ignore_ascii_case(b"Acked-by")
    }

    /// Check if this trailer is a `Reviewed-by` trailer (case-insensitive).
    pub fn is_reviewed_by(&self) -> bool {
        self.token.eq_ignore_ascii_case(b"Reviewed-by")
    }

    /// Check if this trailer is a `Tested-by` trailer (case-insensitive).
    pub fn is_tested_by(&self) -> bool {
        self.token.eq_ignore_ascii_case(b"Tested-by")
    }

    /// Check if this trailer represents any kind of authorship or attribution
    /// (`Signed-off-by`, `Co-authored-by`, etc.).
    pub fn is_attribution(&self) -> bool {
        self.is_signed_off_by()
            || self.is_co_authored_by()
            || self.is_assisted_by()
            || self.is_acked_by()
            || self.is_reviewed_by()
            || self.is_tested_by()
    }
}

/// Convenience methods
impl<'a> Trailers<'a> {
    /// Filter trailers to only include `Signed-off-by` entries.
    pub fn signed_off_by(self) -> impl Iterator<Item = TrailerRef<'a>> {
        self.filter(TrailerRef::is_signed_off_by)
    }

    /// Filter trailers to only include `Co-authored-by` entries.
    pub fn co_authored_by(self) -> impl Iterator<Item = TrailerRef<'a>> {
        self.filter(TrailerRef::is_co_authored_by)
    }

    /// Filter trailers to only include `Assisted-by` entries.
    pub fn assisted_by(self) -> impl Iterator<Item = TrailerRef<'a>> {
        self.filter(TrailerRef::is_assisted_by)
    }

    /// Filter trailers to only include attribution-related entries.
    /// (`Signed-off-by`, `Co-authored-by`, `Assisted-by`, `Acked-by`, `Reviewed-by`, `Tested-by`).
    pub fn attributions(self) -> impl Iterator<Item = TrailerRef<'a>> {
        self.filter(TrailerRef::is_attribution)
    }

    /// Filter trailers to only include authors from `Signed-off-by` and `Co-authored-by` entries.
    pub fn authors(self) -> impl Iterator<Item = TrailerRef<'a>> {
        self.filter(|trailer| trailer.is_signed_off_by() || trailer.is_co_authored_by())
    }
}

#[cfg(test)]
mod test_parse_trailer {
    use super::*;

    fn parse(input: &str) -> TrailerRef<'_> {
        Trailers {
            cursor: input.as_bytes(),
        }
        .next()
        .expect("a trailer to be parsed")
    }

    #[test]
    fn simple_newline() {
        assert_eq!(
            parse("foo: bar\n"),
            TrailerRef {
                token: "foo".into(),
                value: b"bar".as_bstr().into()
            }
        );
    }

    #[test]
    fn whitespace_around_separator_is_normalized() {
        assert_eq!(
            parse("foo :  bar"),
            TrailerRef {
                token: "foo".into(),
                value: b"bar".as_bstr().into()
            }
        );
    }

    #[test]
    fn trailing_whitespace_after_value_is_trimmed() {
        assert_eq!(
            parse("hello-foo: bar there   \n"),
            TrailerRef {
                token: "hello-foo".into(),
                value: b"bar there".as_bstr().into()
            }
        );
    }

    #[test]
    fn invalid_token_is_not_a_trailer() {
        assert_eq!(
            Trailers {
                cursor: "🤗: 🎉".as_bytes()
            }
            .next(),
            None
        );
    }

    #[test]
    fn simple_newline_windows() {
        assert_eq!(
            parse("foo: bar\r\n"),
            TrailerRef {
                token: "foo".into(),
                value: b"bar".as_bstr().into()
            }
        );
    }

    #[test]
    fn folded_value_is_unfolded() {
        assert_eq!(
            parse("foo: bar\n continued\r\n  here"),
            TrailerRef {
                token: "foo".into(),
                value: b"bar continued\r here".as_bstr().into()
            },
            "unfolding removes the LF and following whitespace but preserves whitespace before it"
        );
    }
}
