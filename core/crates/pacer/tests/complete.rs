//! Whether an answer says what it lacks: the same from whoever is asked, with a daemon
//! and without one, and nothing about a line that a crash cut off.

#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;

use std::fs;
use std::io::Write;
use std::time::{Duration, Instant};

use common::{Daemon, Home, OPUS, line, many, wait_for};
use serde_json::Value;

/// In every line that cannot be read. Nothing of a transcript may be anywhere else.
const SECRET: &str = "qXzv7secret";

/// An hour of work that this Pacer understands.
fn known(hour: u32) -> Vec<String> {
    let of = |minute: u32| {
        let time = format!("2026-03-02T{hour:02}:{minute:02}:00.000");
        line(&time, &format!("{hour}-{minute}"), OPUS, "/work/acme")
    };
    (0..40).map(of).collect()
}

/// The same with what it used under another name, and in a newer version.
fn renamed(hour: u32) -> Vec<String> {
    let of = |line: String| {
        let line = line.replace(r#""usage":"#, &format!(r#""text":"{SECRET}","used":"#));
        line.replace("2.1.330", "3.0.0")
    };
    known(hour).into_iter().map(of).collect()
}

fn with_new_kind(hour: u32) -> Vec<String> {
    let new = |line: String| line.replace(r#""usage":{"#, r#""usage":{"new_kind_tokens":5,"#);
    known(hour).into_iter().map(new).collect()
}

fn cut(hour: u32) -> Vec<String> {
    let of = |line: String| line[..line.len() - 60].replace("/work/acme", SECRET);
    known(hour).into_iter().map(of).collect()
}

/// An answer and what doctor says of the store, without a daemon and with one that was just
/// started, after one that reads it all anew. They have to be the same.
fn asked(home: &Home, question: &str) -> (Value, Vec<Value>) {
    let ask = || {
        let usage = home.text(&format!("{question} --json"));
        let doctor = home.run("doctor --json");
        let doctor: Value = serde_json::from_slice(&doctor.stdout).unwrap();
        let checks = doctor["checks"].as_array().unwrap().iter();
        let of_it = |check: &&Value| ["store", "transcripts"].contains(&about(check));
        let checks: Vec<_> = checks.filter(of_it).cloned().collect();
        (usage, checks)
    };
    let without = ask();
    for _ in 0..2 {
        let mut daemon = Daemon::start(home);
        daemon.wait_until_up_to_date();
        assert_eq!(ask(), without);
        daemon.signal("-TERM");
        daemon.process.wait().unwrap();
        assert!(!daemon.log().contains(SECRET));
        // And it is the daemon that takes all of it in.
        fs::remove_dir_all(home.data()).unwrap();
    }
    let (usage, checks) = without;
    assert!(!usage.contains(SECRET) && !format!("{checks:?}").contains(SECRET));
    (serde_json::from_str(&usage).unwrap(), checks)
}

fn about(check: &Value) -> &str {
    check["about"].as_str().unwrap()
}

fn codes(json: &Value) -> Vec<&str> {
    let notes = json["notes"].as_array().unwrap().iter();
    notes.map(|note| note["code"].as_str().unwrap()).collect()
}

/// What doctor says about transcripts.
fn said(checks: &[Value]) -> Vec<(&str, &Value)> {
    let of_it = checks.iter().filter(|it| about(it) == "transcripts");
    let said = of_it.map(|it| (it["state"].as_str().unwrap(), &it["counted"]));
    said.collect()
}

/// No file of Pacer's has any of it.
fn nothing_leaked(home: &Home) {
    let _ = home.text("usage all");
    for file in fs::read_dir(home.data()).unwrap().flatten() {
        let content = fs::read(file.path()).unwrap_or_default();
        let found = content
            .windows(SECRET.len())
            .any(|it| it == SECRET.as_bytes());
        assert!(!found, "{:?}", file.path());
    }
}

#[test]
fn lines_that_a_crash_cut_off_are_for_doctor_alone() {
    let home = Home::new();
    home.transcript("acme/s1.jsonl", &known(10));
    home.transcript("acme/s1.jsonl", &cut(11)[..3]);
    home.transcript("acme/s1.jsonl", &known(12));
    nothing_leaked(&home);
    let (json, checks) = asked(&home, "usage all");
    assert_eq!(json["total"]["requests"], 80);
    assert_eq!(
        (&json["up_to_date"], codes(&json)),
        (&Value::Bool(true), vec![])
    );
    assert_eq!(json["all_understood"], true);
    let [("note", counted)] = said(&checks)[..] else {
        panic!("{checks:?}")
    };
    assert_eq!(
        (&counted["what"], &counted["lines"]),
        (&"broken".into(), &3.into())
    );
    assert_eq!(counted["since"], "2026-03-02T10:30:00Z");
}

#[test]
fn a_new_way_to_write_is_said_of_its_days_and_of_no_other() {
    let home = Home::new();
    let before = line("2026-03-01T12:00:00.000", "0", OPUS, "/work/acme");
    home.transcript("acme/s1.jsonl", &[before]);
    home.transcript("acme/s1.jsonl", &known(10));
    home.transcript("acme/s1.jsonl", &renamed(11)[..2]);
    home.transcript("acme/s1.jsonl", &with_new_kind(12));
    nothing_leaked(&home);
    let (json, checks) = asked(&home, "usage all");
    // That there were two more is known, and nothing else of them.
    assert_eq!(json["total"]["requests"], 83);
    assert_eq!(json["total"]["output_tokens"], 81 * 20);
    assert_eq!(json["up_to_date"], true);
    assert_eq!(json["all_understood"], false);
    assert_eq!(codes(&json), ["not_understood", "uncounted"]);
    let text = |nth: usize| json["notes"][nth]["text"].as_str().unwrap();
    assert!(
        text(0).starts_with("2 lines of Claude Code 3.0.0 are of a kind"),
        "{}",
        text(0)
    );
    assert!(
        text(1).contains("(usage.new_kind_tokens), on 2026-03-02"),
        "{}",
        text(1)
    );
    assert!(text(1).contains("`pacer update`"), "{}", text(1));
    let said = said(&checks);
    assert!(said.iter().all(|(state, _)| *state == "todo"));
    let counted: Vec<_> = said
        .iter()
        .map(|(_, it)| (&it["what"], &it["lines"]))
        .collect();
    let expected = [
        ("not_understood".into(), 2.into()),
        ("uncounted".into(), 40.into()),
    ];
    assert_eq!(
        counted,
        expected.each_ref().map(|(what, lines)| (what, lines))
    );

    let (json, _) = asked(&home, "usage 2026-03-01");
    assert_eq!(
        (&json["all_understood"], codes(&json)),
        (&Value::Bool(true), vec![])
    );
}

/// A newer Claude Code says more about a request than what it used.
#[test]
fn a_new_number_that_is_no_token_is_for_doctor_alone() {
    let home = Home::new();
    let with = |place: &str, more: &str, hour| {
        let new = format!("{place}{more},");
        let lines = known(hour).into_iter();
        let lines = lines.map(|line| line.replace(place, &new));
        lines.collect::<Vec<_>>()
    };
    let more = r#""queue_ms":1234,"cache_hit_ratio":0.9,"context_window":1000000"#;
    home.transcript("acme/s1.jsonl", &with(r#""usage":{"#, more, 10));
    nothing_leaked(&home);
    let (json, checks) = asked(&home, "usage all");
    assert_eq!(
        (&json["all_understood"], codes(&json)),
        (&Value::Bool(true), vec![])
    );
    let [("note", counted)] = said(&checks)[..] else {
        panic!("{checks:?}")
    };
    assert_eq!(
        (&counted["what"], &counted["lines"]),
        (&"new_number".into(), &120.into())
    );
    let text = checks.iter().find(|it| about(it) == "transcripts").unwrap()["text"]
        .as_str()
        .unwrap();
    assert!(text.contains("usage.queue_ms"), "{text}");
    assert!(text.ends_with("so nothing is missing."), "{text}");

    let written = with(r#""cache_creation":{"#, r#""ephemeral_1d":5"#, 11);
    home.transcript("acme/s1.jsonl", &written);
    let (json, _) = asked(&home, "usage all");
    assert_eq!(
        (&json["all_understood"], codes(&json)),
        (&Value::Bool(false), vec!["uncounted"])
    );
}

#[test]
fn when_nothing_is_understood_any_more_it_says_so() {
    let home = Home::new();
    home.transcript("acme/s1.jsonl", &many(0..500));
    home.transcript("acme/s2.jsonl", &renamed(11));
    // One session goes on with the version that it was begun with.
    home.transcript("acme/s3.jsonl", &known(11)[..1]);
    home.transcript("acme/s2.jsonl", &renamed(12));
    nothing_leaked(&home);
    let (json, checks) = asked(&home, "usage all");
    let text = json["notes"][0]["text"].as_str().unwrap();
    let expected = "Claude Code 3.0.0 writes its usage in a way that this Pacer does not know, so \
                    nothing since 2026-03-02 is counted. Run `pacer update`.";
    assert!(text.starts_with(expected), "{text}");
    assert_eq!(codes(&json), ["not_understood"]);
    let of_it = checks.iter().find(|it| about(it) == "transcripts").unwrap();
    assert_eq!(of_it["run"][0], "pacer update");

    // Claude Code deletes its transcripts after a month, and what they said stays unknown.
    // It was written long ago, so nothing is to be done about it either.
    assert_eq!(home.json("usage all")["all_understood"], false);
    fs::remove_file(home.path(".claude/projects/acme/s2.jsonl")).unwrap();
    let json = home.json("usage all");
    let text = json["notes"][0]["text"].as_str().unwrap();
    assert!(
        text.ends_with("It cannot be read again, so it stays so."),
        "{text}"
    );
}

#[test]
fn a_file_that_is_being_written_lacks_nothing() {
    let home = Home::new();
    home.transcript("acme/s1.jsonl", &known(10));
    let path = home.path(".claude/projects/acme/s1.jsonl");
    let last = line("2026-03-02T11:00:00.000", "last", OPUS, "/work/acme");
    let append = |text: &str| {
        let mut file = fs::File::options().append(true).open(&path).unwrap();
        file.write_all(text.as_bytes()).unwrap();
    };
    append(&last[..150]);
    let (json, checks) = asked(&home, "usage all");
    assert_eq!(
        (&json["all_understood"], codes(&json)),
        (&Value::Bool(true), vec![])
    );
    assert_eq!(said(&checks), []);

    // Nobody went on with it for two hours.
    let long_ago = std::time::SystemTime::now() - Duration::from_secs(2 * 60 * 60);
    let file = fs::File::options().append(true).open(&path).unwrap();
    file.set_modified(long_ago).unwrap();
    let (json, checks) = asked(&home, "usage all");
    assert_eq!(
        (&json["all_understood"], codes(&json)),
        (&Value::Bool(true), vec![])
    );
    assert_eq!(said(&checks).len(), 1);
    assert_eq!(said(&checks)[0].1["lines"], 1);

    append(&last[150..]);
    append("\n");
    let (json, checks) = asked(&home, "usage all");
    assert_eq!(json["total"]["requests"], 41);
    assert_eq!(said(&checks), []);
}

/// The trial that this is from had about as many, one in a thousand.
#[test]
fn many_cut_lines_among_many_more_change_no_answer() {
    let home = Home::new();
    let (all, every) = (36_000, 1_000);
    let mut lines = many(0..all);
    for line in lines.iter_mut().step_by(every) {
        line.truncate(200);
    }
    home.transcript("acme/s1.jsonl", &lines);
    let (json, checks) = asked(&home, "usage all");
    assert_eq!(json["total"]["requests"], all - 36);
    assert_eq!(
        (&json["all_understood"], codes(&json)),
        (&Value::Bool(true), vec![])
    );
    assert_eq!(said(&checks)[0].1["lines"], 36);
}

/// What was written before a command was started is nearly always in its answer. The system
/// can tell the daemon of it later than that, and then it is in the one after.
#[test]
fn an_answer_through_the_daemon_is_seldom_behind() {
    let home = Home::new();
    home.transcript("acme/s1.jsonl", &known(10));
    let daemon = Daemon::start(&home);
    daemon.wait_until_up_to_date();
    let mut behind = 0;
    for nth in 0..10_u32 {
        let time = format!("2026-03-02T12:{nth:02}:00.000");
        let line = line(&time, &format!("new-{nth}"), OPUS, "/work/acme");
        home.transcript("acme/s1.jsonl", &[line]);
        // FSEvents tells a little later. Linux does it at once.
        if cfg!(target_os = "macos") {
            std::thread::sleep(Duration::from_millis(50));
        }
        let json = home.json("usage all");
        assert_eq!(json["up_to_date"], true);
        behind += u32::from(json["total"]["requests"] != 41 + nth);
        // On a Mac the next change would be told only with those that follow it.
        wait_for("the line", || home.requests() == u64::from(41 + nth));
        if cfg!(target_os = "macos") {
            std::thread::sleep(Duration::from_millis(400));
        }
    }
    assert!(behind <= 3, "{behind}");
}

#[test]
fn asking_for_what_is_fresh_takes_no_time_when_nothing_is_new() {
    let home = Home::new();
    for nth in 0..2_000 {
        let line = line(
            "2026-03-02T12:00:00.000",
            &nth.to_string(),
            OPUS,
            "/work/acme",
        );
        home.transcript(&format!("acme/s{nth}.jsonl"), &[line]);
    }
    let daemon = Daemon::start(&home);
    daemon.wait_until_up_to_date();
    std::thread::sleep(Duration::from_secs(1));
    let times = (0..21)
        .map(|_| {
            let start = Instant::now();
            let about = daemon.json("/?fresh");
            assert_eq!(about["upToDate"].as_array().unwrap().len(), 1);
            start.elapsed()
        })
        .collect::<Vec<_>>();
    // The quickest, as the others say how busy the computer is.
    assert!(
        times.iter().min().unwrap() < &Duration::from_millis(10),
        "{times:?}"
    );
}
