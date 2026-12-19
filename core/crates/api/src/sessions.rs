//! `/v1/sessions` and `/v1/session`: what is being worked on.

use serde::Serialize;

use crate::Moment;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Sessions {
    pub schema_version: u32,
    pub generated_at: Moment,
    /// The one used last first.
    pub sessions: Vec<SessionRow>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionRow {
    pub session_id: String,
    /// Whose its last request was.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    /// Whose the next one would be.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_account_id: Option<String>,
    /// The one it used most.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// Where its repository comes from.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    pub last_active_at: Moment,
    pub activity: Activity,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Activity {
    Active,
    Recent,
    Idle,
}

impl Activity {
    /// Of something that was used this long ago.
    pub fn after(seconds: i64) -> Self {
        match seconds {
            ..=300 => Self::Active,
            301..=3600 => Self::Recent,
            _ => Self::Idle,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    pub schema_version: u32,
    pub generated_at: Moment,
    pub session_id: String,
    /// The one it used last.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// All it used in the quarter of an hour before its last request, the latest
    /// first: agents it started use models of their own under its id.
    pub models: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_account_id: Option<String>,
    /// Since when that account is the one of the ordinary login.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_account_since: Option<Moment>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_active_at: Option<Moment>,
}
