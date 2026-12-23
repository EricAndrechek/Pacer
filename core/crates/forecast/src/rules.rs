//! The rules, each asked at one moment of one window, with only what was known then.

use pacer_domain::{UtcMs, Zone};

use crate::table::Table;
use crate::windows::Window;
use crate::{
    BAND, CHOOSER_BAND, DAY_MS, FIRST, GRID, HALF_LIFE, HOURS_APART, LAST, LEVEL_POINTS,
    MOST_MISSES, OTHER_ACCOUNT, RANGE_HOLDS, RANGE_MISSES, RECENT, RECENT_FROM, RECORD,
    RISE_POINTS, STEPS, WANTED, WIDER,
};

/// The ways of saying where a limit ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Rule {
    /// Past moments that looked like now, and what was added after them.
    Past,
    /// The pace so far goes on: "at this pace".
    Pace,
    /// It ends where the last windows of this limit ended.
    Last,
    /// [`Rule::Past`], and nearer the end more and more of the pace of the last tenth.
    PastAndRecent,
    /// [`Rule::Past`], with what is still added scaled by what this limit's last window really
    /// added against what the rule said it would: a test of a rule that notices it has been
    /// missing one way, as when a limit is made larger for a while.
    PastScaled,
}

impl Rule {
    pub const ALL: [Self; 5] = [
        Self::Past,
        Self::Pace,
        Self::Last,
        Self::PastAndRecent,
        Self::PastScaled,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Past => "past moments",
            Self::Pace => "average pace",
            Self::Last => "last eight",
            Self::PastAndRecent => "past + recent pace",
            Self::PastScaled => "past, self-scaled",
        }
    }

    pub(crate) fn index(self) -> usize {
        self as usize
    }
}

/// Those that the chooser picks from: design B.
pub(crate) const CHOSEN_FROM: [Rule; 3] = [Rule::Past, Rule::Pace, Rule::Last];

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
}

impl Now {
    /// Nothing before its first tenth, at or after its end, or before its first reading.
    pub fn of(window: &Window, at: i64, length_ms: i64, zone: &Zone) -> Option<Self> {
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
        })
    }

    /// Never under the reading, and not over the whole limit unless it is there already.
    pub fn clamp(&self, value: f64) -> f64 {
        value.clamp(self.level, self.level.max(100.0))
    }
}

pub(crate) fn rise(window: &Window, at: i64, length_ms: i64, level: f64) -> Option<f64> {
    let before = at - (RECENT * length_ms as f64) as i64;
    Some(level - window.level(before)?)
}

/// What every rule says at one moment, and which of them design B takes.
#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    /// By [`Rule::index`]. Where a rule has nothing to go by, the pace.
    pub values: [f64; Rule::ALL.len()],
    /// No past moment was there: past moments said the pace.
    pub day_one: bool,
    /// How many windows of this limit were over by then, and of the same kind of others.
    pub own_windows: u32,
    pub other_windows: u32,
    /// Design B's pick, by the limit's own record.
    pub chosen: Rule,
    /// Of 80%, from each rule's own earlier misses at this share of the window: once there
    /// are enough of them. By [`Rule::index`].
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
    let recent = with_recent(now, past);
    let scaled = scaled(table, series, now, past);
    let values = [past, pace, last, recent, scaled];
    let ranges = Rule::ALL.map(|rule| range(table, now, rule, values[rule.index()]));
    let own_windows = table.count(series);
    let all: u32 = (0..table.series()).map(|it| table.count(it)).sum();
    Answer {
        values,
        day_one,
        own_windows,
        other_windows: all - own_windows,
        chosen: choose(table, series, now.share),
        ranges,
    }
}

/// One past moment, and how like now it was.
struct Near {
    /// Now's level, and what was added after it then.
    value: f64,
    /// For its share of the window, its age and whose it was.
    weight: f64,
    level: f64,
    rise: Option<f64>,
    hours: Option<f64>,
}

impl Near {
    /// Within a net `wide` times the narrowest.
    fn weight(&self, wide: f64) -> f64 {
        let like = |apart: f64, scale: f64| (-0.5 * (apart / (scale * wide)).powi(2)).exp();
        let rise = self.rise.map_or(1.0, |apart| like(apart, RISE_POINTS));
        let hours = self.hours.map_or(1.0, |apart| like(apart, HOURS_APART));
        self.weight * like(self.level, LEVEL_POINTS) * rise * hours
    }
}

