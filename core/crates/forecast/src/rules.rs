//! The rules, each asked at one moment of one window, with only what was known then.

use std::cmp::Reverse;

use pacer_domain::{UtcMs, Zone};

use crate::spend::{Spend, Spent};
use crate::table::{Record, Table};
use crate::windows::Window;
use crate::{
    BAND, CHECK_POINTS, CHOOSER_BAND, DAY_MS, FIRST, GRID, HOURS_APART, JUMP, LEVEL_POINTS,
    MOST_MISSES, OTHER_ACCOUNT, PICK_HALF_LIFE, PICK_MASS, PRIOR_POINTS, RANGE_MISSES, RECENT,
    RECENT_FROM, RECORD, RISE_POINTS, STEPS, WANTED, WIDER,
};

/// The ways of saying where a limit ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Rule {
    /// It stays where it is.
    Stays,
    /// The pace so far goes on: "at this pace".
    Pace,
    /// It ends where the last windows of this limit ended.
    Last,
    /// Past moments that looked like now, and what was added after them.
    Past,
    /// [`Rule::Past`], and nearer the end more and more of the pace of the last tenth.
    PastAndRecent,
    /// [`Rule::Past`], with what is still added scaled by what this limit's last window really
    /// added against what the rule said it would: a test of a rule that notices it has been
    /// missing one way, as when a limit is made larger for a while.
    PastScaled,
    /// Past moments in money: what was still spent after moments that looked like now, in
    /// what was spent so far, lately and at what hour, turned into points at the rate this
    /// window paid so far. When a limit is made larger or smaller, that rate follows within
    /// the window, and what a person spends does not change with it. Where spending says
    /// nothing ([`Instead`]), what [`Rule::Past`] says.
    Spend,
    /// [`Rule::Spend`], and nearer the end more and more of the pace of the last tenth; where
    /// spending says nothing, what [`Rule::PastAndRecent`] says.
    SpendAndRecent,
    /// Of [`CHOSEN_FROM`], the one that missed least at the past moments that looked most like
    /// now, the newest counting most.
    Picked,
    /// [`Rule::Picked`] where its own record at this share of the window is better than that of
    /// [`Rule::PastAndRecent`], and that rule elsewhere.
    Chosen,
}

impl Rule {
    pub const ALL: [Self; 10] = [
        Self::Stays,
        Self::Pace,
        Self::Last,
        Self::Past,
        Self::PastAndRecent,
        Self::PastScaled,
        Self::Spend,
        Self::SpendAndRecent,
        Self::Picked,
        Self::Chosen,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Stays => "stays",
            Self::Pace => "average pace",
            Self::Last => "last eight",
            Self::Past => "past moments",
            Self::PastAndRecent => "past + recent pace",
            Self::PastScaled => "past, self-scaled",
            Self::Spend => "spend moments",
            Self::SpendAndRecent => "spend + recent pace",
            Self::Picked => "picked by likeness",
            Self::Chosen => "chosen by record",
        }
    }

    pub(crate) fn index(self) -> usize {
        self as usize
    }
}

/// Those that [`Rule::Picked`] picks from. The spend rules since 2026-12-22: among them they
/// change nothing on ordinary days by more than a tenth of a point, and alone they missed more
/// than the rules that go by points, but less when a limit was made larger for a while.
pub const CHOSEN_FROM: [Rule; 7] = [
    Rule::PastAndRecent,
    Rule::Past,
    Rule::Last,
    Rule::Stays,
    Rule::Pace,
    Rule::SpendAndRecent,
    Rule::Spend,
];

/// Why the spend rules said what the rules that go by points say.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Instead {
    /// Nothing is known of what was spent on what the limit counts: no account, say.
    NoSpend,
    /// Too little rose and was spent in the window so far, and there is no window before it
    /// that anything was spent in to go by.
    NoRate,
    /// The level rose with nothing spent here, or far faster or slower than spending went
    /// before: what is used is not all seen here.
    Unseen,
    /// No window that is over had anything spent in it near this share of the window.
    NoPast,
}

impl Instead {
    pub const ALL: [Self; 4] = [Self::NoSpend, Self::NoRate, Self::Unseen, Self::NoPast];

    pub fn name(self) -> &'static str {
        match self {
            Self::NoSpend => "nothing known of spending",
            Self::NoRate => "no rate yet",
            Self::Unseen => "used where it is not seen",
            Self::NoPast => "no past spending",
        }
    }
}

