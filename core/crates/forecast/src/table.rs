//! What the rules go by: every finished window of a kind of limit, a few snapshots of each,
//! and what each rule had said of it. Derived, and made again from the facts whenever asked.
//!
//! History is walked in order. A window is added once it is over, and only then are its
//! moments scored, so every answer sees only windows that ended before it was asked, and
//! only readings from before. A walk can be taken on later from where it stopped: what it
//! answered stays what it was, as nothing read later changes what was known before.

use std::collections::{HashMap, VecDeque};

use pacer_domain::{UtcMs, Zone};

use crate::claims::Tally;
use crate::diurnal::Cells;
use crate::fits::Seen;
use crate::rules::{self, Answer, Now, Rule};
use crate::spend::{Activity, Grid};
use crate::windows::{Series, Window};
use crate::{
    Besides, DAY_MS, GRID, HALF_LIFE, LAST, LOOKED_AT, MOST_MISSES, RANGE_GAIN, RANGE_HOLDS, RECENT,
};

/// One finished window.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Done {
    pub series: usize,
    /// Its place among the finished windows of its limit.
    pub nth: u32,
    /// When it ended.
    pub ended: i64,
    /// Where it ended.
    pub last: f64,
    /// At each share of the grid but its ends. Nothing where nobody had read it yet, or
    /// where it fell later: what came after says nothing of what was there before.
    pub snaps: [Option<Snap>; GRID - 1],
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Snap {
    pub level: f64,
    pub rise: Option<f64>,
    pub minute: Option<i64>,
}

/// What the rules said at one moment of a window that is over now.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Record {
    pub series: usize,
    /// Its place among the finished windows of its limit.
    pub nth: u32,
    /// When that window ended.
    pub ended: i64,
    pub level: f64,
    pub truth: f64,
    pub values: [f64; Rule::ALL.len()],
    /// Which rules had anything to say ([`Answer::had`]).
    pub had: [bool; Rule::ALL.len()],
    /// Whether it rose over the last tenth before the moment, as far as was known.
    pub rising: bool,
    /// As at that moment, for how like now it was.
    pub rise: Option<f64>,
    pub minute: Option<i64>,
}

/// Every rule's misses at one moment of the grid, of one limit, added up as its windows end:
/// each counts half as much for every [`HALF_LIFE`] windows of the limit that ended after it.
/// Only where it had an answer: so also how many moments' worth that was of each, and what the
/// average pace missed at those.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct Decayed {
    /// The place of the window last added, among those of its limit.
    nth: u32,
    misses: [f64; Rule::ALL.len()],
    answered: [f64; Rule::ALL.len()],
    pace: [f64; Rule::ALL.len()],
}

/// What [`Decayed::as_of`] says.
pub(crate) struct Sums {
    pub misses: [f64; Rule::ALL.len()],
    pub answered: [f64; Rule::ALL.len()],
    pub pace: [f64; Rule::ALL.len()],
}

impl Decayed {
    fn add(&mut self, nth: u32, misses: &[f64; Rule::ALL.len()], had: &[bool; Rule::ALL.len()]) {
        let kept = 0.5_f64.powf(f64::from(nth - self.nth) / HALF_LIFE);
        let pace = misses[Rule::Pace.index()];
        for rule in 0..Rule::ALL.len() {
            let (miss, one, pace) = match had[rule] {
                true => (misses[rule], 1.0, pace),
                false => (0.0, 0.0, 0.0),
            };
            self.misses[rule] = self.misses[rule] * kept + miss;
            self.answered[rule] = self.answered[rule] * kept + one;
            self.pace[rule] = self.pace[rule] * kept + pace;
        }
        self.nth = nth;
    }

    /// As they count once `count` windows of the limit are over.
    pub fn as_of(&self, count: u32) -> Sums {
        let newest = count.saturating_sub(1).max(self.nth);
        let kept = 0.5_f64.powf(f64::from(newest - self.nth) / HALF_LIFE);
        Sums {
            misses: self.misses.map(|miss| miss * kept),
            answered: self.answered.map(|it| it * kept),
            pace: self.pace.map(|it| it * kept),
        }
    }
}

