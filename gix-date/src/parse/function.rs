use gix_error::{Result, validation};
use std::str::FromStr;

use jiff::{ZonedDateTime, civil::Date, fmt::rfc2822};

use crate::parse::git::{normalize_named_timezone, parse_git_date_format, parse_numeric_date};
use crate::parse::raw::parse_raw;
use crate::{
    OffsetInSeconds, SecondsSinceUnixEpoch, Time,
    parse::{relative, resolve_date_only},
    time::format::{DEFAULT, GITOXIDE, ISO8601, ISO8601_STRICT, SHORT},
};
use gix_error::{ResultExt, bail};

/// Parse `input` as a Git-style date, preferring checked calendar semantics over known Git bugs.
/// Unknown formats and timezone conversion failures include `input` bytes as [metadata](gix_error::Error::metadata()).
///
/// ## Examples
///
/// ### 1. SHORT Format
///
/// *   `2018-12-24`
/// *   `1970-01-01`
/// *   `1950-12-31`
/// *   `2024-12-31`
///
/// With `now`, a short date keeps its local clock to whole seconds and its timezone.
/// Without a reference, it resolves to midnight UTC.
/// Intentional difference: use the target date's timezone rules instead of Git's reference
/// daylight-saving flag, which can shift the requested clock across DST boundaries and historical eras.
/// Ambiguous clocks use the earlier occurrence; nonexistent clocks move forward across the gap.
///
/// ### 2. RFC2822 Format
///
/// *   `Thu, 18 Aug 2022 12:45:06 +0800`
/// *   `Mon Oct 27 10:30:00 2023 -0800`
///
/// Complete textual dates also accept month-first or day-first layouts, such as
/// `February 14th, 2008 at 20:30:45 -0500` and `14 February 2008 20:30:45 CET`.
/// They require a year and a colon-separated clock. A timezone can appear before or after
/// the clock/year; when omitted, the timezone of `now` is used, or UTC without a reference.
/// Four-digit years are literal (`0000..=9999`). Two-digit years share a consistent pivot:
/// `00..=69` means `2000..=2069`, and `70..=99` means `1970..=1999`.
/// This intentionally avoids Git's unexplained gaps in accepted years.
/// The year can precede or follow the clock. Intentional difference: an absent day defaults
/// to the month's first day, so `June 2008 12:34:56` and `June 12:34:56 2008` mean June 1.
/// Git instead normalizes its unset day sentinel to May 30.
/// Month names accept case-insensitive prefixes
/// of at least three letters, and an optional weekday does not have to match the date.
/// A trailing period on month names, AM/PM clocks, and fractional seconds are accepted;
/// fractions are discarded and explicit offsets are retained.
/// Invalid calendar dates such as February 31 are rejected. ISO's end-of-day `24:00` rolls over,
/// but other clock overflows are rejected. `Time` stores whole seconds and does not model leap seconds.
/// Explicit offsets are retained, including `-0001`, which Git treats as an unspecified timezone.
///
/// ### 3. GIT_RFC2822 Format
///
/// *   `Thu, 8 Aug 2022 12:45:06 +0800`
/// *   `Mon Oct 27 10:30:00 2023 -0800` (Note the single-digit day)
///
/// ### 4. ISO8601 Format
///
/// *   `2022-08-17 22:04:58 +0200`
/// *   `1970-01-01 00:00:00 -0500`
///
/// Numeric dates with slashes (`02/14/2008`, `2008/02/14`) or dots (`14.02.2008`,
/// `2008.02.14`) are also accepted, with or without a time. Slashes prefer month/day
/// and dots prefer day/month when the year is last. Short years such as `08` in
/// `02/14/08` use the same complete 70 pivot as textual dates. Four-digit years retain their literal value.
///
/// An ISO end-of-day clock of `24:00` resolves to midnight on the following date,
/// preserving any explicit offset. In extended ISO dates, `T` or whitespace must
/// separate the date and clock. The minutes, seconds, and any fractional digits must be zero.
///
/// Numeric and ISO dates without an explicit timezone use `now`'s timezone and the target
/// date's offset, or UTC without a reference. Explicit offsets always take precedence.
/// For example, with `now` set to `2025-01-15T10:00:00[America/New_York]`:
///
/// | Input | Result formatted as ISO8601 | Rule |
/// | --- | --- | --- |
/// | `2008-07-14 20:30:45` | `2008-07-14 20:30:45 -0400` | Use July's offset, not January's `-0500`. |
/// | `2008-07-14 20:30:45 +0530` | `2008-07-14 20:30:45 +0530` | Keep the explicit offset. |
/// | `2024-11-03 01:30:00` | `2024-11-03 01:30:00 -0400` | Choose the earlier of the two occurrences when clocks go back. |
/// | `2024-03-10 02:30:00` | `2024-03-10 02:30:00 -0500` | Preserve the supplied clock and the pre-transition offset when clocks go forward. |
///
/// In the last example, `02:30` does not exist in New York that day. The result denotes
/// `07:30 UTC`, or `03:30 -0400` in New York, but the returned [`Time`] retains `02:30 -0500`.
/// Complete textual dates follow the same timezone rules.
///
/// Slash- and dot-separated dates require nonempty ASCII digits after a clock's decimal point;
/// these fractional seconds are discarded while preserving the explicit offset.
/// Without a clock, slash- and dot-separated dates fill the clock from `now` like SHORT dates,
/// or resolve to midnight UTC without a reference; they are never guessed as relative fields.
/// Unsupported annotations on numeric dates are also rejected before relative guessing.
///
/// ### 5. ISO8601_STRICT Format
///
/// *   `2022-08-17T21:43:13+08:00`
///
/// ### 6. UNIX Timestamp (Seconds Since Epoch)
///
/// Bare numbers must be at least `100000000`, matching Git's epoch threshold. Smaller numbers
/// like `20080214` are ambiguous with compact dates and are rejected. Prefix smaller or negative
/// values with `@` to explicitly request epoch seconds.
///
/// *   `123456789`
/// *   `@0` (January 1, 1970 UTC)
/// *   `@-1000`
/// *   `1700000000`
///
/// ### 7. Commit Header Format
///
/// *   `1745582210 +0200`
/// *   `1660874655 +0800`
/// *   `-1660874655 +0800`
///
/// A leading `@` may introduce either of the two forms above, as in `@1745582210 +0200`
/// or `@1700000000`.
///
/// See also the [`parse_header()`].
///
/// ### 8. GITOXIDE Format
///
/// *   `Thu Sep 04 2022 10:45:06 -0400`
/// *   `Mon Oct 27 2023 10:30:00 +0000`
///
/// ### 9. DEFAULT Format
///
/// *   `Thu Sep 4 10:45:06 2022 -0400`
/// *   `Mon Oct 27 10:30:00 2023 +0000`
///
/// ### 10. Relative Dates (e.g., "2 minutes ago")
///
/// These dates are parsed relative to `now`, whose time zone controls calendar arithmetic.
/// The examples depend entirely on the value of `now`.
/// If `now` is October 27, 2023 at 10:00:00 UTC:
///     *   `2 minutes ago` (October 27, 2023 at 09:58:00 UTC)
///     *   `3 hours ago` (October 27, 2023 at 07:00:00 UTC)
///
/// Named clock times are `midnight` (00:00), `noon` (12:00), and `tea` (17:00), and combine
/// with relative dates, as in `noon yesterday` or `last Friday at noon`. With no day specified,
/// a named clock selects its most recent occurrence; `now noon` fixes the day first and can
/// therefore select noon later today. Explicit clocks (`HH:MM` or `HH:MM:SS`) also combine
/// with relative dates and keep the current day even if the clock is later than `now`.
/// `12:34:56.3.days.ago` means three days ago at 12:34:56, even after another operation
/// establishes the date. A numeric suffix without a following unit is discarded as fractional seconds.
/// Git's context-dependent treatment can instead discard a count or mistake a fraction for a calendar day.
/// ISO's end-of-day `24:00` rolls over; `24:01` and second `60` are rejected instead of
/// silently normalizing invalid clocks as Git does. Leap seconds cannot be represented by `Time`.
/// `AM` and `PM` can follow an hour or a clock (`6pm`, `6:30pm`, `6am yesterday`), or adjust
/// the current clock by themselves. They are case-insensitive; `12am` selects midnight and
/// `12pm` selects noon. Explicit AM/PM hours must be in `1..=12`; `0pm` and `25pm` are rejected.
/// `today` defaults to local midnight, following Git 2.55, and combines with clocks as in
/// `today at noon`. `today` preserves an explicitly assigned clock and the accumulated date,
/// even when the clock equals `now` or follows a relative subtraction.
/// Intentional difference: local clocks use the target date's timezone rules. Git carries
/// the reference DST flag through normalization, which can shift `today` to 23:00 on the previous day.
/// `never` resets the date to the Unix epoch, expressed in the timezone of `now`, and allows
/// subsequent adjustments such as `never noon`. Standalone `never` needs no reference time;
/// without one it returns the epoch in UTC. Expiry-configuration aliases like `false` and `all`
/// are not date expressions and are not handled here.
///
/// Other forms are `now`, `today`, `yesterday`, and one or more `<count> <unit>` pairs,
/// as in `2 days 3 hours ago`. A count may be spelled out from `zero` to `ten`, or be `last`, and
/// any byte that is neither a digit nor a letter separates the parts, so `1.hour.ago` is the same
/// as `1 hour ago`. The trailing `ago` is optional.
/// Counts survive filler words (`2 long days ago`). A new numeric token, a named clock, or
/// the end of the input flushes an unused count into the first available day, month, or year
/// field, following Git's guessing rules (`5 6 2008 noon` is June 5 at noon).
/// Unknown words, including `ago`, are ignored rather than treated as seconds.
/// Decimal padding does not change a count's value; zero is an identity operation.
/// Unused or unrepresentable calendar numbers are rejected rather than silently ignored.
/// Standalone numeric inputs retain their Unix-timestamp interpretation.
/// Incomplete textual dates such as `July 5th`, `December`, and `6AM, June 7, 2009`
/// use the timezone and missing clock/date fields from `now`. An unspecified year is the
/// current year unless the specified month is later than the reference month, in which case
/// it is the previous year. A later day in the same month can therefore remain in the future.
/// Month names can be case-insensitive prefixes of at least three letters, including
/// attached days such as `June7` that Git can misinterpret as an unrelated date.
/// Counts and units may also touch, as in `2days`. Unlike Git, `2days3hours` applies both pairs
/// instead of mistaking the counts for calendar fields.
/// A unit can also be a weekday, as in `last Tuesday` or `2 Fridays ago`, to select its nth
/// strictly previous occurrence. Weekday names accept case-insensitive prefixes of at least
/// three letters. `last Sunday` on a Sunday goes back a full week. Weekday adjustments use
/// calendar days and preserve the local clock across DST, with forward normalization in gaps.
/// After a month/year adjustment, the weekday is recomputed from the updated calendar;
/// Git's cached weekday can instead produce a date that is not on the requested weekday.
///
/// `<count> <unit>` pairs are applied in input order, the way Git applies them: `second` through `week` each
/// subtract a fixed number of seconds, while `month` and `year` step down the respective calendar fields,
/// constraining the day to the target month's length before the next operation.
/// One month before May 31st is April 30th, instead of Git's rollover to May 1st.
///
/// Count/unit pairs subtract time. Future directions such as `from now` are unsupported and
/// rejected; Git instead silently interprets `1 hour from now` as an hour in the past.
///
/// Formats parsed by Jiff retain its wider timezone range and second-precision offsets,
/// even where Git ignores the offset or truncates it to minutes.
/// Git's named timezone abbreviations, such as `CET` and `JST`, are also understood.
pub fn parse(input: &str, now: Option<ZonedDateTime>) -> Result<Time> {
    let original_input = input;
    let input = input.trim();
    let normalized = normalize_named_timezone(input);
    // Only absolute parsers see rewritten zones; raw and relative inputs retain their meaning.
    let absolute_input = normalized.as_deref().unwrap_or(input);
    // A leading `@` explicitly names epoch seconds, including small and negative values.
    if let Some(rest) = input.strip_prefix('@') {
        if let Some(val) = parse_raw(rest) {
            return Ok(val);
        }
        if let Ok(seconds) = SecondsSinceUnixEpoch::from_str(rest) {
            return Ok(Time::new(seconds, 0));
        }
    }
    let date_only = Date::strptime(SHORT.0, input)
        .ok()
        .or_else(|| parse_numeric_date(input));
    Ok(if let Some(date) = date_only {
        resolve_date_only(date, now.as_ref())
            .or_raise(|| validation("Timezone conversion failed").with_input(original_input.as_bytes()))?
    } else if let Ok(val) = rfc2822_relaxed(absolute_input) {
        Time::new(val.timestamp().as_second(), val.offset().seconds())
    } else if let Some(val) = iso8601_relaxed(absolute_input) {
        Time::new(val.timestamp().as_second(), val.offset().seconds())
    } else if let Ok(val) = strptime_relaxed(GITOXIDE.0, absolute_input) {
        Time::new(val.timestamp().as_second(), val.offset().seconds())
    } else if let Ok(val) = strptime_relaxed(DEFAULT.0, absolute_input) {
        Time::new(val.timestamp().as_second(), val.offset().seconds())
    } else if let Ok(val) = SecondsSinceUnixEpoch::from_str(input)
        && val >= 100_000_000
    {
        Time::new(val, 0)
    } else if let Some(val) = parse_git_date_format(absolute_input, now.as_ref()) {
        val
    } else if let Some(val) = parse_raw(input) {
        // Complete raw dates take precedence over relative calendar-field guessing.
        val
    } else if let Some(val) = relative::parse(input, now).transpose()? {
        Time::new(val.timestamp().as_second(), val.offset().seconds())
    } else {
        bail!(validation("Unknown date format").with_input(original_input.as_bytes()));
    })
}

