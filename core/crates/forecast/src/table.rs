//! What the rules go by: every finished window of a kind of limit, a few snapshots of each,
//! and what each rule had said of it. Derived, and made again from the facts whenever asked.
//!
//! History is walked in order. A window is added once it is over, and only then are its
//! moments scored, so every answer sees only windows that ended before it was asked, and
//! only readings from before.

use pacer_domain::{UtcMs, Zone};

use crate::rules::{self, Answer, Now, Rule};
use crate::windows::{Series, Window};
use crate::{DAY_MS, GRID};

/// One finished window.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Done {
    pub series: usize,
    /// Its place among the finished windows of its limit.
    pub nth: u32,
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
    /// Its place in [`Table::done`].
    pub window: usize,
    pub level: f64,
    pub truth: f64,
    pub values: [f64; Rule::ALL.len()],
    /// Whether it rose over the last tenth before the moment, as far as was known.
    pub rising: bool,
}

pub(crate) struct Table {
    done: Vec<Done>,
    /// By limit: its finished windows, and where each ended.
    ends: Vec<Vec<f64>>,
    records: Vec<Record>,
    /// Places in `records`, by the moment of the grid, and by limit.
    by_moment: Vec<Vec<usize>>,
    by_series: Vec<Vec<usize>>,
}

impl Table {
    fn new(series: usize) -> Self {
        Self {
            done: vec![],
            ends: vec![vec![]; series],
            records: vec![],
            by_moment: vec![vec![]; GRID],
            by_series: vec![vec![]; series],
        }
    }

    pub fn done(&self) -> &[Done] {
        &self.done
    }

    pub fn count(&self, series: usize) -> u32 {
        u32::try_from(self.ends[series].len()).unwrap_or(u32::MAX)
    }

    pub fn series(&self) -> usize {
        self.ends.len()
    }

    pub fn ends(&self, series: usize) -> &[f64] {
        &self.ends[series]
    }

    /// Of the moments of the grid within `band` of `share`.
    pub fn records_near(&self, share: f64, band: f64) -> impl Iterator<Item = &Record> {
        let near = (1..GRID).filter(move |nth| (moment(*nth) - share).abs() < band);
        let places = near.flat_map(|nth| &self.by_moment[nth]);
        places.map(|place| &self.records[*place])
    }

    /// Of one limit, the oldest first.
    pub fn of_series(&self, series: usize) -> impl DoubleEndedIterator<Item = &Record> {
        self.by_series[series]
            .iter()
            .map(|place| &self.records[*place])
    }

    pub fn bytes(&self) -> usize {
        let places: usize = self
            .by_moment
            .iter()
            .chain(&self.by_series)
            .map(Vec::len)
            .sum();
        let ends: usize = self.ends.iter().map(Vec::len).sum();
        self.done.len() * size_of::<Done>()
            + self.records.len() * size_of::<Record>()
            + (places + ends) * size_of::<usize>()
    }

    fn add(&mut self, done: Done, moments: Vec<(usize, Now, Answer)>) -> Vec<(Now, Answer)> {
        let (series, last) = (done.series, done.last);
        let window = self.done.len();
        self.done.push(done);
        self.ends[series].push(last);
        let mut heard = Vec::with_capacity(moments.len());
        for (nth, now, answer) in moments {
            let place = self.records.len();
            self.records.push(Record {
                series,
                window,
                level: now.level,
                truth: last,
                values: answer.values,
                rising: now.rise.is_none_or(|rise| rise > 0.0),
            });
            self.by_moment[nth].push(place);
            self.by_series[series].push(place);
            heard.push((now, answer));
        }
        heard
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
    /// It fell after this moment: the limit was given back before its time.
    pub fell_later: bool,
}

/// Walks history up to `until` and gives every moment of every window that was over by then,
/// in the order the windows ended. `series` are of one kind and as long as the first.
pub(crate) fn walk(series: &[&Series], zone: &Zone, until: i64) -> (Table, Vec<Moment>) {
    let mut table = Table::new(series.len());
    let Some(length_ms) = series.first().map(|first| first.length_ms()) else {
        return (table, vec![]);
    };
    // (when, 0 for an end and 1 for a moment, limit, window, moment of the grid). An end
    // comes before a moment of the same instant: that window is over by then.
    let mut events: Vec<(i64, u8, usize, usize, usize)> = vec![];
    let mut first_of = vec![];
    let mut count = 0;
    for (place, one) in series.iter().enumerate() {
        first_of.push(count);
        count += one.windows().len();
        for (nth, window) in one.windows().iter().enumerate() {
            if window.end > until {
                continue;
            }
            events.push((window.end, 0, place, nth, 0));
            for grid in 1..GRID {
                let at = window.start + (moment(grid) * length_ms as f64) as i64;
                if at < window.end && at >= window.first() {
                    events.push((at, 1, place, nth, grid));
                }
            }
        }
    }
    events.sort_unstable();
    let mut waiting: Vec<Vec<(usize, Now, Answer)>> = vec![vec![]; count];
    let mut moments = vec![];
    for (at, kind, place, nth, grid) in events {
        let window = &series[place].windows()[nth];
        let waits = &mut waiting[first_of[place] + nth];
        if kind == 1 {
            if let Some(now) = Now::of(window, at, length_ms, zone) {
                waits.push((grid, now, rules::answer(&table, place, &now)));
            }
            continue;
        }
        let snaps = std::array::from_fn(|before| {
            let share = (before + 1) as f64 / GRID as f64;
            let at = window.start + (share * length_ms as f64) as i64;
            snapshot(window, at, length_ms, zone)
        });
        let done = Done {
            series: place,
            nth: table.count(place),
            last: window.last(),
            snaps,
        };
        for (now, answer) in table.add(done, std::mem::take(waits)) {
            moments.push(Moment {
                series: place,
                resets: UtcMs(window.resets),
                at: UtcMs(now.at),
                share: now.share,
                level: now.level,
                truth: window.last(),
                answer,
                fell_later: window.fell.is_some_and(|fell| fell > now.at),
            });
        }
    }
    (table, moments)
}
