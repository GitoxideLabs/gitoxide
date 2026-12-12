//! Read fields shared by the absolute and relative date scans.

use std::borrow::Cow;

use gix_error::{OptionExt, Result, ResultExt, bail, validation};
use jiff::{
    civil::{Date, DateTime, Time},
    fmt::strtime,
    tz::Offset,
};

#[derive(Clone, Copy)]
pub(super) enum Part<'a> {
    Word(&'a str),
    Number(&'a str),
    Calendar(Calendar),
    Signed(&'a str),
    Sign,
}

#[derive(Clone, Copy)]
pub(super) struct Input<'a> {
    pub(super) rest: &'a str,
    comments: bool,
}

impl<'a> Input<'a> {
    pub(super) fn with_comments(rest: &'a str) -> Self {
        Input { rest, comments: true }
    }

    pub(super) fn relative(rest: &'a str) -> Self {
        Input { rest, comments: false }
    }

    pub(super) fn next(&mut self) -> Result<Option<Part<'a>>> {
        loop {
            self.rest = self.rest.trim_start_matches(|c: char| {
                !(c.is_ascii_alphanumeric()
                    || matches!(c, '+' | '-' | '[' | ']')
                    || self.comments && matches!(c, '(' | ')'))
            });
            let Some(&first) = self.rest.as_bytes().first() else {
                return Ok(None);
            };
            let part = match first {
                b'0'..=b'9' => {
                    let digits = self.take_digits();
                    if let Some(after) = self.after_ordinal() {
                        textual_day(digits)?;
                        if after.starts_with('-') {
                            bail!(validation("Use spaces with ordinal days"));
                        }
                    }
                    Part::Number(digits)
                }
                b'a'..=b'z' | b'A'..=b'Z' => Part::Word(self.take_while(u8::is_ascii_alphabetic)),
                b'[' | b']' => bail!(validation("Unsupported bracket annotation")),
                b'(' | b')' => {
                    self.rest = after_comment(self.rest)?;
                    continue;
                }
                b'+' | b'-' => self.signed(),
                _ => unreachable!("trimming leaves only date characters"),
            };
            return Ok(Some(self.hyphenated_date(part)?.map_or(part, Part::Calendar)));
        }
    }

    fn hyphenated_date(&mut self, part: Part<'a>) -> Result<Option<Calendar>> {
        let Some(rest) = self.rest.strip_prefix('-') else {
            return Ok(None);
        };
        let mut tail = Input { rest, ..*self };
        let (name, digits) = match part {
            Part::Number(day) => (tail.take_while(u8::is_ascii_alphabetic), day),
            Part::Word(name) => (name, tail.take_digits()),
            _ => return Ok(None),
        };
        let Some(month) = month(name) else {
            return Ok(None);
        };
        if !(1..=2).contains(&digits.len()) || tail.rest.starts_with(':') {
            return Ok(None);
        }
        if tail.after_ordinal().is_some() {
            bail!(validation("Use spaces with ordinal days"));
        }
        let mut next = Input {
            rest: tail.rest.trim_start(),
            ..tail
        };
        if meridian(next.take_while(u8::is_ascii_alphabetic)).is_some() {
            bail!(validation("Use a space between a month name and an AM/PM clock"));
        }
        let day = textual_day(digits)?;
        let mut end = tail;
        let year = end
            .digits_after('-')
            .filter(|digits| matches!(digits.len(), 2 | 4) && !end.rest.starts_with([':', '.', '/']))
            .and_then(year);
        self.rest = if year.is_some() { end.rest } else { tail.rest };
        Ok(Some(Calendar {
            year,
            month: Some(month),
            day: Some(day),
        }))
    }

    fn signed(&mut self) -> Part<'a> {
        let original = self.rest;
        let mut calendar = Input {
            rest: &original[1..],
            ..*self
        };
        let year = calendar.take_digits();
        if (1..=4).contains(&year.len()) && calendar.digits_after('-').is_some() && calendar.rest.starts_with('-') {
            let (year, rest) = original.split_at(1 + year.len());
            self.rest = rest;
            return Part::Number(year);
        }

        self.take_while(|byte| matches!(byte, b'+' | b'-'));
        self.rest = self.rest.trim_start();
        if self
            .take_while(|byte| byte.is_ascii_digit() || *byte == b':')
            .is_empty()
        {
            return Part::Sign;
        }
        // A decimal tail belongs to a malformed offset, not the next calendar field.
        let _ = self.digits_after('.');
        Part::Signed(&original[..original.len() - self.rest.len()])
    }

    fn take_digits(&mut self) -> &'a str {
        self.take_while(u8::is_ascii_digit)
    }

    fn take_while(&mut self, predicate: impl FnMut(&u8) -> bool) -> &'a str {
        let count = self.rest.bytes().take_while(predicate).count();
        let (text, rest) = self.rest.split_at(count);
        self.rest = rest;
        text
    }

    fn digits_after(&mut self, separator: char) -> Option<&'a str> {
        let digits = self.rest.strip_prefix(separator)?;
        if !digits.as_bytes().first().is_some_and(u8::is_ascii_digit) {
            return None;
        }
        self.rest = digits;
        Some(self.take_digits())
    }

    pub(super) fn next_word(&mut self) -> Option<&'a str> {
        loop {
            match self.next().ok()?? {
                Part::Word(word) => return Some(word),
                Part::Sign => continue,
                _ => return None,
            }
        }
    }

    pub(super) fn peek_word(self) -> Option<&'a str> {
        let mut next = self;
        next.next_word()
    }

    pub(super) fn after_ordinal(mut self) -> Option<&'a str> {
        let suffix = self.take_while(u8::is_ascii_alphabetic);
        ["st", "nd", "rd", "th"]
            .iter()
            .any(|ordinal| suffix.eq_ignore_ascii_case(ordinal))
            .then_some(self.rest)
    }

    pub(super) fn require_clock(self) -> Result<()> {
        if !self
            .rest
            .trim_start()
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_digit)
        {
            bail!(validation("Missing ISO clock after T"));
        }
        Ok(())
    }

    pub(super) fn relative_clock_separator(&mut self) -> bool {
        let dash = self.rest.trim_start();
        let Some(after_dash) = dash.strip_prefix('-') else {
            return false;
        };
        let rest = after_dash.trim_start();
        if dash.len() < self.rest.len() && rest.len() == after_dash.len() {
            return false;
        }
        let mut clock = Input { rest, ..*self };
        let hour = clock.take_digits();
        if hour.is_empty()
            || !(clock.rest.starts_with(':') || hour.len() <= 2 && clock.peek_word().and_then(meridian).is_some())
        {
            return false;
        }
        self.rest = rest;
        true
    }
}

