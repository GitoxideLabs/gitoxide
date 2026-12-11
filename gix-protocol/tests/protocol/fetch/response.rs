use crate::fetch::Cursor;
#[cfg(all(feature = "async-client", not(feature = "blocking-client")))]
use gix_packetline::async_io::StreamingPeekableIter;
#[cfg(feature = "blocking-client")]
use gix_packetline::blocking_io::StreamingPeekableIter;

fn mock_reader(path: &str) -> StreamingPeekableIter<Cursor> {
    use crate::fixture_bytes;
    let buf = fixture_bytes(path);
    StreamingPeekableIter::new(Cursor::new(buf), &[gix_packetline::PacketLineRef::Flush], false)
}

fn id(hex: &str) -> gix_hash::ObjectId {
    gix_hash::ObjectId::from_hex(hex.as_bytes()).expect("expect valid hex id")
}

#[test]
fn missing_required_features_are_unsupported() {
    for features in [Vec::new(), vec![("multi_ack_detailed", None)]] {
        let err = gix_protocol::fetch::Response::check_required_features(gix_transport::Protocol::V1, &features)
            .expect_err("the server lacks a capability required by this implementation");
        assert!(err.is_unsupported(), "another implementation can support these servers");
        assert!(
            !err.is_validation(),
            "missing server capabilities are not invalid caller input"
        );
    }
}

mod shallow_lines {
    use std::io::Write;

    #[cfg(feature = "blocking-client")]
    use std::io::Read;

    #[cfg(all(feature = "async-client", not(feature = "blocking-client")))]
    use futures_lite::io::AsyncReadExt;
    use gix_hash::Kind;
    use gix_protocol::fetch::{Response, response::ShallowUpdate};
    use gix_transport::Protocol;
    #[cfg(all(feature = "async-client", not(feature = "blocking-client")))]
    use gix_transport::client::async_io::ExtendedBufRead;
    #[cfg(feature = "blocking-client")]
    use gix_transport::client::blocking_io::ExtendedBufRead;

    use super::{Cursor, StreamingPeekableIter};
    use crate::TestResult;

    const PACK: &[u8] = b"PACK\0\xff";

    fn response(version: Protocol, sideband_all: bool, updates: &[&[u8]]) -> StreamingPeekableIter<Cursor> {
        fn packet(out: &mut Vec<u8>, band: Option<u8>, data: &[u8]) {
            write!(out, "{:04x}", 4 + usize::from(band.is_some()) + data.len()).expect("Vec writes are infallible");
            out.extend(band);
            out.extend_from_slice(data);
        }

        let mut out = Vec::new();
        let data_band = sideband_all.then_some(1);
        if version == Protocol::V2 {
            packet(&mut out, data_band, b"shallow-info\n");
        }
        for line in updates {
            if sideband_all {
                packet(&mut out, Some(2), b"progress\n");
            }
            packet(&mut out, data_band, line);
        }
        if version == Protocol::V2 {
            out.extend_from_slice(b"0001");
            packet(&mut out, data_band, b"packfile\n");
        } else {
            out.extend_from_slice(b"0000");
            packet(&mut out, None, b"NAK\n");
        }
        packet(&mut out, Some(1), PACK);
        out.extend_from_slice(b"0000");
        StreamingPeekableIter::new(Cursor::new(out), &[gix_packetline::PacketLineRef::Flush], false)
    }

