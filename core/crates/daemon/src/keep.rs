//! What answers have in common and is slow to work out, kept until it changes. The
//! whole history is behind some of it, and a stream is told after every few lines.

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use pacer_domain::{
    AccountLink, Day, LimitId, LimitReading, NanoUsd, ProjectId, Slot, Usage, UtcMs, Zone,
};
use pacer_engine::limits::{LimitNow, limits_now_of};
use pacer_engine::{
    KnownAccounts, KnownProjects, News, SessionNow, SessionUsed, sessions_now, sessions_used,
};
use pacer_ports::{DaysFrom, Forecasts, Revision, SpendForecasts, Store, StoreResult, Topic};

use crate::answers::{Filled, Past, Watched, forget_since};

/// The limits as they are now, and the newest reading of every limit they were read from.
type LimitsRead = (Arc<Vec<LimitNow>>, Arc<Vec<LimitReading>>);

/// What was used before today.
#[derive(Debug, Clone)]
pub struct Before {
    /// When today began: not the date, as a computer can change its time zone.
    pub midnight: Slot,
    /// By the account, and what nobody is known for.
    pub by: BTreeMap<Option<String>, UsedBefore>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct UsedBefore {
    pub in_week: NanoUsd,
    pub in_month: NanoUsd,
    pub ever: Usage,
    pub first: Day,
    pub last: Day,
}

/// What each day before today cost, by the hour that a clock on the wall showed.
#[derive(Debug, Clone)]
pub struct Hours {
    pub midnight: Slot,
    /// By the account, and what nobody is known for.
    pub by: BTreeMap<Option<String>, DaysByHour>,
}

/// Only those on which anything was used.
pub type DaysByHour = BTreeMap<Day, [NanoUsd; 24]>;

/// How full each limit was in every window of it that ended before `until`.
#[derive(Debug, Clone)]
pub struct Cycles {
    until: UtcMs,
    /// By the minute in which each ended.
    pub of: BTreeMap<LimitId, BTreeMap<UtcMs, f64>>,
}

impl Default for Cycles {
    fn default() -> Self {
        Self {
            until: UtcMs(i64::MIN),
            of: BTreeMap::new(),
        }
    }
}

impl Cycles {
    /// Those that ended at `end` or later can be others now.
    fn forget_since(&mut self, end: UtcMs) {
        if end < self.until {
            self.until = end;
            for windows in self.of.values_mut() {
                windows.split_off(&end);
            }
        }
    }
}

/// So long the limits are as they were, while nothing is heard of them. Each question needs
/// all of them, several come at once, and time alone changes little in a moment.
const AS_THEY_WERE_MS: i64 = 1000;

/// Several copies of one answer, the last being the true one, can be a while apart. And a
/// reading can wait for its session to say it.
pub const LATE_MS: i64 = 60 * 60 * 1000;

/// When today began, and yesterday: what is used is of one day or another by these.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Midnights {
    pub today: UtcMs,
    pub yesterday: UtcMs,
}

impl Midnights {
    pub fn of(zone: &Zone, now: UtcMs) -> Self {
        let today = zone.day_of(now);
        Self {
            today: zone.slots_of(today).from.start(),
            yesterday: zone.slots_of(Day(today.0 - 1)).from.start(),
        }
    }
}

/// Of this many times that something made part of [`Kept::watched`] wrong it is known what. An
/// answer is made in milliseconds, and these come only with a reading of before what an answer
/// heard for good, of an hour or more ago (from another computer, or one that a session said
/// late), and with readings that became another account's: a reading of the last hour makes
/// nothing wrong and is not counted ([`Kept::forget_watched`]).
const FORGOT_MOST: usize = 16;

/// Answers of [`sessions_now`] kept at once: those of a few stretches of time, for a few `most`.
const MOST_SESSIONS_KEPT: usize = 8;

#[derive(Default)]
pub struct Keep {
    kept: Mutex<Kept>,
    /// The daemon writes and has not told what yet ([`Keep::writes`]).
    writing: AtomicBool,
    /// Keeps what its forecasts go by itself, for as long as that holds. Where nobody gave one,
    /// nothing is forecast.
    forecasts: OnceLock<Box<dyn Forecasts>>,
    /// The same of today's spend.
    spend: OnceLock<Box<dyn SpendForecasts>>,
}

/// Held while the daemon writes, until it has told what it wrote: from [`Keep::writes`].
pub struct Writing<'a>(&'a AtomicBool);