/// A count kept for a test. It says nothing of what a table goes by, so two tables are equal
/// whatever each counted: one that answered is still the one made at once.
#[cfg(test)]
#[derive(Clone, Default)]
pub(crate) struct Counted(pub std::cell::Cell<usize>);

#[cfg(test)]
impl PartialEq for Counted {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

#[derive(Clone, PartialEq)]
pub(crate) struct Table {
    length_ms: i64,
    /// By limit: its newest finished windows, the oldest first. Only as many as an answer
    /// looks at ([`LOOKED_AT`]): those before them are dropped, so what it holds stops
    /// growing once a limit has that many.
    done: Vec<VecDeque<Done>>,
    /// By limit: how many of its windows are over.
    counts: Vec<u32>,
    /// By limit: where its newest finished windows ended, as many as [`LAST`].
    ends: Vec<VecDeque<f64>>,
    /// By the moment of the grid: the newest records, in the order their windows ended. As
    /// many as an answer looks at ([`MOST_MISSES`]).
    by_moment: Vec<VecDeque<Record>>,
    /// By limit: the records of its newest window that has any, in the order they were made.
    last_window: Vec<Vec<Record>>,
    /// Every rule's misses, by limit and by the moment of the grid.
    misses: Vec<Vec<Decayed>>,
    /// What was claimed besides, the same way.
    tallies: Vec<Vec<Tally>>,
    /// By rule: how much of its earlier misses its range holds, as it stands now.
    levels: [f64; Rule::ALL.len()],
    /// By limit: how fast its windows that are over filled at each hour of each weekday.
    cells: Vec<Cells>,
    /// How many past moments the answers weighed, for a test that this grows as history does
    /// and not faster.
    #[cfg(test)]
    pub weighed: Counted,
}

impl Table {
    fn new(series: usize, length_ms: i64) -> Self {
        Self {
            length_ms,
            done: vec![VecDeque::new(); series],
            counts: vec![0; series],
            ends: vec![VecDeque::new(); series],
            by_moment: vec![VecDeque::new(); GRID],
            last_window: vec![vec![]; series],
            misses: vec![vec![Decayed::default(); GRID]; series],
            tallies: vec![vec![Tally::default(); GRID]; series],
            levels: [RANGE_HOLDS; Rule::ALL.len()],
            cells: vec![Cells::default(); series],
            #[cfg(test)]
            weighed: Counted::default(),
        }
    }

    pub fn length_ms(&self) -> i64 {
        self.length_ms
    }

    /// What a window counts against the newest of its limit: half as much for every so many
    /// of them that ended after it.
    pub fn age_weight(&self, series: usize, nth: u32) -> f64 {
        let age = f64::from(self.count(series) - 1 - nth);
        0.5_f64.powf(age / HALF_LIFE)
    }

    /// Of each limit, its newest windows: older ones count for less than a thousandth, and are
    /// not looked at, so an answer takes as long after years as after months.
    pub fn done_near(&self) -> impl Iterator<Item = &Done> {
        self.done.iter().flat_map(move |done| {
            done.iter().inspect(|_| {
                #[cfg(test)]
                self.weighed.0.set(self.weighed.0.get() + 1);
            })
        })
    }

    pub fn count(&self, series: usize) -> u32 {
        self.counts[series]
    }

    pub fn series(&self) -> usize {
        self.counts.len()
    }

    /// Where its newest finished windows ended, the oldest first: [`LAST`] at most.
    pub fn ends(&self, series: usize) -> impl Iterator<Item = f64> {
        self.ends[series].iter().copied()
    }

    /// The moments of the grid within `band` of `share`.
    pub fn moments_near(share: f64, band: f64) -> impl Iterator<Item = usize> {
        (1..GRID).filter(move |nth| (moment(*nth) - share).abs() < band)
    }

