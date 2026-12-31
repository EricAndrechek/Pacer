//! How full a limit is now, between its readings: the last reading, and what was spent here
//! since at the points that each dollar of it took before (`core/docs/live-estimate.md`).
//!
//! Per account and limit, a [`Meters`] entry takes in what each request cost, by part and by
//! family of model, and the readings, as `gate::believe` has them, with the source of each.
//! Both in the order of their times. From them it keeps:
//!
//! - **Hours.** Per hour, how far the limit rose between readings of one window under an hour
//!   apart, what was spent between them, and how much of the hour that watched. The last 70
//!   days of them, each counting half as much 7 days on, are the sums of three fits.
//! - **Three rules**, each a least squares fit that never goes negative: `per-model` (each
//!   family of models with at least 1% of the spend, the rest at the pooled rate), `per-kind`
//!   (cache reads; writes, which are input and both kinds of cache write; output) and `pooled`.
//!   The first two have a column for the watched share of the hour as well, which takes up
//!   what rose while nothing was spent here and is never added to an estimate.
//! - **A record** of each rule for each source: every reading is a free test of what each
//!   rule said just before it. The one with the smallest recent misses is used.
//! - **The carry**, 0.9's: where inside its point the level likely was at the reading.
//! - **The misses** of the estimate at several ages of a reading, which give the range.
//!
//! An estimate is then the reading, the carry and the rule's points of what was spent since.
//! It is never under the reading and never over 100. It stands down where it cannot be
//! trusted ([`Down`]), and then whoever asks shows the reading.
//!
//! No clock and no store: what goes in is all there is. Nothing is kept that cannot be worked
//! out again from the facts.

mod fit;

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use pacer_domain::{UtcMs, same_cycle};

use fit::{Combo, Sums};

const MINUTE_MS: i64 = 60 * 1000;
const HOUR_MS: i64 = 60 * MINUTE_MS;

/// An estimate stands so long after its reading, and no longer.
pub const STANDS_MS: i64 = HOUR_MS;

/// Hours count half as much a week on.
const HALF_LIFE_MS: i64 = 7 * 24 * HOUR_MS;

/// Hours older than this are not looked at.
pub const HORIZON_MS: i64 = 70 * 24 * HOUR_MS;

/// Two readings further apart than this make no pair of an hour.
const PAIR_MS: i64 = HOUR_MS;

/// A family of models with less of the spend shares the pooled rate.
const OWN_COLUMN: f64 = 0.01;

/// What an account needs in its 70 days for rates of its own (0.9's bar): so many hours with a
/// rise or spend, so many points of rise and so many dollars.
const YOUNG_HOURS: usize = 4;
const YOUNG_RISE: f64 = 2.0;
const YOUNG_SPENT: f64 = 5.0;
/// From so many such hours its rates are `own`, before that `young`.
const OWN_HOURS: usize = 24;

/// Local spend that explains less of the rise than this leaves only the readings.
const LOCAL_SHARE: f64 = 0.5;

/// So many readings in a row this far under the estimate stand it down, until so many more
/// hours were fitted: 0.9's guard against requests counted for the wrong account.
const RUNAWAY_READINGS: u8 = 3;
const RUNAWAY_POINTS: f64 = 2.0;
const RUNAWAY_HOURS: u64 = 24;

/// The record: a miss counts half as much so many misses later, and a rule is chosen by it
/// once so many are known.
const RECORD_HALF: f64 = 200.0;
const RECORD_KNOWN: u32 = 20;

/// The ages of a reading that the range is kept for, and how many misses of each.
pub const AGES_MS: [i64; 7] = [
    MINUTE_MS,
    2 * MINUTE_MS,
    5 * MINUTE_MS,
    10 * MINUTE_MS,
    15 * MINUTE_MS,
    30 * MINUTE_MS,
    60 * MINUTE_MS,
];
const MISSES: usize = 200;
/// No range until so many misses are known at an age.
const RANGE_FROM: usize = 40;
/// The share of misses the range is to hold.
const RANGE_HOLDS: f64 = 0.8;
/// A source's readings are kept for so long, for the misses of the oldest age.
const KEPT_MS: i64 = 60 * MINUTE_MS * 6 / 5 + MINUTE_MS;

/// What a request cost, in dollars, by part: input, output, cache reads, and the cache writes
/// kept for five minutes and for an hour.
pub type Parts = [f64; 5];

/// The family of a model: the words of its name, without its numbers. `claude-opus-4-5` is
/// `claude-opus`, as is the next version: the rates of a family hold across them.
pub fn family(model: &str) -> String {
    let words = model
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty() && word.bytes().all(|b| b.is_ascii_alphabetic()));
    words
        .map(str::to_ascii_lowercase)
        .collect::<Vec<_>>()
        .join("-")
}

/// A reading, as believed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reading<'a> {
    pub at: UtcMs,
    pub percent: f64,
    pub resets: Option<UtcMs>,
    /// Who said it: each source rounds in its own way, and has a record and misses of its own.
    pub source: &'a str,
    /// The points it is said to: 1 when it is said in whole points.
    pub step: f64,
}

/// The rules that rates are fitted by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rule {
    PerModel,
    PerKind,
    Pooled,
}

impl Rule {
    pub const ALL: [Self; 3] = [Self::PerModel, Self::PerKind, Self::Pooled];

    pub fn word(self) -> &'static str {
        match self {
            Self::PerModel => "per-model",
            Self::PerKind => "per-kind",
            Self::Pooled => "pooled",
        }
    }

    fn at(self) -> usize {
        self as usize
    }
}

/// Whose rates an estimate goes by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Basis {
    /// Its own, on 24 hours with a rise or spend or more.
    Own,
    /// Its own, on fewer.
    Young,
    /// Another account's, of the same limit on the same plan.
    Tier,
}

impl Basis {
    pub fn word(self) -> &'static str {
        match self {
            Self::Own => "own",
            Self::Young => "young",
            Self::Tier => "tier",
        }
    }
}