impl Drop for Writing<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

#[derive(Default)]
struct Kept {
    /// The store that all of this is of.
    revision: Revision,
    /// Where the last news ended, or the store was when nobody had heard what changed it:
    /// where the next news begins, unless another process wrote in between.
    heard: Revision,
    /// Where the limits, or whose they are, last changed, as far as is known: else the
    /// revision this is of.
    limits_from: Revision,
    /// Where what was used before today, or whose it was, last changed, as far as is known:
    /// what a forecast of today's spend has to have read. And before yesterday: what it can
    /// keep of what it read.
    days_from: DaysFrom,
    /// The midnight that `days_from` is of, today's: at the next, what was before today is
    /// before yesterday.
    days_of: Option<UtcMs>,
    accounts: Option<Arc<KnownAccounts>>,
    projects: Option<Arc<KnownProjects>>,
    before: Option<Arc<Before>>,
    hours: Option<Arc<Hours>>,
    cycles: Arc<Cycles>,
    /// And when they were looked at.
    limits: Option<(UtcMs, LimitsRead)>,
    /// Only where somebody asked for the widgets' file.
    past: Option<Arc<Past>>,
    filled: Filled,
    /// What the readings of each window said so far of a fall in it.
    watched: Watched,
    /// How often something made part of that wrong, counted on across everything else here
    /// being dropped: what an answer that goes on from it took it at.
    forgot_times: u64,
    /// The last of those times, the oldest first: every reading since when, or all of it.
    /// What an answer took before the first of these is all wrong too.
    forgot: VecDeque<(u64, Option<UtcMs>)>,
    /// Up to when the answers that took `watched` heard readings for good, at the latest: an
    /// hour before the time of each ([`Keep::take_watched`]).
    settled_to: Option<UtcMs>,
    /// Every link to an account, which every limit is worked out with, once a second while
    /// somebody asks; and the revision they were read at. They hold until news of a link
    /// ([`Keep::hear`]), and nearly nothing that is stored is one.
    links: Option<(Revision, Arc<Vec<AccountLink>>)>,
    /// What [`sessions_now`] said: several answers ask after each write. Of this revision only.
    sessions: Vec<SessionsSince>,
    /// What [`sessions_used`] said, and since when. Of this revision only.
    used: Option<(UtcMs, Arc<Vec<SessionUsed>>)>,
}

struct SessionsSince {
    since: UtcMs,
    most: usize,
    found: Arc<Vec<SessionNow>>,
}

impl Kept {
    /// With nothing kept. What an answer took of [`Self::watched`] before is not left either.
    fn anew(&self) -> Self {
        let mut new = Self {
            forgot_times: self.forgot_times,
            ..Self::default()
        };
        new.forget_watched(None);
        new
    }

    /// What was heard of each window whose readings were heard up to after `since` is wrong:
    /// of every window where there is none. Also for the answers that took it before this and
    /// leave it after ([`Keep::leave_watched`]).
    fn forget_watched(&mut self, since: Option<UtcMs>) {
        // A reading of `settled_to` or after makes nothing wrong: every window was heard for
        // good up to then at the latest, or up to its start, where it began after that, and
        // then nothing of it was. Counted, the readings that sessions store every minute
        // turned the last times over within minutes, and an answer that took longer than a
        // few of them left nothing it heard.
        if let Some(since) = since
            && self.settled_to.is_none_or(|to| since >= to)
        {
            return;
        }
        match since {
            Some(since) => forget_since(&mut self.watched, since),
            None => self.watched.clear(),
        }
        self.forgot_times += 1;
        self.forgot.push_back((self.forgot_times, since));
        if self.forgot.len() > FORGOT_MOST {
            self.forgot.pop_front();
            if let Some((_, since)) = self.forgot.front_mut() {
                *since = None;
            }
        }
    }

    /// What of this the history says, and no write changes but as its news tells: all but what
    /// is of one revision only. The links say which one they are of.
    fn of_history(self) -> Self {
        Self {
            accounts: None,
            limits: None,
            sessions: Vec::new(),
            used: None,
            ..self
        }
    }

