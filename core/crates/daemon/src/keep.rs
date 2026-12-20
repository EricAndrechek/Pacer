//! What answers have in common and is slow to work out, kept until it changes. The
//! whole history is behind some of it, and a stream is told after every few lines.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use pacer_domain::{NanoUsd, ProjectId, Slot, UtcMs};
use pacer_engine::{KnownAccounts, KnownProjects, News};
use pacer_ports::{Revision, Store, StoreResult, Topic};

use crate::answers::{Filled, Past};

/// Of everybody, before today.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Before {
    /// When today began: not the date, as a computer can change its time zone.
    pub midnight: Slot,
    pub in_week: NanoUsd,
    pub in_month: NanoUsd,
    pub ever: NanoUsd,
}

/// Several copies of one answer, the last being the true one, can be a while apart. And a
/// reading can wait for its session to say it.
pub const LATE_MS: i64 = 60 * 60 * 1000;

#[derive(Default)]
pub struct Keep(Mutex<Kept>);

#[derive(Default)]
struct Kept {
    /// The store that all of this is of.
    revision: Revision,
    accounts: Option<Arc<KnownAccounts>>,
    projects: Option<Arc<KnownProjects>>,
    before: Option<Before>,
    /// Only where somebody asked for the widgets' file.
    past: Option<Arc<Past>>,
    filled: Filled,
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
        // Or somebody gave one a name.
        let accounts = [Topic::Accounts, Topic::Limits, Topic::Settings];
        if accounts.iter().any(|topic| news.topics.contains(topic)) {
            kept.accounts = None;
        }
        let names = [Topic::Machines, Topic::Settings];
        if news.looked > 0 || names.iter().any(|topic| news.topics.contains(topic)) {
            kept.projects = None;
        }
        if news.oldest.is_some_and(|at| at.0 < midnight.0 + LATE_MS) {
            kept.before = None;
            kept.past = None;
        }
        // Before today another account did it, or it was in another project.
        if kept.projects.is_none() || news.topics.contains(&Topic::Accounts) {
            kept.past = None;
            kept.filled.clear();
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
}