/// Parse an expiry date, returning its unsigned seconds since the Unix epoch.
///
/// The exact strings `never` and `false` return `0`, while `all` and `now` return
/// [`u64::MAX`] to expire every past entry. Other inputs use [`parse()`], including
/// its supported date formats and the optional reference clock for relative dates.
/// In particular, `NOW` is an ordinary relative date, not the `now` sentinel.
///
/// Like Git, relative dates before the epoch wrap into the unsigned timestamp range.
/// Failures retain the validation classification and input metadata of [`parse()`].
pub fn parse_expiry(input: &str, now: Option<ZonedDateTime>) -> Result<u64> {
    match input {
        "never" | "false" => Ok(0),
        "all" | "now" => Ok(u64::MAX),
        _ => Ok(parse(input, now)?.seconds as u64),
    }
}

/// Unlike [`parse()`] which handles all kinds of input, this function only parses the commit-header format
/// like `1745582210 +0200`.
///
/// Only the first timestamp and timezone are used; trailing fields are ignored, as in Git's identity reader.
/// A missing or malformed timezone defaults to `0`. To detect noncanonical input, serialize the return
/// value and compare it with `input`.
pub fn parse_header(input: &str) -> Option<Time> {
    pub enum Sign {
        Plus,
        Minus,
    }
    fn parse_offset(offset: &str) -> Option<OffsetInSeconds> {
        if (offset.len() != 5) && (offset.len() != 7) {
            return None;
        }
        let sign = match offset.get(..1)? {
            "-" => Some(Sign::Minus),
            "+" => Some(Sign::Plus),
            _ => None,
        }?;
        if offset.as_bytes().get(1).is_some_and(|b| !b.is_ascii_digit()) {
            return None;
        }
        let hours: i32 = offset.get(1..3)?.parse().ok()?;
        let minutes: i32 = offset.get(3..5)?.parse().ok()?;
        let offset_seconds: i32 = if offset.len() == 7 {
            offset.get(5..7)?.parse().ok()?
        } else {
            0
        };
        let mut offset_in_seconds = hours * 3600 + minutes * 60 + offset_seconds;
        if matches!(sign, Sign::Minus) {
            offset_in_seconds *= -1;
        }
        Some(offset_in_seconds)
    }

    let mut split = input.split_whitespace();
    let seconds = split.next()?;
    let offset = split.next().unwrap_or_default();
    if seconds.contains(':') || offset.contains(':') {
        return None;
    }
    let seconds = match seconds.parse::<SecondsSinceUnixEpoch>() {
        Ok(s) => s,
        Err(_err) => {
            // Inefficient, but it's not the common case.
            let first_digits: String = seconds.chars().take_while(char::is_ascii_digit).collect();
            first_digits.parse().ok()?
        }
    };
    let offset = parse_offset(offset).unwrap_or_default();
    let time = Time { seconds, offset };
    Some(time)
}

