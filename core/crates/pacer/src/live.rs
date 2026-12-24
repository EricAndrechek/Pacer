//! The live estimate of `/v1/limits`: how full each limit likely is between its readings,
//! `pacer-forecast`'s `now`, kept for every limit that was asked about
//! (`core/docs/live-estimate.md`).
//!
//! What an estimate goes by is worked out from the last 70 days of readings and of what was
//! spent: some seconds of reading at start, done on a thread of its own and never while anyone
//! waits. Until it is there, there is no estimate, and whoever asked is told once there is.
//!
//! What was heard or used in the last hour can still change: a reading is stored up to an
//! hour after it was heard, and a request once its transcript is read. So the meters are kept
//! settled to an hour ago, and each time the store changes, what came since is read again and
//! taken on a copy of them, which answers. What comes later than that hour has all of it read
//! again. Nothing is stored: all of it is worked out from facts.
//!
//! Reading all of it is seconds of a core, so it is never done at one go nor often: the thread
//! makes way for what the person works with, works in its turn with the daemon's other threads
//! that read all of history ([`crate::turns`]), a moment at a time with rests between, and
//! after all was read it is not read again for some times as long as that took. What is asked
//! or stored meanwhile that needs it goes on from what there is until then.
//!
//! The topic `limits` of `/v1/changes` is said when an estimate starts or stops or reaches a
//! new whole point, and when only its tenth moved, at most every 15 s.

use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use pacer_domain::gate::names_match;
use pacer_domain::{AccountId, LimitId, LimitReading, UtcMs};
use pacer_engine::limits::{Believed, levels_after};
use pacer_forecast::now::{self, Down, HORIZON_MS, Live as Estimate, Meters, Reading};
use pacer_platform_native::process::{Stopwatch, make_way_on_this_thread};
use pacer_ports::{Clock, CountedPage, Deriver, Kind, LiveAsk, LiveNow, Readings, StoreResult};

use crate::foresight::{Catching, Page, caught};
use crate::turns;

/// A page of the requests counted in that stretch of time, as
/// [`pacer_ports::Views::counted`] has them.
pub type Counted = Box<dyn Fn(Range<UtcMs>, usize) -> StoreResult<CountedPage> + Send + Sync>;

/// The thread's name.
pub const LIVE: &str = "live";

/// Readings and requests stored so long after they were heard or made are read again with
/// what is new; what is later has all of it read again.
const LATE_MS: i64 = 60 * 60 * 1000;
/// The settled meters are taken on in steps of at least this.
const STEP_MS: i64 = 15 * 60 * 1000;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;
/// Only the tenth moved: said at most so often.
const TENTHS_MS: i64 = 15 * 1000;
/// The work takes at most a tenth of the time: what is new is some milliseconds of work, with
/// a rest of at most some seconds after it, and reading all of it some seconds, with as long a
/// rest as that comes to before all of it is read again.
const RESTING: u32 = 9;
const REST_MOST: Duration = Duration::from_secs(15);
/// The thread looks whether all of it may be read again at least so often.
const REST_LONGEST: Duration = Duration::from_secs(3600);
/// So many readings of a limit are read at once.
const PAGE: usize = 5_000;
/// And so many requests: some milliseconds of work, after which others get their turn.
const REQUESTS: usize = 1_000;

const ENDED: &str = "The live estimates stopped: there are none until the daemon starts again.";
const WENT_WRONG: &str =
    "The live estimates went wrong: there are none until the readings or the use change.";
const NOT_READ: &str =
    "The live estimates could not read the store: they are tried again when it changes.";

/// A limit of one account: its kind's name and the account.
type Key = (String, Option<AccountId>);

/// What a limit is asked about with.
#[derive(Debug, Clone, PartialEq)]
struct Asked {
    limits: Vec<LimitId>,
    models: Vec<String>,
    length_ms: i64,
    plan: Option<String>,
}

pub struct Live {
    shared: Arc<Shared>,
    work: Mutex<Work>,
    /// An estimate was asked for: until then, nothing that is stored has the thread read.
    asked: AtomicBool,
}

#[derive(Default)]
enum Work {
    #[default]
    NotYet,
    At(Sender<()>, JoinHandle<()>),
    Cannot,
}

