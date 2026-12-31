//! What a session runs, asked beside a daemon in the first seconds of a turn: the request that asks
//! is not stored yet, and the one before it is an hour old (#902). The daemon reads the transcripts,
//! so what a session was last seen on is in its store from before, also when it has just begun.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;

use std::fs;
use std::process::Child;

use common::limits::{HOUR, NINE, World, said};
use common::{Daemon, line, wait_for};
use serde_json::json;

const OPUS: &str = "claude-opus-5-5";
const HAIKU: &str = "claude-haiku-5-5";

/// `s1` is told that the week of Opus is full, and the week of all models is not.
fn full() -> World {
    let mut world = World::new();
    fs::create_dir_all(world.home.path(".claude/projects/acme")).unwrap();
    let opus = json!({
        "unified-7d_opus-utilization": "0.99",
        "unified-7d_opus-reset": ((NINE + 5 * HOUR) / 1000).to_string(),
    });
    world.answer("s1", "acme", 30, NINE + 4 * HOUR, &opus);
    world.pass(1_000);
    world
}

/// `s1` asked `model` at this time of the day.
fn asks(world: &World, time: &str, model: &str) {
    let time = format!("2026-01-14T{time}.000");
    let request = line(&time, time.as_str(), model, "/work/acme");
    world.home.transcript("acme/s1.jsonl", &[request]);
}

/// A daemon that goes by the clock of the test, and has read what there is.
fn daemon(world: &World) -> Daemon {
    let mut command = world.home.command("daemon");
    command.env("PACER_TEST_DAEMON_CLOCK", world.home.path("clock"));
    let daemon = Daemon::started(command, &world.home);
    daemon.wait_until_up_to_date();
    daemon
}

/// The daemon stores what it reads up to five seconds late.
fn is_stored(world: &World, requests: u64) {
    wait_for("the request to be stored", || {
        world.home.requests() == requests
    });
}

/// What `line` says, and how long it looked for what the session runs.
fn takes(world: &mut World, line: &str) -> (Option<i32>, String, i64) {
    let mut asked = world.start(line, "s1");
    let began = world.now;
    while world.asleep(&mut asked) {
        world.pass(500);
    }
    let (exit, out) = said(asked);
    (exit, out, world.now - began)
}

/// The limit that is full is of no model that it runs. The request that asks can be of another one
/// by now, so for six seconds it looks whether that is stored.
#[test]
fn a_quiet_session_goes_by_the_model_that_it_was_last_seen_on() {
    let mut world = full();
    asks(&world, "07:00:00", OPUS);
    asks(&world, "08:00:00", HAIKU);
    let first = daemon(&world);
    is_stored(&world, 2);
    let went = format!("pace: GO. (model {HAIKU}, the last one this session was seen on)\n");
    assert_eq!(takes(&mut world, "gate"), (Some(0), went.clone(), 6_000));

    // One that has just begun has it from the store, whatever there is to read.
    drop(first);
    let anew = daemon(&world);
    assert_eq!(takes(&mut world, "gate"), (Some(0), went, 6_000));
    // Without one nobody stores what the session asks, and what it was last seen on can be of any
    // time.
    drop(anew);
    let (exit, out, took) = takes(&mut world, "gate");
    let paused = "(model not known, so every limit counts)\n";
    assert!(exit == Some(10) && out.ends_with(paused), "{out}");
    assert_eq!(took, 0);
}

#[test]
fn a_quiet_session_is_paused_by_the_own_limit_of_the_model_that_it_was_last_seen_on() {
    let mut world = full();
    asks(&world, "07:00:00", HAIKU);
    asks(&world, "08:00:00", OPUS);
    let _daemon = daemon(&world);
    is_stored(&world, 2);
    let (exit, out, took) = takes(&mut world, "gate");
    let why = format!("(model {OPUS}, the last one this session was seen on)\n");
    assert!(exit == Some(10) && out.ends_with(&why), "{out}");
    assert_eq!(took, 6_000);
}

/// Somebody chose another model while it was quiet: the request that asks says so.
#[test]
fn nobody_is_let_go_into_the_limit_of_a_model_that_was_chosen_since() {
    let mut world = full();
    asks(&world, "08:00:00", HAIKU);
    let _daemon = daemon(&world);
    is_stored(&world, 1);
    let mut gate = world.start("gate", "s1");
    assert!(world.asleep(&mut gate));
    asks(&world, "09:00:00", OPUS);
    is_stored(&world, 2);
    world.pass(500);
    let (exit, out) = said(gate);
    let why = format!("(model {OPUS}, found from the session)\n");
    assert!(exit == Some(10) && out.ends_with(&why), "{out}");
}

/// The first gate of a session comes before its first request is stored, so every limit counts.
/// `line` waits for that, and hears then of the request.
fn waits(line: &str) -> (World, Daemon, Child) {
    let mut world = full();
    let daemon = daemon(&world);
    let (exit, out, _) = takes(&mut world, "gate");
    let why = "(model not known, so every limit counts)\n";
    assert!(exit == Some(10) && out.ends_with(why), "{out}");
    let mut wait = world.start(line, "s1");
    assert!(world.asleep(&mut wait), "{:?}", said(wait));
    assert_eq!(world.verdict("state-session-s1")["status"], "paused");
    asks(&world, "09:00:00", HAIKU);
    is_stored(&world, 1);
    world.pass(15_000);
    (world, daemon, wait)
}

/// Whoever stopped for that pause has nothing else to wake it, so the armed one ends too.
#[test]
fn a_wait_ends_when_the_limit_is_not_of_what_the_session_runs() {
    let rearm = " Re-arm `pacer wait --through-next-pause` in the background.";
    for (line, more) in [("wait", ""), ("wait --through-next-pause", rearm)] {
        let (world, _daemon, wait) = waits(line);
        let (exit, out) = said(wait);
        let over = format!(
            "pace: the limit that this wait was for does not count for this work (model {HAIKU}, \
             found from the session). Resume.{more}\n"
        );
        assert!(exit == Some(0) && out.ends_with(&over), "{out}");
        assert_eq!(world.verdict("state-session-s1")["status"], "go");
    }
}
