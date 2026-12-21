use pacer_api::About;
use pacer_domain::{Request, SessionId, WriterId};
use pacer_ports::testing::{FlatRules, ManualClock, MemoryStore};
use pacer_ports::{Batch, Views};

use super::*;
use crate::testing::{self, link};

/// 2026-03-07 12:00 UTC.
const NOW: i64 = 1_772_884_800_000;
const MINUTE: i64 = 60_000;
const DAY: i64 = 24 * 60 * MINUTE;

struct World {
    store: Arc<MemoryStore>,
    clock: Arc<ManualClock>,
    hub: Arc<Hub>,
}

impl World {
    fn new() -> Self {
        let store = Arc::new(MemoryStore::with_id(WriterId::new("w1")));
        let clock = Arc::new(ManualClock::at(UtcMs(NOW)));
        let hub = Hub::new(Parts {
            store: store.clone(),
            clock: clock.clone(),
            zone: Box::new(|_| Zone::utc()),
            names: testing::names(),
            about: About::new("0", "w1".to_owned(), &[]),
            token: TokenFile::of("/nowhere".as_ref()),
            switcher: Box::new(Switcher::default),
            say: Box::new(|_| {}),
        });
        Self { store, clock, hub }
    }

    /// As the thread that writes stores them, and then says so.
    fn store(&self, facts: Vec<Fact>) {
        let from = self.store.revision().unwrap();
        let batch = Batch {
            facts,
            ..Batch::default()
        };
        let mut ledger = self.store.writer(WriterRole::Daemon).unwrap();
        let changes = ledger.apply(batch, &FlatRules::default()).unwrap();
        drop(ledger);
        self.hub.announce(&News {
            from,
            to: changes.revision,
            topics: changes.topics.into_iter().collect(),
            ..News::default()
        });
    }

    /// A look that found nothing new.
    fn look(&self) {
        let revision = self.store.revision().unwrap();
        self.hub.announce(&News {
            from: revision,
            to: revision,
            ..News::default()
        });
    }

    fn programs(&self) -> u64 {
        self.hub.times().programs
    }
}

fn used(id: &str, session: &str, minute: i64) -> Fact {
    let request = testing::request(&WriterId::new("w1"), id, NOW + minute * MINUTE, None);
    let session = Some(SessionId::new(session));
    Request { session, ..request }.into()
}

/// No revision says that a program stopped using an account, so whoever shows them is told apart.
#[test]
fn whoever_shows_accounts_hears_when_a_program_begins_or_stops_using_one() {
    let world = World::new();
    world.store(vec![link("s1", "acme", NOW - DAY)]);
    assert_eq!(world.programs(), 0);
    world.store(vec![used("r1", "s1", -1)]);
    assert_eq!(world.programs(), 1);
    // The same program again is no news.
    world.store(vec![used("r2", "s1", 0)]);
    assert_eq!(world.programs(), 1);
    let desktop = serde_json::json!({ "provider": "agent-a", "writer": "w1", "at": NOW - DAY,
        "account": "maker/acme", "session": "d1", "evidence": "session_record" });
    let desktop = Fact::Account(serde_json::from_value(desktop).unwrap());
    world.clock.set(UtcMs(NOW + 5 * MINUTE));
    world.store(vec![desktop, used("r3", "d1", 5)]);
    assert_eq!(world.programs(), 2);
    // Half an hour after its last use the first stops, by the clock alone.
    world.clock.set(UtcMs(NOW + 30 * MINUTE));
    world.look();
    assert_eq!(world.programs(), 2);
    world.clock.set(UtcMs(NOW + 31 * MINUTE));
    world.look();
    assert_eq!(world.programs(), 3);
    world.clock.set(UtcMs(NOW + 36 * MINUTE));
    world.look();
    assert_eq!(world.programs(), 4);
    world.clock.set(UtcMs(NOW + 99 * MINUTE));
    world.look();
    assert_eq!(world.programs(), 4);
}
