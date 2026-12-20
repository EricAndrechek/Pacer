//! Times and sizes with a real history. They say nothing on made-up data: what makes
//! the store small is how much real requests have in common.
//!
//! ```sh
//! PACER_STORE_RECORDS=<a file of records, one a line> \
//!     cargo test --release -p pacer-store-sqlite real -- --ignored --nocapture
//! ```
//!
//! Records as `pacer_domain::write_record` writes them, in the order they were read.
//! Prints numbers only.

#![allow(clippy::disallowed_methods)] // it measures time, and asks `ps` for memory

use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::time::{Duration, Instant};

use pacer_domain::{
    AccountId, AccountLink, Amount, Evidence, Extras, Fact, LimitReading, LimitScope, ProviderId,
    Record, Request, RequestId, SessionId, Slot, SlotSpan, SourceId, Usage, UtcMs, WindowId,
    WindowKind, read_record,
};
use pacer_ports::testing::FlatRules;
use pacer_ports::{
    Batch, Bucket, Checkpoint, Cursor, Deriver, Dim, Filter, Grain, Ledger, Rederive, SessionQuery,
    Store, UsageQuery, UsageRow, Views, WriterRole,
};

use super::processes::Process;
use crate::SqliteStore;
use crate::testing::Folder;

const BATCH: usize = 2_000;
const RULES: FlatRules = FlatRules {
    nano_per_token: 3,
    nano_per_token_b: 3,
    by_remote: true,
};
const DEARER: FlatRules = FlatRules {
    nano_per_token: 5,
    ..RULES
};

fn ms(time: Duration) -> f64 {
    time.as_secs_f64() * 1e3
}

/// Runs it some times and prints the fastest, which says most on a busy machine, the
/// middle one and the slowest.
fn timed<T>(what: &str, times: usize, mut work: impl FnMut(usize) -> T) -> T {
    let (mut took, mut last) = (Vec::new(), None);
    for n in 0..times {
        let start = Instant::now();
        last = Some(work(n));
        took.push(ms(start.elapsed()));
    }
    took.sort_by(f64::total_cmp);
    let (first, middle, end) = (took[0], took[times / 2], took[times - 1]);
    println!("{what}: {first:.2} ms, middle {middle:.2}, at most {end:.2}");
    last.unwrap()
}

/// What `ps` says about this process.
fn ps(of: &str) -> String {
    let id = std::process::id().to_string();
    let ps = std::process::Command::new("ps")
        .args(["-o", of, "-p", &id])
        .output()
        .unwrap();
    String::from_utf8(ps.stdout).unwrap().trim().to_owned()
}

fn resident_mb() -> f64 {
    ps("rss=").parse::<f64>().unwrap() / 1024.0
}

/// Seconds of work, which other programs on the machine do not change much.
fn cpu() -> f64 {
    let time = ps("time=");
    let parts = time.split(':').map(|part| part.parse::<f64>().unwrap());
    parts.fold(0.0, |sum, part| sum * 60.0 + part)
}

/// Runs it once and prints how long it took and how much of that was work.
fn once<T>(what: &str, work: impl FnOnce() -> T) -> T {
    let (start, before) = (Instant::now(), cpu());
    let done = work();
    let (took, worked) = (start.elapsed().as_secs_f64(), cpu() - before);
    println!(
        "{what}: {took:.2} s, {worked:.2} s of work, resident {:.0} MB",
        resident_mb()
    );
    done
}

fn size_mb(folder: &Path) -> f64 {
    let files = std::fs::read_dir(folder).unwrap();
    files
        .map(|file| file.unwrap().metadata().unwrap().len())
        .sum::<u64>() as f64
        / 1e6
}

fn batch(facts: impl Iterator<Item = Fact>) -> Batch {
    Batch {
        facts: facts.collect(),
        ..Batch::default()
    }
}

