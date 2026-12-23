//! The forecast of `/v1/usage/forecast`: `pacer-forecast`'s [`DayHistory`], kept for each one
//! whose spend is asked about.
//!
//! What it goes by, every earlier day and what each rule said at its moments, is read and worked
//! out once for each day, on a thread of its own: some tenths of a second for a year of a few
//! accounts, which nobody waits for. Until it is there the answer is "building", and whoever heard
//! that is told once it is, with a change of usage. Each ask after that takes a millisecond: today
//! so far, against what was worked out.
//!
//! What it says depends only on what the store holds and the time asked, never on when anybody
//! asked before. The earlier days are read again after midnight, and whenever the daemon heard
//! that something before today changed (`Keep::days_from`): a transcript read late, a price
//! found, an account told apart. Meanwhile what was worked out for the same day is answered, as
//! the limits' forecasts do.
//!
//! What goes wrong in here, a panic too, makes that one "failed" until the days change, and
//! touches nothing else: the thread is one of [`FORECASTS`], and a panic is told of as a problem
//! ([`crate::foresight::catching`]).

use std::collections::BTreeMap;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use pacer_domain::{Day, Slot, SlotSpan, UtcMs, Zone};
use pacer_forecast::{DayHistory, DayRule, QUARTERS, Silent, SpentDay};
use pacer_platform_native::process::Stopwatch;
use pacer_ports::{
    AtMidnight, Bucket, Dim, Filter, Grain, Revision, SpendAsk, SpendForecasts, SpendOutlook,
    SpendUnsaid, Spender, StoreResult, UsageQuery, UsageRow,
};

use crate::foresight::{Catching, FORECASTS, caught};

/// Reads what was used, as [`pacer_ports::Views::usage`] has it.
pub type Read<'a> = &'a dyn Fn(&UsageQuery) -> StoreResult<Vec<UsageRow>>;

/// So many days of the store are read at a time: a month of a quarter of an hour for each of a
/// few accounts is some thousands of rows.
const PAGE_DAYS: i64 = 31;

/// What one day cost of one account, by the quarter of an hour on the clock.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Quarters {
    pub nano: [i64; QUARTERS],
    /// Requests with no known price.
    pub unpriced: u64,
}

impl Default for Quarters {
    fn default() -> Self {
        Self {
            nano: [0; QUARTERS],
            unpriced: 0,
        }
    }
}

impl Quarters {
    fn add(&mut self, other: &Self) {
        for (sum, more) in self.nano.iter_mut().zip(&other.nano) {
            *sum += more;
        }
        self.unpriced += other.unpriced;
    }

    pub fn spent(&self, day: Day) -> SpentDay {
        #[allow(clippy::cast_precision_loss)] // dollars, far within what a double holds
        let dollars = self.nano.map(|nano| nano as f64 / 1e9);
        SpentDay::of(day, &dollars, self.unpriced > 0)
    }
}

/// Of each account, and of what no account is known for, what each day of `span` cost.
pub type ByAccount = BTreeMap<Option<String>, BTreeMap<Day, Quarters>>;

/// What every day before `until` cost, a page of days at a time, of each account.
pub fn spent_days(read: Read<'_>, zone: &Zone, until: Slot) -> StoreResult<ByAccount> {
    let mut all = ByAccount::new();
    let by_account = UsageQuery {
        by: vec![Dim::Account],
        ..UsageQuery::default()
    };
    paged(read, zone, until, &by_account, &mut |row| {
        take(&mut all, zone, row);
    })?;
    Ok(all)
}

/// Of `whose`, what every day before `until` cost.
fn spent_days_of(
    read: Read<'_>,
    zone: &Zone,
    until: Slot,
    whose: &Spender,
) -> StoreResult<Vec<SpentDay>> {
    let mut asked = UsageQuery::default();
    match whose {
        Spender::Everybody => {}
        Spender::Account(account) => {
            asked.filter = Filter {
                accounts: Some([account.clone()].into()),
                ..Filter::default()
            };
        }
        // No filter can name what is not known.
        Spender::Nobody => asked.by = vec![Dim::Account],
    }
    let mut all = ByAccount::new();
    paged(read, zone, until, &asked, &mut |mut row| {
        if *whose == Spender::Nobody && row.by.pop().flatten().is_some() {
            return;
        }
        row.by.clear();
        take(&mut all, zone, row);
    })?;
    Ok(all.values().flat_map(as_spent).collect())
}

