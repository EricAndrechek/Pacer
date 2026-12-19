//! The answers of the API are the app's: `testdata/api/history.json` in a store of the
//! core, and beside each question what the app's own code answered from the same
//! (`PacerCore/Tests/PacerCoreTests/APIVectorTests.swift`).

#![allow(clippy::unwrap_used)]

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use pacer_api::{WindowName, WindowNames};
use pacer_daemon::Keep;
use pacer_daemon::answers::Answers;
use pacer_domain::price::PriceFile;
use pacer_domain::{
    AccountId, AccountLink, Amount, Evidence, Extras, Fact, LimitReading, LimitScope, ModelId,
    Request, RequestId, SessionId, SourceId, TRANSCRIPT, Tokens, UtcMs, WindowId, WindowKind,
    WriterId, Zone,
};
use pacer_engine::Rules;
use pacer_ports::{Batch, Store, WriterRole};
use pacer_source_claude::{API_WINDOWS, provider};
use pacer_store_sqlite::SqliteStore;
use serde::Deserialize;

use common::Home;

/// What the app says of a window and the core cannot: `docs/api.md` has the reasons. An
/// account has an `isActive` too, and the core says that.
const NOT_SERVED: [&str; 3] = ["isActive", "severity", "burnPercentPerHour"];

/// What the core says and the app does not.
const NEW_HERE: [&str; 1] = ["allUnderstood"];

#[derive(Deserialize)]
struct History {
    now: String,
    accounts: Vec<Login>,
    requests: Vec<Asked>,
    readings: Vec<Reading>,
    questions: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Login {
    id: String,
    logged_in_since: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Asked {
    at: String,
    session: String,
    account: Option<String>,
    folder: String,
    model: String,
    input: u64,
    output: u64,
    cache_read: u64,
    cache_write5m: u64,
    cache_write1h: u64,
}

#[derive(Deserialize)]
struct Reading {
    at: String,
    account: String,
    windows: Vec<Window>,
}

#[derive(Deserialize)]
struct Window {
    window: String,
    model: Option<String>,
    percent: f64,
    resets: Option<String>,
}

/// `2026-10-15T20:00:00Z`, or with three places after the second.
fn ms(text: &str) -> UtcMs {
    let part = |from: usize, to: usize| text[from..to].parse::<i64>().unwrap();
    let (year, month, day) = (part(0, 4), part(5, 7), part(8, 10));
    let year = if month <= 2 { year - 1 } else { year };
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days = year * 365 + year / 4 - year / 100 + year / 400 + of_year - 719_468;
    let seconds = ((days * 24 + part(11, 13)) * 60 + part(14, 16)) * 60 + part(17, 19);
    let ms = if text.len() > 20 { part(20, 23) } else { 0 };
    UtcMs(seconds * 1000 + ms)
}

fn account(id: &str) -> AccountId {
    AccountId::in_realm("anthropic", id)
}

fn link(writer: &WriterId, at: UtcMs, id: &str, session: Option<&str>) -> Fact {
    Fact::from(AccountLink {
        provider: provider(),
        writer: writer.clone(),
        at,
        account: Some(account(id)),
        session: session.map(SessionId::new),
        login: None,
        evidence: Evidence::Response,
        plan: None,
        name: None,
        extras: Extras::default(),
    })
}

fn facts(history: &History, writer: &WriterId) -> Vec<Fact> {
    let mut facts = Vec::new();
    for login in &history.accounts {
        if let Some(since) = &login.logged_in_since {
            facts.push(link(writer, ms(since), &login.id, None));
        }
    }
    for (nth, asked) in history.requests.iter().enumerate() {
        let at = ms(&asked.at);
        if let Some(id) = &asked.account {
            facts.push(link(writer, at, id, Some(&asked.session)));
        }
        facts.push(Fact::from(Request {
            provider: provider(),
            writer: writer.clone(),
            other_writers: vec![],
            source: SourceId::new(TRANSCRIPT),
            reader: 1,
            at,
            id: RequestId::new(format!("r{nth}"), Some(format!("m{nth}"))),
            session: Some(SessionId::new(&asked.session)),
            other_sessions: vec![],
            turn: None,
            model: Some(ModelId::new(&asked.model)),
            folder: Some(asked.folder.clone()),
            other_folders: vec![],
            login: None,
            client: None,
            finished: true,
            tokens: Tokens {
                input: Some(asked.input),
                output: Some(asked.output),
                cache_read: Some(asked.cache_read),
                cache_write_5m: Some(asked.cache_write5m),
                cache_write_1h: Some(asked.cache_write1h),
                ..Tokens::default()
            },
            speed: None,
            region: None,
            cost: None,
            extras: Extras::default(),
        }));
    }
    for reading in &history.readings {
        for window in &reading.windows {
            let is_short = window.window == API_WINDOWS[0].window;
            let hours = if is_short { 5 } else { 7 * 24 };
            facts.push(Fact::from(LimitReading {
                provider: provider(),
                writer: writer.clone(),
                other_writers: vec![],
                at: ms(&reading.at),
                undated: false,
                source: SourceId::new("oauth"),
                account: Some(account(&reading.account)),
                linked: false,
                session: None,
                unheard: false,
                login: None,
                window: WindowId::new(&window.window),
                label: window.model.clone(),
                kind: WindowKind::Fixed,
                length_ms: Some(hours * 60 * 60 * 1000),
                scope: match window.model {
                    Some(_) => LimitScope::Model,
                    None => LimitScope::Account,
                },
                scope_of: window.model.clone(),
                scope_is_number: false,
                amount: Amount::share(window.percent / 100.0),
                step: None,
                low_by: None,
                starts: None,
                resets: window.resets.as_deref().map(ms),
                at_end: vec![],
                refusing: None,
                extras: Extras::default(),
            }));
        }
    }
    facts
}

/// The lines that say something, without those that the core does not serve of windows.
fn lines<'a>(answer: &'a str, question: &str) -> Vec<&'a str> {
    let lines = answer.lines().map(|line| line.trim_end_matches(','));
    let has_windows = question.starts_with("/v1/snapshot");
    let is_served = |line: &&str| {
        let field = line.trim_start().strip_prefix('"');
        let field = field.and_then(|rest| rest.split_once('"'));
        !field.is_some_and(|(field, _)| {
            NEW_HERE.contains(&field) || has_windows && NOT_SERVED.contains(&field)
        })
    };
    lines.filter(is_served).collect()
}

