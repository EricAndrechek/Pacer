//! The gate as scripts and agents meet it: started by itself, fed by the inbox, with
//! others at the same time, stopped in the middle, and where nothing can be written. Its
//! words and rules are in `recorded/`.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use common::{Daemon, Home, many, wait_for};
use pacer_ports::{Store, WriterRole};
use pacer_store_sqlite::SqliteStore;
use serde_json::{Value, json};

const DAY: i64 = 86_400;

/// In seconds.
fn now() -> i64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    i64::try_from(now.as_secs()).unwrap()
}

fn home() -> Home {
    let home = Home::new();
    fs::create_dir_all(home.data().join("inbox")).unwrap();
    home
}

/// What the plugin passes on of an answer that just came.
fn plugin(home: &Home, name: &str, session: &str, percent: i64, resets: i64) {
    plugin_ago(home, 0, name, session, percent, resets);
}

/// Seconds before now of which a reading is that a lower one follows ([`plugin_ago`]).
const EARLIER: i64 = 2;

/// The same of one that came so many seconds ago.
///
/// A message is of the second in which its file was written, at the latest, and of two
/// readings of one limit at one instant the store keeps the higher. So a test that tells of
/// a limit and then of room there tells the first [`EARLIER`]: where it is quick, both are
/// written within a second, the room never counted, and whoever waited for it waited for
/// good.
fn plugin_ago(home: &Home, ago: i64, name: &str, session: &str, percent: i64, resets: i64) {
    let week = now() + 3 * DAY;
    let message = json!({
        "v": 1,
        "at": (now() - ago) * 1000,
        "session": session,
        "client": "2.1.353",
        "account": "acme",
        "model": "claude-opus-5-5",
        "status": 200,
        "limits": {
            "unified-status": "allowed",
            "unified-5h-utilization": format!("{}", percent as f64 / 100.0),
            "unified-5h-reset": resets.to_string(),
            "unified-7d-utilization": "0.2",
            "unified-7d-reset": week.to_string(),
        },
    });
    let file = home.data().join(format!("inbox/plugin-{name}.json"));
    fs::write(file, message.to_string()).unwrap();
}

/// What a statusline was given so many seconds ago: nobody says whose the limits are.
fn statusline(home: &Home, name: &str, ago: u64, percent: i64) {
    let text = include_str!("../../source-claude/src/readings/tests/statusline-input.json");
    let mut input: Value = serde_json::from_str(text).unwrap();
    for (nth, limit) in input["rate_limits"]
        .as_object_mut()
        .unwrap()
        .values_mut()
        .enumerate()
    {
        limit["used_percentage"] = json!(if nth == 0 { percent } else { 20 });
        limit["resets_at"] = json!(now() + [7_200, 3 * DAY][nth]);
    }
    let inbox = home.data().join("inbox");
    let unfinished = inbox.join(".unfinished");
    fs::write(&unfinished, input.to_string()).unwrap();
    let file = fs::File::options().append(true).open(&unfinished).unwrap();
    let time = SystemTime::now() - Duration::from_secs(ago);
    file.set_modified(time).unwrap();
    // Put there whole, as the statusline step does.
    fs::rename(unfinished, inbox.join(format!("statusline-{name}.json"))).unwrap();
}

fn said(output: &Output) -> (Option<i32>, String, String) {
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    (
        output.status.code(),
        text(&output.stdout),
        text(&output.stderr),
    )
}

fn start(command: &mut Command) -> Child {
    let piped = command.stdout(Stdio::piped()).stderr(Stdio::piped());
    piped.spawn().unwrap()
}

/// Its exit code and what it printed, if it is done within this many seconds. One that is
/// not is ended, and the test fails with what it said until then: a command that never ends
/// held the whole run until its time was up, and said nothing.
fn within(mut child: Child, seconds: u64) -> (Option<i32>, String, String) {
    let began = Instant::now();
    let most = Duration::from_secs(seconds);
    while began.elapsed() < most && child.try_wait().unwrap().is_none() {
        thread::sleep(Duration::from_millis(50));
    }
    let took = began.elapsed();
    let is_late = child.try_wait().unwrap().is_none();
    if is_late {
        child.kill().unwrap();
    }
    let output = child.wait_with_output().unwrap();
    assert!(!is_late && took < most, "{took:?}: {:?}", said(&output));
    said(&output)
}

#[test]
fn a_machine_whose_login_has_no_name() {
    let home = home();
    statusline(&home, "1-1", 70, 40);
    let (exit, out, err) = said(&home.run("gate --model opus"));
    assert_eq!((exit, err.as_str()), (Some(0), ""));
    assert!(
        out.starts_with("pace: GO — 5h 40%, 7d 20% (safe limit"),
        "{out}"
    );
    let (exit, out, _) = said(&home.run("status --model opus"));
    assert!(exit == Some(0) && out.starts_with("go (until"), "{out}");

    statusline(&home, "2-1", 0, 99);
    let (exit, out, _) = said(&home.run("gate --model opus"));
    assert_eq!(exit, Some(10));
    assert!(out.starts_with("pace: PAUSE — 5h at 99%"), "{out}");
    assert_eq!(home.run("status --model opus").status.code(), Some(10));

    let json: Value = serde_json::from_slice(&home.run("json").stdout).unwrap();
    assert_eq!(json["windows"][0]["usedPercent"], 99);
    let (exit, out, _) = said(&home.run("report"));
    assert!(exit == Some(0) && out.contains("99% used"), "{out}");
    let (exit, out, _) = said(&home.run("accounts"));
    assert!(exit == Some(0) && out.contains("99%"), "{out}");
}

