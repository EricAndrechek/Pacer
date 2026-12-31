//! `/v1/usage/daily` and `/v1/usage/models`: what was used, by day and by model,
//! `/v1/usage/compared`: how that is beside one's own days, `/v1/usage/forecast`: where
//! today's spend will stand at midnight, and `/v1/usage/forecast/month`: where this month's will
//! at its end.

use pacer_domain::{Day, Month, Usage};
use serde::{Serialize, Serializer};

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
    /// The share of those days that had cost less by the end of this hour, from 0 to 1: where
    /// today stands among them so far. The same days as the median, and only beside it.
    pub percentile: f64,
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

/// Where today's spend will likely stand at midnight.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpendForecast {
    pub schema_version: u32,
    pub generated_at: Moment,
    pub revision: u64,
    /// Whose, where one account was asked for: `unattributed` for what nobody is known for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// Today, and when it ends: midnight here.
    #[serde(serialize_with = "day")]
    pub date: Day,
    pub ends_at: Moment,
    /// What today cost so far, of the requests with a price.
    #[serde(rename = "costUSD")]
    pub cost_usd: f64,
    /// Requests of today with no known price, which are in no cost.
    #[serde(skip_serializing_if = "is_none_of")]
    pub unpriced: u64,
    /// Where it will likely be at `endsAt`, to the cent: never under `costUSD`.
    #[serde(rename = "atMidnightUSD", skip_serializing_if = "Option::is_none")]
    pub at_midnight_usd: Option<f64>,
    /// Four in five of the earlier forecasts near this hour ended within theirs. Once there
    /// are enough of them.
    #[serde(rename = "lowUSD", skip_serializing_if = "Option::is_none")]
    pub low_usd: Option<f64>,
    #[serde(rename = "highUSD", skip_serializing_if = "Option::is_none")]
    pub high_usd: Option<f64>,
    /// Which rule said it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rule: Option<String>,
    /// How far its forecasts near this hour on earlier days were from where those days ended,
    /// as a share of what they cost, on average, the newest counting most: in percent, to a
    /// tenth. With `atMidnightUSD`, once a moment near this hour was scored.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub typical_miss_percent: Option<f64>,
    /// How many earlier days it goes by. With `atMidnightUSD`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub days: Option<u32>,
    /// Why nothing is said, where nothing is: `building`, `unpriced`, `early`, `firstDays`,
    /// `noBetterThanPace`, `failed`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<&'static str>,
}

/// Where this month's spend will likely stand when it ends.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MonthSpendForecast {
    pub schema_version: u32,
    pub generated_at: Moment,
    pub revision: u64,
    /// Whose, where one account was asked for: `unattributed` for what nobody is known for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// This month, and when it ends: midnight here, as the next one begins.
    #[serde(serialize_with = "month")]
    pub month: Month,
    pub ends_at: Moment,
    /// What this month cost so far, of the requests with a price.
    #[serde(rename = "costUSD")]
    pub cost_usd: f64,
    /// Requests of this month with no known price, which are in no cost.
    #[serde(skip_serializing_if = "is_none_of")]
    pub unpriced: u64,
    /// `costUSD` carried on at the same pace to `endsAt`, to the cent: no forecast, and there
    /// whenever `costUSD` is.
    #[serde(rename = "paceUSD")]
    pub pace_usd: f64,
    /// Where it will likely be at `endsAt`, to the cent: never under `costUSD`.
    #[serde(rename = "atMonthEndUSD", skip_serializing_if = "Option::is_none")]
    pub at_month_end_usd: Option<f64>,
    /// Four in five of the earlier forecasts near this share of a month ended within theirs.
    /// Once there are enough of them.
    #[serde(rename = "lowUSD", skip_serializing_if = "Option::is_none")]
    pub low_usd: Option<f64>,
    #[serde(rename = "highUSD", skip_serializing_if = "Option::is_none")]
    pub high_usd: Option<f64>,
    /// Which rule said it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rule: Option<String>,
    /// How far its forecasts near this share of a month were from where those thirty days
    /// ended, as a share of what they cost, on average, the newest counting most: in percent,
    /// to a tenth. With `atMonthEndUSD`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub typical_miss_percent: Option<f64>,
    /// Why nothing is said, where nothing is: `building`, `unpriced`, `firstMonths`,
    /// `noBetterThanPace`, `failed`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<&'static str>,
}

/// `2026-12`.
fn month<S: Serializer>(month: &Month, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_str(month)
}

#[allow(clippy::trivially_copy_pass_by_ref)] // as serde calls it
fn is_none_of(count: &u64) -> bool {
    *count == 0
}

/// Dollars of a forecast, to the cent: more would claim more than it knows.
pub fn cents(usd: f64) -> f64 {
    (usd * 100.0).round() / 100.0
}
