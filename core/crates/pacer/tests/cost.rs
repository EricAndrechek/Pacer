//! What Pacer costs, counted: the steps SQLite takes, the tables it reads whole, the pages it
//! writes, the bytes read from transcripts, the threads alive. Never a time: those change with
//! the load of the machine, and CI's runners have no counters of the processor. Every budget, and
//! how to change one on purpose, is in `core/docs/cost.md`.
//!
//! Most of it runs on a store of a heavy user's shape, made once for all the tests here: 200,000
//! requests, 100,000 readings of limits and 6 accounts. The facts are made the way the sources
//! make them, from what Claude Code and the plugin write: each kind once from the real source,
//! then many times over with other ids, times and numbers.
//!
//! A budget is twice what was measured when it was set. One that fails today names the
//! workstream that will make it pass and today's number, and is ignored until then.

// Runs once in CI: these numbers do not depend on the network code, and the tests of this
// program run again without it.
#![cfg(feature = "online")]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::disallowed_methods,
    clippy::panic
)]

mod common;

#[cfg(target_os = "linux")]
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[cfg(target_os = "linux")]
use common::wait_for;
use common::{Daemon, Home, small_program};
use pacer_domain::{
    AccountId, Fact, LimitReading, ModelId, Request, RequestId, SessionId, UtcMs, WindowKind,
    WriterId,
};
use pacer_engine::limits::{Asked, Owners};
use pacer_engine::{Rules, price_list};
use pacer_platform_native::SystemClock;
use pacer_platform_native::memory::counted::{self, Counted};
use pacer_ports::{Batch, Store, UsageSource, Views, WriterRole};
use pacer_source_claude::{Inbox, Places, Transcripts};
use pacer_store_sqlite::SqliteStore;
use pacer_store_sqlite::testing::cost::{
    COUNTS_TO, Counts, Meter, empty_log, log_frames, plan, scanned,
};

/// What each thread of this program asks of the allocator is counted, for the tests of what
/// reading allocates. The programs that these tests start have the system's own.
#[global_allocator]
static COUNTED: Counted = Counted;

// ---------------------------------------------------------------------------------------------
// A store of a heavy user's shape.

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

/// How much of everything a made store has.
#[derive(Debug, Clone, Copy)]
struct Shape {
    requests: usize,
    readings: usize,
    accounts: usize,
    sessions: usize,
    folders: usize,
    days: i64,
}

/// A heavy user's history, a tenth of the largest one these costs were measured on: some hundred
/// requests to a session, sessions in 60 folders, mostly one model, 6 accounts, and a reading of
/// every limit of every account each half hour, each with the link that says whose the session
/// was.
const HEAVY: Shape = Shape {
    requests: 200_000,
    readings: 100_000,
    accounts: 6,
    sessions: 1_000,
    folders: 60,
    days: 120,
};

/// A tenth of it, to see what grows with the history.
const TENTH: Shape = Shape {
    requests: 20_000,
    readings: 10_000,
    accounts: 6,
    sessions: 100,
    folders: 60,
    days: 120,
};

const MODELS: [(&str, u64); 4] = [
    ("claude-opus-5-5", 55),
    ("claude-sonnet-5-5", 25),
    ("claude-haiku-5-5", 15),
    ("claude-fable-5-2", 5),
];

/// The same numbers on every run: SplitMix64.
struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// From 0 to `to`, without it.
    fn below(&mut self, to: u64) -> u64 {
        self.next() % to.max(1)
    }

    /// 0 to 1.
    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1_u64 << 53) as f64
    }

    /// Of this mean: mostly small, and now and then large.
    fn exponential(&mut self, mean: f64) -> u64 {
        (-mean * (1.0 - self.unit()).ln()) as u64
    }

    fn id(&mut self) -> String {
        let (a, b) = (self.next(), self.next());
        format!(
            "{:08x}-{:04x}-4{:03x}-8{:03x}-{:012x}",
            a >> 32,
            (a >> 16) & 0xffff,
            a & 0xfff,
            b >> 52,
            b & 0xffff_ffff_ffff
        )
    }
}

/// The accounts of the plugin's messages, as it names them.
fn account(n: usize) -> String {
    format!("a0c0e000-0000-4000-8000-{n:012x}")
}

fn folder(n: usize) -> String {
    let company = ["acme", "globex", "initech"][n % 3];
    format!("/home/dev/work/{company}-{}", n / 3)
}

/// What the plugin writes to the inbox after an answer: the headers of limits as they came.
fn plugin_message(account: &str, at: i64, session: &str, model: &str) -> String {
    let (seconds, five, week) = (at / 1000, 5 * 3600, 7 * 86_400);
    let message = serde_json::json!({
        "v": 1, "at": at, "session": session, "client": "2.1.353", "account": account,
        "model": model, "status": 200,
        "limits": {
            "unified-5h-reset": ((seconds / five + 1) * five).to_string(),
            "unified-5h-status": "allowed",
            "unified-5h-utilization": "0.25",
            "unified-7d-reset": ((seconds / week + 1) * week).to_string(),
            "unified-7d-status": "allowed",
            "unified-7d-utilization": "0.40",
            "unified-7d_oi-reset": ((seconds / week + 1) * week).to_string(),
            "unified-7d_oi-status": "allowed",
            "unified-7d_oi-utilization": "0.16",
            "unified-overage-disabled-reason": "org_level_disabled",
            "unified-overage-status": "rejected",
            "unified-reset": ((seconds / five + 1) * five).to_string(),
            "unified-status": "allowed",
        },
    });
    message.to_string()
}

/// An answer of Claude Code's as its transcript has it, with a `message.content` of `text`.
#[allow(clippy::too_many_arguments)]
fn assistant_line(
    at: i64,
    message: &str,
    request: &str,
    session: &str,
    cwd: &str,
    model: &str,
    tokens: [u64; 5],
    finished: bool,
    content: &str,
) -> String {
    let [input, output, read, m5, h1] = tokens;
    let stop = if finished { "\"end_turn\"" } else { "null" };
    format!(
        r#"{{"parentUuid":null,"isSidechain":false,"userType":"external","entrypoint":"cli","cwd":"{cwd}","sessionId":"{session}","version":"2.1.353","gitBranch":"main","message":{{"id":"{message}","type":"message","role":"assistant","model":"{model}","content":{content},"stop_reason":{stop},"stop_sequence":null,"usage":{{"input_tokens":{input},"cache_creation_input_tokens":{},"cache_read_input_tokens":{read},"cache_creation":{{"ephemeral_5m_input_tokens":{m5},"ephemeral_1h_input_tokens":{h1}}},"output_tokens":{output},"service_tier":"standard"}}}},"requestId":"{request}","type":"assistant","uuid":"{message}-u","timestamp":"{}"}}"#,
        m5 + h1,
        moment(at)
    )
}

/// `2026-12-24T01:02:03.456Z`.
fn moment(ms: i64) -> String {
    let (days, ms_of_day) = (ms.div_euclid(DAY), ms.rem_euclid(DAY));
    // Howard Hinnant's days_from_civil, backwards.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        ms_of_day / HOUR,
        ms_of_day / MINUTE % 60,
        ms_of_day / 1000 % 60,
        ms_of_day % 1000
    )
}

fn facts_of(source: &dyn UsageSource) -> Vec<Fact> {
    let mut facts = vec![];
    let pass = source.catch_up(None, &[], &mut |batch: Batch| {
        facts.extend(batch.facts);
        Ok(())
    });
    pass.unwrap();
    facts
}

/// What the sources make of one request of each model and of one message of the plugin: the
/// facts that a made store has many copies of.
struct Kinds {
    /// A request of each model, as [`MODELS`] has them.
    requests: Vec<Request>,
    /// That a session began.
    session: Fact,
    /// The link and the readings of one message of the plugin.
    message: Vec<Fact>,
}

impl Kinds {
    fn read() -> Self {
        let home = Home::new();
        let lines: Vec<String> = MODELS
            .iter()
            .enumerate()
            .map(|(n, (model, _))| {
                let content = r#"[{"type":"text","text":"Done."}]"#;
                let at = 1_766_534_400_000 + i64::try_from(n).unwrap() * 1000;
                let (message, request) = (format!("msg_{n}"), format!("req_{n}"));
                let tokens = [3, 700, 90_000, 2_000, 0];
                assistant_line(
                    at, &message, &request, "s1", "/work", model, tokens, true, content,
                )
            })
            .collect();
        home.transcript("-work/s1.jsonl", &lines);
        let places = Places {
            home: home.path(""),
            config_dir: None,
            xdg_config_home: None,
            apps: None,
            desktops: vec![],
        };
        let writer = WriterId::new("w");
        let facts = facts_of(&Transcripts::new(places, writer.clone()));
        let requests: Vec<Request> = MODELS
            .iter()
            .map(|(model, _)| {
                let found = facts.iter().find_map(|fact| match fact {
                    Fact::Request(request)
                        if request.model.as_ref().unwrap().as_str() == *model =>
                    {
                        Some(request.clone())
                    }
                    _ => None,
                });
                found.unwrap()
            })
            .collect();
        let session = facts.iter().find(|fact| matches!(fact, Fact::Session(_)));
        let inbox = home.path("inbox");
        fs::create_dir_all(&inbox).unwrap();
        let at = 1_766_534_400_000;
        let message = plugin_message(&account(0), at, "s1", MODELS[0].0);
        fs::write(inbox.join("plugin-1.json"), message).unwrap();
        let message = facts_of(&Inbox::new(inbox, writer, Arc::new(SystemClock)));
        assert!(message.iter().any(|fact| matches!(fact, Fact::Account(_))));
        assert!(message.iter().any(|fact| matches!(fact, Fact::Limit(_))));
        Self {
            requests,
            session: session.unwrap().clone(),
            message,
        }
    }
}

/// A store that was made, and what is in it.
struct Made {
    /// Its folder, which only [`fresh`] copies from.
    folder: PathBuf,
    /// The newest fact in it. A made store ends a minute before it was made.
    end: i64,
    sessions: Vec<Planned>,
    /// What the store did to take it all in.
    fill: Counts,
}

/// Facts go to the store in batches of about this many, as a source sends them.
const BATCH: usize = 5_000;

impl Made {
    fn make(shape: Shape, place: PathBuf) -> Self {
        let kinds = Kinds::read();
        let fill = Meter::on(&place);
        let store = SqliteStore::open(&place).unwrap();
        let writer = store.id().clone();
        let rules = rules();
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let end = i64::try_from(now.as_millis()).unwrap() / MINUTE * MINUTE - MINUTE;
        let start = end - shape.days * DAY;
        let mut dice = Dice(1);
        let mut ledger = store.writer(WriterRole::Command).unwrap();
        let mut put = |facts: Vec<Fact>| {
            for facts in facts.chunks(BATCH) {
                let batch = Batch {
                    facts: facts.to_vec(),
                    ..Batch::default()
                };
                ledger.apply(batch, &rules).unwrap();
            }
        };

        // The sessions: some long and some short, each of one model in one folder and paid by
        // one account.
        let weights: Vec<f64> = (0..shape.sessions).map(|_| dice.unit() + 0.05).collect();
        let all: f64 = weights.iter().sum();
        let mut sessions = vec![];
        let mut made = 0;
        for (n, weight) in weights.iter().enumerate() {
            let mut pick = dice.below(100);
            let model = MODELS.iter().position(|(_, share)| {
                let is_it = pick < *share;
                pick = pick.saturating_sub(*share);
                is_it
            });
            let count = if n + 1 == shape.sessions {
                shape.requests - made
            } else {
                ((weight / all) * shape.requests as f64) as usize
            };
            made += count;
            let span = i64::try_from(count).unwrap() * 21_000;
            let room = (end - start - span).max(1).cast_unsigned();
            let first = start + i64::try_from(dice.below(room)).unwrap();
            sessions.push(Planned {
                id: dice.id(),
                account: n % shape.accounts,
                folder: folder(n % shape.folders),
                model: model.unwrap_or(0),
                count,
                first,
            });
        }

        // What the plugin says: after each answer whose account it was and how full its
        // limits are, of a session that was busy then. Each account in turn, so many times
        // that there are as many readings as asked for. A message has a link, and the links
        // go first: what the store keeps is the same in any order (its conformance tests hold
        // it to that), and this order is the quickest to take in.
        let readings_each = kinds
            .message
            .iter()
            .filter(|fact| matches!(fact, Fact::Limit(_)))
            .count();
        let messages = shape.readings / readings_each / shape.accounts;
        let apart = (end - start) / i64::try_from(messages).unwrap();
        let mut links = vec![];
        let mut readings = vec![];
        for step in 0..messages {
            for n in 0..shape.accounts {
                let at = start
                    + i64::try_from(step).unwrap() * apart
                    + i64::try_from(n).unwrap() * 37_000;
                // The one that began last of those that had.
                let theirs = sessions.iter().filter(|session| session.account == n);
                let began = theirs.clone().filter(|session| session.first <= at);
                let session = began.max_by_key(|session| session.first);
                let session = session.or_else(|| theirs.min_by_key(|session| session.first));
                let session = session.unwrap();
                let (session, id) = (
                    SessionId::new(&session.id),
                    AccountId::in_realm("anthropic", &account(n)),
                );
                for fact in &kinds.message {
                    match fact.clone() {
                        Fact::Account(mut link) => {
                            link.writer = writer.clone();
                            link.at = UtcMs(at);
                            link.account = Some(id.clone());
                            link.session = Some(session.clone());
                            links.push(Fact::Account(link));
                        }
                        Fact::Limit(mut reading) => {
                            shaped(&mut reading, n, at, end);
                            reading.writer = writer.clone();
                            reading.account = Some(id.clone());
                            reading.session = Some(session.clone());
                            readings.push(Fact::Limit(reading));
                        }
                        other => links.push(other),
                    }
                }
            }
        }
        put(links);

        // The requests, a session at a time, as a transcript is read.
        let mut facts = vec![];
        for session in &sessions {
            let mut at = session.first;
            if let Fact::Session(mut began) = kinds.session.clone() {
                began.writer = writer.clone();
                began.at = UtcMs(at);
                began.session = SessionId::new(&session.id);
                began.folder = Some(session.folder.clone());
                facts.push(Fact::Session(began));
            }
            for _ in 0..session.count {
                at += 2_000 + i64::try_from(dice.below(38_000)).unwrap();
                let mut request = kinds.requests[session.model].clone();
                request.writer = writer.clone();
                request.at = UtcMs(at);
                let (id, message) = (dice.next(), dice.next());
                request.id = RequestId::new(
                    format!("req_011C{id:020x}"),
                    Some(format!("msg_01{message:022x}")),
                );
                request.session = Some(SessionId::new(&session.id));
                request.folder = Some(session.folder.clone());
                let tokens = &mut request.tokens;
                tokens.input = Some(1 + dice.below(11));
                tokens.output = Some(1 + dice.exponential(700.0));
                tokens.cache_read = Some(dice.below(180_000));
                tokens.cache_write_5m = Some(if dice.below(10) < 6 {
                    dice.below(4_000)
                } else {
                    0
                });
                tokens.cache_write_1h = Some(if dice.below(10) < 3 {
                    dice.below(9_000)
                } else {
                    0
                });
                facts.push(Fact::Request(request));
            }
        }
        put(facts);
        put(readings);
        drop(ledger);
        let fill = fill.take();
        assert!(empty_log(&place).unwrap());
        Self {
            folder: place,
            end,
            sessions,
            fill,
        }
    }
}