#[test]
fn without_readings_nobody_is_stopped() {
    let home = Home::new();
    let (exit, out, _) = said(&home.run("gate"));
    assert_eq!(exit, Some(2));
    let is_ungated = out.ends_with("Proceeding ungated.\n");
    assert!(out.contains("not set up") && is_ungated, "{out}");
    // It did not make it either: that is for setup.
    assert!(!home.data().join("inbox").exists());

    fs::create_dir_all(home.data().join("inbox")).unwrap();
    let (exit, out, _) = said(&home.run("gate"));
    assert!(exit == Some(2) && !out.contains("not set up"), "{out}");
    assert_eq!(within(start(&mut home.command("wait")), 20).0, Some(2));
}

#[test]
fn sessions_that_gate_at_once_keep_each_others_verdicts() {
    let home = home();
    plugin(&home, "1-acme-opus", "s1", 40, now() + 7_200);
    let models = [
        "opus", "sonnet", "haiku", "fable", "opus", "sonnet", "haiku", "fable",
    ];
    thread::scope(|scope| {
        for model in models {
            let home = &home;
            scope.spawn(move || {
                let (exit, out, err) = said(&home.run(&format!("gate --model {model}")));
                assert_eq!((exit, err.as_str()), (Some(0), ""), "{out}");
            });
        }
    });
    let file = fs::read_to_string(home.path(".claude/pace/state.json")).unwrap();
    let file: Value = serde_json::from_str(&file).unwrap();
    let mut kept: Vec<_> = file["verdicts"].as_object().unwrap().keys().collect();
    kept.sort();
    assert_eq!(kept, ["fable", "haiku", "opus", "sonnet"]);
    for model in &models[..4] {
        let (exit, out, err) = said(&home.run(&format!("status --no-refresh --model {model}")));
        assert_eq!((exit, err.as_str()), (Some(0), ""), "{out}");
    }
}

#[test]
fn a_wait_ends_when_room_is_read() {
    let home = home();
    plugin(&home, "1-acme-opus", "s1", 99, now() + 7_200);
    let wait = start(&mut home.command("wait"));
    thread::sleep(Duration::from_secs(2));
    // A limit given back early.
    plugin(&home, "2-acme-opus", "s1", 3, now() + 5 * 3_600);
    let (exit, out, err) = within(wait, 10);
    assert_eq!((exit, err.as_str()), (Some(0), ""), "{out}");
    assert!(
        out.contains("waiting") && out.ends_with("Resume.\n"),
        "{out}"
    );
}

#[test]
fn a_wait_ends_at_the_reset() {
    let home = home();
    let resets = now() + 5;
    plugin(&home, "1-acme-opus", "s1", 99, resets);
    let (exit, out, _) = within(start(&mut home.command("wait")), 20);
    // Not a moment before, when a request would still be refused.
    assert!(now() >= resets, "{out}");
    assert_eq!(exit, Some(0), "{out}");
    assert!(out.contains("reset"), "{out}");
}

#[cfg(unix)]
#[test]
fn a_wait_that_is_told_to_stop_is_gone_at_once() {
    use std::os::unix::process::ExitStatusExt;
    let home = home();
    plugin(&home, "1-acme-opus", "s1", 99, now() + 7_200);
    for signal in ["TERM", "KILL"] {
        let mut wait = start(&mut home.command("wait"));
        thread::sleep(Duration::from_secs(1));
        assert!(wait.try_wait().unwrap().is_none());
        let told = Instant::now();
        let id = wait.id().to_string();
        assert!(
            Command::new("kill")
                .args(["-s", signal, &id])
                .status()
                .unwrap()
                .success()
        );
        let status = wait.wait().unwrap();
        assert!(
            told.elapsed() < Duration::from_millis(1_500),
            "{:?}",
            told.elapsed()
        );
        assert_eq!(status.code(), None);
        assert_eq!(status.signal(), Some(if signal == "TERM" { 15 } else { 9 }));
        // Nothing is left locked, and the verdict is whole.
        let began = Instant::now();
        assert_eq!(home.run("gate").status.code(), Some(10));
        assert_eq!(home.run("status --no-refresh").status.code(), Some(10));
        assert!(began.elapsed() < Duration::from_secs(3));
    }
}

#[test]
fn a_plugin_newer_than_pacer_is_said() {
    let home = home();
    statusline(&home, "1-1", 70, 40);
    let newer = home.data().join("inbox/plugin-1-acme-opus.json");
    fs::write(newer, json!({"v": 99, "session": "s1"}).to_string()).unwrap();
    for _ in 0..2 {
        let (exit, out, err) = said(&home.run("gate"));
        assert!(exit == Some(0) && out.contains("5h 40%"), "{out}");
        assert!(
            err.starts_with("pace: Pacer is older than its plugin"),
            "{err}"
        );
    }
    // Usage has no use for it, and nothing of that is missing.
    let usage = home.json("usage all");
    assert_eq!(usage["notes"][0]["code"], "older_than_plugin", "{usage}");
}

#[cfg(unix)]
#[test]
fn it_judges_even_where_it_cannot_write() {
    let home = home();
    plugin(&home, "1-acme-opus", "s1", 40, now() + 7_200);
    assert_eq!(home.run("gate").status.code(), Some(0));

    plugin(&home, "2-acme-opus", "s1", 99, now() + 7_200);
    let pace = home.path(".claude/pace");
    for folder in [home.data(), pace.clone()] {
        common::writable(&folder, false);
    }
    let (exit, out, err) = said(&home.run("gate"));
    for folder in [home.data(), pace] {
        common::writable(&folder, true);
    }
    // By what it could read and not store, and it says so.
    assert_eq!(exit, Some(10), "{out}\n{err}");
    assert!(out.starts_with("pace: PAUSE — 5h at 99%"), "{out}");
    assert!(!err.is_empty(), "{out}");

    let pace = home.path(".claude/pace");
    common::writable(&pace, false);
    let (exit, _, err) = said(&home.run("gate"));
    common::writable(&pace, true);
    assert_eq!(exit, Some(10), "{err}");
    let [line] = err.lines().collect::<Vec<_>>()[..] else {
        panic!("{err}")
    };
    assert!(line.contains(" could not be written, so "), "{line}");
}

