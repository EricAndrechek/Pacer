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

use pacer_api::{About, HeldToken, Moment, SCHEMA_VERSION, TokenAdded, TokenRemoved};
use pacer_daemon::{Door, Hub, Parts, Refusal, Server, TokenDesk, TokenFile};
use pacer_domain::price::PriceFile;
use pacer_domain::settings::SettingName;
use pacer_domain::{
    AccountId, AccountLink, Amount, Evidence, Extras, Fact, FolderObservation, FolderState,
    LimitReading, LimitScope, ModelId, Repository, Request, RequestId, SessionId, SourceId,
    Switcher, TRANSCRIPT, Tokens, UtcMs, WindowId, WindowKind, Zone,
};
use pacer_engine::Rules;
use pacer_ports::testing::{ManualClock, SetSpend};
use pacer_ports::{
    AtMidnight, AtMonthEnd, Batch, Deriver, MonthOutlook, Secret, SpendOutlook, Spender, Store,
    WriterRole,
};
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
    let mut facts = vec![
        look(store, now, "/work/acme/site", FolderState::Repository),
        look(store, now, "/work/globex/api", FolderState::Gone),
    ];
    facts.extend(besides(store, now));
    let batch = Batch {
        facts,
        settings: said.into(),
        ..Batch::default()
    };
    let mut ledger = store.writer(WriterRole::Command).unwrap();
    ledger.apply(batch, rules).unwrap();
}