/// Why there is no estimate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Down {
    /// Nothing of it is known.
    Unknown,
    /// It has not been read.
    Unread,
    /// The reading is more than an hour old.
    Stale,
    /// Its window reset more than a window ago.
    Over,
    /// There are no rates: of its own nor to borrow.
    NoRates,
    /// What was spent here explains less than half of how it rose.
    Elsewhere,
    /// Three readings in a row came 2 points or more under it.
    Runaway,
}

impl Down {
    pub fn word(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Unread => "unread",
            Self::Stale => "stale",
            Self::Over => "over",
            Self::NoRates => "no-rates",
            Self::Elsewhere => "elsewhere",
            Self::Runaway => "runaway",
        }
    }
}

/// An estimate.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Live {
    /// The estimate, never under the reading.
    pub exact: f64,
    /// The whole points it reached: what the gate and the alerts judge. At most 100.
    pub whole: f64,
    /// What to show: the estimate cut to a tenth, its whole part `whole`; the reading where
    /// nothing was spent since.
    pub shown: f64,
    /// Whether it is an estimate rather than the reading.
    pub is_estimate: bool,
    /// `whole` less the reading's whole points, or less 0 after a reset.
    pub added: f64,
    pub basis: Basis,
    pub rule: Rule,
    /// When it stops, with nothing new.
    pub until: UtcMs,
    /// Where the next reading will likely be, in whole points: absent until enough misses
    /// are known.
    pub range: Option<(f64, f64)>,
    /// The window reset since the reading: it starts from 0.
    pub restarted: bool,
    /// The reading it starts from.
    pub reading: f64,
    pub read_at: UtcMs,
    /// What `shown` is cut from: the estimate, or what it was as a reading that agreed with it
    /// came, where that is more ([`Live::agrees`]).
    pub said: f64,
    /// Whether anything was added to the reading, or the window started again: what a reading
    /// can come in under (the runaway guard). An estimate that only goes on across a reading
    /// has added nothing yet.
    pub is_added: bool,
}

impl Live {
    /// Whether a reading of `percent`, said in steps of `step`, agrees with this estimate: what
    /// it said floors or rounds to it. Such a reading does not replace the estimate, which goes
    /// on from it.
    pub fn agrees(&self, percent: f64, step: f64) -> bool {
        let step = if step > 0.0 { step } else { 1.0 };
        self.is_estimate
            && percent < 100.0
            && self.said + 1e-9 >= percent - step / 2.0
            && self.said < percent + step
    }

    /// This estimate going on from a newer reading of `percent` that whoever keeps the meters
    /// has not given them yet: itself where the reading agrees with it, inside the reading's
    /// step, and nothing where it does not. What is shown is the estimate, and not what the
    /// reading before held ([`Meters::read`]).
    pub fn onto(&self, percent: f64, step: f64) -> Option<Self> {
        if !self.agrees(percent, step) {
            return None;
        }
        let exact = self.exact.max(percent);
        let said = in_point(self.exact, percent, step);
        let whole_points = whole(exact).min(100.0);
        let range = self.range.map(|(low, high)| {
            let low = low.max(whole(percent)).min(whole_points);
            (low, high.max(whole_points))
        });
        Some(Self {
            exact,
            whole: whole_points,
            shown: cut(said, whole_points),
            added: whole_points - whole(percent),
            range,
            restarted: false,
            reading: percent,
            said,
            ..*self
        })
    }
}

/// `estimate` held inside the point that a reading of `percent` in steps of `step` says: never
/// under the reading, never at its next step.
fn in_point(estimate: f64, percent: f64, step: f64) -> f64 {
    let step = if step > 0.0 { step } else { 1.0 };
    estimate.min(percent + step - 1e-6).max(percent)
}

/// What to show of an estimate at `said`, whose whole points are `whole_points`: cut to a
/// tenth, never rounded up.
fn cut(said: f64, whole_points: f64) -> f64 {
    let tenths = (said * 10.0 + 1e-6).floor() / 10.0;
    tenths.clamp(whole_points, whole_points + 0.9).min(100.0)
}

/// What was spent, added up: by part, and by family of model.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Spent {
    parts: Parts,
    families: Vec<f64>,
}

impl Spent {
    fn add(&mut self, family: usize, parts: &Parts) {
        for (sum, part) in self.parts.iter_mut().zip(parts) {
            *sum += part;
        }
        if self.families.len() <= family {
            self.families.resize(family + 1, 0.0);
        }
        self.families[family] += parts.iter().sum::<f64>();
    }

    fn since(&self, before: &Self) -> Self {
        let mut parts = self.parts;
        for (part, then) in parts.iter_mut().zip(before.parts) {
            *part -= then;
        }
        let families = self
            .families
            .iter()
            .enumerate()
            .map(|(i, now)| now - before.families.get(i).copied().unwrap_or(0.0))
            .collect();
        Self { parts, families }
    }

    /// In dollars.
    pub fn total(&self) -> f64 {
        self.parts.iter().sum()
    }
}

/// The rates of the three rules, in points of the limit per dollar.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Rates {
    pub pooled: f64,
    /// Cache reads; writes (input and both cache writes); output.
    pub kinds: [f64; 3],
    /// The families with a column of their own; every other at `pooled`.
    pub models: Vec<(String, f64)>,
}

/// [`Rates`] for the families of one meter, by their places.
#[derive(Debug, Clone, PartialEq)]
struct Bound {
    pooled: f64,
    kinds: [f64; 3],
    families: Vec<f64>,
}

impl Bound {
    fn of(rates: &Rates, families: &[String]) -> Self {
        let families = families
            .iter()
            .map(|name| {
                let own = rates.models.iter().find(|(it, _)| it == name);
                own.map_or(rates.pooled, |(_, rate)| *rate)
            })
            .collect();
        Self {
            pooled: rates.pooled,
            kinds: rates.kinds,
            families,
        }
    }

