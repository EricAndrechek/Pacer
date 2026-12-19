//! `/v1/limits/history`: how limits filled.

use serde::Serialize;

use crate::Moment;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LimitHistory {
    pub schema_version: u32,
    pub generated_at: Moment,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    pub bucket_seconds: i64,
    /// By identity.
    pub windows: Vec<Series>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Series {
    pub identity: String,
    pub label: String,
    pub group: String,
    /// The oldest first. A stretch of time without a reading has none.
    pub points: Vec<Point>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Point {
    /// When its stretch of time begins.
    pub at: Moment,
    /// The last reading in it.
    pub used_percent: f64,
    /// Goes up by one each time the window starts over, so that nobody draws a line
    /// from the end of one to the beginning of the next.
    pub cycle: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<Moment>,
}
