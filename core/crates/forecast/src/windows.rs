//! A limit's readings, cut into its windows.
//!
//! What is believed of a reading depends only on those before it. So a window, its levels and
//! its end come out the same from a history that goes on after some moment as from one that
//! stops there, as far as that moment: the answers can be asked of any time in the past.

use pacer_domain::{LimitReading, UtcMs, WindowKind, same_cycle};

use crate::MINUTE_MS;

/// Lower than the level by at most this, a reading only arrived late: a session's answer
/// has the level from when its request was made. Two whole percents: the step that they are
/// said in, and the one by which they are said low.
const NOISE: f64 = 2.0;
/// Lower by more, for this long, it fell: the limit was given back before its time, and the
/// moment of its reset stayed where it was. A request that took long explains less.
const SURE_MS: i64 = 10 * MINUTE_MS;

/// What a reading says, as far as a forecast needs it.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Point {
    at: i64,
    percent: f64,
    resets: Option<i64>,
    /// Heard at `at`, and said at any time before.
    undated: bool,
}

/// One limit of one account, cut into its windows, the oldest first.
#[derive(Debug, Clone, PartialEq)]
pub struct Series {
    length_ms: i64,
    windows: Vec<Window>,
    /// When the newest reading was heard.
    last_heard: Option<i64>,
}

impl Series {
    /// From the readings of one limit, from any sources and in any order. Nothing for a limit
    /// whose length nobody said, or that has no moment of reset.
    pub fn of<'a>(readings: impl IntoIterator<Item = &'a LimitReading>) -> Option<Self> {
        let mut points = vec![];
        let mut newest: Option<&LimitReading> = None;
        for reading in readings {
            if newest.is_none_or(|newest| reading.at >= newest.at) {
                newest = Some(reading);
            }
            let Some(fraction) = reading.amount.used_fraction() else {
                continue;
            };
            points.push(Point {
                at: reading.at.0,
                percent: fraction * 100.0,
                resets: reading.resets.map(|resets| resets.0),
                undated: reading.undated,
            });
        }
        let newest = newest?;
        if matches!(newest.kind, WindowKind::Continuous | WindowKind::None) {
            return None;
        }
        let length_ms = newest.length_ms.filter(|length| *length > 0)?;
        // The same readings give the same windows, in whatever order they came.
        points.sort_by(|a, b| {
            let order = (a.at, a.resets, a.undated).cmp(&(b.at, b.resets, b.undated));
            order.then_with(|| a.percent.total_cmp(&b.percent))
        });
        Some(Self {
            length_ms,
            windows: windows(&points, length_ms),
            last_heard: points.last().map(|point| point.at),
        })
    }

    pub fn length_ms(&self) -> i64 {
        self.length_ms
    }

    pub fn last_heard(&self) -> Option<i64> {
        self.last_heard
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

    /// What its windows take, for whoever weighs it.
    pub(crate) fn bytes(&self) -> usize {
        let levels: usize = self.windows.iter().map(|it| it.levels.len()).sum();
        self.windows.len() * size_of::<Window>() + levels * size_of::<(i64, f64)>()
    }
}

/// One window of one limit, as its readings told it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Window {
    /// When it began: its reset, less its length.
    pub start: i64,
    /// When it resets, as its first reading said.
    pub resets: i64,
    /// Its reset, or the first reading of a window after it, if that came first.
    pub end: i64,
    /// The level after each reading that changed it, the first reading's too: when it was
    /// said, and how full. Oldest first, and within the window.
    levels: Vec<(i64, f64)>,
    /// When it was last believed to have fallen.
    pub fell: Option<i64>,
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
}

/// The window being read, and what may say that it fell.
struct Open {
    window: Window,
    /// Lower than the level since then, and the highest since.
    lower: Option<(i64, f64)>,
}

impl Open {
    fn new(point: &Point, resets: i64, length_ms: i64) -> Self {
        Self {
            window: Window {
                start: resets.saturating_sub(length_ms),
                resets,
                end: resets,
                levels: vec![(point.at, point.percent)],
                fell: None,
            },
            lower: None,
        }
    }

    fn take(&mut self, point: &Point) {
        let level = self.window.last();
        // From whenever: it can only show that more was used than anyone knew.
        if point.undated {
            if point.percent > level {
                self.set(point.at, point.percent);
            }
            return;
        }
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

    fn set(&mut self, at: i64, level: f64) {
        self.window.levels.push((at, level));
    }
}

fn windows(points: &[Point], length_ms: i64) -> Vec<Window> {
    let mut done: Vec<Window> = vec![];
    let mut open: Option<Open> = None;
    for point in points {
        // Over when it was heard: it says nothing of what is open.
        if point.resets.is_some_and(|resets| resets <= point.at) {
            continue;
        }
        if let Some(reading) = open.as_mut() {
            let cycle = reading.window.resets;
            if point.at < cycle {
                let resets = point.resets.map(UtcMs);
                if same_cycle(resets, UtcMs(cycle), length_ms) {
                    reading.take(point);
                } else if let Some(next) = point.resets.filter(|next| *next > cycle)
                    && !point.undated
                {
                    // The next window began before this one was due to end.
                    let mut ended = std::mem::replace(reading, Open::new(point, next, length_ms));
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
            same_cycle(resets, UtcMs(last.resets), length_ms)
        });
        if !late {
            open = Some(Open::new(point, resets, length_ms));
        }
    }
    done.extend(open.map(|open| open.window));
    done
}