    fn points(&self, rule: Rule, spent: &Spent) -> f64 {
        // The two cache writes, kept apart as their prices are.
        let [input, output, reads, brief, long] = spent.parts;
        let points = match rule {
            Rule::Pooled => self.pooled * spent.total(),
            Rule::PerKind => {
                self.kinds[0] * reads
                    + self.kinds[1] * (input + brief + long)
                    + self.kinds[2] * output
            }
            Rule::PerModel => {
                let of = |(i, spent): (usize, &f64)| {
                    spent * self.families.get(i).copied().unwrap_or(self.pooled)
                };
                spent.families.iter().enumerate().map(of).sum()
            }
        };
        points.max(0.0)
    }

    /// [`Self::points`] of what was spent from `before` to `after`, without working that out.
    fn points_between(&self, rule: Rule, after: &Spent, before: &Spent) -> f64 {
        let part = |i: usize| after.parts[i] - before.parts[i];
        let points = match rule {
            Rule::Pooled => self.pooled * (0..5).map(part).sum::<f64>(),
            Rule::PerKind => {
                self.kinds[0] * part(2)
                    + self.kinds[1] * (part(0) + part(3) + part(4))
                    + self.kinds[2] * part(1)
            }
            Rule::PerModel => {
                let of = |(i, now): (usize, &f64)| {
                    let spent = now - before.families.get(i).copied().unwrap_or(0.0);
                    spent * self.families.get(i).copied().unwrap_or(self.pooled)
                };
                after.families.iter().enumerate().map(of).sum()
            }
        };
        points.max(0.0)
    }

    fn is_nothing(&self) -> bool {
        self.pooled <= 0.0
            && self.kinds.iter().all(|it| *it <= 0.0)
            && self.families.iter().all(|it| *it <= 0.0)
    }
}

/// One hour of pairs of readings.
#[derive(Debug, Clone)]
struct Hour {
    /// Its number, from 1970.
    number: i64,
    /// By part, the watched share of the hour, then by family.
    a: Vec<f64>,
    rise: f64,
}

const WATCHED: usize = 5;
const FAMILIES: usize = 6;
/// What a fitted hour holds, about: itself, its counts, and a dozen numbers apart.
const HOUR_BYTES: usize = size_of::<Hour>() + 16 + 12 * size_of::<f64>() + 16;
/// And a meter without its hours: some kilobytes.
const OWN_BYTES: usize = 16 * 1024;

impl Hour {
    fn spent(&self) -> f64 {
        self.a[..5].iter().sum()
    }

    fn weight(&self, origin: i64) -> f64 {
        ((self.number - origin) as f64 * HOUR_MS as f64 / HALF_LIFE_MS as f64).exp2()
    }
}

/// What a meter's own fits say.
#[derive(Debug, Clone, PartialEq)]
struct Own {
    rates: Rates,
    /// Of the rise in the fitted hours, how much spend here explains: none where nothing rose.
    share: Option<f64>,
    /// Hours with a rise or spend, the rise and the dollars, in the 70 days.
    hours: usize,
    rise: f64,
    spent: f64,
}

impl Own {
    fn basis(&self) -> Option<Basis> {
        let is_young =
            self.hours >= YOUNG_HOURS && self.rise >= YOUNG_RISE && self.spent >= YOUNG_SPENT;
        match self.hours {
            _ if !is_young => None,
            hours if hours >= OWN_HOURS => Some(Basis::Own),
            _ => Some(Basis::Young),
        }
    }
}

/// A reading of one source, as it was then.
#[derive(Debug, Clone)]
struct Seen {
    at: UtcMs,
    percent: f64,
    resets: Option<UtcMs>,
    /// What had been spent by then: one copy for all that remember this reading, so that a
    /// copy of the meter makes none of it.
    spent: Arc<Spent>,
    /// Of each rule.
    carry: [f64; 3],
}

#[derive(Debug, Clone)]
struct Source {
    name: String,
    recent: VecDeque<Seen>,
    /// Of each rule, the misses and their weights, each counting less as more come.
    record: [(f64, f64); 3],
    known: u32,
    /// At each of [`AGES_MS`], the newest misses of the rule that was chosen, signed: the next
    /// reading less the estimate.
    misses: Vec<VecDeque<f64>>,
}

impl Source {
    fn new(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            recent: VecDeque::new(),
            record: [(0.0, 0.0); 3],
            known: 0,
            misses: vec![VecDeque::new(); AGES_MS.len()],
        }
    }

    fn chosen(&self) -> Rule {
        if self.known < RECORD_KNOWN {
            return Rule::PerModel;
        }
        let mean = |rule: &Rule| {
            let (misses, weights) = self.record[rule.at()];
            if weights > 0.0 {
                misses / weights
            } else {
                f64::MAX
            }
        };
        let best = Rule::ALL.iter().min_by(|a, b| mean(a).total_cmp(&mean(b)));
        best.copied().unwrap_or(Rule::PerModel)
    }
}

/// The newest reading of any source.
#[derive(Debug, Clone)]
struct Last {
    at: UtcMs,
    percent: f64,
    resets: Option<UtcMs>,
    source: usize,
    spent: Arc<Spent>,
    /// Where an estimate stood when it came, which goes on from this reading: what the estimate
    /// was then, inside the reading's step, where the reading agreed with it ([`Live::agrees`]),
    /// and what is shown does not go back under it until the next reading; and else the
    /// reading.
    kept: Option<f64>,
}

/// One account's limit.
#[derive(Debug, Clone)]
struct Meter {
    length_ms: i64,
    families: Vec<String>,
    spent: Spent,
    sources: Vec<Source>,
    last: Option<Last>,
    /// Of each rule, where the level can be, from, to: one range over the readings of every
    /// source.
    range: [(f64, f64); 3],
    /// What had been spent when the newest reading's window reset, once it has.
    at_reset: Option<Spent>,
    /// The fitted hours of the 70 days. None changes once it is here, and whoever keeps the
    /// meters copies them with every change of the store: a copy shares each hour.
    hours: VecDeque<Arc<Hour>>,
    open: Option<Hour>,
    sums: Sums,
    /// The hour that weights count from.
    origin: Option<i64>,
    own: Option<Own>,
    /// Hours fitted, all told.
    fitted: u64,
    runaway: u8,
    held_until: Option<u64>,
    /// When something was spent last.
    spent_at: UtcMs,
    /// As far as time was taken.
    now: UtcMs,
}

