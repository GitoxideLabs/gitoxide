#[cfg(feature = "blocking-io")]
use std::io::Read;

use bstr::{BString, ByteSlice};
#[cfg(all(not(feature = "blocking-io"), feature = "async-io"))]
use futures_lite::io::AsyncReadExt;
use gix_odb::pack;
#[cfg(all(feature = "async-io", not(feature = "blocking-io")))]
use gix_packetline::async_io::StreamingPeekableIter;
#[cfg(feature = "blocking-io")]
use gix_packetline::blocking_io::StreamingPeekableIter;
use gix_packetline::{PacketLineRef, read::ProgressAction};

use crate::read::streaming_peek_iter::fixture_bytes;

#[cfg(all(not(feature = "blocking-io"), feature = "async-io"))]
mod util {
    use std::{io::Result, pin::Pin};

    use futures_io::{AsyncBufRead, AsyncRead};
    use futures_lite::{AsyncBufReadExt, AsyncReadExt, future};

    pub struct BlockOn<T>(pub T);

    impl<T: AsyncRead + Unpin> std::io::Read for BlockOn<T> {
        fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
            future::block_on(self.0.read(buf))
        }
    }

    impl<T: AsyncBufRead + Unpin> std::io::BufRead for BlockOn<T> {
        fn fill_buf(&mut self) -> Result<&[u8]> {
            future::block_on(self.0.fill_buf())
        }

        fn consume(&mut self, amt: usize) {
            Pin::new(&mut self.0).consume(amt);
        }
    }
}

#[crate::bisync::bisync]
#[cfg_attr(feature = "blocking-io", test)]
#[cfg_attr(all(feature = "async-io", not(feature = "blocking-io")), async_std::test)]
async fn read_pack_with_progress_extraction() -> gix_testtools::TestResult {
    let buf = fixture_bytes("v1/01-clone.combined-output");
    let mut rd = StreamingPeekableIter::new(&buf[..], &[PacketLineRef::Flush], false);

    // Read without sideband decoding
    let mut out = Vec::new();
    rd.as_read().read_to_end(&mut out).await?;
    assert_eq!(out.as_bstr(), b"808e50d724f604f69ab93c6da2919c014667bedb HEAD\0multi_ack thin-pack side-band side-band-64k ofs-delta shallow deepen-since deepen-not deepen-relative no-progress include-tag multi_ack_detailed symref=HEAD:refs/heads/master object-format=sha1 agent=git/2.28.0\n808e50d724f604f69ab93c6da2919c014667bedb refs/heads/master\n".as_bstr());

    let res = rd.read_line().await;
    assert_eq!(
        res.expect("line")??.as_text().expect("data line").0.as_bstr(),
        b"NAK".as_bstr()
    );
    let mut seen_texts = Vec::<BString>::new();
    let mut do_nothing = |is_err: bool, data: &[u8]| -> ProgressAction {
        assert!(!is_err);
        seen_texts.push(data.as_bstr().into());
        std::ops::ControlFlow::Continue(())
    };
    let pack_read = rd.as_read_with_sidebands(&mut do_nothing);
    #[cfg(all(not(feature = "blocking-io"), feature = "async-io"))]
    let mut pack_entries = pack::data::input::BytesToEntriesIter::new_from_header(
        util::BlockOn(pack_read),
        pack::data::input::Mode::Verify,
        pack::data::input::EntryDataMode::Ignore,
        gix_hash::Kind::Sha1,
    )?;
    #[cfg(feature = "blocking-io")]
    let mut pack_entries = pack::data::input::BytesToEntriesIter::new_from_header(
        pack_read,
        pack::data::input::Mode::Verify,
        pack::data::input::EntryDataMode::Ignore,
        gix_hash::Kind::Sha1,
    )?;
    let all_but_last = pack_entries.size_hint().0 - 1;
    let last = pack_entries.nth(all_but_last).expect("last entry")?;
    drop(pack_entries);

    assert_eq!(
        last.trailer.expect("trailer to exist on last entry"),
        "150a1045f04dc0fc2dbf72313699fda696bf4126"
    );
    assert_eq!(
        seen_texts,
        [
            "Enumerating objects: 3, done.",
            "Counting objects:  33% (1/3)\r",
            "Counting objects:  66% (2/3)\r",
            "Counting objects: 100% (3/3)\r",
            "Counting objects: 100% (3/3), done.",
            "Total 3 (delta 0), reused 0 (delta 0), pack-reused 0"
        ]
        .iter()
        .map(|v| v.as_bytes().as_bstr().to_owned())
        .collect::<Vec<_>>()
    );
    Ok(())
}

