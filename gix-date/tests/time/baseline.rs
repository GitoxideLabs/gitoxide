use gix_date::{
    Time,
    time::{Format, format},
};
use gix_testtools::Result;
use std::sync::LazyLock;

struct Sample {
    format_name: Option<String>,
    exit_code: usize,
    time: Time,
    compare_offset: bool,
    now: Option<gix_date::ZonedDateTime>,
}

static BASELINE: LazyLock<Vec<(String, Sample)>> = LazyLock::new(|| {
    (|| -> Result<_> {
        // Git's timezone results depend on the host libc and timezone database.
        let base = gix_testtools::scripted_fixture_read_only_needs_archive("generate_git_date_baseline.sh")?;
        let mut samples = Vec::new();
        let file = std::fs::read(base.join("baseline.git"))?;
        let baseline = std::str::from_utf8(&file).expect("valid utf");
        let mut lines = baseline.lines();
        while let Some(date_str) = lines.next() {
            let format_name = lines.next().expect("five lines per baseline").to_string();
            let exit_code = lines.next().expect("five lines per baseline").parse()?;
            let time = lines.next().expect("five lines per baseline");
            let compare_offset = time.contains(' ');
            let time = time.parse()?;
            let now = match lines.next().expect("five lines per baseline") {
                "" => None,
                seconds => {
                    let (seconds, zone) = seconds.split_once(' ').unwrap_or((seconds, "UTC"));
                    Some(
                        jiff::Timestamp::from_second(seconds.parse()?)?
                            .to_zoned_datetime(jiff::tz::TimeZone::get(zone)?),
                    )
                }
            };
            samples.push((
                date_str.replace(r"\r\n", "\r\n"),
                Sample {
                    format_name: (!format_name.is_empty()).then_some(format_name),
                    exit_code,
                    time,
                    compare_offset,
                    now,
                },
            ));
        }
        Ok(samples)
    })()
    .expect("baseline format is well known and can always be parsed")
});

#[test]
fn parse_compare_format() -> gix_testtools::TestResult {
    for (
        pattern,
        Sample {
            format_name,
            exit_code,
            time,
            compare_offset,
            now,
        },
    ) in BASELINE.iter()
    {
        let res = gix_date::parse(pattern.as_str(), now.clone());
        if format_name.as_deref() == Some("GIX_REJECT") {
            assert!(
                res.is_err(),
                "{pattern:?}: reject the invalid or unsupported request instead of guessing another instant"
            );
            continue;
        }
        if let Some(expected) = format_name.as_deref().and_then(|name| name.strip_prefix("GIX_VALUE:")) {
            let (expected, offset) = expected
                .split_once(' ')
                .map_or((expected, None), |(seconds, offset)| (seconds, Some(offset)));
            let actual = res.expect("intentional extensions produce a date");
            assert_eq!(
                actual.seconds,
                expected.parse::<i64>()?,
                "{pattern:?}: use the independently derived date documented in the fixture"
            );
            if let Some(offset) = offset {
                assert_eq!(
                    actual.offset,
                    offset.parse::<i32>()?,
                    "{pattern:?}: preserve the documented offset"
                );
            }
            continue;
        }
        if let Some(delta) = format_name.as_deref().and_then(|name| name.strip_prefix("GIX_DIFF:")) {
            let delta: i64 = delta.parse().expect("intentional differences are signed seconds");
            assert_eq!(*exit_code, 0, "Git accepts {pattern:?}");
            assert_eq!(
                res.expect("the intentional difference case parses").seconds,
                time.seconds + delta,
                "{pattern:?} differs from Git only by the recorded timestamp difference"
            );
            continue;
        }
        assert_eq!(
            res.is_ok(),
            *exit_code == 0,
            "{pattern:?} disagrees with baseline: {res:?}"
        );
        if let Ok(t) = res {
            assert_eq!(
                t.seconds, time.seconds,
                "{pattern:?} disagrees with Git's timestamp for {now:?}"
            );
            if *compare_offset {
                assert_eq!(
                    t.offset, time.offset,
                    "{pattern:?} disagrees with Git's offset for {now:?}"
                );
            }
            if let Some(format_name) = format_name {
                let reformatted = t.format(match format_name.as_str() {
                    "SHORT" => Format::Custom(format::SHORT),
                    "RFC2822" => Format::Custom(format::RFC2822),
                    "ISO8601" => Format::Custom(format::ISO8601),
                    "ISO8601_STRICT" => Format::Custom(format::ISO8601_STRICT),
                    "GITOXIDE" => Format::Custom(format::GITOXIDE),
                    "UNIX" => Format::Unix,
                    "RAW" => Format::Raw,
                    unknown => unreachable!("All formats should be well-known and implemented: {unknown:?}"),
                })?;
                assert_eq!(
                    reformatted, *pattern,
                    "{reformatted:?} disagrees with baseline pattern: {pattern:?}"
                );
            }
        }
    }
    Ok(())
}
