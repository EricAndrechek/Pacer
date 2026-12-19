//! Every minute of every limit.

use std::collections::BTreeMap;

use pacer_domain::{AccountLinks, UtcMs};
use pacer_ports::Store;

use super::Held;
use crate::error::Result;
use crate::old::OldStore;
use crate::readings::minutes;

/// What is here, of how many limits, and the rows that name none.
pub fn check(
    old: &OldStore,
    store: &dyn Store,
    owners: &AccountLinks,
) -> Result<(Held, usize, u64)> {
    let owner = |reading: &_| owners.account_of_reading(reading).cloned();
    let (series, unnamed) = minutes(old, owner, store.id())?;
    let mut held = Held::default();
    let mut limits = 0;
    for (of, there) in &series {
        limits += 1;
        let history = store.limit_history(&of.limit, UtcMs(0))?.value;
        let history = history.iter().filter(|reading| reading.source == of.source);
        let here: BTreeMap<_, _> = history
            .filter_map(|reading| {
                let share = reading.amount.used_fraction()?;
                Some((reading.at.0.div_euclid(60_000), (reading.at, share)))
            })
            .collect();
        for (minute, last) in there {
            held.there += 1;
            let is = |share: f64, percent: f64| (share * 100.0 - percent).abs() < 1e-6;
            match here.get(minute) {
                None => held.missing += 1,
                Some((at, _)) if *at > last.at => {} // a later one of the same minute
                Some((at, share)) => {
                    let (low, high) = last.percent;
                    let is_same = *at == last.at && (is(*share, low) || is(*share, high));
                    held.wrong += u64::from(!is_same);
                }
            }
        }
    }
    Ok((held, limits, unnamed))
}
