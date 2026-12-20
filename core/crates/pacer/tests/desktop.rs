//! Claude Desktop's sessions, by the real program: where Desktop keeps them on a Mac, the one
//! system where that is known, and where somebody says.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;

use common::{Daemon, Home, OPUS, line, wait_for};
use serde_json::Value;

const PERSON: &str = "44444444-4444-4444-8444-444444444444";
const ACME: &str = "22222222-2222-4222-8222-222222222222";

/// A transcript of an agent of the Desktop that keeps what is its in `app`.
fn agents(app: &str, session: &str) -> String {
    let folder = format!("{app}/local-agent-mode-sessions/{PERSON}/{ACME}");
    format!("{folder}/{session}/.claude/projects/-sessions-quiet-otter/a1.jsonl")
}

fn doctor(home: &Home) -> Vec<String> {
    let said = home.run("doctor --json");
    let said: Value = serde_json::from_slice(&said.stdout).unwrap();
    let checks = said["checks"].as_array().unwrap().iter();
    let texts = checks.map(|check| check["text"].as_str().unwrap().to_owned());
    let is_of_it = |text: &String| text.contains("Desktop") || text.contains("`desktop.folders`");
    texts.filter(is_of_it).collect()
}

fn at(minute: u32) -> String {
    format!("2026-03-02T10:{minute:02}:00.000")
}

fn of_agent(minute: u32, id: &str) -> String {
    line(&at(minute), id, OPUS, "/sessions/quiet-otter")
}

#[cfg(target_os = "macos")]
#[test]
fn its_agents_are_counted_for_their_account_and_under_one_name() {
    const APP: &str = "Library/Application Support/Claude";
    let agents = |session: &str| agents(APP, session);
    let home = Home::new();
    home.transcript("acme/s1.jsonl", &[line(&at(0), "one", OPUS, "/work/acme")]);
    assert_eq!((home.requests(), doctor(&home)), (1, vec![]));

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

/// One that was started with a folder of its own, on any system.
#[test]
fn a_desktop_is_read_where_somebody_says_that_it_is() {
    let home = Home::new();
    home.transcript("acme/s1.jsonl", &[line(&at(0), "one", OPUS, "/work/acme")]);
    home.add(&agents("Acme/Desk", "local_1"), &[of_agent(1, "two")]);
    assert_eq!((home.requests(), doctor(&home)), (1, vec![]));

    let mut daemon = Daemon::start(&home);
    daemon.wait_until_up_to_date();
    let (there, gone) = (home.path("Acme/Desk"), home.path("Acme/Gone"));
    let named = serde_json::json!({"folders": [there, gone]}).to_string();
    let set = |value: &str| {
        let set = home
            .command("config set desktop.folders")
            .arg(value)
            .output();
        assert!(set.unwrap().status.success(), "{value}");
    };
    // Without a restart, and then also what is new in it.
    set(&named);
    wait_for("the sessions there", || home.requests() == 2);
    home.add(&agents("Acme/Desk", "local_2"), &[of_agent(2, "three")]);
    wait_for("the new session", || home.requests() == 3);
    let said = doctor(&home);
    let expected = [
        "Claude Desktop is here too. Its sessions are counted, 2 of them its agents', for the \
         account that it was signed in to.",
        "`desktop.folders` names ~/Acme/Desk, which is read too.",
        "`desktop.folders` names ~/Acme/Gone, which is not there now. It is read once it is.",
    ];
    assert_eq!(said, expected);
    // The disk is connected again: the next look at everything finds it.
    home.add(&agents("Acme/Gone", "local_3"), &[of_agent(3, "four")]);
    set(&named);
    wait_for("the one that was gone", || home.requests() == 4);

    // What was read stays.
    set(r#"{"folders":[]}"#);
    daemon.wait_until_up_to_date();
    home.add(&agents("Acme/Desk", "local_2"), &[of_agent(4, "five")]);
    daemon.signal("-TERM");
    daemon.process.wait().unwrap();
    assert_eq!(home.requests(), 4);
    // And a command does as the daemon did.
    set(&named);
    assert_eq!(home.requests(), 5);
}
