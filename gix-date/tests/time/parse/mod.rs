use gix_date::Time;
use gix_testtools::TestResult;

#[test]
fn absolute_tokens_follow_gits_component_and_offset_rules() -> TestResult {
    for (input, seconds, offset) in [
        ("20:30:45 14 Feb 2008 -0500", 1_203_039_045, -18_000),
        ("20:30:45 -0500 02/14/2008", 1_203_039_045, -18_000),
        ("2008-02-14 +0530 20:30:45", 1_203_001_245, 19_800),
        ("14 Thursday Feb 2008 20:30:45 -0500", 1_203_039_045, -18_000),
        ("20080214 203045 -0400", 1_203_035_445, -14_400),
        ("20080214 20:30:45 -0400", 1_203_035_445, -14_400),
        ("2008-02-14 2030-0400", 1_203_035_400, -14_400),
        ("2008-02-14 11am +0200", 1_202_979_600, 7_200),
        ("2008-2-4 2:3:4 -0500", 1_202_108_584, -18_000),
        ("14Feb 2008 20:30:45 -0500", 1_203_039_045, -18_000),
        ("February14 2008 20:30:45 +0000", 1_203_021_045, 0),
        ("2008-02-14 20:30:45 MES", 1_203_013_845, 7_200),
        ("2008-02-14 20:30:45 CEST GST", 1_203_013_845, 7_200),
        ("2008-02-14 20:30:45 CET +0300", 1_203_010_245, 10_800),
        ("2008-02-14 20:30:45 +0300 CET", 1_203_010_245, 10_800),
        ("1234567890 CET", 1_234_567_890, 3_600),
        ("1234567890 -05", 1_234_567_890, -18_000),
        ("1234567890 0500", 1_234_567_890, 18_000),
    ] {
        assert_eq!(
            gix_date::parse(input, None)?,
            Time::new(seconds, offset),
            "{input}: component order and timezone spelling retain Git's instant and offset"
        );
    }
    Ok(())
}

#[test]
fn calendar_and_clock_context_preserve_offsets() -> TestResult {
    let now: gix_date::ZonedDateTime = "2009-08-30T19:20:00[UTC]".parse()?;
    for (input, seconds, offset) in [
        ("2008-02-14 20-05", 1_203_037_200, -18_000),
        ("2008-02-14 20-05:00", 1_203_037_200, -18_000),
        ("2008-02-14 20:30:45.123 Thu -0500", 1_203_039_045, -18_000),
        ("2008-02-14 20:30:45.123Thu -0500", 1_203_039_045, -18_000),
        ("2008-02-14 20:30:45.123.Thu -0500", 1_203_039_045, -18_000),
        ("20:30:45.123 Thu -0500 2008-02-14", 1_203_039_045, -18_000),
        ("2008-02-14 20:30:45.123 Thu CST", 1_203_042_645, -21_600),
        ("2008-02-14 +0530 Thu 20:30:45", 1_203_001_245, 19_800),
        ("+0530 Thu 2008-02-14 20:30:45", 1_203_001_245, 19_800),
        ("2008-02-14 -0530 Thursday 20:30:45", 1_203_040_845, -19_800),
        ("2008-02-14 +0530 Thu 20:30:45 -0700", 1_203_046_245, -25_200),
        ("2008-02-14 0500 Thu 20:30:45", 1_203_003_045, 18_000),
        ("12:34:56 06/05 2009 +0200", 1_244_198_096, 7_200),
        ("06/05 2009 12:34:56 +0200", 1_244_198_096, 7_200),
        ("2008-02-14 0500 20:30:45", 1_203_003_045, 18_000),
        ("2008-02-14 20:30:45 0500", 1_203_003_045, 18_000),
        ("2008-02-14 0500", 1_202_965_200, 0),
        ("2008-02-14 0500 CET 20:30:45", 1_203_003_045, 18_000),
        ("2008-02-14 CET 0500 20:30:45", 1_203_017_445, 3_600),
        ("2008-02-14 0500 20:30:45 +0200", 1_203_013_845, 7_200),
        ("0500 2008-02-14 20:30:45", 1_203_003_045, 18_000),
        ("0500 14 Feb 2008 20:30:45", 1_203_003_045, 18_000),
        ("0500 CET 2008-02-14 20:30:45", 1_203_003_045, 18_000),
        ("CET 0500 2008-02-14 20:30:45", 1_203_017_445, 3_600),
        ("0500 2008-02-14 20:30:45 +0200", 1_203_013_845, 7_200),
        ("14 Feb 0500 20:30:45 +0000", -46_384_802_955, 0),
        ("14 Feb 2008 6:30 +0200 PM", 1_203_006_600, 7_200),
        ("14 Feb 2008 6pm +0200", 1_203_004_800, 7_200),
        ("14-Feb-2008 6pm +0200", 1_203_004_800, 7_200),
        ("6AM, June 7, 2009", 1_244_354_400, 0),
        ("June 7 6am 2009", 1_244_354_400, 0),
        ("6AM, June7, 2009", 1_244_354_400, 0),
        ("6:30 +0200 PM 14 Feb 2008", 1_203_006_600, 7_200),
        ("14 Feb 2008 6:30 CET PM", 1_203_010_200, 3_600),
        ("14 Feb 2008 6:30 0200 PM", 1_203_006_600, 7_200),
        ("Feb 14 8:30 08 PM -0500", 1_203_039_000, -18_000),
        ("14-Feb-2008 20:30:45 -0500", 1_203_039_045, -18_000),
        ("Feb-14-2008 20:30:45 -0500", 1_203_039_045, -18_000),
        ("20080214 Thu 20:30:45 +0000", 1_203_021_045, 0),
        ("2008-02-14 203045 Thu +0000", 1_203_021_045, 0),
        ("2008-02-14T02 Thu +0000", 1_202_954_400, 0),
        ("2008-02-14 02 Thu +0000", 1_202_954_400, 0),
        ("2008-02-14 12.05Z", 1_202_990_400, 0),
        ("2008-02-14 1pm +0200", 1_202_986_800, 7_200),
        ("6pm 2008-02-14 +0200", 1_203_004_800, 7_200),
        ("6 pm 2008-02-14 +0200", 1_203_004_800, 7_200),
    ] {
        for reference in [None, Some(now.clone())] {
            assert_eq!(
                gix_date::parse(input, reference).unwrap_or_else(|err| panic!("{input}: {err}")),
                Time::new(seconds, offset),
                "{input}: the calendar and clock determine which numeric fields are offsets"
            );
        }
    }
    assert!(
        gix_date::parse("2008-02-14 +0260 Thu 20:30:45", Some(now)).is_err(),
        "a signed field before a weekday label still needs valid offset minutes"
    );
    Ok(())
}

