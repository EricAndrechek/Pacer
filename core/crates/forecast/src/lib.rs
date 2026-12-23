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
//! With nothing to go by, it is the pace so far, said as such. In the first tenth of a window
//! nothing is said, as too little has happened to tell one window from another.
//!
//! No window is named here. Everything is a share of the window's own length, so a limit of
//! hours, of a week, of one model or of a calendar day is the same code.
//!
//! The range is the rule's own: the narrowest one that would have held four in five of its
//! earlier misses at that share of the window, once there are enough of them.

mod rules;
mod table;
mod windows;

#[cfg(test)]
mod tests;

use pacer_domain::{UtcMs, Zone};

pub use rules::{Answer, Rule};
pub use table::Moment;
pub use windows::Series;

use crate::table::Table;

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
/// A window counts half as much as one that ended so many windows of its limit later.
const HALF_LIFE: f64 = 24.0;
/// What a window of another account of the same person counts.
const OTHER_ACCOUNT: f64 = 0.3;
/// "Ends where my last eight ended."
const LAST: usize = 8;
/// The chooser goes by the misses within this much of now's share of the window, and only
/// once there are so many of them: first this limit's own, else those of its kind.
const CHOOSER_BAND: f64 = 0.25;
const RECORD: usize = 12;
/// The range: what share of the earlier misses it holds, from how many on, and of how many
/// at most, the newest. Of those of moments that rose lately, or did not, as now, once there
/// are enough of them: a limit nobody is using misses little.
const RANGE_HOLDS: f64 = 0.8;
const RANGE_MISSES: usize = 40;
const MOST_MISSES: usize = 200;

/// The rule that [`forecast`] answers with: it missed least in the replay, though by little.
pub const KEPT: Rule = Rule::PastAndRecent;

/// Where a limit will stand at its reset.
#[derive(Debug, Clone, PartialEq)]
pub struct Forecast {
    /// In percent of the limit.
    pub at_reset: f64,
    pub resets: UtcMs,
    /// [`Rule::Pace`] while nothing else is known: "at this pace".
    pub by: Rule,
    /// Four in five of the rule's earlier misses at this share of the window would have been
    /// within it. Once there are enough of them.
    pub range: Option<(f64, f64)>,
    /// Everything that every rule said.
    pub answer: Answer,
}

/// Of the window of `asked` that is open at `now`: nothing when none is, in its first tenth, or
/// when it was never read. `others` are the same person's other limits of the same kind, the
/// same limit of another account. Only what was known at `now` counts: readings dated later,
/// and windows that end later, are as if they were not there.
///
/// It goes through the whole history each time. Whoever asks often keeps a [`History`].
pub fn forecast(asked: &Series, others: &[Series], zone: &Zone, now: UtcMs) -> Option<Forecast> {
    let mut all = vec![asked];
    all.extend(others);
    History::new(&all, zone, now).forecast(&all, 0, zone, now)
}

/// What the rules go by for one kind of limit, as it was at one moment: made once, and then
/// asked as often as wanted until another window of them ends.
pub struct History {
    table: Table,
    made_at: i64,
}

impl History {
    /// Of `series`, limits of one kind: those not as long as the first are left out.
    pub fn new(series: &[&Series], zone: &Zone, now: UtcMs) -> Self {
        let (table, _) = table::walk(&of_length(series), zone, now.0);
        Self {
            table,
            made_at: now.0,
        }
    }

    /// Whether it still holds at `now`, for the same `series` with whatever was read since:
    /// no window of them ended between, and `now` is not before it was made.
    pub fn holds(&self, series: &[&Series], now: UtcMs) -> bool {
        let ended = |window: &windows::Window| (self.made_at + 1..=now.0).contains(&window.end);
        now.0 >= self.made_at
            && !of_length(series)
                .iter()
                .any(|one| one.windows().iter().any(ended))
    }

    /// Of `series[asked]`, as [`forecast`] has it. Nothing as well when it no longer
    /// [holds](Self::holds).
    pub fn forecast(
        &self,
        series: &[&Series],
        asked: usize,
        zone: &Zone,
        now: UtcMs,
    ) -> Option<Forecast> {
        let length = series.first()?.length_ms();
        let one = series.get(asked).filter(|one| one.length_ms() == length)?;
        if !self.holds(series, now) {
            return None;
        }
        // Its place among those of the right length, as the table has them.
        let place = series[..asked]
            .iter()
            .filter(|other| other.length_ms() == length)
            .count();
        let window = one.open_at(now.0)?;
        let state = rules::Now::of(window, now.0, length, zone)?;
        let answer = rules::answer(&self.table, place, &state);
        let by = if answer.day_one { Rule::Pace } else { KEPT };
        Some(Forecast {
            at_reset: answer.of(by),
            resets: UtcMs(state.resets),
            by,
            range: answer.range(by).filter(|_| !answer.day_one),
            answer,
        })
    }

    /// What it takes, in bytes.
    pub fn bytes(&self) -> usize {
        self.table.bytes()
    }
}

fn of_length<'a>(series: &[&'a Series]) -> Vec<&'a Series> {
    let length = series.first().map(|first| first.length_ms());
    series
        .iter()
        .copied()
        .filter(|one| Some(one.length_ms()) == length)
        .collect()
}

/// Every moment of every finished window of `series`, limits of one kind, and what each rule
/// said then from what was known then. Those that are not as long as the first are left out.
/// Also what the windows and the table took in the end, in bytes.
pub fn replay(series: &[Series], zone: &Zone) -> (Vec<Moment>, usize) {
    let length_ms = series.first().map(Series::length_ms);
    let (places, all): (Vec<usize>, Vec<&Series>) = series
        .iter()
        .enumerate()
        .filter(|(_, one)| Some(one.length_ms()) == length_ms)
        .unzip();
    let until = all.iter().filter_map(|one| one.last_heard()).max();
    let (table, mut moments) = table::walk(&all, zone, until.unwrap_or(i64::MIN));
    for moment in &mut moments {
        moment.series = places[moment.series];
    }
    let windows: usize = all.iter().map(|one| one.bytes()).sum();
    (moments, table.bytes() + windows)
}
