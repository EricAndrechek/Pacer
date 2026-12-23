//! A limit's readings, cut into its windows.
//!
//! What is believed of a reading depends only on those before it. So a window, its levels and
//! its end come out the same from a history that goes on after some moment as from one that
//! stops there, as far as that moment: the answers can be asked of any time in the past.

use pacer_domain::{LimitReading, UtcMs, WindowKind, same_cycle};

use crate::MINUTE_MS;
use crate::spend::Spend;

/// Lower than the level by at most this, a reading only arrived late: a session's answer
/// has the level from when its request was made. Two whole percents: the step that they are
/// said in, and the one by which they are said low.
const NOISE: f64 = 2.0;
/// Lower by more, for this long, it fell: the limit was given back before its time, and the
/// moment of its reset stayed where it was. A request that took long explains less. And of a
/// later window, for this long, that window began before this one was due to end: one reading
/// that says so may be a stray.
const SURE_MS: i64 = 10 * MINUTE_MS;

/// What a reading says, as far as a forecast needs it.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Point {
    at: i64,
    percent: f64,
    resets: Option<i64>,
    /// Heard at `at`, and said at any time before.
    undated: bool,
    /// How long its window is, as the newest reading by then that said so had it.
    length_ms: i64,
}

/// One limit of one account, cut into its windows, the oldest first.
#[derive(Debug, Clone, PartialEq)]
pub struct Series {
    /// As its newest reading had it: what it is named by, never what a forecast goes by.
    length_ms: i64,
    windows: Vec<Window>,
    /// When the oldest and the newest readings were heard.
    first_heard: i64,
    last_heard: i64,
    /// What was spent on what it counts, when that is known.
    spend: Option<Spend>,
}

impl Series {
    /// From the readings of one limit, from any sources and in any order. Nothing for a limit
    /// whose length nobody said, or that has no moment of reset.
    ///
    /// Each reading is taken as it was known when it was heard: a reading that does not say how
    /// long the window is has the length of the last one before it that did, and a reading of a
    /// kind of limit that has no reset says nothing of any window. So what comes later never
    /// changes the windows before it.
    pub fn of<'a>(readings: impl IntoIterator<Item = &'a LimitReading>) -> Option<Self> {
        let mut said = vec![];
        for reading in readings {
            if matches!(reading.kind, WindowKind::Continuous | WindowKind::None) {
                continue;
            }
            let Some(fraction) = reading.amount.used_fraction() else {
                continue;
            };
            let length = reading.length_ms.filter(|length| *length > 0);
            let resets = reading.resets.map(|resets| resets.0);
            said.push((
                reading.at.0,
                resets,
                reading.undated,
                length,
                fraction * 100.0,
            ));
        }
        // The same readings give the same windows, in whatever order they came.
        said.sort_by(|a, b| {
            let order = (a.0, a.1, a.2, a.3).cmp(&(b.0, b.1, b.2, b.3));
            order.then_with(|| a.4.total_cmp(&b.4))
        });
        let mut points = vec![];
        let mut length = None;
        for (at, resets, undated, said_length, percent) in said {
            length = said_length.or(length);
            // Before anybody said how long its windows are, none of them can be placed.
            let Some(length_ms) = length else {
                continue;
            };
            points.push(Point {
                at,
                percent,
                resets,
                undated,
                length_ms,
            });
        }
        let (first, last) = (points.first()?, points.last()?);
        Some(Self {
            length_ms: last.length_ms,
            first_heard: first.at,
            last_heard: last.at,
            windows: windows(&points),
            spend: None,
        })
    }

    /// With what was spent on what it counts, for the rules that go by money: those of its
    /// account, and of a limit of one model those of that model. Without it, those rules say
    /// what the rules that go by points do.
    ///
    /// Like readings, it is taken to come in order: a quarter hour that was over before a
    /// [`crate::History`] was made, and is spent more in after, wants a new one.
    #[must_use]
    pub fn with_spend(mut self, spend: Spend) -> Self {
        self.spend = Some(spend);
        self
    }

    pub(crate) fn spend(&self) -> Option<&Spend> {
        self.spend.as_ref()
    }

    pub fn length_ms(&self) -> i64 {
        self.length_ms
    }

    pub fn last_heard(&self) -> Option<i64> {
        Some(self.last_heard)
    }

    /// What tells it from another series at `at`: when it was first heard, and how many of its
    /// windows were over by then, the last of them as it ended.
    pub(crate) fn mark(&self, at: i64) -> Mark {
        let ended = self.windows.partition_point(|window| window.end <= at);
        let last = ended.checked_sub(1).map(|last| {
            let window = &self.windows[last];
            (window.resets, window.end, window.last().to_bits())
        });
        Mark {
            first_heard: self.first_heard,
            ended,
            last,
            spent: self.spend.as_ref().map(|spend| spend.by(at).to_bits()),
        }
    }

    /// Whether a window `length_ms` long ended after `after`, by `until`.
    pub(crate) fn ended_between(&self, length_ms: i64, after: i64, until: i64) -> bool {
        let from = self.windows.partition_point(|window| window.end <= after);
        self.windows[from..]
            .iter()
            .take_while(|window| window.end <= until)
            .any(|window| window.length_ms == length_ms)
    }

    pub(crate) fn windows(&self) -> &[Window] {
        &self.windows
    }

    /// The window that is open at `now`, if one is.
    pub(crate) fn open_at(&self, now: i64) -> Option<&Window> {
        // Windows follow each other, so only the last one begun by then can be open.
        let begun = self.windows.partition_point(|window| window.first() <= now);
        let window = &self.windows[begun.checked_sub(1)?];
        (window.end > now).then_some(window)
    }

    /// What its windows and its spending take, for whoever weighs it.
    pub(crate) fn bytes(&self) -> usize {
        let levels: usize = self.windows.iter().map(|it| it.levels.len()).sum();
        let spend = self.spend.as_ref().map_or(0, Spend::bytes);
        self.windows.len() * size_of::<Window>() + levels * size_of::<(i64, f64)>() + spend
    }
}

