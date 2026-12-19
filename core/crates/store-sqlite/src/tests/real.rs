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
    Batch, Checkpoint, Cursor, Deriver, Dim, Filter, Grain, Ledger, Rederive, SessionQuery, Store,
    UsageQuery, UsageRow, Views, WriterRole,
};

use crate::SqliteStore;
use crate::testing::Folder;

const BATCH: usize = 2_000;
const RULES: FlatRules = FlatRules {
    nano_per_token: 3,
    nano_per_token_b: 3,
    by_remote: true,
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
            source: SourceId::new(if source { "statusline" } else { "api" }),
            account: (!source)
                .then(|| AccountId::in_realm("anthropic", &format!("acme-{}", n % 4))),
            session: source.then(|| SessionId::new(format!("session-{}", n / 1_000))),
            login: None,
            window: WindowId::new(if n % 3 == 0 { "week" } else { "day" }),
            label: None,
            kind: WindowKind::Fixed,
            length_ms: Some(86_400_000),
            scope: LimitScope::Account,
            scope_of: None,
            amount: Amount::share((n % 101) as f64 / 100.0),
            step: Some(0.01),
            low_by: Some(0.01),
            starts: None,
            resets: Some(UtcMs(now - n * 41_000 / 86_400_000 * 86_400_000 + n % 900)),
            at_end: vec![],
            refusing: None,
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
    };
    store.usage(&query).unwrap().value
}

#[test]
#[ignore = "needs a file of real records"]
fn real_history() {
    let Some(records) = std::env::var_os("PACER_STORE_RECORDS") else {
        panic!("PACER_STORE_RECORDS must name a file of records");
    };
    let folder = Folder::new();
    let store = SqliteStore::open(folder.path()).unwrap();
    println!("resident at the start: {:.1} MB", resident_mb());

    let mut ledger = store.writer(WriterRole::Daemon).unwrap();
    let (mut took, mut worked, mut worst) = (0.0, 0.0, Duration::ZERO);
    let (mut facts, mut last) = (0, None::<Request>);
    let mut lines = BufReader::new(File::open(records).unwrap()).lines();
    loop {
        // Some at a time, so that reading them is not measured.
        let mut read = lines
            .by_ref()
            .filter_map(|line| match read_record(&line.unwrap()) {
                Ok(Record::Fact(fact)) => Some(fact),
                _ => None,
            });
        let some: Vec<Batch> = (0..25)
            .map(|_| batch(read.by_ref().take(BATCH)))
            .take_while(|batch| !batch.facts.is_empty())
            .collect();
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
        let today = last.at.slot().0;
        let day = SlotSpan {
            from: Slot(today - 95),
            to: Slot(today + 1),
        };
        ask(&store, Some(day), Grain::Whole, vec![Dim::Model]).len()
    });
    questions(&store, last.at);

    let mut ledger = store.writer(WriterRole::Daemon).unwrap();
    let fresh = |n: usize, size: usize| Batch {
        facts: (0..size)
            .map(|i| {
                let mut request = last.clone();
                request.at = UtcMs(last.at.0 + (n * 1_000 + i) as i64);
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
    };
    ledger.apply(fresh(0, 2), &RULES).unwrap();
    timed("a live batch of 1", 500, |n| {
        ledger.apply(fresh(n, 1), &RULES).unwrap()
    });
    timed("a live batch of 10", 500, |n| {
        ledger.apply(fresh(n, 10), &RULES).unwrap()
    });
    timed("the same again", 100, |n| {
        ledger.apply(fresh(n, 10), &RULES).unwrap()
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
        account: AccountId::in_realm("anthropic", "acme"),
        session: busiest.by[0].clone().map(SessionId::new),
        login: None,
        evidence: Evidence::Response,
        extras: Extras::default(),
    });
    once("its account is learned", || {
        ledger.apply(batch([link].into_iter()), &RULES).unwrap()
    });
    let dearer = FlatRules {
        nano_per_token: 5,
        ..RULES
    };
    let (steps, worst) = once("new prices", || finish(&mut *ledger, &dearer, 5_000));
    println!("    in {steps} steps, at most {:.0} ms", ms(worst));
    let moved = FlatRules {
        by_remote: false,
        ..dearer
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
