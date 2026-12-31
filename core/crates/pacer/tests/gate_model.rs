//! What a session runs, asked by a gate beside a daemon in the first seconds of a turn: the request
//! that asks is not stored yet, and the one before it is an hour old (#902). The daemon reads the
//! transcripts, so what a session was last seen on is in its store from before, also when it has
//! just begun.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;

use std::fs;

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
    asks_in(world, "acme/s1.jsonl", time, model);
}

/// The same for whoever writes to this transcript, in the name of `s1`.
fn asks_in(world: &World, file: &str, time: &str, model: &str) {
    let time = format!("2026-01-14T{time}.000");
    let id = format!("{time} {file}");
    let request = line(&time, &id, model, "/work/acme");
    world.home.transcript(file, &[request]);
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

/// Issue 908: for a quarter of an hour it was said to run both, and then no model's own limit
/// counted, so it was let go into the one of the model that it had just chosen.
#[test]
fn nobody_is_let_go_into_the_limit_of_a_model_that_was_just_chosen() {
    let mut world = full();
    asks(&world, "08:55:00", HAIKU);
    asks(&world, "09:00:00", OPUS);
    let _daemon = daemon(&world);
    is_stored(&world, 2);
    let (exit, out, took) = takes(&mut world, "gate");
    let why = format!("(model {OPUS}, found from the session)\n");
    assert!(exit == Some(10) && out.ends_with(&why), "{out}");
    assert_eq!(took, 0);
}

/// Its subagents and workflows ask in its name and later than it does, each in a file of its own.
#[test]
fn what_subagents_run_does_not_count_as_what_the_session_runs() {
    for file in [
        "acme/s1/subagents/agent-a1.jsonl",
        "acme/s1/subagents/workflows/run-1/agent-a1.jsonl",
    ] {
        for (own, helpers, expected) in [(HAIKU, OPUS, 0), (OPUS, HAIKU, 10)] {
            let mut world = full();
            asks(&world, "08:59:00", own);
            asks_in(&world, file, "08:59:30", helpers);
            let _daemon = daemon(&world);
            is_stored(&world, 2);
            let (exit, out, took) = takes(&mut world, "gate");
            let why = format!("(model {own}, found from the session)\n");
            assert!(exit == Some(expected) && out.ends_with(&why), "{out}");
            assert_eq!(took, 0);
        }
    }
}
