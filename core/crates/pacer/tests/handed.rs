//! The small program that agents start for a gate and a status (`pacer-gate`): the daemon runs
//! what it hands on (`POST /v1/run`), and wherever that is not certain to come out as the whole
//! program has it, the whole program runs, in its place, and says the same. The recorded cases
//! through it are in `recorded/`.
//!
//! Every run here is in a home of its own, with its data folder named: never one that the
//! system would say is the home of whoever runs the tests.

#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;

use std::fs;
use std::io::{Read, Write};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use common::ports::{ask, free, parts, request};
use common::{Daemon, Home, OPUS, line, small_program};
use pacer_platform_native::files::user;
use serde_json::{Value, json};

/// In seconds.
fn now() -> i64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    i64::try_from(now.as_secs()).unwrap()
}

/// A home where the plugin told of room on both windows of a login.
fn home() -> Home {
    let home = Home::new();
    let inbox = home.data().join("inbox");
    fs::create_dir_all(&inbox).unwrap();
    let message = json!({
        "v": 1,
        "at": now() * 1000,
        "session": "s1",
        "client": "2.1.353",
        "account": "acme",
        "model": "claude-opus-5-5",
        "status": 200,
        "limits": {
            "unified-status": "allowed",
            "unified-5h-utilization": "0.3",
            "unified-5h-reset": (now() + 7_200).to_string(),
            "unified-7d-utilization": "0.2",
            "unified-7d-reset": (now() + 3 * 86_400).to_string(),
        },
    });
    fs::write(inbox.join("plugin-1-acme.json"), message.to_string()).unwrap();
    // Which a daemon reads last: once it has, it has read all.
    let noon = "2026-03-01T12:00:00.000";
    home.transcript("acme/s1.jsonl", &[line(noon, "1", OPUS, "/work/acme")]);
    home
}

/// Where the small program says whether the daemon ran it, and why not.
fn told_file(home: &Home) -> PathBuf {
    home.path("told")
}

/// What the small program said of each run since the last time, without the memory.
fn told(home: &Home) -> Vec<String> {
    let text = fs::read_to_string(told_file(home)).unwrap_or_default();
    let _ = fs::remove_file(told_file(home));
    let lines = text.lines().map(|line| line.split('\t').next().unwrap());
    lines.map(str::to_owned).collect()
}

/// `pacer-gate` with these words, in this home. It waits for a daemon as long as a test on a
/// busy machine may need: that it does not wait longer than it should is a test of its own.
fn small(home: &Home, line: &str) -> Command {
    let mut command = home.command_of(&small_program(), line);
    command
        .env("PACER_TEST_GATE_TOLD", told_file(home))
        .env("PACER_TEST_GATE_HEAD_MS", "10000");
    command
}

/// The exit code, what was written, and the files that sessions leave, from a home without
/// them.
type Came = (Option<i32>, String, String, Vec<String>);

fn came(home: &Home, mut command: Command) -> Came {
    let _ = fs::remove_dir_all(home.path(".claude/pace"));
    let output = command.output().unwrap();
    let pace = fs::read_dir(home.path(".claude/pace"))
        .into_iter()
        .flatten();
    let mut files: Vec<_> = pace
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    files.sort();
    (
        output.status.code(),
        String::from_utf8(output.stdout).unwrap(),
        String::from_utf8(output.stderr).unwrap(),
        files,
    )
}

/// What the small program and the whole one say to `line`, with `set` (or, where it is empty,
/// without) these variables for both: they must be the same. And what the small one said of
/// how it ran.
fn both(home: &Home, line: &str, set: &[(&str, &str)]) -> (String, String) {
    let with = |mut command: Command| {
        for (name, value) in set {
            match value.is_empty() {
                true => command.env_remove(name),
                false => command.env(name, value),
            };
        }
        command.current_dir(home.path(""));
        command
    };
    let through = came(home, with(small(home, line)));
    let said = told(home);
    let whole = came(home, with(home.command(line)));
    assert_eq!(through, whole, "{line}, {said:?}");
    assert_eq!(said.len(), 1, "{said:?}");
    (said[0].clone(), through.1)
}

#[test]
fn a_gate_and_a_status_are_run_by_the_daemon_as_the_program_runs_them() {
    if user() == 0 {
        return println!("skipped: the daemon runs nothing for root");
    }
    let home = home();
    let daemon = Daemon::start(&home);
    daemon.wait_until_up_to_date();
    let (said, out) = both(&home, "gate --model opus", &[]);
    assert_eq!(said, "ran");
    assert!(out.starts_with("pace: GO"), "{out}");
    let session = [(
        "CLAUDE_CODE_SESSION_ID",
        "0b6c1e2a-77aa-4c51-9e0d-5f3a2b1c0d9e",
    )];
    let (said, out) = both(&home, "gate --model=opus --margin 5", &session);
    assert_eq!(said, "ran");
    assert!(out.starts_with("pace: GO"), "{out}");
    // As the plugin asks, for a run that began with a login it does not say is its own: that
    // one reads the store itself, here in the daemon, as it would where it was started.
    let began = (now() * 1000).to_string();
    let plugin = [("PACE_BEGAN", began.as_str()), session[0]];
    let (said, out) = both(&home, "gate --model opus --hold", &plugin);
    assert_eq!(said, "ran");
    assert!(out.starts_with("pace: GO"), "{out}");
    // A status reads the verdict on file, which a gate leaves.
    let (said, out) = both(&home, "status --model opus", &[]);
    assert_eq!(said, "ran");
    assert!(!out.is_empty());
    // As the program says what was wrong with what it was asked.
    let (said, _) = both(&home, "gate --model opus --cap nine", &[]);
    assert_eq!(said, "ran");
}

