//! Resolve incomplete dates and apply relative operations to the reference time.
//! A number stays pending until a unit uses it as a count or the calendar needs it.

use gix_error::{OptionExt, Result, ResultExt, bail, message, validation};
use jiff::{
    SignedDuration, Span, Timestamp, ZonedDateTime, civil,
    tz::{Offset, TimeZone},
};

use super::{
    explicit_clock_offset,
    scan::{self, AfterClock, Calendar, Clock, Command, Input, Part, Unit},
};
use crate::Time;

pub(super) fn parse(input: &str, now: ZonedDateTime, offset: Option<Offset>, comments: bool) -> Result<Option<Time>> {
    let mut cursor = if comments {
        Input::with_comments(input)
    } else {
        Input::relative(input)
    };
    let mut date = Approximate {
        calendar: Calendar::default(),
        clock: Clock::Local(now.time()),
        value: now,
        fixed_zone: offset.map(Offset::to_time_zone),
        pending: None,
        previous_day: false,
        explicit_day: false,
        explicit_clock: false,
        binds_meridian: false,
        numeric_calendar: false,
        annotated: !comments && input.contains(['(', ')']),
        iso_clock: false,
        touched: false,
    };
    while let Some(part) = cursor.next()? {
        match part {
            Part::Word(word) => date.word(word, &mut cursor)?,
            Part::Number(digits) => date.number(digits, &mut cursor)?,
            Part::Calendar(fields) => {
                date.use_pending_date_field()?;
                date.set_calendar(fields);
                date.touched = true;
            }
            Part::Signed(value) => {
                if let Some(count) = scan::signed_count(value, cursor) {
                    date.number(count, &mut cursor)?;
                } else {
                    scan::offset(value)?;
                }
            }
            Part::Sign => {}
        }
    }
    if !date.touched {
        return Ok(None);
    }
    date.use_pending_date_field()?;
    let (timestamp, offset) = date.resolve(date.datetime(true)?)?;
    Ok(Some(Time::new(timestamp.as_second(), offset.seconds())))
}

struct Approximate {
    calendar: Calendar,
    clock: Clock,
    // Keep the resolved instant as well as the fields so a fold keeps its chosen offset.
    value: ZonedDateTime,
    fixed_zone: Option<TimeZone>,
    pending: Option<i64>,
    previous_day: bool,
    explicit_day: bool,
    explicit_clock: bool,
    binds_meridian: bool,
    numeric_calendar: bool,
    annotated: bool,
    iso_clock: bool,
    touched: bool,
}

impl Approximate {
    fn number(&mut self, digits: &str, tail: &mut Input<'_>) -> Result<()> {
        self.touched = true;
        self.use_pending_date_field()?;
        let complete = self.calendar.complete();
        let reduced = self.numeric_calendar && complete && !self.explicit_clock;

        let iso_date = tail.rest.starts_with('-');
        let (calendar, iso_date) = if !self.iso_clock
            && let Some(fields) = self.calendar.read(digits, tail, reduced)?
        {
            (fields, iso_date)
        } else {
            let unit = scan::following_unit(*tail);
            if (tail.rest.starts_with(':') || self.iso_clock || complete && unit.is_none())
                && let Some((clock, suffix)) =
                    scan::clock(digits, tail, self.iso_clock || reduced, complete && self.explicit_day)?
            {
                self.assign_clock(clock);
                self.iso_clock = false;
                if let AfterClock::Count(count) = suffix {
                    self.pending = Some(
                        count
                            .parse::<i64>()
                            .or_raise(|| validation("Relative clock count is out of range"))?,
                    );
                }
                return Ok(());
            }
            if self.iso_clock {
                bail!(validation("Invalid ISO clock after T"));
            }
            if digits.len() != 8 || tail.rest.trim().is_empty() || unit.is_some() {
                self.pending = Some(
                    digits
                        .parse::<i64>()
                        .or_raise(|| validation("Date number is out of range"))?,
                );
                return Ok(());
            }
            (Calendar::compact(digits)?, true)
        };
        if self.annotated {
            bail!(validation("Unsupported annotation on numeric date"));
        }
        self.set_calendar(calendar);
        self.numeric_calendar = true;
        if let Clock::Local(time) = self.clock {
            self.clock = Clock::Local(scan::whole_second(time));
        }
        self.iso_clock = scan::after_calendar(tail, iso_date)?;
        Ok(())
    }

