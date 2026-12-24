//! `diurnal-rate`, 0.9's `DiurnalBurnModel`: how fast a limit fills at each hour of each
//! weekday, learnt from its windows that are over, added up over the hours left. A line drawn
//! at eleven on a Friday night carries the day's pace through a night and a weekend nobody
//! works; this adds little for them.
//!
//! Only the shape is learnt, from every earlier window of the limit, and it leans toward how
//! often anything was used at that hour ([`Activity`]) until a cell has readings enough of its
//! own. How much it fills is then the window's own: one number, its level now against what the
//! shape says of the time so far.
//!
//! The clock is the one on the wall, in the zone asked in: so the hours are the person's.

use pacer_domain::{UtcMs, Zone};

use crate::fits::{self, POLL_MS, Seen};
use crate::spend::{Grid, weekday};
use crate::windows::Window;

/// How many of 0.9's polls a cell needs before it counts as much as the prior: six minutes
/// read.
const PSEUDOCOUNT: f64 = 6.0;
/// What the shape says of the time so far must be at least this share of what it says of the
/// whole window, or the level is no estimate: a couple of percents in a window's first minutes
/// would be made a whole week's pace.
const OBSERVED: f64 = 0.05;
/// It is added up in steps this long, each at the hour of its middle.
const STEP_MS: i64 = 10 * 60_000;
/// How often 0.9 polled a limit while it was read, and what it learnt from: each rise from one
/// poll to the next, as taking that minute, and each poll one more of its cell's count. The
/// readings kept here are those that changed the level, with a poll put back every [`POLL_MS`]
/// between them; one put back can fall a millisecond before the next change, and a rise taken
/// as happening in that millisecond was ten or a thousand times 0.9's. So each stretch between
/// two of them counts as the minutes of polls 0.9 had in it, the rise in the last minute. On
/// a probe of 0.9's polls a minute apart (`learnt_from_a_window_as_0_9_learnt_from_its_polls`)
/// that is as close to what 0.9 learnt as putting a poll back every minute, at a fifth of the
/// points, and closer than a rise counted as taking at least five minutes, which holds any
/// pace to a point every five minutes, or than polls put back that end five minutes before a
/// change, which leave a cell a fifth of 0.9's count, and so lean it five times as hard on the
/// prior ([`PSEUDOCOUNT`] is counted in 0.9's polls).
const POLLED_MS: i64 = 60_000;

/// The rises of the limit's windows that are over, by weekday and hour: added up, and how many.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct Cells {
    sum: Grid,
    count: Grid,
}

impl Cells {
    /// Takes in a window that is over: every rise in it, as 0.9's `rateTable` took in every
    /// rise of a cycle, a fall as a rise of nothing, and not only what came after its last fall
    /// as a fit sees it. Per second, at the hour it was in ([`POLLED_MS`]).
    pub fn learn(&mut self, window: &Window, zone: &Zone) {
        let at = window.end - 1;
        let changes = window.changes();
        let known = &changes[..changes.partition_point(|(when, _)| *when <= at)];
        let mut last: Option<(i64, f64)> = None;
        fits::polled(window, known, at, POLL_MS, |to, is| {
            if let Some((from, was)) = last.replace((to, is)) {
                self.add(zone, from, to, (is - was).max(0.0));
            }
        });
    }

    /// One rise, from `from` to `to`.
    fn add(&mut self, zone: &Zone, from: i64, to: i64, rise: f64) {
        let span = to - from;
        if span <= 0 {
            return;
        }
        let (day, hour) = cell(zone, from + span / 2);
        // Across a stretch nobody read, which no poll was put back in: one rise from the last
        // reading before it to the first after, as 0.9 had it.
        if span > POLL_MS {
            self.sum[day][hour] += rise / (span as f64 / 1000.0);
            self.count[day][hour] += 1.0;
            return;
        }
        self.count[day][hour] += span as f64 / POLLED_MS as f64;
        if rise > 0.0 {
            let (day, hour) = cell(zone, to - (POLLED_MS / 2).min(span / 2));
            self.sum[day][hour] += rise / (POLLED_MS as f64 / 1000.0);
        }
    }

