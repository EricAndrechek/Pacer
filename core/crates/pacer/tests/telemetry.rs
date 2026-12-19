//! What Claude Code sends to the daemon, beside the transcripts and in their absence.

#![cfg(unix)]
// A test that fails may say so, and these start the program.
#![allow(clippy::disallowed_methods, clippy::unwrap_used)]

use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;

use common::{Daemon, Home, OPUS, line, wait_for};
use pacer_daemon::Intake;
use serde_json::{Value, json};

mod common;

/// Real messages of a session that logged all it could, with `ACME-MARKER` wherever a person
/// could have written something.
const EVERYTHING_LOGGED: &str =
    include_str!("../../source-claude/src/telemetry/tests/everything-logged.json");
const ERRORS: &str = include_str!("../../source-claude/src/telemetry/tests/errors.json");

/// At a port from the system, as the first free one would be the same for tests that run at
/// the same time.
fn intake(home: &Home) -> Intake {
    let port = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = port.local_addr().unwrap().port();
    fs::create_dir_all(home.data()).unwrap();
    let saved = json!({ "port": port, "token": "acme-token" }).to_string();
    fs::write(home.data().join("telemetry.json"), saved).unwrap();
    let intake = Intake::read(&home.data()).unwrap().unwrap();
    assert_eq!(intake.port, port);
    intake
}

fn start(home: &Home) -> Daemon {
    let daemon = Daemon::start(home);
    wait_for("the door", || daemon.json("/")["telemetry"].is_object());
    daemon
}

fn post(to: &Intake, message: &str) -> String {
    let mut line = TcpStream::connect(("127.0.0.1", to.port)).unwrap();
    let head = format!(
        "POST /v1/logs HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {}\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\n\r\n",
        to.port,
        to.token.expose(),
        message.len()
    );
    line.write_all(head.as_bytes()).unwrap();
    line.write_all(message.as_bytes()).unwrap();
    let mut answer = String::new();
    line.read_to_string(&mut answer).unwrap();
    answer
}

/// What Claude Code says of the same answer as `common::line(_, id, …)`: 10 tokens read, 20
/// written, and for the rest what it was asked for.
fn told(at: i64, id: &str, source: &str) -> String {
    told_with(at, id, source, &json!({}))
}

/// The same, and these numbers.
fn told_with(at: i64, id: &str, source: &str, more: &Value) -> String {
    let text = |key: &str, value: &str| json!({ "key": key, "value": { "stringValue": value } });
    let number = |key: &str, value: u64| json!({ "key": key, "value": { "intValue": value } });
    let mut attributes = json!([
        text("event.name", "api_request"),
        text("session.id", "s1"),
        text("request_id", &format!("req-{id}")),
        text("model", OPUS),
        text("query_source", source),
        number("input_tokens", 10),
        number("output_tokens", 20),
        number("cache_read_tokens", 1000),
        number("cache_creation_tokens", 300),
        number("cache_creation_5m_tokens", 100),
        number("cache_creation_1h_tokens", 200),
        number("duration_ms", 1234),
    ]);
    let more = more.as_object().unwrap().iter();
    let more = more.map(|(key, value)| number(key, value.as_u64().unwrap()));
    attributes.as_array_mut().unwrap().extend(more);
    let resource = json!({ "attributes": [text("service.version", "3.0.0")] });
    let record = json!({ "timeUnixNano": format!("{at}000000"), "attributes": attributes });
    let logs = json!([{
        "scope": { "name": "com.anthropic.claude_code.events" },
        "logRecords": [record],
    }]);
    json!({ "resourceLogs": [{ "resource": resource, "scopeLogs": logs }] }).to_string()
}

/// 2026-03-05, 18:00:01 UTC.
const AT: i64 = 1_772_733_601_000;
const TIME: &str = "2026-03-05T18:00:01.020";

/// How many requests, and what they cost in millionths of a dollar.
fn count(home: &Home) -> (u64, u64) {
    let total = home.json("usage all")["total"].clone();
    let cost = total["cost_usd"].as_f64().unwrap_or_default();
    (
        total["requests"].as_u64().unwrap(),
        (cost * 1e6).round() as u64,
    )
}

#[test]
fn a_request_counts_once_whoever_tells_of_it_first() {
    let home = Home::new();
    home.transcript("acme/s1.jsonl", &[line(TIME, "a", OPUS, "/w/acme")]);
    let alone = count(&home);
    assert_eq!(alone, (1, 3675));

    let to = intake(&home);
    let mut daemon = start(&home);
    daemon.wait_until_up_to_date();
    // Known already from the transcript, then sent again as after an answer that got lost.
    for _ in 0..2 {
        assert!(post(&to, &told(AT, "a", "sdk")).starts_with("HTTP/1.1 200 "));
    }
    // Not known yet, and one that no transcript will ever have.
    post(&to, &told(AT + 5000, "b", "sdk"));
    post(&to, &told(AT + 6000, "c", "generate_session_title"));
    wait_for("all of them", || home.requests() == 3);
    assert_eq!(count(&home), (3, 3 * 3675));

    // It is killed, and what only it knew is still there.
    daemon.signal("-KILL");
    daemon.process.wait().unwrap();
    assert_eq!(count(&home), (3, 3 * 3675));
    let daemon = start(&home);
    let late = line("2026-03-05T18:00:06.010", "b", OPUS, "/w/acme");
    home.transcript("acme/s1.jsonl", &[late]);
    let by_project = || {
        let rows = home.json("usage all --by project")["rows"].clone();
        let rows = rows.as_array().unwrap().iter();
        let mut rows: Vec<_> = rows.map(|row| row["requests"].as_u64().unwrap()).collect();
        rows.sort_unstable();
        rows
    };
    // The transcript says where the second one was.
    wait_for("the transcript's copy", || by_project() == [1, 2]);
    assert_eq!(count(&home), (3, 3 * 3675));
    drop(daemon);
    assert_eq!(count(&home), (3, 3 * 3675));
}

