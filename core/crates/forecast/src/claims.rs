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
//! **"May hit the limit".** A point at the reset that is shown as 100 at a tenth, of a limit not
//! reached yet, says that it will be reached before it resets: a warning. It is made only where
//! such claims of the same limit near this share of the window, counted the same way, were right
//! at least [`RIGHT`] of the time, once there are [`ENOUGH_CLAIMS`] of them: right where a
//! reading of that window said afterwards that it was reached, all of it used or requests
//! refused. Where such a point is not backed so, it is not shown either. On the owner's history
//! two claims in three would not have been right: 5-hour limits were reached after half of
//! them, weekly ones after a fifth, most of the others left at 98% or 99%.
//!
//! Six claims' worth: with three, the claims made on the windows before 2026-11-20 were right 4
//! times in 10; with six, none was made there, and 5 in 7 were right after.
//!
//! **The time to it**, of a limit of any length, is when the pace of the last tenth of the
//! window reaches the limit. It is said only where, of the claims of this limit near this
//! share that were right, [`TIMED`] crossed within [`WITHIN`] of the time said, or
//! [`WITHIN_MS`]. On the owner's history 42% of the 5-hour ones did: half were off by more than
//! 15 minutes, of a median 42 to go.
//!
//! A share of the time said, as "in 3 days" claims less than "in 40 minutes" does: a quarter of
//! it is 18 hours either way of a crossing 3 days off, and 10 minutes of one 40 minutes off.
//! Shown in whole days, "in 3 days" already says 2½ to 3½, a sixth either way: a quarter is a
//! little looser than that.

use crate::rules::{Answer, Now, Rule};
use crate::table::Table;
use crate::windows::FULL;
use crate::{CHOOSER_BAND, HALF_LIFE, KEPT, RECENT, RECORD};

/// Near this share of the window: as near as the chooser looks.
const NEAR: f64 = CHOOSER_BAND;
/// Less than the average pace by so much of what that missed.
pub const MARGIN: f64 = 0.1;
/// So many moments' worth near this share, as many as the chooser wants: two windows' worth.
const ENOUGH_MOMENTS: f64 = RECORD as f64;
/// The least point at the reset that is shown as 100 at a tenth.
const CLAIM: f64 = 99.95;
/// Of the claims near this share, so many were right.
const RIGHT: f64 = 2.0 / 3.0;
/// So many claims' worth near this share before their record tells anything.
const ENOUGH_CLAIMS: f64 = 6.0;
/// Of the claims that were right, so many crossed near the time said.
const TIMED: f64 = 2.0 / 3.0;
/// How near: a share of the time said, of a limit of any length, and at least so long.
const WITHIN: f64 = 0.25;
const WITHIN_MS: i64 = 10 * 60_000;

/// What the record says of what the forecast says near this share of the window, of the same
/// limit: each moment counting half as much for every [`HALF_LIFE`] windows of the limit that
/// ended after it, as its misses do.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Score {
    /// How many moments' worth.
    pub moments: f64,
    /// What each rule said missed by, added up, in points, where it had an answer. By
    /// [`Rule::index`].
    pub missed: [f64; Rule::ALL.len()],
    /// How many moments' worth each rule had an answer at, and what the average pace missed by
    /// at those: of a rule that always has one, [`Self::moments`] and what the pace missed.
    pub answered: [f64; Rule::ALL.len()],
    pub pace_where: [f64; Rule::ALL.len()],
    /// How many said that the limit would be reached before its reset, of those where it was
    /// not yet; how many of those were right, and how many of these crossed near the time
    /// said.
    pub claims: f64,
    pub right: f64,
    pub timed: f64,
}

impl Score {
    /// What [`KEPT`] says missed less than the average pace, by [`MARGIN`], with enough to go
    /// by.
    pub fn beats_pace(&self) -> bool {
        self.beats_pace_by(MARGIN)
    }

    /// By another margin: for a study.
    pub fn beats_pace_by(&self, margin: f64) -> bool {
        self.rule_beats_pace_by(KEPT, margin)
    }

    /// What `rule` says missed less than the average pace, by [`MARGIN`], with enough to go by:
    /// at the moments it had an answer at. Never the average pace itself.
    pub fn rule_beats_pace(&self, rule: Rule) -> bool {
        self.rule_beats_pace_by(rule, MARGIN)
    }

    fn rule_beats_pace_by(&self, rule: Rule, margin: f64) -> bool {
        let (answered, pace) = (self.answered[rule.index()], self.pace_where[rule.index()]);
        answered >= ENOUGH_MOMENTS && self.missed(rule) < (1.0 - margin) * pace
    }

    /// What `rule` missed by, added up.
    pub fn missed(&self, rule: Rule) -> f64 {
        self.missed[rule.index()]
    }

    /// How far, on average, what `rule` said was from where the window ended, in points:
    /// nothing before any moment it had an answer at is on record.
    pub fn typical_miss(&self, rule: Rule) -> Option<f64> {
        let answered = self.answered[rule.index()];
        (answered > 0.0).then(|| self.missed(rule) / answered)
    }

    /// Enough moments near this share to tell.
    pub fn enough(&self) -> bool {
        self.moments >= ENOUGH_MOMENTS
    }