    /// Of the day that began at `midnights.today`. Nothing was heard of what was used since
    /// the last midnight but that it changed: before today it is all new. What was before
    /// today is before yesterday now.
    fn roll(&mut self, midnights: Midnights) {
        // Never back: an answer whose time was just before midnight can ask after the news
        // that rolled, and a clock can be set back a little.
        if self.days_of.is_some_and(|of| of >= midnights.today) {
            return;
        }
        let before_yesterday = match self.days_of == Some(midnights.yesterday) {
            true => self.days_from.before_today,
            // Days were missed, or the zone changed.
            false => self.revision,
        };
        self.days_from = DaysFrom {
            before_today: self.revision,
            before_yesterday,
        };
        self.days_of = Some(midnights.today);
    }
}

impl Keep {
    fn lock(&self) -> MutexGuard<'_, Kept> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Who forecasts, from now on. Said once, before anybody asks.
    pub fn forecast_with(&self, forecasts: Box<dyn Forecasts>) {
        let _ = self.forecasts.set(forecasts);
    }

    pub fn forecasts(&self) -> Option<&dyn Forecasts> {
        self.forecasts.get().map(AsRef::as_ref)
    }

    /// Who forecasts today's spend, from now on. Said once, before anybody asks.
    pub fn forecast_spend_with(&self, forecasts: Box<dyn SpendForecasts>) {
        let _ = self.spend.set(forecasts);
    }

    pub fn spend_forecasts(&self) -> Option<&dyn SpendForecasts> {
        self.spend.get().map(AsRef::as_ref)
    }

