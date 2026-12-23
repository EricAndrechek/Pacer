use pacer_api::write;
use pacer_domain::{AccountId, Fact, Request, SessionId, Switcher, WriterId, Zone};
use pacer_ports::testing::{FlatRules, MemoryStore};
use pacer_ports::{Batch, Views, WriterRole};

use super::*;
use crate::answers::{Answers, Whose};
use crate::online::LimitsOnline;
use crate::testing;

/// 2026-03-07 12:00 UTC, which is seven hours after midnight here.
const NOW: i64 = 1_772_884_800_000;
const HOUR: i64 = 60 * 60 * 1000;

struct World {
    store: MemoryStore,
    keep: Keep,
}

impl World {
    /// The daemon stores `facts` and hears of it.
    fn store(&self, facts: impl IntoIterator<Item = Fact>) {
        self.store_then(facts, || {});
    }

    /// The daemon stores `facts`, `between` happens, and the daemon hears of it.
    fn store_then(&self, facts: impl IntoIterator<Item = Fact>, between: impl FnOnce()) {
        let _writing = self.keep.writing();
        let facts: Vec<_> = facts.into_iter().collect();
        let used = facts.iter().filter(|it| matches!(it, Fact::Request(_)));
        let oldest = used.map(Fact::at).min();
        let ends = facts.iter().filter_map(|it| match it {
            Fact::Limit(reading) => reading.resets,
            _ => None,
        });
        let ends = ends.min();
        let read = facts.iter().filter_map(|it| match it {
            Fact::Limit(reading) => Some(reading.at),
            _ => None,
        });
        let read = read.min();
        let batch = Batch {
            facts,
            ..Batch::default()
        };
        let from = self.store.revision().unwrap();
        let mut ledger = self.store.writer(WriterRole::Daemon).unwrap();
        let changes = ledger.apply(batch, &FlatRules::default()).unwrap();
        drop(ledger);
        between();
        let news = News {
            from,
            to: changes.revision,
            topics: changes.topics.into_iter().collect(),
            oldest,
            ends,
            read,
            looked: 0,
        };
        self.keep.hear(&news, UtcMs(NOW - 7 * HOUR));
    }

    /// Everything that is answered from what `keep` has.
    fn answers(&self, keep: &Keep, now: i64) -> Vec<String> {
        let names = testing::names();
        let answers = Answers {
            store: &self.store,
            names: &names,
            keep,
            zone: &Zone::fixed(-300),
            now: UtcMs(now),
            lag: None,
            online: &LimitsOnline::default(),
            said_again: &[],
            version: "0",
            switcher: &Switcher::default,
        };
        let account = |name: &str| Some(Whose::Account(AccountId::new(name)));
        let mut all = vec![text(&answers.accounts().unwrap())];
        for whose in [
            None,
            account("maker/acme"),
            account("maker/globex"),
            Some(Whose::Nobody),
        ] {
            all.push(text(&answers.snapshot(whose.as_ref()).unwrap()));
            all.push(text(&answers.limit_cycles(whose.as_ref()).unwrap()));
            all.push(text(&answers.compared(whose.as_ref()).unwrap()));
        }
        all
    }
}

fn text(answer: &impl serde::Serialize) -> String {
    let mut text = Vec::new();
    write(answer, &mut text).unwrap();
    String::from_utf8(text).unwrap()
}

fn request(id: &str, hours: i64, session: &str) -> Fact {
    let request = testing::request(&WriterId::new("w1"), id, NOW - hours * HOUR, None);
    let session = Some(SessionId::new(session));
    Request { session, ..request }.into()
}

fn link(session: &str, account: &str) -> Fact {
    testing::link(session, account, NOW - 900 * HOUR)
}

fn reading(account: &str, minutes: i64, percent: u32) -> Fact {
    testing::reading(account, NOW - minutes * 60_000, percent, NOW + HOUR)
}

/// Of the week that ended so many weeks before the one that is open.
fn of_old(account: &str, weeks: i64, percent: u32) -> Fact {
    let ends = NOW + HOUR - weeks * 168 * HOUR;
    testing::reading(account, ends - 2 * HOUR, percent, ends)
}

