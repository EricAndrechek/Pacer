//! The gate as scripts and agents meet it: started by itself, fed by the inbox, with
//! others at the same time, stopped in the middle, and where nothing can be written. Its
//! words and rules are in `recorded/`.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;

use std::fs;
use std::process::{Child, Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use common::Home;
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
    let week = now() + 3 * DAY;
    let message = json!({
        "v": 1,
        "at": now() * 1000,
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
    let file = home.data().join(format!("inbox/statusline-{name}.json"));
    fs::write(&file, input.to_string()).unwrap();
    let file = fs::File::options().append(true).open(file).unwrap();
    let time = SystemTime::now() - Duration::from_secs(ago);
    file.set_modified(time).unwrap();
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

/// Its exit code and what it printed, if it is done within this many seconds.
fn within(child: Child, seconds: u64) -> (Option<i32>, String, String) {
    let began = Instant::now();
    let output = child.wait_with_output().unwrap();
    let took = began.elapsed();
    assert!(
        took < Duration::from_secs(seconds),
        "{took:?}: {:?}",
        said(&output)
    );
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
    plugin(&home, "1-acme-opus", "s1", 99, now() + 5);
    let began = Instant::now();
    let (exit, out, _) = within(start(&mut home.command("wait")), 20);
    assert_eq!(exit, Some(0), "{out}");
    assert!(began.elapsed() >= Duration::from_secs(4), "{out}");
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

#[cfg(unix)]
#[test]
fn it_judges_even_where_it_cannot_write() {
    let home = home();
    plugin(&home, "1-acme-opus", "s1", 40, now() + 7_200);
    assert_eq!(home.run("gate").status.code(), Some(0));

    plugin(&home, "2-acme-opus", "s1", 99, now() + 7_200);
    let pace = home.path(".claude/pace");
    for folder in [home.data().join("inbox"), home.data(), pace.clone()] {
        common::writable(&folder, false);
    }
    let (exit, out, err) = said(&home.run("gate"));
    for folder in [home.data().join("inbox"), home.data(), pace] {
        common::writable(&folder, true);
    }
    // By what it knew before, and it says so; or by what it could read.
    assert!(matches!(exit, Some(0 | 10)), "{out}\n{err}");
    assert!(
        out.starts_with("pace: GO") || out.starts_with("pace: PAUSE"),
        "{out}"
    );
    assert!(!err.is_empty(), "{out}");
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
      "note": "{}",
      "updatedAt": "2026-01-14T08:58:00Z""#,
            if status == "go" { "" } else { "5h" },
            format!("5h at {used}% >= safe limit 98%; resets in 10m"),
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
