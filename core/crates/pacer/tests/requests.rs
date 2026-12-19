//! `pacer setup` and Claude Code's telemetry: what goes into the settings, for whom, and
//! that it comes out again. There is no systemd here, so the tests say that somebody listens;
//! `core/install/test` has the real service.

// These tests start the program, and a helper that fails is a failed test.
#![allow(clippy::disallowed_methods, clippy::unwrap_used)]
#![cfg(unix)]

mod common;

use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::ops::Deref;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::{Mutex, MutexGuard, PoisonError};

use pacer_daemon::Intake;
use serde_json::{Value, json};

use common::{Daemon, Home, wait_for};

const YES: &str = "setup --yes";
const REMOVE: &str = "setup --remove --yes";
const OFF: &str = "setup --yes --no-background-requests";
const ASKED: &str = "setup --yes --background-requests";

const SETTINGS: &str =
    "{\r\n\t\"env\": { \"ANTHROPIC_MODEL\": \"opus\" },\r\n\t\"model\": \"opus\"\r\n}";

fn command(home: &Home, line: &str) -> Command {
    let mut command = home.command(line);
    command.env("PACER_SETUP_ONLY_IN", home.path(""));
    command.env("PACER_TEST_LISTENER", "1");
    command
}

fn run(home: &Home, line: &str) -> Output {
    command(home, line).output().unwrap()
}

fn text(home: &Home, line: &str) -> String {
    common::answer(&run(home, line))
}

fn settings(home: &Home) -> PathBuf {
    home.path(".claude/settings.json")
}

/// A home while no other test has one. Setup looks which port is free by taking it for a
/// moment, and each of these would begin with the same.
struct Alone {
    home: Home,
    _only: MutexGuard<'static, ()>,
}

impl Deref for Alone {
    type Target = Home;

    fn deref(&self) -> &Home {
        &self.home
    }
}

fn home(text: &str) -> Alone {
    static ONE: Mutex<()> = Mutex::new(());
    let only = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let home = Home::new();
    fs::create_dir(home.path(".claude")).unwrap();
    fs::write(settings(&home), text).unwrap();
    fs::set_permissions(settings(&home), fs::Permissions::from_mode(0o644)).unwrap();
    Alone { home, _only: only }
}

/// The text of the settings, and who may do what with them.
fn now(home: &Home) -> (String, u32) {
    let mode = fs::metadata(settings(home)).unwrap().permissions().mode();
    (fs::read_to_string(settings(home)).unwrap(), mode & 0o777)
}

fn variable(home: &Home, name: &str) -> Option<String> {
    let settings: Value = serde_json::from_str(&now(home).0).unwrap();
    settings["env"][name].as_str().map(str::to_owned)
}

/// Where Claude Code sends its events, and with what.
fn sends(home: &Home) -> Option<(String, String)> {
    let headers = variable(home, "OTEL_EXPORTER_OTLP_LOGS_HEADERS")?;
    Some((
        variable(home, "OTEL_EXPORTER_OTLP_LOGS_ENDPOINT")?,
        headers.strip_prefix("Authorization=")?.to_owned(),
    ))
}

fn says(home: &Home) -> (i32, Vec<(String, String)>) {
    let output = run(home, "doctor --json");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    let text = |value: &Value| value.as_str().unwrap().to_owned();
    let checks = report["checks"].as_array().unwrap().iter();
    let checks = checks.filter(|check| check["about"] == "requests");
    let checks = checks.map(|check| (text(&check["state"]), text(&check["text"])));
    (output.status.code().unwrap(), checks.collect())
}

#[test]
fn it_is_shown_and_comes_out_to_the_byte_and_to_the_mode() {
    let home = home(SETTINGS);
    let shown = String::from_utf8(run(&home, "setup").stdout).unwrap();
    for entry in [
        "    +   \"CLAUDE_CODE_ENABLE_TELEMETRY\": \"1\",",
        "\"OTEL_EXPORTER_OTLP_LOGS_HEADERS\": \"Authorization=Bearer pacer-…\"",
        "only you can read the file from then on",
        "--no-background-requests",
    ] {
        assert!(shown.contains(entry), "{entry}: {shown}");
    }
    assert_eq!(now(&home), (SETTINGS.into(), 0o644));
    assert!(!home.data().exists());

    let said = text(&home, YES);
    let (to, token) = sends(&home).unwrap();
    assert!(!said.contains(&token), "the token is on the screen");
    assert_eq!(now(&home).1, 0o600);
    let kept = Intake::read(&home.data()).unwrap().unwrap();
    assert_eq!(to, format!("http://127.0.0.1:{}/v1/logs", kept.port));
    assert_eq!(token, format!("Bearer {}", kept.token.expose()));
    let kept = fs::metadata(home.data().join("telemetry.json")).unwrap();
    assert_eq!(kept.permissions().mode() & 0o777, 0o600);

    let before = now(&home);
    assert!(text(&home, YES).contains("nothing had to be changed"));
    assert_eq!(now(&home), before);
    text(&home, REMOVE);
    assert_eq!(now(&home), (SETTINGS.into(), 0o644));
    assert!(!home.data().exists());
}

