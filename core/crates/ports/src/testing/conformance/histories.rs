use pacer_domain::{BatchHeader, Fact, Record, UtcMs, WriterId, read_batch, write_batch};
use proptest::prelude::*;
use proptest::sample::{Index, select};
use proptest::test_runner::{Config, TestRunner};

use super::super::answers::answers;
use super::super::generate::{self, START};
use super::super::{FlatRules, MemoryStore};
use super::{Open, RULES, apply, batch, ok, usage};
use crate::{Batch, Cursor, Dim, Filter, Rederive, Store, Views, WriterRole};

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

pub fn any_order_and_any_repetition_give_one_answer(open: Open) {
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

/// New prices and project rules, while new requests keep coming.
pub fn changed_rules_are_worked_out_again(open: Open) {
    let dearer = FlatRules {
        nano_per_token: 11,
        ..RULES
    };
    let dearer_b = FlatRules {
        nano_per_token_b: 11,
        ..RULES
    };
    let by_folder = FlatRules {
        by_remote: false,
        ..RULES
    };
    let all = FlatRules {
        by_remote: false,
        ..dearer
    };
    let changes = select(vec![dearer, dearer_b, by_folder, all]);
    run((histories(), changes, any::<Index>()), |input| {
        let ((whole, batches), new, split) = input;
        let (before, meanwhile) = batches.split_at(split.index(batches.len() + 1));
        let (store, old) = (open(), MemoryStore::default());
        for batch in before {
            apply(&*store, batch.clone());
            apply(&old, batch.clone());
        }
        let mut ledger = ok(store.writer(WriterRole::Command));
        // Begun for other rules and given up. Nothing of that may be left over.
        let given_up = FlatRules {
            nano_per_token: 7,
            nano_per_token_b: 7,
            by_remote: false,
        };
        if ok(ledger.rederive(&given_up, 1)) == Rederive::Done {
            while ok(ledger.rederive(&RULES, 100)) == Rederive::More {}
        }

        let mut meanwhile = meanwhile.iter();
        while ok(ledger.rederive(&new, 3)) == Rederive::More {
            if let Some(batch) = meanwhile.next() {
                ok(ledger.apply(batch.clone(), &RULES));
                apply(&old, batch.clone());
            }
            let answer = |store| usage(store, Filter::default(), &[Dim::Model, Dim::Project]);
            assert_eq!(answer(&*store), answer(&old), "before the work was done");
        }
        for batch in meanwhile {
            ok(ledger.apply(batch.clone(), &new));
        }
        drop(ledger);

        let expected = MemoryStore::default();
        ok(ok(expected.writer(WriterRole::Command)).apply(whole, &new));
        assert_eq!(answers(&*store), answers(&expected));
    });
}

/// Sync, without a network: each store exports what it has, the other takes it.
pub fn two_machines_merge_either_way(open: Open) {
    run((histories(), any::<Index>()), |((_, batches), split)| {
        let shared = |batch: &Batch| {
            let facts = batch
                .facts
                .iter()
                .filter(|fact| !matches!(fact, Fact::Request(r) if r.id.is_local() || !r.finished));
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
