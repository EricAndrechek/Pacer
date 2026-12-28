//! How often a limit was nearly or fully used.

use std::collections::BTreeMap;

use pacer_api::{CyclesOfOne, LimitCycles, Moment, percent, public_id};
use pacer_domain::{AccountId, LimitId, LimitScope, UtcMs};
use pacer_engine::limits::LimitNow;
use pacer_ports::StoreResult;

use super::accounts::in_order;
use super::{Answers, Whose};

impl Answers<'_> {
    /// `/v1/limits/cycles`: of everybody, unless somebody is asked for. One cycle is one
    /// window, until its limit is reset.
    pub fn limit_cycles(&self, whose: Option<&Whose>) -> StoreResult<LimitCycles> {
        let revision = self.keep.told(self.store)?.0;
        let cycles = self.keep.cycles(self.store, self.now)?;
        let limits = self.keep.limits(self.store, self.now)?;
        // Of one limit there are two where its provider named it at first and only numbered it
        // later.
        let mut all: BTreeMap<(Option<&AccountId>, String), BTreeMap<UtcMs, f64>> = BTreeMap::new();
        for (limit, windows) in &cycles.of {
            let account = limit.account.as_ref();
            let is_asked_for = match whose {
                None => true,
                Some(Whose::Account(whose)) => account == Some(whose),
                Some(Whose::Nobody) => account.is_none(),
            };
            // Nothing gives a pool back.
            if !is_asked_for || limit.scope == LimitScope::Pool {
                continue;
            }
            let of = all.entry((account, shown_as(limit, &limits))).or_default();
            for (end, highest) in windows.range(..=self.now) {
                let there = of.entry(*end).or_insert(*highest);
                *there = highest.max(*there);
            }
        }
        let known = self.keep.accounts(self.store, self.now)?;
        let listed = in_order(&known, &(self.switcher)());
        let place = |account: Option<&AccountId>| {
            let place = listed.iter().position(|(id, _)| Some(*id) == account);
            place.unwrap_or(listed.len())
        };
        let mut all: Vec<_> = all.into_iter().filter(|(_, it)| !it.is_empty()).collect();
        all.sort_by_key(|((account, _), _)| place(*account));
        let cycles = all.into_iter().map(|((account, window), highest)| {
            let mut counted = CyclesOfOne {
                account: account.map(|id| public_id(id).to_owned()),
                window,
                ..CyclesOfOne::default()
            };
            for highest in highest.into_values() {
                counted.add(percent(highest));
            }
            counted
        });
        let cycles = cycles.collect();
        Ok(LimitCycles::new(Moment(self.now), revision, cycles))
    }
}

/// The identity that `/v1/limits` has for it, if it is still there. What a number is of is the
/// same for every account, so of one that is gone another's says it.
pub(super) fn shown_as(limit: &LimitId, now: &[LimitNow]) -> String {
    let identity = limit.identity();
    let is_it = |it: &&LimitNow| it.reading.provider == limit.provider && it.is_also(&identity);
    let is_its = |it: &&LimitNow| is_it(it) && it.reading.account == limit.account;
    let shown = now.iter().find(is_its).or_else(|| now.iter().find(is_it));
    shown.map_or(identity, |it| it.reading.identity())
}
