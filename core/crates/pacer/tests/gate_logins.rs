//! The gate where it is not plain whose limit it is, or which model's: what an independent
//! review found it wrong about. Each test names the finding. The rules themselves are tested
//! in `pacer-engine` and `pacer-domain`; here it is the program, fed by the inbox.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;

use std::fs;
use std::process::{Child, Stdio};
use std::thread;
use std::time::Duration;

use common::Home;
use serde_json::{Value, json};

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
/// 2026-01-14T09:00:00Z.
const NINE: i64 = 1_768_381_200_000;
const NUMBER: &str = "0123456789ab";

/// A home with a clock of its own.
struct World {
    home: Home,
    now: i64,
    told: usize,
}

impl World {
    fn new() -> Self {
        let home = Home::new();
        fs::create_dir_all(home.data().join("inbox")).unwrap();
        let mut world = Self {
            home,
            now: NINE,
            told: 0,
        };
        world.pass(0);
        world
    }

    fn pass(&mut self, ms: i64) {
        self.now += ms;
        let clock = self.home.path("clock");
        fs::write(clock.with_extension("next"), self.now.to_string()).unwrap();
        fs::rename(clock.with_extension("next"), clock).unwrap();
    }

    /// What the plugin passes on of an answer to `session` just now: 5h at `percent` until
    /// `resets`, the week at 20%, and whatever `more` has.
    fn answer(&mut self, session: &str, account: &str, percent: i64, resets: i64, more: &Value) {
        let mut limits = json!({
            "unified-status": "allowed",
            "unified-5h-utilization": (percent as f64 / 100.0).to_string(),
            "unified-5h-reset": (resets / 1000).to_string(),
            "unified-7d-utilization": "0.2",
            "unified-7d-reset": ((NINE + 72 * HOUR) / 1000).to_string(),
        });
        for (name, value) in more.as_object().into_iter().flatten() {
            limits[name] = value.clone();
        }
        let message = json!({
            "v": 1, "at": self.now, "session": session, "client": "2.1.353",
            "account": account, "model": "claude-haiku-5-5", "status": 200, "limits": limits,
        });
        self.told += 1;
        let file = format!("inbox/plugin-{}-{session}.json", self.told);
        fs::write(self.home.data().join(file), message.to_string()).unwrap();
    }

    fn start(&self, line: &str, session: &str) -> Child {
        let mut command = self.home.command(line);
        let command = command.env("PACER_TEST_CLOCK", self.home.path("clock"));
        if !session.is_empty() {
            command.env("CLAUDE_CODE_SESSION_ID", session);
        }
        let piped = command.stdout(Stdio::piped()).stderr(Stdio::piped());
        piped.spawn().unwrap()
    }

    fn run(&self, line: &str, session: &str) -> (Option<i32>, String) {
        said(self.start(line, session))
    }

    fn verdict(&self, name: &str) -> Value {
        let file = self.home.path(&format!(".claude/pace/{name}.json"));
        serde_json::from_str(&fs::read_to_string(file).unwrap()).unwrap()
    }
}

/// Its exit code, and everything it printed.
fn said(child: Child) -> (Option<i32>, String) {
    let output = child.wait_with_output().unwrap();
    let text = [output.stdout, output.stderr].concat();
    (output.status.code(), String::from_utf8(text).unwrap())
}

/// A limit of one model, which the server names by number.
fn scoped(level: f64) -> Value {
    let limit = json!({
        "utilization": level, "resets_at": (NINE + 72 * HOUR) / 1000, "at_limit": level >= 1.0,
    });
    json!({"unified-usage-scopes": json!({"others": {NUMBER: limit}}).to_string()})
}

/// Findings 1 and 2. Nobody is stopped by a limit that may not be theirs, but they are told.
#[test]
fn the_limit_of_a_model_that_nobody_knows_is_told_of() {
    let mut world = World::new();
    world.answer("s1", "acme", 10, NINE + 4 * HOUR, &scoped(1.0));
    let (exit, out) = world.run("gate --model claude-opus-5-5", "");
    assert_eq!(exit, Some(0), "{out}");
    let note = "(a limit of one model is full, and Pacer does not know which model it is)";
    assert!(out.contains(note), "{out}");
    // Every window binds who names no model.
    let (exit, out) = world.run("gate --model all", "");
    assert_eq!(exit, Some(10), "{out}");
    assert!(out.contains("weekly, one model at 100%"), "{out}");
    let (_, out) = world.run("report --model opus", "");
    let of_model = out
        .lines()
        .find(|line| line.starts_with("weekly, one model"));
    assert!(of_model.unwrap().contains("100% used"), "{out}");
    let column = |line: &str| line.find("% used").unwrap();
    let mut columns: Vec<_> = out.lines().map(column).collect();
    columns.dedup();
    assert_eq!(columns.len(), 1, "{out}");
    assert!(!out.contains(NUMBER), "{out}");

    // With room nothing is said.
    let mut world = World::new();
    world.answer("s1", "acme", 10, NINE + 4 * HOUR, &scoped(0.5));
    let (exit, out) = world.run("gate --model claude-opus-5-5", "");
    assert!(exit == Some(0) && !out.contains("one model"), "{out}");
}

