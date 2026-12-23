//! Which models are still without a price after a price list was fetched that is newer than
//! their first request. Only then is one worth telling to the people who add prices (as
//! Pacer 0.9 does, `docs/telemetry-plan.md`, "Unpriced models"): on the day a model comes out
//! the list of the day before has no price for it, and every report from that list is for a
//! price that the list of the same morning already has (2026-12-22, PACER-4T and PACER-4V).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use pacer_domain::price::{Prices, claude_name};
use pacer_domain::{ModelId, Slot, SlotSpan, UtcMs};
use pacer_engine::price_list;
use pacer_ports::{Clock, Dim, Grain, Store, UsageQuery, Web};
use pacer_reports::words::ClaudeModel;

use crate::prices::{self, Fetched};

/// How far back a request counts. Whoever looks at the costs of an older day does not wait
/// for a price, and the list is fetched hourly while there is one that lacks it.
pub const LATE_MS: i64 = 2 * 24 * 60 * 60 * 1000;

/// Asks for the list. When a server gave one, a new or the same, it is as fresh as a list
/// gets (a 200: nothing here asks with a condition, so no 304 comes back), and each model
/// that something was used of before the fetch began, and that it still lacks, is said once
/// by this run (`told`). The one who sends keeps which were told for good, so that a daemon
/// that was started again says them again to it, and no further.
///
/// A fetch that failed says nothing: the list is as old as it was, and what the model was
/// first used with is no news to the people who add prices.
pub fn fetch_and_tell(
    web: &dyn Web,
    store: &dyn Store,
    data: &Path,
    clock: &dyn Clock,
    told: &Mutex<BTreeSet<ClaudeModel>>,
    say: impl Fn(ClaudeModel),
) -> Fetched {
    let began = clock.now();
    let fetched = prices::fetch(web, data, began);
    if matches!(fetched, Fetched::Same | Fetched::New(_)) {
        let text = std::fs::read_to_string(data.join(prices::FILE)).ok();
        let list = Prices::from(&price_list(text.as_deref()).0);
        let models = after_a_fresh_list(store, &list, began, clock.now());
        let mut told = told.lock().unwrap_or_else(PoisonError::into_inner);
        for model in models {
            if told.insert(model.clone()) {
                say(model);
            }
        }
    }
    fetched
}

/// The versioned Claude models that something was used of since `now - LATE_MS` which the
/// list does not have, and whose first such request is not after `began`, when the fetch
/// that got `list` began. A request made while or after the fetch could be of a model that
/// the list was made before; it waits for the next one.
///
/// A name that is no versioned Claude id (an alias, a gateway's, `<synthetic>`) is never
/// among them. They are counted by the day's report and not named.
pub fn after_a_fresh_list(
    store: &dyn Store,
    list: &Prices,
    began: UtcMs,
    now: UtcMs,
) -> Vec<ClaudeModel> {
    let used = store.usage(&UsageQuery {
        span: Some(SlotSpan {
            from: UtcMs(now.0 - LATE_MS).slot(),
            to: Slot(now.slot().0 + 1),
        }),
        grain: Grain::Slot,
        by: vec![Dim::Model],
        ..UsageQuery::default()
    });
    let Ok(used) = used else {
        return vec![];
    };
    // The model by the name the list would have, and the first request that it had none.
    let mut first: BTreeMap<ClaudeModel, UtcMs> = BTreeMap::new();
    for row in &used.value {
        let Some(Some(name)) = row.by.first() else {
            continue;
        };
        let model = claude_name(name).and_then(|name| ClaudeModel::read(&name));
        let Some(model) = model.filter(|_| row.usage.unpriced > 0) else {
            continue;
        };
        // Priced under a record that begins later, or by the list as it is now: not missing.
        if list.name(&ModelId::new(name.as_str())).is_some() {
            continue;
        }
        let at = first.entry(model).or_insert(row.first);
        *at = (*at).min(row.first);
    }
    let models: BTreeSet<_> = first
        .into_iter()
        .filter(|(_, first)| *first <= began)
        .map(|(model, _)| model)
        .collect();
    models.into_iter().collect()
}

#[cfg(test)]
mod tests;
