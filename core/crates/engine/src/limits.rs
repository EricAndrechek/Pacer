//! How much of each limit is used.

use std::collections::BTreeMap;

use pacer_domain::{AccountId, LimitId, LimitReading, UtcMs};
use pacer_ports::{Store, StoreResult};

/// The last reading of each limit of `account`, or of every account, whichever source
/// it is from. Limits that are no more are left out.
pub fn limits_now(
    store: &dyn Store,
    account: Option<&AccountId>,
    now: UtcMs,
) -> StoreResult<Vec<LimitReading>> {
    let readings = store.latest_limits(account, now)?.value;
    let mut newest: BTreeMap<LimitId, &LimitReading> = BTreeMap::new();
    for reading in readings
        .iter()
        .filter(|reading| !is_over(reading, &readings, now))
    {
        let best = newest.entry(reading.limit()).or_insert(reading);
        // Two of the same moment differ by what they round. The higher is the safe one.
        let order = |it: &LimitReading| (it.at, it.amount.used_fraction());
        if order(reading) > order(best) {
            *best = reading;
        }
    }
    Ok(newest.into_values().cloned().collect())
}

/// Whether `reading` is of a limit the account does not have any more, or one that
/// counts nothing now. It has ended, and what the same source said after that does not
/// name it. Plans lose windows: the last reading of one would be shown for good.
fn is_over(reading: &LimitReading, all: &[LimitReading], now: UtcMs) -> bool {
    let length = reading.length_ms.unwrap_or_default();
    let ended = match reading.resets {
        Some(resets) => resets,
        None => UtcMs(reading.at.0.saturating_add(length)),
    };
    let same = |other: &&LimitReading| {
        (&other.source, &other.provider, &other.account)
            == (&reading.source, &reading.provider, &reading.account)
    };
    ended <= now && all.iter().filter(same).any(|other| other.at > ended)
}

#[cfg(test)]
mod tests {
    use pacer_domain::{
        Amount, Extras, LimitScope, ProviderId, SourceId, WindowId, WindowKind, WriterId,
    };
    use pacer_ports::testing::{FlatRules, MemoryStore};
    use pacer_ports::{Batch, WriterRole};

    use super::*;

    const HOUR: i64 = 3_600_000;

    fn reading(window: &str, source: &str, at: i64, used: f64, resets: i64) -> LimitReading {
        LimitReading {
            provider: ProviderId::new("agent"),
            writer: WriterId::new("w1"),
            other_writers: vec![],
            at: UtcMs(at * HOUR),
            source: SourceId::new(source),
            account: Some(AccountId::in_realm("acme", "one")),
            session: None,
            login: None,
            window: WindowId::new(window),
            label: None,
            kind: WindowKind::Rolling,
            length_ms: Some(5 * HOUR),
            scope: LimitScope::Account,
            scope_of: None,
            amount: Amount::share(used),
            step: None,
            low_by: None,
            starts: None,
            resets: Some(UtcMs(resets * HOUR)),
            at_end: vec![],
            refusing: None,
            extras: Extras::default(),
        }
    }

    fn now(readings: Vec<LimitReading>, hour: i64) -> Vec<(String, f64)> {
        let store = MemoryStore::default();
        let facts = readings.into_iter().map(Into::into).collect();
        let batch = Batch {
            facts,
            ..Batch::default()
        };
        let mut ledger = store.writer(WriterRole::Command).unwrap();
        ledger.apply(batch, &FlatRules::default()).unwrap();
        drop(ledger);
        let found = limits_now(&store, None, UtcMs(hour * HOUR)).unwrap();
        let found = found.into_iter();
        found
            .map(|it| (it.window.to_string(), it.amount.used_fraction().unwrap()))
            .collect()
    }

    #[test]
    fn the_newest_reading_of_each_limit_from_any_source() {
        let readings = vec![
            reading("short", "plugin", 1, 0.2, 5),
            reading("short", "statusline", 2, 0.3, 5),
            reading("long", "plugin", 1, 0.1, 100),
        ];
        assert_eq!(
            now(readings, 3),
            [("long".into(), 0.1), ("short".into(), 0.3)]
        );
    }

    #[test]
    fn a_window_that_ended_and_is_not_named_any_more_is_gone() {
        let short = reading("short", "plugin", 1, 0.9, 5);
        let long = |at| reading("long", "plugin", at, 0.1, 100);
        // Nothing was said since: nobody knows that it is gone.
        assert_eq!(now(vec![short.clone(), long(4)], 6).len(), 2);
        // Said before it ended, when a limit that did not move was not repeated.
        assert_eq!(now(vec![short.clone(), long(5)], 6).len(), 2);
        assert_eq!(now(vec![short, long(6)], 6), [("long".into(), 0.1)]);
    }
}
