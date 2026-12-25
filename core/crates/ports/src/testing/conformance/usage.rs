use pacer_domain::{
    AccountLink, Fact, FolderObservation, FolderState, ModelId, NanoUsd, ProjectId, Record,
    Request, RequestId, SlotSpan, SourceId, Tokens, TurnId, UsageTotal, UtcMs, WriterId, Zone,
};

use super::super::FlatRules;
use super::super::generate::{self, START};
use super::{Open, apply, batch, by_name, id, ok, usage};
use crate::{Bucket, Cursor, Dim, Filter, Grain, SessionQuery, Store, UsageQuery, UsageRow, Views};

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
            ..UsageQuery::default()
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
            whole[0].usage.cost.parts(),
            whole[0].usage.unpriced
        ),
        (15, [30, 15, 0, 0, 0].map(NanoUsd), 0)
    );
    // No price is not a price of zero.
    assert_eq!(
        (
            whole[1].usage.tokens.all(),
            whole[1].usage.cost.all(),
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
        ..UsageQuery::default()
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

fn pushed(at: i64, request: &str, output: u64) -> Request {
    Request {
        source: SourceId::new("telemetry"),
        session: None,
        ..generate::request(at, RequestId::new(request, None), output)
    }
}

/// Telemetry does not know the message id and the transcript does. Both copies are
/// kept, and one is counted ([`pacer_domain::settle`]): at the time the transcript
/// says, also when that is another day and comes late.
pub fn a_request_seen_two_ways_counts_once(open: Open) {
    let midnight = START + 12 * 3_600_000;
    let pushed = pushed(midnight + 20, "r1", 5);
    let mut written = generate::request(midnight - 20, id("r1"), 5);
    written.folder = Some("/w/acme".into());
    let days = |store: &dyn Views| {
        let query = UsageQuery {
            filter: Filter::default(),
            span: None,
            grain: Grain::Day,
            zone: Zone::utc(),
            by: vec![Dim::Project],
            ..UsageQuery::default()
        };
        let rows = ok(store.usage(&query)).value.into_iter();
        rows.map(|row| (day(&row), row.by[0].clone(), row.usage.tokens.all()))
            .collect::<Vec<_>>()
    };
    let project = Some("w1:/w/acme".to_owned());
    let first = ("2026-03-07".to_owned(), project, 15);
    let second = ("2026-03-08".to_owned(), None, 15);
    for (order, alone) in [
        ([&pushed, &written], &second),
        ([&written, &pushed], &first),
    ] {
        let store = open();
        apply(&*store, batch([Fact::from(order[0].clone())]));
        assert_eq!(days(&*store), std::slice::from_ref(alone));
        for _ in 0..2 {
            apply(&*store, batch([Fact::from(order[1].clone())]));
            assert_eq!(days(&*store), std::slice::from_ref(&first));
        }
        assert_eq!(ok(store.records_after(Cursor::default(), 10)).0.len(), 2);
    }
}

/// The end of an answer that the transcript does not have is the telemetry's. One whose
/// transcript never comes is counted all the same.
pub fn telemetry_stands_in_for_what_no_transcript_has(open: Open) {
    let mut cut = generate::request(START, id("r1"), 1);
    cut.finished = false;
    let store = open();
    let facts = [pushed(START + 900_000, "r1", 8), pushed(START, "r2", 5)];
    apply(&*store, batch(facts.map(Fact::from)));
    assert_eq!(usage(&*store, Filter::default(), &[])[0].1, 33);
    apply(&*store, batch([cut.into()]));
    let sessions = usage(&*store, Filter::default(), &[Dim::Session]);
    assert_eq!(sessions.len(), 2);
    assert_eq!((&sessions[0].0, sessions[0].1), (&vec![None], 15));
    assert_eq!(sessions[1], by_name("s0", 18));
    // At the time the transcript says.
    let query = UsageQuery {
        filter: Filter::default(),
        span: None,
        grain: Grain::Slot,
        zone: Zone::utc(),
        by: vec![],
        ..UsageQuery::default()
    };
    assert_eq!(ok(store.usage(&query)).value.len(), 1);
    // And its end, when it comes late, over all of that.
    apply(
        &*store,
        batch([generate::request(START, id("r1"), 9).into()]),
    );
    let sessions = usage(&*store, Filter::default(), &[Dim::Session]);
    assert_eq!(sessions[1], by_name("s0", 19));
}

/// A finished line whose usage has a form that nobody knows yet. Whichever comes first, what
/// telemetry says was read is counted, once.
pub fn telemetry_says_what_a_line_used_that_does_not(open: Open) {
    let mut said = pushed(START + 20, "r1", 1000);
    said.tokens.cache_read = Some(70);
    said.tokens.cache_write_1h = Some(30);
    let mut odd = generate::request(START, id("r1"), 0);
    odd.tokens = Tokens::default();
    for order in [[&said, &odd], [&odd, &said]] {
        let store = open();
        for copy in order {
            apply(&*store, batch([Fact::from(copy.clone())]));
        }
        let whole = usage(&*store, Filter::default(), &[Dim::Session]);
        assert_eq!(whole, [by_name("s0", 1110)]);
        // A later Pacer reads the line, and then it counts.
        let known = Request {
            reader: 2,
            tokens: Tokens {
                input: Some(11),
                output: Some(1000),
                ..Tokens::default()
            },
            ..odd.clone()
        };
        apply(&*store, batch([known.into()]));
        let whole = usage(&*store, Filter::default(), &[Dim::Session]);
        assert_eq!(whole, [by_name("s0", 1011)]);
    }
}

/// Another repository was cloned into a folder. What was done there before stays where
/// it was, also when that is found out only later.
pub fn a_folder_has_one_project_after_another(open: Open) {
    let store = open();
    let [old, new] = ["acme", "globex"].map(|name| format!("https://git.example/{name}/app"));
    let request = |n: i64, output| {
        let mut request = generate::request(START + n * 1000, id(&format!("r{n}")), output);
        request.folder = Some("/w/app".into());
        Fact::from(request)
    };
    let look = |at: i64, remote: &str, made: i64| {
        let mut look = generate::look(START + at * 1000, "/w/app", remote);
        if let Some(repository) = &mut look.repository {
            repository.made = Some(UtcMs(START + made * 1000));
        }
        Fact::from(look)
    };
    let projects = || usage(&*store, Filter::default(), &[Dim::Project]);
    apply(&*store, batch([request(2, 0), look(2, &old, -5)]));
    apply(&*store, batch([request(3, 10), request(7, 100)]));
    let (acme, globex) = ("git:git.example/acme/app", "git:git.example/globex/app");
    assert_eq!(projects(), [by_name(acme, 140)]);
    // All three were in one quarter of an hour.
    apply(&*store, batch([look(9, &new, 5), request(8, 1000)]));
    assert_eq!(projects(), [by_name(acme, 30), by_name(globex, 1120)]);
    // A look from before that comes late, and one that changes nothing.
    apply(&*store, batch([look(4, &old, -5), look(10, &new, 5)]));
    assert_eq!(projects(), [by_name(acme, 30), by_name(globex, 1120)]);
    assert_eq!(ok(store.folders()).value.len(), 1);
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

/// Somebody signed in, and who it was is heard later. Whatever comes first.
pub fn who_is_not_known_gets_a_name_later(open: Open) {
    let of = |at: i64, whose: Option<u8>| {
        let account = whose.map(generate::account);
        Fact::from(AccountLink {
            account,
            ..generate::link(at, generate::account(0), None)
        })
    };
    let store = open();
    let requests = (0..3).map(|nth| {
        let mut request = generate::request(START + 1000 * nth, id(&format!("r{nth}")), 5);
        request.session = None;
        Fact::from(request)
    });
    apply(&*store, batch(requests));
    apply(&*store, batch([of(START, Some(0))]));
    let whose = || usage(&*store, Filter::default(), &[Dim::Account]);
    assert_eq!(whose(), [by_name("anthropic/acme", 45)]);
    apply(&*store, batch([of(START + 1000, None)]));
    let nobody = |tokens| {
        let (_, tokens, cost) = by_name("", tokens);
        (vec![None], tokens, cost)
    };
    assert_eq!(whose(), [nobody(30), by_name("anthropic/acme", 15)]);
    apply(&*store, batch([of(START + 2000, None)]));
    assert_eq!(whose(), [nobody(30), by_name("anthropic/acme", 15)]);
    // In its place, and none takes it away again.
    for again in [Some(1), None] {
        apply(&*store, batch([of(START + 1000, again)]));
        let expected = ["anthropic/acme", "anthropic/globex"].map(|it| by_name(it, 15));
        assert_eq!(whose()[0], nobody(15));
        assert_eq!(whose()[1..], expected);
    }
    assert_eq!(ok(store.account_links()).value.len(), 3);
}

/// It is there to be held against the requests, whether there are any or not.
pub fn a_total_that_is_not_counted_is_only_kept(open: Open) {
    let store = open();
    let mut total = generate::total(START, 0, 100);
    total.counted = false;
    apply(&*store, batch([total.clone().into()]));
    assert_eq!(usage(&*store, Filter::default(), &[]), []);
    let mut of_it = generate::request(START, id("r1"), 5);
    of_it.session.clone_from(&total.session);
    apply(&*store, batch([of_it.into()]));
    assert_eq!(usage(&*store, Filter::default(), &[])[0].1, 15);
    let (records, _) = ok(store.records_after(Cursor::default(), 10));
    assert_eq!(records[0], Record::Fact(total.into()));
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

/// Another machine's copy of a total can say that it is not counted, and which of the two
/// is kept goes by their times. It is found by the requests it covers, whichever came last.
pub fn a_total_is_what_its_kept_copy_says(open: Open) {
    let copy = |writer: &str, at: i64, counted: bool| UsageTotal {
        writer: WriterId::new(writer),
        account: Some(generate::account(0)),
        counted,
        ..generate::total(at, 1, 100)
    };
    let of_the_turn = |id: &str| Request {
        turn: Some(TurnId::new("t1")),
        session: Some(generate::session(1)),
        ..generate::request(START, self::id(id), 5)
    };
    let sums = |store: &dyn Store| {
        let all = usage(store, Filter::default(), &[]);
        all.first().map_or(0, |row| row.1)
    };

    // The older copy comes last and is not counted.
    let store = open();
    apply(&*store, batch([copy("w1", START + 9, true).into()]));
    apply(&*store, batch([copy("w2", START, false).into()]));
    assert_eq!(sums(&*store), 100);
    apply(&*store, batch([of_the_turn("r1").into()]));
    assert_eq!(sums(&*store), 15);

    // The older copy comes last and is the one that would be counted.
    let store = open();
    apply(&*store, batch([copy("w2", START + 9, false).into()]));
    apply(&*store, batch([copy("w1", START, true).into()]));
    apply(&*store, batch([of_the_turn("r1").into()]));
    assert_eq!(sums(&*store), 15);
    // It turns out to be another account's, and the total covers nothing any more.
    let whose = generate::link(START - 1, generate::account(1), Some(generate::session(1)));
    apply(&*store, batch([whose.into()]));
    assert_eq!(sums(&*store), 15);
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

/// Each request once, as it is counted: the finished copy of one that was streamed, of the
/// account it is known to be of, by when it was made, and in pages that end with a quarter hour.
pub fn the_counted_requests_come_by_when_they_were_made(open: Open) {
    let store = open();
    let quarter = 15 * 60_000;
    let mut streaming = generate::request(START + 1000, id("r1"), 2);
    streaming.finished = false;
    let finished = generate::request(START + 1000, id("r1"), 9);
    let later = generate::request(START + quarter + 5, id("r2"), 4);
    let mut nobodys = generate::request(START + 2 * quarter, id("r3"), 3);
    nobodys.session = None;
    apply(
        &*store,
        batch([
            streaming.into(),
            later.into(),
            nobodys.into(),
            Fact::from(generate::link(
                START,
                generate::account(0),
                Some(generate::session(0)),
            )),
        ]),
    );
    apply(&*store, batch([finished.into()]));
    let all = |time: std::ops::Range<UtcMs>, most| {
        let page = ok(store.counted(time, most)).value;
        let said = page.requests.iter().map(|one| {
            let output = one.request.tokens.output;
            (one.request.at.0 - START, output, one.account.clone())
        });
        (
            said.collect::<Vec<_>>(),
            page.more_from.map(|at| at.0 - START),
        )
    };
    let acme = Some(generate::account(0));
    let everything = UtcMs(START)..UtcMs(START + 3 * quarter);
    assert_eq!(
        all(everything.clone(), 10),
        (
            vec![
                (1000, Some(9), acme.clone()),
                (quarter + 5, Some(4), acme.clone()),
                (2 * quarter, Some(3), None)
            ],
            None
        )
    );
    // A page ends with a quarter hour, and the next begins with the one after.
    assert_eq!(
        all(everything.clone(), 1),
        (vec![(1000, Some(9), acme.clone())], Some(quarter))
    );
    assert_eq!(
        all(UtcMs(START + quarter)..everything.end, 1),
        (
            vec![(quarter + 5, Some(4), acme.clone())],
            Some(2 * quarter)
        )
    );
    // Only what was made in the stretch asked for.
    assert_eq!(
        all(UtcMs(START + 1001)..UtcMs(START + quarter + 5), 10),
        (vec![], None)
    );
    assert_eq!(all(UtcMs(START)..UtcMs(START), 10), (vec![], None));
    // One that telemetry told of first, and of another moment than the transcript says once it
    // is read: it is counted once, at the transcript's moment, and is of no stretch but that
    // one's.
    let (told_at, written_at) = (3 * quarter + 9_000, 3 * quarter + 2_000);
    apply(&*store, batch([pushed(START + told_at, "r4", 7).into()]));
    let told = UtcMs(START + 3 * quarter + 5_000)..UtcMs(START + 4 * quarter);
    assert_eq!(
        all(told.clone(), 10),
        (vec![(told_at, Some(7), None)], None)
    );
    let written = generate::request(START + written_at, id("r4"), 7);
    apply(&*store, batch([written.into()]));
    assert_eq!(all(told, 10), (vec![], None));
    assert_eq!(
        all(
            UtcMs(START + 3 * quarter)..UtcMs(START + 3 * quarter + 5_000),
            10
        ),
        (vec![(written_at, Some(7), acme)], None)
    );
}
