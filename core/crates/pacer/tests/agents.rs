//! The commands that are for agents and need no limits: what a session may see, what is wrong
//! with Pacer, and who else is at work.

#![cfg(unix)]
// These start the program and wait, and a helper that fails is a failed test.
#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;

use std::fs;
use std::process::Output;

use common::{Home, OPUS, line};
use serde_json::Value;

const SESSION: &str = "0a1b2c3d-4e5f-4061-8293-a4b5c6d7e8f9";

/// In a session, with these variables.
fn run(home: &Home, words: &str, variables: &[(&str, &str)]) -> Output {
    let mut command = home.command(words);
    command.env("CLAUDE_CODE_SESSION_ID", SESSION);
    command.envs(variables.iter().copied());
    command.output().unwrap()
}

fn out(done: &Output) -> String {
    String::from_utf8(done.stdout.clone()).unwrap()
}

fn err(done: &Output) -> String {
    String::from_utf8(done.stderr.clone()).unwrap()
}

#[test]
fn a_session_has_a_mode_of_its_own_until_it_is_cleared() {
    let home = Home::new();
    let first = |words: &str, variables: &[(&str, &str)]| {
        let done = run(&home, words, variables);
        assert_eq!(done.status.code(), Some(0), "{words}: {}", err(&done));
        out(&done).lines().next().unwrap().to_owned()
    };
    let usual = "pacing: gate-only (the default inside a Claude Code session)";
    assert_eq!(first("mode", &[]), usual);
    let set = "pacing: informed (set for this session with `pacer mode`)";
    assert_eq!(first("mode informed", &[]), set);
    assert_eq!(first("mode", &[]), set);
    let file = home.path(".claude/pace/mode-session-0a1b2c3d.json");
    let kept: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    assert_eq!(kept["mode"], "informed");
    // What the user set for all of them goes before it, and is said to.
    let theirs = run(&home, "mode informed", &[("PACER_PACING", "gate")]);
    let theirs = out(&theirs);
    assert!(
        theirs.starts_with("pacing: gate-only (PACER_PACING"),
        "{theirs}"
    );
    assert!(theirs.contains("has no effect while it is set"), "{theirs}");
    assert_eq!(first("mode clear", &[]), usual);
    assert_eq!(first("mode clear", &[]), usual);
    assert!(!file.exists());
}

#[test]
fn a_mode_that_makes_no_sense_changes_nothing() {
    let home = Home::new();
    for (words, why) in [
        ("mode all", "is not a pacing mode"),
        ("mode gate informed", "takes one word"),
    ] {
        let done = run(&home, words, &[]);
        assert_eq!(done.status.code(), Some(1), "{words}");
        assert!(err(&done).contains(why), "{words}: {}", err(&done));
        assert!(out(&done).is_empty());
    }
    // In a terminal there is no session to set it for, but one to ask about.
    let done = home.run("mode informed");
    assert_eq!(done.status.code(), Some(1));
    assert!(
        err(&done).contains("PACER_PACING=gate or informed"),
        "{}",
        err(&done)
    );
    let usual = "pacing: informed (the default outside a Claude Code session)";
    assert!(home.text("mode").starts_with(usual));
    assert!(!home.path(".claude/pace").exists());
}

#[test]
fn feedback_is_a_line_with_what_the_session_was_told_last() {
    let home = Home::new();
    let pace = home.path(".claude/pace");
    fs::create_dir_all(&pace).unwrap();
    let verdict = "{\n  \"status\": \"go\",\n  \"model\": \"opus\",\n  \"cap\": \"safe\",\n  \
                   \"margin\": 0,\n  \"note\": \"5h 12%\"\n}\n";
    fs::write(pace.join("state-session-0a1b2c3d.json"), verdict).unwrap();
    let done = run(&home, "feedback gate --cap 85 said GO", &[]);
    assert_eq!(done.status.code(), Some(0), "{}", err(&done));
    let inbox = pace.join("feedback.jsonl");
    let said = out(&done);
    let start = format!("pace: feedback saved to {}", inbox.display());
    assert!(said.starts_with(&start), "{said}");
    // A build for tests has no address.
    assert!(said.contains("nothing was sent anywhere"), "{said}");
    let verdict = "Last%20verdict%3A%20go%20%E2%80%94%205h%2012%25%20%28model%20opus";
    assert_eq!(said.contains(verdict), HAS_REPORTS, "{said}");
    assert_eq!(run(&home, "feedback -- --help", &[]).status.code(), Some(0));
    let lines = fs::read_to_string(&inbox).unwrap();
    let lines: Vec<Value> = lines
        .lines()
        .map(|it| serde_json::from_str(it).unwrap())
        .collect();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0]["text"], "gate --cap 85 said GO");
    assert_eq!(lines[0]["sessionId"], SESSION);
    assert_eq!(lines[0]["lastVerdict"]["model"], "opus");
    assert!(lines[0]["ts"].as_str().unwrap().ends_with('Z'));
    assert_eq!(lines[1]["text"], "--help");
}

