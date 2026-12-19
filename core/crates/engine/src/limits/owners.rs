//! Whose limits a session tells of.
//!
//! A provider names the account in an answer, when there is somebody to hear it. A
//! statusline only says which session it belongs to. Such a session's account is known by
//! its limits: two logins whose windows all reset in the same minute are one login.

use std::collections::{BTreeMap, BTreeSet};

use pacer_domain::{
    AccountId, AccountLink, Evidence, LimitReading, LimitScope, LoginId, SessionId, UtcMs,
    WindowId, WriterId,
};
use pacer_ports::StoreResult;

use super::{Asked, DefaultLogin, name_of};

/// Servers give the same moment a little differently each time.
const SAME_MOMENT_MS: u64 = 60_000;

/// Who told something without saying of which account.
pub type Teller = (WriterId, Option<LoginId>, Option<SessionId>);
/// One limit of whatever account.
pub type Limit = (WindowId, LimitScope, Option<String>);

pub struct Owners {
    /// Oldest first.
    links: Vec<AccountLink>,
    /// The newest reading of each limit, from each source and each teller.
    pub newest: Vec<LimitReading>,
    found: BTreeMap<Teller, AccountId>,
    /// They tell of windows that ended, and others are named: nothing to learn from.
    silent: BTreeSet<Teller>,
}

pub fn teller(reading: &LimitReading) -> Teller {
    let LimitReading {
        writer,
        login,
        session,
        ..
    } = reading;
    (writer.clone(), login.clone(), session.clone())
}

pub fn limit(reading: &LimitReading) -> Limit {
    let LimitReading {
        window,
        scope,
        scope_of,
        ..
    } = reading;
    (window.clone(), scope.clone(), scope_of.clone())
}

impl Owners {
    pub fn read(asked: &Asked) -> StoreResult<Self> {
        let mut newest = asked.views.latest_limits(None, asked.now)?.value;
        newest.retain(|reading| reading.provider == *asked.agent);
        let mut links = asked.views.account_links()?.value;
        links.retain(|link| link.provider == *asked.agent && link.at <= asked.now);

        let open = |reading: &&LimitReading| reading.resets.is_some_and(|at| at > asked.now);
        let mut named: BTreeMap<AccountId, BTreeMap<Limit, UtcMs>> = BTreeMap::new();
        let mut unnamed: BTreeMap<Teller, BTreeMap<Limit, UtcMs>> = BTreeMap::new();
        for reading in newest.iter().filter(|reading| reading.account.is_none()) {
            unnamed.entry(teller(reading)).or_default();
        }
        for reading in newest.iter().filter(open) {
            let resets = match &reading.account {
                Some(account) => named.entry(account.clone()).or_default(),
                None => unnamed.entry(teller(reading)).or_default(),
            };
            resets.extend(reading.resets.map(|at| (limit(reading), at)));
        }
        let (mut found, mut silent) = (BTreeMap::new(), BTreeSet::new());
        for (teller, resets) in unnamed {
            let fits = named
                .iter()
                .filter(|(_, named)| is_one_login(named, &resets));
            if let [(account, _)] = fits.collect::<Vec<_>>()[..] {
                found.insert(teller, account.clone());
            } else if resets.is_empty() && !named.is_empty() {
                silent.insert(teller);
            }
        }
        Ok(Self {
            links,
            newest,
            found,
            silent,
        })
    }

    /// `None` when there is nothing to learn from the reading, and an account of `None`
    /// when nobody knows it.
    pub fn of<'a>(&'a self, reading: &'a LimitReading) -> Option<Option<&'a AccountId>> {
        if reading.account.is_some() {
            return Some(reading.account.as_ref());
        }
        let teller = teller(reading);
        (!self.silent.contains(&teller)).then(|| self.found.get(&teller))
    }

    /// The login of a session's last answer, and when that was known.
    pub fn told_by(&self, session: &SessionId) -> Option<(String, UtcMs)> {
        let is_its = |link: &&AccountLink| link.session.as_ref() == Some(session);
        if let Some(link) = self.links.iter().rfind(is_its) {
            return Some((name_of(Some(&link.account)), link.at));
        }
        let readings = self.newest.iter();
        let readings = readings.filter(|reading| reading.session.as_ref() == Some(session));
        let last = readings.max_by_key(|reading| reading.at)?;
        Some((name_of(self.of(last)?), last.at))
    }

    /// When its last answer was, as far as the limits tell.
    pub fn last_heard_of(&self, session: &SessionId) -> Option<UtcMs> {
        let readings = self.newest.iter();
        let readings = readings.filter(|reading| reading.session.as_ref() == Some(session));
        readings.map(|reading| reading.at).max()
    }

    pub fn default_login(&self, here: &WriterId) -> Option<DefaultLogin> {
        let links: Vec<_> = self.default_links(here).collect();
        let last = links.last()?;
        // The same login learned again is no change.
        let others = |link: &&AccountLink| link.account != last.account;
        let before = links.iter().rposition(others);
        let first = links.get(before.map_or(0, |before| before + 1))?;
        Some(DefaultLogin {
            account: name_of(Some(&last.account)),
            changed: first.at,
        })
    }

    /// Whether sessions that were running followed the machine to its login. They do when
    /// a tool for that moved it.
    pub fn all_moved(&self, here: &WriterId) -> bool {
        let last = self.default_links(here).last();
        last.is_some_and(|link| link.evidence == Evidence::Switcher)
    }

    pub fn was_default(&self, here: &WriterId, account: &str) -> bool {
        let mut links = self.default_links(here);
        links.any(|link| name_of(Some(&link.account)) == account)
    }

    /// Of the machine's ordinary login, from whoever can know it.
    fn default_links<'a>(&'a self, here: &'a WriterId) -> impl Iterator<Item = &'a AccountLink> {
        self.links.iter().filter(move |link| {
            let ordinary = link.session.is_none() && link.login.is_none();
            ordinary && link.writer == *here && link.evidence != Evidence::ResetTime
        })
    }
}

fn is_one_login(named: &BTreeMap<Limit, UtcMs>, other: &BTreeMap<Limit, UtcMs>) -> bool {
    let both = other
        .iter()
        .filter_map(|(limit, at)| Some((at, named.get(limit)?)));
    let same: Vec<_> = both
        .map(|(a, b)| a.0.abs_diff(b.0) < SAME_MOMENT_MS)
        .collect();
    !same.is_empty() && same.iter().all(|same| *same)
}