fn iso8601_relaxed(input: &str) -> Option<ZonedDateTime> {
    let formats = [ISO8601.0, ISO8601_STRICT.0];
    let date = formats
        .into_iter()
        .find_map(|format| strptime_relaxed(format, input).ok());
    if date.is_some() || !input.contains("24:") {
        return date;
    }
    // Jiff's space in the format can match zero bytes, so check the separator explicitly.
    let (_, date_end) = jiff::fmt::strtime::BrokenDownTime::parse_prefix(SHORT.0, input).ok()?;
    let format = match *input.as_bytes().get(date_end)? {
        b'T' => ISO8601_STRICT.0,
        byte if byte.is_ascii_whitespace() => ISO8601.0,
        _ => return None,
    };
    // Match hour 24 literally so Jiff still parses the separators and offset.
    let parts = jiff::fmt::strtime::parse(format.replace("%H", "24"), input).ok()?;
    if parts.minute()? != 0 || parts.second()? != 0 {
        return None;
    }
    let next_day = parts.to_date().ok()?.tomorrow().ok()?;
    next_day
        .at(0, 0, 0, 0)
        .to_zoned_datetime(parts.offset()?.to_time_zone())
        .ok()
}

/// This is just like `ZonedDateTime::strptime`, but it allows parsing datetimes
/// whose weekdays are inconsistent with the date. While the day-of-week
/// still must be parsed, it is otherwise ignored. This seems to be
/// consistent with how `git` behaves.
fn strptime_relaxed(fmt: &str, input: &str) -> std::result::Result<ZonedDateTime, jiff::Error> {
    let mut tm = jiff::fmt::strtime::parse(fmt, input)?;
    tm.set_weekday(None);
    tm.to_zoned_datetime()
}

/// This is just like strptime_relaxed, except for RFC 2822 parsing.
/// Namely, it permits the weekday to be inconsistent with the date.
fn rfc2822_relaxed(input: &str) -> std::result::Result<ZonedDateTime, jiff::Error> {
    static P: rfc2822::DateTimeParser = rfc2822::DateTimeParser::new().relaxed_weekday(true);
    P.parse_zoned_datetime(input)
}
