//! Which account did the work. A link between a login or a session and an
//! account, never written into a request, so learning it late rewrites nothing.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::fact::{FactKey, Invalid, Kind, named, spelled};
use crate::open::open_enum;
use crate::{
    AccountId, Extras, LimitReading, LoginId, ProviderId, Request, SessionId, UtcMs, WriterId,
};

open_enum! {
    /// How an account became known, best first.
    Evidence {
        /// The person said so.
        Person = "person",
        /// The provider named it in an answer.
        Response = "response",
        /// The agent's own note on a session that has a login apart from the machine's.
        SessionRecord = "session_record",
        /// The agent's own login file.
        LoginFile = "login_file",
        /// A tool that switches accounts.
        Switcher = "switcher",
        /// A limit's reset time matched one of this account's.
        ResetTime = "reset_time",
    }
}

/// What a program that switches between the accounts of this computer says of them now. No
/// fact: it is asked again each time, and is nothing once that program is gone.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Switcher {
    /// The number of each, which is how people name one to it.
    pub numbers: BTreeMap<AccountId, u64>,
    /// It has given sessions a folder with a login of their own, which is only done to work on
    /// several accounts at once.
    pub has_sessions_apart: bool,
}

/// When an account's login ends, and what then. No fact: it is said again at each look at the
/// logins of this computer, and is nothing once they are not read.
///
/// A login lasts as long as its sign-in does, about a month, and only signing in again
/// renews it. After its end its sessions go on until the last token that it gave ends; then
/// the account is signed out here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginEnd {
    pub account: AccountId,
    /// The end of its freshest login of those that end: the latest of them. Not one that its
    /// program renews by itself, as Claude Desktop does.
    pub ends: UtcMs,
    /// Where that login is, which is how it is renewed.
    pub renew: Renew,
    /// Every login of it was refused, or its end passed and no token of it answers any more.
    pub signed_out: bool,
}

/// Where a login is signed in again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Renew {
    /// In the agent itself.
    Agent,
    /// With the program that switches between accounts, by its number for the account.
    Switcher(u64),
}

impl Switcher {
    /// Where in a list an account is: by its number, so that the one that `switch 2` means is
    /// the second, and none changes places with every login. Those without one come after, who
    /// `is_active` first, and then by what they are `called` there.
    pub fn place<'c>(
        &self,
        account: &AccountId,
        is_active: bool,
        called: &'c str,
    ) -> (u64, bool, &'c str) {
        let number = self.numbers.get(account);
        (number.copied().unwrap_or(u64::MAX), !is_active, called)
    }
}

/// For how long after a computer left a login an answer of that one does not say that the session
/// stayed there: its request can have been on its way, and Pacer hears of a change of the login
/// some minutes late. In a real file sessions that did follow it disagreed with it for up to this
/// long (`core/docs/import-mac.md`).
pub const UNDER_WAY_MS: i64 = 15 * 60_000;

/// When a computer left each login that it was on, told in the order of time who signed in.
#[derive(Debug, Clone, PartialEq)]
pub struct LoginsLeft<K> {
    now: Option<K>,
    left: BTreeMap<K, UtcMs>,
    /// Since when it is on the last one that somebody knew.
    changed: Option<UtcMs>,
    /// Nobody knew the login before the one of now, for longer than a moment.
    is_first: bool,
    /// When it left one that nobody had heard of, as whoever switched it said.
    unheard: Option<UtcMs>,
}

impl<K> Default for LoginsLeft<K> {
    fn default() -> Self {
        Self {
            now: None,
            left: BTreeMap::new(),
            changed: None,
            is_first: false,
            unheard: None,
        }
    }
}

impl<K: Ord> LoginsLeft<K> {
    /// From `at` on it is on `login`, or on one that nobody knows. `is_switch`: a switcher says
    /// so, which names the login it went to and not the one it was on. That one was another.
    ///
    /// Whoever sees the login file change says so before there is a name for the new one: a
    /// moment without one after a login that was known is that change, and nobody missed any.
    pub fn signs_in(&mut self, login: Option<K>, at: UtcMs, is_switch: bool) {
        if self.now != login {
            let is_known = |left: &UtcMs| at.0 - left.0 <= UNDER_WAY_MS;
            let was_known = self.left.values().any(is_known);
            if let Some(login) = &login {
                self.left.remove(login);
                self.changed = Some(at);
            }
            let before = std::mem::replace(&mut self.now, login);
            self.is_first = before.is_none() && !was_known;
            if let Some(before) = before {
                self.left.insert(before, at);
            }
        }
        if is_switch && self.now.is_some() && std::mem::take(&mut self.is_first) {
            self.unheard = Some(at);
        }
    }

