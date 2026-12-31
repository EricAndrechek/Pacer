//! The rules for a month's spend, each asked at one moment of a month with only the days before
//! it.

use pacer_domain::Day;

use super::{
    BAND, BETTER_BY, CHOOSER_BAND, HALF_LIFE, KIND_HALF_LIFE, MOST_WINDOWS, MonthHistory,
    PICK_HALF_LIFE, RANGE_WINDOWS, RECORD, Rates, WEEK, WEEKS, WINS,
};
use crate::days::{SpentDay, is_weekend};
use crate::rules::narrowest;

/// The ways of saying where a month's spend ends: what was spent so far, and the rest of the
/// month at some rate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MonthRule {
    /// The pace of the month so far goes on to its end: the simple rule, which the others have
    /// to beat.
    Pace,
    /// Each day left costs what a day of the last four weeks did.
    Weeks,
    /// Each day left costs what a day of the last two weeks did.
    Week,
    /// Each day left costs what its kind of day, a weekend or a day of work, did lately.
    Kind,
    /// Of [`MONTH_CHOSEN_FROM`], the one that missed least near this share of a month, the
    /// newest counting most.
    Picked,
    /// [`MonthRule::Picked`] where its own record near this share of a month is a fifth better
    /// than that of [`MonthRule::Pace`], and the pace elsewhere.
    Chosen,
}

impl MonthRule {
    pub const ALL: [Self; 6] = [
        Self::Pace,
        Self::Weeks,
        Self::Week,
        Self::Kind,
        Self::Picked,
        Self::Chosen,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Pace => "average pace",
            Self::Weeks => "last four weeks",
            Self::Week => "last two weeks",
            Self::Kind => "by kind of day",
            Self::Picked => "picked by record",
            Self::Chosen => "chosen by record",
        }
    }

    pub(super) fn index(self) -> usize {
        self as usize
    }
}

/// Those that [`MonthRule::Picked`] picks from.
pub const MONTH_CHOSEN_FROM: [MonthRule; 4] = [
    MonthRule::Kind,
    MonthRule::Weeks,
    MonthRule::Week,
    MonthRule::Pace,
];

impl Rates {
    /// Of the days before a moment at `share` of its day, the newest first: of those with every
    /// price known, and as far back as they go.
    pub fn of<'a>(newest: impl Iterator<Item = &'a SpentDay>, share: f64) -> Option<Self> {
        let (mut week, mut weeks) = ((0.0, 0), (0.0, 0));
        let mut kind = [(0.0, 0.0); 2];
        let (mut by_now, mut whole) = (0.0, 0.0);
        let mut any = false;
        for (age, day) in newest.enumerate() {
            if day.unpriced {
                continue;
            }
            any = true;
            let cost = day.total();
            if age < WEEK {
                week = (week.0 + cost, week.1 + 1);
            }
            if age < WEEKS {
                weeks = (weeks.0 + cost, weeks.1 + 1);
            }
            #[allow(clippy::cast_precision_loss)]
            let weight = (-(age as f64) / KIND_HALF_LIFE).exp2();
            let of = &mut kind[usize::from(day.is_weekend())];
            *of = (of.0 + weight * cost, of.1 + weight);
            by_now += weight * day.by(share);
            whole += weight * cost;
        }
        if !any {
            return None;
        }
        let mean = |(sum, count): (f64, usize)| {
            #[allow(clippy::cast_precision_loss)]
            (count > 0).then(|| sum / count as f64)
        };
        let all = (kind[0].0 + kind[1].0) / (kind[0].1 + kind[1].1);
        let weeks = mean(weeks).unwrap_or(all);
        Some(Self {
            week: mean(week).unwrap_or(weeks),
            weeks,
            // A kind of day that was not there lately costs what any day did.
            kind: kind.map(|(sum, weight)| if weight > 0.0 { sum / weight } else { all }),
            rest: if whole > 0.0 {
                1.0 - by_now / whole
            } else {
                1.0 - share
            },
        })
    }
}

