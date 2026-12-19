//! What answers have in common and is slow to work out, kept until it changes. The
//! whole history is behind some of it, and a stream is told after every few lines.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use pacer_domain::{NanoUsd, ProjectId, Slot, UtcMs};
use pacer_engine::{KnownAccounts, KnownProjects, News};
use pacer_ports::{Revision, Store, StoreResult, Topic};

/// Of everybody, before today.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Before {
    /// When today began: not the date, as a computer can change its time zone.
    pub midnight: Slot,
    pub in_week: NanoUsd,
    pub in_month: NanoUsd,
    pub ever: NanoUsd,
}

/// Several copies of one answer, the last being the true one, can be a while apart.
const LATE_MS: i64 = 60 * 60 * 1000;

#[derive(Default)]
pub struct Keep(Mutex<Kept>);

#[derive(Default)]
struct Kept {
    /// The store that all of this is of.
    revision: Revision,
    accounts: Option<Arc<KnownAccounts>>,
    projects: Option<Arc<KnownProjects>>,
    before: Option<Before>,
}

impl Keep {
    fn lock(&self) -> MutexGuard<'_, Kept> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Drops what `news` makes wrong, and everything when another process wrote too.
    /// Says whether one did. `midnight` is when today began.
    pub fn hear(&self, news: &News, midnight: UtcMs) -> bool {
        let mut kept = self.lock();
        let others = kept.revision != news.from;
        if others {
            *kept = Kept::default();
        }
        kept.revision = news.to;
        if news.topics.contains(&Topic::Accounts) || news.topics.contains(&Topic::Limits) {
            kept.accounts = None;
        }
        let names = [Topic::Machines, Topic::Settings];
        if news.looked > 0 || names.iter().any(|topic| news.topics.contains(topic)) {
            kept.projects = None;
        }
        if news.oldest.is_some_and(|at| at.0 < midnight.0 + LATE_MS) {
            kept.before = None;
        }
        others
    }

    /// As far as anyone can tell, all of it is still right.
    fn current(&self, store: &dyn Store) -> StoreResult<MutexGuard<'_, Kept>> {
        let revision = store.revision()?;
        let mut kept = self.lock();
        if kept.revision != revision {
            *kept = Kept {
                revision,
                ..Kept::default()
            };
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
    ) -> StoreResult<Before> {
        let mut kept = self.current(store)?;
        if let Some(before) = kept.before.filter(|before| before.midnight == midnight) {
            return Ok(before);
        }
        let before = count()?;
        kept.before = Some(before);
        Ok(before)
    }
}
