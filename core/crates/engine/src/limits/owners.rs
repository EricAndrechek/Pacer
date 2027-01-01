//! Whose limits a session tells of.
//!
//! A provider names the account in an answer, when there is somebody to hear it. A
//! statusline only says which session it belongs to. Such a session's account is known by
//! what was heard of it before, as long as its limits do not say otherwise, and else by
//! its limits: [`super::logins`].

use std::collections::BTreeMap;

use pacer_domain::gate::reach_ms;
use pacer_domain::{
    AccountId, AccountLink, AccountLinks, Evidence, Fact, LimitId, LimitReading, LoginId,
    LoginsLeft, ProviderId, SessionId, SourceId, UNDER_WAY_MS, UtcMs, WriterId, settle_limits,
};
use pacer_ports::{StoreResult, Views};

use super::logins::{LimitOf, Whose, length, limit, limit_of, teller, whose};
use super::{DefaultLogin, account_name, name_of};
use crate::accounts::{is_apart, is_of_machine};

/// How far before what is needed to begin, so that what a session said first is there to
/// compare with what it says again.
const BEFORE_MS: i64 = 30 * 60_000;

/// What is known of them at one moment. It holds for every question about that moment, and
/// to read it is most of the work.
pub struct Owners {
    /// Oldest first.
    links: Vec<AccountLink>,
    /// What was told of the limits, as far back as anything asks for, and however old it is
    /// the newest of each source and each teller, and their last of each open window. As it was
    /// read, a list for each limit: as one they are megabytes, that are made anew after every
    /// reading that is stored, and macOS keeps blocks of that size for a while after they were
    /// freed.
    heard: Vec<Vec<LimitReading>>,
    /// Where each of them is in `heard`, oldest first, with whose it is. `None` is what there is
    /// nothing to learn from.
    order: Vec<(Place, Option<Whose>)>,
}

