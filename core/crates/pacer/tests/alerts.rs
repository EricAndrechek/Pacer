//! Alerts as the program has them. No test shows a notice: this program is in no app, and what
//! it would ask on a Linux is nowhere.

#![cfg(unix)]
#![allow(clippy::disallowed_methods, clippy::unwrap_used)]

mod common;

use std::process::{Command, Output};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use common::limits::World;
use common::{Daemon, Home, wait_for};
use serde_json::json;

const MINUTE: i64 = 60 * 1000;

fn command(home: &Home, line: &str) -> Command {
    let mut command = home.command(line);
    command
        .env("PACER_SETUP_ONLY_IN", home.path(""))
        .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nowhere/bus")
        .env("PACER_TEST_ALERTS_EVERY_MS", "20");
    command
}

fn run(home: &Home, line: &str) -> (Option<i32>, String) {
    let Output { status, stdout, .. } = command(home, line).output().unwrap();
    (status.code(), String::from_utf8(stdout).unwrap())
}

#[test]
fn setup_turns_them_on_only_where_they_can_be_shown() {
    let home = Home::new();
    let (code, said) = run(&home, "setup --yes --no-service --alerts");
    assert_eq!(code, Some(2), "{said}");
    assert!(said.contains("Turn alerts on"), "{said}");
    assert!(said.contains("Alerts were not turned on"), "{said}");
    // All else is done.
    let (code, said) = run(&home, "setup --yes --no-service");
    assert_eq!(code, Some(0), "{said}");
    assert!(!said.contains("lerts"), "{said}");
    assert_eq!(run(&home, "config get alerts.on").1, "false\n");

    run(&home, "config set alerts.on on");
    let (code, said) = run(&home, "setup --yes --no-service --no-alerts");
    assert_eq!(code, Some(0), "{said}");
    assert!(said.contains("Alerts are off"), "{said}");
    assert_eq!(run(&home, "config get alerts.on").1, "false\n");
}

#[test]
fn the_daemon_has_them_shown_and_doctor_says_if_it_cannot() {
    let now = || {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        i64::try_from(now.as_millis()).unwrap()
    };
    // Two answers of one minute would be taken for one.
    let mut world = World::at(now() - 2 * MINUTE);
    let resets = world.now + 240 * MINUTE;
    run(&world.home, "config set alerts.on on");
    let doctor = |world: &World| run(&world.home, "doctor --json").1;
    assert!(doctor(&world).contains("it does not run"));

    // Where it stands at first is no news.
    world.answer("s1", "acme", 50, resets, &json!({}));
    let start = |world: &World| {
        let (daemon, _) = Daemon::started(command(&world.home, "daemon"), &world.home, "");
        wait_for("the daemon to look", || {
            daemon.json("/")["notices"] == json!("nowhere")
        });
        daemon
    };
    let mut daemon = start(&world);
    assert!(doctor(&world).contains("nothing here can show them"));
    // A reading has whole seconds, and one of the second of the first look is from before it.
    thread::sleep(Duration::from_millis(1100));
    world.pass(now() - world.now);
    world.answer("s1", "acme", 80, resets, &json!({}));
    let not_shown = "A notice is not shown: unavailable: ";
    let log = daemon.log_until(not_shown);
    assert_eq!(log.matches(not_shown).count(), 1, "{log}");

    // What was said is said, whoever says it next.
    daemon.signal("-TERM");
    drop(daemon);
    let mut daemon = start(&world);
    daemon.signal("-TERM");
    let log = daemon.log();
    assert!(!log.contains("notice"), "{log}");
}
