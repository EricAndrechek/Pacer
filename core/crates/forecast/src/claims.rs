//! Whether what the limit forecast says is to be shown, by the record of what it said
//! before. Nothing here changes what it says.
//!
//! **Better than the average pace.** The average pace so far, carried on to the reset, is what
//! a pace chart's even-pace line shows already: where the forecast has not missed less than
//! that near this share of the window, it tells nobody anything more. So it is shown only where
//! what it said at the moments of the grid near this share, of the same limit, missed less than
//! the average pace by [`MARGIN`] of what that missed, once there are [`ENOUGH_MOMENTS`] of
//! them. Each counts as in the rest of the record: half as much for every [`HALF_LIFE`] windows
//! of the limit that ended after it.
//!
//! Of the limit's own windows, and not of every account's as the chooser's guard goes by: a
//! limit that has no windows any more keeps its record at its full weight, as it ages only as
//! its own windows end. Measured on 2026-12-23 on the owner's history, with the margin and the
//! counts chosen on the windows that reset before 2026-11-20 and tried on those after: of every
//! account's, the 5-hour forecasts after then were all shown, and missed 10% more than the
//! average pace; of its own, 31% were, and missed 9% less, and those it held back 17% more.
//!
//! A margin of a tenth: a tie, or a sliver, is not better. On the windows after 2026-11-20 a
//! twentieth showed 5-hour forecasts that missed 2% less than the pace, and none 4% more. On
//! those before, a tenth held back 2 to 11 in a hundred moments more than a twentieth did, and
//! what was shown missed 22% to 53% less than the pace, by kind of limit. Of a limit with too
//! little of its own record, nothing is shown: the others' is where the 5-hour forecasts
//! after 2026-11-20 were shown wrongly.
//!

use crate::rules::{Answer, Now, Rule};
use crate::table::Table;
use crate::{CHOOSER_BAND, HALF_LIFE, KEPT, RECORD};

/// Near this share of the window: as near as the chooser looks.
const NEAR: f64 = CHOOSER_BAND;
/// Less than the average pace by so much of what that missed.
pub const MARGIN: f64 = 0.1;
/// So many moments' worth near this share, as many as the chooser wants: two windows' worth.
const ENOUGH_MOMENTS: f64 = RECORD as f64;

/// What the record says of what the forecast says near this share of the window, of the same
/// limit: each moment counting half as much for every [`HALF_LIFE`] windows of the limit that
/// ended after it, as its misses do.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Score {
    /// How many moments' worth.
    pub moments: f64,
    /// What was said missed by, and what the average pace said, added up, in points.
    pub missed: f64,
    pub pace_missed: f64,
}

impl Score {
    /// What is said missed less than the average pace, by [`MARGIN`], with enough to go by.
    pub fn beats_pace(&self) -> bool {
        self.beats_pace_by(MARGIN)
    }

    /// By another margin: for a study.
    pub fn beats_pace_by(&self, margin: f64) -> bool {
        self.enough() && self.missed < (1.0 - margin) * self.pace_missed
    }

    /// Enough moments near this share to tell.
    pub fn enough(&self) -> bool {
        self.moments >= ENOUGH_MOMENTS
    }
}

/// Why what is said is not to be shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Withheld {
    /// It missed no less than the average pace near this share of the window, by [`MARGIN`].
    NoBetterThanPace,
}

impl Answer {
    /// Why what [`KEPT`] says is not to be shown, if it is not.
    pub fn withheld(&self) -> Option<Withheld> {
        (!self.score.beats_pace()).then_some(Withheld::NoBetterThanPace)
    }
}

/// Of one limit at one moment of the grid: how many moments' worth there are, the misses
/// being in the table already. Added up as its windows end.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct Tally {
    /// The place of the window last added, among those of its limit.
    nth: u32,
    moments: f64,
}

impl Tally {
    /// One moment of window `nth` of its limit.
    pub fn add(&mut self, nth: u32) {
        let kept = 0.5_f64.powf(f64::from(nth - self.nth) / HALF_LIFE);
        self.moments = self.moments * kept + 1.0;
        self.nth = nth;
    }

    /// As they count once `count` windows of the limit are over.
    fn as_of(&self, count: u32) -> f64 {
        let newest = count.saturating_sub(1).max(self.nth);
        self.moments * 0.5_f64.powf(f64::from(newest - self.nth) / HALF_LIFE)
    }
}

/// What the record of limit `series` says near `now`'s share of the window.
pub(crate) fn score(table: &Table, series: usize, now: &Now) -> Score {
    let count = table.count(series);
    let mut score = Score::default();
    for nth in Table::moments_near(now.share, NEAR) {
        let misses = table.misses_at(series, nth).as_of(count);
        score.missed += misses[KEPT.index()];
        score.pace_missed += misses[Rule::Pace.index()];
        score.moments += table.tally_at(series, nth).as_of(count);
    }
    score
}
