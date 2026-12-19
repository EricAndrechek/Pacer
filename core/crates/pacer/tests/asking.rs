//! What a command makes of whatever is at the daemon's socket.

#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;

use std::fs::{self, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use common::{Daemon, Home, many};
use pacer_store_sqlite::SCHEMA;
use serde_json::{Value, json};

/// Something at the socket that answers every question with `answer`.
fn pretend(home: &Home, answer: impl Fn(&mut UnixStream) + Send + 'static) {
    let socket = home.data().join("pacer.sock");
    let _ = fs::remove_file(&socket);
    let listener = UnixListener::bind(socket).unwrap();
    thread::spawn(move || {
        for line in listener.incoming() {
            let mut line = line.unwrap();
            let _ = line.read(&mut [0; 1000]).unwrap();
            answer(&mut line);
        }
    });
}

fn says(about: &Value) -> impl Fn(&mut UnixStream) + Send + 'static {
    let answer = format!("HTTP/1.1 200 OK\r\n\r\n{about}");
    move |line| drop(line.write_all(answer.as_bytes()))
}

#[test]
fn only_a_daemon_that_knows_everything_saves_the_look() {
    let home = Home::new();
    home.transcript("acme/s1.jsonl", &many(0..3));
    let daemon = Daemon::start(&home);
    daemon.wait_until_up_to_date();
    let about = daemon.json("/");
    drop(daemon);
    assert_eq!(home.requests(), 3);
    home.transcript("acme/s1.jsonl", &many(3..4));

    // It is believed, so what it does not know of is not found.
    pretend(&home, says(&about));
    assert_eq!(home.requests(), 3);

    let mut next = 4;
    let mut is_found = |what: &str| {
        let start = Instant::now();
        assert_eq!(home.requests(), next, "{what}");
        assert!(start.elapsed() < Duration::from_secs(10), "{what}");
        next += 1;
        home.transcript("acme/s1.jsonl", &many((next - 1) as u32..next as u32));
    };
    let with = |field: &str, value: Value| {
        let mut about = about.clone();
        about[field] = value;
        about
    };
    pretend(&home, says(&with("version", json!("0.0.1"))));
    is_found("another version");
    pretend(&home, says(&with("store", json!("another"))));
    is_found("another store");
    pretend(&home, says(&with("upToDate", json!([]))));
    is_found("one that is not up to date");
    pretend(&home, says(&json!({})));
    is_found("something else");
    pretend(&home, |line| {
        drop(line.write_all(b"HTTP/1.1 503 No\r\n\r\n"))
    });
    is_found("one that cannot answer");
    let held = Arc::new(Mutex::new(Vec::new()));
    pretend(&home, move |line| {
        held.lock().unwrap().push(line.try_clone().unwrap())
    });
    is_found("one that says nothing");
    fs::write(home.data().join("pacer.sock.old"), "").unwrap();
    fs::rename(
        home.data().join("pacer.sock.old"),
        home.data().join("pacer.sock"),
    )
    .unwrap();
    is_found("a file");
}

#[test]
fn a_daemon_that_hangs_is_as_none() {
    let home = Home::new();
    home.transcript("acme/s1.jsonl", &many(0..3));
    let daemon = Daemon::start(&home);
    daemon.wait_until_up_to_date();
    daemon.signal("-STOP");
    home.transcript("acme/s1.jsonl", &many(3..5));
    let start = Instant::now();
    assert_eq!(home.requests(), 5);
    assert!(start.elapsed() < Duration::from_secs(10));
    daemon.signal("-CONT");
    assert_eq!(home.requests(), 5);
}

/// Two builds of one version can keep the store in two ways, as trials do. While the daemon
/// of the older one runs nobody else may bring it up to date.
#[test]
fn the_daemon_of_an_older_build_is_named_and_what_to_do_about_it() {
    let home = Home::new();
    home.transcript("acme/s1.jsonl", &many(0..3));
    let daemon = Daemon::start(&home);
    let mut about = daemon.json("/");
    drop(daemon);
    assert_eq!(about["storeVersion"], SCHEMA);
    assert_eq!(home.requests(), 3);

    // Where a file of SQLite's has the number that its program gives it.
    let store = home.data().join("store.sqlite");
    let mut store = OpenOptions::new().write(true).open(store).unwrap();
    store.seek(SeekFrom::Start(60)).unwrap();
    store.write_all(&(SCHEMA - 1).to_be_bytes()).unwrap();
    drop(store);
    about["storeVersion"] = json!(SCHEMA - 1);
    pretend(&home, says(&about));

    let output = home.command("usage").output().unwrap();
    let said = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(2), "{said}");
    assert!(said.contains("is an older build of Pacer"), "{said}");
    assert!(said.contains("`pacer setup`"), "{said}");
    let doctor = home.command("doctor").output().unwrap();
    let said = String::from_utf8(doctor.stdout).unwrap();
    assert!(
        said.contains("It is another build of this version"),
        "{said}"
    );
}