    #[crate::bisync::bisync]
    #[cfg_attr(feature = "blocking-client", test)]
    #[cfg_attr(all(feature = "async-client", not(feature = "blocking-client")), async_std::test)]
    async fn uses_negotiated_width_and_ignores_the_rest_of_the_packet() -> TestResult {
        for &kind in Kind::all() {
            let shallow_id = kind.null();
            let unshallow_id = kind.empty_blob();
            let hex_suffix = "f".repeat(24); // SHA-1 plus this suffix also looks like a SHA-256 ID.
            let shallow = format!("shallow {shallow_id}{hex_suffix}");
            let mut unshallow = format!("unshallow {unshallow_id}").into_bytes();
            unshallow.extend_from_slice(b"\xff not hex\0\n");
            for (version, sideband_all) in [
                (Protocol::V0, false),
                (Protocol::V1, false),
                (Protocol::V2, false),
                (Protocol::V2, true),
            ] {
                let mut packets = response(version, sideband_all, &[shallow.as_bytes(), &unshallow]);
                let mut progress = 0;
                let mut reader = packets.as_read_without_sidebands();
                if sideband_all {
                    ExtendedBufRead::set_progress_handler(
                        &mut reader,
                        Some(Box::new(|is_err, text| {
                            assert!(!is_err, "this is a progress packet");
                            assert_eq!(text, b"progress", "the sideband reader forwards progress text");
                            progress += 1;
                            std::ops::ControlFlow::Continue(())
                        })),
                    );
                }
                let result = Response::from_line_reader(version, kind, &mut reader, true, false).await?;
                assert_eq!(
                    result.shallow_updates(),
                    &[
                        ShallowUpdate::Shallow(shallow_id),
                        ShallowUpdate::Unshallow(unshallow_id)
                    ],
                    "{version:?}, {kind:?}: only the negotiated number of hex digits counts"
                );
                assert!(result.has_pack(), "the parser stops before reading the pack");
                ExtendedBufRead::set_progress_handler(
                    &mut reader,
                    Some(Box::new(|_, _| std::ops::ControlFlow::Continue(()))),
                );
                let mut pack = Vec::new();
                reader.read_to_end(&mut pack).await?;
                assert_eq!(pack, PACK, "the complete pack remains available");
                drop(reader);
                assert_eq!(progress, if sideband_all { 2 } else { 0 }, "progress is not lost");
            }
        }
        Ok(())
    }

    #[crate::bisync::bisync]
    #[cfg_attr(feature = "blocking-client", test)]
    #[cfg_attr(all(feature = "async-client", not(feature = "blocking-client")), async_std::test)]
    async fn rejects_short_and_non_hex_ids() {
        for &kind in Kind::all() {
            let short = "a".repeat((kind.len_in_hex() - 1).min(40));
            let non_hex = format!("{}z", "a".repeat(kind.len_in_hex() - 1));
            for version in [Protocol::V0, Protocol::V1, Protocol::V2] {
                for command in ["shallow", "unshallow"] {
                    for invalid in [&short, &non_hex] {
                        let line = format!("{command} {invalid}");
                        let mut packets = response(version, false, &[line.as_bytes()]);
                        let err = Response::from_line_reader(
                            version,
                            kind,
                            &mut packets.as_read_without_sidebands(),
                            true,
                            false,
                        )
                        .await
                        .expect_err("a malformed shallow update is not pack data");
                        assert!(
                            err.is_corrupted(),
                            "{version:?}, {kind:?}: {line:?} is corrupt: {err:#?}"
                        );
                    }
                }
            }
        }
    }
}

mod v1 {
    mod from_line_reader {
        use crate::TestResult;
        use gix_hash::Kind::Sha1;
        #[cfg(feature = "blocking-client")]
        use std::io::Read;

        #[cfg(all(feature = "async-client", not(feature = "blocking-client")))]
        use futures_lite::io::AsyncReadExt;
        use gix_protocol::fetch::{
            self,
            response::{Acknowledgement, ShallowUpdate},
        };
        use gix_transport::Protocol;

        use crate::fetch::response::{id, mock_reader};

        #[crate::bisync::bisync]
        #[cfg_attr(feature = "blocking-client", test)]
        #[cfg_attr(all(feature = "async-client", not(feature = "blocking-client")), async_std::test)]
        async fn clone() -> TestResult {
            let mut provider = mock_reader("v1/clone-only.response");
            let mut reader = provider.as_read_without_sidebands();
            let r = fetch::Response::from_line_reader(Protocol::V1, Sha1, &mut reader, true, false).await?;
            assert_eq!(r.acknowledgements(), &[Acknowledgement::Nak]);
            assert!(r.has_pack());
            let mut buf = Vec::new();
            let bytes_read = reader.read_to_end(&mut buf).await?;
            assert_eq!(bytes_read, 1090, "should be able to read the whole pack");
            Ok(())
        }

