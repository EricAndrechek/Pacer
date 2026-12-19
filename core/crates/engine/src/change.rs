//! Writing down what somebody set up.

use std::sync::atomic::AtomicBool;
use std::time::Duration;

use pacer_domain::settings::SettingName;
use pacer_domain::{SettingChange, UtcMs};
use pacer_ports::{Batch, StoreError, StoreResult, WriterRole};
use serde_json::Value;

use crate::{Engine, News};

/// A setting that was changed, as it stands now.
#[derive(Debug, Clone, PartialEq)]
pub struct Changed {
    pub setting: SettingChange,
    pub news: News,
}

impl Engine<'_> {
    /// Sets `name` to `value`, or takes back with `None` what was said of it. It is in the
    /// store when this returns, or on an error nothing was changed.
    ///
    /// It waits for `patience` for whoever writes to the store, and after that for as long as
    /// it takes to count by new prices, where those just came, until `stopping` is set.
    pub fn change(
        &self,
        name: &SettingName,
        value: Option<&Value>,
        writer: WriterRole,
        patience: Duration,
        stopping: &AtomicBool,
    ) -> StoreResult<Changed> {
        let value = value.map(|value| name.settle(value)).transpose()?;
        let mut ledger = self.take_ledger(writer, patience, stopping, &mut |_| {})?;
        let mut news = News {
            from: self.store.revision()?,
            ..News::default()
        };
        if !self.count_anew(ledger.as_mut(), stopping, &mut |_| {}, &mut news)? {
            return Err(StoreError::Busy(writer));
        }
        let here = self.store.id();
        // The latest change counts, and the clock may have been ahead at the last one.
        let last = self.store.setting(&name.key(), &name.scope(here))?;
        let after_last = last.map_or(UtcMs(0), |last| UtcMs(last.at.0 + 1));
        let at = self.clock.now().max(after_last);
        let setting = name.change(value, at, here.clone());
        let batch = Batch {
            settings: vec![setting.clone()],
            only_copy: true,
            ..Batch::default()
        };
        let changes = ledger.apply(batch, self.rules)?;
        news.add(&changes, None);
        news.to = self.store.revision()?;
        Ok(Changed { setting, news })
    }
}

#[cfg(test)]
mod tests {
    use pacer_ports::{Store, Views};
    use serde_json::json;

    use super::*;
    use crate::NEVER;
    use crate::testing::Machine;

    const NO_TIME: Duration = Duration::ZERO;

    fn change(
        machine: &Machine,
        name: &SettingName,
        value: Option<&Value>,
    ) -> StoreResult<Changed> {
        let engine = machine.engine();
        engine.change(name, value, WriterRole::Command, NO_TIME, &NEVER)
    }

    #[test]
    fn the_last_word_counts_though_the_clock_was_set_back() {
        let machine = Machine::new();
        let name = SettingName::AlertReset;
        let on = change(&machine, &name, Some(&json!({ "on": true }))).unwrap();
        assert!(on.news.to > on.news.from);
        assert!(on.news.topics.contains(&pacer_ports::Topic::Settings));
        machine.clock.set(UtcMs(1));
        let back = change(&machine, &name, None).unwrap();
        assert_eq!(back.setting.at, UtcMs(on.setting.at.0 + 1));
        assert_eq!(
            machine.store.settings().unwrap().value,
            [back.setting],
            "taken back is said too"
        );
    }

    #[test]
    fn what_cannot_be_used_or_not_yet_changes_nothing() {
        let machine = Machine::new();
        let name = SettingName::AlertReset;
        let refused = change(&machine, &name, Some(&json!({ "on": "yes" })));
        assert!(matches!(refused, Err(StoreError::Invalid(_))));

        let ledger = machine.store.writer(WriterRole::Daemon).unwrap();
        let busy = change(&machine, &name, Some(&json!({ "on": true })));
        assert_eq!(busy, Err(StoreError::Busy(WriterRole::Daemon)));
        drop(ledger);
        assert!(machine.store.settings().unwrap().value.is_empty());
    }
}