/// Whatever comes, what is answered from what was kept is what is in the store.
#[test]
fn what_is_kept_is_never_wrong() {
    let world = World {
        store: MemoryStore::with_id(WriterId::new("w1")),
        keep: Keep::default(),
    };
    let steps = [
        vec![
            link("s1", "acme"),
            request("r1", 800, "s1"),
            request("r2", 40, "s1"),
            request("r3", 41, "s2"),
        ],
        vec![request("r4", 1, "s1"), request("r5", 2, "s2")],
        // Whose that was all the time is only heard now.
        vec![link("s2", "globex")],
        vec![request("r6", 0, "s2"), reading("acme", 9, 20)],
        // A transcript of another day turns up.
        vec![request("r7", 30, "s1"), request("r8", 130, "s3")],
        vec![reading("acme", 3, 30), reading("globex", 2, 70)],
        // Weeks that were over are heard of for the first time, the older one last.
        vec![of_old("acme", 1, 95)],
        vec![of_old("acme", 2, 60), reading("acme", 1, 40)],
        // And somebody says more of one that was looked at.
        vec![testing::reading(
            "acme",
            NOW - 400 * HOUR,
            100,
            NOW + HOUR - 336 * HOUR,
        )],
    ];
    let mut told = world.answers(&world.keep, NOW);
    for (nth, facts) in steps.into_iter().enumerate() {
        world.store(facts);
        let kept = world.answers(&world.keep, NOW);
        assert_ne!(kept, told, "step {nth} is no news");
        assert_eq!(kept, world.answers(&Keep::default(), NOW), "step {nth}");
        told = kept;
    }
    // Then time goes by: the limit begins anew, and another day.
    for later in [1, 2 * HOUR, 20 * HOUR] {
        let kept = world.answers(&world.keep, NOW + later);
        assert_eq!(kept, world.answers(&Keep::default(), NOW + later));
    }
}

/// One look at the limits is enough for all who ask in the same moment.
#[test]
fn limits_are_looked_at_once_for_several_questions() {
    let world = World {
        store: MemoryStore::with_id(WriterId::new("w1")),
        keep: Keep::default(),
    };
    world.store([link("s1", "acme"), reading("acme", 9, 20)]);
    let limits = |at: i64| world.keep.limits(&world.store, UtcMs(at)).unwrap();
    let first = limits(NOW);
    assert!(Arc::ptr_eq(&first, &limits(NOW + 999)));
    // What was used says nothing of them.
    world.store([request("r1", 0, "s1")]);
    assert!(Arc::ptr_eq(&first, &limits(NOW + 999)));
    // Time does in the end, and so does a clock that was set back.
    assert!(!Arc::ptr_eq(&first, &limits(NOW + 1000)));
    assert!(!Arc::ptr_eq(&limits(NOW + 1000), &limits(NOW)));
    world.store([reading("acme", 1, 25)]);
    assert_eq!(limits(NOW)[0].window.percent, 25.0);
}

/// When the week of `acme` was found to be reset early, from what `keep` has.
fn reset_early(world: &World, keep: &Keep) -> serde_json::Value {
    let names = testing::names();
    let answers = Answers {
        store: &world.store,
        names: &names,
        keep,
        zone: &Zone::utc(),
        now: UtcMs(NOW),
        lag: None,
        online: &LimitsOnline::default(),
        said_again: &[],
        version: "0",
        switcher: &Switcher::default,
    };
    let all = serde_json::to_value(answers.all_limits().unwrap()).unwrap();
    all["accounts"][0]["limits"]["week"]["resetEarlyAt"].clone()
}