#[test]
fn rfc2822_folding_preserves_the_time_and_offset() -> TestResult {
    let now: gix_date::ZonedDateTime = "2009-08-30T19:20:00[America/New_York]".parse()?;
    // RFC folding uses literal CRLF followed by a space or tab.
    for (parts, offset) in [
        (&["Thu,", " 14 Feb 2008 20:30:45 +0200"][..], 7_200),
        (&["Thu, 14 Feb", "\t2008 20:30:45", " +0200"][..], 7_200),
        (&["Thu, 14 Feb 2008 20", " : 30 : 45 +0200"][..], 7_200),
        (&["Thu, 14 Feb 2008", " 20:30:45 NT"][..], -39_600),
        (&["Thu, 14 Feb 2008 20:30:45", "\tnt (note [CET])"][..], -39_600),
    ] {
        let input = parts.join("\r\n");
        for reference in [None, Some(now.clone())] {
            assert_eq!(
                gix_date::parse(&input, reference).unwrap_or_else(|err| panic!("{input:?}: {err}")),
                Time::new(1_203_021_045 - i64::from(offset), offset),
                "{input:?}: RFC folding preserves the explicit offset and instant"
            );
        }
    }
    for input in [
        ["Thu,", "14 Feb 2008 20:30:45 +0200"].join("\r\n"),
        ["Thu, 14 Feb 2008", "20:30:45 NT"].join("\r\n"),
        ["Thu, 14 Feb 2008", " 20:30:60 NT"].join("\r\n"),
        ["2008-02-14", " 20:30:45 NT"].join("\r\n"),
        ["Thu,", " 14 Feb 2008 20:30:45 +0200"].join("\n"),
        ["2008-02-14", " 20:30:45 +0200"].join("\r\n"),
        ["last Friday", " at noon"].join("\r\n"),
    ] {
        assert!(
            gix_date::parse(&input, Some(now.clone())).is_err(),
            "{input:?}: only RFC folding admits a line break"
        );
    }
    Ok(())
}

#[test]
fn legacy_rfc2822_year_keeps_the_calendar_and_zone() -> TestResult {
    let now: gix_date::ZonedDateTime = "2009-08-30T19:20:00[UTC]".parse()?;
    for reference in [None, Some(now)] {
        for (zone, offset) in [("-0500", -18_000), ("CET", 3_600)] {
            let input = format!("Thu, 14 Feb 108 20:30:45 {zone}");
            assert_eq!(
                gix_date::parse(&input, reference.clone())?,
                Time::new(1_203_021_045 - i64::from(offset), offset),
                "{input}: the RFC year 108 denotes 2008 and retains its explicit zone"
            );
        }
        assert!(
            gix_date::parse("Thu, 14 Feb 108 20:30:60 -0500", reference).is_err(),
            "legacy RFC recognition preserves leap-second validation"
        );
    }
    Ok(())
}

#[test]
fn short_rfc2822_years_use_the_same_pivot_with_comments_and_whitespace() -> TestResult {
    for (short, year) in [(49, 2049), (50, 1950), (59, 1959)] {
        let expected = gix_date::parse(&format!("{year}-02-14 20:30:45 +0000"), None)?;
        for weekday in ["Thu, ", ""] {
            for (comment, clock) in [
                ("", "20:30:45"),
                ("", "20 : 30 : 45"),
                ("", "20\r\n : 30 : 45"),
                ("(note (nested)) ", "20:30:45"),
            ] {
                let input = format!("{weekday}14 Feb {comment}{short} {clock} +0000");
                assert_eq!(
                    gix_date::parse(&input, None)?,
                    expected,
                    "{input:?}: valid comments and clock whitespace preserve the RFC year pivot"
                );
            }
        }
    }
    let now: gix_date::ZonedDateTime = "2009-08-30T19:20:00[UTC]".parse()?;
    for reference in [None, Some(now)] {
        for input in [
            "14 Feb 59 20:30:45+0000",
            "14 Feb (note) 59 20:30:45+0000",
            "29 Feb 000 12:00:00 +0000",
            "29 Feb (note) 000 12 : 00 : 00 +0000",
        ] {
            assert!(
                gix_date::parse(input, reference.clone()).is_err(),
                "{input}: an invalid mail date must not be reinterpreted with a different year rule"
            );
        }
    }
    Ok(())
}

#[test]
fn obsolete_rfc2822_zones_are_explicitly_utc() -> TestResult {
    let now: gix_date::ZonedDateTime = "2009-08-30T19:20:00[America/New_York]".parse()?;
    for input in [
        "Thu, 14 Feb 2008 20:30:45 A",
        "14 Feb 2008 20:30:45 y",
        "Thu, 14 Feb 2008 20:30:45 T",
        "Thu, 14 Feb 2008 20:30:45 XYZ",
        "Thu, 14 Feb 2008 20:30:45 MAY",
    ] {
        for reference in [None, Some(now.clone())] {
            assert_eq!(
                gix_date::parse(input, reference)?,
                Time::new(1_203_021_045, 0),
                "{input}: RFC 2822 obsolete zones have a reference-independent interpretation"
            );
        }
    }
    assert_eq!(
        gix_date::parse("2008-02-14 20:30:45 A", Some(now))?,
        Time::new(1_203_039_045, -18_000),
        "outside RFC 2822 syntax, an unknown word does not supply an offset"
    );
    Ok(())
}

#[test]
fn signed_iso_years_are_calendar_fields() -> TestResult {
    let now: gix_date::ZonedDateTime = "2009-08-30T19:20:00[UTC]".parse()?;
    let offset = jiff::tz::Offset::from_hours(-5)?;
    for (input, year) in [
        ("-0001-02-14 20:30:45 -0500", -1),
        ("-1-02-14 20:30:45 -0500", -1),
        ("-0001-02-14T20:30:45-05:00", -1),
        ("+0001-02-14 20:30:45 -0500", 1),
    ] {
        let timestamp = offset.to_timestamp(jiff::civil::date(year, 2, 14).at(20, 30, 45, 0))?;
        for reference in [None, Some(now.clone())] {
            assert_eq!(
                gix_date::parse(input, reference)?,
                Time::new(timestamp.as_second(), offset.seconds()),
                "{input}: a leading signed year preserves the calendar and the explicit timezone"
            );
        }
    }
    for input in ["-0001-02-29 20:30:45 -0500", "-0001-13-02 20:30:45 -0500"] {
        assert!(
            gix_date::parse(input, Some(now.clone())).is_err(),
            "{input}: signed ISO dates validate their fields"
        );
    }
    Ok(())
}