fn whole(percent: f64) -> f64 {
    (percent + 1e-9).floor()
}

/// What was spent between two readings moves the range where the level can be by this share of
/// its points, and the carry is this far up the range: 0.9's, tuned on the usage endpoint.
const CARRY_MOVES: f64 = 0.5;
const CARRY_AT: f64 = 0.25;

/// Whether the range where the level can be moves on from the reading `before` to `after`:
/// both of one window, under an hour apart, and no fall. Each is when, the level and its reset.
fn follows(
    before: (UtcMs, f64, Option<UtcMs>),
    after: (UtcMs, f64, Option<UtcMs>),
    length: i64,
) -> bool {
    (0..=PAIR_MS).contains(&(after.0.0 - before.0.0))
        && after.1 >= before.1
        && is_same_window((before.2, before.0), (after.2, after.0), length)
}

/// `range` moved on by `moved` points, where it still meets the point that a reading of
/// `percent` in steps of `step` says; else that point.
fn narrow(range: (f64, f64), moved: Option<f64>, percent: f64, step: f64) -> (f64, f64) {
    match moved {
        Some(moved) if range.0 + moved < percent + step && range.1 + moved > percent => (
            (range.0 + moved).max(percent),
            (range.1 + moved).min(percent + step),
        ),
        _ => (percent, percent + step),
    }
}

/// The carry that `range` gives: how far above the reading the level likely is.
fn carried(range: (f64, f64), percent: f64, step: f64) -> f64 {
    let at = range.0 + CARRY_AT * (range.1 - range.0) - percent;
    at.clamp(0.0, step - 1e-6)
}

fn is_same_window(
    before: (Option<UtcMs>, UtcMs),
    after: (Option<UtcMs>, UtcMs),
    length: i64,
) -> bool {
    let (resets, at) = before;
    let (later, then) = after;
    match resets {
        Some(end) => end > then && same_cycle(later, end, length),
        None => later.is_none() || at <= then,
    }
}

impl Meter {
    fn new(length_ms: i64) -> Self {
        Self {
            length_ms,
            families: vec![],
            spent: Spent::default(),
            sources: vec![],
            last: None,
            range: [(0.0, 0.0); 3],
            at_reset: None,
            hours: VecDeque::new(),
            open: None,
            sums: Sums::default(),
            origin: None,
            own: None,
            fitted: 0,
            runaway: 0,
            held_until: None,
            spent_at: UtcMs(i64::MIN),
            now: UtcMs(i64::MIN),
        }
    }

    fn family(&mut self, name: &str) -> usize {
        if let Some(at) = self.families.iter().position(|it| it == name) {
            return at;
        }
        self.families.push(name.to_owned());
        self.families.len() - 1
    }

    /// Takes time on to `now`: an hour that is over is fitted, and a window that reset has
    /// what was spent until then.
    fn advance(&mut self, now: UtcMs) {
        if now <= self.now {
            return;
        }
        self.now = now;
        if let Some(last) = &self.last
            && last.resets.is_some_and(|end| end <= now)
            && self.at_reset.is_none()
        {
            self.at_reset = Some(self.spent.clone());
        }
        if self
            .open
            .as_ref()
            .is_some_and(|hour| now.0 >= (hour.number + 1) * HOUR_MS)
        {
            self.close();
        }
    }

    fn spend(&mut self, at: UtcMs, family: &str, parts: &Parts) {
        self.advance(at);
        let family = self.family(family);
        self.spent.add(family, parts);
        self.spent_at = self.spent_at.max(at);
    }

    fn close(&mut self) {
        let Some(hour) = self.open.take() else { return };
        let origin = *self.origin.get_or_insert(hour.number);
        self.sums.add(hour.weight(origin), &hour.a, hour.rise);
        let horizon = hour.number - HORIZON_MS / HOUR_MS;
        self.hours.push_back(Arc::new(hour));
        while let Some(old) = self.hours.front()
            && old.number < horizon
        {
            self.sums.add(-old.weight(origin), &old.a, old.rise);
            self.hours.pop_front();
        }
        self.fitted += 1;
        self.refit();
    }

    fn refit(&mut self) {
        let total: Combo = (0..5).map(|i| (i, 1.0)).collect();
        let watched: Combo = vec![(WATCHED, 1.0)];
        let sums = &self.sums;
        let pooled = sums.fit(std::slice::from_ref(&total), None)[0];
        let kinds: [Combo; 3] = [
            vec![(2, 1.0)],
            vec![(0, 1.0), (3, 1.0), (4, 1.0)],
            vec![(1, 1.0)],
        ];
        let mut columns: Vec<Combo> = kinds.to_vec();
        columns.push(watched.clone());
        let fitted = sums.fit(&columns, None);
        let kind_rates = [fitted[0], fitted[1], fitted[2]];
        let by_kind: f64 = kinds
            .iter()
            .zip(kind_rates)
            .map(|(combo, rate)| rate * sums.total(combo))
            .sum();
        // The families with a column of their own, and the rest at the pooled rate.
        let all = sums.total(&total);
        let own: Vec<usize> = (0..self.families.len())
            .filter(|f| all > 0.0 && sums.total(&vec![(FAMILIES + f, 1.0)]) >= OWN_COLUMN * all)
            .collect();
        let mut rest = total.clone();
        rest.extend(own.iter().map(|f| (FAMILIES + f, -1.0)));
        let mut columns: Vec<Combo> = own.iter().map(|f| vec![(FAMILIES + f, 1.0)]).collect();
        columns.push(watched);
        let fitted = sums.fit(&columns, Some((&rest, pooled)));
        let models: Vec<(String, f64)> = own
            .iter()
            .zip(&fitted)
            .map(|(f, rate)| (self.families[*f].clone(), *rate))
            .collect();
        let by_model = own
            .iter()
            .zip(&fitted)
            .map(|(f, rate)| rate * sums.total(&vec![(FAMILIES + f, 1.0)]))
            .sum::<f64>()
            + pooled * sums.total(&rest);
        let rise = sums.rise();
        let share = (rise > 1e-9).then(|| by_kind.max(by_model) / rise);
        let active = self
            .hours
            .iter()
            .filter(|h| h.rise > 0.0 || h.spent() > 0.0);
        let (hours, rise, spent) = active.fold((0, 0.0, 0.0), |(n, rise, spent), hour| {
            (n + 1, rise + hour.rise, spent + hour.spent())
        });
        self.own = Some(Own {
            rates: Rates {
                pooled,
                kinds: kind_rates,
                models,
            },
            share,
            hours,
            rise,
            spent,
        });
    }