fn textual_day(digits: &str) -> Result<i8> {
    digits
        .parse()
        .ok()
        .filter(|day| (1..=31).contains(day))
        .ok_or_raise(|| validation("Textual day must lie in 1..=31"))
}

fn after_comment(input: &str) -> Result<&str> {
    let Some(comment) = input.strip_prefix('(') else {
        bail!(validation("Unmatched date comment delimiter"));
    };
    let mut depth = 1usize;
    let mut bytes = comment.bytes().enumerate();
    while let Some((index, byte)) = bytes.next() {
        match byte {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Ok(&comment[index + 1..]);
                }
            }
            b'\\' => {
                bytes.next();
            }
            _ => {}
        }
    }
    bail!(validation("Unmatched date comment delimiter"))
}

pub(super) fn without_comments(mut input: &str) -> Result<Cow<'_, str>> {
    let Some(mut start) = input.find(['(', ')']) else {
        return Ok(Cow::Borrowed(input));
    };
    let mut result = String::with_capacity(input.len());
    loop {
        result.push_str(&input[..start]);
        result.push(' ');
        input = after_comment(&input[start..])?;
        let Some(next) = input.find(['(', ')']) else {
            break;
        };
        start = next;
    }
    result.push_str(input);
    Ok(Cow::Owned(result))
}

pub(super) fn after_calendar(input: &mut Input<'_>, iso_date: bool) -> Result<bool> {
    let rest = input.rest.trim_start();
    let Some(tail) = rest.strip_prefix(['T', 't']) else {
        return Ok(false);
    };
    if tail.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        && (rest.len() != input.rest.len() || starts_with_date_word(*input))
    {
        return Ok(false);
    }
    if !iso_date {
        bail!(validation("T requires a complete ISO calendar date"));
    }
    input.rest = tail;
    input.require_clock()?;
    Ok(true)
}