/// A session of a made store.
struct Planned {
    id: String,
    account: usize,
    folder: String,
    model: usize,
    count: usize,
    first: i64,
}

/// How full a limit of account `n` is at `at`, and when it resets: it fills through each window
/// and starts again when the window does. The windows are laid out from `end`, where the
/// history ends and the clock stands, so that it is always 10% through each: windows on the
/// calendar (a week begins at the epoch's Thursday) hold more of the readings the later in
/// the day or the week a run is, and what an answer cost then changed with the hour
/// (`/v1/limits` 5,240 steps in the morning, 5,681 in the evening of 2026-12-24).
fn shaped(reading: &mut LimitReading, n: usize, at: i64, end: i64) {
    let length = reading.length_ms.unwrap();
    let origin = end - length / 10;
    let at_in = at - origin;
    let account = n as f64;
    let (cycle, through) = (
        at_in.div_euclid(length),
        at_in.rem_euclid(length) as f64 / length as f64,
    );
    let fraction = match (&reading.kind, reading.scope_of.is_some()) {
        (WindowKind::Rolling, _) => through * (0.6 + 0.08 * account),
        (_, false) => through * (0.7 + 0.05 * account),
        (_, true) => through * (0.7 + 0.05 * account) * 0.4,
    };
    reading.at = UtcMs(at);
    reading.amount.fraction = Some((fraction.min(1.0) * 100.0).round() / 100.0);
    reading.resets = Some(UtcMs(origin + (cycle + 1) * length));
}

/// What the program takes prices by, with no list of prices from a server: the same as the
/// daemon's, or it would work out every cost again when it opens the store.
fn rules() -> Rules {
    Rules::new(&price_list(None).0)
}

/// Made at most once in a run of these tests, in a folder of Cargo's for them. What another run
/// left there is removed, unless that run is still going.
fn made(shape: Shape) -> &'static Made {
    static HEAVY_MADE: OnceLock<Made> = OnceLock::new();
    static TENTH_MADE: OnceLock<Made> = OnceLock::new();
    let (made, name) = if shape.requests == HEAVY.requests {
        (&HEAVY_MADE, "heavy")
    } else {
        (&TENTH_MADE, "tenth")
    };
    made.get_or_init(|| {
        let ours =
            Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("cost-{}", std::process::id()));
        for left in fs::read_dir(env!("CARGO_TARGET_TMPDIR")).unwrap().flatten() {
            let name = left.file_name().to_string_lossy().into_owned();
            let pid = name
                .strip_prefix("cost-")
                .and_then(|pid| pid.parse::<u32>().ok());
            if pid.is_some_and(|pid| pid != std::process::id() && !is_running(pid)) {
                let _ = fs::remove_dir_all(left.path());
            }
        }
        let started = Instant::now();
        let made = Made::make(shape, ours.join(name));
        println!("made the {name} store in {:?}", started.elapsed());
        made
    })
}

fn is_running(pid: u32) -> bool {
    let asked = Command::new("kill").args(["-0", &pid.to_string()]).output();
    asked.is_ok_and(|asked| asked.status.success())
}

/// A copy of a made store in the home's data folder, with nothing else there.
fn fresh(shape: Shape, home: &Home) -> &'static Made {
    let made = made(shape);
    fs::create_dir_all(home.data()).unwrap();
    fs::copy(
        made.folder.join("store.sqlite"),
        home.data().join("store.sqlite"),
    )
    .unwrap();
    made
}

// ---------------------------------------------------------------------------------------------
// What is counted against a budget.

/// Prints every count, whatever happens, so that a run shows where each stands.
fn within(what: &str, counted: u64, budget: u64, why: impl FnOnce() -> String) {
    println!("cost: {what}: {counted} (budget {budget})");
    assert!(
        counted <= budget,
        "{what}: {counted}, over {budget}\n{}",
        why()
    );
}

/// One request more, a minute after the history ends, in a session that the store knows.
fn next_request(made: &Made, writer: &WriterId) -> Vec<Fact> {
    let Planned {
        id: session,
        folder,
        ..
    } = &made.sessions[3];
    let mut request = Kinds::read().requests[0].clone();
    request.writer = writer.clone();
    request.at = UtcMs(made.end + MINUTE);
    request.session = Some(SessionId::new(session));
    request.folder = Some(folder.clone());
    request.id = RequestId::new("req_011Cnext", Some("msg_01next".to_owned()));
    vec![Fact::Request(request)]
}

/// The first request of a session that the store does not know yet.
fn first_request(made: &Made, writer: &WriterId) -> Vec<Fact> {
    let mut facts = next_request(made, writer);
    if let Some(Fact::Request(request)) = facts.first_mut() {
        request.session = Some(SessionId::new("0b0e0000-0000-4000-8000-000000000001"));
    }
    facts
}

/// What one message of the plugin brings a minute after the history ends: the link of a session
/// and the readings.
fn next_message(made: &Made, writer: &WriterId) -> Vec<Fact> {
    message_of(made, writer, made.sessions[3].account)
}

/// A message of every account.
fn every_message(made: &Made, writer: &WriterId) -> Vec<Fact> {
    let accounts = HEAVY.accounts;
    (0..accounts)
        .flat_map(|n| message_of(made, writer, n))
        .collect()
}

/// The same of the account `n`, of the session of it that began last.
fn message_of(made: &Made, writer: &WriterId, n: usize) -> Vec<Fact> {
    let theirs = made.sessions.iter().filter(|session| session.account == n);
    let latest = theirs.max_by_key(|session| session.first).unwrap();
    let id = AccountId::in_realm("anthropic", &account(n));
    let (at, session) = (made.end + MINUTE, SessionId::new(&latest.id));
    let facts = Kinds::read().message.into_iter().map(|fact| match fact {
        Fact::Account(mut link) => {
            link.writer = writer.clone();
            link.at = UtcMs(at);
            link.account = Some(id.clone());
            link.session = Some(session.clone());
            Fact::Account(link)
        }
        Fact::Limit(mut reading) => {
            shaped(&mut reading, n, at, made.end);
            reading.writer = writer.clone();
            reading.account = Some(id.clone());
            reading.session = Some(session.clone());
            Fact::Limit(reading)
        }
        other => other,
    });
    facts.collect()
}

type Facts = fn(&Made, &WriterId) -> Vec<Fact>;

/// What the store does to take `facts` in, as the daemon does each time: it takes the right to
/// write, stores one batch and lets go. And the pages that it wrote.
fn taken_in(shape: Shape, facts: Facts) -> (Counts, u64) {
    let home = Home::new();
    let made = fresh(shape, &home);
    let meter = Meter::on(&home.data());
    let store = SqliteStore::open(&home.data()).unwrap();
    let facts = facts(made, store.id());
    let mut ledger = store.writer(WriterRole::Daemon).unwrap();
    // Opening it is not a part of what one request costs.
    meter.take();
    assert!(empty_log(&home.data()).unwrap());
    let batch = Batch {
        facts,
        ..Batch::default()
    };
    ledger.apply(batch, &rules()).unwrap();
    drop(ledger);
    (meter.take(), log_frames(&home.data()).unwrap())
}

// ---------------------------------------------------------------------------------------------
// The store.

/// What is taken in most often, as the daemon takes it in: what each may cost, and how many
/// pages it may write to the store's log.
const TAKE_INS: [(&str, Facts, Budget, u64); 3] = [
    (
        "a request",
        next_request,
        Budget {
            statements: 102,
            steps: 603_000,
        },
        24,
    ),
    (
        "a first request of a session",
        first_request,
        Budget {
            statements: 104,
            steps: 1_400,
        },
        32,
    ),
    (
        "a message of the plugin",
        next_message,
        Budget {
            statements: 118,
            steps: 2_800,
        },
        36,
    ),
];

/// What one thing may cost the store: how many statements it runs, and SQLite's steps for them
/// all (`SQLITE_STMTSTATUS_VM_STEP`, a few for each row a statement looks at).
#[derive(Debug, Clone, Copy)]
struct Budget {
    statements: u64,
    steps: u64,
}

#[test]
fn what_a_take_in_costs() {
    for (what, facts, budget, most) in TAKE_INS {
        let (counts, pages) = taken_in(HEAVY, facts);
        let why = || counts.dearest(6);
        within(
            &format!("{what}: statements"),
            counts.statements,
            budget.statements,
            why,
        );
        within(
            &format!("{what}: steps"),
            counts.all.steps,
            budget.steps,
            why,
        );
        within(&format!("{what}: pages written"), pages, most, why);
    }
}

/// Workstream 3 makes a take-in read no history it does not need. On 2026-12-24 a request read
/// every reading of the store (`Readings::unheard`): 301,497 steps and 99,992 rows read whole
/// here, and 30,807 steps with a tenth of the history.
#[test]
#[ignore = "workstream 3 (core/take-in-reads): a request steps 301,497 times today"]
fn a_take_in_reads_as_much_of_a_long_history_as_of_a_tenth() {
    for (what, facts, _, _) in TAKE_INS {
        let (long, _) = taken_in(HEAVY, facts);
        let (short, _) = taken_in(TENTH, facts);
        let whole = read_whole(&long);
        within(
            &format!("{what}: rows of the history read whole"),
            whole,
            0,
            || long.dearest(3),
        );
        // An index of ten times the rows is a level deeper here and there.
        let budget = short.all.steps * 3 / 2 + 200;
        let what = format!("{what}: steps, against {} with a tenth", short.all.steps);
        within(&what, long.all.steps, budget, || long.dearest(6));
    }
}

/// Tables that may be read whole: one row, or one for each model.
const READ_WHOLE: [&str; 2] = ["meta", "model"];

/// The rows that statements read from one end of a table that grows with the history.
fn read_whole(counts: &Counts) -> u64 {
    let folder = &made(HEAVY).folder;
    let each = counts.each.iter().filter(|(sql, _)| {
        let scans = scanned(&plan(folder, sql).unwrap());
        scans
            .iter()
            .any(|(table, _)| !READ_WHOLE.contains(&table.as_str()))
    });
    each.map(|(_, (_, run))| run.scanned).sum()
}

/// Statements that read a table that grows with the history from one end, each with the
/// workstream that makes it use an index. One that does not do so any more must be taken out.
const SCANS_KNOWN: [(&str, &str); 1] = [(
    "SELECT n, series, said, session, at, fraction, resets, rest, dated FROM reading WHERE session = ?1 AND open = 2",
    "workstream 3 (core/take-in-reads)",
)];