/// A month at one moment, as it was known then.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Now {
    /// Of the month, in days by the clock: how long it is, and how much of it is gone.
    pub length: f64,
    pub gone: f64,
    /// Spent so far.
    pub level: f64,
    /// What is left of today, as a share of a day of what the days before spent after this
    /// hour, and whether it is a weekend.
    pub rest: f64,
    pub weekend: bool,
    /// The whole days left after today: days of work, and weekends.
    pub later: [f64; 2],
    pub rates: Option<Rates>,
}

impl Now {
    /// Of a month of `length` days from `first`, at `share` of its day `at`, from 0, with
    /// `level` spent so far.
    pub fn of(
        first: Day,
        length: usize,
        at: usize,
        share: f64,
        level: f64,
        rates: Option<Rates>,
    ) -> Self {
        let mut later = [0.0; 2];
        for after in at + 1..length {
            later[usize::from(is_weekend(Day(first.0 + after as i64)))] += 1.0;
        }
        #[allow(clippy::cast_precision_loss)]
        Self {
            length: length as f64,
            gone: at as f64 + share,
            level,
            rest: rates.map_or(1.0 - share, |it| it.rest),
            weekend: is_weekend(Day(first.0 + at as i64)),
            later,
            rates,
        }
    }

    /// Of the month gone.
    pub fn share(&self) -> f64 {
        self.gone / self.length
    }

    /// The pace so far carried on to the end of the month.
    pub fn pace(&self) -> f64 {
        self.level * self.length / self.gone.max(f64::MIN_POSITIVE)
    }

    /// Days left: what is left of today, and the days after it.
    fn left(&self) -> f64 {
        self.rest + self.later[0] + self.later[1]
    }

    /// Never under what was spent.
    fn clamp(&self, value: f64) -> f64 {
        value.max(self.level)
    }
}

/// What every rule says at one moment of a month, and which of them is said.
#[derive(Debug, Clone, PartialEq)]
pub struct MonthAnswer {
    /// By [`MonthRule::index`], in dollars. Where a rule has nothing to go by, the pace.
    pub values: [f64; MonthRule::ALL.len()],
    /// Spent so far, in dollars.
    pub level: f64,
    /// No earlier day is known: every rule said the pace.
    pub no_days: bool,
    /// What [`MonthRule::Picked`] took, of [`MONTH_CHOSEN_FROM`].
    pub chosen: MonthRule,
    /// There are enough earlier moments near this share of a month to pick by.
    pub has_record: bool,
    /// The pick is said: it is not the pace itself, and near this share of a month picking
    /// missed a fifth less so far than the pace, and less than it at two in three moments.
    pub shown: bool,
    /// From the pick's own earlier misses near this share of a month, so wide that four in five
    /// of them were within it: once there are enough of them.
    pub range: Option<(f64, f64)>,
}

impl MonthAnswer {
    pub fn of(&self, rule: MonthRule) -> f64 {
        self.values[rule.index()]
    }
}

pub(super) fn answer(history: &MonthHistory, now: &Now) -> MonthAnswer {
    let pace = now.clamp(now.pace());
    let mut values = [pace; MonthRule::ALL.len()];
    if let Some(rates) = now.rates {
        let at = |rate: f64| now.clamp(now.level + now.left() * rate);
        values[MonthRule::Weeks.index()] = at(rates.weeks);
        values[MonthRule::Week.index()] = at(rates.week);
        let today = rates.kind[usize::from(now.weekend)];
        let later = now.later[0] * rates.kind[0] + now.later[1] * rates.kind[1];
        values[MonthRule::Kind.index()] = now.clamp(now.level + now.rest * today + later);
    }
    let no_days = now.rates.is_none();
    let (chosen, has_record) = match no_days {
        true => (MonthRule::Pace, false),
        false => pick(history, now),
    };
    let shown = has_record && chosen != MonthRule::Pace && beats_pace(history, now);
    values[MonthRule::Picked.index()] = values[chosen.index()];
    values[MonthRule::Chosen.index()] = if shown { values[chosen.index()] } else { pace };
    MonthAnswer {
        range: range(history, now, values[MonthRule::Picked.index()]),
        values,
        level: now.level,
        no_days,
        chosen,
        has_record,
        shown,
    }
}

