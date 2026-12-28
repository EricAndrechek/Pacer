//! Which accounts there are, and which one is used now.

use std::collections::{BTreeMap, BTreeSet};

use pacer_domain::settings::{AccountName, SettingName, SettingValue};
use pacer_domain::{
    AccountId, AccountLink, Evidence, LoginsLeft, SessionId, UNDER_WAY_MS, UtcMs, WriterId,
};
use pacer_ports::{Store, StoreResult};

use crate::set_up::settings_here;

/// The earliest time a fact can have (`pacer-import-mac` gives it to what held "since ever").
const SINCE_EVER: UtcMs = UtcMs(0);

/// When an account was first and last heard of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Heard {
    pub first: UtcMs,
    pub last: UtcMs,
}

/// What is known of an account besides its id, the last that was said of each.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Described {
    pub name: Option<String>,
    pub plan: Option<String>,
    /// The words that its provider has for the plan, by their names.
    pub words: BTreeMap<&'static str, String>,
}

/// Of [`Described::words`], as far as anybody asks for them.
const WORDS: [&str; 2] = ["subscription_type", "rate_limit_tier"];

/// The account in use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Current {
    pub account: AccountId,
    /// From when on, if it is known because of who logged in. An answer also names its
    /// account, and says nothing of when that began.
    pub since: Option<UtcMs>,
}

#[derive(Debug, Clone, Default, PartialEq)]
enum Login {
    /// Nothing ever said anything of it.
    #[default]
    Unheard,
    /// Somebody who is not known, from then on.
    Nobody(UtcMs),
    Of(Current),
}

/// What a computer was signed in to, by its links in the order of their time.
#[derive(Debug, Clone, Default, PartialEq)]
struct Machine {
    /// The last login of this computer that is not one of several.
    login: Login,
    left: LoginsLeft<AccountId>,
}

impl Machine {
    fn signs_in(&mut self, link: &AccountLink) {
        let (account, at) = (link.account.clone(), link.at);
        let is_switch = link.evidence == Evidence::Switcher;
        self.left.signs_in(account.clone(), at, is_switch);
        self.login = match account {
            // A link that says the same again does not begin anything.
            Some(account) if matches!(&self.login, Login::Of(it) if it.account == account) => {
                return;
            }
            Some(account) => {
                let since = Some(at);
                Login::Of(Current { account, since })
            }
            None => Login::Nobody(at),
        };
    }
}

