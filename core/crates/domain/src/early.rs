//! That a limit was reset before its time: it fell to nothing in the middle of its window,
//! and the moment of its reset stayed where it was. One rule for the alert that tells of it
//! and for what the API says of a window, so that the two never disagree.

use serde::{Deserialize, Serialize};

use crate::gate::Reading;
use crate::{UtcMs, same_cycle};

const MINUTE_MS: i64 = 60_000;
const DAY_MS: i64 = 24 * 60 * MINUTE_MS;

/// As good as empty. Work goes on after a reset, and the first answer counts already.
const LOW: f64 = 5.0;
/// From where a fall says something. A short limit is filled and emptied so often that it
/// takes more.
const HIGH_OF_DAYS: f64 = 15.0;
const HIGH_OF_HOURS: f64 = 25.0;
/// It stays low for this long, or it was one wrong answer.
const SURE_MS: i64 = 4 * MINUTE_MS;
/// And before that it had this long to go, or it was reset when it was due. Limits are read
/// every few minutes, so the last level before a reset that was due is closer to it than this.
pub const LEAD_MS: i64 = 30 * MINUTE_MS;
/// Servers give one moment a little differently each time.
pub const JITTER_MS: i64 = 5 * MINUTE_MS;

/// A limit that fell in the middle of its window. The alerts remember it as it is written,
/// so its fields keep their names.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Fell {
    pub from: f64,
    pub to: f64,
    /// When it was first read low.
    pub at: UtcMs,
    /// When it was to be reset, as was said before it fell.
    pub resets: UtcMs,
    /// Since then somebody said that there is no such moment.
    pub is_cleared: bool,
    pub is: Is,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Is {
    /// Once. It may be a wrong answer.
    Seen,
    Sure,
    /// All that there is to say of it was said. Once in a window is enough.
    Told,
}

impl Fell {
    fn between(before: Reading, level: Reading, length_ms: i64) -> Option<Self> {
        let resets = before.resets?;
        let high = match is_of_days(length_ms) {
            true => HIGH_OF_DAYS,
            false => HIGH_OF_HOURS,
        };
        let is_early = resets.0 - before.at.0 >= LEAD_MS;
        let fell = Self {
            from: before.percent,
            to: level.percent,
            at: level.at,
            resets,
            is_cleared: level.resets.is_none(),
            is: Is::Seen,
        };
        (before.percent >= high && is_early && fell.holds_at(level)).then_some(fell)
    }

    /// Whether `level` is as low, and of the same window.
    fn holds_at(&self, level: Reading) -> bool {
        let stays = |resets: UtcMs| resets.0.abs_diff(self.resets.0) <= JITTER_MS.unsigned_abs();
        level.percent <= LOW && level.resets.is_none_or(stays)
    }

    /// That it stayed low for long enough not to be one wrong answer.
    pub fn is_sure(&self) -> bool {
        self.is != Is::Seen
    }
}

/// What the level of a window says that was read after `before`, in the same window. Says
/// whether it is sure from now on that it fell.
pub fn follow(fell: &mut Option<Fell>, before: Reading, level: Reading, length_ms: i64) -> bool {
    match fell {
        None => *fell = Fell::between(before, level, length_ms),
        Some(known) if known.is != Is::Seen => {}
        Some(known) if known.holds_at(level) => {
            known.to = level.percent;
            known.is_cleared |= level.resets.is_none();
            if level.at.0 - known.at.0 >= SURE_MS {
                known.is = Is::Sure;
                return true;
            }
        }
        Some(_) => *fell = None,
    }
    false
}

/// Whether a window is counted in days, not hours.
pub fn is_of_days(length_ms: i64) -> bool {
    length_ms >= DAY_MS
}

/// What the readings of one limit said so far of a fall in its window, heard one after the
/// other as [`follow`] hears them: a new window begins without one.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Falls {
    before: Option<Reading>,
    /// When the window of `before` ends, as far as anybody said.
    ends: Option<UtcMs>,
    fell: Option<Fell>,
}

impl Falls {
    /// Hears the next reading, of a window `length_ms` long. One that is not newer than the
    /// last says nothing new.
    pub fn hear(&mut self, level: Reading, length_ms: i64) {
        let Some(before) = self.before else {
            (self.before, self.ends) = (Some(level), level.resets);
            return;
        };
        if level.at <= before.at {
            return;
        }
        self.before = Some(level);
        let ended = self.ends.is_some_and(|ends| match level.resets {
            Some(_) => !same_cycle(level.resets, ends, length_ms),
            None => level.at >= ends,
        });
        if ended {
            (self.ends, self.fell) = (level.resets, None);
            return;
        }
        self.ends = level.resets.or(self.ends);
        follow(&mut self.fell, before, level, length_ms);
    }

    /// The level heard last.
    pub fn last(&self) -> Option<Reading> {
        self.before
    }

    /// When the window was first read back low, where it is sure that it was reset early.
    pub fn reset_early_at(&self) -> Option<UtcMs> {
        let fell = self.fell.as_ref().filter(|fell| fell.is_sure());
        fell.map(|fell| fell.at)
    }
}

#[cfg(test)]
mod tests;
