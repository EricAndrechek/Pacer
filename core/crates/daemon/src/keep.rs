//! What answers have in common and is slow to work out, kept until it changes. The
//! whole history is behind some of it, and a stream is told after every few lines.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use pacer_domain::{Day, LimitId, NanoUsd, ProjectId, Slot, Usage, UtcMs};
use pacer_engine::limits::{LimitNow, limits_now};
use pacer_engine::{KnownAccounts, KnownProjects, News};
use pacer_ports::{Forecasts, Revision, Store, StoreResult, Topic};

use crate::answers::{Filled, Past, Watched, forget_since};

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

#[derive(Default)]
pub struct Keep {
    kept: Mutex<Kept>,
    /// Keeps what its forecasts go by itself, for as long as that holds. Where nobody gave one,
    /// nothing is forecast.
    forecasts: OnceLock<Box<dyn Forecasts>>,
}

#[derive(Default)]
struct Kept {
    /// The store that all of this is of.
    revision: Revision,
    /// Where the limits, or whose they are, last changed, as far as is known: else the
    /// revision this is of.
    limits_from: Revision,
    accounts: Option<Arc<KnownAccounts>>,
    projects: Option<Arc<KnownProjects>>,
    before: Option<Arc<Before>>,
    hours: Option<Arc<Hours>>,
    cycles: Arc<Cycles>,
    /// And when they were looked at.
    limits: Option<(UtcMs, Arc<Vec<LimitNow>>)>,
    /// Only where somebody asked for the widgets' file.
    past: Option<Arc<Past>>,
    filled: Filled,
    /// What the readings of each window said so far of a fall in it.
    watched: Watched,
    /// How many are writing on the thread that writes ([`Keep::writing`]): kept whatever else
    /// is dropped.
    writing: u32,
    /// Revisions that an answer found while the thread that writes was writing, before it told
    /// what it wrote: from which, to which. It is told whether it wrote them all.
    untold: Option<(Revision, Revision)>,
}

/// While it is held, the thread that writes is writing, and tells what it wrote before it lets
/// go ([`Keep::hear`]). A revision that an answer finds meanwhile is most likely its own, and
/// the forecasts are not told yet that anything may have changed: what it tells says. Where it
/// told nothing of it, another process wrote, and they are told once this is let go.
pub struct Writing<'a> {
    keep: &'a Keep,
}

impl Drop for Writing<'_> {
    fn drop(&mut self) {
        let mut kept = self.keep.lock();
        kept.writing = kept.writing.saturating_sub(1);
        let untold = if kept.writing == 0 {
            kept.untold.take()
        } else {
            None
        };
        drop(kept);
        if let (Some(_), Some(forecasts)) = (untold, self.keep.forecasts()) {
            forecasts.heard(UtcMs(i64::MIN));
        }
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

    /// The revision at which the limits, or whose they are, last changed, as far as anyone can
    /// tell: what a forecast has to have read.
    pub fn limits_from(&self, store: &dyn Store) -> StoreResult<Revision> {
        Ok(self.current(store)?.limits_from)
    }

    /// Held by the thread that writes from before it writes until it told of it.
    pub fn writing(&self) -> Writing<'_> {
        self.lock().writing += 1;
        Writing { keep: self }
    }

    /// Drops what `news` makes wrong, and everything when another process wrote too.
    /// Says whether one did. `midnight` is when today began.
    pub fn hear(&self, news: &News, midnight: UtcMs) -> bool {
        let mut kept = self.lock();
        // An answer found what came, and dropped what it made wrong: where that was this, no
        // other process wrote.
        let others = match kept.untold.take() {
            Some((from, to)) => news.from != from || news.to < to,
            None => kept.revision != news.from,
        };
        if others {
            *kept = Kept {
                writing: kept.writing,
                ..Kept::default()
            };
        }
        kept.revision = news.to;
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
        if news.oldest.is_some_and(|at| at.0 < midnight.0 + LATE_MS) {
            kept.before = None;
            kept.hours = None;
            kept.past = None;
        }
        // A session says now and then what it last heard of a window that is long over.
        if let Some(end) = news.ends {
            Arc::make_mut(&mut kept.cycles).forget_since(end.nearest_minute());
        }
        // And another computer what it read hours ago.
        if let Some(read) = news.read {
            forget_since(&mut kept.watched, read);
        }
        if news.topics.contains(&Topic::Accounts) {
            kept.before = None;
            kept.hours = None;
            kept.cycles = Arc::default();
            kept.watched.clear();
        }
        // Before today another account did it, or it was in another project.
        if kept.projects.is_none() || news.topics.contains(&Topic::Accounts) {
            kept.past = None;
            kept.filled.clear();
        }
        drop(kept);
        // Readings can find another account at any time of their history, and what another
        // program wrote can be anything.
        let anything = others || news.topics.contains(&Topic::Accounts);
        let read = news.read.filter(|_| !anything);
        if let Some(forecasts) = self.forecasts()
            && (anything || read.is_some())
        {
            forecasts.heard(read.unwrap_or(UtcMs(i64::MIN)));
        }
        others
    }

    /// As far as anyone can tell, all of it is still right.
    fn current(&self, store: &dyn Store) -> StoreResult<MutexGuard<'_, Kept>> {
        let revision = store.revision()?;
        let mut kept = self.lock();
        if kept.revision != revision {
            let (from, writing) = (kept.revision, kept.writing);
            let untold = kept.untold.map_or(from, |(from, _)| from);
            *kept = Kept {
                revision,
                limits_from: revision,
                writing,
                ..Kept::default()
            };
            // Another process wrote, and nobody heard what: the next news follows on from this
            // revision, and would not say so. It only notes how far back to read. Unless the
            // thread that writes is writing: then it is most likely what it is about to tell
            // of, which reads only what it wrote, and it says whether it was.
            if writing > 0 {
                kept.untold = Some((untold, revision));
            } else if let Some(forecasts) = self.forecasts() {
                forecasts.heard(UtcMs(i64::MIN));
            }
        }
        Ok(kept)
    }

    pub fn accounts(&self, store: &dyn Store, now: UtcMs) -> StoreResult<Arc<KnownAccounts>> {
        let mut kept = self.current(store)?;
        if let Some(accounts) = &kept.accounts {
            return Ok(Arc::clone(accounts));
        }
        let accounts = Arc::new(KnownAccounts::read(store, now)?);
        kept.accounts = Some(Arc::clone(&accounts));
        Ok(accounts)
    }

    /// All limits of everybody as they are now. Whoever acts on them looks for itself.
    pub fn limits(&self, store: &dyn Store, now: UtcMs) -> StoreResult<Arc<Vec<LimitNow>>> {
        let mut kept = self.current(store)?;
        if let Some((at, limits)) = &kept.limits
            && (0..AS_THEY_WERE_MS).contains(&(now.0 - at.0))
        {
            return Ok(Arc::clone(limits));
        }
        let limits = Arc::new(limits_now(store, now)?);
        kept.limits = Some((now, Arc::clone(&limits)));
        Ok(limits)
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

    /// What was heard of falls in each window, to go on from, as with [`Self::take_filled`].
    pub fn take_watched(&self, store: &dyn Store) -> StoreResult<(Revision, Watched)> {
        let mut kept = self.current(store)?;
        Ok((kept.revision, std::mem::take(&mut kept.watched)))
    }

    pub fn leave_watched(&self, of: Revision, watched: Watched) {
        let mut kept = self.lock();
        if kept.revision == of {
            kept.watched = watched;
        }
    }
}

#[cfg(test)]
mod tests;
