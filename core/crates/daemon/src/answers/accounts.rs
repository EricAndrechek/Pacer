//! Whose use this is.

use std::collections::{BTreeMap, BTreeSet};

use pacer_api::{
    Account, AccountLimits, Accounts, Activity, Moment, SCHEMA_VERSION, UNATTRIBUTED, public_id,
};
use pacer_domain::{AccountId, Switcher, UtcMs};
use pacer_engine::limits::LimitNow;
use pacer_engine::{Heard, KnownAccounts, sessions_now};
use pacer_ports::StoreResult;

use super::{Answers, Whose};

/// Any fewer letters name too many.
const SHORTEST: usize = 4;
const HOUR_MS: i64 = 60 * 60 * 1000;
const MOST_SESSIONS: usize = 10_000;

impl Answers<'_> {
    /// The account an `?account=` means: its id, or a beginning that only it has. The
    /// error is what to say to whoever asked.
    pub fn whose(&self, word: &str) -> StoreResult<Result<Whose, String>> {
        let word = word.trim();
        if word == UNATTRIBUTED {
            return Ok(Ok(Whose::Nobody));
        }
        let accounts = self.keep.accounts(self.store, self.now)?;
        let known: Vec<_> = accounts.heard.keys().collect();
        let whole = known.iter().find(|id| public_id(id) == word);
        let mut begin = known.iter().filter(|id| public_id(id).starts_with(word));
        let is_long = word.chars().count() >= SHORTEST;
        let only = match (begin.next(), begin.next()) {
            (Some(only), None) if is_long => Some(only),
            _ => None,
        };
        if let Some(id) = whole.or(only) {
            return Ok(Ok(Whose::Account((**id).clone())));
        }
        let mut known: Vec<_> = known.into_iter().map(public_id).collect();
        known.push(UNATTRIBUTED);
        let known = known.join(", ");
        Ok(Err(format!("Unknown account \"{word}\". Known: {known}\n")))
    }

    /// `/v1/accounts`.
    pub fn accounts(&self) -> StoreResult<Accounts> {
        let known = self.keep.accounts(self.store, self.now)?;
        let current = known.current();
        let mut usage: BTreeMap<_, _> = self.by_account()?.into_iter().collect();
        let mut sessions = BTreeMap::new();
        // Used at the same time, which takes a login of its own for each: whoever only
        // switches takes the running sessions along.
        let mut used_now = BTreeSet::new();
        let since = UtcMs(self.now.0 - HOUR_MS);
        for session in sessions_now(self.store, since, MOST_SESSIONS)? {
            let is_active = self.activity(session.last) == Activity::Active;
            if let Some(account) = self.current_of(&session, &known) {
                if is_active {
                    used_now.insert(account.clone());
                }
                let (active, recent) = sessions.entry(account).or_insert((0, 0));
                *active += usize::from(is_active);
                *recent += 1;
            }
        }
        let limits = self.keep.limits(self.store, self.now)?;
        let switcher = (self.switcher)();
        let mut accounts = Vec::new();
        for (id, heard) in in_order(&known, &switcher) {
            let used = usage.remove(&Some(id.to_string()));
            let (active_sessions, recent_sessions) = sessions.remove(id).unwrap_or_default();
            let given = known.named.get(id).cloned();
            let described = known.described.get(id).cloned().unwrap_or_default();
            let word = |name: &str| described.words.get(name).cloned();
            accounts.push(Account {
                id: public_id(id).to_owned(),
                label: label(Some(id), &known),
                display_name: given.unwrap_or_else(|| fallback_name(public_id(id))),
                subscription_type: word("subscription_type"),
                rate_limit_tier: word("rate_limit_tier"),
                organization_name: described.name,
                plan: described.plan,
                is_active: current.is_some_and(|current| current.account == *id),
                unattributed: false,
                first_seen_at: Some(Moment(heard.first)),
                last_seen_at: Some(Moment(heard.last)),
                usage: used,
                limits: Some(self.account_limits(id, &limits)),
                config_roots: vec![],
                active_sessions,
                recent_sessions,
                clients: [],
            });
        }
        if let Some(used) = usage.remove(&None) {
            accounts.push(nobody(used));
        }
        Ok(Accounts {
            schema_version: SCHEMA_VERSION,
            generated_at: Moment(self.now),
            active_account_id: current.map(|current| public_id(&current.account).to_owned()),
            parallelism: match (known.heard.len(), used_now.len()) {
                (..=1, _) => "single",
                // Between two such sessions nothing runs, and they are still used that way.
                _ if switcher.has_sessions_apart => "concurrent",
                (_, ..=1) => "sequential",
                _ => "concurrent",
            },
            accounts,
        })
    }

    fn account_limits(&self, account: &AccountId, all: &[LimitNow]) -> AccountLimits {
        let mut limits = AccountLimits::default();
        let is_its = |limit: &&LimitNow| limit.reading.account.as_ref() == Some(account);
        for limit in all.iter().filter(is_its) {
            let LimitNow {
                reading, window, ..
            } = limit;
            if let Some(own) = self.names.own(reading) {
                limits.set(own, window.percent, reading.resets.map(Moment));
            }
            let read_at = self.last_said(limit).at;
            limits.polled_at = limits.polled_at.max(Some(Moment(read_at)));
        }
        limits
    }
}

/// The accounts as every answer lists them.
pub(super) fn in_order<'a>(
    known: &'a KnownAccounts,
    switcher: &Switcher,
) -> Vec<(&'a AccountId, &'a Heard)> {
    let current = known.current().map(|current| &current.account);
    let mut accounts: Vec<_> = known.heard.iter().collect();
    accounts.sort_by_key(|(id, _)| switcher.place(id, current == Some(*id), public_id(id)));
    accounts
}

/// What people call an account.
pub(super) fn label(account: Option<&AccountId>, known: &KnownAccounts) -> String {
    let Some(id) = account else {
        return "Unattributed".to_owned();
    };
    let name = known.name(id).map(str::to_owned);
    name.unwrap_or_else(|| fallback_name(public_id(id)))
}

/// As the app calls an account that nobody has named, by its [`public_id`].
pub(super) fn fallback_name(id: &str) -> String {
    let last: Vec<_> = id.chars().rev().take(4).collect();
    let last: String = last.into_iter().rev().collect();
    format!("Account {last}")
}

fn nobody(usage: pacer_api::AccountUsage) -> Account {
    Account {
        id: UNATTRIBUTED.to_owned(),
        label: "Unattributed".to_owned(),
        display_name: "Unattributed".to_owned(),
        organization_name: None,
        subscription_type: None,
        rate_limit_tier: None,
        plan: None,
        is_active: false,
        unattributed: true,
        first_seen_at: None,
        last_seen_at: None,
        usage: Some(usage),
        limits: None,
        config_roots: vec![],
        active_sessions: 0,
        recent_sessions: 0,
        clients: [],
    }
}