/// What `pacer gate` says, which must not take long, whoever else is at it.
fn gate(home: &Home) -> String {
    let began = Instant::now();
    let (exit, out, err) = said(&home.run("gate --model opus"));
    let took = began.elapsed();
    assert!(took < Duration::from_secs(3), "{took:?}");
    assert_eq!(err, "");
    let expected = if out.starts_with("pace: PAUSE") {
        10
    } else {
        0
    };
    assert_eq!(exit, Some(expected), "{out}");
    out
}

/// Several at once, which all have to see a limit that is this full.
fn gates(home: &Home, percent: i64) {
    thread::scope(|scope| {
        for _ in 0..6 {
            scope.spawn(|| {
                let out = gate(home);
                let is_it = [format!("5h {percent}%,"), format!("5h at {percent}%")];
                assert!(is_it.iter().any(|it| out.contains(it)), "{percent}: {out}");
            });
        }
    });
}

/// It is stored every few minutes at most, and nobody has to think that Pacer looked away.
#[test]
fn a_limit_that_did_not_move_was_read_when_it_was_said_last() {
    let home = home();
    home.transcript("acme/s1.jsonl", &many(0..3));
    let mut command = home.command("daemon --widget-file ~/widgets.json");
    command.env("PACER_TEST_WIDGETS_EVERY_MS", "20");
    let daemon = Daemon::started(command, &home);
    daemon.wait_until_up_to_date();
    let resets = now() + 7_200;
    let ages = || {
        let gate: Value = serde_json::from_slice(&home.run("json").stdout).unwrap();
        let api = daemon.json("/v1/snapshot");
        let of_api = api["limits"].as_object().unwrap().values();
        let of_api = of_api.map(|it| &it["sampleAgeSeconds"]);
        let of_gate = gate["windows"].as_array().unwrap().iter();
        let of_gate = of_gate.map(|it| &it["sampleAgeSeconds"]);
        let all = of_api
            .chain(of_gate)
            .chain([&api["dataSource"]["ageSeconds"]]);
        let all: Vec<_> = all.filter_map(Value::as_i64).collect();
        assert_eq!(all.len(), 5, "two windows each, {api:#}");
        all
    };
    let revision = || daemon.json("/v1/limits")["revision"].as_u64().unwrap();
    let is_read = || daemon.json("/v1/snapshot")["dataSource"]["ageSeconds"].is_i64();

    plugin_ago(&home, 200, "1-acme-opus", "s1", 40, resets);
    wait_for("the first reading", is_read);
    assert!(
        ages().iter().all(|age| (200..260).contains(age)),
        "{:?}",
        ages()
    );
    let before = revision();

    plugin(&home, "2-acme-opus", "s1", 40, resets);
    wait_for("the second reading", || ages()[0] < 100);
    assert!(ages().iter().all(|age| *age < 100), "{:?}", ages());
    assert_eq!(revision(), before, "it is stored once");

    // One that moved is as old as it is, and what it did before that is not younger.
    plugin(&home, "3-acme-opus", "s1", 41, resets);
    wait_for("the third reading", || revision() > before);
    assert!(ages().iter().all(|age| *age < 100), "{:?}", ages());
    // The widgets' file is written for that, and says the same.
    let file = home.path("widgets.json");
    wait_for("the widgets' file", || {
        let text = fs::read_to_string(&file).unwrap_or_default();
        let file: Value = serde_json::from_str(&text).unwrap_or_default();
        let windows = &file["accounts"][0]["windows"];
        windows[0]["usedPercent"] == 41 && windows[0]["sampledAt"] == windows[1]["sampledAt"]
    });
}

/// Beside a daemon that keeps the file of paused sessions, a pause says where it is, so that the
/// plugin for agents waits on it; with none, nothing (`core/docs/gate.md`, "A wait with no
/// process").
#[test]
fn a_pause_says_where_it_can_be_waited_out_where_a_daemon_keeps_that() {
    let home = home();
    home.transcript("acme/s1.jsonl", &many(0..3));
    plugin(&home, "99-acme-opus", "s1", 99, now() + 7_200);
    let state = home.path(".claude/pace/state.json");
    let room_file = || {
        let said: Value = serde_json::from_slice(&fs::read(&state).unwrap()).unwrap();
        said["roomFile"].as_str().map(str::to_owned)
    };
    assert!(gate(&home).starts_with("pace: PAUSE"));
    assert_eq!(room_file(), None);

    let daemon = Daemon::start(&home);
    daemon.wait_until_up_to_date();
    let room = home.data().join("room.json");
    let at = room.to_str().map(str::to_owned);
    wait_for("the file of paused sessions", || {
        daemon.json("/")["roomFile"].as_str().map(str::to_owned) == at
    });
    let (looked, read) = (looks(&daemon), asked(&daemon, "/v1/limits"));
    assert!(gate(&home).starts_with("pace: PAUSE"));
    assert_eq!(room_file(), at);
    // The daemon answered the gate's look, and the gate read no store.
    assert!(looks(&daemon) > looked, "the daemon was not asked");
    assert_eq!(asked(&daemon, "/v1/limits"), read, "the store was read");
    let kept: Value = serde_json::from_slice(&fs::read(&room).unwrap()).unwrap();
    let full = kept["logins"].as_array().unwrap().iter();
    let full: Vec<_> = full
        .flat_map(|line| line["full"].as_array().unwrap())
        .collect();
    assert_eq!(full.len(), 1, "{kept}");
}