#[crate::bisync::bisync]
#[cfg_attr(feature = "blocking-io", test)]
#[cfg_attr(all(feature = "async-io", not(feature = "blocking-io")), async_std::test)]
async fn read_line_trait_method_reads_one_packet_line_at_a_time() -> gix_testtools::TestResult {
    let buf = fixture_bytes("v1/01-clone.combined-output-no-binary");

    let mut rd = StreamingPeekableIter::new(&buf[..], &[PacketLineRef::Flush], false);

    let mut out = String::new();
    let mut r = rd.as_read();
    r.read_line_to_string(&mut out).await?;
    assert_eq!(
        out,
        "808e50d724f604f69ab93c6da2919c014667bedb HEAD\0multi_ack thin-pack side-band side-band-64k ofs-delta shallow deepen-since deepen-not deepen-relative no-progress include-tag multi_ack_detailed symref=HEAD:refs/heads/master object-format=sha1 agent=git/2.28.0\n"
    );
    out.clear();
    r.read_line_to_string(&mut out).await?;
    assert_eq!(out, "808e50d724f604f69ab93c6da2919c014667bedb refs/heads/master\n");
    out.clear();
    r.read_line_to_string(&mut out).await?;
    assert_eq!(out, "", "flush means empty lines…");
    out.clear();
    r.read_line_to_string(&mut out).await?;
    assert_eq!(out, "", "…which can't be overcome unless the reader is reset");
    assert_eq!(
        r.stopped_at(),
        Some(PacketLineRef::Flush),
        "it knows what stopped the reader"
    );

    drop(r);
    rd.reset();

    let mut r = rd.as_read();
    r.read_line_to_string(&mut out).await?;
    assert_eq!(out, "NAK\n");

    drop(r);

    let mut r = rd.as_read_with_sidebands(|_, _| std::ops::ControlFlow::Continue(()));
    out.clear();
    r.read_line_to_string(&mut out).await?;
    assert_eq!(out, "&");

    out.clear();
    r.read_line_to_string(&mut out).await?;
    assert_eq!(out, "");

    Ok(())
}

#[crate::bisync::bisync]
#[cfg_attr(feature = "blocking-io", test)]
#[cfg_attr(all(feature = "async-io", not(feature = "blocking-io")), async_std::test)]
async fn readline_reads_one_packet_line_at_a_time() -> gix_testtools::TestResult {
    let buf = fixture_bytes("v1/01-clone.combined-output-no-binary");

    let mut rd = StreamingPeekableIter::new(&buf[..], &[PacketLineRef::Flush], false);

    let mut r = rd.as_read();
    let line = r.read_data_line().await.unwrap()??.as_bstr().unwrap();
    assert_eq!(
        line,
        "808e50d724f604f69ab93c6da2919c014667bedb HEAD\0multi_ack thin-pack side-band side-band-64k ofs-delta shallow deepen-since deepen-not deepen-relative no-progress include-tag multi_ack_detailed symref=HEAD:refs/heads/master object-format=sha1 agent=git/2.28.0\n"
    );
    let line = r.read_data_line().await.unwrap()??.as_bstr().unwrap();
    assert_eq!(line, "808e50d724f604f69ab93c6da2919c014667bedb refs/heads/master\n");
    let line = r.read_data_line().await;
    assert!(line.is_none(), "flush means `None`");
    let line = r.read_data_line().await;
    assert!(line.is_none(), "…which can't be overcome unless the reader is reset");
    assert_eq!(
        r.stopped_at(),
        Some(PacketLineRef::Flush),
        "it knows what stopped the reader"
    );

    drop(r);
    rd.reset();

    let mut r = rd.as_read();
    let line = r.read_data_line().await.unwrap()??.as_bstr().unwrap();
    assert_eq!(line.as_bstr(), "NAK\n");

    drop(r);

    let mut r = rd.as_read_with_sidebands(|_, _| std::ops::ControlFlow::Continue(()));
    let line = r.read_data_line().await.unwrap()??.as_bstr().unwrap();
    assert_eq!(
        line.as_bstr(),
        "\x02Enumerating objects: 3, done.\n",
        "sidebands are ignored entirely here"
    );
    for _ in 0..6 {
        let _discard_more_progress = r.read_data_line().await.unwrap()??.as_bstr().unwrap();
    }
    let line = r.read_data_line().await;
    assert!(line.is_none(), "and we have reached the end");

    Ok(())
}

