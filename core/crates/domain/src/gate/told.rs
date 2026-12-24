//! What several sessions say of one limit, put right. Each passes on what the server
//! said with its own last answer, so what arrives last is not always what was said last.

use std::collections::BTreeMap;

use super::{MINUTE_MS, Reading};
use crate::{UtcMs, same_cycle};

/// A request is told of when its answer is there, with the level from when it was made.
pub const LONGEST_ANSWER_MS: i64 = 10 * MINUTE_MS;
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
    /// By how many points it can be under the level and say the same
    /// ([`crate::LimitReading::by_at_most`]): each reading by its own source's.
    pub by_at_most: f64,
}

/// Whether what a session says, `percent` at `at`, is an answer that came late after a fall that
/// was believed at `fell`, from the level `from`: so soon after it, a level about as high (within
/// its rounding, either way) is one from before it. One well above is a real climb. The gate and
/// the forecasts' windows both go by this.
pub fn is_from_before_fall(fell: i64, from: f64, at: i64, percent: f64, by_at_most: f64) -> bool {
    (0..LONGEST_ANSWER_MS).contains(&(at - fell))
        && (from - by_at_most..=from + by_at_most).contains(&percent)
}

/// What a reading made of what is believed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Believed {
    /// A level of its own.
    Level(Reading),
    /// The last level is higher than was known, and keeps its date: one without a date said so.
    Raised(Reading),
}

impl Believed {
    /// Onto the levels believed so far: one that was raised takes the place of the last, and
    /// is added where that was believed in a run before.
    pub fn onto(self, levels: &mut Vec<Reading>) {
        match (self, levels.last_mut()) {
            (Self::Raised(level), Some(last)) => *last = level,
            (Self::Level(level) | Self::Raised(level), _) => levels.push(level),
        }
    }
}

/// Of `told`, oldest first, the readings to go by.
///
/// Within a cycle use does not fall. So one that is a little lower, by no more than its
/// `by_at_most`, says that the limit was looked at and did not move: it arrives before
/// the session's own answer was counted. One that is lower by more is a fall: the plan
/// became a larger one, or the provider gave all or some of the limit back early. It is
/// believed at once:
///
/// - when it was asked for, as it is the level of its moment. For as long as a request can
///   take after that, a session that says about as much as before the fall (by no more than
///   its `by_at_most` less) tells what it was told before it, and is left out;
/// - when it is under every level since [`PAST_ANSWERS_MS`] before by more than `by_at_most`
///   and [`FAR_UNDER`]: no request is that old, and the level of its start was no lower.
///
/// Else what a session says that is lower is left out while a request that took long can
/// explain it, and so is one of a cycle that had ended already. After that it is believed,
/// as is any that is higher.
///
/// What has none is drawn again, from whenever, as by a session that nobody works in. It
/// can only show that more is used than anyone knew: not when it is lower, and not when
/// its session said the same before, of a window that is not long over. Nor does it say
/// when the limit was looked at, so a level that had a date keeps it.
pub fn believe<T: Ord>(told: impl IntoIterator<Item = Told<T>>, length_ms: i64) -> Vec<Reading> {
    let mut belief = Belief::default();
    let mut believed = vec![];
    for told in told {
        if let Some(heard) = belief.hear(told, length_ms) {
            heard.onto(&mut believed);
        }
    }
    believed
}

/// What [`believe`] knows of what it heard, to go on from: one that goes on with the next
/// readings believes of them what one run of all of them would.
#[derive(Debug, Clone, PartialEq)]
pub struct Belief<T> {
    /// The levels believed since [`PAST_ANSWERS_MS`] before the last of them, and the one
    /// before those: the last is the level now.
    levels: Vec<Reading>,
    /// Whether the last of them has a date.
    is_dated: bool,
    /// What each said last. Of a window long over it is never read ([`is_long_over`]).
    last: BTreeMap<T, (f64, Option<UtcMs>)>,
    /// When those of windows long over were last left out of `last`.
    swept: i64,
    /// The last fall that was asked for: when it was said, the level before it, and when its
    /// window resets.
    fell: Option<(UtcMs, f64, UtcMs)>,
    /// Forgets nothing, to show that what is forgotten is never needed.
    #[cfg(test)]
    keeps_all: bool,
}

