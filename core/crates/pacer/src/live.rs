//! The live estimate of `/v1/limits`: how full each limit likely is between its readings,
//! `pacer-forecast`'s `now`, kept for every limit that was asked about
//! (`core/docs/live-estimate.md`).
//!
//! What an estimate goes by is worked out from the last 70 days of readings and of what was
//! spent: some seconds of reading at start, done on a thread of its own and never while anyone
//! waits. Until it is there, there is no estimate, and whoever asked is told once there is.
//!
//! What was heard or used in the last hour can still change: a reading is stored up to an
//! hour after it was heard, and a request once its transcript is read, which is mostly some
//! seconds after it was made. So the meters are kept as they were at several moments
//! ([`Rung`]): five minutes ago, an hour ago, and a few times further back. Each time the
//! store changes, what came since the newest of them is read again and taken on a copy of it,
//! which answers; what was stored of before that goes on from the newest that was fed before
//! it, and only what is of before all of them has all of it read again. Nothing is stored:
//! all of it is worked out from facts.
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
/// The meters of an hour ago are taken on in steps of at least this.
const STEP_MS: i64 = 15 * 60 * 1000;
/// The newest meters that are kept are of so long ago: nearly all that is stored is of later,
/// and that much is read again with each change. Of an hour ago, as before there were these,
/// every change read the requests of 60 to 75 minutes again, and that was two thirds of all
/// that the daemon did under thirty sessions.
const NEAR_MS: i64 = 5 * 60 * 1000;
/// And they are taken on in steps of at least this.
const NEAR_STEP_MS: i64 = 60 * 1000;
/// Meters of before the hour's are kept where the next older are so many times as old.
const FAR: i64 = 6;
/// At most so many of them: each is a copy of all the meters, which shares their fitted hours.
const MOST_FAR: usize = 3;
/// And none of longer ago: to go on from older ones is an eighth of reading all of it again.
const FAR_MOST_MS: i64 = 9 * DAY_MS;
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
    /// How many copies of them the thread keeps beside ([`Rung`]).
    rungs: usize,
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
        let hour = self.shared.clock.now().0 - LATE_MS;
        let mut state = lock(&self.shared.state);
        // What is said again now and was not before is a reading of its own time to the copy
        // that answers, and the newest meters that are kept, which it goes on from, can be past
        // that time. Of over an hour ago it starts no estimate.
        let is_new = |said: &&LimitReading| said.at.0 >= hour && !state.said_again.contains(said);
        if let Some(new) = readings.iter().filter(is_new).map(|said| said.at.0).min() {
            state.late = Some(state.late.map_or(new, |late| late.min(new)));
        }
        state.said_again = readings.to_vec();
        state.changed = true;
        drop(state);
        self.wake_if_asked();
    }

    /// What it holds, about: the meters that answer and the copies that are kept of them,
    /// which share their fitted hours.
    pub fn bytes(&self) -> usize {
        let state = lock(&self.shared.state);
        state.fresh.as_ref().map_or(0, |fresh| {
            let (shared, own) = fresh.meters.bytes();
            shared + own * (1 + state.rungs)
        })
    }

    fn wake_if_asked(&self) {
        if self.asked.load(Ordering::Relaxed) && matches!(*lock(&self.work), Work::At(..)) {
            self.wake();
        }
    }
}

