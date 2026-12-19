//! Moments, as ISO 8601 in UTC and whole seconds.

use std::fmt;

use pacer_domain::{Day, UtcMs, Zone};
use serde::{Serialize, Serializer};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Moment(pub UtcMs);

impl fmt::Display for Moment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let day: Day = Zone::utc().day_of(self.0);
        let second = self.0.0.div_euclid(1000).rem_euclid(24 * 60 * 60);
        let (hour, minute) = (second / 3600, second / 60 % 60);
        write!(f, "{day}T{hour:02}:{minute:02}:{:02}Z", second % 60)
    }
}

impl Serialize for Moment {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

/// Whole seconds from one moment to another, and 0 when it is over.
pub fn seconds_between(from: UtcMs, to: UtcMs) -> i64 {
    (to.0.saturating_sub(from.0) / 1000).max(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moments_have_no_fractions_and_waits_are_never_negative() {
        let at = |ms| Moment(UtcMs(ms)).to_string();
        assert_eq!(at(0), "1970-01-01T00:00:00Z");
        assert_eq!(at(1_772_737_199_999), "2026-03-05T18:59:59Z");
        assert_eq!(at(-1), "1969-12-31T23:59:59Z");
        assert_eq!(seconds_between(UtcMs(1000), UtcMs(3999)), 2);
        assert_eq!(seconds_between(UtcMs(3999), UtcMs(1000)), 0);
    }
}
