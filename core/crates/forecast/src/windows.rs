//! A limit's readings, cut into its windows.
//!
//! What is believed of a reading depends only on those before it. So a window, its levels and
//! its end come out the same from a history that goes on after some moment as from one that
//! stops there, as far as that moment: the answers can be asked of any time in the past.
//!
//! The same is why a series can be taken on: what was read after some moment is read on from
//! where reading stopped there, and comes out as if everything had been read at once. And why
//! it can forget: a window over before what can still be read again cannot change, so a
//! [`crate::History`] that has walked past it needs no more of it than that it was there.

use std::cmp::Ordering;

use pacer_domain::gate::{FAR_UNDER, PAST_ANSWERS_MS, is_from_before_fall};
use pacer_domain::{LimitReading, UtcMs, WindowKind, same_cycle};

use crate::MINUTE_MS;

/// Lower than the level by no more than its own [`LimitReading::by_at_most`], a reading says
/// the same level, as the gate has it: a session's answer has the level from when its request
/// was made, and is said in whole percents and a point low; the server's own answer is a point.
///
/// Lower by more, for this long, it fell: the limit was given back before its time, and the
/// moment of its reset stayed where it was. A request that took long explains less. And of a
/// later window, for this long, that window began before this one was due to end: one reading
/// that says so may be a stray.
///
/// A fall is sure at once where the gate believes it at once (`pacer_domain::gate::believe`):
/// somebody asked for the reading, or no answer that came late can be that low. And after one
/// that was asked for, a session that says about as much as before it is an answer from before
/// it, as there.
const SURE_MS: i64 = 10 * MINUTE_MS;
/// Readings of a window further apart than this leave a stretch that nobody read: what it
/// rose by in it is known after it, not when. 0.9's `ReadingCoverage.maxGap`: six polls at
/// the slowest a login is polled.
pub(crate) const UNREAD_MS: i64 = 30 * MINUTE_MS;
/// All of a limit used, in percent: the sources say it in whole ones, and the share of a
/// count can come out a hair under.
pub(crate) const FULL: f64 = 100.0 - 1e-9;

/// What a reading says, as far as a series reads it.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Said {
    at: i64,
    resets: Option<i64>,
    undated: bool,
    /// Somebody asked for it: the level of its moment ([`LimitReading::is_asked`]).
    asked: bool,
    /// By how many points it can be under the level and say the same.
    noise: f64,
    /// How long its window is, if it said.
    length: Option<i64>,
    percent: f64,
    /// The provider said it is refusing requests over this limit.
    refusing: bool,
}

impl Said {
    /// Nothing of a kind of limit that has no reset, or of a reading of no share.
    fn of(reading: &LimitReading) -> Option<Self> {
        if matches!(reading.kind, WindowKind::Continuous | WindowKind::None) {
            return None;
        }
        let fraction = reading.amount.used_fraction()?;
        Some(Self {
            at: reading.at.0,
            resets: reading.resets.map(|resets| resets.0),
            undated: reading.undated,
            asked: reading.is_asked(),
            noise: reading.by_at_most(),
            length: reading.length_ms.filter(|length| *length > 0),
            percent: fraction * 100.0,
            refusing: reading.refusing == Some(true),
        })
    }

    /// The same readings give the same windows, in whatever order they came.
    fn order(&self, other: &Self) -> Ordering {
        let order = (self.at, self.resets, self.undated, self.length).cmp(&(
            other.at,
            other.resets,
            other.undated,
            other.length,
        ));
        order
            .then_with(|| self.percent.total_cmp(&other.percent))
            .then_with(|| self.refusing.cmp(&other.refusing))
            .then_with(|| self.asked.cmp(&other.asked))
            .then_with(|| self.noise.total_cmp(&other.noise))
    }
}

/// What a reading says, as far as a forecast needs it.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Point {
    at: i64,
    percent: f64,
    resets: Option<i64>,
    /// Heard at `at`, and said at any time before.
    undated: bool,
    /// Somebody asked for it.
    asked: bool,
    /// By how many points it can be under the level and say the same.
    noise: f64,
    /// How long its window is, as the newest reading by then that said so had it.
    length_ms: i64,
    /// It says the limit is reached: all of it used, or requests refused.
    full: bool,
}

