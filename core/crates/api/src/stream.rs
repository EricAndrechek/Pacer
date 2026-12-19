//! `/v1/stream`: server-sent events. `snapshot` with what `/v1/snapshot` answers, at
//! once and after each change, and `account` when another account is logged in.
//!
//! `/v1/changes`: only what it is that changed, for whoever asks again for what it shows.

use serde::Serialize;

use crate::{Moment, to_json, write};

/// Sent now and then, so that both ends notice when the other is gone.
pub const KEEPALIVE: &str = ": keepalive\n\n";

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountChange {
    pub active_account_id: String,
    pub since: Moment,
}

/// What answers can be different about. `core/docs/api.md` says which answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Changed {
    Usage,
    Sessions,
    Limits,
    Accounts,
    Projects,
    Settings,
    Gaps,
    /// No answer, but the file that the widgets are drawn from.
    Widgets,
}

impl Changed {
    /// All that answers can be different about.
    pub const ALL: [Self; 7] = [
        Self::Usage,
        Self::Sessions,
        Self::Limits,
        Self::Accounts,
        Self::Projects,
        Self::Settings,
        Self::Gaps,
    ];
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Changes {
    /// What has come until this one is told with it. To go on from after a break.
    pub revision: u64,
    pub topics: Vec<Changed>,
}

pub fn frame<T: Serialize>(event: &str, answer: &T) -> String {
    let mut frame = format!("event: {event}\n");
    for line in to_json(answer).split('\n') {
        frame.push_str("data: ");
        frame.push_str(line);
        frame.push('\n');
    }
    frame.push('\n');
    frame
}

/// The same with its answer in one line.
pub fn short_frame<T: Serialize>(event: &str, answer: &T) -> String {
    let mut line = Vec::new();
    // Cannot fail, see [`to_json`].
    let _ = write(answer, &mut line);
    let line = String::from_utf8(line).unwrap_or_default();
    format!("event: {event}\ndata: {line}\n\n")
}
