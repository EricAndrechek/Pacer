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
        /// The agent's own login file.
        LoginFile = "login_file",
        /// A tool that switches accounts.
        Switcher = "switcher",
        /// A limit's reset time matched one of this account's.
        ResetTime = "reset_time",
    }
}

/// From `at` on, the session or the login belonged to `account`.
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
    pub account: AccountId,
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
        named("account", self.account.as_str())
    }

    fn beats(&self, other: &Self) -> bool {
        (&self.evidence, spelled(self)) < (&other.evidence, spelled(other))
    }
}

/// Every link, arranged to answer whose a request was.
#[derive(Debug, Clone, Default)]
pub struct AccountLinks {
    sessions: BTreeMap<(ProviderId, SessionId), Vec<AccountLink>>,
    logins: BTreeMap<(ProviderId, WriterId, Option<LoginId>), Vec<AccountLink>>,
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

    /// The account a request belonged to. What is known about its session comes
    /// first, then its login; the latest link that is not after the request
    /// decides. `None` means unknown, and is shown as that.
    pub fn account_of(&self, request: &Request) -> Option<&AccountId> {
        let Request {
            provider,
            session,
            login,
            at,
            ..
        } = request;
        let (session, login) = (session.as_ref(), login.as_ref());
        self.find(provider, session, request.writers(), login, *at)
    }

    /// The account a reading names, else the one a request of its session or login
    /// would have had.
    pub fn account_of_reading<'a>(&'a self, reading: &'a LimitReading) -> Option<&'a AccountId> {
        let LimitReading {
            provider,
            session,
            login,
            at,
            ..
        } = reading;
        let (session, login) = (session.as_ref(), login.as_ref());
        let find = || self.find(provider, session, reading.writers(), login, *at);
        reading.account.as_ref().or_else(find)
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

    fn find<'w>(
        &self,
        provider: &ProviderId,
        session: Option<&SessionId>,
        mut writers: impl Iterator<Item = &'w WriterId>,
        login: Option<&LoginId>,
        at: UtcMs,
    ) -> Option<&AccountId> {
        let session = session.and_then(|id| {
            let links = self.sessions.get(&(provider.clone(), id.clone()))?;
            // A session's account is first learned from an answer, just after
            // its first request was made.
            latest(links, at).or_else(|| latest(links, links.first()?.at))
        });
        let login = || {
            writers.find_map(|writer| {
                let login = (provider.clone(), writer.clone(), login.cloned());
                latest(self.logins.get(&login)?, at)
            })
        };
        session.or_else(login).map(|link| &link.account)
    }
}

fn latest(links: &[AccountLink], at: UtcMs) -> Option<&AccountLink> {
    links[..links.partition_point(|link| link.at <= at)].last()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Fact, RequestId, SourceId, Tokens};

    fn link(at: i64, account: &str, session: Option<&str>, evidence: Evidence) -> AccountLink {
        AccountLink {
            provider: ProviderId::new("claude-code"),
            writer: WriterId::new("w1"),
            at: UtcMs(at),
            account: AccountId::in_realm("anthropic", account),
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