/// The records as a source would hand them over.
fn batches() -> impl Iterator<Item = Batch> {
    let Some(records) = std::env::var_os("PACER_STORE_RECORDS") else {
        panic!("PACER_STORE_RECORDS must name a file of records");
    };
    let mut facts = BufReader::new(File::open(records).unwrap())
        .lines()
        .filter_map(|line| match read_record(&line.unwrap()) {
            Ok(Record::Fact(fact)) => Some(fact),
            _ => None,
        });
    std::iter::repeat_with(move || batch(facts.by_ref().take(BATCH)))
        .take_while(|batch| !batch.facts.is_empty())
}

/// A process of its own that holds the store for days, the first fill included.
pub fn fill_and_idle(store: &SqliteStore) {
    let at = |when: &str| println!("    a daemon {when}: {:.1} MB", resident_mb());
    at("that opened the store");
    let mut ledger = store.writer(WriterRole::Daemon).unwrap();
    let (mut most, mut last) = (0.0_f64, None);
    for (n, batch) in batches().enumerate() {
        last = batch.facts.last().cloned();
        ledger.apply(batch, &RULES).unwrap();
        if n % 20 == 0 {
            most = most.max(resident_mb());
        }
    }
    println!("    a daemon while it fills it: at most {most:.1} MB");
    let Some(Fact::Request(last)) = last else {
        return;
    };
    for n in 0..500 {
        ledger.apply(fresh(&last, n, 3), &RULES).unwrap();
    }
    at("after 500 live batches");
    finish(&mut *ledger, &DEARER, 5_000);
    at("after new prices");
    for n in 500..510 {
        ledger.apply(fresh(&last, n, 3), &DEARER).unwrap();
    }
    at("after 10 more live batches");
    questions_once(store, last.at);
    at("that was asked things");
}

/// A process of its own that holds a store that is there.
pub fn watch_and_idle(store: &SqliteStore) {
    let at = |when: &str| println!("    a daemon {when}: {:.1} MB", resident_mb());
    at("that opened the store");
    let page = store.records_after(Cursor::default(), 1_000).unwrap().0;
    let request = page.into_iter().find_map(|record| match record {
        Record::Fact(Fact::Request(request)) => Some(request),
        _ => None,
    });
    let like = request.unwrap();
    let mut ledger = store.writer(WriterRole::Daemon).unwrap();
    assert_eq!(ledger.rederive(&DEARER, 1_000), Ok(Rederive::Done));
    for n in 0..2_000 {
        ledger.apply(fresh(&like, n, 5), &DEARER).unwrap();
    }
    at("after 2,000 live batches");
    questions_once(store, like.at);
    at("that was asked things");
}

/// A process of its own that only asks, as a server would.
pub fn ask_and_idle(store: &SqliteStore) {
    let at = |when: &str| println!("    a reader {when}: {:.1} MB", resident_mb());
    at("that opened the store");
    let busy = ask(store, None, Grain::Slot, vec![]);
    let Some(Bucket::Slot(now)) = busy.last().map(|row| row.bucket) else {
        return;
    };
    questions_once(store, now.start());
    at("that was asked things");
}

fn questions_once(store: &SqliteStore, now: UtcMs) {
    let month = Some(SlotSpan {
        from: Slot(now.slot().0 - 30 * 96),
        to: Slot(now.slot().0 + 1),
    });
    for dim in [Dim::Model, Dim::Project, Dim::Session] {
        ask(store, month, Grain::Day, vec![dim]);
    }
    store.latest_limits(None, UtcMs(i64::MAX)).unwrap();
}

/// What a source hands over while an agent works: some new requests and how far it
/// has read.
fn fresh(like: &Request, n: usize, size: usize) -> Batch {
    Batch {
        facts: (0..size)
            .map(|i| {
                let mut request = like.clone();
                request.at = UtcMs(like.at.0 + (n * 1_000 + i) as i64);
                request.id = RequestId::new(format!("req_fresh_{size}_{n}_{i}"), None);
                request.into()
            })
            .collect(),
        checkpoints: vec![Checkpoint {
            source: SourceId::new("transcript"),
            item: format!("/home/acme/.claude/projects/-home-acme-work-0/session-{size:036}.jsonl"),
            state: Some(vec![n as u8; 400]),
        }],
        ..Batch::default()
    }
}

