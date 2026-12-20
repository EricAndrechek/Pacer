//! Who was logged in, as links: from the spans the app wrote down, and from sessions it knew
//! to be on another login.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use pacer_domain::{AccountId, AccountLink, Evidence, Extras, SessionId, UtcMs, WriterId};
use pacer_source_claude::{mac, provider};

use crate::error::Result;
use crate::old::{ACCOUNTS, ACTIVATIONS, OldStore, PLANS, REQUESTS, filled, time};
use crate::{mark, say};

/// What the app had worked out itself, and nobody saw.
const IMPORTED: &str = "imported";

struct Span {
    from: UtcMs,
    to: Option<UtcMs>,
    account: String,
    /// The app's word for how it knew.
    source: String,
}

impl Span {
    fn holds(&self, at: UtcMs) -> bool {
        self.from <= at && self.to.is_none_or(|to| at < to)
    }

    fn evidence(&self) -> Evidence {
        match self.source.as_str() {
            "observed" | "credential" | "external" => Evidence::LoginFile,
            "manual" => Evidence::Person,
            _ => Evidence::from(IMPORTED.to_owned()),
        }
    }
}

type Plan = (Option<String>, Option<String>);

/// What the app knew of its accounts.
struct Accounts {
    /// What their organizations are called.
    names: HashMap<String, String>,
    /// The plan of each, and since when it was known, in time order.
    plans: HashMap<String, Vec<(UtcMs, Plan)>>,
}

impl Accounts {
    fn read(old: &OldStore) -> Result<Self> {
        let mut names = HashMap::new();
        if old.has(&ACCOUNTS) {
            let columns = old.columns(&ACCOUNTS, &["ZID", "ZORGANIZATIONNAME"]);
            let sql = format!("SELECT {columns} FROM {}", ACCOUNTS.name);
            old.each(&sql, [], |row| {
                if let (Some(id), Some(name)) = (filled(row, 0)?, filled(row, 1)?) {
                    names.insert(id, name);
                }
                Ok(true)
            })?;
        }
        let mut plans: HashMap<_, Vec<_>> = HashMap::new();
        if old.has(&PLANS) {
            let names = [
                "ZOBSERVEDAT",
                "ZACCOUNTID",
                "ZSUBSCRIPTIONTYPE",
                "ZRATELIMITTIER",
            ];
            let columns = old.columns(&PLANS, &names);
            let sql = format!("SELECT {columns} FROM {} ORDER BY 1, Z_PK", PLANS.name);
            old.each(&sql, [], |row| {
                if let (Some(at), Some(id)) = (time(row, 0)?, filled(row, 1)?) {
                    let plan = (filled(row, 2)?, filled(row, 3)?);
                    plans.entry(id).or_default().push((at, plan));
                }
                Ok(true)
            })?;
        }
        Ok(Self { names, plans })
    }

    fn plan(&self, account: &str, at: UtcMs) -> Option<&Plan> {
        let plans = self.plans.get(account)?;
        let known = plans.partition_point(|(from, _)| *from <= at);
        known.checked_sub(1).map(|last| &plans[last].1)
    }

    /// A link to an account of the app's, or to nobody.
    fn link(
        &self,
        to: Option<&str>,
        at: UtcMs,
        evidence: Evidence,
        writer: &WriterId,
    ) -> AccountLink {
        let mut link = AccountLink {
            account: to.and_then(mac::account),
            evidence,
            ..nobody(at, writer)
        };
        if let Some(id) = to.filter(|_| link.account.is_some()) {
            link.name = self.names.get(id).cloned();
            if let Some((subscription, tier)) = self.plan(id, at) {
                mac::tell_plan(&mut link, subscription.clone(), tier.clone());
            }
        }
        link
    }
}

/// That nobody is known to have been logged in.
pub fn nobody(at: UtcMs, writer: &WriterId) -> AccountLink {
    let mut link = AccountLink {
        provider: provider(),
        writer: writer.clone(),
        at,
        account: None,
        session: None,
        login: None,
        evidence: Evidence::LoginFile,
        plan: None,
        name: None,
        extras: Extras::default(),
    };
    mark(&mut link.extras);
    link
}

/// Every link the old file gives, those of the login first.
pub struct Links {
    pub login: Vec<AccountLink>,
    /// Of sessions that were not on it.
    pub sessions: Vec<AccountLink>,
    /// The first and the last moment that the file can speak of, if it knows of any login. An
    /// older copy of it knows nothing of what came later.
    pub covers: Option<(UtcMs, UtcMs)>,
}

