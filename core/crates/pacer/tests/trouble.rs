//! What can be in the way: nothing to read, no right to write, others at the same
//! time, and an end in the middle.

mod common;

use std::fs;
use std::process::Stdio;
use std::thread;
use std::time::Duration;

use common::{Home, OPUS, answer, line, many};
use serde_json::Value;

/// Enough for several batches of one file, and few enough for a build for tests.
const HALF: u32 = 3_000;

#[test]
fn without_claude_code_it_says_so() {
    let home = Home::new();
    let text = home.text("usage");
    assert!(text.contains("Nothing was used then"), "{text}");
    assert!(text.contains("Nothing was read from Claude Code"), "{text}");
    let json = home.json("usage");
    assert_eq!(json["rows"], Value::Array(vec![]));
    assert_eq!(json["total"]["requests"], 0);
    assert_eq!(json["notes"][0]["code"], "nothing_to_read");
}

#[test]
fn transcripts_in_both_places_are_read() {
    let home = Home::new();
    let of = |id: &str| [line("2026-03-01T12:00:00.000", id, OPUS, "/work/acme")];
    home.transcript("acme/s1.jsonl", &of("1"));
    home.add(".config/claude/projects/acme/s2.jsonl", &of("2"));
    home.add(".config/claude/projects/acme/s1.jsonl", &of("1"));
    assert_eq!(home.requests(), 2);

    // And only the one that is named, when one is.
    let other = Home::new();
    home.add("other/projects/acme/s3.jsonl", &of("3"));
    let mut command = other.command("usage all --json");
    command.env("CLAUDE_CONFIG_DIR", home.path("other"));
    let json: Value = serde_json::from_str(&answer(&command.output().unwrap())).unwrap();
    assert_eq!(json["total"]["requests"], 1);
}

#[test]
fn several_at_once_all_know_everything() {
    let home = Home::new();
    home.transcript("acme/s1.jsonl", &many(0..HALF));
    home.transcript("acme/s2.jsonl", &many(HALF / 2..2 * HALF));
    thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| assert_eq!(home.requests(), u64::from(2 * HALF)));
        }
    });
    let sum = |by: &str| home.json(&format!("usage all --by {by}"))["total"].clone();
    assert_eq!(sum("day"), sum("model"));
}

/// A script that starts several before there is a store. One of them makes it, and
/// the others may come upon it at any moment of that. It is a matter of luck, about
/// one start in a hundred when it was wrong, hence so many.
#[test]
fn many_first_ones_at_once_agree_on_one_store() {
    for _ in 0..40 {
        let home = Home::new();
        let start = |_| {
            let mut command = home.command("usage all --json");
            command.stdout(Stdio::piped()).stderr(Stdio::piped());
            command.spawn().unwrap()
        };
        let started: Vec<_> = (0..8).map(start).collect();
        for child in started {
            answer(&child.wait_with_output().unwrap());
        }
    }
}

#[test]
#[allow(clippy::disallowed_methods)] // the other process has no clock to turn
fn one_that_was_killed_is_made_up_for_by_the_next() {
    let home = Home::new();
    home.transcript("acme/s1.jsonl", &many(0..HALF));
    home.transcript("acme/s2.jsonl", &many(HALF..2 * HALF));
    // Wherever it happens to be then. The last ones have something to go on from.
    for wait in [0, 5, 10, 20, 40, 80, 160, 320] {
        let mut child = home.command("usage all --json");
        let mut child = child.stdout(Stdio::null()).spawn().unwrap();
        thread::sleep(Duration::from_millis(wait));
        child.kill().unwrap();
        child.wait().unwrap();
    }
    let json = home.json("usage all");
    let requests = u64::from(2 * HALF);
    assert_eq!(json["total"]["requests"], requests);
    assert_eq!(json["total"]["output_tokens"], requests * 20);
    let cost = json["total"]["cost_usd"].as_f64().unwrap();
    assert!((cost - requests as f64 * 0.003675).abs() < 1e-6, "{cost}");
    assert_eq!(json["notes"], Value::Array(vec![]));
}

#[cfg(unix)]
#[test]
fn a_folder_it_may_not_write_to_is_still_read() {
    let home = Home::new();
    let of = |id: &str| [line("2026-03-01T12:00:00.000", id, OPUS, "/work/acme")];
    home.transcript("acme/s1.jsonl", &of("1"));
    assert_eq!(home.requests(), 1);
    home.transcript("acme/s1.jsonl", &of("2"));
    common::writable(&home.data(), false);
    if fs::write(home.data().join("probe"), "").is_ok() {
        return; // root may write anywhere
    }
    let json = home.json("usage all");
    assert_eq!(json["total"]["requests"], 1);
    assert_eq!(json["up_to_date"], false);
    assert_eq!(json["notes"][0]["code"], "not_stored");
    let text = home.text("usage all");
    assert!(text.contains("could not be stored"), "{text}");
    common::writable(&home.data(), true);
    assert_eq!(home.requests(), 2);

    // Nothing there yet, and no way to change that.
    let other = Home::new();
    fs::create_dir(other.data()).unwrap();
    common::writable(&other.data(), false);
    let output = other.run("usage");
    assert_eq!(output.status.code(), Some(2));
    let said = String::from_utf8_lossy(&output.stderr).into_owned();
    assert_eq!(said.lines().count(), 1, "{said}");
}