    /// The daemon writes, until what this returns is dropped, after it told what it wrote.
    /// Each batch is a commit of its own, so the store moves on before the news comes; asked
    /// meanwhile, that is no other process's write. Only one thread writes.
    pub fn writes(&self) -> Writing<'_> {
        self.writing.store(true, Ordering::Release);
        Writing(&self.writing)
    }

    /// Up to where an answer has everything for sure. Between a commit of the daemon's and its
    /// news the store is further on, and answers still are of the days before as they were.
    pub fn told(&self, store: &dyn Store) -> StoreResult<Revision> {
        Ok(self.current(store)?.heard)
    }

    /// The revisions at which what was used before today, and before yesterday, or whose it
    /// was, last changed, as far as anyone can tell: what a forecast of today's spend has to
    /// have read.
    pub fn days_from(&self, store: &dyn Store, midnights: Midnights) -> StoreResult<DaysFrom> {
        let mut kept = self.current(store)?;
        kept.roll(midnights);
        Ok(kept.days_from)
    }

    /// The revision at which the limits, or whose they are, last changed, as far as anyone can
    /// tell: what a forecast has to have read.
    pub fn limits_from(&self, store: &dyn Store) -> StoreResult<Revision> {
        Ok(self.current(store)?.limits_from)
    }

    /// Drops what `news` makes wrong, and everything when another process wrote too.
    /// Says whether one did.
    pub fn hear(&self, news: &News, midnights: Midnights) -> bool {
        let mut kept = self.lock();
        let others = kept.heard != news.from;
        if others {
            *kept = kept.anew();
        }
        kept.revision = news.to;
        kept.heard = news.to;
        kept.roll(midnights);
        let midnight = midnights.today;
        // A pass that took things in may have stored nothing (a statusline that only repeats a
        // level, transcript lines with no new fact), and every change to sessions moves the
        // revision: what was read at it holds.
        if others || news.from != news.to {
            kept.sessions.clear();
            kept.used = None;
        }
        // Every link that is stored, or moved by a clock that was ahead, is news of the
        // accounts. So the links read since the last news hold where this one ends, unless it
        // tells of a link; and those read where it ends, whatever it tells. Read again after
        // every write, all 33,336 links of a heavy store were read for the next widgets' file,
        // or whatever asked for the limits first: 233,000 steps, after each request.
        let linked = news.topics.contains(&Topic::Accounts);
        let hold = |of: Revision| of == news.to || (!linked && of < news.to);
        kept.links = kept.links.take().filter(|(of, _)| hold(*of));
        if let Some((of, _)) = &mut kept.links {
            *of = news.to;
        }
        // Or somebody gave one a name.
        let accounts = [Topic::Accounts, Topic::Limits, Topic::Settings];
        if others || accounts.iter().any(|topic| news.topics.contains(topic)) {
            kept.accounts = None;
            kept.limits = None;
        }
        // A name is no reading: no setting changes what a forecast reads.
        let readings = [Topic::Accounts, Topic::Limits];
        if others || readings.iter().any(|topic| news.topics.contains(topic)) {
            kept.limits_from = news.to;
        }
        let names = [Topic::Machines, Topic::Settings];
        if news.looked > 0 || names.iter().any(|topic| news.topics.contains(topic)) {
            kept.projects = None;
        }
        // A link tells whose something was, and the store says the earliest use and the
        // earliest reading that are another account's with it. Nearly every link moves none: a
        // session says its account when it starts, and it is its login's.
        let used = news.oldest.into_iter().chain(news.moved).min();
        // What came in the first hour of a day can still be a copy of a request of the day
        // before, which is then counted in the one it came in.
        if used.is_some_and(|at| at.0 < midnight.0 + LATE_MS) {
            kept.days_from.before_today = news.to;
            kept.before = None;
            kept.hours = None;
            kept.past = None;
        }
        if used.is_some_and(|at| at.0 < midnights.yesterday.0 + LATE_MS) {
            kept.days_from.before_yesterday = news.to;
        }
        // A session says now and then what it last heard of a window that is long over.
        if let Some(end) = news.ends {
            Arc::make_mut(&mut kept.cycles).forget_since(end.nearest_minute());
        }
        // And another computer what it read hours ago.
        if let Some(read) = news.read {
            kept.forget_watched(Some(read));
        }
        if others {
            kept.days_from = DaysFrom::all(news.to);
        }
        // Readings that are another account's now are of other limits, in any window.
        if news.reread.is_some() {
            kept.cycles = Arc::default();
            kept.forget_watched(None);
            kept.filled.clear();
        }
        // It was in another project.
        if kept.projects.is_none() {
            kept.past = None;
            kept.filled.clear();
        }
        drop(kept);
        // What another program wrote can be anything.
        let from = |one: Option<UtcMs>, other: Option<UtcMs>| match others {
            true => Some(UtcMs(i64::MIN)),
            false => one.into_iter().chain(other).min(),
        };
        if let Some(forecasts) = self.forecasts() {
            if let Some(read) = from(news.read, news.reread) {
                forecasts.heard(read);
            }
            if let Some(used) = from(news.oldest, news.moved) {
                forecasts.used(used);
            }
        }
        others
    }

    /// As far as anyone can tell, all of it is still right.
    fn current(&self, store: &dyn Store) -> StoreResult<MutexGuard<'_, Kept>> {
        let revision = store.revision()?;
        let mut kept = self.lock();
        if kept.revision != revision {
            // Where the daemon wrote that and has not told it yet, its news follows on from
            // what was heard and says what changed: until then what was known of the days
            // before stays, and a forecast of the same day answers from what it has. Taken for
            // another process's write, both revisions would move now, and again with the news.
            let own = self.writing.load(Ordering::Acquire);
            let (heard, days_from, days_of) = match own {
                true => (kept.heard, kept.days_from, kept.days_of),
                false => (revision, DaysFrom::all(revision), None),
            };
            // And so does all that was worked out from the days before, from the windows that
            // are over and of the projects: the same news says how far back it makes that wrong
            // (`hear`). Dropped here, the month of every answer and the widgets' 90 days were
            // read again for each answer that fell between a commit and its news.
            let worked_out = match own {
                true => std::mem::take(&mut *kept).of_history(),
                false => kept.anew(),
            };
            *kept = Kept {
                revision,
                heard,
                limits_from: revision,
                days_from,
                days_of,
                ..worked_out
            };
            // Another process wrote, and nobody heard what: the next news follows on from this
            // revision, and would not say so. It only notes how far back to read. Of what the
            // daemon wrote itself its news says how far back that is: told here that it could
            // be anything, a live estimate read all it has ever read again, for every answer
            // that fell between a commit and its news, and a command in every session asks.
            if let Some(forecasts) = self.forecasts().filter(|_| !own) {
                forecasts.heard(UtcMs(i64::MIN));
                forecasts.used(UtcMs(i64::MIN));
            }
        }
        Ok(kept)
    }

    pub fn accounts(&self, store: &dyn Store, now: UtcMs) -> StoreResult<Arc<KnownAccounts>> {
        let mut kept = self.current(store)?;
        if let Some(accounts) = &kept.accounts {
            return Ok(Arc::clone(accounts));
        }
        let links = Self::links_in(&mut kept, store)?;
        let accounts = Arc::new(KnownAccounts::read_with(store, &links, now)?);
        kept.accounts = Some(Arc::clone(&accounts));
        Ok(accounts)
    }

    /// All limits of everybody as they are now, or were within the second with nothing stored
    /// since. The alerts judge these too; the gate looks for itself.
    pub fn limits(&self, store: &dyn Store, now: UtcMs) -> StoreResult<Arc<Vec<LimitNow>>> {
        Ok(self.limits_and_newest(store, now)?.0)
    }

    /// The newest reading of every limit there ever was: as [`Keep::limits`] read them, or,
    /// where they are not kept any more, read again, and only that.
    pub fn newest(&self, store: &dyn Store, now: UtcMs) -> StoreResult<Arc<Vec<LimitReading>>> {
        let kept = self.current(store)?;
        if let Some((at, (_, newest))) = &kept.limits
            && (0..AS_THEY_WERE_MS).contains(&(now.0 - at.0))
        {
            return Ok(Arc::clone(newest));
        }
        drop(kept);
        Ok(Arc::new(store.latest_limits(None, now)?.value))
    }

    fn limits_and_newest(&self, store: &dyn Store, now: UtcMs) -> StoreResult<LimitsRead> {
        let mut kept = self.current(store)?;
        if let Some((at, (limits, newest))) = &kept.limits
            && (0..AS_THEY_WERE_MS).contains(&(now.0 - at.0))
        {
            return Ok((Arc::clone(limits), Arc::clone(newest)));
        }
        let links = Self::links_in(&mut kept, store)?;
        let newest = Arc::new(store.latest_limits(None, now)?.value);
        let limits = Arc::new(limits_now_of(store, &newest, &links, now)?);
        kept.limits = Some((now, (Arc::clone(&limits), Arc::clone(&newest))));
        Ok((limits, newest))
    }

    /// What [`pacer_ports::Views::account_links`] says, which only a link changes.
    pub fn links(&self, store: &dyn Store) -> StoreResult<Arc<Vec<AccountLink>>> {
        Self::links_in(&mut *self.current(store)?, store)
    }

    fn links_in(kept: &mut Kept, store: &dyn Store) -> StoreResult<Arc<Vec<AccountLink>>> {
        // Not those of before a commit of the daemon's that it has not told of yet: that may
        // have stored a link.
        if let Some((of, links)) = &kept.links
            && *of == kept.revision
        {
            return Ok(Arc::clone(links));
        }
        let read = store.account_links()?;
        let links = Arc::new(read.value);
        kept.links = Some((read.as_of, Arc::clone(&links)));
        Ok(links)
    }

    /// What [`sessions_now`] says, from what it said before at this revision where that can
    /// tell. It looks at whole quarters of an hour, and gives the sessions the last one first:
    /// of a later `since` in the same quarter and a smaller `most` the answer is the same, but
    /// for those used before `since` and those past `most`.
    pub fn sessions_now(
        &self,
        store: &dyn Store,
        since: UtcMs,
        most: usize,
    ) -> StoreResult<Vec<SessionNow>> {
        let mut kept = self.current(store)?;
        let is_of = |it: &&SessionsSince| {
            it.since.slot() == since.slot() && it.since <= since && it.most >= most
        };
        let found = match kept.sessions.iter().find(is_of) {
            Some(it) => Arc::clone(&it.found),
            None => {
                let found = Arc::new(sessions_now(store, since, most)?);
                if kept.sessions.len() >= MOST_SESSIONS_KEPT {
                    kept.sessions.remove(0);
                }
                kept.sessions.push(SessionsSince {
                    since,
                    most,
                    found: Arc::clone(&found),
                });
                found
            }
        };
        let found = found.iter().filter(|session| session.last >= since);
        Ok(found.take(most).cloned().collect())
    }

    /// What [`sessions_used`] says, from what it said at this revision of the same time or more.
    pub fn sessions_used(&self, store: &dyn Store, since: UtcMs) -> StoreResult<Vec<SessionUsed>> {
        let mut kept = self.current(store)?;
        let known = kept.used.as_ref().filter(|(from, _)| *from <= since);
        let found = match known {
            Some((_, found)) => Arc::clone(found),
            None => {
                let found = Arc::new(sessions_used(store, since)?);
                kept.used = Some((since, Arc::clone(&found)));
                found
            }
        };
        let found = found.iter().filter(|session| session.last >= since);
        Ok(found.cloned().collect())
    }

    /// The projects, with `id` among them if the store has it.
    pub fn projects(
        &self,
        store: &dyn Store,
        id: Option<&ProjectId>,
    ) -> StoreResult<Arc<KnownProjects>> {
        let mut kept = self.current(store)?;
        if let Some(projects) = &kept.projects
            && id.is_none_or(|id| projects.has(&projects.shown(id)))
        {
            return Ok(Arc::clone(projects));
        }
        let projects = Arc::new(KnownProjects::read(store)?);
        kept.projects = Some(Arc::clone(&projects));
        Ok(projects)
    }

    pub fn before(
        &self,
        store: &dyn Store,
        midnight: Slot,
        count: impl FnOnce() -> StoreResult<Before>,
    ) -> StoreResult<Arc<Before>> {
        let mut kept = self.current(store)?;
        if let Some(before) = kept.before.as_ref().filter(|it| it.midnight == midnight) {
            return Ok(Arc::clone(before));
        }
        let before = Arc::new(count()?);
        kept.before = Some(Arc::clone(&before));
        Ok(before)
    }

    pub fn hours(
        &self,
        store: &dyn Store,
        midnight: Slot,
        count: impl FnOnce() -> StoreResult<Hours>,
    ) -> StoreResult<Arc<Hours>> {
        let mut kept = self.current(store)?;
        if let Some(hours) = kept.hours.as_ref().filter(|it| it.midnight == midnight) {
            return Ok(Arc::clone(hours));
        }
        let hours = Arc::new(count()?);
        kept.hours = Some(Arc::clone(&hours));
        Ok(hours)
    }

    /// Every window that is over, and it can be that some of them ended after `now`, where the
    /// clock was set back. Only the first time it looks at every reading there is, and then at
    /// those of the windows that ended since.
    pub fn cycles(&self, store: &dyn Store, now: UtcMs) -> StoreResult<Arc<Cycles>> {
        let mut kept = self.current(store)?;
        let after_now = UtcMs(now.0 + 1);
        if kept.cycles.until < after_now {
            let ended = store.ended_limits(kept.cycles.until..after_now)?.value;
            let cycles = Arc::make_mut(&mut kept.cycles);
            for one in ended {
                let windows = cycles.of.entry(one.limit).or_default();
                windows.insert(one.ended, one.highest);
            }
            cycles.until = after_now;
        }
        Ok(Arc::clone(&kept.cycles))
    }

    pub fn past(
        &self,
        store: &dyn Store,
        midnight: Slot,
        read: impl FnOnce() -> StoreResult<Past>,
    ) -> StoreResult<Arc<Past>> {
        let mut kept = self.current(store)?;
        if let Some(past) = kept.past.as_ref().filter(|past| past.midnight == midnight) {
            return Ok(Arc::clone(past));
        }
        let past = Arc::new(read()?);
        kept.past = Some(Arc::clone(&past));
        Ok(past)
    }

    /// How the limits filled, to go on from, and the store that this is of. Whoever takes it
    /// leaves it here again, gone on with.
    pub fn take_filled(&self, store: &dyn Store) -> StoreResult<(Revision, Filled)> {
        let mut kept = self.current(store)?;
        Ok((kept.revision, std::mem::take(&mut kept.filled)))
    }

    /// Not if something was heard since, as that can have made it wrong.
    pub fn leave_filled(&self, of: Revision, filled: Filled) {
        let mut kept = self.lock();
        if kept.revision == of {
            kept.filled = filled;
        }
    }

    /// What was heard of falls in each window, to go on from, and what to leave it with
    /// ([`Self::leave_watched`]), for an answer of `now`, which hears readings for good up to an
    /// hour before it. A copy: an answer that is made meanwhile goes on from it too, where it
    /// found nothing and heard every window from its beginning.
    pub fn take_watched(&self, store: &dyn Store, now: UtcMs) -> StoreResult<(u64, Watched)> {
        let mut kept = self.current(store)?;
        let settled = UtcMs(now.0 - LATE_MS);
        kept.settled_to = kept.settled_to.max(Some(settled));
        Ok((kept.forgot_times, kept.watched.clone()))
    }

    /// What an answer heard, going on from what it took at `taken`: without what was made
    /// wrong since, as the news said (a reading of before what it had heard, or readings that
    /// became another account's). Not only where nothing was stored meanwhile: under use
    /// something nearly always is, and then the next answer heard every window of every limit
    /// from its beginning again.
    pub fn leave_watched(&self, taken: u64, mut watched: Watched) {
        let mut kept = self.lock();
        for (time, since) in &kept.forgot {
            match since {
                _ if *time <= taken => {}
                Some(since) => forget_since(&mut watched, *since),
                None => return,
            }
        }
        kept.watched = watched;
    }
}

#[cfg(test)]
mod tests;