impl Links {
    pub fn read(old: &OldStore, writer: &WriterId) -> Result<Self> {
        let accounts = Accounts::read(old)?;
        let spans = Spans::read(old)?;
        let login = login(&spans.ordinary, &accounts, writer);
        let sessions = sessions(old, &login, &spans, &accounts, writer)?;
        Ok(Self {
            login,
            sessions,
            covers: spans.since.zip(old.until()?),
        })
    }
}

#[derive(Default)]
struct Spans {
    /// Those of the ordinary login, as they began. One that ends as it begins was taken back.
    ordinary: Vec<Span>,
    /// When the first of those began, be it one that was taken back.
    since: Option<UtcMs>,
    /// Whose logins were used in a profile of their own. `None` when the file cannot say.
    in_profiles: Option<BTreeSet<String>>,
}

impl Spans {
    /// How the app knew that a session was not on the ordinary login. It had two ways: the
    /// record that Claude Desktop keeps of its sessions, and the profile that a transcript
    /// is in. Of an account that had no profile it was the first.
    fn evidence(&self, whose: &Whose) -> Evidence {
        let has_none = |account: &String| {
            let in_profiles = self.in_profiles.as_ref();
            in_profiles.is_some_and(|all| !all.contains(account))
        };
        let account = whose.account.as_ref().map(|(name, _)| name);
        if whose.is_of_an_agent || account.is_some_and(has_none) {
            Evidence::SessionRecord
        } else {
            Evidence::from(IMPORTED.to_owned())
        }
    }

    fn read(old: &OldStore) -> Result<Self> {
        if !old.has(&ACTIVATIONS) {
            return Ok(Self::default());
        }
        let (mut spans, mut since) = (vec![], None);
        let mut in_profiles = BTreeSet::new();
        let names = [
            "ZSTARTEDAT",
            "ZENDEDAT",
            "ZACCOUNTID",
            "ZSOURCE",
            "ZROOTPATH",
        ];
        let columns = old.columns(&ACTIVATIONS, &names);
        let sql = format!(
            "SELECT {columns} FROM {} ORDER BY 1, Z_PK",
            ACTIVATIONS.name
        );
        old.each(&sql, [], |row| {
            let (Some(from), Some(account)) = (time(row, 0)?, filled(row, 2)?) else {
                return Ok(true);
            };
            // The app's "since ever" is long before any date that a fact can have.
            let within = |at: UtcMs| at.max(UtcMs(0));
            let (from, to) = (within(from), time(row, 1)?.map(within));
            if filled(row, 4)?.is_some() {
                in_profiles.insert(account);
                return Ok(true);
            }
            since.get_or_insert(from);
            if to.is_none_or(|to| from < to) {
                spans.push(Span {
                    from,
                    to,
                    account,
                    source: filled(row, 3)?.unwrap_or_default(),
                });
            }
            Ok(true)
        })?;
        Ok(Self {
            ordinary: spans,
            since,
            in_profiles: old
                .can_say(&ACTIVATIONS, "ZROOTPATH")
                .then_some(in_profiles),
        })
    }
}

/// A link wherever who is logged in, or their plan, is not what it was before.
fn login(spans: &[Span], accounts: &Accounts, writer: &WriterId) -> Vec<AccountLink> {
    let ends = spans.iter().filter_map(|span| span.to);
    let mut moments: Vec<_> = spans.iter().map(|span| span.from).chain(ends).collect();
    moments.extend(accounts.plans.values().flatten().map(|(at, _)| *at));
    moments.sort_unstable();
    moments.dedup();

    let mut links: Vec<AccountLink> = vec![];
    // The spans that have begun, so that a long history is not gone through for each moment.
    let (mut begun, mut open): (usize, Vec<&Span>) = (0, vec![]);
    for at in moments {
        while let Some(span) = spans.get(begun).filter(|span| span.from <= at) {
            open.push(span);
            begun += 1;
        }
        open.retain(|span| span.holds(at));
        let link = match open.last() {
            Some(span) => {
                let mut link = accounts.link(Some(&span.account), at, span.evidence(), writer);
                say(&mut link.extras, "source", span.source.as_str().into());
                link
            }
            // Nobody was said to be: that is all there is to know of it.
            None => nobody(at, writer),
        };
        let says_more = match links.last() {
            Some(last) => last.account != link.account || last.plan != link.plan,
            None => link.account.is_some(),
        };
        if says_more {
            links.push(link);
        }
    }
    links
}

