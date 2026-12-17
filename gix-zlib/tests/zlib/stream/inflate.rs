use std::io;
use std::io::Write as _;

use gix_zlib::stream::deflate;
use gix_zlib::stream::inflate;

#[test]
fn measure_reports_sizes_and_leaves_what_follows_unread() -> io::Result<()> {
    let mut input = deflated(b"first stream, which is a bit longer");
    let first_len = input.len();
    input.extend(deflated(b"second"));
    input.extend_from_slice(b"trailer");

    let mut measure = inflate::Measure::default();
    let mut rd = input.as_slice();
    assert_eq!(measure.read(&mut rd, None)?, (35, first_len as u64));
    assert_eq!(measure.read(&mut rd, None)?, (6, (input.len() - first_len - 7) as u64));
    assert_eq!(rd, b"trailer");
    Ok(())
}

#[test]
fn bounded_measurement_stops_before_consuming_the_stream() -> gix_error::TestResult {
    use std::io::Read as _;

    let body = vec![b'a'; 128 * 1024];
    let mut input = crate::stream::deflate::compressed(&body, gix_zlib::Compression::NONE);
    let stream_len = input.len();
    input.extend_from_slice(b"next stream");
    let mut measure = inflate::Measure::default();

    for limit in [0, 7, 64 * 1024 + 7] {
        let mut rd = io::BufReader::with_capacity(32, input.as_slice());
        let err = measure
            .read(&mut rd, Some(limit))
            .expect_err("the declared size is smaller than the body");
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput, "excess output is invalid");
        assert!(
            input.len() - rd.get_ref().len() <= limit as usize + 64,
            "measurement stops near the limit even with stored-block framing and read-ahead at limit {limit}"
        );
    }

    for (capacity, limit) in [(4096, None), (input.len(), Some(body.len() as u64))] {
        let mut rd = io::BufReader::with_capacity(capacity, input.as_slice());
        assert_eq!(
            measure.read(&mut rd, limit)?,
            (body.len() as u64, stream_len as u64),
            "each call uses its own limit and an exact fit finishes"
        );
        let mut remaining = Vec::new();
        rd.read_to_end(&mut remaining)?;
        assert_eq!(remaining, b"next stream", "the next stream is left unread");
    }
    Ok(())
}

#[test]
fn measure_handles_every_truncation_boundary() -> gix_error::TestResult {
    let data = b"truncation can interrupt the header, body, or checksum";
    let input = crate::stream::deflate::compressed(data, gix_zlib::Compression::NONE);
    // A single stored block makes partial output sizes predictable: two zlib header bytes,
    // five stored-block header bytes, the literal body, and four Adler-32 bytes.
    assert_eq!(
        input.len(),
        data.len() + 11,
        "the fixture contains exactly one stored block"
    );
    assert_eq!(
        &input[7..input.len() - 4],
        data,
        "the stored block contains the literal body"
    );

    for mut measure in [inflate::Measure::default(), inflate::Measure::with_checksum()] {
        for capacity in [1, input.len()] {
            for end in 0..=input.len() {
                let mut rd = io::BufReader::with_capacity(capacity, &input[..end]);
                let result = measure.read(&mut rd, None);
                if end < input.len() {
                    let err = result.expect_err("measurement requires a complete zlib stream");
                    assert_eq!(
                        err.kind(),
                        io::ErrorKind::UnexpectedEof,
                        "truncation at byte {end} with reader capacity {capacity} must report UnexpectedEof"
                    );
                    continue;
                }
                assert_eq!(
                    result?,
                    (data.len() as u64, input.len() as u64),
                    "measurement reports both sizes for complete input with reader capacity {capacity}"
                );
            }
        }
    }
    Ok(())
}

#[test]
fn measure_rejects_corrupt_streams() {
    let mut corrupt_header = deflated(b"the header check protects this data");
    corrupt_header[0] = 0xff;
    let err = inflate::Measure::default()
        .read(&mut corrupt_header.as_slice(), None)
        .expect_err("a corrupt stream must fail");
    assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
}

#[test]
fn checked_measurement_reuses_the_output_window() -> gix_error::TestResult {
    let data = b"back-references cross output buffer boundaries".repeat(4096);
    let mut input = crate::stream::deflate::compressed(&data, gix_zlib::Compression::DEFAULT);
    let stream_len = input.len();
    input.extend_from_slice(b"next stream");
    let mut measure = inflate::Measure::with_checksum();

    for limit in [0, 7, 64 * 1024, data.len() as u64 - 1] {
        let err = measure
            .read(&mut input.as_slice(), Some(limit))
            .expect_err("checked measurement enforces the output limit");
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput, "excess output is invalid");
    }

    let mut rd = input.as_slice();
    assert_eq!(
        measure.read(&mut rd, Some(data.len() as u64))?,
        (data.len() as u64, stream_len as u64),
        "the decoder can validate an exact fit across output windows"
    );
    assert_eq!(rd, b"next stream", "checked measurement stops at the trailer");

    input[stream_len - 1] ^= 0xff;
    let err = measure
        .read(&mut input.as_slice(), None)
        .expect_err("checked measurement rejects an invalid checksum after reusing the output window");
    assert_eq!(
        err.kind(),
        io::ErrorKind::InvalidInput,
        "a checksum mismatch is invalid input"
    );
    Ok(())
}

#[test]
fn scanner_measures_without_validating_the_checksum() -> gix_error::TestResult {
    let data = b"measure a stream with an invalid checksum";
    let mut input = deflated(data);
    *input.last_mut().expect("a zlib stream ends with a checksum") ^= 0xff;

    assert_eq!(
        inflate::Measure::default().read(&mut input.as_slice(), None)?,
        (data.len() as u64, input.len() as u64),
        "the scanner can measure the stream without validating the checksum"
    );
    Ok(())
}

fn deflated(data: &[u8]) -> Vec<u8> {
    let mut out = deflate::Write::new(Vec::new(), gix_zlib::Compression::BEST_SPEED);
    out.write_all(data).expect("in-memory writes never fail");
    out.flush().expect("in-memory flushes never fail");
    out.into_inner()
}