#[derive(Clone, Copy, Default)]
pub(super) struct Calendar {
    pub(super) year: Option<i16>,
    pub(super) month: Option<i8>,
    pub(super) day: Option<i8>,
}

impl Calendar {
    pub(super) fn complete(self) -> bool {
        self.year.is_some() && self.month.is_some() && self.day.is_some()
    }

    pub(super) fn read(self, first: &str, input: &mut Input<'_>, hour_expected: bool) -> Result<Option<Self>> {
        let Some(separator @ ('-' | '/' | '.')) = input.rest.chars().next() else {
            return Ok(None);
        };
        let year_first = leading_year(first);
        if (!year_first && first.len() > 3)
            || hour_expected && (first.len() == 2 && separator != '/' || first.len() == 4 && separator == '.')
        {
            return Ok(None);
        }

        let mut end = *input;
        let Some(second) = end.digits_after(separator) else {
            if input.rest[1..]
                .strip_prefix(['+', '-'])
                .is_some_and(|digits| digits.as_bytes().first().is_some_and(u8::is_ascii_digit))
            {
                bail!(validation("Invalid numeric date separators"));
            }
            return Ok(None);
        };
        if end.rest.starts_with(':') {
            return Ok(None);
        }
        let third = end.digits_after(separator);
        if third.is_none() && hour_expected && first.len() == 4 && separator == '-' {
            return Ok(None);
        }
        if end.rest.starts_with('/')
            || (end.rest.starts_with('.') && !dotted_operation(end))
            || (third.is_none() && separator == '-' && end.rest.starts_with('-'))
        {
            bail!(validation("Invalid numeric date separators"));
        }

        if self.month.is_some() && self.day.is_none() && !year_first && separator == '.' {
            bail!(validation("Use a space after the day of a textual date"));
        }
        let date = if let Some(third) = third {
            date_with_year(first, second, third, separator)
        } else if year_first || separator == '-' || second.len() > 2 {
            bail!(validation("Use a complete year, month and day for this numeric date"));
        } else {
            month_and_day(first, second, separator).map(|(month, day)| Calendar {
                year: None,
                month: Some(month),
                day: Some(day),
            })
        };
        *input = end;
        date.map(Some).ok_or_raise(|| validation("Invalid numeric date"))
    }

    pub(super) fn compact(digits: &str) -> Result<Self> {
        date_with_year(&digits[..4], &digits[4..6], &digits[6..], '-')
            .ok_or_raise(|| validation("Invalid compact calendar date"))
    }

    pub(super) fn fill(&mut self, fields: Self) {
        self.year = fields.year.or(self.year);
        self.month = fields.month.or(self.month);
        self.day = fields.day.or(self.day);
    }
}

fn date_with_year(first: &str, second: &str, third: &str, separator: char) -> Option<Calendar> {
    let (year, month, day) = if leading_year(first) {
        (first.parse().ok()?, second.parse().ok()?, third.parse().ok()?)
    } else {
        if separator == '-' {
            return None;
        }
        let (month, day) = month_and_day(first, second, separator)?;
        (year(third)?, month, day)
    };
    let value = Date::new(year, month, day).ok()?;
    Some(Calendar {
        year: Some(year),
        month: Some(value.month()),
        day: Some(value.day()),
    })
}

fn leading_year(field: &str) -> bool {
    field.len() == 4 || field.starts_with(['+', '-'])
}

fn month_and_day(first: &str, second: &str, separator: char) -> Option<(i8, i8)> {
    if first.len() > 2 || second.len() > 2 {
        return None;
    }
    let candidate = |month: &str, day: &str| match (month.parse().ok()?, day.parse().ok()?) {
        (month @ 1..=12, day @ 1..=31) => Some((month, day)),
        _ => None,
    };
    let (month, day) = if separator == '.' {
        (second, first)
    } else {
        (first, second)
    };
    candidate(month, day).or_else(|| candidate(day, month))
}

pub(super) fn year(digits: &str) -> Option<i16> {
    match (digits.len(), digits.parse().ok()?) {
        (4, year) => Some(year),
        (_, year @ 0..=69) => Some(2000 + year),
        (_, year @ 70..=99) => Some(1900 + year),
        _ => None,
    }
}

#[derive(Clone, Copy)]
pub(super) enum Clock {
    Local(Time),
    EndOfDay,
}

