//! Whose use this is.

use std::collections::{BTreeMap, BTreeSet};

use pacer_api::{
    Account, AccountLimits, Accounts, Activity, Client, Moment, RenewWith, SCHEMA_VERSION,
    UNATTRIBUTED, public_id,
};
use pacer_domain::{AccountId, LimitReading, LoginEnd, ProviderId, Renew, Switcher, UtcMs};
use pacer_engine::limits::LimitNow;
use pacer_engine::{Heard, KnownAccounts, SessionNow};
use pacer_ports::StoreResult;
use serde_json::Value;

use super::{Answers, Whose};

/// Any fewer letters name too many.
const SHORTEST: usize = 4;
const HOUR_MS: i64 = 60 * 60 * 1000;
pub(super) const MOST_SESSIONS: usize = 10_000;
/// A program counts as on an account for so long after it used it, as the app before this
/// core had it.
const IN_USE_MS: i64 = 30 * 60 * 1000;

/// The provider's own answer of how full the limits are, which also says what was spent
/// beyond the plan.
const ASKED: &str = "usage-endpoint";
/// What that answer calls it, kept beside its first reading
/// (`pacer-source-claude`'s `logins::answer`).
const EXTRA: &str = "extra_usage";
/// What the app before this core kept of it, as an import brought it (`pacer-import-mac`).
const IMPORTED: (&str, &str) = ("mac-store", "extra_usage_cents");

/// The programs that used each account in the last half hour, and when each did last.
type Clients = BTreeMap<AccountId, BTreeMap<&'static str, UtcMs>>;

