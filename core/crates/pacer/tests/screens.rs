//! What the app's windows are drawn from. `screens/questions.json` are questions, and beside
//! them is what is answered, laid out to be read: the cases of whoever writes a client. The
//! history is the one that the app's own code answered from, so the sums have to be its.
//!
//! An answer that is meant to be another one is written down by a run with `PACER_RECORD=1`.

#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use pacer_api::About;
use pacer_daemon::{Door, Hub, Parts, Server, TokenFile};
use pacer_domain::price::PriceFile;
use pacer_domain::settings::SettingName;
use pacer_domain::{
    Extras, Fact, FolderObservation, FolderState, Repository, Switcher, UtcMs, Zone,
};
use pacer_engine::Rules;
use pacer_ports::testing::ManualClock;
use pacer_ports::{Batch, Deriver, Store, WriterRole};
use pacer_source_claude::{API_WINDOWS, provider};
use pacer_store_sqlite::SqliteStore;
use serde_json::{Value, json};

use common::Home;
use common::history::{history, ms, names, stored, testdata};

/// What somebody set up in the last days of the history.
fn set_up(store: &SqliteStore, rules: &dyn Deriver, now: i64) {
    let id = |folder: &str| format!("folder:{}:{folder}", store.id());
    let (site, api) = (id("/work/acme/site"), id("/work/globex/api"));
    let account = "anthropic/bbbbbbbb-2222-4222-8222-0000000000b2";
    let mut at = now - 10_000;
    let said = [
        ("project.color", vec![&*site], json!({ "hex": "#2f80ed" })),
        (
            "project.budget",
            vec![&site],
            json!({ "day_usd": 1.5, "week_usd": 10 }),
        ),
        (
            "project.pair",
            vec![&api, &site],
            json!({ "project": api, "other": site, "one": false }),
        ),
        (
            "collection",
            vec!["c1"],
            json!({ "name": "Work", "hex": "#eb5757", "order": 1, "inside": ["c2"],
                    "except": [site] }),
        ),
        (
            "collection",
            vec!["c2"],
            json!({ "name": "Acme", "order": 2, "projects": [site] }),
        ),
        (
            "collection.folders",
            vec!["c1"],
            json!({ "folders": ["/work/*/api"] }),
        ),
        (
            "alert.limit",
            vec!["claude-code", API_WINDOWS[1].window],
            json!({ "at": [75, 90] }),
        ),
        (
            "alert.rule",
            vec!["r1"],
            json!({ "name": "Busy week", "metric": "week_cost", "above": 300,
                    "account": account }),
        ),
        ("alerts.on", vec![], json!(true)),
        // A newer Pacer's, which nobody here can use.
        ("alert.day_summary", vec![], json!({ "hour": "evening" })),
    ];
    let said = said.map(|(word, about, value)| {
        let about: Vec<_> = about.into_iter().map(str::to_owned).collect();
        let name = SettingName::of(word, &about).unwrap();
        at += 1000;
        name.change(Some(value), UtcMs(at), store.id().clone())
    });
    let looks = [
        look(store, now, "/work/acme/site", FolderState::Repository),
        look(store, now, "/work/globex/api", FolderState::Gone),
    ];
    let batch = Batch {
        facts: looks.into(),
        settings: said.into(),
        ..Batch::default()
    };
    let mut ledger = store.writer(WriterRole::Command).unwrap();
    ledger.apply(batch, rules).unwrap();
}

/// What was found at a folder, at its top if it is a repository.
fn look(store: &SqliteStore, at: i64, folder: &str, state: FolderState) -> Fact {
    let repository = (state == FolderState::Repository).then(|| Repository {
        main: folder.to_owned(),
        top: folder.to_owned(),
        ..Repository::default()
    });
    Fact::from(FolderObservation {
        provider: provider(),
        writer: store.id().clone(),
        at: UtcMs(at),
        folder: folder.to_owned(),
        state,
        temporary: false,
        repository,
        extras: Extras::default(),
    })
}

/// Answers from the history, as at its end, for as long as the test runs.
struct Window {
    socket: PathBuf,
    /// Of this store, and in the ids of its projects: another one each time.
    writer: String,
    _home: Home,
}

impl Window {
    fn open() -> Self {
        let (history, home) = (history(), Home::new());
        let store = stored(&history, &home);
        let rules = Rules::new(&PriceFile::read(&testdata("prices/list.json")).unwrap());
        set_up(&store, &rules, ms(&history.now).0);
        let writer = store.id().to_string();
        let hub = Hub::new(Parts {
            store: Arc::new(store),
            clock: Arc::new(ManualClock::at(ms(&history.now))),
            zone: Box::new(|_| Zone::utc()),
            names: names(),
            about: About::new("0", "w1".to_owned(), &[]),
            token: TokenFile::of(&home.path("")),
            switcher: Box::new(Switcher::default),
            say: Box::new(|_| {}),
        });
        let socket = home.path("pacer.sock");
        let door = Door::socket(&socket).unwrap();
        Server::new(&hub).answer_at(door).unwrap();
        Self {
            socket,
            writer,
            _home: home,
        }
    }