#[crate::bisync::bisync]
#[cfg_attr(feature = "blocking-io", test)]
#[cfg_attr(all(feature = "async-io", not(feature = "blocking-io")), async_std::test)]
async fn empty_progress_and_error_sidebands_are_forwarded_without_panic() -> gix_testtools::TestResult {
    let input = b"0005\x020005\x030000";
    let mut rd = StreamingPeekableIter::new(&input[..], &[PacketLineRef::Flush], false);
    let mut seen = Vec::new();
    let mut reader = rd.as_read_with_sidebands(|is_err, data| {
        seen.push((is_err, data.to_owned()));
        std::ops::ControlFlow::Continue(())
    });

    let mut out = Vec::new();
    reader.read_to_end(&mut out).await?;
    drop(reader);

    assert_eq!(out, b"", "progress and error sidebands do not produce pack data");
    assert_eq!(
        seen,
        [(false, Vec::new()), (true, Vec::new())],
        "empty sideband payloads are still delivered to the progress handler"
    );

    Ok(())
}

/// Driven by `block_on()` so it can run under Miri, which doesn't support the reactor of `async_std::test`:
/// `cargo +nightly miri test -p gix-packetline --features async-io --test async-packetline with_block_on`.
#[cfg(all(feature = "async-io", not(feature = "blocking-io")))]
#[test]
fn progress_and_data_sidebands_with_block_on() -> gix_testtools::TestResult {
    let input = b"000b\x02hello\n000a\x01world0000";
    let mut rd = StreamingPeekableIter::new(&input[..], &[PacketLineRef::Flush], false);
    let mut seen = Vec::new();
    let mut reader = rd.as_read_with_sidebands(|is_err, data| {
        seen.push((is_err, data.to_owned()));
        std::ops::ControlFlow::Continue(())
    });

    let mut out = Vec::new();
    futures_lite::future::block_on(reader.read_to_end(&mut out))?;
    drop(reader);

    assert_eq!(out, b"world", "only the data sideband reaches the reader");
    assert_eq!(
        seen,
        [(false, b"hello".to_vec())],
        "the progress sideband is passed to the handler without its trailing newline"
    );

    Ok(())
}

/// Every other poll is pending, and the others produce a single byte.
#[cfg(all(feature = "async-io", not(feature = "blocking-io")))]
struct Stutter<'a> {
    input: &'a [u8],
    ready: bool,
}

#[cfg(all(feature = "async-io", not(feature = "blocking-io")))]
impl futures_io::AsyncRead for Stutter<'_> {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut [u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        self.ready = !self.ready;
        if !self.ready {
            cx.waker().wake_by_ref();
            return std::task::Poll::Pending;
        }
        let len = buf.len().min(1);
        std::pin::Pin::new(&mut self.input).poll_read(cx, &mut buf[..len])
    }
}

#[cfg(all(feature = "async-io", not(feature = "blocking-io")))]
#[test]
fn lines_are_continued_after_pending_reads_with_block_on() -> gix_testtools::TestResult {
    let input = b"000b\x02hello
000a\x01world0005\x010008\x03no
0007\x01!!0000rest";
    let mut rd = StreamingPeekableIter::new(Stutter { input, ready: true }, &[PacketLineRef::Flush], false);
    let mut seen = Vec::new();
    let mut reader = rd.as_read_with_sidebands(|is_err, data| {
        seen.push((is_err, data.to_owned()));
        ProgressAction::Continue(())
    });

    let mut out = Vec::new();
    futures_lite::future::block_on(reader.read_to_end(&mut out))?;
    assert_eq!(
        reader.stopped_at(),
        Some(PacketLineRef::Flush),
        "the delimiter is recognized even though it was read byte by byte"
    );
    drop(reader);

    assert_eq!(
        out, b"world!!",
        "only data is returned, without losing bytes at pending reads"
    );
    assert_eq!(
        seen,
        [(false, b"hello".to_vec()), (true, b"no".to_vec())],
        "progress and errors go to the handler, without their trailing newline"
    );
    assert_eq!(rd.into_inner().input, b"rest", "nothing is read past the delimiter");
    Ok(())
}