/// Which programs use each account, and when the first of them stops counting: no revision
/// tells of that, so whoever shows accounts is told of it apart ([`crate::hub`]).
pub type Programs = (BTreeMap<AccountId, BTreeSet<&'static str>>, Option<UtcMs>);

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
        for session in self.keep.sessions_now(self.store, since, MOST_SESSIONS)? {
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
        let mut clients = self.clients(&known)?;
        let latest = self.store.latest_limits(None, self.now)?.value;
        let limits = self.keep.limits(self.store, self.now)?;
        let switcher = (self.switcher)();
        let mut accounts = Vec::new();
        for (id, heard) in in_order(&known, &switcher) {
            let used = usage.remove(&Some(id.to_string()));
            let (active_sessions, recent_sessions) = sessions.remove(id).unwrap_or_default();
            let given = known.named.get(id).cloned();
            let described = known.described.get(id).cloned().unwrap_or_default();
            let word = |name: &str| described.words.get(name).cloned();
            let overage = self.overage(&latest, id);
            let login = self.login_of(id);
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
                overage_usd: overage.map(|(usd, _)| usd),
                overage_at: overage.map(|(_, at)| Moment(at)),
                clients: in_use(clients.remove(id).unwrap_or_default()),
                login_ends_at: login.map(|it| Moment(it.ends)),
                renew_with: login.map(|it| renew_with(it.renew)),
                signed_out: login.map(|it| it.signed_out),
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

    /// When the login of `account` ends, as whoever asks for limits said last.
    pub(super) fn login_of(&self, account: &AccountId) -> Option<&LoginEnd> {
        let logins = self.logins.unwrap_or_default();
        logins.iter().find(|it| it.account == *account)
    }

    /// What `account` spent beyond its plan this month, and when that was said, of the newest
    /// readings of each limit: what was spent before this month is paid for, and over.
    fn overage(&self, latest: &[LimitReading], account: &AccountId) -> Option<(f64, UtcMs)> {
        let this_month = |at: &UtcMs| self.zone.day_of(*at).month() == self.today().month();
        overage(latest, account).filter(|(_, at)| this_month(at))
    }

    /// `overageUSD` of `/v1/snapshot` and `/metrics`, of the account whose limits they show.
    pub(super) fn overage_usd(&self, account: Option<&AccountId>) -> StoreResult<f64> {
        let Some(account) = account else {
            return Ok(0.0);
        };
        let latest = self.store.latest_limits(Some(account), self.now)?.value;
        Ok(self.overage(&latest, account).map_or(0.0, |(usd, _)| usd))
    }

    fn clients(&self, known: &KnownAccounts) -> StoreResult<Clients> {
        let since = UtcMs(self.now.0 - IN_USE_MS);
        let mut clients = Clients::new();
        for session in self.keep.sessions_now(self.store, since, MOST_SESSIONS)? {
            if let Some(account) = self.current_of(&session, known) {
                let last = clients.entry(account).or_default();
                let last = last.entry(app(&session, known)).or_insert(session.last);
                *last = session.last.max(*last);
            }
        }
        Ok(clients)
    }

    /// What `clients` of `/v1/accounts` says, without when.
    pub(crate) fn programs(&self) -> StoreResult<Programs> {
        let known = self.keep.accounts(self.store, self.now)?;
        let clients = self.clients(&known)?;
        let last = clients.values().flat_map(BTreeMap::values).min();
        let lapse = last.map(|last| UtcMs(last.0 + IN_USE_MS + 1));
        let apps = |(account, last): (_, BTreeMap<_, _>)| (account, last.into_keys().collect());
        Ok((clients.into_iter().map(apps).collect(), lapse))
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

/// The program that a session is of. A session that has a login of its own is Claude
/// Desktop's: nothing else that Pacer reads keeps one. Profiles of an account switcher have
/// their own too, but their transcripts are not read.
fn app(session: &SessionNow, known: &KnownAccounts) -> &'static str {
    match known.is_apart(&session.session) {
        true => "claude-desktop",
        false => "claude-code",
    }
}

/// In the words of the API.
fn renew_with(renew: Renew) -> RenewWith {
    match renew {
        Renew::Agent => RenewWith {
            kind: "claude-code",
            slot: None,
        },
        Renew::Switcher(slot) => RenewWith {
            kind: "claude-swap",
            slot: Some(slot),
        },
    }
}

/// How a login is renewed, as a person is told: also in the Mac app's hover.
pub(super) fn renew_sentence(renew: Renew) -> String {
    match renew {
        Renew::Agent => "Sign in again with /login in Claude Code".to_owned(),
        Renew::Switcher(slot) => format!("Renew with `cswap login {slot}`"),
    }
}

/// The last first, then by name.
fn in_use(last: BTreeMap<&'static str, UtcMs>) -> Vec<Client> {
    let mut clients: Vec<_> = last.into_iter().collect();
    clients.sort_by_key(|(app, at)| (std::cmp::Reverse(*at), *app));
    let clients = clients.into_iter().map(|(app, at)| Client {
        app,
        last_at: Moment(at),
    });
    clients.collect()
}

/// What was spent on extra usage, in dollars, and when that was said: by the newest answer of
/// the provider's own endpoint about `account`, beside whichever of its readings came first.
/// Claude counts it in credits of a cent: a `monthly_limit` of 5000 is $50, and the app before
/// this core kept cents too. Nothing while it is not on.
fn overage(latest: &[LimitReading], account: &AccountId) -> Option<(f64, UtcMs)> {
    let asked = latest.iter().filter(|reading| {
        reading.account.as_ref() == Some(account) && reading.source.as_str() == ASKED
    });
    let newest = asked.clone().map(|reading| reading.at).max()?;
    let answer = asked.filter(|reading| reading.at == newest);
    let cents = answer.into_iter().find_map(|reading| {
        let extras = &reading.extras;
        if let Some(extra) = extras.get(&reading.provider, EXTRA) {
            let is_on = extra.get("is_enabled").and_then(Value::as_bool);
            return Some(extra.get("used_credits").filter(|_| is_on != Some(false)));
        }
        let (provider, name) = IMPORTED;
        extras.get(&ProviderId::new(provider), name).map(Some)
    });
    let cents = cents.flatten().and_then(Value::as_f64)?;
    Some((cents / 100.0, newest))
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
        overage_usd: None,
        overage_at: None,
        clients: vec![],
        login_ends_at: None,
        renew_with: None,
        signed_out: None,
    }
}