/// See [`Series::mark`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Mark {
    first_heard: i64,
    ended: usize,
    last: Option<(i64, i64, u64)>,
    /// How much was spent by then.
    spent: Option<u64>,
}

/// One window of one limit, as its readings told it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Window {
    /// When it began: its reset, less its length.
    pub start: i64,
    /// When it resets, as its first reading said.
    pub resets: i64,
    /// Its reset, or when a window after it was sure to have begun, if that came first.
    pub end: i64,
    /// As the reading that began it had it.
    pub length_ms: i64,
    /// The level after each reading that changed it, the first reading's too: when it was
    /// said, and how full. Oldest first, and within the window.
    levels: Vec<(i64, f64)>,
    /// When it was last believed to have fallen.
    pub fell: Option<i64>,
    /// When the last reading of it was heard.
    pub heard: i64,
}

impl Window {
    /// When the first reading of it was heard.
    pub fn first(&self) -> i64 {
        self.levels.first().map_or(self.resets, |(at, _)| *at)
    }

    /// How full it was at `at`, as far as anyone knew then. Nothing before it began, a window
    /// that is given back holds nothing yet; and nothing is known between then and its first
    /// reading.
    pub fn level(&self, at: i64) -> Option<f64> {
        if at <= self.start {
            return Some(0.0);
        }
        let known = self.levels.partition_point(|(when, _)| *when <= at);
        known.checked_sub(1).map(|last| self.levels[last].1)
    }

    /// Where it ended.
    pub fn last(&self) -> f64 {
        self.levels.last().map_or(0.0, |(_, level)| *level)
    }

    /// What the level at `at` counts from, as known then: when it was last given back and
    /// how full it was after that, or its start and nothing.
    pub fn since(&self, at: i64) -> (i64, f64) {
        let known = self.levels.partition_point(|(when, _)| *when <= at);
        // Only a fall makes the level lower than it was.
        let fell = (1..known)
            .rev()
            .find(|nth| self.levels[*nth].1 < self.levels[nth - 1].1);
        fell.map_or((self.start, 0.0), |nth| self.levels[nth])
    }
}

