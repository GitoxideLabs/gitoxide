//! Collect calendar, clock, and offset fields in input order, then resolve the
//! resulting absolute date. Ambiguous fields can stay pending until the scan ends.

use std::ops::ControlFlow::{self, Break, Continue};

use gix_error::{Result, ResultExt, bail, validation};
use jiff::{
    ZonedDateTime,
    civil::{Date, Time as CivilTime},
    fmt::rfc2822::DateTimeParser,
    tz::{Offset, TimeZone},
};

use super::{
    explicit_clock_offset,
    scan::{self, AfterClock, Calendar, Clock, Input, Part, Unit},
};
use crate::Time;

pub(super) enum Outcome {
    Absolute(Time),
    Relative { offset: Option<Offset>, comments: bool },
}

pub(super) fn parse(input: &str, now: Option<&ZonedDateTime>) -> Result<Outcome> {
    let mut cursor = Input::with_comments(input);
    let mut date = Scan::default();
    while let Some(part) = cursor.next()? {
        let flow = match part {
            Part::Word(word) => date.match_word(word, &mut cursor)?,
            Part::Number(digits) => date.match_number(digits, &mut cursor)?,
            Part::Calendar(fields) => {
                date.calendar.fill(fields);
                date.named_month = true;
                date.pending_count = false;
                Continue(())
            }
            Part::Signed(text) => {
                date.match_timezone(text, cursor)?;
                Continue(())
            }
            Part::Sign => {
                let mut tail = cursor;
                date.dangling_sign |= date.clock.is_some()
                    || date.epoch.is_some()
                    || (date.calendar.month.is_some() && date.calendar.day.is_some() && tail.next()?.is_none());
                Continue(())
            }
        };
        if flow.is_break() && !date.relative_suffix {
            return Ok(date.defer(None));
        }
    }
    date.finish(input, now)
}

#[derive(Default, PartialEq, Eq)]
enum CalendarSyntax {
    #[default]
    Separate,
    Delimited,
    Compact,
}

struct ClockField {
    value: Clock,
    shorthand: Shorthand,
    month_without_day: bool,
    accepts_meridian: bool,
}

enum Shorthand {
    None,
    ClockOrZone(Offset, usize),
}

enum SignedZone<'a> {
    Offset(Offset),
    CountOrOffset(&'a str),
}

#[derive(Default)]
struct Scan<'a> {
    calendar: Calendar,
    syntax: CalendarSyntax,
    named_month: bool,
    clock: Option<ClockField>,
    epoch: Option<i64>,
    signed: Option<SignedZone<'a>>,
    // For a named or unsigned zone, the first applicable field wins.
    weak_zone: Option<(Offset, usize)>,
    year_or_zone: Option<(i16, usize)>,
    year_without_day: Option<i16>,
    iso_clock: bool,
    dangling_sign: bool,
    relative_word: bool,
    pending_count: bool,
    standalone_meridian: bool,
    relative_suffix: bool,
}

impl<'a> Scan<'a> {
    fn match_word(&mut self, word: &str, tail: &mut Input<'a>) -> Result<ControlFlow<()>> {
        scan::check_direction(word, *tail)?;
        if scan::observe_word(word, &mut self.pending_count) {
            self.note_relative_operation();
        }
        if self.relative_suffix {
            tail.relative_clock_separator();
        } else if self.relative_word
            && !(self.calendar.complete() && self.clock.is_some())
            && tail.relative_clock_separator()
        {
            return Ok(Break(()));
        }
        if let Some(month) = scan::month(word) {
            self.calendar.month = Some(month);
            self.named_month = true;
        } else if scan::weekday(word).is_some() {
            // In the absolute scan a weekday is descriptive.
        } else if let Some(zone) = scan::zone(word) {
            self.offer_zone(zone, tail.rest.len());
        } else if let Some(pm) = scan::meridian(word) {
            if let Some(clock) = self.clock.as_mut().filter(|clock| clock.accepts_meridian) {
                clock.value.check_meridian()?;
                clock.value = clock.value.meridian(pm);
                clock.accepts_meridian = false;
                if matches!(clock.shorthand, Shorthand::ClockOrZone(..)) {
                    clock.shorthand = Shorthand::None;
                }
            } else {
                self.standalone_meridian = true;
            }
        } else if word.eq_ignore_ascii_case("t") {
            bail!(validation("T requires a complete ISO calendar date"));
        }
        Ok(Continue(()))
    }

