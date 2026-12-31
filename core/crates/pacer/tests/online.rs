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
    Daemon::started(command, home)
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

/// Where a token can be in what Pacer writes: the file of those it keeps, which only its owner
/// may read. Never the token that renews a login: Pacer never renews one.
fn is_kept_alone(name: &str, bytes: &[u8]) -> bool {
    if !name.ends_with("/tokens.json") {
        return is_clean(bytes);
    }
    let mode = fs::metadata(name).unwrap().permissions().mode() & 0o777;
    let renews = format!("{MARKER}-too");
    let renews = renews.as_bytes();
    mode == 0o600 && !bytes.windows(renews.len()).any(|part| part == renews)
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
    let trouble = &daemon.json("/v1/snapshot")["dataSource"]["trouble"];
    assert_eq!(trouble["why"], "no-network");
    assert!(trouble["nextTryAt"].is_string());
    let of_all = daemon.json("/v1/limits");
    assert_eq!(of_all["accounts"][0]["trouble"]["why"], "no-network");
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
    for file in ["limits-asked.json", "tokens.json"] {
        assert!(
            written.iter().any(|(name, _)| name.ends_with(file)),
            "{file}"
        );
    }
    for (name, bytes) in written {
        assert!(is_kept_alone(&name, &bytes), "{name}");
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

    let why = |daemon: &Daemon| {
        let answer = daemon.json("/v1/snapshot");
        answer["dataSource"]["trouble"]["why"].clone()
    };
    assert_eq!(why(&daemons[0]), "off");
    assert_eq!(why(&daemons[1]), "no-login");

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

/// Stands in for `security`: writes down how it was called, and has one item of Claude
/// Code's, with the login that [`sign_in`] puts into a file. With a file `is-slow` there it
/// does not give it, as when a dialog waits for somebody.
fn keychain(home: &Home) -> std::path::PathBuf {
    sign_in(home, r#""user:inference","user:profile""#);
    fs::rename(home.path(".claude/.credentials.json"), home.path("item")).unwrap();
    home.add("Library/Keychains/login.keychain-db", &[]);
    let program = home.path("security");
    let here = home.path("");
    let text = format!(
        r#"#!/bin/sh
cd '{}' || exit 1
echo "$*" >> keychain-asked
case "$*" in
  "find-generic-password -s Claude Code-credentials -a sam -w")
    [ -e is-slow ] && exec sleep 60
    cat item ;;
  "find-generic-password -s Claude Code-credentials -a sam")
    echo '    "mdat"<timedate>=0x00  "20260301120000Z\000"' ;;
  *) exit 44 ;;
esac
"#,
        here.display()
    );
    let script = home.path("script");
    fs::write(&script, text).unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
    common::put_program(&script, &program);
    program
}