/// Every row of `asked`, by quarter of an hour, of the days before `until`: so many days of
/// them at a time.
fn paged(
    read: Read<'_>,
    zone: &Zone,
    until: Slot,
    asked: &UsageQuery,
    take: &mut dyn FnMut(UsageRow),
) -> StoreResult<()> {
    let whole = UsageQuery {
        span: Some(SlotSpan {
            from: Slot(i64::MIN),
            to: until,
        }),
        zone: zone.clone(),
        filter: asked.filter.clone(),
        ..UsageQuery::default()
    };
    let Some(first) = read(&whole)?.first().map(|row| row.first) else {
        return Ok(());
    };
    let mut day = zone.day_of(first);
    loop {
        let from = zone.slots_of(day).from;
        if from >= until {
            return Ok(());
        }
        let next = Day(day.0 + PAGE_DAYS);
        let to = zone.slots_of(next).from.min(until);
        let page = UsageQuery {
            span: Some(SlotSpan { from, to }),
            grain: Grain::Slot,
            zone: zone.clone(),
            ..asked.clone()
        };
        for row in read(&page)? {
            take(row);
        }
        day = next;
    }
}

fn take(all: &mut ByAccount, zone: &Zone, mut row: UsageRow) {
    let Bucket::Slot(slot) = row.bucket else {
        return;
    };
    let at = slot.start();
    let quarter = usize::try_from(zone.minute_of_day(at) / 15).unwrap_or(0);
    let days = all.entry(row.by.pop().flatten()).or_default();
    let day = days.entry(zone.day_of(at)).or_default();
    // A quarter that the clocks go through twice is one, with both.
    if let Some(sum) = day.nano.get_mut(quarter) {
        *sum += row.usage.cost.all().0;
    }
    day.unpriced += row.usage.unpriced;
}

/// Of everybody's, the days of all accounts together.
pub fn together(all: &ByAccount) -> BTreeMap<Day, Quarters> {
    let mut days: BTreeMap<Day, Quarters> = BTreeMap::new();
    for account in all.values() {
        for (day, quarters) in account {
            days.entry(*day).or_default().add(quarters);
        }
    }
    days
}

/// As the forecast takes them.
pub fn as_spent(days: &BTreeMap<Day, Quarters>) -> Vec<SpentDay> {
    days.iter()
        .map(|(day, quarters)| quarters.spent(*day))
        .collect()
}

/// The work on one spender takes at most a tenth of the time: after each, it waits nine times as
/// long before the next of the same. In the first hour after midnight every request is news of
/// the day before, as a copy of it can still come.
const RESTING: u32 = 9;

const WENT_WRONG: &str = "The forecast of a day's spend went wrong: nothing is said of it until \
                          the days before change.";
const NOT_READ: &str = "The forecast of a day's spend could not read the days before: it is \
                        tried again when they change.";
const ENDED: &str = "The forecasts stopped: nothing is forecast until the daemon starts again.";

/// Reads what was used, as [`pacer_ports::Views::usage`] has it, from any thread.
pub type Reader = Box<dyn Fn(&UsageQuery) -> StoreResult<Vec<UsageRow>> + Send + Sync>;

pub struct SpendSight {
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
    read: Reader,
    /// Called when somebody heard "building" of what is there now.
    told: Box<dyn Fn() + Send + Sync>,
    say: Box<dyn Fn(&str) + Send + Sync>,
    kept: Mutex<BTreeMap<Spender, Kept>>,
    /// [`RESTING`], but in tests.
    resting: u32,
}

/// Of one spender, as far as anybody who asks needs it.
#[derive(Default)]
struct Kept {
    model: Option<Arc<Model>>,
    /// What the thread was last asked to work out, until it is done.
    sent: Option<Key>,
    /// Somebody heard "building" since it was last told.
    promised: bool,
    /// The work on it went wrong, of the days as they were then.
    failed: Option<Key>,
    /// That was said, once until it works again.
    said_failed: bool,
}

/// What a model is of: the days before `today` in `zone`, as the store had them at `of`.
#[derive(Debug, Clone, PartialEq)]
struct Key {
    today: Day,
    zone: Zone,
    of: Revision,
}

struct Model {
    key: Key,
    history: DayHistory,
}

