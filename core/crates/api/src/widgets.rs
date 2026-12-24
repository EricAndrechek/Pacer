//! The file that the widgets of the Mac app are drawn from: `core/docs/widget-file.md`.
//!
//! A widget is drawn by a program that the system starts for a moment, long after this was
//! written as often as not. So there are only days and moments in it, and no "today" and no
//! "in two hours": what those are is for whoever draws.

use std::collections::BTreeMap;

use pacer_domain::Day;
use serde::Serialize;

use crate::Moment;
use crate::accounts::day;

/// Bumped by a change that would break a reader. A new field is none.
pub const WIDGETS_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Widgets {
    pub version: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_account_id: Option<String>,
    /// As `/v1/accounts` has them, so that they add up to everything.
    pub accounts: Vec<WidgetAccount>,
    /// Every one that is in a day here, by name.
    pub projects: Vec<WidgetProject>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WidgetAccount {
    pub id: String,
    pub label: String,
    /// Those with a field of their own in `/v1/snapshot` first, then by identity.
    pub windows: Vec<WidgetWindow>,
    /// The one that was used last.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<WidgetSession>,
    /// The oldest first, and none on which nothing was used.
    pub days: Vec<WidgetDay>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WidgetWindow {
    pub identity: String,
    pub label: String,
    pub group: String,
    /// One of those in `scoped` of `/v1/snapshot`: of one model, or of another part of all
    /// that an account is used for.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub scoped: bool,
    /// As in `/v1/snapshot`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_active: Option<bool>,
    pub length_seconds: i64,
    pub used_percent: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<Moment>,
    pub sampled_at: Moment,
    /// How it filled since it began, the oldest first.
    pub points: Vec<WidgetPoint>,
    /// As in `/v1/limits`: the number to show between readings, whether it is an estimate, and
    /// when it stops with nothing new, so that a widget can be drawn again then. All three or
    /// none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live_percentage: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live_is_estimate: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live_until: Option<Moment>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WidgetPoint {
    pub at: Moment,
    pub used_percent: f64,
    /// Nobody read it for a while before this, so no line leads here.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub after_gap: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WidgetSession {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(rename = "costUSD")]
    pub cost_usd: f64,
    pub total_tokens: u64,
    pub first_active_at: Moment,
    pub last_active_at: Moment,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WidgetDay {
    #[serde(serialize_with = "day")]
    pub date: Day,
    #[serde(rename = "costUSD")]
    pub cost_usd: f64,
    /// Of every kind, also what was read from a cache.
    pub total_tokens: u64,
    /// What each cost, in dollars.
    pub models: BTreeMap<String, f64>,
    /// And each project, by its id here.
    pub projects: BTreeMap<String, f64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WidgetProject {
    pub id: String,
    pub name: String,
}
