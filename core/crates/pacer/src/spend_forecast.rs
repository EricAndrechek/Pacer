//! The forecasts of `/v1/usage/forecast` and `/v1/usage/forecast/month`: `pacer-forecast`'s
//! [`DayHistory`] and [`MonthHistory`], kept for each one whose spend is asked about. Both are
//! made of the same days, read once, and both take one more day in at midnight.
//!
//! What it goes by, every earlier day and what each rule said at its moments, is read and worked
//! out on a thread of its own, which makes way for everything else, and nobody waits for it.
//! The first time that takes about 2.1 s for two years of an account (`what_a_night_costs`, on
//! a Mac, the engine and the store optimized). Until it is there the answer is "building", and
//! whoever heard that is told once it is, with a change of usage. Each ask after that takes a
//! millisecond: today so far, against what was worked out.
//!
//! What it says depends only on what the store holds and the time asked, never on when anybody
//! asked before. The days before yesterday are kept as they were worked out, and so is what
//! they and yesterday make. At midnight only yesterday is read and added: 4 ms for two years.
//! In the first hour of a day every request is news of yesterday, as a copy of one of its
//! requests can still come: yesterday is read again, 0.24 ms, and added again only if it
//! changed, 4 ms. Everything is read again only where the daemon heard that something before
//! yesterday changed, or whose it was (`Keep::days_from`): a transcript read late, a price
//! found, an account told apart. Meanwhile what was worked out for the same day is answered, as
//! the limits' forecasts do.
//!
//! What goes wrong in here, a panic too, touches nothing else: the thread is one of
//! [`FORECASTS`], and a panic is told of as a problem ([`crate::foresight::catching`]). A store
//! that could not be read is read again a minute later; what went wrong in working it out
//! makes that one "failed" until the days change. A same-day model answers meanwhile.

use std::collections::BTreeMap;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use pacer_domain::{Day, Slot, SlotSpan, UtcMs, Zone};
use pacer_forecast::{DayHistory, MonthHistory, MonthSilent, QUARTERS, Silent, SpentDay};
use pacer_platform_native::process::{Stopwatch, make_way_on_this_thread};
use pacer_ports::{
    AtMidnight, AtMonthEnd, Bucket, DaysFrom, Dim, Filter, Grain, MonthOutlook, Revision, SpendAsk,
    SpendForecasts, SpendOutlook, SpendUnsaid, Spender, StoreResult, UsageQuery, UsageRow,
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
    paged(read, zone, ever_until(until), &by_account, &mut |row| {
        take(&mut all, zone, row);
    })?;
    Ok(all)
}

fn ever_until(until: Slot) -> SlotSpan {
    SlotSpan {
        from: Slot(i64::MIN),
        to: until,
    }
}

/// Of `whose`, what every day of `span`, which begins at a midnight, cost.
fn spent_days_of(
    read: Read<'_>,
    zone: &Zone,
    span: SlotSpan,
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
    paged(read, zone, span, &asked, &mut |mut row| {
        if *whose == Spender::Nobody && row.by.pop().flatten().is_some() {
            return;
        }
        row.by.clear();
        take(&mut all, zone, row);
    })?;
    Ok(all.values().flat_map(as_spent).collect())
}

