//! Work that waits for spare capacity on another login (`spare.folders`, H1 to H9 of
//! `core/docs/gate.md`), by the real programs. What such a session hears, to the letter, is in
//! `src/gate/tests/spare.rs`, and what the small program hands on in `handed.rs`.

#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;

use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

use common::limits::{HOUR, MINUTE, World, said};
use common::{Daemon, Home, OPUS, line};
use pacer_domain::{AccountId, AccountLink, Evidence, Extras, Fact, UtcMs};
use pacer_engine::{Rules, price_list};
use pacer_ports::{Batch, Store, WriterRole};
use pacer_source_claude::provider;
use pacer_store_sqlite::SqliteStore;
use serde_json::{Value, json};

const HELD: &str = "pace: PAUSE — work in this folder waits until there is spare capacity on \
     another login. Checkpoint, then run `pacer wait` in the background: it resumes then.\n";
const WAITS: &str = "pace: work in this folder waits until there is spare capacity on another \
     login. Holding until then.\n";
const GATE: &str = "gate --model opus";

/// The daemon looks at the dates of what is in the inbox, which are of this computer's clock.
fn now() -> i64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    i64::try_from(now.as_millis()).unwrap()
}

/// The machine is on Acme's login, which has room, and `work/acme` waits.
fn world() -> World {
    let mut world = World::at(now());
    fs::create_dir_all(world.home.path("work/acme/app")).unwrap();
    // Somebody else's session, which a daemon reads last.
    let noon = "2026-03-01T12:00:00.000";
    let other = line(noon, "0", OPUS, "/work/globex");
    let other = [other.replace("\"s1\"", "\"s0\"")];
    world.home.transcript("globex/s0.jsonl", &other);
    let resets = world.now + 100 * HOUR;
    world.answer("s1", "acme", 12, resets, &json!({}));
    sign_in(&world, "acme");
    name(&world.home, &json!({"folders": ["~/work/acme"]}));
    let folder = world.home.path("work/acme/app").display().to_string();
    world.env.insert("PACE_FOLDER", folder);
    world
}

/// The computer is on this login since now, as the daemon learns it from whoever knows.
fn sign_in(world: &World, account: &str) {
    let store = SqliteStore::open(&world.home.data()).unwrap();
    let link = AccountLink {
        provider: provider(),
        writer: store.id().clone(),
        at: UtcMs(world.now),
        account: Some(AccountId::in_realm("anthropic", account)),
        session: None,
        login: None,
        evidence: Evidence::Response,
        plan: None,
        name: None,
        extras: Extras::default(),
    };
    let batch = Batch {
        facts: vec![Fact::from(link)],
        ..Batch::default()
    };
    let mut ledger = store.writer(WriterRole::Command).unwrap();
    // As the program has them, or it would work out every cost again.
    ledger
        .apply(batch, &Rules::new(&price_list(None).0))
        .unwrap();
}

fn name(home: &Home, value: &Value) {
    let mut set = home.command("config set spare.folders");
    let set = set.arg(value.to_string()).output().unwrap();
    assert!(set.status.success(), "{set:?}");
}

/// What a switcher writes at the moment of `world`'s clock.
fn beat(world: &World, active: &str, spare: bool) {
    let pace = world.home.path(".claude/pace");
    fs::create_dir_all(&pace).unwrap();
    let at = world.now / 1000;
    let (days, rest) = (at.div_euclid(86_400), at.rem_euclid(86_400));
    let written = json!({"v": 1, "active": active, "holding": true, "targets": [], "spare": spare,
        "updatedAt": format!("{}T{:02}:{:02}:{:02}Z", date(days), rest / 3600, rest / 60 % 60, rest % 60)});
    fs::write(pace.join("next"), written.to_string()).unwrap();
    fs::rename(pace.join("next"), pace.join("rotation.json")).unwrap();
}