    /// Of one moment of the grid, the newest first.
    pub fn records_at(&self, nth: usize) -> impl Iterator<Item = &Record> {
        self.by_moment[nth].iter().rev().inspect(|_| {
            #[cfg(test)]
            self.weighed.0.set(self.weighed.0.get() + 1);
        })
    }

    /// Every rule's misses at one moment of the grid, of one limit.
    pub fn misses_at(&self, series: usize, nth: usize) -> &Decayed {
        &self.misses[series][nth]
    }

    /// What was claimed at one moment of the grid, of one limit, and how that went.
    pub fn tally_at(&self, series: usize, nth: usize) -> &Tally {
        &self.tallies[series][nth]
    }

    /// How much of a rule's earlier misses its range is to hold now: four in five at first,
    /// then more after each moment it did not hold, and less after each that it did, by
    /// [`RANGE_GAIN`] of how far that was from four in five. So four in five of the moments
    /// of this kind of limit are within their range, however much more or less they miss
    /// than those before them (adaptive conformal inference, Gibbs and Candès, 2021).
    pub fn level(&self, rule: Rule) -> f64 {
        self.levels[rule.index()]
    }

    /// Of one limit, the records of its newest window that has any, the oldest first.
    pub fn last_window(&self, series: usize) -> &[Record] {
        &self.last_window[series]
    }

    /// Of one limit, how fast its windows that are over filled at each hour of each weekday.
    pub fn cells(&self, series: usize) -> &Cells {
        &self.cells[series]
    }

    pub fn bytes(&self) -> usize {
        let done: usize = self.done.iter().map(VecDeque::len).sum();
        let records: usize = self.by_moment.iter().map(VecDeque::len).sum::<usize>()
            + self.last_window.iter().map(Vec::len).sum::<usize>();
        let ends: usize = self.ends.iter().map(VecDeque::len).sum();
        done * size_of::<Done>()
            + records * size_of::<Record>()
            + ends * size_of::<f64>()
            + self.counts.len() * size_of::<u32>()
            + self.misses.len() * GRID * (size_of::<Decayed>() + size_of::<Tally>())
            + self.cells.len() * size_of::<Cells>()
    }