#[test]
fn with_a_daemon_no_verdict_is_older_than_what_was_told_before() {
    let home = home();
    home.transcript("acme/s1.jsonl", &many(0..3));
    let daemon = Daemon::start(&home);
    daemon.wait_until_up_to_date();
    let wait = start(&mut home.command("wait --until-pause"));
    for percent in 40..52 {
        plugin(
            &home,
            &format!("{percent}-acme-opus"),
            "s1",
            percent,
            now() + 7_200,
        );
        gates(&home, percent);
    }
    plugin(&home, "99-acme-opus", "s1", 99, now() + 7_200);
    gates(&home, 99);
    let (exit, out, err) = within(wait, 10);
    assert_eq!(exit, Some(10), "{out}\n{err}");

    // All of it was for the daemon to take, and who asks it hears the same.
    let windows = || {
        let snapshot = daemon.json("/v1/snapshot");
        let own = snapshot["limits"].as_object().unwrap().values();
        let windows: Vec<_> = own.filter(|it| it.is_object()).cloned().collect();
        windows
    };
    wait_for("the last reading", || {
        windows().iter().any(|it| it["usedPercent"] == 99)
    });
    let judged: Value = serde_json::from_slice(&home.run("json").stdout).unwrap();
    for shown in windows() {
        let judged = judged["windows"].as_array().unwrap().iter();
        let judged: Vec<_> = judged
            .filter(|it| it["identity"] == shown["identity"])
            .collect();
        assert_eq!(judged.len(), 1, "{shown}");
        for field in [
            "usedPercent",
            "recentBurnPercentPerHour",
            "shortBurnPercentPerHour",
        ] {
            let judged = judged[0].get(field).filter(|it| !it.is_null());
            let (judged, shown) = (judged.and_then(Value::as_f64), shown[field].as_f64());
            assert_eq!(judged, shown, "{field}");
        }
    }
    assert_eq!(
        fs::read_dir(home.data().join("inbox/taken"))
            .unwrap()
            .count(),
        0
    );
}

/// How often the daemon was asked for a look, by anybody.
fn looks(daemon: &Daemon) -> u64 {
    asked(daemon, "/v1/look")
}

/// How often it was asked once a wait that began after `before` asks nothing more: for its
/// look, in one question or two, and then for the news that comes after.
fn at_rest(daemon: &Daemon, before: u64) -> u64 {
    wait_for("the wait to ask", || looks(daemon) >= before + 2);
    let mut asked = looks(daemon);
    loop {
        thread::sleep(Duration::from_millis(1_500));
        let now = looks(daemon);
        if now == asked {
            return asked;
        }
        asked = now;
    }
}

/// A wait beside a daemon asks it for a look, and then once more for the news that comes
/// after: it sleeps until that is answered, and asks nothing in between, whatever is stored
/// that is no limit. There is one in every session. Before, each looked at the store every
/// 2 s. What it is told then is its next look, and no look is asked for, by any of the thirty
/// sessions that are told of a limit at once. By the clock on the wall, as people's waits go:
/// where a test gives the time, a wait only asks now and again whether there is news.
#[test]
fn a_wait_beside_a_daemon_sleeps_until_it_is_told_of_a_limit() {
    let home = home();
    home.transcript("acme/s1.jsonl", &many(0..3));
    plugin_ago(&home, EARLIER, "1-acme-opus", "s1", 99, now() + 7_200);
    let daemon = Daemon::start(&home);
    daemon.wait_until_up_to_date();
    wait_for("the first reading", || {
        daemon.get("/v1/snapshot").contains("\"usedPercent\" : 99")
    });
    let before = looks(&daemon);
    let wait = start(&mut home.command("wait --interval 3600"));
    let resting = at_rest(&daemon, before);

    // Requests are stored, and it is told nothing.
    let stored = || daemon.json("/v1/limits")["revision"].as_u64().unwrap();
    let revision = stored();
    home.transcript("acme/s1.jsonl", &many(3..9));
    wait_for("the requests to be stored", || stored() > revision);
    thread::sleep(Duration::from_secs(5));
    assert_eq!(looks(&daemon), resting, "it asked again with nothing new");

    // A limit given back early: the answer to what it asked last, and its next look.
    let told = Instant::now();
    plugin(&home, "2-acme-opus", "s1", 3, now() + 5 * 3_600);
    let (exit, out, err) = within(wait, 10);
    assert_eq!((exit, err.as_str()), (Some(0), ""), "{out}");
    assert!(
        out.contains("waiting") && out.ends_with("Resume.\n"),
        "{out}"
    );
    // Not after the 2 s of a glance at the store: when the daemon had stored it.
    println!("told of room after {:?}", told.elapsed());
    // Where this machine took over a second to hand it the answer the wait asked for one of
    // its own, as it must (below): that three times in a row is none.
    let taken = looks(&daemon) == resting
        || (1..3).any(|round| {
            // The limit is told 2 s before it is, and that must be after the room before.
            thread::sleep(Duration::from_secs(3));
            plugin_ago(
                &home,
                EARLIER,
                &format!("{round}-full"),
                "s1",
                99,
                now() + 7_200,
            );
            wait_for("the limit", || {
                daemon.get("/v1/snapshot").contains("\"usedPercent\" : 99")
            });
            let before = looks(&daemon);
            let wait = start(&mut home.command("wait --interval 3600"));
            let resting = at_rest(&daemon, before);
            plugin(&home, &format!("{round}-room"), "s1", 3, now() + 5 * 3_600);
            let (exit, out, err) = within(wait, 10);
            assert_eq!((exit, err.as_str()), (Some(0), ""), "{out}");
            looks(&daemon) == resting
        });
    assert!(taken, "no answer was taken for the next look");
}