    /// When it changed its login last, to one that somebody knew.
    pub fn changed(&self) -> Option<UtcMs> {
        self.changed
    }

    /// When it left `login`: one that nobody heard of can have been any. `None` where it is on
    /// that one, or never was.
    pub fn left(&self, login: &K) -> Option<UtcMs> {
        match &self.now {
            Some(now) if now == login => None,
            Some(_) => self.left.get(login).copied().max(self.unheard),
            None => self.left.get(login).copied(),
        }
    }
}

/// From `at` on, the session or the login belonged to `account`, or to somebody who is not
/// known.
///
/// Work is never counted as somebody's who may not have done it. So whoever sees that a
/// login is another one says so at once, without a name if it has none yet. Once it has,
/// the link with the name has the same key and takes the place of the one without.
///
/// An answer names the account every time. Whoever learns it asks
/// [`AccountLinks::repeats`] and writes a link only for something new. A store
/// cannot do that for them: which of two links is the repeat depends on the order
/// they arrive in, so it keeps every link it is given.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccountLink {
    pub provider: ProviderId,
    pub writer: WriterId,
    pub at: UtcMs,
    /// `None` ends what was known before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<AccountId>,
    /// Set when the link is about one session. Otherwise it is about a login.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionId>,
    /// Which login of the machine; `None` is its ordinary one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login: Option<LoginId>,
    pub evidence: Evidence,
    /// What people call the plan it was on then, if that was known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    /// What the account is called, such as its organization's name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(flatten)]
    pub extras: Extras,
}

impl Kind for AccountLink {
    fn key(&self) -> FactKey {
        let (provider, writer, at) = (
            self.provider.as_str(),
            self.writer.as_str(),
            self.at.0.to_string(),
        );
        match (&self.session, &self.login) {
            (Some(session), _) => FactKey::join(&[
                "account",
                provider,
                writer,
                "session",
                session.as_str(),
                &at,
            ]),
            (None, Some(login)) => {
                FactKey::join(&["account", provider, writer, "login", login.as_str(), &at])
            }
            (None, None) => FactKey::join(&["account", provider, writer, "login", &at]),
        }
    }

    fn check(&self) -> Result<(), Invalid> {
        match &self.account {
            Some(account) => named("account", account.as_str()),
            None => Ok(()),
        }
    }

    fn beats(&self, other: &Self) -> bool {
        let rank = |link: &Self| (link.account.is_none(), link.evidence.clone(), spelled(link));
        rank(self) < rank(other)
    }
}

/// A session is heard with its first answer, which can take long.
const FIRST_ANSWER_MS: i64 = 60 * 60 * 1000;

impl AccountLink {
    /// Whether the session that this is the first link of had been at work for long by then,
    /// as one that is older than this Pacer. It may have changed its login with everybody
    /// since, so who was logged in at that time says more. A record of the session, or a
    /// person, speaks of all of it.
    fn was_heard_long_after(&self, at: UtcMs) -> bool {
        let speaks_of_all = matches!(self.evidence, Evidence::Person | Evidence::SessionRecord);
        !speaks_of_all && self.at.0.saturating_sub(at.0) > FIRST_ANSWER_MS
    }
}

/// Every link, arranged to answer whose a request was.
#[derive(Debug, Clone, Default)]
pub struct AccountLinks {
    sessions: BTreeMap<(ProviderId, SessionId), Vec<AccountLink>>,
    logins: BTreeMap<(ProviderId, WriterId, Option<LoginId>), Vec<AccountLink>>,
    /// When a session was said to be unheard. See [`AccountLinks::and_unheard`].
    unheard: BTreeMap<(ProviderId, SessionId), Vec<UtcMs>>,
}

impl AccountLinks {
    pub fn new(links: impl IntoIterator<Item = AccountLink>) -> Self {
        let mut all = Self::default();
        for link in links {
            let provider = link.provider.clone();
            match &link.session {
                Some(session) => all
                    .sessions
                    .entry((provider, session.clone()))
                    .or_default()
                    .push(link),
                None => all
                    .logins
                    .entry((provider, link.writer.clone(), link.login.clone()))
                    .or_default()
                    .push(link),
            }
        }
        for links in all.sessions.values_mut().chain(all.logins.values_mut()) {
            links.sort_by(|a, b| a.at.cmp(&b.at).then_with(|| a.beats(b).cmp(&b.beats(a))));
        }
        all
    }