    /// A claim that the limit is reached is right often enough to be made.
    pub fn backs_claims(&self) -> bool {
        self.claims >= ENOUGH_CLAIMS && self.right >= RIGHT * self.claims
    }

    /// The time to the crossing was near enough often enough to be said.
    pub fn backs_times(&self) -> bool {
        self.right >= ENOUGH_CLAIMS && self.timed >= TIMED * self.right
    }
}

/// Why what is said is not to be shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Withheld {
    /// It missed no less than the average pace near this share of the window, by [`MARGIN`].
    NoBetterThanPace,
    /// It claims that the limit will be reached, and such claims were not right often enough.
    Unsure,
}

impl Answer {
    /// Why what [`KEPT`] says is not to be shown, if it is not: first whether it beats the
    /// average pace, then whether it is a claim that is backed.
    pub fn withheld(&self) -> Option<Withheld> {
        if !self.score.beats_pace() {
            return Some(Withheld::NoBetterThanPace);
        }
        (self.said.claims && !self.score.backs_claims()).then_some(Withheld::Unsure)
    }

    /// That the limit may be reached before it resets: claimed, and backed.
    pub fn may_hit(&self) -> bool {
        self.said.claims && self.score.backs_claims()
    }

    /// In how long, where that is said and such times held.
    pub fn hits_in(&self) -> Option<i64> {
        let backed = self.may_hit() && self.score.backs_times();
        self.said.hits_in.filter(|_| backed)
    }
}

/// Of one limit at one moment of the grid: [`Score`] but for the misses, which the table
/// keeps already. Added up as its windows end.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct Tally {
    /// The place of the window last added, among those of its limit.
    nth: u32,
    /// Moments, claims, right, timed.
    counts: [f64; 4],
}

impl Tally {
    /// One moment of window `nth` of its limit: what it claimed, and when after it the limit
    /// was reached, if it was.
    pub fn add(&mut self, nth: u32, said: &Said, reached_in: Option<i64>) {
        let kept = 0.5_f64.powf(f64::from(nth - self.nth) / HALF_LIFE);
        let right = said.claims && reached_in.is_some();
        let timed = right && times_held(said.hits_in, reached_in);
        let one = [true, said.claims, right, timed].map(|it| f64::from(u8::from(it)));
        for (sum, one) in self.counts.iter_mut().zip(one) {
            *sum = *sum * kept + one;
        }
        self.nth = nth;
    }

    /// As they count once `count` windows of the limit are over.
    fn as_of(&self, count: u32) -> [f64; 4] {
        let newest = count.saturating_sub(1).max(self.nth);
        let kept = 0.5_f64.powf(f64::from(newest - self.nth) / HALF_LIFE);
        self.counts.map(|count| count * kept)
    }
}

/// Whether a crossing `reached_in` after the moment was near the time said.
fn times_held(said: Option<i64>, reached_in: Option<i64>) -> bool {
    let Some((said, reached)) = said.zip(reached_in) else {
        return false;
    };
    let within = ((WITHIN * said as f64) as i64).max(WITHIN_MS);
    (reached - said).abs() <= within
}

/// What a forecast claims at one moment, besides where it ends.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Said {
    /// That the limit will be reached before it resets: what it says is shown as 100, and it
    /// is not reached yet.
    pub claims: bool,
    /// How long after the moment, of a limit that it claims is reached.
    pub hits_in: Option<i64>,
}

impl Said {
    /// Whether a crossing `reached_in` after the moment was near the time said, as the record
    /// has it.
    pub fn time_held(&self, reached_in: Option<i64>) -> bool {
        times_held(self.hits_in, reached_in)
    }

    pub(crate) fn of(values: &[f64; Rule::ALL.len()], now: &Now, length_ms: i64) -> Self {
        let claims = values[KEPT.index()] >= CLAIM && now.level < FULL;
        let hits_in = claims.then(|| hits_in(now, length_ms)).flatten();
        Self { claims, hits_in }
    }
}

/// When the limit is reached at the pace of the last tenth of the window: if it rose then, and
/// before the reset.
fn hits_in(now: &Now, length_ms: i64) -> Option<i64> {
    let rise = now.rise.filter(|rise| *rise > 0.0)?;
    let per_ms = rise / (RECENT * length_ms as f64);
    let hits_in = ((100.0 - now.level) / per_ms) as i64;
    (hits_in <= now.resets - now.at).then_some(hits_in)
}

/// What the record of limit `series` says near `now`'s share of the window.
pub(crate) fn score(table: &Table, series: usize, now: &Now) -> Score {
    let count = table.count(series);
    let mut score = Score::default();
    for nth in Table::moments_near(now.share, NEAR) {
        let sums = table.misses_at(series, nth).as_of(count);
        for rule in 0..Rule::ALL.len() {
            score.missed[rule] += sums.misses[rule];
            score.answered[rule] += sums.answered[rule];
            score.pace_where[rule] += sums.pace[rule];
        }
        let [moments, claims, right, timed] = table.tally_at(series, nth).as_of(count);
        score.moments += moments;
        score.claims += claims;
        score.right += right;
        score.timed += timed;
    }
    score
}