impl<T> Default for Belief<T> {
    fn default() -> Self {
        Self {
            levels: vec![],
            is_dated: false,
            last: BTreeMap::new(),
            swept: i64::MIN,
            fell: None,
            #[cfg(test)]
            keeps_all: false,
        }
    }
}

#[cfg(test)]
impl<T> Belief<T> {
    fn keeping_all() -> Self {
        Self {
            keeps_all: true,
            ..Self::default()
        }
    }

    fn forgets(&self) -> bool {
        !self.keeps_all
    }
}

#[cfg(not(test))]
impl<T> Belief<T> {
    fn forgets(&self) -> bool {
        true
    }
}

impl<T: Ord> Belief<T> {
    /// The level believed last.
    pub fn level(&self) -> Option<Reading> {
        self.levels.last().copied()
    }

    /// Hears the next of what was told, in a window `length_ms` long: what it believes of it,
    /// if anything. See [`believe`].
    pub fn hear(&mut self, told: Told<T>, length_ms: i64) -> Option<Believed> {
        let Told {
            who,
            mut reading,
            undated,
            asked,
            by_at_most,
        } = told;
        self.sweep(reading.at, length_ms);
        let before = self.last.insert(who, (reading.percent, reading.resets));
        let has_ended = reading.resets.is_some_and(|resets| resets <= reading.at);
        let is_asked = asked && !undated;
        let is_from_before = self.fell.is_some_and(|(fell, from, resets)| {
            let is_its = same_cycle(reading.resets, resets, length_ms);
            is_its && is_from_before_fall(fell.0, from, reading.at.0, reading.percent, by_at_most)
        });
        if !is_asked && is_from_before {
            return None;
        }
        if undated && let Some(level) = self.levels.last_mut() {
            let cycle = level.resets;
            let is_open = cycle.map_or(level.at.0 + length_ms, |at| at.0) > reading.at.0;
            let same = cycle.is_none_or(|cycle| same_cycle(reading.resets, cycle, length_ms));
            let is_before = !same && reading.resets < cycle;
            let repeats = before.is_some_and(|(percent, then)| {
                let cycle = match then {
                    // What it said of a window long over is no word on one with no time of
                    // reset, which is of any cycle: it is what `sweep` forgets, and a belief
                    // that did not forget it would believe otherwise.
                    Some(then) => {
                        !is_long_over(then, reading.at, length_ms)
                            && same_cycle(reading.resets, then, length_ms)
                    }
                    None => reading.resets.is_none(),
                };
                cycle && percent == reading.percent
            });
            let is_old = is_before || has_ended || repeats;
            if is_open && (is_old || reading.percent <= level.percent) {
                return None;
            }
            if is_open && same && self.is_dated {
                level.percent = reading.percent;
                return Some(Believed::Raised(*level));
            }
        }
        // Only while the window is open that was read last. After its end anything goes.
        let open = self.levels.last().and_then(|level| {
            let resets = level.resets.filter(|resets| *resets > reading.at)?;
            Some((*level, resets))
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
                    let far = by_at_most + FAR_UNDER;
                    is_asked || is_past_answers(&self.levels, &reading, length_ms, far)
                };
                // A fall believed from sessions alone (far under every level) also has late
                // answers of the level before it, as one that was asked for.
                let is_fell = same && !undated && lower_by > 0.0 && fell();
                if has_ended || is_lower && is_late && !(same && !undated && fell()) {
                    return None;
                }
                if is_fell {
                    self.fell = Some((reading.at, level.percent, resets));
                }
            }
        }
        self.levels.push(reading);
        self.is_dated = !undated;
        // What a reading after this one can be compared with.
        let since = reading.at.0 - PAST_ANSWERS_MS;
        let first = self.levels.partition_point(|level| level.at.0 <= since);
        if self.forgets() {
            self.levels.drain(..first.saturating_sub(1));
        }
        Some(Believed::Level(reading))
    }

    /// Leaves out what each said last of a window that ended at least as long ago as it is
    /// long, once in that time: that is never read again ([`is_long_over`]).
    fn sweep(&mut self, at: UtcMs, length_ms: i64) {
        if at.0.saturating_sub(self.swept) < length_ms || !self.forgets() {
            return;
        }
        self.swept = at.0;
        let is_kept = |resets: &Option<UtcMs>| {
            resets.is_none_or(|resets| !is_long_over(resets, at, length_ms))
        };
        self.last.retain(|_, (_, resets)| is_kept(resets));
    }
}