    fn word(&mut self, word: &str, tail: &mut Input<'_>) -> Result<()> {
        scan::check_direction(word, *tail)?;
        tail.relative_clock_separator();
        if let Some(month) = scan::month(word) {
            self.calendar.month = Some(month);
            if !self.explicit_day {
                self.calendar.day = None;
                self.previous_day = false;
            }
        } else if let Some(afternoon) = scan::meridian(word) {
            if let Some(hour) = self.pending.take() {
                if !(1..=12).contains(&hour) {
                    bail!(validation("AM/PM hours must lie in 1..=12"));
                }
                self.assign_clock(Clock::Local(civil::Time::constant(hour as i8, 0, 0, 0)));
            } else if self.binds_meridian {
                self.clock.check_meridian()?;
            }
            self.clock = self.clock.meridian(afternoon);
            self.explicit_clock = true;
            self.binds_meridian = false;
        } else if let Some(action) = scan::command(word) {
            self.binds_meridian = false;
            self.command(action)?;
        } else if let Some(count) = scan::spelled_number(word) {
            self.pending.get_or_insert(count);
        } else if let Some((name, unit)) = Unit::read(word) {
            let Some(count) = self.pending.take() else {
                return Ok(());
            };
            self.binds_meridian = false;
            if count != 0 {
                self.previous_day = false;
                self.subtract(name, unit, count)?;
            }
        } else if word.eq_ignore_ascii_case("t") {
            bail!(validation("T requires a complete ISO calendar date"));
        } else {
            return Ok(());
        }
        self.touched = true;
        Ok(())
    }

    fn command(&mut self, action: Command) -> Result<()> {
        match action {
            Command::Hour(hour) => {
                self.use_pending_date_field()?;
                if self.calendar.day.is_none() && self.clock.time().hour() < hour {
                    self.previous_day = true;
                }
                self.clock = Clock::Local(civil::Time::constant(hour, 0, 0, 0));
                self.explicit_clock = true;
            }
            Command::Now | Command::Yesterday | Command::Today => {
                self.pending = None;
                if matches!(action, Command::Today) {
                    self.previous_day = false;
                    if !self.explicit_clock {
                        self.clock = Clock::Local(civil::Time::MIN);
                    }
                }
                let days = if matches!(action, Command::Yesterday) {
                    86_400
                } else {
                    0
                };
                self.subtract_elapsed(days)?;
            }
            Command::Never => {
                self.pending = None;
                self.explicit_clock = false;
                self.install(Timestamp::UNIX_EPOCH, None);
            }
        }
        Ok(())
    }

    fn use_pending_date_field(&mut self) -> Result<()> {
        let Some(number) = self.pending.take() else {
            return Ok(());
        };
        if self.calendar.day.is_none() && (1..=31).contains(&number) {
            self.calendar.day = Some(number as i8);
            self.explicit_day = true;
            self.previous_day = false;
        } else if self.calendar.month.is_none() && (1..=12).contains(&number) {
            self.calendar.month = Some(number as i8);
        } else if self.calendar.year.is_none() {
            self.calendar.year = Some(match number {
                100..=9999 => number as i16,
                70..=99 => number as i16 + 1900,
                1..=69 => number as i16 + 2000,
                0 if self.calendar.day.is_some() && self.calendar.month.is_some() => 2000,
                _ => bail!(validation("Number is not a supported calendar year")),
            });
        } else {
            bail!(validation("Unused number after complete calendar fields"));
        }
        Ok(())
    }

    fn assign_clock(&mut self, clock: Clock) {
        self.clock = clock;
        self.explicit_clock = true;
        self.binds_meridian = true;
        self.previous_day = false;
    }