/// What was heard of a fall an hour ago and more is kept, and heard again from the beginning
/// when something older turns up.
#[test]
fn a_reset_early_is_the_same_from_what_was_kept() {
    let world = World {
        store: MemoryStore::with_id(WriterId::new("w1")),
        keep: Keep::default(),
    };
    let steps = [
        (vec![link("s1", "acme"), reading("acme", 300, 60)], None),
        (vec![reading("acme", 180, 1)], None),
        // Low for ten minutes, which is long enough.
        (vec![reading("acme", 170, 2)], Some("2026-03-07T09:00:00Z")),
        // Another computer read it in between: it was one wrong answer, and so was the level
        // just after that, which is lower than one it follows so closely.
        (vec![reading("acme", 175, 30)], None),
        (vec![reading("acme", 10, 3)], None),
        (vec![reading("acme", 5, 4)], Some("2026-03-07T11:50:00Z")),
    ];
    for (nth, (facts, expected)) in steps.into_iter().enumerate() {
        world.store(facts);
        let kept = reset_early(&world, &world.keep);
        assert_eq!(kept, reset_early(&world, &Keep::default()), "step {nth}");
        assert_eq!(kept, serde_json::json!(expected), "step {nth}");
    }
}

/// A forecast reads the limits again when they changed, and not when only use did.
#[test]
fn where_the_limits_last_changed_is_known() {
    let world = World {
        store: MemoryStore::with_id(WriterId::new("w1")),
        keep: Keep::default(),
    };
    let from = || world.keep.limits_from(&world.store).unwrap();
    let revision = || world.store.revision().unwrap();
    world.store([link("s1", "acme"), reading("acme", 9, 20)]);
    let limits = from();
    assert_eq!(limits, revision());
    world.store([request("r1", 1, "s1")]);
    assert!(revision() > limits);
    assert_eq!(from(), limits);
    world.store([reading("acme", 3, 30)]);
    assert_eq!(from(), revision());
    // A setting names, and changes no reading.
    let limits = from();
    let news = News {
        from: revision(),
        to: revision(),
        topics: [Topic::Settings].into(),
        ..News::default()
    };
    world.keep.hear(&news, UtcMs(NOW - 7 * HOUR));
    assert_eq!(from(), limits);
    // What another process wrote can be anything.
    let mut ledger = world.store.writer(WriterRole::Command).unwrap();
    let batch = Batch {
        facts: vec![request("r2", 1, "s1")],
        ..Batch::default()
    };
    ledger.apply(batch, &FlatRules::default()).unwrap();
    drop(ledger);
    assert_eq!(from(), revision());
}

/// Whoever forecasts hears when each reading stored was heard, and the earliest there is where
/// any reading may have changed.
#[test]
fn the_forecasts_hear_how_far_back_the_readings_changed() {
    let world = World {
        store: MemoryStore::with_id(WriterId::new("w1")),
        keep: Keep::default(),
    };
    let set = std::sync::Arc::new(pacer_ports::testing::SetForecasts::default());
    world
        .keep
        .forecast_with(Box::new(std::sync::Arc::clone(&set)));
    world.store([link("s1", "acme"), reading("acme", 9, 20)]);
    // That link has every reading of the session another account's.
    assert_eq!(set.heard_of(), [UtcMs(i64::MIN)]);
    world.store([request("r1", 1, "s1")]);
    assert_eq!(set.heard_of().len(), 1);
    world.store([reading("acme", 3, 30), reading("acme", 5, 25)]);
    assert_eq!(set.heard_of()[1], UtcMs(NOW - 5 * 60_000));
    let news = News {
        from: Revision(0),
        to: world.store.revision().unwrap(),
        ..News::default()
    };
    world.keep.hear(&news, UtcMs(NOW - 7 * HOUR));
    assert_eq!(set.heard_of()[2], UtcMs(i64::MIN));
}

/// Another process stores old readings, and an answer looks at the store before the daemon
/// next takes something in: the forecasts are told to read everything again all the same.
#[test]
fn the_forecasts_hear_of_another_writer_also_where_an_answer_saw_it_first() {
    let world = World {
        store: MemoryStore::with_id(WriterId::new("w1")),
        keep: Keep::default(),
    };
    let set = std::sync::Arc::new(pacer_ports::testing::SetForecasts::default());
    world
        .keep
        .forecast_with(Box::new(std::sync::Arc::clone(&set)));
    world.store([link("s1", "acme"), reading("acme", 9, 20)]);
    world.store([reading("acme", 3, 30)]);
    let before = set.heard_of();
    // Another process (say `pacer import mac-store`) writes readings of long ago.
    let mut ledger = world.store.writer(WriterRole::Command).unwrap();
    let batch = Batch {
        facts: vec![reading("acme", 60 * 24 * 30, 10)],
        ..Batch::default()
    };
    ledger.apply(batch, &FlatRules::default()).unwrap();
    drop(ledger);
    // The menu bar asks for /v1/limits first (or the forecast route itself does).
    let _ = world.keep.limits(&world.store, UtcMs(NOW)).unwrap();
    // Then the daemon takes in something of its own.
    world.store([reading("acme", 1, 31)]);
    let after = set.heard_of();
    assert!(
        after[before.len()..].contains(&UtcMs(i64::MIN)),
        "the forecasts never heard that anything may have changed: {after:?}"
    );
}