#[test]
fn complete_dates_keep_their_offset_before_relative_fallback() -> TestResult {
    let now: gix_date::ZonedDateTime = "2009-08-30T19:20:00[UTC]".parse()?;
    for input in [
        "2008-02-14 20:30:45 -0500 1 day ago",
        "14 Feb 2008 20:30:45 -0500 today",
    ] {
        for reference in [None, Some(now.clone())] {
            assert_eq!(
                gix_date::parse(input, reference)?,
                Time::new(1_203_039_045, -18_000),
                "{input}: the complete date and clock have precedence over fallback expressions"
            );
        }
    }
    Ok(())
}

#[test]
fn time_without_offset_defaults_to_utc_without_reference() -> TestResult {
    let time = gix_date::parse("1979-02-26 18:30:00", None)?;
    assert_eq!(time.offset, 0, "without a reference timezone, dates default to UTC");
    Ok(())
}

#[test]
fn from_str_errors_are_classified_and_retain_input() {
    for input in ["", "not a time", "2005-04-07T22:13:09", "invalid 🕰"] {
        let err: gix_error::Error = input
            .parse::<Time>()
            .expect_err("FromStr only accepts raw Git signature times");
        assert!(err.is_validation(), "invalid times remain validation failures");
        assert_eq!(
            err.metadata().next().and_then(|values| values.get("input")),
            Some(&gix_error::MetadataValue::Bytes(input.as_bytes().into())),
            "the public error preserves the exact invalid input bytes"
        );
        assert_eq!(
            err.probable_cause()
                .downcast_ref::<gix_error::Message>()
                .expect("the validation message remains available for inspection")
                .message,
            "invalid time",
            "raising the error preserves the original diagnostic"
        );
    }
}

#[test]
fn parse_header_is_not_too_lenient() {
    for not_a_header_str in ["2005-04-07T22:13:09", "2005-04-07 22:13:09"] {
        assert!(
            gix_date::parse_header(not_a_header_str).is_none(),
            "parse_header only accepts raw format (timestamp +offset), not ISO8601"
        );
        // parse() accepts both forms with the reference timezone, or UTC without a reference.
    }
}

#[test]
fn parse_errors_retain_original_input() -> TestResult {
    let now = jiff::Timestamp::from_second(1_251_660_000)?.to_zoned_datetime(jiff::tz::TimeZone::UTC);
    for input in ["  not a date  ", "  garbage CET  ", "\tinvalid 🕰 \n", "  "] {
        for reference in [None, Some(now.clone())] {
            let err = gix_date::parse(input, reference).expect_err("these inputs contain no date");
            assert_eq!(
                err.metadata().next().and_then(|values| values.get("input")),
                Some(&gix_error::MetadataValue::Bytes(input.as_bytes().into())),
                "parsing a trimmed copy must not alter the caller's bytes in errors"
            );
        }
    }
    Ok(())
}

#[test]
fn date_only_conversion_errors_retain_their_cause() {
    for input in ["9999-12-31", " 9999.12.31 ", "12/31/9999"] {
        let err =
            gix_date::parse(input, None).expect_err("midnight UTC on this date is outside Jiff's timestamp range");
        assert!(
            err.downcast_any_ref::<jiff::Error>().is_some(),
            "{input:?}: retain the range error for a recognized date: {err:?}"
        );
        assert_eq!(
            err.metadata().next().and_then(|values| values.get("input")),
            Some(&gix_error::MetadataValue::Bytes(input.as_bytes().into())),
            "a conversion error retains the original input, including padding"
        );
    }
}

#[test]
fn named_timezones_do_not_change_relative_or_raw_inputs() -> TestResult {
    let now = jiff::Timestamp::from_second(1_251_660_000)?.to_zoned_datetime(jiff::tz::TimeZone::UTC);
    for reference in [None, Some(now)] {
        for input in ["garbage", "14"] {
            assert_eq!(
                gix_date::parse(&format!("{input} CET"), reference.clone()).ok(),
                gix_date::parse(input, reference.clone()).ok(),
                "a zone name must not turn unknown words into a date or a day into epoch seconds"
            );
        }
    }
    Ok(())
}

#[test]
fn short() -> gix_testtools::Result {
    let now = jiff::Timestamp::from_second(1251660000)?.to_zoned_datetime(jiff::tz::TimeZone::UTC);
    for (input, seconds) in [
        ("2008-12-01", 1228159200),
        ("2009-12-01", 1259695200),
        ("1979-02-26", 288904800),
    ] {
        assert_eq!(
            gix_date::parse(input, Some(now.clone()))?,
            Time { seconds, offset: 0 },
            "a short date retains the reference clock like Git"
        );
    }
    assert_eq!(
        gix_date::parse("1979-02-26", None)?,
        Time {
            seconds: 288835200,
            offset: 0,
        },
        "without a reference, a short date continues to use UTC midnight"
    );
    let fractional_reference: gix_date::ZonedDateTime = "2009-08-30T23:59:59.5[UTC]".parse()?;
    for (input, seconds) in [
        ("1969.12.31", -1),
        ("12/31/1969", -1),
        ("1969-12-31", -1),
        ("1969.12.31 0 days ago", -1),
        ("12/31/1969 0 days ago", -1),
        ("1969-12-31 0 days ago", -1),
        ("1969-12-31 1 second ago", -2),
    ] {
        assert_eq!(
            gix_date::parse(input, Some(fractional_reference.clone()))?,
            Time::new(seconds, 0),
            "{input}: a numeric date inherits the whole-second clock before relative arithmetic"
        );
    }
    Ok(())
}

