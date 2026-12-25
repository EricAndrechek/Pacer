//! A session that was ended and is resumed is a new program, with the login that is there when
//! that begins. The gate goes by this login where it can be told whose it is, and else by the
//! one that the session used before, as if it went on: to stop for nothing is bad, and to go
//! on at the limit is worse. `core/docs/gate.md` has the cases.

#![cfg(feature = "online")] // without it no login is read
#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;

use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

use common::limits::{HOUR, MINUTE, World, said};
use serde_json::{Value, json};

/// Tokens of nobody's, and what the daemon calls them.
const ACME: (&str, &str) = ("sk-ant-oat01-MARKER-acme", "01a0ab12ce07");
const GLOBEX: (&str, &str) = ("sk-ant-oat01-MARKER-globex", "d64ca93000d1");
const GATE: &str = "gate --model opus";

/// Files have the date of this computer's clock, so that here the gate's is near it.
fn now() -> i64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    i64::try_from(now.as_millis()).unwrap()
}

fn sign_in(world: &World, (token, _): (&str, &str)) {
    let folder = world.home.path(".claude");
    fs::create_dir_all(&folder).unwrap();
    let login = json!({"claudeAiOauth": {"accessToken": token, "scopes": ["user:profile"]}});
    fs::write(folder.join(".credentials.json"), login.to_string()).unwrap();
}

/// What the daemon remembers of the tokens it asked with.
fn asked(world: &World, tokens: &Value) {
    let file = world.home.data().join("limits-asked.json");
    fs::write(file, json!({"tokens": tokens}).to_string()).unwrap();
}

fn both_known() -> Value {
    json!({ACME.1: {"account": "anthropic/acme"}, GLOBEX.1: {"account": "anthropic/globex"}})
}

/// Ten minutes ago `s1` was at the limit of Acme. Another session heard that Globex is at
/// `globex`, where that is known. Now somebody is signed in with `login`, and a minute later
/// `s1` is resumed.
fn resumed(globex: Option<i64>, login: (&str, &str)) -> World {
    let mut world = World::at(now() - 10 * MINUTE);
    let resets = world.now + 3 * HOUR;
    world.answer("s1", "acme", 99, resets, &json!({}));
    if let Some(percent) = globex {
        world.answer("s2", "globex", percent, resets + HOUR, &json!({}));
    }
    sign_in(&world, login);
    asked(&world, &both_known());
    world.pass(11 * MINUTE);
    began(&mut world);
    world
}

/// The program of the session begins now, and says so.
fn began(world: &mut World) {
    world.env.insert("PACE_BEGAN", world.now.to_string());
}

/// Whose limit it stops for, and whether that is said to be of before. `None` is a go.
fn stops_for(world: &World) -> Option<(String, bool)> {
    let (exit, out) = world.run(GATE, "s1");
    if exit == Some(0) {
        return None;
    }
    assert_eq!(exit, Some(10), "{out}");
    let verdict = world.verdict("state-session-s1");
    let account = verdict["tripAccount"].as_str().unwrap().to_owned();
    Some((account, verdict["loginFromBefore"] == true))
}

fn acme(is_of_before: bool) -> Option<(String, bool)> {
    Some(("acme".to_owned(), is_of_before))
}

#[test]
fn it_waits_where_its_login_is_the_same() {
    let world = resumed(Some(10), ACME);
    assert_eq!(stops_for(&world), acme(false));
}

#[test]
fn it_waits_where_the_other_login_is_at_its_limit_too() {
    let world = resumed(Some(99), GLOBEX);
    assert_eq!(stops_for(&world), Some(("globex".to_owned(), false)));
    let verdict = world.verdict("state-session-s1");
    let left = verdict["resetsInSeconds"].as_i64().unwrap();
    assert!(
        (3 * 3600..4 * 3600).contains(&left),
        "its own reset: {left}"
    );
}

#[test]
fn it_goes_on_with_another_login_that_has_room() {
    let world = resumed(Some(10), GLOBEX);
    assert_eq!(stops_for(&world), None);
}

/// Each of these leaves open which login it has, or whether that one has room.
#[test]
fn it_waits_where_nothing_tells() {
    type Change = fn(&mut World);
    let cases: [(&str, Change); 8] = [
        ("it has a token of its own", |world| {
            world.env.insert("PACE_OWN_LOGIN", "1".into());
        }),
        ("nobody knows whose the login is", |world| {
            asked(world, &json!({ACME.1: {"account": "anthropic/acme"}}));
        }),
        ("the daemon never ran", |world| {
            fs::remove_file(world.home.data().join("limits-asked.json")).unwrap();
        }),
        ("there is no login in a file", |world| {
            fs::remove_file(world.home.path(".claude/.credentials.json")).unwrap();
        }),
        ("the login in use is encrypted", |world| {
            fs::write(world.home.path(".claude/.credentials.json.sealed"), "x").unwrap();
        }),
        ("the login came after it began", |world| {
            let before = world.now - 5 * MINUTE;
            world.env.insert("PACE_BEGAN", before.to_string());
        }),
        ("it uses another folder", |world| {
            let folder = world.home.path("work");
            let folder = folder.display().to_string();
            world.env.insert("CLAUDE_CONFIG_DIR", folder);
        }),
        ("logins are not to be read", |world| {
            let said = world.home.text("online limits off");
            assert!(said.contains("Limits: off"), "{said}");
        }),
    ];
    for (case, change) in cases {
        let mut world = resumed(Some(10), GLOBEX);
        change(&mut world);
        assert_eq!(stops_for(&world), acme(true), "{case}");
        let (_, out) = world.run(GATE, "s1");
        let note = "this session used that login before it was resumed";
        assert!(out.contains(note), "{case}: {out}");
    }
}

