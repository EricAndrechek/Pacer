//! What a session runs, asked by a gate beside a daemon in the first seconds of a turn: the request
//! that asks is not stored yet, and the one before it is an hour old (#902). The daemon reads the
//! transcripts, so what a session was last seen on is in its store from before, also when it has
//! just begun. And asked by a wait at each of its looks, for as long as it lasts (#909).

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

/// Lets `wait` look, every quarter of a minute, for so many of them. It goes on after that.
fn looks(world: &mut World, wait: &mut Child, times: usize) {
    for _ in 0..times {
        assert!(world.asleep(wait), "it ended: {:?}", wait.wait());
        world.pass(15_000);
    }
    assert!(world.asleep(wait), "it ended: {:?}", wait.wait());
    // It asks for that moment once, and the next look is for whoever goes on with it.
    fs::write(world.home.path("clock").with_extension("asked"), "0").unwrap();
}

/// Lets it look until it ends: with what, and how long that took.
fn ends(world: &mut World, mut wait: Child) -> (Option<i32>, String, i64) {
    let began = world.now;
    while world.asleep(&mut wait) {
        world.pass(15_000);
    }
    let (exit, out) = said(wait);
    (exit, out, world.now - began)
}

const RUNS_ANOTHER: &str = "pace: room is back — the session runs another model now. Resume.";

fn has_paused(world: &World) -> bool {
    let file = world.home.path(".claude/pace/state-session-s1.json");
    file.exists() && world.verdict("state-session-s1")["status"] == "paused"
}

#[test]
fn an_armed_wait_goes_by_a_model_that_is_chosen_under_it() {
    let mut world = full();
    asks(&world, "08:59:50", HAIKU);
    let _daemon = daemon(&world);
    is_stored(&world, 1);
    let mut through = world.start("wait --through-next-pause", "s1");
    looks(&mut world, &mut through, 2);
    assert!(!has_paused(&world));
    asks(&world, "09:00:30", OPUS);
    is_stored(&world, 2);
    looks(&mut world, &mut through, 1);
    assert!(has_paused(&world));
    asks(&world, "09:00:45", HAIKU);
    is_stored(&world, 3);
    let (exit, out, took) = ends(&mut world, through);
    assert!(exit == Some(0) && out.starts_with(RUNS_ANOTHER), "{out}");
    assert_eq!(took, 15_000);

    let mut until = world.start("wait --until-pause", "s1");
    looks(&mut world, &mut until, 1);
    asks(&world, "09:01:10", OPUS);
    is_stored(&world, 4);
    let (exit, out, took) = ends(&mut world, until);
    let why = format!("(model {OPUS}, found from the session)\n");
    assert!(exit == Some(10) && out.ends_with(&why), "{out}");
    assert_eq!(took, 15_000);
}

#[test]
fn a_wait_ends_with_the_model_that_its_pause_was_of() {
    let mut world = full();
    asks(&world, "08:59:50", OPUS);
    let _daemon = daemon(&world);
    is_stored(&world, 1);
    let mut wait = world.start("wait", "s1");
    looks(&mut world, &mut wait, 3);
    asks(&world, "09:00:45", HAIKU);
    is_stored(&world, 2);
    let (exit, out, took) = ends(&mut world, wait);
    assert!(exit == Some(0) && out.contains(RUNS_ANOTHER), "{out}");
    assert_eq!(took, 15_000);
}

/// The turn that begins it is the first of the session, and its request is stored seconds later.
#[test]
fn a_wait_that_begins_before_the_first_request_is_stored_writes_no_pause_of_another_model() {
    let mut world = full();
    let _daemon = daemon(&world);
    let mut until = world.start("wait --until-pause", "s1");
    assert!(world.asleep(&mut until), "{:?}", said(until));
    asks(&world, "09:00:00", HAIKU);
    is_stored(&world, 1);
    world.pass(6_000);
    looks(&mut world, &mut until, 3);
    assert!(!has_paused(&world));
    asks(&world, "09:01:00", OPUS);
    is_stored(&world, 2);
    assert_eq!(ends(&mut world, until).0, Some(10));
}

#[test]
fn a_wait_does_not_go_by_what_only_a_subagent_asks() {
    let aside = "acme/s1/subagents/agent-a1.jsonl";
    let mut world = full();
    asks(&world, "07:00:00", HAIKU);
    asks_in(&world, aside, "08:59:50", OPUS);
    let running = daemon(&world);
    is_stored(&world, 2);
    let mut until = world.start("wait --until-pause", "s1");
    looks(&mut world, &mut until, 4);
    until.kill().unwrap();
    until.wait().unwrap();
    drop(running);

    // Its own is stopped, and the others work on for as long as that lasts.
    let mut world = full();
    asks(&world, "07:00:00", OPUS);
    let _daemon = daemon(&world);
    is_stored(&world, 1);
    let mut wait = world.start("wait --through-next-pause --interval 600", "s1");
    let mut hour = 9;
    while world.asleep(&mut wait) {
        world.pass(600_000);
        if world.now >= NINE + (hour - 9) * HOUR && hour < 14 {
            asks_in(&world, aside, &format!("{hour:02}:00:00"), HAIKU);
            hour += 1;
        }
    }
    let (exit, out) = said(wait);
    assert!(exit == Some(0) && out.contains("the limit reset"), "{out}");
    assert!(world.now >= NINE + 5 * HOUR, "{}", world.now - NINE);
}

#[test]
fn a_daemon_that_is_restarted_under_a_wait_changes_nothing() {
    let mut world = full();
    asks(&world, "08:00:00", OPUS);
    let before = daemon(&world);
    is_stored(&world, 1);
    let mut wait = world.start("wait --through-next-pause", "s1");
    looks(&mut world, &mut wait, 2);
    assert!(has_paused(&world));
    drop(before);
    looks(&mut world, &mut wait, 3);
    let _daemon = daemon(&world);
    looks(&mut world, &mut wait, 3);
    assert!(has_paused(&world));
    asks(&world, "09:02:30", HAIKU);
    is_stored(&world, 2);
    let (exit, out, _) = ends(&mut world, wait);
    assert!(exit == Some(0) && out.starts_with(RUNS_ANOTHER), "{out}");
}