#[cfg(all(feature = "async-io", not(feature = "blocking-io")))]
#[test]
fn truncated_prefix_or_payload_after_pending_reads() -> gix_testtools::TestResult {
    let packet = b"000a\x01world";
    for end in 1..packet.len() {
        let input = &packet[..end];
        let mut rd = StreamingPeekableIter::new(Stutter { input, ready: true }, &[], false);
        let mut reader = rd.as_read_with_sidebands(|_, _| ProgressAction::Continue(()));
        let err = futures_lite::future::block_on(reader.read(&mut [0; 5]))
            .expect_err("a truncated packet must not yield partial data or signal a clean end");
        assert_eq!(
            err.kind(),
            std::io::ErrorKind::UnexpectedEof,
            "packet truncated after {end} bytes"
        );
    }
    Ok(())
}

#[cfg(all(feature = "async-io", not(feature = "blocking-io")))]
#[test]
fn with_sidebands_is_send() {
    fn assert_send<T: Send>(_: T) {}

    let mut rd = StreamingPeekableIter::new(&[][..], &[], false);
    assert_send(rd.as_read());
}

#[cfg(all(feature = "async-io", not(feature = "blocking-io")))]
#[test]
fn progress_handler_panic_leaves_reader_reusable_with_block_on() -> gix_testtools::TestResult {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    let input = b"0005\x02000a\x01world0000";
    let mut rd = StreamingPeekableIter::new(&input[..], &[PacketLineRef::Flush], false);
    let handler: fn(bool, &[u8]) -> ProgressAction = |_, _| panic!("progress handler panic");
    let mut reader = rd.as_read_with_sidebands(handler);
    let mut out = Vec::new();
    let panic = catch_unwind(AssertUnwindSafe(|| {
        futures_lite::future::block_on(reader.read_to_end(&mut out))
    }))
    .expect_err("the progress handler's panic reaches the caller");
    assert_eq!(
        panic.downcast_ref::<&str>(),
        Some(&"progress handler panic"),
        "the first read unwinds from the progress handler"
    );

    reader.set_progress_handler(Some(|_, _| ProgressAction::Continue(())));
    futures_lite::future::block_on(reader.read_to_end(&mut out))?;
    assert_eq!(out, b"world", "the next read starts at the following packet");
    Ok(())
}