/// A build without the code that sends anything has none that cleans a text either.
const HAS_REPORTS: bool = cfg!(feature = "online");

/// Third review, finding 6. Anybody can read an issue once it is filed.
#[test]
fn the_link_to_an_issue_names_nobody() {
    let home = Home::new();
    let pace = home.path(".claude/pace");
    fs::create_dir_all(&pace).unwrap();
    let verdict = "{\n  \"status\": \"paused\",\n  \"model\": \"opus\",\n  \
                   \"note\": \"5h of bob@acme.example at 97%\"\n}\n";
    fs::write(pace.join("state-session-0a1b2c3d.json"), verdict).unwrap();
    let mine = home.path("code/acme").display().to_string();
    let key = format!("sk-ant-oat01-{}", "Ab1_".repeat(20));
    let text = format!("in {mine} and /Users/alice/code/globex alice@acme.example {key} said GO");
    for more in ["", "--local "] {
        let done = run(&home, &format!("feedback {more}{text}"), &[]);
        let said = out(&done);
        let (_, link) = said.split_once("\nhttps://").expect("a link");
        for secret in ["alice", "acme.example", "bob", "Ab1_", "oat01"] {
            assert!(!link.contains(secret), "{secret}: {link}");
        }
        assert!(!link.contains(&mine.replace('/', "%2F")), "{link}");
        for words in ["in%20~%2Fcode%2Facme%20and", "said%20GO"] {
            assert_eq!(link.contains(words), HAS_REPORTS, "{link}");
        }
    }
    // Here all of it stays as it was said.
    let kept = fs::read_to_string(pace.join("feedback.jsonl")).unwrap();
    assert_eq!(kept.matches(&key).count(), 2);
}

#[test]
fn feedback_that_says_nothing_is_not_kept() {
    let home = Home::new();
    for (words, code) in [
        ("feedback", 1),
        ("feedback --lcoal x", 1),
        ("feedback --help", 0),
    ] {
        let done = run(&home, words, &[]);
        assert_eq!(done.status.code(), Some(code), "{words}");
    }
    assert!(!home.path(".claude").exists());
}

#[test]
fn sessions_are_told_with_the_branch_that_is_there_now() {
    let home = Home::new();
    assert_eq!(home.text("sessions"), "No sessions in the last hour.\n");
    let folder = home.path("work/acme");
    fs::create_dir_all(&folder).unwrap();
    home.git(&folder, "init -q -b fix/limits");
    let now = std::time::SystemTime::now();
    let now = now.duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let day = pacer_domain::Day(i64::try_from(now / 86_400).unwrap());
    let (hour, minute, second) = (now / 3600 % 24, now / 60 % 60, now % 60);
    let now = format!("{day}T{hour:02}:{minute:02}:{second:02}.000");
    let cwd = folder.to_str().unwrap();
    home.transcript("acme/s1.jsonl", &[line(&now, "1", OPUS, cwd)]);
    let said = home.text("sessions");
    let words: Vec<_> = said.split_whitespace().collect();
    assert_eq!(words[0], "active", "{said}");
    assert!(said.contains("acme (fix/limits)"), "{said}");
    assert!(words.contains(&cwd), "{said}");
    assert_eq!(
        home.text("sessions --account nobody"),
        "No sessions in the last hour.\n"
    );
}

#[test]
fn pacer_alone_is_the_help_until_there_is_something_to_report() {
    let home = Home::new();
    assert_eq!(home.text(""), home.text("--help"));
    assert!(!home.data().exists());
    home.transcript(
        "acme/s1.jsonl",
        &[line("2026-12-18T12:00:00.000", "1", OPUS, "/w/acme")],
    );
    home.text("usage all");
    let (alone, report) = (home.run(""), home.run("report"));
    assert_eq!(alone.status.code(), report.status.code());
    assert_eq!(alone.stdout, report.stdout);
    assert!(out(&alone).starts_with("pace: "), "{}", out(&alone));
}
