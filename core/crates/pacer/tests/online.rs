//! The real daemon with an invented login, and a proxy that is all the network it has. It
//! writes down where somebody wants to go and lets nobody through: what a server answers is
//! in the tests of the parts and in `core/install/test/online.sh`.

#![cfg(all(unix, feature = "online"))]
#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::{Duration, Instant};

use common::{Daemon, Home, OPUS, line};

/// Nobody's.
const MARKER: &str = "sk-ant-oat01-MARKER-never-to-be-seen";

/// Its address, and the first line of everybody who comes.
fn proxy() -> (String, Receiver<String>) {
    let door = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", door.local_addr().unwrap());
    let (tell, told) = channel();
    thread::spawn(move || {
        for guest in door.incoming() {
            let mut guest = guest.unwrap();
            let mut first = String::new();
            let mut lines = BufReader::new(guest.try_clone().unwrap());
            lines.read_line(&mut first).unwrap();
            let _ = guest.write_all(b"HTTP/1.1 502 Nobody passes\r\n\r\n");
            if tell.send(first.trim().to_owned()).is_err() {
                return;
            }
        }
    });
    (address, told)
}

fn sign_in(home: &Home, scopes: &str) {
    let login = format!(
        r#"{{"claudeAiOauth":{{"accessToken":"{MARKER}","refreshToken":"{MARKER}-too",
        "expiresAt":4102444800000,"scopes":[{scopes}],"subscriptionType":"max",
        "rateLimitTier":"default_claude_max_20x"}}}}"#
    );
    let file = home.path(".claude/.credentials.json");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, login).unwrap();
    fs::set_permissions(file, fs::Permissions::from_mode(0o600)).unwrap();
}

fn start(home: &Home, proxy: &str) -> Daemon {
    let mut command = home.command("daemon");
    command.env("ALL_PROXY", proxy);
    Daemon::started(command, home, "").0
}

fn files(folder: &Path) -> Vec<(String, Vec<u8>)> {
    let mut found = vec![];
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        let kind = fs::symlink_metadata(&path).unwrap().file_type();
        if kind.is_dir() {
            found.extend(files(&path));
        } else if kind.is_file() {
            found.push((path.display().to_string(), fs::read(&path).unwrap()));
        }
    }
    found
}

fn is_clean(bytes: &[u8]) -> bool {
    !bytes.windows(6).any(|part| part == b"MARKER")
}

const SOON: Duration = Duration::from_secs(20);

#[test]
fn a_login_goes_to_one_server_and_into_nothing_that_pacer_writes() {
    let home = Home::new();
    let work = line("2026-03-01T12:00:00.000", "1", OPUS, "/work/acme");
    home.transcript("acme/s1.jsonl", &[work]);
    sign_in(&home, r#""user:inference","user:profile""#);
    let (address, guests) = proxy();
    let mut daemon = start(&home, &address);
    let first = guests.recv_timeout(SOON).unwrap();
    assert_eq!(first, "CONNECT api.anthropic.com:443 HTTP/1.1");
    daemon.wait_until_up_to_date();

    // Both say what came of it, and neither where the question went.
    let unreached = "just now: no server was reached. If this computer needs a proxy";
    let mut said = String::new();
    for words in ["online", "doctor"] {
        let text_of = || {
            let text = String::from_utf8(home.run(words).stdout).unwrap();
            let text: Vec<_> = text.split_whitespace().collect();
            text.join(" ")
        };
        let deadline = Instant::now() + SOON;
        let mut text = text_of();
        while !text.contains(unreached) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(50));
            text = text_of();
        }
        assert!(text.contains(unreached), "{words}: {text}");
        assert!(!text.contains(&address), "{words}: {text}");
        said += &text;
    }

    // Once, however often somebody looks and how often it is started.
    for question in [
        "/",
        "/v1/snapshot",
        "/v1/accounts",
        "/v1/usage/daily",
        "/nothing",
    ] {
        said += &daemon.ask(&format!(
            "GET {question} HTTP/1.1\r\nHost: localhost\r\n\r\n"
        ));
    }
    for words in [
        "online",
        "accounts",
        "usage all --json",
        "json",
        "report",
        "--help",
    ] {
        let output = home.run(words);
        said += &String::from_utf8_lossy(&output.stdout);
        said += &String::from_utf8_lossy(&output.stderr);
    }
    let is_seen = said.contains("has a login that can ask for limits (Ultra)");
    assert!(is_seen, "{said}");
    assert!(is_clean(said.as_bytes()), "{said}");
    daemon.signal("-TERM");
    daemon.process.wait().unwrap();
    let log = daemon.log();
    assert!(is_clean(log.as_bytes()), "{log}");
    let mut next = start(&home, &address);
    next.wait_until_up_to_date();
    assert!(guests.recv_timeout(Duration::from_secs(7)).is_err());

    // As after a crash, with whatever is in the memory of the two files SQLite leaves.
    next.process.kill().unwrap();
    next.process.wait().unwrap();
    assert!(is_clean(next.log().as_bytes()));
    let written = files(&home.data());
    assert!(
        written
            .iter()
            .any(|(name, _)| name.ends_with("limits-asked.json"))
    );
    for (name, bytes) in written {
        assert!(is_clean(&bytes), "{name}");
        assert!(
            !bytes
                .windows(address.len())
                .any(|part| part == address.as_bytes()),
            "{name}"
        );
    }
}