impl Clock {
    pub(super) fn time(self) -> Time {
        match self {
            Clock::Local(time) => time,
            Clock::EndOfDay => Time::MIN,
        }
    }

    pub(super) fn on(self, date: Date) -> Result<DateTime> {
        match self {
            Clock::Local(time) => Ok(date.to_datetime(time)),
            Clock::EndOfDay => Ok(date.tomorrow().or_error()?.to_datetime(Time::MIN)),
        }
    }

    pub(super) fn check_meridian(self) -> Result<()> {
        if !(1..=12).contains(&self.time().hour()) {
            bail!(validation("AM/PM hours must lie in 1..=12"));
        }
        Ok(())
    }

    pub(super) fn meridian(self, afternoon: bool) -> Self {
        let time = self.time();
        Clock::Local(Time::constant(
            time.hour() % 12 + i8::from(afternoon) * 12,
            time.minute(),
            time.second(),
            time.subsec_nanosecond(),
        ))
    }
}

pub(super) fn whole_second(time: Time) -> Time {
    Time::constant(time.hour(), time.minute(), time.second(), 0)
}

pub(super) enum AfterClock<'a> {
    None,
    Count(&'a str),
    Operation,
}

pub(super) fn clock<'a>(
    digits: &str,
    input: &mut Input<'a>,
    reduced: bool,
    weekday_is_label: bool,
) -> Result<Option<(Clock, AfterClock<'a>)>> {
    let (h, m, s) = if input.rest.starts_with(':') {
        let minute = input
            .digits_after(':')
            .ok_or_raise(|| validation("Missing clock minutes"))?;
        let second = if input.rest.starts_with(':') {
            input
                .digits_after(':')
                .ok_or_raise(|| validation("Missing clock seconds"))?
        } else {
            "0"
        };
        if input.rest.starts_with(':') {
            bail!(validation("Too many clock components"));
        }
        (digits, minute, second)
    } else {
        match digits.len() {
            6 => (&digits[..2], &digits[2..4], &digits[4..]),
            4 if reduced => (&digits[..2], &digits[2..], "0"),
            2 if reduced => (digits, "0", "0"),
            1 if reduced && input.peek_word().and_then(meridian).is_some() => (digits, "0", "0"),
            _ => return Ok(None),
        }
    };
    let fraction = input.digits_after('.');
    let suffix = match fraction {
        Some(count) if clock_count(*input, weekday_is_label) => AfterClock::Count(count),
        Some(_) => {
            check_fraction_tail(*input)?;
            AfterClock::None
        }
        None if input.rest.starts_with('.') => {
            if !dotted_operation(*input) {
                bail!(validation("Missing fractional seconds"));
            }
            AfterClock::Operation
        }
        None => AfterClock::None,
    };

    let component = |digits: &str| {
        digits
            .parse::<i8>()
            .or_raise(|| validation("Clock component is out of range"))
    };
    let (h, m, s) = (component(h)?, component(m)?, component(s)?);
    let clock = if (h, m, s) == (24, 0, 0)
        && (matches!(suffix, AfterClock::Count(_)) || fraction.is_none_or(|f| f.bytes().all(|b| b == b'0')))
    {
        Clock::EndOfDay
    } else {
        Clock::Local(Time::new(h, m, s, 0).or_raise(|| validation("Invalid clock"))?)
    };
    Ok(Some((clock, suffix)))
}

fn dotted_operation(input: Input<'_>) -> bool {
    input
        .rest
        .strip_prefix('.')
        .and_then(|tail| tail.trim_start().as_bytes().first())
        .is_some_and(u8::is_ascii_alphanumeric)
        && has_operation(input)
}

fn check_fraction_tail(input: Input<'_>) -> Result<()> {
    let Some(first) = input.rest.chars().next().filter(|c| !c.is_whitespace()) else {
        return Ok(());
    };
    if matches!(first, '+' | '-' | '(' | ',') {
        return Ok(());
    }
    let allowed = input.peek_word().is_some_and(|word| {
        if first.is_ascii_alphabetic() {
            zone(word).is_some() || meridian(word).is_some() || weekday(word).is_some()
        } else {
            first == '.'
                && input.rest[1..]
                    .trim_start()
                    .as_bytes()
                    .first()
                    .is_some_and(u8::is_ascii_alphabetic)
                && weekday(word).is_some()
        }
    });
    if !allowed {
        bail!(validation("Invalid fractional seconds"));
    }
    Ok(())
}