#[cfg(unix)]
#[test]
fn a_transcript_it_may_not_open_is_said() {
    use std::os::unix::fs::PermissionsExt;

    let home = Home::new();
    for file in ["acme/s1.jsonl", "acme/s2.jsonl"] {
        let line = line("2026-03-01T12:00:00.000", file, OPUS, "/work/acme");
        home.transcript(file, &[line]);
    }
    let closed = home.path(".claude/projects/acme/s2.jsonl");
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read(&closed).is_ok() {
        return; // root may read anything
    }
    let json = home.json("usage all");
    assert_eq!(json["total"]["requests"], 1);
    assert_eq!(json["notes"][0]["code"], "not_opened");
    assert_eq!(json["up_to_date"], false);
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o600)).unwrap();
    let json = home.json("usage all");
    assert_eq!(json["total"]["requests"], 2);
    assert_eq!(json["notes"], Value::Array(vec![]));
}

#[test]
fn a_store_that_is_none_is_left_alone() {
    let home = Home::new();
    fs::create_dir(home.data()).unwrap();
    let store = home.data().join("store.sqlite");
    fs::write(&store, "This is a letter, not a database.".repeat(100)).unwrap();
    let before = fs::read(&store).unwrap();
    let output = home.run("usage");
    assert_eq!(output.status.code(), Some(2));
    let said = String::from_utf8_lossy(&output.stderr).into_owned();
    assert_eq!(said.lines().count(), 1, "{said}");
    assert_eq!(fs::read(&store).unwrap(), before);
}

#[test]
fn a_damaged_store_comes_with_what_to_do_and_that_helps() {
    let home = Home::new();
    home.transcript("acme/s1.jsonl", &many(0..500));
    assert_eq!(home.requests(), 500);
    let store = home.data().join("store.sqlite");
    let whole = fs::read(&store).unwrap();
    fs::write(&store, &whole[..whole.len() / 2]).unwrap();

    let advice = "Move store.sqlite out of";
    for command in ["usage all", "doctor"] {
        let output = home.run(command);
        assert_eq!(output.status.code(), Some(2), "{command}");
        let said = [output.stdout, output.stderr].concat();
        let said = String::from_utf8_lossy(&said).replace(['\n', ' '], "");
        assert!(said.contains(&advice.replace(' ', "")), "{command}: {said}");
    }
    fs::rename(&store, home.path("damaged")).unwrap();
    assert_eq!(home.requests(), 500);
}

#[test]
fn a_broken_saved_price_list_is_said_and_not_used() {
    let home = Home::new();
    let one = [line("2026-03-01T12:00:00.000", "1", OPUS, "/work/acme")];
    home.transcript("acme/s1.jsonl", &one);
    fs::create_dir(home.data()).unwrap();
    fs::write(home.data().join("prices.json"), "{").unwrap();
    let json = home.json("usage all");
    assert_eq!(json["total"]["cost_usd"], 0.003675);
    assert_eq!(json["notes"][0]["code"], "prices");
    assert_eq!(json["up_to_date"], true);
}

#[test]
fn what_a_newer_claude_code_says_is_not_passed_over_in_silence() {
    let home = Home::new();
    let known = line("2026-03-01T12:00:00.000", "1", OPUS, "/work/acme");
    let new = known.replace(r#""usage":{"#, r#""usage":{"audio_input_tokens":777,"#);
    home.transcript("acme/s1.jsonl", &[new]);
    // Said again by a command that reads nothing new.
    for _ in 0..2 {
        let json = home.json("usage all");
        assert_eq!(json["total"]["input_tokens"], 10);
        assert_eq!(json["notes"][0]["code"], "uncounted");
        let text = json["notes"][0]["text"].as_str().unwrap();
        assert!(text.contains("usage.audio_input_tokens"), "{text}");
        assert_eq!(json["up_to_date"], true);
        assert_eq!(json["all_understood"], false);
    }

    // A field in another form: the request is there, and what it says is unknown.
    let odd = known.replace(r#""output_tokens":20"#, r#""output_tokens":{"text":20}"#);
    home.transcript("acme/s1.jsonl", &[odd.replace("-1\"", "-2\"")]);
    let json = home.json("usage all");
    assert_eq!(json["total"]["requests"], 2);
    assert_eq!(json["total"]["output_tokens"], 20);
    let text = json["notes"][0]["text"].as_str().unwrap();
    assert!(text.contains("usage.output_tokens"), "{text}");
}