struct Job {
    whose: Spender,
    key: Key,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl SpendSight {
    pub fn new(
        read: Reader,
        told: Box<dyn Fn() + Send + Sync>,
        say: Box<dyn Fn(&str) + Send + Sync>,
    ) -> Self {
        Self {
            shared: Arc::new(Shared {
                read,
                told,
                say,
                kept: Mutex::default(),
                resting: RESTING,
            }),
            work: Mutex::default(),
        }
    }

    /// With no rest after work, which tests would wait for.
    #[cfg(test)]
    fn restless(mut self) -> Self {
        if let Some(shared) = Arc::get_mut(&mut self.shared) {
            shared.resting = 0;
        }
        self
    }

    /// Has `whose` worked out of `key`, unless it already is to be. Whether anything can be.
    fn queue(&self, kept: &mut Kept, whose: &Spender, key: &Key) -> bool {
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
        if kept.sent.as_ref() == Some(key) && !thread.is_finished() {
            return true;
        }
        let job = Job {
            whose: whose.clone(),
            key: key.clone(),
        };
        if !thread.is_finished() && send.send(job).is_ok() {
            kept.sent = Some(key.clone());
            return true;
        }
        *work = Work::Cannot;
        (self.shared.say)(ENDED);
        false
    }

    fn answer(&self, asked: &SpendAsk, days: Revision, zone: &Zone, now: UtcMs) -> SpendOutlook {
        if asked.unpriced > 0 {
            return SpendOutlook::Unsaid(SpendUnsaid::Unpriced);
        }
        crate::reports::trial_panic("spend outlook");
        let key = Key {
            today: asked.today,
            zone: zone.clone(),
            of: days,
        };
        let mut all = lock(&self.shared.kept);
        let kept = all.entry(asked.whose.clone()).or_default();
        if kept.failed.as_ref() == Some(&key) {
            return SpendOutlook::Unsaid(SpendUnsaid::Failed);
        }
        // The days changed since: tried again.
        kept.failed = None;
        let model = kept.model.clone();
        // Of the same day, it is answered while what changed is worked out: what was read
        // late of the days before seldom changes what they say of today.
        let said = model
            .as_deref()
            .filter(|model| model.key.today == key.today && model.key.zone == key.zone)
            .map(|model| say(&model.history, asked, zone, now));
        let is_current = model.as_ref().is_some_and(|model| model.key == key);
        let works = is_current || self.queue(kept, &asked.whose, &key);
        match (said, works) {
            (Some(said), _) => said,
            (None, true) => {
                kept.promised = true;
                SpendOutlook::Unsaid(SpendUnsaid::Building)
            }
            (None, false) => SpendOutlook::Unsaid(SpendUnsaid::Failed),
        }
    }
}

impl SpendForecasts for SpendSight {
    fn at_midnight(
        &self,
        asked: &SpendAsk,
        days: Revision,
        zone: &Zone,
        now: UtcMs,
    ) -> SpendOutlook {
        let answer = || self.answer(asked, days, zone, now);
        caught(Catching::Ask, answer).unwrap_or_else(|_| {
            let key = Key {
                today: asked.today,
                zone: zone.clone(),
                of: days,
            };
            self.shared.went_wrong(&asked.whose, &key, WENT_WRONG);
            SpendOutlook::Unsaid(SpendUnsaid::Failed)
        })
    }

