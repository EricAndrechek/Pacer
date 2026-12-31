//! Work in a folder that somebody named for it waits for spare capacity on another login (H1 to
//! H8 of `core/docs/gate.md`), told to the letter: what such a session hears, and what the one
//! beside it hears.

use serde_json::{Value, json};

use super::plain::{long_limit, reading, short_limit};
use super::world::{came_of, exact_differences};

const ACME: &str = "acme0001-main";
const GLOBEX: &str = "glob0002-side";

const PAUSE: &str = "pace: PAUSE — work in this folder waits until there is spare capacity on \
     another login. Checkpoint, then run `pacer wait` in the background: it resumes then.";
const WAITS: &str = "pace: work in this folder waits until there is spare capacity on another \
     login. Holding until then.";
const BY_ITS_SETTINGS: &str = "pace: waiting by the gate's settings (--cap 95, --model opus).";
const SPARE_AGAIN: &str = "pace: there is spare capacity on another login again. Resume.";

/// The gate of a session that knows whose limits count, with nothing more to say.
const GATE: [&str; 5] = ["gate", "--model", "opus", "--cap", "95"];

fn is_as_told(name: &str, env: &Value, world: &Value, changes: &Value, steps: &Value) {
    let case =
        json!({"name": name, "env": env, "world": world, "changes": changes, "steps": steps});
    let wrong = exact_differences(&case);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A session of the ordinary login that says its folder.
fn inside() -> Value {
    json!({"CLAUDE_CODE_SESSION_ID": "s-acme", "PACE_FOLDER": "/w/acme/app"})
}

/// What the login in use has used of its short limit.
fn used(active: &str, used: i64) -> Value {
    json!([
        reading(active, &short_limit(), used, 3000, json!({})),
        reading(active, &long_limit(), 30, 320_000, json!({})),
    ])
}

/// The machine is on `active`, and its limits are read.
fn on(active: &str, percent: i64) -> Value {
    json!({
        "logins": logins_on(active),
        "default_login": {"account": active, "changed_ago": 90_000},
        "session": {"account": null, "model": "opus"},
        "readings": used(active, percent),
    })
}

fn logins_on(active: &str) -> Value {
    let logins = [ACME, GLOBEX].map(|account| {
        json!({"account": account, "active": account == active, "plan": "max", "sessions": 1})
    });
    json!(logins)
}

fn and(mut world: Value, more: Value) -> Value {
    let more = more.as_object().unwrap().clone();
    world.as_object_mut().unwrap().extend(more);
    world
}

/// With a folder that waits.
fn named(world: Value, switcher: Value) -> Value {
    and(
        world,
        json!({"switcher": switcher, "spare": {"folders": ["/w/acme"]}}),
    )
}

/// The heartbeat of a switcher that runs and has nowhere to go, written for `active`.
fn beat(active: &str, spare: Value) -> Value {
    json!({"active": &active[..8], "holding": true, "running": true, "targets": [], "spare": spare})
}

/// The verdict of a pause for want of spare capacity, and of the limit beneath it.
fn held(beneath: Option<&str>) -> Value {
    let mut verdict = json!({"status": "paused", "waits_for": "spare", "window": "spare",
        "resets_in": "604800", "switch": "none"});
    if let Some(account) = beneath {
        verdict["held_window"] = json!(short_limit());
        verdict["held_account"] = json!(account);
    }
    verdict
}

fn full(account: &str, percent: &str, resets_in: &str) -> Value {
    json!({"status": "paused", "account": account, "window": short_limit(), "used": percent,
        "limit": "95", "resets_in": resets_in, "switch": "none"})
}

/// H1: the same heartbeat, limits and login, and only the folder is another one. The session
/// beside hears and writes what it did when nobody had named a folder, to the letter, and so
/// does one inside once there is spare, but that the go is short and says why.
#[test]
fn only_the_session_in_a_named_folder_waits() {
    let steps = json!([
        {"args": ["gate"]}, {"args": ["status"]}, {"args": ["gate", "--hold"]}, {"args": ["wait"]},
        {"args": ["wait", "--until-pause", "--max-wait", "60"]},
        {"args": ["report"]}, {"args": ["accounts"]}, {"args": ["json"]}, {"args": ["safecap"]},
        {"args": ["gate"], "expect": {"state_file": true}},
    ]);
    let play = |folder: &str, percent: i64, switcher: Value, folders: Value| {
        let env = json!({"CLAUDE_CODE_SESSION_ID": "s", "PACE_FOLDER": folder,
            "CLAUDE_PROJECT_DIR": folder});
        let world = and(
            on(ACME, percent),
            json!({"switcher": switcher, "spare": folders}),
        );
        came_of(&json!({"name": "beside", "env": env, "world": world, "steps": steps}))
    };
    let folders = || json!({"folders": ["/w/acme", "~/acme"], "began_in": null});
    for percent in [12, 99] {
        for spare in [json!(false), json!(true), Value::Null] {
            let nobody = play(
                "/w/globex",
                percent,
                beat(ACME, spare.clone()),
                json!({"folders": []}),
            );
            for folder in [
                "/w/globex",
                "/w/acmes",
                "/w",
                "/",
                "/w/acme/../globex",
                "acme",
            ] {
                let beside = play(folder, percent, beat(ACME, spare.clone()), folders());
                assert_eq!(beside, nobody, "{folder}, {percent}, {spare}");
            }
        }
    }
    // Nobody listed, and no switcher that ever heard of it.
    let mut old = beat(ACME, json!(true));
    old.as_object_mut().unwrap().remove("spare");
    let before = play("/w/acme", 12, old, json!({"folders": []}));
    let mut with_spare = play("/w/acme", 12, beat(ACME, json!(true)), folders());
    let aside = " (work in this folder runs only while there is spare capacity on another login)";
    for (came, before) in with_spare.iter_mut().zip(&before).take(1) {
        let line = came["out"][0].as_str().unwrap();
        let line = line.strip_suffix(aside).expect(line);
        assert_eq!(json!(line), before["out"][0]);
        assert_eq!(before["verdict"]["go_until"], "2026-01-14T09:15:00Z");
        assert_eq!(came["verdict"]["go_until"], "2026-01-14T09:01:00Z");
    }
}

/// H1: each thing that says where a session is counts, and where a link leads. The folder that
/// the command was started in only where nothing else is known, as a shell goes elsewhere.
#[test]
fn any_word_of_where_the_session_is_counts() {
    let exit = |env: Value, more: Value| {
        let mut env = env;
        env["CLAUDE_CODE_SESSION_ID"] = json!("s");
        let world = and(named(on(ACME, 12), beat(ACME, json!(false))), more);
        let steps = json!([{"args": ["gate"]}]);
        let case = json!({"name": "where", "env": env, "world": world, "steps": steps});
        came_of(&case)[0]["exit"].clone()
    };
    let none = || json!({});
    let folders = json!(["/w/acme", "~/side"]);
    let began = |folder: &str| json!({"spare": {"folders": folders, "began_in": folder}});
    assert_eq!(exit(json!({"PACE_FOLDER": "/w/acme"}), none()), 10);
    assert_eq!(exit(json!({"PACE_FOLDER": "/w/acme/"}), none()), 10);
    assert_eq!(
        exit(json!({"CLAUDE_PROJECT_DIR": "/w/acme/a/b"}), none()),
        10
    );
    let both = json!({"PACE_FOLDER": "/w/globex", "CLAUDE_PROJECT_DIR": "/w/acme"});
    assert_eq!(exit(both, none()), 10);
    let elsewhere = || json!({"PACE_FOLDER": "/w/globex"});
    assert_eq!(exit(elsewhere(), began("/w/acme/app")), 10);
    assert_eq!(exit(elsewhere(), began("/w/globex")), 0);
    let links = json!({"links": {"/w/globex": "/w/acme/linked"}});
    assert_eq!(exit(elsewhere(), links), 10);
    let started = || json!({"started_in": "/w/acme/src"});
    assert_eq!(exit(json!({}), started()), 10);
    assert_eq!(exit(elsewhere(), started()), 0);
    let mut both = began("/w/globex");
    both["started_in"] = json!("/w/acme");
    assert_eq!(exit(json!({}), both), 0);
    // Nobody can say, and nothing was said before.
    assert_eq!(
        exit(json!({"PACE_FOLDER": "/w/acme"}), json!({"spare": null})),
        0
    );
}

/// H2 and H3: whatever is no `true`, written lately and for the login that the machine is on, is
/// no word of spare capacity. Nor is it where Pacer cannot say how full the login is.
#[test]
fn every_heartbeat_that_does_not_say_so_holds() {
    let with = |more: Value| and(beat(ACME, json!(true)), more);
    let mut unwritten = beat(ACME, json!(true));
    unwritten.as_object_mut().unwrap().remove("spare");
    let cases = [
        ("none", Value::Null),
        ("not-json", json!({"text": "{\"v\": 1, \"spare\": true"})),
        ("empty", json!({"text": ""})),
        ("a-list", json!({"text": "[true]"})),
        (
            "undated",
            json!({"text": "{\"active\": \"acme0001\", \"spare\": true}"}),
        ),
        ("old", with(json!({"running": false, "written_ago": 700}))),
        (
            "future",
            with(json!({"running": false, "written_ago": -700})),
        ),
        ("says-nothing", unwritten),
        ("null", beat(ACME, Value::Null)),
        ("text", beat(ACME, json!("true"))),
        ("number", beat(ACME, json!(1))),
        ("false", beat(ACME, json!(false))),
        ("of-another-login", beat(GLOBEX, json!(true))),
        ("of-no-login", with(json!({"active": ""}))),
    ];
    let steps = |exit: u8, out: &str, verdict: Value| {
        json!([
            {"args": ["gate"], "expect": {"exit": exit, "out": [out], "verdict": verdict}},
            {"args": ["gate", "--hold"], "expect": {"exit": 10, "out": [out], "verdict": verdict}},
            {"args": ["status"], "expect": {"exit": 10, "out": [
                "paused: checkpoint and wait — work in this folder waits until there is spare \
                 capacity on another login"], "reads": 0}},
            {"args": ["wait", "--until-pause"], "expect": {"exit": 10, "out": [out]}},
        ])
    };
    for (name, switcher) in &cases {
        for pacer in [
            Value::Null,
            json!("off"),
            json!("no windows"),
            json!("503"),
            json!("500"),
        ] {
            let world = and(
                named(on(ACME, 12), switcher.clone()),
                json!({"pacer": pacer}),
            );
            let mut steps = steps(10, PAUSE, held(None));
            if pacer == "503" || pacer == "off" {
                // It tries again, as for anybody.
                for step in [0, 1, 3] {
                    steps[step]["expect"]["took"] = json!(3);
                }
            }
            is_as_told(
                &format!("{name}, {pacer}"),
                &inside(),
                &world,
                &json!([]),
                &steps,
            );
        }
    }
    // With spare capacity, no signal stays no signal.
    let world = named(on(ACME, 12), beat(ACME, json!(true)));
    let world = and(world, json!({"pacer": "off"}));
    let steps = json!([{"args": ["gate"], "expect": {"exit": 2, "took": 3,
        "verdict": {"status": "unknown"}}}]);
    is_as_told("silent", &inside(), &world, &json!([]), &steps);
}

/// The order that matters most: the login in use fills and everybody pauses, then the switcher
/// writes that nobody has a reserve, and moves. The session next to it goes on with the new
/// login's room; this one hears the hold, until there is spare, whichever way it waits.
#[test]
fn a_switch_to_the_last_login_with_room_is_none_for_work_that_waits() {
    let filled = named(on(ACME, 97), beat(ACME, json!(true)));
    let read = |glob: i64| {
        let mut all = used(ACME, 97).as_array().unwrap().clone();
        all.extend(used(GLOBEX, glob).as_array().unwrap().clone());
        json!(all)
    };
    let moved = json!({"logins": logins_on(GLOBEX), "readings": read(10),
        "default_login": {"account": GLOBEX, "changed_ago": 0}, "switcher": beat(GLOBEX, json!(false))});
    let changes = json!([
        // No answer to the limit yet, then none left, then the switch.
        {"at": 100, "world": {"switcher": beat(ACME, json!(false))}},
        {"at": 200, "world": moved},
        {"at": 9000, "world": {"switcher": beat(GLOBEX, json!(true)),
            "readings": read(12)}},
    ]);
    let status = |said: &str| format!("paused: checkpoint and wait — {said}");
    let hold = "work in this folder waits until there is spare capacity on another login";
    let gate = json!({"args": GATE, "expect": {"exit": 10, "verdict": full(ACME, "97", "3000")}});
    let by_looking = json!([
        gate,
        {"at": 60, "args": hold_of(GATE), "expect": {"exit": 10,
            "verdict": full(ACME, "97", "2940")}},
        {"at": 101, "args": hold_of(GATE), "expect": {"exit": 10, "out": [PAUSE],
            "verdict": held(Some(ACME))}},
        {"at": 201, "args": hold_of(GATE), "expect": {"exit": 10, "out": [PAUSE],
            "verdict": held(Some(ACME))}},
        {"args": ["status"], "expect": {"exit": 10, "out": [status(hold)]}},
        {"at": 1000, "args": hold_of(GATE), "expect": {"exit": 10, "out": [PAUSE],
            "verdict": held(Some(ACME))}},
        // Another that asks for the first time, or asks no more than a gate.
        {"at": 1001, "args": GATE, "expect": {"exit": 10, "out": [PAUSE], "verdict": held(None)}},
        {"at": 8999, "args": hold_of(GATE), "expect": {"exit": 10, "out": [PAUSE]}},
        {"at": 9001, "args": hold_of(GATE), "expect": {"exit": 0, "verdict":
            {"status": "go", "go_until": "2026-01-14T11:31:01Z"}}},
    ]);
    is_as_told("looked", &inside(), &filled, &changes, &by_looking);
    let by_waiting = json!([
        gate,
        {"args": ["wait"], "expect": {"exit": 0, "took": 9000, "out": [
            BY_ITS_SETTINGS,
            "pace: paused — waiting for room: a switch to a login with room, or the reset (Wed \
             9:50 AM)…",
            WAITS,
            SPARE_AGAIN,
        ], "verdict": {"status": "go", "go_until": "2026-01-14T11:31:00Z"}}},
    ]);
    is_as_told("waited", &inside(), &filled, &changes, &by_waiting);
    // The one beside it, by the same heartbeat.
    let beside = json!({"CLAUDE_CODE_SESSION_ID": "s-globex", "PACE_FOLDER": "/w/globex"});
    let went_on = json!([
        gate,
        {"args": ["wait"], "expect": {"exit": 0, "took": 210}},
    ]);
    is_as_told("beside", &beside, &filled, &changes, &went_on);
}

/// Both windows of the login before were full, and the 5-hour one of the new login is too near its
/// limit to go on (A2). Once there is spare that is judged as it is without a folder that waits,
/// by whoever waited from before the switch, began while it was held, or asks only then (#900).
#[test]
fn after_a_switch_and_a_hold_all_that_was_full_is_judged() {
    let read = |glob: i64| {
        json!([
            reading(ACME, &short_limit(), 99, 6000, json!({})),
            reading(ACME, &long_limit(), 99, 320_000, json!({})),
            reading(GLOBEX, &short_limit(), glob, 6000, json!({})),
            reading(GLOBEX, &long_limit(), 30, 320_000, json!({})),
        ])
    };
    let world = and(
        named(on(ACME, 0), beat(ACME, json!(true))),
        json!({"readings": read(93)}),
    );
    let changes = json!([
        {"at": 60, "world": {"logins": logins_on(GLOBEX), "readings": read(93),
            "default_login": {"account": GLOBEX, "changed_ago": 0},
            "switcher": beat(GLOBEX, json!(false))}},
        {"at": 600, "world": {"switcher": beat(GLOBEX, json!(true))}},
        {"at": 1200, "world": {"switcher": beat(GLOBEX, json!(true)), "readings": read(20)}},
    ]);
    let gate = json!({"args": GATE, "expect": {"exit": 10}});
    let hold =
        |at: i64, exit: i64| json!({"at": at, "args": hold_of(GATE), "expect": {"exit": exit}});
    let wait =
        |at: i64| json!({"at": at, "args": ["wait"], "expect": {"exit": 0, "took": 1200 - at}});
    for (name, steps) in [
        ("from-before", json!([gate, wait(0)])),
        ("while-held", json!([gate, wait(90)])),
        ("only-then", json!([gate, wait(690)])),
        ("held-then", json!([gate, hold(90, 10), wait(690)])),
        (
            "looks",
            json!([gate, hold(90, 10), hold(690, 10), hold(1200, 0)]),
        ),
    ] {
        is_as_told(name, &inside(), &world, &changes, &steps);
    }
}

fn hold_of(gate: [&str; 5]) -> Value {
    let mut words = gate.to_vec();
    words.push("--hold");
    json!(words)
}

/// The usual order: the switcher says that nobody has a reserve when the login in use comes near
/// its limit, before it is full, and before the switch.
#[test]
fn it_is_held_from_before_the_limit_is_full_until_there_is_spare_again() {
    let world = named(on(ACME, 80), beat(ACME, json!(true)));
    let mut later = beat(GLOBEX, json!(false));
    later["next_spare_in"] = json!(18_000);
    let changes = json!([
        {"at": 60, "world": {"readings": used(ACME, 93), "switcher": beat(ACME, json!(false))}},
        {"at": 300, "world": {"readings": used(ACME, 97)}},
        {"at": 400, "world": on(GLOBEX, 5)},
        {"at": 401, "world": {"switcher": later}},
        {"at": 7200, "world": {"switcher": beat(GLOBEX, json!(true))}},
    ]);
    let steps = json!([
        {"args": GATE, "expect": {"exit": 0}},
        {"args": ["wait", "--until-pause", "--model", "opus", "--cap", "95"],
            "expect": {"exit": 10, "took": 60, "out": [PAUSE], "verdict": held(None)}},
        {"args": ["wait"], "expect": {"exit": 0, "took": 7140, "out": [
            BY_ITS_SETTINGS,
            WAITS,
            SPARE_AGAIN,
        ]}},
    ]);
    is_as_told("usual", &inside(), &world, &changes, &steps);
    // A wait that was armed for the next pause hears nothing until it is over.
    let steps = json!([
        {"args": GATE, "expect": {"exit": 0}},
        {"args": ["wait", "--through-next-pause", "--model", "opus", "--cap", "95"],
            "expect": {"exit": 0, "took": 7200, "out": [
            format!("{SPARE_AGAIN} Re-arm `pacer wait --through-next-pause` in the background."),
        ]}},
    ]);
    is_as_told("armed", &inside(), &world, &changes, &steps);
    // When it is expected is shown, and is no promise.
    let steps = json!([
        {"at": 500, "args": GATE, "expect": {"exit": 10, "out": [
            "pace: PAUSE — work in this folder waits until there is spare capacity on another \
             login, expected around Wed 2:06 PM. Checkpoint, then run `pacer wait` in the background: \
             it resumes then."]}},
        {"args": ["status"], "expect": {"exit": 10, "out": [
            "paused: checkpoint and wait — work in this folder waits until there is spare \
             capacity on another login, expected around Wed 2:06 PM"]}},
        {"args": ["wait"], "expect": {"exit": 0, "took": 6705}},
    ]);
    is_as_told("expected", &inside(), &world, &changes, &steps);
}

/// H4: ten days without spare capacity. The time that was expected passes, the limit resets, the
/// switcher goes silent and comes back, Pacer goes silent for hours, `--max-wait` and
/// `--switch-grace` are long over, and the machine changes logins: none of it ends the wait.
#[test]
fn nothing_but_spare_capacity_ends_it_not_in_ten_days() {
    const DAY: i64 = 86_400;
    let mut expected = beat(ACME, json!(false));
    expected["next_spare_in"] = json!(3600);
    // What it said last is no word of now (R3).
    let mut gone = beat(ACME, json!(true));
    (gone["running"], gone["written_ago"]) = (json!(false), json!(700));
    let world = named(on(ACME, 97), expected);
    let changes = json!([
        {"at": 3 * DAY, "world": {"switcher": gone}},
        {"at": 3 * DAY + 1200, "world": {"pacer": "off"}},
        {"at": 4 * DAY, "world": {"pacer": null, "switcher": beat(ACME, json!(false))}},
        {"at": 5 * DAY, "world": {"switcher": beat(GLOBEX, json!(false))}},
        {"at": 5 * DAY + 60, "world": on(GLOBEX, 3)},
        {"at": 6 * DAY, "world": on(ACME, 3)},
        {"at": 6 * DAY + 60, "world": {"switcher": beat(ACME, Value::Null)}},
        {"at": 10 * DAY, "world": {"switcher": beat(ACME, json!(true))}},
    ]);
    // It looks every minute, however long it may rest otherwise.
    let wait = [
        "wait",
        "--max-wait",
        "3600",
        "--switch-grace",
        "600",
        "--interval",
        "3600",
    ];
    let steps = json!([
        {"args": GATE, "expect": {"exit": 10, "verdict": held(Some(ACME))}},
        {"args": wait, "expect": {"exit": 0, "took": 10 * DAY + 39, "out": [
            BY_ITS_SETTINGS,
            "pace: work in this folder waits until there is spare capacity on another login, \
             expected around Wed 10:00 AM. Holding until then.",
            SPARE_AGAIN,
        ]}},
    ]);
    is_as_told("ten-days", &inside(), &world, &changes, &steps);
}

/// H4: there is spare capacity, and Pacer cannot say whether the login in use has room. That is no
/// answer, and a hold that is waited out with no process stands on file. A gate that holds nothing
/// writes what it knows (E1).
#[test]
fn a_hold_on_file_stands_while_there_is_spare_and_no_answer() {
    let world = named(on(ACME, 12), beat(ACME, json!(false)));
    let changes = json!([
        {"at": 100, "world": {"pacer": "off", "switcher": beat(ACME, json!(true))}},
        {"at": 1000, "world": {"pacer": null}},
    ]);
    let steps = json!([
        {"args": GATE, "expect": {"exit": 10}},
        {"at": 200, "args": hold_of(GATE),
            "expect": {"exit": 2, "took": 3, "verdict": held(None)}},
        {"at": 1001, "args": hold_of(GATE), "expect": {"exit": 0}},
    ]);
    is_as_told("no-answer", &inside(), &world, &changes, &steps);
    let steps = json!([
        {"args": GATE, "expect": {"exit": 10}},
        {"at": 200, "args": GATE,
            "expect": {"exit": 2, "took": 3, "verdict": {"status": "unknown"}}},
    ]);
    is_as_told("no-answer-gate", &inside(), &world, &changes, &steps);
}

/// H4: nothing tells a wait of news from the switcher, so one that was told to look seldom looks
/// each minute all the same, for whatever it waits. Work in no named folder looks when it was told.
#[test]
fn a_wait_hears_within_a_minute_that_the_spare_capacity_is_gone() {
    let seldom = |more: &[&str]| {
        let words = [
            "wait",
            "--interval",
            "600",
            "--model",
            "opus",
            "--cap",
            "95",
        ];
        json!([&words[..], more].concat())
    };
    let world = |percent: i64| named(on(ACME, percent), beat(ACME, json!(true)));
    let changes = json!([
        {"at": 90, "world": {"switcher": beat(ACME, json!(false))}},
        {"at": 100, "world": {"readings": used(ACME, 12)}},
        {"at": 400, "world": {"switcher": beat(ACME, json!(true))}},
    ]);
    let until_pause = seldom(&["--until-pause"]);
    let steps = json!([{"args": until_pause, "expect": {"exit": 10, "took": 120, "out": [PAUSE]}}]);
    is_as_told("until-pause", &inside(), &world(80), &changes, &steps);
    let steps = json!([
        {"args": GATE, "expect": {"exit": 10}},
        {"args": seldom(&[]), "expect": {"exit": 0, "took": 420, "out": [
            "pace: paused — waiting for room: a switch to a login with room, or the reset (Wed \
             9:50 AM)…",
            WAITS,
            SPARE_AGAIN,
        ]}},
    ]);
    is_as_told("limit", &inside(), &world(97), &changes, &steps);
    let beside = json!({"CLAUDE_CODE_SESSION_ID": "s-globex", "PACE_FOLDER": "/w/globex"});
    let steps = json!([
        {"args": GATE, "expect": {"exit": 10}},
        {"args": seldom(&[]), "expect": {"exit": 0, "took": 600}},
    ]);
    is_as_told("limit-beside", &beside, &world(97), &changes, &steps);
}

/// One pause becomes the other and back while it stands. The limit rises as everyone stops, and
/// is held at what it was (T2), also through the time that the work waited for something else.
#[test]
fn a_pause_goes_from_one_cause_to_the_other_and_back() {
    // No cap: the safe limit, which falls with the burn.
    let read = |used: i64, burn: i64| {
        json!([
            reading(
                ACME,
                &short_limit(),
                used,
                7200,
                json!({"half_hour_burn": burn})
            ),
            reading(ACME, &long_limit(), 20, 320_000, json!({})),
        ])
    };
    let world = and(on(ACME, 0), json!({"readings": read(96, 60)}));
    let world = named(world, beat(ACME, json!(true)));
    let changes = json!([
        {"at": 60, "world": {"readings": read(96, 0)}},
        {"at": 300, "world": {"switcher": beat(ACME, json!(false))}},
        {"at": 900, "world": {"switcher": beat(ACME, json!(true))}},
        {"at": 1200, "world": {"switcher": beat(ACME, json!(false))}},
        {"at": 1500, "world": {"readings": read(93, 0)}},
        {"at": 1800, "world": {"switcher": beat(ACME, json!(true))}},
    ]);
    let limit = |resets_in: &str| {
        json!({"status": "paused", "account": ACME, "window": short_limit(), "used": "96",
            "limit": "94", "resets_in": resets_in, "switch": "none"})
    };
    let gate = json!({"args": ["gate"], "expect": {"exit": 10, "verdict": limit("7200")}});
    let looks = |at: i64, exit: u8, verdict: Value| json!({"at": at, "args": ["gate", "--hold"], "expect": {"exit": exit, "verdict": verdict}});
    let steps = json!([
        gate,
        looks(301, 10, held(Some(ACME))),
        looks(600, 10, held(Some(ACME))),
        // A bare gate would call that room by now, and this is not over.
        looks(901, 10, limit("6299")),
        {"args": ["status"], "expect": {"exit": 10, "out": [
            "paused: checkpoint and wait for the reset (Wed 11:00 AM)"]}},
        looks(1201, 10, held(Some(ACME))),
        // It fell below where it paused, and there is nothing beneath any more.
        looks(1501, 10, held(None)),
        looks(1801, 0, json!({"status": "go", "go_until": "2026-01-14T09:31:01Z"})),
    ]);
    is_as_told("looked", &inside(), &world, &changes, &steps);
    let steps = json!([
        gate,
        {"args": ["wait"], "expect": {"exit": 0, "took": 1800, "out": [
            "pace: waiting by the gate's settings (--model auto).",
            "pace: paused — waiting for room: a switch to a login with room, or the reset (Wed \
             11:00 AM)…",
            WAITS,
            "pace: paused — waiting for room: a switch to a login with room, or the reset (Wed \
             11:00 AM)…",
            WAITS,
            SPARE_AGAIN,
        ]}},
    ]);
    is_as_told("waited", &inside(), &world, &changes, &steps);
}

/// H2: the switcher says it for one login. Somebody changes to another by hand, and it writes
/// that a minute later: until it does, what it wrote is no word of the login that this is on.
#[test]
fn a_switch_by_hand_is_held_until_the_heartbeat_is_of_the_new_login() {
    let world = named(on(ACME, 40), beat(ACME, json!(true)));
    let changes = json!([
        {"at": 100, "world": on(GLOBEX, 10)},
        {"at": 160, "world": {"switcher": beat(GLOBEX, json!(false))}},
        {"at": 900, "world": {"switcher": beat(GLOBEX, json!(true))}},
    ]);
    let steps = json!([
        {"args": GATE, "expect": {"exit": 0}},
        // It moved: the go that is on file is of the login before, and the answer to now is no.
        {"at": 101, "args": ["status"], "expect": {"exit": 10}},
        {"at": 110, "args": GATE, "expect": {"exit": 10, "out": [PAUSE], "verdict": held(None)}},
        {"at": 161, "args": hold_of(GATE), "expect": {"exit": 10, "out": [PAUSE]}},
        {"at": 700, "args": ["status"], "expect": {"exit": 10}},
        {"at": 901, "args": ["status"], "expect": {"exit": 0}},
        {"args": GATE, "expect": {"exit": 0}},
    ]);
    let mut steps = steps;
    steps[1]["expect"]["err"] = json!(["pace: the login moved to glob0002 — re-gated."]);
    steps[5]["expect"]["err"] = json!(["pace: a wait for spare capacity is over — re-gated."]);
    is_as_told("by-hand", &inside(), &world, &changes, &steps);
    let steps = json!([
        {"at": 101, "args": ["wait"], "expect": {"exit": 0, "took": 810, "out": [WAITS, SPARE_AGAIN]}},
    ]);
    is_as_told("by-hand-waited", &inside(), &world, &changes, &steps);
}

/// A3: the machine and the heartbeat agree on the new login, and what is read is still the
/// limits of the one before, which had room. That is no room of the new one.
#[test]
fn it_is_held_while_the_limits_are_still_those_of_the_login_before() {
    let world = named(on(ACME, 40), beat(ACME, json!(true)));
    let moved = json!({"default_login": {"account": GLOBEX, "changed_ago": 0},
        "switcher": beat(GLOBEX, json!(true))});
    let changes = json!([
        {"at": 100, "world": moved},
        {"at": 300, "world": on(GLOBEX, 10)},
    ]);
    let steps = json!([
        {"at": 101, "args": GATE, "expect": {"exit": 10, "took": 5, "out": [PAUSE]}},
        {"args": ["status"], "expect": {"exit": 10}},
        {"at": 200, "args": ["wait", "--until-pause"], "expect": {"exit": 10}},
        {"at": 210, "args": hold_of(GATE), "expect": {"exit": 10, "out": [PAUSE]}},
        {"at": 301, "args": GATE, "expect": {"exit": 0}},
    ]);
    is_as_told("behind", &inside(), &world, &changes, &steps);
    let steps = json!([
        {"at": 101, "args": ["wait"], "expect": {"exit": 0, "took": 210, "out": [WAITS, SPARE_AGAIN]}},
    ]);
    is_as_told("behind-waited", &inside(), &world, &changes, &steps);
    // Limits come with the answers to requests, and where all work waits nobody makes one. Ten
    // minutes after the switch it goes on by what is known, as everybody does after one.
    let changes = json!([{"at": 100, "world": moved}]);
    let steps = json!([
        {"at": 101, "args": ["wait"], "expect": {"exit": 0, "took": 600, "out": [WAITS, SPARE_AGAIN]}},
        {"args": GATE, "expect": {"exit": 0}},
    ]);
    is_as_told("never-read", &inside(), &world, &changes, &steps);
}

/// H2: a session that keeps a login of its own is not the one that the switcher moves. It is held
/// unless that is the very login that the switcher speaks of; and one whose login nobody knows
/// yet says that it is new, as only its first request can tell.
#[test]
fn a_session_with_a_login_of_its_own_is_held_unless_it_is_the_one_spoken_of() {
    let with = |args: Value, env: Value, more: Value, spare: bool| {
        let env = and(inside(), env);
        let world = and(named(on(ACME, 12), beat(ACME, json!(spare))), more);
        let steps = json!([{"args": args, "expect": {"state_file": true}}]);
        let case = json!({"name": "pinned", "env": env, "world": world, "steps": steps});
        let came = came_of(&case).remove(0);
        let is_new = came["state_file"]
            .to_string()
            .contains("\\\"newSession\\\": true");
        (came["exit"].as_u64().unwrap(), is_new)
    };
    let plain = || json!(["gate"]);
    let none = || json!({});
    assert_eq!(with(plain(), none(), none(), true), (0, false));
    let flag = |account: &str| json!(["gate", "--account", account]);
    let both = json!({"readings": [
        reading(ACME, &short_limit(), 12, 3000, json!({})),
        reading(GLOBEX, &short_limit(), 12, 3000, json!({})),
    ]});
    assert_eq!(
        with(flag("acme0001"), none(), both.clone(), true),
        (0, false)
    );
    assert_eq!(
        with(flag("glob0002"), none(), both.clone(), true),
        (10, false)
    );
    assert_eq!(
        with(
            plain(),
            json!({"PACE_ACCOUNT": "glob0002"}),
            both.clone(),
            true
        ),
        (10, false)
    );
    // The login of the session, as its answers told.
    let of = |account: &str| {
        and(
            both.clone(),
            json!({"session": {"account": account, "model": "opus"}}),
        )
    };
    assert_eq!(with(plain(), none(), of(ACME), true), (0, false));
    assert_eq!(with(plain(), none(), of(GLOBEX), true), (10, false));
    // A folder of Claude's own.
    let folder = || json!({"CLAUDE_CONFIG_DIR": "/side"});
    let profile = |account: &str| json!({"profiles": {"/side": account}});
    assert_eq!(with(plain(), folder(), profile(ACME), true), (0, false));
    assert_eq!(with(plain(), folder(), profile(GLOBEX), true).0, 10);
    // Nobody heard of its login, nor of the session.
    let new = || json!({"session": null});
    assert_eq!(with(plain(), folder(), new(), true), (10, true));
    let own = || json!({"PACE_OWN_LOGIN": "1"});
    assert_eq!(with(plain(), own(), new(), true), (10, true));
    // Its first request would tell, and there is nothing for it to run on.
    assert_eq!(with(plain(), own(), new(), false), (10, false));
    // One that worked before, and its login is still unknown.
    assert_eq!(with(plain(), own(), none(), true), (10, false));
}

/// Somebody takes the folder away during a hold, and it ends at the next look. Where nobody can
/// say which folders there are, it is as it was.
#[test]
fn a_folder_that_is_taken_away_is_held_no_longer() {
    let world = named(on(ACME, 12), beat(ACME, json!(false)));
    let changes = json!([
        {"at": 100, "world": {"spare": null}},
        {"at": 5000, "world": {"spare": {"folders": []}}},
    ]);
    let steps = json!([
        {"args": GATE, "expect": {"exit": 10}},
        {"at": 200, "args": hold_of(GATE), "expect": {"exit": 10, "out": [PAUSE]}},
        {"at": 1000, "args": GATE, "expect": {"exit": 10, "out": [PAUSE]}},
        {"at": 5001, "args": ["status"], "expect": {"exit": 0,
            "err": ["pace: the verdict was 66m old — re-gated."]}},
        {"args": hold_of(GATE), "expect": {"exit": 0, "verdict":
            {"status": "go", "go_until": "2026-01-14T10:38:21Z"}}},
    ]);
    is_as_told("taken-away", &inside(), &world, &changes, &steps);
    let steps = json!([
        {"args": GATE, "expect": {"exit": 10}},
        {"args": ["wait"], "expect": {"exit": 0, "took": 5010, "out": [
            BY_ITS_SETTINGS,
            WAITS,
            "pace: work in this folder waits for no spare capacity any more. Resume.",
        ]}},
    ]);
    is_as_told("taken-away-waited", &inside(), &world, &changes, &steps);
}

/// H1: with no daemon and no store that can be read, the settings file has the folders, and nobody
/// can look where the session began. One that was known by that is as it was at the last look,
/// whatever it says of itself now; one that nobody knew goes by what it says.
#[test]
fn a_session_that_its_transcript_named_stays_named_while_nobody_can_look() {
    let folders = json!(["/w/acme"]);
    let known = |began: &str| json!({"folders": folders, "began_in": began});
    let gone = json!({"folders": folders, "by_file": true});
    let says_nothing = json!({"CLAUDE_CODE_SESSION_ID": "s-acme"});
    let says_another = and(says_nothing.clone(), json!({"PACE_FOLDER": "/w/globex"}));
    for (nth, env) in [says_nothing, says_another].iter().enumerate() {
        for spare in [false, true] {
            let world = named(on(ACME, 12), beat(ACME, json!(spare)));
            let world = and(world, json!({"spare": known("/w/acme/app")}));
            let changes = json!([
                {"at": 100, "world": {"pacer": "off", "spare": gone,
                    "switcher": beat(ACME, json!(false))}},
                {"at": 5000, "world": {"pacer": null, "spare": known("/w/acme/app"),
                    "switcher": beat(ACME, json!(true))}},
            ]);
            // Held, or let go on spare capacity that is gone since.
            let steps = json!([
                {"args": GATE, "expect": {"exit": if spare { 0 } else { 10 }}},
                {"at": 200, "args": GATE, "expect": {"exit": 10, "took": 3, "verdict": held(None)}},
                {"at": 300, "args": hold_of(GATE),
                    "expect": {"exit": 10, "took": 3, "verdict": held(None)}},
                {"args": ["wait"], "expect": {"exit": 0, "took": 4698, "out": [
                    BY_ITS_SETTINGS,
                    WAITS,
                    SPARE_AGAIN,
                ]}},
            ]);
            is_as_told(
                &format!("gone-{nth}-{spare}"),
                env,
                &world,
                &changes,
                &steps,
            );
        }
        let world = named(on(ACME, 12), beat(ACME, json!(false)));
        let world = and(world, json!({"spare": known("/w/globex")}));
        let changes = json!([{"at": 100, "world": {"pacer": "off", "spare": gone}}]);
        let steps = json!([
            {"args": GATE, "expect": {"exit": 0}},
            {"at": 200, "args": GATE, "expect": {"exit": 2, "took": 3}},
        ]);
        is_as_told(&format!("beside-{nth}"), env, &world, &changes, &steps);
    }
}

/// H1: an agent's shell goes through a named folder while neither a daemon nor the store can be
/// read. A session goes by its verdict on file then, and one with none by what it says of itself:
/// it hears what it would if nobody had named a folder.
#[test]
fn a_shell_in_a_named_folder_holds_no_session_while_nobody_can_look() {
    let says_nothing = json!({"CLAUDE_CODE_SESSION_ID": "s-acme"});
    let says_another = and(says_nothing.clone(), json!({"PACE_FOLDER": "/w/globex"}));
    let gone = |folders: &Value| {
        json!({"pacer": "off", "started_in": "/w/acme/src",
            "spare": {"folders": folders, "by_file": true}})
    };
    let world = named(on(ACME, 12), beat(ACME, json!(false)));
    let is_as_ever = |name: &str, env: &Value, folders: Value| {
        // A verdict of before, then the `unknown` of the first look without Pacer.
        let began = json!({"spare": {"folders": folders, "began_in": "/w/globex"}});
        let changes = json!([{"at": 100, "world": gone(&folders)}]);
        let steps = json!([
            {"args": GATE, "expect": {"exit": 0}},
            {"at": 200, "args": GATE, "expect": {"exit": 2, "took": 3}},
            {"at": 300, "args": hold_of(GATE), "expect": {"exit": 2, "took": 3}},
            {"at": 400, "args": ["status"], "expect": {"exit": 3, "took": 3,
                "err": ["pace: the verdict was 1m old — re-gated."]}},
        ]);
        let before = and(world.clone(), began);
        is_as_told(&format!("shell-{name}"), env, &before, &changes, &steps);
        let steps = json!([{"args": GATE, "expect": {"exit": 2, "took": 3}}]);
        let now = and(world.clone(), gone(&folders));
        is_as_told(&format!("new-{name}"), env, &now, &json!([]), &steps);
    };
    for env in [says_nothing, says_another] {
        is_as_ever("nobody", &env, json!([]));
        is_as_ever("named", &env, json!(["/w/acme"]));
    }
    // What says that it is in there waits, and so does a command of no session.
    let steps = json!([{"args": GATE, "expect": {"exit": 10, "took": 3}}]);
    let now = and(world.clone(), gone(&json!(["/w/acme"])));
    for (nth, env) in [inside(), json!({})].iter().enumerate() {
        is_as_told(&format!("in-{nth}"), env, &now, &json!([]), &steps);
    }
}

/// H5 and H7: a go is good for a minute, and one on file is over the moment that nobody has a
/// reserve. A hold on file is over when it need not wait.
#[test]
fn a_verdict_on_file_is_over_once_there_is_spare_or_none() {
    let world = named(on(ACME, 12), beat(ACME, json!(true)));
    let changes = json!([
        {"at": 10, "world": {"switcher": beat(ACME, json!(false))}},
        {"at": 700, "world": {"switcher": beat(ACME, json!(true))}},
    ]);
    let read = ["status", "--no-refresh"];
    let steps = json!([
        {"args": GATE, "expect": {"exit": 0, "verdict": {"status": "go", "go_until": "2026-01-14T09:01:00Z"}}},
        {"args": read, "expect": {"exit": 0, "out": ["go (until 09:01Z)"]}},
        {"at": 10, "args": read, "expect": {"exit": 3, "out": [
            "stale: there is no spare capacity on another login now; re-gate."]}},
        {"args": ["status"], "expect": {"exit": 10, "err": ["pace: a wait for spare capacity began — re-gated."]}},
        {"at": 600, "args": read, "expect": {"exit": 10}},
        {"at": 701, "args": read, "expect": {"exit": 3, "out": [
            "stale: this work waits for no spare capacity any more; re-gate."]}},
        {"args": ["status"], "expect": {"exit": 0, "err": ["pace: a wait for spare capacity is over — re-gated."]}},
    ]);
    is_as_told("over", &inside(), &world, &changes, &steps);
}

/// What other programs read of the file: a hold is of no login, as a switcher that reads the
/// pauses must not take the login in use for one at its limit; and what the limits have meanwhile
/// is there too.
#[test]
fn a_hold_on_file_names_no_login_and_the_limit_beneath_it() {
    let world = named(on(ACME, 97), beat(ACME, json!(false)));
    let steps = json!([{"args": GATE, "expect": {"state_file": true}}]);
    let case = json!({"name": "file", "env": inside(), "world": world, "steps": steps});
    let came = came_of(&case).remove(0);
    let text: Vec<_> = came["state_file"].as_array().unwrap().iter().collect();
    let text: String = text.iter().map(|line| line.as_str().unwrap()).collect();
    let read: Value = serde_json::from_str(&text).unwrap();
    let expected = json!({"status": "paused", "tripWindow": "spare capacity", "tripIdentity": "spare",
        "tripAccount": "", "usedPercent": null, "tripLimit": null, "resetsInSeconds": 604_800,
        "account": "", "switch": "none", "waitsFor": "spare",
        "spareFile": "~/.claude/pace/rotation.json", "heldWindow": "5h",
        "heldIdentity": short_limit(), "heldAccount": ACME, "heldPercent": 97, "heldLimit": 95,
        "heldResetsAt": "2026-01-14T09:50:00Z",
        "note": "work in this folder waits until there is spare capacity on another login"});
    for (key, value) in expected.as_object().unwrap() {
        assert_eq!(&read[key], value, "{key}");
        assert_eq!(&read["verdicts"]["opus"][key], value, "{key}");
    }
    assert_eq!(read.get("roomFile"), None);
}
