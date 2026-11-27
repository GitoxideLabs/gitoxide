mod stats {
    mod from_bytes {
        use gix_filter::eol;

        #[test]
        fn all() {
            let stats = eol::Stats::from_bytes(b"\n\r\nhi\rho\0\tanother line\nother\r\nmixed");
            assert_eq!(
                stats,
                eol::Stats {
                    null: 1,
                    lone_cr: 1,
                    lone_lf: 2,
                    crlf: 2,
                    printable: 27,
                    non_printable: 1,
                }
            );
            assert!(stats.is_binary());
        }

        #[test]
        fn trailing_dos_eof_marker_is_not_counted_as_non_printable() {
            let stats = eol::Stats::from_bytes(b"hello\r\n\x1a");
            assert_eq!(
                stats,
                eol::Stats {
                    null: 0,
                    lone_cr: 0,
                    lone_lf: 0,
                    crlf: 1,
                    printable: 5,
                    non_printable: 0,
                }
            );
            assert!(
                !stats.is_binary(),
                "text that ends with a DOS EOF (\x1a) marker is still text"
            );

            let stats = eol::Stats::from_bytes(b"hello\r\n\x1a\x1a");
            assert_eq!(stats.non_printable, 1, "only the very last byte is discounted");
            assert!(
                stats.is_binary(),
                "a marker anywhere else keeps counting as unprintable"
            );
        }

        #[test]
        fn all_byte_values() {
            let mut bytes: Vec<u8> = (0..=u8::MAX).collect();
            for order in ["ascending", "descending"] {
                assert_eq!(
                    eol::Stats::from_bytes(&bytes),
                    eol::Stats {
                        null: 1,
                        lone_cr: 1,
                        lone_lf: 1,
                        crlf: 0,
                        printable: 227,
                        non_printable: 27,
                    },
                    "{order}: besides line endings, all control characters but BS, HT, FF and ESC are non-printable, as is DEL"
                );
                bytes.reverse();
            }
        }

        #[test]
        fn few_control_characters() {
            assert_eq!(
                eol::Stats::from_bytes(b"\ta\x7f\0"),
                eol::Stats {
                    null: 1,
                    printable: 2,
                    non_printable: 2,
                    ..Default::default()
                },
                "HT is printable, DEL is not, and neither hides the null byte"
            );
        }

        #[test]
        fn line_endings_at_any_position_in_inputs_of_various_lengths() {
            assert_eq!(eol::Stats::from_bytes(b""), eol::Stats::default(), "nothing to count");
            // Around the limits of what's counted at once, and of how much is counted before taking sums.
            for len in [
                1, 2, 3, 31, 32, 33, 34, 63, 64, 65, 66, 8159, 8160, 8161, 8162, 8191, 8192, 8193, 8194, 16321, 16322,
                20_000,
            ] {
                let bytes: Vec<u8> = b"\r\n".iter().copied().cycle().take(len + 1).collect();
                assert_eq!(
                    eol::Stats::from_bytes(&bytes[..len]),
                    eol::Stats {
                        lone_cr: len % 2,
                        crlf: len / 2,
                        ..Default::default()
                    },
                    "{len}: all CRLF, with a trailing CR if the length is odd"
                );
                assert_eq!(
                    eol::Stats::from_bytes(&bytes[1..]),
                    eol::Stats {
                        lone_cr: (len - 1) % 2,
                        lone_lf: 1,
                        crlf: (len - 1) / 2,
                        ..Default::default()
                    },
                    "{len}: the same, but shifted by one byte to start with LF"
                );
            }
        }
    }
}

pub(crate) mod convert_to_git;
mod convert_to_worktree;
