use pacer_domain::{
    AccountLink, Fact, FolderObservation, FolderState, ModelId, NanoUsd, ProjectId, Request,
    RequestId, SlotSpan, UtcMs, WriterId, Zone,
};

use super::super::FlatRules;
use super::super::generate::{self, START};
use super::{Open, apply, batch, by_name, id, ok, usage};
use crate::{Bucket, Cursor, Dim, Filter, Grain, SessionQuery, UsageQuery, UsageRow};

pub fn adds_up_by_hand(open: Open) {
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
pub fn a_request_seen_two_ways_counts_once(open: Open) {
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

pub fn links_and_looks_learned_late_move_it(open: Open) {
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
        projects: Some([ProjectId::new("w1:/w/acme")].into()),
        ..Filter::default()
    };
    assert_eq!(usage(&*store, elsewhere, &[]), []);
}

pub fn a_total_never_adds_to_requests_it_covers(open: Open) {
    let store = open();
    apply(&*store, batch([generate::total(START, 0, 100).into()]));
    assert_eq!(usage(&*store, Filter::default(), &[])[0].1, 100);
    let mut covered = generate::request(START, id("r1"), 5);
    covered.session = Some(generate::session(3));
    apply(&*store, batch([covered.into()]));
    assert_eq!(usage(&*store, Filter::default(), &[])[0].1, 15);
}

/// Two machines can have the same transcript. One of them knows whose login it was
/// and what the folder is; the other one's copy must not put either in doubt.
pub fn an_imported_copy_takes_nothing_away(open: Open) {
    let copy = |writer: &str| Request {
        writer: WriterId::new(writer),
        folder: Some("/w/acme".into()),
        ..generate::request(START, id("r1"), 5)
    };
    let known = || {
        let remote = "https://git.example/acme/app";
        [
            AccountLink {
                writer: WriterId::new("w2"),
                ..generate::link(START - 900, generate::account(0), None)
            }
            .into(),
            FolderObservation {
                writer: WriterId::new("w2"),
                ..generate::look(START, "/w/acme", remote)
            }
            .into(),
            // On the other machine the folder is gone, which says nothing about it.
            Fact::from(FolderObservation {
                state: FolderState::Gone,
                repository: None,
                ..generate::look(START, "/w/acme", remote)
            }),
        ]
    };
    for (first, second) in [("w1", "w2"), ("w2", "w1")] {
        let store = open();
        apply(&*store, batch(known()));
        apply(&*store, batch([copy(first).into()]));
        apply(&*store, batch([copy(second).into()]));
        assert_eq!(
            usage(&*store, Filter::default(), &[Dim::Account]),
            [by_name("anthropic/acme", 15)]
        );
        assert_eq!(
            usage(&*store, Filter::default(), &[Dim::Project]),
            [by_name("git:git.example/acme/app", 15)]
        );
        // What the second machine knows only as a sum is still this request.
        let mut total = generate::total(START, 0, 100);
        total.writer = WriterId::new("w2");
        total.session = Some(generate::session(0));
        apply(&*store, batch([total.into()]));
        assert_eq!(usage(&*store, Filter::default(), &[])[0].1, 15);
    }
}

pub fn projects_that_are_one_make_one_list(open: Open) {
    let store = open();
    for (n, folder) in (0u8..).zip(["/w/old", "/w/new", "/w/globex", "/w/old"]) {
        let mut request = generate::request(START + i64::from(n), id(&format!("r{n}")), 5);
        request.folder = Some(folder.into());
        request.session = Some(generate::session(n));
        apply(&*store, batch([request.into()]));
    }
    let projects = |names: &[&str]| Filter {
        projects: Some(
            names
                .iter()
                .map(|name| ProjectId::new(format!("w1:/w/{name}")))
                .collect(),
        ),
        ..Filter::default()
    };
    let renamed = projects(&["old", "new"]);
    assert_eq!(usage(&*store, renamed.clone(), &[])[0].1, 45);
    let mut query = SessionQuery {
        filter: renamed,
        span: None,
        limit: 2,
        after: None,
    };
    let mut page = || {
        let page = ok(store.sessions(&query)).value;
        query.after = page.last().map(|last| last.place());
        page.into_iter()
            .map(|one| one.session.to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(page(), ["s3", "s1"]);
    assert_eq!(page(), ["s0"]);
    // No project at all is not every project.
    assert_eq!(usage(&*store, projects(&[]), &[]), []);
}

/// What a machine was told about folders, so that it can look at the rest while
/// they are still there.
pub fn folders_nobody_has_looked_at_are_listed(open: Open) {
    let store = open();
    let requests = ["/w/acme", "/w/globex"].map(|folder| {
        let mut request = generate::request(START, id(folder), 5);
        request.folder = Some(folder.into());
        Fact::from(request)
    });
    apply(&*store, batch(requests));
    let remote = "https://git.example/acme/app";
    let (early, late) = (
        generate::look(START, "/w/acme", remote),
        generate::look(START + 10_000_000_000_000, "/w/acme", remote),
    );
    apply(&*store, batch([late.clone().into(), early.clone().into()]));
    let folders = ok(store.folders()).value;
    let found: Vec<_> = folders
        .into_iter()
        .map(|one| (one.writer.to_string(), one.folder, one.looks))
        .collect();
    assert_eq!(
        found,
        [
            ("w1".into(), "/w/acme".into(), vec![early, late]),
            ("w1".into(), "/w/globex".into(), vec![]),
        ]
    );
}
