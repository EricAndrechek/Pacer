// SPDX-License-Identifier: MIT
//! The parts of the daemon's answers that the window reads (core/docs/api.md). `pacer-api` has
//! the types the daemon writes; these are a reader's, which skip what they do not know and take
//! a field that is not there as "not known", as the API says to.

use pacer_domain::UtcMs;
use serde::Deserialize;
use serde_json::{Map, Value};

/// `/v1/accounts`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Accounts {
    pub active_account_id: Option<String>,
    #[serde(default)]
    pub accounts: Vec<Account>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub id: String,
    pub label: Option<String>,
    pub display_name: Option<String>,
    #[serde(default)]
    pub is_active: bool,
    #[serde(default)]
    pub unattributed: bool,
}

/// `/v1/limits`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AllLimits {
    pub revision: Option<u64>,
    #[serde(default)]
    pub accounts: Vec<LimitsOf>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct LimitsOf {
    /// Absent where nobody knows whose they are.
    pub account: Option<String>,
    /// Windows by name, and lists of them. The names are the API's, and a limit is data: they
    /// are read as whatever they are.
    #[serde(default)]
    pub limits: Map<String, Value>,
}

impl LimitsOf {
    /// Every window, and whether it was in a list (a model's own, as the API has them).
    pub fn windows(&self) -> Vec<(Window, bool)> {
        let mut found = Vec::new();
        for value in self.limits.values() {
            match value {
                Value::Array(list) => {
                    found.extend(list.iter().filter_map(window).map(|w| (w, true)))
                }
                Value::Object(_) => found.extend(window(value).map(|w| (w, false))),
                _ => {}
            }
        }
        found
    }
}

fn window(value: &Value) -> Option<Window> {
    serde_json::from_value(value.clone()).ok()
}

/// One window of `limits`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Window {
    pub identity: String,
    pub label: Option<String>,
    pub group: Option<String>,
    pub used_percent: Option<f64>,
    pub resets_at: Option<String>,
    pub length_seconds: Option<i64>,
    pub sampled_at: Option<String>,
    pub recent_burn_percent_per_hour: Option<f64>,
    pub is_active: Option<bool>,
    pub reset_early_at: Option<String>,
}

/// `/v1/limits/readings`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Readings {
    #[serde(default)]
    pub readings: Vec<Reading>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Reading {
    pub window: String,
    pub at: String,
    pub used_percent: Option<f64>,
}

/// `/v1/usage/daily`: only which day it is here.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Daily {
    pub today: Option<String>,
}

/// `/v1/usage`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Usage {
    pub revision: Option<u64>,
    pub to: Option<String>,
    #[serde(default)]
    pub rows: Vec<UsedRow>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsedRow {
    /// Of `by=account`.
    pub account: Option<String>,
    pub first_at: Option<String>,
    pub last_at: Option<String>,
    #[serde(rename = "costUSD")]
    pub cost_usd: Option<f64>,
    pub requests: Option<u64>,
    pub input: Option<u64>,
    pub output: Option<u64>,
    pub cache_read: Option<u64>,
    #[serde(rename = "cacheCreation5m")]
    pub cache_creation_5m: Option<u64>,
    #[serde(rename = "cacheCreation1h")]
    pub cache_creation_1h: Option<u64>,
    pub unpriced: Option<u64>,
}

impl UsedRow {
    /// Every token, cached ones too, as the Mac's Today counts them.
    pub fn tokens(&self) -> u64 {
        [
            self.input,
            self.output,
            self.cache_read,
            self.cache_creation_5m,
            self.cache_creation_1h,
        ]
        .iter()
        .map(|count| count.unwrap_or(0))
        .sum()
    }
}

/// `/v1/sessions`: the one used last is first.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Sessions {
    #[serde(default)]
    pub sessions: Vec<SessionRow>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionRow {
    pub session_id: String,
    pub model: Option<String>,
    pub project: Option<String>,
    pub project_path: Option<String>,
    pub last_active_at: Option<String>,
}

/// `/v1/usage/compared`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Compared {
    pub today: Option<TodayCompared>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct TodayCompared {
    pub date: Option<String>,
    pub ratio: Option<f64>,
}

/// `/v1/settings`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Settings {
    pub revision: Option<u64>,
    #[serde(default)]
    pub settings: Vec<Setting>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Setting {
    pub name: String,
    #[serde(default)]
    pub about: Vec<String>,
    pub value: Option<Value>,
    pub problem: Option<String>,
}

/// One event of `/v1/changes`.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
pub struct Changes {
    pub revision: Option<u64>,
    #[serde(default)]
    pub topics: Vec<String>,
}

/// A moment of an answer.
pub fn moment(text: Option<&str>) -> Option<UtcMs> {
    text.and_then(pacer_api::Moment::read)
        .map(|moment| moment.0)
}

/// An answer as JSON, or `None` where it is not what was asked for.
pub fn read<T: for<'a> Deserialize<'a>>(text: &str) -> Option<T> {
    serde_json::from_str(text).ok()
}
