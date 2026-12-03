use crate::Time;
use jiff::{SignedDuration, ZonedDateTime, civil::Date};

/// Resolve Git's timezone abbreviations before RFC 2822 can treat an unfamiliar name as UTC.
pub(super) fn normalize_named_timezone(input: &str) -> Option<String> {
    let input = input.trim_end();
    let name_start = input.bytes().rposition(|byte| !byte.is_ascii_alphabetic())? + 1;
    let (date, name) = input.split_at(name_start);
    let date = date.trim_end();
    let hours = named_timezone_hours(name)?;
    Some(format!("{date} {hours:+03}00"))
}

fn named_timezone_hours(name: &str) -> Option<i32> {
    // Keep the historical meanings from Git's `date.c::timezone_names`, including daylight time.
    Some(match name.to_ascii_uppercase().as_str() {
        "IDLW" => -12,
        "NT" => -11,
        "CAT" | "HST" => -10,
        "HDT" | "YST" => -9,
        "YDT" | "PST" => -8,
        "PDT" | "MST" => -7,
        "MDT" | "CST" => -6,
        "CDT" | "EST" => -5,
        "EDT" => -4,
        "AST" => -3,
        "ADT" => -2,
        "WAT" => -1,
        "GMT" | "UTC" | "Z" | "WET" => 0,
        "BST" | "CET" | "MET" | "MEWT" | "FWT" => 1,
        "MEST" | "CEST" | "MESZ" | "FST" | "EET" => 2,
        "EEST" => 3,
        "WAST" => 7,
        "WADT" | "CCT" => 8,
        "JST" => 9,
        "EAST" | "GST" => 10,
        "EADT" => 11,
        "NZT" | "NZST" | "IDLE" => 12,
        "NZDT" => 13,
        _ => return None,
    })
}

/// Parse Git-style flexible date formats that aren't covered by standard strptime:
/// - Complete textual dates: `February 14th, 2008 20:30:45 -0500`
/// - Numeric dates with dots or slashes: `2008.02.14`, `14.02.2008`, `02/14/2008`, `02/14/08`
/// - Compact ISO8601: `20080214T203045`, `20080214T20:30:45`, `20080214T2030`, `20080214T20`
/// - Z suffix for UTC: `1970-01-01 00:00:00 Z`
/// - 2-digit hour offset: `2008-02-14 20:30:45 -05`
/// - Colon-separated offset: `2008-02-14 20:30:45 -05:00`
/// - Subsecond precision (ignored): `20080214T203045.019-04:00`
pub fn parse_git_date_format(input: &str, now: Option<&ZonedDateTime>) -> Option<Time> {
    parse_numeric_date(input, now)
        .or_else(|| parse_textual_date(input, now))
        .or_else(|| parse_compact_iso8601(input, now))
        .or_else(|| parse_flexible_iso8601(input, now))
}

/// Git accepts case-insensitive month-name prefixes of at least three letters.
pub(super) fn month_name(input: &str) -> Option<i8> {
    const MONTHS: [&str; 12] = [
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
    ];
    if input.len() < 3 {
        return None;
    }
    MONTHS
        .iter()
        .position(|name| {
            name.get(..input.len())
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(input))
        })
        .map(|index| index as i8 + 1)
}

