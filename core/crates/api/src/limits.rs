//! `/v1/limits`: how full the limits of every account are.

use serde::Serialize;

use crate::{Limits, Moment, Trouble};

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AllLimits {
    pub generated_at: Moment,
    /// What has changed since is in `/v1/changes`.
    pub revision: u64,
    /// The active one first, then by id, then what nobody knows the account of.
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
