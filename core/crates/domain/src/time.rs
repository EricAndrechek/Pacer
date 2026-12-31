//! UTC milliseconds, the 15-minute slots totals are kept in, and local days.
//!
//! Every time-zone offset in use is a multiple of 15 minutes (India is +5:30,
//! Nepal +5:45), so totals per UTC quarter hour add up to exact local days for
//! any zone, chosen when the question is asked. Totals per UTC hour do not.

use std::fmt;

use serde::{Deserialize, Serialize};

const MINUTE_MS: i64 = 60_000;
const DAY_MS: i64 = 24 * 60 * MINUTE_MS;
pub const SLOT_MS: i64 = 15 * MINUTE_MS;

/// Milliseconds since 1970-01-01 00:00 UTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct UtcMs(pub i64);

impl UtcMs {
    /// The first moment a fact may not claim: year 10000. It keeps arithmetic on
    /// times from outside far from overflow.
    pub(crate) const END: Self = Self(253_402_300_800_000);

    /// To tell moments of a server by, which gives the same one a little differently each
    /// time.
    #[must_use]
    pub fn nearest_minute(self) -> Self {
        const MINUTE_MS: i64 = 60_000;
        let minutes = self.0.saturating_add(MINUTE_MS / 2).div_euclid(MINUTE_MS);
        Self(minutes.saturating_mul(MINUTE_MS))
    }

    pub fn slot(self) -> Slot {
        Slot(self.0.div_euclid(SLOT_MS))
    }
}

/// A quarter hour of UTC, counted from 1970.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Slot(pub i64);

impl Slot {
    pub fn start(self) -> UtcMs {
        UtcMs(self.0.saturating_mul(SLOT_MS))
    }
}

/// Slots from `from` up to but not including `to`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlotSpan {
    pub from: Slot,
    pub to: Slot,
}

impl SlotSpan {
    pub fn contains(self, slot: Slot) -> bool {
        self.from <= slot && slot < self.to
    }
}

/// A calendar day: days since 1970-01-01. Displays as `2026-12-18`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Day(pub i64);

/// A calendar month. Displays as `2026-12`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Month {
    pub year: i64,
    pub month: u8,
}

impl Day {
    /// Year, month and day of month (Howard Hinnant's `civil_from_days`).
    fn civil(self) -> (i64, i64, i64) {
        let z = self.0 + 719_468;
        let era = z.div_euclid(146_097);
        let day_of_era = z.rem_euclid(146_097);
        let year_of_era =
            (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
        let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
        let shifted = (5 * day_of_year + 2) / 153;
        let day = day_of_year - (153 * shifted + 2) / 5 + 1;
        let month = if shifted < 10 {
            shifted + 3
        } else {
            shifted - 9
        };
        (year_of_era + era * 400 + i64::from(month <= 2), month, day)
    }

    /// `2026-12-18`, and no other way to write it. Counted by Howard Hinnant's
    /// `days_from_civil`.
    pub fn read(text: &str) -> Option<Self> {
        let mut parts = text.split('-').map(|part| part.parse::<i64>().ok());
        let (year, month, day) = (parts.next()??, parts.next()??, parts.next()??);
        if !(1970..=9999).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day)
        {
            return None;
        }
        let day = Self::from_civil(year, month, day);
        // Written back it must be the same text, which refuses the 31st of February and
        // every other spelling at once.
        (day.to_string() == text).then_some(day)
    }

    /// Of a year, a month from 1 and a day of it from 1: Howard Hinnant's `days_from_civil`.
    fn from_civil(year: i64, month: i64, day: i64) -> Self {
        let year = if month <= 2 { year - 1 } else { year };
        let era = year.div_euclid(400);
        let year_of_era = year.rem_euclid(400);
        let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
        let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
        Self(era * 146_097 + day_of_era - 719_468)
    }

    pub fn month(self) -> Month {
        let (year, month, _) = self.civil();
        Month {
            year,
            month: month as u8,
        }
    }
}

impl Month {
    pub fn first_day(self) -> Day {
        Day::from_civil(self.year, i64::from(self.month), 1)
    }

    /// The one after it.
    pub fn next(self) -> Self {
        match self.month {
            12 => Self {
                year: self.year + 1,
                month: 1,
            },
            month => Self {
                year: self.year,
                month: month + 1,
            },
        }
    }

    /// How many days it has: 28 to 31.
    pub fn days(self) -> usize {
        usize::try_from(self.next().first_day().0 - self.first_day().0).unwrap_or(0)
    }
}

impl fmt::Display for Day {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (year, month, day) = self.civil();
        write!(f, "{year:04}-{month:02}-{day:02}")
    }
}

impl fmt::Display for Month {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:04}-{:02}", self.year, self.month)
    }
}