#[test]
fn who_turned_it_off_or_may_not_ask_is_left_alone() {
    let (address, guests) = proxy();
    let off = Home::new();
    sign_in(&off, r#""user:inference","user:profile""#);
    assert!(off.text("online limits off").starts_with("Limits: off.\n"));
    let for_requests = Home::new();
    sign_in(&for_requests, r#""user:inference""#);
    let mut daemons = [start(&off, &address), start(&for_requests, &address)];
    assert!(guests.recv_timeout(Duration::from_secs(7)).is_err());

    // While it runs, and without a new start.
    off.text("online limits on");
    let first = guests.recv_timeout(SOON).unwrap();
    assert_eq!(first, "CONNECT api.anthropic.com:443 HTTP/1.1");
    let logs = daemons.each_mut().map(|daemon| {
        daemon.process.kill().unwrap();
        daemon.process.wait().unwrap();
        daemon.log()
    });
    assert_eq!(logs[0], "");
    assert!(logs[1].contains("good for requests only"), "{}", logs[1]);
}

#[test]
fn prices_that_come_while_the_daemon_runs_count() {
    let home = Home::new();
    let work = |id| line("2026-03-01T12:00:00.000", id, OPUS, "/work/acme");
    home.transcript("acme/s1.jsonl", &[work("1")]);
    let daemon = Daemon::start(&home);
    daemon.wait_until_up_to_date();
    let cost = || {
        home.json("usage all")["total"]["cost_usd"]
            .as_f64()
            .unwrap()
    };
    let before = cost();
    assert!(before > 0.0);

    // As the daemon does it, whose own question takes a minute to come.
    let list = include_str!("../../../../site/public/price-history.json");
    let mut list: serde_json::Value = serde_json::from_str(list).unwrap();
    for part in ["/records", "/catalog/records"] {
        for record in list.pointer_mut(part).unwrap().as_array_mut().unwrap() {
            for rate in record["perMTok"].as_object_mut().unwrap().values_mut() {
                *rate = (rate.as_f64().unwrap() * 2.0).into();
            }
        }
    }
    fs::write(home.data().join("prices.new"), list.to_string()).unwrap();
    fs::rename(
        home.data().join("prices.new"),
        home.data().join("prices.json"),
    )
    .unwrap();
    home.transcript("acme/s1.jsonl", &[work("2")]);
    common::wait_for("both requests at the new price", || {
        (cost() / before - 4.0).abs() < 1e-9
    });
}