    /// What a rule says from the newest reading of a source at the moment it ends.
    fn from_seen(seen: &Seen, rule: Rule, bound: &Bound, spent: &Spent) -> f64 {
        let at =
            seen.percent + seen.carry[rule.at()] + bound.points(rule, &spent.since(&seen.spent));
        at.max(seen.percent)
    }

    fn read(&mut self, reading: &Reading<'_>, bound: Option<&Bound>, shown: Option<&Live>) {
        self.advance(reading.at);
        let length = self.length_ms;
        let percent = reading.percent;
        // Runaway: readings well under what was shown, in a row. One with no estimate to be
        // judged by breaks the row, as one that is not under it does.
        let is_under = shown
            .is_some_and(|shown| shown.is_added && whole(percent) <= shown.whole - RUNAWAY_POINTS);
        self.runaway = if is_under { self.runaway + 1 } else { 0 };
        if self.runaway >= RUNAWAY_READINGS {
            self.held_until = Some(self.fitted + RUNAWAY_HOURS);
            self.runaway = 0;
        }
        // The pair it makes with the newest reading, whoever said that.
        let pair = self.last.as_ref().and_then(|last| {
            let gap = reading.at.0 - last.at.0;
            let is_pair = gap > 0
                && gap < PAIR_MS
                && percent >= last.percent
                && is_same_window((last.resets, last.at), (reading.resets, reading.at), length);
            is_pair.then(|| (gap, last.percent, self.spent.since(&last.spent)))
        });
        {
            if let Some((gap, before, spent)) = pair {
                let number = reading.at.0.div_euclid(HOUR_MS);
                if self.open.as_ref().is_some_and(|hour| hour.number != number) {
                    self.close();
                }
                let n = FAMILIES + self.families.len();
                let hour = self.open.get_or_insert_with(|| Hour {
                    number,
                    a: vec![0.0; n],
                    rise: 0.0,
                });
                hour.a.resize(n.max(hour.a.len()), 0.0);
                for (sum, part) in hour.a.iter_mut().zip(spent.parts) {
                    *sum += part;
                }
                hour.a[WATCHED] += gap as f64 / HOUR_MS as f64;
                for (f, spent) in spent.families.iter().enumerate() {
                    hour.a[FAMILIES + f] += spent;
                }
                hour.rise += percent - before;
            }
        }
        let place = match self.sources.iter().position(|it| it.name == reading.source) {
            Some(place) => place,
            None => {
                self.sources.push(Source::new(reading.source));
                self.sources.len() - 1
            }
        };
        let spent = Arc::new(self.spent.clone());
        let step = if reading.step > 0.0 {
            reading.step
        } else {
            1.0
        };
        // A reading does not take an estimate off the screens that stood when it came: the
        // estimate goes on from here, for as long as something was spent here in the hour
        // before. Of the window that was read before, or of the one that it started again in.
        let stood = shown.filter(|shown| {
            let spent_lately = self.spent_lately(reading.at);
            let is_its = shown.restarted
                || self.last.as_ref().is_some_and(|last| {
                    is_same_window((last.resets, last.at), (reading.resets, reading.at), length)
                });
            spent_lately && is_its && shown.is_estimate && percent < 100.0
        });
        // Where the reading agrees with it, what is shown does not go back under what the
        // estimate was as the reading came, held inside the reading's step. Never what was
        // shown, which can be what the reading before held: held so, a hold went on from
        // reading to reading, and what was shown stayed at the highest that the estimate had
        // reached while the readings said that point, for hours. Where it says otherwise, it
        // is the reading and its carry: what the estimate was with the first cent spent after
        // it, a moment later, when until then every screen had gone back to the whole reading.
        let kept = stood.map(|shown| match shown.agrees(percent, step) {
            true => in_point(shown.exact, percent, step),
            false => percent,
        });
        let carry = self.carry(reading, step, bound, &spent);
        let source = &mut self.sources[place];
        let chosen = source.chosen();
        let before = source.recent.back().filter(|before| {
            let gap = reading.at.0 - before.at.0;
            (0..=STANDS_MS).contains(&gap)
                && is_same_window(
                    (before.resets, before.at),
                    (reading.resets, reading.at),
                    length,
                )
        });
        let since = before.map(|before| spent.since(&before.spent));
        // The record: what each rule said just before.
        if let (Some(before), Some(since), Some(bound)) = (before, &since, bound)
            && (since.total() > 0.0 || percent != before.percent)
        {
            for rule in Rule::ALL {
                let said = Self::from_seen(before, rule, bound, &spent).min(100.0);
                let miss = (whole(said) - whole(percent)).abs();
                let (misses, weights) = &mut source.record[rule.at()];
                let keep = 0.5_f64.powf(1.0 / RECORD_HALF);
                *misses = *misses * keep + miss;
                *weights = *weights * keep + 1.0;
            }
            source.known += 1;
        }
        // The misses at each age, of the rule chosen.
        if let Some(bound) = bound {
            for (age, misses) in AGES_MS.iter().zip(&mut source.misses) {
                let Some(from) = source
                    .recent
                    .iter()
                    .rposition(|it| it.at.0 <= reading.at.0 - age)
                else {
                    continue;
                };
                let base = &source.recent[from];
                let newest = source.recent.back().map_or(base.at, |it| it.at);
                let is_first = newest == base.at || newest.0 < base.at.0 + age;
                let is_near = reading.at.0 - base.at.0 <= age * 6 / 5 + MINUTE_MS;
                let is_same =
                    is_same_window((base.resets, base.at), (reading.resets, reading.at), length);
                let moved = spent.since(&base.spent).total() > 0.0 || percent != base.percent;
                if is_first && is_near && is_same && moved {
                    let said = Self::from_seen(base, chosen, bound, &spent).min(100.0);
                    if misses.len() == MISSES {
                        misses.pop_front();
                    }
                    misses.push_back(percent - said);
                }
            }
        }
        source.recent.push_back(Seen {
            at: reading.at,
            percent,
            resets: reading.resets,
            spent: Arc::clone(&spent),
            carry,
        });
        while source.recent.len() > 1
            && source
                .recent
                .front()
                .is_some_and(|it| it.at.0 < reading.at.0 - KEPT_MS)
        {
            source.recent.pop_front();
        }
        self.last = Some(Last {
            at: reading.at,
            percent,
            resets: reading.resets,
            source: place,
            spent,
            kept,
        });
        self.at_reset = None;
        if reading.resets.is_some_and(|end| end <= self.now) {
            self.at_reset = Some(self.spent.clone());
        }
    }