fn told_of_forecasts() -> (World, std::sync::Arc<pacer_ports::testing::SetForecasts>) {
    let world = World {
        store: MemoryStore::with_id(WriterId::new("w1")),
        keep: Keep::default(),
    };
    let set = std::sync::Arc::new(pacer_ports::testing::SetForecasts::default());
    world
        .keep
        .forecast_with(Box::new(std::sync::Arc::clone(&set)));
    world.store([link("s1", "acme"), reading("acme", 9, 20)]);
    world.store([reading("acme", 7, 25)]);
    (world, set)
}

/// An answer looks at the store after the daemon wrote and before it told of it: that is not
/// taken for another process, and the forecasts read only what was new, as they would have.
#[test]
fn an_answer_that_finds_what_the_daemon_wrote_first_has_nothing_read_again() {
    let (world, set) = told_of_forecasts();
    let before = set.heard_of();
    world.store_then([reading("acme", 3, 30)], || {
        let _ = world.keep.limits(&world.store, UtcMs(NOW)).unwrap();
    });
    world.store_then([reading("acme", 2, 31)], || {
        let _ = world.keep.limits(&world.store, UtcMs(NOW)).unwrap();
        let _ = world.keep.limits_from(&world.store).unwrap();
    });
    let after = &set.heard_of()[before.len()..];
    let minutes = [3, 2].map(|it| UtcMs(NOW - it * 60_000));
    assert_eq!(after, minutes);
    // And what it answers is what is in the store.
    let fresh = Keep::default();
    assert_eq!(world.answers(&world.keep, NOW), world.answers(&fresh, NOW));
}

/// Another process writes while the daemon does, and an answer finds that first: the
/// forecasts are told to read everything again, whichever came first.
#[test]
fn another_process_that_writes_while_the_daemon_does_is_heard_of() {
    let other = |world: &World| {
        let mut ledger = world.store.writer(WriterRole::Command).unwrap();
        let batch = Batch {
            facts: vec![reading("acme", 60 * 24 * 30, 10)],
            ..Batch::default()
        };
        ledger.apply(batch, &FlatRules::default()).unwrap();
    };
    for first in [true, false] {
        let (world, set) = told_of_forecasts();
        let before = set.heard_of().len();
        let writing = world.keep.writing();
        if first {
            other(&world);
            let _ = world.keep.limits(&world.store, UtcMs(NOW)).unwrap();
            world.store([reading("acme", 3, 30)]);
        } else {
            world.store_then([reading("acme", 3, 30)], || {
                other(&world);
                let _ = world.keep.limits(&world.store, UtcMs(NOW)).unwrap();
            });
        }
        drop(writing);
        let after = &set.heard_of()[before..];
        assert!(after.contains(&UtcMs(i64::MIN)), "{first}: {after:?}");
        let fresh = Keep::default();
        assert_eq!(world.answers(&world.keep, NOW), world.answers(&fresh, NOW));
    }
    // Or nothing is told after it: once the daemon stops writing.
    let (world, set) = told_of_forecasts();
    let writing = world.keep.writing();
    other(&world);
    let _ = world.keep.limits(&world.store, UtcMs(NOW)).unwrap();
    assert_ne!(set.heard_of().last(), Some(&UtcMs(i64::MIN)));
    drop(writing);
    assert_eq!(set.heard_of().last(), Some(&UtcMs(i64::MIN)));
}
