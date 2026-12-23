//! `/v1/limits/forecast` of `pacer daemon`: worked out where nobody waits, and told when it is
//! there.

#![cfg(unix)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods
)]

mod common;

use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use common::limits::{HOUR, MINUTE, World};
use common::{Daemon, wait_for};
use serde_json::{Value, json};

/// As long as anything is waited for: a forecast that is never told of fails the test.
const WAIT: Duration = Duration::from_secs(30);

/// What a stream of `/v1/changes` tells, one event after the other.
struct Events(BufReader<UnixStream>);

impl Events {
    fn of(daemon: &Daemon, path: &str) -> Self {
        let mut stream = UnixStream::connect(&daemon.socket).unwrap();
        let request = format!("GET {path} HTTP/1.1\r\n\r\n");
        stream.write_all(request.as_bytes()).unwrap();
        let mut events = Self(BufReader::new(stream));
        events.0.get_ref().set_read_timeout(Some(WAIT)).unwrap();
        let mut head = vec![];
        while let Some(line) = events.line().filter(|line| !line.is_empty()) {
            head.push(line);
        }
        assert!(head.contains(&"Content-Type: text/event-stream".to_owned()));
        events
    }

    /// None where nothing came in time.
    fn line(&mut self) -> Option<String> {
        let mut line = String::new();
        match self.0.read_line(&mut line) {
            Ok(0) => panic!("the stream ended"),
            Ok(_) => Some(line.trim_end_matches(['\r', '\n']).to_owned()),
            Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                None
            }
            Err(error) => panic!("{error}"),
        }
    }

    fn next(&mut self) -> Value {
        self.within(WAIT).expect("an event")
    }

    /// The next event, if one begins in that time.
    fn within(&mut self, wait: Duration) -> Option<Value> {
        self.0.get_ref().set_read_timeout(Some(wait)).unwrap();
        let first = self.line();
        self.0.get_ref().set_read_timeout(Some(WAIT)).unwrap();
        let mut event = vec![first?];
        while let Some(line) = self.line().filter(|line| !line.is_empty()) {
            event.push(line);
        }
        assert_eq!(event[0], "event: changes");
        let data = event[1..].iter();
        let data = data.map(|line| line.strip_prefix("data: ").unwrap());
        Some(serde_json::from_str(&data.collect::<String>()).unwrap())
    }
}

fn topics(event: &Value) -> &Vec<Value> {
    event["topics"].as_array().unwrap()
}

#[test]
fn the_daemon_forecasts_where_nobody_waits_and_says_when_it_has() {
    const LENGTH: i64 = 5 * HOUR;
    // The daemon goes by the clock of this computer.
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let first = i64::try_from(now.as_millis()).unwrap() - 3 * LENGTH - LENGTH / 2;
    let mut world = World::at(first);
    let at = |world: &mut World, then: i64| world.pass(then - world.now);
    // Three windows that are over, and one that is half over.
    for nth in 0..3 {
        let (start, resets) = (first + nth * LENGTH, first + (nth + 1) * LENGTH);
        for (since, percent) in [(HOUR, 20), (3 * HOUR, 50), (4 * HOUR + 30 * MINUTE, 70)] {
            at(&mut world, start + since);
            world.answer("s1", "acme", percent + nth * 5, resets, &json!({}));
        }
    }
    let open = first + 4 * LENGTH;
    at(&mut world, open - LENGTH + 2 * HOUR);
    world.answer("s1", "acme", 40, open, &json!({}));
    let daemon = Daemon::start(&world.home);
    let is_read = || {
        let all = daemon.json("/v1/limits");
        let windows = all["accounts"][0]["limits"].as_object().unwrap();
        windows.values().any(|it| it["usedPercent"] == 40.0)
    };
    wait_for("the readings", is_read);
    let revision = daemon.json("/v1/limits")["revision"].as_u64().unwrap();
    let mut events = Events::of(&daemon, &format!("/v1/changes?since={revision}"));
    events.next();
    // Nothing is worked out, and nothing told of, before somebody asks.
    while let Some(event) = events.within(Duration::from_secs(1)) {
        assert!(!topics(&event).contains(&json!("limits")), "{event}");
    }

    let start = Instant::now();
    let asked = daemon.json("/v1/limits/forecast");
    let took = start.elapsed();
    let rows = asked["forecasts"].as_array().unwrap().clone();
    assert_eq!(rows.len(), 2, "{asked}");
    assert!(rows.iter().all(|it| it["why"] == "building"), "{asked}");
    assert!(took < Duration::from_secs(2), "{took:?}");
    // Each limit is worked out on its own, and each is told of once it is.
    let building = |answer: &Value| {
        let rows = answer["forecasts"].as_array().unwrap();
        rows.iter().any(|it| it["why"] == "building")
    };
    let answer = loop {
        let event = events.next();
        if !topics(&event).contains(&json!("limits")) {
            continue;
        }
        let answer = daemon.json("/v1/limits/forecast");
        if !building(&answer) {
            break answer;
        }
    };
    let rows = answer["forecasts"].as_array().unwrap();
    let hours = rows.iter().find(|it| it["usedPercent"] == 40.0).unwrap();
    assert_eq!(hours["account"], "acme", "{answer}");
    assert!(
        hours["atResetPercent"].as_f64().unwrap() >= 40.0,
        "{answer}"
    );
    assert!(
        hours["rule"].is_string() && hours.get("why").is_none(),
        "{answer}"
    );
    // Of the week no window is over yet.
    let week = rows.iter().find(|it| it["usedPercent"] == 20.0).unwrap();
    assert_eq!(week["why"], "firstWindow", "{answer}");
    let acme = daemon.json("/v1/limits/forecast?account=acme");
    assert_eq!(&acme["forecasts"], &answer["forecasts"]);
}