/// Design A: finished windows of the same limit, looked at the same share of the window.
/// Nothing when there is none.
fn past_moments(table: &Table, series: usize, now: &Now) -> Option<f64> {
    let mut near = vec![];
    for done in table.done() {
        let age = f64::from(table.count(done.series) - 1 - done.nth);
        let whose = if done.series == series {
            1.0
        } else {
            OTHER_ACCOUNT
        };
        let weight = 0.5_f64.powf(age / HALF_LIFE) * whose;
        for (nth, snap) in done.snaps.iter().enumerate() {
            let Some(snap) = snap else {
                continue;
            };
            let apart = (grid(nth + 1) - now.share).abs();
            if apart >= BAND {
                continue;
            }
            let minutes = now.minute.zip(snap.minute).map(|(a, b)| {
                let apart = (a - b).rem_euclid(DAY_MS / 60_000);
                apart.min(DAY_MS / 60_000 - apart) as f64 / 60.0
            });
            near.push(Near {
                value: now.level + (done.last - snap.level),
                weight: weight * (1.0 - apart / BAND),
                level: (snap.level - now.level).abs(),
                rise: now.rise.zip(snap.rise).map(|(a, b)| (a - b).abs()),
                hours: minutes,
            });
        }
    }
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
    let ends = table.ends(series);
    let mut last: Vec<_> = ends[ends.len().saturating_sub(LAST)..]
        .iter()
        .map(|end| (*end, 1.0))
        .collect();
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
    let mut records = table.of_series(series).rev().peekable();
    let Some(window) = records.peek().map(|record| record.window) else {
        return past;
    };
    let (mut added, mut said) = (0.0, 0.0);
    for record in records.take_while(|record| record.window == window) {
        added += record.truth - record.level;
        said += record.values[Rule::Past.index()] - record.level;
    }
    if said <= 0.0 {
        return past;
    }
    let ratio = (added / said).clamp(0.25, 2.0);
    now.clamp(now.level + (past - now.level) * ratio)
}

/// Design B: of the rules, the one that missed least so far near this share of the window,
/// as far as this limit has a record of its own, else as far as the others of its kind do.
fn choose(table: &Table, series: usize, share: f64) -> Rule {
    let mut own = [0.0; Rule::ALL.len()];
    let mut all = [0.0; Rule::ALL.len()];
    let (mut own_count, mut all_count) = (0, 0);
    for record in table.records_near(share, CHOOSER_BAND) {
        let is_own = record.series == series;
        for rule in CHOSEN_FROM {
            let miss = (record.values[rule.index()] - record.truth).abs();
            all[rule.index()] += miss;
            if is_own {
                own[rule.index()] += miss;
            }
        }
        all_count += 1;
        own_count += usize::from(is_own);
    }
    let best = |sums: &[f64; Rule::ALL.len()]| {
        let mut best = CHOSEN_FROM[0];
        for rule in CHOSEN_FROM {
            if sums[rule.index()] < sums[best.index()] {
                best = rule;
            }
        }
        best
    };
    if own_count >= RECORD {
        best(&own)
    } else if all_count >= RECORD {
        best(&all)
    } else {
        Rule::Past
    }
}

/// The narrowest range that would have held so many of the rule's own earlier misses at this
/// share of the window, around what it says now.
fn range(table: &Table, now: &Now, rule: Rule, value: f64) -> Option<(f64, f64)> {
    let rising = now.rise.is_none_or(|rise| rise > 0.0);
    let alike = table
        .records_near(now.share, BAND)
        .filter(|it| it.rising == rising)
        .count();
    let same = alike >= RANGE_MISSES;
    let mut misses: Vec<(usize, f64)> = table
        .records_near(now.share, BAND)
        .filter(|it| !same || it.rising == rising)
        .map(|record| (record.window, record.truth - record.values[rule.index()]))
        .collect();
    if misses.len() < RANGE_MISSES {
        return None;
    }
    // The newest first, as habits change.
    misses.sort_by_key(|miss| std::cmp::Reverse(miss.0));
    misses.truncate(MOST_MISSES);
    let mut misses: Vec<f64> = misses.into_iter().map(|(_, miss)| miss).collect();
    misses.sort_by(f64::total_cmp);
    let held = ((misses.len() as f64 * RANGE_HOLDS).ceil() as usize).clamp(1, misses.len());
    let mut best = (f64::INFINITY, 0.0, 0.0);
    for low in 0..=misses.len() - held {
        let (from, to) = (misses[low], misses[low + held - 1]);
        if to - from < best.0 {
            best = (to - from, from, to);
        }
    }
    Some((now.clamp(value + best.1), now.clamp(value + best.2)))
}
