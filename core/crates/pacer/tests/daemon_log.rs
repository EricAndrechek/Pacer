//! The lines of the daemon's log start with the time, but not where something else times them.

#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::process::Stdio;

use common::{Home, wait_for};

/// 2026-12-23T17:49:10.073Z
const NOW: i64 = 1_798_048_150_073;
const TIME: &str = "2026-12-23T17:49:10.073Z";

/// What a daemon whose stderr is a file says first, when `stream` says what the journal is
/// (given the device and inode of that file).
fn first_line(stream: impl Fn(u64, u64) -> Option<String>) -> String {
    let home = Home::new();
    fs::write(home.path("clock"), NOW.to_string()).unwrap();
    let log = home.path("stderr");
    let file = fs::File::create(&log).unwrap();
    let meta = file.metadata().unwrap();
    let mut command = home.command("daemon");
    command.env("PACER_TEST_CLOCK", home.path("clock"));
    if let Some(stream) = stream(meta.dev(), meta.ino()) {
        command.env("JOURNAL_STREAM", stream);
    }
    let mut daemon = command.stderr(Stdio::from(file)).spawn().unwrap();
    let says = || fs::read_to_string(&log).is_ok_and(|log| log.contains("Answering at "));
    wait_for("the daemon to answer", says);
    let _ = daemon.kill();
    let _ = daemon.wait();
    let text = fs::read_to_string(&log).unwrap();
    text.lines().next().unwrap().to_owned()
}

#[test]
fn a_line_of_the_log_starts_with_the_time() {
    let line = first_line(|_, _| None);
    let rest = line.strip_prefix(&format!("{TIME} ")).expect(&line);
    assert!(rest.starts_with("Answering at "), "{line}");
}

#[test]
fn under_the_journal_a_line_is_not_timed() {
    let line = first_line(|device, inode| Some(format!("{device}:{inode}")));
    assert!(line.starts_with("Answering at "), "{line}");
}

#[test]
fn another_stream_than_stderr_is_not_the_journal() {
    let line = first_line(|device, inode| Some(format!("{device}:{}", inode + 1)));
    assert!(line.starts_with(TIME), "{line}");
}