/// A window at one moment, as it was known then.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Now {
    pub at: i64,
    pub resets: i64,
    /// Of the window gone.
    pub share: f64,
    pub level: f64,
    /// Over the last tenth of the window, when its level then is known.
    pub rise: Option<f64>,
    /// What a clock on the wall showed, for windows shorter than a day.
    pub minute: Option<i64>,
    /// When what was spent on the limit is known.
    pub spent: Option<Spent>,
}

impl Now {
    /// Nothing before its first tenth, at or after its end, or before its first reading.
    pub fn of(
        window: &Window,
        spend: Option<&Spend>,
        at: i64,
        length_ms: i64,
        zone: &Zone,
    ) -> Option<Self> {
        if at >= window.end {
            return None;
        }
        let share = (at - window.start) as f64 / length_ms as f64;
        if !(FIRST..1.0).contains(&share) {
            return None;
        }
        let level = window.level(at)?;
        Some(Self {
            at,
            resets: window.resets,
            share,
            level,
            rise: rise(window, at, length_ms, level),
            minute: (length_ms < DAY_MS).then(|| zone.minute_of_day(UtcMs(at))),
            spent: spend.map(|spend| Spent::of(window, spend, at, length_ms)),
        })
    }

    /// Never under the reading, and not over the whole limit unless it is there already.
    pub fn clamp(&self, value: f64) -> f64 {
        value.clamp(self.level, self.level.max(100.0))
    }

    /// How unlike now a past moment was, in the level, the rise and the hour, each in its own
    /// scale: squared and added up.
    fn apart(&self, level: f64, rise: Option<f64>, minute: Option<i64>) -> f64 {
        let squared = |apart: f64, scale: f64| (apart / scale).powi(2);
        let hours = self.minute.zip(minute).map(|(a, b)| {
            let apart = (a - b).rem_euclid(DAY_MS / 60_000);
            apart.min(DAY_MS / 60_000 - apart) as f64 / 60.0
        });
        let rise = self.rise.zip(rise).map(|(a, b)| (a - b).abs());
        squared(level - self.level, LEVEL_POINTS)
            + rise.map_or(0.0, |rise| squared(rise, RISE_POINTS))
            + hours.map_or(0.0, |hours| squared(hours, HOURS_APART))
    }

    /// As [`Now::apart`], in what was spent so far and lately, as points at `rate`.
    fn apart_in_money(&self, spent: &Spent, rate: f64, then: &Spent, minute: Option<i64>) -> f64 {
        let squared = |apart: f64, scale: f64| (apart / scale).powi(2);
        let hours = self.minute.zip(minute).map(|(a, b)| {
            let apart = (a - b).rem_euclid(DAY_MS / 60_000);
            apart.min(DAY_MS / 60_000 - apart) as f64 / 60.0
        });
        squared((spent.since - then.since) * rate, LEVEL_POINTS)
            + squared((spent.recent - then.recent) * rate, RISE_POINTS)
            + hours.map_or(0.0, |hours| squared(hours, HOURS_APART))
    }
}

pub(crate) fn rise(window: &Window, at: i64, length_ms: i64, level: f64) -> Option<f64> {
    let before = at - (RECENT * length_ms as f64) as i64;
    Some(level - window.level(before)?)
}

/// What every rule says at one moment, and which of them the chooser takes.
#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    /// By [`Rule::index`]. Where a rule has nothing to go by, the pace.
    pub values: [f64; Rule::ALL.len()],
    /// No past moment was there: past moments said the pace.
    pub day_one: bool,
    /// How many windows of this limit were over by then, and of the same kind of others.
    pub own_windows: u32,
    pub other_windows: u32,
    /// What [`Rule::Chosen`] took, of [`CHOSEN_FROM`]: [`Rule::Pace`] on a day one.
    pub chosen: Rule,
    /// The points a dollar bought that the spend rules went by, when they did.
    pub rate: Option<f64>,
    /// Why they did not, when they did not.
    pub instead: Option<Instead>,
    /// From each rule's own earlier misses at this share of the window, the newest counting
    /// most, so wide that four in five of its moments so far were within it: once there are
    /// enough of them. By [`Rule::index`].
    pub ranges: [Option<(f64, f64)>; Rule::ALL.len()],
}

impl Answer {
    pub fn of(&self, rule: Rule) -> f64 {
        self.values[rule.index()]
    }

    pub fn range(&self, rule: Rule) -> Option<(f64, f64)> {
        self.ranges[rule.index()]
    }
}