/// Each of the ways that the small program runs the whole one instead, and why.
#[test]
fn where_the_daemon_cannot_run_it_the_whole_program_does_and_says_the_same() {
    let home = home();
    let (said, _) = both(&home, "gate --model opus", &[]);
    assert_eq!(said, "whole: no daemon");

    let daemon = Daemon::start(&home);
    daemon.wait_until_up_to_date();
    let elsewhere = home.path("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    let elsewhere = elsewhere.to_str().unwrap();
    let not_handed_on = "not a command that is handed on";
    let not_here = "the daemon does not run it";
    for (line, set, why) in [
        // Words that are not handed on.
        ("wait --help", &[][..], not_handed_on),
        ("gate --model opus --frobnicate", &[], not_handed_on),
        ("gate --model", &[], not_handed_on),
        ("report", &[], not_handed_on),
        // A data folder from wherever it was started, which the program does not take.
        (
            "gate --model opus",
            &[("PACER_DATA_DIR", "data")],
            "no data folder",
        ),
        // Started with what the daemon was not.
        ("gate --model opus", &[("TZ", "Europe/Paris")], not_here),
        (
            "gate --model opus",
            &[("XDG_CONFIG_HOME", elsewhere)],
            not_here,
        ),
        (
            "gate --model opus",
            &[("PACER_CONFIG_DIR", elsewhere)],
            not_here,
        ),
        ("gate --model opus", &[("HOME", elsewhere)], not_here),
        (
            "gate --model opus",
            &[("PACER_TEST_LOOK_PATIENCE_MS", "1000")],
            not_here,
        ),
        // A path from the folder that it was started in, which the daemon's is not.
        ("gate --model opus --state here.json", &[], not_here),
        ("gate --model opus --state=here.json", &[], not_here),
        (
            "status --model opus",
            &[("PACE_STATE", "here.json")],
            not_here,
        ),
        // The login it began with, which only its own folder of Claude's tells.
        (
            "gate --model opus",
            &[("PACE_BEGAN", "1"), ("CLAUDE_CONFIG_DIR", elsewhere)],
            not_here,
        ),
    ] {
        let (said, _) = both(&home, line, set);
        assert_eq!(said, format!("whole: {why}"), "{line} {set:?}");
    }
}

/// A daemon of another program file does not run it: a build of a branch beside the one
/// installed, or a version that replaced it, reads otherwise and says other words.
#[test]
fn a_daemon_of_another_program_does_not_run_it() {
    let home = home();
    let other = home.path("elsewhere/bin/pacer");
    common::put_program(Path::new(common::PACER), &other);
    let daemon = Daemon::of(&other, &home);
    daemon.wait_until_up_to_date();
    let (said, out) = both(&home, "gate --model opus", &[]);
    assert_eq!(said, "whole: the daemon does not run it");
    assert!(out.starts_with("pace: GO"), "{out}");
}

/// A socket where nobody answers, or where it is said that it runs and then nothing more.
#[test]
fn a_daemon_that_does_not_answer_in_time_is_not_waited_for() {
    for (head, why) in [
        ("", "whole: the daemon did not answer in time"),
        (
            "HTTP/1.1 200 OK\r\n\r\n",
            "whole: the daemon did not say all in time",
        ),
    ] {
        let home = home();
        let listener = UnixListener::bind(home.data().join("pacer.sock")).unwrap();
        thread::spawn(move || {
            let mut kept = vec![];
            for mut line in listener.incoming().flatten() {
                let _ = line.read(&mut [0; 4096]);
                let _ = line.write_all(head.as_bytes());
                kept.push(line);
            }
        });
        let set = [
            ("PACER_TEST_GATE_HEAD_MS", "400"),
            ("PACER_TEST_GATE_RUN_MS", "300"),
        ];
        let (said, out) = both(&home, "gate --model opus", &set);
        assert_eq!(said, why);
        assert!(out.starts_with("pace: GO"), "{out}");
    }
}

/// Where the connection ends once the daemon began, the whole program runs it once more: what
/// the daemon wrote it writes again, and what was said is said once.
#[test]
fn a_connection_that_ends_after_the_daemon_began_is_run_again_whole() {
    if user() == 0 {
        return println!("skipped: the daemon runs nothing for root");
    }
    let home = home();
    let mut command = home.command("daemon");
    command.env("PACER_TEST_RUN_UNSAID", "1");
    let daemon = Daemon::started(command, &home);
    daemon.wait_until_up_to_date();
    let set = [("PACER_TEST_RUN_UNSAID", "1")];
    let (said, out) = both(&home, "gate --model opus", &set);
    assert_eq!(said, "whole: an answer cut short");
    assert!(out.starts_with("pace: GO"), "{out}");
}

/// The daemon runs a command for the user it runs as, by what the system says of the other end
/// of the socket, and for nobody else.
#[test]
fn a_command_of_another_user_is_not_run() {
    if user() == 0 {
        return println!("skipped: the daemon runs nothing for root");
    }
    let home = home();
    let other = (user() + 1).to_string();
    let mut command = home.command("daemon");
    command.env("PACER_TEST_PEER_UID", &other);
    let daemon = Daemon::started(command, &home);
    daemon.wait_until_up_to_date();
    let body = "pacer-run 1\0program 1 1\0pid 1\0word gate\0";
    let answer = daemon.ask(&request("POST", "/v1/run", "", body));
    let refused = "A command is run here for the user this daemon runs as alone\n";
    assert_eq!(parts(&answer), (403, refused));
    // With the same variables of tests as the daemon, which are not what stops it.
    let set = [("PACER_TEST_PEER_UID", other.as_str())];
    let (said, _) = both(&home, "gate --model opus", &set);
    assert_eq!(said, "whole: the daemon does not run it");
}

/// Not at the port, whatever token it is shown: whoever may reach a port may be anybody.
#[test]
fn a_command_is_not_run_at_the_port() {
    let home = home();
    let mut command = home.command("daemon");
    command.env("PACER_TEST_PORT_AGAIN_MS", "50");
    let daemon = Daemon::started(command, &home);
    daemon.wait_until_up_to_date();
    let port = free();
    let opened = json!({ "port": port }).to_string();
    let opened = daemon.ask(&request("PUT", "/v1/settings/api.port", "", &opened));
    assert_eq!(parts(&opened).0, 200, "{opened}");
    let body = "pacer-run 1\0program 1 1\0pid 1\0word gate\0";
    let refused = "Commands are run for the owner of the socket pacer.sock alone\n";
    let run = |headers: &str| {
        common::wait_for("the port", || !common::ports::is_closed(port));
        ask(port, &request("POST", "/v1/run", headers, body))
    };
    // Where anybody is answered,
    assert_eq!(parts(&run("")), (403, refused));
    // and with the token that the port asks for.
    let token = r#"{"token":"acme-token-1234"}"#;
    let set = daemon.ask(&request("PUT", "/v1/api-token", "", token));
    assert_eq!(parts(&set).0, 200, "{set}");
    let with = "Authorization: Bearer acme-token-1234\r\n";
    assert_eq!(parts(&run(with)), (403, refused));
    assert_eq!(parts(&run("")).0, 401);
}

/// What the program does before a command after an update, it does not do for one that it
/// runs for the small program: renew what setup put into Claude Code. The daemon did that as
/// it started, and a new version starts a new daemon.
#[test]
fn a_command_that_is_handed_on_renews_nothing_of_setup() {
    if user() == 0 {
        return println!("skipped: the daemon runs nothing for root");
    }
    let home = home();
    let only_here = home.path("");
    let mut setup = home.command("setup --yes --no-service");
    let setup = setup
        .env("PACER_SETUP_ONLY_IN", &only_here)
        .output()
        .unwrap();
    assert!(setup.status.success(), "{setup:?}");
    let mut command = home.command("daemon");
    command.env("PACER_SETUP_ONLY_IN", &only_here);
    let daemon = Daemon::started(command, &home);
    daemon.wait_until_up_to_date();
    // As an older version of this program left it.
    let record = home.path("data/setup.json");
    let mut json: Value = serde_json::from_str(&fs::read_to_string(&record).unwrap()).unwrap();
    json["copies"]["version"] = "0.0.1".into();
    json["copies"]["mark"] = "old".into();
    fs::write(&record, json.to_string()).unwrap();
    let before = fs::read_to_string(&record).unwrap();

    let mut through = small(&home, "gate --model opus");
    let ran = through
        .env("PACER_SETUP_ONLY_IN", &only_here)
        .output()
        .unwrap();
    assert_eq!(told(&home), ["ran"], "{ran:?}");
    assert_eq!(fs::read_to_string(&record).unwrap(), before);

    let mut whole = home.command("gate --model opus");
    whole
        .env("PACER_SETUP_ONLY_IN", &only_here)
        .output()
        .unwrap();
    let json: Value = serde_json::from_str(&fs::read_to_string(&record).unwrap()).unwrap();
    assert_eq!(json["copies"]["version"], env!("CARGO_PKG_VERSION"));
}