#[crate::bisync::bisync]
#[cfg_attr(feature = "blocking-io", test)]
#[cfg_attr(all(feature = "async-io", not(feature = "blocking-io")), async_std::test)]
async fn peek_past_an_actual_eof_is_an_error() -> gix_testtools::TestResult {
    let input = b"0009ERR e";
    let mut rd = StreamingPeekableIter::new(&input[..], &[], false);
    let mut reader = rd.as_read();
    let res = reader.peek_data_line().await;
    assert_eq!(res.expect("one line")??, b"ERR e");

    let mut buf = String::new();
    reader.read_line_to_string(&mut buf).await?;
    assert_eq!(
        buf, "ERR e",
        "by default ERR lines won't propagate as failure but are merely text"
    );

    let res = reader.peek_data_line().await;
    let err = res.expect("an err").expect_err("foo");
    if cfg!(feature = "blocking-io") {
        insta::assert_debug_snapshot!(gix_testtools::redact_debug_snapshot(&err, &[]), "peeking past the end is not an error as the caller should make sure we don't try 'invalid' reads", @r#"
        Error {
            kind: UnexpectedEof,
            message: "failed to fill whole buffer",
        }
        "#);
    } else {
        insta::assert_debug_snapshot!(gix_testtools::redact_debug_snapshot(&err, &[]), "peeking past the end is not an error as the caller should make sure we don't try 'invalid' reads", @"
        Kind(
            UnexpectedEof,
        )
        ");
    }
    assert_eq!(
        err.kind(),
        std::io::ErrorKind::UnexpectedEof,
        "peeking past the end is not an error as the caller should make sure we don't try 'invalid' reads"
    );
    Ok(())
}

#[crate::bisync::bisync]
#[cfg_attr(feature = "blocking-io", test)]
#[cfg_attr(all(feature = "async-io", not(feature = "blocking-io")), async_std::test)]
async fn peek_past_a_delimiter_is_no_error() -> gix_testtools::TestResult {
    let input = b"0009hello0000";
    let mut rd = StreamingPeekableIter::new(&input[..], &[PacketLineRef::Flush], false);
    let mut reader = rd.as_read();
    let res = reader.peek_data_line().await;
    assert_eq!(res.expect("one line")??, b"hello");

    let mut buf = String::new();
    reader.read_line_to_string(&mut buf).await?;
    assert_eq!(buf, "hello");

    let res = reader.peek_data_line().await;
    assert!(
        res.is_none(),
        "peeking past a flush packet is a 'natural' event that should not cause an error"
    );
    Ok(())
}

#[crate::bisync::bisync]
#[cfg_attr(feature = "blocking-io", test)]
#[cfg_attr(all(feature = "async-io", not(feature = "blocking-io")), async_std::test)]
async fn handling_of_err_lines() {
    let input = b"0009ERR e0009ERR x0000";
    let mut rd = StreamingPeekableIter::new(&input[..], &[], false);
    rd.fail_on_err_lines(true);
    let mut buf = [0u8; 2];
    let mut reader = rd.as_read();
    let res = reader.read(buf.as_mut()).await;
    let err = res.unwrap_err();
    insta::assert_debug_snapshot!(err, "it respects errors and passes them on", @r#"
    Custom {
        kind: Other,
        error: Error {
            message: "e",
        },
    }
    "#);
    insta::assert_debug_snapshot!(err.into_inner()
            .expect("inner err")
            .downcast::<gix_packetline::read::Error>()
            .expect("it's this type")
            , "handling of err lines", @r#"
    Error {
        message: "e",
    }
    "#);
    let res = reader.read(buf.as_mut()).await;
    assert_eq!(
        res.expect("read to succeed - EOF"),
        0,
        "it stops reading after an error despite there being more to read"
    );
    reader.reset_with(&[PacketLineRef::Flush]);
    let res = reader.read(buf.as_mut()).await;
    insta::assert_debug_snapshot!(res.expect_err("after a reset it continues reading, but retains the 'fail_on_err_lines' setting"), "after a reset it continues reading, but retains the 'fail_on_err_lines' setting", @r#"
    Custom {
        kind: Other,
        error: Error {
            message: "x",
        },
    }
    "#);
    assert_eq!(
        reader.stopped_at(),
        None,
        "An error can also be the reason, which is not distinguishable from an EOF"
    );
}

#[crate::bisync::bisync]
#[cfg_attr(feature = "blocking-io", test)]
#[cfg_attr(all(feature = "async-io", not(feature = "blocking-io")), async_std::test)]
async fn empty_data_packets_do_not_end_a_byte_stream() -> gix_testtools::TestResult {
    let mut packets = StreamingPeekableIter::new(&b"00040008data00040000"[..], &[PacketLineRef::Flush], false);
    assert_eq!(
        packets.read_line().await.expect("empty data packet")??,
        PacketLineRef::Data(b"")
    );
    let mut reader = packets.as_read();
    let mut output = Vec::new();
    reader.read_to_end(&mut output).await?;
    assert_eq!(
        output, b"data",
        "byte streams skip empty data packets instead of returning premature EOF"
    );
    assert_eq!(reader.stopped_at(), Some(PacketLineRef::Flush));
    Ok(())
}

#[crate::bisync::bisync]
#[cfg_attr(feature = "blocking-io", test)]
#[cfg_attr(all(feature = "async-io", not(feature = "blocking-io")), async_std::test)]
async fn raw_sideband_handlers_preserve_packet_bytes() -> gix_testtools::TestResult {
    let payload = b"\xff\0one\nsecond\r\n";
    let mut input = format!("{:04x}", payload.len() + 5).into_bytes();
    input.push(2);
    input.extend_from_slice(payload);
    input.extend_from_slice(b"0000");
    let mut rd = StreamingPeekableIter::new(&input[..], &[PacketLineRef::Flush], false);
    let mut seen = Vec::new();
    #[cfg(all(feature = "async-io", not(feature = "blocking-io")))]
    use gix_packetline::async_io::WithSidebands;
    #[cfg(feature = "blocking-io")]
    use gix_packetline::blocking_io::WithSidebands;
    let mut reader = WithSidebands::with_raw_progress_handler(&mut rd, |is_error, data: &[u8]| {
        seen.push((is_error, data.to_vec()));
        std::ops::ControlFlow::Continue(())
    });
    let mut pack = Vec::new();
    reader.read_to_end(&mut pack).await?;
    drop(reader);
    assert_eq!(seen, [(false, payload.to_vec())]);
    assert!(pack.is_empty());
    Ok(())
}
