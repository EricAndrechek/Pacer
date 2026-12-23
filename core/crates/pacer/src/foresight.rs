//! The forecasts of `/v1/limits/forecast`: `pacer-forecast`, kept for each kind of limit.
//!
//! What a forecast goes by, a [`History`], is worked out once from all of history, which takes
//! a fifth of a second for a few months of six accounts and can take fifteen at two years. So
//! that is done on a thread of its own, started the first time somebody asks, and never while
//! anyone waits: until it is there, the limits of that kind are "building". Then each ask takes
//! it on to the time asked, which walks what happened since the last ask: a little, as long as
//! somebody asks now and then. After a longer while the thread walks it too, and meanwhile the
//! ask hears what was said before.
//!
//! When the readings change, the thread reads what was heard since it last read, less the hour
//! in which a reading can still come late, and takes the series and the history on with that
//! where they hold. All of history is read again only where a reading came later than that, or
//! nobody can tell ([`Forecasts::heard`]). Meanwhile it answers from what it had, where that
//! still holds, and "building" where it does not.
//!
//! It keeps no readings but those of that hour: of each limit, only the windows that were not
//! over before it, and what tells the series apart ([`Series::forget`]). The history has walked
//! past the rest, and needs no more of it. So what it holds is as much after years as after
//! days, however the moment of a reset is said.
//!
//! Whoever heard "building" is told once it is worked out, and nobody else: readings come every
//! few seconds while an agent works, and each says "limits" by itself. What goes wrong in here,
//! a panic too, makes that kind "failed" until its readings change, and touches nothing else.
//! Such a panic is told of as a problem, once a day, and not as a crash ([`catching`]).

use std::cell::Cell;
use std::collections::BTreeMap;
use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::{AtomicUsize, Ordering as Atomic};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use pacer_domain::{AccountId, LIMIT_BUCKET_MS, LimitId, LimitReading, UtcMs, Zone, same_cycle};
use pacer_forecast::{Forecast, History, Series};
use pacer_platform_native::process::Stopwatch;
use pacer_ports::{
    Ask, AtReset, Clock, Forecasts, Holder, Kind, Outlook, Revision, StoreResult, Unsaid,
};

/// The readings of one limit, from all sources, heard at that moment or later.
pub type Read = Box<dyn Fn(&LimitId, UtcMs) -> StoreResult<Vec<LimitReading>> + Send + Sync>;

/// The thread's name. What goes wrong in it ends nothing but what it was working out
/// (`crate::parts`).
pub const FORECASTS: &str = "forecasts";

thread_local! {
    static CATCHING: Cell<Option<Catching>> = const { Cell::new(None) };
}

/// What the forecasts were doing where they catch a panic themselves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Catching {
    /// Answering a question, on the thread of whoever asked.
    Ask,
    /// Working it out, on [`FORECASTS`].
    Work,
}

/// What the forecasts catch a panic of on this thread now, if anything. Whoever asked hears
/// that it failed, and nothing else stops; but it can go wrong again at every question until
/// the readings change, so it is not told of as a crash, which would fill a day's crash
/// reports and look like a daemon falling over, but as a problem once a day
/// (`crate::reports`).
#[cfg_attr(not(feature = "online"), allow(dead_code))]
pub fn catching() -> Option<Catching> {
    CATCHING.get()
}

/// `work`, with what goes wrong in it caught.
fn caught<T>(doing: Catching, work: impl FnOnce() -> T) -> thread::Result<T> {
    let before = CATCHING.replace(Some(doing));
    let caught = panic::catch_unwind(AssertUnwindSafe(work));
    CATCHING.set(before);
    caught
}

/// Nothing is forecast in the first tenth of a window.
const FIRST: f64 = 0.1;

/// The work on one kind takes at most a tenth of the time: after each, it waits nine times as
/// long before the next of the same kind. Readings come every few seconds while an agent works,
/// and with years of history each new one could keep a core busy otherwise.
const RESTING: u32 = 9;

/// A clock set back by more than this is set back: the history is worked out again. Less is
/// the ask that took the time before the one that took this on.
const SET_BACK_MS: i64 = 60 * 1000;