/// The date of a day since 1970.
fn date(days: i64) -> String {
    let (mut year, mut day) = (1970, days);
    loop {
        let is_leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
        let of_year = if is_leap { 366 } else { 365 };
        if day < of_year {
            let february = if is_leap { 29 } else { 28 };
            let lengths = [31, february, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
            let mut month = 0;
            while day >= lengths[month] {
                day -= lengths[month];
                month += 1;
            }
            return format!("{year:04}-{:02}-{:02}", month + 1, day + 1);
        }
        day -= of_year;
        year += 1;
    }
}

/// Moves on by `minutes`, minute by minute, with a wait that looks each time.
fn wait_on(world: &mut World, waits: &mut std::process::Child, minutes: i64) {
    for _ in 0..minutes {
        assert!(world.asleep(waits), "it ended");
        world.pass(MINUTE);
        beat(world, "acme", false);
    }
}

/// The wait of a session: the daemon ends and another begins, and somebody says yes and takes it
/// back. It ends when there is spare capacity, and not before.
#[test]
fn a_wait_holds_while_the_daemon_restarts_and_until_there_is_spare() {
    let mut world = world();
    beat(&world, "acme", false);
    let clock = world.home.path("clock");
    let start = |world: &World| {
        let mut command = world.home.command("daemon");
        command.env("PACER_TEST_DAEMON_CLOCK", &clock);
        Daemon::started(command, &world.home)
    };
    let daemon = start(&world);
    daemon.wait_until_up_to_date();
    assert_eq!(world.run(GATE, "s1"), (Some(10), HELD.to_owned()));
    let mut waits = world.start("wait --interval 60", "s1");
    wait_on(&mut world, &mut waits, 3);
    drop(daemon);
    wait_on(&mut world, &mut waits, 3);
    let daemon = start(&world);
    daemon.wait_until_up_to_date();
    wait_on(&mut world, &mut waits, 3);
    assert!(world.asleep(&mut waits));
    world.pass(MINUTE);
    beat(&world, "acme", true);
    let (exit, out) = said(waits);
    let expected = format!(
        "pace: waiting by the gate's settings (--model opus).\n{WAITS}pace: there is spare capacity \
         on another login again. Resume.\n"
    );
    assert_eq!((exit, out), (Some(0), expected));
    assert_eq!(world.verdict("state-session-s1")["status"], "go");
}

/// H3: the last request of a session that is held was on its way while the login changed, and its
/// answer is of the login before. It makes no other while it is held, so nothing corrects that: it
/// is held a little longer than the others, and not until the rotation is at that login again.
#[test]
fn an_answer_of_the_login_before_holds_nobody_for_good() {
    let mut world = world();
    beat(&world, "acme", false);
    assert_eq!(world.run(GATE, "s1"), (Some(10), HELD.to_owned()));
    world.pass(MINUTE);
    let resets = world.now + 100 * HOUR;
    world.answer("s9", "globex", 5, resets, &json!({}));
    sign_in(&world, "globex");
    world.pass(5_000);
    world.answer("s1", "acme", 13, resets, &json!({}));
    beat(&world, "globex", true);
    assert_eq!(world.run(GATE, "s1"), (Some(10), HELD.to_owned()));
    world.pass(14 * MINUTE);
    beat(&world, "globex", true);
    assert_eq!(world.run(GATE, "s1"), (Some(10), HELD.to_owned()));
    world.pass(MINUTE);
    beat(&world, "globex", true);
    assert_eq!(world.run(GATE, "s1").0, Some(0));
    // One with a login of its own is another matter: it stays on that.
    world.env.insert("PACE_OWN_LOGIN", "1".into());
    assert_eq!(world.run(GATE, "s1"), (Some(10), HELD.to_owned()));
    world.env.remove("PACE_OWN_LOGIN");
    assert_eq!(world.run(GATE, "s1").0, Some(0));
    // And one that is on the login before after all is held again by its next answer.
    world.pass(MINUTE);
    beat(&world, "globex", true);
    world.answer("s1", "acme", 14, resets, &json!({}));
    assert_eq!(world.run(GATE, "s1"), (Some(10), HELD.to_owned()));
}

/// Somebody takes the folder off the list while a session waits in it.
#[test]
fn a_wait_ends_when_the_folder_is_taken_off_the_list() {
    let mut world = world();
    beat(&world, "acme", false);
    let mut waits = world.start("wait --interval 60", "s1");
    wait_on(&mut world, &mut waits, 2);
    assert!(world.asleep(&mut waits));
    assert!(
        world
            .home
            .run("config unset spare.folders")
            .status
            .success()
    );
    world.pass(MINUTE);
    let (exit, out) = said(waits);
    let expected =
        format!("{WAITS}pace: work in this folder waits for no spare capacity any more. Resume.\n");
    assert_eq!((exit, out), (Some(0), expected));
    assert_eq!(world.run(GATE, "s1").0, Some(0));
}

/// A session that began in a listed folder is held wherever its agent is now, and one whose store
/// cannot be read is held by what the settings file says: a trouble of Pacer's own is no
/// spare capacity.
#[test]
fn a_session_is_known_by_where_it_began_and_by_the_file_when_the_store_is_gone() {
    let mut world = world();
    beat(&world, "acme", false);
    let folder = world.home.path("work/acme").display().to_string();
    let began = [line("2026-03-01T12:00:00.000", "1", OPUS, &folder)];
    world.home.transcript("acme/s1.jsonl", &began);
    assert_eq!(world.home.requests(), 2);
    let elsewhere = world.home.path("other").display().to_string();
    let inside = world.env.insert("PACE_FOLDER", elsewhere).unwrap();
    // It is the session of that transcript, by its first request.
    assert_eq!(world.run(GATE, "s1"), (Some(10), HELD.to_owned()));
    assert_eq!(world.run(GATE, "s2").0, Some(0));

    world.env.insert("PACE_FOLDER", inside);
    let data = world.home.data();
    for entry in fs::read_dir(&data).unwrap().flatten() {
        let path = entry.path();
        if path
            .extension()
            .is_some_and(|it| it.to_string_lossy().starts_with("sqlite"))
        {
            fs::write(path, "not a store").unwrap();
        }
    }
    // This clock moves for nobody who sleeps between two tries.
    world.env.insert("PACE_RETRIES", "1".into());
    let (exit, out) = world.run(GATE, "s3");
    assert_eq!((exit, out.as_str()), (Some(10), HELD));
    world.env.insert(
        "PACE_FOLDER",
        world.home.path("other").display().to_string(),
    );
    assert_eq!(world.run(GATE, "s4").0, Some(2));
}

/// `pacer doctor` says how many folders wait, and what is wrong where that work can never run.
#[test]
fn doctor_says_when_nobody_says_whether_there_is_spare() {
    let world = world();
    let spare = || {
        let said = world.home.run("doctor --json");
        let said: Value = serde_json::from_slice(&said.stdout).unwrap();
        let checks = said["checks"].as_array().unwrap().iter();
        let checks = checks.filter(|check| check["about"] == "spare");
        let checks = checks.map(|check| {
            let text = check["text"].as_str().unwrap();
            (
                check["state"].as_str().unwrap().to_owned(),
                text.to_owned(),
                check["run"].clone(),
            )
        });
        checks.collect::<Vec<_>>()
    };
    let undo = json!(["pacer config unset spare.folders"]);
    let waits = "Work in 1 folder waits for spare capacity on another login (`spare.folders`).";
    let never = |why: &str| {
        let text = format!(
            "{waits} None of it runs: {why} ~/.claude/pace/rotation.json. Until one says that there \
             is some, it runs only if you take the setting back."
        );
        vec![("todo".to_owned(), text, undo.clone())]
    };
    assert_eq!(
        spare(),
        never("no program that switches logins wrote lately to")
    );
    beat(&world, "acme", true);
    let ok = |now: &str| vec![("ok".to_owned(), format!("{waits} {now}"), Value::Null)];
    assert_eq!(spare(), ok("There is some now."));
    beat(&world, "acme", false);
    assert_eq!(spare(), ok("There is none now, so it waits."));
    beat(&world, "globex", true);
    assert_eq!(spare()[0].0, "note");
    let file = world.home.path(".claude/pace/rotation.json");
    let old = fs::read_to_string(&file)
        .unwrap()
        .replace("\"spare\"", "\"other\"");
    fs::write(&file, old).unwrap();
    assert_eq!(
        spare(),
        never("the program that switches logins does not say whether there is any, in")
    );
    // One that is not there, beside one that is.
    name(&world.home, &json!({"folders": ["~/work/acme", "~/gone"]}));
    let all = spare();
    assert!(all[0].1.starts_with("Work in 2 folders waits"), "{all:?}");
    assert_eq!(
        all[1].1,
        "`spare.folders` names ~/gone, which is not there now."
    );
    // Nobody who names no folder reads a word of it.
    assert!(
        world
            .home
            .run("config unset spare.folders")
            .status
            .success()
    );
    assert_eq!(spare(), vec![]);
}
