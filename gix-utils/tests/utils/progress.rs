use std::io::{BufRead, Cursor, Read};

use gix_utils::progress;

#[test]
fn buffered_reads_count_consumed_bytes() -> gix_testtools::TestResult {
    let root = progress::prodash::tree::Root::new();
    let item = root.add_child("read bytes");
    item.init(Some(10), None);
    let mut reader = progress::Read {
        inner: Cursor::new(b"abc\ndef\nxy"),
        progress: item,
    };

    assert_eq!(reader.fill_buf()?, b"abc\ndef\nxy");
    assert_eq!(reader.fill_buf()?, b"abc\ndef\nxy");
    assert_eq!(reader.progress.step(), Some(0), "peeking does not consume bytes");
    reader.consume(2);
    assert_eq!(reader.progress.step(), Some(2));

    let mut bytes = [0; 2];
    reader.read_exact(&mut bytes)?;
    assert_eq!(&bytes, b"c\n");
    assert_eq!(reader.progress.step(), Some(4));

    let mut line = String::new();
    assert_eq!(reader.read_line(&mut line)?, 4);
    assert_eq!(line, "def\n");
    assert_eq!(reader.progress.step(), Some(8));

    let mut tail = Vec::new();
    assert_eq!(reader.read_until(b'\n', &mut tail)?, 2);
    assert_eq!(tail, b"xy");
    assert!(reader.fill_buf()?.is_empty());
    reader.consume(0);
    assert_eq!(reader.read_until(b'\n', &mut tail)?, 0);
    assert_eq!(reader.progress.step(), Some(10));
    Ok(())
}