/// An answer that is over a second old when the wait takes it, as on a machine too busy to
/// hand it over, is no look: the wait asks for one of its own, and what that says counts. Here
/// it is told of room, and takes that seconds later (`PACER_TEST_LOOK_TAKEN_AFTER_MS`), when
/// the limit is full again.
#[test]
fn a_wait_does_not_go_on_by_what_it_was_told_over_a_second_before() {
    let home = home();
    home.transcript("acme/s1.jsonl", &many(0..3));
    plugin_ago(&home, EARLIER, "1-full", "s1", 99, now() + 7_200);
    let daemon = Daemon::start(&home);
    daemon.wait_until_up_to_date();
    let daemon = &daemon;
    let is_at = |percent: i64| {
        let percent = format!("\"usedPercent\" : {percent}");
        move || daemon.get("/v1/snapshot").contains(&percent)
    };
    wait_for("the limit", is_at(99));
    let before = looks(daemon);
    // Long enough for the daemon to take in two messages: a Mac tells it of a file seconds
    // after it was written, and a shared runner took 5 s.
    let late = Duration::from_secs(15);
    let mut command = home.command("wait --interval 3600");
    let command = command.env(
        "PACER_TEST_LOOK_TAKEN_AFTER_MS",
        late.as_millis().to_string(),
    );
    let mut wait = start(command);
    at_rest(daemon, before);

    // Room, which it is told of as soon as it is stored, and the limit again in the second
    // after it.
    plugin(&home, "2-room", "s1", 3, now() + 5 * 3_600);
    wait_for("the room", is_at(3));
    let told = Instant::now();
    let second = now();
    while now() == second {
        thread::sleep(Duration::from_millis(20));
    }
    plugin(&home, "3-full", "s1", 99, now() + 5 * 3_600);
    wait_for("the limit again", is_at(99));
    let took = told.elapsed();
    assert!(
        took < late,
        "the limit came after the answer was taken: {took:?}"
    );
    let asked = looks(daemon);

    // It looked again when it took the answer, saw the limit, and waits.
    thread::sleep(late + Duration::from_millis(1_500) - took);
    let ended = wait.try_wait().unwrap();
    let _ = wait.kill();
    let (exit, out, _) = within(wait, 5);
    assert!(
        ended.is_none(),
        "it went on by room that was gone: {exit:?} {out}"
    );
    assert!(looks(daemon) > asked, "it asked for no look of its own");
}

/// The daemon ends, or hangs, while a wait sleeps at it: the wait reads the store itself from
/// then on, as it did before it could ask, and what is told meanwhile is not lost. One that
/// hangs is found out when the wait's rest is over, or at the longest that a wait holds one
/// question, a minute: with an `--interval` of an hour it was found out an hour later. Here a
/// test has it hold one for 4 s (`PACER_TEST_LOOK_HELD_MS`).
#[test]
fn a_wait_goes_on_by_itself_when_the_daemon_it_waits_at_is_gone() {
    // Each with a daemon of its own, all at once: one that hangs takes seconds to find out.
    thread::scope(|scope| {
        for signal in ["-TERM", "-KILL", "-STOP", "-STOP for long"] {
            scope.spawn(move || goes_on_by_itself(signal));
        }
    });
}

fn goes_on_by_itself(signal: &str) {
    let (signal, line, held) = match signal.split_once(' ') {
        Some((signal, _)) => (signal, "wait --interval 3600", "4000"),
        // One that hangs is found out when the wait's time is up: 5 s, and 3 s of patience.
        None => (signal, "wait --interval 5", "60000"),
    };
    let home = home();
    home.transcript("acme/s1.jsonl", &many(0..3));
    plugin_ago(&home, EARLIER, "1-acme-opus", "s1", 99, now() + 7_200);
    let daemon = Daemon::start(&home);
    daemon.wait_until_up_to_date();
    wait_for("the first reading", || {
        daemon.get("/v1/snapshot").contains("\"usedPercent\" : 99")
    });
    let before = looks(&daemon);
    let mut command = home.command(line);
    let wait = start(command.env("PACER_TEST_LOOK_HELD_MS", held));
    wait_for("the wait to rest", || looks(&daemon) >= before + 2);
    match signal {
        "-STOP" => stop_between_two_writes(&home, &daemon),
        _ => daemon.signal(signal),
    }
    thread::sleep(Duration::from_millis(500));
    plugin(&home, "2-acme-opus", "s1", 3, now() + 5 * 3_600);
    let (exit, out, err) = within(wait, 20);
    if signal == "-STOP" {
        daemon.signal("-CONT");
    }
    assert_eq!(
        (exit, err.as_str()),
        (Some(0), ""),
        "{signal} {line}: {out}"
    );
    assert!(out.ends_with("Resume.\n"), "{signal} {line}: {out}");
}

