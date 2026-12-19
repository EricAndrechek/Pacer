//! Who last said how much of the limits is used, account by account.

use std::collections::BTreeMap;

use pacer_api::public_id;
use pacer_domain::{AccountId, LimitReading, UtcMs};
use pacer_engine::limits_now;
use pacer_ports::{StoreResult, Views};
use pacer_source_claude::API_WINDOWS;
use serde::Serialize;

use super::Check;
use crate::open::Pacer;
use crate::setup::{Claude, Record, is_silent};

const ABOUT: &str = "limits";

/// After this long without a word an account is one that is not used here now.
const RECENT_MS: i64 = 7 * 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    /// The last four characters of its id. `None` for limits that nobody knows the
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
    let heard = found.accounts.iter().map(|it| UtcMs(it.heard_at)).max();
    let since = record.and_then(|record| record.readings_since);
    let before = checks.len();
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

struct Found {
    accounts: Vec<Account>,
    /// The limits as they are now, with the account they are of.
    limits: Vec<LimitReading>,
}

fn name(account: &AccountId) -> String {
    let id: Vec<_> = public_id(account).chars().collect();
    id[id.len().saturating_sub(4)..].iter().collect()
}

fn read(pacer: &Pacer, now: UtcMs) -> StoreResult<Found> {
    let mut accounts: BTreeMap<Option<AccountId>, Account> = BTreeMap::new();
    let mut hear = |account: Option<AccountId>, source: Option<&str>, at: UtcMs| {
        let name = account.as_ref().map(name);
        let known = accounts.entry(account).or_insert(Account {
            name,
            sources: BTreeMap::new(),
            heard_at: at.0,
        });
        known.heard_at = known.heard_at.max(at.0);
        if let Some(source) = source {
            let last = known.sources.entry(source.to_owned()).or_insert(at.0);
            *last = at.0.max(*last);
        }
    };
    for link in pacer.store.account_links()?.value {
        if link.at <= now {
            hear(Some(link.account), None, link.at);
        }
    }
    for reading in pacer.store.latest_limits(None, now)?.value {
        let source = reading.source.as_str().to_owned();
        hear(reading.account, Some(&source), reading.at);
    }
    let mut accounts: Vec<_> = accounts.into_values().collect();
    accounts.sort_by_key(|account| -account.heard_at);
    Ok(Found {
        accounts,
        limits: limits_now(pacer.store.as_ref(), None, now)?,
    })
}

fn check(account: &Account, limits: &[LimitReading], now: UtcMs) -> Check {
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
        .filter(|it| it.account.as_ref().map(name) == account.name);
    let levels: Vec<_> = own
        .filter_map(|it| Some((label(it), it.amount.used_fraction()?)))
        .map(|(label, used)| format!("{label} {:.0}%", used * 100.0))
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

fn label(reading: &LimitReading) -> String {
    let known = API_WINDOWS
        .iter()
        .find(|it| it.window == reading.window.as_str() && reading.scope_of.is_none());
    let known = known.map(|it| it.label.to_owned());
    known
        .or_else(|| reading.scope_of.clone())
        .or_else(|| reading.label.clone())
        .unwrap_or_else(|| reading.window.as_str().to_owned())
}

fn ago(ms: i64) -> String {
    let minutes = ms / 60_000;
    match minutes {
        ..1 => "just now".to_owned(),
        1..120 => format!("{minutes} min ago"),
        120..2880 => format!("{} h ago", minutes / 60),
        _ => format!("{} days ago", minutes / 1440),
    }
}