/// Recognize complete textual dates without guessing missing fields from the current time.
fn parse_textual_date(input: &str, now: Option<&ZonedDateTime>) -> Option<Time> {
    if input.contains('\n') {
        return None;
    }
    const WEEKDAYS: [&str; 7] = [
        "Sundays",
        "Mondays",
        "Tuesdays",
        "Wednesdays",
        "Thursdays",
        "Fridays",
        "Saturdays",
    ];
    let name_index = |word: &str, names: &[&str]| {
        (word.len() >= 3)
            .then(|| {
                names.iter().position(|name| {
                    name.get(..word.len())
                        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(word))
                })
            })
            .flatten()
    };
    let mut words = input
        .split(|c: char| c.is_ascii_whitespace() || c == ',')
        .map(|word| {
            let name = word.trim_end_matches('.');
            if name.bytes().all(|byte| byte.is_ascii_alphabetic()) {
                name
            } else {
                word
            }
        })
        .filter(|word| {
            !word.is_empty()
                && (!word.bytes().all(|byte| byte.is_ascii_alphabetic())
                    || month_name(word).is_some()
                    || name_index(word, &WEEKDAYS).is_some()
                    || named_timezone_hours(word).is_some()
                    || super::relative::meridian(word).is_some())
        });
    let mut first = words.next()?;
    if name_index(first, &WEEKDAYS).is_some() {
        // Like Git, ignore even a weekday that disagrees with the calendar date.
        first = words.next()?;
    }
    let second = words.next()?;
    let (month, day, first_field) = if let Some(month) = month_name(first) {
        if second.contains(':') || (second.len() == 4 && second.bytes().all(|byte| byte.is_ascii_digit())) {
            (month, None, Some(second))
        } else {
            (month, Some(second), None)
        }
    } else {
        (month_name(second)?, Some(first), None)
    };
    let day: i64 = if let Some(day) = day {
        let digits = day.bytes().take_while(u8::is_ascii_digit).count();
        if !(1..=2).contains(&digits) {
            return None;
        }
        let suffix = &day[digits..];
        if !suffix.is_empty() && !["st", "nd", "rd", "th"].iter().any(|s| suffix.eq_ignore_ascii_case(s)) {
            return None;
        }
        let day = day[..digits].parse().ok()?;
        if !(1..=31).contains(&day) {
            return None;
        }
        day
    } else {
        // Default to the named month's first day instead of normalizing Git's unset -1 sentinel.
        1
    };
    let (mut year, mut clock, mut offset) = (None, None, None);
    let mut meridian = None;
    for word in first_field.into_iter().chain(words) {
        if word.starts_with(['+', '-']) {
            if offset.replace(parse_textual_offset(word)?).is_some() {
                return None;
            }
        } else if let Some(hours) = named_timezone_hours(word) {
            if offset.replace(hours * 3600).is_some() {
                return None;
            }
        } else if let Some(is_pm) = super::relative::meridian(word) {
            if clock.is_some() {
                meridian = Some(is_pm);
            }
        } else if word.contains(':') {
            let word = if let Some(start) = word.bytes().position(|byte| byte.is_ascii_alphabetic())
                && let Some(hours) = named_timezone_hours(&word[start..])
            {
                if offset.replace(hours * 3600).is_some() {
                    return None;
                }
                &word[..start]
            } else {
                word
            };
            if clock.replace(word).is_some() {
                return None;
            }
        } else {
            if !word.bytes().all(|byte| byte.is_ascii_digit()) {
                return None;
            }
            // Use a complete two-digit pivot and preserve literal four-digit years.
            let value = match (word.len(), word.parse::<i16>().ok()?) {
                (4, year @ 0..=9999) => year,
                (2, year @ 0..=69) => year + 2000,
                (2, year @ 70..=99) => year + 1900,
                _ => return None,
            };
            if year.replace(value).is_some() {
                return None;
            }
        }
    }
    let (year, clock) = (year?, clock?);
    let attached_meridian = clock
        .get(clock.len().saturating_sub(2)..)
        .and_then(super::relative::meridian);
    let clock = if attached_meridian.is_some() {
        &clock[..clock.len() - 2]
    } else {
        clock
    };
    let clock = match clock.split_once('.') {
        Some((clock, fraction)) if !fraction.is_empty() && fraction.bytes().all(|byte| byte.is_ascii_digit()) => clock,
        Some(_) => return None,
        None => clock,
    };
    // Require a colon clock. Bare numbers follow different guessing rules in Git.
    let mut components = clock.split(':').map(|part| {
        (!part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
            .then(|| part.parse::<i64>().ok())
            .flatten()
    });
    let mut hour = components.next()??;
    let minute = components.next()??;
    let second = components.next().unwrap_or(Some(0))?;
    if components.next().is_some()
        || hour > 24
        || minute > 59
        || second > 59
        || (hour == 24 && (minute != 0 || second != 0))
    {
        return None;
    }
    if let Some(is_pm) = meridian.or(attached_meridian) {
        if !(1..=12).contains(&hour) {
            return None;
        }
        hour = hour % 12 + if is_pm { 12 } else { 0 };
    }

    // Validate the calendar date; only ISO's end-of-day 24:00 may roll over.
    let datetime = Date::new(year, month, day as i8)
        .ok()?
        .at(0, 0, 0, 0)
        .checked_add(SignedDuration::from_secs(hour * 3600 + minute * 60 + second))
        .ok()?;
    let zone = match offset {
        Some(offset) => jiff::tz::Offset::from_seconds(offset).ok()?.to_time_zone(),
        None => now.map_or(jiff::tz::TimeZone::UTC, |now| now.time_zone().clone()),
    };
    let zoned = datetime.to_zoned_datetime(zone).ok()?;
    // In a spring gap, preserve the offset inferred from the supplied clock, as Git does.
    let offset = i64::from(zoned.offset().seconds()) + datetime.duration_since(zoned.datetime()).as_secs();
    let offset = i32::try_from(offset).ok()?;
    Some(Time::new(zoned.timestamp().as_second(), offset))
}

