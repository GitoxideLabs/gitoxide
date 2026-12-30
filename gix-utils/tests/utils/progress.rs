use std::io::{BufRead, Cursor, Read};

use gix_utils::progress;

#[test]
fn buffered_reads_count_consumed_bytes() -> gix_testtools::TestResult {
    let root = progress::prodash::tree::Root::new();
    let item = root.add_child("read bytes");
    item.init(Some(10), None);
    let input = b"abc
def
xy";
    let mut reader = progress::Read {
        inner: Cursor::new(input),
        progress: item,
    };

    assert_eq!(reader.fill_buf()?, input, "the entire initial buffer is available");
    assert_eq!(reader.fill_buf()?, input, "a second peek leaves the buffer unchanged");
    assert_eq!(reader.progress.step(), Some(0), "peeking does not consume bytes");
    reader.consume(2);
    assert_eq!(
        reader.progress.step(),
        Some(2),
        "consume advances progress by two bytes"
    );

    let mut bytes = [0; 2];
    reader.read_exact(&mut bytes)?;
    assert_eq!(&bytes, b"c\n", "direct reads continue at the consumed offset");
    assert_eq!(
        reader.progress.step(),
        Some(4),
        "direct reads and consume accumulate together"
    );

    let mut line = String::new();
    assert_eq!(reader.read_line(&mut line)?, 4, "read_line consumes four bytes");
    assert_eq!(line, "def\n", "read_line returns the next complete line");
    assert_eq!(reader.progress.step(), Some(8), "read_line contributes to progress");

    let mut tail = Vec::new();
    assert_eq!(
        reader.read_until(b'\n', &mut tail)?,
        2,
        "read_until consumes the remaining bytes"
    );
    assert_eq!(tail, b"xy", "read_until returns the remaining bytes");
    assert!(reader.fill_buf()?.is_empty(), "the buffer is empty at EOF");
    reader.consume(0);
    assert_eq!(reader.read_until(b'\n', &mut tail)?, 0, "reads at EOF consume no bytes");
    assert_eq!(
        reader.progress.step(),
        Some(10),
        "EOF and zero-byte consume do not increase progress"
    );
    Ok(())
}
