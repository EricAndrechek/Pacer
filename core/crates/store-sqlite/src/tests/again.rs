//! What a store remembers of its limits is what it would read.

use std::sync::PoisonError;

use pacer_domain::{Fact, LimitId, LimitReading, UtcMs, WriterId};
use pacer_ports::testing::FlatRules;
use pacer_ports::{Batch, Store, Views, WriterRole};
use proptest::prelude::*;

use super::dice::{Dice, START};
use super::reads::{link, listen, reading, request};
use crate::SqliteStore;
use crate::file;
use crate::testing::Folder;

const MINUTE: i64 = 60_000;

fn remembering(folder: &Folder) -> SqliteStore {
    let store = SqliteStore::open(folder.path()).unwrap();
    store.remember_limits();
    store
}

/// Asks both the same of some moments, in any order and some of it again.
fn agree(remembers: &SqliteStore, reads: &SqliteStore, dice: &mut Dice) {
    let all = reads.latest_limits(None, UtcMs(i64::MAX)).unwrap().value;
    let limits: Vec<LimitId> = all.iter().map(LimitReading::limit).collect();
    for _ in 0..12 {
        let (account, until) = dice.limits();
        // A moment where something is, or a little after it, or in the minute before.
        let near = UtcMs(dice.at().0 + [0, 1, 7_000, -30_000][usize::from(dice.throw(4))]);
        match dice.throw(4) {
            0 => assert_eq!(
                remembers.latest_limits(account.as_ref(), until),
                reads.latest_limits(account.as_ref(), until),
            ),
            1 => assert_eq!(remembers.open_limits(near), reads.open_limits(near)),
            _ if limits.is_empty() => {}
            _ => {
                let limit = &limits[usize::from(dice.throw(255)) % limits.len()];
                assert_eq!(
                    remembers.limit_history(limit, near),
                    reads.limit_history(limit, near),
                    "{limit:?} since {near:?}"
                );
            }
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 300, failure_persistence: None, ..ProptestConfig::default() })]

    /// Whatever is stored between two questions, by this store's writer or another program's,
    /// and whatever the clock says.
    #[test]
    fn what_is_remembered_is_what_is_there(
        steps in prop::collection::vec(
            (0u8..7, 0usize..8, prop::collection::vec(any::<u8>(), 0..400)), 1..12),
        questions in prop::collection::vec(any::<u8>(), 1_500),
    ) {
        let folder = Folder::new();
        let (remembers, reads) = (remembering(&folder), SqliteStore::open(folder.path()).unwrap());
        let rules = FlatRules::default();
        let mut questions = Dice::new(questions);
        for (kind, facts, throws) in steps {
            let mut dice = Dice::new(throws);
            // Another program, as it is or with a look at the clock, and this one.
            let writer = if matches!(kind, 0 | 6) { &reads } else { &remembers };
            let mut ledger = writer.writer(WriterRole::Command).unwrap();
            if kind > 3 {
                ledger.clock_says(dice.clock(), &rules).unwrap();
            }
            let facts = (0..facts).map(|_| match dice.throw(3) {
                0 | 1 => dice.links_and_work(1).facts.remove(0),
                _ => dice.reading().into(),
            });
            let facts = facts.map(|fact| said_here(fact, remembers.id())).collect();
            // It may refuse what no clock can have said.
            let _ = ledger.apply(Batch { facts, ..Batch::default() }, &rules);
            drop(ledger);
            agree(&remembers, &reads, &mut questions);
        }
    }
}

/// As if this machine had said what the first writer did: only that is put right by its clock.
fn said_here(mut fact: Fact, here: &WriterId) -> Fact {
    let writer = match &mut fact {
        Fact::Limit(reading) => &mut reading.writer,
        Fact::Account(link) => &mut link.writer,
        _ => return fact,
    };
    if writer.as_str() == "w1" {
        *writer = here.clone();
    }
    fact
}

/// A look at the limits read all that was told of them in the last hours, however often it was
/// asked while nothing was. Now it reads that once: a request, which is nearly all that is ever
/// stored, makes nobody read it again, and a reading and a link do. Not so while another computer
/// said what is latest: then every change does.
#[test]
fn readings_are_read_once_while_none_is_stored() {
    let folder = Folder::new();
    let store = remembering(&folder);
    let rules = FlatRules::default();
    let apply = |facts: Vec<Fact>| {
        let mut ledger = store.writer(WriterRole::Daemon).unwrap();
        let facts = facts.into_iter().map(|fact| said_here(fact, store.id()));
        let batch = Batch {
            facts: facts.collect(),
            ..Batch::default()
        };
        ledger.apply(batch, &rules).unwrap();
    };
    let at = |minute: i64| START + minute * MINUTE;
    let told = (0..300).map(|minute| reading("s1", at(minute), Some("acme")));
    apply(told.collect());

    // Every question on one connection that says what it runs.
    let mut reader = file::read(&file::path(folder.path())).unwrap();
    let heard = listen(&mut reader.db);
    heard.lock().unwrap().listening = true;
    *store.readers() = vec![(reader, Default::default())];
    let steps = |after: i64| {
        let now = UtcMs(at(300) + after);
        let newest = store.latest_limits(None, now).unwrap().value;
        for one in &newest {
            // In the middle of a minute that something was told in.
            let since = UtcMs(at(10) + 1 + after);
            let told = store.limit_history(&one.limit(), since).unwrap().value;
            assert!(told.len() >= 289);
        }
        store.open_limits(now).unwrap();
        let mut heard = heard.lock().unwrap_or_else(PoisonError::into_inner);
        let ran = std::mem::take(&mut heard.ran);
        ran.values().map(|(_, steps)| steps).sum::<i64>()
    };
    let first = steps(0);
    assert!(first > 3_000, "{first} steps");
    let again = steps(1_000);
    assert!(again < 200, "{again} steps, and {first} the first time");
    apply(vec![request("s1", at(301))]);
    let after_request = steps(2_000);
    assert!(after_request < 400, "{after_request} steps after a request");
    // Also one that is not the latest.
    for minute in [250, 200] {
        apply(vec![link("s2", "globex", at(minute))]);
        let after_link = steps(3_000);
        assert!(after_link > 3_000, "a link can say whose a reading is");
    }
    store.rest();
    assert!(steps(4_000) > 3_000, "who rests keeps nothing");

    let mut elsewhere = reading("s1", at(302), Some("acme"));
    if let Fact::Limit(reading) = &mut elsewhere {
        reading.writer = WriterId::new("w2");
    }
    apply(vec![elsewhere]);
    steps(5_000);
    let again = steps(6_000);
    assert!(again < 200, "{again} steps while nothing is stored");
    apply(vec![request("s1", at(303))]);
    assert!(steps(7_000) > 3_000, "it may hide what was put right");
}