    /// Of the moments, those that are scored: not those before a fall, as the level then
    /// was not there any more at the end, and no rule says less than the level.
    fn add(&mut self, done: Done, moments: Vec<Waiting>) {
        let (series, last, ended, nth) = (done.series, done.last, done.ended, done.nth);
        // What an answer no longer looks at goes: a window older than the newest so many of
        // its limit counts for less than a thousandth, and only the newest records of each
        // moment of the grid are weighed (2026-12-22: 47 MB after two years of six accounts).
        let kept = &mut self.done[series];
        kept.push_back(done);
        if kept.len() > (LOOKED_AT * HALF_LIFE) as usize {
            kept.pop_front();
        }
        self.counts[series] += 1;
        let ends = &mut self.ends[series];
        ends.push_back(last);
        if ends.len() > LAST {
            ends.pop_front();
        }
        let mut window = vec![];
        for one in moments.into_iter().filter(|it| !it.fell_later) {
            for (level, range) in self.levels.iter_mut().zip(&one.answer.ranges) {
                let Some((low, high)) = range else {
                    continue;
                };
                let held = (low - 1e-9..=high + 1e-9).contains(&last);
                let off = f64::from(u8::from(held)) - RANGE_HOLDS;
                *level = (*level - RANGE_GAIN * off).clamp(0.5, 0.99);
            }
            let values = one.answer.values;
            let record = Record {
                series,
                nth,
                ended,
                level: one.now.level,
                truth: last,
                values,
                had: one.answer.had,
                rising: one.now.rise.is_none_or(|rise| rise > 0.0),
                rise: one.now.rise,
                minute: one.now.minute,
            };
            let at = &mut self.by_moment[one.grid];
            at.push_back(record.clone());
            if at.len() > MOST_MISSES {
                at.pop_front();
            }
            window.push(record);
            let misses = values.map(|value| (value - last).abs());
            self.misses[series][one.grid].add(nth, &misses, &one.answer.had);
            let reached_in = one.reached.map(|reached| reached - one.now.at);
            self.tallies[series][one.grid].add(nth, &one.answer.said, reached_in);
        }
        if !window.is_empty() {
            self.last_window[series] = window;
        }
    }
}

/// The share of the window at which moment `nth` of the grid is scored: between two
/// snapshots, as a question asked at any time is.
pub(crate) fn moment(nth: usize) -> f64 {
    (nth as f64 + 0.5) / GRID as f64
}

fn snapshot(window: &Window, at: i64, length_ms: i64, zone: &Zone) -> Option<Snap> {
    let after_fall = window.fell.is_none_or(|fell| at >= fell);
    if at >= window.end || !after_fall {
        return None;
    }
    let level = window.level(at)?;
    Some(Snap {
        level,
        rise: rules::rise(window, at, length_ms, level),
        minute: (length_ms < DAY_MS).then(|| zone.minute_of_day(UtcMs(at))),
    })
}

/// A moment of a window that is over, with what each rule said then.
#[derive(Debug, Clone, PartialEq)]
pub struct Moment {
    /// Its place among the limits given.
    pub series: usize,
    pub resets: UtcMs,
    pub at: UtcMs,
    /// Of the window gone.
    pub share: f64,
    pub level: f64,
    /// Where it ended.
    pub truth: f64,
    pub answer: Answer,
    /// It fell after this moment: the limit was given back before its time, and where it
    /// ended says nothing of where it would have.
    pub fell_later: bool,
    /// Nobody read its window in the last tenth of it: where it ended may be more than was
    /// known.
    pub unread_end: bool,
    /// When a reading after the moment first said that the limit was reached: all of it used,
    /// or requests refused.
    pub reached: Option<UtcMs>,
}

/// A moment answered, of a window not over yet.
#[derive(Debug, Clone, PartialEq)]
struct Waiting {
    grid: usize,
    now: Now,
    answer: Answer,
    /// Said once its window is over.
    fell_later: bool,
    reached: Option<i64>,
}

/// History walked up to a moment, for windows of one length.
#[derive(Clone, PartialEq)]
pub(crate) struct Walk {
    pub table: Table,
    /// Walked up to and with this instant.
    until: i64,
    /// By limit and window.
    waiting: HashMap<(usize, usize), Vec<Waiting>>,
}

/// What an event of a walk is: in this order at one instant.
const END: u8 = 0;
const MOMENT: u8 = 1;
const PROBE: u8 = 2;

impl Walk {
    pub fn new(series: usize, length_ms: i64) -> Self {
        Self {
            table: Table::new(series, length_ms),
            until: i64::MIN,
            waiting: HashMap::new(),
        }
    }

    pub fn until(&self) -> i64 {
        self.until
    }

    /// On to `until`, with it: every moment of every window of the table's length, and every
    /// end. Gives the moments of the windows that ended meanwhile, in the order they ended.
    /// `series` are those it was walked with so far, with whatever was read since.
    pub fn to(
        &mut self,
        series: &[&Series],
        zone: &Zone,
        until: i64,
        besides: &Besides,
    ) -> Vec<Moment> {
        self.probing(series, zone, until, besides, &[]).0
    }