/// What is said of `estimate`, of a limit that `/v1/limits` has at `ask`, with what was spent
/// by `fed`. After a reset with no reading since, `/v1/limits` still has the level of the
/// window that ended, and the estimate starts from 0.
///
/// Where `/v1/limits` has a reading that the meters have not taken yet, the estimate goes on
/// from it if it agrees with it ([`Estimate::onto`]): dropped until the next work, every
/// reading of a limit in use took the estimate off every screen for some seconds, several
/// times a minute. Where the reading says otherwise, nothing until the meters have read it.
fn said(estimate: &Estimate, ask: &LiveAsk, fed: UtcMs) -> Option<LiveNow> {
    let onto;
    let estimate = if ask.read_at > estimate.read_at {
        onto = estimate.onto(ask.percent, ask.step)?;
        &onto
    } else {
        let is_its = estimate.restarted || (estimate.reading - ask.percent).abs() < 1e-9;
        if !is_its {
            return None;
        }
        estimate
    };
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

/// The meters as they were at a moment, fed with all that was before it: what to go on from
/// when something is stored of that moment or later.
#[derive(Clone)]
struct Rung {
    meters: Meters<Key>,
    /// Of the readings that the meters took.
    beliefs: Beliefs,
    until: UtcMs,
}

/// The meters at several moments, the earliest first, and what they are of: the last of
/// [`NEAR_MS`] ago, the one before it of an hour ago, and those before that further back.
struct Settled {
    rungs: Vec<Rung>,
    asked: BTreeMap<Key, Asked>,
}

impl Settled {
    /// How many of the rungs hold when something was stored of `late`: those fed before it.
    fn before(&self, late: i64) -> usize {
        self.rungs.partition_point(|rung| rung.until.0 <= late)
    }

    /// Whether going on from the first `holds` rungs reads far more again than an hour: some
    /// of the later ones go, and the last that holds is of long before the hour's.
    fn is_far(&self, holds: usize, now: UtcMs) -> bool {
        let last = holds.checked_sub(1).and_then(|last| self.rungs.get(last));
        holds < self.rungs.len()
            && last.is_none_or(|rung| rung.until.0 < now.0 - LATE_MS - 2 * STEP_MS)
    }

    /// Before the hour's rung, at `at`, is taken on: a copy of it stays where it is, if the
    /// rung before it is [`FAR`] times as old, or there is none. Of those before the hour's,
    /// none stays that is older than [`FAR_MOST_MS`], and where they are more than
    /// [`MOST_FAR`], the one goes that is least missed: whose neighbours are nearest each
    /// other for their age. So they are further apart the older they are. Where the hour's
    /// rung is then.
    ///
    /// They can be more without a copy: where nothing changed for over an hour, the newest
    /// rung is the hour's next, and the hour's before it stays where it was. Culled only after
    /// a copy, bursts of work 70 minutes apart left one more each time, 60 after three days.
    fn keep(&mut self, at: usize, now: UtcMs) -> usize {
        let age = |rung: &Rung| now.0.saturating_sub(rung.until.0).max(1);
        let is_old = |rung: &&Rung| age(rung) > FAR_MOST_MS;
        let old = self.rungs.iter().take(at).take_while(is_old).count();
        self.rungs.drain(..old);
        let at = at - old;
        let rung = &self.rungs[at];
        let before = at.checked_sub(1).map(|before| &self.rungs[before]);
        let is_near = before.is_some_and(|before| age(before) < age(rung).saturating_mul(FAR));
        // Those before the hour's.
        let mut far = at;
        if !is_near && !is_old(&rung) {
            self.rungs.insert(at, rung.clone());
            far += 1;
        }
        while far > MOST_FAR {
            // How many times as old the one before a rung is as the one after it. Never the
            // oldest, nor the newest, which can have been just made.
            let apart = |middle: &usize| {
                let (older, newer) = (&self.rungs[middle - 1], &self.rungs[middle + 1]);
                age(older) as f64 / age(newer) as f64
            };
            let least = (1..far - 1).min_by(|a, b| apart(a).total_cmp(&apart(b)));
            self.rungs.remove(least.unwrap_or(0));
            far -= 1;
        }
        far
    }

    /// The hour's rung, the newest that is of an hour before `now` or before, taken on to it
    /// by `feed` a day at a time, the last part of an hour ago at most; and a copy of it as the
    /// newest where there is none after it. `feed` takes a rung on to a moment, or gives up:
    /// then false.
    fn take_hour_on(
        &mut self,
        now: UtcMs,
        mut feed: impl FnMut(&mut Rung, UtcMs) -> StoreResult<bool>,
    ) -> StoreResult<bool> {
        let hour = UtcMs(now.0 - LATE_MS);
        let of_hour = |rung: &Rung| rung.until <= hour;
        let mut at = self.rungs.iter().rposition(of_hour).unwrap_or(0);
        while hour.0 - self.rungs[at].until.0 >= STEP_MS {
            at = self.keep(at, now);
            // The newest rung is made of the hour's again each time that is taken on: what it
            // was fed that no store has, or missed of what one has, is gone within this step.
            self.rungs.truncate(at + 1);
            let rung = &mut self.rungs[at];
            let to = UtcMs((rung.until.0 + DAY_MS).min(hour.0));
            if !feed(rung, to)? {
                return Ok(false);
            }
        }
        if at + 1 == self.rungs.len() {
            let copy = self.rungs[at].clone();
            self.rungs.push(copy);
        }
        Ok(true)
    }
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
            let now = shared.clock.now();
            // How many of the rungs still hold: none where the limits are asked about
            // otherwise, and else those fed before what came late.
            let holds =
                settled
                    .as_ref()
                    .map_or(0, |settled| match (settled.asked == asked, late) {
                        (false, _) => 0,
                        (true, None) => settled.rungs.len(),
                        (true, Some(late)) => settled.before(late),
                    });
            let stale = settled
                .as_ref()
                .is_none_or(|settled| holds == 0 || settled.is_far(holds, now));
            // All of it, or what is far more than an hour of it, is read once per change, and
            // not again while the rest after the last time lasts: until then what there is
            // goes on, as it was asked and without what came late.
            let again = stale && watch.time() >= all_from;
            let from = match (stale, again) {
                (true, false) => settled.take(),
                _ => settled.take().filter(|_| holds > 0).map(|mut settled| {
                    settled.rungs.truncate(holds);
                    settled
                }),
            };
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
                    let mut state = lock(&shared.state);
                    state.rungs = kept.rungs.len();
                    state.fresh = Some(Arc::new(fresh));
                    drop(state);
                    settled = Some(kept);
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

/// The meters taken on to `now`: the rungs there are, or else one of before all that is read,
/// taken on to an hour and to five minutes before, and a copy of the newest taken on to now.
fn catch_up(
    shared: &Shared,
    settled: Option<Settled>,
    asked: &BTreeMap<Key, Asked>,
    said_again: &[LimitReading],
    now: UtcMs,
) -> StoreResult<Caught> {
    let anew = settled.is_none();
    let mut settled = settled.unwrap_or_else(|| {
        let mut meters = Meters::default();
        for (key, asked) in asked {
            meters.add(key.clone(), &key.0, asked.plan.as_deref(), asked.length_ms);
        }
        let rung = Rung {
            meters,
            beliefs: Beliefs::new(),
            until: UtcMs(now.0 - HORIZON_MS - DAY_MS),
        };
        Settled {
            rungs: vec![rung],
            asked: asked.clone(),
        }
    });
    let hour_on = settled.take_hour_on(now, |rung, to| {
        if anew && lock(&shared.state).asked != *asked {
            return Ok(false);
        }
        take_on(shared, rung, asked, to)?;
        Ok(true)
    })?;
    if !hour_on {
        return Ok(Caught::Nothing);
    }
    // The newest rung, taken on to five minutes ago, from the store alone as the hour's is.
    let newest = settled.rungs.len() - 1;
    let rung = &mut settled.rungs[newest];
    take_near_on(shared, rung, asked, said_again, now)?;
    let (mut fresh, mut beliefs) = (rung.meters.clone(), rung.beliefs.clone());
    feed(
        shared,
        (&mut fresh, &mut beliefs),
        asked,
        rung.until..UtcMs(now.0 + 1),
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

/// Takes `rung` on to `to`, from the store alone.
fn take_on(
    shared: &Shared,
    rung: &mut Rung,
    asked: &BTreeMap<Key, Asked>,
    to: UtcMs,
) -> StoreResult<()> {
    if to > rung.until {
        let taken = (&mut rung.meters, &mut rung.beliefs);
        feed(shared, taken, asked, rung.until..to, &[])?;
        rung.meters.advance(to);
        rung.until = to;
    }
    Ok(())
}

/// Takes the newest rung on to five minutes before `now`, in steps of at least a minute, but
/// not past a reading said again that is the newest of its limit ([`held_in`]) where it can keep
/// an estimate going: it is of the last hour, and something was spent here in the hour before
/// it. Then the copy that answers takes it, and a rung that did would have it for good.
///
/// One that cannot is gone past, and the answer goes on from the reading that it said again,
/// a few minutes before it: nothing was spent between them. Held back by such a one too, the
/// newest rung stayed behind for as long as nobody read that limit again, as for an account
/// that its sessions had switched from, and every change read all of the time since: 54
/// minutes at 50 minutes after it, where it is otherwise 5.
fn take_near_on(
    shared: &Shared,
    rung: &mut Rung,
    asked: &BTreeMap<Key, Asked>,
    said_again: &[LimitReading],
    now: UtcMs,
) -> StoreResult<()> {
    let near = UtcMs(now.0 - NEAR_MS);
    let held = held_in(shared, asked, said_again, rung.until..near, now)?;
    // Where one is, it is decided on whatever the step: a rung that came to it from further
    // back decides the same, and the answer does not depend on which.
    if held.is_empty() && near.0 - rung.until.0 < NEAR_STEP_MS {
        return Ok(());
    }
    for (at, key) in held {
        take_on(shared, rung, asked, at)?;
        if at.0 >= now.0 - LATE_MS && rung.meters.spent_lately(key, at) {
            return Ok(());
        }
    }
    take_on(shared, rung, asked, near)
}

/// The readings in `time` that were said again and are the newest of their limit, which no
/// store has, the earliest first, with the limit asked about that each is of. Such a one is a
/// reading to the copy that answers, in its place among the requests, and only until something
/// newer is stored ([`feed`]): a rung that took it would have it for good, and answer otherwise
/// than one that read all of it from the store.
fn held_in<'a>(
    shared: &Shared,
    asked: &'a BTreeMap<Key, Asked>,
    said_again: &[LimitReading],
    time: Range<UtcMs>,
    now: UtcMs,
) -> StoreResult<Vec<(UtcMs, &'a Key)>> {
    let mut held = vec![];
    for (key, asked) in asked {
        let said =
            |said: &&LimitReading| asked.limits.contains(&said.limit()) && time.contains(&said.at);
        // Nearly always none: what is said again is of the last seconds.
        let Some(first) = said_again.iter().filter(said).map(|said| said.at).min() else {
            continue;
        };
        let mut newest: Option<UtcMs> = None;
        for limit in &asked.limits {
            let mut from = first;
            loop {
                let Readings {
                    readings,
                    more_from,
                } = (shared.page)(limit, from..UtcMs(now.0 + 1), PAGE)?;
                newest = newest.max(readings.iter().map(|it| it.at).max());
                turns::breathe();
                match more_from {
                    Some(more) => from = more,
                    None => break,
                }
            }
        }
        let is_newest = |at: &UtcMs| newest.is_none_or(|newest| *at > newest);
        let its = said_again.iter().filter(said).map(|said| said.at);
        held.extend(its.filter(is_newest).map(|at| (at, key)));
    }
    held.sort();
    Ok(held)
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
