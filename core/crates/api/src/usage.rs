//! `/v1/usage/daily` and `/v1/usage/models`: what was used, by day and by model.

use pacer_domain::{Day, Usage};
use serde::Serialize;

use crate::accounts::day;
use crate::{AccountUsage, Moment, Understood, usd};

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DailyUsage {
    pub schema_version: u32,
    pub generated_at: Moment,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(serialize_with = "day")]
    pub today: Day,
    /// By date, then by model. Days are those of this computer's time zone.
    pub rows: Vec<DayRow>,
    /// On these days.
    #[serde(flatten)]
    pub understood: Understood,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DayRow {
    #[serde(serialize_with = "day")]
    pub date: Day,
    pub model: String,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    #[serde(rename = "cacheCreation5m")]
    pub cache_creation_5m: u64,
    #[serde(rename = "cacheCreation1h")]
    pub cache_creation_1h: u64,
    #[serde(rename = "costUSD")]
    pub cost_usd: f64,
    /// The day is not over.
    pub in_progress: bool,
}

impl DayRow {
    pub fn new(date: Day, today: Day, model: String, usage: &Usage) -> Self {
        let tokens = &usage.tokens;
        Self {
            date,
            model,
            input: tokens.input.sum,
            output: tokens.output.sum,
            cache_read: tokens.cache_read.sum,
            cache_creation_5m: tokens.cache_write_5m.sum,
            cache_creation_1h: tokens.cache_write_1h.sum,
            cost_usd: usd(usage.cost.all()),
            in_progress: date == today,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelUsage {
    pub schema_version: u32,
    pub generated_at: Moment,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// The one that cost most first.
    pub models: Vec<ModelRow>,
    #[serde(flatten)]
    pub understood: Understood,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ModelRow {
    pub model: String,
    #[serde(flatten)]
    pub usage: AccountUsage,
}

impl AccountUsage {
    /// All of `usage`, whose requests were made from `first_date` to `last_date`.
    pub fn new(usage: &Usage, first_date: Day, last_date: Day) -> Self {
        let tokens = &usage.tokens;
        Self {
            input: tokens.input.sum,
            output: tokens.output.sum,
            cache_read: tokens.cache_read.sum,
            cache_creation_5m: tokens.cache_write_5m.sum,
            cache_creation_1h: tokens.cache_write_1h.sum,
            cost_usd: usd(usage.cost.all()),
            first_date,
            last_date,
        }
    }
}
