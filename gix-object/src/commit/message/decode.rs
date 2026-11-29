use gix_utils::git_is_space;

use crate::bstr::{BStr, ByteSlice};

/// Returns title and body, without leading or separating blank lines.
pub fn message_title_and_body(input: &[u8]) -> (&BStr, Option<&BStr>) {
    let input = skip_blank_lines(input);
    let title_len = input
        .lines_with_terminator()
        .take_while(|line| !is_blank_line(line))
        .map(<[u8]>::len)
        .sum();
    let (title, rest) = input.split_at(title_len);
    let title = title
        .strip_suffix(b"\r\n")
        .or_else(|| title.strip_suffix(b"\n"))
        .unwrap_or(title);
    let body = skip_blank_lines(rest);
    (title.as_bstr(), (!body.is_empty()).then(|| body.as_bstr()))
}

fn skip_blank_lines(input: &[u8]) -> &[u8] {
    let len = input
        .lines_with_terminator()
        .take_while(|line| is_blank_line(line))
        .map(<[u8]>::len)
        .sum::<usize>();
    &input[len..]
}

fn is_blank_line(line: &[u8]) -> bool {
    line.iter().copied().all(git_is_space)
}