struct Shared {
    page: Page,
    counted: Counted,
    price: Arc<dyn Deriver + Send + Sync>,
    clock: Arc<dyn Clock>,
    told: Arc<dyn Fn() + Send + Sync>,
    say: Box<dyn Fn(&str) + Send + Sync>,
    state: Mutex<State>,
    resting: u32,
    /// The same after all of it was read, before it is again, but in tests.
    resting_all: u32,
    /// [`turns::RESTS`], but in tests.
    rests: u32,
}

#[derive(Default)]
struct State {
    /// Every limit asked about, and with what.
    asked: BTreeMap<Key, Asked>,
    /// What answers: the meters taken on to `at`, and the limits they are of.
    fresh: Option<Arc<Fresh>>,
    /// The earliest that a reading or a request was stored of since the thread last read.
    late: Option<i64>,
    /// Something changed since the thread last read.
    changed: bool,
    said_again: Vec<LimitReading>,
    /// What was said last of each limit, and when. Before it was worked out, nothing: whoever
    /// was given nothing then is told once there is something.
    said: BTreeMap<Key, Said>,
    said_at: i64,
}

struct Fresh {
    meters: Meters<Key>,
    at: UtcMs,
}

/// What was believed of each limit's readings so far, to believe the next ones by.
type Beliefs = BTreeMap<Key, Believed>;