    fn note_relative_operation(&mut self) {
        self.relative_word = true;
        if let Some(clock) = &mut self.clock {
            clock.accepts_meridian = false;
        }
    }

    fn offer_zone(&mut self, zone: Offset, remaining: usize) {
        if self.weak_zone.is_none_or(|(_, earlier)| remaining >= earlier) {
            self.weak_zone = Some((zone, remaining));
        }
    }

    fn match_timezone(&mut self, text: &'a str, tail: Input<'a>) -> Result<()> {
        self.pending_count = false;
        if self.epoch.is_none()
            && (self.relative_suffix || !(self.calendar.complete() && self.clock.is_some()))
            && scan::signed_count(text, tail).is_some()
        {
            if !self.relative_suffix {
                self.signed = Some(SignedZone::CountOrOffset(text));
            }
            self.note_relative_operation();
        } else {
            self.signed = Some(SignedZone::Offset(scan::offset(text)?));
        }
        Ok(())
    }

    fn match_number(&mut self, digits: &str, tail: &mut Input<'a>) -> Result<ControlFlow<()>> {
        self.pending_count = false;
        let complete = self.calendar.complete();
        let complete_clock = complete && self.clock.is_some();
        let reduced = self.syntax != CalendarSyntax::Separate && complete && self.clock.is_none();
        let iso_date = tail.rest.starts_with('-');
        if !self.iso_clock
            && let Some(calendar) = self.calendar.read(digits, tail, reduced)?
        {
            self.calendar.fill(calendar);
            self.syntax = CalendarSyntax::Delimited;
            self.iso_clock = scan::after_calendar(tail, iso_date)?;
            return Ok(Continue(()));
        }

        let colon_clock = tail.rest.starts_with(':');
        let unit = if self.iso_clock || colon_clock {
            None
        } else {
            scan::following_unit(*tail)
        };
        let weekday = matches!(unit, Some((Unit::Weekday(_), _)));
        // A count followed by an operation is stronger evidence than a numeric guess.
        let duration = unit.is_some_and(|(unit, mut after)| {
            unit.explicit(after)
                || complete_clock && digits.len() <= 3
                || reduced && (scan::has_operation(after) || digits.len() == 2 && matches!(after.next(), Ok(None)))
        });
        let long_weekday_count = weekday && digits.len() > 4;
        if duration || (long_weekday_count && !matches!(digits.len(), 6 | 8)) {
            self.note_relative_operation();
            return Ok(Continue(()));
        }

        let remaining = tail.rest.len();
        let grouped = Input::relative(tail.rest);
        let relative_count = || long_weekday_count || scan::following_unit(grouped).is_some();
        let hour_with_meridian = self.clock.is_none()
            && digits.len() <= 2
            && !colon_clock
            && tail.peek_word().and_then(scan::meridian).is_some();
        let short_clock_or_zone = reduced
            && !self.iso_clock
            && digits.len() == 4
            && digits <= "1400"
            && !tail.rest.starts_with([':', '.', '+', '-']);
        match scan::clock(digits, tail, self.iso_clock || reduced || hour_with_meridian, true) {
            Ok(Some((clock, suffix))) => {
                // A relative suffix changes evaluation. The rest can still provide a zone.
                self.relative_suffix |= !matches!(suffix, AfterClock::None);
                if let Some(ClockField {
                    shorthand: Shorthand::ClockOrZone(zone, at),
                    ..
                }) = self.clock.take()
                {
                    self.offer_zone(zone, at);
                }
                let shorthand = if short_clock_or_zone {
                    Shorthand::ClockOrZone(scan::unsigned_zone(digits.parse::<i16>().or_error()?)?, remaining)
                } else {
                    Shorthand::None
                };
                self.clock = Some(ClockField {
                    value: clock,
                    shorthand,
                    month_without_day: self.syntax == CalendarSyntax::Separate
                        && self.calendar.month.is_some()
                        && self.calendar.day.is_none(),
                    accepts_meridian: true,
                });
                self.iso_clock = false;
                return Ok(Continue(()));
            }
            Err(_) if !self.iso_clock && !colon_clock && digits.len() == 6 && relative_count() => return Ok(Break(())),
            Err(err) => return Err(err),
            Ok(None) if self.iso_clock => bail!(validation("Invalid ISO clock after T")),
            Ok(None) => {}
        }

        let number = digits
            .parse::<i64>()
            .or_raise(|| validation("Date number is out of range"))?;
        match digits.len() {
            _ if number >= 100_000_000
                && self.calendar.year.is_none()
                && self.calendar.month.is_none()
                && self.calendar.day.is_none()
                && self.clock.is_none() =>
            {
                if relative_count() {
                    self.note_relative_operation();
                } else {
                    self.epoch = Some(number);
                }
            }
            8 => match Calendar::compact(digits) {
                Ok(calendar) => {
                    self.calendar = calendar;
                    self.syntax = CalendarSyntax::Compact;
                    self.iso_clock = scan::after_calendar(tail, true)?;
                }
                Err(_) if relative_count() => return Ok(Break(())),
                Err(err) => return Err(err),
            },
            4 => {
                let number = number as i16;
                if number <= 1400 {
                    if self.epoch.is_some() || self.calendar.year.is_some() || self.year_or_zone.is_some() {
                        self.offer_zone(scan::unsigned_zone(number)?, remaining);
                    } else {
                        self.year_or_zone = Some((number, remaining));
                    }
                } else if self.calendar.year.replace(number).is_some() {
                    return Ok(Break(()));
                }
            }
            1 | 2 if self.small_number(digits, number, *tail) => {}
            _ => return Ok(Break(())),
        }
        Ok(Continue(()))
    }