#[test]
fn a_mode_that_somebody_set_since_stays() {
    let home = home(SETTINGS);
    text(&home, YES);
    fs::set_permissions(settings(&home), fs::Permissions::from_mode(0o660)).unwrap();
    let (code, said) = says(&home);
    assert_eq!((code, said.last().unwrap().0.as_str()), (1, "todo"));
    text(&home, REMOVE);
    assert_eq!(now(&home), (SETTINGS.into(), 0o660));
}

#[test]
fn a_no_is_remembered_and_a_yes_too() {
    let home = home(SETTINGS);
    text(&home, YES);
    let said = text(&home, OFF);
    assert!(
        said.contains("    - CLAUDE_CODE_ENABLE_TELEMETRY\n"),
        "{said}"
    );
    assert_eq!(sends(&home), None);
    assert_eq!(variable(&home, "CLAUDE_CODE_ENABLE_TELEMETRY"), None);
    assert_eq!(now(&home).1, 0o644);
    assert_eq!(Intake::read(&home.data()).unwrap(), None);
    assert!(text(&home, YES).contains("nothing had to be changed"));
    assert_eq!(sends(&home), None);
    text(&home, ASKED);
    assert!(sends(&home).is_some());
    text(&home, YES);
    assert!(sends(&home).is_some());
    text(&home, REMOVE);
    assert_eq!(now(&home), (SETTINGS.into(), 0o644));
}

#[test]
fn what_claude_code_is_told_works_and_another_program_at_the_port_is_seen() {
    let home = home(SETTINGS);
    text(&home, YES);
    let (to, token) = sends(&home).unwrap();
    let port: u16 = to.split([':', '/']).nth(4).unwrap().parse().unwrap();

    let daemon = Daemon::start(&home);
    wait_for("the door", || daemon.json("/")["telemetry"].is_object());
    let mut line = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let head = format!(
        "POST /v1/logs HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: {token}\r\n\
         Content-Type: application/json\r\nContent-Length: 2\r\n\r\n{{}}"
    );
    line.write_all(head.as_bytes()).unwrap();
    let mut answer = String::new();
    line.read_to_string(&mut answer).unwrap();
    assert!(answer.starts_with("HTTP/1.1 200 OK"), "{answer}");
    let tells = "Claude Code tells of each as it is made.";
    assert_eq!(says(&home).1, [("ok".into(), tells.into())]);
    assert!(text(&home, YES).contains("nothing had to be changed"));
    drop(daemon);
    assert_eq!(says(&home).1[0].0, "note");

    // Somebody else has the port now, and could have seen the token.
    let other = TcpListener::bind(("127.0.0.1", port)).unwrap();
    let (code, said) = says(&home);
    assert_eq!((code, said[0].0.as_str()), (1, "todo"));
    text(&home, YES);
    let (new, new_token) = sends(&home).unwrap();
    assert!(new != to && new_token != token);
    assert_eq!(says(&home).1[0].0, "note");
    drop(other);
    text(&home, REMOVE);
    assert_eq!(now(&home), (SETTINGS.into(), 0o644));
}

#[test]
fn what_is_set_up_for_something_else_stays() {
    let theirs = json!({ "env": { "OTEL_METRICS_EXPORTER": "otlp" } }).to_string();
    let home = home(&theirs);
    let said = text(&home, YES);
    let why = "“OTEL_METRICS_EXPORTER” is set in ~/.claude/settings.json";
    assert!(said.contains(why), "{said}");
    assert_eq!(sends(&home), None);
    assert!(now(&home).0.contains("pacer-readings"));
    assert_eq!(now(&home).1, 0o644);
    assert_eq!(Intake::read(&home.data()).unwrap(), None);
    assert!(text(&home, ASKED).contains(why));
    text(&home, REMOVE);
    assert_eq!(now(&home), (theirs, 0o644));
}

