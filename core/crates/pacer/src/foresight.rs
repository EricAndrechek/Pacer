//! The forecasts of `/v1/limits/forecast`: `pacer-forecast`, kept for each kind of limit.
//!
//! What a forecast goes by, a [`History`], is worked out once from all of history, which takes
//! a fifth of a second for a few months of six accounts and can take fifteen at two years. So
//! that is done on a thread of its own, started the first time somebody asks, and never while
//! anyone waits: until it is there, the limits of that kind are "building". Then each ask only
//! takes it on to the time asked, which walks what happened since the last ask.
//!
//! The readings come from the store again when they have changed, also on that thread. What was
//! worked out is taken on with them where it holds, and worked out anew where it does not: an
//! account that is new to the kind, a reading that came late of a window that is over, a clock
//! set back. Meanwhile it answers from what it had.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use pacer_domain::{LimitId, LimitReading, UtcMs, Zone};
use pacer_forecast::{Forecast, History, Series};
use pacer_platform_native::process::Stopwatch;
use pacer_ports::{
    AtReset, Clock, Forecasts, Holder, Kind, Outlook, Revision, StoreResult, Unsaid,
};

/// Every reading of one limit, from all sources.
pub type Read = Box<dyn Fn(&LimitId) -> StoreResult<Vec<LimitReading>> + Send + Sync>;

/// Nothing is forecast in the first tenth of a window.
const FIRST: f64 = 0.1;

/// The work on one kind takes at most a tenth of the time: after each, it waits nine times as
/// long before the next of the same kind. Readings come every few seconds while an agent works,
/// and with years of history each new one could keep a core busy otherwise.
const RESTING: u32 = 9;

/// A clock set back by more than this is set back: the history is worked out again. Less is
/// the ask that took the time before the one that took this on.
const SET_BACK_MS: i64 = 60 * 1000;

pub struct Foresight {
    shared: Arc<Shared>,
    work: Mutex<Work>,
}

/// The thread that works things out.
#[derive(Default)]
enum Work {
    #[default]
    NotYet,
    At(Sender<Job>),
    /// It could not be started.
    Cannot,
}

struct Shared {
    read: Read,
    clock: Arc<dyn Clock>,
    /// Called when something that was being worked out is there.
    told: Box<dyn Fn() + Send + Sync>,
    say: Box<dyn Fn(&str) + Send + Sync>,
    kinds: Mutex<BTreeMap<String, Kept>>,
    /// Of each kind, what it was last asked to be worked out of, until that is done: so that
    /// many who ask while it takes long make no more work.
    sent: Mutex<BTreeMap<String, (Revision, bool)>>,
    /// How often a history was worked out from the beginning.
    built: AtomicUsize,
}

/// What one kind's forecasts go by.
struct Kept {
    /// What it was read as, at that revision.
    holders: Vec<Holder>,
    of: Revision,
    /// Of each holder, its place among `series`. None where nothing it read can be placed in
    /// a window.
    places: Vec<Option<usize>>,
    series: Vec<Series>,
    /// None where no holder has a series.
    history: Option<History>,
    /// Up to when it was taken on.
    walked: UtcMs,
    /// Of each holder, when the window that it read last resets and how long it is.
    newest: Vec<Option<(i64, i64)>>,
}

struct Job {
    kind: Kind,
    of: Revision,
    zone: Zone,
    /// Also if what it has is of that revision.
    again: bool,
}

/// One holder's readings, as a forecast reads them.
struct Read1 {
    series: Option<Series>,
    newest: Option<(i64, i64)>,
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
                sent: Mutex::default(),
                built: AtomicUsize::new(0),
            }),
            work: Mutex::default(),
        }
    }

    /// Has `kind` worked out again. Several of one kind that wait are one.
    fn queue(&self, kind: &Kind, of: Revision, zone: &Zone, again: bool) {
        let mut sent = lock(&self.shared.sent);
        let was = sent.get(&kind.name);
        if was.is_some_and(|(was, was_again)| *was == of && (*was_again || !again)) {
            return;
        }
        sent.insert(kind.name.clone(), (of, again));
        drop(sent);
        let job = Job {
            kind: kind.clone(),
            of,
            zone: zone.clone(),
            again,
        };
        let mut work = lock(&self.work);
        if matches!(*work, Work::NotYet) {
            let (send, receive) = channel();
            let shared = Arc::clone(&self.shared);
            let thread = thread::Builder::new().name("forecasts".to_owned());
            *work = match thread.spawn(move || work_out(&shared, &receive)) {
                Ok(_) => Work::At(send),
                Err(_) => {
                    (self.shared.say)("Nothing is forecast, as a thread cannot be started.");
                    Work::Cannot
                }
            };
        }
        if let Work::At(work) = &*work {
            let _ = work.send(job);
        }
    }
}

