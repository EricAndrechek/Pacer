//! What every [`Store`] must do, as tests that take one. A store's own tests
//! need a single line:
//!
//! ```ignore
//! #[test]
//! fn keeps_the_rules_of_a_store() {
//!     pacer_ports::testing::conformance::check(&|| Box::new(open_an_empty_store()));
//! }
//! ```
//!
//! Every random test compares with [`MemoryStore`], so passing them also means
//! giving the same answers as a count from scratch. What these cannot see is
//! what happens between processes and over a restart: a store that outlives its
//! process tests that itself.

#![allow(clippy::panic)] // a failed test panics

use std::fmt::Debug;

use pacer_domain::{
    BatchHeader, Fact, ModelId, NanoUsd, ProjectId, Record, RequestId, SlotSpan, SourceId, UtcMs,
    WriterId, Zone, read_batch, write_batch,
};
use proptest::prelude::*;
use proptest::sample::Index;
use proptest::test_runner::{Config, TestRunner};

use super::answers::answers;
use super::generate::{self, START};
use super::{FlatRules, ListSource, MemoryStore};
use crate::{
    Batch, Bucket, ChangeSet, Checkpoint, Cursor, Dim, Filter, Grain, Rederive, Store, StoreError,
    UsageQuery, UsageRow, UsageSource, Views, WriterRole,
};

/// Opens a new, empty store.
pub type Open<'a> = &'a dyn Fn() -> Box<dyn Store>;

const RULES: FlatRules = FlatRules {
    version: 1,
    nano_per_token: 3,
};

/// Runs every test below. Panics at the first that fails, after printing its name.
pub fn check(open: Open) {
    type Test = fn(Open);
    let tests: [(&str, Test); 11] = [
        ("usage adds up by hand", usage_adds_up_by_hand),
        (
            "a request seen two ways counts once",
            a_request_seen_two_ways_counts_once,
        ),
        (
            "links and looks learned late move usage",
            links_and_looks_learned_late_move_usage,
        ),
        (
            "a total never adds to requests it covers",
            a_total_never_adds_to_requests_it_covers,
        ),
        ("a batch is all or nothing", a_batch_is_all_or_nothing),
        ("one writer at a time", one_writer_at_a_time),
        (
            "two commands do no work twice",
            two_commands_do_no_work_twice,
        ),
        (
            "changes are reported and can be followed",
            changes_are_reported_and_can_be_followed,
        ),
        (
            "any order and any repetition give one answer",
            any_order_and_any_repetition_give_one_answer,
        ),
        (
            "changed rules are worked out again",
            changed_rules_are_worked_out_again,
        ),
        (
            "two machines merge either way",
            two_machines_merge_either_way,
        ),
    ];
    for (name, test) in tests {
        println!("conformance: {name}");
        test(open);
    }
}

pub(super) fn ok<T, E: Debug>(result: Result<T, E>) -> T {
    match result {
        Ok(value) => value,
        Err(error) => panic!("{error:?}"),
    }
}

fn batch(facts: impl IntoIterator<Item = Fact>) -> Batch {
    Batch {
        facts: facts.into_iter().collect(),
        ..Batch::default()
    }
}

fn apply(store: &dyn Store, batch: Batch) -> ChangeSet {
    ok(ok(store.writer(WriterRole::Command)).apply(batch, &RULES))
}

fn usage(
    store: &dyn Views,
    filter: Filter,
    by: &[Dim],
) -> Vec<(Vec<Option<String>>, u64, NanoUsd)> {
    let query = UsageQuery {
        filter,
        span: None,
        grain: Grain::Whole,
        zone: Zone::utc(),
        by: by.to_vec(),
    };
    let rows = ok(store.usage(&query)).value;
    rows.into_iter()
        .map(|row| (row.by, row.usage.tokens.all(), row.usage.cost))
        .collect()
}