/// A time zone as its offsets from UTC and when each began. Whoever can read the
/// system's zone database builds it; nothing here knows zone names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Zone {
    /// Minutes east of UTC before the first change.
    first: i64,
    /// (from when, minutes east of UTC), oldest first.
    changes: Vec<(UtcMs, i64)>,
}

impl Zone {
    pub fn utc() -> Self {
        Self::fixed(0)
    }

    pub fn fixed(minutes_east: i32) -> Self {
        Self::with_changes(minutes_east, [])
    }

    pub fn with_changes(first: i32, changes: impl IntoIterator<Item = (UtcMs, i32)>) -> Self {
        let mut changes: Vec<_> = changes
            .into_iter()
            .map(|(at, min)| (at, i64::from(min)))
            .collect();
        changes.sort_unstable();
        Self {
            first: i64::from(first),
            changes,
        }
    }

    /// The same zone as far as `at`: its changes after that are left out. A zone that was
    /// read further ahead is then the same zone up to there.
    #[must_use]
    pub fn until(&self, at: UtcMs) -> Self {
        let kept = self.changes.partition_point(|(from, _)| *from <= at);
        Self {
            first: self.first,
            changes: self.changes[..kept].to_vec(),
        }
    }

    fn minutes_at(&self, at: UtcMs) -> i64 {
        let past = self.changes.partition_point(|(from, _)| *from <= at);
        past.checked_sub(1)
            .map_or(self.first, |i| self.changes[i].1)
    }

    pub fn day_of(&self, at: UtcMs) -> Day {
        Day((at.0 + self.minutes_at(at) * MINUTE_MS).div_euclid(DAY_MS))
    }

    /// What a clock on the wall shows, in minutes since midnight.
    pub fn minute_of_day(&self, at: UtcMs) -> i64 {
        (at.0.div_euclid(MINUTE_MS) + self.minutes_at(at)).rem_euclid(DAY_MS / MINUTE_MS)
    }

    /// The first slot of the hour that a clock on the wall shows at `at`. Where that hour is
    /// not UTC's, as in India, it begins in the middle of one. An hour that the clocks go
    /// through twice is two.
    pub fn hour_of(&self, at: UtcMs) -> Slot {
        let past = self.minute_of_day(at).rem_euclid(60);
        UtcMs((at.0.div_euclid(MINUTE_MS) - past) * MINUTE_MS).slot()
    }

    /// The slots of a local day: 92 or 100 of them when the clocks change.
    pub fn slots_of(&self, day: Day) -> SlotSpan {
        SlotSpan {
            from: self.start_of(day).slot(),
            to: self.start_of(Day(day.0 + 1)).slot(),
        }
    }