/// Every statement that the store ran to take in the made history and the take-ins above.
#[test]
fn every_statement_of_a_take_in_reads_by_an_index() {
    let made = made(HEAVY);
    let mut all: BTreeSet<String> = made.fill.each.keys().cloned().collect();
    for (_, facts, _, _) in TAKE_INS {
        all.extend(taken_in(HEAVY, facts).0.each.into_keys());
    }
    let mut problems = vec![];
    let mut known_seen = BTreeSet::new();
    for sql in &all {
        let scans = scanned(&plan(&made.folder, sql).unwrap());
        let scans: Vec<_> = scans
            .iter()
            .filter(|(table, _)| !READ_WHOLE.contains(&table.as_str()))
            .collect();
        let known = SCANS_KNOWN.iter().find(|(known, _)| known == sql);
        match (scans.is_empty(), known) {
            (true, Some((_, by))) => problems.push(format!(
                "uses an index now: take it out of SCANS_KNOWN ({by}): {sql}"
            )),
            (false, Some(_)) => {
                known_seen.insert(sql.clone());
            }
            (false, None) => problems.push(format!("reads {scans:?} from one end: {sql}")),
            (true, None) => {}
        }
    }
    println!(
        "cost: statements of a take-in planned: {}, read whole: {}",
        all.len(),
        known_seen.len()
    );
    assert!(
        all.len() > 50,
        "only {} statements: is the store counted?",
        all.len()
    );
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

// ---------------------------------------------------------------------------------------------
// What reading allocates.

/// What reading all of a history a page at a time may ask of the allocator, for each hundred
/// of what was read, and the most bytes it may hold at once.
#[derive(Debug, Clone, Copy)]
struct Reading {
    calls_a_hundred: u64,
    held: u64,
}

/// Every reading of every limit, a page at a time, as the forecasts read them when they
/// start.
const READINGS: Reading = Reading {
    calls_a_hundred: 500,
    held: 4_400_000,
};

/// Every counted request, a page at a time, as the live estimate reads them when it starts.
const COUNTED_REQUESTS: Reading = Reading {
    calls_a_hundred: 900,
    held: 8_000_000,
};

/// A copy of the heavy store, opened, and when it ends.
fn opened() -> (Home, SqliteStore, i64) {
    assert!(counted::is_counting(), "the allocator does not count");
    let home = Home::new();
    let made = fresh(HEAVY, &home);
    let store = SqliteStore::open(&home.data()).unwrap();
    (home, store, made.end)
}

fn within_reading(what: &str, read: u64, allocated: counted::Allocated, budget: Reading) {
    assert!(read > 0, "{what}: nothing was read");
    let why = || format!("{read} read, {allocated:?}");
    within(
        &format!("{what}: allocations for a hundred"),
        allocated.calls * 100 / read,
        budget.calls_a_hundred,
        why,
    );
    within(
        &format!("{what}: bytes held at once"),
        allocated.most,
        budget.held,
        why,
    );
}

/// A reading is a dozen texts, and a copy of each used to be allocated for every reading
/// read: 1,037 allocations for a hundred on 2026-12-24, and 238 since an id shares its text
/// with its copies.
#[test]
fn what_reading_the_limits_allocates() {
    let (_home, store, end) = opened();
    let latest = store.latest_limits(None, UtcMs(end + DAY)).unwrap().value;
    let limits: BTreeSet<_> = latest.iter().map(LimitReading::limit).collect();
    let (read, allocated) = counted::during(|| {
        let mut read = 0;
        for limit in &limits {
            let mut from = UtcMs(i64::MIN);
            loop {
                let time = from..UtcMs(end + DAY);
                let page = store.limit_page(limit, time, 2_000).unwrap().value;
                read += page.readings.len();
                match page.more_from {
                    Some(more) => from = more,
                    None => break,
                }
            }
        }
        read
    });
    assert_eq!(read, HEAVY.readings / limits.len() * limits.len());
    let read = u64::try_from(read).unwrap();
    within_reading("the readings of every limit", read, allocated, READINGS);
}

/// A request is some twenty texts and whatever its provider added, and two copies of all of
/// it used to be allocated for every request read: 5,245 allocations for a hundred on
/// 2026-12-24 (twice that in a history whose requests say more), and 445 since a copy shares
/// them. A page held 14.3 MB at its fullest, and 3.9 MB since it has its room from the start
/// and is sorted in place.
#[test]
fn what_reading_the_counted_requests_allocates() {
    let (_home, store, end) = opened();
    let (read, allocated) = counted::during(|| {
        let mut read = 0;
        let mut from = UtcMs(end - HEAVY.days * DAY - DAY);
        loop {
            let page = store.counted(from..UtcMs(end + DAY), 5_000).unwrap().value;
            read += page.requests.len();
            match page.more_from {
                Some(more) => from = more,
                None => break,
            }
        }
        read
    });
    assert_eq!(read, HEAVY.requests);
    let read = u64::try_from(read).unwrap();
    within_reading("every counted request", read, allocated, COUNTED_REQUESTS);
}

// ---------------------------------------------------------------------------------------------
// The daemon.

/// What each process started here is told, so that none can find another's store, settings or
/// socket: the home is a folder of the test's.
fn scratch(command: &mut Command, home: &Home) {
    command
        .env("PACER_CONFIG_DIR", home.path(".config/pacer"))
        .env("XDG_CONFIG_HOME", home.path(".config"))
        .env("PACER_SOCKET", home.data().join("pacer.sock"))
        // A command gives the daemon 400 ms for a look and then reads the store itself. What
        // is counted here is the same however long this machine takes.
        .env("PACER_TEST_LOOK_PATIENCE_MS", "120000");
}

/// A home with a copy of a made store, where every account was just told of, and a transcript
/// with a request of today in it: what a daemon finds when it starts on a busy day.
fn home_of(shape: Shape) -> (Home, &'static Made) {
    let home = Home::new();
    let made = fresh(shape, &home);
    let store = SqliteStore::open(&home.data()).unwrap();
    let mut ledger = store.writer(WriterRole::Command).unwrap();
    let batch = Batch {
        facts: every_message(made, store.id()),
        ..Batch::default()
    };
    ledger.apply(batch, &rules()).unwrap();
    drop(ledger);
    let at = moment(made.end + MINUTE);
    let line = common::line(&at[..19], "today", MODELS[0].0, "/work");
    home.transcript("-work/today.jsonl", &[line]);
    (home, made)
}

/// `pacer daemon`, which writes what it does to its store to a file.
struct Engine {
    home: Home,
    daemon: Daemon,
    counts: PathBuf,
    /// Where the file was read to.
    read: u64,
}

impl Engine {
    fn start(shape: Shape) -> Self {
        Self::with(shape, |_| {})
    }

    /// With something more said to it.
    fn with(shape: Shape, more: impl FnOnce(&mut Command)) -> Self {
        Self::of(shape, "daemon", more)
    }

    /// Started as `line` says.
    fn of(shape: Shape, line: &str, more: impl FnOnce(&mut Command)) -> Self {
        let (home, _) = home_of(shape);
        Self::in_home(home, line, more)
    }

    /// Where `pacer setup` made the folder that the plugin writes to.
    fn with_inbox(shape: Shape) -> Self {
        let (home, _) = home_of(shape);
        fs::create_dir_all(home.data().join("inbox")).unwrap();
        Self::in_home(home, "daemon", |_| {})
    }

    fn in_home(home: Home, line: &str, more: impl FnOnce(&mut Command)) -> Self {
        let counts = home.path("counts.tsv");
        let mut command = home.command(line);
        scratch(&mut command, &home);
        more(command.env(COUNTS_TO, &counts));
        let daemon = Daemon::started(command, &home);
        daemon.wait_until_up_to_date();
        // The folders of the history are looked at after the transcripts, a few at a time
        // between the commands, and each that is not on this machine is stored as gone. On a
        // quick machine that is over at once; on a runner with other tests beside it (a Mac's)
        // it came into the middle of a window that a test counted, and changed the store, so
        // that an answer asked again was worked out anew (2026-12-24, Core (macOS)).
        // Which takes minutes on a runner with two cores, so this waits longer than `wait_for`.
        let start = Instant::now();
        loop {
            let left = daemon.json("/")["foldersLeft"].clone();
            if left == 0 {
                break;
            }
            assert!(
                start.elapsed() < Duration::from_secs(300),
                "{left} folders still not looked at"
            );
            thread::sleep(Duration::from_millis(50));
        }
        let mut engine = Self {
            home,
            daemon,
            counts,
            read: 0,
        };
        engine.since(|_| true);
        engine
    }

    /// What its threads for which `of` says yes did since the last time.
    fn since(&mut self, of: impl Fn(&str) -> bool) -> Counts {
        let (counts, read) = Counts::read(&self.counts, self.read, of).unwrap();
        self.read = read;
        counts
    }

    /// What answering `path` cost, in the threads that answer. Nothing else is asked meanwhile,
    /// and the daemon has nothing to take in.
    fn ask(&mut self, path: &str) -> Counts {
        // What the daemon wrote since the last ask changes the store, and so what an answer
        // kept for it is worth: said, so that a run that fails says why.
        let (before, _) = Counts::read(&self.counts, self.read, |_| true).unwrap();
        let writes: Vec<_> = before.each.keys().filter(|sql| is_write(sql)).collect();
        println!("cost: before {path}: written meanwhile with {writes:?}");
        self.since(|_| true);
        self.daemon.get(path);
        self.since(|thread| thread == pacer_daemon::GUEST)
    }
}

/// What `/v1/limits` costs when it works the limits out anew, as it does when no other route
/// has within a second (`LimitsReuse`): 456 statements and 15,951 steps on 2026-12-24 (36
/// limits, of which each costs a dozen statements: its history of the last hour, its cycles,
/// its texts), where 168 and 6,578 when they were still kept. The store's windows are 10%
/// through at every hour (`shaped`), so neither depends on the time of day.
const LIMITS_WORKED_OUT: Budget = Budget {
    statements: 470,
    steps: 17_000,
};

/// What the routes that are asked most may cost the first time, in this order, and asked again
/// at once, when what was kept can serve. The routes of all time are the dearest there are.
const ASKED: [(&str, Budget, Budget); 5] = [
    (
        "/v1/accounts",
        Budget {
            statements: 2_910,
            steps: 690_000,
        },
        Budget {
            statements: 370,
            steps: 9_900,
        },
    ),
    (
        "/v1/usage",
        Budget {
            statements: 2_040,
            steps: 190_000,
        },
        Budget {
            statements: 2_040,
            steps: 190_000,
        },
    ),
    (
        "/v1/usage?grain=day&by=model",
        Budget {
            statements: 2_040,
            steps: 190_000,
        },
        Budget {
            statements: 2_040,
            steps: 190_000,
        },
    ),
    (
        "/v1/limits",
        // Where they were still kept (see `LIMITS_WORKED_OUT`): 168 statements, 6,578 steps.
        Budget {
            statements: 320,
            steps: 6_900,
        },
        Budget {
            statements: 320,
            steps: 3_500,
        },
    ),
    (
        "/v1/snapshot",
        Budget {
            statements: 2_900,
            steps: 200_000,
        },
        Budget {
            statements: 8,
            steps: 40,
        },
    ),
];

/// Whether the limits were worked out anew for an ask. The limits slide with the clock, so the
/// daemon reuses them for `AS_THEY_WERE_MS` (1000 ms, `keep.rs`) only, and `/v1/accounts`,
/// `/v1/limits` and `/v1/snapshot` ask the same ones (`answers/accounts.rs`, `answers.rs`),
/// so the three share one reuse that began when whichever of them last found it lapsed. Usage
/// is kept by what was written, not by the time.
///
/// What the daemon did is read from its statements, not guessed from the test's clock: on a
/// loaded runner the guess was wrong the other way twice (2026-12-24, Core (macOS)), the
/// daemon having kept what the test took to have lapsed, and then worked them out where the
/// test took them to be kept. The clock only says what must have happened where it is clear.
struct LimitsReuse {
    /// When the ask that last worked the limits out began.
    worked_out: Option<Instant>,
}

/// What the limits do for an ask, as far as the clock says.
#[derive(Debug, PartialEq)]
enum Reuse {
    Kept,
    /// Whatever it did, the clock cannot say it was wrong: the daemon reads its own.
    Either,
}

impl LimitsReuse {
    /// What only working the limits out asks, each time: which models the numbers that the
    /// provider's limits go by are. Their readings are remembered while none is stored.
    const WORKED_OUT_BY: &'static str = "FROM limit_model";
    /// The daemon reads its clock a little after the test did, and a long ask reads it later
    /// still: only an ask that begins within a quarter of a second of the limits being worked
    /// out is told to have found them kept.
    const MARGIN: Duration = Duration::from_millis(750);
    const REUSED_FOR: Duration = Duration::from_millis(1000);

    fn uses(path: &str) -> bool {
        matches!(path, "/v1/limits" | "/v1/accounts" | "/v1/snapshot")
    }

    /// What an ask beginning now must find, by the clock.
    fn expected(&self) -> Reuse {
        match self.worked_out.map(|then| then.elapsed()) {
            None => Reuse::Either,
            Some(since) if since + Self::MARGIN < Self::REUSED_FOR => Reuse::Kept,
            Some(_) => Reuse::Either,
        }
    }

    /// An ask of `path` that began at `began`, and what it cost: whether it worked the limits
    /// out, after checking that it did what the clock says it must.
    fn saw(&mut self, path: &str, expected: &Reuse, began: Instant, counts: &Counts) -> bool {
        if !Self::uses(path) {
            return false;
        }
        let worked_out = counts
            .each
            .keys()
            .any(|sql| sql.contains(Self::WORKED_OUT_BY));
        assert!(
            !(worked_out && *expected == Reuse::Kept),
            "{path}: worked the limits out anew within their reuse"
        );
        if worked_out {
            self.worked_out = Some(began);
        }
        worked_out
    }
}

#[test]
fn what_an_answer_costs() {
    let mut engine = Engine::start(HEAVY);
    within("/: statements", engine.ask("/").statements, 0, String::new);
    // Each route is asked again right after its own first ask, so that what is kept is asked
    // within milliseconds and not after the other routes, which on a loaded runner took more
    // than a second (2026-12-24, Core (macOS)). An ask in which the limits were worked out is
    // judged by what that costs, and one in which they were kept by what is kept.
    let mut limits = LimitsReuse { worked_out: None };
    for (path, first, again) in ASKED {
        let expected = limits.expected();
        let began = Instant::now();
        let counts = engine.ask(path);
        let first = match (limits.saw(path, &expected, began, &counts), path) {
            (true, "/v1/limits") => LIMITS_WORKED_OUT,
            _ => first,
        };
        // Nothing counted: the threads that answer have another name now than `GUEST`.
        assert!(counts.statements > 0, "{path}: nothing counted");
        let why = || counts.dearest(4);
        within(
            &format!("{path}, first: statements"),
            counts.statements,
            first.statements,
            why,
        );
        within(
            &format!("{path}, first: steps"),
            counts.all.steps,
            first.steps,
            why,
        );

        let expected = limits.expected();
        let began = Instant::now();
        let counts = engine.ask(path);
        let worked_out = limits.saw(path, &expected, began, &counts);
        let (budget, time) = if worked_out {
            println!("cost: {path}, again: the limits were worked out anew, judged as a first ask");
            (first, "first")
        } else {
            println!("cost: {path}, again: kept, by the time or by what was written");
            (again, "again")
        };
        let why = || counts.dearest(4);
        within(
            &format!("{path}, {time}: statements"),
            counts.statements,
            budget.statements,
            why,
        );
        within(
            &format!("{path}, {time}: steps"),
            counts.all.steps,
            budget.steps,
            why,
        );
    }
}

/// What it may cost to work the limits out again a second later, when nothing was stored
/// meanwhile, as is done for every command that waits and for the daemon's own parts: the
/// readings that they are worked out from are not read again, which are thousands for somebody at
/// work. What is left is to ask, for each limit, whether anything was stored: 181 statements and
/// 862 steps on 2026-12-31, and 456 and 15,951 before.
const LIMITS_AGAIN: Budget = Budget {
    statements: 370,
    steps: 1_800,
};

#[test]
fn the_limits_are_read_once_while_none_is_stored() {
    let mut engine = Engine::start(HEAVY);
    engine.ask("/v1/limits");
    // Until then the answer itself is kept.
    thread::sleep(LimitsReuse::REUSED_FOR + Duration::from_millis(200));
    let counts = engine.ask("/v1/limits");
    let mut each = counts.each.keys();
    let is_worked_out = each.any(|sql| sql.contains(LimitsReuse::WORKED_OUT_BY));
    assert!(is_worked_out, "it was still kept");
    let (statements, steps) = (counts.statements, counts.all.steps);
    let what = "/v1/limits, worked out again with nothing stored";
    let why = || counts.dearest(6);
    within(
        &format!("{what}: statements"),
        statements,
        LIMITS_AGAIN.statements,
        why,
    );
    within(&format!("{what}: steps"), steps, LIMITS_AGAIN.steps, why);
}

/// Workstream 5 keeps each answer by what it depends on: asked again while nothing changed,
/// the daemon looks at no store. On 2026-12-24 `/v1/snapshot` ran 4 statements again (it asks
/// the store whether it changed), `/v1/accounts` 184, `/v1/limits` 160 and `/v1/usage` 1,016.
#[test]
#[ignore = "workstream 5 (answers kept by what they depend on): /v1/snapshot runs 4 statements again today"]
fn an_answer_asked_again_runs_no_statement() {
    let mut engine = Engine::start(HEAVY);
    for (path, _, _) in ASKED {
        engine.ask(path);
    }
    for (path, _, _) in ASKED {
        let counts = engine.ask(path);
        within(
            &format!("{path}, again: statements"),
            counts.statements,
            0,
            || counts.dearest(4),
        );
    }
}

/// What a command did to a store of its own, as it wrote it to `file`. One that opened none
/// wrote no file.
fn of_its_own(file: &Path) -> Counts {
    match file.exists() {
        true => Counts::read(file, 0, |_| true).unwrap().0,
        false => Counts::default(),
    }
}

/// `line` through the small program that agents start for a gate and a status
/// (`pacer-gate`), which the daemon runs: what it wrote, and, on Linux, the memory of its own
/// that was resident when it was done, in kB.
fn through_the_small_program(engine: &Engine, line: &str, file: &Path) -> (String, u64) {
    let mut command = engine.home.command_of(&small_program(), line);
    scratch(&mut command, &engine.home);
    let told = engine.home.path("told");
    let _ = fs::remove_file(&told);
    command
        .env(COUNTS_TO, file)
        .env("PACER_TEST_GATE_TOLD", &told)
        .env("PACER_TEST_GATE_HEAD_MS", "10000");
    let output = command.output().unwrap();
    let said = String::from_utf8_lossy(&output.stdout).into_owned();
    assert_eq!(output.status.code(), Some(0), "{line}: {said}");
    let told = fs::read_to_string(&told).unwrap();
    let (how, resident) = told.trim_end().split_once('\t').unwrap();
    assert_eq!(how, "ran", "{line}");
    (said, resident.parse().unwrap_or(0))
}

/// `pacer gate`, with a daemon, through the small program beside one, and without: the
/// statements of its own process, and of the daemon's threads that answer it.
fn gate(shape: Shape) -> [(Counts, Counts); 3] {
    let mut engine = Engine::start(shape);
    let gate = |engine: &mut Engine, name: &str| {
        let file = engine.home.path(name);
        engine.since(|_| true);
        let mut command = engine.home.command("gate --model opus");
        scratch(&mut command, &engine.home);
        let output = command.env(COUNTS_TO, &file).output().unwrap();
        let said = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.code() == Some(0) && said.starts_with("pace: GO"),
            "{said}"
        );
        (
            of_its_own(&file),
            engine.since(|thread| thread == pacer_daemon::GUEST),
        )
    };
    // First, as the daemon has read nothing for a look yet: it runs the same gate, with the
    // same look, and the program after it is asked the same again.
    let file = engine.home.path("gate-through.tsv");
    engine.since(|_| true);
    let (said, _) = through_the_small_program(&engine, "gate --model opus", &file);
    assert!(said.starts_with("pace: GO"), "{said}");
    let through = (
        of_its_own(&file),
        engine.since(|thread| thread == pacer_daemon::GUEST),
    );
    let with = gate(&mut engine, "gate-with.tsv");
    engine.daemon.signal("-TERM");
    let _ = engine.daemon.process.wait();
    let without = gate(&mut engine, "gate-without.tsv");
    assert_eq!(without.1.statements, 0, "the daemon is gone");
    // Nothing counted: the program was built without the store's feature `testing`.
    assert!(without.0.statements > 0, "the gate counted nothing");
    assert!(with.1.statements > 0, "the daemon counted nothing");
    assert!(through.1.statements > 0, "the daemon counted nothing");
    [with, through, without]
}

