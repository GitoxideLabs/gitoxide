use gix_error::{Result, ResultExt, bail, validation};
use jiff::{Timestamp, ZonedDateTime};

use crate::Time;

use super::{absolute, relative, scan};

/// Parse a Git-style date, using the supplied `now` when a clock, calendar field, or timezone
/// needs to be inferred.
///
/// `gix-date` deliberately differs from Git in how it resolves ambiguous dates, validates
/// fields, and applies relative arithmetic.
///
/// Unknown formats and absolute date errors retain the original input bytes as
/// [metadata](gix_error::Error::metadata()).
///
/// # Absolute dates
///
/// With `now = None`, a complete delimited numeric date defaults to midnight UTC.
/// Results below show the local date, clock, and offset.
///
/// | Input | Result | Rule |
/// | --- | --- | --- |
/// | `2008-2-14` | `2008-02-14 00:00:00 +0000` | Dashes use `YYYY-M-D` with optional month/day padding. |
/// | `2008/12/03`, `2008.12.03` | `2008-12-03 00:00:00 +0000` | A leading four-digit year fixes year, month, and day order. |
/// | `02/03/2008` | `2008-02-03 00:00:00 +0000` | With the year last, slashes prefer month/day. |
/// | `02.03.2008` | `2008-03-02 00:00:00 +0000` | With the year last, dots prefer day/month. |
/// | `14/02/08`, `02/14/08` | `2008-02-14 00:00:00 +0000` | Use the only possible month. A trailing short year uses the 70 pivot. |
/// | `12/03 2008` | `2008-12-03 00:00:00 +0000` | A separate year preserves the month/day order. |
/// | `25-Dec-2004 09:00`, `25th Dec 2004 09:00` | `2004-12-25 09:00:00 +0000` | Use hyphens with numeric days and spaces with ordinals. |
/// | `14 Feb 2008 6pm +0200` | `2008-02-14 18:00:00 +0200` | AM/PM hours default to zero minutes and seconds. |
/// | `June 2008 12:30` | `2008-06-01 12:30:00 +0000` | A month, year, and clock default to the first day. |
/// | `20080214T2030-04:00` | `2008-02-14 20:30:00 -0400` | A complete ISO date can introduce a clock with `T`. |
/// | `2008-02-14 12.05Z` | `2008-02-14 12:00:00 +0000` | Fractions are discarded, including on reduced clocks. |
/// | `2008-02-29T24:00-05:30` | `2008-03-01 00:00:00 -0530` | `24:00` is midnight on the next day. |
/// | `20:30:45 CET -0500 02/14/2008` | `2008-02-14 20:30:45 -0500` | Calendar, clock, and offset fields can be reordered. A numeric offset takes precedence. |
///
/// Four-digit years and signed ISO years are literal. Names and zone abbreviations are
/// case-insensitive. In the absence of a numeric offset, use the first named offset.
/// Civil offsets can include seconds, so `+01:02:03` gives an offset of 3,723 seconds.
///
/// ## RFC 2822 dates
///
/// Parenthesized comments in textual dates stay inert during relative adjustments.
/// Separate a numeric RFC 2822 offset from the clock with whitespace. Folding uses
/// CRLF followed by a space or tab.
///
/// | Input with `now = None` | Result | Rule |
/// | --- | --- | --- |
/// | `Thu, 18 Aug 2022 12:45:06 +0800` | `2022-08-18 12:45:06 +0800` | A complete mail date supplies its own offset. |
/// | `"Thu,\r\n 14 Feb 2008 20:30:45 +0200"` (Rust string) | `2008-02-14 20:30:45 +0200` | Folded whitespace after the weekday. |
/// | `14 Feb (note) 59 20:30:45 CET` | `1959-02-14 20:30:45 +0100` | Two-digit RFC years use the 50 pivot. Comments and supported zone names preserve it. |
/// | `14 Feb 108 20:30:45 A` | `2008-02-14 20:30:45 +0000` | Three-digit RFC years are relative to 1900. Obsolete zones of unknown meaning use UTC. |
/// | `14 Feb 2008 20:30:45 UT` | `2008-02-14 20:30:45 +0000` | `UT` denotes UTC. |
///
/// ## Reference clocks and timezones
///
/// A complete delimited numeric date without a clock inherits the reference clock to whole
/// seconds. A missing offset uses the reference zone's rules at the target date.
/// The following inputs use `now = 2024-01-15T02:30:00[America/New_York]`.
///
/// | Input | Result | Rule |
/// | --- | --- | --- |
/// | `2024-07-15` | `2024-07-15 02:30:00 -0400` | Inherit the clock and use the target date's offset. |
/// | `2024-11-03 01:30` | `2024-11-03 01:30:00 -0400` | Use the earlier occurrence in a fold. |
/// | `2024-03-10 02:30` | `2024-03-10 02:30:00 -0500` | In a gap, an explicit clock keeps the offset before the transition. |
/// | `2024-03-10 02:30:00.0 seconds ago` | `2024-03-10 02:30:00 -0500` | A zero count leaves the explicit clock and offset intact. |
/// | `2024-03-10 02:30:00.1 Sunday ago` | `2024-03-03 02:30:00 -0500` | Calendar subtraction uses the local clock before resolving the offset. |
/// | `2024-03-10` | `2024-03-10 03:30:00 -0400` | An inherited clock moves forward through the gap. |
/// | `2024-03-10 -0500` | `2024-03-10 02:30:00 -0500` | An explicit offset also applies to an inherited clock. |
///
/// # Epoch timestamps
///
/// Bare numbers of at least `100000000` are epoch seconds. The `@` prefix makes
/// smaller or negative epoch values explicit. A raw offset also identifies the number
/// as epoch seconds, with or without `@`. An omitted offset defaults to UTC.
///
/// | Input with `now = None` | Epoch seconds | Offset in seconds |
/// | --- | ---: | ---: |
/// | `100000000` | `100000000` | `0` |
/// | `@0`, `never` | `0` | `0` |
/// | `@-1000` | `-1000` | `0` |
/// | `42 +0530`, `@42 +0530` | `42` | `19800` |
///
/// With a reference, `never` uses that timezone's offset at the epoch.
/// Use [`parse_header()`] to read an existing commit signature.
///
/// # Relative dates
///
/// Incomplete dates and relative expressions use the reference timezone. A missing
/// year takes the reference year, or the previous year when the supplied month is
/// later than the reference month. Month/day order comes from the spelling.
///
/// The following inputs use `now = 2009-08-30T07:20:00Z[UTC]`.
///
/// | Input | Result | Rule |
/// | --- | --- | --- |
/// | `12/03`, `03.12`, `Dec 3` | `2008-12-03 07:20:00 +0000` | Infer the year and inherit the clock. |
/// | `5.6.noon` | `2009-06-05 12:00:00 +0000` | A dot can introduce a relative clock. |
/// | `5.6tea` | `2009-06-05 17:00:00 +0000` | A named clock can touch the date. |
/// | `last Friday` | `2009-08-28 07:20:00 +0000` | A weekday selects a strictly previous occurrence and keeps the clock. |
/// | `last Friday (at noon)` | `2009-08-28 12:00:00 +0000` | Parentheses can group relative words and units. |
/// | `6pm yesterday`, `yesterday-6pm` | `2009-08-29 18:00:00 +0000` | A dash can separate an attached clock from a relative word. |
/// | `noon` | `2009-08-29 12:00:00 +0000` | A named clock without a day selects its latest occurrence. |
/// | `12:00` | `2009-08-30 12:00:00 +0000` | An explicit clock may be later today. |
/// | `today` | `2009-08-30 00:00:00 +0000` | Use midnight when the clock is omitted. |
/// | `09:30 today` | `2009-08-30 09:30:00 +0000` | Keep the explicitly supplied clock. |
/// | `one week ago` | `2009-08-23 07:20:00 +0000` | Counts can be spelled out. |
/// | `2 days 3 hours ago`, `2days-3hours` | `2009-08-28 04:20:00 +0000` | Apply each count in input order. |
/// | `Jan 5 2 days ago` | `2009-01-03 07:20:00 +0000` | A space separates a textual date and a count. |
/// | `12:34:56.3.days.ago` | `2009-08-27 12:34:56 +0000` | The unit gives the digits after the clock a count role. |
/// | `2008-02-14 12:34:56.3 days ago -0500` | `2008-02-11 12:34:56 -0500` | A complete date and clock retain their explicit offset during the adjustment. |
///
/// Seconds through weeks are elapsed durations. Months and years clamp the day to the
/// target month. `1 month ago` from `2024-03-31T10:00:00Z[UTC]` yields `2024-02-29 10:00:00 +0000`.
/// Weekdays retain the local clock across DST. After an offset or a clock fraction
/// on a complete date, `ago` marks a counted weekday.
///
/// # Compatibility
///
/// Civil dates and offsets use Jiff's range, including dates before 1970. Calendar
/// dates with an explicit year and clock are independent of the wall clock.
///
/// | Rejected input | Reason |
/// | --- | --- |
/// | `2008-02` | A numeric date with dashes needs a day. |
/// | `5.6T09:30` | `T` requires a complete ISO date. |
/// | `14th-Feb-2008 20:00`, `May-6pm` | Use `14th Feb 2008 20:00` or `May 6pm`. |
/// | `14 Feb 59 20:30:45+0000` | Write `14 Feb 59 20:30:45 +0000` for the RFC year rule. |
/// | `2023-02-29`, `June 12:00 32nd +0000` | The calendar day is out of range. |
/// | `2008-02-14T23:59:60Z` | Leap seconds are unsupported. |
/// | `2008-02-14 20:30 +0260` | The offset has invalid minutes. |
/// | `1 hour from now` | Explicit future directions are unsupported. |
pub fn parse(input: &str, now: Option<ZonedDateTime>) -> Result<Time> {
    let original = input;
    let input = input.trim();
    let invalid = || validation("Invalid Git date").with_input(original.as_bytes());

    if let Some(time) = epoch(input).or_raise(invalid)? {
        return Ok(time);
    }
    if input.eq_ignore_ascii_case("never") {
        let offset = now
            .as_ref()
            .map_or(0, |now| now.time_zone().to_offset(Timestamp::UNIX_EPOCH).seconds());
        return Ok(Time::new(0, offset));
    }
    if input.contains('\0') {
        bail!(invalid());
    }
    let folded = input.contains(['\r', '\n']);
    // Jiff's RFC parser accepts any ASCII whitespace. Require CRLF followed by space or tab.
    if folded
        && !input
            .split("\r\n")
            .enumerate()
            .all(|(index, line)| !line.contains(['\r', '\n']) && (index == 0 || line.starts_with([' ', '\t'])))
    {
        bail!(invalid());
    }
    if let Some(time) = absolute::rfc2822(input).or_raise(invalid)? {
        return Ok(time);
    }
    if folded {
        bail!(invalid());
    }
    let (offset, comments) = match absolute::parse(input, now.as_ref()).or_raise(invalid)? {
        absolute::Outcome::Absolute(time) => return Ok(time),
        absolute::Outcome::Relative { offset, comments } => (offset, comments),
    };
    if let Some(now) = now {
        // Keep a rejected epoch and offset out of relative calendar inference.
        if epoch_fields(input).is_some_and(|(_, offset)| {
            offset.starts_with(['+', '-']) && offset.as_bytes().get(1).is_some_and(u8::is_ascii_digit)
        }) {
            bail!(invalid());
        }
        if let Some(time) = relative::parse(input, now, offset, comments)? {
            return Ok(time);
        }
    }
    bail!(validation("Unknown date format").with_input(original.as_bytes()));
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

/// Parse the date from a commit header, such as `1745582210 +0200`.
///
/// Only the first timestamp and timezone are used; trailing fields are ignored, as in Git's identity reader.
/// A missing or malformed timezone defaults to `0`. To detect noncanonical input, serialize the return
/// value and compare it with `input`.
pub fn parse_header(input: &str) -> Option<Time> {
    let mut fields = input.split_whitespace();
    let seconds = fields.next()?;
    let offset = fields.next().unwrap_or_default();
    if seconds.contains(':') || offset.contains(':') {
        return None;
    }
    let seconds = seconds.parse().ok().or_else(|| {
        let length = seconds.bytes().take_while(u8::is_ascii_digit).count();
        seconds[..length].parse().ok()
    })?;
    Some(Time::new(seconds, header_offset(offset).unwrap_or_default()))
}

fn epoch(input: &str) -> Result<Option<Time>> {
    let explicit = input.strip_prefix('@');
    if let Some((seconds, offset)) = epoch_fields(explicit.unwrap_or(input))
        && raw_offset(offset)
    {
        let offset = scan::offset(offset)?.seconds();
        if offset.abs() >= 24 * 3600 || offset % 60 != 0 {
            bail!(validation("Raw date offsets require hours below 24 and whole minutes"));
        }
        return Ok(Some(Time::new(seconds, offset)));
    }
    if let Some(seconds) = explicit {
        return Ok(Some(Time::new(seconds.parse::<i64>().or_error()?, 0)));
    }
    Ok(input
        .parse()
        .ok()
        .filter(|&seconds| seconds >= 100_000_000)
        .map(|seconds| Time::new(seconds, 0)))
}

fn epoch_fields(input: &str) -> Option<(i64, &str)> {
    let mut fields = input.split_whitespace();
    let seconds = fields.next()?.parse().ok()?;
    let offset = fields.next()?;
    fields.next().is_none().then_some((seconds, offset))
}

fn raw_offset(input: &str) -> bool {
    matches!(input.len(), 5 | 7)
        && input
            .strip_prefix(['+', '-'])
            .is_some_and(|digits| digits.bytes().all(|b| b.is_ascii_digit()))
}

fn header_offset(input: &str) -> Option<i32> {
    if !matches!(input.len(), 5 | 7)
        || !input.starts_with(['+', '-'])
        || !input.as_bytes().get(1).is_some_and(u8::is_ascii_digit)
    {
        return None;
    }
    let hours: i32 = input.get(1..3)?.parse().ok()?;
    let minutes: i32 = input.get(3..5)?.parse().ok()?;
    let seconds: i32 = if input.len() == 7 {
        input.get(5..7)?.parse().ok()?
    } else {
        0
    };
    let offset = hours * 3600 + minutes * 60 + seconds;
    Some(if input.starts_with('-') { -offset } else { offset })
}