fn parse_textual_offset(zone: &str) -> Option<i32> {
    let digits = zone.strip_prefix(['+', '-'])?;
    let valid = match digits.len() {
        2 | 4 => digits.bytes().all(|byte| byte.is_ascii_digit()),
        5 => {
            digits.as_bytes()[2] == b':'
                && digits
                    .bytes()
                    .enumerate()
                    .all(|(index, byte)| index == 2 || byte.is_ascii_digit())
        }
        _ => false,
    };
    if !valid {
        return None;
    }
    parse_flexible_offset(zone)
}

/// Normalize numeric dates using Git's separator-dependent month/day preference.
fn parse_numeric_date(input: &str, now: Option<&ZonedDateTime>) -> Option<Time> {
    let input = input.trim();
    let (date, rest) = input.split_once(char::is_whitespace).unwrap_or((input, ""));
    let (first, _) = date.split_once(['.', '/'])?;
    let (_, last) = date.rsplit_once(['.', '/'])?;
    let formats = match (date.contains('/'), first.len() == 4, last.len() == 4) {
        (true, true, _) => Some(["%Y/%m/%d", "%Y/%d/%m"]),
        (false, true, _) => Some(["%Y.%m.%d", "%Y.%d.%m"]),
        (true, false, true) => Some(["%m/%d/%Y", "%d/%m/%Y"]),
        (false, false, true) => Some(["%d.%m.%Y", "%m.%d.%Y"]),
        _ => None,
    };
    // Preserve literal four-digit years, including Jiff's wider range, before expanding short years.
    let date = match formats {
        Some(formats) => formats.iter().find_map(|fmt| Date::strptime(fmt, date).ok())?,
        None => parse_numeric_date_with_short_year(date)?,
    };
    if rest.is_empty() {
        // Like Git, a missing clock is filled from `now`; without a reference it defaults to
        // midnight UTC, like ISO date-only dates.
        let zoned = match now {
            Some(now) => {
                let clock = now.time();
                date.at(clock.hour(), clock.minute(), clock.second(), clock.subsec_nanosecond())
                    .to_zoned_datetime(now.time_zone().clone())
            }
            None => date.to_zoned_datetime(jiff::tz::TimeZone::UTC),
        }
        .ok()?;
        return Some(Time::new(zoned.timestamp().as_second(), zoned.offset().seconds()));
    }
    parse_flexible_iso8601(&format!("{date} {rest}"), now)
}

fn parse_numeric_date_with_short_year(date: &str) -> Option<Date> {
    let separator = if date.contains('/') { b'/' } else { b'.' };
    if !date.bytes().all(|byte| byte.is_ascii_digit() || byte == separator) {
        return None;
    }
    let mut fields = date.split(char::from(separator)).map(str::parse::<i16>);
    let first = fields.next()?.ok()?;
    let second = fields.next()?.ok()?;
    let third = fields.next()?.ok()?;
    if fields.next().is_some() {
        return None;
    }

    let (year, month, day) = if first > 31 {
        (first, second, third)
    } else if separator == b'/' {
        (third, first, second)
    } else {
        (third, second, first)
    };
    // A complete consistent pivot avoids Git's unexplained gap at 38..=70.
    let year = match year {
        0..=69 => year + 2000,
        70..=99 => year + 1900,
        _ => return None,
    };
    let candidate = |month: i16, day: i16| Date::new(year, month.try_into().ok()?, day.try_into().ok()?).ok();
    candidate(month, day).or_else(|| candidate(day, month))
}

