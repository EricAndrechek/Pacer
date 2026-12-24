//! The forecasts of `/v1/limits/forecast`: `pacer-forecast`, kept for each kind of limit.
//!
//! What a forecast goes by, a [`History`], is worked out once from all of history, which takes
//! a fifth of a second for a few months of six accounts and can take fifteen at two years. So
//! that is done on a thread of its own, started the first time somebody asks, and never while
//! anyone waits: until it is there, the limits of that kind are "building".
//!
//! What it says depends on the readings and on the time asked, and never on when anybody asked
//! before: it is what one worked out at that moment from all the readings there are would say.
//! A reading can be stored up to an hour after it was heard, and what it says of a moment
//! changes what was known then. So the history kept is walked only as far as the hour before
//! the store was last read, past which nothing can come late any more: a reading heard before
//! that and stored after is told of ([`Forecasts::heard`]), and has all of it worked out anew.
//! An ask answers from the history kept where no window ended since, as what an answer goes
//! by changes only as windows end, and else from a copy of it taken on to the time asked, which
//! the asks after take on further. Further than an ask walks, the thread takes it on, and
//! meanwhile the ask hears what was said before.
//!
//! When the readings change, the thread reads what was heard since that hour, and takes the
//! series and the history on with it where they hold. All of history is read again only where
//! a reading came later than that, or nobody can tell. Meanwhile it answers from what it had,
//! where that still holds, and "building" where it does not.
//!
//! All of it is read a page at a time ([`Views::limit_page`](pacer_ports::Views::limit_page)),
//! what is new as well, and the history taken on with each page and the windows it walked past
//! forgotten before the next is read: what it holds while it does is a page, however long the
//! history or the time since it last read. That is the same, to the bit, as with all of it read
//! at once.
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
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::{AtomicUsize, Ordering as Atomic};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use pacer_domain::{
    AccountId, LIMIT_BUCKET_MS, LimitId, LimitReading, Slot, SlotSpan, UtcMs, Zone, same_cycle,
};
use pacer_forecast::{
    Besides, Family, Forecast, Foreign, History, KEPT, Rule, Series, Spend, Spent, Withheld,
};
use pacer_platform_native::process::{Stopwatch, make_way_on_this_thread};
use pacer_ports::{
    Ask, AtReset, Bucket, Clock, Compared, Dim, Filter, Forecasts, Holder, Kind, LiveAsk, LiveNow,
    Outlook, Readings, Revision, RuleSaid, StoreError, StoreResult, Unsaid, UsageQuery, UsageRow,
    Views,
};

use crate::live::Live;
use crate::spend_forecast;
use crate::turns;

/// A page of the readings of one limit, from all sources, heard in that stretch of time: about
/// so many, as [`pacer_ports::Views::limit_page`] has them.
pub type Page = Box<dyn Fn(&LimitId, Range<UtcMs>, usize) -> StoreResult<Readings> + Send + Sync>;

/// What each of these accounts spent ([`spend`]).
pub type Spending = Box<dyn Fn(&[Option<AccountId>]) -> StoreResult<Spend> + Send + Sync>;