/// A daemon that takes longer than a wait has patience for to say whether there is news has
/// not said that there is: then the store says, as it says everything else that the daemon
/// does not. Taken for news, the wait looked at once, whenever a busy daemon took a moment
/// longer, and each look after that came as much sooner: one recorded case in a hundred came
/// out a second or two apart beside a daemon on a loaded machine.
#[test]
fn a_daemon_too_busy_to_say_whether_there_is_news_has_told_of_none() {
    const NINE: i64 = common::limits::NINE;
    let mut world = common::limits::World::new();
    world.answer("s1", "acme", 99, NINE + 2 * 3_600_000, &json!({}));
    let mut command = world.home.command("daemon");
    command.env("PACER_TEST_DAEMON_CLOCK", world.home.path("clock"));
    let daemon = Daemon::started(command, &world.home);
    // Stored, so that the daemon's storing it is not the news.
    wait_for("the first reading", || {
        daemon.get("/v1/snapshot").contains("\"usedPercent\" : 99")
    });
    let before = looks(&daemon);
    // It looks, and then every 15 s. In between it asks every 2 s whether there is news.
    let mut wait = world.start("wait", "");
    let mut asked = vec![world.asleep_until(&mut wait)];
    assert_eq!(asked, [Some(NINE + 2_000)]);
    assert!(looks(&daemon) > before, "the daemon was not asked");

    // The daemon answers nothing while the wait asks for the first time.
    stop_between_two_writes(&world.home, &daemon);
    world.pass(2_000);
    asked.push(world.asleep_until(&mut wait));
    daemon.signal("-CONT");
    while asked.last().is_some_and(|last| *last < Some(NINE + 15_000)) {
        world.pass(asked.last().unwrap().unwrap() - world.now);
        asked.push(world.asleep_until(&mut wait));
    }
    wait.kill().unwrap();
    wait.wait().unwrap();
    // The next look is 15 s after the first, and not after one that came in between.
    let every_2_s = (1..=7).map(|nth| Some(NINE + nth * 2_000));
    let expected: Vec<_> = every_2_s.chain([Some(NINE + 15_000)]).collect();
    assert_eq!(asked, expected);
}

/// What is told while the daemon does not say whether there is news it does not store, and
/// the store's mark stays as it was: then the wait sees that something came where Claude Code
/// leaves it, as it sees that where no daemon runs, and looks. Before, it looked at its
/// `--interval`, an hour here.
#[test]
fn a_wait_sees_what_is_told_while_the_daemon_does_not_say() {
    const NINE: i64 = common::limits::NINE;
    let mut world = common::limits::World::new();
    world.answer("s1", "acme", 99, NINE + 2 * 3_600_000, &json!({}));
    let mut command = world.home.command("daemon");
    command.env("PACER_TEST_DAEMON_CLOCK", world.home.path("clock"));
    let daemon = Daemon::started(command, &world.home);
    wait_for("the first reading", || {
        daemon.get("/v1/snapshot").contains("\"usedPercent\" : 99")
    });
    let mut wait = world.start("wait --interval 3600", "");
    assert_eq!(world.asleep_until(&mut wait), Some(NINE + 2_000));
    stop_between_two_writes(&world.home, &daemon);
    // A second later, while the wait still sleeps.
    world.pass(1_000);
    world.answer("s1", "acme", 3, NINE + 5 * 3_600_000, &json!({}));
    world.pass(1_000);
    let next = world.asleep_until(&mut wait);
    daemon.signal("-CONT");
    assert_eq!(next, None, "it went on waiting");
    let (exit, out) = common::limits::said(wait);
    assert_eq!(exit, Some(0), "{out}");
    assert!(out.ends_with("Resume.\n"), "{out}");
}

/// All who wait for the same news are answered together, and what is the same for all of them
/// is read once (`news_of_a_limit_is_worked_out_once_for_all_who_wait` counts it). Each is
/// told what it would be told alone: the limits, the logins and the mark as the daemon tells
/// anybody about that moment, and its own session.
#[test]
fn who_is_answered_with_others_is_told_what_it_would_be_told_alone() {
    const NINE: i64 = common::limits::NINE;
    const HOUR: i64 = common::limits::HOUR;
    let mut world = common::limits::World::new();
    world.answer("s1", "acme", 40, NINE + 2 * HOUR, &json!({}));
    world.answer("s2", "globex", 50, NINE + 3 * HOUR, &json!({}));
    let mut command = world.home.command("daemon");
    command.env("PACER_TEST_DAEMON_CLOCK", world.home.path("clock"));
    let daemon = Daemon::started(command, &world.home);
    // How full the shorter window of each account is.
    let percents = |look: &Value| {
        let windows = look["limits"]["windows"].as_array().unwrap().iter();
        let short = windows.filter(|window| window["lengthMs"] == 5 * HOUR);
        let percents = short.map(|window| window["percent"].as_f64().unwrap());
        percents.collect::<Vec<_>>()
    };
    // Stored, so that the daemon's storing them is not the news.
    wait_for("the first readings", || {
        percents(&daemon.json("/v1/look")) == [40.0, 50.0]
    });
    // And whatever else it stores of them, as whose they are: its clock stands, so that
    // nothing comes after.
    let mark_now = || daemon.json("/v1/look?only=mark")["mark"].clone();
    let mut mark = mark_now();
    loop {
        thread::sleep(Duration::from_secs(1));
        let next = mark_now();
        if std::mem::replace(&mut mark, next.clone()) == next {
            break;
        }
    }
    let mark = mark.as_str().unwrap().to_owned();
    let before = looks(&daemon);
    let sessions = ["s1", "s2", "s3", "s1"];
    let told = thread::scope(|scope| {
        let wait = |session| {
            let path = format!("/v1/look?since={mark}&for=600000&session={session}");
            let daemon = &daemon;
            scope.spawn(move || daemon.json(&path))
        };
        let waits = sessions.map(wait);
        wait_for("all of them to wait", || looks(&daemon) >= before + 4);
        // Not answered at once, as one that saw something else is.
        thread::sleep(Duration::from_millis(300));
        assert!(waits.iter().all(|wait| !wait.is_finished()));
        world.pass(5_000);
        world.answer("s2", "globex", 61, NINE + 3 * HOUR, &json!({}));
        waits.map(|wait| wait.join().unwrap())
    });
    for (session, told) in sessions.iter().zip(&told) {
        assert_eq!(told["at"], NINE + 5_000, "{told:#}");
        assert_ne!(told["mark"], json!(mark), "{told:#}");
        assert_eq!(percents(told), [40.0, 61.0], "not the news: {told:#}");
        let alone = daemon.json(&format!("/v1/look?now={}&session={session}", told["at"]));
        assert_eq!(*told, alone, "{session}");
    }
    // Each its own session, on its own login, and one that nothing is known of.
    assert_ne!(told[0]["session"], told[1]["session"], "{:#}", told[0]);
    assert_eq!(told[0]["session"], told[3]["session"]);
    assert_eq!(told[0]["limits"], told[1]["limits"]);
    assert_eq!(told[0]["limits"], told[2]["limits"]);
    assert!(!told[0]["session"].is_null() && !told[1]["session"].is_null());

    // Who waited and asks a little later, with what it saw before the news, is told the
    // same about the same moment: nothing was stored since. Later than that, about its own.
    let late = format!("/v1/look?since={mark}&for=600000&session=s2");
    world.pass(249);
    assert_eq!(daemon.json(&late), told[1]);
    world.pass(1);
    let later = daemon.json(&late);
    assert_eq!(later["at"], NINE + 5_250);
    assert_eq!(later, daemon.json("/v1/look?session=s2"));
}

