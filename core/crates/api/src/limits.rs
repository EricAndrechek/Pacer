//! `/v1/limits`: how full the limits of every account are, and `/v1/limits/cycles`: how full
//! they became.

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
