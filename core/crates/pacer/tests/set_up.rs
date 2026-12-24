//! What people set up, through the program itself: at the daemon's routes, and by the commands
//! for those without a window.

#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use common::limits::{HOUR, World};
use common::{Daemon, Home, OPUS, line, many};
use serde_json::{Value, json};

const NOON: &str = "2026-03-01T12:00:00.000";

/// Two projects, each in a folder that is gone.
fn home() -> Home {
    let home = Home::new();
    home.transcript("acme/s1.jsonl", &[line(NOON, "1", OPUS, "/work/acme")]);
    home.transcript("globex/s2.jsonl", &[line(NOON, "2", OPUS, "/work/globex")]);
    home
}

fn asked(method: &str, path: &str, value: &str) -> String {
    let length = value.len();
    format!(
        "{method} {path} HTTP/1.1\r\nHost: localhost\r\nContent-Length: {length}\r\n\r\n{value}"
    )
}

/// The status and the body.
fn parts(answer: &str) -> (u16, &str) {
    let (head, body) = answer.split_once("\r\n\r\n").unwrap();
    (head[9..12].parse().unwrap(), body)
}

fn set(daemon: &Daemon, name: &str, value: &Value) -> Value {
    let path = format!("/v1/settings/{name}");
    let answer = daemon.ask(&asked("PUT", &path, &value.to_string()));
    let (status, body) = parts(&answer);
    assert_eq!(status, 200, "{answer}");
    serde_json::from_str(body).unwrap()
}

/// What each project is called, and how often each was used.
fn projects(home: &Home) -> Vec<(String, u64)> {
    let answer = home.json("usage all --by project");
    let rows = answer["rows"].as_array().unwrap().iter();
    let mut rows: Vec<_> = rows
        .map(|row| {
            let name = row["project_name"].as_str().unwrap().to_owned();
            (name, row["requests"].as_u64().unwrap())
        })
        .collect();
    rows.sort();
    rows
}

#[test]
fn a_change_is_one_request_and_whoever_shows_it_hears_of_it() {
    let home = home();
    let daemon = Daemon::start(&home);
    daemon.wait_until_up_to_date();
    daemon.wait_until_it_looked_for_logins();
    let before = daemon.json("/v1/settings")["revision"].as_u64().unwrap();
    let mut events = UnixStream::connect(&daemon.socket).unwrap();
    let request = format!("GET /v1/changes?since={before} HTTP/1.1\r\n\r\n");
    events.write_all(request.as_bytes()).unwrap();
    let mut events = BufReader::new(events).lines().map(Result::unwrap);
    let mut heard = || -> Value {
        let event = events.by_ref().find(|line| line.starts_with("data: "));
        serde_json::from_str(event.unwrap().strip_prefix("data: ").unwrap()).unwrap()
    };
    assert_eq!(heard()["topics"], json!(["limits"]));

    // Written as it is stored, whatever way it came.
    let set_to = set(&daemon, "alert.day_cost", &json!({ "usd": 30 }));
    assert_eq!(set_to["value"], json!({ "on": true, "usd": 30 }));
    assert!(set_to["saidAt"].is_string() && set_to["problem"].is_null());
    let news = heard();
    assert_eq!(news["topics"], json!(["accounts", "projects", "settings"]));
    assert!(news["revision"].as_u64().unwrap() <= set_to["revision"].as_u64().unwrap());

    // Taken back, what is the rule without it holds again.
    let answer = daemon.ask(&asked("DELETE", "/v1/settings/alert.day_cost", ""));
    let (status, body) = parts(&answer);
    let back: Value = serde_json::from_str(body).unwrap();
    assert_eq!((status, &back["value"]["usd"]), (200, &json!(50)));
    assert!(back["saidAt"].is_null());

    let all = daemon.json("/v1/settings");
    assert_eq!(all["settings"].as_array().unwrap().len(), 15);
}