/// What `/v1/changes` was told of an estimate.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Said {
    /// Whether there is one at all, an estimate or the reading itself.
    stands: bool,
    whole: Option<f64>,
    shown: Option<f64>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Live {
    pub fn new(
        page: Page,
        counted: Counted,
        price: Arc<dyn Deriver + Send + Sync>,
        clock: Arc<dyn Clock>,
        told: Arc<dyn Fn() + Send + Sync>,
        say: Box<dyn Fn(&str) + Send + Sync>,
    ) -> Self {
        Self {
            shared: Arc::new(Shared {
                page,
                counted,
                price,
                clock,
                told,
                say,
                state: Mutex::default(),
                resting: RESTING,
                resting_all: RESTING,
                rests: turns::RESTS,
            }),
            work: Mutex::default(),
            asked: AtomicBool::new(false),
        }
    }

    /// With no rest after work, which tests would wait for.
    #[cfg(test)]
    fn restless(mut self) -> Self {
        if let Some(shared) = Arc::get_mut(&mut self.shared) {
            shared.resting = 0;
            shared.resting_all = 0;
            shared.rests = 0;
        }
        self
    }

    /// With so long a rest after all was read that it is never read again.
    #[cfg(test)]
    fn rested_for_good(mut self) -> Self {
        if let Some(shared) = Arc::get_mut(&mut self.shared) {
            shared.resting = 0;
            shared.resting_all = u32::MAX;
            shared.rests = 0;
        }
        self
    }

    /// Starts the thread, which reads nothing until an estimate is asked for: it is one of the
    /// daemon's own from its start, not something that the first answer to ask leaves behind.
    pub fn begin(&self) {
        let mut work = lock(&self.work);
        self.start(&mut work);
    }

    fn start(&self, work: &mut Work) {
        if !matches!(*work, Work::NotYet) {
            return;
        }
        let (send, receive) = channel();
        let shared = Arc::clone(&self.shared);
        let thread = thread::Builder::new().name(LIVE.to_owned());
        *work = match thread.spawn(move || work_out(&shared, &receive)) {
            Ok(thread) => Work::At(send, thread),
            Err(_) => {
                (self.shared.say)("There are no live estimates, as a thread cannot be started.");
                Work::Cannot
            }
        };
    }

    /// Has the thread read again, starting it the first time.
    fn wake(&self) {
        self.asked.store(true, Ordering::Relaxed);
        let mut work = lock(&self.work);
        self.start(&mut work);
        if let Work::At(send, thread) = &*work
            && (thread.is_finished() || send.send(()).is_err())
        {
            *work = Work::Cannot;
            (self.shared.say)(ENDED);
        }
    }

    pub fn live(&self, kind: &Kind, asked: &[LiveAsk], now: UtcMs) -> Vec<Option<LiveNow>> {
        let mut state = lock(&self.shared.state);
        let mut is_new = false;
        for ask in asked {
            let Some(holder) = kind.accounts.get(ask.holder) else {
                continue;
            };
            let key = (kind.name.clone(), holder.account.clone());
            let wanted = Asked {
                limits: holder.limits.clone(),
                models: ask.models.clone(),
                length_ms: ask.length_ms,
                plan: ask.plan.clone(),
            };
            if state.asked.get(&key) != Some(&wanted) {
                state.asked.insert(key, wanted);
                is_new = true;
            }
        }
        let fresh = state.fresh.clone();
        if is_new || fresh.is_none() {
            state.changed = true;
            if is_new {
                state.late = Some(i64::MIN);
            }
        }
        drop(state);
        if is_new || fresh.is_none() {
            self.wake();
        }
        let Some(fresh) = fresh else {
            return vec![None; asked.len()];
        };
        let answer = |ask: &LiveAsk| {
            let holder = kind.accounts.get(ask.holder)?;
            let key = (kind.name.clone(), holder.account.clone());
            let estimate = fresh.meters.estimate(&key, now.max(fresh.at)).ok()?;
            said(&estimate, ask, fresh.at.min(now))
        };
        asked.iter().map(answer).collect()
    }

    /// Of each of `asked`, whether its estimate stands down at `now`: worked out, and none for a
    /// reason of its own. Before it was worked out, or of a limit not read yet, no.
    pub fn live_down(&self, kind: &Kind, asked: &[LiveAsk], now: UtcMs) -> Vec<bool> {
        let fresh = lock(&self.shared.state).fresh.clone();
        let Some(fresh) = fresh else {
            return vec![false; asked.len()];
        };
        let is_down = |ask: &LiveAsk| {
            let Some(holder) = kind.accounts.get(ask.holder) else {
                return false;
            };
            let key = (kind.name.clone(), holder.account.clone());
            let estimate = fresh.meters.estimate(&key, now.max(fresh.at));
            !matches!(estimate, Ok(_) | Err(Down::Unknown | Down::Unread))
        };
        asked.iter().map(is_down).collect()
    }

    /// Readings or requests were stored of `at` or later.
    pub fn late(&self, at: UtcMs) {
        let mut state = lock(&self.shared.state);
        state.late = Some(state.late.map_or(at.0, |late| late.min(at.0)));
        state.changed = true;
        drop(state);
        self.wake_if_asked();
    }

    /// The kinds there are: what is kept of any other is let go.
    pub fn kinds_now(&self, names: &[&str]) {
        let mut state = lock(&self.shared.state);
        let before = state.asked.len();
        state
            .asked
            .retain(|(kind, _), _| names.contains(&kind.as_str()));
        if state.asked.len() != before {
            state.late = Some(i64::MIN);
            state.changed = true;
            drop(state);
            self.wake_if_asked();
        }
    }

    pub fn said_again(&self, readings: &[LimitReading]) {
        let mut state = lock(&self.shared.state);
        state.said_again = readings.to_vec();
        state.changed = true;
        drop(state);
        self.wake_if_asked();
    }

    /// What it holds, about: some kilobytes a limit.
    pub fn bytes(&self) -> usize {
        let state = lock(&self.shared.state);
        state
            .fresh
            .as_ref()
            .map_or(0, |fresh| fresh.meters.keys().count() * 16 * 1024)
    }

    fn wake_if_asked(&self) {
        if self.asked.load(Ordering::Relaxed) && matches!(*lock(&self.work), Work::At(..)) {
            self.wake();
        }
    }
}

/// What is said of `estimate`, of a limit that `/v1/limits` has at `ask`, with what was spent
/// by `fed`. Where the meters have not read that level yet, nothing until they have: the next
/// work does. After a reset with no reading since, `/v1/limits` still has the level of the
/// window that ended, and the estimate starts from 0.
fn said(estimate: &Estimate, ask: &LiveAsk, fed: UtcMs) -> Option<LiveNow> {
    let is_its = estimate.restarted || (estimate.reading - ask.percent).abs() < 1e-9;
    if !is_its || ask.read_at > estimate.read_at {
        return None;
    }
    Some(LiveNow {
        percent: estimate.shown,
        is_estimate: estimate.is_estimate,
        whole: estimate.whole,
        added: estimate.added,
        basis: estimate.basis.word().to_owned(),
        rule: estimate.rule.word().to_owned(),
        until: estimate.until,
        range: estimate.range,
        fed,
    })
}