/// Whether the window that resets at `resets` ended at least as long ago as it is long, at
/// `at`. What a session said of it says nothing of now: what it says of that window again is
/// of one that ended, and what it says with no time of reset is of whichever is open. A belief
/// that never reads it can forget it once in a while and believe what it would have.
fn is_long_over(resets: UtcMs, at: UtcMs, length_ms: i64) -> bool {
    resets.0.saturating_add(length_ms) <= at.0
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
        let believed = believe(said(told), 5 * HOUR_MS).into_iter();
        believed
            .map(|reading| (reading.at.0 / MINUTE_MS, reading.percent))
            .collect()
    }

    /// What [`by`] believes of.
    fn said<'a>(told: &[(&'a str, i64, f64, i64)]) -> Vec<Told<&'a str>> {
        let told = told.iter().map(|(who, minute, percent, resets)| {
            let reading = Reading {
                at: UtcMs(minute * MINUTE_MS),
                percent: *percent,
                resets: (*resets > 0).then_some(UtcMs(resets * MINUTE_MS)),
            };
            let asked = who.ends_with('!');
            Told {
                who: who.trim_end_matches(['?', '!']),
                reading,
                undated: who.ends_with('?'),
                asked,
                // As the server's own answer has it, and a session's, which reads a point low.
                by_at_most: if asked { 1.0 } else { 2.0 },
            }
        });
        told.collect()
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
            by_at_most: if who.ends_with('!') { 1.0 } else { 2.0 },
        });
        let believed = believe(told, 7 * 24 * HOUR_MS).into_iter();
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
    fn a_climb_well_above_the_level_before_a_fall_is_believed() {
        // Sessions at 64, a poll says 61, then they climb. What is about as high as before the
        // fall (62 to 66) is from before it; above that is a real climb.
        let told = by(&[
            ("a", 1, 64.0, 400),
            ("p!", 2, 61.0, 400),
            ("a", 3, 62.0, 400),
            ("a", 4, 63.0, 400),
            ("a", 5, 64.0, 400),
            ("a", 6, 66.0, 400),
            ("a", 7, 68.0, 400),
            ("a", 8, 70.0, 400),
            ("a", 9, 72.0, 400),
        ]);
        assert_eq!(
            told,
            [(1, 64.0), (2, 61.0), (7, 68.0), (8, 70.0), (9, 72.0)]
        );
    }

    #[test]
    fn a_fall_that_sessions_alone_said_waits_out_late_answers_too() {
        // A week at 98 for 25 minutes; a session says 30, far under every level; a late 98 comes
        // a minute later and is left out; sessions then saying 30.5 and 31 are believed.
        let told = by(&[
            ("a", 1, 98.0, 400),
            ("a", 26, 98.0, 400),
            ("b", 27, 30.0, 400),
            ("c", 28, 98.0, 400),
            ("d", 29, 30.5, 400),
            ("e", 30, 31.0, 400),
        ]);
        assert_eq!(
            told,
            [(1, 98.0), (26, 98.0), (27, 30.0), (29, 30.5), (30, 31.0)]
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
        // A long request tells the level from before it, as much as before the fall: that is
        // left out for as long as a request can take, and what sessions say after it is kept.
        let late = by(&[
            ("a", 1, 98.0, 200),
            ("s!", 3, 50.0, 200),
            ("b", 4, 98.0, 200),
            ("a", 5, 50.0, 200),
            ("b", 6, 51.0, 200),
        ]);
        assert_eq!(late, [(1, 98.0), (3, 50.0), (5, 50.0), (6, 51.0)]);
        // Also a point or two under it, which a session can read; not what is less than that.
        let under = by(&[
            ("a", 1, 98.0, 200),
            ("s!", 3, 50.0, 200),
            ("b", 4, 96.0, 200),
            ("c", 4, 60.0, 200),
        ]);
        assert_eq!(under, [(1, 98.0), (3, 50.0), (4, 60.0)]);
        // Once no request can have been made before the fall, it is what it says.
        let after = by(&[
            ("a", 1, 98.0, 200),
            ("s!", 3, 50.0, 200),
            ("b", 13, 98.0, 200),
        ]);
        assert_eq!(after, [(1, 98.0), (3, 50.0), (13, 98.0)]);
        // Nor does it hold the next cycle back, or what was asked for.
        let next = by(&[
            ("a", 1, 98.0, 200),
            ("s!", 3, 50.0, 200),
            ("b", 4, 9.0, 500),
        ]);
        assert_eq!(next, [(1, 98.0), (3, 50.0), (4, 9.0)]);
        let asked = by(&[
            ("a", 1, 98.0, 200),
            ("s!", 3, 50.0, 200),
            ("t!", 4, 97.0, 200),
        ]);
        assert_eq!(asked, [(1, 98.0), (3, 50.0), (4, 97.0)]);
    }

    /// A session's late answer after the sessions that said the new level: what it says was the
    /// level when its request was made, which is not lower than the level now.
    #[test]
    fn a_late_answer_does_not_take_back_what_sessions_said_since() {
        let told = by(&[
            ("a", -1, 98.0, 200),
            ("s!", 0, 50.0, 200),
            ("b", 1, 51.5, 200),
            ("b", 2, 53.0, 200),
            ("b", 3, 54.5, 200),
            ("b", 4, 56.0, 200),
            // Its request was made at minute 0.
            ("c", 4, 50.0, 200),
        ]);
        assert_eq!(told.last(), Some(&(4, 56.0)));
        // Without a fall before.
        let told = by(&[
            ("s!", 0, 50.0, 200),
            ("b", 1, 51.5, 200),
            ("b", 4, 56.0, 200),
            ("c", 4, 50.0, 200),
        ]);
        assert_eq!(told.last(), Some(&(4, 56.0)));
    }

    /// What a session said of a window that has been over for as long as it lasts is no word on
    /// what it says with no date and no time of reset, which is of any cycle: so a belief that
    /// forgot it believes what one that keeps it does. The property below found it, about one
    /// run in six.
    #[test]
    fn what_was_said_of_a_window_long_over_is_not_said_again() {
        let told = said(&[
            ("b", 0, 98.0, 300),
            ("a", 605, 0.0, 0), // b's window ended as long ago as it lasts
            ("b?", 610, 98.0, 0),
        ]);
        let (mut forgets, mut keeps) = (Belief::default(), Belief::keeping_all());
        for one in told {
            assert_eq!(forgets.hear(one, 5 * HOUR_MS), keeps.hear(one, 5 * HOUR_MS));
        }
        // More than was known, and as old as the level it raised.
        let raised = Reading {
            at: UtcMs(605 * MINUTE_MS),
            percent: 98.0,
            resets: None,
        };
        assert_eq!(keeps.level(), Some(raised));
        // What it said of the window that is open is said again.
        let open = by(&[("b", 0, 98.0, 300), ("a", 15, 0.0, 0), ("b?", 20, 98.0, 0)]);
        assert_eq!(open, [(0, 98.0), (15, 0.0)]);
    }

    /// What a belief leaves out as it goes, the levels of long before and what each session
    /// said of windows long over, changes nothing of what it believes.
    #[test]
    fn what_a_belief_forgets_is_never_needed() {
        use proptest::prelude::*;
        let told = (0..60_u8, 0..5_u8, 0..3_u8, 0..4_u8, 0..40_i64);
        let told = proptest::collection::vec(told, 1..120);
        let mut runner = proptest::test_runner::TestRunner::default();
        runner
            .run(&told, |told| {
                let mut at = 0;
                let told: Vec<Told<u8>> = told
                    .iter()
                    .map(|(percent, who, how, cycle, after)| {
                        at += after * 30_000;
                        let asked = *how == 1;
                        Told {
                            who: *who,
                            reading: Reading {
                                at: UtcMs(at),
                                percent: f64::from(*percent) * 1.7,
                                // Mostly one window, now and then the next one, or none.
                                resets: match cycle {
                                    0 | 1 => Some(UtcMs(2 * HOUR_MS)),
                                    2 => Some(UtcMs(4 * HOUR_MS)),
                                    _ => None,
                                },
                            },
                            undated: *how == 2,
                            asked,
                            by_at_most: if asked { 1.0 } else { 2.0 },
                        }
                    })
                    .collect();
                let (mut forgets, mut keeps) = (Belief::default(), Belief::keeping_all());
                for one in told {
                    let heard = forgets.hear(one, 2 * HOUR_MS);
                    prop_assert_eq!(heard, keeps.hear(one, 2 * HOUR_MS));
                }
                Ok(())
            })
            .unwrap();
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