#[test]
fn what_makes_no_sense_changes_nothing_and_is_said() {
    let home = home();
    let daemon = Daemon::start(&home);
    daemon.wait_until_up_to_date();
    let before = daemon.json("/v1/settings")["settings"].clone();
    for (path, value, status, says) in [
        ("alert.nothing", "true", 404, "none that a setting has"),
        ("alert.rule", "{}", 404, "does not say all"),
        ("alerts.on", "\"yes\"", 400, "neither true nor false"),
        ("alerts.on", "", 400, "no JSON"),
        ("collection/c1", "{}", 400, "name is missing"),
        (
            "alert.rule/r1",
            r#"{"name":"x","metric":"day_cost","above":1,"account":"nobody"}"#,
            400,
            "Unknown account \"nobody\"",
        ),
    ] {
        let path = format!("/v1/settings/{path}");
        let answer = daemon.ask(&asked("PUT", &path, value));
        let (got, text) = parts(&answer);
        assert_eq!(got, status, "{path}: {answer}");
        assert!(text.contains(says), "{path}: {text}");
    }
    let answer = daemon.ask("PUT /v1/settings/alerts.on HTTP/1.1\r\n\r\n");
    assert_eq!(parts(&answer).0, 411);
    let answer = daemon.ask(&asked("POST", "/v1/settings/alerts.on", "true"));
    assert!(
        answer.contains("\r\nAllow: GET, PUT, DELETE\r\n"),
        "{answer}"
    );
    let answer = daemon.ask(&asked("PUT", "/v1/snapshot", "true"));
    assert!(answer.contains("\r\nAllow: GET\r\n"), "{answer}");
    assert_eq!(daemon.json("/v1/settings")["settings"], before);
}