/// With a daemon the gate asks it one question (`/v1/look`) and opens no store: the daemon
/// ran 782 statements and 259,127 steps for it on 2026-12-24, the links of the store among
/// them, which it reads once for as long as nothing is stored. Before, the gate ran 586 of
/// its own on a store it opened, and the daemon 460 more for `/v1/limits`.
///
/// Through the small program that agents start (`pacer-gate`), the daemon runs the same gate,
/// with the same look, and there is nothing else to it: nothing of its own.
const GATE: [(&str, Budget, Budget); 3] = [
    (
        "with a daemon",
        Budget {
            statements: 0,
            steps: 0,
        },
        Budget {
            statements: 1_570,
            steps: 520_000,
        },
    ),
    (
        "through the small program",
        Budget {
            statements: 0,
            steps: 0,
        },
        Budget {
            statements: 1_570,
            steps: 520_000,
        },
    ),
    (
        "without",
        Budget {
            statements: 1_310,
            steps: 500_000,
        },
        Budget {
            statements: 0,
            steps: 0,
        },
    ),
];

/// What the small program that agents start for a gate and a status has resident of its own
/// when it is done (`pacer-gate`, `crates/gate`): the C library, the pages of what it sent and
/// was told, and its stack. 120 kB on 2026-12-26 (glibc, aarch64, a test build, for a gate and
/// for a status; 140 with the standard library the day before); the whole program had
/// megabytes before it read a word.
#[cfg(target_os = "linux")]
const SMALL_RESIDENT_KB: u64 = 240;

#[test]
fn what_a_gate_costs() {
    #[cfg(target_os = "linux")]
    {
        let engine = Engine::start(HEAVY);
        let file = engine.home.path("gate-through.tsv");
        let (said, resident) = through_the_small_program(&engine, "gate --model opus", &file);
        assert!(said.starts_with("pace: GO"), "{said}");
        println!("cost: the small program: {resident} kB resident of its own");
        within(
            "a gate through the small program: memory of its own that is resident, kB",
            resident,
            SMALL_RESIDENT_KB,
            String::new,
        );
    }
    for ((what, own_budget, daemon_budget), (own, daemon)) in GATE.into_iter().zip(gate(HEAVY)) {
        let why = || format!("{}\nthe daemon:\n{}", own.dearest(4), daemon.dearest(4));
        within(
            &format!("a gate {what}: statements"),
            own.statements,
            own_budget.statements,
            why,
        );
        within(
            &format!("a gate {what}: steps"),
            own.all.steps,
            own_budget.steps,
            why,
        );
        within(
            &format!("a gate {what}: the daemon's statements"),
            daemon.statements,
            daemon_budget.statements,
            why,
        );
        within(
            &format!("a gate {what}: the daemon's steps"),
            daemon.all.steps,
            daemon_budget.steps,
            why,
        );
    }
}

/// A session of two months that never rested, 23,040 requests: one of each model in every quarter
/// of an hour. A heavy user's has some hundreds.
const LONG: &str = "0b0e0000-0000-4000-8000-000000000002";
/// Its own thread waits, and its subagents have asked 1,500 times in every quarter of an hour
/// since: for an hour, and for three, which is more than anybody goes through.
const HELPED: &str = "0b0e0000-0000-4000-8000-000000000004";
const HELPED_FOR_LONG: &str = "0b0e0000-0000-4000-8000-000000000005";
/// The other one of [`FOUND`] that is quiet is of the store's own.
const ORDINARY: &str = "";

/// To find what a session runs, as each look of a gate or a wait in it does: by which session,
/// how long after its last request, and what is found: whether what it runs now, and what its own
/// thread was last seen on.
///
/// On 2026-12-30, when that came, a session at work took 16 statements and 472 steps (61 and 1,203
/// before, in three questions), a quiet one 24 and 391 to 991, and those with a wave of subagents
/// 280 and 121,900, 335 and 150,389, to go through 6,000 requests and 8,192: some 3 ms of a test
/// build.
const FOUND: [(&str, &str, i64, [bool; 2], Budget); 7] = [
    ("at work", LONG, 0, [true, false], budget(34, 950)),
    (
        "quiet for an hour",
        LONG,
        HOUR,
        [false, true],
        budget(48, 1_150),
    ),
    (
        "quiet for ten days",
        LONG,
        10 * DAY,
        [false, true],
        budget(48, 1_150),
    ),
    (
        "quiet for two months",
        ORDINARY,
        60 * DAY,
        [false, true],
        budget(48, 2_000),
    ),
    (
        "beside its subagents",
        HELPED,
        0,
        [true, true],
        budget(560, 244_000),
    ),
    (
        "beside its subagents for long",
        HELPED_FOR_LONG,
        0,
        [true, false],
        budget(670, 301_000),
    ),
    (
        "never seen",
        "0b0e0000-0000-4000-8000-000000000003",
        0,
        [false, false],
        budget(42, 260),
    ),
];

const fn budget(statements: u64, steps: u64) -> Budget {
    Budget { statements, steps }
}

#[test]
fn what_finding_the_models_of_a_session_costs() {
    let home = Home::new();
    let made = fresh(HEAVY, &home);
    let meter = Meter::on(&home.data());
    let store = SqliteStore::open(&home.data()).unwrap();
    let facts = [
        long_session(made, store.id()),
        helped(made, store.id(), HELPED, 4),
        helped(made, store.id(), HELPED_FOR_LONG, 12),
    ];
    let facts = facts.concat();
    let mut ledger = store.writer(WriterRole::Command).unwrap();
    for facts in facts.chunks(BATCH) {
        let batch = Batch {
            facts: facts.to_vec(),
            ..Batch::default()
        };
        ledger.apply(batch, &rules()).unwrap();
    }
    drop(ledger);

    let agent = pacer_source_claude::provider();
    let links = store.account_links().unwrap().value;
    for (what, id, later, expected, most) in FOUND {
        let id = match id {
            ORDINARY => made.sessions[3].id.as_str(),
            id => id,
        };
        let now = UtcMs(made.end + later);
        let owners = Owners::of_logins(&links, &[], &agent, now);
        let asked = Asked {
            views: &store,
            agent: &agent,
            marks: &pacer_source_claude::helper_marks(),
            here: store.id(),
            now,
            switched_to: None,
            owners: &owners,
            began: None,
            has_own: false,
        };
        meter.take();
        let found = asked.session(id).unwrap().unwrap_or_default();
        let counts = meter.take();
        let told = [!found.models.is_empty(), found.last_model.is_some()];
        assert_eq!(told, expected, "{what}: {found:?}");
        let why = || counts.dearest(4);
        let what = format!("the models of a session {what}");
        let (statements, steps) = (counts.statements, counts.all.steps);
        within(
            &format!("{what}: statements"),
            statements,
            most.statements,
            why,
        );
        within(&format!("{what}: steps"), steps, most.steps, why);
    }
}

/// The requests of [`LONG`], up to the end of the history.
fn long_session(made: &Made, writer: &WriterId) -> Vec<Fact> {
    let Some(Fact::Request(one)) = next_request(made, writer).pop() else {
        return vec![];
    };
    let mut facts = vec![];
    for n in 0..60 * DAY / (15 * MINUTE) {
        for (nth, (model, _)) in (0..).zip(MODELS) {
            let mut request = one.clone();
            request.at = UtcMs(made.end - n * 15 * MINUTE - nth);
            request.session = Some(SessionId::new(LONG));
            request.model = Some(ModelId::new(model));
            request.id = RequestId::new(format!("req_long{n}-{nth}"), None);
            facts.push(Fact::Request(request));
        }
    }
    facts
}

/// A session that asked last before `quarters` of an hour in which its subagents did, up to the end
/// of the history.
fn helped(made: &Made, writer: &WriterId, session: &str, quarters: i64) -> Vec<Fact> {
    let Some(Fact::Request(one)) = next_request(made, writer).pop() else {
        return vec![];
    };
    let mut facts = vec![];
    for n in 0..=quarters * 1_500 {
        let mut request = one.clone();
        request.at = UtcMs(made.end - n * 600);
        request.session = Some(SessionId::new(session));
        // One subagent makes a few dozen, and what is said of each is kept once.
        let by = n / 25;
        request.model = Some(ModelId::new(MODELS[(by % 2) as usize].0));
        request.id = RequestId::new(format!("req_{session}-{n}"), None);
        if n < quarters * 1_500 {
            let [(name, value), ..] = pacer_source_claude::helper_marks();
            let agent = pacer_source_claude::provider();
            request.extras.set(&agent, name, value);
            request
                .extras
                .set(&agent, "agent_id", format!("a{by}").into());
        }
        facts.push(Fact::Request(request));
    }
    facts
}

/// Workstream 4: a gate reads only the links it needs, so that its cost does not grow with
/// them. On 2026-12-24 it read every link of the store, or beside a daemon the daemon did
/// for it: 258,997 steps with 33,336 links, and 11,436 with a tenth of them; without a
/// daemon 246,692 and 30,505.
#[test]
#[ignore = "workstream 4 (a gate reads its own links): 258,997 steps with a daemon today"]
fn a_gate_reads_as_much_of_many_links_as_of_few() {
    for ((what, _, _), ((long, long_daemon), (short, short_daemon))) in GATE
        .into_iter()
        .zip(gate(HEAVY).into_iter().zip(gate(TENTH)))
    {
        let (long, short) = (
            long.all.steps + long_daemon.all.steps,
            short.all.steps + short_daemon.all.steps,
        );
        within(
            &format!("a gate {what}: steps, against {short} with a tenth"),
            long,
            short * 3 / 2 + 1_000,
            String::new,
        );
    }
}

/// `pacer status` where the verdict on file answers, which is what it is for: every subagent
/// runs one before each step. It asks only whether the machine is still on the login that was
/// judged (A4), which the links to accounts say. On 2026-12-24 it read the limits for that
/// as a gate does, every reading of every open window: 1,178 statements and 369,311 steps on
/// the owner's store, for an answer that was on file.
/// Now 23 statements, and 233,365 steps for the 33,336 links of this store, read once: each
/// question after the first asks only whether the store is as it was (four small statements),
/// however long the machine takes between two of them.
const STATUS: Budget = Budget {
    statements: 46,
    steps: 470_000,
};

/// Beside a daemon it asks that which login the machine is on, and opens no store: 4
/// statements and 19 steps of the daemon's on 2026-12-24, which has the links from the gate
/// before. Where something was stored since, it reads them once more, in one statement: the
/// steps are those of a status without a daemon.
const STATUS_BESIDE: Budget = Budget {
    statements: 12,
    steps: STATUS.steps,
};

