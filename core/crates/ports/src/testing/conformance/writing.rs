use pacer_domain::{Fact, ModelId, Record, Slot, SourceId};

use super::super::answers::answers;
use super::super::generate::{self, START};
use super::super::{FlatRules, ListSource};
use super::{Open, RULES, apply, batch, id, ok, usage};
use crate::{
    Batch, ChangeSet, Checkpoint, Cursor, Filter, Gap, Gaps, Missed, Rederive, Store, StoreError,
    Topic, UsageSource, Why, WriterRole,
};

pub fn a_store_has_an_id_of_its_own(open: Open) {
    let (one, other) = (open(), open());
    assert!(!one.id().as_str().is_empty());
    assert_eq!(one.id(), one.id());
    assert_ne!(one.id(), other.id());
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

pub fn a_batch_is_all_or_nothing(open: Open) {
    let store = open();
    let position = |store: &dyn Store| {
        let mut all = ok(ok(store.writer(WriterRole::Command)).checkpoints(&source(), None));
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

pub fn one_writer_at_a_time(open: Open) {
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
pub fn two_commands_do_no_work_twice(open: Open) {
    let store = open();
    let requests =
        (0..3).map(|n| batch([generate::request(START + n, id(&format!("r{n}")), 5).into()]));
    let list = ListSource {
        id: source(),
        batches: requests.collect(),
    };
    let catch_up = |stop_after: usize| {
        let mut ledger = ok(store.writer(WriterRole::Command));
        let from = ok(ledger.checkpoints(&list.id(), None));
        let mut stored = 0;
        let outcome = list.catch_up(None, &from, &mut |batch| {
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

pub fn changes_are_reported_and_can_be_followed(open: Open) {
    use crate::Topic::{Folders, Limits, Sessions, Usage};
    let store = open();
    let mut partial = generate::request(START, id("r1"), 1);
    partial.finished = false;
    let facts = [Fact::from(partial), generate::reading(START, 40).into()];
    let first = apply(&*store, batch(facts.clone()));
    assert_eq!((first.added, first.improved, first.unchanged), (2, 0, 0));
    assert_eq!(first.topics, [Usage, Limits, Sessions, Folders]);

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
        (1, &[Usage, Sessions, Folders][..])
    );
    assert!(better.revision > first.revision);
    assert_eq!(
        ok(store.records_after(cursor, 10)).0,
        [Record::Fact(finished)]
    );
}

/// One new line in one of thousands of files must not mean reading where every
/// other one stopped.
pub fn a_change_needs_only_its_own_checkpoints(open: Open) {
    let store = open();
    let items = ["/p/a.jsonl", "/p/b/c.jsonl", "/p/b/d.jsonl", "/p/bb.jsonl"];
    let mut checkpoints: Vec<_> = items.map(|item| checkpoint(item, Some(b"1"))).into();
    checkpoints.push(Checkpoint {
        source: SourceId::new("inbox"),
        ..checkpoints[0].clone()
    });
    apply(
        &*store,
        Batch {
            checkpoints,
            ..Batch::default()
        },
    );
    let ledger = ok(store.writer(WriterRole::Command));
    let found = |changed: Option<&[&str]>| {
        let paths: Option<Vec<_>> = changed.map(|paths| paths.iter().map(Into::into).collect());
        let found = ok(ledger.checkpoints(&source(), paths.as_deref()));
        let mut found: Vec<_> = found.into_iter().map(|one| one.item).collect();
        found.sort();
        found
    };
    assert_eq!(found(None), items);
    assert_eq!(found(Some(&["/p/a.jsonl"])), ["/p/a.jsonl"]);
    assert_eq!(
        found(Some(&["/p/b", "/p/b/c.jsonl", "/p/new.jsonl"])),
        ["/p/b/c.jsonl", "/p/b/d.jsonl"]
    );
    assert!(found(Some(&[])).is_empty());
}

/// A new price list changes a few models of hundreds. Only their requests are done
/// again, which shows in how many steps it takes.
pub fn only_a_changed_price_is_worked_out_again(open: Open) {
    let store = open();
    let requests = |model: &str, count: i64| {
        let of_model = |n| {
            let mut request = generate::request(START + n, id(&format!("{model}-{n}")), 5);
            request.model = Some(ModelId::new(model));
            Fact::from(request)
        };
        batch((0..count).map(of_model))
    };
    let before = apply(&*store, requests("model-a", 40)).revision;
    let cost = || usage(&*store, Filter::default(), &[])[0].2.0;
    let mut ledger = ok(store.writer(WriterRole::Command));

    // Nobody here has used this model, so its price is no work at all.
    let dearer_b = FlatRules {
        nano_per_token_b: 11,
        ..RULES
    };
    ok(ledger.apply(Batch::default(), &dearer_b));
    assert_eq!(ok(ledger.rederive(&dearer_b, 4)), Rederive::Done);
    assert_eq!(ok(store.revision()), before);
    ok(ledger.apply(requests("model-b", 1), &dearer_b));
    assert_eq!(cost(), 40 * 15 * 3 + 15 * 11);

    let mut steps = |rules: &FlatRules| {
        let refused = ledger.apply(Batch::default(), rules);
        assert!(
            matches!(refused, Err(StoreError::RulesChanged)),
            "{refused:?}"
        );
        (1..)
            .find(|_| ok(ledger.rederive(rules, 4)) == Rederive::Done)
            .unwrap_or_default()
    };
    let one_request = steps(&RULES);
    assert!(one_request <= 2, "{one_request} steps for one request");
    assert_eq!(cost(), 41 * 15 * 3);
    let forty_requests = steps(&FlatRules {
        nano_per_token: 5,
        ..RULES
    });
    assert!((2..=12).contains(&forty_requests), "{forty_requests} steps");
    assert_eq!(cost(), 40 * 15 * 5 + 15 * 3);
}

/// Read again, by another version or after a change, a thing has other gaps than before and
/// not more of them.
pub fn what_is_in_no_total_is_kept_by_what_it_is_in(open: Open) {
    let store = open();
    let gap = |at: i64, why: Why, lines: u64| Gap {
        at: Slot(at),
        why,
        client: Some("2.1.0".to_owned()),
        lines,
    };
    let of = |item: &str, gone: bool, gaps: &[Gap]| Batch {
        gaps: vec![Gaps {
            provider: generate::provider(),
            source: source(),
            item: item.to_owned(),
            gone,
            gaps: gaps.to_vec(),
        }],
        ..Batch::default()
    };
    let missed = |gone: bool, gap: Gap| Missed {
        provider: generate::provider(),
        gap,
        gone,
    };
    let kept = || ok(store.gaps()).value;
    let named = || Why::Uncounted("usage.audio".to_owned());

    let first = apply(
        &*store,
        of("a", false, &[gap(7, Why::Broken, 2), gap(5, named(), 1)]),
    );
    assert_eq!(first.topics, [Topic::Gaps]);
    assert_eq!((first.added, first.improved, first.unchanged), (0, 0, 0));
    apply(&*store, of("b", false, &[gap(7, Why::Broken, 3)]));
    let of_both = [
        missed(false, gap(5, named(), 1)),
        missed(false, gap(7, Why::Broken, 5)),
    ];
    assert_eq!(kept(), of_both);

    // The same again is nothing new, and a fact is no part of it.
    let before = ok(store.revision());
    let again = apply(&*store, of("b", false, &[gap(7, Why::Broken, 3)]));
    assert_eq!((again.revision, again.topics.len()), (before, 0));
    apply(
        &*store,
        batch([generate::request(START, id("r1"), 5).into()]),
    );
    assert_eq!(kept(), of_both);
    let (records, _) = ok(store.records_after(Cursor::default(), 10));
    assert_eq!(records.len(), 1);

    // Less of it in one thing, and the other is gone.
    apply(&*store, of("a", false, &[]));
    let gone = apply(&*store, of("b", true, &[gap(7, Why::Unknown, 1)]));
    assert_eq!(gone.topics, [Topic::Gaps]);
    assert_eq!(kept(), [missed(true, gap(7, Why::Unknown, 1))]);
}

/// [`crate::Reached`] is never later than what changed: whoever keeps something worked out
/// from all of history reads again from there. A store may say an earlier moment than it
/// has to, and none says anything of a batch that stored nothing.
pub fn a_change_says_how_far_back_it_reaches(open: Open) {
    const HOUR: i64 = 3_600_000;
    let store = open();
    let old = generate::request(START, id("r1"), 1);
    let first = apply(&*store, batch([old.clone().into()]));
    assert!(first.reach.stored.is_some_and(|at| at.0 <= START));
    assert_eq!((first.reach.moved, first.reach.reread), (None, None));

    // A session that is taken up again writes its old turn once more, beside the new one.
    let new = generate::request(START + 5 * HOUR, id("r2"), 1);
    let again = apply(&*store, batch([old.clone().into(), new.into()]));
    assert_eq!((again.added, again.unchanged), (1, 1));
    assert!(
        again
            .reach
            .stored
            .is_some_and(|at| at.0 <= START + 5 * HOUR)
    );

    let same = apply(&*store, batch([old.into()]));
    assert_eq!(same.reach, crate::Reached::default());

    // The session's first link counts for what it did before, too: both requests move.
    let link = generate::link(
        START + 6 * HOUR,
        generate::account(0),
        Some(generate::session(0)),
    );
    let linked = apply(&*store, batch([link.into()]));
    assert!(linked.topics.contains(&crate::Topic::Accounts));
    assert!(linked.reach.moved.is_some_and(|at| at.0 <= START));
}