/// Parse compact ISO8601 formats:
/// - `20080214T203045` (compact time)
/// - `20080214T20:30:45` (normal time)
/// - `20080214T2030` (hours and minutes only)
/// - `20080214T20` (hours only)
/// - With optional subsecond precision (ignored)
/// - With optional timezone
fn parse_compact_iso8601(input: &str, now: Option<&ZonedDateTime>) -> Option<Time> {
    let input = input.trim();

    // Must have T separator and start with 8 digits for YYYYMMDD
    let t_pos = input.find('T')?;
    if t_pos != 8 {
        return None;
    }

    let date_part = &input.get(..8)?;
    // Verify date part is ASCII (valid date chars are all ASCII)
    if !date_part.is_ascii() {
        return None;
    }
    // Parse YYYYMMDD
    let year: i32 = date_part[0..4].parse().ok()?;
    let month: i32 = date_part[4..6].parse().ok()?;
    let day: i32 = date_part[6..8].parse().ok()?;

    // Parse time part - may have colons or not, may have subseconds, may have timezone
    let rest = &input.get(9..)?; // after T
    let (time_str, offset_str) = split_time_and_offset(rest);

    let time_str = time_str.trim();
    let (time_str, fraction) = time_str
        .split_once('.')
        .map_or((time_str, None), |(clock, fraction)| (clock, Some(fraction)));

    // Parse time - could be HH:MM:SS, HHMMSS, HH:MM, HHMM, or HH
    let time = parse_time_component(time_str, fraction)?;

    // Construct the datetime
    new_time(year, month, day, time, offset_str, now)
}

/// Parse ISO8601 with flexible timezone (Z suffix, 2-digit offset, colon-separated offset)
/// and optional subsecond precision
fn parse_flexible_iso8601(input: &str, now: Option<&ZonedDateTime>) -> Option<Time> {
    let input = input.trim();

    // Check if this looks like ISO8601 (YYYY-MM-DD format)
    let date_part = &input.get(..10)?;
    // Verify date part is ASCII (valid date chars are all ASCII)
    if !date_part.is_ascii() {
        return None;
    }
    if date_part.chars().nth(4)? != '-' || date_part.chars().nth(7)? != '-' {
        return None;
    }

    // Parse the date
    let year: i32 = date_part[0..4].parse().ok()?;
    let month: i32 = date_part[5..7].parse().ok()?;
    let day: i32 = date_part[8..10].parse().ok()?;

    // Rest after date
    let rest = &input.get(10..)?;
    if rest.is_empty() {
        return None;
    }

    // Skip T or space separator
    let rest = if rest.starts_with('T') || rest.starts_with(' ') {
        &rest[1..]
    } else {
        return None;
    };

    // Split into time and offset
    let (time_str, offset_str) = split_time_and_offset(rest);

    let (time_str, fraction) = match time_str.trim().split_once('.') {
        Some((clock, fraction)) if !fraction.is_empty() && fraction.bytes().all(|byte| byte.is_ascii_digit()) => {
            (clock, Some(fraction))
        }
        Some(_) => return None,
        None => (time_str, None),
    };

    // Parse time HH:MM:SS
    let time = parse_time_component(time_str, fraction)?;

    // Construct the datetime
    new_time(year, month, day, time, offset_str, now)
}

fn new_time(
    year: i32,
    month: i32,
    day: i32,
    (hour, minute, second): (u32, u32, u32),
    offset: &str,
    now: Option<&ZonedDateTime>,
) -> Option<Time> {
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let date = jiff::civil::Date::new(year as i16, month as i8, day as i8).ok()?;
    let datetime = if hour == 24 {
        date.tomorrow().ok()?.at(0, 0, 0, 0)
    } else {
        date.at(hour as i8, minute as i8, second as i8, 0)
    };
    let zone = if offset.is_empty() {
        now.map_or(jiff::tz::TimeZone::UTC, |now| now.time_zone().clone())
    } else {
        jiff::tz::Offset::from_seconds(parse_flexible_offset(offset)?)
            .ok()?
            .to_time_zone()
    };
    let zoned = datetime.to_zoned_datetime(zone).ok()?;
    // Preserve the requested clock's inferred offset through a DST gap, like textual dates.
    let offset = i64::from(zoned.offset().seconds()) + datetime.duration_since(zoned.datetime()).as_secs();
    let offset = i32::try_from(offset).ok()?;
    Some(Time::new(zoned.timestamp().as_second(), offset))
}