#[test]
fn what_a_status_costs() {
    let mut engine = Engine::start(HEAVY);
    let run = |engine: &Engine, line: &str, file: &Path| {
        let mut command = engine.home.command(line);
        scratch(&mut command, &engine.home);
        let output = command.env(COUNTS_TO, file).output().unwrap();
        let said = String::from_utf8_lossy(&output.stdout).into_owned();
        assert_eq!(output.status.code(), Some(0), "{line}: {said}");
        said
    };
    let said = run(&engine, "gate --model opus", &engine.home.path("gate.tsv"));
    assert!(said.starts_with("pace: GO"), "{said}");
    // Beside a daemon it asks that which login the machine is on, and opens no store. The
    // daemon reads as little for it as the command did: the links, and nothing of the limits.
    engine.since(|_| true);
    let file = engine.home.path("status-beside.tsv");
    let said = run(&engine, "status --model opus", &file);
    assert!(said.starts_with("go"), "{said}");
    let own = of_its_own(&file);
    assert_eq!(own.statements, 0, "it read a store:\n{}", own.dearest(4));
    let daemon = engine.since(|thread| thread == pacer_daemon::GUEST);
    let why = || daemon.dearest(4);
    within(
        "a status beside a daemon: the daemon's statements",
        daemon.statements,
        STATUS_BESIDE.statements,
        why,
    );
    within(
        "a status beside a daemon: the daemon's steps",
        daemon.all.steps,
        STATUS_BESIDE.steps,
        why,
    );
    let of_limits = daemon
        .each
        .keys()
        .filter(|sql| sql.contains("FROM reading"));
    assert_eq!(of_limits.count(), 0, "it read the limits:\n{}", why());

    // Through the small program that agents start, the daemon runs it, as little: what the
    // status asks it is asked in the same thread.
    engine.since(|_| true);
    let file = engine.home.path("status-through.tsv");
    let (said, resident) = through_the_small_program(&engine, "status --model opus", &file);
    assert!(said.starts_with("go"), "{said}");
    assert!(!file.exists(), "it read a store");
    let daemon = engine.since(|thread| thread == pacer_daemon::GUEST);
    let why = || daemon.dearest(4);
    within(
        "a status through the small program: the daemon's statements",
        daemon.statements,
        STATUS_BESIDE.statements,
        why,
    );
    within(
        "a status through the small program: the daemon's steps",
        daemon.all.steps,
        STATUS_BESIDE.steps,
        why,
    );
    #[cfg(target_os = "linux")]
    within(
        "a status through the small program: memory of its own that is resident, kB",
        resident,
        SMALL_RESIDENT_KB,
        String::new,
    );
    let _ = resident;

    // And without one, from the store.
    engine.daemon.signal("-TERM");
    let _ = engine.daemon.process.wait();
    let said = run(&engine, "gate --model opus", &engine.home.path("gate.tsv"));
    assert!(said.starts_with("pace: GO"), "{said}");
    let file = engine.home.path("status.tsv");
    let said = run(&engine, "status --model opus", &file);
    assert!(said.starts_with("go"), "{said}");
    let (own, _) = Counts::read(&file, 0, |_| true).unwrap();
    let why = || own.dearest(4);
    within(
        "a status: statements",
        own.statements,
        STATUS.statements,
        why,
    );
    within("a status: steps", own.all.steps, STATUS.steps, why);
    let of_limits = own.each.keys().filter(|sql| sql.contains("FROM reading"));
    assert_eq!(
        of_limits.count(),
        0,
        "it read the limits:\n{}",
        own.dearest(4)
    );
}

/// What one look costs more where somebody named folders whose work waits for spare capacity
/// (`spare.folders`): where the session began is read then. 10 statements and 439 steps on
/// 2026-12-28, for the session with the most requests here (851).
const SPARE: Budget = Budget {
    statements: 20,
    steps: 900,
};

#[test]
fn what_the_folders_that_wait_cost_a_look() {
    let (home, made) = home_of(HEAVY);
    let longest = made.sessions.iter().max_by_key(|session| session.count);
    let path = format!("/v1/look?only=logins&session={}", longest.unwrap().id);
    let mut engine = Engine::in_home(home, "daemon", |_| {});
    engine.ask(&path);
    let before = engine.ask(&path);
    let set = "config set spare.folders folders=[\"~/work\"]";
    assert!(engine.home.run(set).status.success());
    engine.ask(&path);
    let after = engine.ask(&path);
    let why = || after.dearest(6);
    let statements = after.statements - before.statements;
    within(
        "a look with folders named: statements more",
        statements,
        SPARE.statements,
        why,
    );
    let steps = after.all.steps - before.all.steps;
    within(
        "a look with folders named: steps more",
        steps,
        SPARE.steps,
        why,
    );
}

/// What the daemon may ask its store in six seconds for all the commands that wait at it for
/// news (`pacer wait`, one in every session, all day), while it stores what agents write and
/// nothing of the limits: where the store's two tables of limits and logins end, every 2 s and
/// after each thing it stored. However many wait, one thread asks for all of them: 16 on
/// 2026-12-24, where one wait asked its own store 12, and thirty of them 360.
const WAITS_AT_REST: u64 = 32;

/// A look reads the limits of every login. Fewer statements than this in a while is none.
const A_LOOK: u64 = 100;

/// A wait is told of news about the limits within seconds, and of nothing else: nearly all
/// that a store is ever told is requests, several a second while agents work. On 2026-12-24
/// it looked again for each: 22 full looks a minute in every session on the owner's Mac, 17%
/// of a core for 30 of them. Then it asked the store two small questions every 2 s, in every
/// session. Now it asks the daemon once and sleeps until that answers: it opens no store, and
/// the daemon's one thread for all who wait looks where the limits end.
#[test]
fn a_wait_looks_again_for_limits_and_not_for_requests() {
    let mut engine = Engine::with_inbox(HEAVY);
    let file = engine.home.path("wait.tsv");
    // Only what is new makes it look again in this test: the interval is an hour.
    let mut command = engine
        .home
        .command("wait --through-next-pause --model opus --interval 3600");
    scratch(&mut command, &engine.home);
    let quiet = command.stdout(Stdio::null()).stderr(Stdio::null());
    engine.since(|_| true);
    let mut wait = Ended(quiet.env(COUNTS_TO, &file).spawn().unwrap());
    let of_waits = |thread: &str| thread == pacer_daemon::LOOKS;
    let marks = |engine: &Engine| {
        let (counts, _) = Counts::read(&engine.counts, engine.read, of_waits).unwrap();
        let marks = counts.each.iter().filter(|(sql, _)| sql.contains("max(n)"));
        marks.map(|(_, (times, _))| *times).sum::<u64>()
    };
    // The daemon answers its first look, and then keeps it waiting with the others: their
    // thread asks where the limits end when it begins, and then every 2 s.
    common::wait_for("the wait to rest", || marks(&engine) >= 2);
    let first = engine.since(|thread| thread == pacer_daemon::GUEST);
    assert!(first.statements > A_LOOK, "no look: {}", first.dearest(4));

    let store = SqliteStore::open(&engine.home.data()).unwrap();
    let before = store.revision().unwrap();
    let at = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let at = moment(i64::try_from(at.as_millis()).unwrap());
    for n in 0..3 {
        let line = common::line(&at[..19], &format!("more-{n}"), MODELS[0].0, "/work");
        engine.home.transcript("-work/today.jsonl", &[line]);
        thread::sleep(Duration::from_secs(2));
    }
    assert_ne!(store.revision().unwrap(), before, "no request was stored");
    let (for_waits, _) = Counts::read(&engine.counts, engine.read, of_waits).unwrap();
    let answered = engine.since(|thread| thread == pacer_daemon::GUEST);
    within(
        "all who wait, 6 s with requests stored: the daemon's statements for them",
        for_waits.statements,
        WAITS_AT_REST,
        || for_waits.dearest(4),
    );
    // It asked nothing meanwhile.
    assert_eq!(answered.statements, 0, "{}", answered.dearest(4));
    assert!(wait.0.try_wait().unwrap().is_none(), "the wait ended");
    // It has no store open: megabytes of it in every session, when it had.
    let own = of_its_own(&file);
    assert_eq!(own.statements, 0, "it read a store:\n{}", own.dearest(4));
    #[cfg(target_os = "linux")]
    within(
        "a wait at rest: memory of its own that is resident, kB",
        resident_of_its_own(wait.0.id()),
        WAIT_RESIDENT_KB,
        String::new,
    );

    // A limit that some session was just told of, with room: the daemon stores it, and
    // answers the wait with a look.
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let now = i64::try_from(now.as_secs()).unwrap();
    let message = serde_json::json!({
        "v": 1,
        "at": now * 1000,
        "session": "another",
        "client": "2.1.353",
        "account": "another-account",
        "model": MODELS[0].0,
        "status": 200,
        "limits": {
            "unified-status": "allowed",
            "unified-5h-utilization": "0.12",
            "unified-5h-reset": (now + 7_200).to_string(),
        },
    });
    let inbox = engine.home.data().join("inbox");
    fs::write(inbox.join("plugin-1-another.json"), message.to_string()).unwrap();
    common::wait_for("the wait to be told of the new limit", || {
        let (counts, _) = Counts::read(&engine.counts, engine.read, of_waits).unwrap();
        counts.statements > A_LOOK
    });
    assert!(wait.0.try_wait().unwrap().is_none(), "the wait ended");
    assert_eq!(of_its_own(&file).statements, 0, "it read a store");
    wait.0.kill().unwrap();
}

/// How many wait in [`news_of_a_limit_is_worked_out_once_for_all_who_wait`].
const WAITS: u64 = 10;

/// What the daemon's thread for all who wait may ask its store to tell [`WAITS`] of them of
/// one limit that was stored: one look for all of them, and for each what is its own, its
/// session. 899 to 931 statements and 22,342 to 22,766 steps on 2026-12-24, about 820 of the
/// statements for all of them and 9 for each; a whole look for each is about 255. Thirty were
/// 1,083 to 1,098 and 24,140 steps, where a whole look for each was 7,656 statements: ten tell
/// the same, in a third of the processes. Since 2026-12-30 each takes some 20 more to find what
/// its session ran last, as none of them is at work: 810 to 1,126 and 20,894 to 30,522 steps.
const NEWS_FOR_ALL: Budget = Budget {
    statements: 1_900,
    steps: 46_000,
};

/// News of a limit comes to every wait at once, one in each session, and each is answered
/// with a look. What a look says of the limits and of who is signed in where is the same for
/// all of them, so the daemon works that out once, and for each only what its session is.
#[test]
fn news_of_a_limit_is_worked_out_once_for_all_who_wait() {
    let mut engine = Engine::with_inbox(HEAVY);
    let sessions = &made(HEAVY).sessions;
    let asked = |engine: &Engine| {
        let asked = &engine.daemon.json("/")["requests"]["socket"]["/v1/look"];
        asked.as_u64().unwrap_or(0)
    };
    // Sessions that the store knows, as those of people are. Only what is new makes them
    // look again here: the interval is an hour.
    let waits: Vec<_> = (0..WAITS)
        .map(|nth| {
            let mut command = engine
                .home
                .command("wait --through-next-pause --model opus --interval 3600");
            scratch(&mut command, &engine.home);
            let session = &sessions[usize::try_from(nth).unwrap() * 7].id;
            command.env("CLAUDE_CODE_SESSION_ID", session);
            let quiet = command.stdout(Stdio::null()).stderr(Stdio::null());
            Ended(quiet.spawn().unwrap())
        })
        .collect();
    // Each asks for its look and then for the news after it, and then nothing.
    common::wait_for("all of them to rest", || asked(&engine) >= 2 * WAITS);
    let mut resting = asked(&engine);
    loop {
        thread::sleep(Duration::from_millis(1_500));
        let now = asked(&engine);
        if now == resting {
            break;
        }
        resting = now;
    }
    engine.since(|_| true);

    // A limit that one of the sessions was just told of, as most news is: of an account and
    // a session that the store knows, so that the readings are all that is new. The daemon
    // stores them, and answers each of those who wait with a look.
    let told = &sessions[0];
    let message = plugin_message(
        &account(told.account),
        now_ms(),
        &told.id,
        MODELS[told.model].0,
    );
    let inbox = engine.home.data().join("inbox");
    fs::write(inbox.join("plugin-1-told.json"), message).unwrap();
    // Each one that was answered asks for the news after that. On a busy machine an answer
    // can be a second old before its wait takes it: that one asks for a look of its own
    // then, which a guest's thread answers. Until nobody asks any more.
    common::wait_for("all of them to be told", || {
        asked(&engine) >= resting + WAITS
    });
    let mut again = asked(&engine);
    loop {
        thread::sleep(Duration::from_millis(1_500));
        let now = asked(&engine);
        if now == again {
            break;
        }
        again = now;
    }
    let told = engine.since(|thread| thread == pacer_daemon::LOOKS);
    let asks = again - resting;
    println!("cost: {WAITS} waits were told of a limit, and asked {asks} times after it");
    for wait in &waits {
        let pid = wait.0.id().to_string();
        let lives = Command::new("kill").args(["-0", &pid]).status().unwrap();
        assert!(lives.success(), "a wait ended");
    }
    let why = || told.dearest(6);
    within(
        "all who wait told of a limit: the daemon's statements for them",
        told.statements,
        NEWS_FOR_ALL.statements,
        why,
    );
    within(
        "all who wait told of a limit: the daemon's steps for them",
        told.all.steps,
        NEWS_FOR_ALL.steps,
        why,
    );
}

/// A process of a test, which ends with it however the test ends.
struct Ended(std::process::Child);