/// The window being read, and what may say that it fell, or that the next one began.
struct Open {
    window: Window,
    /// Lower than the level since then, and the highest since.
    lower: Option<(i64, f64)>,
    /// Of a later window since then: when that one resets, as the first of them said, and the
    /// highest they said.
    later: Option<(i64, i64, f64)>,
}

impl Open {
    fn new(point: &Point, at: i64, percent: f64, resets: i64) -> Self {
        Self {
            window: Window {
                start: resets.saturating_sub(point.length_ms),
                resets,
                end: resets,
                length_ms: point.length_ms,
                levels: vec![(at, percent)],
                fell: None,
                heard: at,
            },
            lower: None,
            later: None,
        }
    }

    fn take(&mut self, point: &Point) {
        self.window.heard = point.at;
        let level = self.window.last();
        // From whenever: it can only show that more was used than anyone knew.
        if point.undated {
            if point.percent > level {
                self.set(point.at, point.percent);
            }
            return;
        }
        // Of this window again: whatever said that the next one began was a stray.
        self.later = None;
        if point.percent >= level - NOISE {
            self.lower = None;
            if point.percent > level {
                self.set(point.at, point.percent);
            }
            return;
        }
        let (since, highest) = match self.lower {
            Some((since, highest)) => (since, highest.max(point.percent)),
            None => (point.at, point.percent),
        };
        self.lower = Some((since, highest));
        if point.at - since >= SURE_MS {
            self.set(point.at, highest);
            self.window.fell = Some(point.at);
            self.lower = None;
        }
    }

    /// A dated reading of a window that resets later than this one. The next window, once
    /// it is sure to have begun: when it resets, and how full it is.
    fn later(&mut self, point: &Point, resets: i64) -> Option<(i64, f64)> {
        let length_ms = self.window.length_ms;
        let (since, first, highest) = match self.later {
            Some((since, first, highest))
                if same_cycle(Some(UtcMs(resets)), UtcMs(first), length_ms) =>
            {
                (since, first, highest.max(point.percent))
            }
            _ => (point.at, resets, point.percent),
        };
        if point.at - since >= SURE_MS {
            self.later = None;
            return Some((first, highest));
        }
        self.later = Some((since, first, highest));
        None
    }

    fn set(&mut self, at: i64, level: f64) {
        self.window.levels.push((at, level));
    }
}

fn windows(points: &[Point]) -> Vec<Window> {
    let mut done: Vec<Window> = vec![];
    let mut open: Option<Open> = None;
    for point in points {
        // Over when it was heard: it says nothing of what is open.
        if point.resets.is_some_and(|resets| resets <= point.at) {
            continue;
        }
        if let Some(reading) = open.as_mut() {
            let (cycle, length_ms) = (reading.window.resets, reading.window.length_ms);
            if point.at < cycle {
                let resets = point.resets.map(UtcMs);
                if same_cycle(resets, UtcMs(cycle), length_ms) {
                    reading.take(point);
                } else if let Some(next) = point.resets.filter(|next| *next > cycle)
                    && !point.undated
                    && let Some((resets, level)) = reading.later(point, next)
                {
                    // The next window began before this one was due to end: from now on, as
                    // only now is it sure.
                    let begun = Open::new(point, point.at, level, resets);
                    let mut ended = std::mem::replace(reading, begun);
                    ended.window.end = point.at;
                    done.push(ended.window);
                }
                // Else of a window before it, or one that has no date says of the next.
                continue;
            }
            if let Some(ended) = open.take() {
                done.push(ended.window);
            }
        }
        let Some(resets) = point.resets else {
            continue; // nothing is open: a window that is used begins
        };
        // Told late of the one that just ended.
        let late = done.last().is_some_and(|last| {
            let resets = Some(UtcMs(resets));
            same_cycle(resets, UtcMs(last.resets), last.length_ms)
        });
        if !late {
            open = Some(Open::new(point, point.at, point.percent, resets));
        }
    }
    done.extend(open.map(|open| open.window));
    done
}
