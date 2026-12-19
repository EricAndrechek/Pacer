//! What a screen asks: one general question about usage, and readings of limits over time.

use std::collections::BTreeMap;

use pacer_domain::{
    Fact, LimitReading, ProjectId, Request, SessionId, SlotSpan, UtcMs, WindowId, Zone,
};

use super::super::generate::{self, START};
use super::{Open, apply, batch, id, ok};
use crate::{Bucket, Dim, Filter, Grain, SessionQuery, UsageQuery, UsageRow, Views};

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;

/// The `n`th request, made `minutes` after the start.
fn made(n: u8, minutes: i64, session: u8, folder: &str) -> Request {
    Request {
        session: Some(generate::session(session)),
        folder: Some(folder.into()),
        ..generate::request(START + minutes * MINUTE, id(&format!("r{n}")), 5)
    }
}

fn asked(store: &dyn Views, query: UsageQuery) -> Vec<UsageRow> {
    ok(store.usage(&query)).value
}

/// Where the only group of a row is, its requests, its sessions, and the minutes after the
/// start that its first and its last were made at.
fn short(row: &UsageRow) -> (&str, u64, u64, [i64; 2]) {
    let minutes = [row.first, row.last].map(|at| (at.0 - START) / MINUTE);
    let name = row.by.first().and_then(Option::as_deref);
    let name = name.unwrap_or_default();
    (name, row.usage.requests, row.sessions, minutes)
}

pub fn one_question_has_many_shapes(open: Open) {
    let store = open();
    let requests = [
        made(1, 10, 1, "/w/acme"),
        made(2, 40, 1, "/w/acme/app"),
        made(3, 50, 2, "/w/acme"),
        Request {
            session: None,
            ..made(4, 70, 0, "/w/acme")
        },
    ];
    apply(&*store, batch(requests.map(Fact::from)));

    // A session that went from one folder to another is in both, and is one.
    let by_folder = asked(
        &*store,
        UsageQuery {
            by: vec![Dim::Folder],
            ..UsageQuery::default()
        },
    );
    let found: Vec<_> = by_folder.iter().map(short).collect();
    assert_eq!(
        found,
        [("/w/acme", 3, 2, [10, 70]), ("/w/acme/app", 1, 1, [40, 40])]
    );
    let whole = asked(&*store, UsageQuery::default());
    assert_eq!(
        whole.iter().map(short).collect::<Vec<_>>(),
        [("", 4, 2, [10, 70])]
    );

    // Only that folder, and not what is in it.
    let of_folder = Filter {
        folders: Some(["/w/acme".to_owned()].into()),
        ..Filter::default()
    };
    let hours = |zone| {
        let rows = asked(
            &*store,
            UsageQuery {
                filter: of_folder.clone(),
                grain: Grain::Hour,
                zone,
                ..UsageQuery::default()
            },
        );
        let hour = |row: &UsageRow| match row.bucket {
            Bucket::Hour(slot) => ((slot.start().0 - START) / MINUTE, row.usage.requests),
            other => panic!("asked for hours, got {other:?}"),
        };
        rows.iter().map(hour).collect::<Vec<_>>()
    };
    assert_eq!(hours(Zone::utc()), [(0, 2), (60, 1)]);
    // Where it is half past, the hour begins in the middle of one of UTC.
    assert_eq!(hours(Zone::fixed(330)), [(-30, 1), (30, 2)]);

    let first_half_hour = SlotSpan {
        from: UtcMs(START).slot(),
        to: UtcMs(START + HOUR / 2).slot(),
    };
    let rows = asked(
        &*store,
        UsageQuery {
            span: Some(first_half_hour),
            ..UsageQuery::default()
        },
    );
    assert_eq!(
        rows.iter().map(short).collect::<Vec<_>>(),
        [("", 1, 1, [10, 10])]
    );
}