fn by_name(name: &str, tokens: u64) -> (Vec<Option<String>>, u64, NanoUsd) {
    (
        vec![Some(name.to_owned())],
        tokens,
        NanoUsd(tokens as i64 * RULES.nano_per_token),
    )
}

fn id(request: &str) -> RequestId {
    RequestId::new(request, Some("m".into()))
}

fn usage_adds_up_by_hand(open: Open) {
    let store = open();
    let quarter_past_nepal_midnight = START + 6 * 3_600_000 + 1_800_000; // 18:30 UTC, 00:15 in Kathmandu
    let mut other = generate::request(quarter_past_nepal_midnight, id("r2"), 7);
    other.model = Some(ModelId::new(FlatRules::UNPRICED));
    apply(
        &*store,
        batch([generate::request(START, id("r1"), 5).into(), other.into()]),
    );

    let rows = |zone: Zone, grain| {
        let query = UsageQuery {
            filter: Filter::default(),
            span: None,
            grain,
            zone,
            by: vec![Dim::Model],
        };
        ok(store.usage(&query)).value
    };
    let days: Vec<_> = rows(Zone::fixed(345), Grain::Day).iter().map(day).collect();
    assert_eq!(days, ["2026-03-07", "2026-03-08"]);
    let whole = rows(Zone::utc(), Grain::Whole);
    assert_eq!(whole.len(), 2);
    assert_eq!(
        (
            whole[0].usage.tokens.all(),
            whole[0].usage.cost,
            whole[0].usage.unpriced
        ),
        (15, NanoUsd(45), 0)
    );
    // No price is not a price of zero.
    assert_eq!(
        (
            whole[1].usage.tokens.all(),
            whole[1].usage.cost,
            whole[1].usage.unpriced
        ),
        (17, NanoUsd(0), 1)
    );
    assert_eq!(whole[0].usage.tokens.thinking.known(), None);

    let first = SlotSpan {
        from: UtcMs(START).slot(),
        to: pacer_domain::Slot(UtcMs(START).slot().0 + 1),
    };
    let query = UsageQuery {
        filter: Filter::default(),
        span: Some(first),
        grain: Grain::Slot,
        zone: Zone::utc(),
        by: vec![],
    };
    let rows = ok(store.usage(&query)).value;
    assert_eq!(
        rows.iter().map(|row| row.bucket).collect::<Vec<_>>(),
        [Bucket::Slot(first.from)]
    );
}

fn day(row: &UsageRow) -> String {
    match row.bucket {
        Bucket::Day(day) => day.to_string(),
        other => panic!("asked for days, got {other:?}"),
    }
}

/// Telemetry does not know the message id and the transcript does, so the two
/// have different keys. Both are kept, one is counted ([`pacer_domain::settle`]).
fn a_request_seen_two_ways_counts_once(open: Open) {
    let pushed = generate::request(START, RequestId::new("r1", None), 5);
    let mut written = generate::request(START + 40, id("r1"), 5);
    written.folder = Some("/w/acme".into());
    for order in [[&pushed, &written], [&written, &pushed]] {
        let store = open();
        for request in order {
            apply(&*store, batch([Fact::from(request.clone())]));
            assert_eq!(usage(&*store, Filter::default(), &[])[0].1, 15);
        }
        assert_eq!(
            usage(&*store, Filter::default(), &[Dim::Project]),
            [by_name("w1:/w/acme", 15)]
        );
        assert_eq!(ok(store.records_after(Cursor::default(), 10)).0.len(), 2);
    }
}