/// So far an ask takes a history on itself, which walks it for well under a millisecond (some
/// 20 ms for each day). Further is the thread's, and the ask hears what was said before.
const ASK_WALKS_MS: i64 = 30 * 60 * 1000;

/// A reading can be stored so long after it was heard, and is still read again with what is
/// new: the hour that the daemon's answers wait for one. What comes later is told of
/// ([`Forecasts::heard`]), and everything is read again.
const LATE_MS: i64 = 60 * 60 * 1000;

const WENT_WRONG: &str =
    "The forecasts of a limit went wrong: nothing is said of it until its readings change.";
const NOT_READ: &str =
    "The forecasts could not read the limits: they are tried again when the limits change.";
const ENDED: &str = "The forecasts stopped: nothing is forecast until the daemon starts again.";

pub struct Foresight {
    shared: Arc<Shared>,
    work: Mutex<Work>,
}

/// The thread that works things out.
#[derive(Default)]
enum Work {
    #[default]
    NotYet,
    At(Sender<Job>, JoinHandle<()>),
    /// It could not be started, or it ended.
    Cannot,
}

struct Shared {
    read: Read,
    clock: Arc<dyn Clock>,
    /// Called when somebody heard "building" of what is there now.
    told: Box<dyn Fn() + Send + Sync>,
    say: Box<dyn Fn(&str) + Send + Sync>,
    kinds: Mutex<BTreeMap<String, Kept>>,
    /// Of each kind that the thread read, the earliest that a reading stored since was heard.
    /// Apart from the rest, as whoever stores readings says it and must not wait.
    late: Mutex<BTreeMap<String, i64>>,
    /// How often a history was worked out from the beginning.
    built: AtomicUsize,
    /// [`RESTING`], but in tests.
    resting: u32,
}

/// One kind, as far as anybody who asks needs it.
#[derive(Default)]
struct Kept {
    /// What its forecasts go by: none until it is worked out, and while the thread has it.
    model: Option<Box<Model>>,
    /// The thread has it.
    away: bool,
    /// What was last said of each account from the model: said again while the thread has
    /// it, where that still holds.
    said: BTreeMap<Option<AccountId>, Outlook>,
    /// What the thread was last asked to work out, until that is done: so that many who ask
    /// while it takes long make no more work.
    sent: Option<(Revision, bool)>,
    /// Somebody heard "building" since it was last told.
    promised: bool,
    /// The work on it went wrong, of the limits at that revision.
    failed: Option<Revision>,
    /// That was said, once until it works again.
    said_failed: bool,
}

/// What one kind's forecasts go by.
struct Model {
    /// What it was read as, at that revision and in that zone.
    holders: Vec<Holder>,
    of: Revision,
    zone: Zone,
    /// Of each holder, the series of what it read: none where nothing it read can be placed in
    /// a window. Each keeps what was heard from `settled` on, to read again.
    series: Vec<Option<Series>>,
    /// None where no holder has a series.
    history: Option<History>,
    /// Up to when it was taken on.
    walked: UtcMs,
    /// What was heard before this was read; what was heard later is read again each time.
    settled: i64,
}