/// The same text. Dollars may differ in what the app's way of adding them up rounds.
fn is_same(ours: &str, apps: &str) -> bool {
    let number = |line: &str| -> Option<(String, f64)> {
        let (field, value) = line.split_once(" : ")?;
        Some((field.to_owned(), value.parse().ok()?))
    };
    ours == apps
        || number(ours).zip(number(apps)).is_some_and(|(ours, apps)| {
            ours.0 == apps.0 && ours.0.contains("USD") && (ours.1 - apps.1).abs() < 1e-9
        })
}

#[test]
fn every_question_is_answered_as_the_app_answers_it() {
    let testdata = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
    let read = |file: &str| fs::read_to_string(testdata.join(file)).unwrap();
    let history: History = serde_json::from_str(&read("api/history.json")).unwrap();

    let home = Home::new();
    let store = SqliteStore::open(&home.data()).unwrap();
    let rules = Rules::new(&PriceFile::read(&read("prices/list.json")).unwrap());
    let batch = Batch {
        facts: facts(&history, store.id()),
        ..Batch::default()
    };
    let mut ledger = store.writer(WriterRole::Command).unwrap();
    ledger.apply(batch, &rules).unwrap();
    drop(ledger);

    let now = ms(&history.now);
    let names = WindowNames::new(API_WINDOWS.map(|it| WindowName {
        window: it.window,
        field: it.field,
        label: it.label,
        group: it.group,
    }));
    let answers = Answers {
        store: &store,
        names: &names,
        keep: &Keep::default(),
        lag: None,
        zone: &Zone::utc(),
        now,
    };
    for (file, question) in &history.questions {
        let reply = pacer_daemon::reply(&answers, question).unwrap();
        assert_eq!(reply.status, 200, "{question}: {}", reply.body);
        let apps = read(&format!("api/{file}"));
        let (ours, apps) = (lines(&reply.body, question), lines(&apps, question));
        for (nth, (ours, apps)) in ours.iter().zip(&apps).enumerate() {
            assert!(
                is_same(ours, apps),
                "{question}, line {nth}: the app has {apps}, this {ours}"
            );
        }
        assert_eq!(ours.len(), apps.len(), "{question}");
    }
}
