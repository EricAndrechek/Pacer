//! What several sessions say of one limit, put right. Each passes on what the server
//! said with its own last answer, so what arrives last is not always what was said last.

use std::collections::BTreeMap;

use super::{MINUTE_MS, Reading};
use crate::{UtcMs, same_cycle};

/// A request is told of when its answer is there, with the level from when it was made.
const LONGEST_ANSWER_MS: i64 = 10 * MINUTE_MS;

/// What somebody said of a limit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Told<T> {
    pub who: T,
    pub reading: Reading,
    /// It was heard at that time, and said at any time before.
    pub undated: bool,
}

/// Of `told`, oldest first, the readings to go by.
///
/// Within a cycle use does not fall. So one that is a little lower, by no more than
/// `by_at_most`, says that the limit was looked at and did not move: it arrives before
/// the session's own answer was counted. One that is lower by more is left out while a
/// request that took long can explain it, and so is one of a cycle that had ended already.
///
/// What is lower and has no such excuse is believed: the plan became a larger one, or
/// the provider gave a limit back early. Also when its session says it for the second
/// time, as what has a date is from an answer of that time.
///
/// What has none is drawn again, from whenever, as by a session that nobody works in. It
/// can only show that more is used than anyone knew: not when it is lower, and not when
/// its session said the same before. Nor does it say when the limit was looked at, so a
/// level that had a date keeps it.
pub fn believe<T: Ord>(
    told: impl IntoIterator<Item = Told<T>>,
    length_ms: i64,
    by_at_most: f64,
) -> Vec<Reading> {
    let mut believed: Vec<Reading> = vec![];
    let mut is_dated = false; // the last of them
    let mut last: BTreeMap<T, (f64, Option<UtcMs>)> = BTreeMap::new();
    for told in told {
        let Told {
            who,
            mut reading,
            undated,
        } = told;
        let before = last.insert(who, (reading.percent, reading.resets));
        let has_ended = reading.resets.is_some_and(|resets| resets <= reading.at);
        if undated && let Some(level) = believed.last_mut() {
            let cycle = level.resets;
            let is_open = cycle.map_or(level.at.0 + length_ms, |at| at.0) > reading.at.0;
            let same = cycle.is_none_or(|cycle| same_cycle(reading.resets, cycle, length_ms));
            let is_before = !same && reading.resets < cycle;
            let repeats = before.is_some_and(|(percent, then)| {
                let cycle = match then {
                    Some(then) => same_cycle(reading.resets, then, length_ms),
                    None => reading.resets.is_none(),
                };
                cycle && percent == reading.percent
            });
            let is_old = is_before || has_ended || repeats;
            if is_open && (is_old || reading.percent <= level.percent) {
                continue;
            }
            if is_open && same && is_dated {
                level.percent = reading.percent;
                continue;
            }
        }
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
                let is_next = !same && reading.resets.is_some_and(|next| next > resets);
                let is_lower = !is_next && (!same || lower_by > 0.0);
                let is_late = reading.at.0 - level.at.0 < LONGEST_ANSWER_MS;
                if has_ended || is_lower && is_late {
                    continue;
                }
            }
        }
        believed.push(reading);
        is_dated = !undated;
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
            Told {
                // Who has no date says so.
                who: who.trim_end_matches('?'),
                reading,
                undated: who.ends_with('?'),
            }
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
            ("a?", 30, 40.0, 200),
            ("a?", 60, 40.0, 200),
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
            ("b?", 30, 90.0, 200),
        ]);
        assert_eq!(back, [(1, 90.0), (12, 20.0)]);
    }

    #[test]
    fn a_real_fall_is_believed_also_when_it_was_first_told_too_soon() {
        // Two minutes after, a long request could have told it as well. Each of the next
        // is from an answer of its own.
        let same_session = by(&[
            ("a", 1, 95.0, 200),
            ("a", 3, 20.0, 200),
            ("a", 9, 20.0, 200),
            ("a", 14, 20.0, 200),
            ("a", 60, 20.0, 200),
        ]);
        assert_eq!(same_session, [(1, 95.0), (14, 20.0), (60, 20.0)]);
        // Whoever told the higher one.
        let another = by(&[
            ("b", 1, 95.0, 200),
            ("a", 3, 20.0, 200),
            ("a", 14, 20.0, 200),
        ]);
        assert_eq!(another, [(1, 95.0), (14, 20.0)]);
    }

    #[test]
    fn what_a_long_request_told_is_no_fall_when_it_is_drawn_again() {
        let redrawn = by(&[
            ("b", 1, 95.0, 200),
            ("a", 3, 20.0, 200), // asked before all that
            ("a?", 33, 20.0, 200),
            ("a?", 90, 20.0, 200),
        ]);
        assert_eq!(redrawn, [(1, 95.0)]);
    }

    #[test]
    fn what_has_no_date_raises_a_level_and_never_lowers_it() {
        let told = [
            ("a", 10, 60.0, 200),
            ("b?", 20, 40.0, 200), // redrawn, from whenever
            ("b?", 80, 40.0, 200),
            ("c?", 90, 60.0, 200), // no word on when it was looked at, either
        ];
        assert_eq!(by(&told), [(10, 60.0)]);
        // The level is more, and how old it is stays as unsure as it was.
        let more = by(&[("a", 10, 60.0, 200), ("b?", 100, 97.0, 200)]);
        assert_eq!(more, [(10, 97.0)]);
        // Not by a window that ended before this one, or that is over.
        let before = by(&[("a", 10, 60.0, 200), ("b?", 20, 97.0, 30)]);
        assert_eq!(before, [(10, 60.0)]);
        // Nor is it the next one that has room, until this one is over.
        let next = by(&[("a", 10, 99.0, 200), ("b?", 190, 2.0, 490)]);
        assert_eq!(next, [(10, 99.0)]);
        let over = by(&[("a", 10, 99.0, 200), ("b?", 201, 2.0, 490)]);
        assert_eq!(over, [(10, 99.0), (201, 2.0)]);
        // With no word on when it ends, it lasts as long as such a window does.
        let unknown = by(&[("a", 10, 99.0, 0), ("b?", 300, 2.0, 0), ("b?", 311, 1.0, 0)]);
        assert_eq!(unknown, [(10, 99.0), (311, 1.0)]);
        let ends = by(&[
            ("a", 10, 60.0, 0),
            ("b?", 20, 97.0, 19),
            ("b?", 21, 98.0, 90),
        ]);
        assert_eq!(ends, [(10, 98.0)]);
    }

    #[test]
    fn those_without_a_date_are_compared_among_themselves() {
        let told = by(&[
            ("a?", 10, 40.0, 200),
            ("b?", 20, 45.0, 200),
            ("a?", 30, 40.0, 200),
            ("a", 40, 30.0, 200), // who knows when decides
        ]);
        assert_eq!(told, [(10, 40.0), (20, 45.0), (40, 30.0)]);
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