/// One limit of one account, cut into its windows, the oldest first.
#[derive(Debug, Clone, PartialEq)]
pub struct Series {
    /// As its newest reading had it: what it is named by, never what a forecast goes by.
    length_ms: i64,
    /// Those it did not forget, and the open one, if any: of the place `forgot.count` on
    /// among all of them.
    windows: Vec<Window>,
    /// When the oldest and the newest readings were heard.
    first_heard: i64,
    last_heard: i64,
    forgot: Forgot,
    /// The readings heard from this moment on are kept, and can be read again.
    from: i64,
    /// How far reading got with those heard before then.
    base: Reader,
    /// Those heard since, in the order they are read.
    held: Vec<Said>,
}

/// The windows that were forgotten, and what is still known of them.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Forgot {
    count: usize,
    /// The last of them as it ended: when it reset, when it ended, and its level then.
    last: Option<(i64, i64, u64)>,
    /// Every window over before this was forgotten.
    until: i64,
}

impl Default for Forgot {
    fn default() -> Self {
        Self {
            count: 0,
            last: None,
            until: i64::MIN,
        }
    }
}

impl Series {
    /// From the readings of one limit, from any sources and in any order. Nothing for a limit
    /// whose length nobody said, or that has no moment of reset.
    ///
    /// Each reading is taken as it was known when it was heard: a reading that does not say how
    /// long the window is has the length of the last one before it that did, and a reading of a
    /// kind of limit that has no reset says nothing of any window. So what comes later never
    /// changes the windows before it.
    ///
    /// What is heard after the newest of them can be [taken in](Self::again) later.
    pub fn of<'a>(readings: impl IntoIterator<Item = &'a LimitReading>) -> Option<Self> {
        let said = sorted(readings.into_iter().filter_map(Said::of));
        let from = said
            .last()
            .map_or(i64::MIN, |last| last.at.saturating_add(1));
        Self::made(said, from)
    }

    /// As [`of`](Self::of), keeping what was heard from `from` on: what was read again from then
    /// on can [be taken in](Self::again) in its place.
    pub fn of_keeping<R: std::borrow::Borrow<LimitReading>>(
        readings: impl IntoIterator<Item = R>,
        from: UtcMs,
    ) -> Option<Self> {
        let said = readings.into_iter().filter_map(|it| Said::of(it.borrow()));
        Self::made(sorted(said), from.0)
    }

    fn made(mut said: Vec<Said>, from: i64) -> Option<Self> {
        let held = said.split_off(said.partition_point(|it| it.at < from));
        let mut base = Reader::default();
        let mut windows = vec![];
        for one in &said {
            windows.extend(base.read(one));
        }
        drop(said);
        let mut series = Self {
            length_ms: 0,
            windows,
            first_heard: 0,
            last_heard: 0,
            forgot: Forgot::default(),
            from,
            base,
            held,
        };
        let windows = series.read_on(&series.held)?;
        series.take(windows);
        Some(series)
    }

    /// Takes in what was heard from `since` on, in place of what it had of then: what is new,
    /// what was stored late, and what was stored again, as a better copy of a reading. As if it
    /// had been made of all of them at once: what came before `since` is what it was.
    ///
    /// False, and nothing changed, where it did not keep that much ([`Self::kept_from`]), or
    /// where nothing would be left that it can place.
    pub fn again<R: std::borrow::Borrow<LimitReading>>(
        &mut self,
        since: UtcMs,
        readings: impl IntoIterator<Item = R>,
    ) -> bool {
        if since.0 < self.from {
            return false;
        }
        let said = readings.into_iter().filter_map(|it| Said::of(it.borrow()));
        let new = sorted(said.filter(|it| it.at >= since.0));
        let kept = self.held.partition_point(|it| it.at < since.0);
        let mut held = Vec::with_capacity(kept + new.len());
        held.extend_from_slice(&self.held[..kept]);
        held.extend(new);
        let Some(windows) = self.read_on(&held) else {
            return false;
        };
        self.held = held;
        self.take(windows);
        true
    }

    /// From when on what was heard can be [read again](Self::again).
    pub fn kept_from(&self) -> UtcMs {
        UtcMs(self.from)
    }

    /// Forgets what was heard before `until`, and the windows over by then, but what tells it
    /// from another series: how many they were, and the last as it ended. From then on, what
    /// was heard can be read again only from `until` on, and what it holds stops growing: no
    /// more than the windows not over by then, and the readings heard since.
    ///
    /// A [`crate::History`] of it that was walked to `until` or later needs nothing more of
    /// them, and is taken on as before. Only one of a series that forgot nothing can be made,
    /// and one walked to less than `until` holds no longer: both answer nothing.
    pub fn forget(&mut self, until: UtcMs) {
        let until = until.0;
        // Nothing heard before then is read again.
        if until > self.from {
            let read = self.held.partition_point(|it| it.at < until);
            for one in self.held.drain(..read) {
                // Ended in the windows already.
                let _ = self.base.read(&one);
            }
            self.from = until;
        }
        // Over before anything that can be read again, and so as it will stay: a window that
        // was over then ended at its reset or when the next began, both before.
        let over = self.windows.partition_point(|window| window.end < until);
        if over > 0 {
            let last = &self.windows[over - 1];
            self.forgot.last = Some((last.resets, last.end, last.last().to_bits()));
            self.forgot.count += over;
            self.windows.drain(..over);
        }
        self.forgot.until = self.forgot.until.max(until);
        self.windows.shrink_to_fit();
        self.held.shrink_to_fit();
    }

    /// Whether it forgot any window.
    pub(crate) fn forgot_any(&self) -> bool {
        self.forgot.count > 0
    }

    /// The windows from what is kept of the reading before `from` on, with `held` read after.
    /// Nothing where it would have no reading that it can place.
    fn read_on(&self, held: &[Said]) -> Option<Read> {
        let mut reader = self.base.clone();
        let mut ended = vec![];
        for one in held {
            if let Some(window) = reader.read(one) {
                // Its place among all the windows.
                if reader.count > self.forgot.count {
                    ended.push(window);
                }
            }
        }
        reader.first?;
        Some(Read { reader, ended })
    }

    fn take(&mut self, read: Read) {
        let Read { reader, ended } = read;
        // Those that ended before what was read again stay as they were.
        let before = self.base.count.saturating_sub(self.forgot.count);
        self.windows.truncate(before);
        self.windows.extend(ended);
        let open = reader
            .open
            .as_ref()
            .filter(|_| reader.count >= self.forgot.count);
        self.windows.extend(open.map(|open| open.window.clone()));
        if let (Some(first), Some((last, length_ms))) = (reader.first, reader.last) {
            (self.first_heard, self.last_heard, self.length_ms) = (first, last, length_ms);
        }
    }

    pub fn length_ms(&self) -> i64 {
        self.length_ms
    }

    pub fn last_heard(&self) -> Option<i64> {
        Some(self.last_heard)
    }

    /// What tells it from another series at `at`: when it was first heard, and how many of its
    /// windows were over by then, the last of them as it ended. Of a moment before what it
    /// forgot, nothing that another has.
    pub(crate) fn mark(&self, at: i64) -> Mark {
        if at < self.forgot.until {
            return Mark::UNKNOWN;
        }
        let ended = self.windows.partition_point(|window| window.end <= at);
        let last = match ended.checked_sub(1) {
            Some(last) => {
                let window = &self.windows[last];
                Some((window.resets, window.end, window.last().to_bits()))
            }
            None => self.forgot.last,
        };
        Mark {
            first_heard: self.first_heard,
            ended: self.forgot.count + ended,
            last,
        }
    }

    /// Whether a window `length_ms` long ended after `after`, by `until`. Where it forgot what
    /// ended then, as if one had.
    pub(crate) fn ended_between(&self, length_ms: i64, after: i64, until: i64) -> bool {
        if after < self.forgot.until && until >= after {
            return true;
        }
        let from = self.windows.partition_point(|window| window.end <= after);
        self.windows[from..]
            .iter()
            .take_while(|window| window.end <= until)
            .any(|window| window.length_ms == length_ms)
    }

    /// Those it did not forget, and the open one: the first is the [`Self::first_nth`] of all.
    pub(crate) fn windows(&self) -> &[Window] {
        &self.windows
    }

    /// The place among all its windows of the first of [`Self::windows`].
    pub(crate) fn first_nth(&self) -> usize {
        self.forgot.count
    }

    /// The window that is open at `now`, if one is. Nothing of a moment before what it forgot.
    pub(crate) fn open_at(&self, now: i64) -> Option<&Window> {
        if now < self.forgot.until {
            return None;
        }
        // Windows follow each other, so only the last one begun by then can be open.
        let begun = self.windows.partition_point(|window| window.first() <= now);
        let window = &self.windows[begun.checked_sub(1)?];
        (window.end > now).then_some(window)
    }

    /// What it takes, in bytes: its windows, and what it keeps to read again.
    pub fn bytes(&self) -> usize {
        let windows: usize = self.windows.iter().map(Window::bytes).sum();
        let base = self
            .base
            .open
            .as_ref()
            .map_or(0, |open| open.window.bytes());
        size_of::<Self>()
            + windows
            + (self.windows.capacity() - self.windows.len()) * size_of::<Window>()
            + base
            + self.held.capacity() * size_of::<Said>()
    }
}