    fn set_calendar(&mut self, fields: Calendar) {
        self.calendar.fill(fields);
        self.previous_day = false;
        self.explicit_day = true;
    }

    fn time_zone(&self) -> &TimeZone {
        self.fixed_zone.as_ref().unwrap_or_else(|| self.value.time_zone())
    }

    fn install(&mut self, timestamp: Timestamp, local: Option<civil::DateTime>) {
        let value = timestamp.to_zoned_datetime(self.time_zone().clone());
        let local = local.unwrap_or_else(|| value.datetime());
        self.calendar = Calendar {
            year: Some(local.year()),
            month: Some(local.month()),
            day: Some(local.day()),
        };
        self.clock = Clock::Local(local.time());
        self.value = value;
        self.explicit_day = false;
        self.previous_day = false;
    }

    fn datetime(&self, use_previous_day: bool) -> Result<civil::DateTime> {
        let month = self.calendar.month.unwrap_or(self.value.month());
        let year = self
            .calendar
            .year
            .unwrap_or(self.value.year() - i16::from(month > self.value.month()));
        let start = civil::Date::new(year, month, 1).or_error()?;
        let day = self.calendar.day.unwrap_or(self.value.day().min(start.days_in_month()));
        let date = start
            .with()
            .day(day)
            .build()
            .or_raise(|| message!("Invalid calendar date: {year}-{month:02}-{day:02}").validation())?;
        let date = if self.previous_day && use_previous_day {
            date.yesterday().or_error()?
        } else {
            date
        };
        self.clock.on(date)
    }

    fn resolve(&self, datetime: civil::DateTime) -> Result<(Timestamp, Offset)> {
        let zone = self.time_zone();
        if !self.explicit_day && datetime == self.value.datetime() && zone == self.value.time_zone() {
            return Ok((self.value.timestamp(), self.value.offset()));
        }
        if self.explicit_clock {
            let offset = explicit_clock_offset(datetime, zone);
            return Ok((offset.to_timestamp(datetime).or_error()?, offset));
        }
        let timestamp = zone.to_ambiguous_timestamp(datetime).compatible().or_error()?;
        Ok((timestamp, zone.to_offset(timestamp)))
    }

    fn subtract_elapsed(&mut self, seconds: i64) -> Result<()> {
        let local = self.datetime(seconds == 0)?;
        let (timestamp, _) = self.resolve(local)?;
        let timestamp = timestamp
            .checked_sub(SignedDuration::from_secs(seconds))
            .or_raise(|| validation("Relative date is out of range"))?;
        self.install(timestamp, (seconds == 0 && self.explicit_clock).then_some(local));
        Ok(())
    }

    fn subtract(&mut self, word: &str, unit: Unit, count: i64) -> Result<()> {
        let range = || message!("Couldn't parse span from '{word} {count}'").validation();
        if let Unit::Seconds(factor) = unit {
            return self
                .subtract_elapsed(count.checked_mul(factor).ok_or_raise(range)?)
                .or_raise(range);
        }
        // Apply calendar spans to the civil fields before resolving the timezone.
        let local = self.datetime(true)?;
        let span = match unit {
            Unit::Months(factor) => Span::new().try_months(count.checked_mul(factor).ok_or_raise(range)?),
            Unit::Weekday(weekday) => {
                let day = i64::from(local.date().weekday().to_sunday_zero_offset());
                let distance = (day - i64::from(weekday) - 1).rem_euclid(7) + 1;
                let days = (count - 1)
                    .checked_mul(7)
                    .and_then(|weeks| weeks.checked_add(distance))
                    .ok_or_raise(range)?;
                Span::new().try_days(days)
            }
            Unit::Seconds(_) => unreachable!("fixed durations are handled above"),
        }
        .or_raise(range)?;
        let local = local.checked_sub(span).or_raise(range)?;
        let (timestamp, _) = self.resolve(local).or_raise(range)?;
        self.install(timestamp, self.explicit_clock.then_some(local));
        Ok(())
    }
}
