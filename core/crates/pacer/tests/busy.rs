//! How long the questions that the app asks every few seconds take on a store as full as a
//! busy month and a half: three accounts, each limit read every minute, 610 thousand readings.
//! Ignored, as it writes that store first; in release, as the daemon is built:
//!
//! `cargo test --release -p pacer --test busy -- --ignored --nocapture`

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;

use std::collections::BTreeSet;
use std::time::Instant;

use pacer_daemon::LimitsOnline;
use pacer_daemon::answers::Answers;
use pacer_daemon::{Keep, Midnights};
use pacer_domain::price::PriceFile;
use pacer_domain::{
    AccountId, AccountLink, Amount, Evidence, Extras, Fact, LimitReading, LimitScope, ModelId,
    Request, RequestId, SessionId, SourceId, Switcher, TRANSCRIPT, Tokens, UtcMs, WindowId,
    WindowKind, Zone,
};
use pacer_engine::{News, Rules};
use pacer_ports::{Batch, Store, Topic, Views, WriterRole};
use pacer_source_claude::{API_WINDOWS, provider};
use pacer_store_sqlite::SqliteStore;

use common::history::{names, testdata};
use common::{Home, OPUS};

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;
const DAYS: i64 = 47;
/// 2026-12-18T15:00:00Z
const NOW: i64 = 1_797_606_000_000;
const ACCOUNTS: [&str; 3] = [
    "aaaaaaaa-1111-4111-8111-0000000000a1",
    "bbbbbbbb-2222-4222-8222-0000000000b2",
    "cccccccc-3333-4333-8333-0000000000c3",
];

fn account(nth: usize) -> AccountId {
    AccountId::in_realm("anthropic", ACCOUNTS[nth])
}

/// The short window, the week, and the week of one model.
const WINDOWS: [usize; 3] = [0, 1, 2];

/// A window that fills evenly from its start, and how full it is at `at`.
fn reading(writer: &pacer_domain::WriterId, nth: usize, at: i64, which: usize) -> LimitReading {
    let (window, length, model) = match which {
        0 => (API_WINDOWS[0].window, 5 * HOUR, None),
        1 => (API_WINDOWS[1].window, 7 * DAY, None),
        _ => ("weekly_scoped", 7 * DAY, Some("Fable".to_owned())),
    };
    // Each account's windows begin at another time.
    let offset = i64::try_from(nth).unwrap() * 97 * MINUTE;
    let start = (at - offset).div_euclid(length) * length + offset;
    #[allow(clippy::cast_precision_loss)]
    let used = (at - start) as f64 / length as f64 * 0.8;
    LimitReading {
        provider: provider(),
        writer: writer.clone(),
        other_writers: vec![],
        at: UtcMs(at),
        undated: false,
        source: SourceId::new("usage-endpoint"),
        account: Some(account(nth)),
        linked: false,
        session: None,
        unheard: false,
        login: None,
        window: WindowId::new(window),
        label: model.clone(),
        kind: WindowKind::Fixed,
        length_ms: Some(length),
        scope: match model {
            Some(_) => LimitScope::Model,
            None => LimitScope::Account,
        },
        scope_of: model.clone(),
        scope_is_number: false,
        amount: Amount::share(used),
        step: None,
        low_by: None,
        starts: None,
        resets: Some(UtcMs(start + length)),
        at_end: vec![],
        refusing: None,
        binding: model.as_ref().map(|_| false),
        severity: model.as_ref().map(|_| "normal".to_owned()),
        extras: Extras::default(),
    }
}

fn request(writer: &pacer_domain::WriterId, nth: u64, at: i64, session: &str) -> Fact {
    Fact::from(Request {
        provider: provider(),
        writer: writer.clone(),
        other_writers: vec![],
        source: SourceId::new(TRANSCRIPT),
        reader: 1,
        at: UtcMs(at),
        id: RequestId::new(format!("r{nth}"), Some(format!("m{nth}"))),
        session: Some(SessionId::new(session)),
        other_sessions: vec![],
        turn: None,
        model: Some(ModelId::new(OPUS)),
        folder: Some(format!("/work/acme/app{}", nth % 7)),
        other_folders: vec![],
        login: None,
        client: None,
        finished: true,
        tokens: Tokens {
            input: Some(5),
            output: Some(900),
            cache_read: Some(120_000),
            cache_write_5m: Some(2000),
            cache_write_1h: Some(0),
            ..Tokens::default()
        },
        speed: None,
        region: None,
        cost: None,
        extras: Extras::default(),
    })
}

fn link(writer: &pacer_domain::WriterId, at: i64, nth: usize, session: Option<&str>) -> Fact {
    Fact::from(AccountLink {
        provider: provider(),
        writer: writer.clone(),
        at: UtcMs(at),
        account: Some(account(nth)),
        session: session.map(SessionId::new),
        login: None,
        evidence: Evidence::Response,
        plan: None,
        name: None,
        extras: Extras::default(),
    })
}