    /// Where inside its point the level likely was at `reading`, by each rule: 0.9's carry, one
    /// range over the readings of every source. A reading says that the level is from it to a
    /// step above; what was spent since the newest reading before it, whoever said that, at half
    /// its points, moves that range on; where the range and the reading overlap they narrow each
    /// other, else it starts again at the reading. A reset, a fall or a gap of over an hour starts
    /// it again too. The carry is a quarter of the way up.
    ///
    /// One range for every source, not one for each: of the four ways the replay tried, all
    /// within 0.02 points of each other, this one went least far under the next reading where the
    /// gate looks (`core/docs/live-estimate.md`, "Carry").
    fn carry(
        &mut self,
        reading: &Reading<'_>,
        step: f64,
        bound: Option<&Bound>,
        spent: &Spent,
    ) -> [f64; 3] {
        let percent = reading.percent;
        let this = (reading.at, percent, reading.resets);
        let length = self.length_ms;
        let before = self.last.as_ref().filter(|it| {
            let before = (it.at, it.percent, it.resets);
            follows(before, this, length)
        });
        let mut carry = [0.0; 3];
        for rule in Rule::ALL {
            let moved = before.zip(bound).map(|(before, bound)| {
                CARRY_MOVES * bound.points_between(rule, spent, &before.spent)
            });
            let range = narrow(self.range[rule.at()], moved, percent, step);
            self.range[rule.at()] = range;
            carry[rule.at()] = carried(range, percent, step);
        }
        carry
    }

    fn is_held(&self) -> bool {
        self.held_until.is_some_and(|until| self.fitted < until)
    }

    /// Whether something was spent here in the hour before `at`, of what it was given.
    fn spent_lately(&self, at: UtcMs) -> bool {
        at.0.saturating_sub(self.spent_at.0) <= STANDS_MS
    }

    /// The share of the rise that `bound` explains, on this meter's own hours, by the
    /// per-model rule.
    fn share_with(&self, bound: &Bound) -> Option<f64> {
        let rise = self.sums.rise();
        if rise < YOUNG_RISE {
            return None;
        }
        let explained: f64 = (0..self.families.len())
            .map(|f| bound.families[f] * self.sums.total(&vec![(FAMILIES + f, 1.0)]))
            .sum();
        Some(explained / rise)
    }
}

/// Of the newest misses at an age, how far under and over the estimate the range goes that
/// holds `holds` of them: none until enough are known.
fn spread(misses: &VecDeque<f64>, holds: f64) -> Option<(f64, f64)> {
    if misses.len() < RANGE_FROM {
        return None;
    }
    let mut sorted: Vec<f64> = misses.iter().copied().collect();
    sorted.sort_by(f64::total_cmp);
    let at = |share: f64| {
        let place = share * (sorted.len() - 1) as f64;
        let (low, high) = (place.floor() as usize, place.ceil() as usize);
        let part = place - place.floor();
        sorted[low] + part * (sorted[high] - sorted[low])
    };
    let tail = (1.0 - holds) / 2.0;
    Some((at(tail), at(1.0 - tail)))
}

/// The range in whole points: what readings can be, never under the reading nor over 100, and
/// with the estimate's own whole points in it.
fn bounds((under, over): (f64, f64), exact: f64, reading: f64, whole_points: f64) -> (f64, f64) {
    let low = (exact + under - 1e-9)
        .ceil()
        .max(whole(reading))
        .min(whole_points);
    let high = (exact + over + 1e-9).floor().min(100.0).max(whole_points);
    (low, high)
}

/// The age of [`AGES_MS`] nearest to `age`, as their ratio goes.
fn age_place(age: i64) -> usize {
    let age = age.max(1) as f64;
    let off = |at: &i64| (age / *at as f64).ln().abs();
    let places = 0..AGES_MS.len();
    places
        .min_by(|a, b| off(&AGES_MS[*a]).total_cmp(&off(&AGES_MS[*b])))
        .unwrap_or(0)
}

/// What a meter would say from a source's newest reading, frozen at a moment: what the replay
/// scores later, as if nothing had come after.
#[derive(Debug, Clone)]
pub struct Frozen {
    pub at: UtcMs,
    pub percent: f64,
    pub resets: Option<UtcMs>,
    /// Nothing is added where it stood down. The carry of each rule.
    adds: Option<(Rule, Bound, [f64; 3])>,
    /// Whose rates it went by, where it stands.
    basis: Option<Basis>,
    spent: Spent,
    /// By [`AGES_MS`], and by the shares asked for.
    spreads: Vec<Vec<Option<(f64, f64)>>>,
}

impl Frozen {
    /// Its estimate, with what was spent by then.
    pub fn exact(&self, spent: &Spent) -> f64 {
        match &self.adds {
            Some((rule, _, _)) => self.exact_by(*rule, spent).unwrap_or(self.percent),
            None => self.percent,
        }
    }