    fn small_number(&mut self, digits: &str, number: i64, tail: Input<'_>) -> bool {
        let month_first = self.clock.as_ref().is_some_and(|clock| clock.month_without_day);
        if self.calendar.day.is_none() && (1..=31).contains(&number) {
            self.calendar.day = Some(number as i8);
            if month_first && digits.len() == 2 && tail.after_ordinal().is_none() {
                self.year_without_day = scan::year(digits);
            }
        } else if digits.len() == 2
            && self.calendar.year.is_none()
            && (self.calendar.day.is_some() || number >= 70 || month_first)
            && tail.after_ordinal().is_none()
        {
            self.calendar.year = scan::year(digits);
        } else if self.calendar.month.is_none() && (1..=12).contains(&number) {
            self.calendar.month = Some(number as i8);
        } else {
            return false;
        }
        true
    }

    fn defer(&self, offset: Option<Offset>) -> Outcome {
        let comments = self.syntax == CalendarSyntax::Separate
            && self.named_month
            && (self.calendar.day.is_some() || self.calendar.year.is_some() && self.clock.is_some());
        Outcome::Relative { offset, comments }
    }

    fn finish(mut self, input: &str, now: Option<&ZonedDateTime>) -> Result<Outcome> {
        let relative = self.relative_suffix || self.standalone_meridian;
        if let Some((candidate, at)) = self.year_or_zone {
            if self.calendar.year.is_none() && self.epoch.is_none() {
                self.calendar.year = Some(candidate);
            } else if self.signed.is_none() && self.weak_zone.is_none_or(|(_, first)| at >= first) {
                self.offer_zone(scan::unsigned_zone(candidate)?, at);
            }
        }
        if self.calendar.year.is_none()
            && self.syntax == CalendarSyntax::Separate
            && let Some(year) = self.year_without_day
        {
            self.calendar.year = Some(year);
            self.calendar.day = None;
        }
        let fields = self.calendar.year.zip(self.calendar.month);
        if self.dangling_sign && (fields.is_some() || self.epoch.is_some()) {
            bail!(validation("Missing digits in timezone offset"));
        }
        let explicit = self.epoch.is_some() || fields.is_some() && self.clock.is_some();
        let offset = match self.signed {
            Some(SignedZone::Offset(offset)) => Some(offset),
            Some(SignedZone::CountOrOffset(text)) if explicit && !relative => Some(scan::offset(text)?),
            _ => self.weak_zone.map(|(offset, _)| offset),
        };
        if relative {
            return Ok(self.defer(offset.filter(|_| self.calendar.complete() && self.clock.is_some())));
        }
        if let Some(seconds) = self.epoch {
            return Ok(Outcome::Absolute(Time::new(
                seconds,
                offset.unwrap_or(Offset::UTC).seconds(),
            )));
        }
        let Some((year, month)) = fields else {
            return Ok(self.defer(None));
        };
        if self.clock.is_none() && (self.relative_word || self.syntax != CalendarSyntax::Delimited) {
            return Ok(self.defer(None));
        }
        if self.syntax != CalendarSyntax::Separate && input.contains(['(', ')']) {
            bail!(validation("Unsupported annotation on numeric date"));
        }
        let date =
            Date::new(year, month, self.calendar.day.unwrap_or(1)).or_raise(|| validation("Invalid calendar date"))?;
        let utc = TimeZone::UTC;
        let zone = now.map_or(&utc, ZonedDateTime::time_zone);
        if let Some(clock) = self.clock {
            let date = clock.value.on(date)?;
            let offset = offset.unwrap_or_else(|| explicit_clock_offset(date, zone));
            let timestamp = offset.to_timestamp(date).or_error()?;
            Ok(Outcome::Absolute(Time::new(timestamp.as_second(), offset.seconds())))
        } else {
            let clock = now.map_or(CivilTime::MIN, ZonedDateTime::time);
            let date = date.to_datetime(scan::whole_second(clock));
            let zoned = if let Some(offset) = offset {
                date.to_zoned_datetime(offset.to_time_zone())
            } else {
                date.to_zoned_datetime(zone.clone())
            }
            .or_error()?;
            Ok(Outcome::Absolute(Time::new(
                zoned.timestamp().as_second(),
                zoned.offset().seconds(),
            )))
        }
    }
}