    /// The shape, each cell a mean rise of its own, but leaning toward `prior` where it has
    /// few, both of a mean of one (`DiurnalBurnModel.rateTable`). Even without a prior.
    pub fn shape(&self, prior: Option<&Grid>) -> Grid {
        let mut observed: Grid = [[0.0; 24]; 7];
        let mut populated = vec![];
        for (day, row) in observed.iter_mut().enumerate() {
            for (hour, cell) in row.iter_mut().enumerate() {
                if self.count[day][hour] > 0.0 {
                    *cell = self.sum[day][hour] / self.count[day][hour];
                    populated.push(*cell);
                }
            }
        }
        let mean = match populated.len() {
            0 => 0.0,
            many => populated.iter().fold(0.0, |sum, it| sum + it) / many as f64,
        };
        if mean > 0.0 {
            for cell in observed.iter_mut().flatten() {
                *cell /= mean;
            }
        }
        let prior = normalized(prior);
        let mut shape: Grid = [[0.0; 24]; 7];
        for (day, row) in shape.iter_mut().enumerate() {
            for (hour, cell) in row.iter_mut().enumerate() {
                let n = self.count[day][hour];
                let trusted = n / (n + PSEUDOCOUNT);
                let own = if n > 0.0 { observed[day][hour] } else { 0.0 };
                *cell = trusted * own + (1.0 - trusted) * prior[day][hour];
            }
        }
        shape
    }
}

/// Of a mean of one: the same everywhere where there is none, or it is all nought.
fn normalized(prior: Option<&Grid>) -> Grid {
    let even = [[1.0; 24]; 7];
    let Some(prior) = prior else {
        return even;
    };
    let mean = prior.iter().flatten().fold(0.0, |sum, it| sum + it) / (7.0 * 24.0);
    if mean <= 0.0 {
        return even;
    }
    prior.map(|row| row.map(|cell| cell / mean))
}

/// The weekday, 0 for Sunday, and the hour on the wall at `at`.
fn cell(zone: &Zone, at: i64) -> (usize, usize) {
    let at = UtcMs(at);
    (
        weekday(zone.day_of(at)),
        (zone.minute_of_day(at) / 60) as usize,
    )
}

/// What `shape` adds up to from `from` to `to`, in steps of [`STEP_MS`], each at the hour of
/// its middle; per second.
fn integrate(shape: &Grid, zone: &Zone, from: i64, to: i64) -> f64 {
    let mut total = 0.0;
    let mut at = from;
    while at < to {
        let step = STEP_MS.min(to - at);
        let (day, hour) = cell(zone, at + step / 2);
        total += shape[day][hour] * (step as f64 / 1000.0);
        at += STEP_MS;
    }
    total
}

/// A window's own pace by a shape: one number, its level now against what the shape says of
/// the time so far.
pub(crate) struct Fitted<'a> {
    shape: &'a Grid,
    zone: &'a Zone,
    /// Now, and the level then.
    origin: i64,
    base: f64,
    pace: f64,
}

impl Fitted<'_> {
    /// Where it is at `at`: no lower than now, before now.
    pub fn at(&self, at: i64) -> f64 {
        if at <= self.origin {
            return self.base;
        }
        self.base + self.pace * integrate(self.shape, self.zone, self.origin, at)
    }
}

/// Of `seen` by `shape`. Nothing where nothing is used yet, where the shape says nothing of
/// the time so far, or too little of it to tell this window's pace by.
pub(crate) fn fit<'a>(shape: &'a Grid, zone: &'a Zone, seen: &Seen) -> Option<Fitted<'a>> {
    let (now, resets) = (seen.now_ms, seen.resets_ms);
    if seen.used <= 0.0 {
        return None;
    }
    let observed = integrate(shape, zone, seen.start_ms, now);
    if observed <= 0.0 {
        return None;
    }
    let full = integrate(shape, zone, seen.start_ms, resets);
    if full <= 0.0 || observed < full * OBSERVED {
        return None;
    }
    Some(Fitted {
        shape,
        zone,
        origin: now,
        base: seen.used,
        pace: seen.used / observed,
    })
}

/// Where the window ends, by `shape`, as 0.9 showed it.
pub(crate) fn at_reset(shape: &Grid, zone: &Zone, seen: &Seen) -> Option<f64> {
    let fitted = fit(shape, zone, seen)?;
    let value = fitted.at(seen.resets_ms).max(seen.used).min(100.0);
    value.is_finite().then_some(value)
}

#[cfg(test)]
mod tests;
