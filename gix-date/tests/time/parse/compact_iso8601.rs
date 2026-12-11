use gix_date::Time;

#[test]
fn full_format() {
    assert_eq!(
        gix_date::parse("20080214T203045", None).unwrap(),
        Time {
            seconds: 1203021045,
            offset: 0,
        },
        "20080214T203045 = Feb 14, 2008 20:30:45 UTC"
    );
}

#[test]
fn with_colons_in_time() {
    assert_eq!(
        gix_date::parse("20080214T20:30:45", None).unwrap(),
        Time {
            seconds: 1203021045,
            offset: 0,
        },
        "20080214T20:30:45 = Feb 14, 2008 20:30:45 UTC"
    );
}

#[test]
fn hour_minute_only() {
    assert_eq!(
        gix_date::parse("20080214T2030", None).unwrap(),
        Time {
            seconds: 1203021000,
            offset: 0,
        },
        "20080214T2030 = Feb 14, 2008 20:30:00 UTC"
    );
}

#[test]
fn hour_minute_with_colon() {
    assert_eq!(
        gix_date::parse("20080214T20:30", None).unwrap(),
        Time {
            seconds: 1203021000,
            offset: 0,
        },
        "20080214T20:30 = Feb 14, 2008 20:30:00 UTC"
    );
}

#[test]
fn hour_only() {
    assert_eq!(
        gix_date::parse("20080214T20", None).unwrap(),
        Time {
            seconds: 1203019200,
            offset: 0,
        },
        "20080214T20 = Feb 14, 2008 20:00:00 UTC"
    );
}

#[test]
fn with_timezone() {
    assert_eq!(
        gix_date::parse("20080214T203045-04:00", None).unwrap(),
        Time {
            seconds: 1203035445,
            offset: -14400,
        },
        "20080214T203045-04:00 = Feb 14, 2008 20:30:45 -04:00"
    );
}

#[test]
fn with_space_before_timezone() {
    assert_eq!(
        gix_date::parse("20080214T203045 -04:00", None).unwrap(),
        Time {
            seconds: 1203035445,
            offset: -14400,
        },
        "20080214T203045 -04:00 = Feb 14, 2008 20:30:45 -04:00"
    );
}

#[test]
fn with_subseconds_ignored() {
    assert_eq!(
        gix_date::parse("20080214T203045.019-04:00", None).unwrap(),
        Time {
            seconds: 1203035445,
            offset: -14400,
        },
        "Subsecond precision is ignored, like Git does
    20080214T203045.019-04:00 = Feb 14, 2008 20:30:45.019 -04:00"
    );
}

#[test]
fn with_subseconds_no_timezone() {
    assert_eq!(
        gix_date::parse("20080214T000000.20", None).unwrap(),
        Time {
            seconds: 1202947200,
            offset: 0,
        },
        "20080214T000000.20 = Feb 14, 2008 00:00:00.20 UTC"
    );
}

#[test]
fn with_subseconds_colon_time() {
    assert_eq!(
        gix_date::parse("20080214T00:00:00.20", None).unwrap(),
        Time {
            seconds: 1202947200,
            offset: 0,
        },
        "20080214T00:00:00.20 = Feb 14, 2008 00:00:00.20 UTC"
    );
}

#[test]
fn hour_minute_with_colon_timezone() {
    assert_eq!(
        gix_date::parse("20080214T2030-04:00", None).expect("a colon-separated offset may follow HHMM"),
        Time {
            seconds: 1203035400,
            offset: -14400,
        },
        "20080214T2030-04:00 = Feb 14, 2008 20:30:00 -04:00"
    );
}

#[test]
fn hour_minute_with_compact_timezone() {
    assert_eq!(
        gix_date::parse("20080214T2030-0400", None).expect("a compact offset may follow HHMM"),
        Time {
            seconds: 1203035400,
            offset: -14400,
        },
        "20080214T2030-0400 = Feb 14, 2008 20:30:00 -04:00"
    );
}

#[test]
fn hour_minute_with_positive_timezone() {
    assert_eq!(
        gix_date::parse("20080214T2030+05:30", None).expect("a positive offset may follow HHMM"),
        Time {
            seconds: 1203001200,
            offset: 19800,
        },
        "20080214T2030+05:30 = Feb 14, 2008 20:30:00 +05:30"
    );
}

#[test]
fn hour_only_with_timezone() {
    assert_eq!(
        gix_date::parse("20080214T20-0400", None).expect("a compact offset may follow HH"),
        Time {
            seconds: 1203033600,
            offset: -14400,
        },
        "20080214T20-0400 = Feb 14, 2008 20:00:00 -04:00"
    );
}

#[test]
fn space_separator_like_git() {
    for (input, expected) in [
        ("20080214 20:30:45 +0000", Time::new(1203021045, 0)),
        ("20080214 203045 +0000", Time::new(1203021045, 0)),
        ("20080214 20:30 +0000", Time::new(1203021000, 0)),
        ("20080214 20:30:45.123 +0000", Time::new(1203021045, 0)),
        ("20080214 20:30:45Z", Time::new(1203021045, 0)),
        ("20080214  20:30:45 +0000", Time::new(1203021045, 0)),
    ] {
        assert_eq!(
            gix_date::parse(input, None).expect("Git accepts whitespace after a compact date"),
            expected,
            "{input} names the same instant as its `T`-separated form"
        );
    }
}

#[test]
fn lowercase_t_separator_like_git() {
    for (input, expected) in [
        ("20080214t203045", Time::new(1203021045, 0)),
        ("20080214t20:30:45 +0000", Time::new(1203021045, 0)),
        ("2008-02-14t20:30:45-0500", Time::new(1203039045, -18000)),
    ] {
        assert_eq!(
            gix_date::parse(input, None).expect("Git accepts a lowercase `t` separator"),
            expected,
            "{input} names the same instant as its uppercase-`T` form"
        );
    }
}

#[test]
fn incomplete_or_invalid_compact_dates_stay_rejected() {
    for input in ["20080214", "20250229 20:30:45 +0000", "20080214 99:99:99 +0000"] {
        assert!(
            gix_date::parse(input, None).is_err(),
            "{input}: a bare compact date stays ambiguous and invalid calendar dates stay rejected"
        );
    }
}
