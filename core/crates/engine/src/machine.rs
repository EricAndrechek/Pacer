//! Writing down what machine a store is on, and which file it is in: before anything else
//! is stored, so that what was written on each can be told apart.

use std::sync::{Mutex, PoisonError};

use pacer_domain::{MachineObservation, UtcMs};
use pacer_ports::{Batch, Ledger, StoreResult};

use crate::catch_up::Reach;
use crate::{Engine, News};

/// A daemon runs for weeks, and meanwhile a laptop travels and a system is updated.
const ASK_AGAIN: i64 = 60 * 60 * 1000;

/// When this process asked last.
#[derive(Default)]
pub struct AskedHost(Mutex<Option<UtcMs>>);

impl Engine<'_> {
    pub(crate) fn note_machine(&self, ledger: &mut dyn Ledger, news: &mut News) -> StoreResult<()> {
        let Some(host) = self.host else {
            return Ok(());
        };
        let now = self.clock.now();
        let asked = self.asked_host.0.lock();
        let mut asked = asked.unwrap_or_else(PoisonError::into_inner);
        if asked.is_some_and(|asked| (0..ASK_AGAIN).contains(&(now.0 - asked.0))) {
            return Ok(());
        }
        let machines = self.store.machines()?.value;
        let mut own = machines.iter().filter(|it| it.writer == *self.store.id());
        let last = own.next_back();
        // After the last one whatever the clock says now, as the last one is what counts.
        let at = last.map_or(now, |last| now.max(UtcMs(last.at.0 + 1)));
        let seen = MachineObservation {
            store: self.store.file(),
            ..host.look(self.store.id(), at)
        };
        if last.is_none_or(|last| !seen.repeats(last)) {
            let batch = Batch {
                facts: vec![seen.into()],
                ..Batch::default()
            };
            news.add(&ledger.apply(batch, self.rules)?, Reach::default());
        }
        *asked = Some(now);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use pacer_domain::{Extras, Fact, ProviderId, Record, WriterId};
    use pacer_ports::testing::ManualClock;
    use pacer_ports::{Cursor, Host, Views};

    use super::*;
    use crate::testing::{HOUR, Machine, NOON, request};

    /// Somewhere on its way.
    struct Laptop(Mutex<&'static str>);

    impl Host for Laptop {
        fn look(&self, writer: &WriterId, at: UtcMs) -> MachineObservation {
            MachineObservation {
                provider: ProviderId::new("pacer"),
                writer: writer.clone(),
                at,
                name: Some("acme-laptop".into()),
                os: None,
                arch: None,
                kind: None,
                pacer: None,
                zone: Some((*self.0.lock().unwrap()).into()),
                store: None,
                extras: Extras::default(),
            }
        }
    }

    #[test]
    fn a_machine_is_written_down_first_and_whenever_it_changed() {
        let mut machine = Machine::new();
        machine.agent_did(&[&[request("r1", NOON, "model-a", "/w/acme")]]);
        let laptop = Laptop(Mutex::new("Europe/London"));
        let zones = || -> Vec<(i64, String)> {
            let machines = machine.store.machines().unwrap().value.into_iter();
            let zones = machines.map(|it| ((it.at.0 - NOON) / HOUR, it.zone.unwrap()));
            zones.collect()
        };
        let engine = machine.engine().on(&laptop);
        let work = machine.work();
        engine.catch_up(&work, &mut |_| {});
        assert_eq!(zones(), [(0, "Europe/London".to_owned())]);
        let first = machine.store.records_after(Cursor::default(), 1);
        let first = &first.unwrap().0[0];
        assert!(matches!(first, Record::Fact(Fact::Machine(_))));

        // Nothing changed, for this process and for the next one.
        machine.later(HOUR);
        engine.catch_up(&work, &mut |_| {});
        let before = machine.store.revision();
        machine.engine().on(&laptop).catch_up(&work, &mut |_| {});
        assert_eq!(machine.store.revision(), before);

        // It travels.
        *laptop.0.lock().unwrap() = "Asia/Tokyo";
        machine.later(HOUR);
        engine.catch_up(&work, &mut |_| {});
        let travelled = [(0, "Europe/London".into()), (2, "Asia/Tokyo".into())];
        assert_eq!(zones(), travelled);

        // A clock that is behind changes nothing about which one is the last.
        *laptop.0.lock().unwrap() = "Europe/London";
        let behind = ManualClock::at(UtcMs(NOON - 24 * HOUR));
        for _ in 0..2 {
            let engine = Engine::new(&machine.store, &machine.rules, &behind, &machine.disk);
            engine.on(&laptop).catch_up(&work, &mut |_| {});
            assert_eq!(zones()[..2], travelled);
            assert_eq!(zones()[2..], [(2, "Europe/London".into())]);
        }
    }
}