fn links_and_looks_learned_late_move_usage(open: Open) {
    let store = open();
    let mut request = generate::request(START, id("r1"), 5);
    request.folder = Some("/w/acme".into());
    apply(&*store, batch([request.into()]));
    assert_eq!(
        usage(&*store, Filter::default(), &[Dim::Account])[0].0,
        [None]
    );
    assert_eq!(
        usage(&*store, Filter::default(), &[Dim::Project]),
        [by_name("w1:/w/acme", 15)]
    );

    apply(
        &*store,
        batch([generate::link(
            START + 900,
            generate::account(0),
            Some(generate::session(0)),
        )
        .into()]),
    );
    apply(
        &*store,
        batch([generate::look(START, "/w/acme", "https://git.example/acme/app").into()]),
    );
    assert_eq!(
        usage(&*store, Filter::default(), &[Dim::Account]),
        [by_name("anthropic/acme", 15)]
    );
    assert_eq!(
        usage(&*store, Filter::default(), &[Dim::Project]),
        [by_name("git:git.example/acme/app", 15)]
    );
    let elsewhere = Filter {
        project: Some(ProjectId::new("w1:/w/acme")),
        ..Filter::default()
    };
    assert_eq!(usage(&*store, elsewhere, &[]), []);
}

fn a_total_never_adds_to_requests_it_covers(open: Open) {
    let store = open();
    apply(&*store, batch([generate::total(START, 0, 100).into()]));
    assert_eq!(usage(&*store, Filter::default(), &[])[0].1, 100);
    let mut covered = generate::request(START, id("r1"), 5);
    covered.session = Some(generate::session(3));
    apply(&*store, batch([covered.into()]));
    assert_eq!(usage(&*store, Filter::default(), &[])[0].1, 15);
}

fn source() -> SourceId {
    SourceId::new("transcript")
}

fn checkpoint(item: &str, state: Option<&[u8]>) -> Checkpoint {
    Checkpoint {
        source: source(),
        item: item.to_owned(),
        state: state.map(<[u8]>::to_vec),
    }
}

fn a_batch_is_all_or_nothing(open: Open) {
    let store = open();
    let position = |store: &dyn Store| {
        let mut all = ok(ok(store.writer(WriterRole::Command)).checkpoints(&source()));
        all.sort_by(|a, b| a.item.cmp(&b.item));
        all
    };
    let good = Batch {
        facts: vec![generate::request(START, id("r1"), 5).into()],
        checkpoints: vec![checkpoint("a", Some(b"1")), checkpoint("b", Some(b"1"))],
        ..Batch::default()
    };
    apply(&*store, good);
    let before = (answers(&*store), position(&*store));
    assert_eq!(
        before.1,
        [checkpoint("a", Some(b"1")), checkpoint("b", Some(b"1"))]
    );

    let mut bad = generate::reading(START, 40);
    bad.amount.fraction = Some(f64::NAN);
    let bad = Batch {
        facts: vec![generate::request(START, id("r2"), 5).into(), bad.into()],
        checkpoints: vec![checkpoint("a", Some(b"2")), checkpoint("b", None)],
        ..Batch::default()
    };
    let refused = ok(store.writer(WriterRole::Command)).apply(bad.clone(), &RULES);
    assert!(
        matches!(refused, Err(StoreError::Invalid(_))),
        "{refused:?}"
    );
    assert_eq!((answers(&*store), position(&*store)), before);

    // The same positions with facts that can be stored do move, and one goes.
    apply(
        &*store,
        Batch {
            facts: vec![],
            ..bad
        },
    );
    assert_eq!(position(&*store), [checkpoint("a", Some(b"2"))]);
}

fn one_writer_at_a_time(open: Open) {
    let store = open();
    let mut daemon = ok(store.writer(WriterRole::Daemon));
    ok(daemon.apply(
        batch([generate::request(START, id("r1"), 5).into()]),
        &RULES,
    ));
    assert!(matches!(
        store.writer(WriterRole::Command),
        Err(StoreError::Busy(WriterRole::Daemon))
    ));
    // Reading goes on while someone holds the ledger.
    assert_eq!(usage(&*store, Filter::default(), &[])[0].1, 15);
    drop(daemon);
    let command = ok(store.writer(WriterRole::Command));
    assert!(matches!(
        store.writer(WriterRole::Daemon),
        Err(StoreError::Busy(WriterRole::Command))
    ));
    drop(command);
    drop(ok(store.writer(WriterRole::Daemon)));
}

