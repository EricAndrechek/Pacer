//! What several sessions say of one limit, put right. Each passes on what the server
//! said with its own last answer, so what arrives last is not always what was said last.

use std::collections::BTreeMap;

use super::{MINUTE_MS, Reading};
use crate::{UtcMs, same_cycle};

/// A request is told of when its answer is there, with the level from when it was made.
const LONGEST_ANSWER_MS: i64 = 10 * MINUTE_MS;

/// Of `told`, oldest first and each with who said it, the readings to go by.
///
/// Within a cycle use does not fall. So one that is a little lower, by no more than
/// `by_at_most`, says that the limit was looked at and did not move: it arrives before
/// the session's own answer was counted. One that is lower by more is left out, when a
/// request that took long can explain it, or when its session only says again what it
/// said before, as one does that nobody works in. The same goes for one of a cycle that
/// had ended already.
///
/// What is lower and has no such excuse is believed: the plan became a larger one, or
/// the provider gave a limit back early.
pub fn believe<T: Ord>(
    told: impl IntoIterator<Item = (T, Reading)>,
    length_ms: i64,
    by_at_most: f64,
) -> Vec<Reading> {
    let mut believed: Vec<Reading> = vec![];
    let mut last: BTreeMap<T, (f64, Option<UtcMs>)> = BTreeMap::new();
    for (who, mut reading) in told {
        let says = (reading.percent, reading.resets);
        let before = last.insert(who, says);
        // Only while the window is open that was read last. After its end anything goes.
        let open = believed.last().and_then(|level| {
            let resets = level.resets.filter(|resets| *resets > reading.at)?;
            Some((level, resets))
        });
        if let Some((level, resets)) = open {
            let same = same_cycle(reading.resets, resets, length_ms);
            let lower_by = level.percent - reading.percent;
            if same && (0.0..=by_at_most).contains(&lower_by) {
                reading.percent = level.percent;
            } else {
                // Higher than the level, too, when that fell since.
                let repeats = before.is_some_and(|(percent, then)| {
                    let cycle = match then {
                        Some(then) => same_cycle(reading.resets, then, length_ms),
                        None => reading.resets.is_none(),
                    };
                    cycle && percent == reading.percent
                });
                let ended = reading.resets.is_some_and(|resets| resets <= reading.at);
                let is_next = !same && reading.resets.is_some_and(|next| next > resets);
                let is_lower = !is_next && (!same || lower_by > 0.0);
                let late = reading.at.0 - level.at.0 < LONGEST_ANSWER_MS;
                if ended || repeats || is_lower && late {
                    continue;
                }
            }
        }
        believed.push(reading);
    }
    believed
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR_MS: i64 = 60 * MINUTE_MS;

    /// `(who, minute, percent, the minute it resets in)`
    fn by(told: &[(&str, i64, f64, i64)]) -> Vec<(i64, f64)> {
        let told = told.iter().map(|(who, minute, percent, resets)| {
            let reading = Reading {
                at: UtcMs(minute * MINUTE_MS),
                percent: *percent,
                resets: (*resets > 0).then_some(UtcMs(resets * MINUTE_MS)),
            };
            (*who, reading)
        });
        let believed = believe(told, 5 * HOUR_MS, 2.0).into_iter();
        believed
            .map(|reading| (reading.at.0 / MINUTE_MS, reading.percent))
            .collect()
    }

    #[test]
    fn an_answer_that_came_late_is_no_fall() {
        let a_little = by(&[
            ("a", 1, 44.0, 200),
            ("b", 2, 48.0, 200),
            ("a", 3, 47.0, 200),
        ]);
        assert_eq!(a_little, [(1, 44.0), (2, 48.0), (3, 48.0)]);
        // A request that was at it since minute 1.
        let long = by(&[
            ("a", 8, 80.0, 200),
            ("b", 9, 60.0, 200),
            ("a", 10, 81.0, 200),
        ]);
        assert_eq!(long, [(8, 80.0), (10, 81.0)]);
    }

    #[test]
    fn an_idle_session_says_again_what_it_said() {
        let redrawn = by(&[
            ("a", 1, 40.0, 200),
            ("b", 5, 90.0, 200),
            ("a", 30, 40.0, 200),
            ("a", 60, 40.0, 200),
        ]);
        assert_eq!(redrawn, [(1, 40.0), (5, 90.0)]);
        // Also when the window it speaks of is over, and whoever it is.
        let over = by(&[("a", 1, 95.0, 20), ("b", 25, 3.0, 320), ("c", 26, 95.0, 20)]);
        assert_eq!(over, [(1, 95.0), (25, 3.0)]);
    }

    #[test]
    fn a_real_fall_is_believed() {
        // The plan is a larger one, and the same session says so.
        let plan = by(&[
            ("a", 1, 90.0, 200),
            ("a", 12, 20.0, 200),
            ("b", 13, 22.0, 200),
        ]);
        assert_eq!(plan, [(1, 90.0), (12, 20.0), (13, 22.0)]);
        // Nobody brings the old level back by saying it again.
        let back = by(&[
            ("b", 1, 90.0, 200),
            ("a", 12, 20.0, 200),
            ("b", 30, 90.0, 200),
        ]);
        assert_eq!(back, [(1, 90.0), (12, 20.0)]);
    }

    #[test]
    fn the_next_cycle_begins_at_any_time() {
        let reset = by(&[("a", 1, 90.0, 10), ("a", 11, 0.0, 310)]);
        assert_eq!(reset, [(1, 90.0), (11, 0.0)]);
        let early = by(&[("a", 1, 90.0, 10), ("a", 2, 1.0, 310)]);
        assert_eq!(early, [(1, 90.0), (2, 1.0)]);
        // With no time of reset there is nothing to compare.
        let undated = by(&[("a", 1, 3.0, 0), ("a", 2, 0.0, 0)]);
        assert_eq!(undated, [(1, 3.0), (2, 0.0)]);
    }
}