/// What the live store has beside its requests: readings every few minutes, from two
/// sources, some naming a session and no account, and a place for each transcript.
fn beside_requests(now: i64) -> Vec<Batch> {
    let reading = |n: i64| {
        let (provider, source) = (ProviderId::new("claude-code"), n % 2 == 0);
        Fact::from(LimitReading {
            provider,
            writer: pacer_domain::WriterId::new("w1"),
            other_writers: vec![],
            at: UtcMs(now - n * 41_000),
            undated: false,
            source: SourceId::new(if source { "statusline" } else { "api" }),
            account: (!source)
                .then(|| AccountId::in_realm("anthropic", &format!("acme-{}", n % 4))),
            linked: false,
            session: source.then(|| SessionId::new(format!("session-{}", n / 1_000))),
            unheard: false,
            login: None,
            window: WindowId::new(if n % 3 == 0 { "week" } else { "day" }),
            label: None,
            kind: WindowKind::Fixed,
            length_ms: Some(86_400_000),
            scope: LimitScope::Account,
            scope_of: None,
            scope_is_number: false,
            amount: Amount::share((n % 101) as f64 / 100.0),
            step: Some(0.01),
            low_by: Some(0.01),
            starts: None,
            resets: Some(UtcMs(now - n * 41_000 / 86_400_000 * 86_400_000 + n % 900)),
            at_end: vec![],
            refusing: None,
            binding: None,
            severity: None,
            extras: Extras::default(),
        })
    };
    let readings: Vec<Fact> = (0..290_000).map(reading).collect();
    let mut batches: Vec<_> = readings
        .chunks(BATCH)
        .map(|facts| Batch {
            facts: facts.to_vec(),
            ..Batch::default()
        })
        .collect();
    let checkpoints = (0..13_200).map(|n| Checkpoint {
        source: SourceId::new("transcript"),
        item: format!(
            "/home/acme/.claude/projects/-home-acme-work-{}/session-{n:036}.jsonl",
            n % 90
        ),
        state: Some(vec![n as u8; 400]),
    });
    batches.push(Batch {
        checkpoints: checkpoints.collect(),
        ..Batch::default()
    });
    batches
}

fn finish(ledger: &mut dyn Ledger, rules: &dyn Deriver, requests: usize) -> (usize, Duration) {
    let (mut steps, mut worst) = (0, Duration::ZERO);
    loop {
        let start = Instant::now();
        let done = ledger.rederive(rules, requests).unwrap() == Rederive::Done;
        (steps, worst) = (steps + 1, worst.max(start.elapsed()));
        if done {
            return (steps, worst);
        }
    }
}

fn by_everything(store: &SqliteStore) -> Vec<UsageRow> {
    let by = vec![
        Dim::Provider,
        Dim::Account,
        Dim::Project,
        Dim::Model,
        Dim::Session,
    ];
    ask(store, None, Grain::Slot, by)
}

fn ask(store: &SqliteStore, span: Option<SlotSpan>, grain: Grain, by: Vec<Dim>) -> Vec<UsageRow> {
    let zone = pacer_domain::Zone::fixed(-300);
    let query = UsageQuery {
        filter: Filter::default(),
        span,
        grain,
        zone,
        by,
        ..UsageQuery::default()
    };
    store.usage(&query).unwrap().value
}