/// Each account works four hours a day in sessions of an hour, a request a minute, and
/// every limit is read every minute all day.
fn store(home: &Home) -> SqliteStore {
    let store = SqliteStore::open(&home.data()).unwrap();
    let rules = Rules::new(&PriceFile::read(&testdata("prices/list.json")).unwrap());
    let writer = store.id().clone();
    let begin = NOW - DAYS * DAY;
    let mut requests = 0;
    let mut readings = 0;
    for day in 0..DAYS {
        let mut facts = vec![];
        let midnight = begin + day * DAY;
        if day == 0 {
            facts.push(link(&writer, begin, 0, None));
        }
        for nth in 0..ACCOUNTS.len() {
            for minute in 0..24 * 60 {
                let at = midnight + minute * MINUTE;
                for window in WINDOWS {
                    facts.push(reading(&writer, nth, at, window).into());
                    readings += 1;
                }
            }
            for hour in 0..4 {
                let from = midnight + (9 + 4 * i64::try_from(nth).unwrap() + hour) * HOUR;
                let session = format!("s-{day}-{nth}-{hour}");
                facts.push(link(&writer, from, nth, Some(&session)));
                for minute in 0..60 {
                    facts.push(request(&writer, requests, from + minute * MINUTE, &session));
                    requests += 1;
                }
            }
        }
        // And the last hour, with all three at work.
        if day == DAYS - 1 {
            for nth in 0..ACCOUNTS.len() {
                let session = format!("s-now-{nth}");
                facts.push(link(&writer, NOW - HOUR, nth, Some(&session)));
                for minute in 0..60 {
                    let at = NOW - HOUR + minute * MINUTE;
                    facts.push(request(&writer, requests, at, &session));
                    requests += 1;
                }
            }
        }
        let mut ledger = store.writer(WriterRole::Command).unwrap();
        ledger
            .apply(
                Batch {
                    facts,
                    ..Batch::default()
                },
                &rules,
            )
            .unwrap();
    }
    eprintln!("{readings} readings, {requests} requests");
    store
}

fn ms(since: Instant) -> f64 {
    since.elapsed().as_secs_f64() * 1000.0
}

#[test]
#[ignore = "writes a store of 610 thousand readings first"]
fn what_the_app_asks_every_few_seconds_is_answered_at_once() {
    let home = Home::new();
    let began = Instant::now();
    let store = store(&home);
    eprintln!("written in {:.0} s", began.elapsed().as_secs_f64());
    let names = names();
    let keep = Keep::default();
    let online = LimitsOnline::default();
    let utc = Zone::utc();
    let ask = |now: i64| Answers {
        store: &store,
        names: &names,
        keep: &keep,
        lag: None,
        online: &online,
        said_again: &[],
        version: "0",
        switcher: &Switcher::default,
        logins: None,
        zone: &utc,
        now: UtcMs(now),
    };
    let mut times = vec![];
    let mut now = NOW;
    for nth in 0..12 {
        // Every other question comes after a new reading, as while somebody works.
        if nth % 2 == 1 {
            let from = store.revision().unwrap();
            let fresh = reading(store.id(), 0, now, 0);
            let ends = fresh.resets;
            let rules = Rules::new(&PriceFile::read(&testdata("prices/list.json")).unwrap());
            let mut ledger = store.writer(WriterRole::Command).unwrap();
            let batch = Batch {
                facts: vec![fresh.into()],
                ..Batch::default()
            };
            ledger.apply(batch, &rules).unwrap();
            drop(ledger);
            let news = News {
                from,
                to: store.revision().unwrap(),
                topics: BTreeSet::from([Topic::Limits]),
                oldest: None,
                ends,
                read: Some(UtcMs(now)),
                looked: 0,
            };
            let midnight = NOW - NOW.rem_euclid(DAY);
            let midnights = Midnights {
                today: UtcMs(midnight),
                yesterday: UtcMs(midnight - DAY),
            };
            keep.hear(&news, midnights);
        }
        let at = Instant::now();
        let accounts = ask(now).accounts().unwrap();
        let took = ms(at);
        assert_eq!(accounts.accounts.len(), 3);
        let at = Instant::now();
        ask(now).all_limits().unwrap();
        times.push((took, ms(at)));
        now += 5000;
    }
    for (nth, (accounts, limits)) in times.iter().enumerate() {
        let after = if nth % 2 == 1 { "after a reading" } else { "" };
        eprintln!("/v1/accounts {accounts:7.1} ms   /v1/limits {limits:7.1} ms   {after}");
    }
    // Where it goes.
    let at = Instant::now();
    pacer_engine::limits::limits_now(&store, UtcMs(now)).unwrap();
    eprintln!("limits_now {:.1} ms", ms(at));
    let at = Instant::now();
    pacer_engine::KnownAccounts::read(&store, UtcMs(now)).unwrap();
    eprintln!("KnownAccounts::read {:.1} ms", ms(at));
    let at = Instant::now();
    pacer_engine::sessions_now(&store, UtcMs(now - HOUR), 10_000).unwrap();
    eprintln!("sessions_now {:.1} ms", ms(at));
}