/// What each of `accounts` spent, by quarter hour and model family: what the forecasts go by
/// besides the readings. Nothing of an account that is not known. A quarter hour with a request
/// that has no price has no amount, as nothing is known of what it cost; nor has one with usage
/// that said no number of requests, as a total that does not say how many it was has no price
/// either. Never `<synthetic>`, which is not a model (correctness rule 2).
pub fn spend(views: &dyn Views, accounts: &[Option<AccountId>]) -> StoreResult<Spend> {
    let known: BTreeSet<AccountId> = accounts.iter().flatten().cloned().collect();
    if known.is_empty() {
        return Ok(Spend::NONE);
    }
    let asked = UsageQuery {
        filter: Filter {
            accounts: Some(known.clone()),
            ..Filter::default()
        },
        by: vec![Dim::Account, Dim::Model],
        ..UsageQuery::default()
    };
    let mut by: BTreeMap<String, BTreeMap<_, Option<f64>>> = BTreeMap::new();
    let mut take = |row: UsageRow| {
        let (Bucket::Slot(slot), [Some(account), model]) = (row.bucket, row.by.as_slice()) else {
            return;
        };
        if model.as_deref() == Some(SYNTHETIC) {
            return;
        }
        let usage = &row.usage;
        // Nothing was used: what is left of a total that was taken away again.
        if usage.requests == 0 && usage.tokens.all() == 0 {
            return;
        }
        let family = model.as_deref().map_or(Family::Other, Family::of);
        let priced = usage.requests > 0 && usage.unpriced == 0;
        let dollars = priced.then(|| usage.cost.all().0 as f64 / 1e9);
        // No copy of the account's name for a row of one that is there already.
        if !by.contains_key(account) {
            by.insert(account.clone(), BTreeMap::new());
        }
        let Some(spent) = by.get_mut(account) else {
            return;
        };
        let sum = spent.entry((slot, family)).or_insert(Some(0.0));
        *sum = sum.zip(dollars).map(|(sum, more)| sum + more);
    };
    // All of it, a page of days at a time: the rows of every quarter of an hour there ever
    // was, of each account and model, are tens of megabytes at once, and what is kept of them
    // is a few numbers each.
    let read = |query: &UsageQuery| Ok(views.usage(query)?.value);
    let ever = SlotSpan {
        from: Slot(i64::MIN),
        to: Slot(i64::MAX),
    };
    spend_forecast::paged(&read, &asked.zone, ever, &asked, &mut take)?;
    let spent = known.into_iter().map(|account| {
        let spent = by.remove(account.as_str()).unwrap_or_default();
        let spent = spent.into_iter().map(|((slot, family), dollars)| Spent {
            slot,
            family,
            dollars,
        });
        (account, spent.collect())
    });
    Ok(Spend::new(spent))
}

/// Not a model, and never counted as one.
const SYNTHETIC: &str = "<synthetic>";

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
pub(crate) fn caught<T>(doing: Catching, work: impl FnOnce() -> T) -> thread::Result<T> {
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

/// So far past where the thread left a history an ask takes a copy of it on itself: the hour
/// that the thread leaves alone, and half an hour more. That walks a millisecond or so (some 20
/// ms for each day), and copies what the history holds (a megabyte at most). Further is the
/// thread's, and the ask hears what was said before.
const ASK_WALKS_MS: i64 = LATE_MS + 30 * 60 * 1000;

/// All of a limit's history is read so many readings at a time, and let go of before the next
/// page, as the history is taken on with each: two years of a reading a minute are half a
/// gigabyte a holder, and a few gigabytes while they are read, which the allocator then keeps.
/// This is about a day and a half of a reading a minute, a block of a megabyte. Whatever the
/// page, a build takes as long; but where a page's block was large, the footprint kept what was
/// freed. Measured with `two_years_of_a_reading_a_minute`: at most 14 MB at 2,000 a page, 25 MB
/// at 8,000 (a block of 4.5 MB, room for 8,192 readings of 544 bytes), 390 MB at 11,000 (8.9 MB)
/// and 706 MB at 20,000.
const PAGE: usize = 2_000;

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
    /// The live estimates, where there are any.
    live: Option<Live>,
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
    page: Page,
    /// What was spent, which some rules go by: none where nothing is known of it.
    spending: Option<Spending>,
    clock: Arc<dyn Clock>,
    /// Called when somebody heard "building" of what is there now.
    told: Box<dyn Fn() + Send + Sync>,
    say: Box<dyn Fn(&str) + Send + Sync>,
    kinds: Mutex<BTreeMap<String, Kept>>,
    /// Of each kind that the thread read, the earliest that a reading stored since was heard.
    /// Apart from the rest, as whoever stores readings says it and must not wait: it is taken
    /// after `kinds`, and nothing is taken after it.
    late: Mutex<BTreeMap<String, i64>>,
    /// How often a history was worked out from the beginning.
    built: AtomicUsize,
    /// [`RESTING`], but in tests.
    resting: u32,
    /// [`PAGE`], but in tests.
    most: usize,
}

