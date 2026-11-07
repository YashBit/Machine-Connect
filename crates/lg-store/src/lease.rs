//! Leases: which worker holds a row, and until when (BUILD_README §4, §5 rule 8).
//!
//! A worker never sends a timestamp. It says who it is and how long it needs, and the
//! database adds that to its own clock, so leases, expiries and retry times all run on
//! one clock however far the workers' clocks drift. Durations cross the database as
//! whole milliseconds, converted in exactly one place: `millis`.
//!
//! Jobs ([`crate::jobs`]) and submissions ([`crate::submissions`]) are leased.

use std::time::Duration;

/// Who holds a row, and for how long from now by the database's clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lease<'a> {
    /// The holder: a worker's name, 1 to 128 bytes (the schema's CHECK).
    pub owner: &'a str,
    /// How long the lease lasts.
    pub ttl: Duration,
}

/// A duration as whole milliseconds, for `now() + $n::bigint * interval '1 millisecond'`.
/// A duration too long for an `i64` of milliseconds (about 292 million years) becomes
/// the largest one, which the database refuses as out of range: an error, never a
/// shorter wait than asked.
pub(crate) fn millis(duration: Duration) -> i64 {
    i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
}
