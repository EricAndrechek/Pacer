//! Which windows were reset before their time, by the rule that the alert for it goes by
//! ([`pacer_domain::early`]).

use std::collections::BTreeMap;

use pacer_domain::early::Falls;
use pacer_domain::{LimitId, LimitReading, UtcMs, same_cycle};
use pacer_engine::limits::{Believed, LimitNow, levels_after};
use pacer_ports::StoreResult;

use super::Answers;
use crate::keep::LATE_MS;

/// What the readings of each limit's window said so far, by the limit, to go on from: the
/// whole window is read once, and then what is new since.
pub type Watched = BTreeMap<LimitId, Watch>;

#[derive(Debug, Clone)]
pub struct Watch {
    /// The window's, as it was first said.
    resets: UtcMs,
    /// Every reading before this was heard. Later ones can still be stored with a time
    /// before the newest, so they are heard again each time.
    until: UtcMs,
    /// What was believed of them, to believe those after them by as all of them at once would
    /// be ([`levels_after`]).
    belief: Believed,
    falls: Falls,
}

/// Of a window whose readings were heard up to after `read`, all of it is heard again.
pub fn forget_since(watched: &mut Watched, read: UtcMs) {
    watched.retain(|_, watch| watch.until <= read);
}

impl Answers<'_> {
    /// When each window of `all` that was reset early was first read low, until the time that
    /// it is to be reset. Of one without that time nothing is said: it did not stay.
    pub(super) fn resets_early(&self, all: &[LimitNow]) -> StoreResult<BTreeMap<LimitId, UtcMs>> {
        let (taken, mut before) = self.keep.take_watched(self.store, self.now)?;
        let mut watched = Watched::new();
        let mut early = BTreeMap::new();
        for limit in all {
            let LimitNow {
                reading, window, ..
            } = limit;
            let Some(resets) = reading.resets.filter(|resets| *resets > self.now) else {
                continue;
            };
            let (id, length) = (reading.limit(), window.length_ms);
            // Two readings of one window can be some seconds apart about it: the first counts.
            let kept = before.remove(&id);
            let kept = kept.filter(|it| same_cycle(Some(it.resets), resets, length));
            let mut watch = kept.unwrap_or(Watch {
                resets,
                until: UtcMs(resets.0 - length),
                belief: Believed::default(),
                falls: Falls::default(),
            });
            let history = self.store.limit_history(&id, watch.until)?.value;
            // What has no time of its own says nothing of when it fell.
            let is_its = |said: &&LimitReading| {
                let is_now = said.at <= self.now && !said.undated;
                is_now && same_cycle(said.resets, watch.resets, length)
            };
            let mut its: Vec<&LimitReading> = history.iter().filter(is_its).collect();
            // A limit has a history of each source, one after the other.
            its.sort_by_key(|said| said.at);
            // The levels that the window shows, and that the alert hears: of two sources, the
            // lower is not believed at once. What is settled is believed for good; what may still
            // be stored before it, on a copy.
            let settled = UtcMs(self.now.0 - LATE_MS).max(watch.until);
            let (old, new) = its.split_at(its.partition_point(|it| it.at < settled));
            for reading in levels_after(&mut watch.belief, old) {
                watch.falls.hear(reading, length);
            }
            watch.until = settled;
            let (mut belief, mut falls) = (watch.belief.clone(), watch.falls.clone());
            for reading in levels_after(&mut belief, new) {
                falls.hear(reading, length);
            }
            if let Some(at) = falls.reset_early_at() {
                early.insert(id.clone(), at);
            }
            watched.insert(id, watch);
        }
        self.keep.leave_watched(taken, watched);
        Ok(early)
    }
}
