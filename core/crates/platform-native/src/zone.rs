//! The computer's time zone, as the times its offset from UTC changed.
//!
//! The system is asked for the offset at many moments, and not for its zone
//! database: that has several formats and places, and `TZ` can name a rule that is
//! in no file.

use pacer_domain::{UtcMs, Zone};

const DAY: i64 = 24 * 60 * 60;

/// The local zone, with every change between `from` and `to`. Outside of them the
/// first and the last offset go on. UTC on a system that does not know its zone.
pub fn local_zone(from: UtcMs, to: UtcMs) -> Zone {
    between(from, to, local_minutes)
}

/// `minutes_at` gives the minutes east of UTC at a time in seconds since 1970.
fn between(from: UtcMs, to: UtcMs, minutes_at: impl Fn(i64) -> i32) -> Zone {
    let (mut at, to) = (from.0.div_euclid(1000), to.0.div_euclid(1000));
    let first = minutes_at(at);
    let mut minutes = first;
    let mut changes = Vec::new();
    // Day by day: the two changes of a year can be only weeks apart.
    while at < to {
        let next = (at + DAY).min(to);
        let then = minutes_at(next);
        if then != minutes {
            let (mut before, mut after) = (at, next);
            while after - before > 1 {
                let middle = before + (after - before) / 2;
                if minutes_at(middle) == minutes {
                    before = middle;
                } else {
                    after = middle;
                }
            }
            changes.push((UtcMs(after * 1000), then));
            minutes = then;
        }
        at = next;
    }
    Zone::with_changes(first, changes)
}

#[cfg(unix)]
// The type's name is one that `libc` warns of for musl, where it was 32 bits on machines of 32
// bits and is to become 64 there too. On those of 64, which are all that Pacer is built for, it
// is 64 with every C library.
#[cfg_attr(target_env = "musl", allow(deprecated))]
fn local_minutes(at: i64) -> i32 {
    let at = at as libc::time_t;
    let mut local = std::mem::MaybeUninit::<libc::tm>::uninit();
    // SAFETY: both pointers are to values that live through the call, and the second
    // is read only when the call says that it filled it in.
    let local = unsafe {
        if libc::localtime_r(&raw const at, local.as_mut_ptr()).is_null() {
            return 0;
        }
        local.assume_init()
    };
    i32::try_from(local.tm_gmtoff / 60).unwrap_or(0)
}

#[cfg(not(unix))]
fn local_minutes(_: i64) -> i32 {
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_change_is_found_to_the_second() {
        // Kathmandu's offset, with a summer time it does not have: 45 minutes are
        // there to see that nothing assumes whole hours.
        let changes = [(1_772_953_200, 405), (1_774_000_001, 345)];
        let minutes_at = |at: i64| {
            let past = changes.iter().rev().find(|(from, _)| *from <= at);
            past.map_or(345, |(_, minutes)| *minutes)
        };
        let span = |from: i64, to: i64| between(UtcMs(from), UtcMs(to), minutes_at);
        let all = changes.map(|(at, minutes)| (UtcMs(at * 1000), minutes));
        assert_eq!(
            span(1_700_000_000_123, 1_800_000_000_000),
            Zone::with_changes(345, all)
        );
        assert_eq!(span(1_772_953_200_000, 1_774_000_000_000), Zone::fixed(405));
        assert_eq!(span(5, 5), Zone::fixed(345));
    }

    #[cfg(unix)]
    #[test]
    fn the_system_knows_its_offset() {
        // No place is further than this from UTC.
        assert!((-12 * 60..=14 * 60).contains(&local_minutes(1_797_595_200)));
    }
}