impl Drop for Ended {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// What a wait at rest may keep in memory of its own, in kB: twice the 880 that three runs
/// measured on Linux with glibc on 2026-12-24 (864 to 888; with musl 176), asleep at a daemon
/// with no store open. With one open it kept 2,300 over this test's small store, and on a Mac
/// a release build held 18 MB over a real store in each of 30 sessions before it let go
/// between looks, most of it what its last look had read, and 15 MB since.
#[cfg(target_os = "linux")]
const WAIT_RESIDENT_KB: u64 = 1_800;

/// The memory that a process has in use and that no file is behind: Linux only, where the
/// kernel says.
#[cfg(target_os = "linux")]
fn resident_of_its_own(pid: u32) -> u64 {
    let status = fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    let line = status
        .lines()
        .find_map(|line| line.strip_prefix("RssAnon:"));
    let kb = line.unwrap().trim().trim_end_matches("kB").trim();
    kb.parse().unwrap()
}

/// Six seconds of a daemon that has nothing to take in and nobody to answer: whatever a minute
/// of it does. The timers that a test can make sooner (alerts, widgets, the port) go off many
/// times, the look for news (every 2 s) a few times, the errands' glance (every 5 s) once.
fn idle() -> (Engine, Counts, Vec<String>) {
    let mut engine = Engine::with(HEAVY, |command| {
        let every = "200";
        command
            .env("PACER_TEST_ALERTS_EVERY_MS", every)
            .env("PACER_TEST_WIDGETS_EVERY_MS", every)
            .env("PACER_TEST_PORT_AGAIN_MS", every);
    });
    let files = |home: &Home| -> Vec<String> {
        let mut all: Vec<String> = fs::read_dir(home.data())
            .unwrap()
            .flatten()
            .map(|entry| {
                let meta = entry.metadata().unwrap();
                let name = entry.file_name().to_string_lossy().into_owned();
                format!("{name} {} {:?}", meta.len(), meta.modified().unwrap())
            })
            .collect();
        all.sort();
        all
    };
    // What it did as it started is done in a second or two.
    thread::sleep(Duration::from_secs(2));
    engine.since(|_| true);
    let before = files(&engine.home);
    thread::sleep(Duration::from_secs(6));
    let after = files(&engine.home);
    let changed = after
        .into_iter()
        .filter(|file| !before.contains(file))
        .collect();
    let counts = engine.since(|_| true);
    (engine, counts, changed)
}

#[test]
fn an_idle_daemon_writes_nothing() {
    let (_engine, _, changed) = idle();
    within(
        "idle: files written",
        u64::try_from(changed.len()).unwrap(),
        0,
        || format!("{changed:?}"),
    );
}

/// No workstream has it yet: the thread of errands reads the settings at each of its glances,
/// 5 statements every 5 s on 2026-12-24.
#[test]
#[ignore = "no workstream yet: the errands read the settings every 5 s"]
fn an_idle_daemon_runs_no_statement() {
    let (_engine, counts, _) = idle();
    within("idle: statements", counts.statements, 0, || {
        counts.dearest(6)
    });
}

// ---------------------------------------------------------------------------------------------
// Agents at work.

/// What agents write to their transcripts for one answer each, in the first `sessions` sessions
/// of the made store: what a tool gave (about 21 kB), a copy or two of the answer while it
/// streams, and the finished answer, as [`tree`] has them. Dated `at`.
fn answers_written(made: &Made, home: &Home, dice: &mut Dice, sessions: usize, at: i64) {
    for session in made.sessions.iter().take(sessions) {
        let Planned { id, folder, .. } = session;
        let said = "the store reads a line of fn main() {}\\n".repeat(540);
        let turn = dice.next();
        let asked = format!(
            r#"{{"parentUuid":null,"isSidechain":false,"userType":"external","cwd":"{folder}","sessionId":"{id}","version":"2.1.353","gitBranch":"main","type":"user","message":{{"role":"user","content":[{{"tool_use_id":"toolu_{turn:x}","type":"tool_result","content":"{said}"}}]}},"uuid":"{id}-{turn:x}","timestamp":"{}"}}"#,
            moment(at)
        );
        let message = format!("msg_01{:022x}", dice.next());
        let request = format!("req_011C{:020x}", dice.next());
        let answer = r#"[{"type":"text","text":"Done: the store reads a line."}]"#;
        let model = MODELS[session.model].0;
        let tokens = [
            3,
            1 + dice.exponential(700.0),
            dice.below(180_000),
            dice.below(4_000),
            0,
        ];
        let early = [tokens[0], 1, tokens[2], tokens[3], 0];
        let line = |at, tokens, finished| {
            assistant_line(
                at, &message, &request, id, folder, model, tokens, finished, answer,
            )
        };
        let lines = [
            asked,
            line(at, early, false),
            line(at, early, false),
            line(at + 900, tokens, true),
        ];
        let name = folder.trim_start_matches('/').replace('/', "-");
        home.transcript(&format!("{name}/{id}.jsonl"), &lines);
    }
}

fn now_ms() -> i64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    i64::try_from(now.as_millis()).unwrap()
}

/// How many agents work at once: about as many sessions as a heavy user has open.
const AGENTS: usize = 30;

/// How many times each of them gets an answer, after a first one that is not counted: with it
/// the daemon comes upon their transcripts.
const ROUNDS: u64 = 4;

/// What the daemon's thread that takes things in does while [`AGENTS`] agents each get an answer,
/// [`ROUNDS`] times, six seconds apart: for one such round.
fn agents_at_work() -> Counts {
    let mut engine = Engine::start(HEAVY);
    let made = made(HEAVY);
    let mut dice = Dice(11);
    let apart = Duration::from_secs(6);
    answers_written(made, &engine.home, &mut dice, AGENTS, now_ms());
    thread::sleep(apart);
    engine.since(|_| true);
    for _ in 0..ROUNDS {
        answers_written(made, &engine.home, &mut dice, AGENTS, now_ms());
        thread::sleep(apart);
    }
    // What came in two parts is taken in five seconds apart.
    thread::sleep(apart);
    // In an app on a Mac it has a thread of its own, and elsewhere it is the first one.
    engine.since(|thread| thread == "follow" || thread == "main")
}

/// What a round of answers may cost the thread that takes them in.
const AT_WORK: Budget = Budget {
    statements: 1_700,
    steps: 45_000,
};

#[test]
fn what_agents_at_work_cost() {
    let counts = agents_at_work();
    let why = || counts.dearest(12);
    let what = format!("{AGENTS} agents' answers taken in");
    within(
        &format!("{what}: statements"),
        counts.statements / ROUNDS,
        AT_WORK.statements,
        why,
    );
    within(
        &format!("{what}: steps"),
        counts.all.steps / ROUNDS,
        AT_WORK.steps,
        why,
    );
}

// ---------------------------------------------------------------------------------------------
// The live estimates.

/// The thread that works the live estimates out.
const LIVE: &str = "live";

/// The routes whose answers ask for the live estimates.
const LIVE_ASKERS: [&str; 2] = ["/v1/limits", "/v1/snapshot"];

/// What the thread of the live estimates did since the byte `from` of the counts, once it did
/// nothing more for a second and a half.
fn live_work(engine: &Engine, from: u64) -> Counts {
    let read = || Counts::read(&engine.counts, from, |thread| thread == LIVE).unwrap();
    let mut before = read().0.statements;
    loop {
        thread::sleep(Duration::from_millis(1_500));
        let (counts, _) = read();
        if counts.statements == before {
            return counts;
        }
        before = counts.statements;
    }
}

/// What reading all of 71 days once may cost the thread: 28,212 statements and 3.84 million
/// steps when this was set, and 28,145 and 4.34 million since the time of each request is
/// compared where it is read (2026-12-24), which is what lets a change read the requests of
/// some minutes and not those of whole quarters of an hour. Not twice what was measured, as
/// the other budgets are: reading all of it two times is what this is here to catch, and that
/// was 40,442 statements and 6.7 million steps for the first answer alone, which asks about
/// one kind of limit after the other.
const LIVE_ALL: Budget = Budget {
    statements: 34_000,
    steps: 4_700_000,
};

/// And what taking on what is new may: what came since the newest meters that are kept, of
/// some minutes ago. 181 statements and 2,062 steps on 2026-12-24, where it was the hour
/// before now, read again: 200 statements and 5,600 steps.
const LIVE_NEW: Budget = Budget {
    statements: 400,
    steps: 4_500,
};

/// The live estimates read all of 71 days once, when they are first asked for, and after that
/// only what is new: not again for each of the answers that ask for them, and not when a
/// session says whose it is, which every session does when it starts. On 2026-12-24 that link
/// alone had all of it read again each time (6 to 12 s of a core on a heavy user's store, six
/// times in five minutes), as an answer between a write and its news had.
#[test]
fn what_the_live_estimates_cost() {
    let mut engine = Engine::start(HEAVY);
    engine.since(|_| true);
    let from = engine.read;
    for path in LIVE_ASKERS {
        engine.daemon.get(path);
    }
    let first = live_work(&engine, from);
    assert!(
        first.statements > 0,
        "nothing counted: is the thread {LIVE}?"
    );
    let why = || first.dearest(6);
    let what = "the live estimates, first asked for";
    let (statements, steps) = (first.statements, first.all.steps);
    within(
        &format!("{what}: statements"),
        statements,
        LIVE_ALL.statements,
        why,
    );
    within(&format!("{what}: steps"), steps, LIVE_ALL.steps, why);

    // Asked for again by all that ask: nothing is read.
    engine.since(|_| true);
    let from = engine.read;
    for _ in 0..3 {
        for path in LIVE_ASKERS {
            engine.daemon.get(path);
        }
    }
    let again = live_work(&engine, from);
    let why = || again.dearest(6);
    within(
        "the live estimates, asked for again: statements",
        again.statements,
        0,
        why,
    );

    // A session's first answer: the plugin says whose it is, and where its limits are.
    engine.since(|_| true);
    let from = engine.read;
    let (inbox, now) = (engine.home.data().join("inbox"), now_ms());
    fs::create_dir_all(&inbox).unwrap();
    let message = plugin_message(&account(0), now, "a-new-session", MODELS[0].0);
    fs::write(inbox.join(format!("plugin-new-{now}.json")), message).unwrap();
    common::wait_for("the message to be taken in", || {
        let left = fs::read_dir(&inbox).unwrap().flatten();
        left.filter(|it| it.path().is_file()).count() == 0
    });
    for path in LIVE_ASKERS {
        engine.daemon.get(path);
    }
    let linked = live_work(&engine, from);
    let why = || linked.dearest(6);
    let what = "the live estimates, after a session's first answer";
    let (statements, steps) = (linked.statements, linked.all.steps);
    within(
        &format!("{what}: statements"),
        statements,
        LIVE_NEW.statements,
        why,
    );
    within(&format!("{what}: steps"), steps, LIVE_NEW.steps, why);
}

/// The thread that keeps the widgets' file.
const WIDGETS: &str = "widgets";

/// What working out all that the widgets draw may cost, once the days before today are known:
/// 673 statements and 22,400 steps when this was set, the limits and how each filled being
/// most of it.
const WIDGETS_AGAIN: Budget = Budget {
    statements: 1_350,
    steps: 45_000,
};

/// The widgets' file is worked out again when the daemon has news, 15 s after the last time at
/// the soonest: this is what one such time costs on the heavy store, after a session's first
/// answer and after its next. (Whether it is then written is another matter: only when a widget
/// would show something else, `tests/widgets.rs`.)
#[test]
fn what_the_widgets_file_costs() {
    // Longer than this test looks for, so that what is counted is one time and no more.
    let every = Duration::from_millis(4_000);
    let mut engine = Engine::of(HEAVY, "daemon --widget-file ~/widgets.json", |command| {
        command.env("PACER_TEST_WIDGETS_EVERY_MS", every.as_millis().to_string());
    });
    let file = engine.home.path("widgets.json");
    common::wait_for("the widgets' file", || file.exists());
    let (inbox, now) = (engine.home.data().join("inbox"), now_ms());
    fs::create_dir_all(&inbox).unwrap();
    let message = plugin_message(&account(0), now, "a-new-session", MODELS[0].0);
    let first = widgets_once(&mut engine, every, || {
        fs::write(inbox.join(format!("plugin-new-{now}.json")), message).unwrap();
    });
    // Nearly all that is stored tells of no link, as this does, and every limit is worked out
    // with all of them: until 2026-12-24 any write had the next file read all 33,336 again.
    let later = now_ms();
    let message = plugin_message(&account(0), later, "a-new-session", MODELS[0].0).replace(
        r#""unified-5h-utilization":"0.25""#,
        r#""unified-5h-utilization":"0.31""#,
    );
    assert!(message.contains("0.31"));
    let next = widgets_once(&mut engine, every, || {
        fs::write(inbox.join(format!("plugin-next-{later}.json")), message).unwrap();
    });
    for (what, again) in [
        ("the widgets' file, worked out again", first),
        ("the widgets' file, after the next answer", next),
    ] {
        let why = || again.dearest(8);
        let (statements, steps) = (again.statements, again.all.steps);
        within(
            &format!("{what}: statements"),
            statements,
            WIDGETS_AGAIN.statements,
            why,
        );
        within(&format!("{what}: steps"), steps, WIDGETS_AGAIN.steps, why);
    }
}

/// What the thread [`WIDGETS`] did the first time after `news`, once it had had nothing to do
/// for twice as long as it waits between two times: for a while after it begins, the daemon looks
/// at the folders of the history, and a look that finds one is news.
fn widgets_once(engine: &mut Engine, every: Duration, news: impl FnOnce()) -> Counts {
    let is_widgets = |thread: &str| thread == WIDGETS;
    let start = Instant::now();
    loop {
        engine.since(|_| true);
        let from = engine.read;
        thread::sleep(every * 2);
        let (worked, _) = Counts::read(&engine.counts, from, is_widgets).unwrap();
        if worked.statements == 0 {
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(300),
            "the widgets' file is never at rest"
        );
    }
    engine.since(|_| true);
    let from = engine.read;
    news();
    let read = || Counts::read(&engine.counts, from, is_widgets).unwrap();
    common::wait_for("the file to be worked out again", || {
        read().0.statements > 0
    });
    thread::sleep(Duration::from_millis(1_500));
    read().0
}

/// What the Mac app asks for its first tab each time the daemon has news, as its asks were
/// counted on 2026-12-24. `{today}`, `{month}` (30 days before) and `{hour}` (an hour before now)
/// stand for moments, `{session}` for a session at work.
const DASHBOARD: [&str; 10] = [
    "/v1/snapshot",
    "/v1/usage?from={today}&grain=hour&by=model",
    "/v1/usage?from={today}&grain=all&by=model",
    "/v1/settings/alert.day_cost",
    "/v1/accounts",
    "/v1/usage?from={month}&grain=day&by=model",
    "/v1/usage?from={hour}&grain=all&by=model,session",
    "/v1/limits",
    "/v1/limits/forecast",
    "/v1/usage?grain=all&by=session&session={session}",
];

