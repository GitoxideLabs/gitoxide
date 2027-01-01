use gix_date::Time;

mod baseline;
mod format;
mod parse;

#[test]
fn is_set() {
    assert!(!Time::default().is_set());
    assert!(
        Time {
            seconds: 1,
            ..Default::default()
        }
        .is_set()
    );
}

#[cfg(unix)]
mod now_local {
    use gix_date::Time;

    #[test]
    fn known_timezone() -> gix_testtools::TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let _env = gix_testtools::Env::new().set("TZ", "EST5");
        let before = Time::now_utc().seconds;
        let local = Time::now_local().expect("a valid local timezone is available");
        let after = Time::now_utc().seconds;
        assert_eq!(local.offset, -5 * 60 * 60);
        assert!((before..=after).contains(&local.seconds));
        assert_eq!(Time::now_local_or_utc().offset, local.offset);
        Ok(())
    }

    #[test]
    fn unavailable_timezone() -> gix_testtools::TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let dir = gix_testtools::tempfile::tempdir()?;
        let missing = dir.path().join("missing-timezone");
        let _env = gix_testtools::Env::new().set("TZ", missing.to_str().expect("UTF-8 temporary path"));
        assert!(
            Time::now_local().is_none(),
            "an unavailable timezone must not be reported as local time"
        );
        let before = Time::now_utc().seconds;
        let fallback = Time::now_local_or_utc();
        let after = Time::now_utc().seconds;
        assert_eq!(fallback.offset, 0, "the infallible variant falls back to UTC");
        assert!((before..=after).contains(&fallback.seconds));
        Ok(())
    }
}

mod write_to {
    use bstr::ByteSlice;
    use gix_date::{SecondsSinceUnixEpoch, Time, parse::TimeBuf};

    #[test]
    fn invalid() {
        let time = Time {
            seconds: 0,
            offset: (100 * 60 * 60) + 30 * 60,
        };
        let err = time.write_to(&mut Vec::new()).unwrap_err();
        insta::assert_debug_snapshot!(err, "invalid", @r#"
        Custom {
            kind: Other,
            error: "Cannot represent offsets larger than +-9900",
        }
        "#);
    }

    #[test]
    fn valid_roundtrips() -> gix_testtools::TestResult {
        for (time, expected) in [
            (
                Time {
                    seconds: SecondsSinceUnixEpoch::MAX,
                    offset: 0,
                },
                "9223372036854775807 +0000",
            ),
            (
                Time {
                    seconds: SecondsSinceUnixEpoch::MIN,
                    offset: 0,
                },
                "-9223372036854775808 +0000",
            ),
            (
                Time {
                    seconds: 500,
                    offset: 9000,
                },
                "500 +0230",
            ),
            (
                Time {
                    seconds: 189009009,
                    offset: -36000,
                },
                "189009009 -1000",
            ),
            (Time { seconds: 0, offset: 0 }, "0 +0000"),
            (
                Time {
                    seconds: 0,
                    offset: -24 * 60 * 60,
                },
                "0 -2400",
            ),
            (
                Time {
                    seconds: 0,
                    offset: 24 * 60 * 60,
                },
                "0 +2400",
            ),
            (
                Time {
                    seconds: 0,
                    offset: (25 * 60 * 60) + 30 * 60,
                },
                "0 +2530",
            ),
            (
                Time {
                    seconds: 0,
                    offset: (-25 * 60 * 60) - 30 * 60,
                },
                "0 -2530",
            ),
            (
                Time {
                    seconds: 0,
                    offset: (99 * 60 * 60) + 59 * 60,
                },
                "0 +9959",
            ),
        ] {
            let mut output = Vec::new();
            time.write_to(&mut output)?;
            assert_eq!(output.as_bstr(), expected);
            assert_eq!(time.size(), output.len());

            let mut buf = TimeBuf::default();
            assert_eq!(time.to_str(&mut buf), expected);

            let actual = output.as_bstr().to_string().parse::<Time>()?;
            assert_eq!(time, actual);
        }
        Ok(())
    }

    #[test]
    fn max() -> gix_testtools::TestResult {
        let mut buf = Vec::new();
        Time::MAX.write_to(&mut buf)?;
        assert_eq!(Time::MAX.size(), 25, "The serialized size of the largest possible time");

        let expected = "9223372036854775807 +9959";
        assert_eq!(buf.as_bstr(), expected);
        assert_eq!(buf.len(), Time::MAX.size());

        let mut buf = TimeBuf::default();
        assert_eq!(Time::MAX.to_str(&mut buf), expected);
        Ok(())
    }

    #[test]
    fn min() -> gix_testtools::TestResult {
        let mut buf = Vec::new();
        Time::MIN.write_to(&mut buf)?;
        assert_eq!(
            Time::MIN.size(),
            26,
            "The serialized size of the smallest possible time"
        );

        let expected = "-9223372036854775808 -9959";
        assert_eq!(buf.as_bstr(), expected);
        assert_eq!(buf.len(), Time::MIN.size());

        let mut buf = TimeBuf::default();
        assert_eq!(Time::MIN.to_str(&mut buf), expected);
        Ok(())
    }
}