/// What some windows show besides: a worktree of a project, a week that was reset early, and
/// what was spent beyond the plan. Of no tokens and no money, so that every sum is still the
/// app's.
fn besides(store: &SqliteStore, now: i64) -> Vec<Fact> {
    const MINUTE: i64 = 60_000;
    let account = AccountId::in_realm("anthropic", "aaaaaaaa-1111-4111-8111-0000000000a1");
    let writer = store.id().clone();
    let (session, worktree_at) = (SessionId::new("s-fix"), now - 29 * 60 * MINUTE);
    let link = Fact::from(AccountLink {
        provider: provider(),
        writer: writer.clone(),
        at: UtcMs(worktree_at),
        account: Some(account.clone()),
        session: Some(session.clone()),
        login: None,
        evidence: Evidence::Response,
        plan: None,
        name: None,
        extras: Extras::default(),
    });
    // Cut off before it said anything, on a day and of a model that cost something anyway.
    let in_worktree = |id: &str, folder: &str| {
        Fact::from(Request {
            provider: provider(),
            writer: writer.clone(),
            other_writers: vec![],
            source: SourceId::new(TRANSCRIPT),
            reader: 1,
            at: UtcMs(worktree_at),
            id: RequestId::new(id, Some(format!("m-{id}"))),
            session: Some(session.clone()),
            other_sessions: vec![],
            turn: None,
            model: Some(ModelId::new("claude-opus-5-5")),
            folder: Some(format!("/work/acme/site/.worktrees/{folder}")),
            other_folders: vec![],
            login: None,
            client: None,
            finished: true,
            tokens: Tokens {
                input: Some(0),
                output: Some(0),
                ..Tokens::default()
            },
            speed: None,
            region: None,
            cost: None,
            extras: Extras::default(),
        })
    };
    // What the endpoint said of the week of `account` that is reset then, with what was spent
    // beyond the plan where it said that.
    let week = |account: &AccountId, resets: &str, minutes: i64, percent: f64, spent: bool| {
        let mut extras = Extras::default();
        let extra = json!({ "is_enabled": true, "monthly_limit": 5000, "used_credits": 1250,
            "utilization": 25.0, "currency": null });
        if spent {
            extras.set(&provider(), "extra_usage", extra);
        }
        Fact::from(LimitReading {
            provider: provider(),
            writer: writer.clone(),
            other_writers: vec![],
            at: UtcMs(now - minutes * MINUTE),
            undated: false,
            source: SourceId::new("usage-endpoint"),
            account: Some(account.clone()),
            linked: false,
            session: None,
            unheard: false,
            login: None,
            window: WindowId::new(API_WINDOWS[1].window),
            label: None,
            kind: WindowKind::Fixed,
            length_ms: Some(7 * 24 * 60 * MINUTE),
            scope: LimitScope::Account,
            scope_of: None,
            scope_is_number: false,
            amount: Amount::share(percent / 100.0),
            step: None,
            low_by: None,
            starts: None,
            resets: Some(ms(resets)),
            at_end: vec![],
            refusing: None,
            binding: None,
            severity: None,
            extras,
        })
    };
    let other = AccountId::in_realm("anthropic", "bbbbbbbb-2222-4222-8222-0000000000b2");
    let (its, others) = ("2026-10-19T15:00:00Z", "2026-10-20T10:00:00Z");
    vec![
        link,
        // In two worktrees, of which one in two places.
        in_worktree("r-fix", "fix"),
        in_worktree("r-fix-docs", "fix/docs"),
        in_worktree("r-try", "try"),
        // Beside what was read of it at the same moment: $12.50 of $50.
        week(&account, its, 5, 44.0, true),
        // Read low from 19:00 on, and used again since.
        week(&other, others, 120, 30.0, false),
        week(&other, others, 60, 2.0, false),
        week(&other, others, 50, 1.0, false),
    ]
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

/// What the Tokens card of Settings lists: three tokens of the account that is signed in, two of
/// the other, and one that has not answered yet. Who keeps them is the program's own; what the
/// daemon answers of them is the daemon's.
struct Desk {
    now: UtcMs,
}

impl TokenDesk for Desk {
    fn list(&self) -> pacer_api::Tokens {
        let at = |minutes: i64| Some(Moment(UtcMs(self.now.0 + minutes * 60_000)));
        let token = |fingerprint: &str, account: Option<&str>, source| HeldToken {
            fingerprint: fingerprint.to_owned(),
            account: account.map(str::to_owned),
            plan: None,
            source,
            is_kept: true,
            is_removable: true,
            ends_at: None,
            last_answer: Some("answered"),
            last_asked_at: None,
            next_ask_at: None,
            switcher_answered_at: None,
        };
        let signed_in = Some("aaaaaaaa-1111-4111-8111-0000000000a1");
        let other = Some("bbbbbbbb-2222-4222-8222-0000000000b2");
        // In the daemon's order: by account, the one that nobody knows first, and then by when
        // each is asked with next, those that are not again first.
        let tokens = vec![
            // Found a moment ago, and not asked with yet.
            HeldToken {
                is_kept: false,
                is_removable: false,
                last_answer: None,
                next_ask_at: at(0),
                switcher_answered_at: None,
                ..token("9e8d7c6b5a40", None, "claude-code")
            },
            // Claude Code's before its newer login, which Pacer kept.
            HeldToken {
                ends_at: at(90),
                last_answer: Some("too-often"),
                last_asked_at: at(-3),
                next_ask_at: at(0),
                switcher_answered_at: None,
                ..token("5d0e7a2c9b31", signed_in, "keychain")
            },
            HeldToken {
                plan: Some("Max 20x".to_owned()),
                last_asked_at: at(-2),
                next_ask_at: at(2),
                switcher_answered_at: None,
                ..token("77aa00bb11cc", signed_in, "desktop")
            },
            // Claude Code's own, while it has it.
            HeldToken {
                plan: Some("Max 20x".to_owned()),
                is_removable: false,
                ends_at: at(300),
                last_asked_at: at(-1),
                next_ask_at: at(4),
                switcher_answered_at: None,
                ..token("3f2a9c1b04de", signed_in, "keychain")
            },
            // Kept by Pacer 0.9 without saying where from, and asked with while the keychain switch is on.
            HeldToken {
                last_asked_at: at(-1),
                next_ask_at: at(5),
                switcher_answered_at: None,
                ..token("0f9e8d7c6b5a", signed_in, "imported")
            },
            // Written by a newer Pacer with a source this one does not know: kept, listed, never asked with.
            HeldToken {
                last_answer: None,
                ..token("d00dfeed0001", None, "unknown")
            },
            // Added by somebody, and over.
            HeldToken {
                ends_at: at(-60),
                last_answer: Some("signed-out"),
                last_asked_at: at(-61),
                ..token("1a2b3c4d5e6f", other, "added")
            },
            HeldToken {
                plan: Some("Pro".to_owned()),
                is_removable: false,
                last_asked_at: at(-4),
                next_ask_at: at(1),
                switcher_answered_at: None,
                ..token("c0ffee123456", other, "claude-swap")
            },
        ];
        pacer_api::Tokens {
            schema_version: SCHEMA_VERSION,
            generated_at: Moment(self.now),
            can_add: true,
            tokens,
        }
    }

    fn add(&self, _: Secret) -> Result<(TokenAdded, u16), Refusal> {
        Err(Refusal::new(409, "Nothing is added in this test."))
    }

    fn remove(&self, _: &str) -> Result<(TokenRemoved, u16), Refusal> {
        Err(Refusal::new(409, "Nothing is taken away in this test."))
    }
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
        let (writer, now) = (store.id().to_string(), ms(&history.now));
        let hub = Hub::new(Parts {
            store: Arc::new(store),
            clock: Arc::new(ManualClock::at(now)),
            zone: Box::new(|_| Zone::utc()),
            names: names(),
            about: About::new("0", "w1".to_owned(), &[]),
            token: TokenFile::of(&home.path("")),
            switcher: Box::new(Switcher::default),
            say: Box::new(|_| {}),
        });
        // What the daemon makes of what a forecaster says of the end of today, and of nothing yet:
        // its own is `pacer`'s, which works out every earlier day.
        hub.forecast_spend_with(|_| {
            let set = SetSpend::default();
            let said = AtMidnight {
                usd: 0.612_49,
                range: Some((0.5, 0.875_01)),
                rule: "past-same-kind-of-day".to_owned(),
                typical_miss: Some(0.183_49),
                days: 16,
            };
            set.set(Spender::Everybody, SpendOutlook::Said(said));
            // Of everybody, October has a request of no known price, so nothing is said; of the
            // account, the forecast as it is said.
            let month = AtMonthEnd {
                usd: 21.004,
                range: Some((14.0, 30.5)),
                rule: "last-four-weeks".to_owned(),
                typical_miss: Some(0.254_49),
            };
            set.set_month(Spender::Everybody, MonthOutlook::Said(month.clone()));
            // Of one account, the point alone.
            let account = AccountId::in_realm("anthropic", "bbbbbbbb-2222-4222-8222-0000000000b2");
            let month = AtMonthEnd {
                range: None,
                ..month
            };
            set.set_month(Spender::Account(account), MonthOutlook::Said(month));
            Box::new(set)
        });
        hub.tokens_with(Box::new(Desk { now }));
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
        // Of the accounts and the tokens nothing is said again by the revision.
        if question.starts_with("/v1/accounts") || question.starts_with("/v1/tokens") {
            return answer;
        }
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
