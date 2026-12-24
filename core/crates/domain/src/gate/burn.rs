//! How fast a limit fills, from its readings (B1 to B4).

use super::told::LONGEST_ANSWER_MS;
use super::{MINUTE_MS, SECOND_MS};
use crate::{UtcMs, same_cycle};

/// How much of a limit was used at one moment.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reading {
    pub at: UtcMs,
    pub percent: f64,
    pub resets: Option<UtcMs>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Burn {
    /// Over the past half hour, or between ticks further back (B1, B2). `None` when
    /// nothing can be said; 0 when the limit was watched and did not move.
    pub half_hour: Option<f64>,
    /// Over the 10 minutes up to the newest reading (B3).
    pub ten_minutes: Option<f64>,
    /// For how many seconds it has been read without a gap.
    pub read_for: Option<i64>,
    /// How many seconds can pass before the next reading, as far as the last half
    /// hour shows. Between one and five minutes.
    pub read_every: i64,
}

const HALF_HOUR_MS: i64 = 30 * MINUTE_MS;
const TEN_MINUTES_MS: i64 = 10 * MINUTE_MS;
/// Readings further apart say nothing about what happened between them.
const GAP_MS: i64 = 30 * MINUTE_MS;
/// Over less time a whole point is mostly the moment it was looked at.
const SHORTEST_MS: i64 = 5 * MINUTE_MS;
/// A climb of one point can be two readings on either side of it.
const CLIMB: f64 = 2.0;

/// The longest a limit goes unread while something reads it, and what is assumed
/// when nothing is known.
pub(super) const SLOWEST_READ: i64 = 300;
/// A go is obeyed for at least this long (V3), whatever is read meanwhile.
const FASTEST_READ: i64 = 60;

/// How far back [`burn`] looks: a tenth of the window, as a week moves slowly.
pub fn reach_ms(length_ms: i64) -> i64 {
    HALF_HOUR_MS.max(length_ms / 10)
}

/// `readings` are those of one limit, oldest first.
pub fn burn(readings: &[Reading], now: UtcMs, length_ms: i64) -> Burn {
    let within = since(readings, UtcMs(now.0 - reach_ms(length_ms)));
    let run = unbroken(within);
    Burn {
        half_hour: half_hour(&this_cycle(run, length_ms), now),
        ten_minutes: ten_minutes(readings, now, length_ms),
        read_for: run
            .first()
            .zip(run.last())
            .map(|(first, last)| (last.at.0 - first.at.0) / SECOND_MS),
        read_every: longest_gap(since(run, UtcMs(now.0 - HALF_HOUR_MS))),
    }
}

fn since(readings: &[Reading], from: UtcMs) -> &[Reading] {
    &readings[readings.partition_point(|reading| reading.at < from)..]
}

/// The last readings that follow each other without a gap.
fn unbroken(readings: &[Reading]) -> &[Reading] {
    let gap = |pair: &[Reading]| pair[1].at.0 - pair[0].at.0 > GAP_MS;
    let cut = readings.windows(2).rposition(gap);
    &readings[cut.map_or(0, |before| before + 1)..]
}

/// The last readings that are of the window that is open now (B4), each as it would be had
/// nothing been given back since.
///
/// A fall is a reset, unless both readings say when their window resets and it is the same
/// moment: then some of the limit was given back, and it fills on as fast as it did. What came
/// before is moved up to the reading after the fall and down by what fell, so that the stretch
/// in which it fell is left out: what was used in it is not known, and the step is no rate,
/// never one below nothing.
///
/// What rose after a fall within the time an answer can take, and fell again, was an answer
/// from before it that came late ([`without_late`]): only what fell in all is given back.
fn this_cycle(readings: &[Reading], length_ms: i64) -> Vec<Reading> {
    let readings = without_late(&readings[cycle_start(readings, length_ms)..]);
    // Given back since, and the stretches it was given back in.
    let (mut back, mut left_out) = (0.0, 0);
    let mut kept = readings.clone();
    for (nth, pair) in readings.windows(2).enumerate().rev() {
        let (earlier, later) = (pair[0], pair[1]);
        if earlier.percent > later.percent {
            back += earlier.percent - later.percent;
            left_out += later.at.0 - earlier.at.0;
        }
        kept[nth] = Reading {
            at: UtcMs(earlier.at.0 + left_out),
            percent: earlier.percent - back,
            ..earlier
        };
    }
    kept
}

