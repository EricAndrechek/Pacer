//! Writing down what somebody set up.

use std::sync::atomic::AtomicBool;
use std::time::Duration;

use pacer_domain::UtcMs;
use pacer_domain::settings::SettingName;
use pacer_ports::{Batch, StoreError, StoreResult, WriterRole};
use serde_json::Value;

use crate::catch_up::Reach;
use crate::{Engine, News};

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
    ) -> StoreResult<News> {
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
        let before = last.as_ref().and_then(|last| last.value.as_ref());
        let value = name.going_on(value, before);
        let after_last = last.map_or(UtcMs(0), |last| UtcMs(last.at.0 + 1));
        let at = self.clock.now().max(after_last);
        let batch = Batch {
            settings: vec![name.change(value, at, here.clone())],
            only_copy: true,
            ..Batch::default()
        };
        let changes = ledger.apply(batch, self.rules)?;
        news.add(&changes, Reach::default());
        news.to = self.store.revision()?;
        Ok(news)
    }
}

#[cfg(test)]
mod tests {
    use pacer_domain::ProjectId;
    use pacer_ports::{Store, Views};
    use serde_json::json;

    use super::*;
    use crate::NEVER;
    use crate::testing::Machine;

    const NO_TIME: Duration = Duration::ZERO;

    fn change(machine: &Machine, name: &SettingName, value: Option<&Value>) -> StoreResult<News> {
        let engine = machine.engine();
        engine.change(name, value, WriterRole::Command, NO_TIME, &NEVER)
    }

    #[test]
    fn the_last_word_counts_though_the_clock_was_set_back() {
        let machine = Machine::new();
        let name = SettingName::AlertReset;
        let news = change(&machine, &name, Some(&json!({ "on": true }))).unwrap();
        assert!(news.to > news.from);
        assert!(news.topics.contains(&pacer_ports::Topic::Settings));
        let on = machine.store.settings().unwrap().value.remove(0);
        machine.clock.set(UtcMs(1));
        change(&machine, &name, None).unwrap();
        let all = machine.store.settings().unwrap().value;
        // Taken back is said too.
        assert_eq!(all.len(), 1);
        assert_eq!((all[0].at.0, &all[0].value), (on.at.0 + 1, &None));
    }

    /// What the app before this one made the colour of. Whoever chooses another one, and then
    /// none, is back at the one that the project always had.
    #[test]
    fn the_seed_of_a_colour_outlives_what_somebody_chooses() {
        let machine = Machine::new();
        let name = SettingName::ProjectColor(ProjectId::new("git:x/a"));
        let now = || machine.store.settings().unwrap().value.remove(0).value;
        change(&machine, &name, None).unwrap();
        assert_eq!(now(), None);
        let seed = json!({ "seed": "0123456789abcdef" });
        change(&machine, &name, Some(&seed)).unwrap();
        change(&machine, &name, Some(&json!({ "hex": "#2f80ed" }))).unwrap();
        let both = json!({ "hex": "#2f80ed", "seed": "0123456789abcdef" });
        assert_eq!(now(), Some(both));
        change(&machine, &name, None).unwrap();
        assert_eq!(now(), Some(seed));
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
