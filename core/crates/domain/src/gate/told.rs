//! What several sessions say of one limit, put right. Each passes on what the server
//! said with its own last answer, so what arrives last is not always what was said last.

use std::collections::BTreeMap;

use super::{MINUTE_MS, Reading};
use crate::{UtcMs, same_cycle};

/// A request is told of when its answer is there, with the level from when it was made.
const LONGEST_ANSWER_MS: i64 = 10 * MINUTE_MS;
/// What was asked for this recently is the level now, as far as a session agrees with it: the
/// longest that something which asks lets a limit go unread (`SLOWEST_READ`).
pub const AGREES_MS: i64 = 5 * MINUTE_MS;
/// No answer comes later than this: twice the longest.
pub const PAST_ANSWERS_MS: i64 = 2 * LONGEST_ANSWER_MS;
/// No answer that came late is this many points under every level since [`PAST_ANSWERS_MS`]
/// before, besides how low its source says a reading may be. On the owner's store the deepest
/// was a point under the level of its moment (1,030 of 4,025 sessions' readings, 2026-12-20 to
/// 24), and none was under the level of 10 minutes before.
pub const FAR_UNDER: f64 = 3.0;

/// What somebody said of a limit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Told<T> {
    pub who: T,
    pub reading: Reading,
    /// It was heard at that time, and said at any time before.
    pub undated: bool,
    /// Somebody asked for it, and it is the level as it was then: the provider's own answer to
    /// whoever asked. Else a session's answer carried it, with the level from when its request
    /// was made.
    pub asked: bool,
}

/// Of `told`, oldest first, the readings to go by.
///
/// Within a cycle use does not fall. So one that is a little lower, by no more than
/// `by_at_most`, says that the limit was looked at and did not move: it arrives before
/// the session's own answer was counted. One that is lower by more is a fall: the plan
/// became a larger one, or the provider gave all or some of the limit back early. It is
/// believed at once:
///
/// - when it was asked for, as it is the level of its moment;
/// - when a session says what was asked for in the last [`AGREES_MS`], by no more than
///   `by_at_most` either way: two who say it are not one answer that came late;
/// - when it is under every level since [`PAST_ANSWERS_MS`] before by more than `by_at_most`
///   and [`FAR_UNDER`]: no request is that old, and the level of its start was no lower.
///
/// Else what a session says that is lower is left out while a request that took long can
/// explain it, and so is one of a cycle that had ended already. After that it is believed,
/// as is any that is higher.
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
    // The last that was asked for, as it was said.
    let mut asked_last: Option<Reading> = None;
    for told in told {
        let Told {
            who,
            mut reading,
            undated,
            asked,
        } = told;
        let before = last.insert(who, (reading.percent, reading.resets));
        let has_ended = reading.resets.is_some_and(|resets| resets <= reading.at);
        let heard = reading;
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
        let is_asked = asked && !undated;
        if is_asked {
            asked_last = Some(heard);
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
                let fell = || {
                    let agrees = asked_last.is_some_and(|it| {
                        let is_recent = (0..=AGREES_MS).contains(&(reading.at.0 - it.at.0));
                        let is_its = same_cycle(it.resets, resets, length_ms);
                        is_recent && is_its && (it.percent - reading.percent).abs() <= by_at_most
                    });
                    let far = by_at_most + FAR_UNDER;
                    is_asked || agrees || is_past_answers(&believed, &reading, length_ms, far)
                };
                if has_ended || is_lower && is_late && !(same && !undated && fell()) {
                    continue;
                }
            }
        }
        believed.push(reading);
        is_dated = !undated;
    }
    believed
}

