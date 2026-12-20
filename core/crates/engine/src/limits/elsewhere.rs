//! What the limits of the other accounts did, for whoever wants to know whose doing it was
//! that one was reset.

use std::collections::BTreeMap;
use std::ops::Range;

use pacer_domain::gate::Reading;
use pacer_domain::{AccountId, LimitId, LimitScope, ProviderId, UtcMs};
use pacer_ports::{StoreResult, Views};

use super::logins::length;
use super::windows;

/// The levels of one limit, the oldest first.
#[derive(Debug, Clone, PartialEq)]
pub struct Levels {
    pub limit: LimitId,
    pub length_ms: i64,
    pub levels: Vec<Reading>,
}

/// Of `time`, for every account of `agent` but `account`, the limits that count everything.
pub fn levels_elsewhere(
    views: &dyn Views,
    agent: &ProviderId,
    account: &AccountId,
    time: &Range<UtcMs>,
) -> StoreResult<Vec<Levels>> {
    let mut limits = BTreeMap::new();
    for reading in views.latest_limits(None, time.end)?.value {
        let is_other = reading.account.as_ref().is_some_and(|its| its != account);
        let counts_everything = reading.scope == LimitScope::Account;
        if reading.provider == *agent && is_other && counts_everything && reading.at >= time.start {
            limits.insert(reading.limit(), length(&reading));
        }
    }
    let mut all = vec![];
    for (limit, length_ms) in limits {
        let history = views.limit_history(&limit, time.start)?.value;
        let its: Vec<_> = history.iter().filter(|it| it.at < time.end).collect();
        let levels = windows::levels(&its);
        all.push(Levels {
            limit,
            length_ms,
            levels,
        });
    }
    Ok(all)
}