fn sorted(said: impl Iterator<Item = Said>) -> Vec<Said> {
    let mut said: Vec<Said> = said.collect();
    said.sort_by(Said::order);
    said
}

/// What reading on gave: where it got, and the windows that ended meanwhile and were not
/// forgotten.
struct Read {
    reader: Reader,
    ended: Vec<Window>,
}

/// See [`Series::mark`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Mark {
    first_heard: i64,
    ended: usize,
    last: Option<(i64, i64, u64)>,
}

impl Mark {
    /// What no series has.
    const UNKNOWN: Self = Self {
        first_heard: i64::MIN,
        ended: usize::MAX,
        last: None,
    };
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
    /// Each stretch longer than [`UNREAD_MS`] between one reading of it and the next: when the
    /// one was heard, and the next.
    unread: Vec<(i64, i64)>,
    /// When a reading first said that it was reached, and the first after each time it fell:
    /// all of it used, or the provider refusing requests over it.
    full: Vec<i64>,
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

    /// The level after each reading that changed it, the first reading's too: when it was
    /// said, and how full. Oldest first.
    pub fn changes(&self) -> &[(i64, f64)] {
        &self.levels
    }

    /// Up to when it was read at `at`, as far as anyone knew then: the last reading by then,
    /// where that was longer than [`UNREAD_MS`] before; else `at` itself, as nobody can tell
    /// whether a reading since was missed. The same of a series that goes on after `at` and of
    /// one that stops there.
    pub fn read_until(&self, at: i64) -> i64 {
        let before = self.unread.partition_point(|(from, _)| *from < at);
        let last = match before.checked_sub(1).map(|nth| self.unread[nth]) {
            Some((from, to)) if at < to => from,
            _ if self.heard <= at => self.heard,
            _ => at,
        };
        if at - last > UNREAD_MS { last } else { at }
    }

