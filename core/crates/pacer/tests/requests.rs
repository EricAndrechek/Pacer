//! `pacer setup` and Claude Code's telemetry: what goes into the settings, for whom, and
//! that it comes out again. Never with the systemd of who runs the tests: they say that
//! somebody listens, and `core/install/test` has the real service.

// These tests start the program, and a helper that fails is a failed test.
#![allow(clippy::disallowed_methods, clippy::unwrap_used)]
#![cfg(unix)]

mod common;

use std::env::temp_dir;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::ops::Deref;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Mutex, MutexGuard, PoisonError};

use pacer_daemon::Intake;
use serde_json::{Value, json};

use common::{Daemon, Home, wait_for};

const YES: &str = "setup --yes --no-service";
const REMOVE: &str = "setup --remove --yes";
const OFF: &str = "setup --yes --no-service --no-background-requests";
const ASKED: &str = "setup --yes --no-service --background-requests";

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

/// A home while no other test has one, of this run or of another on this computer. Setup
/// looks which port is free by taking it for a moment, and each would begin with the same.
struct Alone {
    home: Home,
    _only: (File, MutexGuard<'static, ()>),
}

impl Deref for Alone {
    type Target = Home;

    fn deref(&self) -> &Home {
        &self.home
    }
}

fn home(text: &str) -> Alone {
    home_with(text, "data")
}

fn home_with(text: &str, data: &'static str) -> Alone {
    static ONE: Mutex<()> = Mutex::new(());
    let here = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    // A folder can be locked too, and it leaves no file behind.
    let anywhere = File::open(temp_dir()).unwrap();
    anywhere.lock().unwrap();
    let home = Home::with_data(data);
    fs::create_dir(home.path(".claude")).unwrap();
    fs::write(settings(&home), text).unwrap();
    fs::set_permissions(settings(&home), fs::Permissions::from_mode(0o644)).unwrap();
    Alone {
        home,
        _only: (anywhere, here),
    }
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

/// Where Claude Code sends its events, and the command that gives it the headers.
fn sends(home: &Home) -> Option<(String, String)> {
    let settings: Value = serde_json::from_str(&now(home).0).unwrap();
    Some((
        variable(home, "OTEL_EXPORTER_OTLP_LOGS_ENDPOINT")?,
        settings["otelHeadersHelper"].as_str()?.to_owned(),
    ))
}

/// What Claude Code has of such a command. It says nothing beside that, and never fails:
/// Claude Code would complain.
fn headers(command: &str) -> Value {
    let ended = Command::new("/bin/sh").args(["-c", command]).output();
    serde_json::from_str(&common::answer(&ended.unwrap())).unwrap()
}

/// What the door says to a message with these headers.
fn post(to: &str, headers: &Value) -> String {
    let to = to.strip_prefix("http://").unwrap();
    let (address, path) = to.split_once('/').unwrap();
    let headers = headers.as_object().unwrap().iter();
    let headers = headers.map(|(name, value)| format!("{name}: {}\r\n", value.as_str().unwrap()));
    let mut line = TcpStream::connect(address).unwrap();
    let head = format!(
        "POST /{path} HTTP/1.1\r\nHost: {address}\r\n{}\
         Content-Type: application/json\r\nContent-Length: 2\r\n\r\n{{}}",
        headers.collect::<String>()
    );
    line.write_all(head.as_bytes()).unwrap();
    let mut answer = String::new();
    line.read_to_string(&mut answer).unwrap();
    answer.lines().next().unwrap().to_owned()
}

/// Every file of the home with the token in it.
fn with_token(home: &Home, folder: &Path) -> Vec<PathBuf> {
    let kept = Intake::read(&home.data()).unwrap().unwrap();
    let mut found = vec![];
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(with_token(home, &path));
        } else if let Ok(text) = fs::read(&path) {
            let token = kept.token.expose().as_bytes();
            found.extend(
                text.windows(token.len())
                    .any(|it| it == token)
                    .then_some(path),
            );
        }
    }
    found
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
fn it_is_shown_and_comes_out_to_the_byte() {
    let home = home(SETTINGS);
    let shown = String::from_utf8(run(&home, "setup --no-service").stdout).unwrap();
    for entry in [
        "    +   \"CLAUDE_CODE_ENABLE_TELEMETRY\": \"1\",",
        "    + \"otelHeadersHelper\": \"cat '",
        "--no-background-requests",
    ] {
        assert!(shown.contains(entry), "{entry}: {shown}");
    }
    assert_eq!(now(&home), (SETTINGS.into(), 0o644));
    assert!(!home.data().exists());

    text(&home, YES);
    let (to, command) = sends(&home).unwrap();
    let kept = Intake::read(&home.data()).unwrap().unwrap();
    assert_eq!(to, format!("http://127.0.0.1:{}/v1/logs", kept.port));
    let shown = json!({ "x-pacer-token": kept.token.expose() });
    assert_eq!(headers(&command), shown);

    let before = now(&home);
    assert_eq!(before.1, 0o644);
    assert!(text(&home, YES).contains("nothing had to be changed"));
    assert_eq!(now(&home), before);
    text(&home, REMOVE);
    assert_eq!(now(&home), (SETTINGS.into(), 0o644));
    assert!(!home.data().exists());
}

/// Settings go into repositories, and what is on a screen into bug reports.
#[test]
fn the_token_is_in_one_file_and_on_no_screen() {
    let home = home(SETTINGS);
    let mut said = String::new();
    for line in [
        "setup --yes --no-service --statusline",
        "setup --no-service --background-requests --agents",
        "doctor",
        "doctor --json",
    ] {
        let ended = run(&home, line);
        said += &String::from_utf8([ended.stdout, ended.stderr].concat()).unwrap();
    }
    let file = home.data().join("pacer-headers.json");
    let found = with_token(&home, &home.path(""));
    assert_eq!(found, std::slice::from_ref(&file));
    let mode = fs::metadata(&file).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    let kept = Intake::read(&home.data()).unwrap().unwrap();
    assert!(!said.contains(kept.token.expose()), "{said}");
    text(&home, REMOVE);
    assert!(!file.exists());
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
    assert!(said.contains("    - otelHeadersHelper\n"), "{said}");
    assert!(!now(&home).0.contains("CLAUDE_CODE_ENABLE_TELEMETRY"));
    assert!(!now(&home).0.contains("otelHeadersHelper"));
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

/// The Mac app looks after the service itself, so setup cannot see whether there is one. The app
/// says what it wants each time.
#[cfg(target_os = "macos")]
#[test]
fn in_the_app_they_are_there_once_it_asks_for_them() {
    let home = home(SETTINGS);
    let program = home.path("Acme.app/Contents/MacOS/pacerd");
    common::put_program(Path::new(common::PACER), &program);
    let info = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict>\
                <key>CFBundleIdentifier</key><string>com.example.acme.unknown</string></dict></plist>\n";
    fs::write(home.path("Acme.app/Contents/Info.plist"), info).unwrap();
    let app = |line: &str| {
        let mut command = home.command_of(&program, line);
        command.env("PACER_SETUP_ONLY_IN", home.path(""));
        command.env("PACER_ASKED_BY", "app");
        common::answer(&command.output().unwrap())
    };

    app("setup --json --yes --limits --no-agents");
    assert_eq!(sends(&home), None);
    let shown = app("setup --json --limits --no-agents --background-requests");
    assert!(shown.contains("CLAUDE_CODE_ENABLE_TELEMETRY"), "{shown}");
    assert_eq!(sends(&home), None);
    app("setup --json --yes --limits --no-agents --background-requests");
    let sent = sends(&home).unwrap();

    // What is there stays right without a word, as after `pacer doctor` has sent somebody here.
    app("setup --json --yes --limits --no-agents");
    assert_eq!(sends(&home), Some(sent.clone()));
    let port = Intake::read(&home.data()).unwrap().unwrap().port;
    let another = TcpListener::bind(("127.0.0.1", port)).unwrap();
    app("setup --json --yes --limits --no-agents");
    assert_ne!(sends(&home).unwrap().0, sent.0);
    drop(another);

    app("setup --json --yes --limits --no-agents --no-background-requests");
    assert_eq!(sends(&home), None);
    assert_eq!(Intake::read(&home.data()).unwrap(), None);
}

#[test]
fn what_claude_code_is_told_works_and_another_program_at_the_port_is_seen() {
    // A shell would read much of this name as something else.
    let home = home_with(SETTINGS, "it's $a");
    text(&home, YES);
    let (to, command) = sends(&home).unwrap();
    let token = headers(&command);
    let port: u16 = to.split([':', '/']).nth(4).unwrap().parse().unwrap();

    let daemon = Daemon::start(&home);
    wait_for("the door", || daemon.json("/")["telemetry"].is_object());
    assert_eq!(post(&to, &token), "HTTP/1.1 200 OK");
    let tells = "Claude Code tells of each as it is made.";
    assert_eq!(says(&home).1, [("ok".into(), tells.into())]);
    assert_eq!(post(&to, &json!({})), "HTTP/1.1 401 Unauthorized");
    assert_eq!(says(&home).1[0].0, "note");
    assert!(text(&home, YES).contains("nothing had to be changed"));
    drop(daemon);
    assert_eq!(says(&home).1[0].0, "note");

    // Somebody else has the port now, and could have seen the token.
    let other = TcpListener::bind(("127.0.0.1", port)).unwrap();
    let (code, said) = says(&home);
    assert_eq!((code, said[0].0.as_str()), (1, "todo"));
    text(&home, YES);
    let (new, same) = sends(&home).unwrap();
    assert!(new != to && same == command);
    assert_ne!(headers(&command), token);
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
    assert_eq!(Intake::read(&home.data()).unwrap(), None);
    assert!(text(&home, ASKED).contains(why));
    text(&home, REMOVE);
    assert_eq!(now(&home), (theirs, 0o644));
}

/// There is one command for all that Claude Code sends, wherever it goes.
#[test]
fn somebodys_own_command_for_the_headers_stays() {
    let command = "/usr/local/bin/headers";
    let theirs = json!({ "otelHeadersHelper": command }).to_string();
    let home = home(&theirs);
    let why = "“otelHeadersHelper” is set in ~/.claude/settings.json, so Pacer leaves";
    for line in [YES, ASKED] {
        let said = text(&home, line);
        assert!(said.contains(why), "{said}");
        assert!(now(&home).0.contains(command));
        assert!(!now(&home).0.contains("OTEL_"));
    }
    assert_eq!(Intake::read(&home.data()).unwrap(), None);
    text(&home, REMOVE);
    assert_eq!(now(&home).0, theirs);

    // It came after Pacer's, and in its place.
    fs::write(settings(&home), SETTINGS).unwrap();
    text(&home, YES);
    let mut changed: Value = serde_json::from_str(&now(&home).0).unwrap();
    changed["otelHeadersHelper"] = command.into();
    fs::write(settings(&home), changed.to_string()).unwrap();
    let said = text(&home, YES);
    assert!(said.contains(why), "{said}");
    assert!(said.contains("- OTEL_LOGS_EXPORTER"), "{said}");
    assert!(now(&home).0.contains(command) && !now(&home).0.contains("OTEL_"));
    text(&home, REMOVE);
    let left: Value = serde_json::from_str(&now(&home).0).unwrap();
    let mut before: Value = serde_json::from_str(SETTINGS).unwrap();
    before["otelHeadersHelper"] = command.into();
    assert_eq!(left, before);

    // An organization's goes before Pacer's, which has nothing to do there then.
    fs::write(settings(&home), SETTINGS).unwrap();
    text(&home, YES);
    assert!(sends(&home).is_some());
    let managed = home.path(".claude/remote-settings.json");
    fs::write(managed, theirs).unwrap();
    let said = text(&home, YES);
    let why = "“otelHeadersHelper” is set in ~/.claude/remote-settings.json";
    assert!(said.contains(why), "{said}");
    assert_eq!(sends(&home), None);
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
}

/// An app or a shell that a session of Claude Code's started has the variable that turns
/// telemetry on from there, and no other. Pacer's own lines may be what it is from.
#[test]
fn what_a_session_passes_on_is_nobodys_word() {
    let home = home(SETTINGS);
    let within = |line: &str| {
        let mut command = command(&home, line);
        command.env("CLAUDECODE", "1");
        let ended = command.env("CLAUDE_CODE_ENABLE_TELEMETRY", "1").output();
        common::answer(&ended.unwrap())
    };
    text(&home, YES);
    text(&home, REMOVE);
    assert_eq!(sends(&home), None);
    within(ASKED);
    assert!(sends(&home).is_some());

    // Where the person's shell turned it on, its files say what it is for.
    text(&home, REMOVE);
    let theirs = "export CLAUDE_CODE_ENABLE_TELEMETRY=1\n";
    fs::write(home.path(".zshrc"), theirs).unwrap();
    let said = within(ASKED);
    let why = "“CLAUDE_CODE_ENABLE_TELEMETRY” is set in ~/.zshrc, so Pacer leaves";
    assert!(said.contains(why), "{said}");
    assert_eq!(sends(&home), None);
}

/// Each word that a program hears of why they are not told.
#[test]
fn a_program_hears_whether_they_are_told_and_why_not() {
    let home = home(SETTINGS);
    let of = |command: &mut Command| {
        let said: Value = serde_json::from_slice(&command.output().unwrap().stdout).unwrap();
        said["requests"].clone()
    };
    let told = |words: &str| {
        let line = format!("setup --json --no-service --limits --no-agents {words}");
        command(&home, &line)
    };
    const ON: &str = "--background-requests";
    // Nothing speaks against it, and nobody has said yes.
    assert_eq!(of(&mut told(ON)), json!({"on": false}));
    let off = json!({"on": false, "why": "declined"});
    assert_eq!(of(&mut told("--yes --no-background-requests")), off);
    let yes = "--yes --background-requests";
    assert_eq!(of(&mut told(yes)), json!({"on": true}));

    let mut in_shell = told(yes);
    in_shell.env("OTEL_LOGS_EXPORTER", "otlp");
    let other = json!({"on": false, "why": "other", "name": "OTEL_LOGS_EXPORTER"});
    assert_eq!(of(&mut in_shell), other);
    let theirs = json!({"env": {"OTEL_LOGS_EXPORTER": "otlp"}}).to_string();
    fs::write(settings(&home), theirs).unwrap();
    let mut in_file = other.clone();
    in_file["path"] = "~/.claude/settings.json".into();
    assert_eq!(of(&mut told(yes)), in_file);

    fs::write(settings(&home), SETTINGS).unwrap();
    let mut alone = told(yes);
    alone.env_remove("PACER_TEST_LISTENER");
    let why = json!({"on": false, "why": "no-service"});
    assert_eq!(of(&mut alone), why);
}

/// Dotfiles are shared between computers, and with everybody. Where there is no Pacer, the
/// command gives no headers and says nothing.
#[test]
fn it_goes_through_a_link_and_does_no_harm_where_there_is_no_pacer() {
    let home = home(SETTINGS);
    let real = home.path("dotfiles.json");
    fs::rename(settings(&home), &real).unwrap();
    symlink(&real, settings(&home)).unwrap();
    text(&home, YES);
    let (_, command) = sends(&home).unwrap();
    let elsewhere = command.replace("/data/", "/nowhere/");
    assert!(elsewhere != command && headers(&elsewhere) == json!({}));
    text(&home, REMOVE);
    assert!(settings(&home).is_symlink());
    assert_eq!(now(&home), (SETTINGS.into(), 0o644));
}

/// The person adds it, and then it is as if setup had.
#[test]
fn what_is_shown_for_a_file_that_is_read_only_is_all_there_is_to_add() {
    let home = home("{}");
    fs::set_permissions(settings(&home), fs::Permissions::from_mode(0o444)).unwrap();
    let ended = run(&home, YES);
    assert_eq!(ended.status.code(), Some(2));
    let said = String::from_utf8(ended.stdout).unwrap();
    let lines = said.lines().skip_while(|line| *line != "  {");
    let mut shown: String = lines.take_while(|line| *line != "  }").collect();
    shown.push('}');
    fs::set_permissions(settings(&home), fs::Permissions::from_mode(0o644)).unwrap();
    fs::write(settings(&home), &shown).unwrap();
    fs::set_permissions(settings(&home), fs::Permissions::from_mode(0o444)).unwrap();
    assert!(text(&home, YES).contains("nothing had to be changed"));
    let (to, command) = sends(&home).unwrap();
    let kept = Intake::read(&home.data()).unwrap().unwrap();
    assert!(to.contains(&kept.port.to_string()));
    assert_eq!(headers(&command)["x-pacer-token"], kept.token.expose());

    // What cannot be read could have somebody's own in it.
    fs::set_permissions(settings(&home), fs::Permissions::from_mode(0o644)).unwrap();
    fs::write(settings(&home), "// mine\n{}").unwrap();
    let said = String::from_utf8(run(&home, YES).stdout).unwrap();
    assert!(said.contains("Add this to it yourself"), "{said}");
    assert!(!said.contains("OTEL_"), "{said}");
}

#[test]
fn without_anybody_to_listen_nothing_is_sent() {
    let home = home(SETTINGS);
    let without = |line: &str| {
        let mut command = command(&home, line);
        command.env_remove("PACER_TEST_LISTENER").output().unwrap()
    };
    common::answer(&without(YES));
    assert_eq!(sends(&home), None);
    let asked = without(ASKED);
    let said = String::from_utf8(asked.stdout).unwrap();
    assert_eq!(asked.status.code(), Some(2));
    assert!(
        said.contains("only where Pacer's background service"),
        "{said}"
    );
    text(&home, YES);
    assert!(sends(&home).is_some());
    common::answer(&without(YES));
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
