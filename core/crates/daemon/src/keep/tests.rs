use pacer_api::write;
use pacer_domain::{AccountId, Fact, Request, SessionId, Switcher, WriterId, Zone};
use pacer_ports::testing::{FlatRules, MemoryStore};
use pacer_ports::{Batch, DaysFrom, Views, WriterRole};

use super::*;
use crate::answers::{Answers, Whose};
use crate::online::LimitsOnline;
use crate::testing;

/// 2026-03-07 12:00 UTC, which is seven hours after midnight here.
const NOW: i64 = 1_772_884_800_000;
const HOUR: i64 = 60 * 60 * 1000;

/// Of today here, which began seven hours ago.
fn midnights() -> Midnights {
    Midnights {
        today: UtcMs(NOW - 7 * HOUR),
        yesterday: UtcMs(NOW - 31 * HOUR),
    }
}

struct World {
    store: MemoryStore,
    keep: Keep,
}

impl World {
    /// The daemon stores `facts` and hears of it.
    fn store(&self, facts: impl IntoIterator<Item = Fact>) {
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
        let news = News {
            from,
            to: changes.revision,
            topics: changes.topics.into_iter().collect(),
            oldest,
            ends,
            read,
            looked: 0,
        };
        self.keep.hear(&news, midnights());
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
            all.push(text(&answers.sessions(None, whose.as_ref()).unwrap()));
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
    request_at(id, NOW - hours * HOUR, session)
}

fn request_at(id: &str, at: i64, session: &str) -> Fact {
    let request = testing::request(&WriterId::new("w1"), id, at, None);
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

/// Whose each session is, which every look at the limits reads in full, is read once for each
/// revision.
#[test]
fn links_are_read_once_for_each_revision() {
    let world = World {
        store: MemoryStore::with_id(WriterId::new("w1")),
        keep: Keep::default(),
    };
    world.store([link("s1", "acme"), reading("acme", 9, 20)]);
    let links = || world.keep.links(&world.store).unwrap();
    let first = links();
    for later in [0, 1000, 5000] {
        world.keep.limits(&world.store, UtcMs(NOW + later)).unwrap();
    }
    assert!(Arc::ptr_eq(&first, &links()));
    // A pass that stored nothing (a statusline that only repeats its level) keeps them.
    let now = world.store.revision().unwrap();
    let nothing = News {
        from: now,
        to: now,
        topics: Default::default(),
        oldest: None,
        ends: None,
        read: None,
        looked: 0,
    };
    world.keep.hear(&nothing, midnights());
    assert!(Arc::ptr_eq(&first, &links()), "nothing was stored");
    world.store([request("r1", 0, "s1")]);
    assert!(!Arc::ptr_eq(&first, &links()), "of another revision");
    world.store([link("s2", "globex")]);
    assert_eq!(links().len(), 2);
}

/// What was said of the sessions since a moment answers for a later one in the same quarter of
/// an hour, and for fewer, as they would be read again.
#[test]
fn sessions_are_read_once_for_several_questions() {
    const MINUTE: i64 = 60_000;
    let world = World {
        store: MemoryStore::with_id(WriterId::new("w1")),
        keep: Keep::default(),
    };
    let minutes = [("s1", 55), ("s2", 40), ("s3", 31), ("s4", 5), ("s5", 90)];
    let requests = minutes.map(|(session, ago)| request_at(session, NOW - ago * MINUTE, session));
    world.store(requests);
    let read = |since: i64, most: usize| sessions_now(&world.store, UtcMs(since), most).unwrap();
    let kept = |since: i64, most: usize| {
        let kept = world.keep.sessions_now(&world.store, UtcMs(since), most);
        kept.unwrap()
    };
    let hour_ago = NOW - 60 * MINUTE;
    assert_eq!(kept(hour_ago, 100), read(hour_ago, 100));
    assert_eq!(kept(hour_ago, 100).len(), 4);
    // Ten minutes later, and fewer: s1 was used before that.
    for (since, most) in [(hour_ago + 10 * MINUTE, 100), (hour_ago + 10 * MINUTE, 2)] {
        assert_eq!(kept(since, most), read(since, most), "{since} {most}");
    }
    assert_eq!(world.keep.lock().sessions.len(), 1);
    // Of another quarter, or earlier, or more, it reads them again.
    let others = [
        (hour_ago + 16 * MINUTE, 100),
        (hour_ago - MINUTE, 100),
        (hour_ago, 1000),
    ];
    for (since, most) in others {
        assert_eq!(kept(since, most), read(since, most), "{since} {most}");
    }
    assert_eq!(world.keep.lock().sessions.len(), 4);
    // And after a write.
    world.store([request_at("r6", NOW - MINUTE, "s6")]);
    assert!(world.keep.lock().sessions.is_empty());
    assert_eq!(kept(hour_ago, 100), read(hour_ago, 100));
    assert_eq!(kept(hour_ago, 100).len(), 5);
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
    world.keep.hear(&news, midnights());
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

/// A forecast of today's spend reads the days before again where they changed, and only
/// yesterday where nothing before it did.
#[test]
fn where_the_days_before_last_changed_is_known() {
    let world = World {
        store: MemoryStore::with_id(WriterId::new("w1")),
        keep: Keep::default(),
    };
    let from = || world.keep.days_from(&world.store, midnights()).unwrap();
    let revision = || world.store.revision().unwrap();
    world.store([link("s1", "acme"), request("r0", 30, "s1")]);
    let first = from();
    assert_eq!(first, DaysFrom::all(revision()));
    // Of today, after its first hour: neither.
    world.store([request("r1", 2, "s1")]);
    assert!(revision() > first.before_today);
    assert_eq!(from(), first);
    // Of the first hour of today, which can still be of yesterday: yesterday only.
    world.store([request("r2", 7, "s1")]);
    let late = from();
    assert_eq!(late.before_today, revision());
    assert_eq!(late.before_yesterday, first.before_yesterday);
    // Of yesterday afternoon, read late: yesterday only, too.
    world.store([request("r3", 20, "s1")]);
    assert_eq!(from().before_today, revision());
    assert_eq!(from().before_yesterday, first.before_yesterday);
    // Of the first hour of yesterday, read late: both.
    world.store([request("r4", 31, "s1")]);
    assert_eq!(from(), DaysFrom::all(revision()));
    // An account told apart: both, wherever its requests were.
    let before = from();
    world.store([link("s2", "globex")]);
    assert!(revision() > before.before_today);
    assert_eq!(from(), DaysFrom::all(revision()));
    // What another process wrote can be anything.
    let mut ledger = world.store.writer(WriterRole::Command).unwrap();
    let batch = Batch {
        facts: vec![request("r5", 1, "s1")],
        ..Batch::default()
    };
    ledger.apply(batch, &FlatRules::default()).unwrap();
    drop(ledger);
    assert_eq!(from(), DaysFrom::all(revision()));
}

/// What the daemon wrote and has not told yet is no other process's write: asked about between
/// two of its commits, and after it told, the days before are as they were. Not written by it,
/// the same is anything.
#[test]
fn an_ask_between_the_daemons_writes_and_its_news_finds_the_days_as_they_were() {
    let world = World {
        store: MemoryStore::with_id(WriterId::new("w1")),
        keep: Keep::default(),
    };
    let from = || world.keep.days_from(&world.store, midnights()).unwrap();
    let revision = || world.store.revision().unwrap();
    world.store([link("s1", "acme"), request("r0", 30, "s1")]);
    let before = from();
    let write = |role, facts: Vec<Fact>| {
        let mut ledger = world.store.writer(role).unwrap();
        let batch = Batch {
            facts,
            ..Batch::default()
        };
        ledger.apply(batch, &FlatRules::default()).unwrap();
    };
    // A pass of two batches of today after its first hour, each a commit of its own.
    let writing = world.keep.writes();
    let was = revision();
    write(WriterRole::Daemon, vec![request("r1", 3, "s1")]);
    assert!(revision() > was);
    assert_eq!(from(), before);
    write(WriterRole::Daemon, vec![request("r2", 2, "s1")]);
    let news = News {
        from: was,
        to: revision(),
        topics: [Topic::Usage].into(),
        oldest: Some(UtcMs(NOW - 3 * HOUR)),
        ends: None,
        read: None,
        looked: 0,
    };
    assert!(!world.keep.hear(&news, midnights()));
    drop(writing);
    assert_eq!(from(), before);
    // Nobody heard of this one.
    write(WriterRole::Daemon, vec![request("r3", 1, "s1")]);
    assert_eq!(from(), DaysFrom::all(revision()));
}

/// Midnight is not undone: an answer whose time was just before it can ask after the news that
/// rolled, and a clock can be set back a little.
#[test]
fn what_was_rolled_at_midnight_stays_rolled() {
    let world = World {
        store: MemoryStore::with_id(WriterId::new("w1")),
        keep: Keep::default(),
    };
    world.store([link("s1", "acme"), request("r0", 30, "s1")]);
    world.keep.days_from(&world.store, midnights()).unwrap();
    world.store([request("r1", 2, "s1")]);
    let tomorrow = Midnights {
        today: UtcMs(NOW + 17 * HOUR),
        yesterday: midnights().today,
    };
    let next = world.keep.days_from(&world.store, tomorrow).unwrap();
    assert_eq!(
        world.keep.days_from(&world.store, midnights()).unwrap(),
        next
    );
    assert_eq!(world.keep.days_from(&world.store, tomorrow).unwrap(), next);
}

/// At midnight what was before today is before yesterday, and all of the day that ended is
/// new to what is before today.
#[test]
fn at_midnight_the_days_before_today_are_those_before_yesterday() {
    let world = World {
        store: MemoryStore::with_id(WriterId::new("w1")),
        keep: Keep::default(),
    };
    let revision = || world.store.revision().unwrap();
    world.store([link("s1", "acme"), request("r0", 30, "s1")]);
    let today = world.keep.days_from(&world.store, midnights()).unwrap();
    world.store([request("r1", 2, "s1")]);
    let tomorrow = Midnights {
        today: UtcMs(NOW + 17 * HOUR),
        yesterday: midnights().today,
    };
    let next = world.keep.days_from(&world.store, tomorrow).unwrap();
    assert_eq!(next.before_yesterday, today.before_today);
    assert_eq!(next.before_today, revision());
    // Days later, or in another zone, nothing is known of either.
    world.store([request("r2", 1, "s1")]);
    let later = Midnights {
        today: UtcMs(NOW + 65 * HOUR),
        yesterday: UtcMs(NOW + 41 * HOUR),
    };
    let later = world.keep.days_from(&world.store, later).unwrap();
    assert_eq!(later, DaysFrom::all(revision()));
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
    world.keep.hear(&news, midnights());
    assert_eq!(set.heard_of()[2], UtcMs(i64::MIN));
}

/// What the daemon wrote and has not told yet is no other process's write to the forecasts
/// either: an answer that falls between a commit and its news tells them nothing, and the news
/// tells how far back it was. A command in every session asks every few seconds, and each
/// "anything" has a live estimate read all it ever read again.
#[test]
fn an_ask_between_the_daemons_writes_and_its_news_tells_the_forecasts_nothing() {
    let world = World {
        store: MemoryStore::with_id(WriterId::new("w1")),
        keep: Keep::default(),
    };
    let set = std::sync::Arc::new(pacer_ports::testing::SetForecasts::default());
    world
        .keep
        .forecast_with(Box::new(std::sync::Arc::clone(&set)));
    world.store([link("s1", "acme"), reading("acme", 9, 20)]);
    let _ = world.keep.limits(&world.store, UtcMs(NOW)).unwrap();
    let before = set.heard_of();
    let write = |facts: Vec<Fact>| {
        let mut ledger = world.store.writer(WriterRole::Daemon).unwrap();
        let batch = Batch {
            facts,
            ..Batch::default()
        };
        ledger.apply(batch, &FlatRules::default()).unwrap();
    };
    let writing = world.keep.writes();
    let was = world.store.revision().unwrap();
    write(vec![request("r1", 3, "s1"), reading("acme", 5, 25)]);
    // `pacer wait` asks what was read last, between the commit and the news of it.
    let _ = world.keep.limits(&world.store, UtcMs(NOW)).unwrap();
    assert_eq!(set.heard_of(), before);
    let news = News {
        from: was,
        to: world.store.revision().unwrap(),
        topics: [Topic::Usage, Topic::Limits].into(),
        oldest: Some(UtcMs(NOW - 3 * 60_000)),
        ends: None,
        read: Some(UtcMs(NOW - 5 * 60_000)),
        looked: 0,
    };
    assert!(!world.keep.hear(&news, midnights()));
    drop(writing);
    // Only how far back the news said.
    let mut told = before.clone();
    told.push(UtcMs(NOW - 5 * 60_000));
    assert_eq!(set.heard_of(), told);
    // Written with nobody saying that the daemon writes, it is anything.
    write(vec![reading("acme", 4, 26)]);
    let _ = world.keep.limits(&world.store, UtcMs(NOW)).unwrap();
    told.push(UtcMs(i64::MIN));
    assert_eq!(set.heard_of(), told);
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