        #[crate::bisync::bisync]
        #[cfg_attr(feature = "blocking-client", test)]
        #[cfg_attr(all(feature = "async-client", not(feature = "blocking-client")), async_std::test)]
        async fn shallow_clone() -> TestResult {
            let mut provider = mock_reader("v1/clone-deepen-1.response");
            let mut reader = provider.as_read_without_sidebands();
            let r = fetch::Response::from_line_reader(Protocol::V1, Sha1, &mut reader, true, false).await?;
            assert_eq!(
                r.shallow_updates(),
                &[ShallowUpdate::Shallow(id("808e50d724f604f69ab93c6da2919c014667bedb"))]
            );
            assert_eq!(r.acknowledgements(), &[Acknowledgement::Nak]);
            assert!(r.has_pack());
            let mut buf = Vec::new();
            let bytes_read = reader.read_to_end(&mut buf).await?;
            assert_eq!(bytes_read, 1989, "should be able to read the whole pack");
            Ok(())
        }

        #[crate::bisync::bisync]
        #[cfg_attr(feature = "blocking-client", test)]
        #[cfg_attr(all(feature = "async-client", not(feature = "blocking-client")), async_std::test)]
        async fn empty_shallow_clone_due_to_depth_being_too_high() -> TestResult {
            let mut provider = mock_reader("v1/clone-deepen-5.response");
            let mut reader = provider.as_read_without_sidebands();
            let r = fetch::Response::from_line_reader(Protocol::V1, Sha1, &mut reader, true, false).await?;
            assert!(r.shallow_updates().is_empty());
            assert_eq!(r.acknowledgements(), &[Acknowledgement::Nak]);
            assert!(r.has_pack());
            let mut buf = Vec::new();
            let bytes_read = reader.read_to_end(&mut buf).await?;
            assert_eq!(bytes_read, 1988, "should be able to read the whole pack");
            Ok(())
        }

        #[crate::bisync::bisync]
        #[cfg_attr(feature = "blocking-client", test)]
        #[cfg_attr(all(feature = "async-client", not(feature = "blocking-client")), async_std::test)]
        async fn unshallow_fetch() -> TestResult {
            let mut provider = mock_reader("v1/fetch-unshallow.response");
            let mut reader = provider.as_read_without_sidebands();
            let r = fetch::Response::from_line_reader(Protocol::V1, Sha1, &mut reader, true, true).await?;
            assert_eq!(
                r.acknowledgements(),
                &[
                    Acknowledgement::Common(id("f99771fe6a1b535783af3163eba95a927aae21d5")),
                    Acknowledgement::Common(id("2d9d136fb0765f2e24c44a0f91984318d580d03b")),
                    Acknowledgement::Common(id("dfd0954dabef3b64f458321ef15571cc1a46d552")),
                ]
            );
            assert_eq!(
                r.shallow_updates(),
                &[
                    ShallowUpdate::Unshallow(id("2d9d136fb0765f2e24c44a0f91984318d580d03b")),
                    ShallowUpdate::Unshallow(id("dfd0954dabef3b64f458321ef15571cc1a46d552"))
                ]
            );
            assert!(r.has_pack());
            let mut pack = Vec::new();
            reader.read_to_end(&mut pack).await?;
            assert_eq!(
                pack.len(),
                2662,
                "should be able to read the whole pack (and progress info)"
            );
            Ok(())
        }

        #[crate::bisync::bisync]
        #[cfg_attr(feature = "blocking-client", test)]
        #[cfg_attr(all(feature = "async-client", not(feature = "blocking-client")), async_std::test)]
        async fn fetch_acks_without_pack() -> TestResult {
            let mut provider = mock_reader("v1/fetch-no-pack.response");
            let r = fetch::Response::from_line_reader(
                Protocol::V1,
                Sha1,
                &mut provider.as_read_without_sidebands(),
                true,
                true,
            )
            .await?;
            assert_eq!(
                r.acknowledgements(),
                &[
                    Acknowledgement::Common(id("47ee0b7fe4f3a7d776c78794873e6467e1c47e59")),
                    Acknowledgement::Common(id("3f02c0ad360d96e8dbba92f97b42ebbaa4319db1")),
                    Acknowledgement::Nak,
                ]
            );
            Ok(())
        }