    /// What `rule` would have said, where the estimate stands: for the replay's record.
    pub fn exact_by(&self, rule: Rule, spent: &Spent) -> Option<f64> {
        let (_, bound, carries) = self.adds.as_ref()?;
        let added = bound.points(rule, &spent.since(&self.spent));
        Some((self.percent + carries[rule.at()] + added).max(self.percent))
    }

    /// What it would have said without the carry: for the replay.
    pub fn uncarried(&self, spent: &Spent) -> Option<f64> {
        let (rule, bound, _) = self.adds.as_ref()?;
        Some(self.percent + bound.points(*rule, &spent.since(&self.spent)).max(0.0))
    }

    pub fn stands(&self) -> bool {
        self.adds.is_some()
    }

    /// The rule it goes by, where it stands.
    pub fn rule(&self) -> Option<Rule> {
        self.adds.as_ref().map(|(rule, _, _)| *rule)
    }

    /// Whose rates it goes by, where it stands.
    pub fn basis(&self) -> Option<Basis> {
        self.basis
    }

    /// The carry of the rule it goes by, where it stands.
    pub fn carry(&self) -> Option<f64> {
        self.adds
            .as_ref()
            .map(|(rule, _, carries)| carries[rule.at()])
    }

    /// Whether anything was spent since.
    pub fn spent_since(&self, spent: &Spent) -> bool {
        spent.since(&self.spent).total() > 0.0
    }

    /// The range that would be said with `exact` at `age_ms`, holding the `share`th of the
    /// shares it was frozen with.
    pub fn range(&self, exact: f64, age_ms: i64, share: usize) -> Option<(f64, f64)> {
        let spread = (*self.spreads.get(age_place(age_ms))?.get(share)?)?;
        let whole_points = whole(exact).min(100.0);
        Some(bounds(spread, exact, self.percent, whole_points))
    }
}

#[derive(Debug, Clone)]
struct Entry {
    kind: String,
    plan: Option<String>,
    meter: Meter,
}

/// The meters of every account's limits, keyed by whoever keeps them.
#[derive(Debug, Clone)]
pub struct Meters<K> {
    meters: BTreeMap<K, Entry>,
}

impl<K> Default for Meters<K> {
    fn default() -> Self {
        Self {
            meters: BTreeMap::new(),
        }
    }
}

impl<K: Ord + Clone> Meters<K> {
    /// A limit of `length_ms`, of a kind that the same limit of other accounts shares, of an
    /// account on `plan`. Known already, it keeps what it has, and takes the plan.
    pub fn add(&mut self, key: K, kind: &str, plan: Option<&str>, length_ms: i64) {
        let entry = self.meters.entry(key).or_insert_with(|| Entry {
            kind: kind.to_owned(),
            plan: None,
            meter: Meter::new(length_ms),
        });
        entry.plan = plan.map(str::to_owned);
    }

    pub fn has(&self, key: &K) -> bool {
        self.meters.contains_key(key)
    }

    pub fn keys(&self) -> impl Iterator<Item = &K> {
        self.meters.keys()
    }

    /// What they hold, about, in bytes: the fitted hours, which every copy of them shares, and
    /// what each copy has of its own (the sums, the misses of each source, and a place for
    /// every hour).
    pub fn bytes(&self) -> (usize, usize) {
        let hours: usize = self.meters.values().map(|it| it.meter.hours.len()).sum();
        let own = self.meters.len() * OWN_BYTES + hours * size_of::<Arc<Hour>>();
        (hours * HOUR_BYTES, own)
    }

    /// What a request of `family` cost, at `at`: no earlier than what came before.
    pub fn spend(&mut self, key: &K, at: UtcMs, family: &str, parts: &Parts) {
        if let Some(entry) = self.meters.get_mut(key) {
            entry.meter.spend(at, family, parts);
        }
    }

    /// A reading, no earlier than what came before.
    pub fn read(&mut self, key: &K, reading: &Reading<'_>) {
        let Some(entry) = self.meters.get_mut(key) else {
            return;
        };
        entry.meter.advance(reading.at);
        let rates = self.rates(key);
        let shown = self.estimate_at(key, reading.at, true).ok();
        let Some(entry) = self.meters.get_mut(key) else {
            return;
        };
        let bound = rates.map(|(rates, _)| Bound::of(&rates, &entry.meter.families));
        entry.meter.read(reading, bound.as_ref(), shown.as_ref());
    }

    /// Takes every meter on to `now`.
    pub fn advance(&mut self, now: UtcMs) {
        for entry in self.meters.values_mut() {
            entry.meter.advance(now);
        }
    }

    /// Whether something was spent on it in the hour before `at`, of what it was given: only
    /// then does an estimate go on across a reading of `at`.
    pub fn spent_lately(&self, key: &K, at: UtcMs) -> bool {
        self.meters
            .get(key)
            .is_some_and(|entry| entry.meter.spent_lately(at))
    }

    /// What has been spent on it, all told.
    pub fn spent(&self, key: &K) -> Option<Spent> {
        Some(self.meters.get(key)?.meter.spent.clone())
    }

    /// The estimate at `now`, which is no earlier than what came in last.
    pub fn estimate(&self, key: &K, now: UtcMs) -> Result<Live, Down> {
        self.estimate_at(key, now, true)
    }

    /// The rates it goes by: its own, or else another account's of the same kind on the same
    /// plan, the one with the most hours.
    fn rates(&self, key: &K) -> Option<(Rates, Basis)> {
        let entry = self.meters.get(key)?;
        if let Some(own) = &entry.meter.own
            && let Some(basis) = own.basis()
        {
            return Some((own.rates.clone(), basis));
        }
        entry.plan.as_ref()?;
        let lenders = self
            .meters
            .iter()
            .filter(|(other, it)| *other != key && it.kind == entry.kind && it.plan == entry.plan);
        let lent = lenders.filter_map(|(_, it)| {
            let own = it.meter.own.as_ref()?;
            own.basis()?;
            let shares = own.share.is_none_or(|share| share >= LOCAL_SHARE);
            (shares && !it.meter.is_held()).then_some(own)
        });
        let lender = lent.max_by_key(|own| own.hours)?;
        Some((lender.rates.clone(), Basis::Tier))
    }