/// Only telemetry has some requests, so nothing else says what is missing of those.
#[test]
fn a_kind_of_token_that_only_telemetry_tells_of_is_said_to_be_missing() {
    let home = Home::new();
    home.transcript("acme/s1.jsonl", &[line(TIME, "a", OPUS, "/w/acme")]);
    let to = intake(&home);
    let mut daemon = start(&home);
    daemon.wait_until_up_to_date();
    assert_eq!(home.json("usage all")["all_understood"], true);
    let new = json!({ "novel_cache_tokens": 500_000, "queue_ms": 1234 });
    post(&to, &told_with(AT, "b", "generate_session_title", &new));
    wait_for("the request", || home.requests() == 2);

    let check = |daemon: Option<&Daemon>| {
        let json = home.json("usage all");
        assert_eq!(json["all_understood"], false, "{json}");
        let [note] = &json["notes"].as_array().unwrap()[..] else {
            panic!("{json}");
        };
        assert_eq!(note["code"], "uncounted");
        let text = note["text"].as_str().unwrap();
        assert!(
            text.starts_with(
                "Claude Code 3.0.0 reports something that this Pacer does not count \
                 (novel_cache_tokens), on 2026-03-05, so more was used than is shown."
            ),
            "{text}"
        );
        // Those of its days and of no others.
        assert_eq!(home.json("usage 2026-03-01")["all_understood"], true);
        let doctor = home.run("doctor --json");
        let doctor: Value = serde_json::from_slice(&doctor.stdout).unwrap();
        let checks = doctor["checks"].as_array().unwrap().iter();
        let of_it: Vec<_> = checks.filter(|it| it["about"] == "transcripts").collect();
        assert_eq!(of_it.len(), 1, "{of_it:?}");
        assert_eq!(of_it[0]["counted"]["what"], "uncounted");
        let Some(daemon) = daemon else { return };
        let told = daemon.json("/v1/snapshot")["dataSource"].clone();
        assert_eq!(told["allUnderstood"], false);
        let names = &told["notUnderstood"][0]["numbers"];
        assert_eq!(names, &json!(["novel_cache_tokens"]));
    };
    check(Some(&daemon));
    // It was told once, and is known from then on.
    daemon.signal("-KILL");
    daemon.process.wait().unwrap();
    check(None);
    check(Some(&start(&home)));
}

#[test]
fn what_a_person_wrote_is_nowhere_afterwards() {
    let home = Home::new();
    let to = intake(&home);
    let mut daemon = start(&home);
    assert!(post(&to, EVERYTHING_LOGGED).starts_with("HTTP/1.1 200 "));
    assert!(post(&to, ERRORS).starts_with("HTTP/1.1 200 "));
    let broken = &EVERYTHING_LOGGED[..EVERYTHING_LOGGED.len() - 9];
    let mut answers = vec![post(&to, broken)];
    assert!(answers[0].starts_with("HTTP/1.1 400 "));
    wait_for("the requests", || home.requests() == 3);

    let session = "00000000-0000-4000-8000-000000000001";
    for path in [
        "/",
        "/v1/snapshot",
        "/v1/accounts",
        "/v1/sessions",
        "/v1/usage/models?days=400",
        "/v1/usage/daily?days=400",
        &format!("/v1/session?id={session}"),
    ] {
        answers.push(daemon.get(path));
    }
    answers.push(home.text("usage all --by session"));
    answers.push(home.text("usage all --by project --json"));
    daemon.signal("-TERM");
    daemon.process.wait().unwrap();
    answers.push(daemon.log());
    for answer in &answers {
        assert!(!answer.contains("MARKER"), "{answer}");
    }

    let files = fs::read_dir(home.data()).unwrap();
    let files = files.map(|file| file.unwrap().path());
    let files: Vec<_> = files.filter(|path| path.is_file()).collect();
    for file in &files {
        assert!(!has(file, b"MARKER"), "{}", file.display());
    }
    // It would be found: what is kept is there in plain words.
    assert!(files.iter().any(|file| has(file, b"claude-haiku-5-5")));
}

fn has(file: &Path, what: &[u8]) -> bool {
    let bytes = fs::read(file).unwrap();
    bytes.windows(what.len()).any(|at| at == what)
}

#[test]
fn it_begins_when_setup_says_so_and_goes_on_there_after_a_restart() {
    let home = Home::new();
    let daemon = Daemon::start(&home);
    assert!(daemon.json("/")["telemetry"].is_null());
    // While it runs. It is noticed within a few seconds.
    let to = intake(&home);
    wait_for("the door", || daemon.json("/")["telemetry"].is_object());
    let about = daemon.json("/")["telemetry"].clone();
    assert_eq!(
        about,
        json!({ "port": to.port, "refused": 0, "dropped": 0 })
    );
    post(&to, &told(AT, "a", "sdk"));
    let about = daemon.json("/")["telemetry"].clone();
    assert!(about["lastReceivedAt"].is_string(), "{about}");
    wait_for("the request", || home.requests() == 1);

    drop(daemon);
    let daemon = start(&home);
    assert_eq!(daemon.json("/")["telemetry"]["port"], to.port);
}