    /// With the moments at which a source said that it does not hear the answers of a
    /// session any more ([`LimitReading::unheard`]). It heard them when it linked the
    /// session, so the person has changed the login since, and the link has ended. That
    /// counts for readings. A request stays with the last account that was known.
    #[must_use]
    pub fn and_unheard(
        mut self,
        moments: impl IntoIterator<Item = (ProviderId, SessionId, UtcMs)>,
    ) -> Self {
        for (provider, session, at) in moments {
            let of = self.unheard.entry((provider, session)).or_default();
            of.push(at);
        }
        self
    }

    /// The account a request belonged to. What is known about its session comes
    /// first, then its login; the latest link that is not after the request
    /// decides. `None` means unknown, and is shown as that.
    pub fn account_of(&self, request: &Request) -> Option<&AccountId> {
        self.link_of(request)?.account.as_ref()
    }

    /// What says whose a request was.
    pub fn link_of(&self, request: &Request) -> Option<&AccountLink> {
        let Request {
            provider,
            session,
            login,
            at,
            ..
        } = request;
        let session = session.as_ref();
        let session = session.and_then(|id| self.of_session(provider, id, *at));
        let login = || self.of_login(provider, request.writers(), login.as_ref(), *at);
        match session {
            Some(link) if link.was_heard_long_after(*at) => login().or(Some(link)),
            Some(link) => Some(link),
            None => login(),
        }
    }

    /// The account a reading names, else the one a request of its session or login
    /// would have had, unless the session is unheard since. A reading without an account is
    /// always from about when its session was heard.
    pub fn account_of_reading<'a>(&'a self, reading: &'a LimitReading) -> Option<&'a AccountId> {
        let LimitReading {
            provider,
            session,
            login,
            at,
            ..
        } = reading;
        if reading.account.is_some() {
            return reading.account.as_ref();
        }
        let session = session.as_ref();
        let session = session.and_then(|id| self.of_session(provider, id, *at));
        let login = self.of_login(provider, reading.writers(), login.as_ref(), *at);
        let link = match session {
            // The session was not on the login that was known before it, either.
            Some(link) if self.has_ended(link, *at) => {
                login.filter(|login| login.at > link.at || link.at > *at)
            }
            Some(link) => Some(link),
            None => login,
        };
        link?.account.as_ref()
    }

    /// Whether the account of readings changes with this one, which says that its session is
    /// not heard any more.
    pub fn is_ended_by(&self, reading: &LimitReading) -> bool {
        reading
            .unheard_session()
            .is_some_and(|(provider, session, at)| {
                let link = self.of_session(&provider, &session, at);
                link.is_some_and(|link| !self.has_ended(link, at))
            })
    }

    /// Whether a session's link says nothing any more about a reading of `at`.
    fn has_ended(&self, link: &AccountLink, at: UtcMs) -> bool {
        let session = link.session.clone();
        let unheard = session.and_then(|id| self.unheard.get(&(link.provider.clone(), id)));
        let mut unheard = unheard.into_iter().flatten();
        if link.at > at {
            // The first one counts for what was before it, as long as nobody said that
            // the session was unheard then.
            unheard.any(|moment| *moment < link.at)
        } else {
            unheard.any(|moment| (link.at.0 + 1..=at.0).contains(&moment.0))
        }
    }

    /// Whether `link` says nothing that was not known at its time: the same account
    /// for the same session or login, on evidence no better.
    pub fn repeats(&self, link: &AccountLink) -> bool {
        let provider = link.provider.clone();
        let links = match &link.session {
            Some(session) => self.sessions.get(&(provider, session.clone())),
            None => self
                .logins
                .get(&(provider, link.writer.clone(), link.login.clone())),
        };
        links
            .and_then(|links| latest(links, link.at))
            .is_some_and(|known| known.account == link.account && known.evidence <= link.evidence)
    }

    fn of_session(&self, of: &ProviderId, id: &SessionId, at: UtcMs) -> Option<&AccountLink> {
        let links = self.sessions.get(&(of.clone(), id.clone()))?;
        // A session's account is first learned from an answer, just after its first
        // request was made.
        latest(links, at).or_else(|| latest(links, links.first()?.at))
    }

    fn of_login<'w>(
        &self,
        provider: &ProviderId,
        mut writers: impl Iterator<Item = &'w WriterId>,
        login: Option<&LoginId>,
        at: UtcMs,
    ) -> Option<&AccountLink> {
        writers.find_map(|writer| {
            let login = (provider.clone(), writer.clone(), login.cloned());
            latest(self.logins.get(&login)?, at)
        })
    }
}