/// How often the daemon was asked for `path` at its socket, by anybody.
fn asked(daemon: &Daemon, path: &str) -> u64 {
    let asked = &daemon.json("/")["requests"]["socket"][path];
    asked.as_u64().unwrap_or(0)
}

/// A command takes a look only from a daemon of the very file it was started from: one of
/// another build says the same version and may read the store otherwise, as a branch's
/// beside the one installed, or the one from before an update. Beside such a daemon, and
/// beside an older one that has no looks (404), it reads the store itself, and asks the
/// daemon only what a store cannot tell (`/v1/limits`), as before there were looks. A link
/// to the program is the program: the app's `pacer` is one to its `pacerd`.
#[test]
fn a_command_takes_a_look_only_from_a_daemon_of_its_own_program() {
    let ways = ["a link to it", "another file", "no looks"];
    thread::scope(|scope| {
        for way in ways {
            scope.spawn(move || {
                let home = home();
                home.transcript("acme/s1.jsonl", &many(0..3));
                plugin_ago(&home, EARLIER, "1-acme-opus", "s1", 99, now() + 7_200);
                let program = home.path("elsewhere/pacer");
                let daemon = match way {
                    "a link to it" => {
                        fs::create_dir_all(program.parent().unwrap()).unwrap();
                        std::os::unix::fs::symlink(common::PACER, &program).unwrap();
                        Daemon::start(&home)
                    }
                    "another file" => {
                        common::put_program(std::path::Path::new(common::PACER), &program);
                        Daemon::of(&program, &home)
                    }
                    _ => {
                        let mut command = home.command("daemon");
                        command.env("PACER_TEST_NO_LOOK", "1");
                        Daemon::started(command, &home)
                    }
                };
                daemon.wait_until_up_to_date();
                wait_for("the first reading", || {
                    daemon.get("/v1/snapshot").contains("\"usedPercent\" : 99")
                });
                let (looks, limits) = (asked(&daemon, "/v1/look"), asked(&daemon, "/v1/limits"));
                let command = |line| match way {
                    "a link to it" => home.command_of(&program, line),
                    _ => home.command(line),
                };
                let (exit, out, _) = said(&command("gate --model opus").output().unwrap());
                assert_eq!(exit, Some(10), "{way}: {out}");
                assert!(out.contains("99%"), "{way}: {out}");
                assert!(
                    asked(&daemon, "/v1/look") > looks,
                    "{way}: it was not asked"
                );
                let read_the_store = asked(&daemon, "/v1/limits") > limits;
                assert_eq!(read_the_store, way != "a link to it", "{way}");

                // A wait goes on by the store, and hears of room all the same.
                let wait = start(&mut command("wait --interval 3600"));
                thread::sleep(Duration::from_millis(500));
                plugin(&home, "2-acme-opus", "s1", 3, now() + 5 * 3_600);
                let (exit, out, err) = within(wait, 15);
                assert_eq!((exit, err.as_str()), (Some(0), ""), "{way}: {out}");
                assert!(out.ends_with("Resume.\n"), "{way}: {out}");
            });
        }
    });
}

#[test]
fn a_daemon_that_reads_a_long_history_keeps_no_gate_waiting() {
    let home = home();
    home.transcript("acme/s1.jsonl", &many(0..40_000));
    plugin(&home, "1-acme-opus", "s1", 40, now() + 7_200);
    let daemon = Daemon::start(&home);
    let is_done = || {
        let about = daemon.json("/");
        let mut sources = about["upToDate"].as_array().unwrap().iter();
        sources.any(|it| it.as_str().unwrap().contains("/transcript "))
    };
    let mut meanwhile = 0;
    for percent in 41..80 {
        plugin(
            &home,
            &format!("{percent}-acme-opus"),
            "s1",
            percent,
            now() + 7_200,
        );
        gates(&home, percent);
        if is_done() {
            break;
        }
        meanwhile += 1;
    }
    assert!(meanwhile > 0);
}