/// `series` is the place in `table` of the limit asked about.
pub(crate) fn answer(table: &Table, series: usize, now: &Now) -> Answer {
    let pace = now.clamp(now.level / now.share);
    let past = past_moments(table, series, now);
    let day_one = past.is_none();
    let past = past.unwrap_or(pace);
    let last = last_ends(table, series).map_or(pace, |last| now.clamp(last));
    let mut values = [0.0; Rule::ALL.len()];
    values[Rule::Stays.index()] = now.level;
    values[Rule::Pace.index()] = pace;
    values[Rule::Last.index()] = last;
    values[Rule::Past.index()] = past;
    values[Rule::PastAndRecent.index()] = with_recent(now, past);
    values[Rule::PastScaled.index()] = scaled(table, series, now, past);
    let (rate, instead) = match spend_moments(table, series, now) {
        Ok((spend, rate)) => {
            values[Rule::Spend.index()] = spend;
            values[Rule::SpendAndRecent.index()] = with_recent(now, spend);
            (Some(rate), None)
        }
        Err(why) => {
            values[Rule::Spend.index()] = past;
            values[Rule::SpendAndRecent.index()] = values[Rule::PastAndRecent.index()];
            (None, Some(why))
        }
    };
    let (picked, chosen) = if day_one {
        (Rule::Pace, Rule::Pace)
    } else {
        let picked = pick(table, now);
        (picked, guard(table, now, picked))
    };
    values[Rule::Picked.index()] = values[picked.index()];
    values[Rule::Chosen.index()] = values[chosen.index()];
    let own_windows = table.count(series);
    let all: u32 = (0..table.series()).map(|it| table.count(it)).sum();
    Answer {
        ranges: ranges(table, now, &values),
        values,
        day_one,
        own_windows,
        other_windows: all - own_windows,
        chosen,
        rate,
        instead,
    }
}

/// One past moment, and how like now it was.
struct Near {
    /// Now's level, and what was added after it then.
    value: f64,
    /// For its share of the window, its age and whose it was.
    weight: f64,
    /// See [`Now::apart`].
    apart: f64,
}

impl Near {
    /// Within a net `wide` times the narrowest.
    fn weight(&self, wide: f64) -> f64 {
        self.weight * (-0.5 * self.apart / (wide * wide)).exp()
    }
}

/// Design A: finished windows of the same limit, looked at the same share of the window.
/// Nothing when there is none.
fn past_moments(table: &Table, series: usize, now: &Now) -> Option<f64> {
    // Only the snapshots near now's share: two at most.
    let snaps: Vec<usize> = (0..GRID - 1)
        .filter(|nth| (grid(nth + 1) - now.share).abs() < BAND)
        .collect();
    let mut near = vec![];
    for done in table.done_near() {
        let whose = if done.series == series {
            1.0
        } else {
            OTHER_ACCOUNT
        };
        let weight = table.age_weight(done.series, done.nth) * whose;
        for nth in &snaps {
            let Some(snap) = &done.snaps[*nth] else {
                continue;
            };
            let apart = (grid(nth + 1) - now.share).abs();
            near.push(Near {
                value: now.level + (done.last - snap.level),
                weight: weight * (1.0 - apart / BAND),
                apart: now.apart(snap.level, snap.rise, snap.minute),
            });
        }
    }
    settle(&near, now)
}

/// The middle of what `near` said, in a net widened until about so many moments' worth are in
/// it. Nothing when there is none.
fn settle(near: &[Near], now: &Now) -> Option<f64> {
    if near.is_empty() {
        return None;
    }
    // Widen the net until about so many moments' worth are in it.
    let mut weighed = vec![];
    for step in 0..=STEPS {
        weighed.clear();
        weighed.extend(
            near.iter()
                .map(|it| (it.value, it.weight(WIDER.powi(step)))),
        );
        let mass: f64 = weighed.iter().map(|(_, weight)| weight).sum();
        if mass >= WANTED {
            break;
        }
    }
    middle(&mut weighed).map(|value| now.clamp(value))
}