    fn start_of(&self, day: Day) -> UtcMs {
        let midnight = day.0 * DAY_MS;
        // The offset in force at midnight is one of the offsets around it. A
        // zone that skips midnight has no such moment, and the day then starts
        // at the change itself, which is where the later candidate lands.
        let around = [midnight - DAY_MS, midnight + DAY_MS].map(|at| self.minutes_at(UtcMs(at)));
        let candidates = around.map(|minutes| UtcMs(midnight - minutes * MINUTE_MS));
        let fits = candidates
            .into_iter()
            .filter(|at| self.day_of(*at) == day)
            .min();
        fits.unwrap_or_else(|| candidates[0].max(candidates[1]))
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    /// Cut at a moment, a zone is the same as before up to it, and the same whether it was
    /// read further ahead or not.
    #[test]
    fn a_zone_until_a_moment_is_the_same_up_to_it() {
        let (spring, autumn) = (UtcMs(1_772_953_200_000), UtcMs(1_793_512_800_000));
        let zone = Zone::with_changes(-300, [(spring, -240), (autumn, -300)]);
        let cut = zone.until(UtcMs(autumn.0 - 1));
        assert_eq!(cut, Zone::with_changes(-300, [(spring, -240)]));
        assert_eq!(zone.until(autumn), zone);
        assert_eq!(zone.until(UtcMs(spring.0 - 1)), Zone::fixed(-300));
        for day in (20_400..20_800).map(Day) {
            let before = zone.slots_of(day);
            if before.to.start() < autumn {
                assert_eq!(cut.slots_of(day), before);
            }
        }
    }

    #[test]
    fn days_and_months_are_calendar_ones() {
        assert_eq!(Day(0).to_string(), "1970-01-01");
        assert_eq!(Day(19_782).to_string(), "2024-02-29");
        assert_eq!(Day(20_805).to_string(), "2026-12-18");
        assert_eq!(Day(20_805).month().to_string(), "2026-12");
        assert_eq!(Day(-1).to_string(), "1969-12-31");
    }

    #[test]
    fn a_month_begins_on_its_first_and_has_its_days() {
        let month = |text: &str| Day::read(&format!("{text}-15")).map(Day::month);
        for (text, days) in [
            ("2026-01", 31),
            ("2026-02", 28),
            ("2024-02", 29),
            ("2100-02", 28),
            ("2000-02", 29),
            ("2026-04", 30),
            ("2026-12", 31),
        ] {
            let of = month(text).unwrap();
            assert_eq!(of.first_day().to_string(), format!("{text}-01"));
            assert_eq!(of.days(), days, "{text}");
            assert_eq!(Day(of.first_day().0 + days as i64).month(), of.next());
        }
        assert_eq!(month("2026-12").unwrap().next().to_string(), "2027-01");
    }

    #[test]
    fn a_day_is_read_as_it_is_written() {
        for day in (0..40_000).map(Day) {
            assert_eq!(Day::read(&day.to_string()), Some(day));
        }
        for other in [
            "2026-02-30",
            "2026-13-01",
            "2026-1-5",
            "2026-01",
            "1969-12-31",
            "é",
            "",
        ] {
            assert_eq!(Day::read(other), None, "{other}");
        }
    }

    #[test]
    fn a_wall_clock_shows_local_minutes() {
        let at = UtcMs(1_768_381_200_000); // 09:00 UTC
        assert_eq!(Zone::utc().minute_of_day(at), 9 * 60);
        assert_eq!(Zone::fixed(330).minute_of_day(at), 14 * 60 + 30);
        assert_eq!(Zone::fixed(-600).minute_of_day(at), 23 * 60);
    }

    #[test]
    fn an_hour_begins_when_the_clock_on_the_wall_says_so() {
        let nine = 1_768_381_200_000; // 09:00 UTC
        let of = |zone: &Zone, minutes: i64| {
            let UtcMs(hour) = zone.hour_of(UtcMs(nine + minutes * MINUTE_MS)).start();
            (hour - nine) / MINUTE_MS
        };
        assert_eq!([of(&Zone::utc(), 0), of(&Zone::utc(), 59)], [0, 0]);
        assert_eq!(of(&Zone::utc(), 60), 60);
        // Half past nine is three o'clock in India.
        let india = Zone::fixed(330);
        assert_eq!(
            [0, 29, 30, 89, 90].map(|it| of(&india, it)),
            [-30, -30, 30, 30, 90]
        );
        // At ten the clocks go back to nine.
        let back = Zone::with_changes(0, [(UtcMs(nine + 60 * MINUTE_MS), -60)]);
        assert_eq!([59, 60, 119, 120].map(|it| of(&back, it)), [0, 60, 60, 120]);
    }

    #[test]
    fn a_day_has_92_or_100_slots_when_the_clocks_change() {
        // New York 2026: to -4 h on 8 March 07:00 UTC, back on 1 November 06:00 UTC.
        let zone = Zone::with_changes(
            -300,
            [
                (UtcMs(1_772_953_200_000), -240),
                (UtcMs(1_793_512_800_000), -300),
            ],
        );
        let slots = |at: i64| {
            let span = zone.slots_of(zone.day_of(UtcMs(at)));
            span.to.0 - span.from.0
        };
        assert_eq!(slots(1_772_953_200_000), 92);
        assert_eq!(slots(1_793_512_800_000), 100);
        assert_eq!(slots(1_781_000_000_000), 96);
    }

    proptest! {
        /// The reason for 15 minutes: a moment and its slot are always in the
        /// same local day, :30 and :45 offsets and clock changes included.
        #[test]
        fn a_slot_never_straddles_a_local_day(
            at in 0i64..2_500_000_000_000,
            quarters in -48i32..=56,
            change in 0i64..2_777_777,
            then in -48i32..=56,
        ) {
            let zone = Zone::with_changes(quarters * 15, [(Slot(change).start(), then * 15)]);
            let day = zone.day_of(UtcMs(at));
            prop_assert_eq!(zone.day_of(UtcMs(at).slot().start()), day);
        }

        #[test]
        fn the_slots_of_a_day_are_exactly_those_in_it(
            at in 0i64..2_500_000_000_000,
            quarters in -48i32..=52,
            change in 0i64..2_777_777,
            shift in prop::sample::select(vec![-4i32, -2, 2, 4]),
        ) {
            let turn = Slot(change).start();
            let zone = Zone::with_changes(quarters * 15, [(turn, (quarters + shift) * 15)]);
            // Clocks put back just after midnight would split a day in two.
            prop_assume!(zone.day_of(turn) >= zone.day_of(UtcMs(turn.0 - 1)));
            let day = zone.day_of(UtcMs(at));
            let span = zone.slots_of(day);
            prop_assert!(span.contains(UtcMs(at).slot()));
            prop_assert_eq!(zone.day_of(span.from.start()), day);
            prop_assert!(zone.day_of(Slot(span.to.0).start()) > day);
        }
    }
}
