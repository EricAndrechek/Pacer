//! The rules for a day's spend, each asked at one moment of a day with only the days before it.

use std::cmp::Reverse;

use super::{
    BAND, BETTER_BY, CHOOSER_BAND, CUSHION, EARLY, HALF_LIFE, LEVEL_APART, MOST_MISSES, OTHER_KIND,
    PICK_HALF_LIFE, PICK_MASS, RANGE_MISSES, RECENT, RECORD, RISE_APART, STEPS, SpentDay, Table,
    WANTED, WIDER,
};
use crate::rules::{middle, narrowest};

/// The ways of saying where a day's spend ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DayRule {
    /// Nothing more is spent today.
    Stays,
    /// The pace so far goes on to midnight: the simple rule, which the others have to beat.
    Pace,
    /// It ends where the last days ended: the middle of them.
    Last,
    /// The pace of the last two hours goes on to midnight.
    Recent,
    /// What was spent so far, by the share of a whole day that earlier days had spent by this
    /// hour.
    Shape,
    /// Earlier days at this hour that looked like now, and what was added after them.
    Past,
    /// [`DayRule::Past`], with days of the other kind, weekends or days of work, counting less.
    PastKind,
    /// [`DayRule::Past`], with what was added after them as so many times what they had spent.
    PastRatio,
    /// Half [`DayRule::PastKind`], half the pace.
    Blend,
    /// Of [`DAY_CHOSEN_FROM`], the one that missed least at the earlier moments that looked
    /// most like now, the newest counting most.
    Picked,
    /// [`DayRule::Picked`] where its own record near this hour is a fifth better than that of
    /// [`DayRule::Pace`], and the pace elsewhere.
    Chosen,
}

impl DayRule {
    pub const ALL: [Self; 11] = [
        Self::Stays,
        Self::Pace,
        Self::Last,
        Self::Recent,
        Self::Shape,
        Self::Past,
        Self::PastKind,
        Self::PastRatio,
        Self::Blend,
        Self::Picked,
        Self::Chosen,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Stays => "stays",
            Self::Pace => "average pace",
            Self::Last => "last eight days",
            Self::Recent => "recent pace",
            Self::Shape => "shaped by the hour",
            Self::Past => "past moments",
            Self::PastKind => "past, same kind of day",
            Self::PastRatio => "past, as a ratio",
            Self::Blend => "past and pace",
            Self::Picked => "picked by likeness",
            Self::Chosen => "chosen by record",
        }
    }

    pub(super) fn index(self) -> usize {
        self as usize
    }
}

/// Those that [`DayRule::Picked`] picks from.
pub const DAY_CHOSEN_FROM: [DayRule; 9] = [
    DayRule::Blend,
    DayRule::Past,
    DayRule::PastKind,
    DayRule::PastRatio,
    DayRule::Shape,
    DayRule::Last,
    DayRule::Recent,
    DayRule::Stays,
    DayRule::Pace,
];

/// A day at one moment, as it was known then.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Now {
    /// Of the day gone.
    pub share: f64,
    /// Spent so far, and in the last two hours.
    pub level: f64,
    pub rise: f64,
    pub weekend: bool,
    /// What a usual day costs, if any day is known.
    pub usual: Option<f64>,
}

impl Now {
    pub fn of(table: &Table, day: &SpentDay, share: f64, level: f64) -> Self {
        let rise = (level - day.by(share - RECENT)).max(0.0);
        Self {
            share,
            level,
            rise,
            weekend: day.is_weekend(),
            usual: table.usual(),
        }
    }

    /// Never under what was spent.
    fn clamp(&self, value: f64) -> f64 {
        value.max(self.level)
    }

    /// How unlike now a moment was, by how many times the one the other had spent by then and
    /// lately, each in its own scale: squared and added up.
    fn apart(&self, level: f64, rise: f64) -> f64 {
        let cushion = CUSHION * self.usual.unwrap_or(1.0);
        let times =
            |a: f64, b: f64, scale: f64| (((a + cushion) / (b + cushion)).ln() / scale).powi(2);
        times(self.level, level, LEVEL_APART) + times(self.rise, rise, RISE_APART)
    }
}

/// Too little has been spent today to tell it from another day: less than a share of a usual
/// day. Not on a day one, of which nothing is known.
pub(super) fn is_early(now: &Now) -> bool {
    now.usual.is_some_and(|usual| now.level < EARLY * usual)
}

