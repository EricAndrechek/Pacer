//! The gate where it is not plain whose limit it is, or which model's: what an independent
//! review found it wrong about. Each test names the finding. The rules themselves are tested
//! in `pacer-engine` and `pacer-domain`; here it is the program, fed by the inbox.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;

use std::fs;
use std::thread;
use std::time::Duration;

use common::limits::{HOUR, MINUTE, NINE, World, said};
use serde_json::{Value, json};

const NUMBER: &str = "0123456789ab";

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
    let mut wait = world.start("wait", "");
    assert!(world.asleep(&mut wait), "{:?}", said(wait));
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

/// The same when the computer slept before the wait looked at all (#821): the gate found
/// the window, so its name is no typo for having ended since.
#[test]
fn a_wait_that_first_looks_after_its_window_ended_resumes() {
    let mut world = World::new();
    world.answer("s1", "acme", 100, NINE + 2 * HOUR, &json!({}));
    assert_eq!(world.run("gate --window 5h", "").0, Some(10));
    world.pass(8 * HOUR);
    let (exit, out) = world.run("wait", "");
    assert_eq!(exit, Some(0), "{out}");
    assert!(out.ends_with("Resume.\n"), "{out}");
    // A word that the gate did not find is still one.
    let (exit, out) = world.run("wait --window 6h", "");
    assert!(
        exit == Some(1) && out.contains("matches no window"),
        "{out}"
    );
}

/// The computer sleeps after the wait looked and before it rested, over the reset (#821).
/// The reset it rested for has come, so it looks again at once: on a clock that nobody
/// moves any more, a rest of its own would never end.
#[test]
fn a_reset_that_came_between_a_look_and_the_rest_is_not_rested_for() {
    let mut world = World::new();
    world.answer("s1", "acme", 100, NINE + 2 * HOUR, &json!({}));
    assert_eq!(world.run("gate", "").0, Some(10));
    // Somebody else writes the verdict on file just then, so that the wait waits for them
    // to write its own, after its look: the first sleep it asks for.
    let lock = fs::File::create(world.home.path(".claude/pace/state.json.lock")).unwrap();
    lock.lock().unwrap();
    let mut wait = world.start("wait", "");
    assert!(world.asleep(&mut wait), "{:?}", said(wait));
    drop(lock);
    world.pass(8 * HOUR);
    if world.asleep(&mut wait) {
        wait.kill().unwrap();
        panic!("it rested past a reset that had come: {:?}", said(wait));
    }
    let (exit, out) = said(wait);
    assert_eq!(exit, Some(0), "{out}");
    assert!(
        out.contains("waiting") && out.ends_with("Resume.\n"),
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
    let mut wait = world.start("wait", "");
    assert!(world.asleep(&mut wait), "{:?}", said(wait));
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

/// All of the above beside a daemon, both ways: it answers each look, or the store is read.
/// Not without the feature `online`: what a daemon answers a look with is not of it.
#[test]
#[cfg_attr(
    not(feature = "online"),
    ignore = "a look is the same without `online`"
)]
fn everything_here_comes_out_the_same_beside_a_daemon() {
    common::limits::beside_a_daemon(&[]);
}