/// A command without a daemon: take the ledger, read from where the last one
/// stopped, let go.
fn two_commands_do_no_work_twice(open: Open) {
    let store = open();
    let requests =
        (0..3).map(|n| batch([generate::request(START + n, id(&format!("r{n}")), 5).into()]));
    let list = ListSource {
        id: source(),
        batches: requests.collect(),
    };
    let catch_up = |stop_after: usize| {
        let mut ledger = ok(store.writer(WriterRole::Command));
        let from = ok(ledger.checkpoints(&list.id()));
        let mut stored = 0;
        let outcome = list.catch_up(&from, &mut |batch| {
            if stored == stop_after {
                return Err(crate::Stop);
            }
            stored += 1;
            ok(ledger.apply(batch, &RULES));
            Ok(())
        });
        (stored, outcome.is_ok())
    };
    assert_eq!(catch_up(2), (2, false)); // the first was stopped part way
    assert_eq!(catch_up(9), (1, true));
    assert_eq!(catch_up(9), (0, true));
    assert_eq!(usage(&*store, Filter::default(), &[])[0].1, 45);
}

fn changes_are_reported_and_can_be_followed(open: Open) {
    use crate::Topic::{Limits, Sessions, Usage};
    let store = open();
    let mut partial = generate::request(START, id("r1"), 1);
    partial.finished = false;
    let facts = [Fact::from(partial), generate::reading(START, 40).into()];
    let first = apply(&*store, batch(facts.clone()));
    assert_eq!((first.added, first.improved, first.unchanged), (2, 0, 0));
    assert_eq!(first.topics, [Usage, Limits, Sessions]);

    let again = apply(&*store, batch(facts));
    assert_eq!(
        again,
        ChangeSet {
            revision: first.revision,
            unchanged: 2,
            ..ChangeSet::default()
        }
    );

    let (records, cursor) = ok(store.records_after(Cursor::default(), 1));
    let (rest, cursor) = ok(store.records_after(cursor, 10));
    assert_eq!((records.len(), rest.len()), (1, 1));
    assert_eq!(ok(store.records_after(cursor, 10)), (vec![], cursor));

    let finished = Fact::from(generate::request(START, id("r1"), 9));
    let better = apply(&*store, batch([finished.clone()]));
    assert_eq!(
        (better.improved, &better.topics[..]),
        (1, &[Usage, Sessions][..])
    );
    assert!(better.revision > first.revision);
    assert_eq!(
        ok(store.records_after(cursor, 10)).0,
        [Record::Fact(finished)]
    );
}

fn run<S: Strategy>(strategy: S, test: impl Fn(S::Value)) {
    let config = Config {
        failure_persistence: None,
        ..Config::with_cases(48)
    };
    let outcome = TestRunner::new(config).run(&strategy, |input| {
        test(input);
        Ok(())
    });
    if let Err(failure) = outcome {
        panic!("{failure}");
    }
}

/// A history, and the same one as it might arrive: shuffled, with some of it
/// repeated, in batches cut anywhere.
fn histories() -> impl Strategy<Value = (Batch, Vec<Batch>)> {
    let facts = prop::collection::vec(generate::facts(), 1..45);
    let settings = prop::collection::vec(generate::settings(), 0..6);
    let arrival = (any::<[Index; 12]>(), 1usize..9);
    (facts, settings)
        .prop_flat_map(|(facts, settings)| {
            let whole = Batch {
                facts: facts.clone(),
                settings: settings.clone(),
                checkpoints: vec![],
            };
            (
                Just(whole),
                Just(facts).prop_shuffle(),
                Just(settings).prop_shuffle(),
            )
        })
        .prop_flat_map(move |shuffled| (Just(shuffled), arrival.clone()))
        .prop_map(|((whole, mut facts, settings), (repeats, size))| {
            for repeat in repeats {
                let again = facts[repeat.index(facts.len())].clone();
                facts.insert(repeat.index(facts.len() + 1), again);
            }
            let mut batches: Vec<_> = facts
                .chunks(size)
                .map(|chunk| batch(chunk.to_vec()))
                .collect();
            let last = batches.len() - 1;
            for (index, change) in settings.into_iter().enumerate() {
                batches[index.min(last)].settings.push(change);
            }
            (whole, batches)
        })
}