/// Which list, and where in it.
type Place = (usize, usize);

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
        Self::new(views, &newest, &links, waiting, agent, now)
    }

    /// The same, with what [`Views::account_links`] says: for who read that for this moment
    /// already.
    pub fn read_with(
        views: &dyn Views,
        links: &[AccountLink],
        waiting: &[Fact],
        agent: &ProviderId,
        now: UtcMs,
    ) -> StoreResult<Self> {
        let newest = views.latest_limits(None, now)?.value;
        Self::new(views, &newest, links, waiting, agent, now)
    }

    /// Only who is signed in where, from what [`Views::account_links`] says and nothing of
    /// the limits: for whoever asks which login the machine or a folder is on, and nothing
    /// else, as `pacer status` does for each of many readers. The limits are thousands of
    /// readings, and none of them says that. [`Self::default_login`] and [`Self::of_folder`]
    /// answer as from [`Self::read`]; nothing else here is to be asked of it.
    pub fn of_logins(
        links: &[AccountLink],
        waiting: &[Fact],
        agent: &ProviderId,
        now: UtcMs,
    ) -> Self {
        Self {
            links: links_of(links, waiting, agent, now),
            heard: vec![],
            order: vec![],
        }
    }

    /// From [`Views::latest_limits`] and [`Views::account_links`].
    pub(super) fn new(
        views: &dyn Views,
        newest: &[LimitReading],
        links: &[AccountLink],
        waiting: &[Fact],
        agent: &ProviderId,
        now: UtcMs,
    ) -> StoreResult<Self> {
        let links = links_of(links, waiting, agent, now);
        let waiting = waiting.iter().filter_map(|fact| match fact {
            Fact::Limit(reading) => Some(reading.clone()),
            _ => None,
        });
        let mut readings: Vec<_> = waiting.collect();
        readings.retain(|reading| reading.provider == *agent && reading.at <= now);
        let newest = newest.iter().filter(|reading| reading.provider == *agent);
        let newest: Vec<_> = newest.cloned().collect();
        if !readings.is_empty() {
            let all = newest.iter().chain(&readings);
            let unheard: Vec<_> = all.filter_map(LimitReading::unheard_session).collect();
            let links = AccountLinks::new(links.iter().cloned()).and_unheard(unheard);
            readings = settle_limits(readings, &links);
        }

        let mut limits: BTreeMap<LimitId, Vec<&LimitReading>> = BTreeMap::new();
        for reading in newest.iter().chain(&readings) {
            limits.entry(reading.limit()).or_default().push(reading);
        }
        let mut heard = vec![];
        for (limit, newest) in limits {
            let since = since(&newest, now);
            heard.push(views.limit_history(&limit, since)?.value);
        }
        heard.push(newest);
        // A session that went to another login may have been the only one to tell of the one
        // before, and its newest reading says nothing of that.
        let mut open = views.open_limits(now)?.value;
        open.retain(|it| it.provider == *agent);
        heard.push(open);
        heard.push(readings);

        let places = heard.iter().enumerate();
        let places = places.flat_map(|(list, its)| (0..its.len()).map(move |nth| (list, nth)));
        let told = |(list, nth): Place| &heard[list][nth];
        let mut order: Vec<Place> = places.filter(|place| told(*place).at <= now).collect();
        // Statuslines tell whole seconds. Of two at once the higher one is the later.
        let level = |reading: &LimitReading| reading.amount.used_fraction().unwrap_or(0.0);
        order.sort_by(|a, b| {
            let (a, b) = (told(*a), told(*b));
            let order = (a.at, a.resets).cmp(&(b.at, b.resets));
            let order = order.then_with(|| level(a).total_cmp(&level(b)));
            let teller = order.then_with(|| teller(a).cmp(&teller(b)));
            teller.then_with(|| (limit(a), &a.source).cmp(&(limit(b), &b.source)))
        });
        order.dedup_by(|a, b| told(*a) == told(*b)); // what was waiting may be stored by now
        let whose = whose(
            &order.iter().map(|place| told(*place)).collect::<Vec<_>>(),
            now,
        );
        Ok(Self {
            links,
            order: order.into_iter().zip(whose).collect(),
            heard,
        })
    }

    /// All that was told, oldest first, with whose it is.
    fn all(&self) -> impl DoubleEndedIterator<Item = (&LimitReading, Option<&Whose>)> {
        let order = self.order.iter();
        order.map(|((list, nth), whose)| (&self.heard[*list][*nth], whose.as_ref()))
    }

    /// What there is to learn from, oldest first.
    pub(super) fn readings(&self) -> impl DoubleEndedIterator<Item = (&LimitReading, &Whose)> {
        self.all()
            .filter_map(|(reading, whose)| Some((reading, whose?)))
    }

    /// What was read of each limit of each login, oldest first: gone through once for all of
    /// them, as there are thousands.
    pub(super) fn by_limit(&self) -> BTreeMap<(&Whose, LimitOf<'_>), Vec<&LimitReading>> {
        let mut all: BTreeMap<_, Vec<_>> = BTreeMap::new();
        for (reading, whose) in self.readings() {
            let its = all.entry((whose, limit_of(reading))).or_default();
            its.push(reading);
        }
        all
    }

    /// What each source told last of each limit: whose it is as everywhere else here, the
    /// source and when.
    pub fn told(&self) -> impl Iterator<Item = (Option<&AccountId>, &SourceId, UtcMs)> {
        let readings = self.readings();
        readings.map(|(reading, whose)| (whose.account(), &reading.source, reading.at))
    }

    /// The login of a session's last answer, and when that was known.
    pub(super) fn told_by(&self, session: &SessionId) -> Option<(String, UtcMs)> {
        let link = self.link_of(session);
        let all = self.all().map(|(reading, _)| reading);
        let mut unheard = all.filter(|it| it.unheard && it.session.as_ref() == Some(session));
        let link = link.filter(|link| unheard.all(|it| it.at < link.at));
        // What has no date can be from before the link.
        let last = self.said_by(session, false);
        let last = last.filter(|(reading, _)| link.is_none_or(|link| link.at < reading.at));
        let last = last.or_else(|| self.said_by(session, true).filter(|_| link.is_none()));
        match last {
            // When there is nothing to learn from it, what was known before is of another login.
            Some((reading, whose)) => Some((name_of(whose?), reading.at)),
            None => link.and_then(|link| Some((link_name(link)?, link.at))),
        }
    }

    /// The login that the requests of a session are counted for now, as in the use by account.
    /// `last` is the last one that is in the store: when it was, and whose. Where the session
    /// was linked to an account since, it made one that is not there yet.
    ///
    /// Use that no account is known for can still be of a login that tells of its limits.
    pub(super) fn counted_for(
        &self,
        session: &SessionId,
        last: Option<(UtcMs, Option<AccountId>)>,
    ) -> Option<String> {
        let link = self.link_of(session);
        let link = link.map(|link| (link.at, link.account.clone()));
        let last = last.into_iter().chain(link).max_by_key(|(at, _)| *at);
        let account = last.and_then(|(_, account)| account);
        let name = account.as_ref().map(account_name);
        name.or_else(|| Some(self.told_by(session)?.0))
    }

    /// The last that was said of whose the session is.
    fn link_of(&self, session: &SessionId) -> Option<&AccountLink> {
        let mut links = self.links.iter();
        links.rfind(|link| link.session.as_ref() == Some(session))
    }

    /// Whether a session has a login of its own, whatever the machine is on.
    pub(super) fn is_apart(&self, session: &SessionId) -> bool {
        let mut links = self.links.iter();
        links.any(|link| link.session.as_ref() == Some(session) && is_apart(link))
    }

    /// Another login than `account` that its last answer may have been of: it was shown
    /// since `at`, with no word on when it was said.
    pub(super) fn may_be_on(
        &self,
        session: &SessionId,
        account: &str,
        at: UtcMs,
    ) -> Option<String> {
        let (reading, whose) = self.said_by(session, true)?;
        let other = name_of(whose?);
        (reading.at > at && other != account).then_some(other)
    }

    /// The last that it said, and whose that is.
    fn said_by(
        &self,
        session: &SessionId,
        undated: bool,
    ) -> Option<(&LimitReading, Option<&Whose>)> {
        let its = |it: &LimitReading| it.session.as_ref() == Some(session);
        let mut told = self.all().rev();
        told.find(|(it, _)| its(it) && it.undated == undated)
    }

    /// When its last answer was, as far as the limits tell.
    pub(super) fn last_heard_of(&self, session: &SessionId) -> Option<UtcMs> {
        let readings = self.all().rev();
        let mut its = readings.filter(|(it, _)| it.session.as_ref() == Some(session));
        its.next().map(|(reading, _)| reading.at)
    }

    pub fn default_login(&self, here: &WriterId) -> Option<DefaultLogin> {
        let links: Vec<_> = self.default_links(here).collect();
        let last = links.last()?;
        let account = last.account.as_ref()?; // see [`Self::nobody_since`]
        // The same login learned again is no change.
        let others = |link: &&AccountLink| link.account != last.account;
        let before = links.iter().rposition(others);
        let first = links.get(before.map_or(0, |before| before + 1))?;
        Some(DefaultLogin {
            account: account_name(account),
            changed: first.at,
        })
    }

    /// Since when somebody is signed in of whom nobody knows who it is, if so.
    pub(super) fn nobody_since(&self, here: &WriterId) -> Option<UtcMs> {
        let last = self.default_links(here).last()?;
        last.account.is_none().then_some(last.at)
    }

    /// Whether a session was told its limits. Somebody else's can be asked for.
    pub(super) fn is_used_since(&self, account: &str, since: UtcMs) -> bool {
        let is_later = |it: &LimitReading| it.at >= since && it.session.is_some();
        let mut later = self.readings().filter(|(it, _)| is_later(it));
        later.any(|(_, whose)| name_of(whose) == account)
    }

    /// What people call the plan of an account, if anything said it.
    pub(super) fn plan_of(&self, account: &str) -> Option<&str> {
        let its = self.links.iter().rev();
        let mut its = its.filter(|link| link_name(link).as_deref() == Some(account));
        its.find_map(|link| link.plan.as_deref())
    }

    /// The account of the login that is in a folder of its own.
    pub fn of_folder(&self, here: &WriterId, folder: &str) -> Option<String> {
        let is_it = |link: &&AccountLink| {
            let login = link.login.as_ref().map(LoginId::as_str);
            link.session.is_none() && link.writer == *here && login == Some(folder)
        };
        let last = self.links.iter().rfind(is_it)?;
        link_name(last)
    }

    /// Whether sessions that were running followed the machine to its login. They do when
    /// a tool for that moved it.
    pub(super) fn all_moved(&self, here: &WriterId) -> bool {
        let last = self.default_links(here).last();
        last.is_some_and(|link| link.evidence == Evidence::Switcher)
    }

    pub(super) fn was_default(&self, here: &WriterId, account: &str) -> bool {
        let mut links = self.default_links(here);
        links.any(|link| link_name(link).as_deref() == Some(account))
    }

    /// When the machine left the login `account`, or one that nobody had heard of, as it was at
    /// `at`: nothing while it was on it, or if it never had been.
    pub(super) fn left(&self, here: &WriterId, account: &str, at: UtcMs) -> Option<UtcMs> {
        let mut left = LoginsLeft::default();
        let mut now = None;
        for link in self.default_links(here) {
            // The switcher says so a moment after the login file showed it.
            if link.at > at && now != Some(&link.account) {
                break;
            }
            now = Some(&link.account);
            let is_switch = link.evidence == Evidence::Switcher;
            left.signs_in(link_name(link), link.at, is_switch);
        }
        left.left(&account.to_owned())
    }

    /// Whether nobody knew at `at` which login the machine was on, and a switcher said since that
    /// it left that one: it names the login it goes to alone. So the login before the first switch
    /// that Pacer hears of is any that a session was heard on. Not in a moment without a name after
    /// one that was known ([`LoginsLeft::signs_in`]).
    pub(super) fn was_unheard(&self, here: &WriterId, at: UtcMs) -> bool {
        let links: Vec<_> = self.default_links(here).collect();
        let (before, after) = links.split_at(links.partition_point(|link| link.at <= at));
        let is_known = before.last().is_some_and(|link| link.account.is_some());
        let mut named = after.iter().skip_while(|link| link.account.is_none());
        let Some(first) = named.next().filter(|_| !is_known) else {
            return false;
        };
        let nobody = before.iter().rev();
        let nobody = nobody.take_while(|link| link.account.is_none());
        let is_moment = |since: UtcMs| first.at.0 - since.0 <= UNDER_WAY_MS;
        let was_known = before.iter().any(|link| link.account.is_some());
        if was_known && nobody.last().is_some_and(|link| is_moment(link.at)) {
            return false;
        }
        let again = named.take_while(|link| link.account == first.account);
        let mut says_it = std::iter::once(first).chain(again);
        says_it.any(|link| link.evidence == Evidence::Switcher)
    }

    /// Whether requests did not go through on the login `account` at `at`, as an answer of that
    /// moment said. It is stored where it is news of the login, and not for each session again.
    pub(super) fn refused_at(&self, account: &str, at: UtcMs) -> bool {
        let mut windows = BTreeMap::new();
        for (reading, whose) in self.all() {
            let is_its = || whose.is_some_and(|whose| name_of(whose) == account);
            if let Some(refusing) = reading.refusing
                && reading.at <= at
                && !reading.undated
                && is_its()
            {
                let is_open = reading.resets.is_none_or(|resets| resets > at);
                windows.insert(reading.identity(), refusing && is_open);
            }
        }
        windows.into_values().any(|refusing| refusing)
    }

    /// Of the machine's ordinary login, from whoever can know it.
    fn default_links<'a>(&'a self, here: &'a WriterId) -> impl Iterator<Item = &'a AccountLink> {
        let links = self.links.iter();
        links.filter(move |link| is_of_machine(link, here))
    }
}