pub fn projects_that_are_one_are_one_before_they_are_counted(open: Open) {
    let store = open();
    let requests = [
        made(1, 0, 1, "/w/old"),
        made(2, 20, 1, "/w/new"),
        made(3, 40, 2, "/w/globex"),
    ];
    apply(&*store, batch(requests.map(Fact::from)));
    let project = |name: &str| ProjectId::new(format!("w1:/w/{name}"));
    let rows = |shown: &str| {
        let folded = ["old", "new"].into_iter().filter(|name| *name != shown);
        let query = UsageQuery {
            by: vec![Dim::Project],
            folded: folded.map(|name| (project(name), project(shown))).collect(),
            ..UsageQuery::default()
        };
        asked(&*store, query)
    };
    let found = rows("new");
    let found: Vec<_> = found.iter().map(short).collect();
    // One session was in both, and is one.
    assert_eq!(
        found,
        [
            ("w1:/w/globex", 1, 1, [40, 40]),
            ("w1:/w/new", 2, 1, [0, 20]),
        ]
    );
    // Also under a name that the store has never heard.
    let found = rows("moved");
    let found: Vec<_> = found.iter().map(short).collect();
    assert_eq!(found[1], ("w1:/w/moved", 2, 1, [0, 20]));
}

pub fn a_session_has_the_version_it_ended_with(open: Open) {
    let store = open();
    let versions = [(1, 0, Some("2.1.0")), (2, 90, Some("2.2.0")), (3, 30, None)];
    for (n, minutes, client) in versions {
        let request = Request {
            client: client.map(str::to_owned),
            ..made(n, minutes, 1, "/w/acme")
        };
        apply(&*store, batch([request.into()]));
    }
    apply(&*store, batch([made(4, 10, 2, "/w/acme").into()]));
    let query = SessionQuery {
        filter: Filter::default(),
        span: None,
        limit: 10,
        after: None,
    };
    let sessions = ok(store.sessions(&query)).value.into_iter();
    let versions: BTreeMap<SessionId, _> = sessions.map(|it| (it.session, it.client)).collect();
    assert_eq!(versions[&generate::session(1)].as_deref(), Some("2.2.0"));
    assert_eq!(versions[&generate::session(2)], None);
}

pub fn a_long_stretch_of_readings_comes_in_pages(open: Open) {
    let store = open();
    let account = generate::account(0);
    let of = |window: &str, minutes: i64, percent| LimitReading {
        account: Some(account.clone()),
        window: WindowId::new(window),
        ..generate::reading(START + minutes * MINUTE, percent)
    };
    let others = LimitReading {
        account: Some(generate::account(1)),
        ..of("week", 1, 90)
    };
    // Of two limits in turn, the second minute with one of each.
    let facts = [
        of("week", 2, 12),
        of("day", 0, 10),
        of("day", 1, 11),
        of("week", 1, 11),
        others,
        of("day", 3, 13),
    ];
    apply(&*store, batch(facts.map(Fact::from)));
    let page = |from: i64, most| {
        let time = UtcMs(START + from * MINUTE)..UtcMs(START + 3 * MINUTE);
        let page = ok(store.readings(Some(&account), time, most)).value;
        let shares = page.readings.iter().map(|reading| {
            let share = reading.amount.used_fraction().unwrap_or_default();
            (reading.window.to_string(), (share * 100.0).round() as u32)
        });
        let more_from = page.more_from.map(|at| (at.0 - START) / MINUTE);
        (shares.collect::<Vec<_>>(), more_from)
    };
    let (day, week) = (
        |percent| ("day".to_owned(), percent),
        |percent| ("week".to_owned(), percent),
    );
    // Two were asked for. The third is of the second one's minute.
    assert_eq!(page(0, 2), (vec![day(10), day(11), week(11)], Some(2)));
    assert_eq!(page(2, 2), (vec![week(12)], None));
    assert_eq!(page(0, 100).0.len(), 4);
    let nobodys = ok(store.readings(None, UtcMs(0)..UtcMs(i64::MAX), 10)).value;
    assert_eq!(nobodys.readings, []);
}