/// What a command says that has this keychain.
fn says(home: &Home, program: &Path, words: &str) -> String {
    let mut command = home.command(words);
    command.env("PACER_TEST_KEYCHAIN", program);
    let output = command.output().unwrap();
    assert!(output.stderr.is_empty(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

/// What doctor does of it, out of all that it says.
fn doctor_says(report: &str) -> String {
    let checks: serde_json::Value = serde_json::from_str(report).unwrap();
    let mut checks = checks["checks"].as_array().unwrap().iter();
    let check = checks.find(|check| check["about"] == "keychain").unwrap();
    check["text"].as_str().unwrap().to_owned()
}

/// Each start of the program, and whether it was for what is in the item.
fn starts(home: &Home) -> Vec<bool> {
    let asked = fs::read_to_string(home.path("keychain-asked")).unwrap_or_default();
    asked.lines().map(|line| line.ends_with(" -w")).collect()
}

fn daemon_with(home: &Home, program: &Path, proxy: &str) -> Daemon {
    let mut command = home.command("daemon");
    command.env("ALL_PROXY", proxy);
    command.env("PACER_TEST_KEYCHAIN", program);
    Daemon::started(command, home)
}

#[test]
fn a_login_in_a_keychain_is_read_once_and_only_when_somebody_wants_that() {
    let home = Home::new();
    let program = keychain(&home);
    let text = |words: &str| says(&home, &program, words);
    let asked = || starts(&home);
    let (address, guests) = proxy();
    // On unless somebody turns it off.
    let off = text("online keychain off");
    assert!(
        off.contains("\nKeychain: off: the login that Claude Code"),
        "{off}"
    );
    let mut daemon = daemon_with(&home, &program, &address);
    assert!(guests.recv_timeout(Duration::from_secs(7)).is_err());
    assert!(text("online").contains("\nKeychain: off: "));
    assert!(asked().is_empty());

    let on = text("online keychain on");
    assert!(on.contains("\nKeychain: on: the login that Claude Code keeps there is read.\n"));
    assert!(on.contains("\nDesktop: off.\n"), "{on}");
    let first = guests.recv_timeout(SOON).unwrap();
    assert_eq!(first, "CONNECT api.anthropic.com:443 HTTP/1.1");
    // Its date, and then what is in it.
    assert_eq!(asked(), [false, true]);
    let has_one = "Claude Code's item in the keychain has a login that can ask for limits";
    common::wait_for("the last question", || {
        text("online").contains("just now: no server was reached")
    });
    let said = text("online");
    assert!(
        said.contains(&format!("\n  {has_one} (Ultra).\n")),
        "{said}"
    );
    let report = text("doctor --json");
    assert_eq!(doctor_says(&report), format!("On. {has_one}."));
    // More than one look of the daemon's, with nothing new in the keychain.
    thread::sleep(Duration::from_secs(6));
    assert_eq!(asked(), [false, true]);

    daemon.process.kill().unwrap();
    daemon.process.wait().unwrap();
    for text in [said, report, daemon.log()] {
        assert!(is_clean(text.as_bytes()), "{text}");
    }
    for (name, bytes) in files(&home.data()) {
        assert!(is_kept_alone(&name, &bytes), "{name}");
    }
}

#[test]
fn a_keychain_that_gives_no_answer_is_not_asked_all_the_time() {
    let home = Home::new();
    let program = keychain(&home);
    fs::write(home.path("is-slow"), "").unwrap();
    says(&home, &program, "online keychain on");
    let (address, guests) = proxy();
    let mut daemon = daemon_with(&home, &program, &address);
    let sentence = "Claude Code's item in the keychain took too long to read. Pacer tries again in \
                    some minutes.";
    common::wait_for("the end of it", || {
        says(&home, &program, "online").contains(&format!("\n  {sentence}\n"))
    });
    let report = says(&home, &program, "doctor --json");
    assert_eq!(doctor_says(&report), format!("On. {sentence}"));
    // More than one look, and Claude Code does something else with it.
    home.add("Library/Keychains/login.keychain-db", &["more".to_owned()]);
    assert!(guests.recv_timeout(Duration::from_secs(12)).is_err());
    assert_eq!(starts(&home), [false, true, false]);
    daemon.process.kill().unwrap();
    daemon.process.wait().unwrap();
    let log = daemon.log();
    assert_eq!(log.matches("took too long").count(), 1, "{log}");

    // The computer has time again.
    fs::remove_file(home.path("is-slow")).unwrap();
    let mut daemon = daemon_with(&home, &program, &address);
    let first = guests.recv_timeout(SOON).unwrap();
    assert_eq!(first, "CONNECT api.anthropic.com:443 HTTP/1.1");
    assert_eq!(starts(&home), [false, true, false, false, true]);
    daemon.process.kill().unwrap();
    daemon.process.wait().unwrap();
}

/// This is a home folder that was made up, on a computer whose keychain can have a login.
#[cfg(target_os = "macos")]
#[test]
fn the_keychain_of_whoever_runs_a_test_is_not_read() {
    let home = Home::new();
    let said = home.text("online keychain on");
    assert!(
        said.contains("\nKeychain: on, and not read: HOME is not the home folder"),
        "{said}"
    );
    let (address, guests) = proxy();
    let mut daemon = start(&home, &address);
    assert!(guests.recv_timeout(Duration::from_secs(7)).is_err());
    daemon.process.kill().unwrap();
    daemon.process.wait().unwrap();
    assert_eq!(daemon.log(), "");
    let kept = fs::read_to_string(home.data().join("limits-asked.json")).unwrap();
    assert!(!kept.contains("keychain"), "{kept}");
}

#[cfg(not(target_os = "macos"))]
#[test]
fn nothing_is_said_of_a_keychain_where_there_is_none() {
    let home = Home::new();
    for words in ["online", "online --help", "online limits on", "doctor"] {
        let output = home.run(words);
        let said = [output.stdout, output.stderr].concat();
        let said = String::from_utf8(said).unwrap().to_lowercase();
        assert!(!said.contains("keychain"), "{words}: {said}");
    }
    assert_eq!(home.run("online keychain on").status.code(), Some(1));
}

/// One that Pacer kept while limits were on, and still keeps: somebody must be able to see it
/// and take it away without turning them on, which could ask with it.
#[test]
fn a_kept_token_is_listed_and_taken_away_while_limits_are_off_and_nobody_is_asked() {
    let home = Home::new();
    assert!(home.text("online limits off").starts_with("Limits: off.\n"));
    let file = home.data().join("tokens.json");
    let kept = format!(r#"{{"tokens":[{{"token":"{MARKER}","source":"added","added":1}}]}}"#);
    fs::write(&file, kept).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    let (address, guests) = proxy();
    let mut daemon = start(&home, &address);
    let tokens = || daemon.json("/v1/tokens")["tokens"].clone();
    common::wait_for("the kept token", || {
        tokens().as_array().is_some_and(|it| it.len() == 1)
    });
    let token = &tokens()[0];
    assert_eq!(token["source"], "added");
    assert_eq!(token["isKept"], true);
    assert_eq!(token["isRemovable"], true);
    assert!(token["nextAskAt"].is_null(), "{token}");
    let fingerprint = token["fingerprint"].as_str().unwrap().to_owned();
    let said = home.text(&format!("tokens remove {fingerprint}"));
    assert!(said.contains("taken away"), "{said}");
    let left = fs::read_to_string(&file).unwrap();
    assert!(is_clean(left.as_bytes()), "{left}");
    assert_eq!(tokens(), serde_json::json!([]));
    assert!(guests.recv_timeout(Duration::from_secs(1)).is_err());
    daemon.process.kill().unwrap();
    daemon.process.wait().unwrap();
    let log = daemon.log();
    assert!(is_clean(log.as_bytes()), "{log}");
}
