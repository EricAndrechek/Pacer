//! Claude Desktop's sessions: which are counted, whose they are and under which project, as
//! the Mac app has it (`DesktopVectorTests.swift` reads the same file), and what comes late.

// These tests are of files, and a helper that fails is a failed test.
#![allow(clippy::panic, clippy::unwrap_used)]

mod common;

use std::collections::BTreeMap;
use std::path::PathBuf;

use common::{Machine, answer};
use pacer_domain::{
    AccountId, AccountLink, AccountLinks, Evidence, Extras, Fact, Request, UtcMs, WriterId,
    projects_of,
};
use pacer_ports::{Batch, UsageSource, Wake};
use pacer_source_claude::provider;
use serde_json::Value;

const HOME: &str = include_str!("../../../testdata/desktop/home.json");

const ACME: &str = "22222222-2222-4222-8222-222222222222";
const GLOBEX: &str = "33333333-3333-4333-8333-333333333333";
const PERSON: &str = "44444444-4444-4444-8444-444444444444";
const APP: &str = "Library/Application Support/Claude";

fn account(id: &str) -> AccountId {
    AccountId::in_realm("anthropic", id)
}

/// Somebody is logged in to Claude Code since ever.
fn login(machine: &Machine, id: &str) {
    let login = AccountLink {
        provider: provider(),
        writer: WriterId::new("w1"),
        at: UtcMs(0),
        account: Some(account(id)),
        session: None,
        login: None,
        evidence: Evidence::LoginFile,
        plan: None,
        name: None,
        extras: Extras::default(),
    };
    machine.keep(Batch {
        facts: vec![login.into()],
        ..Batch::default()
    });
}

fn links(machine: &Machine) -> Vec<AccountLink> {
    let facts = machine.facts().into_iter();
    let links = facts.filter_map(|(_, fact)| match fact {
        Fact::Account(link) if link.session.is_some() => Some(link),
        _ => None,
    });
    links.collect()
}

/// Whose each request is, as a store counts it.
fn owners(machine: &Machine) -> Vec<(Request, Option<AccountId>)> {
    let facts = machine.facts().into_iter();
    let links = AccountLinks::new(facts.filter_map(|(_, fact)| match fact {
        Fact::Account(link) => Some(link),
        _ => None,
    }));
    let requests = machine.requests().into_iter();
    let owners = requests.map(|it| (links.account_of(&it).cloned(), it));
    owners
        .map(|(account, request)| (request, account))
        .collect()
}

/// The same by the name of the request.
fn whose(machine: &Machine) -> BTreeMap<String, Option<AccountId>> {
    let owners = owners(machine).into_iter();
    let named = owners.map(|(it, account)| (it.id.request().unwrap().to_owned(), account));
    named.collect()
}

/// Session, account, project and output, as the rows of the Mac app are told there.
fn rows(machine: &Machine) -> Vec<[String; 4]> {
    let rows = owners(machine).into_iter().map(|(request, account)| {
        let projects = projects_of(&request.writer, request.folder.as_ref().unwrap(), &[]);
        let [(_, project)] = &projects[..] else {
            panic!("{projects:?}");
        };
        let account = account.map_or("null".into(), |it| {
            it.as_str().strip_prefix("anthropic/").unwrap().to_owned()
        });
        [
            request.session.unwrap().to_string(),
            account,
            project.on_machine().unwrap().1.to_owned(),
            request.tokens.output.unwrap().to_string(),
        ]
    });
    let mut rows: Vec<_> = rows.collect();
    rows.sort();
    rows
}

struct Given {
    login: String,
    files: Vec<(String, String)>,
    rows: Vec<[String; 4]>,
}

fn given() -> Given {
    let home: Value = serde_json::from_str(HOME).unwrap();
    let text = |of: &Value| of.as_str().map_or_else(|| of.to_string(), str::to_owned);
    let files = home["files"].as_array().unwrap().iter().map(|file| {
        let lines = file["lines"].as_array().unwrap().iter();
        let lines = lines.map(|line| line.to_string() + "\n");
        (text(&file["path"]), lines.collect())
    });
    let rows = home["rows"].as_array().unwrap().iter();
    let rows = rows.map(|row| ["session", "account", "project", "output"].map(|it| text(&row[it])));
    let mut rows: Vec<_> = rows.collect();
    rows.sort();
    Given {
        login: text(&home["login"]),
        files: files.collect(),
        rows,
    }
}

#[test]
fn the_same_rows_as_the_mac_app() {
    let given = given();
    assert_eq!(given.rows.len(), 13);
    let machine = Machine::new();
    login(&machine, &given.login);
    for (path, text) in &given.files {
        machine.write(machine.home.join(path).to_str().unwrap(), text);
    }
    machine.catch_up(None);
    assert_eq!(rows(&machine), given.rows);
    let (_, batches) = machine.catch_up(None);
    assert!(batches.is_empty(), "nothing changed, so nothing is stored");

    // Each as it comes, as the daemon sees it, and now and then a look at everything.
    let machine = Machine::new();
    login(&machine, &given.login);
    for (path, text) in &given.files {
        let path = machine.home.join(path);
        let path = path.to_str().unwrap();
        machine.write(path, text);
        machine.catch_up(Some(&[path]));
    }
    machine.catch_up(None);
    assert_eq!(rows(&machine), given.rows);
}

