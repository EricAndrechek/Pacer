//! Where a limit will stand when it resets, worked out from what this person's limits did
//! before: a pure function of facts and the clock, which stores nothing.
//!
//! **Past moments** (design A of the study behind it). Finished windows of the same limit are
//! looked at the same share of the window. Each is weighed by how much it looked like now:
//! the share gone, the level, how much it rose lately, and for a window shorter than a day the
//! hour on the clock. Newer windows count more, and those of the person's other accounts less.
//! The net is widened until about a dozen moments' worth are in it, twice at most: past that,
//! moments that do not look like now say less than none. The answer is the middle of "the
//! level now, and what was added after each of them", never under the level and never over the
//! whole limit. From half the window on, more and more of the pace of its last tenth is taken
//! in, all of it at the end: what a window does near its end, the moments of other weeks say
//! least well.
//!
//! **Past moments in money**, when what was spent on what a limit counts is known
//! ([`Series::with_spend`]): what was still spent after moments like now, turned into points
//! at the rate the window open now paid so far, early on mostly that of the windows before.
//! When a limit is made larger for a while, that rate follows within the window. Where it
//! cannot be told ([`Instead`]: nothing known of spending, too little of it yet, or a level
//! that rose far faster or slower than spending did before, as when it is used where this
//! computer does not see), they say what the rules that go by points say.
//!
//! **Chosen by record.** That, past moments alone, the two in money, "ends where my last
//! eight ended", "stays where it is" and the average pace are each scored at every moment of
//! every window of the same length that is over. Of the moments near this share of the
//! window, each weighed by how much it looked like now and the newest counting most, the rule
//! that missed least is picked. The pick is said where picking has missed less so far than the
//! first of them, near this share of the window; elsewhere, the first. One person uses up each
//! login before the next, another never comes near the end of one: the record tells which,
//! and nothing here names either.
//!
//! With nothing to go by, it is the pace so far, said as such. In the first tenth of a window
//! nothing is said, as too little has happened to tell one window from another.
//!
//! No window is named here. Everything is a share of the window's own length, so a limit of
//! hours, of a week, of one model or of a calendar day is the same code.
//!
//! The range is the rule's own: the narrowest one that would have held so much of its earlier
//! misses at that share of the window, the newer counting more, once there are enough of
//! them. How much follows how often its ranges held so far, so that four in five did.

mod rules;
mod spend;
mod table;
mod windows;

#[cfg(test)]
mod tests;

use pacer_domain::{UtcMs, Zone};

pub use rules::{Answer, CHOSEN_FROM, Instead, Rule};
pub use spend::Spend;
pub use table::Moment;
pub use windows::Series;

use crate::table::Walk;
use crate::windows::Mark;

const MINUTE_MS: i64 = 60_000;
const DAY_MS: i64 = 24 * 60 * MINUTE_MS;

// The constants, chosen on 2026-12-22 and 23 (UTC) on a copy of history made on 2026-12-22.
// Every window that reset before 2026-12-23 00:00 UTC was seen while they were chosen, so only
// windows that reset after that prove anything.

/// From when on they count as proof.
pub const FROZEN: UtcMs = UtcMs(1_797_984_000_000);