/// Finding 4. The gate judges the one login it knows, as on the Mac, and says in the file that
/// this session can be on another.
#[test]
fn a_pause_says_when_nothing_is_known_of_the_session() {
    let mut world = World::new();
    world.answer("s1", "acme", 100, NINE + 4 * HOUR, &json!({}));
    assert_eq!(world.run("gate --model opus", "fresh").0, Some(10));
    let verdict = world.verdict("state-session-fresh");
    assert_eq!(verdict["newSession"], true, "{verdict}");
    for (line, session) in [
        ("gate --model opus", "s1"),
        ("gate --account acme", "fresh"),
    ] {
        assert_eq!(world.run(line, session).0, Some(10));
        let verdict = world.verdict(&format!("state-session-{session}"));
        assert_eq!(verdict.get("newSession"), None, "{line}: {verdict}");
    }
    // Its first answer says whose it is.
    world.answer("fresh", "globex", 3, NINE + 5 * HOUR, &json!({}));
    world.pass(MINUTE);
    assert_eq!(world.run("gate --model opus", "fresh").0, Some(0));
    assert_eq!(world.run("gate --model opus", "s1").0, Some(10));
}

/// Finding 6. The computer sleeps over the reset and long after it.
#[test]
fn a_wait_for_one_window_ends_also_when_that_is_gone() {
    let mut world = World::new();
    world.answer("s1", "acme", 100, NINE + 2 * HOUR, &json!({}));
    assert_eq!(world.run("gate --window 5h", "").0, Some(10));
    let wait = world.start("wait", "");
    thread::sleep(Duration::from_millis(700));
    world.pass(8 * HOUR);
    let (exit, out) = said(wait);
    assert_eq!(exit, Some(0), "{out}");
    assert!(out.ends_with("Resume.\n") && !out.contains("()"), "{out}");
    // At the first look it is a word that means nothing.
    let (exit, out) = world.run("wait --window 6h", "");
    assert!(
        exit == Some(1) && out.contains("matches no window"),
        "{out}"
    );
}

/// Finding 17.
#[test]
fn a_number_without_end_is_one_to_wait_by() {
    let mut world = World::new();
    world.answer("s1", "acme", 10, NINE + 4 * HOUR, &json!({}));
    for option in ["--max-wait", "--interval", "--max-age", "--switch-grace"] {
        let line = format!("wait --until-pause {option} {}", i64::MAX);
        let mut wait = world.start(&line, "");
        thread::sleep(Duration::from_millis(500));
        assert!(wait.try_wait().unwrap().is_none(), "{:?}", said(wait));
        wait.kill().unwrap();
        wait.wait().unwrap();
    }
}

/// A typo is refused, and the next wait is none of it.
#[test]
fn what_was_refused_is_not_inherited() {
    let mut world = World::new();
    world.answer("s1", "acme", 99, NINE + MINUTE, &json!({}));
    assert_eq!(world.run("gate --model opus", "").0, Some(10));
    assert_eq!(world.run("gate --account 9999", "").0, Some(4));
    let wait = world.start("wait", "");
    thread::sleep(Duration::from_millis(700));
    world.pass(2 * MINUTE);
    let (exit, out) = said(wait);
    assert_eq!(exit, Some(0), "{out}");
    assert!(out.contains("--model opus"), "{out}");
}

/// Servers are not exact, and what is left is told in whole seconds.
#[test]
fn a_reset_is_shown_at_its_own_minute() {
    let mut world = World::new();
    world.pass(417);
    world.answer("s1", "acme", 99, NINE + 8 * HOUR, &json!({}));
    let (exit, out) = world.run("gate", "");
    assert_eq!(exit, Some(10), "{out}");
    assert!(out.contains("(Wed 5:00 PM)"), "{out}");
}