    /// Whether `percent`, said at `at`, is under the level of [`PAST_ANSWERS_MS`] before, and
    /// under every level since, by more than an answer that came late can be: more than `noise`
    /// and [`FAR_UNDER`]. Not where that level is not known, or where the window began since.
    fn is_past_answers(&self, at: i64, percent: f64, noise: f64) -> bool {
        let since = at - PAST_ANSWERS_MS;
        let Some(then) = self.level(since) else {
            return false;
        };
        let later = self.levels.iter().filter(|(when, _)| *when > since);
        let lowest = later.map(|(_, level)| *level).fold(then, f64::min);
        percent < lowest - noise - FAR_UNDER
    }

    /// The stretches nobody read, the oldest first: see [`UNREAD_MS`].
    pub fn unread(&self) -> &[(i64, i64)] {
        &self.unread
    }

    /// Where it ended.
    pub fn last(&self) -> f64 {
        self.levels.last().map_or(0.0, |(_, level)| *level)
    }

    /// When a reading after `at` first said that it was reached. Of a moment after which it
    /// did not fall, that is in the same stretch of the window: it was not given back between.
    pub fn reached_after(&self, at: i64) -> Option<i64> {
        self.full.iter().copied().find(|full| *full > at)
    }

    fn bytes(&self) -> usize {
        size_of::<Self>()
            + self.levels.capacity() * size_of::<(i64, f64)>()
            + self.unread.capacity() * size_of::<(i64, i64)>()
            + self.full.capacity() * size_of::<i64>()
    }
}

/// How far reading got: what it goes on from with the next reading.
#[derive(Debug, Clone, PartialEq, Default)]
struct Reader {
    /// How long windows are, as the newest reading that said so had it.
    length: Option<i64>,
    /// When the first reading that could be placed was heard, and the newest with its length.
    first: Option<i64>,
    last: Option<(i64, i64)>,
    /// Of the last window that ended: when it resets, and how long it is.
    ended: Option<(i64, i64)>,
    /// How many ended.
    count: usize,
    open: Option<Open>,
}

