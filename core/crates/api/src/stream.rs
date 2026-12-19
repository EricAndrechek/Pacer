//! `/v1/stream`: server-sent events. `snapshot` with what `/v1/snapshot` answers, at
//! once and after each change, and `account` when another account is logged in.

use serde::Serialize;

use crate::{Moment, to_json};

/// Sent now and then, so that both ends notice when the other is gone.
pub const KEEPALIVE: &str = ": keepalive\n\n";

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountChange {
    pub active_account_id: String,
    pub since: Moment,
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