    fn bytes(&self) -> usize {
        let all = lock(&self.shared.kept);
        let models = all.values().filter_map(|kept| kept.model.as_deref());
        models.map(|model| model.history.bytes()).sum()
    }
}

impl Shared {
    /// The work on `whose` went wrong, of the days of `key`. Said once until it works again,
    /// and told to whoever heard "building".
    fn went_wrong(&self, whose: &Spender, key: &Key, what: &str) {
        let mut all = lock(&self.kept);
        let Some(kept) = all.get_mut(whose) else {
            return;
        };
        kept.failed = Some(key.clone());
        if kept.sent.as_ref() == Some(key) {
            kept.sent = None;
        }
        let say = !std::mem::replace(&mut kept.said_failed, true);
        let tell = std::mem::take(&mut kept.promised);
        drop(all);
        if say {
            (self.say)(what);
        }
        if tell {
            (self.told)();
        }
    }
}

/// What `history` says of today as `asked` has it, at `now`.
fn say(history: &DayHistory, asked: &SpendAsk, zone: &Zone, now: UtcMs) -> SpendOutlook {
    #[allow(clippy::cast_precision_loss)] // dollars, and minutes of a day
    let today = {
        let dollars = asked.quarters.map(|nano| nano.0 as f64 / 1e9);
        SpentDay::of(asked.today, &dollars, asked.unpriced > 0)
    };
    // By the clock on the wall, as the days before are kept: on the two days a year that the
    // clocks change, an hour from what has passed.
    #[allow(clippy::cast_precision_loss)]
    let share = (zone.minute_of_day(now) as f64 + now.0.rem_euclid(60_000) as f64 / 60_000.0)
        / (24.0 * 60.0);
    let said = history.forecast(&today, share);
    match said.said {
        Ok(at) => SpendOutlook::Said(AtMidnight {
            usd: at.usd,
            range: at.range,
            rule: word(at.by),
        }),
        Err(why) => SpendOutlook::Unsaid(match why {
            Silent::Unpriced => SpendUnsaid::Unpriced,
            Silent::Early => SpendUnsaid::Early,
            Silent::FirstDays => SpendUnsaid::FirstDays,
            Silent::NoBetterThanPace => SpendUnsaid::NoBetterThanPace,
        }),
    }
}

/// `past, same kind of day` as `past-same-kind-of-day`.
fn word(rule: DayRule) -> String {
    let parts = rule.name().split(|c: char| !c.is_ascii_alphanumeric());
    let parts: Vec<String> = parts
        .filter(|part| !part.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    parts.join("-")
}

/// Works out what is queued, one after the other, until nobody can queue any more.
fn work_out(shared: &Shared, jobs: &Receiver<Job>) {
    let watch = Stopwatch::start();
    let mut waiting: BTreeMap<Spender, Job> = BTreeMap::new();
    // When each may be worked out again.
    let mut rested: BTreeMap<Spender, Duration> = BTreeMap::new();
    loop {
        while let Ok(job) = jobs.try_recv() {
            waiting.insert(job.whose.clone(), job);
        }
        let now = watch.time();
        rested.retain(|_, from| *from > now);
        let may = |whose: &Spender| rested.get(whose).is_none_or(|from| *from <= now);
        let Some(whose) = waiting.keys().find(|whose| may(whose)).cloned() else {
            let soonest = waiting.keys().filter_map(|whose| rested.get(whose)).min();
            let came = match soonest {
                Some(soonest) => jobs.recv_timeout(soonest.saturating_sub(now)),
                None => jobs.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            match came {
                Ok(job) => {
                    waiting.insert(job.whose.clone(), job);
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            continue;
        };
        let Some(job) = waiting.remove(&whose) else {
            continue;
        };
        let took = Stopwatch::start();
        if work_on(shared, &job) {
            rested.insert(whose, watch.time() + took.time() * shared.resting);
        }
    }
}

/// Does what `job` asks for, unless it is done already. Whether there was anything to do.
fn work_on(shared: &Shared, job: &Job) -> bool {
    let is_done = {
        let all = lock(&shared.kept);
        let kept = all.get(&job.whose);
        kept.and_then(|it| it.model.as_ref())
            .is_some_and(|model| model.key == job.key)
    };
    if is_done {
        if let Some(kept) = lock(&shared.kept).get_mut(&job.whose)
            && kept.sent.as_ref() == Some(&job.key)
        {
            kept.sent = None;
        }
        return false;
    }
    let until = job.key.zone.slots_of(job.key.today).from;
    let worked = caught(Catching::Work, || {
        crate::reports::trial_panic("spend forecast");
        let days = spent_days_of(&*shared.read, &job.key.zone, until, &job.whose)?;
        Ok(DayHistory::of(&days))
    });
    let what = match worked {
        Ok(Ok(history)) => {
            let mut all = lock(&shared.kept);
            let kept = all.entry(job.whose.clone()).or_default();
            kept.model = Some(Arc::new(Model {
                key: job.key.clone(),
                history,
            }));
            kept.failed = None;
            kept.said_failed = false;
            if kept.sent.as_ref() == Some(&job.key) {
                kept.sent = None;
            }
            let tell = std::mem::take(&mut kept.promised);
            drop(all);
            if tell {
                (shared.told)();
            }
            return true;
        }
        Ok(Err::<_, pacer_ports::StoreError>(_)) => NOT_READ,
        Err(_) => WENT_WRONG,
    };
    shared.went_wrong(&job.whose, &job.key, what);
    true
}

#[cfg(test)]
mod tests;