/// Where the readings of the window that is open now begin.
fn cycle_start(readings: &[Reading], length_ms: i64) -> usize {
    let Some(newest) = readings.last() else {
        return 0;
    };
    let mut cycle = newest.resets;
    for later in (1..readings.len()).rev() {
        let earlier = readings[later - 1];
        if let Some(resets) = earlier.resets {
            let over = resets <= newest.at;
            if over || cycle.is_some_and(|cycle| !same_cycle(Some(resets), cycle, length_ms)) {
                return later;
            }
            cycle = cycle.or(Some(resets));
        }
        if earlier.percent > readings[later].percent {
            let ends = earlier.resets.zip(readings[later].resets);
            if !ends.is_some_and(|(earlier, later)| same_cycle(Some(earlier), later, length_ms)) {
                return later;
            }
        }
    }
    0
}

/// Of the readings of one window, without what rose after a fall and fell again, where the
/// highest of it came within [`LONGEST_ANSWER_MS`] of the fall: so soon after it, that was an
/// answer to a request made before it. So a fall, a late answer as high as before and the
/// fall again are one fall, of what fell in all, and never a climb.
fn without_late(readings: &[Reading]) -> Vec<Reading> {
    let mut kept: Vec<Reading> = Vec::with_capacity(readings.len());
    // Where the last fall ended.
    let mut low: Option<usize> = None;
    for reading in readings {
        let Some(last) = kept.last().copied() else {
            kept.push(*reading);
            continue;
        };
        if reading.percent < last.percent {
            let is_late = low.is_some_and(|low| last.at.0 - kept[low].at.0 < LONGEST_ANSWER_MS);
            if let Some(low) = low.filter(|_| is_late) {
                kept.truncate(low + 1);
            }
            // A fall from where the one before ended, if it is one.
            let fell = kept
                .last()
                .is_some_and(|last| reading.percent < last.percent);
            kept.push(*reading);
            if fell {
                low = Some(kept.len() - 1);
            }
            continue;
        }
        kept.push(*reading);
    }
    kept
}

fn half_hour(cycle: &[Reading], now: UtcMs) -> Option<f64> {
    let from = UtcMs(now.0 - HALF_HOUR_MS);
    let newest = cycle.last().filter(|newest| newest.at >= from)?;
    if newest.resets.is_some_and(|resets| resets <= now) {
        return None;
    }
    climb(since(cycle, from)).or_else(|| between_ticks(cycle))
}

fn ten_minutes(readings: &[Reading], now: UtcMs, length_ms: i64) -> Option<f64> {
    let newest = readings.last()?;
    let reset = newest.resets.is_some_and(|resets| resets <= now);
    if reset || newest.at.0 < now.0 - TEN_MINUTES_MS {
        return None;
    }
    let recent = since(readings, UtcMs(newest.at.0 - TEN_MINUTES_MS));
    climb(&this_cycle(unbroken(recent), length_ms))
}

/// First to last, when that is enough of a climb over enough time.
fn climb(readings: &[Reading]) -> Option<f64> {
    let (first, last) = (readings.first()?, readings.last()?);
    let enough = last.percent - first.percent >= CLIMB && last.at.0 - first.at.0 >= SHORTEST_MS;
    enough.then(|| rate(first, last))
}

/// Of a limit that moves by a point now and then: from one tick to a later one (B2).
fn between_ticks(cycle: &[Reading]) -> Option<f64> {
    let (first, newest) = (cycle.first()?, cycle.last()?);
    if newest.at.0 - first.at.0 < SHORTEST_MS {
        return None;
    }
    let ticks: Vec<_> = cycle
        .windows(2)
        .filter(|pair| pair[1].percent > pair[0].percent)
        .map(|pair| &pair[1])
        .collect();
    let Some(last) = ticks.last() else {
        return Some(0.0);
    };
    let apart = |tick: &&&Reading| last.at.0 - tick.at.0 >= SHORTEST_MS;
    let start = ticks
        .iter()
        .rfind(|tick| apart(tick) && last.percent - tick.percent >= CLIMB)
        .or_else(|| ticks.iter().find(apart));
    let climbed = start.map_or_else(|| rate(first, newest), |start| rate(start, last));
    // Had it gone on as fast, another point would have shown by now.
    let held = newest.at.0 - last.at.0;
    Some(if held > 0 {
        climbed.min(per_hour(1.0, held))
    } else {
        climbed
    })
}

fn rate(from: &Reading, to: &Reading) -> f64 {
    per_hour(to.percent - from.percent, to.at.0 - from.at.0)
}

/// Without what is left over of a division: 40 points an hour are not 40.000000001, as
/// that can be a point less of a safe limit.
fn per_hour(points: f64, ms: i64) -> f64 {
    (points / (ms as f64 / 3_600_000.0) * 1e6).round() / 1e6
}

fn longest_gap(run: &[Reading]) -> i64 {
    let gaps = run.windows(2).map(|pair| pair[1].at.0 - pair[0].at.0);
    gaps.max().map_or(SLOWEST_READ, |gap| {
        (gap / SECOND_MS).clamp(FASTEST_READ, SLOWEST_READ)
    })
}

#[cfg(test)]
mod tests;