/// Nothing is said in the first tenth of a window.
const FIRST: f64 = 0.1;
/// Snapshots of a finished window at each twelfth of it.
const GRID: usize = 12;
/// Past moments are looked at within this much of now's share of the window.
const BAND: f64 = 0.08;
/// How many moments' worth the net is widened to.
const WANTED: f64 = 12.0;
/// How far apart, in percents of the limit and in hours, two moments still look alike.
const LEVEL_POINTS: f64 = 6.0;
const RISE_POINTS: f64 = 3.0;
const HOURS_APART: f64 = 2.0;
/// "Lately": the last tenth of the window.
const RECENT: f64 = 0.1;
/// The net is this much wider at each step, and is widened so many times at most. With no
/// end to it, weekly limits missed by twice as much: they mostly end full, and the moments
/// that ended full from far below now said that this one would too.
const WIDER: f64 = 1.5;
const STEPS: i32 = 2;
/// The pace of the last tenth is taken in from this share of the window on.
const RECENT_FROM: f64 = 0.5;
/// A window counts half as much as one that ended so many windows of its limit later. By
/// count, not by time: measured on 2026-12-22, ageing by time missed more for 5-hour limits
/// at every half-life tried, and so did ageing an account's windows by how long it rested.
/// So the last windows of an account nobody used for months count as if they were recent.
const HALF_LIFE: f64 = 24.0;
/// Windows of a limit that so many half-lives of newer ones followed count for less than a
/// thousandth, and are not looked at: so an answer takes as long after years as after months.
const LOOKED_AT: f64 = 10.0;
/// What a window of another account of the same person counts.
const OTHER_ACCOUNT: f64 = 0.3;
/// "Ends where my last eight ended."
const LAST: usize = 8;
/// The chooser goes by the misses within this much of now's share of the window, and only
/// once there are so many of them.
const CHOOSER_BAND: f64 = 0.25;
const RECORD: usize = 12;
/// What the pick goes by counts half as much every so many windows of its limit, and it
/// picks once there are so many moments' worth like now. Chosen on 2026-12-22, with the
/// rest frozen: 4 to 6 windows, and 3 moments' worth, did as well as each other.
const PICK_HALF_LIFE: f64 = 6.0;
const PICK_MASS: f64 = 3.0;
/// The range: what share of the earlier misses it holds, from how many on, and of how many
/// at most, the newest. Of those of moments that rose lately, or did not, as now, once there
/// are enough of them: a limit nobody is using misses little.
const RANGE_HOLDS: f64 = 0.8;
const RANGE_MISSES: usize = 40;
const MOST_MISSES: usize = 200;
/// How far one moment's range holding, or not, moves how much the next ranges hold. Chosen on
/// 2026-12-22: 0.005 to 0.02 held 80–85% on every kind of limit in both stretches of history.
const RANGE_GAIN: f64 = 0.01;

/// The spend rules, chosen on 2026-12-22 while every limit of the history they were chosen on
/// was doubled for a while (from 2026-12-21). The rate of the windows before counts for so
/// many points' worth against what the window open now paid so far, and is of so many of the
/// newest windows of the limit that anything was spent in.
const PRIOR_POINTS: f64 = 10.0;
const RATE_WINDOWS: usize = 4;
/// Once the level rose so much, a rate more than so many times that of the windows before, or
/// less than its share, says that what is used is not all seen here: another computer, the
/// chat, or requests counted to another account. A plan made twice as large, or half, is not
/// that.
const CHECK_POINTS: f64 = 10.0;
const JUMP: f64 = 3.0;

/// What [`forecast`] answers with.
pub const KEPT: Rule = Rule::Chosen;

/// Where a limit will stand at its reset.
#[derive(Debug, Clone, PartialEq)]
pub struct Forecast {
    /// In percent of the limit.
    pub at_reset: f64,
    pub resets: UtcMs,
    /// The rule it went by: [`Rule::Pace`] while nothing else is known, "at this pace".
    pub by: Rule,
    /// Four in five of the moments so far were within theirs. Once there are enough earlier
    /// misses at this share of the window.
    pub range: Option<(f64, f64)>,
    /// Everything that every rule said.
    pub answer: Answer,
}

/// Of the window of `asked` that is open at `now`: nothing when none is, in its first tenth, or
/// when it was never read. `others` are the same person's other limits of the same kind, the
/// same limit of another account. Only what was known at `now` counts: readings dated later,
/// and windows that end later, are as if they were not there. Windows not as long as the
/// open one are left out.
///
/// It goes through the whole history each time: about a quarter of a second for a 5-hour limit
/// of six accounts' last few months, some fifteen seconds for two years of six used day and
/// night. Whoever asks more than once keeps a [`History`], and takes it on.
pub fn forecast(asked: &Series, others: &[Series], zone: &Zone, now: UtcMs) -> Option<Forecast> {
    let length_ms = asked.open_at(now.0)?.length_ms;
    let mut all = vec![asked];
    all.extend(others);
    History::new(&all, length_ms, zone, now).forecast(&all, 0, zone, now)
}

/// What the rules go by for one kind of limit, the same limit of a person's accounts: made
/// once, then asked as often as wanted, and taken on as time goes by.
///
/// It is of the series it was made of, in that order: given others, or the same in another
/// order, or one more, it answers nothing and [`update`](Self::update) refuses, and a new one
/// is to be made. Readings are taken to come in the order they are dated: one dated before it
/// was made that is heard after wants a new one too, as it changes what was known then.
///
/// It keeps only what an answer can still look at, so what it holds stops growing once each
/// limit has that many windows behind it: measured on 2026-12-22, 0.5 MB for the 5-hour
/// limits of six accounts' last few months, and 1 MB after two years of six used day and
/// night (47 MB when it kept everything).
pub struct History {
    walk: Walk,
    /// Of each series, as it was when last walked.
    marks: Vec<Mark>,
}