    /// [`Self::to`], and asked besides at each share of `shares` of every window, without
    /// those moments counting for anything: what was said then, of the windows that ended.
    pub fn probing(
        &mut self,
        series: &[&Series],
        zone: &Zone,
        until: i64,
        besides: &Besides,
        shares: &[f64],
    ) -> (Vec<Moment>, Vec<Moment>) {
        let from = self.until;
        if until <= from {
            return (vec![], vec![]);
        }
        let length_ms = self.table.length_ms;
        // (when, what, limit, window, moment of the grid or share). An end comes before a
        // moment of the same instant: that window is over by then.
        let mut events: Vec<(i64, u8, usize, usize, usize)> = vec![];
        for (place, one) in series.iter().enumerate() {
            let windows = one.windows();
            // What was over by then has nothing more to say, and may be forgotten.
            let open = windows.partition_point(|window| window.end <= from);
            for (nth, window) in windows.iter().enumerate().skip(open) {
                // Its place among all the windows of its limit, forgotten or not.
                let nth = one.first_nth() + nth;
                if window.first() > until {
                    break;
                }
                if window.length_ms != length_ms {
                    continue;
                }
                if window.end <= until {
                    events.push((window.end, END, place, nth, 0));
                }
                let at = |share: f64| window.start + (share * length_ms as f64) as i64;
                let new = |at: i64| from < at && at <= until && at < window.end;
                for grid in 1..GRID {
                    let at = at(moment(grid));
                    if new(at) && at >= window.first() {
                        events.push((at, MOMENT, place, nth, grid));
                    }
                }
                for (asked, share) in shares.iter().enumerate() {
                    let at = at(*share);
                    if new(at) && at >= window.first() {
                        events.push((at, PROBE, place, nth, asked));
                    }
                }
            }
        }
        events.sort_unstable();
        let activity: Vec<Option<Activity>> = (0..series.len())
            .map(|place| Activity::of(besides.spend.of(place), zone))
            .collect();
        let mut priors: HashMap<(usize, i64), Option<Grid>> = HashMap::new();
        let mut probes: HashMap<(usize, usize), Vec<Waiting>> = HashMap::new();
        let (mut moments, mut probed) = (vec![], vec![]);
        for (at, kind, place, nth, grid) in events {
            let one = series[place];
            let window = &one.windows()[nth - one.first_nth()];
            if kind != END {
                let Some(now) = Now::of(window, at, length_ms, zone) else {
                    continue;
                };
                let today = zone.day_of(UtcMs(at));
                let prior = priors
                    .entry((place, today.0))
                    .or_insert_with(|| activity[place].as_ref().and_then(|it| it.grid(today)));
                let graded = (kind == MOMENT).then_some(grid);
                let given = rules::given(
                    &self.table,
                    place,
                    window,
                    &now,
                    zone,
                    besides,
                    prior.as_ref(),
                    graded,
                );
                let answer = rules::answer(&self.table, place, &now, &given);
                let waiting = match kind {
                    MOMENT => self.waiting.entry((place, nth)).or_default(),
                    _ => probes.entry((place, nth)).or_default(),
                };
                waiting.push(Waiting {
                    grid,
                    now,
                    answer,
                    fell_later: false,
                    reached: None,
                });
                continue;
            }
            let mut waits = self.waiting.remove(&(place, nth)).unwrap_or_default();
            let mut asked = probes.remove(&(place, nth)).unwrap_or_default();
            // Only once it is over: when this was walked, a fall later in the window may not
            // have been heard yet, and a history taken on would say otherwise than one made.
            for one in waits.iter_mut().chain(&mut asked) {
                one.fell_later = window.fell.is_some_and(|fell| fell > one.now.at);
                one.reached = window.reached_after(one.now.at);
            }
            let snaps = std::array::from_fn(|before| {
                let share = (before + 1) as f64 / GRID as f64;
                let at = window.start + (share * length_ms as f64) as i64;
                snapshot(window, at, length_ms, zone)
            });
            let unread_end = window.end - window.heard > (RECENT * length_ms as f64) as i64;
            let moment = |one: &Waiting| Moment {
                series: place,
                resets: UtcMs(window.resets),
                at: UtcMs(one.now.at),
                share: one.now.share,
                level: one.now.level,
                truth: window.last(),
                answer: one.answer.clone(),
                fell_later: one.fell_later,
                unread_end,
                reached: one.reached.map(UtcMs),
            };
            moments.extend(waits.iter().map(moment));
            probed.extend(asked.iter().map(moment));
            if let Some(seen) = Seen::of(window, window.end - 1) {
                self.table.cells[place].learn(&seen, zone);
            }
            let done = Done {
                nth: self.table.count(place),
                series: place,
                ended: window.end,
                last: window.last(),
                snaps,
            };
            self.table.add(done, waits);
        }
        self.until = until;
        (moments, probed)
    }
}