        #[crate::bisync::bisync]
        #[cfg_attr(feature = "blocking-client", test)]
        #[cfg_attr(all(feature = "async-client", not(feature = "blocking-client")), async_std::test)]
        async fn fetch_acks_and_pack() -> TestResult {
            let mut provider = mock_reader("v1/fetch.response");
            let mut reader = provider.as_read_without_sidebands();
            let r = fetch::Response::from_line_reader(Protocol::V1, Sha1, &mut reader, true, true).await?;
            assert_eq!(
                r.acknowledgements(),
                &[
                    Acknowledgement::Common(id("6504930888c9c5337e7e065c964f87b60d16a7d7")),
                    Acknowledgement::Common(id("fe17165c392110d1305674c06e4aec35728bfab7")),
                    Acknowledgement::Common(id("f22743895a3024bb0c958335981439f1fa747d57")),
                    Acknowledgement::Ready,
                    Acknowledgement::Nak,
                ]
            );
            assert!(r.has_pack());
            let mut buf = Vec::new();
            let bytes_read = reader.read_to_end(&mut buf).await?;
            assert_eq!(bytes_read, 9703, "should be able to read the whole pack");
            Ok(())
        }
    }

    mod arguments {
        use crate::TestResult;
        use bstr::ByteSlice;
        use gix_protocol::{Command, fetch};
        use gix_transport::{Protocol, client::Capabilities};

        use crate::fetch::{response::id, transport};

        #[crate::bisync::bisync]
        #[cfg_attr(feature = "blocking-client", test)]
        #[cfg_attr(all(feature = "async-client", not(feature = "blocking-client")), async_std::test)]
        async fn all() -> TestResult {
            let (caps, _) = Capabilities::from_bytes(&b"7814e8a05a59c0cf5fb186661d1551c75d1299b5 HEAD\0multi_ack thin-pack filter side-band side-band-64k ofs-delta shallow deepen-since deepen-not deepen-relative no-progress include-tag multi_ack_detailed symref=HEAD:refs/heads/master object-format=sha1 agent=git/2.28.0"[..])
                ?;
            let mut args = fetch::Arguments::new(
                Protocol::V1,
                Command::Fetch.default_features(Protocol::V1, &caps),
                false,
            );
            assert!(
                args.is_stateless(true /* transport is stateless */),
                "V1 is stateless if the transport is connection oriented"
            );
            assert!(
                !args.is_stateless(false /* transport is stateless */),
                "otherwise V1 is stateful"
            );
            assert!(args.can_use_shallow());
            assert!(args.can_use_deepen());
            assert!(args.can_use_deepen_not());
            assert!(args.can_use_deepen_relative());
            assert!(args.can_use_deepen_since());
            assert!(args.can_use_filter());
            assert!(args.can_use_include_tag());
            assert!(
                !args.can_use_ref_in_want(),
                "V2 only feature, and we initialize capabilities with V1 for convenience"
            );
            assert!(args.is_empty());

            args.shallow(id("97c5a932b3940a09683e924ef6a92b31a6f7c6de"));
            args.deepen(1);
            args.deepen_since(123456);
            args.deepen_not("tag".into());
            args.want(id("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"));
            // Request relative deepening after `want()` to verify it still lands on the first `want` line.
            args.deepen_relative();
            args.have(id("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"));

            let mut out = Vec::new();
            let mut transport = transport(
                &mut out,
                "v1/clone.response",
                Protocol::V2,
                gix_transport::client::git::ConnectMode::Daemon,
            );

            let _response = args.send(&mut transport, true).await?;
            drop(_response);
            assert_eq!(
                out.as_slice().as_bstr(),
                "009ewant aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa thin-pack side-band-64k ofs-delta shallow deepen-since deepen-not multi_ack_detailed filter deepen-relative
0035shallow 97c5a932b3940a09683e924ef6a92b31a6f7c6de
000ddeepen 1
0018deepen-since 123456
0013deepen-not tag
00000032have bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb
0009done
",
                "relative depth belongs on the first want, followed by `shallow` and `deepen*` lines"
            );
            Ok(())
        }
    }
}
mod v2 {
    mod from_line_reader {
        use crate::TestResult;
        use gix_hash::Kind::Sha1;
        #[cfg(feature = "blocking-client")]
        use std::io::Read;

