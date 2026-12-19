//! Who was logged in, as links: from the spans the app wrote down, and from sessions it knew
//! to be on another login.

use std::collections::{BTreeMap, HashMap};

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
            provider: provider(),
            writer: writer.clone(),
            at,
            account: to.and_then(mac::account),
            session: None,
            login: None,
            evidence,
            plan: None,
            name: None,
            extras: Extras::default(),
        };
        if let Some(id) = to.filter(|_| link.account.is_some()) {
            link.name = self.names.get(id).cloned();
            if let Some((subscription, tier)) = self.plan(id, at) {
                mac::tell_plan(&mut link, subscription.clone(), tier.clone());
            }
        }
        mark(&mut link.extras);
        link
    }
}

/// Every link the old file gives, those of the login first.
pub struct Links {
    pub login: Vec<AccountLink>,
    /// Of sessions that were not on it.
    pub sessions: Vec<AccountLink>,
}

impl Links {
    pub fn read(old: &OldStore, writer: &WriterId) -> Result<Self> {
        let accounts = Accounts::read(old)?;
        let login = login(&spans(old)?, &accounts, writer);
        let sessions = sessions(old, &login, &accounts, writer)?;
        Ok(Self { login, sessions })
    }
}

/// Those of the ordinary login, as they began. One that ends as it begins was taken back.
fn spans(old: &OldStore) -> Result<Vec<Span>> {
    let mut spans = vec![];
    if !old.has(&ACTIVATIONS) {
        return Ok(spans);
    }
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
        let is_ordinary = filled(row, 4)?.is_none();
        if is_ordinary && to.is_none_or(|to| from < to) {
            spans.push(Span {
                from,
                to,
                account,
                source: filled(row, 3)?.unwrap_or_default(),
            });
        }
        Ok(true)
    })?;
    Ok(spans)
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
            None => accounts.link(None, at, Evidence::LoginFile, writer),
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

/// What the rows of one session say of whose it was.
struct Whose {
    first: UtcMs,
    account: Option<String>,
    /// They name more than one.
    differs: bool,
    /// Some of them were made while the login was somebody else's.
    is_elsewhere: bool,
}

fn sessions(
    old: &OldStore,
    login: &[AccountLink],
    accounts: &Accounts,
    writer: &WriterId,
) -> Result<Vec<AccountLink>> {
    let mut sessions: BTreeMap<String, Whose> = BTreeMap::new();
    // The same few names for every row.
    let mut ids: HashMap<String, Option<AccountId>> = HashMap::new();
    let columns = old.columns(&REQUESTS, &["ZSESSIONID", "ZSAMPLEDAT", "ZACCOUNTID"]);
    let sql = format!("SELECT {columns} FROM {}", REQUESTS.name);
    old.each(&sql, [], |row| {
        let (Some(session), Some(at)) = (filled(row, 0)?, time(row, 1)?) else {
            return Ok(true);
        };
        let account = filled(row, 2)?;
        let id = match &account {
            Some(name) => match ids.get(name) {
                Some(id) => id.as_ref(),
                None => ids
                    .entry(name.clone())
                    .or_insert_with(|| mac::account(name))
                    .as_ref(),
            },
            None => None,
        };
        let before = login.partition_point(|link| link.at <= at).checked_sub(1);
        let is_elsewhere = before.and_then(|last| login[last].account.as_ref()) != id;
        match sessions.get_mut(&session) {
            Some(whose) => {
                whose.first = whose.first.min(at);
                whose.differs |= whose.account != account;
                whose.is_elsewhere |= is_elsewhere;
            }
            None => {
                let whose = Whose {
                    first: at,
                    account,
                    differs: false,
                    is_elsewhere,
                };
                sessions.insert(session, whose);
            }
        }
        Ok(true)
    })?;
    let links = sessions
        .into_iter()
        .filter(|(_, whose)| whose.is_elsewhere && !whose.differs);
    let links = links.map(|(session, whose)| {
        let evidence = Evidence::from(IMPORTED.to_owned());
        let at = whose.first.max(UtcMs(0));
        let link = accounts.link(whose.account.as_deref(), at, evidence, writer);
        AccountLink {
            session: Some(SessionId::new(session)),
            ..link
        }
    });
    Ok(links.collect())
}
