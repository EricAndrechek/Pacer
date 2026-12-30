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

use common::limits::{HOUR, World, sign_in};
use common::ports::{ask, free, parts, request};
use common::{Daemon, Home, OPUS, line, small_program};
use pacer_domain::Evidence;
use pacer_platform_native::files::user;
use serde_json::{Value, json};

/// In seconds.
fn now() -> i64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    i64::try_from(now.as_secs()).unwrap()
}

/// A home where the plugin told of room on both windows of a login.
fn home() -> Home {
    home_at("0.3")
}

/// The same where the shorter window is `used` full: `0.99` is a pause.
fn home_at(used: &str) -> Home {
    let home = Home::new();
    let inbox = home.data().join("inbox");
    fs::create_dir_all(&inbox).unwrap();
    // Half a minute from where another minute would be told: one run after the other must say
    // the same.
    let resets = |hours: i64| (now() + hours * 3_600 + 30).to_string();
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
            "unified-5h-utilization": used,
            "unified-5h-reset": resets(2),
            "unified-7d-utilization": "0.2",
            "unified-7d-reset": resets(72),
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
    both_in(home, "", line, set)
}

/// The same, started in `folder` of the home.
fn both_in(home: &Home, folder: &str, line: &str, set: &[(&str, &str)]) -> (String, String) {
    let with = |mut command: Command| {
        for (name, value) in set {
            match value.is_empty() {
                true => command.env_remove(name),
                false => command.env(name, value),
            };
        }
        command.current_dir(home.path(folder));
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
    let outside = |name: &str| format!("{elsewhere}/{name}");
    let (rc, env, beat) = (
        outside("rc.sh"),
        outside("env.json"),
        outside("rotation.json"),
    );
    let state = format!("gate --model opus --state {rc}");
    for (line, set, why) in [
        // Words that are not handed on: help the whole program writes, and a wait's own.
        ("wait --help", &[][..], not_handed_on),
        ("gate --help", &[], not_handed_on),
        ("status -h", &[], not_handed_on),
        ("gate --model opus --end-with-parent", &[], not_handed_on),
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
        // A file that the daemon would not write: from the folder that it was started in,
        // which the daemon's is not; outside the pace folder; or not by a plain name.
        ("gate --model opus --state here.json", &[], not_here),
        ("gate --model opus --state=here.json", &[], not_here),
        ("gate --model opus --state=", &[], not_here),
        (&state, &[], not_here),
        (
            "status --model opus",
            &[("PACE_STATE", "here.json")],
            not_here,
        ),
        // A gate: a status that finds none gates, and says so, and the one after it does not.
        ("gate --model opus", &[("PACE_STATE", &env)], not_here),
        ("gate --model opus", &[("PACE_RUN", "a/../..")], not_here),
        ("gate --model opus", &[("PACE_ROTATION", &beat)], not_here),
        // Another folder of Claude's: whose login it is, and the login it began with.
        (
            "gate --model opus",
            &[("CLAUDE_CONFIG_DIR", elsewhere)],
            not_here,
        ),
        (
            "gate --model opus",
            &[("PACE_BEGAN", "1"), ("CLAUDE_CONFIG_DIR", elsewhere)],
            not_here,
        ),
        // Tries that could sleep for longer than the small program waits.
        ("gate --model opus --retries 7", &[], not_here),
        ("gate --model opus", &[("PACE_RETRIES", "9")], not_here),
    ] {
        let (said, _) = both(&home, line, set);
        assert_eq!(said, format!("whole: {why}"), "{line} {set:?}");
    }
}

/// What `words` and `set` ask of the daemon at its socket, as the small program asks it, with
/// the variables that a command of `home` is started with.
fn run_body(home: &Home, words: &[&str], set: &[(&str, &str)]) -> String {
    use std::os::unix::fs::MetadataExt;
    let program = fs::metadata(fs::canonicalize(common::PACER).unwrap()).unwrap();
    let small = concat!(env!("CARGO_MANIFEST_DIR"), "/../gate/src/main.rs");
    let small = fs::read_to_string(small).unwrap();
    let list = small.split("const NAMES").nth(1).unwrap();
    let list = &list[..list.find("];").unwrap()];
    let names: Vec<_> = list.split('"').skip(1).step_by(2).collect();
    let mut body = vec![
        "pacer-run 1".to_owned(),
        format!("program {} {}", program.dev(), program.ino()),
        format!("pid {}", std::process::id()),
        format!("names {}", names.join(" ")),
    ];
    body.extend(words.iter().map(|word| format!("word {word}")));
    let home_path = home.path("");
    let data = home.data();
    let usual = [
        ("HOME", home_path.to_str().unwrap()),
        ("PACER_DATA_DIR", data.to_str().unwrap()),
        ("PACER_CONFIG_DIR", data.to_str().unwrap()),
        ("TZ", "UTC"),
    ];
    let usual = usual
        .iter()
        .filter(|(name, _)| !set.iter().any(|(own, _)| own == name));
    let all = usual.chain(set);
    body.extend(all.map(|(name, value)| format!("set {name}={value}")));
    body.iter().map(|record| format!("{record}\0")).collect()
}

/// The daemon runs as its user but out of any sandbox that whoever asks it is in. So it writes
/// nothing that it would not pick itself: a verdict file named outside its pace folder (the
/// reviewer's case: a file that a shell reads as it starts, with a model that a shell would
/// run), another heartbeat, another home or folder of Claude's, are refused before anything is
/// done, and the small program runs the whole one with the asker's own rights.
#[test]
fn the_daemon_writes_nothing_that_it_would_not_pick_itself() {
    if user() == 0 {
        return println!("skipped: the daemon runs nothing for root");
    }
    let home = home();
    let daemon = Daemon::start(&home);
    daemon.wait_until_up_to_date();
    let outside = home.path("outside");
    fs::create_dir_all(&outside).unwrap();
    let rc = outside.join("rc.sh");
    let rc_text = rc.to_str().unwrap();
    let beat = outside.join("rotation.json");
    let elsewhere = outside.to_str().unwrap();
    let pwned = "$(touch pwned)";
    let ask = |words: &[&str], set: &[(&str, &str)]| {
        daemon.ask(&request(
            "POST",
            "/v1/run",
            "",
            &run_body(&home, words, set),
        ))
    };
    // As it is asked when nothing is wrong with it: it runs.
    let ran = ask(&["gate", "--model", "opus"], &[]);
    assert!(ran.starts_with("HTTP/1.1 200 "), "{ran}");
    for (words, set) in [
        (vec!["gate", "--model", pwned, "--state", rc_text], vec![]),
        (
            vec!["status", "--model", "opus"],
            vec![("PACE_STATE", rc_text)],
        ),
        (vec!["gate", "--model", "opus", "--state="], vec![]),
        (
            vec!["gate", "--model", "opus"],
            vec![("PACE_RUN", "a/../..")],
        ),
        (
            vec!["gate", "--model", "opus"],
            vec![("PACE_ROTATION", beat.to_str().unwrap())],
        ),
        (vec!["gate", "--model", "opus"], vec![("HOME", elsewhere)]),
        (
            vec!["gate", "--model", "opus"],
            vec![("CLAUDE_CONFIG_DIR", elsewhere)],
        ),
    ] {
        let answer = ask(&words, &set);
        assert_eq!(parts(&answer).0, 409, "{words:?} {set:?}: {answer}");
    }
    // A variable that is there twice is the first, as the whole program would find it: the
    // file outside, though the one after it is the pace folder's.
    let words = ["gate", "--model", "opus"];
    let mut twice = run_body(&home, &words, &[("PACE_STATE", rc_text)]);
    let own = home.path(".claude/pace/state.json");
    twice.push_str(&format!("set PACE_STATE={}\0", own.display()));
    let answer = daemon.ask(&request("POST", "/v1/run", "", &twice));
    assert_eq!(parts(&answer).0, 409, "{answer}");
    let left: Vec<_> = fs::read_dir(&outside).unwrap().flatten().collect();
    assert!(left.is_empty(), "{left:?}");
    assert!(!home.path("pwned").exists());
}

/// The folders whose work waits for spare capacity, of a home where no switcher says that there
/// is any.
fn waiting(home: &Home, folders: &[&str]) {
    let folders = json!({"folders": folders}).to_string();
    let mut set = home.command("config set spare.folders");
    assert!(set.arg(folders).output().unwrap().status.success());
}

/// Which folder a session is in is found here as where it was started: by what it says of it, by
/// where a link leads, and by the folder it was started in where nothing says more (H1).
#[test]
fn work_in_a_named_folder_waits_through_the_daemon_as_without_it() {
    if user() == 0 {
        return println!("skipped: the daemon runs nothing for root");
    }
    let home = home();
    for folder in ["work/acme/app", "work/acmes", "side", "other"] {
        fs::create_dir_all(home.path(folder)).unwrap();
    }
    let link = home.path("link");
    std::os::unix::fs::symlink(home.path("work/acme"), &link).unwrap();
    waiting(&home, &["~/work/acme", home.path("side").to_str().unwrap()]);
    let daemon = Daemon::start(&home);
    daemon.wait_until_up_to_date();
    let at = |inside: &str| home.path(inside).to_str().unwrap().to_owned();
    let (inside, beside) = (at("work/acme/app"), at("work/acmes"));
    let through = at("link/app");
    for (started_in, name, value, is_held) in [
        ("other", "PACE_FOLDER", inside.as_str(), true),
        ("other", "CLAUDE_PROJECT_DIR", &inside, true),
        ("other", "PACE_FOLDER", &through, true),
        ("other", "CLAUDE_PROJECT_DIR", &through, true),
        ("other", "PACE_FOLDER", &beside, false),
        // Where it was started says nothing once the session says where it is.
        ("work/acme", "PACE_FOLDER", &beside, false),
        ("work/acme/app", "", "", true),
        ("side", "", "", true),
        ("other", "", "", false),
    ] {
        let set = [(name, value)];
        let set = if name.is_empty() { &[][..] } else { &set };
        let (said, out) = both_in(&home, started_in, "gate --model opus", set);
        assert_eq!(said, "ran");
        let what = "pace: PAUSE — work in this folder waits until there is spare capacity on \
             another login. Checkpoint, then run `pacer wait` in the background: it resumes then.\n";
        assert_eq!(out == what, is_held, "{started_in} {name}={value}: {out}");
        assert_eq!(out.starts_with("pace: GO"), !is_held, "{out}");
    }
}

/// Whoever asks can be in a sandbox that the daemon is not in. It compares what they say of
/// their folder, and where they say that it leads, and looks at neither itself: a link that they
/// did not follow is no more than its name.
#[test]
fn the_daemon_looks_at_no_folder_of_whoever_asks() {
    if user() == 0 {
        return println!("skipped: the daemon runs nothing for root");
    }
    let home = home();
    let folder = home.path("work/acme");
    fs::create_dir_all(&folder).unwrap();
    let link = home.path("link");
    std::os::unix::fs::symlink(&folder, &link).unwrap();
    waiting(&home, &["~/work/acme"]);
    let daemon = Daemon::start(&home);
    daemon.wait_until_up_to_date();
    let says = |set: &[(&str, &str)], real: &str| {
        let mut body = run_body(&home, &["gate", "--model", "opus"], set);
        body.push_str(real);
        let answer = daemon.ask(&request("POST", "/v1/run", "", &body));
        let (status, said) = parts(&answer);
        assert_eq!(status, 200, "{answer}");
        said.contains("pace: PAUSE")
    };
    let set = [("PACE_FOLDER", link.to_str().unwrap())];
    assert!(!says(&set, ""));
    let real = |name: &str| format!("real {name}={}\0", folder.display());
    assert!(says(&set, &real("PACE_FOLDER")));
    // Of a variable that is not there, or of another one.
    assert!(!says(&set, &real("CLAUDE_PROJECT_DIR")));
    assert!(!says(&[], &real("PACE_FOLDER")));
}

/// The file that the plugin for agents names for each session and model is one of the pace
/// folder's, by a plain name: the daemon runs it.
#[test]
fn the_daemon_runs_a_gate_for_the_file_of_a_session() {
    if user() == 0 {
        return println!("skipped: the daemon runs nothing for root");
    }
    let home = home();
    let daemon = Daemon::start(&home);
    daemon.wait_until_up_to_date();
    let file = home.path(".claude/pace/state-session-0b6c1e2a-claude-opus-5-5.json");
    let line = format!(
        "gate --model claude-opus-5-5 --state {} --hold",
        file.display()
    );
    let set = [
        (
            "CLAUDE_CODE_SESSION_ID",
            "0b6c1e2a-77aa-4c51-9e0d-5f3a2b1c0d9e",
        ),
        ("PACE_END_WITH_PARENT", "1"),
    ];
    let (said, out) = both(&home, &line, &set);
    assert_eq!(said, "ran");
    assert!(out.starts_with("pace: GO"), "{out}");
}

/// What somebody put where the daemon writes, beside its file, is not followed: a link by the
/// name of the file it writes first, and one in the place of the lock. They stay as they
/// were, and so does what they lead to.
#[test]
fn links_beside_a_verdict_file_are_not_followed() {
    if user() == 0 {
        return println!("skipped: the daemon runs nothing for root");
    }
    let home = home();
    let daemon = Daemon::start(&home);
    daemon.wait_until_up_to_date();
    let pace = home.path(".claude/pace");
    fs::create_dir_all(&pace).unwrap();
    let target = home.path("target.sh");
    fs::write(&target, "kept\n").unwrap();
    let state = pace.join("state.json");
    // The name that the daemon writes beside it first, and the one that Pacer before this
    // wrote for a small program that a shell started as `$$`.
    let first = format!("state.json.tmp.{}.0", daemon.process.id());
    std::os::unix::fs::symlink(&target, pace.join(&first)).unwrap();
    let mut command = small(&home, "gate --model opus");
    command.current_dir(home.path(""));
    let out = command.output().unwrap();
    assert_eq!(told(&home), ["ran"], "{out:?}");
    assert_eq!(fs::read_to_string(&target).unwrap(), "kept\n");
    assert!(fs::symlink_metadata(&state).unwrap().is_file());
    assert!(fs::symlink_metadata(pace.join(first)).unwrap().is_symlink());

    // A lock that is a link to a file that is not there: following it would make that file.
    let lock = pace.join("state.json.lock");
    fs::remove_file(&lock).unwrap();
    let made = home.path("made.sh");
    std::os::unix::fs::symlink(&made, &lock).unwrap();
    let out = small(&home, "gate --model opus").output().unwrap();
    assert_eq!(told(&home), ["ran"], "{out:?}");
    assert!(!made.exists());
    assert!(fs::symlink_metadata(&lock).unwrap().is_symlink());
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
/// the daemon wrote it writes again, and what was said is said once. A go, a pause, and a gate
/// that holds the pause on file.
#[test]
fn a_connection_that_ends_after_the_daemon_began_is_run_again_whole() {
    if user() == 0 {
        return println!("skipped: the daemon runs nothing for root");
    }
    for (used, line, says) in [
        ("0.3", "gate --model opus", "pace: GO"),
        ("0.99", "gate --model opus", "pace: PAUSE"),
        ("0.99", "gate --model opus --hold", "pace: PAUSE"),
    ] {
        let home = home_at(used);
        let mut command = home.command("daemon");
        command.env("PACER_TEST_RUN_UNSAID", "1");
        let daemon = Daemon::started(command, &home);
        daemon.wait_until_up_to_date();
        let set = [("PACER_TEST_RUN_UNSAID", "1")];
        let (said, out) = both(&home, line, &set);
        assert_eq!(said, "whole: an answer cut short", "{line}");
        assert!(out.starts_with(says), "{line}: {out}");
    }
}

/// A pause on file is judged after a switch as the whole program judges it (A2): a login with a
/// point of room is a go where its week resets in days, and a pause where that is in an hour.
#[test]
fn a_held_pause_is_judged_after_a_switch_as_the_program_judges_it() {
    if user() == 0 {
        return println!("skipped: the daemon runs nothing for root");
    }
    for (hours, says) in [(48, "pace: GO"), (1, "pace: PAUSE")] {
        let mut world = World::at((now() - 120) * 1000);
        let week = |used: &str, hours: i64| {
            // Half a minute from where another minute would be told.
            let resets = now() + hours * 3_600 + 30;
            json!({"unified-7d-utilization": used, "unified-7d-reset": resets.to_string()})
        };
        let short = world.now + 4 * HOUR;
        world.answer("s9", "globex", 5, short, &week("0.97", hours));
        world.answer("s1", "acme", 5, short, &week("0.99", 2));
        sign_in(&world, "acme", Evidence::Switcher);
        let daemon = Daemon::start(&world.home);
        let file = world.home.path(".claude/pace/state.json");
        let gate = |mut command: Command| {
            let output = command.output().unwrap();
            String::from_utf8(output.stdout).unwrap()
        };
        let paused = gate(small(&world.home, "gate --model opus"));
        assert!(paused.starts_with("pace: PAUSE"), "{paused}");
        let on_file = fs::read(&file).unwrap();
        world.now = now() * 1000;
        sign_in(&world, "globex", Evidence::Switcher);
        told(&world.home);
        let hold = "gate --model opus --hold";
        let through = gate(small(&world.home, hold));
        assert_eq!(told(&world.home), ["ran"]);
        assert!(through.starts_with(says), "{hours} h: {through}");
        fs::write(&file, on_file).unwrap();
        assert_eq!(through, gate(world.home.command(hold)));
        drop(daemon);
    }
}

/// With two windows full before the switch the 5-hour one of the new login decides (A2), for
/// `status` as for `gate --hold`, through the daemon as by the whole program, whichever is asked
/// first (#900).
#[test]
fn a_status_after_a_switch_says_what_a_held_gate_says() {
    if user() == 0 {
        return println!("skipped: the daemon runs nothing for root");
    }
    let (hold, status) = ("gate --model opus --hold", "status --model opus");
    for (used, code) in [(95, 10), (60, 0)] {
        let mut world = World::at((now() - 120) * 1000);
        // Half a minute from where another minute would be told.
        let resets = |hours: i64| (now() + hours * 3_600 + 30) * 1000;
        let week = |used: &str| {
            let resets = resets(72) / 1000;
            json!({"unified-7d-utilization": used, "unified-7d-reset": resets.to_string()})
        };
        world.answer("s9", "globex", used, resets(1), &week("0.97"));
        world.answer("s1", "acme", 99, resets(2), &week("0.99"));
        sign_in(&world, "acme", Evidence::Switcher);
        let daemon = Daemon::start(&world.home);
        let file = world.home.path(".claude/pace/state.json");
        let paused = small(&world.home, "gate --model opus").output().unwrap();
        assert_eq!(paused.status.code(), Some(10));
        let on_file = fs::read(&file).unwrap();
        world.now = now() * 1000;
        sign_in(&world, "globex", Evidence::Switcher);
        told(&world.home);
        for order in [[hold, status], [status, hold]] {
            let ways: [&dyn Fn(&str) -> Command; 2] = [&|line| small(&world.home, line), &|line| {
                world.home.command(line)
            }];
            let said = ways.map(|way| {
                fs::write(&file, &on_file).unwrap();
                order.map(|line| {
                    let output = way(line).output().unwrap();
                    assert_eq!(
                        output.status.code(),
                        Some(code),
                        "{used} {line}: {output:?}"
                    );
                    let out = String::from_utf8(output.stdout).unwrap();
                    // Until when a go holds can be another minute at the next run.
                    out.split(" (until ").next().unwrap().to_owned()
                })
            });
            assert_eq!(told(&world.home), ["ran", "ran"]);
            assert_eq!(said[0], said[1]);
        }
        drop(daemon);
    }
}

/// A daemon that is slow to end a command is not waited for past the small program's time, and
/// what it would write then it does not: the whole program ran it again meanwhile, and its
/// verdict stays.
#[test]
fn a_daemon_that_ends_late_writes_nothing_after_the_whole_program() {
    if user() == 0 {
        return println!("skipped: the daemon runs nothing for root");
    }
    use std::os::unix::fs::MetadataExt;
    let home = home();
    let late = ("PACER_TEST_WRITE_LATE_MS", "3000");
    let mut command = home.command("daemon");
    command.env(late.0, late.1);
    let daemon = Daemon::started(command, &home);
    daemon.wait_until_up_to_date();
    let began = std::time::Instant::now();
    let mut command = small(&home, "gate --model opus");
    command
        .env(late.0, late.1)
        .env("PACER_TEST_GATE_RUN_MS", "1500")
        .current_dir(home.path(""));
    let out = command.output().unwrap();
    assert_eq!(
        told(&home),
        ["whole: the daemon did not say all in time"],
        "{out:?}"
    );
    assert!(
        String::from_utf8_lossy(&out.stdout).starts_with("pace: GO"),
        "{out:?}"
    );
    let state = home.path(".claude/pace/state.json");
    let written = fs::metadata(&state).unwrap().ino();
    // Well past the moment that the daemon came to write, 3 s after it began.
    thread::sleep(std::time::Duration::from_millis(5000).saturating_sub(began.elapsed()));
    assert_eq!(fs::metadata(&state).unwrap().ino(), written);
}

/// A daemon that has more connections waiting than it takes keeps the next one waiting, on
/// Linux for ever unless the one who connects says how long: the small program waits as long
/// as for the head of the answer, and runs the whole program.
#[test]
fn a_daemon_too_busy_to_take_the_connection_is_not_waited_for() {
    let home = home();
    let socket = home.data().join("pacer.sock");
    let (_listener, _waiting) = pacer_platform_native::files::too_busy_at(&socket).unwrap();
    let mut command = small(&home, "gate --model opus");
    command.env("PACER_TEST_GATE_HEAD_MS", "400");
    let mut child = command.spawn().unwrap();
    let began = std::time::Instant::now();
    let ended = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break Some(status);
        }
        if began.elapsed() > std::time::Duration::from_secs(20) {
            let _ = child.kill();
            break None;
        }
        thread::sleep(std::time::Duration::from_millis(20));
    };
    assert!(ended.is_some(), "still connecting after 20 s");
    // A Mac takes it, and nothing answers: the same.
    assert_eq!(told(&home), ["whole: the daemon did not answer in time"]);
}

/// A command that goes wrong in the daemon is answered as one that it does not run, and the
/// whole program runs it; the daemon goes on. Without network code there is nothing in the
/// program that goes wrong for a test (`reports/absent.rs`).
#[cfg(feature = "online")]
#[test]
fn a_command_that_goes_wrong_in_the_daemon_is_run_whole() {
    if user() == 0 {
        return println!("skipped: the daemon runs nothing for root");
    }
    let home = home();
    let wrong = ("PACER_TEST_PANIC", "handed");
    let mut command = home.command("daemon");
    command.env(wrong.0, wrong.1);
    let daemon = Daemon::started(command, &home);
    daemon.wait_until_up_to_date();
    let (said, out) = both(&home, "gate --model opus", &[wrong]);
    assert_eq!(said, "whole: the daemon does not run it");
    assert!(out.starts_with("pace: GO"), "{out}");
    let health = daemon.ask(&request("GET", "/v1/limits", "", ""));
    assert!(health.starts_with("HTTP/1.1 200 "), "{health}");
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