#[test]
#[ignore = "needs a file of real records"]
fn real_history() {
    let folder = Folder::new();
    let store = SqliteStore::open(folder.path()).unwrap();
    let mut ledger = store.writer(WriterRole::Daemon).unwrap();
    let (mut took, mut worked, mut worst) = (0.0, 0.0, Duration::ZERO);
    let (mut facts, mut last) = (0, None::<Request>);
    let mut batches = batches();
    loop {
        // Some at a time, so that reading them is not measured.
        let some: Vec<Batch> = batches.by_ref().take(25).collect();
        if some.is_empty() {
            break;
        }
        for fact in some.iter().flat_map(|batch| &batch.facts) {
            facts += 1;
            if let Fact::Request(request) = fact
                && last.as_ref().is_none_or(|last| last.at < request.at)
            {
                last = Some(request.clone());
            }
        }
        let (start, before) = (Instant::now(), cpu());
        for batch in some {
            let start = Instant::now();
            ledger.apply(batch, &RULES).unwrap();
            worst = worst.max(start.elapsed());
        }
        took += start.elapsed().as_secs_f64();
        worked += cpu() - before;
    }
    println!(
        "load: {facts} facts in {took:.2} s, {worked:.2} s of work, one batch at most {:.0} ms",
        ms(worst)
    );
    println!("size with requests: {:.1} MB", size_mb(folder.path()));
    let last = last.unwrap();
    let beside = beside_requests(last.at.0);
    once("290,000 readings and 13,200 checkpoints", || {
        beside
            .into_iter()
            .for_each(|batch| drop(ledger.apply(batch, &RULES).unwrap()));
    });
    println!("size while open: {:.1} MB", size_mb(folder.path()));
    drop(ledger);
    drop(store);
    println!("size: {:.1} MB", size_mb(folder.path()));

    let store = SqliteStore::open(folder.path()).unwrap();
    timed("open and ask for a day", 50, |_| {
        let store = SqliteStore::open(folder.path()).unwrap();
        ask(&store, day(last.at), Grain::Whole, vec![Dim::Model]).len()
    });
    questions(&store, last.at);
    let empty = Folder::new();
    for (role, folder) in [
        ("ask and idle", &folder),
        ("fill and idle", &empty),
        ("watch and idle", &empty),
    ] {
        let done = Process::command(role, folder.path()).status().unwrap();
        assert!(done.success());
    }
    timed("a command with one new request", 50, |n| {
        let store = SqliteStore::open(folder.path()).unwrap();
        let mut ledger = store.writer(WriterRole::Command).unwrap();
        assert_eq!(ledger.rederive(&RULES, 1_000), Ok(Rederive::Done));
        ledger.apply(fresh(&last, n, 4), &RULES).unwrap();
    });

    let mut ledger = store.writer(WriterRole::Daemon).unwrap();
    ledger.apply(fresh(&last, 0, 2), &RULES).unwrap();
    drop(ledger);
    drop(store);
    timed("a command with nothing new", 50, |_| {
        let store = SqliteStore::open(folder.path()).unwrap();
        let mut ledger = store.writer(WriterRole::Command).unwrap();
        ledger.rederive(&RULES, 1_000).unwrap()
    });
    timed("open and ask, with a log left", 50, |_| {
        let store = SqliteStore::open(folder.path()).unwrap();
        ask(&store, day(last.at), Grain::Whole, vec![Dim::Model]).len()
    });
    println!("size with that log: {:.1} MB", size_mb(folder.path()));
    let store = SqliteStore::open(folder.path()).unwrap();
    let mut ledger = store.writer(WriterRole::Daemon).unwrap();
    timed("a live batch of 1", 500, |n| {
        ledger.apply(fresh(&last, n, 1), &RULES).unwrap()
    });
    timed("a live batch of 1 that nothing else has", 50, |n| {
        let only = Batch {
            only_copy: true,
            ..fresh(&last, 1_000 + n, 1)
        };
        ledger.apply(only, &RULES).unwrap()
    });
    timed("a live batch of 10", 500, |n| {
        ledger.apply(fresh(&last, n, 10), &RULES).unwrap()
    });
    timed("the same again", 100, |n| {
        ledger.apply(fresh(&last, n, 10), &RULES).unwrap()
    });
    timed("checkpoints of one file", 100, |_| {
        let path = "/home/acme/.claude/projects/-home-acme-work-0/session-1.jsonl".into();
        ledger
            .checkpoints(&SourceId::new("transcript"), Some(&[path]))
            .unwrap()
    });
    timed("every checkpoint", 5, |_| {
        ledger
            .checkpoints(&SourceId::new("transcript"), None)
            .unwrap()
            .len()
    });

    let busiest = ask(&store, None, Grain::Whole, vec![Dim::Session]);
    let busiest = busiest.iter().max_by_key(|row| row.usage.requests).unwrap();
    println!(
        "the busiest session has {} requests",
        busiest.usage.requests
    );
    let link = Fact::from(AccountLink {
        provider: last.provider.clone(),
        writer: last.writer.clone(),
        at: last.at,
        account: Some(AccountId::in_realm("anthropic", "acme")),
        session: busiest.by[0].clone().map(SessionId::new),
        login: None,
        evidence: Evidence::Response,
        plan: None,
        name: None,
        extras: Extras::default(),
    });
    once("its account is learned", || {
        ledger.apply(batch([link].into_iter()), &RULES).unwrap()
    });
    let (steps, worst) = once("new prices", || finish(&mut *ledger, &DEARER, 5_000));
    println!("    in {steps} steps, at most {:.0} ms", ms(worst));
    let moved = FlatRules {
        by_remote: false,
        ..DEARER
    };
    once("new project rules", || finish(&mut *ledger, &moved, 5_000));
    let kept = by_everything(&store);
    drop(ledger);

    // The sums that were changed by the difference are those of a count from scratch.
    let db = crate::file::write(&crate::file::path(folder.path())).unwrap();
    db.execute("UPDATE meta SET counting = 0", []).unwrap();
    drop(db);
    let mut ledger = store.writer(WriterRole::Daemon).unwrap();
    once("everything counted again", || {
        finish(&mut *ledger, &moved, 5_000)
    });
    assert!(kept == by_everything(&store), "the sums drifted");
    drop(ledger);

    let exported = once("every record read back", || {
        let (mut cursor, mut exported) = (Cursor::default(), 0);
        loop {
            let (page, next) = store.records_after(cursor, BATCH).unwrap();
            if page.is_empty() {
                return exported;
            }
            (cursor, exported) = (next, exported + page.len());
        }
    });
    println!("    {exported} of them");
    once("quick_check", || store.check().unwrap());
}

