//! `/v1/usage/daily` and `/v1/usage/models`: what was used, by day and by model, and
//! `/v1/usage/compared`: how that is beside one's own days.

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

/// Today and yesterday beside one's own days. Each is left out where too little is known.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Compared {
    pub schema_version: u32,
    pub generated_at: Moment,
    pub revision: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub today: Option<TodayCompared>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub yesterday: Option<YesterdayCompared>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TodayCompared {
    #[serde(serialize_with = "day")]
    pub date: Day,
    /// So far.
    pub cost_usd: f64,
    /// What such a day had cost by the end of this hour: the median of them.
    pub usual_by_now_usd: f64,
    /// The first of the two by the second.
    pub ratio: f64,
    /// How many days that median is of.
    pub days: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct YesterdayCompared {
    #[serde(serialize_with = "day")]
    pub date: Day,
    pub cost_usd: f64,
    /// 1 for the day that cost most.
    pub rank: usize,
    /// Of so many days: every one since the first use, with those on which nothing was used.
    pub of: usize,
}
