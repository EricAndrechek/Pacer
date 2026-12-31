//! Stop or go on, and how long that holds (V1 to V3).

use serde::{Deserialize, Serialize};

use super::{Bar, Window};

/// A window that work has to wait for, and why. Written down with a [`Wait`](super::Wait).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Stop {
    pub account: String,
    pub id: String,
    pub label: String,
    pub percent: f64,
    pub resets_in: Option<i64>,
    pub why: Why,
    /// It holds from here on. For [`Why::Room`], the level with just enough room.
    pub limit: f64,
    /// The window's safe limit when it was judged, and whether that is what `limit`
    /// comes from rather than a cap.
    pub safe: i64,
    pub from_safe: bool,
    /// Another window is full too and says no time, so work may not go on when this
    /// one resets.
    pub others_undated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Why {
    /// At or over its limit.
    Limit,
    /// The provider refuses requests over it, whatever the percentage.
    Refused,
    /// Under its limit after a switch of login, but by less than this many points,
    /// which everyone waiting would use up at once (A2).
    Room(i64),
}

impl Stop {
    pub fn is(&self, other: &Self) -> bool {
        self.id == other.id && self.account == other.account
    }

    /// Later than any known one when unknown.
    fn resets_last(&self) -> i64 {
        self.resets_in.unwrap_or(i64::MAX)
    }
}

/// Every window that is at its limit, in the order given (V1). One whose reset is due
/// tells of a window that has ended.
pub fn full(windows: &[Window], bar: Bar) -> Vec<Stop> {
    let judged = windows.iter().filter(|window| !window.is_due());
    judged
        .filter_map(|window| {
            let limit = window.limit(bar);
            let why = if window.refusing {
                Why::Refused
            } else if window.percent >= limit {
                Why::Limit
            } else {
                return None;
            };
            Some(stop(window, why, limit, bar))
        })
        .collect()
}

pub(super) fn stop(window: &Window, why: Why, limit: f64, bar: Bar) -> Stop {
    Stop {
        account: window.account.clone(),
        id: window.id.clone(),
        label: window.label.clone(),
        percent: window.percent,
        resets_in: window.resets_in,
        why,
        limit,
        safe: window.safe_limit(),
        from_safe: bar.cap.is_none_or(|cap| window.limit(bar) < cap),
        others_undated: false,
    }
}

/// The one of `full` that a pause is named after: the last to reset, as that is when
/// work can go on (V2).
pub fn named(full: &[Stop]) -> Option<Stop> {
    let dated = || full.iter().filter(|stop| stop.resets_in.is_some());
    let mut last = dated().next().or(full.first())?;
    for stop in dated() {
        if stop.resets_last() > last.resets_last() {
            last = stop;
        }
    }
    Some(Stop {
        others_undated: last.resets_in.is_some() && dated().count() < full.len(),
        ..last.clone()
    })
}

/// What the gate says: `None` is go.
pub fn pause(windows: &[Window], bar: Bar) -> Option<Stop> {
    named(&full(windows, bar))
}

/// What ends a go first: a window that reaches its limit at its burn.
#[derive(Debug, Clone, PartialEq)]
pub struct GoEnd {
    /// From now, in seconds.
    pub after: f64,
    pub label: String,
    pub limit: f64,
    pub burn: f64,
}

/// Sooner than this nobody has looked again, so asking again would say the same.
const SHORTEST_GO: f64 = 60.0;

/// Nothing when no window climbs, or each resets before it is full.
pub fn go_end(windows: &[Window], bar: Bar) -> Option<GoEnd> {
    let mut first: Option<GoEnd> = None;
    for window in windows.iter().filter(|window| !window.is_due()) {
        let Some(burn) = window.burn().filter(|burn| *burn > 0.0) else {
            continue;
        };
        let limit = window.limit(bar);
        let after = (limit - window.percent).max(0.0) / burn * 3600.0;
        let resets_before = window.resets_in.is_some_and(|reset| after > reset as f64);
        if !resets_before && first.as_ref().is_none_or(|first| after < first.after) {
            first = Some(GoEnd {
                after,
                label: window.label.clone(),
                limit,
                burn,
            });
        }
    }
    first
}

/// For how many seconds a go holds (V3), at most `max_age`.
pub fn go_life(end: Option<&GoEnd>, max_age: i64) -> f64 {
    let longest = max_age.max(0) as f64;
    end.map_or(longest, |end| end.after.max(SHORTEST_GO).min(longest))
}

#[cfg(test)]
pub(super) mod tests;