#[test]
fn short_dates_use_target_rules_and_preserve_the_local_clock() -> TestResult {
    // Intentional difference: use the target era's actual rules, rather than Git's stale tm_isdst.
    // New York retains 10:00 across seasons; Lord Howe uses its half-hour transition; London
    // in 1970 retains 15:00 at +0100. Folds choose the earlier occurrence, and gaps move forward.
    for (reference, input, expected) in [
        (
            "2025-07-15T15:00:00[Europe/London]",
            "1970-01-15",
            "1970-01-15 15:00:00 +0100",
        ),
        (
            "2025-01-15T10:00:00[America/New_York]",
            "2024-07-15",
            "2024-07-15 10:00:00 -0400",
        ),
        (
            "2025-07-15T10:00:00[America/New_York]",
            "2024-01-15",
            "2024-01-15 10:00:00 -0500",
        ),
        (
            "2025-07-15T10:00:00[Australia/Lord_Howe]",
            "2024-01-15",
            "2024-01-15 10:00:00 +1100",
        ),
        (
            "2025-01-15T10:00:00[Australia/Lord_Howe]",
            "2024-07-15",
            "2024-07-15 10:00:00 +1030",
        ),
        (
            "2025-01-15T01:30:00[America/New_York]",
            "2024-11-03",
            "2024-11-03 01:30:00 -0400",
        ),
        (
            "2025-07-15T01:30:00[America/New_York]",
            "2024-11-03",
            "2024-11-03 01:30:00 -0400",
        ),
        (
            "2024-11-03T01:30:00-05:00[America/New_York]",
            "2024-11-03 0 days ago",
            "2024-11-03 01:30:00 -0400",
        ),
        (
            "2024-11-03T01:30:00-05:00[America/New_York]",
            "0 days ago",
            "2024-11-03 01:30:00 -0500",
        ),
        (
            "2025-01-15T02:30:00[America/New_York]",
            "2024-03-10",
            "2024-03-10 03:30:00 -0400",
        ),
        (
            "2025-01-15T02:30:00[America/New_York]",
            "2024-03-10 02:30:00.0 seconds ago",
            "2024-03-10 02:30:00 -0500",
        ),
        (
            "2025-01-15T02:30:00[America/New_York]",
            "2024-03-10 02:30:00.1 Sunday ago",
            "2024-03-03 02:30:00 -0500",
        ),
        (
            "2025-01-15T02:30:00[America/New_York]",
            "2024-03-17 02:30:00.1 Sunday ago",
            "2024-03-10 02:30:00 -0500",
        ),
        (
            "2025-01-15T02:30:00[America/New_York]",
            "2024-03-17 02:30:00.1 Sunday ago 1 Sunday ago",
            "2024-03-03 02:30:00 -0500",
        ),
        (
            "2025-01-15T02:30:00[America/New_York]",
            "2024-03-10 02:30:00.1 second ago",
            "2024-03-10 03:29:59 -0400",
        ),
        (
            "2025-07-15T02:30:00[America/New_York]",
            "2024-03-10",
            "2024-03-10 03:30:00 -0400",
        ),
        (
            "2025-01-15T10:00:00[Pacific/Apia]",
            "2010-07-15",
            "2010-07-15 10:00:00 -1100",
        ),
    ] {
        assert_eq!(
            gix_date::parse(input, Some(reference.parse()?))?,
            gix_date::parse(expected, None)?,
            "{input} relative to {reference}: use the target era's rules and the requested clock, with compatible fold/gap resolution"
        );
    }
    Ok(())
}

#[test]
fn rfc2822() {
    assert_eq!(
        gix_date::parse("Thu, 18 Aug 2022 12:45:06 +0800", None).unwrap(),
        Time {
            seconds: 1660797906,
            offset: 28800,
        },
    );
}

#[test]
fn named_zones_can_touch_a_clock() -> TestResult {
    for (input, seconds) in [
        ("2008-02-14 20:30:45CET", 1_203_017_445),
        ("Thu, 14 Feb 2008 20:30:45cet", 1_203_017_445),
        ("Thu, 14 Feb 59 20:30:45 CET", -343_283_355),
        ("Thu, 14 Feb 59 20:30:45CET", -343_283_355),
        ("Thu, 14 Feb 59 20\r\n : 30 : 45cet", -343_283_355),
    ] {
        assert_eq!(
            gix_date::parse(input, None)?,
            Time::new(seconds, 3600),
            "{input:?}: a zone touching the clock preserves the year interpretation and offset"
        );
    }
    let now: gix_date::ZonedDateTime = "2009-08-30T19:20:00[America/New_York]".parse()?;
    for input in ["Thu, 14 Feb 2008 20:30:45 UT", "February 14 2008 20:30:45 UT"] {
        assert_eq!(
            gix_date::parse(input, Some(now.clone()))?,
            Time::new(1_203_021_045, 0),
            "{input}: the RFC 2822 designator UT means UTC in either layout"
        );
    }
    Ok(())
}

#[test]
fn textual_date_comments_do_not_supply_calendar_fields() -> TestResult {
    for input in [
        "Thu, 14 Feb 2008 20:30:45 -0500 (April)",
        "Thu, 14 Feb (comment (April)) 2008 20:30:45 -0500",
        "Thu, 14 Feb 2008 203045 (seconds ago) -0500",
    ] {
        assert_eq!(
            gix_date::parse(input, None)?,
            Time::new(1_203_039_045, -18_000),
            "{input}: a comment cannot change the date"
        );
    }
    assert_eq!(
        gix_date::parse("Thu, 14 Feb 2008 20:30:45 +0200 (note [CET])", None)?,
        Time::new(1_203_013_845, 7_200),
        "square brackets inside a textual date comment are comment text"
    );
    let now: gix_date::ZonedDateTime = "2009-08-30T19:20:00[UTC]".parse()?;
    for input in [
        "Feb 14 2008 12:00:00.0 seconds ago -0500",
        "Feb 14 2008 12:00:00.0 seconds ago -0500 (April)",
        "14-Feb-2008 12:00:00.0 seconds ago -0500 (note (April))",
    ] {
        assert_eq!(
            gix_date::parse(input, Some(now.clone()))?,
            Time::new(1_203_008_400, -18_000),
            "{input}: comments stay inert when a relative count adjusts a textual date"
        );
    }
    Ok(())
}

#[test]
fn git_rfc2822() {
    let expected = Time {
        seconds: 1659329106,
        offset: 28800,
    };
    assert_eq!(
        gix_date::parse("Thu, 1 Aug 2022 12:45:06 +0800", None).unwrap(),
        expected,
    );
    assert_eq!(
        gix_date::parse("Thu,  1 Aug 2022 12:45:06 +0800", None).unwrap(),
        expected,
    );
}

