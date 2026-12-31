//! What a wait holds to, and what lets it go (T2, T3).

use serde::{Deserialize, Serialize};

use super::{SECOND_MS, Stop, Why, Window};
use crate::{UtcMs, same_cycle};

/// The window that paused work, at the limit it had then. Kept for the whole wait: a
/// safe limit rises as soon as everyone stops, and that is no room. Written down with a
/// [`Wait`](super::Wait).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Anchor {
    pub stop: Stop,
    pub resets: Option<UtcMs>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Release {
    /// Its time came, or it is in another cycle already.
    Reset,
    /// It is used less than where it paused.
    Fell,
}

impl Anchor {
    pub fn new(stop: Stop, now: UtcMs) -> Self {
        let resets = stop.resets_in.map(|seconds| after(now, seconds));
        Self { stop, resets }
    }

    /// Seconds until it resets, the last part of one counted whole.
    pub fn left(&self, now: UtcMs) -> Option<i64> {
        let left = |resets: UtcMs| (resets.0 - now.0).max(0);
        self.resets.map(|resets| ceil_seconds(left(resets)))
    }

    /// Why it no longer holds. A window that is missing from `windows` holds until its reset:
    /// that nobody speaks of it does not make it empty. One that never said when that is has
    /// nothing left to hold for: it was a refusal and no more, which is over after a while.
    pub fn release(&self, windows: &[Window], now: UtcMs) -> Option<Release> {
        if self.resets.is_some_and(|resets| now >= resets) {
            return Some(Release::Reset);
        }
        let stop = &self.stop;
        let window = windows
            .iter()
            .find(|window| window.is(&stop.account, &stop.id));
        let Some(window) = window else {
            let is_told_of = windows.iter().any(|it| it.account == stop.account);
            return (self.resets.is_none() && is_told_of).then_some(Release::Reset);
        };
        if window.is_due() || self.is_another_cycle(window, now) {
            return Some(Release::Reset);
        }
        let below = match stop.why {
            // The level with just enough room is enough.
            Why::Room(_) => window.percent <= stop.limit,
            Why::Limit | Why::Refused => window.percent < stop.limit,
        };
        (below && !window.refusing).then_some(Release::Fell)
    }

    fn is_another_cycle(&self, window: &Window, now: UtcMs) -> bool {
        let (Some(held), Some(seconds)) = (self.resets, window.resets_in) else {
            return false;
        };
        !same_cycle(Some(after(now, seconds)), held, window.length_ms)
    }
}

pub(super) fn after(now: UtcMs, seconds: i64) -> UtcMs {
    UtcMs(now.0.saturating_add(seconds.saturating_mul(SECOND_MS)))
}

pub(super) fn ceil_seconds(ms: i64) -> i64 {
    ms.div_euclid(SECOND_MS) + i64::from(ms.rem_euclid(SECOND_MS) > 0)
}