/// A look has the daemon write nothing: what it did not store yet the gate reads where it
/// waits. After each write every answer is made again, and every session with a `pacer wait`
/// looks every few seconds while agents write all the time: when each look had the daemon
/// store what it heard, that was most of what it did.
#[test]
fn a_look_has_the_daemon_write_nothing() {
    let home = home();
    home.transcript("acme/s1.jsonl", &many(0..3));
    plugin(&home, "1-acme-opus", "s1", 40, now() + 7_200);
    let daemon = Daemon::start(&home);
    daemon.wait_until_up_to_date();
    let mut stream = UnixStream::connect(&daemon.socket).unwrap();
    stream
        .write_all(b"GET /v1/changes HTTP/1.1\r\n\r\n")
        .unwrap();
    let (tell, told) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(stream).lines().map_while(Result::ok) {
            let is_usage = line.starts_with("data: ") && line.contains("\"usage\"");
            if is_usage && tell.send(()).is_err() {
                return;
            }
        }
    });
    // The first tells of everything.
    told.recv_timeout(Duration::from_secs(30)).unwrap();

    let began = Instant::now();
    for n in 3..15 {
        // An agent at work: the daemon has always heard something that it did not store.
        home.transcript("acme/s1.jsonl", &many(n..n + 1));
        assert!(gate(&home).starts_with("pace: GO"));
    }
    let took = began.elapsed().as_secs();
    // It stores what it heard five seconds apart, and the first of it at once.
    let writes = told.try_iter().count();
    let most = 2 + usize::try_from(took / 5).unwrap();
    assert!(writes <= most, "{writes} writes for 12 looks in {took} s");
}

/// Stops the daemon at a moment when it does not hold the writer, as a stop in the middle of a
/// write is the case of its own that this test does not mean: it holds `writer.lock` until
/// it is let go again. Under load the stop may land there, and the writer is then busy.
fn stop_between_two_writes(home: &Home, daemon: &Daemon) {
    let store = SqliteStore::open(&home.data()).unwrap();
    let start = Instant::now();
    loop {
        daemon.signal("-STOP");
        match store.writer(WriterRole::Daemon) {
            Ok(writer) => {
                drop(writer);
                return;
            }
            Err(error) => {
                assert!(
                    start.elapsed() < Duration::from_secs(10),
                    "the daemon was never between two writes in 10 s: {error:?}"
                );
                daemon.signal("-CONT");
                thread::sleep(Duration::from_millis(20));
            }
        }
    }
}

#[test]
fn a_daemon_that_hangs_keeps_no_gate_waiting() {
    let home = home();
    home.transcript("acme/s1.jsonl", &many(0..3));
    plugin(&home, "1-acme-opus", "s1", 40, now() + 7_200);
    let daemon = Daemon::start(&home);
    daemon.wait_until_up_to_date();
    gates(&home, 40);

    // Between two looks, so that others can write.
    stop_between_two_writes(&home, &daemon);
    plugin(&home, "2-acme-opus", "s1", 50, now() + 7_200);
    gates(&home, 50);

    // While it writes: whoever holds the ledger is as good as the daemon for this. It had
    // begun to take in one of two.
    let store = SqliteStore::open(&home.data()).unwrap();
    let ledger = store.writer(WriterRole::Daemon).unwrap();
    plugin(&home, "3-acme-opus", "s1", 60, now() + 7_200);
    gates(&home, 60);
    let inbox = home.data().join("inbox");
    fs::create_dir_all(inbox.join("taken")).unwrap();
    plugin(&home, "4-acme-opus", "s1", 99, now() + 7_200);
    fs::rename(
        inbox.join("plugin-4-acme-opus.json"),
        inbox.join("taken/plugin-4-acme-opus.json.1.2.3"),
    )
    .unwrap();
    gates(&home, 99);
    assert!(inbox.join("plugin-3-acme-opus.json").exists());
    drop(ledger);

    // Nothing is lost for that.
    daemon.signal("-CONT");
    wait_for("the last reading", || {
        daemon.get("/v1/snapshot").contains("\"usedPercent\" : 99")
    });
    gates(&home, 99);
}

#[test]
fn verdicts_of_the_mac_app_0_9_22_are_read() {
    let home = home();
    let clock = home.path("clock");
    fs::write(&clock, "1768381200000").unwrap(); // 2026-01-14T09:00:00Z
    let verdict = |status: &str, model: &str, used: &str| {
        format!(
            r#""status": "{status}",
      "tripWindow": "{}",
      "model": "{model}",
      "cap": "safe",
      "eta": 0,
      "window": "all",
      "autoModel": false,
      "margin": 0,
      "resumeHeadroom": "auto",
      "usedPercent": {used},
      "resetsInSeconds": 600,
      "tripIdentity": "",
      "tripAccount": "acme",
      "tripLimit": 98,
      "goUntil": null,
      "account": "acme",
      "accountFlag": "",
      "login": "",
      "followsLogin": true,
      "switch": "none",
      "note": "5h at {used}% >= safe limit 98%; resets in 10m",
      "updatedAt": "2026-01-14T08:58:00Z""#,
            if status == "go" { "" } else { "5h" },
        )
    };
    let (opus, sonnet) = (
        verdict("paused", "opus", "99"),
        verdict("go", "sonnet", "12"),
    );
    let text = format!(
        "{{\n      {sonnet},\n  \"verdicts\": {{\n    \"opus\": {{\n      {opus}\n    }},\n    \"sonnet\": {{\n      {sonnet}\n    }}\n  }}\n}}\n"
    );
    fs::create_dir_all(home.path(".claude/pace")).unwrap();
    fs::write(home.path(".claude/pace/state.json"), text).unwrap();
    let status = |model: &str| {
        let mut command = home.command(&format!("status --no-refresh --model {model}"));
        said(&command.env("PACER_TEST_CLOCK", &clock).output().unwrap())
    };
    let (exit, out, _) = status("opus");
    assert_eq!(exit, Some(10), "{out}");
    assert!(out.starts_with("paused: 5h at 99%"), "{out}");
    assert_eq!(status("sonnet").0, Some(0));
    assert_eq!(status("haiku").0, Some(3));
}