#[test]
fn raw() -> TestResult {
    assert_eq!(
        gix_date::parse("1660874655 +0800", None)?,
        Time {
            seconds: 1660874655,
            offset: 28800,
        },
    );

    assert_eq!(
        gix_date::parse("1112911993 +0100", None)?,
        Time {
            seconds: 1112911993,
            offset: 3600,
        },
    );

    assert_eq!(
        gix_date::parse("1313584730 +051500", None)?,
        Time {
            seconds: 1313584730,
            offset: 18900,
        },
        "seconds for time-offsets work as well"
    );

    assert_eq!(
        gix_date::parse("1313584730 -0230", None)?,
        Time {
            seconds: 1313584730,
            offset: -150 * 60,
        },
    );

    assert!(gix_date::parse("1313584730 +000001", None).is_err());
    for (input, offset) in [
        ("1313584730 +1500", 15 * 3600),
        ("1313584730 +0001", 60),
        ("1313584730 +000100", 60),
        ("@1313584730 -2359", -(23 * 3600 + 59 * 60)),
    ] {
        assert_eq!(
            gix_date::parse(input, None)?,
            Time {
                seconds: 1313584730,
                offset
            },
            "raw timestamps retain all valid hour and minute offsets"
        );
    }

    let expected = Time {
        seconds: 1660874655,
        offset: -28800,
    };
    for date_str in [
        "1660874655 -0800",
        "1660874655 -0800  ",
        "  1660874655 -0800",
        "  1660874655 -0800  ",
        "  1660874655  -0800  ",
        "1660874655\t-0800",
        "1660874655\t-080000",
    ] {
        assert_eq!(gix_date::parse_header(date_str), Some(expected));
    }
    Ok(())
}

#[test]
fn header_ignores_fields_after_the_first_timezone() -> gix_error::TestResult {
    for (input, offset) in [
        ("1112591163 +0200 1700000000 -0500", 7200),
        ("1112591163 -0230 1700000000 +0500", -9000),
        ("1112591163\t+0200\t1700000000\t-0500", 7200),
        ("1112591163 +0200 extra", 7200),
        ("1112591163 +0200 extra:fields", 7200),
        ("1112591163 +020000 extra", 7200),
        ("1112591163 +020 extra +0500", 0),
    ] {
        let expected = Time::new(1112591163, offset);
        assert_eq!(
            gix_date::parse_header(input),
            Some(expected),
            "{input}: trailing fields cannot replace or invalidate the first timezone"
        );
        assert_eq!(input.parse::<Time>()?, expected, "Time uses the same header parser");
    }
    Ok(())
}

#[test]
fn bad_raw() {
    // Stored commit headers deliberately remain tolerant of malformed historical signatures.
    // The input-date parser is strict; parse_header recovers the timestamp when an offset is unusable.
    for bad_date_str in [
        "123456 !0600",
        "123456 +060",
        "123456 -060",
        "123456 +06000",
        "123456 +10030",
        "123456 +01-2",
        "123456 -01+2",
        "123456 +0102-3",
        "123456 -0102+3",
        "123456 06000",
        "123456  0600",
        "123456+0600",
        "123456 + 600",
    ] {
        assert_eq!(
            gix_date::parse_header(bad_date_str),
            Some(Time {
                seconds: 123456,
                offset: 0
            }),
            "{bad_date_str}: invalid offsets default to zero (like in git2), and Git ignores them mostly"
        );
    }
}

#[test]
fn malformed_raw_dates_cannot_be_reinterpreted_as_calendar_fields() -> TestResult {
    let now: gix_date::ZonedDateTime = "2009-08-30T19:20:00[UTC]".parse()?;
    for input in ["42 +05:30", "42 -05", "42 +0060", "42 +000001"] {
        for reference in [None, Some(now.clone())] {
            assert!(
                gix_date::parse(input, reference).is_err(),
                "{input}: a malformed raw date must never supply an inferred calendar year"
            );
        }
    }
    assert_eq!(
        gix_date::parse("42 +0530", Some(now))?,
        Time::new(42, 19_800),
        "a valid raw timestamp keeps its explicit epoch seconds and offset"
    );
    Ok(())
}

#[test]
fn double_negation_in_offset() {
    let actual = gix_date::parse_header("1288373970 --700").unwrap();
    assert_eq!(
        actual,
        gix_date::Time {
            seconds: 1288373970,
            offset: 0,
        },
        "double-negation isn't special, it's considered malformed"
    );

    assert_eq!(
        actual.to_string(),
        "1288373970 +0000",
        "serialization is lossy as offset couldn't be parsed"
    );
}

#[test]
fn git_default() {
    assert_eq!(
        gix_date::parse("Thu Aug 8 12:45:06 2022 +0800", None).unwrap(),
        Time {
            seconds: 1659933906,
            offset: 28800,
        },
    );
}