/// Past moments in money: what was still spent after the moments of finished windows that
/// looked like now, turned into points at the rate this window paid so far. With that rate.
fn spend_moments(table: &Table, series: usize, now: &Now) -> Result<(f64, f64), Instead> {
    let spent = now.spent.ok_or(Instead::NoSpend)?;
    let rate = rate(table, series, &spent)?;
    let snaps: Vec<usize> = (0..GRID - 1)
        .filter(|nth| (grid(nth + 1) - now.share).abs() < BAND)
        .collect();
    let mut near = vec![];
    for done in table.done_near() {
        let whose = if done.series == series {
            1.0
        } else {
            OTHER_ACCOUNT
        };
        let weight = table.age_weight(done.series, done.nth) * whose;
        for nth in &snaps {
            let (Some(snap), Some(then)) = (&done.snaps[*nth], &done.spent[*nth]) else {
                continue;
            };
            let apart = (grid(nth + 1) - now.share).abs();
            near.push(Near {
                value: now.level + rate * then.to_come,
                weight: weight * (1.0 - apart / BAND),
                apart: now.apart_in_money(&spent, rate, &then.spent, snap.minute),
            });
        }
    }
    let value = settle(&near, now).ok_or(Instead::NoPast)?;
    Ok((value, rate))
}

/// The points a dollar buys in the window open now: what it paid so far, and that of the
/// windows before it as so many points' worth more, so that early on it is mostly theirs.
fn rate(table: &Table, series: usize, spent: &Spent) -> Result<f64, Instead> {
    if spent.risen >= CHECK_POINTS && spent.since <= 0.0 {
        return Err(Instead::Unseen);
    }
    let before = table.rate_before(series);
    let now = spent.risen / spent.since;
    if let Some(before) = before
        && spent.risen >= CHECK_POINTS
        && !(before / JUMP..=before * JUMP).contains(&now)
    {
        return Err(Instead::Unseen);
    }
    match before {
        Some(before) => Ok((spent.risen + PRIOR_POINTS) / (spent.since + PRIOR_POINTS / before)),
        None if spent.risen >= CHECK_POINTS => Ok(now),
        None => Err(Instead::NoRate),
    }
}

/// The share of the window at which snapshot `nth` of the grid is taken.
pub(crate) fn grid(nth: usize) -> f64 {
    nth as f64 / GRID as f64
}

/// Where the middle of the weight is.
fn middle(values: &mut [(f64, f64)]) -> Option<f64> {
    values.sort_by(|a, b| a.0.total_cmp(&b.0));
    let total: f64 = values.iter().map(|(_, weight)| weight).sum();
    if total.is_nan() || total <= 0.0 {
        return None;
    }
    let mut sum = 0.0;
    for (value, weight) in values.iter() {
        sum += weight;
        if sum >= total / 2.0 {
            return Some(*value);
        }
    }
    values.last().map(|(value, _)| *value)
}

/// "Ends where my last eight ended": the middle of them.
fn last_ends(table: &Table, series: usize) -> Option<f64> {
    let mut last: Vec<_> = table.ends(series).map(|end| (end, 1.0)).collect();
    middle(&mut last)
}

/// The pace of the last tenth, taken in more the less is left.
fn with_recent(now: &Now, past: f64) -> f64 {
    let Some(rise) = now.rise else {
        return past;
    };
    let recent = now.clamp(now.level + rise / RECENT * (1.0 - now.share));
    let taken = ((now.share - RECENT_FROM) / (1.0 - RECENT_FROM)).clamp(0.0, 1.0);
    now.clamp(past + taken * (recent - past))
}

/// What the last window of this limit added after its moments, against what past moments
/// said it would.
fn scaled(table: &Table, series: usize, now: &Now, past: f64) -> f64 {
    let records = table.last_window(series);
    if records.is_empty() {
        return past;
    }
    let (mut added, mut said) = (0.0, 0.0);
    // The newest first, as the sums were always made: in another order they differ in the
    // last bit.
    for record in records.iter().rev() {
        added += record.truth - record.level;
        said += record.values[Rule::Past.index()] - record.level;
    }
    if said <= 0.0 {
        return past;
    }
    let ratio = (added / said).clamp(0.25, 2.0);
    now.clamp(now.level + (past - now.level) * ratio)
}

/// Of [`CHOSEN_FROM`], the one that missed least at the past moments that looked like now:
/// near this share of the window, of every limit of this length, each weighed by how like
/// now it was, as past moments weigh theirs, and by its age, half as much every
/// [`PICK_HALF_LIFE`] windows of its limit. What a person does with their limits is
/// theirs: one uses up each login before the next, another never comes near the end. Nothing
/// here knows which, only what each rule would have said, and how a person uses a limit
/// changes sooner than how a window fills. Until there are enough such moments,
/// [`Rule::PastAndRecent`].
fn pick(table: &Table, now: &Now) -> Rule {
    let mut misses = [0.0; Rule::ALL.len()];
    let (mut mass, mut count) = (0.0, 0);
    for nth in Table::moments_near(now.share, CHOOSER_BAND) {
        for record in table.records_at(nth).take(MOST_MISSES) {
            let age = f64::from(table.count(record.series) - 1 - record.nth);
            let apart = now.apart(record.level, record.rise, record.minute);
            let weight = (-age / PICK_HALF_LIFE).exp2() * (-0.5 * apart).exp();
            mass += weight;
            count += 1;
            for rule in CHOSEN_FROM {
                let miss = (record.values[rule.index()] - record.truth).abs();
                misses[rule.index()] += weight * miss;
            }
        }
    }
    if mass < PICK_MASS || count < RECORD {
        return Rule::PastAndRecent;
    }
    let mut best = CHOSEN_FROM[0];
    for rule in CHOSEN_FROM {
        if misses[rule.index()] < misses[best.index()] {
            best = rule;
        }
    }
    best
}