/// Of [`MONTH_CHOSEN_FROM`], the one that missed least, as a share of the month, at the earlier
/// noons near this share of a month, the newest counting most. And whether there were enough of
/// them; until there are, [`MonthRule::Kind`].
fn pick(history: &MonthHistory, now: &Now) -> (MonthRule, bool) {
    let mut misses = [0.0; MonthRule::ALL.len()];
    let mut most = 0;
    for at in MonthHistory::noons_near(now.share(), CHOOSER_BAND) {
        let records = &history.by_noon[at];
        most = most.max(records.len());
        for record in records.iter().rev().take(MOST_WINDOWS) {
            let weight = history.age_weight(record.nth, PICK_HALF_LIFE);
            for rule in MONTH_CHOSEN_FROM {
                misses[rule.index()] += weight * record.miss(rule);
            }
        }
    }
    if most < RECORD {
        return (MonthRule::Kind, false);
    }
    let mut best = MONTH_CHOSEN_FROM[0];
    for rule in MONTH_CHOSEN_FROM {
        if misses[rule.index()] < misses[best.index()] {
            best = rule;
        }
    }
    (best, true)
}

/// Whether, near this share of a month, what [`MonthRule::Picked`] said missed a fifth less so
/// far than the pace, and less than it at two in three of those moments, the newest counting
/// most.
pub(super) fn beats_pace(history: &MonthHistory, now: &Now) -> bool {
    let (mut picking, mut pace, mut wins, mut moments) = (0.0, 0.0, 0.0, 0.0);
    for at in MonthHistory::noons_near(now.share(), CHOOSER_BAND) {
        // Decayed to the newest thirty days, so that every noon counts alike.
        let record = history.misses[at].after(history.count);
        picking += record.misses[MonthRule::Picked.index()];
        pace += record.misses[MonthRule::Pace.index()];
        wins += record.wins;
        moments += record.moments;
    }
    // Misses of less than a billionth are the same: the rounding of the dollars, not a rule.
    picking < pace * (1.0 - BETTER_BY) - 1e-9 && wins >= WINS * moments
}

/// How far what `rule` said near this share of a month was from where those thirty days ended,
/// as a share of what they cost, on average: at the moments that [`beats_pace`] goes by, each
/// counting as its age says. None until one of them was scored.
pub(super) fn typical_miss(history: &MonthHistory, now: &Now, rule: MonthRule) -> Option<f64> {
    let (mut missed, mut moments) = (0.0, 0.0);
    for at in MonthHistory::noons_near(now.share(), CHOOSER_BAND) {
        let record = history.misses[at].after(history.count);
        missed += record.misses[rule.index()];
        moments += record.moments;
    }
    (moments > 0.0).then(|| missed / moments)
}

/// The narrowest range that would have held so much of the pick's own earlier misses near this
/// share of a month, as how many times what it said the month cost: of the newest thirty days,
/// each counting less the older it is. How much it holds follows how often the ranges said near
/// this share held so far, so that four in five do.
fn range(history: &MonthHistory, now: &Now, value: f64) -> Option<(f64, f64)> {
    let near: Vec<usize> = MonthHistory::noons_near(now.share(), BAND).collect();
    let windows = near.iter().map(|at| history.by_noon[*at].len()).max()?;
    if windows < RANGE_WINDOWS {
        return None;
    }
    let mut misses = vec![];
    for at in &near {
        for record in history.by_noon[*at].iter().rev().take(MOST_WINDOWS) {
            let said = record.values[MonthRule::Picked.index()];
            let weight = history.age_weight(record.nth, HALF_LIFE);
            if said > 0.0 {
                misses.push((record.truth / said, weight));
            }
        }
    }
    let level = near.iter().map(|at| history.levels[*at]).sum::<f64>() / near.len() as f64;
    let (from, to) = narrowest(&mut misses, level)?;
    Some((now.clamp(value * from), now.clamp(value * to)))
}