pub(super) fn offset(value: &str) -> Result<Offset> {
    if !value
        .strip_prefix(['+', '-'])
        .is_some_and(|fields| fields.bytes().all(|b| b.is_ascii_digit() || b == b':'))
    {
        bail!(validation("Invalid timezone offset"));
    }
    let format = if value.len() == 3 {
        "%:::z"
    } else if value.contains(':') {
        "%:z"
    } else {
        "%z"
    };
    strtime::parse(format, value)
        .or_raise(|| validation("Invalid timezone offset"))?
        .offset()
        .ok_or_raise(|| validation("Missing timezone offset"))
}

pub(super) fn unsigned_zone(number: i16) -> Result<Offset> {
    let hours = i32::from(number / 100);
    let minutes = i32::from(number % 100);
    if minutes >= 60 {
        bail!(validation("Invalid timezone minutes"));
    }
    Offset::from_seconds(hours * 3600 + minutes * 60).or_error()
}

pub(super) fn meridian(word: &str) -> Option<bool> {
    if word.eq_ignore_ascii_case("am") {
        Some(false)
    } else {
        word.eq_ignore_ascii_case("pm").then_some(true)
    }
}

fn prefix(word: &str, name: &str) -> bool {
    name.get(..word.len())
        .is_some_and(|part| part.eq_ignore_ascii_case(word))
}