fn day(now: UtcMs) -> Option<SlotSpan> {
    let Slot(now) = now.slot();
    Some(SlotSpan {
        from: Slot(now - 95),
        to: Slot(now + 1),
    })
}

fn questions(store: &SqliteStore, now: UtcMs) {
    let now = now.slot().0;
    let days = |days: i64| {
        Some(SlotSpan {
            from: Slot(now - days * 96 + 1),
            to: Slot(now + 1),
        })
    };
    for (what, span, grain) in [
        ("a day", days(1), Grain::Whole),
        ("30 days", days(30), Grain::Day),
        ("all of it", None, Grain::Month),
    ] {
        for dim in [Dim::Model, Dim::Project] {
            let rows = timed(&format!("{what} by {dim:?}"), 20, |_| {
                ask(store, span, grain, vec![dim])
            });
            let all = rows.iter().fold(Usage::default(), |mut all, row| {
                all.add(&row.usage);
                all
            });
            println!("    {} rows of {} requests", rows.len(), all.requests);
        }
    }
    let page = |span| SessionQuery {
        filter: Filter::default(),
        span,
        limit: 50,
        after: None,
    };
    timed("50 sessions of all", 20, |_| {
        store.sessions(&page(None)).unwrap().value.len()
    });
    timed("50 sessions of 30 days", 20, |_| {
        store.sessions(&page(days(30))).unwrap().value.len()
    });
    let latest = timed("latest limits", 20, |_| {
        store.latest_limits(None, UtcMs(i64::MAX)).unwrap()
    });
    println!("    {} series", latest.value.len());
    let limit = latest.value.last().unwrap().limit();
    let since = UtcMs(Slot(now - 7 * 96).start().0);
    let history = timed("a limit's 7 days", 20, |_| {
        store.limit_history(&limit, since).unwrap()
    });
    println!("    {} readings", history.value.len());
    timed("folders", 20, |_| store.folders().unwrap().value.len());
}
