//! Whose limits a session tells of.
//!
//! A provider names the account in an answer, when there is somebody to hear it. A
//! statusline only says which session it belongs to. Such a session's account is known by
//! its limits: two logins whose windows all reset in the same minute are one login.

use std::collections::{BTreeMap, BTreeSet};

use pacer_domain::{
    AccountId, AccountLink, AccountLinks, Evidence, Fact, LimitReading, LimitScope, LoginId,
    ProviderId, SessionId, SourceId, UtcMs, WindowId, WriterId, settle_limits,
};
use pacer_ports::{StoreResult, Views};

use super::{DefaultLogin, name_of};
use crate::accounts::is_of_machine;

/// Servers give the same moment a little differently each time.
pub(super) const SAME_MOMENT_MS: u64 = 60_000;

/// Who told something without saying of which account.
pub type Teller = (WriterId, Option<LoginId>, Option<SessionId>);
/// One limit of whatever account.
pub type Limit = (WindowId, LimitScope, Option<String>);

/// What is known of them at one moment. It holds for every question about that moment, and
/// to read it is most of the work.
pub struct Owners {
    /// Oldest first.
    links: Vec<AccountLink>,
    /// The newest reading of each limit, from each source and each teller, and all that
    /// the store does not have.
    pub(super) newest: Vec<LimitReading>,
    /// Those that the store does not have.
    pub(super) waiting: Vec<LimitReading>,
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
    /// `waiting` was told, and is not in the store yet as far as anyone knows.
    pub fn read(
        views: &dyn Views,
        waiting: &[Fact],
        agent: &ProviderId,
        now: UtcMs,
    ) -> StoreResult<Self> {
        let newest = views.latest_limits(None, now)?.value;
        let links = views.account_links()?.value;
        Ok(Self::new(&newest, &links, waiting, agent, now))
    }

    /// From [`Views::latest_limits`] and [`Views::account_links`].
    pub(super) fn new(
        newest: &[LimitReading],
        links: &[AccountLink],
        waiting: &[Fact],
        agent: &ProviderId,
        now: UtcMs,
    ) -> Self {
        let (mut readings, mut links) = (vec![], links.to_vec());
        for fact in waiting {
            match fact {
                Fact::Limit(reading) => readings.push(reading.clone()),
                Fact::Account(link) => links.push(link.clone()),
                _ => {}
            }
        }
        links.retain(|link| link.provider == *agent && link.at <= now);
        links.sort_by_key(|link| link.at);
        readings.retain(|reading| reading.provider == *agent && reading.at <= now);
        if !readings.is_empty() {
            readings = settle_limits(readings, &AccountLinks::new(links.iter().cloned()));
        }
        let its = newest.iter().filter(|reading| reading.provider == *agent);
        let mut newest: Vec<_> = its.chain(&readings).cloned().collect();
        newest.sort_by_key(|reading| reading.at);

        let open = |reading: &&LimitReading| reading.resets.is_some_and(|at| at > now);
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
        Self {
            links,
            newest,
            waiting: readings,
            found,
            silent,
        }
    }

    /// `None` when there is nothing to learn from the reading, and an account of `None`
    /// when nobody knows it.
    pub(super) fn of<'a>(&'a self, reading: &'a LimitReading) -> Option<Option<&'a AccountId>> {
        if reading.account.is_some() {
            return Some(reading.account.as_ref());
        }
        let teller = teller(reading);
        (!self.silent.contains(&teller)).then(|| self.found.get(&teller))
    }

    /// What each source told last of each limit: whose it is as everywhere else here, the
    /// source and when.
    pub fn told(&self) -> impl Iterator<Item = (Option<&AccountId>, &SourceId, UtcMs)> {
        let readings = self.newest.iter();
        readings.filter_map(|reading| Some((self.of(reading)?, &reading.source, reading.at)))
    }

    /// The login of a session's last answer, and when that was known.
    pub(super) fn told_by(&self, session: &SessionId) -> Option<(String, UtcMs)> {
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
    pub(super) fn last_heard_of(&self, session: &SessionId) -> Option<UtcMs> {
        let readings = self.newest.iter();
        let readings = readings.filter(|reading| reading.session.as_ref() == Some(session));
        readings.map(|reading| reading.at).max()
    }

    pub(super) fn default_login(&self, here: &WriterId) -> Option<DefaultLogin> {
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

    /// What people call the plan of an account, if anything said it.
    pub(super) fn plan_of(&self, account: &str) -> Option<&str> {
        let its = self.links.iter().rev();
        let mut its = its.filter(|link| name_of(Some(&link.account)) == account);
        its.find_map(|link| link.plan.as_deref())
    }

    /// The account of the login that is in a folder of its own.
    pub(super) fn of_folder(&self, here: &WriterId, folder: &str) -> Option<String> {
        let is_it = |link: &&AccountLink| {
            let login = link.login.as_ref().map(LoginId::as_str);
            link.session.is_none() && link.writer == *here && login == Some(folder)
        };
        let last = self.links.iter().rfind(is_it)?;
        Some(name_of(Some(&last.account)))
    }

    /// Whether sessions that were running followed the machine to its login. They do when
    /// a tool for that moved it.
    pub(super) fn all_moved(&self, here: &WriterId) -> bool {
        let last = self.default_links(here).last();
        last.is_some_and(|link| link.evidence == Evidence::Switcher)
    }

    pub(super) fn was_default(&self, here: &WriterId, account: &str) -> bool {
        let mut links = self.default_links(here);
        links.any(|link| name_of(Some(&link.account)) == account)
    }

    /// Of the machine's ordinary login, from whoever can know it.
    fn default_links<'a>(&'a self, here: &'a WriterId) -> impl Iterator<Item = &'a AccountLink> {
        let links = self.links.iter();
        links.filter(move |link| is_of_machine(link, here))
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
