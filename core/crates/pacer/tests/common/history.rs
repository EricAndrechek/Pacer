//! `testdata/api/history.json`, an invented history, in a store of the core.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use pacer_api::{WindowName, WindowNames};
use pacer_domain::price::PriceFile;
use pacer_domain::{
    AccountId, AccountLink, Amount, Evidence, Extras, Fact, LimitReading, LimitScope, ModelId,
    Request, RequestId, SessionId, SourceId, TRANSCRIPT, Tokens, UtcMs, WindowId, WindowKind,
    WriterId,
};
use pacer_engine::Rules;
use pacer_ports::{Batch, Store, WriterRole};
use pacer_source_claude::{API_WINDOWS, provider};
use pacer_store_sqlite::SqliteStore;
use serde::Deserialize;

use super::Home;

#[derive(Deserialize)]
pub struct History {
    pub now: String,
    accounts: Vec<Login>,
    requests: Vec<Asked>,
    readings: Vec<Reading>,
    pub questions: BTreeMap<String, String>,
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
pub fn ms(text: &str) -> UtcMs {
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
                // The app kept both of the windows of a model, and of no other.
                binding: window.model.as_ref().map(|_| false),
                severity: window.model.as_ref().map(|_| "normal".to_owned()),
                extras: Extras::default(),
            }));
        }
    }
    facts
}

/// A file of `testdata`.
pub fn testdata(file: &str) -> String {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
    fs::read_to_string(folder.join(file)).unwrap()
}

pub fn history() -> History {
    serde_json::from_str(&testdata("api/history.json")).unwrap()
}

/// A store with all of it.
pub fn stored(history: &History, home: &Home) -> SqliteStore {
    let store = SqliteStore::open(&home.data()).unwrap();
    let rules = Rules::new(&PriceFile::read(&testdata("prices/list.json")).unwrap());
    let batch = Batch {
        facts: facts(history, store.id()),
        ..Batch::default()
    };
    let mut ledger = store.writer(WriterRole::Command).unwrap();
    ledger.apply(batch, &rules).unwrap();
    drop(ledger);
    store
}

/// As the program calls them.
pub fn names() -> WindowNames {
    WindowNames::new(API_WINDOWS.map(|it| WindowName {
        window: it.window,
        field: it.field,
        label: it.label,
        group: it.group,
    }))
}