impl Reader {
    /// Reads one more, after those read so far in the order of [`Said::order`]. The window that
    /// ended with it, if one did: one at most.
    fn read(&mut self, said: &Said) -> Option<Window> {
        self.length = said.length.or(self.length);
        // Before anybody said how long its windows are, none of them can be placed.
        let length_ms = self.length?;
        self.first.get_or_insert(said.at);
        self.last = Some((said.at, length_ms));
        let point = Point {
            at: said.at,
            percent: said.percent,
            resets: said.resets,
            undated: said.undated,
            asked: said.asked,
            noise: said.noise,
            length_ms,
            full: said.percent >= FULL || said.refusing,
        };
        // Over when it was heard: it says nothing of what is open.
        if point.resets.is_some_and(|resets| resets <= point.at) {
            return None;
        }
        let mut ended = None;
        if let Some(reading) = self.open.as_mut() {
            let (cycle, length_ms) = (reading.window.resets, reading.window.length_ms);
            if point.at < cycle {
                let resets = point.resets.map(UtcMs);
                if same_cycle(resets, UtcMs(cycle), length_ms) {
                    reading.take(&point);
                } else if let Some(next) = point.resets.filter(|next| *next > cycle)
                    && !point.undated
                    && let Some((resets, level)) = reading.later(&point, next)
                {
                    // The next window began before this one was due to end: from now on, as
                    // only now is it sure.
                    let begun = Open::new(&point, point.at, level, resets);
                    let mut over = std::mem::replace(reading, begun);
                    over.window.end = point.at;
                    return Some(self.ended(over.window));
                }
                // Else of a window before it, or one that has no date says of the next.
                return None;
            }
            ended = self.open.take().map(|over| self.ended(over.window));
        }
        let Some(resets) = point.resets else {
            return ended; // nothing is open: a window that is used begins
        };
        // Told late of the one that just ended.
        let late = self.ended.is_some_and(|(last, length_ms)| {
            same_cycle(Some(UtcMs(resets)), UtcMs(last), length_ms)
        });
        if !late {
            self.open = Some(Open::new(&point, point.at, point.percent, resets));
        }
        ended
    }

    fn ended(&mut self, window: Window) -> Window {
        self.ended = Some((window.resets, window.length_ms));
        self.count += 1;
        window
    }
}

/// The window being read, and what may say that it fell, or that the next one began.
#[derive(Debug, Clone, PartialEq)]
struct Open {
    window: Window,
    /// Lower than the level since then, and the highest since.
    lower: Option<(i64, f64)>,
    /// Of a later window since then: when that one resets, as the first of them said, and the
    /// highest they said.
    later: Option<(i64, i64, f64)>,
    /// The last fall that was asked for: when, and the level before it.
    asked_fall: Option<(i64, f64)>,
    /// It is reached, and did not fall since.
    full: bool,
}

impl Open {
    fn new(point: &Point, at: i64, percent: f64, resets: i64) -> Self {
        let mut open = Self {
            window: Window {
                start: resets.saturating_sub(point.length_ms),
                resets,
                end: resets,
                length_ms: point.length_ms,
                levels: vec![(at, percent)],
                fell: None,
                heard: at,
                unread: Vec::new(),
                full: Vec::new(),
            },
            lower: None,
            later: None,
            asked_fall: None,
            full: false,
        };
        open.reached(at, point.full || percent >= FULL);
        open
    }

    fn take(&mut self, point: &Point) {
        if point.at - self.window.heard > UNREAD_MS {
            self.window.unread.push((self.window.heard, point.at));
        }
        self.window.heard = point.at;
        // Of a request from before the last fall that was asked for, and so not of the window now.
        let is_from_before = self.asked_fall.is_some_and(|(fell, from)| {
            is_from_before_fall(fell, from, point.at, point.percent, point.noise)
        });
        if !point.asked && is_from_before {
            return;
        }
        let level = self.window.last();
        // From whenever: it can only show that more was used than anyone knew.
        if point.undated {
            if point.percent > level {
                self.set(point.at, point.percent);
            }
            self.reached(point.at, point.full);
            return;
        }
        // Of this window again: whatever said that the next one began was a stray.
        self.later = None;
        if point.percent >= level - point.noise {
            self.lower = None;
            if point.percent > level {
                self.set(point.at, point.percent);
            }
            self.reached(point.at, point.full);
            return;
        }
        let (since, highest) = match self.lower {
            Some((since, highest)) => (since, highest.max(point.percent)),
            None => (point.at, point.percent),
        };
        self.lower = Some((since, highest));
        let is_far = self
            .window
            .is_past_answers(point.at, point.percent, point.noise);
        let at_once = point.asked || is_far;
        if at_once || point.at - since >= SURE_MS {
            let to = if at_once { point.percent } else { highest };
            if point.asked {
                self.asked_fall = Some((point.at, level));
            }
            self.set(point.at, to);
            self.window.fell = Some(point.at);
            self.lower = None;
            self.full = false;
            self.reached(point.at, to >= FULL);
        }
        // Lower, and refusing: the provider's word that it is reached is worth more.
        self.reached(point.at, point.full);
    }

    /// Whether `full`, said at `at`, is the first word that it is reached since it began or
    /// last fell.
    fn reached(&mut self, at: i64, full: bool) {
        if full && !self.full {
            self.full = true;
            self.window.full.push(at);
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