/// What every rule says at one moment of a day, and which of them is said.
#[derive(Debug, Clone, PartialEq)]
pub struct DayAnswer {
    /// By [`DayRule::index`], in dollars. Where a rule has nothing to go by, the pace.
    pub values: [f64; DayRule::ALL.len()],
    /// No earlier day is known: every rule said the pace.
    pub day_one: bool,
    /// How many earlier days were known by then.
    pub days: u32,
    /// What [`DayRule::Picked`] took, of [`DAY_CHOSEN_FROM`].
    pub chosen: DayRule,
    /// There are enough earlier moments near this hour to pick by.
    pub has_record: bool,
    /// The pick is said: near this hour, picking missed a fifth less so far than the pace, and the
    /// pick is not the pace itself.
    pub shown: bool,
    /// Too little has been spent today to tell it from another day.
    pub early: bool,
    /// From each rule's own earlier misses near this hour, the newest counting most, so wide
    /// that four in five of its moments so far were within it: once there are enough of them.
    pub ranges: [Option<(f64, f64)>; DayRule::ALL.len()],
}

impl DayAnswer {
    pub fn of(&self, rule: DayRule) -> f64 {
        self.values[rule.index()]
    }

    pub fn range(&self, rule: DayRule) -> Option<(f64, f64)> {
        self.ranges[rule.index()]
    }
}

pub(super) fn answer(table: &Table, now: &Now) -> DayAnswer {
    let pace = now.clamp(now.level / now.share.max(f64::MIN_POSITIVE));
    let day_one = table.done.is_empty();
    let mut values = [pace; DayRule::ALL.len()];
    values[DayRule::Stays.index()] = now.level;
    if !day_one {
        let or_pace = |value: Option<f64>| value.map_or(pace, |value| now.clamp(value));
        values[DayRule::Last.index()] = or_pace(now.usual);
        let recent = now.level + now.rise / RECENT * (1.0 - now.share);
        values[DayRule::Recent.index()] = now.clamp(recent);
        values[DayRule::Shape.index()] = or_pace(shape(table, now));
        values[DayRule::Past.index()] = or_pace(past(table, now, Added::Dollars, false));
        values[DayRule::PastKind.index()] = or_pace(past(table, now, Added::Dollars, true));
        values[DayRule::PastRatio.index()] = or_pace(past(table, now, Added::Times, false));
        let kind = values[DayRule::PastKind.index()];
        values[DayRule::Blend.index()] = now.clamp((kind + pace) / 2.0);
    }
    let (chosen, has_record) = if day_one {
        (DayRule::Pace, false)
    } else {
        pick(table, now)
    };
    let shown = has_record && chosen != DayRule::Pace && beats_pace(table, now);
    values[DayRule::Picked.index()] = values[chosen.index()];
    values[DayRule::Chosen.index()] = if shown { values[chosen.index()] } else { pace };
    DayAnswer {
        ranges: ranges(table, now, &values),
        values,
        day_one,
        days: table.count,
        chosen,
        has_record,
        shown,
        early: is_early(now),
    }
}

/// What was added after an earlier moment: the same dollars, or the same many times what it
/// had spent by then.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Added {
    Dollars,
    Times,
}

/// One earlier day at this moment, and how like now it was.
struct Near {
    value: f64,
    /// For its age, and its kind of day.
    weight: f64,
    apart: f64,
}

/// Every earlier day looked at the same moment of the day: now's level, and what was added
/// after it then. Nothing when no day had spent anything by then, for [`Added::Times`].
fn past(table: &Table, now: &Now, added: Added, by_kind: bool) -> Option<f64> {
    let mut near = Vec::with_capacity(table.done.len());
    for done in &table.done {
        let day = &done.spent;
        let level = day.by(now.share);
        let value = match added {
            Added::Dollars => now.level + (day.total() - level),
            Added::Times if level > 0.0 => now.level * day.total() / level,
            Added::Times => continue,
        };
        let kind = match by_kind && day.is_weekend() != now.weekend {
            true => OTHER_KIND,
            false => 1.0,
        };
        let rise = level - day.by(now.share - RECENT);
        near.push(Near {
            value,
            weight: table.age_weight(done.nth, HALF_LIFE) * kind,
            apart: now.apart(level, rise),
        });
    }
    let mut weighed = vec![];
    for step in 0..=STEPS {
        let wide = WIDER.powi(step);
        weighed.clear();
        weighed.extend(near.iter().map(|it| {
            (
                it.value,
                it.weight * (-0.5 * it.apart / (wide * wide)).exp(),
            )
        }));
        let mass: f64 = weighed.iter().map(|(_, weight)| weight).sum();
        if mass >= WANTED {
            break;
        }
    }
    // Each counts the less, the more it says the day ends at: the middle of that weight is the
    // end that misses least as a share of where the day does end, which is how a forecast is
    // scored. The plain middle missed a third more than it on the days per account it was
    // chosen on, as every miss of a day that ends small is large.
    let usual = now.usual.unwrap_or(1.0).max(f64::MIN_POSITIVE);
    for (value, weight) in &mut weighed {
        *weight /= (*value / usual).max(1e-3);
    }
    middle(&mut weighed)
}