    fn ask(&self, question: &str) -> Value {
        let mut line = UnixStream::connect(&self.socket).unwrap();
        let request = format!("GET {question} HTTP/1.1\r\nHost: localhost\r\n\r\n");
        line.write_all(request.as_bytes()).unwrap();
        let mut answer = String::new();
        line.read_to_string(&mut answer).unwrap();
        let (head, body) = answer.split_once("\r\n\r\n").unwrap();
        assert!(head.starts_with("HTTP/1.1 200 "), "{question}: {answer}");
        let mut answer: Value = serde_json::from_str(&body.replace(&self.writer, "w1")).unwrap();
        // How a store counts is its own business.
        let revision = answer.as_object_mut().unwrap().get_mut("revision").unwrap();
        assert!(revision.is_u64(), "{question}: {revision}");
        *revision = 1.into();
        answer
    }
}

#[test]
fn every_question_is_answered_as_it_was() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/screens");
    let questions = fs::read_to_string(folder.join("questions.json")).unwrap();
    let questions: BTreeMap<String, String> = serde_json::from_str(&questions).unwrap();
    let window = Window::open();
    for (file, question) in questions {
        let answer = window.ask(&question);
        if std::env::var_os("PACER_RECORD").is_some() {
            let text = serde_json::to_string_pretty(&answer).unwrap();
            fs::write(folder.join(&file), text + "\n").unwrap();
        }
        let was = fs::read_to_string(folder.join(&file)).unwrap();
        let was: Value = serde_json::from_str(&was).unwrap();
        assert_eq!(answer, was, "{question}");
    }
}

const NUMBERS: [&str; 6] = [
    "input",
    "output",
    "cacheRead",
    "cacheCreation5m",
    "cacheCreation1h",
    "costUSD",
];

/// By what `fields` say of it, the numbers of each row.
fn numbers(rows: &Value, fields: &[&str]) -> BTreeMap<String, [i64; 6]> {
    let rows = rows.as_array().unwrap().iter().map(|row| {
        let of = fields.iter().map(|field| row[field].as_str().unwrap());
        // The app says 0 where no price is known. Both round their dollars differently, far
        // behind what anybody is shown.
        let number = |name: &str| (row[name].as_f64().unwrap_or(0.0) * 1e6).round() as i64;
        (of.collect::<Vec<_>>().join(" "), NUMBERS.map(number))
    });
    rows.collect()
}

#[test]
fn it_adds_up_to_what_the_app_says() {
    let window = Window::open();
    let app = |file: &str| -> Value { serde_json::from_str(&testdata(file)).unwrap() };

    let models = window.ask("/v1/usage?by=model");
    assert_eq!(
        numbers(&models["rows"], &["model"]),
        numbers(&app("api/usage-models.json")["models"], &["model"])
    );
    let days = window.ask("/v1/usage?from=2026-10-13&grain=day&by=model");
    assert_eq!(
        numbers(&days["rows"], &["date", "model"]),
        numbers(&app("api/usage-daily-3.json")["rows"], &["date", "model"])
    );
}

/// Each way to divide it, and each kind of token, is the same money.
#[test]
fn every_way_to_divide_it_is_the_same_sum() {
    let window = Window::open();
    let sum = |query: &str| {
        let answer = window.ask(&format!("/v1/usage?{query}"));
        let nano = |number: &Value| (number.as_f64().unwrap_or(0.0) * 1e9).round() as i64;
        let (mut requests, mut cost) = (0, 0);
        for row in answer["rows"].as_array().unwrap() {
            requests += row["requests"].as_u64().unwrap();
            cost += nano(&row["costUSD"]);
            let kinds = row["cost"]
                .as_object()
                .into_iter()
                .flat_map(|it| it.values());
            assert_eq!(kinds.map(nano).sum::<i64>(), nano(&row["costUSD"]), "{row}");
        }
        (requests, cost)
    };
    let whole = sum("");
    assert!(whole.0 > 10 && whole.1 > 0, "{whole:?}");
    for grain in ["month", "day", "hour", "quarter"] {
        assert_eq!(sum(&format!("grain={grain}")), whole, "{grain}");
    }
    for by in ["agent", "account", "project", "model", "session", "folder"] {
        assert_eq!(sum(&format!("by={by}")), whole, "{by}");
    }
    assert_eq!(
        sum("grain=hour&by=agent,account,project,model,session,folder"),
        whole
    );
}