#[test]
fn what_somebody_calls_an_account_goes_before_every_other_name() {
    let mut world = World::new();
    let resets = world.now + HOUR;
    world.answer("s1", "acme-0001", 10, resets, &json!({}));
    world.answer("s2", "acme-0002", 20, resets, &json!({}));
    world.home.transcript("acme/s1.jsonl", &many(0..1));
    let daemon = Daemon::start(&world.home);
    daemon.wait_until_up_to_date();
    let names = || {
        let accounts = daemon.json("/v1/accounts");
        let mut accounts = accounts["accounts"].as_array().unwrap().iter();
        let account = accounts.find(|it| it["id"] == "acme-0001").unwrap();
        let metrics = daemon.get("/metrics");
        let its = "pacer_account_info{account=\"acme-0001\",name=\"";
        let name = metrics.lines().find_map(|line| line.strip_prefix(its));
        let name = name.unwrap().split('"').next().unwrap().to_owned();
        [
            account["label"].clone(),
            account["displayName"].clone(),
            name.into(),
        ]
    };
    let usual = ["Account 0001"; 3].map(Value::from);
    assert_eq!(names(), usual);

    // As it is called in every answer, and so it comes back.
    let given = set(
        &daemon,
        "account.name/acme-0001",
        &json!({ "name": " Work " }),
    );
    assert_eq!(given["value"], json!({ "name": "Work" }));
    assert_eq!(given["about"], json!(["acme-0001"]));
    assert_eq!(names(), ["Work"; 3].map(Value::from));
    // Numbers for servers of others have no address in them.
    set(
        &daemon,
        "account.name/acme-0001",
        &json!({ "name": "me@acme.test" }),
    );
    let [label, _, sent] = names();
    assert_eq!(
        (label, sent),
        (json!("me@acme.test"), json!("Account 0001"))
    );
    let path = "/v1/settings/account.name/nobody";
    let answer = daemon.ask(&asked("PUT", path, r#"{"name":"x"}"#));
    assert_eq!(parts(&answer).0, 400, "{answer}");

    daemon.ask(&asked("DELETE", "/v1/settings/account.name/acme-0001", ""));
    assert_eq!(names(), usual);
}

#[test]
fn a_change_does_not_wait_for_a_long_history() {
    let home = Home::new();
    home.transcript("acme/s1.jsonl", &many(0..30_000));
    let daemon = Daemon::start(&home);
    let start = Instant::now();
    set(&daemon, "alerts.on", &json!(true));
    let took = start.elapsed();
    let is_done = !daemon.json("/")["upToDate"].as_array().unwrap().is_empty();
    daemon.wait_until_up_to_date();
    let all = start.elapsed();
    assert!(
        is_done || took < all / 2 + Duration::from_millis(500),
        "{took:?} of {all:?}"
    );
    assert_eq!(home.requests(), 30_000);
}

#[test]
fn two_projects_are_joined_and_split_with_a_daemon_and_without() {
    let home = home();
    let two = vec![("acme".to_owned(), 1), ("globex".to_owned(), 1)];
    for with_daemon in [false, true] {
        let daemon = with_daemon.then(|| Daemon::start(&home));
        if let Some(daemon) = &daemon {
            daemon.wait_until_up_to_date();
        }
        assert_eq!(projects(&home), two);
        let said = home.text("projects join glob acme");
        assert!(
            said.ends_with(":/work/acme now, and shown as that.\n"),
            "{said}"
        );
        assert_eq!(projects(&home), [("acme".to_owned(), 2)]);
        let listed = home.text("projects");
        let lines: Vec<_> = listed.lines().collect();
        assert_eq!(lines.len(), 2, "{listed}");
        assert!(lines[0].starts_with("acme  ") && lines[1].contains(":/work/globex"));
        if let Some(daemon) = &daemon {
            let all = daemon.json("/v1/usage?by=project");
            assert_eq!(all["projects"].as_array().unwrap().len(), 1);
            let all = daemon.json("/v1/projects");
            assert_eq!(all["pairs"][0]["one"], true);
            let others = all["others"].as_array().unwrap();
            assert_eq!(others.len(), 1, "{all}");
            assert_eq!(others[0]["id"], all["pairs"][0]["project"]);
            assert_eq!(others[0]["name"], "globex");
            assert!(
                others[0]["path"]
                    .as_str()
                    .unwrap()
                    .ends_with("/work/globex")
            );
        }
        // By a name that is not shown any more.
        home.text("projects split globex acme");
        assert_eq!(projects(&home), two);
    }
    let failed = home.run("projects join nothing acme");
    assert_eq!(failed.status.code(), Some(1));
    let failed = home.run("projects join work acme");
    let said = String::from_utf8(failed.stderr).unwrap();
    assert!(said.contains("“work” can be folder:"), "{said}");
}

#[test]
fn a_setting_is_set_by_its_name_in_a_terminal() {
    let home = home();
    let set = home.text("config set project.budget/acme day_usd=20 week_usd=80");
    assert!(
        set.ends_with("= {\"day_usd\":20.0,\"on\":true,\"week_usd\":80.0}\n"),
        "{set}"
    );
    // The rest of it stays.
    home.text("config set project.budget/acme off");
    let budget = home.text("config get project.budget/acme");
    assert_eq!(
        budget,
        "{\"day_usd\":20.0,\"on\":false,\"week_usd\":80.0}\n"
    );
    let listed = home.text("projects");
    assert!(
        listed.contains("budget: $0.00 of $20.00 today, $0.00 of $80.00 in 7 days (off)"),
        "{listed}"
    );

    // Through the daemon it is the same.
    let daemon = Daemon::start(&home);
    daemon.wait_until_up_to_date();
    home.text("config unset project.budget/acme");
    let none = home.run("config get project.budget/acme");
    assert_eq!(none.status.code(), Some(2));
    let all = home.json("config");
    assert_eq!(all["settings"], daemon.json("/v1/settings")["settings"]);

    let wrong = home.run("config set alert.day_cost usd=0");
    assert_eq!(wrong.status.code(), Some(1));
    let said = String::from_utf8(wrong.stderr).unwrap();
    assert!(said.contains("usd is not more than 0"), "{said}");
}

#[cfg(feature = "online")]
#[test]
fn a_switch_and_its_own_command_say_the_same() {
    let home = home();
    for with_daemon in [false, true] {
        let _daemon = with_daemon.then(|| Daemon::start(&home));
        home.text("config set online.prices off");
        assert!(home.text("online").contains("Prices: off."));
        home.text("online prices on");
        assert_eq!(home.json("config get online.prices")["value"], true);
    }
}
