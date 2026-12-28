use pacer_api::About;
use pacer_domain::{FolderObservation, ProviderId, Request, SessionId, WriterId};
use pacer_ports::testing::{FlatRules, ManualClock, MemoryStore};
use pacer_ports::{Batch, Folders, Views};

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

/// Each batch is a commit of its own, and its news comes after. Whoever asks in between is told
/// what was known of the days before, and of which revision that is.
#[test]
fn what_is_asked_between_a_commit_and_its_news_does_not_stay() {
    let world = World::new();
    world.store(vec![used("r1", "s1", 0)]);
    let all_time = || world.hub.now().unwrap().snapshot.cost.all_time;
    let one = all_time();
    assert!(one > 0.0);

    let from = world.store.revision().unwrap();
    let writing = world.hub.writes();
    let batch = Batch {
        facts: vec![used("r2", "s1", -3 * 24 * 60)],
        ..Batch::default()
    };
    let mut ledger = world.store.writer(WriterRole::Daemon).unwrap();
    let changes = ledger.apply(batch, &FlatRules::default()).unwrap();
    drop(ledger);
    assert!((all_time() - one).abs() < 1e-9);
    let said = |hub: &Hub| hub.ask(|answers| Ok(answers.settings()?.revision));
    assert_eq!(said(&world.hub).ok(), Some(from.0));

    world.hub.announce(&News {
        from,
        to: changes.revision,
        topics: changes.topics.into_iter().collect(),
        oldest: changes.reach.stored,
        ..News::default()
    });
    drop(writing);
    assert!((all_time() - 2.0 * one).abs() < 1e-9);
    assert_eq!(said(&world.hub).ok(), Some(changes.revision.0));
    let topics = world.hub.changes_since(Some(from)).topics;
    assert!(topics.contains(&Changed::Usage));
}

struct NoFolders;

impl Folders for NoFolders {
    fn look(&self, _: &ProviderId, _: &WriterId, _: UtcMs, _: &str) -> Option<FolderObservation> {
        None
    }
}

impl World {
    /// What a catch-up says when another command holds the ledger, from the real engine.
    fn busy_catch_up(&self) -> Freshness {
        let rules = FlatRules::default();
        let engine = Engine::new(&*self.store, &rules, &*self.clock, &NoFolders);
        let stopping = std::sync::atomic::AtomicBool::new(false);
        let work = engine::Work {
            agents: &[],
            writer: WriterRole::Command,
            changed: None,
            pushed: &[],
            patience: Duration::ZERO,
            looking: Duration::ZERO,
            stopping: &stopping,
        };
        let held = self.store.writer(WriterRole::Command).unwrap();
        let fresh = engine.catch_up(&work, &mut |_| {});
        drop(held);
        assert_eq!(fresh.state, engine::State::OtherCommand);
        fresh
    }
}

/// A catch-up that another command turned away is news of nothing: the revision stays where
/// it was, and nobody is told that another process wrote.
#[test]
fn a_catch_up_that_was_turned_away_does_not_take_the_revision_back_to_zero() {
    let world = World::new();
    world.store(vec![link("s1", "acme", NOW - DAY)]);
    world.store(vec![used("r1", "s1", -1)]);
    let at = world.store.revision().unwrap();
    assert!(at.0 > 0);
    let before = world.hub.times().news;
    let known = world.hub.state().known_from;
    let fresh = world.busy_catch_up();
    world.hub.hear(&fresh, vec![], 0);
    assert_eq!(world.hub.changes_since(None).revision, at.0);
    assert_eq!(world.hub.state().revision, at);
    assert_eq!(world.hub.state().known_from, known);
    assert_eq!(world.hub.times().news, before);
}

/// But when another process did write, the same catch-up still says so, and the cache starts over.
#[test]
fn a_catch_up_that_was_turned_away_still_tells_of_another_process_that_wrote() {
    let world = World::new();
    world.store(vec![link("s1", "acme", NOW - DAY)]);
    let before = world.hub.times().news;
    // Another process stores, and nobody here heard.
    let mut ledger = world.store.writer(WriterRole::Command).unwrap();
    let batch = Batch {
        facts: vec![used("r9", "s1", -2)],
        ..Batch::default()
    };
    ledger.apply(batch, &FlatRules::default()).unwrap();
    drop(ledger);
    let at = world.store.revision().unwrap();
    let fresh = world.busy_catch_up();
    assert_eq!((fresh.news.from, fresh.news.to), (at, at));
    world.hub.hear(&fresh, vec![], 0);
    assert_eq!(world.hub.state().revision, at);
    assert_eq!(world.hub.times().news, before + 1);
}