/// When the computer `here` left each login that it was on before and is not on now, as far as
/// `links` tell, which are all that there are.
pub fn logins_left(links: &[AccountLink], here: &WriterId, now: UtcMs) -> LoginsLeft<AccountId> {
    let is_its = |link: &&AccountLink| link.at <= now && is_of_machine(link, here);
    let mut links: Vec<_> = links.iter().filter(is_its).collect();
    links.sort_by_key(|link| link.at);
    let mut machine = Machine::default();
    for link in links {
        machine.signs_in(link);
    }
    machine.left
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct KnownAccounts {
    pub heard: BTreeMap<AccountId, Heard>,
    pub described: BTreeMap<AccountId, Described>,
    /// What the person calls them, which goes before what anybody else does.
    pub named: BTreeMap<AccountId, String>,
    machine: Machine,
    /// The last link of each session.
    sessions: BTreeMap<SessionId, (UtcMs, AccountId)>,
    /// Those that do not go along when the login of this computer changes.
    apart: BTreeSet<SessionId>,
    /// The one that was heard of last.
    last: Option<Current>,
}

/// Whether `link` tells who is logged in on the computer `here`, where that is one login
/// for all. That limits reset together tells whose a session is, not who logged in.
pub(crate) fn is_of_machine(link: &AccountLink, here: &WriterId) -> bool {
    let ordinary = link.session.is_none() && link.login.is_none();
    ordinary && link.writer == *here && link.evidence != Evidence::ResetTime
}

/// Whether `link` is of a session that never was on the login of the computer, such as one
/// of a program that signs in by itself.
pub(crate) fn is_apart(link: &AccountLink) -> bool {
    link.session.is_some() && link.evidence == Evidence::SessionRecord
}

impl KnownAccounts {
    pub fn read(store: &dyn Store, now: UtcMs) -> StoreResult<Self> {
        Self::read_with(store, &store.account_links()?.value, now)
    }

    /// The same, with what [`pacer_ports::Views::account_links`] says: all of them, which only
    /// a write changes, and whoever asks often keeps until then.
    pub fn read_with(store: &dyn Store, links: &[AccountLink], now: UtcMs) -> StoreResult<Self> {
        let mut known = Self::default();
        // Or a wrong clock would be right for good.
        let mut links: Vec<&AccountLink> = links.iter().filter(|link| link.at <= now).collect();
        links.sort_by_key(|link| link.at);
        for link in links {
            let is_of_machine = is_of_machine(link, store.id());
            let at = link.at;
            if is_apart(link) {
                known.apart.extend(link.session.clone());
            }
            let Some(account) = link.account.clone() else {
                match &link.session {
                    Some(session) => drop(known.sessions.remove(session)),
                    None if is_of_machine => known.machine.signs_in(link),
                    None => {}
                }
                continue;
            };
            known.describe(link, &account);
            known.hear(&account, at);
            if let Some(session) = link.session.clone() {
                known.sessions.insert(session, (at, account));
            } else if is_of_machine {
                known.machine.signs_in(link);
            }
        }
        for reading in store.latest_limits(None, now)?.value {
            if let Some(account) = &reading.account {
                known.hear(account, reading.at);
            }
        }
        let last = known.heard.iter().max_by_key(|(_, heard)| heard.last);
        known.last = last.map(|(account, _)| Current {
            account: account.clone(),
            since: None,
        });
        for (name, change) in settings_here(store)? {
            if let (SettingName::AccountName(account), Some(value)) = (name, change.value)
                && let Ok(said) = AccountName::read(&value)
            {
                known.named.insert(account, said.name);
            }
        }
        Ok(known)
    }

    fn describe(&mut self, link: &AccountLink, account: &AccountId) {
        let words = WORDS.iter().filter_map(|name| {
            let word = link.extras.get(&link.provider, name)?.as_str()?;
            Some((*name, word.to_owned()))
        });
        let words: Vec<_> = words.collect();
        if link.name.is_none() && link.plan.is_none() && words.is_empty() {
            return;
        }
        let described = self.described.entry(account.clone()).or_default();
        for (known, said) in [
            (&mut described.name, &link.name),
            (&mut described.plan, &link.plan),
        ] {
            if said.is_some() {
                known.clone_from(said);
            }
        }
        described.words.extend(words);
    }

    fn hear(&mut self, account: &AccountId, at: UtcMs) {
        let heard = self.heard.entry(account.clone());
        let heard = heard.or_insert(Heard {
            first: at,
            last: at,
        });
        // A link at `SINCE_EVER` is the old app's account that a person chose by hand for
        // everything before. It says whose the past
        // was, not that the account was heard of then; the first that was is a later time.
        heard.first = match (heard.first, at) {
            (SINCE_EVER, at) => at,
            (first, SINCE_EVER) => first,
            (first, at) => first.min(at),
        };
        heard.last = heard.last.max(at);
    }

    /// What to call it, where anybody said anything.
    pub fn name(&self, account: &AccountId) -> Option<&str> {
        let observed = || Some(whose(self.described.get(account)?.name.as_ref()?));
        let given = self.named.get(account).map(String::as_str);
        given.or_else(observed)
    }

    /// Whose a new session would be: the one that is logged in. While nothing says that
    /// anybody is, the one that answered last.
    pub fn current(&self) -> Option<&Current> {
        match &self.machine.login {
            Login::Of(login) => Some(login),
            Login::Nobody(_) => None,
            Login::Unheard => self.last.as_ref(),
        }
    }

    /// Since when somebody is logged in of whom nobody knows who it is.
    pub fn unknown_since(&self) -> Option<UtcMs> {
        match self.machine.login {
            Login::Nobody(since) => Some(since),
            Login::Of(_) | Login::Unheard => None,
        }
    }

    /// Whether `session` has a login of its own that some program keeps, as Claude Desktop
    /// does, and is not on the login of the computer.
    pub fn is_apart(&self, session: &SessionId) -> bool {
        self.apart.contains(session)
    }

    /// Whose the next request of `session` would be. One on the ordinary login goes
    /// along when that changes. One whose last answer was another account's has a login
    /// of its own, unless that was the computer's until just before it ([`UNDER_WAY_MS`]).
    pub fn current_of(&self, session: &SessionId) -> Option<Current> {
        let own = self.sessions.get(session);
        let its_own = || {
            own.map(|(_, account)| Current {
                account: account.clone(),
                since: None,
            })
        };
        if self.apart.contains(session) {
            return its_own();
        }
        let is_newer = |since: UtcMs| own.is_none_or(|(at, _)| since > *at);
        let is_late = own.is_some_and(|(at, account)| {
            let left = self.machine.left.left(account);
            left.is_some_and(|left| (left.0..=left.0 + UNDER_WAY_MS).contains(&at.0))
        });
        match (&self.machine.login, own) {
            (Login::Nobody(since), _) if is_newer(*since) => return None,
            (Login::Of(login), None) => return Some(login.clone()),
            (Login::Of(login), Some((_, account)))
                if login.account == *account || is_late || login.since.is_some_and(is_newer) =>
            {
                return Some(login.clone());
            }
            _ => {}
        }
        its_own()
    }
}

/// An organization that only one person is in is called `<address>'s Organization` by nobody but
/// its provider. The address alone says the same, and is what a list has room for. Not only what
/// is before its @, which several accounts of one person have in common.
fn whose(organization: &str) -> &str {
    let mut ends = ["'s Organization", "\u{2019}s Organization"].into_iter();
    let whose = ends.find_map(|end| organization.strip_suffix(end));
    let is_address = |it: &&str| it.contains('@') && !it.contains(char::is_whitespace);
    whose.filter(is_address).unwrap_or(organization)
}

#[cfg(test)]
mod tests {
    use pacer_domain::{Extras, Fact, LoginId, ProviderId};
    use pacer_ports::testing::{FlatRules, MemoryStore};
    use pacer_ports::{Batch, WriterRole};

    use super::*;

    fn account(name: &str) -> AccountId {
        AccountId::in_realm("acme", name)
    }

    /// At a time, whose it was: a session's, a named login's, or the ordinary one's.
    fn known(links: &[(i64, &str, Option<&str>, Option<&str>)], now: i64) -> KnownAccounts {
        let store = MemoryStore::default();
        let link = |(at, whose, session, login): &(i64, &str, Option<&str>, Option<&str>)| {
            Fact::from(AccountLink {
                provider: ProviderId::new("agent"),
                writer: store.id().clone(),
                at: UtcMs(*at),
                account: (!whose.is_empty()).then(|| account(whose)),
                session: session.map(SessionId::new),
                login: login.map(LoginId::new),
                evidence: Evidence::Response,
                plan: None,
                name: None,
                extras: Extras::default(),
            })
        };
        let batch = Batch {
            facts: links.iter().map(link).collect(),
            ..Batch::default()
        };
        let mut ledger = store.writer(WriterRole::Command).unwrap();
        ledger.apply(batch, &FlatRules::default()).unwrap();
        drop(ledger);
        KnownAccounts::read(&store, UtcMs(now)).unwrap()
    }

    fn since(name: &str, since: Option<i64>) -> Option<Current> {
        Some(Current {
            account: account(name),
            since: since.map(UtcMs),
        })
    }

    #[test]
    fn who_is_logged_in_is_the_current_one_else_who_answered_last() {
        let answered = [(1, "one", Some("s1"), None), (3, "two", Some("s2"), None)];
        let known_now = known(&answered, 9);
        assert_eq!(known_now.current().cloned(), since("two", None));
        assert_eq!(known(&answered, 2).current().cloned(), since("one", None));
        let heard = Heard {
            first: UtcMs(1),
            last: UtcMs(1),
        };
        assert_eq!(known_now.heard[&account("one")], heard);

        let logins = [
            (1, "one", None, None),
            (2, "one", None, None),
            (3, "two", Some("s2"), None),
            (4, "three", None, Some("work")),
        ];
        assert_eq!(known(&logins, 9).current().cloned(), since("one", Some(1)));
        assert_eq!(known(&[], 9).current(), None);
    }

    #[test]
    fn what_was_said_last_describes_an_account() {
        let mut known = KnownAccounts::default();
        let link = |plan: Option<&str>, name: Option<&str>, word: Option<&str>| {
            let mut link = AccountLink {
                provider: ProviderId::new("agent"),
                writer: WriterId::new("w"),
                at: UtcMs(1),
                account: Some(account("one")),
                session: None,
                login: None,
                evidence: Evidence::LoginFile,
                plan: plan.map(str::to_owned),
                name: name.map(str::to_owned),
                extras: Extras::default(),
            };
            if let Some(word) = word {
                link.extras.set(&link.provider, WORDS[0], word.into());
            }
            link
        };
        let one = account("one");
        known.describe(&link(None, None, None), &one);
        assert!(known.described.is_empty());
        known.describe(&link(Some("Small"), Some("Acme"), Some("small")), &one);
        known.describe(&link(Some("Large"), None, None), &one);
        let expected = Described {
            name: Some("Acme".into()),
            plan: Some("Large".into()),
            words: [(WORDS[0], "small".to_owned())].into(),
        };
        assert_eq!(known.described[&account("one")], expected);
    }

    #[test]
    fn an_organization_that_is_only_somebodys_goes_by_the_address() {
        let address = "ann@acme.example";
        for organization in [
            "ann@acme.example's Organization",
            "ann@acme.example’s Organization",
        ] {
            assert_eq!(whose(organization), address);
        }
        for organization in [
            address,
            "Acme",
            // Somebody typed this.
            "Ann's Organization",
            "Ann at ann@acme.example's Organization",
            "ann@acme.example's Organization of Two",
            "'s Organization",
        ] {
            assert_eq!(whose(organization), organization);
        }
        let one = account("one");
        let mut known = KnownAccounts::default();
        let name = Some("ann@acme.example's Organization".to_owned());
        known.described.entry(one.clone()).or_default().name = name;
        assert_eq!(known.name(&one), Some(address));
        // And what somebody typed for it goes before, whatever it is.
        let typed = "Ann@home's Organization";
        known.named.insert(one.clone(), typed.to_owned());
        assert_eq!(known.name(&one), Some(typed));
    }

    #[test]
    fn a_session_follows_a_login_that_came_after_its_last_answer() {
        let after = |ms| 3 + UNDER_WAY_MS + ms;
        let links = [
            (1, "one", None, None),
            (2, "one", Some("early"), None),
            (3, "two", None, None),
            // The request can have been on its way while the login changed.
            (4, "one", Some("late"), None),
            (5, "two", Some("same"), None),
            (after(0), "one", Some("as late as can be"), None),
            (after(1), "one", Some("stayed"), None),
            (after(1), "three", Some("its own"), None),
        ];
        let known = known(&links, after(9));
        let of = |session| known.current_of(&SessionId::new(session));
        assert_eq!(of("early"), since("two", Some(3)));
        assert_eq!(of("late"), since("two", Some(3)));
        assert_eq!(of("as late as can be"), since("two", Some(3)));
        assert_eq!(of("stayed"), since("one", None));
        assert_eq!(of("its own"), since("three", None));
        assert_eq!(of("same"), since("two", Some(3)));
        assert_eq!(of("never heard of"), since("two", Some(3)));
    }

    /// There and back, and on to a third.
    #[test]
    fn a_late_answer_is_of_no_login_that_was_left_just_before_it() {
        let of = |then: &[(i64, &str)], session| {
            let mut links = vec![(1, "one", None, None)];
            links.extend(then.iter().map(|(at, to)| (*at, *to, None, None)));
            links.push(session);
            links.sort_by_key(|link| link.0);
            known(&links, 9 + UNDER_WAY_MS).current_of(&SessionId::new("its"))
        };
        let its = |at, whose| (at, whose, Some("its"), None);
        let back = [(3, "two"), (5, "one")];
        assert_eq!(of(&back, its(6, "two")), since("one", Some(5)));
        assert_eq!(of(&back, its(6, "one")), since("one", Some(5)));
        let on = [(3, "two"), (5, "three")];
        assert_eq!(of(&on, its(6, "two")), since("three", Some(5)));
        assert_eq!(of(&on, its(6, "one")), since("three", Some(5)));
        let stayed = its(4 + UNDER_WAY_MS, "one");
        assert_eq!(of(&on, stayed), since("one", None));
    }

    /// The inbox asks when an answer of an account says that a session stayed there.
    #[test]
    fn the_login_before_the_first_switch_was_left_at_that_switch() {
        let here = WriterId::new("here");
        let left = |links: &[(i64, &str, Evidence)], of: &str| {
            let link = |(at, whose, evidence): &(i64, &str, Evidence)| AccountLink {
                provider: ProviderId::new("agent"),
                writer: here.clone(),
                at: UtcMs(*at),
                account: (!whose.is_empty()).then(|| account(whose)),
                session: None,
                login: None,
                evidence: evidence.clone(),
                plan: None,
                name: None,
                extras: Extras::default(),
            };
            let links: Vec<_> = links.iter().map(link).collect();
            let left = logins_left(&links, &here, UtcMs(2 * UNDER_WAY_MS)).left(&account(of));
            left.map(|at| at.0)
        };
        let (switched, read) = (Evidence::Switcher, Evidence::LoginFile);
        let first = [(3, "two", switched.clone())];
        assert_eq!((left(&first, "one"), left(&first, "two")), (Some(3), None));
        assert_eq!(left(&[(3, "two", read.clone())], "one"), None);
        // First the login, then the log.
        let both = [(3, "two", read.clone()), (4, "two", switched.clone())];
        assert_eq!(left(&both, "one"), Some(4));
        // Of the one that was there before the name is known, and another one never was there.
        let on = [first[0].clone(), (5, "three", switched.clone())];
        assert_eq!((left(&on, "two"), left(&on, "one")), (Some(5), Some(3)));
        let known = [(1, "one", read.clone()), (5, "three", switched.clone())];
        assert_eq!((left(&known, "one"), left(&known, "two")), (Some(5), None));
        // While nobody knows who is there, and after: in a moment without a name it was no other.
        let gone = [known[0].clone(), (4, "", read.clone())];
        assert_eq!((left(&gone, "one"), left(&gone, "two")), (Some(4), None));
        let after = |ms: i64, to| {
            let mut gone = gone.to_vec();
            gone.extend([(4 + ms, to, read.clone()), (5 + ms, to, switched.clone())]);
            (left(&gone, "one"), left(&gone, "two"))
        };
        let long = UNDER_WAY_MS + 1;
        assert_eq!(after(UNDER_WAY_MS, "three"), (Some(4), None));
        assert_eq!(after(long, "three"), (Some(5 + long), Some(5 + long)));
        assert_eq!(after(1, "one"), (None, None));
        assert_eq!(after(long, "one"), (None, Some(5 + long)));
        assert_eq!(left(&[], "one"), None);
    }

    /// Claude Desktop's: who signs in to Claude Code since then changes nothing.
    #[test]
    fn a_session_with_a_login_of_its_own_stays_on_it() {
        let store = MemoryStore::default();
        let link = |at, whose: &str, session: Option<&str>, evidence| AccountLink {
            provider: ProviderId::new("agent"),
            writer: store.id().clone(),
            at: UtcMs(at),
            account: (!whose.is_empty()).then(|| account(whose)),
            session: session.map(SessionId::new),
            login: None,
            evidence,
            plan: None,
            name: None,
            extras: Extras::default(),
        };
        let batch = Batch {
            facts: vec![
                link(1, "one", None, Evidence::LoginFile).into(),
                link(2, "one", Some("its"), Evidence::SessionRecord).into(),
                link(2, "", Some("nobodys"), Evidence::SessionRecord).into(),
                link(3, "two", None, Evidence::LoginFile).into(),
            ],
            ..Batch::default()
        };
        let mut ledger = store.writer(WriterRole::Command).unwrap();
        ledger.apply(batch, &FlatRules::default()).unwrap();
        drop(ledger);
        let known = KnownAccounts::read(&store, UtcMs(9)).unwrap();
        let of = |session| known.current_of(&SessionId::new(session));
        assert_eq!(of("its"), since("one", None));
        assert_eq!(of("nobodys"), None);
        assert_eq!(of("another"), since("two", Some(3)));
    }

    #[test]
    fn somebody_who_is_not_known_is_not_the_one_before() {
        let mut links = vec![
            (1, "one", None, None),
            (2, "one", Some("early"), None),
            (3, "", None, None),
            (4, "one", Some("late"), None),
        ];
        let of = |known: &KnownAccounts, session| known.current_of(&SessionId::new(session));
        let nobody = known(&links, 9);
        assert_eq!(nobody.current(), None);
        assert_eq!(of(&nobody, "early"), None);
        assert_eq!(of(&nobody, "never heard of"), None);
        assert_eq!(of(&nobody, "late"), since("one", None));
        links.push((5, "one", None, None));
        assert_eq!(known(&links, 9).current().cloned(), since("one", Some(5)));
    }

    #[test]
    fn a_choice_since_ever_is_no_time_the_account_was_heard_of() {
        let heard = |first, last| Heard {
            first: UtcMs(first),
            last: UtcMs(last),
        };
        let before_and_after = [
            (0, "one", None, None),
            (5, "one", None, None),
            (7, "one", None, None),
        ];
        assert_eq!(
            known(&before_and_after, 9).heard[&account("one")],
            heard(5, 7)
        );
        let after_and_before = [(5, "one", None, None), (0, "one", None, None)];
        assert_eq!(
            known(&after_and_before, 9).heard[&account("one")],
            heard(5, 5)
        );
        // Never heard of at any other time, it is still known, from then.
        assert_eq!(
            known(&[(0, "one", None, None)], 9).heard[&account("one")],
            heard(0, 0)
        );
    }
}