/// Preserve the mail-date year convention and folded fields accepted by the public parser.
pub(super) fn rfc2822(input: &str) -> Result<Option<Time>> {
    let Ok(input) = scan::without_comments(input) else {
        return Ok(None);
    };
    let fields = input.trim_ascii_end();
    let mut date = fields.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    let zone = &fields[date.len()..];
    if zone.is_empty() {
        let Some(sign) = fields.rfind(['+', '-']) else {
            return Ok(None);
        };
        let offset = &fields[sign + 1..];
        if offset.len() != 4 || !offset.bytes().all(|b| b.is_ascii_digit()) {
            return Ok(None);
        }
        date = &fields[..sign];
    } else if scan::meridian(zone).is_some() {
        return Ok(None);
    }
    // Commit to the RFC year convention before letting Jiff validate the fields.
    let Some(second) = rfc2822_second_field(date) else {
        return Ok(None);
    };
    let clock_end = date.trim_ascii_end();
    if zone.is_empty() && date == clock_end {
        bail!(validation(
            "Separate the RFC 2822 clock and numeric offset with whitespace"
        ));
    }
    if second == "60" {
        bail!(validation("Leap seconds are unsupported"));
    }
    let normalized = scan::zone(zone).map(|offset| format!("{clock_end} {:+03}00", offset.seconds() / 3600));
    let zoned = DateTimeParser::new()
        .relaxed_weekday(true)
        .parse_zoned_datetime(normalized.as_deref().unwrap_or(fields))
        .or_error()?;
    Ok(Some(Time::new(zoned.timestamp().as_second(), zoned.offset().seconds())))
}

fn rfc2822_second_field(mut date: &str) -> Option<&str> {
    if let Some((weekday, rest)) = date.split_once(',') {
        let weekday = weekday.trim_ascii();
        if weekday.len() != 3 || scan::weekday(weekday).is_none() {
            return None;
        }
        date = rest;
    }
    let mut fields = [""; 3];
    for field in &mut fields {
        let (word, rest) = date.trim_ascii_start().split_once(|c: char| c.is_ascii_whitespace())?;
        *field = word;
        date = rest;
    }
    let [day, month, year] = fields;
    let digits = |field: &str| field.bytes().all(|b| b.is_ascii_digit());
    if !(1..=2).contains(&day.len())
        || !digits(day)
        || month.len() != 3
        || scan::month(month).is_none()
        || !(2..=4).contains(&year.len())
        || !digits(year)
    {
        return None;
    }
    let mut clock = date.split(':').map(str::trim_ascii);
    let (hour, minute, second) = (clock.next()?, clock.next()?, clock.next().unwrap_or("00"));
    (clock.next().is_none()
        && [hour, minute, second]
            .into_iter()
            .all(|field| field.len() == 2 && digits(field)))
    .then_some(second)
}