/// The routes of [`DASHBOARD`] as they are asked at `now`.
fn dashboard(made: &Made, now: i64) -> Vec<String> {
    let (today, hour) = (moment(now / DAY * DAY), moment(now - HOUR));
    let month = moment((now / DAY - 30) * DAY);
    let filled = DASHBOARD.iter().map(|route| {
        route
            .replace("{today}", &today[..10])
            .replace("{month}", &month[..10])
            .replace("{hour}", &format!("{}Z", &hour[..19]))
            .replace("{session}", &made.sessions[0].id)
    });
    filled.collect()
}

/// Of every account, what a session was told of its limits in each of the last 300 minutes:
/// as many readings as somebody has who works with several agents, where the made history has a
/// message each half hour.
fn told_each_minute(made: &Made, writer: &WriterId) -> Vec<Fact> {
    let told = every_message(made, writer).into_iter();
    let told = told.filter_map(|fact| match fact {
        Fact::Limit(reading) => Some(reading),
        _ => None,
    });
    let told = told.flat_map(|reading| {
        (1..300).map(move |minutes| {
            let mut reading = reading.clone();
            reading.at.0 -= minutes * MINUTE;
            Fact::Limit(reading)
        })
    });
    told.collect()
}

/// How many sessions are told of their limits in turn in a look by hand.
const TOLD: usize = 4;

/// For a look by hand at where a daemon's time goes while agents work (`perf stat -p`, `perf
/// record -p`, `sample`): a daemon on the heavy store, and [`AGENTS`] agents that each get an
/// answer every `PACER_COST_WORK_EVERY_MS` (6,000 unless said), for `PACER_COST_WORK_SECONDS`, of
/// the program that `PACER_COST_WORK_PROGRAM` names if it does. With `PACER_COST_WORK_APP` it is
/// asked what the app's first tab asks, a second after each time, with
/// `PACER_COST_WORK_WIDGETS` it keeps the widgets' file, and with `PACER_COST_WORK_WAITS` so many
/// of the sessions wait at it (`pacer wait`), after 300 minutes with a reading of each limit, and one
/// session is told of its limits each time. Its statements are not counted, as counting them is
/// most of what it would then do. It says how long the daemon had the processor.
#[test]
#[ignore = "by hand, with a profiler"]
fn agents_at_work_to_profile_by_hand() {
    let number = |name: &str, unless: u64| {
        let said = std::env::var(name).ok();
        said.and_then(|said| said.parse().ok()).unwrap_or(unless)
    };
    let seconds = number("PACER_COST_WORK_SECONDS", 60);
    let every = Duration::from_millis(number("PACER_COST_WORK_EVERY_MS", 6_000));
    let is_asked = std::env::var_os("PACER_COST_WORK_APP").is_some();
    let waits = usize::try_from(number("PACER_COST_WORK_WAITS", 0)).unwrap();
    let (home, made) = home_of(HEAVY);
    let inbox = home.data().join("inbox");
    if waits > 0 {
        fs::create_dir_all(&inbox).unwrap();
        let store = SqliteStore::open(&home.data()).unwrap();
        let mut ledger = store.writer(WriterRole::Command).unwrap();
        for facts in told_each_minute(made, store.id()).chunks(BATCH) {
            let batch = Batch {
                facts: facts.to_vec(),
                ..Batch::default()
            };
            ledger.apply(batch, &rules()).unwrap();
        }
    }
    // A program built as people get it, if one is named.
    let program =
        std::env::var("PACER_COST_WORK_PROGRAM").unwrap_or_else(|_| common::PACER.to_owned());
    let mut line = "daemon".to_owned();
    if std::env::var_os("PACER_COST_WORK_WIDGETS").is_some() {
        line = format!(
            "daemon --widget-file {}",
            home.path("widgets.json").display()
        );
    }
    let mut command = home.command_of(Path::new(&program), &line);
    scratch(&mut command, &home);
    let daemon = Daemon::started(command, &home);
    daemon.wait_until_up_to_date();
    let _waits: Vec<_> = (0..waits)
        .map(|nth| {
            let line = "wait --through-next-pause --model opus";
            let mut command = home.command_of(Path::new(&program), line);
            scratch(&mut command, &home);
            command.env("CLAUDE_CODE_SESSION_ID", &made.sessions[nth].id);
            let quiet = command.stdout(Stdio::null()).stderr(Stdio::null());
            Ended(quiet.spawn().unwrap())
        })
        .collect();
    let pid = daemon.process.id();
    println!("daemon {pid} in {}", home.path("").display());
    let spent = || {
        let mut ps = Command::new("ps");
        let told = ps.args(["-o", "time=,rss=", "-p", &pid.to_string()]);
        String::from_utf8(told.output().unwrap().stdout).unwrap()
    };
    let mut dice = Dice(11);
    let mut until = Instant::now();
    let mut round = 0;
    while round <= TOLD * 2 || Instant::now() < until {
        // What it does once after a start is not the work of agents, nor is what it does when it
        // first hears whose the sessions are that it is told of.
        if round == TOLD * 2 {
            println!("processor time and resident kB before: {}", spent().trim());
            until = Instant::now() + Duration::from_secs(seconds);
        }
        let began = Instant::now();
        answers_written(made, &home, &mut dice, AGENTS, now_ms());
        if waits > 0 {
            let told = &made.sessions[round % TOLD];
            let account = account(told.account);
            let model = MODELS[told.model].0;
            let message = plugin_message(&account, now_ms(), &told.id, model);
            fs::write(inbox.join(format!("plugin-1-{round}.json")), message).unwrap();
        }
        round += 1;
        thread::sleep(Duration::from_secs(1));
        if is_asked {
            for route in dashboard(made, now_ms()) {
                daemon.get(&route);
            }
        }
        thread::sleep(every.saturating_sub(began.elapsed()));
    }
    println!("and after {} times: {}", round - TOLD * 2, spent().trim());
}

/// Threads that a daemon has at rest.
#[cfg(target_os = "linux")]
const THREADS: u64 = 20;

/// The threads of a daemon at rest, and after many asks at once: Linux only, where the kernel
/// says.
#[cfg(target_os = "linux")]
#[test]
fn a_daemon_has_as_many_threads_after_many_asks_as_before() {
    let engine = Engine::start(HEAVY);
    let pid = engine.daemon.process.id();
    let rest = threads(pid);
    within("threads at rest", rest, THREADS, String::new);
    let asks: Vec<_> = (0..100)
        .map(|_| {
            let socket = engine.daemon.socket.clone();
            thread::spawn(move || {
                use std::io::{Read, Write};
                let mut line = std::os::unix::net::UnixStream::connect(socket).unwrap();
                let _ = line.write_all(b"GET /v1/limits HTTP/1.1\r\nHost: localhost\r\n\r\n");
                let mut answer = String::new();
                let _ = line.read_to_string(&mut answer);
            })
        })
        .collect();
    let most = threads(pid);
    for ask in asks {
        ask.join().unwrap();
    }
    // Four of the crew that answers stay (`STAYING`), made for the asks; the others end.
    wait_for("the threads to end", || threads(pid) <= rest + 4);
    println!("cost: threads during 100 asks at once: {most}");
}

/// How many threads a process has now.
#[cfg(target_os = "linux")]
fn threads(pid: u32) -> u64 {
    let status = fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    let line = status
        .lines()
        .find_map(|line| line.strip_prefix("Threads:"));
    line.unwrap().trim().parse().unwrap()
}

// ---------------------------------------------------------------------------------------------
// What the kernel is asked: Linux only, with `strace`.

/// What `strace` saw a program do: the files it opened, and the bytes it read and wrote, by
/// what they are of. Of a daemon only the number of files: it keeps its memory private
/// (`keep_memory_private`), so that no other program, `strace` included, can read the names
/// in it, and its counters in `/proc` are the system's to read.
#[cfg(target_os = "linux")]
#[derive(Debug, Default)]
struct Calls {
    opened: Vec<String>,
    /// Files whose size, time or presence were asked, as by `stat`.
    looked: u64,
    read: BTreeMap<&'static str, u64>,
    written: BTreeMap<&'static str, u64>,
}

#[cfg(target_os = "linux")]
impl Calls {
    const TRACED: &str = "openat,statx,newfstatat,faccessat,faccessat2,read,pread64,readv,preadv,preadv2,recvfrom,recvmsg,write,pwrite64,writev,pwritev,pwritev2,sendto,sendmsg";

    /// What a file is, for the sums.
    fn kind(path: &str) -> &'static str {
        if path.ends_with(".jsonl") {
            "transcripts"
        } else if path.contains("store.sqlite") {
            "store"
        } else {
            "other"
        }
    }

    /// Of the lines of `strace -f -y`. A call that was made while another thread made one is
    /// in two lines: it is counted where it ends.
    fn of(text: &str) -> Self {
        let mut calls = Self::default();
        let mut waiting: BTreeMap<&str, &str> = BTreeMap::new();
        // A file opened to read whose name `strace` could not read, by the thread and the
        // number it got: where it is among those opened.
        let mut unnamed: BTreeMap<(&str, u64), usize> = BTreeMap::new();
        for line in text.lines() {
            let Some((thread, call)) = line.split_once(' ') else {
                continue;
            };
            let call = call.trim_start();
            if let Some(began) = call.strip_suffix("<unfinished ...>") {
                waiting.insert(thread, began);
                continue;
            }
            let call = match call.strip_prefix("<... ") {
                Some(rest) => {
                    let Some((_, rest)) = rest.split_once(" resumed>") else {
                        continue;
                    };
                    // The two halves, as if it had been one line.
                    let Some(began) = waiting.remove(thread) else {
                        continue;
                    };
                    format!("{began}{rest}")
                }
                None => call.to_owned(),
            };
            // `strace` lines up what came back, after `) = `.
            let Some((made, result)) = call.rsplit_once(" = ") else {
                continue;
            };
            let Some((name, arguments)) = made.trim_end().split_once('(') else {
                continue;
            };
            let first = result.split(' ').next().unwrap_or_default();
            let Ok(bytes) = first.split('<').next().unwrap_or_default().parse::<u64>() else {
                // A call that failed, as with `-1 ENOENT`.
                continue;
            };
            // A file, as `5</a/file>`; to open, as `"/a/file"`.
            let path = |text: &str| {
                let inside = text.split_once('<').map(|(_, rest)| rest);
                inside
                    .and_then(|rest| rest.split_once('>'))
                    .map(|(path, _)| path.to_owned())
            };
            // The last thing a call was given. A call in two lines has a space before its `)`.
            let last = |arguments: &str| {
                let all = arguments.trim_end().trim_end_matches(')').trim_end();
                all.rsplit(", ").next().unwrap_or_default().to_owned()
            };
            match name {
                "statx" | "newfstatat" | "faccessat" | "faccessat2" => calls.looked += 1,
                "openat" => {
                    let named = arguments.split('"').nth(1).map(str::to_owned);
                    // Or the call as it was written, so that one that fails says what it was.
                    let named = named.filter(|name| !name.is_empty());
                    let named = named.or_else(|| path(result).filter(|name| !name.is_empty()));
                    if named.is_none() && last(arguments) == "O_RDONLY|O_CLOEXEC" {
                        unnamed.insert((thread, bytes), calls.opened.len());
                    }
                    calls.opened.push(named.unwrap_or_else(|| call.clone()));
                }
                "read" | "pread64" | "readv" | "preadv" | "preadv2" | "recvfrom" | "recvmsg" => {
                    // One byte of a file just opened is glibc's allocator, asking once in the
                    // life of a program whether memory may be given back to the system
                    // (`/proc/sys/vm/overcommit_memory`), the first time that a thread's heap
                    // has room to give. When that falls is the allocator's: it is no file of
                    // the answer's.
                    let file = arguments.split(',').next().and_then(|it| it.parse().ok());
                    let opened = file.and_then(|file: u64| unnamed.remove(&(thread, file)));
                    if let Some(place) = opened
                        && name == "read"
                        && last(arguments) == "1"
                        && bytes == 1
                    {
                        calls.opened.remove(place);
                        for at in unnamed.values_mut() {
                            *at -= usize::from(*at > place);
                        }
                        continue;
                    }
                    let kind = Self::kind(&path(arguments).unwrap_or_default());
                    *calls.read.entry(kind).or_default() += bytes;
                }
                "write" | "pwrite64" | "writev" | "pwritev" | "pwritev2" | "sendto" | "sendmsg" => {
                    let kind = Self::kind(&path(arguments).unwrap_or_default());
                    *calls.written.entry(kind).or_default() += bytes;
                }
                _ => {}
            }
        }
        calls
    }

    /// The arguments for `strace`, before the program it starts.
    fn traced(file: &Path) -> String {
        format!(
            "-f -qq -y -s 1 -e signal=none -e trace={} -o {}",
            Self::TRACED,
            file.display()
        )
    }
}

/// `strace`, where there is one.
#[cfg(target_os = "linux")]
fn strace() -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut folders = std::env::split_paths(&path).chain([PathBuf::from("/usr/bin")]);
    folders.find_map(|folder| Some(folder.join("strace")).filter(|it| it.is_file()))
}

/// `pacer daemon` under `strace`, in `home`.
#[cfg(target_os = "linux")]
struct Traced {
    daemon: Daemon,
    /// The daemon's, as `strace` is the process that was started.
    pid: u32,
    trace: PathBuf,
    read: usize,
}

#[cfg(target_os = "linux")]
impl Traced {
    fn start(strace: &Path, home: &Home) -> Self {
        let trace = home.path("trace.txt");
        let line = format!("{} {} daemon", Calls::traced(&trace), common::PACER);
        let mut command = home.command_of(strace, &line);
        scratch(&mut command, home);
        let daemon = Daemon::started(command, home);
        let strace = daemon.process.id();
        let children = fs::read_to_string(format!("/proc/{strace}/task/{strace}/children"));
        let pid = children
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .parse()
            .unwrap();
        Self {
            daemon,
            pid,
            trace,
            read: 0,
        }
    }