/// `picked` where, near this share of the window and over every limit of this length, what
/// [`Rule::Picked`] said missed less so far than what [`Rule::PastAndRecent`] said, the
/// newest counting most; else that. A pick is made from few moments, and the record of
/// picking says where that pays: on one person's history, for weekly limits and not for
/// 5-hour ones.
fn guard(table: &Table, now: &Now, picked: Rule) -> Rule {
    let (mut picking, mut blend) = (0.0, 0.0);
    for nth in Table::moments_near(now.share, CHOOSER_BAND) {
        for limit in 0..table.series() {
            let misses = table.misses_at(limit, nth).as_of(table.count(limit));
            picking += misses[Rule::Picked.index()];
            blend += misses[Rule::PastAndRecent.index()];
        }
    }
    if picking < blend {
        picked
    } else {
        Rule::PastAndRecent
    }
}

/// For each rule, the narrowest range that would have held so much of its own earlier misses
/// at this share of the window, around what it says now: of the newest moments there, those
/// that rose lately, or did not, as now, once there are enough of them. Each counts less the
/// older it is, as habits change. How much it holds follows how often its ranges held so far,
/// so that four in five do ([`Table::level`]).
fn ranges(
    table: &Table,
    now: &Now,
    values: &[f64; Rule::ALL.len()],
) -> [Option<(f64, f64)>; Rule::ALL.len()] {
    let rising = now.rise.is_none_or(|rise| rise > 0.0);
    let mut newest: Vec<&Record> = Table::moments_near(now.share, BAND)
        .flat_map(|nth| table.records_at(nth).take(MOST_MISSES))
        .collect();
    newest.sort_by_key(|it| Reverse(it.ended));
    newest.truncate(MOST_MISSES);
    let alike: Vec<&Record> = newest
        .iter()
        .copied()
        .filter(|it| it.rising == rising)
        .collect();
    let records = if alike.len() >= RANGE_MISSES {
        alike
    } else {
        newest
    };
    if records.len() < RANGE_MISSES {
        return [None; Rule::ALL.len()];
    }
    let weights: Vec<f64> = records
        .iter()
        .map(|it| table.age_weight(it.series, it.nth))
        .collect();
    let mut misses = Vec::with_capacity(records.len());
    Rule::ALL.map(|rule| {
        misses.clear();
        misses.extend(
            records
                .iter()
                .zip(&weights)
                .map(|(record, weight)| (record.truth - record.values[rule.index()], *weight)),
        );
        let value = values[rule.index()];
        let (from, to) = narrowest(&mut misses, table.level(rule))?;
        Some((now.clamp(value + from), now.clamp(value + to)))
    })
}

/// The narrowest span of `misses` that holds `share` of their weight.
fn narrowest(misses: &mut [(f64, f64)], share: f64) -> Option<(f64, f64)> {
    misses.sort_by(|a, b| a.0.total_cmp(&b.0));
    let total: f64 = misses.iter().map(|(_, weight)| weight).sum();
    if total.is_nan() || total <= 0.0 {
        return None;
    }
    // A little less, so that whole shares of equal weights are not missed by a rounding.
    let wanted = share * total * (1.0 - 1e-9);
    let mut best: Option<(f64, f64, f64)> = None;
    let (mut to, mut held) = (0, 0.0);
    for from in 0..misses.len() {
        while to < misses.len() && held < wanted {
            held += misses[to].1;
            to += 1;
        }
        if held < wanted {
            break;
        }
        let (low, high) = (misses[from].0, misses[to - 1].0);
        if best.is_none_or(|(width, _, _)| high - low < width) {
            best = Some((high - low, low, high));
        }
        held -= misses[from].1;
    }
    best.map(|(_, low, high)| (low, high))
}