/// The meters, settled to an hour before the store was read, and what they are of.
struct Settled {
    meters: Meters<Key>,
    /// Of the readings that the meters took.
    beliefs: Beliefs,
    until: UtcMs,
    asked: BTreeMap<Key, Asked>,
}

fn work_out(shared: &Shared, wake: &Receiver<()>) {
    make_way_on_this_thread();
    let watch = Stopwatch::start();
    let mut settled: Option<Settled> = None;
    // When to tell again of an estimate that moved or stops, if ever.
    let mut next: Option<i64> = None;
    // All of it is to be read again, once it may be: the earliest that something was stored
    // of which the settled meters did not read, if that is why.
    let mut owed: Option<Option<i64>> = None;
    // From when all of it may be read again, on `watch`.
    let mut all_from = Duration::ZERO;
    loop {
        let is_due = owed.is_some() && watch.time() >= all_from;
        if !lock(&shared.state).changed && !is_due {
            let now = shared.clock.now();
            let tell = next.map(|at| {
                Duration::from_millis(u64::try_from((at - now.0).clamp(0, 60_000)).unwrap_or(0))
            });
            let read = owed.map(|_| all_from.saturating_sub(watch.time()).min(REST_LONGEST));
            let came = match tell.into_iter().chain(read).min() {
                Some(time) => wake.recv_timeout(time),
                None => wake.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            if came == Err(RecvTimeoutError::Disconnected) {
                return;
            }
        }
        let is_due = owed.is_some() && watch.time() >= all_from;
        let mut state = lock(&shared.state);
        let (changed, late) = (state.changed || is_due, state.late.take());
        state.changed = false;
        let (asked, said_again) = (state.asked.clone(), state.said_again.clone());
        drop(state);
        let mut rest = Duration::ZERO;
        if changed {
            let late = [late, owed.take().flatten()].into_iter().flatten().min();
            let stale = settled.as_ref().is_none_or(|settled| {
                settled.asked != asked || late.is_some_and(|late| late < settled.until.0)
            });
            // All of it is read once per change, and not again while the rest after the last
            // time lasts: until then what there is goes on, as it was asked and without what
            // came late.
            let again = stale && watch.time() >= all_from;
            let from = if again { None } else { settled.take() };
            let now = shared.clock.now();
            let before = turns::worked();
            let work = || match (again, from) {
                (false, None) => Ok(Caught::Nothing),
                (_, from) => turns::working(shared.rests, || {
                    let asked = from
                        .as_ref()
                        .map_or(&asked, |settled| &settled.asked)
                        .clone();
                    catch_up(shared, from, &asked, &said_again, now)
                }),
            };
            let worked = caught(Catching::Work, work);
            let took = turns::worked().saturating_sub(before);
            if again {
                let rest = took.max(Duration::from_millis(1));
                all_from = watch
                    .time()
                    .saturating_add(rest.saturating_mul(shared.resting_all));
            }
            match worked {
                Ok(Ok(Caught::Up(kept, fresh))) => {
                    settled = Some(kept);
                    lock(&shared.state).fresh = Some(Arc::new(fresh));
                    owed = (stale && !again).then_some(late);
                }
                // Asked otherwise meanwhile: what there was still answers.
                Ok(Ok(Caught::Nothing)) => owed = Some(late),
                Ok(Err(_)) => {
                    (shared.say)(NOT_READ);
                    settled = None;
                    lock(&shared.state).fresh = None;
                }
                // Until something changes: then all of it is read again.
                Err(_) => {
                    (shared.say)(WENT_WRONG);
                    settled = None;
                    lock(&shared.state).fresh = None;
                }
            }
            if !again {
                rest = took.saturating_mul(shared.resting).min(REST_MOST);
            }
        }
        next = tell(shared);
        if !rest.is_zero() {
            // What comes meanwhile waits: `changed` keeps it.
            match wake.recv_timeout(rest) {
                Ok(()) | Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            let now = shared.clock.now().0;
            next = Some(next.map_or(now, |at| at.min(now)));
        }
    }
}

/// Has `/v1/changes` say `limits` where an estimate started, stopped or reached a new whole
/// point, or only its tenth moved and that was not said for 15 s. When to look again.
fn tell(shared: &Shared) -> Option<i64> {
    let now = shared.clock.now();
    let mut state = lock(&shared.state);
    let fresh = state.fresh.clone()?;
    let mut said = BTreeMap::new();
    let mut soonest: Option<i64> = None;
    for key in fresh.meters.keys() {
        let estimate = fresh.meters.estimate(key, now.max(fresh.at)).ok();
        if let Some(estimate) = &estimate {
            soonest = Some(soonest.map_or(estimate.until.0 + 1, |at| at.min(estimate.until.0 + 1)));
        }
        let stands = estimate.is_some();
        let is_estimate = estimate.filter(|it| it.is_estimate);
        said.insert(
            key.clone(),
            Said {
                stands,
                whole: is_estimate.map(|it| it.whole),
                shown: is_estimate.map(|it| it.shown),
            },
        );
    }
    let was = &state.said;
    // What was never said was nothing.
    let moved = said.iter().any(|(key, now)| match was.get(key) {
        Some(was) => was.stands != now.stands || was.whole != now.whole,
        None => now.stands,
    });
    let tenths = said
        .iter()
        .any(|(key, now)| was.get(key).is_some_and(|was| was.shown != now.shown));
    let may = now.0 - state.said_at >= TENTHS_MS;
    let tells = moved || (tenths && may);
    if tells {
        state.said = said;
        state.said_at = now.0;
    } else if tenths {
        soonest = Some(soonest.map_or(state.said_at + TENTHS_MS, |at| {
            at.min(state.said_at + TENTHS_MS)
        }));
    }
    drop(state);
    if tells {
        (shared.told)();
    }
    soonest
}

/// What catching up gave.
enum Caught {
    Up(Settled, Fresh),
    /// While all of it was read, the limits were asked about otherwise: it would be read for
    /// nothing.
    Nothing,
}

/// The meters taken on to `now`: those settled, unless there are none, taken on to an hour
/// before, and a copy of them taken on to now.
fn catch_up(
    shared: &Shared,
    settled: Option<Settled>,
    asked: &BTreeMap<Key, Asked>,
    said_again: &[LimitReading],
    now: UtcMs,
) -> StoreResult<Caught> {
    let anew = settled.is_none();
    let mut settled = match settled {
        Some(settled) => settled,
        None => {
            let mut meters = Meters::default();
            for (key, asked) in asked {
                meters.add(key.clone(), &key.0, asked.plan.as_deref(), asked.length_ms);
            }
            let from = UtcMs(now.0 - HORIZON_MS - DAY_MS);
            Settled {
                meters,
                beliefs: Beliefs::new(),
                until: from,
                asked: asked.clone(),
            }
        }
    };
    let until = UtcMs(now.0 - LATE_MS);
    // The settled meters are taken on a day at a time, the last part of an hour ago at most.
    while until.0 - settled.until.0 >= STEP_MS {
        if anew && lock(&shared.state).asked != *asked {
            return Ok(Caught::Nothing);
        }
        let to = UtcMs((settled.until.0 + DAY_MS).min(until.0));
        let from = settled.until;
        let taken = (&mut settled.meters, &mut settled.beliefs);
        feed(shared, taken, asked, from..to, &[])?;
        settled.meters.advance(to);
        settled.until = to;
    }
    let (mut fresh, mut beliefs) = (settled.meters.clone(), settled.beliefs.clone());
    feed(
        shared,
        (&mut fresh, &mut beliefs),
        asked,
        settled.until..UtcMs(now.0 + 1),
        said_again,
    )?;
    fresh.advance(now);
    Ok(Caught::Up(
        settled,
        Fresh {
            meters: fresh,
            at: now,
        },
    ))
}

/// A believed reading of one limit.
struct Read {
    at: UtcMs,
    key: usize,
    percent: f64,
    resets: Option<UtcMs>,
    source: String,
    step: f64,
}

/// Takes `meters` on through `time`: every reading of the limits asked about, as believed, and
/// every request of their accounts, in the order of their times. And what was said again
/// since, which no store has.
fn feed(
    shared: &Shared,
    (meters, beliefs): (&mut Meters<Key>, &mut Beliefs),
    asked: &BTreeMap<Key, Asked>,
    time: Range<UtcMs>,
    said_again: &[LimitReading],
) -> StoreResult<()> {
    let keys: Vec<(&Key, &Asked)> = asked.iter().collect();
    let mut reads: Vec<Read> = vec![];
    for (place, (_, asked)) in keys.iter().enumerate() {
        let mut history: Vec<LimitReading> = vec![];
        for limit in &asked.limits {
            let mut from = time.start;
            loop {
                let Readings {
                    readings,
                    more_from,
                } = (shared.page)(limit, from..time.end, PAGE)?;
                history.extend(readings);
                turns::breathe();
                match more_from {
                    Some(more) => from = more,
                    None => break,
                }
            }
        }
        let newest = history.iter().map(|it| it.at).max();
        let again = said_again.iter().filter(|said| {
            asked.limits.contains(&said.limit())
                && time.contains(&said.at)
                && newest.is_none_or(|newest| said.at > newest)
        });
        history.extend(again.cloned());
        history.sort_by_key(|it| it.at);
        let refs: Vec<&LimitReading> = history.iter().collect();
        // Believed on from what was believed of the readings before, as all of it in one go
        // would be: else the first reading of each part is taken as it is, a low one of a
        // source that reads under another drops the level and makes a rise that never was, and
        // a fall that a poll told minutes before is not known to the late answers after it.
        let belief = beliefs.entry(keys[place].0.clone()).or_default();
        for level in levels_after(belief, &refs) {
            let told = refs.iter().rfind(|it| it.at == level.at);
            reads.push(Read {
                at: level.at,
                key: place,
                percent: level.percent,
                resets: level.resets,
                source: told.map_or_else(String::new, |it| it.source.to_string()),
                step: told.and_then(|it| it.step).map_or(1.0, |step| step * 100.0),
            });
        }
    }
    reads.sort_by_key(|it| it.at);
    let mut of_account: BTreeMap<&AccountId, Vec<usize>> = BTreeMap::new();
    for (place, (key, _)) in keys.iter().enumerate() {
        if let Some(account) = &key.1 {
            of_account.entry(account).or_default().push(place);
        }
    }
    let mut reads = reads.into_iter().peekable();
    let mut from = time.start;
    // Of each model, its family and which of the limits asked about count it: worked out once
    // for a model and not for each of its requests, which are all of a history and of few
    // models.
    let mut models: HashMap<String, (String, Vec<bool>)> = HashMap::new();
    loop {
        turns::breathe();
        let page = (shared.counted)(from..time.end, REQUESTS)?;
        for one in &page.requests {
            let at = one.request.at;
            while let Some(read) = reads.next_if(|it| it.at <= at) {
                take(meters, &keys, &read);
            }
            let (Some(account), Some(model)) = (&one.account, &one.request.model) else {
                continue;
            };
            let Some(places) = of_account.get(account) else {
                continue;
            };
            let Some(cost) = shared.price.cost(&one.request) else {
                continue;
            };
            let parts = cost.parts().map(|part| part.0 as f64 / 1e9);
            let model = model.as_str();
            if !models.contains_key(model) {
                let counts = keys.iter().map(|(_, asked)| {
                    asked.models.is_empty() || asked.models.iter().any(|it| names_match(it, model))
                });
                models.insert(model.to_owned(), (now::family(model), counts.collect()));
            }
            let Some((family, counts)) = models.get(model) else {
                continue;
            };
            for place in places {
                if counts.get(*place) == Some(&true) {
                    meters.spend(keys[*place].0, at, family, &parts);
                }
            }
        }
        match page.more_from {
            Some(more) => from = more,
            None => break,
        }
    }
    for read in reads {
        take(meters, &keys, &read);
    }
    Ok(())
}

fn take(meters: &mut Meters<Key>, keys: &[(&Key, &Asked)], read: &Read) {
    let reading = Reading {
        at: read.at,
        percent: read.percent,
        resets: read.resets,
        source: &read.source,
        step: read.step,
    };
    meters.read(keys[read.key].0, &reading);
}

#[cfg(test)]
mod tests;
