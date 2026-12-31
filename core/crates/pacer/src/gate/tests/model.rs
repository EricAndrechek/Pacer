//! What a gate goes by while no request of now tells what the session runs (W4): it was quiet, or
//! the daemon has just begun, and the request that asks is stored seconds later.

use serde_json::{Value, json};

use super::plain::{long_limit, reading, short_limit};
use super::world::{came_of, exact_differences};

pub(super) const ACME: &str = "acme0001-main";
pub(super) const GLOBEX: &str = "glob0002-side";
pub(super) const OPUS: &str = "claude-opus-5-5";
pub(super) const FABLE: &str = "claude-fable-5-1";
pub(super) const HAIKU: &str = "claude-haiku-5-5";

/// The limits of `account`: how full its short one and Fable's own are.
pub(super) fn limits(account: &str, short: i64, fable: i64) -> Value {
    json!([
        reading(account, &short_limit(), short, 6000, json!({})),
        reading(account, &long_limit(), 32, 320_000, json!({})),
        reading(account, "weekly_scoped|Fable|", fable, 14_000, json!({})),
    ])
}

/// The session, with what is known of its models.
pub(super) fn session(models: Value) -> Value {
    let mut it = json!({"account": ACME, "account_since_ago": 9000});
    let about = models.as_object().unwrap().clone();
    it.as_object_mut().unwrap().extend(about);
    it
}

/// It was quiet, and its own thread was on this when it was last seen.
pub(super) fn quiet(model: &str) -> Value {
    session(json!({"last_model": model}))
}

/// So it is while its helpers are at work.
fn quiet_beside(helpers: &[&str], model: &str) -> Value {
    session(json!({"last_model": model, "models": helpers}))
}

fn runs(models: &[&str]) -> Value {
    session(json!({"models": models}))
}

pub(super) fn change(at: i64, world: Value) -> Value {
    json!({"at": at, "world": world})
}

/// The request that asks is stored, so many seconds from the start.
fn stored(at: i64, model: &str) -> Value {
    change(at, json!({"session": runs(&[model])}))
}

/// Fable's own limit is full, and the others have room, unless `world` says otherwise.
pub(super) fn case(name: &str, world: Value, changes: Value, steps: Value) -> Value {
    let mut all = json!({"readings": limits(ACME, 40, 99)});
    let more = world.as_object().unwrap().clone();
    all.as_object_mut().unwrap().extend(more);
    json!({
        "name": name,
        "env": {"CLAUDE_CODE_SESSION_ID": "s-acme", "PACE_FOLDER": "/w/acme/app"},
        "world": all, "changes": changes, "steps": steps,
    })
}