/// The links of one agent up to `now`, with those that wait, oldest first.
fn links_of(
    stored: &[AccountLink],
    waiting: &[Fact],
    agent: &ProviderId,
    now: UtcMs,
) -> Vec<AccountLink> {
    let waiting = waiting.iter().filter_map(|fact| match fact {
        Fact::Account(link) => Some(link),
        _ => None,
    });
    let all = stored.iter().chain(waiting);
    let mut links: Vec<_> = all
        .filter(|link| link.provider == *agent && link.at <= now)
        .cloned()
        .collect();
    links.sort_by_key(|link| link.at);
    links
}

fn link_name(link: &AccountLink) -> Option<String> {
    link.account.as_ref().map(account_name)
}

/// Those of one limit of one login, the oldest first, as far back as anything asks for.
pub(super) fn recent<'a, 'r>(its: &'a [&'r LimitReading], now: UtcMs) -> &'a [&'r LimitReading] {
    let since = since(its, now);
    &its[its.partition_point(|reading| reading.at < since)..]
}

/// From when on `newest` and what came before it is needed, which are of one limit. The
/// level is the last that something knows the time of. Without any, the window may have been
/// read at any time since it began.
fn since(newest: &[&LimitReading], now: UtcMs) -> UtcMs {
    let longest = newest.iter().map(|reading| length(reading)).max();
    let longest = longest.unwrap_or_default();
    let dated = newest.iter().filter(|reading| !reading.undated);
    let newest = dated.map(|reading| reading.at.0).max();
    let level = newest.unwrap_or(now.0 - longest);
    UtcMs((now.0 - reach_ms(longest)).min(level) - BEFORE_MS)
}
