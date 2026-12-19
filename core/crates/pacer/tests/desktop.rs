//! Claude Desktop's sessions, by the real program on a Mac: the one system where it is known
//! where Desktop keeps them.

#![cfg(target_os = "macos")]
#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;

use common::{Daemon, Home, OPUS, line, wait_for};
use serde_json::Value;

const APP: &str = "Library/Application Support/Claude";
const PERSON: &str = "44444444-4444-4444-8444-444444444444";
const ACME: &str = "22222222-2222-4222-8222-222222222222";

fn agents(session: &str) -> String {
    let folder = format!("{APP}/local-agent-mode-sessions/{PERSON}/{ACME}");
    format!("{folder}/{session}/.claude/projects/-sessions-quiet-otter/a1.jsonl")
}

fn doctor(home: &Home) -> Vec<String> {
    let said = home.run("doctor --json");
    let said: Value = serde_json::from_slice(&said.stdout).unwrap();
    let checks = said["checks"].as_array().unwrap().iter();
    let texts = checks.map(|check| check["text"].as_str().unwrap().to_owned());
    texts.filter(|text| text.contains("Desktop")).collect()
}

#[test]
fn its_agents_are_counted_for_their_account_and_under_one_name() {
    let home = Home::new();
    let at = |minute: u32| format!("2026-03-02T10:{minute:02}:00.000");
    home.transcript("acme/s1.jsonl", &[line(&at(0), "one", OPUS, "/work/acme")]);
    assert_eq!((home.requests(), doctor(&home)), (1, vec![]));

    let of_agent = |minute, id| line(&at(minute), id, OPUS, "/sessions/quiet-otter");
    home.add(&agents("local_1"), &[of_agent(1, "two")]);
    assert_eq!(home.requests(), 2);
    let projects = home.json("usage all --by project").to_string();
    assert!(
        projects.contains(r#""Claude Desktop (agent)""#),
        "{projects}"
    );
    let accounts = home.json("usage all --by account").to_string();
    assert!(accounts.contains(ACME), "{accounts}");
    let expected = "Claude Desktop is here too. Its sessions are counted, one of them an agent's, \
                    for the account that it was signed in to.";
    assert_eq!(doctor(&home), [expected]);

    // A daemon hears of what is new in a session that it knew, and in a new one.
    let mut daemon = Daemon::start(&home);
    daemon.wait_until_up_to_date();
    home.add(&agents("local_1"), &[of_agent(2, "three")]);
    wait_for("the new answer", || home.requests() == 3);
    home.add(&agents("local_2"), &[of_agent(3, "four")]);
    wait_for("the new session", || home.requests() == 4);
    daemon.signal("-TERM");
    daemon.process.wait().unwrap();
}