#[test]
fn a_shell_and_an_organization_have_a_say() {
    let home = home(SETTINGS);
    let in_shell = |line: &str| {
        let mut command = command(&home, line);
        let ended = command.env("OTEL_EXPORTER_OTLP_ENDPOINT", "https://otel.example");
        common::answer(&ended.output().unwrap())
    };
    let said = in_shell(YES);
    assert!(said.contains("is set in this shell"), "{said}");
    assert_eq!(sends(&home), None);
    // Another shell does not have it. Claude Code's settings go before the first one, so what
    // it is for would get nothing from then on.
    text(&home, YES);
    assert!(sends(&home).is_some());
    let mut doctor = command(&home, "doctor");
    doctor.env("OTEL_EXPORTER_OTLP_ENDPOINT", "https://otel.example");
    let said = String::from_utf8(doctor.output().unwrap().stdout).unwrap();
    assert!(said.contains("setup --no-background-requests"), "{said}");
    in_shell(YES);
    assert_eq!(sends(&home), None);
    text(&home, YES);
    // What Claude Code passes on to the programs it starts is Pacer's own.
    let mut within = command(&home, YES);
    let within = within.env("CLAUDE_CODE_ENABLE_TELEMETRY", "1").output();
    assert!(common::answer(&within.unwrap()).contains("nothing had to be changed"));

    // It comes with the login, and Pacer's own goes.
    let managed = json!({ "env": { "CLAUDE_CODE_ENABLE_TELEMETRY": "0" } }).to_string();
    fs::write(home.path(".claude/remote-settings.json"), managed).unwrap();
    let said = text(&home, YES);
    assert!(
        said.contains("~/.claude/remote-settings.json, so Pacer leaves"),
        "{said}"
    );
    assert_eq!(sends(&home), None);
    assert_eq!(now(&home).1, 0o644);
}

/// Dotfiles are shared between computers, and with everybody.
#[test]
fn no_token_goes_through_a_link_unless_asked_to() {
    let home = home(SETTINGS);
    let real = home.path("dotfiles.json");
    fs::rename(settings(&home), &real).unwrap();
    symlink(&real, settings(&home)).unwrap();
    let said = text(&home, YES);
    assert!(said.contains("settings.json is a link"), "{said}");
    assert_eq!(sends(&home), None);
    text(&home, ASKED);
    assert!(sends(&home).is_some());
    let before = now(&home);
    text(&home, YES);
    assert_eq!(now(&home), before);
    text(&home, REMOVE);
    assert!(settings(&home).is_symlink());
    assert_eq!(now(&home), (SETTINGS.into(), 0o644));
}

#[test]
fn without_anybody_to_listen_nothing_is_sent() {
    let home = home(SETTINGS);
    let without = |line: &str| {
        let mut command = command(&home, line);
        command.env_remove("PACER_TEST_LISTENER").output().unwrap()
    };
    common::answer(&without("setup --yes --no-service"));
    assert_eq!(sends(&home), None);
    let asked = without("setup --yes --no-service --background-requests");
    let said = String::from_utf8(asked.stdout).unwrap();
    assert_eq!(asked.status.code(), Some(2));
    assert!(
        said.contains("only where Pacer's background service"),
        "{said}"
    );
    text(&home, YES);
    assert!(sends(&home).is_some());
    common::answer(&without("setup --yes --no-service"));
    assert_eq!(sends(&home), None, "the service is gone");
}

/// The power fails at every point.
#[test]
fn ended_anywhere_a_second_try_finishes() {
    for moment in ["locked", "copies", "record", "intake", "settings"] {
        let home = home(SETTINGS);
        let dies = |line: &str| {
            let mut command = command(&home, line);
            let ended = command.env("PACER_TEST_END_AT", moment).output().unwrap();
            assert!(ended.status.code().is_none(), "{moment}: {line}");
        };
        dies(YES);
        text(&home, REMOVE);
        assert_eq!(now(&home), (SETTINGS.into(), 0o644), "{moment}");
        dies(YES);
        text(&home, YES);
        let (to, _) = sends(&home).unwrap();
        let kept = Intake::read(&home.data()).unwrap().unwrap();
        assert!(to.contains(&kept.port.to_string()));
        assert!(text(&home, YES).contains("nothing had to be changed"));
        text(&home, REMOVE);
        assert_eq!(now(&home), (SETTINGS.into(), 0o644), "{moment}");
        assert!(!home.data().exists(), "{moment}");
    }
}
