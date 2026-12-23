//! `/v1/limits`: how full the limits of every account are, `/v1/limits/cycles`: how full
//! they became, and `/v1/limits/forecast`: how full they will likely be at their resets.

use serde::Serialize;

use crate::{Limits, Moment, SCHEMA_VERSION, Trouble};

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AllLimits {
    pub generated_at: Moment,
    /// What has changed since is in `/v1/changes`.
    pub revision: u64,
    /// In the order of `/v1/accounts`, then what nobody knows the account of.
    pub accounts: Vec<LimitsOfOne>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LimitsOfOne {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    pub limits: Limits,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trouble: Option<Trouble>,
}

/// How often each limit was nearly or fully used, over all that is known.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LimitCycles {
    pub schema_version: u32,
    pub generated_at: Moment,
    pub revision: u64,
    /// By account as there, and then by window.
    pub cycles: Vec<CyclesOfOne>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CyclesOfOne {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// Its identity in `/v1/limits`.
    pub window: String,
    /// How many are over.
    pub finished: u64,
    /// In so many of them 90% were used, or more.
    pub over90: u64,
    /// And in so many all of it.
    pub full: u64,
}

impl LimitCycles {
    pub fn new(now: Moment, revision: u64, cycles: Vec<CyclesOfOne>) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            generated_at: now,
            revision,
            cycles,
        }
    }
}

impl CyclesOfOne {
    /// One more that is over, with the highest [`percent`](crate::percent) that was read in it.
    pub fn add(&mut self, highest: f64) {
        self.finished += 1;
        self.over90 += u64::from(highest >= 90.0);
        self.full += u64::from(highest >= 100.0);
    }
}

/// Where each limit that is open now will likely stand when it resets.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LimitForecasts {
    pub schema_version: u32,
    pub generated_at: Moment,
    pub revision: u64,
    /// By account as in `/v1/accounts`, and then by window.
    pub forecasts: Vec<ForecastOfOne>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForecastOfOne {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// Its identity in `/v1/limits`.
    pub window: String,
    /// As in `/v1/limits`.
    pub used_percent: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<Moment>,
    /// Where it will likely stand at `resetsAt`, to a tenth of a percent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at_reset_percent: Option<f64>,
    /// Four in five of the earlier forecasts at this share of a window were within theirs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub low_percent: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub high_percent: Option<f64>,
    /// Which rule said it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rule: Option<String>,
    /// Why nothing is said, where nothing is: `building`, `notRead`, `early`, `firstWindow`,
    /// `noBetterThanPace`, `unsure`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<&'static str>,
    /// It may reach the limit before `resetsAt`: said only where such a claim was right at
    /// least two times in three so far. False says nothing either way.
    pub may_hit: bool,
    /// In how long, of a limit shorter than a day, where such times were near enough so far.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub may_hit_in_seconds: Option<i64>,
}

impl LimitForecasts {
    pub fn new(now: Moment, revision: u64, forecasts: Vec<ForecastOfOne>) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            generated_at: now,
            revision,
            forecasts,
        }
    }
}

/// `/v1/limits/forecast/compare`: of one limit that is open now, what every rule of the
/// forecast says of where it ends, and how each did so far.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LimitForecastCompared {
    pub schema_version: u32,
    pub generated_at: Moment,
    pub revision: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    pub window: String,
    pub used_percent: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<Moment>,
    /// As in `/v1/limits/forecast`: why it gives no point.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<&'static str>,
    /// What `chosen-by-record` took now: the `rule` of `/v1/limits/forecast`, where it gives one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chosen: Option<String>,
    /// How many windows of this limit were over, and of the same limit of other accounts.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub own_windows: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub other_windows: Option<u32>,
    /// Those with a record first, the least missed first. None where nothing is worked out.
    pub rules: Vec<RuleCompared>,
}

/// What one rule says of where a limit ends, and how it did so far.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleCompared {
    pub rule: String,
    /// As `atResetPercent`, `lowPercent` and `highPercent` of `/v1/limits/forecast`.
    pub at_reset_percent: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub low_percent: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub high_percent: Option<f64>,
    /// How far, on average, it was from where windows of this limit ended, at this share of a
    /// window, in points of the limit, to a tenth. Absent until a window is over.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub typical_miss_percent: Option<f64>,
    /// It missed less than the average pace by a tenth of what that missed.
    pub beats_pace: bool,
    /// It is what `/v1/limits/forecast` gives of this limit.
    pub shown: bool,
}

impl LimitForecastCompared {
    /// Of the limit `of` is, with no rule yet.
    pub fn new(now: Moment, revision: u64, of: &ForecastOfOne) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            generated_at: now,
            revision,
            account: of.account.clone(),
            window: of.window.clone(),
            used_percent: of.used_percent,
            resets_at: of.resets_at,
            why: of.why,
            chosen: None,
            own_windows: None,
            other_windows: None,
            rules: vec![],
        }
    }
}

/// A forecast in percent, to a tenth: more would claim more than it knows.
pub fn tenth(percent: f64) -> f64 {
    (percent * 10.0).round() / 10.0
}