pub(super) fn is_as_told(name: &str, world: Value, changes: Value, steps: Value) {
    let wrong = exact_differences(&case(name, world, changes, steps));
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// One gate of a session that is as `of` says.
fn gate(name: &str, of: Value, changes: Value, expect: Value) {
    let steps = json!([{"args": ["gate"], "expect": expect}]);
    is_as_told(name, json!({"session": of}), changes, steps);
}

fn go(model: &str) -> String {
    format!("pace: GO. ({model})")
}

const PAUSED: &str = "pace: PAUSE — this login is at its limit until Wed 12:53 PM. Checkpoint, then \
                      run `pacer wait` in the background: it resumes then.";
pub(super) const LAST_OPUS: &str = "model claude-opus-5-5, the last one this session was seen on";
pub(super) const LAST_FABLE: &str = "model claude-fable-5-1, the last one this session was seen on";
pub(super) const NOW_OPUS: &str = "model claude-opus-5-5, found from the session";
pub(super) const NOW_FABLE: &str = "model claude-fable-5-1, found from the session";
pub(super) const UNKNOWN: &str = "model not known, so every limit counts";

pub(super) fn paused(model: &str) -> String {
    format!("{PAUSED} ({model})")
}

/// Its own limit has room, and Fable's is no business of its. The request that asks can be of
/// another model by now, so it is looked for, and the go stands for a minute.
#[test]
fn a_quiet_session_goes_by_the_model_that_it_was_last_seen_on() {
    let steps = json!([
        {"args": ["gate"], "expect": {
            "exit": 0, "out": [go(LAST_OPUS)], "took": 6,
            "verdict": {"status": "go", "go_until": "2026-01-14T09:01:06Z"}
        }},
        {"args": ["status"], "expect": {"exit": 0, "out": ["go (until 09:01Z)"]}},
    ]);
    let world = json!({"session": quiet(OPUS)});
    is_as_told("last-seen-on-another", world, json!([]), steps);
    let expect = json!({"exit": 10, "out": [paused(LAST_FABLE)], "took": 6});
    gate("last-seen-on-it", quiet(FABLE), json!([]), expect);
}

/// Where the answer is the same for every model, nobody waits to hear which one asks.
#[test]
fn a_request_is_looked_for_only_where_the_answer_hangs_on_it() {
    let of = |short: i64, fable: i64| json!({"session": quiet(OPUS), "readings": limits(ACME, short, fable)});
    let steps = json!([{"args": ["gate"], "expect": {
        "exit": 0, "out": [go(LAST_OPUS)],
        "verdict": {"status": "go", "go_until": "2026-01-14T09:01:00Z"},
    }}]);
    is_as_told("all-with-room", of(40, 50), json!([]), steps);
    let line = paused(LAST_OPUS).replace("12:53 PM", "10:40 AM");
    let steps = json!([{"args": ["gate"], "expect": {"exit": 10, "out": [line]}}]);
    is_as_told("full-for-all", of(99, 99), json!([]), steps);
}

/// Somebody chose another model while it was quiet, and the request that asks tells it.
#[test]
fn a_model_that_was_chosen_since_is_found_before_the_answer() {
    let expect = json!({"exit": 10, "out": [paused(NOW_FABLE)], "took": 3});
    gate(
        "changed-to-it",
        quiet(OPUS),
        json!([stored(3, FABLE)]),
        expect,
    );
    // That one is known then, and its go stands as long as any.
    let expect = json!({
        "exit": 0, "out": [go(NOW_OPUS)], "took": 3,
        "verdict": {"status": "go", "go_until": "2026-01-14T09:15:03Z"},
    });
    gate(
        "changed-from-it",
        quiet(FABLE),
        json!([stored(3, OPUS)]),
        expect,
    );
}

/// What its helpers run says nothing of the session, which waits for a tool meanwhile.
#[test]
fn the_last_model_goes_before_what_helpers_run() {
    for helpers in [&[HAIKU][..], &[FABLE], &[HAIKU, FABLE]] {
        let of = |model: &str| quiet_beside(helpers, model);
        let expect = json!({
            "exit": 0, "out": [go(LAST_OPUS)], "took": 6,
            "verdict": {"status": "go", "go_until": "2026-01-14T09:01:06Z"},
        });
        gate("beside-helpers", of(OPUS), json!([]), expect);
        let expect = json!({"exit": 10, "out": [paused(LAST_FABLE)], "took": 6});
        gate("full-beside-helpers", of(FABLE), json!([]), expect);
        let expect = json!({"exit": 10, "out": [paused(NOW_FABLE)], "took": 3});
        gate(
            "chosen-beside-helpers",
            of(OPUS),
            json!([stored(3, FABLE)]),
            expect,
        );
    }
}

/// As it was before anybody knew of a last one, and at once: nothing says that a request is on its
/// way.
#[test]
fn every_limit_counts_for_a_session_that_was_never_seen() {
    let expect = json!({"exit": 10, "out": [paused(UNKNOWN)]});
    gate(
        "never-seen",
        session(json!({})),
        json!([stored(3, OPUS)]),
        expect,
    );
}

/// The login moved, and what is read is still of the one before (A3). Both looks share their time,
/// and the note of the one stays when the other ends.
#[test]
fn a_look_for_the_request_and_one_for_the_login_are_one() {
    let moved = " (the login moved to glob0002 moments ago and Pacer's data still says acme0001; \
                 judged on that, re-gating within a minute)";
    let world = || {
        json!({
            "session": quiet(OPUS),
            "default_login": {"account": GLOBEX, "changed_ago": 2},
        })
    };
    let step = |line: String, took: f64, until: &str| {
        let took = match took.fract() == 0.0 {
            true => json!(took as i64),
            false => json!(took),
        };
        json!([{"args": ["gate"], "expect": {
            "exit": 0, "out": [line], "took": took, "verdict": {"status": "go", "go_until": until},
        }}])
    };
    let line = |model: &str| format!("{}{moved}", go(model));
    // Neither is told.
    let steps = step(line(LAST_OPUS), 6.0, "2026-01-14T09:01:06Z");
    is_as_told("neither", world(), json!([]), steps);
    // The request, and the login has its own five seconds.
    let steps = step(line(NOW_OPUS), 5.0, "2026-01-14T09:01:05Z");
    is_as_told("the-request", world(), json!([stored(2, OPUS)]), steps);
    // The login, and the request has its six.
    let there = |models: Value| {
        let mut it = session(models);
        it["account"] = json!(GLOBEX);
        it
    };
    let read = change(
        2,
        json!({
            "session": there(json!({"last_model": OPUS})), "readings": limits(GLOBEX, 40, 99),
        }),
    );
    let steps = step(go(LAST_OPUS), 6.0, "2026-01-14T09:01:06Z");
    is_as_told("the-login", world(), json!([read.clone()]), steps);
    let both = change(4, json!({"session": there(json!({"models": [OPUS]}))}));
    let steps = step(go(NOW_OPUS), 4.0, "2026-01-14T09:15:04Z");
    is_as_told("both", world(), json!([read, both]), steps);
    // It moved during the look, and the go is as short as after any other move.
    let now = json!({"default_login": {"account": GLOBEX, "changed_ago": 0}});
    let steps = step(line(LAST_OPUS), 6.0, "2026-01-14T09:01:06Z");
    let still = json!({"session": quiet(OPUS)});
    is_as_told("meanwhile", still, json!([change(4, now)]), steps);
}

/// The spare capacity that work in this folder may use can be gone after the look (H5).
#[test]
fn spare_capacity_is_asked_for_again_after_the_look() {
    let beat = |spare: bool| {
        json!({
            "active": &ACME[..8], "holding": true, "running": true, "targets": [], "spare": spare
        })
    };
    let world = json!({
        "session": quiet(OPUS), "switcher": beat(true),
        "default_login": {"account": ACME, "changed_ago": 90_000},
        "spare": {"folders": ["/w/acme"]},
    });
    let steps = json!([{"args": ["gate"], "expect": {"exit": 10, "took": 6, "out": [
        "pace: PAUSE — work in this folder waits until there is spare capacity on another login. \
         Checkpoint, then run `pacer wait` in the background: it resumes then."
    ]}}]);
    let gone = json!([change(3, json!({"switcher": beat(false)}))]);
    is_as_told("spare-gone", world.clone(), gone, steps);
    let steps = json!([{"args": ["gate"], "expect": {
        "exit": 0, "took": 6, "out": [format!(
            "{} (work in this folder runs only while there is spare capacity on another login)",
            go(LAST_OPUS),
        )],
    }}]);
    is_as_told("spare-still", world, json!([]), steps);
}

#[test]
fn the_look_ends_with_what_is_known_when_pacer_answers_no_more() {
    let off = || json!([change(2, json!({"pacer": "off"}))]);
    let expect = json!({
        "exit": 0, "out": [go(LAST_OPUS)], "took": 2,
        "verdict": {"status": "go", "go_until": "2026-01-14T09:01:02Z"},
    });
    gate("off-and-go", quiet(OPUS), off(), expect);
    let expect = json!({"exit": 10, "out": [paused(LAST_FABLE)], "took": 2});
    gate("off-and-paused", quiet(FABLE), off(), expect);
    // The daemon ended, and the store is read without it: nobody can say there what it ran last.
    let gone = json!([change(2, json!({"session": session(json!({}))}))]);
    let expect = json!({"exit": 0, "out": [go(LAST_OPUS)], "took": 2});
    gate("only-the-store", quiet(OPUS), gone, expect);
}

/// Whoever reads the same verdict waits three seconds for the one who judges anew (S5).
#[test]
fn a_status_that_judges_anew_goes_by_the_last_model_and_looks_for_no_request() {
    let steps = json!([
        {"args": ["gate"], "expect": {"exit": 0, "took": 6}},
        {"at": 100, "args": ["status"], "expect": {
            "exit": 0, "out": ["go (until 09:02Z)"], "reads": 1,
            "err": ["pace: the go verdict ran out at 09:01Z — re-gated."],
            "verdict": {"status": "go", "go_until": "2026-01-14T09:02:40Z"},
        }},
    ]);
    let world = json!({"session": quiet(OPUS)});
    is_as_told("status-anew", world, json!([]), steps);
}

// What goes by the last model nowhere, and so is what it was before there was one: each case comes
// out the same where nobody says what the session was last seen on.

fn is_as_without_it(name: &str, world: &Value, changes: &Value, steps: &Value) {
    let without = |of: &Value| {
        let mut of = of.clone();
        // Not by its index, which would add a session that is nobody's.
        if let Some(session) = of.get_mut("session") {
            session.as_object_mut().unwrap().remove("last_model");
        }
        of
    };
    let mut before = changes.clone();
    for change in before.as_array_mut().unwrap() {
        change["world"] = without(&change["world"]);
    }
    let play = |world: Value, changes: Value| {
        let mut case = case(name, world, changes, steps.clone());
        case["parent_ends_at"] = json!(3000);
        came_of(&case)
    };
    let came = play(world.clone(), changes.clone());
    assert_eq!(came, play(without(world), before), "{name}");
}

/// What can happen within an hour to a session that was last seen on `last`, with `helpers` at work.
fn courses(last: &str, helpers: &[&str]) -> Vec<(&'static str, Value, Value)> {
    let limits = |account: &str, short: i64, fable: i64| {
        let mut limits = limits(account, short, fable);
        limits[0]["resets_in"] = json!(900);
        limits[2]["resets_in"] = json!(1800);
        limits
    };
    let still = json!({"session": quiet_beside(helpers, last), "readings": limits(ACME, 40, 99)});
    let moved = json!({
        "session": quiet_beside(helpers, last), "readings": limits(ACME, 40, 99),
        "default_login": {"account": GLOBEX, "changed_ago": 2},
    });
    let mut there = quiet_beside(helpers, last);
    there["account"] = json!(GLOBEX);
    let there = |fable| json!({"session": there, "readings": limits(GLOBEX, 40, fable)});
    let filled = json!({"readings": limits(ACME, 99, 99)});
    let with_room = json!({
        "session": quiet_beside(helpers, last), "readings": limits(ACME, 40, 50),
    });
    vec![
        ("nothing", still.clone(), json!([])),
        ("told-soon", still.clone(), json!([stored(2, OPUS)])),
        ("told-late", still.clone(), json!([stored(400, OPUS)])),
        ("told-to-be-it", still.clone(), json!([stored(9, FABLE)])),
        ("filled", still.clone(), json!([change(500, filled)])),
        (
            "filled-later",
            with_room,
            json!([change(500, json!({"readings": limits(ACME, 40, 99)}))]),
        ),
        (
            "moves-later",
            still.clone(),
            json!([
                change(
                    30,
                    json!({"default_login": {"account": GLOBEX, "changed_ago": 0}})
                ),
                change(50, there(20)),
            ]),
        ),
        ("moved", moved.clone(), json!([])),
        (
            "moved-to-room",
            moved.clone(),
            json!([change(3, there(20))]),
        ),
        ("moved-to-none", moved, json!([change(3, there(99))])),
    ]
}

/// With helpers at work only where no status is among the steps: one that judges anew is a gate,
/// and that goes by the session's own.
fn each_course_is_as_without_it(what: &str, steps: &Value) {
    let mut steps_of = steps.as_array().unwrap().iter();
    let has_status = steps_of.any(|step| step["args"][0] == "status");
    let alone = [(OPUS, &[][..]), (FABLE, &[])];
    let beside = [
        (OPUS, &[FABLE][..]),
        (FABLE, &[OPUS]),
        (FABLE, &[HAIKU, FABLE]),
    ];
    let beside = beside.into_iter().filter(|_| !has_status);
    for (last, helpers) in alone.into_iter().chain(beside) {
        for (name, world, changes) in courses(last, helpers) {
            let name = format!("{what} {name} {last} beside {helpers:?}");
            is_as_without_it(&name, &world, &changes, steps);
        }
    }
}

/// Of a session whose requests do not say whether they are its own, every wait judges by what runs
/// now, whichever way it is asked, and with a pause on file or without. By its own thread's last
/// one, where that is known: `own.rs`.
#[test]
fn no_wait_goes_by_a_last_model_that_can_be_a_subagents() {
    for how in [
        &[][..],
        &["--max-wait", "600"],
        &["--until-pause"],
        &["--through-next-pause"],
    ] {
        let wait = [&["wait", "--interval", "60", "--end-with-parent"], how].concat();
        let steps = json!([{"args": wait}, {"args": ["wait", "--end-with-parent"]}]);
        each_course_is_as_without_it(&wait.join(" "), &steps);
        // By the pause that a gate of the same settings wrote.
        let steps = json!([{"args": ["gate", "--hold"]}, {"at": 5, "args": wait}]);
        each_course_is_as_without_it(&format!("held, {}", wait.join(" ")), &steps);
    }
}

/// `gate --hold` is one look of such a wait, and the two agree (T2).
#[test]
fn a_gate_that_holds_goes_by_the_last_model_no_more_than_the_wait() {
    let hold = ["gate", "--hold"];
    let mut steps = json!([
        {"args": hold}, {"at": 60, "args": hold}, {"at": 900, "args": hold}, {"args": ["status"]},
    ]);
    each_course_is_as_without_it("hold", &steps);
    steps.as_array_mut().unwrap().pop();
    each_course_is_as_without_it("hold alone", &steps);
    // As a status does that finds the login moved since the pause (S3).
    let steps = json!([{"args": hold}, {"at": 40, "args": ["status"]}]);
    each_course_is_as_without_it("status after a switch", &steps);
    let named = ["gate", "--hold", "--model", "opus"];
    let steps = json!([{"args": named}, {"at": 60, "args": named}]);
    each_course_is_as_without_it("hold by name", &steps);
    let steps = json!([{"args": hold, "expect": {"exit": 10, "out": [paused(UNKNOWN)]}}]);
    let world = json!({"session": quiet(OPUS)});
    is_as_told("hold-auto", world, json!([]), steps);
}

#[test]
fn a_model_or_a_window_that_is_named_is_judged_as_it_is() {
    for more in [
        ["--model", "opus"],
        ["--model", "fable"],
        ["--model", "all"],
        ["--window", "Fable"],
        ["--window", "5h"],
    ] {
        let args = [&["gate"], &more[..]].concat();
        // The second one judges anew, by the same settings.
        let status = |at: i64| json!({"at": at, "args": ["status"]});
        let steps = json!([{"args": args}, status(100), status(1000)]);
        each_course_is_as_without_it(&args.join(" "), &steps);
        each_course_is_as_without_it(&args.join(" "), &json!([{"args": args}]));
    }
    for reads in ["safecap", "report", "json", "accounts"] {
        each_course_is_as_without_it(reads, &json!([{"args": [reads]}]));
    }
    // Which has nothing left to judge by the model that it was last seen on.
    let steps = json!([{"args": ["gate", "--window", "Fable"], "expect": {
        "exit": 10, "out": [paused(UNKNOWN)],
    }}]);
    let world = json!({"session": quiet(OPUS)});
    is_as_told("a-window", world, json!([]), steps);
    let steps = json!([
        {"args": ["gate", "--model", "opus"], "expect": {"exit": 0, "out": ["pace: GO."],
            "verdict": {"status": "go", "go_until": "2026-01-14T09:15:00Z"}}},
        {"args": ["gate", "--model", "fable"], "expect": {"exit": 10, "out": [PAUSED]}},
    ]);
    let world = json!({"session": quiet(HAIKU)});
    is_as_told("a-name", world, json!([]), steps);
}