fn latest(links: &[AccountLink], at: UtcMs) -> Option<&AccountLink> {
    links[..links.partition_point(|link| link.at <= at)].last()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::limit::tests::reading;
    use crate::{Fact, RequestId, SourceId, Tokens};

    pub(crate) fn link(
        at: i64,
        account: &str,
        session: Option<&str>,
        evidence: Evidence,
    ) -> AccountLink {
        AccountLink {
            provider: ProviderId::new("claude-code"),
            writer: WriterId::new("w1"),
            at: UtcMs(at),
            account: Some(AccountId::in_realm("anthropic", account)),
            session: session.map(SessionId::new),
            login: None,
            evidence,
            plan: None,
            name: None,
            extras: Extras::default(),
        }
    }

    fn request(at: i64, session: &str, login: Option<&str>) -> Request {
        Request {
            provider: ProviderId::new("claude-code"),
            writer: WriterId::new("w1"),
            other_writers: vec![],
            source: SourceId::new("transcript"),
            reader: 1,
            at: UtcMs(at),
            id: RequestId::new("r", None),
            session: Some(SessionId::new(session)),
            other_sessions: vec![],
            turn: None,
            model: None,
            folder: None,
            other_folders: vec![],
            login: login.map(LoginId::new),
            client: None,
            finished: true,
            tokens: Tokens::default(),
            speed: None,
            region: None,
            cost: None,
            extras: Extras::default(),
        }
    }

    #[test]
    fn the_session_decides_then_the_login() {
        let links = AccountLinks::new([
            link(200, "globex", None, Evidence::Switcher),
            link(100, "acme", None, Evidence::LoginFile),
            link(150, "initech", Some("s1"), Evidence::Response),
        ]);
        let account = |at, session| {
            links
                .account_of(&request(at, session, None))
                .map(AccountId::as_str)
        };
        assert_eq!(account(99, "s2"), None);
        assert_eq!(account(199, "s2"), Some("anthropic/acme"));
        assert_eq!(account(200, "s2"), Some("anthropic/globex"));
        assert_eq!(account(250, "s1"), Some("anthropic/initech"));
        // The session's first request was made just before the answer named it.
        assert_eq!(account(149, "s1"), Some("anthropic/initech"));
        // Another login of the same machine is not the ordinary one.
        assert_eq!(links.account_of(&request(250, "s2", Some("desktop"))), None);
    }

    /// One that is older than this Pacer, and has changed its login with everybody since.
    #[test]
    fn what_a_session_did_long_before_it_was_heard_goes_by_the_login_of_that_time() {
        let hour = FIRST_ANSWER_MS;
        let day = 24 * hour;
        let of = |evidence: Evidence, at: i64| {
            let links = AccountLinks::new([
                link(day, "acme", None, Evidence::LoginFile),
                link(2 * day, "globex", None, Evidence::LoginFile),
                link(3 * day, "initech", Some("s1"), evidence),
            ]);
            let account = links.account_of(&request(at, "s1", None));
            account.map(|it| it.as_str().to_owned())
        };
        let of_heard = |at| of(Evidence::Response, at);
        assert_eq!(of_heard(day), Some("anthropic/acme".into()));
        assert_eq!(of_heard(2 * day), Some("anthropic/globex".into()));
        let last = 3 * day - hour;
        assert_eq!(of_heard(last - 1), Some("anthropic/globex".into()));
        assert_eq!(of_heard(last), Some("anthropic/initech".into()));
        // Where nobody knows of a login either, it is the only word there is.
        assert_eq!(of_heard(day - 1), Some("anthropic/initech".into()));
        // A session with a login of its own has had it from its beginning.
        for evidence in [Evidence::SessionRecord, Evidence::Person] {
            assert_eq!(of(evidence, day), Some("anthropic/initech".into()));
        }
    }

    /// A login that keeps its answers to itself: from then on nothing that was known of
    /// the session counts for its readings, until somebody names an account again.
    #[test]
    fn a_session_that_is_not_heard_any_more_has_no_account() {
        let s = || SessionId::new("s1");
        let unheard = |moments: &[i64]| {
            let moments = moments.iter().map(|at| UtcMs(*at));
            let all = moments.map(|at| (ProviderId::new("claude-code"), s(), at));
            all.collect::<Vec<_>>()
        };
        let links = AccountLinks::new([
            link(10, "globex", None, Evidence::LoginFile),
            link(100, "acme", Some("s1"), Evidence::Response),
            link(300, "acme", Some("s1"), Evidence::Response),
            link(500, "initech", None, Evidence::Switcher),
        ])
        .and_unheard(unheard(&[200, 250, 400]));
        let of = |links: &AccountLinks, at| {
            let reading = LimitReading {
                account: None,
                session: Some(s()),
                ..reading(at, 1.0)
            };
            let account = links.account_of_reading(&reading).map(AccountId::as_str);
            account.map(str::to_owned)
        };
        let acme = Some("anthropic/acme".to_owned());
        assert_eq!(of(&links, 199), acme);
        // Not the login either that the machine was on before the session was heard.
        assert_eq!([200, 299].map(|at| of(&links, at)), [None, None]);
        assert_eq!(of(&links, 300), acme);
        assert_eq!(of(&links, 400), None);
        // One that it was seen to move to since.
        assert_eq!(of(&links, 500), Some("anthropic/initech".into()));
        // What the session did is billed to the last one that was known.
        let billed = |at| links.account_of(&request(at, "s1", None));
        assert_eq!(billed(250).map(AccountId::as_str), Some("anthropic/acme"));

        // The first link counts for what came before it, if the session was not on a
        // login then that nobody heard.
        let first = || AccountLinks::new([link(100, "acme", Some("s1"), Evidence::Response)]);
        assert_eq!(of(&first(), 50), acme);
        assert_eq!(of(&first().and_unheard(unheard(&[40])), 50), None);
    }

    /// A login that somebody else has signed in to, and who that is comes later or never.
    #[test]
    fn nobody_is_known_from_a_link_without_an_account_on() {
        let nobody = |at| AccountLink {
            account: None,
            ..link(at, "", None, Evidence::LoginFile)
        };
        let acme = || link(100, "acme", None, Evidence::Switcher);
        let of = |links: &[AccountLink]| {
            let links = AccountLinks::new(links.iter().cloned());
            let of = |at| links.account_of(&request(at, "s", None)).cloned();
            [150, 250, 350].map(|at| of(at).map(|account| account.to_string()))
        };
        let [a, g] = ["acme", "globex"].map(|name| Some(format!("anthropic/{name}")));
        assert_eq!(of(&[acme(), nobody(200)]), [a.clone(), None, None]);
        let named = link(300, "globex", None, Evidence::LoginFile);
        let both = [nobody(300), acme(), nobody(200), named.clone()];
        assert_eq!(of(&both), [a, None, g]);

        // The name takes the place of none, whatever it is known by.
        let nobody = AccountLink {
            evidence: Evidence::Person,
            ..nobody(300)
        };
        assert_eq!(nobody.check(), Ok(()));
        let [nobody, named] = [nobody, named].map(Fact::from);
        assert_eq!(nobody.key(), named.key());
        assert_eq!(nobody.clone().merge(named.clone()), named);
        assert_eq!(named.clone().merge(nobody), named);
    }

    #[test]
    fn a_link_that_says_nothing_new_is_a_repeat() {
        let known = AccountLinks::new([
            link(10, "acme", Some("s1"), Evidence::Switcher),
            link(20, "globex", Some("s1"), Evidence::Response),
        ]);
        let repeats = |at, account, session, evidence| {
            known.repeats(&link(at, account, Some(session), evidence))
        };
        assert!(repeats(30, "globex", "s1", Evidence::Response));
        assert!(repeats(30, "globex", "s1", Evidence::ResetTime));
        assert!(repeats(15, "acme", "s1", Evidence::Switcher));
        // Another account, better evidence, an earlier time, another session, the login.
        assert!(!repeats(30, "acme", "s1", Evidence::Response));
        assert!(!repeats(15, "acme", "s1", Evidence::Response));
        assert!(!repeats(5, "acme", "s1", Evidence::Switcher));
        assert!(!repeats(30, "globex", "s2", Evidence::Response));
        assert!(!known.repeats(&link(30, "globex", None, Evidence::Response)));
    }

    #[test]
    fn better_evidence_wins_at_the_same_moment() {
        let said = Fact::from(link(1, "globex", Some("s"), Evidence::Response));
        let guessed = Fact::from(link(1, "acme", Some("s"), Evidence::ResetTime));
        assert_eq!(said.clone().merge(guessed.clone()), said);
        assert_eq!(guessed.merge(said.clone()), said);
    }

    #[test]
    fn two_machines_links_at_one_moment_resolve_the_same_either_way() {
        let here = link(1, "acme", Some("s"), Evidence::Response);
        let there = AccountLink {
            writer: WriterId::new("w2"),
            ..link(1, "globex", Some("s"), Evidence::Response)
        };
        let answer = |links: [AccountLink; 2]| {
            AccountLinks::new(links)
                .account_of(&request(5, "s", None))
                .cloned()
        };
        assert_eq!(answer([here.clone(), there.clone()]), answer([there, here]));
    }
}