/// Split time string into time component and offset component
fn split_time_and_offset(input: &str) -> (&str, &str) {
    // Look for offset indicators: Z, +, - (but - after digits could be in time)
    // The offset is at the end, after the time
    let input = input.trim();

    // Check for Z suffix
    if let Some(stripped) = input.strip_suffix('Z') {
        return (stripped, "Z");
    }

    // Look for + or - that indicates timezone (not part of time)
    // The time never contains a sign, so an offset starts no earlier than after `HH`.
    let mut offset_start = None;
    for (i, c) in input.char_indices().rev() {
        if (c == '+' || c == '-') && i >= 2 {
            // Check if this looks like an offset (followed by digits)
            let after = &input[i + 1..];
            if after.chars().next().is_some_and(|c| c.is_ascii_digit()) {
                offset_start = Some(i);
                break;
            }
        }
    }

    // Also handle space-separated offset
    if let Some(space_pos) = input.rfind(' ')
        && space_pos > 5
    {
        let potential_offset = input[space_pos + 1..].trim();
        if potential_offset.starts_with('+') || potential_offset.starts_with('-') || potential_offset == "Z" {
            return (&input[..space_pos], potential_offset);
        }
    }

    if let Some(pos) = offset_start {
        (&input[..pos], &input[pos..])
    } else {
        (input, "")
    }
}

/// Parse time component: HH:MM:SS, HHMMSS, HH:MM, HHMM, or HH
fn parse_time_component(time: &str, fraction: Option<&str>) -> Option<(u32, u32, u32)> {
    let time = time.trim();

    // Time components must be ASCII
    if !time.is_ascii() {
        return None;
    }

    let (hour, minute, second) = if time.contains(':') {
        // Colon-separated: HH:MM:SS or HH:MM
        let parts: Vec<&str> = time.split(':').collect();
        if !(2..=3).contains(&parts.len()) {
            return None;
        }
        let hour: u32 = parts.first()?.parse().ok()?;
        let minute: u32 = parts.get(1).unwrap_or(&"0").parse().ok()?;
        let second: u32 = parts.get(2).unwrap_or(&"0").parse().ok()?;
        Some((hour, minute, second))
    } else {
        // Compact: HHMMSS, HHMM, or HH
        match time.len() {
            2 => {
                let hour: u32 = time.parse().ok()?;
                Some((hour, 0, 0))
            }
            4 => {
                let hour: u32 = time[0..2].parse().ok()?;
                let minute: u32 = time[2..4].parse().ok()?;
                Some((hour, minute, 0))
            }
            6 => {
                let hour: u32 = time[0..2].parse().ok()?;
                let minute: u32 = time[2..4].parse().ok()?;
                let second: u32 = time[4..6].parse().ok()?;
                Some((hour, minute, second))
            }
            _ => None,
        }
    }?;
    if hour > 24 || minute > 59 || second > 59 {
        return None;
    }
    if hour == 24
        && (minute != 0
            || second != 0
            || !time.bytes().all(|byte| byte.is_ascii_digit() || byte == b':')
            || fraction.is_some_and(|fraction| fraction.is_empty() || !fraction.bytes().all(|byte| byte == b'0')))
    {
        return None;
    }
    (hour, minute, second).into()
}

/// Parse flexible timezone offset:
/// - Empty or missing: +0000
/// - Z: +0000
/// - +/-HH: +/-HH00
/// - +/-HHMM: +/-HHMM
/// - +/-HH:MM: +/-HHMM
fn parse_flexible_offset(offset: &str) -> Option<i32> {
    let offset = offset.trim();

    if offset.is_empty() {
        return Some(0);
    }

    // Offset must be ASCII
    if !offset.is_ascii() {
        return None;
    }

    if offset == "Z" {
        return Some(0);
    }

    let (sign, rest) = if let Some(stripped) = offset.strip_prefix('+') {
        (1, stripped)
    } else {
        let stripped = offset.strip_prefix('-')?;
        (-1, stripped)
    };

    // Remove colon if present
    let rest = rest.replace(':', "");
    let (hours, minutes) = match rest.len() {
        2 => {
            // HH format
            let hours: i32 = rest.parse().ok()?;
            (hours, 0)
        }
        4 => {
            // HHMM format
            let hours: i32 = rest[0..2].parse().ok()?;
            let minutes: i32 = rest[2..4].parse().ok()?;
            (hours, minutes)
        }
        _ => return None,
    };

    if hours > 23 || minutes > 59 {
        return None;
    }

    Some(sign * (hours * 3600 + minutes * 60))
}