impl Forecasts for Foresight {
    fn at_reset(
        &self,
        kind: &Kind,
        asked: &[usize],
        limits: Revision,
        zone: &Zone,
        now: UtcMs,
    ) -> Vec<Outlook> {
        let building = || vec![Outlook::Unsaid(Unsaid::Building); asked.len()];
        let mut kinds = lock(&self.shared.kinds);
        let Some(kept) = kinds.get_mut(&kind.name) else {
            drop(kinds);
            self.queue(kind, limits, zone, false);
            return building();
        };
        if kept.of != limits || kept.holders != kind.accounts {
            self.queue(kind, limits, zone, false);
        }
        if now.0 < kept.walked.0 - SET_BACK_MS {
            drop(kinds);
            self.queue(kind, limits, zone, true);
            return building();
        }
        // An ask that took the time just before the thread took it on is as of then.
        let now = UtcMs(now.0.max(kept.walked.0));
        let series: Vec<&Series> = kept.series.iter().collect();
        if let Some(history) = kept.history.as_mut() {
            // Only what happened since the last ask is walked. Of the same series, it holds.
            if !history.update(&series, zone, now) {
                drop(kinds);
                self.queue(kind, limits, zone, true);
                return building();
            }
            kept.walked = now;
        }
        let of = |place: &usize| {
            let Some(holder) = kind.accounts.get(*place) else {
                return Outlook::Unsaid(Unsaid::Building);
            };
            let is_it = |it: &Holder| it.account == holder.account;
            // New to the kind: being worked out with the others.
            let Some(at) = kept.holders.iter().position(is_it) else {
                return Outlook::Unsaid(Unsaid::Building);
            };
            let (place, history) = (kept.places[at], kept.history.as_ref());
            let said = place
                .zip(history)
                .and_then(|(place, history)| history.forecast(&series, place, zone, now));
            match said {
                Some(said) => outlook(said),
                None => Outlook::Unsaid(why_not(kept.newest[at], now)),
            }
        };
        asked.iter().map(of).collect()
    }

    fn bytes(&self) -> usize {
        let kinds = lock(&self.shared.kinds);
        let kept = kinds.values().filter_map(|kept| kept.history.as_ref());
        kept.map(History::bytes).sum()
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

/// Of a holder that read a window that resets then and is so long, at `now`.
fn why_not(newest: Option<(i64, i64)>, now: UtcMs) -> Unsaid {
    let Some((resets, length)) = newest else {
        return Unsaid::NotRead;
    };
    #[allow(clippy::cast_precision_loss)] // shares of a window
    let share = (now.0 - (resets - length)) as f64 / length as f64;
    match now.0 < resets && share < FIRST {
        true => Unsaid::Early,
        false => Unsaid::NotRead,
    }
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
        let kept = lock(&shared.kinds);
        let is_done = kept
            .get(&name)
            .is_some_and(|it| !job.again && it.of == job.of && it.holders == job.kind.accounts);
        drop(kept);
        let took = Stopwatch::start();
        let done = !is_done && take_in(shared, &job);
        // Whoever asks from now on has it worked out again, if it is not so.
        let mut sent = lock(&shared.sent);
        if sent.get(&name).is_some_and(|(of, _)| *of == job.of) {
            sent.remove(&name);
        }
        drop(sent);
        if is_done {
            continue;
        }
        rested.insert(name, watch.time() + took.time() * RESTING);
        if done {
            (shared.told)();
        }
    }
}

/// Of each kind the newest, but one that is to be worked out again stays so.
fn wait(waiting: &mut BTreeMap<String, Job>, job: Job) {
    let again = waiting.get(&job.kind.name).is_some_and(|it| it.again);
    let again = job.again || again;
    waiting.insert(job.kind.name.clone(), Job { again, ..job });
}

/// Reads the kind's readings again, and takes what its forecasts go by on with them, or works
/// that out anew. Whether anything is different now.
fn take_in(shared: &Shared, job: &Job) -> bool {
    let mut read = vec![];
    for holder in &job.kind.accounts {
        match read_one(&shared.read, holder) {
            Ok(one) => read.push(one),
            Err(_) => {
                (shared.say)("The forecasts could not read the limits; they are tried again.");
                return false;
            }
        }
    }
    let mut places = vec![];
    let (mut series, mut newest) = (vec![], vec![]);
    for one in read {
        places.push(one.series.is_some().then_some(series.len()));
        series.extend(one.series);
        newest.push(one.newest);
    }
    let now = shared.clock.now();
    let refs: Vec<&Series> = series.iter().collect();
    {
        let mut kinds = lock(&shared.kinds);
        // Asked for again, it is worked out from the beginning: it no longer held.
        if let Some(kept) = kinds.get_mut(&job.kind.name)
            && !job.again
            && kept.holders == job.kind.accounts
            && kept.places == places
        {
            let now = UtcMs(now.0.max(kept.walked.0));
            let goes_on = kept
                .history
                .as_mut()
                .is_none_or(|history| history.update(&refs, &job.zone, now));
            if goes_on {
                drop(refs);
                kept.series = series;
                kept.of = job.of;
                kept.newest = newest;
                kept.walked = now;
                return true;
            }
        }
    }
    // The longest time, without a lock: those who ask meanwhile hear what there was.
    let length = series.iter().max_by_key(|one| one.last_heard());
    let history = length.map(|one| History::new(&refs, one.length_ms(), &job.zone, now));
    drop(refs);
    shared.built.fetch_add(1, Ordering::Relaxed);
    let kept = Kept {
        holders: job.kind.accounts.clone(),
        of: job.of,
        places,
        series,
        history,
        walked: now,
        newest,
    };
    lock(&shared.kinds).insert(job.kind.name.clone(), kept);
    true
}

/// One holder's readings, one limit after the other, so that only the series is kept.
fn read_one(read: &Read, holder: &Holder) -> StoreResult<Read1> {
    let mut readings = vec![];
    for limit in &holder.limits {
        readings.extend(read(limit)?);
    }
    let placed = readings.iter().filter(|it| it.length_ms.is_some());
    let newest = placed.filter_map(|it| Some((it.at, it.resets?, it.length_ms?)));
    let newest = newest.max_by_key(|(at, _, _)| *at);
    Ok(Read1 {
        series: Series::of(&readings),
        newest: newest.map(|(_, resets, length)| (resets.0, length)),
    })
}

#[cfg(test)]
mod tests;