/// How long the login has to have been somebody else's before a request proves that its session
/// was not on it. Claude Code goes on with the login it had for a while after another one
/// signed in, and the app learned of that up to some minutes late: in a real file, sessions
/// that did follow the login disagreed with it for up to a quarter of an hour after a change.
/// Of those that never agreed with it, each had a request more than an hour after one.
const FOR_SURE_MS: i64 = 60 * 60 * 1000;

/// What the rows of one session say of whose it was.
struct Whose {
    first: UtcMs,
    account: Option<(String, AccountId)>,
    /// They name more than one, or one and nobody.
    differs: bool,
    /// Some of them were made by whoever was logged in.
    follows: bool,
    /// Some of them were made long after somebody else had signed in.
    is_sure: bool,
    /// Claude Desktop's agents sign in by themselves, also where that is the same account.
    is_of_an_agent: bool,
}

impl Whose {
    /// A link is for good, and stands for all that its session does. So one request that looks
    /// as if it was somebody else's is not enough, and that the app did not know whose they
    /// were says nothing of the login.
    fn was_elsewhere(&self) -> bool {
        self.account.is_some() && !self.follows && self.is_sure
    }
}

/// Since when it has been the same account, for each link of the login.
fn signed_in(login: &[AccountLink]) -> Vec<UtcMs> {
    let mut since: Vec<UtcMs> = Vec::with_capacity(login.len());
    for (index, link) in login.iter().enumerate() {
        let before = index.checked_sub(1).map(|before| &login[before]);
        since.push(match (before, since.last()) {
            (Some(before), Some(since)) if before.account == link.account => *since,
            _ => link.at,
        });
    }
    since
}

fn sessions(
    old: &OldStore,
    login: &[AccountLink],
    spans: &Spans,
    accounts: &Accounts,
    writer: &WriterId,
) -> Result<Vec<AccountLink>> {
    let since = signed_in(login);
    let mut sessions: BTreeMap<String, Whose> = BTreeMap::new();
    // The same few names for every row.
    let mut ids: HashMap<String, Option<AccountId>> = HashMap::new();
    let columns = old.columns(
        &REQUESTS,
        &["ZSESSIONID", "ZSAMPLEDAT", "ZACCOUNTID", "ZPROJECTPATH"],
    );
    let sql = format!("SELECT {columns} FROM {}", REQUESTS.name);
    old.each(&sql, [], |row| {
        let (Some(session), Some(at)) = (filled(row, 0)?, time(row, 1)?) else {
            return Ok(true);
        };
        let name = filled(row, 2)?;
        let id = name.as_ref().and_then(|name| match ids.get(name) {
            Some(id) => id.clone(),
            None => {
                let id = mac::account(name);
                ids.insert(name.clone(), id.clone());
                id
            }
        });
        let before = login.partition_point(|link| link.at <= at).checked_sub(1);
        let follows = before.and_then(|last| login[last].account.as_ref()) == id.as_ref();
        // From before any login that the app knew of, there is none that it could follow.
        let is_sure = !follows && before.is_none_or(|last| at.0 - since[last].0 >= FOR_SURE_MS);
        let is_of_an_agent = filled(row, 3)?.is_some_and(|project| mac::is_of_an_agent(&project));
        let account = name.zip(id);
        let whose = sessions.entry(session).or_insert_with(|| Whose {
            first: at,
            account: account.clone(),
            differs: false,
            follows: false,
            is_sure: false,
            is_of_an_agent: false,
        });
        whose.first = whose.first.min(at);
        let ids = [&whose.account, &account].map(|it| it.as_ref().map(|(_, id)| id));
        whose.differs |= ids[0] != ids[1];
        whose.follows |= follows;
        whose.is_sure |= is_sure;
        whose.is_of_an_agent |= is_of_an_agent;
        Ok(true)
    })?;
    let links = sessions
        .into_iter()
        .filter(|(_, whose)| (whose.was_elsewhere() || whose.is_of_an_agent) && !whose.differs);
    let links = links.map(|(session, whose)| {
        let evidence = spans.evidence(&whose);
        let at = whose.first.max(UtcMs(0));
        let account = whose.account.as_ref().map(|(name, _)| name.as_str());
        let link = accounts.link(account, at, evidence, writer);
        AccountLink {
            session: Some(SessionId::new(session)),
            ..link
        }
    });
    Ok(links.collect())
}