/// What was spent so far, by the share of a whole day that earlier days had spent by this
/// hour, the newer counting more.
fn shape(table: &Table, now: &Now) -> Option<f64> {
    let (mut by_now, mut whole) = (0.0, 0.0);
    for done in &table.done {
        let weight = table.age_weight(done.nth, HALF_LIFE);
        by_now += weight * done.spent.by(now.share);
        whole += weight * done.spent.total();
    }
    let part = by_now / whole;
    (part > 0.0).then(|| now.level / part)
}

/// Of [`DAY_CHOSEN_FROM`], the one that missed least, as a share of the day, at the earlier
/// moments near this hour that looked like now, each by how like now it was and by its age.
/// And whether there were enough of them; until there are, [`DayRule::Past`].
fn pick(table: &Table, now: &Now) -> (DayRule, bool) {
    let mut misses = [0.0; DayRule::ALL.len()];
    let (mut mass, mut count) = (0.0, 0);
    for nth in Table::moments_near(now.share, CHOOSER_BAND) {
        for record in table.records_at(nth).take(MOST_MISSES) {
            let age = table.age_weight(record.nth, PICK_HALF_LIFE);
            let weight = age * (-0.5 * now.apart(record.level, record.rise)).exp();
            mass += weight;
            count += 1;
            for rule in DAY_CHOSEN_FROM {
                misses[rule.index()] += weight * record.miss(rule);
            }
        }
    }
    if mass < PICK_MASS || count < RECORD {
        return (DayRule::Past, false);
    }
    let mut best = DAY_CHOSEN_FROM[0];
    for rule in DAY_CHOSEN_FROM {
        if misses[rule.index()] < misses[best.index()] {
            best = rule;
        }
    }
    (best, true)
}

/// Whether, near this hour, what [`DayRule::Picked`] said missed a fifth less so far than the pace,
/// the newest counting most.
pub(super) fn beats_pace(table: &Table, now: &Now) -> bool {
    let (mut picking, mut pace) = (0.0, 0.0);
    for nth in Table::moments_near(now.share, CHOOSER_BAND) {
        // Each moment's sums as they stand after the newest day: one that no day was scored at
        // lately counts as little as its age says.
        let misses = table.misses[nth].after(table.count);
        picking += misses[DayRule::Picked.index()];
        pace += misses[DayRule::Pace.index()];
    }
    picking < pace * (1.0 - BETTER_BY)
}

/// How far what `rule` said near this hour was from where those days ended, as a share of what
/// they cost, on average: at the moments that [`beats_pace`] goes by, each counting as its age
/// says. None until one of them was scored.
pub(super) fn typical_miss(table: &Table, now: &Now, rule: DayRule) -> Option<f64> {
    let (mut missed, mut days) = (0.0, 0.0);
    for nth in Table::moments_near(now.share, CHOOSER_BAND) {
        let at = &table.misses[nth];
        missed += at.after(table.count)[rule.index()];
        days += at.days_after(table.count);
    }
    (days > 0.0).then(|| missed / days)
}

/// For each rule, the narrowest range that would have held so much of its own earlier misses
/// near this hour, as how many times what it said the day ended: of the newest moments there,
/// each counting less the older it is. How much it holds follows how often its ranges held so
/// far, so that four in five do.
fn ranges(
    table: &Table,
    now: &Now,
    values: &[f64; DayRule::ALL.len()],
) -> [Option<(f64, f64)>; DayRule::ALL.len()] {
    let mut newest: Vec<_> = Table::moments_near(now.share, BAND)
        .flat_map(|nth| table.records_at(nth).take(MOST_MISSES))
        .collect();
    newest.sort_by_key(|it| Reverse(it.nth));
    newest.truncate(MOST_MISSES);
    if newest.len() < RANGE_MISSES {
        return [None; DayRule::ALL.len()];
    }
    let mut misses = Vec::with_capacity(newest.len());
    DayRule::ALL.map(|rule| {
        // Only the pick's is said, and only the pick's is shown by the replay: the others'
        // would each be a sort of hundreds of misses at every moment, for nothing.
        if rule != DayRule::Picked {
            return None;
        }
        misses.clear();
        misses.extend(newest.iter().filter_map(|record| {
            let said = record.values[rule.index()];
            let weight = table.age_weight(record.nth, HALF_LIFE);
            (said > 0.0).then(|| (record.truth / said, weight))
        }));
        let value = values[rule.index()];
        let (from, to) = narrowest(&mut misses, table.levels[rule.index()])?;
        Some((now.clamp(value * from), now.clamp(value * to)))
    })
}