    fn estimate_at(&self, key: &K, now: UtcMs, ages: bool) -> Result<Live, Down> {
        let entry = self.meters.get(key).ok_or(Down::Unknown)?;
        let meter = &entry.meter;
        let last = meter.last.as_ref().ok_or(Down::Unread)?;
        if meter.is_held() {
            return Err(Down::Runaway);
        }
        let (rates, basis) = self.rates(key).ok_or(Down::NoRates)?;
        let bound = Bound::of(&rates, &meter.families);
        if bound.is_nothing() {
            return Err(Down::NoRates);
        }
        let share = match basis {
            Basis::Tier => meter.share_with(&bound),
            _ => meter.own.as_ref().and_then(|own| own.share),
        };
        if share.is_some_and(|share| share < LOCAL_SHARE) {
            return Err(Down::Elsewhere);
        }
        if ages && now.0 - last.at.0 > STANDS_MS {
            return Err(Down::Stale);
        }
        let source = &meter.sources[last.source];
        let rule = match basis {
            Basis::Tier => Rule::PerModel,
            _ => source.chosen(),
        };
        let length = meter.length_ms;
        let reset = last.resets.filter(|end| *end <= now);
        let (level, carry, spent) = match reset {
            Some(end) if now.0 >= end.0 + length => return Err(Down::Over),
            Some(_) => {
                let at_reset = meter.at_reset.as_ref().unwrap_or(&meter.spent);
                (0.0, 0.0, meter.spent.since(at_reset))
            }
            None => {
                let carry = source
                    .recent
                    .back()
                    .map_or(0.0, |seen| seen.carry[rule.at()]);
                (last.percent, carry, meter.spent.since(&last.spent))
            }
        };
        let restarted = reset.is_some();
        let added = bound.points(rule, &spent);
        let exact = (level + carry + added).max(level);
        let is_added = (restarted || added > 0.0) && level < 100.0;
        // It goes on across a reading, and across one that agreed with it what is shown is
        // never under what the estimate was as it came. Its whole points are the estimate's
        // own.
        let kept = last.kept.filter(|_| !restarted && level < 100.0);
        let is_estimate = is_added || kept.is_some();
        let (whole_points, said) = match is_estimate {
            true => (
                whole(exact).min(100.0),
                kept.map_or(exact, |kept| exact.max(kept)),
            ),
            false => (whole(level), level),
        };
        let shown = match is_estimate {
            true => cut(said, whole_points),
            false => level,
        };
        // An estimate of the window that was read ends at its reset, where the next one starts
        // from 0: whoever waits for it to stop looks again then, and does not show the old
        // window's number as the new one's.
        let until = match last.resets {
            Some(end) if !restarted => UtcMs((last.at.0 + STANDS_MS).min(end.0)),
            Some(end) => UtcMs((last.at.0 + STANDS_MS).min(end.0 + length)),
            None => UtcMs(last.at.0 + STANDS_MS),
        };
        let misses = &source.misses[age_place(now.0 - last.at.0)];
        let range = spread(misses, RANGE_HOLDS)
            .filter(|_| !restarted)
            .map(|spread| bounds(spread, exact, level, whole_points));
        Ok(Live {
            exact,
            whole: whole_points,
            shown,
            is_estimate,
            added: whole_points - if restarted { 0.0 } else { whole(level) },
            basis,
            rule,
            until,
            range,
            restarted,
            reading: last.percent,
            read_at: last.at,
            said,
            is_added,
        })
    }

    /// What it would say from `source`'s newest reading, as of now, frozen: for the replay.
    pub fn frozen(&self, key: &K, source: &str, holds: &[f64]) -> Option<Frozen> {
        let entry = self.meters.get(key)?;
        let meter = &entry.meter;
        let place = meter.sources.iter().position(|it| it.name == source)?;
        let seen = meter.sources[place].recent.back()?;
        let adds = (|| {
            if meter.is_held() {
                return None;
            }
            let (rates, basis) = self.rates(key)?;
            let bound = Bound::of(&rates, &meter.families);
            let share = match basis {
                Basis::Tier => meter.share_with(&bound),
                _ => meter.own.as_ref().and_then(|own| own.share),
            };
            if bound.is_nothing() || share.is_some_and(|share| share < LOCAL_SHARE) {
                return None;
            }
            let rule = match basis {
                Basis::Tier => Rule::PerModel,
                _ => meter.sources[place].chosen(),
            };
            Some(((rule, bound, seen.carry), basis))
        })();
        let (adds, basis) = adds.unzip();
        let misses = &meter.sources[place].misses;
        let spreads = misses
            .iter()
            .map(|misses| holds.iter().map(|holds| spread(misses, *holds)).collect())
            .collect();
        Some(Frozen {
            at: seen.at,
            percent: seen.percent,
            resets: seen.resets,
            adds,
            basis,
            spent: Spent::clone(&seen.spent),
            spreads,
        })
    }

    /// The newest reading it took, of any source: when, the level and its reset. What comes
    /// next is believed after it.
    pub fn last_read(&self, key: &K) -> Option<(UtcMs, f64, Option<UtcMs>)> {
        let last = self.meters.get(key)?.meter.last.as_ref()?;
        Some((last.at, last.percent, last.resets))
    }

    /// The source of the newest reading, which an estimate is built on: for the replay.
    pub fn newest_source(&self, key: &K) -> Option<&str> {
        let meter = &self.meters.get(key)?.meter;
        let last = meter.last.as_ref()?;
        Some(meter.sources.get(last.source)?.name.as_str())
    }

    /// The newest reading of each source, oldest first: for the replay.
    pub fn sources(&self, key: &K) -> Vec<(&str, UtcMs)> {
        let Some(entry) = self.meters.get(key) else {
            return vec![];
        };
        let newest = entry
            .meter
            .sources
            .iter()
            .filter_map(|source| Some((source.name.as_str(), source.recent.back()?.at)));
        newest.collect()
    }
}

#[cfg(test)]
mod tests;