fn any_order_and_any_repetition_give_one_answer(open: Open) {
    run(histories(), |(whole, batches)| {
        let expected = MemoryStore::default();
        apply(&expected, whole);
        let store = open();
        for batch in batches {
            apply(&*store, batch);
        }
        assert_eq!(answers(&*store), answers(&expected));
    });
}

fn changed_rules_are_worked_out_again(open: Open) {
    let dearer = FlatRules {
        version: 2,
        nano_per_token: 11,
    };
    run(histories(), |(whole, batches)| {
        let store = open();
        for batch in batches {
            apply(&*store, batch);
        }
        let before = ok(store.revision());
        let mut ledger = ok(store.writer(WriterRole::Command));
        let refused = ledger.apply(Batch::default(), &dearer);
        assert!(
            matches!(refused, Err(StoreError::RulesChanged)),
            "{refused:?}"
        );
        while ok(ledger.rederive(&dearer, 3)) == Rederive::More {
            assert_eq!(
                ok(store.revision()),
                before,
                "answers changed before the work was done"
            );
        }
        ok(ledger.apply(Batch::default(), &dearer));
        drop(ledger);
        assert!(ok(store.revision()) > before);

        let expected = MemoryStore::default();
        ok(ok(expected.writer(WriterRole::Command)).apply(whole, &dearer));
        assert_eq!(answers(&*store), answers(&expected));
    });
}

/// Sync, without a network: each store exports what it has, the other takes it.
fn two_machines_merge_either_way(open: Open) {
    run((histories(), any::<Index>()), |((_, batches), split)| {
        let shared = |batch: &Batch| {
            let facts = batch
                .facts
                .iter()
                .filter(|fact| !matches!(fact, Fact::Request(r) if r.id.is_local()));
            Batch {
                facts: facts.cloned().collect(),
                ..batch.clone()
            }
        };
        let (mine, theirs) = batches.split_at(split.index(batches.len() + 1));
        let (a, b) = (open(), open());
        mine.iter()
            .for_each(|batch| drop(apply(&*a, shared(batch))));
        theirs
            .iter()
            .for_each(|batch| drop(apply(&*b, shared(batch))));
        let (from_a, from_b) = (export(&*a), export(&*b));
        for _ in 0..2 {
            import(&*a, &from_b);
            import(&*b, &from_a);
        }
        assert_eq!(answers(&*a), answers(&*b));
        // A third machine that takes both, the other way round.
        let c = open();
        import(&*c, &from_b);
        import(&*c, &from_a);
        assert_eq!(answers(&*c), answers(&*a));
    });
}

fn export(store: &dyn Views) -> String {
    let (records, _) = ok(store.records_after(Cursor::default(), usize::MAX));
    let header = BatchHeader {
        writer: WriterId::new("w1"),
        seq: 1,
        prev: None,
        at: UtcMs(START),
    };
    write_batch(&header, &records).0
}

fn import(store: &dyn Store, text: &str) {
    let read = ok(read_batch(text));
    assert_eq!(read.unreadable, []);
    let mut batch = Batch::default();
    for record in read.records {
        match record {
            Record::Fact(fact) => batch.facts.push(fact),
            Record::Setting(change) => batch.settings.push(change),
            Record::Unknown(_) => {}
        }
    }
    apply(store, batch);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_in_memory_store_conforms() {
        check(&|| Box::new(MemoryStore::default()));
    }
}
