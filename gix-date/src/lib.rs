//! Parse Git-style date expressions and represent timestamps with an offset.
//!
//! ## How dates are resolved
//!
//! [`parse()`] reads user input. It recognizes epoch timestamps and RFC 2822 dates first.
//! The absolute scan then collects calendar, clock, and offset fields. A complete date with
//! a clock and offset identifies an instant independently of the reference time. A short
//! numeric date such as `2024-02-29` fills its clock from the supplied reference or uses
//! midnight UTC if there is no reference.
//!
//! If the absolute scan defers, the relative scan needs a supplied reference. It reads
//! incomplete dates and applies operations such as `1 month ago` and `last Thursday at noon`
//! in input order. Both scans share the field readers. Jiff supplies civil time, durations,
//! offsets, and timezone data.
//!
//! [`parse_header()`] reads stored commit and tag signatures. It reads the timestamp and the
//! first offset field, with a zero offset as the default for historical malformed signatures.
//!
//! ## Calendar and compatibility rules
//!
//! A civil date with a missing offset uses the reference timezone at the target date, or
//! UTC without a reference. Explicit civil offsets can include seconds. Invalid calendar
//! fields, clocks, and offsets produce errors to avoid silently returning another instant.
//! A malformed raw timestamp also keeps its error when a reference is supplied.
//!
//! Days through weeks in relative counts are elapsed durations. Months and years clamp
//! the day to the target month. Weekday operations use the current local calendar and
//! preserve the clock across DST. See [`parse()`] for the syntax and gap and fold rules.
//!
//! Git's `date.c` and `t0006-date.sh` are the reference for familiar date expressions.
//! The Git baseline records observed outputs and explains intentional differences.
//! The Rust integration tests assert the public results, including both the timestamp
//! and offset for the key calendar and timezone rules.
//!
//! ## Examples
//!
//! ```
//! # fn main() -> gix_error::TestResult {
//! use gix_date::{
//!     parse,
//!     parse_header,
//!     time::{format, Format},
//! };
//!
//! let time = parse("Thu, 18 Aug 2022 12:45:06 +0800", None)?;
//! assert_eq!(time.offset, 8 * 60 * 60);
//! assert_eq!(time.format(Format::Raw)?, "1660797906 +0800");
//! assert_eq!(time.format(Format::Custom(format::ISO8601))?, "2022-08-18 12:45:06 +0800");
//!
//! let from_header = parse_header("1660797906 +0800").expect("a valid raw Git timestamp");
//! assert_eq!(from_header, time);
//!
//! let now = "2024-03-31T10:00:00[America/New_York]".parse()?;
//! let month_ago = parse("1 month ago", Some(now))?;
//! assert_eq!(
//!     month_ago.format(Format::Custom(format::ISO8601))?,
//!     "2024-02-29 10:00:00 -0500"
//! );
//! # Ok(())
//! # }
//! ```
//! ## Feature Flags
#![cfg_attr(
    all(doc, feature = "document-features"),
    doc = ::document_features::document_features!()
)]
#![cfg_attr(all(doc, feature = "document-features"), feature(doc_cfg))]
#![deny(missing_docs, unsafe_code)]
///
pub mod time;

///
pub mod parse;
pub use jiff::ZonedDateTime;
pub use parse::function::{parse, parse_expiry, parse_header};

/// A timestamp with timezone.
#[derive(Default, PartialEq, Eq, Debug, Hash, Ord, PartialOrd, Clone, Copy)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Time {
    /// The seconds that have passed since UNIX epoch. This makes it UTC, or `<seconds>+0000`.
    pub seconds: SecondsSinceUnixEpoch,
    /// The offset from UTC in seconds, negative to the west of UTC.
    pub offset: OffsetInSeconds,
}

/// The number of seconds since the Unix epoch. Negative values represent earlier times.
pub type SecondsSinceUnixEpoch = i64;
/// time offset in seconds.
pub type OffsetInSeconds = i32;