/// Whether `reading` is under the level of [`PAST_ANSWERS_MS`] before it, and under every level
/// believed since, by more than `far`. Not where nobody knows that level, or where another cycle
/// is in between.
fn is_past_answers(believed: &[Reading], reading: &Reading, length_ms: i64, far: f64) -> bool {
    let since = reading.at.0 - PAST_ANSWERS_MS;
    let after = believed.partition_point(|level| level.at.0 <= since);
    let Some(then) = after.checked_sub(1) else {
        return false;
    };
    let mut levels = believed[then..].iter();
    let Some(resets) = reading.resets else {
        return false;
    };
    levels.all(|level| {
        let is_its = level
            .resets
            .is_some_and(|it| same_cycle(Some(it), resets, length_ms));
        is_its && reading.percent < level.percent - far
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR_MS: i64 = 60 * MINUTE_MS;

    /// `(who, minute, percent, the minute it resets in)`. Who has no date ends in `?`, who
    /// asked in `!`.
    fn by(told: &[(&str, i64, f64, i64)]) -> Vec<(i64, f64)> {
        let told = told.iter().map(|(who, minute, percent, resets)| {
            let reading = Reading {
                at: UtcMs(minute * MINUTE_MS),
                percent: *percent,
                resets: (*resets > 0).then_some(UtcMs(resets * MINUTE_MS)),
            };
            Told {
                who: who.trim_end_matches(['?', '!']),
                reading,
                undated: who.ends_with('?'),
                asked: who.ends_with('!'),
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

    /// 2026-12-24 at `time`, of the week that resets on the 30th at 05:00 (UTC). Who asked ends
    /// in `!`.
    fn of_the_week(told: &[(&str, &str, f64)]) -> Vec<(String, f64)> {
        const DAY: i64 = 1_798_070_400_000;
        const RESETS: UtcMs = UtcMs(1_798_606_800_000);
        let at = |time: &str| {
            let parts: Vec<i64> = time.split(':').map(|it| it.parse().unwrap()).collect();
            UtcMs(DAY + ((parts[0] * 60 + parts[1]) * 60 + parts[2]) * 1000)
        };
        let told = told.iter().map(|(who, time, percent)| Told {
            who: who.trim_end_matches('!'),
            reading: Reading {
                at: at(time),
                percent: *percent,
                resets: Some(RESETS),
            },
            undated: false,
            asked: who.ends_with('!'),
        });
        let believed = believe(told, 7 * 24 * HOUR_MS, 2.0).into_iter();
        let time = |at: UtcMs| {
            let seconds = (at.0 - DAY) / 1000;
            format!(
                "{:02}:{:02}:{:02}",
                seconds / 3600,
                seconds / 60 % 60,
                seconds % 60
            )
        };
        believed.map(|it| (time(it.at), it.percent)).collect()
    }

    /// The owner's, on 2026-12-24: a reset of the limit given back half of the week, and its
    /// moment of reset stayed. claude-swap asks every three minutes, a session tells after
    /// each answer.
    #[test]
    fn a_limit_given_back_is_believed_when_it_is_asked_for() {
        let told = [
            ("swap!", "14:20:28", 91.0),
            ("plugin", "14:20:58", 91.0),
            ("plugin", "14:23:54", 92.0),
            ("swap!", "14:26:35", 95.0),
            ("plugin", "14:30:56", 97.0),
            ("plugin", "14:31:59", 98.0),
            ("swap!", "14:32:42", 50.0),
            ("plugin", "14:32:59", 50.0),
            ("swap!", "14:35:45", 51.0),
            ("plugin", "14:35:50", 51.0),
            ("plugin", "14:42:54", 52.0),
        ];
        let believed = of_the_week(&told);
        let at = |time: &str| believed.iter().find(|(at, _)| at == time).map(|it| it.1);
        assert_eq!(at("14:31:59"), Some(98.0));
        // Asked for: the level of that moment.
        assert_eq!(at("14:32:42"), Some(50.0));
        // And what sessions say of it after that is kept.
        assert_eq!(at("14:32:59"), Some(50.0));
        assert_eq!(at("14:35:50"), Some(51.0));
        assert_eq!(believed.last(), Some(&("14:42:54".to_owned(), 52.0)));
        // Before, the fall waited 10 minutes after the last 98.
        let unasked = told.map(|(who, at, percent)| (who.trim_end_matches('!'), at, percent));
        let late = of_the_week(&unasked);
        assert!(
            !late
                .iter()
                .any(|(at, _)| at.as_str() < "14:42:00" && at.as_str() > "14:32:00")
        );
    }

    #[test]
    fn a_late_low_answer_that_nobody_asked_for_is_still_no_fall() {
        let told = by(&[
            ("a!", 1, 80.0, 200),
            ("a", 5, 82.0, 200),
            ("b", 8, 60.0, 200), // asked at minute 1 or so
            ("a", 9, 83.0, 200),
        ]);
        assert_eq!(told, [(1, 80.0), (5, 82.0), (9, 83.0)]);
        // Nor one that asking said a while ago.
        let old = by(&[
            ("a!", 1, 50.0, 200),
            ("b", 2, 98.0, 200),
            ("a", 9, 50.0, 200),
        ]);
        assert_eq!(old, [(1, 50.0), (2, 98.0)]);
    }

    #[test]
    fn a_little_lower_when_asked_is_the_same_level() {
        let told = by(&[("a", 1, 50.0, 200), ("b!", 2, 49.0, 200)]);
        assert_eq!(told, [(1, 50.0), (2, 50.0)]);
        // Of the cycle before, asking is no fall either.
        let before = by(&[("a", 1, 50.0, 200), ("b!", 2, 10.0, 20)]);
        assert_eq!(before, [(1, 50.0)]);
    }

    #[test]
    fn what_sessions_say_after_a_fall_that_was_asked_for_is_kept() {
        let told = by(&[
            ("a", 1, 98.0, 200),
            ("s!", 3, 50.0, 200),
            ("a", 4, 50.0, 200),
            ("b", 4, 51.0, 200),
        ]);
        assert_eq!(told, [(1, 98.0), (3, 50.0), (4, 50.0), (4, 51.0)]);
        // A long request tells the level from before it: higher is believed. The next who
        // says what was asked for puts it back.
        let late = by(&[
            ("a", 1, 98.0, 200),
            ("s!", 3, 50.0, 200),
            ("b", 4, 98.0, 200),
            ("a", 5, 50.0, 200),
            ("b", 6, 51.0, 200),
        ]);
        assert_eq!(
            late,
            [(1, 98.0), (3, 50.0), (4, 98.0), (5, 50.0), (6, 51.0)]
        );
    }

    #[test]
    fn what_no_late_answer_can_say_is_a_fall() {
        // Under every level of the last 20 minutes by more than a late answer can be.
        let far = by(&[
            ("a", 0, 60.0, 300),
            ("a", 10, 70.0, 300),
            ("a", 20, 80.0, 300),
            ("a", 30, 90.0, 300),
            ("b", 31, 30.0, 300),
        ]);
        assert_eq!(far.last(), Some(&(31, 30.0)));
        // Not by that much under the level of then.
        let near = by(&[
            ("a", 0, 88.0, 300),
            ("a", 25, 90.0, 300),
            ("b", 26, 84.0, 300),
        ]);
        assert_eq!(near, [(0, 88.0), (25, 90.0)]);
        // Nor with nothing known from then, or with another cycle in between.
        let soon = by(&[("a", 25, 90.0, 300), ("b", 31, 30.0, 300)]);
        assert_eq!(soon, [(25, 90.0)]);
        let other = by(&[
            ("a", 0, 99.0, 15),
            ("a", 16, 5.0, 315),
            ("a", 25, 90.0, 315),
            ("b", 26, 30.0, 315),
        ]);
        assert_eq!(other, [(0, 99.0), (16, 5.0), (25, 90.0)]);
    }
}
