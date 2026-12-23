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

/// A forecast in percent, to a tenth: more would claim more than it knows.
pub fn tenth(percent: f64) -> f64 {
    (percent * 10.0).round() / 10.0
}