/// Every row of `asked`, by quarter of an hour, of the days of `span`: so many days of them at
/// a time.
fn paged(
    read: Read<'_>,
    zone: &Zone,
    span: SlotSpan,
    asked: &UsageQuery,
    take: &mut dyn FnMut(UsageRow),
) -> StoreResult<()> {
    let until = span.to;
    let whole = UsageQuery {
        span: Some(span),
        zone: zone.clone(),
        filter: asked.filter.clone(),
        ..UsageQuery::default()
    };
    let Some(first) = read(&whole)?.first().map(|row| row.first) else {
        return Ok(());
    };
    let mut day = zone.day_of(first);
    loop {
        let from = zone.slots_of(day).from.max(span.from);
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

/// The work on one spender of one day takes at most a tenth of the time: after each, it waits
/// nine times as long before the next of the same day. In the first hour after midnight every
/// request is news of the day before, as a copy of it can still come.
const RESTING: u32 = 9;

/// A store that could not be read is read again after so long, whatever changed.
const READ_AGAIN: Duration = Duration::from_secs(60);

const WENT_WRONG: &str = "The forecast of a day's spend went wrong: nothing is said of it until \
                          the days before change.";
const ASKED_WRONG: &str = "The forecast of a day's spend went wrong as it was asked: that is \
                           answered \"failed\".";
const NOT_READ: &str = "The forecast of a day's spend could not read the days before: they are \
                        read again in a minute.";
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
    /// Called when somebody heard "building" or "failed" of what is there now.
    told: Box<dyn Fn() + Send + Sync>,
    say: Box<dyn Fn(&str) + Send + Sync>,
    kept: Mutex<BTreeMap<Spender, Kept>>,
    /// [`RESTING`] and [`READ_AGAIN`], but in tests.
    resting: u32,
    read_again: Duration,
}

/// Of one spender, as far as anybody who asks needs it.
#[derive(Default)]
struct Kept {
    model: Option<Arc<Model>>,
    /// What the thread was last asked to work out, until it is done.
    sent: Option<Key>,
    /// Somebody heard "building", or "failed" of what is tried again, since it was last told.
    promised: bool,
    /// The work on it went wrong, of the days as they were then.
    failed: Option<Failed>,
    /// That was said, once until it works again.
    said_failed: bool,
    said_asked_wrong: bool,
}

struct Failed {
    key: Key,
    /// The store could not be read: the thread reads it again by itself.
    again: bool,
}

/// What is asked of: the days before `today` in `zone`, as the store had them at `days`.
#[derive(Debug, Clone, PartialEq)]
struct Key {
    today: Day,
    zone: Zone,
    days: DaysFrom,
}

impl Key {
    /// The days before today.
    fn now(&self) -> Of {
        Of {
            until: self.today,
            zone: self.zone.clone(),
            of: self.days.before_today,
        }
    }

    /// Those before yesterday.
    fn before(&self) -> Of {
        Of {
            until: Day(self.today.0 - 1),
            zone: self.zone.clone(),
            of: self.days.before_yesterday,
        }
    }
}

/// The days before `until` in `zone`, as the store had them at `of` or later.
#[derive(Debug, Clone, PartialEq)]
struct Of {
    until: Day,
    zone: Zone,
    of: Revision,
}

/// What some days say, of a day's spend and of a month's.
struct Made {
    of: Of,
    history: Arc<DayHistory>,
    month: Arc<MonthHistory>,
}

struct Model {
    /// The days before today: what is said of today.
    now: Made,
    /// Yesterday as `now` has it: nothing where nothing was spent.
    yesterday: Vec<SpentDay>,
    /// The days before yesterday, which the next one is made of with one more day: on news of
    /// yesterday only that day is read, and added only if it changed. At midnight `now` is
    /// that of the next.
    before: Made,
}

struct Job {
    whose: Spender,
    key: Key,
}

/// What became of a job.
enum Done {
    /// It was done already.
    Nothing,
    Worked,
    /// The store could not be read: it is to be tried again.
    Again,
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
                read_again: READ_AGAIN,
            }),
            work: Mutex::default(),
        }
    }

    /// With no rest after work, which tests would wait for, and the store read again soon.
    #[cfg(test)]
    fn restless(mut self) -> Self {
        if let Some(shared) = Arc::get_mut(&mut self.shared) {
            shared.resting = 0;
            shared.read_again = Duration::from_millis(20);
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

    /// What `said` says of the model of `asked`, and what is said while there is none, or it
    /// went wrong.
    fn answer<T>(
        &self,
        asked: &SpendAsk,
        days: DaysFrom,
        zone: &Zone,
        said: impl FnOnce(&Model) -> T,
        unsaid: impl Fn(SpendUnsaid) -> T,
    ) -> T {
        if asked.unpriced > 0 {
            return unsaid(SpendUnsaid::Unpriced);
        }
        crate::reports::trial_panic("spend outlook");
        let key = Key {
            today: asked.today,
            zone: zone.clone(),
            days,
        };
        let mut all = lock(&self.shared.kept);
        let kept = all.entry(asked.whose.clone()).or_default();
        // The days changed since: tried again.
        if kept.failed.as_ref().is_some_and(|it| it.key != key) {
            kept.failed = None;
        }
        let model = kept.model.clone();
        // Of the same day, it is answered while what changed is worked out, and also where that
        // went wrong: what was read late of the days before seldom changes what they say of
        // today.
        let said = model
            .as_deref()
            .filter(|model| model.now.of.until == key.today && model.now.of.zone == key.zone)
            .map(said);
        let is_current = model
            .as_ref()
            .is_some_and(|model| model.now.of == key.now());
        let again = kept.failed.as_ref().map(|it| it.again);
        let works = again.is_none() && (is_current || self.queue(kept, &asked.whose, &key));
        match (said, works, again) {
            (Some(said), _, _) => said,
            (None, true, _) => {
                kept.promised = true;
                unsaid(SpendUnsaid::Building)
            }
            // Told again once it works.
            (None, false, Some(true)) => {
                kept.promised = true;
                unsaid(SpendUnsaid::Failed)
            }
            (None, false, _) => unsaid(SpendUnsaid::Failed),
        }
    }
}

impl SpendForecasts for SpendSight {
    fn at_midnight(
        &self,
        asked: &SpendAsk,
        days: DaysFrom,
        zone: &Zone,
        now: UtcMs,
    ) -> SpendOutlook {
        let said = |model: &Model| say(&model.now.history, asked, zone, now);
        let answer = || self.answer(asked, days, zone, said, SpendOutlook::Unsaid);
        caught(Catching::Ask, answer).unwrap_or_else(|_| {
            // Of this ask: what was worked out stays, and answers the next.
            self.shared.asked_wrong(&asked.whose);
            SpendOutlook::Unsaid(SpendUnsaid::Failed)
        })
    }

    fn at_month_end(
        &self,
        asked: &SpendAsk,
        days: DaysFrom,
        zone: &Zone,
        now: UtcMs,
    ) -> MonthOutlook {
        let said = |model: &Model| say_month(&model.now.month, asked, zone, now);
        let answer = || self.answer(asked, days, zone, said, MonthOutlook::Unsaid);
        caught(Catching::Ask, answer).unwrap_or_else(|_| {
            self.shared.asked_wrong(&asked.whose);
            MonthOutlook::Unsaid(SpendUnsaid::Failed)
        })
    }

    fn bytes(&self) -> usize {
        let all = lock(&self.shared.kept);
        let models = all.values().filter_map(|kept| kept.model.as_deref());
        // Where both are the same, as when yesterday cost nothing, once.
        let bytes = |model: &Model| {
            let (now, before) = (&model.now, &model.before);
            let days = match Arc::ptr_eq(&now.history, &before.history) {
                true => now.history.bytes(),
                false => now.history.bytes() + before.history.bytes(),
            };
            days + now.month.bytes() + before.month.bytes()
        };
        models.map(bytes).sum()
    }
}

impl Shared {
    /// The work on `whose` went wrong, of the days of `key`: said once until it works again,
    /// and told to whoever heard "building". Where it is `again` to be tried, the next try
    /// tells them.
    fn went_wrong(&self, whose: &Spender, key: &Key, what: &str, again: bool) {
        let mut all = lock(&self.kept);
        let Some(kept) = all.get_mut(whose) else {
            return;
        };
        let was = kept.failed.replace(Failed {
            key: key.clone(),
            again,
        });
        if kept.sent.as_ref() == Some(key) {
            kept.sent = None;
        }
        let say = !std::mem::replace(&mut kept.said_failed, true);
        let tell = was.is_none() && std::mem::take(&mut kept.promised);
        drop(all);
        if say {
            (self.say)(what);
        }
        if tell {
            (self.told)();
        }
    }

    /// Answering of `whose` went wrong: said once until something is worked out again.
    fn asked_wrong(&self, whose: &Spender) {
        let mut all = lock(&self.kept);
        let kept = all.entry(whose.clone()).or_default();
        let say = !std::mem::replace(&mut kept.said_asked_wrong, true);
        drop(all);
        if say {
            (self.say)(ASKED_WRONG);
        }
    }
}

/// Today as `asked` has it, and the share of it gone at `now`.
fn today(asked: &SpendAsk, zone: &Zone, now: UtcMs) -> (SpentDay, f64) {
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
    (today, share)
}

/// What `history` says of today as `asked` has it, at `now`.
fn say(history: &DayHistory, asked: &SpendAsk, zone: &Zone, now: UtcMs) -> SpendOutlook {
    let (today, share) = today(asked, zone, now);
    let said = history.forecast(&today, share);
    match said.said {
        Ok(at) => SpendOutlook::Said(AtMidnight {
            usd: at.usd,
            range: at.range,
            rule: word(at.by.name()),
        }),
        Err(why) => SpendOutlook::Unsaid(match why {
            Silent::Unpriced => SpendUnsaid::Unpriced,
            Silent::Early => SpendUnsaid::Early,
            Silent::FirstDays => SpendUnsaid::FirstDays,
            Silent::NoBetterThanPace => SpendUnsaid::NoBetterThanPace,
        }),
    }
}

/// What `history` says of this month as `asked` has today, at `now`.
fn say_month(history: &MonthHistory, asked: &SpendAsk, zone: &Zone, now: UtcMs) -> MonthOutlook {
    let (today, share) = today(asked, zone, now);
    match history.forecast(&today, share).said {
        Ok(at) => MonthOutlook::Said(AtMonthEnd {
            usd: at.usd,
            range: at.range,
            rule: word(at.by.name()),
        }),
        Err(why) => MonthOutlook::Unsaid(match why {
            MonthSilent::Unpriced => SpendUnsaid::Unpriced,
            MonthSilent::FirstMonths => SpendUnsaid::FirstMonths,
            MonthSilent::NoBetterThanPace => SpendUnsaid::NoBetterThanPace,
        }),
    }
}

/// `past, same kind of day` as `past-same-kind-of-day`.
fn word(name: &str) -> String {
    let parts = name.split(|c: char| !c.is_ascii_alphanumeric());
    let parts: Vec<String> = parts
        .filter(|part| !part.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    parts.join("-")
}

/// Works out what is queued, one after the other, until nobody can queue any more.
fn work_out(shared: &Shared, jobs: &Receiver<Job>) {
    make_way_on_this_thread();
    let watch = Stopwatch::start();
    let mut waiting: BTreeMap<Spender, Job> = BTreeMap::new();
    // When each may be worked on again, of which day.
    let mut rested: BTreeMap<Spender, (Duration, Day)> = BTreeMap::new();
    loop {
        while let Ok(job) = jobs.try_recv() {
            waiting.insert(job.whose.clone(), job);
        }
        let now = watch.time();
        rested.retain(|_, (from, _)| *from > now);
        // A new day is not kept waiting by the work on the one before.
        let rests = |job: &Job| {
            let rest = rested.get(&job.whose);
            rest.filter(|(_, day)| *day == job.key.today)
                .map(|(from, _)| *from)
        };
        let next = waiting.values().find(|job| rests(job).is_none());
        let Some(whose) = next.map(|job| job.whose.clone()) else {
            let soonest = waiting.values().filter_map(rests).min();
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
        let done = work_on(shared, &job);
        let rest = took.time() * shared.resting;
        let rest = match done {
            Done::Nothing => continue,
            Done::Worked => rest,
            Done::Again => rest.max(shared.read_again),
        };
        rested.insert(whose.clone(), (watch.time() + rest, job.key.today));
        if matches!(done, Done::Again) {
            // Unless something else was asked of it meanwhile.
            waiting.entry(whose).or_insert(job);
        }
    }
}

/// Does what `job` asks for, unless it is done already.
fn work_on(shared: &Shared, job: &Job) -> Done {
    let start = {
        let mut all = lock(&shared.kept);
        let kept = all.get_mut(&job.whose);
        let model = kept.as_ref().and_then(|it| it.model.clone());
        if model.as_ref().is_some_and(|it| it.now.of == job.key.now()) {
            if let Some(kept) = kept
                && kept.sent.as_ref() == Some(&job.key)
            {
                kept.sent = None;
            }
            return Done::Nothing;
        }
        model.and_then(|model| Start::of(&model, &job.key.before()))
    };
    let worked = caught(Catching::Work, || {
        crate::reports::trial_panic("spend forecast");
        make(shared, job, start)
    });
    let model = match worked {
        Ok(Ok(model)) => model,
        Ok(Err::<_, pacer_ports::StoreError>(_)) => {
            shared.went_wrong(&job.whose, &job.key, NOT_READ, true);
            return Done::Again;
        }
        Err(_) => {
            shared.went_wrong(&job.whose, &job.key, WENT_WRONG, false);
            return Done::Worked;
        }
    };
    let mut all = lock(&shared.kept);
    let kept = all.entry(job.whose.clone()).or_default();
    kept.model = Some(Arc::new(model));
    kept.failed = None;
    kept.said_failed = false;
    kept.said_asked_wrong = false;
    if kept.sent.as_ref() == Some(&job.key) {
        kept.sent = None;
    }
    let tell = std::mem::take(&mut kept.promised);
    drop(all);
    if tell {
        (shared.told)();
    }
    Done::Worked
}

/// What a model can be made of with one more day, read again: the days before yesterday.
struct Start {
    before: Made,
    /// What they made with yesterday as it was, where that is known: of the day, and of the
    /// month.
    with: Option<(Vec<SpentDay>, Arc<DayHistory>, Arc<MonthHistory>)>,
}

impl Start {
    /// Of `model`, where it has the days before yesterday as `before` has them: on news of
    /// yesterday its own, at midnight those before what was today.
    fn of(model: &Model, before: &Of) -> Option<Self> {
        let reuse = |made: &Made| Made {
            of: made.of.clone(),
            history: Arc::clone(&made.history),
            month: Arc::clone(&made.month),
        };
        if model.before.of == *before {
            let now = &model.now;
            let with = (
                model.yesterday.clone(),
                Arc::clone(&now.history),
                Arc::clone(&now.month),
            );
            return Some(Self {
                before: reuse(&model.before),
                with: Some(with),
            });
        }
        (model.now.of == *before).then(|| Self {
            before: reuse(&model.now),
            with: None,
        })
    }
}

/// The days before `job.key.today`: of those before yesterday what `start` has where it has
/// them, else all of them read; and yesterday read, and added unless it is as it was.
fn make(shared: &Shared, job: &Job, start: Option<Start>) -> StoreResult<Model> {
    let zone = &job.key.zone;
    let (today, yesterday) = (job.key.today, Day(job.key.today.0 - 1));
    let Start { before, with } = match start {
        Some(start) => start,
        None => {
            let until = ever_until(zone.slots_of(yesterday).from);
            let days = spent_days_of(&*shared.read, zone, until, &job.whose)?;
            let before = Made {
                of: job.key.before(),
                history: Arc::new(DayHistory::of(&days)),
                month: Arc::new(MonthHistory::of(&days, yesterday)),
            };
            Start { before, with: None }
        }
    };
    let days = spent_days_of(&*shared.read, zone, zone.slots_of(yesterday), &job.whose)?;
    let (history, month) = match with {
        // In the first hour of a day each request is news of yesterday, and seldom changes it.
        Some((was, history, month)) if was == days => (history, month),
        _ => {
            let history = match days.is_empty() {
                true => Arc::clone(&before.history),
                false => {
                    let mut history = DayHistory::clone(&before.history);
                    for day in &days {
                        history.add(day);
                    }
                    Arc::new(history)
                }
            };
            let mut month = MonthHistory::clone(&before.month);
            for day in &days {
                month.add(day);
            }
            // A month counts a day on which nothing was spent: as nothing.
            month.fill_until(today);
            (history, Arc::new(month))
        }
    };
    Ok(Model {
        now: Made {
            of: job.key.now(),
            history,
            month,
        },
        yesterday: days,
        before,
    })
}

#[cfg(test)]
mod tests;