#[test]
fn what_is_watched_is_where_sessions_of_agents_come_to_be() {
    let machine = Machine::new();
    assert!(matches!(machine.source.wake(), Wake::Every(_)));
    let agents = machine.home.join(APP).join("local-agent-mode-sessions");
    let session = agents.join(format!("{PERSON}/{ACME}/local_1"));
    let transcript = session.join(".claude/projects/-sessions-x/a1.jsonl");
    let line = answer("r1", "10:00:00.000", 1, true);
    machine.write(transcript.to_str().unwrap(), &line);
    let watched = |expected: &[PathBuf]| {
        let Wake::Changes(folders) = machine.source.wake() else {
            panic!("there is something to watch");
        };
        assert_eq!(folders, expected);
    };
    watched(std::slice::from_ref(&agents));
    // With no Claude Code here, too.
    machine.catch_up(None);
    assert_eq!(machine.ids(), ["r1"]);

    machine.write("acme/s1.jsonl", answer("r2", "10:00:00.000", 1, true));
    let projects = machine.home.join(".claude/projects");
    watched(&[projects, agents.clone()]);
    // One line more there is all that is read, and a new session is, by its folder.
    machine.append(transcript.to_str().unwrap(), line.replace("r1", "r3"));
    machine.catch_up(Some(&[transcript.to_str().unwrap()]));
    assert_eq!(machine.ids(), ["r1", "r3"]);
    let next = session.with_file_name("local_2");
    let transcript = next.join(".claude/projects/-sessions-x/a2.jsonl");
    machine.write(transcript.to_str().unwrap(), line.replace("r1", "r4"));
    machine.catch_up(Some(&[next.to_str().unwrap()]));
    assert_eq!(machine.ids(), ["r1", "r3", "r4"]);
}

/// An answer in a session of Desktop's Code tab.
fn desktops(session: &str, request: &str, time: &str) -> String {
    let line = answer(request, time, 1, true);
    let line = line.replace(r#""s1""#, &format!("\"{session}\""));
    line.replacen('{', r#"{"entrypoint":"claude-desktop","#, 1)
}

fn record(machine: &Machine, of: &str, session: &str) {
    let name = format!("{APP}/claude-code-sessions/{PERSON}/{of}/local_{session}.json");
    let text = format!(r#"{{"title":"…","cliSessionId":"{session}"}}"#);
    machine.write(machine.home.join(name).to_str().unwrap(), text);
}

#[test]
fn a_record_that_comes_late_takes_the_place_of_nobody() {
    for looks_at_everything in [false, true] {
        let machine = Machine::new();
        login(&machine, GLOBEX);
        machine.write("acme/s1.jsonl", desktops("s1", "r1", "10:00:00.000"));
        machine.catch_up(None);
        // Not of who is logged in to Claude Code.
        assert_eq!(whose(&machine), [("r1".into(), None)].into());
        let (_, batches) = machine.catch_up(None);
        assert!(batches.is_empty(), "it is not said again");

        record(&machine, ACME, "s1");
        let mut expected = vec!["r1"];
        if looks_at_everything {
            machine.catch_up(None);
        } else {
            machine.append("acme/s1.jsonl", desktops("s1", "r2", "10:00:01.000"));
            machine.catch_up(Some(&["acme/s1.jsonl"]));
            expected.push("r2");
        }
        let expected = expected.iter();
        let expected = expected.map(|id| ((*id).to_owned(), Some(account(ACME))));
        assert_eq!(whose(&machine), expected.collect());
        assert_eq!(links(&machine).len(), 1);
        let (_, batches) = machine.catch_up(None);
        assert!(batches.is_empty(), "it is said once");
    }
}

/// Desktop makes a copy of a session to go another way from the middle of it. Its record is
/// then of the copy, and nothing says any more whose the first one was.
#[test]
fn a_copy_is_of_the_account_that_the_first_was_of() {
    let machine = Machine::new();
    login(&machine, GLOBEX);
    let first = desktops("s1", "r1", "10:00:00.000");
    let copied = first.replace(r#""s1""#, r#""s2","requestSessionId":"s1""#);
    let own = desktops("s2", "r2", "10:00:01.000");
    machine.write("acme/s2.jsonl", copied + &own);
    record(&machine, ACME, "s2");
    machine.catch_up(None);
    let expected = ["r1", "r2"].map(|id| (id.to_owned(), Some(account(ACME))));
    assert_eq!(whose(&machine), expected.into());
    let sessions = machine.requests().into_iter();
    let sessions: Vec<_> = sessions.map(|it| it.session.unwrap().to_string()).collect();
    assert_eq!(sessions, ["s1", "s2"]);
}

#[test]
fn a_session_that_both_have_counts_once_for_the_agents_account() {
    let machine = Machine::new();
    login(&machine, GLOBEX);
    let line = desktops("a1", "r1", "10:00:00.000").replace("claude-desktop", "local-agent");
    let folder = format!("{APP}/local-agent-mode-sessions/{PERSON}/{ACME}/local_1");
    let agents = machine.home.join(folder);
    let agents = agents.join(".claude/projects/-sessions-x/a1.jsonl");
    machine.write(agents.to_str().unwrap(), &line);
    machine.write("acme/a1.jsonl", &line);
    machine.catch_up(None);
    let expected = [("r1".to_owned(), Some(account(ACME)))].into();
    assert_eq!(whose(&machine), expected);
}

/// What transcripts say of a session that is not Desktop's is what they said before.
#[test]
fn nothing_is_said_of_whose_other_sessions_are() {
    let machine = Machine::new();
    machine.write("acme/s1.jsonl", answer("r1", "10:00:00.000", 1, true));
    record(&machine, ACME, "s2");
    machine.catch_up(None);
    assert_eq!(links(&machine), []);
    assert_eq!(whose(&machine), [("r1".to_owned(), None)].into());
}
