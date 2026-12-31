//! `/v1/accounts`: whose use this is.

use std::collections::BTreeMap;

use pacer_domain::{AccountId, Day};
use serde::{Serialize, Serializer};

use crate::{Moment, WindowName};

/// How requests are called that nobody knows an account for.
pub const UNATTRIBUTED: &str = "unattributed";

/// What the API calls an account: its id, without who gave it.
pub fn public_id(account: &AccountId) -> &str {
    let id = account.as_str();
    id.split_once('/').map_or(id, |(_, id)| id)
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Accounts {
    pub schema_version: u32,
    pub generated_at: Moment,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_account_id: Option<String>,
    /// `single`, `sequential` or `concurrent`.
    pub parallelism: &'static str,
    /// By the number that a program has for them that switches between them, then the active
    /// one, then by id, then what belongs to none.
    pub accounts: Vec<Account>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub id: String,
    pub label: String,
    pub display_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub organization_name: Option<String>,
    /// The provider's words for the plan.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subscription_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rate_limit_tier: Option<String>,
    /// What people call it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    pub is_active: bool,
    /// Not an account but the rest, so that the rows add up to everything.
    pub unattributed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_seen_at: Option<Moment>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_seen_at: Option<Moment>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage: Option<AccountUsage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limits: Option<AccountLimits>,
    /// Folders that only this account uses. Empty: what is written down is the login that a
    /// folder has, and not who used it before.
    pub config_roots: Vec<String>,
    /// Used in the last five minutes.
    pub active_sessions: usize,
    /// Used in the last hour, those included.
    pub recent_sessions: usize,
    /// What was spent on extra usage this month, in dollars, as the provider said it last.
    /// Absent where it never said, where extra usage is off, and where it said it before the
    /// month began.
    #[serde(rename = "overageUsd", skip_serializing_if = "Option::is_none")]
    pub overage_usd: Option<f64>,
    /// When it said that.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub overage_at: Option<Moment>,
    /// The programs that used it in the last half hour, the last first.
    pub clients: Vec<Client>,
    /// When its freshest login ends, of those that only signing in again renews. Absent where
    /// no login of it is read, while limits are off, and for one that renews itself.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub login_ends_at: Option<Moment>,
    /// Where that login is signed in again. With `loginEndsAt`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub renew_with: Option<RenewWith>,
    /// Every login of it was refused, or its end passed and no token of it answers. With
    /// `loginEndsAt`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signed_out: Option<bool>,
}

/// Where a login is signed in again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RenewWith {
    /// `claude-code` (`/login` in it) or `claude-swap` (`cswap login <slot>`).
    pub kind: &'static str,
    /// claude-swap's number for the account.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slot: Option<u64>,
}

/// A program that used an account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Client {
    /// `claude-code` or `claude-desktop`.
    pub app: &'static str,
    /// When it used the account last.
    pub last_at: Moment,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountUsage {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    #[serde(rename = "cacheCreation5m")]
    pub cache_creation_5m: u64,
    #[serde(rename = "cacheCreation1h")]
    pub cache_creation_1h: u64,
    #[serde(rename = "costUSD")]
    pub cost_usd: f64,
    #[serde(serialize_with = "day")]
    pub first_date: Day,
    #[serde(serialize_with = "day")]
    pub last_date: Day,
}

pub fn day<S: Serializer>(day: &Day, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_str(day)
}

/// The last reading of each window that has a field of its own.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct AccountLimits {
    #[serde(flatten)]
    percents: BTreeMap<String, f64>,
    #[serde(flatten)]
    resets: BTreeMap<String, Moment>,
    #[serde(rename = "polledAt", skip_serializing_if = "Option::is_none")]
    pub polled_at: Option<Moment>,
}

impl AccountLimits {
    pub fn set(&mut self, window: &WindowName, used_percent: f64, resets: Option<Moment>) {
        let field = window.field;
        self.percents
            .insert(format!("{field}Percent"), used_percent);
        if let Some(resets) = resets {
            self.resets.insert(format!("{field}ResetsAt"), resets);
        }
    }
}
