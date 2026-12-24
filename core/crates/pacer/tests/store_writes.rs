//! What the store costs the disk, as Linux counts what a process writes (`/proc/<pid>/io`):
//! `core/docs/store-writes.md`.

#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::disallowed_methods)]

mod common;

use std::fs;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use common::{Daemon, Home, many};
use serde_json::Value;

/// What `/proc/<pid>/io` says a process wrote to the disk, in bytes.
fn written_in(io: &str) -> u64 {
    let line = io.lines().find(|line| line.starts_with("write_bytes:"));
    line.unwrap()["write_bytes:".len()..]
        .trim()
        .parse()
        .unwrap()
}

/// What this process wrote, and every process of it that ended and was waited for.
fn written_here() -> u64 {
    written_in(&fs::read_to_string("/proc/self/io").unwrap())
}

/// What a daemon has written until now. It keeps its memory private, so that only root may
/// read this of it: on CI, where `sudo` asks for nothing.
fn written_by(daemon: &Daemon) -> u64 {
    let file = format!("/proc/{}/io", daemon.process.id());
    let read = Command::new("sudo").args(["-n", "cat", &file]).output();
    let io = read.ok().filter(|read| read.status.success());
    let io = io.expect("only root may read what a daemon wrote, and sudo asks for a password");
    written_in(&String::from_utf8(io.stdout).unwrap())
}

/// As [`Daemon::wait_until_up_to_date`], for as long as a debug build reads a long history.
fn until_up_to_date(daemon: &Daemon) {
    let start = Instant::now();
    let is_read = |source: &Value| source.as_str().unwrap().contains("/transcript ");
    while !daemon.json("/")["upToDate"]
        .as_array()
        .unwrap()
        .iter()
        .any(is_read)
    {
        assert!(
            start.elapsed() < Duration::from_secs(600),
            "never up to date"
        );
        thread::sleep(Duration::from_millis(100));
    }
}

/// 200 MB of transcripts in 400 files: 480,000 requests. Less hid the old batching (50 MB: 7 times
/// the store on main, 2.8 now); here main writes 10 times and this branch 3.2.
fn a_long_history() -> Home {
    let home = Home::new();
    for file in 0..400 {
        let lines = many(file * 1200..(file + 1) * 1200);
        home.transcript(&format!("acme/s{file}.jsonl"), &lines);
    }
    home
}

/// Requests are filed by a hash, so a batch of a few thousand changes a leaf of each such index
/// for nearly every request: when each batch was a commit, a first read-in wrote 34 times the
/// store it made.
#[test]
fn a_first_read_in_writes_less_than_six_times_its_store() {
    let home = a_long_history();
    let before = written_here();
    let mut daemon = Daemon::start(&home);
    until_up_to_date(&daemon);
    // And what it writes as it ends.
    daemon.signal("-TERM");
    assert!(daemon.process.wait().unwrap().success());
    let written = written_here() - before;
    let store = fs::metadata(home.data().join("store.sqlite"))
        .unwrap()
        .len();
    // Or this tests nothing, as where the disk is memory.
    assert!(written >= store, "{written} written, {store} stored");
    assert!(written < 6 * store, "{written} written, {store} stored");
}

/// Nothing changes, so nothing is written to the store or its log. Ten minutes, for the looks at
/// everything that come every two minutes and more. What a login's file says is still there is
/// written every five minutes (`NOTED`): a few blocks, so a bound of four.
#[test]
#[ignore = "ten minutes, in a job of its own"]
fn a_daemon_with_nothing_to_do_writes_nothing() {
    let home = Home::new();
    home.transcript("acme/s1.jsonl", &many(0..1000));
    let daemon = Daemon::start(&home);
    until_up_to_date(&daemon);
    // Whatever comes once after the start.
    thread::sleep(Duration::from_secs(10));
    let stored = |name: &str| fs::metadata(home.data().join(name)).and_then(|m| m.modified());
    let (file, log) = (
        stored("store.sqlite").unwrap(),
        stored("store.sqlite-wal").unwrap(),
    );
    let before = written_by(&daemon);
    thread::sleep(Duration::from_secs(600));
    let written = written_by(&daemon) - before;
    assert!(written <= 4 * 4096, "{written} written in ten minutes");
    assert_eq!(
        stored("store.sqlite").unwrap(),
        file,
        "the store was written"
    );
    assert_eq!(
        stored("store.sqlite-wal").unwrap(),
        log,
        "its log was written"
    );
}
