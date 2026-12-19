//! Who last said how much of the limits is used, account by account.

use std::collections::BTreeMap;

use pacer_api::public_id;
use pacer_domain::{AccountId, UtcMs};
use pacer_engine::limits::{LimitNow, Owners, limits_now};
use pacer_ports::{StoreResult, Views};
use pacer_source_claude::{Last, Outcome};
use serde::Serialize;

use super::{Check, keychain};
use crate::gate::short;
use crate::online::{self, KeychainUse, Thing, ago};
use crate::open::Pacer;
use crate::setup::{ANSWERS_ARE_KEPT, Claude, Here, Record, heard, is_silent};

const ABOUT: &str = "limits";

/// After this long without a word an account is one that is not used here now.
const RECENT_MS: i64 = 7 * 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    /// The first eight characters of its id, as `pacer accounts` has it. `None` for limits that nobody knows the
    /// account of.
    pub name: Option<String>,
    /// When each source last told a limit, in milliseconds since 1970.
    pub sources: BTreeMap<String, i64>,
    /// When it was last heard of, with a limit or without.
    pub heard_at: i64,
}

pub fn look(
    pacer: Option<&Pacer>,
    claude: &Claude,
    record: Option<&Record>,
    now: UtcMs,
    checks: &mut Vec<Check>,
) -> Vec<Account> {
    let Some(pacer) = pacer else { return vec![] };
    let found = match read(pacer, now) {
        Ok(found) => found,
        Err(error) => {
            checks.push(Check::unknown(
                ABOUT,
                format!("They cannot be read: {error}."),
            ));
            return vec![];
        }
    };
    let since = record.and_then(|record| record.readings_since);
    let before = checks.len();
    let heard = heard(pacer.store.as_ref(), now);
    if let Some(since) = since
        && is_silent(&claude.used, UtcMs(since), heard, now)
        && claude.obstacles.is_empty()
    {
        checks.push(
            Check::todo(
                ABOUT,
                "Claude Code answered in a session that began after setup, and nothing came of \
                 it. In safe mode plugins do not run; if this was none, let the statusline \
                 report.",
            )
            .run("pacer setup --statusline"),
        );
    }
    for account in &found.accounts {
        if now.0 - account.heard_at < RECENT_MS {
            checks.push(check(account, &found.limits, now));
        }
    }
    let is_recent = |at: UtcMs| now.0 - at.0 < RECENT_MS;
    if heard.is_some_and(|heard| heard.answers_are_kept && is_recent(heard.at)) {
        checks.push(Check::note(ABOUT, ANSWERS_ARE_KEPT.join(" ")));
    }
    if checks.len() == before {
        let is_waiting = since.is_some_and(|since| {
            let answered = claude.used.iter().any(|used| used.at.0 > since);
            let begun = claude.used.iter().any(|used| used.began.0 > since);
            answered && !begun
        });
        checks.push(Check::note(
            ABOUT,
            if is_waiting {
                "None yet: the sessions that are open began before setup. The next one reports."
            } else {
                "None lately. They come with Claude Code's next answer."
            },
        ));
    }
    found.accounts
}

/// The last question that the daemon asked with each login, if nothing came of it, and
/// whether it may have the one in a Mac's keychain.
pub fn asked(here: &Here, pacer: Option<&Pacer>, now: UtcMs, checks: &mut Vec<Check>) {
    let Some(pacer) = pacer.filter(|_| online::CAN) else {
        return;
    };
    let store = pacer.store.as_ref();
    let logins = Thing::Limits.is_on(store);
    let logins = logins.then(|| online::logins_here(&here.places, Some(store), now));
    for login in logins.iter().flatten() {
        checks.extend(login.last.and_then(|last| unanswered(last, now)));
    }
    let reads = KeychainUse::find(&here.places, Some(store));
    checks.extend(reads.map(|reads| keychain::check(reads, logins.as_deref())));
}

/// A note each time: Pacer asks again by itself, and sessions say their own limits.
fn unanswered(last: Last, now: UtcMs) -> Option<Check> {
    let check = |command: Option<&str>| {
        let note = Check::note(ABOUT, online::came_of(last, now));
        Some(command.map_or(note.clone(), |command| note.run(command)))
    };
    match last.outcome {
        Outcome::Answered => None,
        Outcome::NotUnderstood => check(Some("pacer update")),
        Outcome::NoNetwork | Outcome::Refused | Outcome::TooOften | Outcome::SignedOut => {
            check(None)
        }
    }
}

struct Found {
    accounts: Vec<Account>,
    /// As every other command has them.
    limits: Vec<LimitNow>,
}

fn name(account: &AccountId) -> String {
    short(public_id(account)).to_owned()
}

fn read(pacer: &Pacer, now: UtcMs) -> StoreResult<Found> {
    let mut accounts: BTreeMap<Option<AccountId>, Account> = BTreeMap::new();
    let mut hear = |account: Option<&AccountId>, source: Option<&str>, at: UtcMs| {
        let known = accounts.entry(account.cloned()).or_insert(Account {
            name: account.map(name),
            sources: BTreeMap::new(),
            heard_at: at.0,
        });
        known.heard_at = known.heard_at.max(at.0);
        if let Some(source) = source {
            let last = known.sources.entry(source.to_owned()).or_insert(at.0);
            *last = at.0.max(*last);
        }
    };
    let views = pacer.store.as_ref();
    for link in views.account_links()?.value {
        if link.at <= now && link.account.is_some() {
            hear(link.account.as_ref(), None, link.at);
        }
    }
    for agent in &pacer.agents {
        let owners = Owners::read(views, &[], &agent.id, now)?;
        for (account, source, at) in owners.told() {
            hear(account, Some(source.as_str()), at);
        }
    }
    let mut accounts: Vec<_> = accounts.into_values().collect();
    accounts.sort_by_key(|account| -account.heard_at);
    Ok(Found {
        accounts,
        limits: limits_now(views, now)?,
    })
}

fn check(account: &Account, limits: &[LimitNow], now: UtcMs) -> Check {
    let who = match &account.name {
        Some(name) => format!("Account {name}"),
        None => "An account that nothing names".to_owned(),
    };
    if account.sources.is_empty() {
        let ago = ago(now.0 - account.heard_at);
        return Check::note(
            ABOUT,
            format!("{who}: heard of {ago}, without limits. An API key has none."),
        );
    }
    let own = limits
        .iter()
        .filter(|it| it.reading.account.as_ref().map(name) == account.name);
    let levels: Vec<_> = own
        .map(|it| format!("{} {:.0}%", it.window.label, it.window.percent))
        .collect();
    let levels = if levels.is_empty() {
        "no limit running".to_owned()
    } else {
        levels.join(", ")
    };
    let mut sources: Vec<_> = account.sources.iter().collect();
    sources.sort_by_key(|(_, at)| -**at);
    let told: Vec<_> = sources
        .iter()
        .map(|(source, at)| format!("{source} {}", ago(now.0 - **at)))
        .collect();
    Check::ok(
        ABOUT,
        format!("{who}: {levels}. Told by {}.", told.join(", ")),
    )
}