#[test]
fn it_waits_where_the_limits_of_the_other_login_are_not_known() {
    let mut world = resumed(None, GLOBEX);
    assert_eq!(stops_for(&world), acme(true));
    // Once they are, it goes by them.
    world.answer("s2", "globex", 10, world.now + 4 * HOUR, &json!({}));
    world.pass(MINUTE);
    assert_eq!(stops_for(&world), None);
}

/// What the program itself heard counts, and not what is in a file.
#[test]
fn it_goes_by_its_own_answers() {
    let mut world = resumed(Some(10), GLOBEX);
    world.pass(MINUTE);
    world.answer("s1", "acme", 99, world.now + 2 * HOUR, &json!({}));
    world.pass(MINUTE);
    assert_eq!(stops_for(&world), acme(false));
}

/// Nobody says when it began: an agent that asks itself, or a plugin of before.
#[test]
fn it_waits_as_ever_where_it_does_not_say_when_it_began() {
    for began in ["", "soon", "-5", "99999999999999"] {
        let mut world = resumed(Some(10), GLOBEX);
        world.env.insert("PACE_BEGAN", began.to_owned());
        assert_eq!(stops_for(&world), acme(false), "{began:?}");
        let (_, out) = world.run(GATE, "s1");
        assert!(!out.contains("before it was resumed"), "{out}");
    }
}

/// Claude Code renews a login while it works, and writes other things into the same file.
#[test]
fn a_login_that_was_renewed_since_is_the_same() {
    let mut world = resumed(Some(10), GLOBEX);
    let until = world.now + 200 * HOUR;
    let file = world.home.path(".claude/.credentials.json");
    let mut login: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
    login["claudeAiOauth"]["refreshTokenExpiresAt"] = until.into();
    fs::write(&file, login.to_string()).unwrap();
    // It began before the file was written last.
    let before = world.now - 5 * MINUTE;
    world.env.insert("PACE_BEGAN", before.to_string());
    let seen = |since: i64, at: i64| {
        json!({
            "own": {"": {
                // Of the plan and what the token is good for, as it is of this file.
                "mark": {"id": "another", "ends": until, "kind": KIND},
                "state": "there", "at": at, "before": null, "since": since,
                "nobody_from": null, "account": "anthropic/globex", "is_switched": false,
            }},
        })
    };
    let cases = [
        (seen(before - MINUTE, before + MINUTE), None),
        // Nobody looked since it began, so that another can have been there.
        (seen(before - MINUTE, before - 1), acme(true)),
        (seen(before + 1, before + MINUTE), acme(true)),
    ];
    for (kept, expected) in cases {
        let file = world.home.data().join("limits-asked.json");
        fs::write(file, kept.to_string()).unwrap();
        assert_eq!(stops_for(&world), expected, "{kept}");
    }
}

/// What tells the plan and the scopes of a login, for a file that names no plan and the scope `user:profile`.
const KIND: &str = "110ed7d297da";

/// The daemon heard whose the new login is only after the run had begun to wait.
#[test]
fn a_wait_goes_on_once_the_login_is_known() {
    let mut world = resumed(Some(10), GLOBEX);
    asked(&world, &json!({}));
    assert_eq!(stops_for(&world), acme(true));
    let mut wait = world.start("wait --model opus --interval 5", "s1");
    assert!(world.asleep(&mut wait), "{:?}", said(wait));
    asked(&world, &both_known());
    world.pass(MINUTE);
    let (exit, out) = said(wait);
    assert_eq!(exit, Some(0), "{out}");
}

/// All of the above beside a daemon, both ways: it answers each look, or the store is read.
#[test]
fn everything_here_comes_out_the_same_beside_a_daemon() {
    common::limits::beside_a_daemon(&[
        // It writes what a daemon saw of the login file and when, for three cases. A daemon
        // that runs sees the file for itself and writes that down, at a moment of its own.
        "a_login_that_was_renewed_since_is_the_same",
        // It writes whose the logins are into the daemon's own file while a wait runs, and
        // moves the clock. A daemon that runs asks for the limits at that very moment, reaches
        // nobody, and writes the file as it knows it, without the accounts: where that came
        // before the wait's look, on Linux in one run of twelve, the wait never heard whose
        // the login is and waited for good.
        "a_wait_goes_on_once_the_login_is_known",
    ]);
}