struct Job {
    kind: Kind,
    of: Revision,
    zone: Zone,
    /// All of it read and worked out anew.
    again: bool,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Foresight {
    pub fn new(
        read: Read,
        clock: Arc<dyn Clock>,
        told: Box<dyn Fn() + Send + Sync>,
        say: Box<dyn Fn(&str) + Send + Sync>,
    ) -> Self {
        Self {
            shared: Arc::new(Shared {
                read,
                clock,
                told,
                say,
                kinds: Mutex::default(),
                late: Mutex::default(),
                built: AtomicUsize::new(0),
                resting: RESTING,
            }),
            work: Mutex::default(),
        }
    }

    /// With no rest after work, which tests of years would wait for.
    #[cfg(test)]
    fn restless(mut self) -> Self {
        if let Some(shared) = Arc::get_mut(&mut self.shared) {
            shared.resting = 0;
        }
        self
    }

    /// Has `kind` worked out, unless it is already to be. Whether anything can be.
    fn queue(&self, kept: &mut Kept, kind: &Kind, of: Revision, zone: &Zone, again: bool) -> bool {
        let mut work = lock(&self.work);
        if matches!(*work, Work::NotYet) {
            let (send, receive) = channel();
            let shared = Arc::clone(&self.shared);
            let thread = thread::Builder::new().name(FORECASTS.to_owned());
            *work = match thread.spawn(move || work_out(&shared, &receive)) {
                Ok(thread) => Work::At(send, thread),
                Err(_) => {
                    (self.shared.say)("Nothing is forecast, as a thread cannot be started.");
                    Work::Cannot
                }
            };
        }
        let Work::At(send, thread) = &*work else {
            return false;
        };
        let is_sent = kept
            .sent
            .is_some_and(|(was, was_again)| was == of && (was_again || !again));
        if is_sent && !thread.is_finished() {
            return true;
        }
        let job = Job {
            kind: kind.clone(),
            of,
            zone: zone.clone(),
            again,
        };
        if !thread.is_finished() && send.send(job).is_ok() {
            kept.sent = Some((of, again));
            return true;
        }
        *work = Work::Cannot;
        (self.shared.say)(ENDED);
        false
    }

    fn answer(
        &self,
        kind: &Kind,
        asked: &[Ask],
        limits: Revision,
        zone: &Zone,
        now: UtcMs,
    ) -> Vec<Outlook> {
        // Where nothing is to be said, nothing is worked out.
        let fixed_now: Option<Vec<Outlook>> = asked.iter().map(|ask| fixed(ask, now)).collect();
        if let Some(fixed) = fixed_now {
            return fixed;
        }
        crate::reports::trial_panic("outlook");
        let mut kinds = lock(&self.shared.kinds);
        let kept = kinds.entry(kind.name.clone()).or_default();
        if kept.failed == Some(limits) {
            let failed = |ask| fixed(ask, now).unwrap_or(Outlook::Unsaid(Unsaid::Failed));
            return asked.iter().map(failed).collect();
        }
        // Its readings changed since: tried again.
        kept.failed = None;
        let mut again = None;
        let unknown = || vec![None; asked.len()];
        let (found, stale) = match kept.model.as_mut() {
            // Not yet, or the thread has it: what it is to be is queued behind.
            None => {
                again = Some(false);
                (from_said(&kept.said, kind, asked), true)
            }
            Some(model) => {
                let changed = model.of != limits || model.holders != kind.accounts;
                if changed {
                    again = Some(false);
                }
                // Of another zone, what it goes by is worked out again from what it read.
                if model.zone != *zone {
                    again.get_or_insert(false);
                    (unknown(), true)
                } else if now.0 < model.walked.0 - SET_BACK_MS {
                    again = Some(true);
                    (unknown(), true)
                } else {
                    // An ask that took the time just before the thread took it on is as of then.
                    let now = UtcMs(now.0.max(model.walked.0));
                    if now.0 - model.walked.0 > ASK_WALKS_MS {
                        again.get_or_insert(false);
                        (from_said(&kept.said, kind, asked), true)
                    } else if take_on(model, zone, now) {
                        let found = from_model(model, kind, asked, zone, now);
                        remember(&mut kept.said, kind, asked, &found);
                        (found, changed)
                    } else {
                        again = Some(true);
                        (unknown(), true)
                    }
                }
            }
        };
        let works = again.is_none_or(|again| self.queue(kept, kind, limits, zone, again));
        let mut outlooks = Vec::with_capacity(asked.len());
        for (ask, found) in asked.iter().zip(found) {
            let (outlook, building) = settle(ask, found, stale, now);
            outlooks.push(match (building, works) {
                (true, true) => {
                    kept.promised = true;
                    outlook
                }
                (true, false) => Outlook::Unsaid(Unsaid::Failed),
                (false, _) => outlook,
            });
        }
        outlooks
    }
}

impl Forecasts for Foresight {
    fn at_reset(
        &self,
        kind: &Kind,
        asked: &[Ask],
        limits: Revision,
        zone: &Zone,
        now: UtcMs,
    ) -> Vec<Outlook> {
        let answer = || self.answer(kind, asked, limits, zone, now);
        caught(Catching::Ask, answer).unwrap_or_else(|_| {
            self.shared.went_wrong(&kind.name, limits, None, WENT_WRONG);
            let failed = |ask| fixed(ask, now).unwrap_or(Outlook::Unsaid(Unsaid::Failed));
            asked.iter().map(failed).collect()
        })
    }