    /// What the threads that answer did since the last time. `strace` writes as it goes. The
    /// daemon's other threads work by their own clocks meanwhile (the file of paused sessions,
    /// what comes in), and what they open is not opened for the answer. Counted with it, they
    /// failed a run now and then: `/v1/usage`, first, one file opened; `/v1/accounts`, again,
    /// two looked at.
    fn since(&mut self) -> Calls {
        let text = fs::read_to_string(&self.trace).unwrap();
        let whole = text.rfind('\n').map_or(0, |end| end + 1);
        let mut names = BTreeMap::new();
        let mut answering = String::new();
        for line in text[self.read..whole].lines() {
            let thread = line.split(' ').next().unwrap_or_default();
            let name = names.entry(thread).or_insert_with(|| {
                let comm = format!("/proc/{}/task/{thread}/comm", self.pid);
                fs::read_to_string(comm).map(|name| name.trim_end().to_owned())
            });
            // A thread that is gone is one of the crew that answered and went: counted.
            let is_answering = match &*name {
                Ok(name) => name == pacer_daemon::GUEST,
                Err(_) => true,
            };
            if is_answering {
                answering.push_str(line);
                answering.push('\n');
            }
        }
        let calls = Calls::of(&answering);
        self.read = whole;
        calls
    }
}

#[cfg(target_os = "linux")]
impl Drop for Traced {
    fn drop(&mut self) {
        // `strace` lets go of what it follows when it is killed, and that would go on.
        let _ = Command::new("kill")
            .args(["-KILL", &self.pid.to_string()])
            .status();
    }
}

/// A tree of transcripts of about `bytes`, as Claude Code writes them and in the shape of a heavy
/// user's: what tools gave, which is most of it, and each answer as it streamed, some 29 KB and
/// three lines to a request, and files of about half a megabyte. With how many requests.
#[cfg(target_os = "linux")]
fn tree(home: &Path, bytes: usize) -> u64 {
    const WORDS: [&str; 8] = [
        "the ",
        "store ",
        "reads ",
        "a ",
        "line ",
        "of ",
        "fn main() ",
        "{}\\n",
    ];
    let text = |dice: &mut Dice, length: u64| -> String {
        let mut text = String::new();
        while (text.len() as u64) < length {
            text.push_str(WORDS[usize::try_from(dice.below(8)).unwrap()]);
        }
        text
    };
    let (mut dice, mut written, mut requests, mut session) = (Dice(7), 0, 0, 0);
    let mut at = 1_766_000_000_000_i64;
    while written < bytes {
        let id = dice.id();
        let cwd = folder(session % 12);
        let mut lines = vec![];
        for turn in 0..20 {
            at += 1_000 + i64::try_from(dice.below(30_000)).unwrap();
            let length = 200 + dice.exponential(21_000.0);
            let said = text(&mut dice, length);
            lines.push(format!(
                r#"{{"parentUuid":null,"isSidechain":false,"userType":"external","cwd":"{cwd}","sessionId":"{id}","version":"2.1.353","gitBranch":"main","type":"user","message":{{"role":"user","content":[{{"tool_use_id":"toolu_{turn}","type":"tool_result","content":"{said}"}}]}},"uuid":"{id}-{turn}","timestamp":"{}"}}"#,
                moment(at)
            ));
            let message = format!("msg_01{:022x}", dice.next());
            let request = format!("req_011C{:020x}", dice.next());
            let length = 100 + dice.exponential(2_500.0);
            let answer = format!(
                r#"[{{"type":"text","text":"{}"}}]"#,
                text(&mut dice, length)
            );
            let model = MODELS[usize::try_from(dice.below(4)).unwrap()].0;
            let tokens = [
                3,
                1 + dice.exponential(700.0),
                dice.below(180_000),
                dice.below(4_000),
                0,
            ];
            // Copies of it as it streams, before it is finished.
            for _ in 0..dice.below(3) {
                let early = [tokens[0], 1, tokens[2], tokens[3], 0];
                lines.push(assistant_line(
                    at, &message, &request, &id, &cwd, model, early, false, &answer,
                ));
            }
            lines.push(assistant_line(
                at + 900,
                &message,
                &request,
                &id,
                &cwd,
                model,
                tokens,
                true,
                &answer,
            ));
            requests += 1;
        }
        let name = format!(
            "{}/{id}.jsonl",
            cwd.trim_start_matches('/').replace('/', "-")
        );
        written += lines.iter().map(|line| line.len() + 1).sum::<usize>();
        let file = home.join(".claude/projects").join(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, lines.join("\n") + "\n").unwrap();
        session += 1;
    }
    requests
}

/// The bytes in the files of a folder and every folder in it.
#[cfg(target_os = "linux")]
fn size(folder: &Path) -> u64 {
    let entries = fs::read_dir(folder).unwrap().flatten();
    let each = entries.map(|entry| match entry.metadata().unwrap() {
        meta if meta.is_dir() => size(&entry.path()),
        meta => meta.len(),
    });
    each.sum()
}

/// `pacer usage` that finds 50 MB of transcripts and an empty store, and reads them all
/// first, as the daemon does when it starts: what it read and wrote.
#[cfg(target_os = "linux")]
fn cold(strace: &Path) -> (u64, u64, Calls) {
    let home = Home::new();
    let requests = tree(&home.path(""), TREE);
    let bytes = size(&home.path(".claude"));
    let trace = home.path("trace.txt");
    let line = format!(
        "{} {} usage all --json",
        Calls::traced(&trace),
        common::PACER
    );
    let mut command = home.command_of(strace, &line);
    scratch(&mut command, &home);
    let output = command.output().unwrap();
    let usage: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(usage["total"]["requests"], requests, "{usage}");
    let calls = Calls::of(&fs::read_to_string(&trace).unwrap());
    (bytes, size(&home.data()), calls)
}

/// A store written, in hundredths of what it holds at the end.
#[cfg(target_os = "linux")]
fn written(calls: &Calls, store: u64) -> u64 {
    calls.written.get("store").copied().unwrap_or(0) * 100 / store
}

#[cfg(target_os = "linux")]
#[test]
fn a_cold_read_reads_each_byte_once() {
    let Some(strace) = strace() else {
        println!("cost: no strace here, so nothing is counted of a cold read");
        return;
    };
    let (bytes, store, calls) = cold(&strace);
    println!("cost: a cold read of {bytes} bytes to a store of {store}: {calls:?}");
    let read = calls.read.get("transcripts").copied().unwrap_or(0);
    let why = || format!("{calls:?}");
    within("a cold read: transcripts read", read, bytes, why);
    within(
        "a cold read: the store read",
        calls.read.get("store").copied().unwrap_or(0),
        COLD.0,
        why,
    );
    within(
        "a cold read: the store written, in hundredths of it",
        written(&calls, store),
        COLD.1,
        why,
    );
    within(
        "a cold read: files opened",
        u64::try_from(calls.opened.len()).unwrap(),
        COLD.2,
        why,
    );
}

/// The bytes of transcripts that a cold read finds.
#[cfg(target_os = "linux")]
const TREE: usize = 50_000_000;

/// For the count by hand of instructions a byte (`core/docs/cost.md`): puts the tree of a cold
/// read in the home that `PACER_COST_TREE` names.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "by hand, on a computer that counts instructions"]
fn a_tree_to_count_by_hand() {
    let home = PathBuf::from(std::env::var_os("PACER_COST_TREE").unwrap());
    let requests = tree(&home, TREE);
    println!("{requests} requests, {} bytes", size(&home.join(".claude")));
}

/// Bytes of the store read, the store written in hundredths of it, and files opened.
#[cfg(target_os = "linux")]
const COLD: (u64, u64, u64) = (2_400_000, 530, 280);

/// Files opened to answer, the first time and again.
#[cfg(target_os = "linux")]
const OPENED: (u64, u64) = (0, 0);

#[cfg(target_os = "linux")]
#[test]
fn files_opened_for_an_answer() {
    let Some(strace) = strace() else {
        println!("cost: no strace here, so no file opened is counted");
        return;
    };
    let (home, _) = home_of(HEAVY);
    let mut engine = Traced::start(&strace, &home);
    engine.daemon.wait_until_up_to_date();
    for time in ["first", "again"] {
        for (path, _, _) in ASKED {
            engine.since();
            engine.daemon.get(path);
            // `strace` writes as it goes, but after the answer has left.
            thread::sleep(Duration::from_millis(100));
            let calls = engine.since();
            // The question read and the answer written: what `strace` saw of it is there.
            assert!(
                !calls.read.is_empty() && !calls.written.is_empty(),
                "{calls:?}"
            );
            let opened = u64::try_from(calls.opened.len()).unwrap();
            let budget = if time == "first" { OPENED.0 } else { OPENED.1 };
            within(
                &format!("{path}, {time}: files opened"),
                opened,
                budget,
                || format!("{:?}", calls.opened),
            );
            within(
                &format!("{path}, {time}: files looked at"),
                calls.looked,
                budget,
                String::new,
            );
        }
    }
}

/// Whether a statement changes the store.
fn is_write(sql: &str) -> bool {
    let sql = sql.trim_start().to_ascii_uppercase();
    ["INSERT", "UPDATE", "DELETE", "REPLACE"]
        .iter()
        .any(|word| sql.starts_with(word))
}

// ---------------------------------------------------------------------------------------------
// The Linux release: built with musl, with an allocator and a `memcpy` that no other build has
// (`src/allocator.rs`, `pacer_platform_native`'s `copies.rs`). These run only so built, and CI
// runs the three by the start of their names.

/// kB of memory of its own (no file's) that a daemon holds once the heavy store is read and
/// every route was asked once, and once many answers at once are given and what they freed is
/// given back. Not twice what was measured, as the other budgets: 33,400–34,100 and
/// 39,600–39,900 on a Linux box of 16 cores, two runs, and 33,900 and 42,700 on CI's runner
/// of 4, where the eight wait for one another longer. There musl's own allocator holds
/// 31,800–32,000 and 33,500–34,000, and mimalloc as it comes (a wait before a free page goes
/// back, and then only as a part of some later allocation) 42,900–45,900 and 49,800–66,100.
/// That is what these are to catch, so they are a tenth over the most that was measured.
#[cfg(all(target_os = "linux", target_env = "musl"))]
const HELD: (u64, u64) = (38_000, 47_000);

/// What the allocator keeps of a burst of answers.
#[cfg(all(target_os = "linux", target_env = "musl"))]
#[test]
fn the_linux_release_holds_little_more_after_many_answers_than_before() {
    let engine = Engine::start(HEAVY);
    let pid = engine.daemon.process.id();
    // Once, so that what an answer keeps for the next one (connections, plans) is there.
    for (path, _, _) in ASKED {
        engine.daemon.get(path);
    }
    thread::sleep(GIVEN_BACK);
    let rest = held(pid);
    within("kB held at rest", rest, HELD.0, String::new);
    // Eight at once, as many sessions ask: each the dear routes, five times over.
    let asks: Vec<_> = (0..8)
        .map(|_| {
            let socket = engine.daemon.socket.clone();
            thread::spawn(move || {
                use std::io::{Read, Write};
                for _ in 0..5 {
                    for (path, _, _) in ASKED {
                        let mut line = std::os::unix::net::UnixStream::connect(&socket).unwrap();
                        let ask = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\n\r\n");
                        let _ = line.write_all(ask.as_bytes());
                        let mut answer = String::new();
                        let _ = line.read_to_string(&mut answer);
                    }
                }
            })
        })
        .collect();
    let mut most = rest;
    while asks.iter().any(|ask| !ask.is_finished()) {
        most = most.max(held(pid));
        thread::sleep(Duration::from_millis(5));
    }
    for ask in asks {
        ask.join().unwrap();
    }
    thread::sleep(GIVEN_BACK);
    println!("cost: kB held during 8 asks at once, at the most seen: {most}");
    within("kB held after them", held(pid), HELD.1, String::new);
}

/// Longer than the crew waits before it gives memory back, and than it leaves between two of
/// those (`pacer_daemon`'s `crew.rs`: 250 ms and 10 s).
#[cfg(all(target_os = "linux", target_env = "musl"))]
const GIVEN_BACK: Duration = Duration::from_secs(12);

/// The resident memory of a process that is no file's, in kB.
#[cfg(all(target_os = "linux", target_env = "musl"))]
fn held(pid: u32) -> u64 {
    let status = fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    let line = status
        .lines()
        .find_map(|line| line.strip_prefix("RssAnon:"));
    let kb = line.unwrap().trim().trim_end_matches("kB");
    kb.trim().parse().unwrap()
}

/// Every name in the program with its place, as `nm` says.
#[cfg(all(target_os = "linux", target_env = "musl"))]
fn names() -> Vec<(String, String)> {
    let listed = Command::new("nm")
        .arg(env!("CARGO_BIN_EXE_pacer"))
        .output()
        .expect("nm, which comes with the C compiler");
    assert!(listed.status.success(), "{listed:?}");
    let listed = String::from_utf8_lossy(&listed.stdout);
    let named = listed.lines().filter_map(|line| {
        let mut words = line.split_whitespace();
        let (place, _, name) = (words.next()?, words.next()?, words.next()?);
        Some((name.to_owned(), place.to_owned()))
    });
    named.collect()
}

/// What Rust allocates goes to mimalloc. A program that names no allocator has the standard
/// library's way to the system's in it (`__rdl_alloc`, in a build for tests), and one that
/// names another has not.
#[cfg(all(target_os = "linux", target_env = "musl"))]
#[test]
fn the_linux_release_has_its_allocator() {
    let names = names();
    assert!(names.iter().any(|(name, _)| name == "mi_free"));
    let systems: Vec<_> = names
        .iter()
        .filter(|(name, _)| name.ends_with("__rdl_alloc"))
        .collect();
    assert!(systems.is_empty(), "{systems:?}");
}

/// Every copy of the program, SQLite's and the C library's too, is `copies.rs`'s: one place
/// for the three names. A linker that took the C library's would leave them apart.
#[cfg(all(target_os = "linux", target_env = "musl", target_arch = "x86_64"))]
#[test]
fn the_linux_release_copies_with_its_own() {
    let names = names();
    let place = |of: &str| {
        let found = names.iter().find(|(name, _)| name == of);
        &found.unwrap_or_else(|| panic!("no {of}")).1
    };
    assert_eq!(place("memcpy"), place("pacer_copy"));
    assert_eq!(place("memmove"), place("pacer_copy"));
}