        #[cfg(all(feature = "async-client", not(feature = "blocking-client")))]
        use futures_lite::io::AsyncReadExt;
        use gix_protocol::fetch::{
            self,
            response::{Acknowledgement, ShallowUpdate},
        };
        use gix_transport::Protocol;
        #[cfg(all(feature = "async-client", not(feature = "blocking-client")))]
        use gix_transport::client::async_io::HandleProgress;
        #[cfg(feature = "blocking-client")]
        use gix_transport::client::blocking_io::HandleProgress;

        use crate::fetch::response::{id, mock_reader};

        #[crate::bisync::bisync]
        #[cfg_attr(feature = "blocking-client", test)]
        #[cfg_attr(all(feature = "async-client", not(feature = "blocking-client")), async_std::test)]
        async fn clone() -> TestResult {
            for keepalive in [false, true] {
                let fixture = format!(
                    "v2/clone-only{}.response",
                    if keepalive {
                        "-with-keepalive"
                    } else {
                        Default::default()
                    }
                );
                let mut provider = mock_reader(&fixture);
                let mut reader = provider.as_read_without_sidebands();
                let r = fetch::Response::from_line_reader(Protocol::V2, Sha1, &mut reader, true, true).await?;
                assert!(r.acknowledgements().is_empty(), "it should go straight to the packfile");
                assert!(r.has_pack());
                reader.set_progress_handler(Some(Box::new(|_is_err, _text| std::ops::ControlFlow::Continue(()))));
                let mut buf = Vec::new();
                let bytes_read = reader.read_to_end(&mut buf).await?;
                assert_eq!(bytes_read, 876, "should be able to read the whole pack");
            }
            Ok(())
        }

        #[crate::bisync::bisync]
        #[cfg_attr(feature = "blocking-client", test)]
        #[cfg_attr(all(feature = "async-client", not(feature = "blocking-client")), async_std::test)]
        async fn shallow_clone() -> TestResult {
            let mut provider = mock_reader("v2/clone-deepen-1.response");
            let mut reader = provider.as_read_without_sidebands();
            let r = fetch::Response::from_line_reader(Protocol::V2, Sha1, &mut reader, true, true).await?;
            assert!(r.acknowledgements().is_empty(), "it should go straight to the packfile");
            assert_eq!(
                r.shallow_updates(),
                &[ShallowUpdate::Shallow(id("808e50d724f604f69ab93c6da2919c014667bedb"))]
            );
            assert!(r.has_pack());
            let mut pack = Vec::new();
            reader.read_to_end(&mut pack).await?;
            assert_eq!(pack.len(), 1991, "should be able to read the whole pack");
            Ok(())
        }

        #[crate::bisync::bisync]
        #[cfg_attr(feature = "blocking-client", test)]
        #[cfg_attr(all(feature = "async-client", not(feature = "blocking-client")), async_std::test)]
        async fn unshallow_fetch() -> TestResult {
            let mut provider = mock_reader("v2/fetch-unshallow.response");
            let mut reader = provider.as_read_without_sidebands();
            let r = fetch::Response::from_line_reader(Protocol::V2, Sha1, &mut reader, true, true).await?;
            assert_eq!(
                r.acknowledgements(),
                &[
                    Acknowledgement::Common(id("f99771fe6a1b535783af3163eba95a927aae21d5")),
                    Acknowledgement::Common(id("2d9d136fb0765f2e24c44a0f91984318d580d03b")),
                    Acknowledgement::Common(id("dfd0954dabef3b64f458321ef15571cc1a46d552")),
                    Acknowledgement::Ready,
                ]
            );
            assert_eq!(
                r.shallow_updates(),
                &[
                    ShallowUpdate::Unshallow(id("2d9d136fb0765f2e24c44a0f91984318d580d03b")),
                    ShallowUpdate::Unshallow(id("dfd0954dabef3b64f458321ef15571cc1a46d552"))
                ]
            );
            assert!(r.has_pack());
            let mut pack = Vec::new();
            reader.read_to_end(&mut pack).await?;
            assert_eq!(
                pack.len(),
                2664,
                "should be able to read the whole pack (and progress info)"
            );
            Ok(())
        }