    fn heard(&self, read: UtcMs) {
        for late in lock(&self.shared.late).values_mut() {
            *late = (*late).min(read.0);
        }
    }

    fn kinds_now(&self, names: &[&str]) {
        let is_one = |name: &String| names.contains(&name.as_str());
        lock(&self.shared.kinds).retain(|name, _| is_one(name));
        lock(&self.shared.late).retain(|name, _| is_one(name));
    }

    fn bytes(&self) -> usize {
        let kinds = lock(&self.shared.kinds);
        let models = kinds.values().filter_map(|kept| kept.model.as_deref());
        models.map(Model::bytes).sum()
    }
}

impl Shared {
    /// The work on `kind` went wrong, of the limits at `at`: it holds `model` from now on, if
    /// any. Said once until it works again, and told to whoever heard "building".
    fn went_wrong(&self, kind: &str, at: Revision, model: Option<Box<Model>>, what: &str) {
        let mut kinds = lock(&self.kinds);
        let Some(kept) = kinds.get_mut(kind) else {
            return;
        };
        kept.model = model;
        kept.failed = Some(at);
        let say = !std::mem::replace(&mut kept.said_failed, true);
        let tell = std::mem::take(&mut kept.promised);
        drop(kinds);
        if say {
            (self.say)(what);
        }
        if tell {
            (self.told)();
        }
    }
}

impl Model {
    fn bytes(&self) -> usize {
        let series: usize = self.series.iter().flatten().map(Series::bytes).sum();
        series + self.history.as_ref().map_or(0, History::bytes)
    }

    fn series(&self) -> Vec<&Series> {
        self.series.iter().flatten().collect()
    }