impl History {
    /// Of `series` up to `now`, for windows `length_ms` long: those of other lengths are left
    /// out.
    pub fn new(series: &[&Series], length_ms: i64, zone: &Zone, now: UtcMs) -> Self {
        let mut walk = Walk::new(series.len(), length_ms);
        walk.to(series, zone, now.0);
        Self {
            marks: marks(series, walk.until()),
            walk,
        }
    }

    /// Whether it answers at `now`, for the same `series` with whatever was read since: they
    /// are those it was made of, no window of them ended between, and `now` is not before.
    pub fn holds(&self, series: &[&Series], now: UtcMs) -> bool {
        let (made, length_ms) = (self.walk.until(), self.walk.table.length_ms());
        now.0 >= made
            && self.is_of(series)
            && !series
                .iter()
                .any(|one| one.ended_between(length_ms, made, now.0))
    }

    /// Takes it on to `now`, as if it had been made then: only what happened since is walked.
    /// False, and nothing changed, for other series or a `now` before it was made.
    pub fn update(&mut self, series: &[&Series], zone: &Zone, now: UtcMs) -> bool {
        if now.0 < self.walk.until() || !self.is_of(series) {
            return false;
        }
        self.walk.to(series, zone, now.0);
        self.marks = marks(series, self.walk.until());
        true
    }

    fn is_of(&self, series: &[&Series]) -> bool {
        series.len() == self.marks.len()
            && series
                .iter()
                .zip(&self.marks)
                .all(|(one, mark)| one.mark(self.walk.until()) == *mark)
    }

    /// Of `series[asked]`, as [`forecast`] has it. Nothing as well when it no longer
    /// [holds](Self::holds), or when the window open is not of its length.
    pub fn forecast(
        &self,
        series: &[&Series],
        asked: usize,
        zone: &Zone,
        now: UtcMs,
    ) -> Option<Forecast> {
        if !self.holds(series, now) {
            return None;
        }
        let length_ms = self.walk.table.length_ms();
        let window = series.get(asked)?.open_at(now.0)?;
        if window.length_ms != length_ms {
            return None;
        }
        let spend = series.get(asked)?.spend();
        let state = rules::Now::of(window, spend, now.0, length_ms, zone)?;
        let answer = rules::answer(&self.walk.table, asked, &state);
        let kept = if answer.day_one { Rule::Pace } else { KEPT };
        Some(Forecast {
            at_reset: answer.of(kept),
            resets: UtcMs(state.resets),
            by: if kept == Rule::Chosen {
                answer.chosen
            } else {
                kept
            },
            range: answer.range(kept).filter(|_| !answer.day_one),
            answer,
        })
    }

    /// What it takes, in bytes.
    pub fn bytes(&self) -> usize {
        self.walk.table.bytes()
    }
}

fn marks(series: &[&Series], at: i64) -> Vec<Mark> {
    series.iter().map(|one| one.mark(at)).collect()
}

/// How many past moments and windows a walk to the end of `series` weighed, for a test.
#[cfg(test)]
pub(crate) fn weighed(series: &[Series], zone: &Zone) -> usize {
    let all: Vec<&Series> = series.iter().collect();
    let until = all.iter().filter_map(|one| one.last_heard()).max();
    let mut walk = Walk::new(all.len(), series[0].length_ms());
    walk.to(&all, zone, until.unwrap_or(i64::MIN));
    walk.table.weighed.get()
}

/// Every moment of every finished window of `series`, the same limit of a person's accounts,
/// and what each rule said then from what was known then. Windows not as long as the newest
/// of the first are left out. Also what the windows and the table took in the end, in bytes.
pub fn replay(series: &[Series], zone: &Zone) -> (Vec<Moment>, usize) {
    let Some(length_ms) = series.first().map(Series::length_ms) else {
        return (vec![], 0);
    };
    let all: Vec<&Series> = series.iter().collect();
    let until = all.iter().filter_map(|one| one.last_heard()).max();
    let mut walk = Walk::new(all.len(), length_ms);
    let moments = walk.to(&all, zone, until.unwrap_or(i64::MIN));
    let windows: usize = all.iter().map(|one| one.bytes()).sum();
    (moments, walk.table.bytes() + windows)
}