        #[crate::bisync::bisync]
        #[cfg_attr(feature = "blocking-client", test)]
        #[cfg_attr(all(feature = "async-client", not(feature = "blocking-client")), async_std::test)]
        async fn empty_shallow_clone() -> TestResult {
            let mut provider = mock_reader("v2/clone-deepen-5.response");
            let mut reader = provider.as_read_without_sidebands();
            let r = fetch::Response::from_line_reader(Protocol::V2, Sha1, &mut reader, true, true).await?;
            assert!(r.acknowledgements().is_empty(), "it should go straight to the packfile");
            assert!(r.shallow_updates().is_empty(), "it should go straight to the packfile");
            assert!(r.has_pack());
            let mut pack = Vec::new();
            let bytes_read = reader.read_to_end(&mut pack).await?;
            assert_eq!(bytes_read, 1989, "should be able to read the whole pack");
            Ok(())
        }

        #[crate::bisync::bisync]
        #[cfg_attr(feature = "blocking-client", test)]
        #[cfg_attr(all(feature = "async-client", not(feature = "blocking-client")), async_std::test)]
        async fn clone_with_sidebands() -> TestResult {
            let mut provider = mock_reader("v2/clone-only-2.response");
            let mut reader = provider.as_read_without_sidebands();
            let r = fetch::Response::from_line_reader(Protocol::V2, Sha1, &mut reader, true, true).await?;
            assert!(r.acknowledgements().is_empty(), "it should go straight to the packfile");
            assert!(r.has_pack());

            let mut buf = Vec::new();
            reader.set_progress_handler(Some(Box::new(|is_err: bool, _data: &[u8]| {
                assert!(!is_err, "fixture does not have an error");
                std::ops::ControlFlow::Continue(())
            }) as HandleProgress));
            let bytes_read = reader.read_to_end(&mut buf).await?;
            assert_eq!(bytes_read, 1643, "should be able to read the whole pack");
            assert_eq!(&buf[..4], b"PACK");
            assert_eq!(
                gix_hash::ObjectId::from_bytes_or_panic(&buf[buf.len() - gix_hash::Kind::Sha1.len_in_bytes()..]),
                "f34c9be7e0c3ef2c3ed7c62cc7791dbf6dc5ec9a"
            );
            Ok(())
        }

        #[crate::bisync::bisync]
        #[cfg_attr(feature = "blocking-client", test)]
        #[cfg_attr(all(feature = "async-client", not(feature = "blocking-client")), async_std::test)]
        async fn fetch_acks_without_pack() -> TestResult {
            let mut provider = mock_reader("v2/fetch-no-pack.response");
            let r = fetch::Response::from_line_reader(
                Protocol::V2,
                Sha1,
                &mut provider.as_read_without_sidebands(),
                true,
                true,
            )
            .await?;
            assert_eq!(r.acknowledgements(), &[Acknowledgement::Nak]);
            Ok(())
        }