    /// The place among [`Self::series`] of the holder at `at`.
    fn place(&self, at: usize) -> Option<usize> {
        self.series.get(at)?.as_ref()?;
        Some(self.series[..at].iter().flatten().count())
    }
}

/// Takes `model` on to `now`: only what happened since it was is walked. Of the same series,
/// that holds.
fn take_on(model: &mut Model, zone: &Zone, now: UtcMs) -> bool {
    let series: Vec<&Series> = model.series.iter().flatten().collect();
    let goes_on = match model.history.as_mut() {
        Some(history) => history.update(&series, zone, now),
        None => true,
    };
    if goes_on {
        model.walked = now;
    }
    goes_on
}

/// What `model` says of each of `asked`: none of an account that is new to the kind.
fn from_model(
    model: &Model,
    kind: &Kind,
    asked: &[Ask],
    zone: &Zone,
    now: UtcMs,
) -> Vec<Option<Outlook>> {
    let series = model.series();
    let of = |ask: &Ask| {
        let Some(holder) = kind.accounts.get(ask.holder) else {
            return Some(Outlook::Unsaid(Unsaid::NotRead));
        };
        let at = model
            .holders
            .iter()
            .position(|it| it.account == holder.account)?;
        let said = model.place(at).zip(model.history.as_ref());
        let said = said.and_then(|(place, history)| history.forecast(&series, place, zone, now));
        Some(said.map_or(Outlook::Unsaid(Unsaid::NotRead), outlook))
    };
    asked.iter().map(of).collect()
}

/// What was said last of each of `asked`.
fn from_said(
    said: &BTreeMap<Option<AccountId>, Outlook>,
    kind: &Kind,
    asked: &[Ask],
) -> Vec<Option<Outlook>> {
    let of = |ask: &Ask| match kind.accounts.get(ask.holder) {
        Some(holder) => said.get(&holder.account).cloned(),
        None => Some(Outlook::Unsaid(Unsaid::NotRead)),
    };
    asked.iter().map(of).collect()
}

fn remember(
    said: &mut BTreeMap<Option<AccountId>, Outlook>,
    kind: &Kind,
    asked: &[Ask],
    found: &[Option<Outlook>],
) {
    for (ask, found) in asked.iter().zip(found) {
        if let (Some(holder), Some(found)) = (kind.accounts.get(ask.holder), found) {
            said.insert(holder.account.clone(), found.clone());
        }
    }
    said.retain(|account, _| kind.accounts.iter().any(|it| it.account == *account));
}

/// What is said of `ask`, from what was found of it, and whether that is "building", which is
/// told of once it is not. `stale` where that is from readings that changed since, or from an
/// earlier ask: what is not so of it may be of what was read since.
fn settle(ask: &Ask, found: Option<Outlook>, stale: bool, now: UtcMs) -> (Outlook, bool) {
    if let Some(fixed) = fixed(ask, now) {
        return (fixed, false);
    }
    let building = (Outlook::Unsaid(Unsaid::Building), true);
    let unless_stale = |why| match stale {
        true => building.clone(),
        false => (Outlook::Unsaid(why), false),
    };
    match found {
        None => building,
        // Of a window that is over.
        Some(Outlook::Said(said)) if !same_cycle(ask.resets, said.resets, ask.length_ms) => {
            unless_stale(Unsaid::NotRead)
        }
        Some(Outlook::Said(said)) if said.percent < ask.percent => match stale {
            true => building,
            // Of the same readings, `/v1/limits` believes another one.
            false => (Outlook::Said(at_least(said, ask.percent)), false),
        },
        Some(Outlook::Unsaid(Unsaid::NotRead)) => unless_stale(Unsaid::NotRead),
        Some(other) => (other, false),
    }
}

/// What is so of `ask` whatever was read before: it has no reset, or its window is in its
/// first tenth.
fn fixed(ask: &Ask, now: UtcMs) -> Option<Outlook> {
    let Some(resets) = ask.resets else {
        return Some(Outlook::Unsaid(Unsaid::NoReset));
    };
    let length = ask.length_ms;
    #[allow(clippy::cast_precision_loss)] // shares of a window
    let share = (now.0 - (resets.0 - length)) as f64 / length as f64;
    let is_early = length > 0 && now < resets && share < FIRST;
    is_early.then_some(Outlook::Unsaid(Unsaid::Early))
}

/// Never under the level now.
fn at_least(said: AtReset, level: f64) -> AtReset {
    AtReset {
        percent: said.percent.max(level),
        range: said
            .range
            .map(|(low, high)| (low.max(level), high.max(level))),
        ..said
    }
}

fn outlook(said: Forecast) -> Outlook {
    if said.answer.day_one {
        return Outlook::Unsaid(Unsaid::FirstWindow);
    }
    Outlook::Said(AtReset {
        percent: said.at_reset,
        resets: said.resets,
        range: said.range,
        rule: word(said.by.name()),
    })
}

/// `past + recent pace` as `past-recent-pace`.
fn word(name: &str) -> String {
    let parts = name.split(|c: char| !c.is_ascii_alphanumeric());
    let parts: Vec<String> = parts
        .filter(|part| !part.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    parts.join("-")
}

/// Works out what is queued, one kind after the other, until nobody can queue any more.
fn work_out(shared: &Shared, jobs: &Receiver<Job>) {
    let watch = Stopwatch::start();
    let mut waiting: BTreeMap<String, Job> = BTreeMap::new();
    // When each kind may be worked out again.
    let mut rested: BTreeMap<String, Duration> = BTreeMap::new();
    loop {
        while let Ok(job) = jobs.try_recv() {
            wait(&mut waiting, job);
        }
        let now = watch.time();
        rested.retain(|_, from| *from > now);
        let may = |name: &String| rested.get(name).is_none_or(|from| *from <= now);
        let Some(name) = waiting.keys().find(|name| may(name)).cloned() else {
            let soonest = waiting.keys().filter_map(|name| rested.get(name)).min();
            let came = match soonest {
                Some(soonest) => jobs.recv_timeout(soonest.saturating_sub(now)),
                None => jobs.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            match came {
                Ok(job) => wait(&mut waiting, job),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            continue;
        };
        let Some(job) = waiting.remove(&name) else {
            continue;
        };
        let took = Stopwatch::start();
        if work_on(shared, &job) {
            rested.insert(name, watch.time() + took.time() * shared.resting);
        }
    }
}

/// Of each kind the newest, but one that is to be worked out again stays so.
fn wait(waiting: &mut BTreeMap<String, Job>, job: Job) {
    let again = waiting.get(&job.kind.name).is_some_and(|it| it.again);
    let again = job.again || again;
    waiting.insert(job.kind.name.clone(), Job { again, ..job });
}

/// Does what `job` asks for, unless it is done already. Whether there was anything to do.
fn work_on(shared: &Shared, job: &Job) -> bool {
    let name = &job.kind.name;
    let now = shared.clock.now();
    let mut kinds = lock(&shared.kinds);
    // Let go meanwhile: it is no kind any more.
    let Some(kept) = kinds.get_mut(name) else {
        return false;
    };
    let is_done = kept.model.as_ref().is_some_and(|model| {
        !job.again
            && model.of == job.of
            && model.holders == job.kind.accounts
            && model.zone == job.zone
            && now.0 - model.walked.0 <= ASK_WALKS_MS
    });
    if is_done {
        if kept.sent.is_some_and(|(of, _)| of == job.of) {
            kept.sent = None;
        }
        return false;
    }
    // Who asks meanwhile hears what was said before.
    kept.away = true;
    let model = kept.model.take();
    drop(kinds);
    // Before anything is read: what is stored from now on is heard of next time.
    let late = lock(&shared.late).insert(name.clone(), i64::MAX);
    let late = late.unwrap_or(i64::MIN);
    let worked = caught(Catching::Work, || take_in(shared, job, model, late, now));
    let mut kinds = lock(&shared.kinds);
    let Some(kept) = kinds.get_mut(name) else {
        return true;
    };
    kept.away = false;
    // Whoever asks from now on has it worked out again, if it is not so.
    if kept.sent.is_some_and(|(of, _)| of == job.of) {
        kept.sent = None;
    }
    let (model, what) = match worked {
        Ok(Ok(model)) => {
            kept.model = Some(model);
            kept.failed = None;
            kept.said_failed = false;
            let tell = std::mem::take(&mut kept.promised);
            drop(kinds);
            if tell {
                (shared.told)();
            }
            return true;
        }
        // Nothing changed.
        Ok(Err(model)) => (model, NOT_READ),
        Err(_) => (None, WENT_WRONG),
    };
    drop(kinds);
    // What was heard of before is still to be read.
    if let Some(later) = lock(&shared.late).get_mut(name) {
        *later = (*later).min(late);
    }
    shared.went_wrong(name, job.of, model, what);
    true
}

/// Reads what is new of `job`'s kind since `model` was read, and takes `model` on with it, or
/// works it out anew. `late` is the earliest that a reading stored since was heard. Where
/// something cannot be read, nothing changed: `model` comes back.
fn take_in(
    shared: &Shared,
    job: &Job,
    model: Option<Box<Model>>,
    late: i64,
    now: UtcMs,
) -> Result<Box<Model>, Option<Box<Model>>> {
    crate::reports::trial_panic("forecast");
    let settled = settled_at(now);
    let mut model = model;
    // Of the same holders in the same zone, where nothing came in late, only what was heard
    // since it settled is read.
    if let Some(was) = model.as_mut().filter(|it| {
        !job.again && late >= it.settled && it.holders == job.kind.accounts && it.zone == job.zone
    }) {
        match taken_on(shared, job, was, now, settled) {
            Ok(true) => return model.ok_or(None),
            Ok(false) => {}
            Err(_) => return Err(model),
        }
    }
    // All of it.
    let mut series = Vec::with_capacity(job.kind.accounts.len());
    for holder in &job.kind.accounts {
        match whole_series(&shared.read, holder, UtcMs(settled)) {
            Ok(one) => series.push(one),
            Err(_) => return Err(model),
        }
    }
    let shape =
        |series: &[Option<Series>]| -> Vec<bool> { series.iter().map(Option::is_some).collect() };
    let holds = model
        .as_ref()
        .is_some_and(|it| !job.again && it.holders == job.kind.accounts && it.zone == job.zone);
    // Of the same series in the same order, it is taken on.
    let holds = holds && model.as_ref().map(|it| shape(&it.series)) == Some(shape(&series));
    // An ask that took the time just before is as of then; a clock set back is not.
    let walked = match &model {
        Some(model) if holds => UtcMs(now.0.max(model.walked.0)),
        _ => now,
    };
    let mut history = model.and_then(|it| it.history).filter(|_| holds);
    let refs: Vec<&Series> = series.iter().flatten().collect();
    let goes_on = history
        .as_mut()
        .is_some_and(|history| history.update(&refs, &job.zone, walked));
    if !goes_on {
        // The longest time, and nobody waits for it.
        let longest = refs.iter().max_by_key(|one| one.last_heard());
        history = longest.map(|one| History::new(&refs, one.length_ms(), &job.zone, walked));
        if history.is_some() {
            shared.built.fetch_add(1, Atomic::Relaxed);
        }
    }
    drop(refs);
    forget(&mut series, history.as_ref(), settled);
    Ok(Box::new(Model {
        holders: job.kind.accounts.clone(),
        of: job.of,
        zone: job.zone.clone(),
        series,
        history,
        walked,
        settled,
    }))
}

/// Takes `model` on with what was heard since it settled. False where that does not do, as a
/// holder has a series now that had none, or a window the history walked past is another
/// now: then all of it is read again.
fn taken_on(
    shared: &Shared,
    job: &Job,
    model: &mut Model,
    now: UtcMs,
    settled: i64,
) -> StoreResult<bool> {
    let since = UtcMs(model.settled);
    let mut read = Vec::with_capacity(job.kind.accounts.len());
    for holder in &job.kind.accounts {
        read.push(read_since(&shared.read, holder, since)?);
    }
    let mut series = model.series.clone();
    for (one, readings) in series.iter_mut().zip(&read) {
        let goes_on = match one {
            Some(one) => one.again(since, readings),
            // Nothing heard before could be placed: what can be now begins a series.
            None => Series::of_keeping(readings, since).is_none(),
        };
        if !goes_on {
            return Ok(false);
        }
    }
    drop(read);
    // An ask that took the time just before is as of then.
    let walked = UtcMs(now.0.max(model.walked.0));
    let refs: Vec<&Series> = series.iter().flatten().collect();
    let goes_on = match model.history.as_mut() {
        Some(history) => history.update(&refs, &job.zone, walked),
        None => refs.is_empty(),
    };
    drop(refs);
    if !goes_on {
        return Ok(false);
    }
    forget(&mut series, model.history.as_ref(), settled);
    model.series = series;
    model.of = job.of;
    model.walked = walked;
    model.settled = settled;
    Ok(true)
}

/// What was heard before this is not read again, and what a history walked past by then is
/// forgotten.
fn forget(series: &mut [Option<Series>], history: Option<&History>, settled: i64) {
    let until = history.map_or(settled, |it| it.at().0.min(settled));
    for one in series.iter_mut().flatten() {
        one.forget(UtcMs(until));
    }
}

/// An hour ago, from the beginning of its minute: of one minute, the store keeps the last copy
/// of a reading, and the earlier one goes, so a minute is read again whole or not at all
/// (`settle_limits`).
fn settled_at(now: UtcMs) -> i64 {
    let hour_ago = now.0.saturating_sub(LATE_MS);
    hour_ago.div_euclid(LIMIT_BUCKET_MS) * LIMIT_BUCKET_MS
}

/// What `holder` read from `since` on.
fn read_since(read: &Read, holder: &Holder, since: UtcMs) -> StoreResult<Vec<LimitReading>> {
    let mut all = vec![];
    for limit in &holder.limits {
        let readings = read(limit, since)?;
        all.extend(readings.into_iter().filter(|it| it.at >= since));
    }
    Ok(all)
}

/// The series of all that `holder` read, keeping what was heard from `settled` on. One limit's
/// readings after the other, and each let go of once it is in: two years of a reading a minute
/// are half a gigabyte for as long as they are read.
fn whole_series(read: &Read, holder: &Holder, settled: UtcMs) -> StoreResult<Option<Series>> {
    let mut failed = None;
    let readings = holder
        .limits
        .iter()
        .flat_map(|limit| match read(limit, UtcMs(i64::MIN)) {
            Ok(readings) => readings,
            Err(error) => {
                failed.get_or_insert(error);
                vec![]
            }
        });
    let series = Series::of_keeping(readings, settled);
    failed.map_or(Ok(series), Err)
}

#[cfg(test)]
mod tests;
