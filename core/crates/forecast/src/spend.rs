//! What was spent on what a limit counts: the money its points are paid in.
//!
//! A limit's points stand for some amount of use. How much use one point is can change: a
//! plan is made larger for a while, or smaller again. What a person spends in a window
//! changes much less. So the spend rules say how much more will be spent before the reset,
//! from past moments in money, and turn it into points at the rate the window open now has
//! paid so far.

use pacer_domain::{SLOT_MS, Slot};

use crate::RECENT;
use crate::windows::Window;

/// The money spent on what one limit counts, by quarter hour of UTC: of the account the limit
/// is of, and of a limit of one model, of that model alone. Requests that have no price are
/// not in it, nor those of `<synthetic>`, which are not requests.
///
/// A quarter hour counts once it is over: only then is all of it known.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Spend {
    /// When each quarter hour that something was spent in ended, the oldest first.
    ends: Vec<i64>,
    /// How much had been spent by then, since the first of them, in dollars.
    by: Vec<f64>,
}

impl Spend {
    /// From what was spent in each quarter hour, in dollars, in any order: a quarter hour
    /// given twice counts twice. What is not a number of dollars over nothing is left out.
    pub fn of(spent: impl IntoIterator<Item = (Slot, f64)>) -> Self {
        let mut slots: Vec<(i64, f64)> = spent
            .into_iter()
            .filter(|(_, dollars)| dollars.is_finite() && *dollars > 0.0)
            .map(|(slot, dollars)| (slot.0, dollars))
            .collect();
        // The same quarter hours give the same sums, in whatever order they came.
        slots.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
        let mut spend = Self::default();
        let mut sum = 0.0;
        for (slot, dollars) in slots {
            sum += dollars;
            let end = (slot + 1).saturating_mul(SLOT_MS);
            if spend.ends.last() == Some(&end) {
                if let Some(last) = spend.by.last_mut() {
                    *last = sum;
                }
                continue;
            }
            spend.ends.push(end);
            spend.by.push(sum);
        }
        spend
    }

    /// Spent in the quarter hours that were over by `at`.
    pub(crate) fn by(&self, at: i64) -> f64 {
        let over = self.ends.partition_point(|end| *end <= at);
        over.checked_sub(1).map_or(0.0, |last| self.by[last])
    }

    /// Spent in the quarter hours that were over after `from` and by `to`.
    pub(crate) fn between(&self, from: i64, to: i64) -> f64 {
        (self.by(to) - self.by(from)).max(0.0)
    }

    pub(crate) fn bytes(&self) -> usize {
        self.ends.len() * (size_of::<i64>() + size_of::<f64>())
    }
}

/// What was spent in a window by one moment, as was known then.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Spent {
    /// Since the window began, or since it was last given back.
    pub since: f64,
    /// Over the last tenth of the window.
    pub recent: f64,
    /// How much the level rose over the same time, as known when the last quarter hour of it
    /// was over: the points that money paid for.
    pub risen: f64,
}

impl Spent {
    /// Of `window` at `at`, from what was spent on it.
    pub fn of(window: &Window, spend: &Spend, at: i64, length_ms: i64) -> Self {
        let (since, base) = window.since(at);
        // The level when the last quarter hour that counts was over.
        let paid_to = at.div_euclid(SLOT_MS).saturating_mul(SLOT_MS);
        let risen = match paid_to > since {
            true => window
                .level(paid_to)
                .map_or(0.0, |level| (level - base).max(0.0)),
            false => 0.0,
        };
        let recent = (RECENT * length_ms as f64) as i64;
        Self {
            since: spend.between(since, at),
            recent: spend.between(at - recent, at),
            risen,
        }
    }
}

/// Of a finished window at one snapshot: what was spent by then, and after it to the end.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct SpentThen {
    pub spent: Spent,
    pub to_come: f64,
}