        #[crate::bisync::bisync]
        #[cfg_attr(feature = "blocking-client", test)]
        #[cfg_attr(all(feature = "async-client", not(feature = "blocking-client")), async_std::test)]
        async fn fetch_with_err_response() {
            let mut error_snapshots = Vec::new();
            let mut provider = mock_reader("v2/fetch-err-line.response");
            provider.fail_on_err_lines(true);
            let mut sidebands = provider.as_read_without_sidebands();
            match fetch::Response::from_line_reader(Protocol::V2, Sha1, &mut sidebands, true, true).await {
                Ok(_) => panic!("need error response"),
                Err(err) => {
                    let packetline_err = err
                        .downcast_any_ref::<gix_transport::packetline::read::Error>()
                        .unwrap_or_else(|| panic!("the remote ERR packet is retained in the error chain: {err:#?}"));
                    error_snapshots.push(gix_testtools::redact_debug_snapshot(&(packetline_err), &[]));
                }
            }
            insta::assert_debug_snapshot!(error_snapshots, "fetch with err response", @r#"
            [
                Error {
                    message: "segmentation fault\n",
                },
            ]
            "#);
        }

        #[crate::bisync::bisync]
        #[cfg_attr(feature = "blocking-client", test)]
        #[cfg_attr(all(feature = "async-client", not(feature = "blocking-client")), async_std::test)]
        async fn fetch_acks_and_pack() -> TestResult {
            let mut provider = mock_reader("v2/fetch.response");
            let mut reader = provider.as_read_without_sidebands();
            let r = fetch::Response::from_line_reader(Protocol::V2, Sha1, &mut reader, true, true).await?;
            assert_eq!(
                r.acknowledgements(),
                &[
                    Acknowledgement::Common(id("190c3f6b2319c1f4ec854215533caf8623f8f870")),
                    Acknowledgement::Common(id("97c5a932b3940a09683e924ef6a92b31a6f7c6de")),
                    Acknowledgement::Ready,
                ]
            );
            assert!(r.has_pack());
            let mut buf = Vec::new();
            reader.set_progress_handler(Some(Box::new(|a: bool, b: &[u8]| {
                gix_protocol::RemoteProgress::translate_to_progress(a, b, &mut gix_utils::progress::Discard);
                std::ops::ControlFlow::Continue(())
            }) as HandleProgress));
            let bytes_read = reader.read_to_end(&mut buf).await?;
            assert_eq!(bytes_read, 5360, "should be able to read the whole pack");
            Ok(())
        }
    }

    mod arguments {
        use crate::TestResult;
        use bstr::ByteSlice;
        use gix_protocol::{Command, fetch};
        use gix_transport::{Protocol, client::Capabilities};

        use crate::fetch::{response::id, transport};

        #[crate::bisync::bisync]
        #[cfg_attr(feature = "blocking-client", test)]
        #[cfg_attr(all(feature = "async-client", not(feature = "blocking-client")), async_std::test)]
        async fn all() -> TestResult {
            let (caps, _) = Capabilities::from_bytes(&b"7814e8a05a59c0cf5fb186661d1551c75d1299b5 HEAD\0multi_ack thin-pack filter side-band side-band-64k ofs-delta shallow deepen-since deepen-not deepen-relative no-progress include-tag multi_ack_detailed symref=HEAD:refs/heads/master object-format=sha1 agent=git/2.28.0"[..])
                ?;
            let mut args = fetch::Arguments::new(
                Protocol::V2,
                Command::Fetch.default_features(Protocol::V1, &caps),
                false,
            );
            assert!(args.can_use_shallow());
            assert!(args.can_use_deepen());
            assert!(args.can_use_deepen_not());
            assert!(args.can_use_deepen_relative());
            assert!(args.can_use_deepen_since());
            assert!(args.can_use_filter());
            assert!(args.can_use_include_tag());
            assert!(
                !args.can_use_ref_in_want(),
                "V2 only feature, and we initialize capabilities with V1 for convenience"
            );
            assert!(args.is_empty());

            args.shallow(id("97c5a932b3940a09683e924ef6a92b31a6f7c6de"));
            args.deepen(1);
            args.deepen_relative();
            args.deepen_since(123456);
            args.deepen_not("tag".into());
            args.want(id("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"));
            args.have(id("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"));

            let mut out = Vec::new();
            let mut transport = transport(
                &mut out,
                "v1/clone.response",
                Protocol::V2,
                gix_transport::client::git::ConnectMode::Daemon,
            );

            let _response = args.send(&mut transport, true).await?;
            drop(_response);
            assert_eq!(out.as_slice().as_bstr(), "0012command=fetch\n0001000ethin-pack\n000eofs-delta\n0035shallow 97c5a932b3940a09683e924ef6a92b31a6f7c6de\n000ddeepen 1\n0014deepen-relative\n0018deepen-since 123456\n0013deepen-not tag\n0032want aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
0032have bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\n0009done\n0000");
            Ok(())
        }
    }
}