#[test]
fn invalid_dates_can_be_produced_without_current_time() {
    insta::assert_debug_snapshot!(gix_date::parse("foobar", None).expect_err("invalid dates can be produced without current time"), "invalid dates can be produced without current time", @r#"Unknown date format, input="foobar""#);
}

/// Tests for compact ISO8601 formats (YYYYMMDDTHHMMSS variants)
mod compact_iso8601;
mod correctness;
mod relative;

/// Tests for ISO8601 with dots format (YYYY.MM.DD HH:MM:SS offset)
mod iso8601_dots {
    use gix_date::Time;

    #[test]
    fn basic() {
        assert_eq!(
            gix_date::parse("2008.02.14 20:30:45 -0500", None).unwrap(),
            Time {
                seconds: 1203039045,
                offset: -18000,
            },
            "2008.02.14 20:30:45 -0500"
        );
    }
}

mod textual_dates {
    use gix_date::Time;

    #[test]
    fn complete_layouts_ordinals_and_offsets() -> gix_testtools::Result {
        let now = jiff::Timestamp::from_second(1_000_000_000)?.to_zoned_datetime(jiff::tz::TimeZone::UTC);
        for (input, seconds, offset) in [
            ("February 14, 2008 20:30:45 -0500", 1203039045, -18000),
            ("February 14th, 2008 20:30:45 -0500", 1203039045, -18000),
            ("February 14th, 2008 at 20:30:45 -0500", 1203039045, -18000),
            ("on February 14th, 2008 at exactly 20:30:45 -0500", 1203039045, -18000),
            ("February 14th, 2008 at 20:30:45 CET", 1203017445, 3600),
            ("14th February 2008 20:30:45 -0500", 1203039045, -18000),
            ("Feb 14 20:30:45 2008 -0500", 1203039045, -18000),
            ("Feb 14 2008 8:30 PM -0500", 1203039000, -18000),
            ("Feb 14 2008 8:30pm -0500", 1203039000, -18000),
            ("Feb 14 2008 12:30 AM -0500", 1202967000, -18000),
            ("Feb 14 2008 12:30 PM -0500", 1203010200, -18000),
            ("Feb. 14, 2008 20:30:45 -0500", 1203039045, -18000),
            ("Feb 14 2008 20:30:45.123 -0500", 1203039045, -18000),
            ("Feb 14 2008 8:30:45.123pm -0500", 1203039045, -18000),
            ("Monday, fEbRu 14st, 2008 20:30:45 -0500", 1203039045, -18000),
            ("February 14 2008 20:30 -05", 1203039000, -18000),
            ("February 14 2008 20:30:45 -05:00", 1203039045, -18000),
            ("February 14 2008 20:30:45 CET", 1203017445, 3600),
            ("Feb 14 2008 20:30:45CET", 1203017445, 3600),
            ("Feb 14 2008 20:30:45cet", 1203017445, 3600),
            ("Feb 14 20:30:45CET 2008", 1203017445, 3600),
            ("Feb 14 20:30:45.123CET 2008", 1203017445, 3600),
            ("February 14 2008 20:30:45 Z", 1203021045, 0),
            ("February 14 2008 20:30:45 +2359", 1202934705, 86340),
            ("February 14 2008 20:30:45 -2359", 1203107385, -86340),
            ("February 14 2008 20:30:45 -0001", 1203021105, -60),
        ] {
            for reference in [None, Some(now.clone())] {
                assert_eq!(
                    gix_date::parse(input, reference)?,
                    Time::new(seconds, offset),
                    "{input}: complete textual dates retain their offset and do not depend on now"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn local_textual_dates_preserve_the_inferred_offset() -> gix_testtools::TestResult {
        let now: jiff::ZonedDateTime = "2024-01-15T10:00:00[America/New_York]".parse()?;
        let time = gix_date::parse("March 10 2024 02:30:00", Some(now))?;
        assert_eq!(
            time,
            Time::new(1_710_055_800, -18000),
            "a spring-gap clock retains the offset inferred from the supplied civil time"
        );
        assert_eq!(
            time.to_zoned_datetime()?.datetime().to_string(),
            "2024-03-10T02:30:00",
            "the timestamp and stored offset preserve the original author or committer clock"
        );
        assert_eq!(
            gix_date::parse(&time.format(gix_date::time::Format::Raw)?, None)?,
            time,
            "raw author and committer dates retain the inferred offset on round-trip"
        );
        Ok(())
    }

    #[test]
    fn absolute_textual_dates_allow_missing_or_reordered_timezones() -> gix_testtools::Result {
        // Intentional difference: a missing day defaults to June 1, preserving the named month.
        // Git instead normalizes its unset day sentinel into May 30, before the requested month.
        let local_now = jiff::Timestamp::from_second(1_251_660_000)?
            .to_zoned_datetime(jiff::tz::TimeZone::fixed(jiff::tz::Offset::from_hours(8)?));
        for (input, expected, explicit_zone) in [
            ("June 7 00 12:34:56", "2000-06-07 12:34:56", None),
            ("June 7 12:34:56 00", "2000-06-07 12:34:56", None),
            ("June 7 2009 12:34:56", "2009-06-07 12:34:56", None),
            ("7th June 12:34:56 2009", "2009-06-07 12:34:56", None),
            ("June 2008 12:34:56", "2008-06-01 12:34:56", None),
            ("June 12:34:56 2008", "2008-06-01 12:34:56", None),
            ("June 12:34:56 2008 -0500", "2008-06-01 12:34:56", Some("-0500")),
            ("June 12:34:56 08 +0200", "2008-06-01 12:34:56", Some("+0200")),
            ("June 12:34:56 00 +0200", "2000-06-01 12:34:56", Some("+0200")),
            ("June 12:34:56 37 +0200", "2037-06-01 12:34:56", Some("+0200")),
            ("June 12:34:56 08 2009 +0200", "2009-06-08 12:34:56", Some("+0200")),
            ("12:34:56 June 08 09 +0200", "2009-06-08 12:34:56", Some("+0200")),
            ("June 7 2009 +0200 12:34:56", "2009-06-07 12:34:56", Some("+0200")),
            ("June 7 2009 CET 12:34:56", "2009-06-07 12:34:56", Some("+0100")),
            ("June 2008 +0200 12:34:56", "2008-06-01 12:34:56", Some("+0200")),
        ] {
            for reference in [None, Some(local_now.clone())] {
                let zone = explicit_zone.unwrap_or(if reference.is_some() { "+0800" } else { "+0000" });
                let expected = gix_date::parse(&format!("{expected} {zone}"), None)?;
                assert_eq!(
                    gix_date::parse(input, reference)?,
                    expected,
                    "{input}: absolute year rules and explicit zones take precedence over relative inference"
                );
            }
        }
        assert!(
            gix_date::parse("June 12:34:56 08 +", Some(local_now)).is_err(),
            "a date with an inferred day still rejects a malformed offset"
        );
        let summer = jiff::Timestamp::from_second(1_251_660_000)?
            .to_zoned_datetime(jiff::tz::TimeZone::get("America/New_York")?);
        assert_eq!(
            gix_date::parse("January 7 2009 12:34:56", Some(summer))?,
            gix_date::parse("2009-01-07 12:34:56 -0500", None)?,
            "an omitted absolute timezone uses the target date's offset, not the reference date's offset"
        );
        Ok(())
    }

    #[test]
    fn month_names_accept_case_insensitive_prefixes() -> gix_testtools::Result {
        for (index, month) in [
            "January",
            "February",
            "March",
            "April",
            "May",
            "June",
            "July",
            "August",
            "September",
            "October",
            "November",
            "December",
        ]
        .into_iter()
        .enumerate()
        {
            let expected = gix_date::parse(&format!("2008-{:02}-14 20:30:45 +0000", index + 1), None)?;
            for length in 3..=month.len() {
                let input = format!("{} 14th, 2008 20:30:45 +0000", month[..length].to_ascii_uppercase());
                assert_eq!(
                    gix_date::parse(&input, None)?,
                    expected,
                    "{input}: Git accepts every month-name prefix with at least three letters"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn two_digit_textual_years_use_a_complete_pivot() -> gix_testtools::Result {
        // Intentional difference: extend the existing 70..99 -> 1970..1999 mapping with a
        // complete 00..69 -> 2000..2069 range, instead of Git's unexplained textual gap at 10..69.
        for year in 0..=99 {
            let full_year = if year < 70 { 2000 + year } else { 1900 + year };
            let expected = gix_date::parse(&format!("{full_year}-02-14 20:30:45 -0500"), None)?;
            for input in [
                format!("February 14 {year:02} 20:30:45 -0500"),
                format!("14th February {year:02} 20:30:45 -0500"),
                format!("Feb 14 20:30:45 {year:02} -0500"),
            ] {
                assert_eq!(
                    gix_date::parse(&input, None)?,
                    expected,
                    "{input}: textual and numeric years share the consistent 70 pivot, avoiding Git's missing ranges"
                );
            }
        }
        for year in ["0", "8", "000", "008", "070"] {
            let input = format!("February 14 {year} 20:30:45 +0000");
            assert!(
                gix_date::parse(&input, None).is_err(),
                "{input}: textual short years require exactly two digits; four digits are literal"
            );
        }
        Ok(())
    }

    #[test]
    fn iso_end_of_day_is_normalized() -> gix_testtools::Result {
        assert_eq!(
            gix_date::parse("Feb 14 2008 24:00:00 +0000", None)?,
            Time::new(1203033600, 0),
            "ISO end-of-day clocks roll into the following day; other overflows are rejected"
        );
        Ok(())
    }

    #[test]
    fn numeric_iso_end_of_day_is_normalized() -> gix_testtools::TestResult {
        let expected = gix_date::parse("2008-03-01T00:00:00-05:30", None)?;
        for input in [
            "2008-02-29T24:00-05:30",
            "2008-02-29T24:00:00.000-05:30",
            "2008-02-29\t24:00:00 -0530",
            "20080229T240000-0530",
        ] {
            assert_eq!(gix_date::parse(input, None)?, expected, "{input}");
        }
        assert_eq!(
            gix_date::parse("2008-02-29T24:00:00+01:02:03", None)?,
            gix_date::parse("2008-03-01T00:00:00+01:02:03", None)?,
            "rolling over to midnight preserves the full explicit offset"
        );
        for input in [
            "2008-02-29T24:01-05:30",
            "2008-02-29T24:00:01-05:30",
            "2008-02-29T24:00:00.001-05:30",
            "20080229T240000.001-0530",
            "2008-02-30T24:00:00-05:30",
        ] {
            assert!(gix_date::parse(input, None).is_err(), "{input}");
        }
        Ok(())
    }

    #[test]
    fn incomplete_or_malformed_dates_are_not_absolute() {
        for input in [
            "February 14 2008 20:30:45. -0500",
            "February 14 2008 20:30:45.123. -0500",
            "Fe 14 2008 20:30:45 +0000",
            "Februbbish 14 2008 20:30:45 +0000",
            "June 12:00 32nd +0000",
            "February 14 20:30:45 +0000",
            "February 14 2008 +0000",
            "February 32 2008 20:30:45 +0000",
            "February 14 2008 25:00:00 +0000",
            "February 14 2008 12:60:00 +0000",
            "February 14 2008 12:00:61 +0000",
            "February 14 2008 12:00:00:00 +0000",
            "February 14 2008 20:30:45 +05::00",
            "February 14 2008 20:30:45 +01-1",
            "February 14\n2008 20:30:45 +0000",
        ] {
            assert!(
                gix_date::parse(input, None).is_err(),
                "{input}: outside the supported complete textual-date grammar"
            );
        }
    }
}

mod numeric_dates {
    use gix_date::Time;

    #[test]
    fn short_year_mapping_is_value_based() {
        for (year, seconds) in [
            ("0", 950560245),
            ("00", 950560245),
            ("000", 950560245),
            ("8", 1203021045),
            ("08", 1203021045),
            ("008", 1203021045),
            ("10", 1266179445),
            ("37", 2118256245),
            ("71", 35411445),
            ("071", 35411445),
            ("99", 919024245),
        ] {
            for date in [format!("2/14/{year}"), format!("14.2.{year}")] {
                let input = format!("{date} 20:30:45 +0000");
                assert_eq!(
                    gix_date::parse(&input, None).expect("complete numeric dates need no reference time"),
                    Time::new(seconds, 0),
                    "{input}: decimal years use the documented pivot, independently of padding"
                );
            }
        }
    }

    #[test]
    fn separator_preference_fallback_and_year_first() {
        for (date, seconds) in [
            ("02/03/08", 1202070645),
            ("02.03.08", 1204489845),
            ("14/02/08", 1203021045),
            ("02.14.08", 1203021045),
            ("08/02/14", 1407011445),
            ("08.02.14", 1391891445),
        ] {
            let input = format!("{date} 20:30:45 +0000");
            assert_eq!(
                gix_date::parse(&input, None).expect("all three numeric date fields and a clock are present"),
                Time::new(seconds, 0),
                "{input}: the separator chooses the preferred month and day positions"
            );
        }
        for date in ["02/14/08", "14.02.08"] {
            let input = format!("{date} 20:30:45 -0500");
            assert_eq!(
                gix_date::parse(&input, None).expect("short years accept the existing time and offset syntax"),
                Time::new(1203039045, -18000),
                "{input}: normalizing the date preserves the instant and explicit offset"
            );
        }
    }

    #[test]
    fn four_digit_years_keep_existing_interpretation() {
        for date in [
            "2008/02/14",
            "2008.02.14",
            "02/14/2008",
            "14/02/2008",
            "14.02.2008",
            "02.14.2008",
        ] {
            let input = format!("{date} 20:30:45 -0500");
            assert_eq!(
                gix_date::parse(&input, None).expect("the date has a valid four-digit year and calendar order"),
                Time::new(1203039045, -18000),
                "{input}: short-year support does not change existing four-digit dates"
            );
        }
        for year in ["0008", "1950", "2100"] {
            // Intentional extension: literal years remain literal throughout Jiff's range.
            // Git's textual date parser restricts years to 1970..2099 and may expand 0008 to 2008.
            let expected = gix_date::parse(&format!("{year}-02-14 20:30:45 +0000"), None)
                .expect("ISO dates retain Jiff's wider year range");
            for date in [format!("{year}/02/14"), format!("14.02.{year}")] {
                let input = format!("{date} 20:30:45 +0000");
                assert_eq!(
                    gix_date::parse(&input, None).expect("four-digit years remain literal"),
                    expected,
                    "{input}: previously accepted four-digit years are not expanded or restricted to Git's range"
                );
            }
        }
    }

    #[test]
    fn spelling_determines_calendar_order_in_both_scans() -> gix_testtools::TestResult {
        let expected = gix_date::parse("2008-12-03 09:00 +0000", None)?;
        for reference in ["2009-01-15T19:20:00[UTC]", "2009-08-30T19:20:00[UTC]"] {
            let now: gix_date::ZonedDateTime = reference.parse()?;
            for date in ["12/03/2008", "12/03 2008", "2008 12/03", "03.12.2008", "2008/12/03"] {
                let input = format!("{date} 09:00");
                for adjusted in [input.clone(), format!("{input}.0 days ago")] {
                    assert_eq!(
                        gix_date::parse(&adjusted, Some(now.clone()))?,
                        expected,
                        "{adjusted}: the reference date and zero adjustment preserve December 3"
                    );
                }
            }
        }
        Ok(())
    }

    #[test]
    fn date_only_dotted_and_slashed_dates_parse_like_git() {
        for (date, seconds) in [
            ("2005.04.07", 1112832000),
            ("14.02.2008", 1202947200),
            ("02/14/2008", 1202947200),
            ("02/14/08", 1202947200),
        ] {
            assert_eq!(
                gix_date::parse(date, None).expect("date-only numeric dates are supported like Git"),
                Time::new(seconds, 0),
                "{date}: without a reference time the clock defaults to midnight UTC, like ISO date-only dates"
            );
        }
        let now: jiff::ZonedDateTime = "2009-08-30T19:20:00[UTC]"
            .parse()
            .expect("the hard-coded reference time is a valid UTC datetime");
        for (date, seconds) in [
            ("2005.04.07", 1112832000 + 69600),
            ("14.02.2008", 1202947200 + 69600),
            ("02/14/2008", 1202947200 + 69600),
            ("02/14/08", 1202947200 + 69600),
        ] {
            assert_eq!(
                gix_date::parse(date, Some(now.clone())).expect("a reference time fills the clock like Git"),
                Time::new(seconds, 0),
                "{date}: the clock comes from `now` while the date stays on the input"
            );
        }
        // Control: a dotted date with a time part keeps its explicit clock and offset.
        assert_eq!(
            gix_date::parse("2008.02.14 20:30:45 -0500", None).expect("complete dates keep their existing parse"),
            Time::new(1203039045, -18000),
            "a dotted date with a time part is unchanged"
        );
    }

    #[test]
    fn unsupported_years_and_malformed_dates_are_rejected() {
        let now: gix_date::ZonedDateTime = "2009-08-30T19:20:00[UTC]".parse().expect("valid reference");
        for date in [
            "2008/14/02",
            "2008.14.02",
            "99/02/14",
            "99/14/02",
            "71.02.14",
            "71.14.02",
            "071/2/14",
            "02/14/100",
            "02/14/32768",
            "32768/02/14",
            "02/14/+08",
            "02/14/-08",
            "02/14/08/01",
            "02.14/08",
            "02/00/08",
            "00/14/08",
            "02/29/01",
        ] {
            let input = format!("{date} 20:30:45 +0000");
            for reference in [None, Some(now.clone())] {
                assert!(
                    gix_date::parse(&input, reference).is_err(),
                    "{input}: validate the chosen field positions independently of a supplied reference"
                );
            }
        }
        for clock in ["20:30:45:garbage", "20:30:45:00", "20:30:45:", "20:", "20::30"] {
            for date in ["02/14/08", "20080214T", "2008-02-14"] {
                let input = format!("{date} {clock} -0500");
                for now in [
                    None,
                    Some(jiff::Timestamp::UNIX_EPOCH.to_zoned_datetime(jiff::tz::TimeZone::UTC)),
                ] {
                    assert!(
                        gix_date::parse(&input, now).is_err(),
                        "{input}: flexible clocks require exactly two or three nonempty fields"
                    );
                }
            }
        }
    }
}

/// Tests for flexible timezone offset formats
mod flexible_offset;

/// Tests for subsecond precision in ISO8601 formats (ignored like Git)
mod subsecond_precision {
    use gix_date::Time;

    #[test]
    fn fractions_are_validated_before_discarding() -> gix_testtools::TestResult {
        for date in ["02/14/2008", "02/14/08", "14.02.2008", "14.02.08", "2008-02-14"] {
            for (zone, offset) in [
                (" -0500", -18000),
                ("-05:00", -18000),
                ("  CET", 3600),
                ("Z", 0),
                ("", 0),
            ] {
                for fraction in ["0", "123", "12345678901234567890"] {
                    let input = format!("{date} 20:30:45.{fraction}{zone}");
                    assert_eq!(
                        gix_date::parse(&input, None)?,
                        Time::new(1203021045 - i64::from(offset), offset),
                        "{input}: numeric fractions are discarded without changing the instant or offset"
                    );
                }
                for fraction in ["", "garbage", "at.random", "123garbage", "123.456", "１２３"] {
                    let input = format!("{date} 20:30:45.{fraction}{zone}");
                    for now in [
                        None,
                        Some(jiff::Timestamp::UNIX_EPOCH.to_zoned_datetime(jiff::tz::TimeZone::UTC)),
                    ] {
                        assert!(
                            gix_date::parse(&input, now).is_err(),
                            "{input}: only a nonempty ASCII digit fraction may be discarded"
                        );
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn iso8601_with_subseconds() {
        assert_eq!(
            gix_date::parse("2008-02-14 20:30:45.019-04:00", None).unwrap(),
            Time {
                seconds: 1203035445,
                offset: -14400,
            },
            "2008-02-14 20:30:45.019-04:00 - subseconds ignored"
        );
    }
}

/// Various cases the fuzzer found
mod fuzz {
    use std::path::PathBuf;

    fn fuzz_artifact_paths(target: &str) -> Vec<PathBuf> {
        let mut paths = std::fs::read_dir(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("fuzz/artifacts")
                .join(target),
        )
        .expect("artifact directory exists")
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .collect::<Vec<_>>();
        paths.sort();
        paths
    }

    #[test]
    fn reproduce_1979() {
        gix_date::parse("fRi ", None).ok();
    }

    #[test]
    fn artifact_inputs_can_be_parsed_without_panicking() {
        for path in fuzz_artifact_paths("parse") {
            let input = std::fs::read(path).expect("artifact is readable");
            if let Ok(input) = std::str::from_utf8(&input) {
                gix_date::parse(input, None).ok();
            }
        }
    }

    #[test]
    fn invalid_but_does_not_cause_panic() {
        for input in ["-9999-1-1", "7	-𬞋", "5 ڜ-09", "-4 week ago Z", "8960609 day ago"] {
            gix_date::parse(
                input,
                Some(jiff::Timestamp::UNIX_EPOCH.to_zoned_datetime(jiff::tz::TimeZone::UTC)),
            )
            .ok();
        }
    }
}