pub(super) fn month(word: &str) -> Option<i8> {
    const NAMES: [&str; 12] = [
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
    if word.len() < 3 {
        return None;
    }
    NAMES
        .iter()
        .position(|name| prefix(word, name))
        .map(|index| index as i8 + 1)
}

pub(super) fn weekday(word: &str) -> Option<i8> {
    const NAMES: [&str; 7] = [
        "Sundays",
        "Mondays",
        "Tuesdays",
        "Wednesdays",
        "Thursdays",
        "Fridays",
        "Saturdays",
    ];
    if word.len() < 3 {
        return None;
    }
    NAMES
        .iter()
        .position(|name| prefix(word, name))
        .map(|index| index as i8)
}

pub(super) fn zone(word: &str) -> Option<Offset> {
    // Git's table order resolves abbreviated names. RFC 2822 also recognizes UT.
    const NAMES: &[(&str, i8)] = &[
        ("IDLW", -12),
        ("NT", -11),
        ("CAT", -10),
        ("HST", -10),
        ("HDT", -9),
        ("YST", -9),
        ("YDT", -8),
        ("PST", -8),
        ("PDT", -7),
        ("MST", -7),
        ("MDT", -6),
        ("CST", -6),
        ("CDT", -5),
        ("EST", -5),
        ("EDT", -4),
        ("AST", -3),
        ("ADT", -2),
        ("WAT", -1),
        ("GMT", 0),
        ("UTC", 0),
        ("UT", 0),
        ("Z", 0),
        ("WET", 0),
        ("BST", 1),
        ("CET", 1),
        ("MET", 1),
        ("MEWT", 1),
        ("MEST", 2),
        ("CEST", 2),
        ("MESZ", 2),
        ("FWT", 1),
        ("FST", 2),
        ("EET", 2),
        ("EEST", 3),
        ("WAST", 7),
        ("WADT", 8),
        ("CCT", 8),
        ("JST", 9),
        ("EAST", 10),
        ("EADT", 11),
        ("GST", 10),
        ("NZT", 12),
        ("NZST", 12),
        ("NZDT", 13),
        ("IDLE", 12),
    ];
    NAMES.iter().find_map(|(name, hours)| {
        ((word.len() >= 3 || word.len() == name.len()) && prefix(word, name)).then(|| Offset::constant(*hours))
    })
}
pub(super) enum Command {
    Hour(i8),
    Now,
    Yesterday,
    Today,
    Never,
}

pub(super) fn command(word: &str) -> Option<Command> {
    [
        ("midnight", Command::Hour(0)),
        ("noon", Command::Hour(12)),
        ("tea", Command::Hour(17)),
        ("now", Command::Now),
        ("yesterday", Command::Yesterday),
        ("today", Command::Today),
        ("never", Command::Never),
    ]
    .into_iter()
    .find_map(|(name, command)| word.eq_ignore_ascii_case(name).then_some(command))
}

pub(super) fn spelled_number(word: &str) -> Option<i64> {
    const NAMES: [&str; 11] = [
        "zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten",
    ];
    if word.eq_ignore_ascii_case("last") {
        Some(1)
    } else {
        NAMES
            .iter()
            .position(|name| word.eq_ignore_ascii_case(name))
            .map(|n| n as i64)
    }
}

pub(super) enum Unit {
    Seconds(i64),
    Months(i64),
    Weekday(i8),
}

impl Unit {
    pub(super) fn read(word: &str) -> Option<(&str, Self)> {
        if let Some(weekday) = weekday(word) {
            return Some((word, Unit::Weekday(weekday)));
        }
        let singular = word.strip_suffix(['s', 'S']).unwrap_or(word);
        if singular.eq_ignore_ascii_case("month") {
            return Some(("month", Unit::Months(1)));
        }
        if singular.eq_ignore_ascii_case("year") {
            return Some(("year", Unit::Months(12)));
        }
        [
            ("second", 1),
            ("minute", 60),
            ("hour", 3600),
            ("day", 86_400),
            ("week", 7 * 86_400),
        ]
        .into_iter()
        .find_map(|(name, scale)| {
            singular
                .eq_ignore_ascii_case(name)
                .then_some((name, Unit::Seconds(scale)))
        })
    }

    pub(super) fn explicit(&self, after: Input<'_>) -> bool {
        !matches!(self, Unit::Weekday(_)) || after.peek_word().is_some_and(|word| word.eq_ignore_ascii_case("ago"))
    }
}

pub(super) fn check_direction(word: &str, after: Input<'_>) -> Result<()> {
    if word.eq_ignore_ascii_case("from") && after.peek_word().is_some_and(|word| word.eq_ignore_ascii_case("now")) {
        bail!(validation("Future relative dates are unsupported"));
    }
    Ok(())
}

pub(super) fn observe_word(word: &str, pending: &mut bool) -> bool {
    if command(word).is_some() {
        *pending = false;
        true
    } else if meridian(word).is_some() {
        *pending = false;
        false
    } else if spelled_number(word).is_some() {
        *pending = true;
        false
    } else {
        Unit::read(word).is_some() && std::mem::take(pending)
    }
}

fn starts_with_date_word(mut tail: Input<'_>) -> bool {
    let Some(word) = tail.next_word() else { return false };
    weekday(word).is_some()
        || command(word).is_some()
        || spelled_number(word).is_some() && following_unit(tail).is_some()
}

pub(super) fn has_operation(mut tail: Input<'_>) -> bool {
    let mut pending = false;
    while let Ok(Some(part)) = tail.next() {
        match part {
            Part::Word(word) if observe_word(word, &mut pending) => return true,
            Part::Word(_) | Part::Sign => {}
            Part::Calendar(_) => return false,
            Part::Number(_) => return following_unit(tail).is_some(),
            Part::Signed(text) => return signed_count(text, tail).is_some(),
        }
    }
    false
}

pub(super) fn following_unit(mut tail: Input<'_>) -> Option<(Unit, Input<'_>)> {
    loop {
        match tail.next().ok()?? {
            Part::Word(word) => {
                if let Some((_, unit)) = Unit::read(word) {
                    return Some((unit, tail));
                }
                if command(word).is_some() || meridian(word).is_some() {
                    return None;
                }
            }
            Part::Sign => {}
            _ => return None,
        }
    }
}

pub(super) fn clock_count(mut tail: Input<'_>, weekday_is_label: bool) -> bool {
    let Some((_, unit)) = tail.next_word().and_then(Unit::read) else {
        return false;
    };
    !weekday_is_label || unit.explicit(tail)
}

pub(super) fn signed_count<'a>(signed: &'a str, tail: Input<'_>) -> Option<&'a str> {
    let digits = if signed.starts_with('-') {
        signed.trim_start_matches('-')
    } else {
        signed.strip_prefix('+')?
    }
    .trim_start();
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (unit, after) = following_unit(tail)?;
    (!matches!(digits.len(), 2 | 4 | 6) || unit.explicit(after)).then_some(digits)
}