impl Shared {
    /// [`turns::RESTS`], but in tests that have no rest after work.
    fn rests(&self) -> u32 {
        if self.resting == 0 { 0 } else { turns::RESTS }
    }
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
    /// Taken on to the moment before `settled`, and never further: what it walked past is as
    /// it will stay. None where no holder has a series.
    history: Option<History>,
    /// What was heard before this was read; what was heard later is read again each time.
    settled: i64,
    /// The day, in `zone`, that what `history` goes by besides was read on: what was spent is
    /// asked for on the days before a moment's, so it is read again once a day.
    besides_of: i64,
    /// `history` taken on to the last ask that needed it, of these series: so that the asks
    /// that follow walk only what happened since.
    ahead: Option<History>,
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
        page: Page,
        clock: Arc<dyn Clock>,
        told: Box<dyn Fn() + Send + Sync>,
        say: Box<dyn Fn(&str) + Send + Sync>,
    ) -> Self {
        Self {
            shared: Arc::new(Shared {
                page,
                spending: None,
                clock,
                told,
                say,
                kinds: Mutex::default(),
                late: Mutex::default(),
                built: AtomicUsize::new(0),
                resting: RESTING,
                most: PAGE,
            }),
            work: Mutex::default(),
            live: None,
        }
    }

    /// Which answers the live estimates too.
    #[must_use]
    pub fn with_live(mut self, live: Live) -> Self {
        self.live = Some(live);
        self
    }

    /// Going by what was spent too, as `spending` says it.
    pub fn spending(mut self, spending: Spending) -> Self {
        if let Some(shared) = Arc::get_mut(&mut self.shared) {
            shared.spending = Some(spending);
        }
        self
    }

    /// With no rest after work, which tests of years would wait for.
    #[cfg(test)]
    fn restless(mut self) -> Self {
        if let Some(shared) = Arc::get_mut(&mut self.shared) {
            shared.resting = 0;
        }
        self
    }

    /// Reading all of history `most` readings of a limit at a time.
    #[cfg(test)]
    fn paged_by(mut self, most: usize) -> Self {
        if let Some(shared) = Arc::get_mut(&mut self.shared) {
            shared.most = most;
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
                // A reading came late since it was read, which only all of it read again takes
                // in: what it says is of readings that changed since.
                let late = self.shared.late_of(&kind.name) < model.settled;
                let changed = model.of != limits || model.holders != kind.accounts || late;
                if changed {
                    again = Some(false);
                }
                // Of another zone, what it goes by is worked out again from what it read.
                if model.zone != *zone {
                    again.get_or_insert(false);
                    (unknown(), true)
                } else if model.history.as_ref().is_some_and(|it| now < it.at()) {
                    // Before what it walked past: the clock was set back. An ask that took the
                    // time a little before the thread read is after it, and is answered.
                    again = Some(true);
                    (unknown(), true)
                } else {
                    match model.said_at(kind, asked, zone, now) {
                        Ok(found) => {
                            remember(&mut kept.said, kind, asked, &found);
                            (found, changed)
                        }
                        Err(Unwalked::Far) => {
                            again.get_or_insert(false);
                            (from_said(&kept.said, kind, asked), true)
                        }
                        Err(Unwalked::Other) => {
                            again = Some(true);
                            (unknown(), true)
                        }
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
        if let Some(live) = &self.live {
            live.late(read);
        }
    }

    fn kinds_now(&self, names: &[&str]) {
        let is_one = |name: &String| names.contains(&name.as_str());
        lock(&self.shared.kinds).retain(|name, _| is_one(name));
        lock(&self.shared.late).retain(|name, _| is_one(name));
        if let Some(live) = &self.live {
            live.kinds_now(names);
        }
    }

    fn live(&self, kind: &Kind, asked: &[LiveAsk], now: UtcMs) -> Vec<Option<LiveNow>> {
        let Some(live) = &self.live else {
            return vec![None; asked.len()];
        };
        let answer = || live.live(kind, asked, now);
        caught(Catching::Ask, answer).unwrap_or_else(|_| vec![None; asked.len()])
    }

    fn live_down(&self, kind: &Kind, asked: &[LiveAsk], now: UtcMs) -> Vec<bool> {
        let Some(live) = &self.live else {
            return vec![false; asked.len()];
        };
        let answer = || live.live_down(kind, asked, now);
        caught(Catching::Ask, answer).unwrap_or_else(|_| vec![false; asked.len()])
    }

    fn used(&self, made: UtcMs) {
        if let Some(live) = &self.live {
            live.late(made);
        }
    }

    fn said_again(&self, readings: &[LimitReading]) {
        if let Some(live) = &self.live {
            live.said_again(readings);
        }
    }

    fn bytes(&self) -> usize {
        let kinds = lock(&self.shared.kinds);
        let models = kinds.values().filter_map(|kept| kept.model.as_deref());
        let live = self.live.as_ref().map_or(0, Live::bytes);
        models.map(Model::bytes).sum::<usize>() + live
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

impl Shared {
    /// The earliest that a reading of `kind` stored since the thread last read it was heard.
    fn late_of(&self, kind: &str) -> i64 {
        lock(&self.late).get(kind).copied().unwrap_or(i64::MAX)
    }
}

/// Why an ask cannot say what a model goes by at the time asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unwalked {
    /// Further than an ask walks: the thread is to take it on.
    Far,
    /// It does not hold for its own series, which never is: it is to be worked out anew.
    Other,
}

impl Model {
    fn bytes(&self) -> usize {
        let series: usize = self.series.iter().flatten().map(Series::bytes).sum();
        let histories = self.history.iter().chain(&self.ahead);
        series + histories.map(History::bytes).sum::<usize>()
    }

    fn series(&self) -> Vec<&Series> {
        self.series.iter().flatten().collect()
    }

    /// What it says of each of `asked` at `now`, as one made then of what it read would say:
    /// none of an account that is new to the kind.
    fn said_at(
        &mut self,
        kind: &Kind,
        asked: &[Ask],
        zone: &Zone,
        now: UtcMs,
    ) -> Result<Vec<Option<Outlook>>, Unwalked> {
        let Self {
            holders,
            series: all,
            history,
            ahead,
            ..
        } = self;
        let series: Vec<&Series> = all.iter().flatten().collect();
        let history = match history {
            Some(history) => Some(as_of(history, ahead, &series, zone, now)?),
            None => None,
        };
        let of = |ask: &Ask| {
            let Some(holder) = kind.accounts.get(ask.holder) else {
                return Some(Outlook::Unsaid(Unsaid::NotRead));
            };
            let at = holders.iter().position(|it| it.account == holder.account)?;
            // Its place among the series.
            let place = all.get(at).and_then(Option::as_ref);
            let place = place.map(|_| all[..at].iter().flatten().count());
            let said = place.zip(history);
            let said =
                said.and_then(|(place, history)| history.forecast(&series, place, zone, now));
            Some(said.map_or(Outlook::Unsaid(Unsaid::NotRead), outlook))
        };
        Ok(asked.iter().map(of).collect())
    }

    /// Whether an ask at `now` can say what it goes by, without the thread.
    fn answers_at(&self, now: UtcMs) -> bool {
        self.history.as_ref().is_none_or(|history| {
            let series = self.series();
            history.holds(&series, now) || walks_to(history, now)
        })
    }
}

/// Whether an ask takes `history` on to `now` itself.
fn walks_to(history: &History, now: UtcMs) -> bool {
    (0..=ASK_WALKS_MS).contains(&(now.0 - history.at().0))
}

/// `history`, as taken on to `now` with `series`: itself where no window ended since, as an
/// answer then goes by the same, and else `ahead`, taken on to `now` from where it was, or from
/// a copy of `history` where it was later or is of none. Never `history` itself taken on: past
/// where it was walked, readings can still come late.
fn as_of<'a>(
    history: &'a History,
    ahead: &'a mut Option<History>,
    series: &[&Series],
    zone: &Zone,
    now: UtcMs,
) -> Result<&'a History, Unwalked> {
    if history.holds(series, now) {
        return Ok(history);
    }
    if !walks_to(history, now) {
        return Err(Unwalked::Far);
    }
    let goes_on = ahead
        .as_mut()
        .is_some_and(|taken| taken.at() <= now && taken.update(series, zone, now));
    if !goes_on {
        let mut taken = history.clone();
        if !taken.update(series, zone, now) {
            *ahead = None;
            return Err(Unwalked::Other);
        }
        *ahead = Some(taken);
    }
    ahead.as_ref().ok_or(Unwalked::Other)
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

/// Never under the level now, nor what any rule says.
fn at_least(mut said: AtReset, level: f64) -> AtReset {
    let raised =
        |range: Option<(f64, f64)>| range.map(|(low, high)| (low.max(level), high.max(level)));
    for rule in &mut said.compared.rules {
        rule.percent = rule.percent.max(level);
        rule.range = raised(rule.range);
    }
    AtReset {
        percent: said.percent.max(level),
        range: raised(said.range),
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
        withheld: said.withheld.map(|why| match why {
            Withheld::NoBetterThanPace => Unsaid::NoBetterThanPace,
            Withheld::Unsure => Unsaid::Unsure,
        }),
        may_hit: said.may_hit,
        hits_at: said.hits_at,
        compared: compared(&said),
    })
}

/// Every rule that has anything to say now, and its record at this share of the window: the
/// kept one's are those of the forecast, as a day one is never said.
fn compared(said: &Forecast) -> Compared {
    let (answer, score) = (&said.answer, &said.answer.score);
    let rules = Rule::ALL.into_iter().filter(|rule| answer.had(*rule));
    let rules = rules.map(|rule| RuleSaid {
        rule: word(rule.name()),
        percent: answer.of(rule),
        range: answer.range(rule),
        typical_miss: score.typical_miss(rule),
        beats_pace: score.rule_beats_pace(rule),
        kept: rule == KEPT,
    });
    Compared {
        own_windows: answer.own_windows,
        other_windows: answer.other_windows,
        rules: rules.collect(),
    }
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
    make_way_on_this_thread();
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
        // In its turn with the live estimates and the forecast of the spend, and never with
        // them: each reads all of history, and together they took whole cores.
        let before = turns::worked();
        let worked = turns::working(shared.rests(), || work_on(shared, &job));
        if worked {
            let took = turns::worked().saturating_sub(before);
            rested.insert(name, watch.time() + took * shared.resting);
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
            && shared.late_of(name) >= model.settled
            && model.answers_at(now)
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
    // Of the same holders in the same zone, where nothing came in late, only what was heard
    // since it settled is read.
    if let Some(was) = model.as_deref().filter(|it| {
        !job.again && late >= it.settled && it.holders == job.kind.accounts && it.zone == job.zone
    }) {
        match taken_on(shared, job, was, now) {
            Ok(Some(taken)) => return Ok(Box::new(taken)),
            Ok(None) => {}
            Err(_) => return Err(model),
        }
    }
    // All of it, a page at a time. What was kept is not taken on: what it walked past may be
    // otherwise now, or nobody can tell. What was handed in is of accounts, and goes on.
    let settled = settled_at(now);
    let foreign = model
        .as_deref()
        .and_then(|it| it.history.as_ref())
        .map(|history| history.foreign().clone())
        .unwrap_or_default();
    let Ok(whole) = paged(shared, job, settled, &foreign) else {
        return Err(model);
    };
    if whole.history.is_some() {
        shared.built.fetch_add(1, Atomic::Relaxed);
    }
    Ok(Box::new(Model {
        holders: job.kind.accounts.clone(),
        of: job.of,
        zone: job.zone.clone(),
        series: whole.series,
        history: whole.history,
        settled,
        besides_of: job.zone.day_of(now).0,
        ahead: None,
    }))
}

/// What all of a kind's history read again gives.
struct Whole {
    /// As [`Model::series`]: forgotten up to the moment before `settled`.
    series: Vec<Option<Series>>,
    /// As [`Model::history`].
    history: Option<History>,
}

/// Where reading one holder's history got.
struct Holding {
    /// Of all it read so far: none until something can be placed in a window.
    series: Option<Series>,
    /// Where its next page begins, if anything is left.
    next: Option<i64>,
}

/// Of the series heard last, how long its windows are: what a history is of.
fn heard_last(holding: &[Holding]) -> Option<i64> {
    let series = holding.iter().filter_map(|it| it.series.as_ref());
    let last = series.max_by_key(|one| one.last_heard());
    last.map(Series::length_ms)
}

/// Reads all of `job`'s kind again, a page of each limit at a time, with which a history made
/// anew is taken on before the next is read, and the windows it walked past forgotten: what is
/// held at once is a page of readings and what the series and the history keep, however long
/// the history. As if all of it had been read at once: the series are as made of all of it, and
/// the history as one made of them to the moment before `settled`, to the bit.
///
/// Only once every holder was read until it has a series, or has nothing more, is it known
/// which series there are: so each is read that far first, and may be ahead of the others. And
/// only at the end is it known how long the windows of the series heard last are, which the
/// history is of: where that was not as at first, it is all read again. That is seldom.
fn paged(shared: &Shared, job: &Job, settled: i64, foreign: &Arc<Foreign>) -> StoreResult<Whole> {
    let mut length = None;
    // Three times at most: what is stored meanwhile could have it read again and again.
    for _ in 0..3 {
        let mut holding = Vec::with_capacity(job.kind.accounts.len());
        for holder in &job.kind.accounts {
            let mut one = Holding {
                series: None,
                next: Some(i64::MIN),
            };
            while let (None, Some(from)) = (&one.series, one.next) {
                read_on(shared, holder, &mut one, from, settled)?;
            }
            holding.push(one);
        }
        // The longest time, and nobody waits for it.
        let Some(of) = length.or_else(|| heard_last(&holding)) else {
            // Nothing can be placed in a window.
            return Ok(Whole {
                series: holding.into_iter().map(|it| it.series).collect(),
                history: None,
            });
        };
        // Walked from the beginning as what it is of is read.
        let refs: Vec<&Series> = holding.iter().filter_map(|it| it.series.as_ref()).collect();
        let had = holding.iter().map(|it| it.series.is_some());
        let accounts = accounts_of(job, had);
        let besides = Besides {
            spend: spent(shared, &accounts)?,
            accounts,
            foreign: foreign.clone(),
        };
        let made = History::new_with(&refs, of, &job.zone, UtcMs(i64::MIN), &besides);
        drop(refs);
        let Some(history) = walk_on(shared, job, &mut holding, made, settled)? else {
            // What was read does not go together: something was stored meanwhile.
            continue;
        };
        if heard_last(&holding) != Some(of) {
            length = heard_last(&holding);
            continue;
        }
        return Ok(Whole {
            series: holding.into_iter().map(|it| it.series).collect(),
            history: Some(history),
        });
    }
    Err(StoreError::Failed {
        what: "reading the limits for a forecast",
        code: None,
    })
}

/// Reads on the holders that are furthest behind and takes `history` on to where every one of
/// them was read, until all is: then to the moment before `settled`, and no further, as what
/// was heard from then on can still come late. What it walked past is forgotten as it goes.
/// None where `history` does not hold for what was read.
fn walk_on(
    shared: &Shared,
    job: &Job,
    holding: &mut [Holding],
    mut history: History,
    settled: i64,
) -> StoreResult<Option<History>> {
    let last = settled.saturating_sub(1);
    loop {
        // Everything heard before this was read, of every holder.
        let read_to = holding.iter().filter_map(|it| it.next).min();
        let to = read_to.map_or(last, |next| next.saturating_sub(1).min(last));
        let refs: Vec<&Series> = holding.iter().filter_map(|it| it.series.as_ref()).collect();
        if !history.update(&refs, &job.zone, UtcMs(to)) {
            return Ok(None);
        }
        drop(refs);
        for series in holding.iter_mut().filter_map(|it| it.series.as_mut()) {
            series.forget(UtcMs(to));
        }
        let Some(from) = read_to else {
            return Ok(Some(history));
        };
        for (holder, one) in job.kind.accounts.iter().zip(holding.iter_mut()) {
            if one.next == Some(from) && !read_on(shared, holder, one, from, settled)? {
                return Ok(None);
            }
        }
    }
}

/// Reads the next page of `holder` from `from` on into `one`. False where its series would not
/// take it, which never is.
fn read_on(
    shared: &Shared,
    holder: &Holder,
    one: &mut Holding,
    from: i64,
    settled: i64,
) -> StoreResult<bool> {
    let (pages, next) = page_of(shared, holder, from)?;
    one.next = next;
    let readings = pages.iter().flatten();
    Ok(match one.series.as_mut() {
        Some(series) => series.again(UtcMs(from), readings),
        // What was heard from `settled` on is read again later, and the history is taken on
        // to the moment before: so much is kept. Before what can be placed nothing is read of
        // a series, so it began with what was read now.
        None => {
            let keeping = next.unwrap_or(i64::MAX).min(settled.saturating_sub(1));
            one.series = Series::of_keeping(readings, UtcMs(keeping));
            true
        }
    })
}

/// The page of what `holder` read from `from` on: of each of its limits a page, all of them up
/// to where the first that stops short stops, so that none is read further than another. Where
/// the next page begins, if anything is left.
///
/// Each limit's page is a block of its own, and not one of them all: a block past the size at
/// which the allocator keeps what was freed (see [`PAGE`]) would be one again.
fn page_of(
    shared: &Shared,
    holder: &Holder,
    from: i64,
) -> StoreResult<(Vec<Vec<LimitReading>>, Option<i64>)> {
    let mut pages: Vec<Vec<LimitReading>> = Vec::with_capacity(holder.limits.len());
    let (mut until, mut more) = (i64::MAX, false);
    for limit in &holder.limits {
        turns::breathe();
        let page = (shared.page)(limit, UtcMs(from)..UtcMs(until), shared.most)?;
        if let Some(next) = page.more_from {
            // A minute that is all on the page.
            let next = next.0.div_euclid(LIMIT_BUCKET_MS) * LIMIT_BUCKET_MS;
            if next <= from {
                return Err(StoreError::Failed {
                    what: "reading the limits a page at a time",
                    code: None,
                });
            }
            if next < until {
                until = next;
                for page in &mut pages {
                    page.retain(|it| it.at.0 < until);
                }
            }
            more = true;
        }
        pages.push(page.readings);
    }
    Ok((pages, more.then_some(until)))
}

/// `model` taken on with what was heard since it settled, read a page at a time as all of it
/// is, and the history to the moment before an hour ago: as one made of all of it then. None
/// where that does not do, as a holder has a series now that had none, a window the history
/// walked past is another now, or the windows heard last are of another length now: then all of
/// it is read again.
fn taken_on(shared: &Shared, job: &Job, model: &Model, now: UtcMs) -> StoreResult<Option<Model>> {
    // A clock set back a little leaves it where it was.
    let settled = settled_at(now).max(model.settled);
    let mut holding: Vec<Holding> = model
        .series
        .iter()
        .map(|series| Holding {
            series: series.clone(),
            next: Some(model.settled),
        })
        .collect();
    let today = job.zone.day_of(now).0;
    let history = match model.history.clone() {
        Some(mut history) => {
            // Of the same accounts, and with what was handed in as it was.
            if model.besides_of != today {
                let have = model.series.iter().map(Option::is_some);
                history.spent(&spent(shared, &accounts_of(job, have))?, &job.zone);
            }
            let Some(history) = walk_on(shared, job, &mut holding, history, settled)? else {
                return Ok(None);
            };
            if heard_last(&holding) != Some(history.length_ms()) {
                return Ok(None);
            }
            Some(history)
        }
        // Nothing could be placed in a window: once something can, all of it is read again.
        None => {
            for (holder, one) in job.kind.accounts.iter().zip(holding.iter_mut()) {
                while let (None, Some(from)) = (&one.series, one.next) {
                    read_on(shared, holder, one, from, settled)?;
                }
                if one.series.is_some() {
                    return Ok(None);
                }
            }
            None
        }
    };
    Ok(Some(Model {
        holders: model.holders.clone(),
        of: job.of,
        zone: model.zone.clone(),
        series: holding.into_iter().map(|it| it.series).collect(),
        history,
        settled,
        besides_of: today,
        ahead: None,
    }))
}

/// The accounts of the holders of `job`'s kind that `have` a series, in their order: whose the
/// series of a history are.
fn accounts_of(job: &Job, have: impl Iterator<Item = bool>) -> Vec<Option<AccountId>> {
    job.kind
        .accounts
        .iter()
        .zip(have)
        .filter(|(_, has)| *has)
        .map(|(holder, _)| holder.account.clone())
        .collect()
}

/// What `accounts` spent, which a history goes by besides the readings: nothing where nothing
/// says.
fn spent(shared: &Shared, accounts: &[Option<AccountId>]) -> StoreResult<Spend> {
    match &shared.spending {
        Some(spending) => spending(accounts),
        None => Ok(Spend::NONE),
    }
}

/// An hour ago, from the beginning of its minute: of one minute, the store keeps the last copy
/// of a reading, and the earlier one goes, so a minute is read again whole or not at all
/// (`settle_limits`).
fn settled_at(now: UtcMs) -> i64 {
    let hour_ago = now.0.saturating_sub(LATE_MS);
    hour_ago.div_euclid(LIMIT_BUCKET_MS) * LIMIT_BUCKET_MS
}

#[cfg(test)]
mod tests;
