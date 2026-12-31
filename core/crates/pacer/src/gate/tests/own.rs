//! A wait that nobody named a model to goes by the one that its session's own thread asked last
//! (W4), as it is at each of its looks. Fable's own limit is full in all of these, for hours, unless
//! they say otherwise.

use serde_json::{Value, json};

use super::model::{
    ACME, FABLE, GLOBEX, HAIKU, LAST_FABLE, NOW_FABLE, OPUS, UNKNOWN, case, change, is_as_told,
    limits, paused, session,
};
use super::world::came_of;

const UNTIL: [&str; 2] = ["wait", "--until-pause"];
const THROUGH: [&str; 2] = ["wait", "--through-next-pause"];
const RUNS_ANOTHER: &str = "pace: room is back — the session runs another model now. Resume.";
const RESET: &str = "pace: room is back — the limit reset. Resume.";
const REARM: &str = " Re-arm `pacer wait --through-next-pause` in the background.";

/// A request of its own of now is stored.
fn asks(model: &str) -> Value {
    session(json!({"models": [model], "own_model": model}))
}

/// Its own thread asked that last, long ago, and `helpers` ask now.
fn asked(model: &str, helpers: &[&str]) -> Value {
    session(json!({"models": helpers, "last_model": model, "own_model": model}))
}

fn becomes(at: i64, session: Value) -> Value {
    change(at, json!({"session": session}))
}

/// One command beside a daemon, of a session that is as `of` says first.
fn one(name: &str, of: Value, changes: Value, args: &[&str], expect: Value) {
    let world = json!({"session": of, "stores_requests": true});
    let steps = json!([{"args": args, "expect": expect}]);
    is_as_told(name, world, changes, steps);
}

fn over(line: &str) -> String {
    format!("{line}{REARM}")
}

/// `/model` to one whose limit is full, and to one whose limit is not.
#[test]
fn a_model_that_is_chosen_under_an_armed_wait_is_judged_from_its_next_request_on() {
    let to_fable = || json!([becomes(100, asks(FABLE)), becomes(200, asks(OPUS))]);
    let expect = json!({"exit": 10, "took": 105, "out": [paused(NOW_FABLE)]});
    one("to-a-full-one", asks(OPUS), to_fable(), &UNTIL, expect);
    let expect = json!({"exit": 0, "took": 210, "out": [over(RUNS_ANOTHER)]});
    one("there-and-back", asks(OPUS), to_fable(), &THROUGH, expect);

    // Fable fills once nobody of the session's own runs it any more.
    let with_room = json!({
        "session": asks(FABLE), "stores_requests": true, "readings": limits(ACME, 40, 50),
    });
    let changes = json!([
        becomes(100, asks(OPUS)),
        change(200, json!({"readings": limits(ACME, 40, 99)})),
        change(400, json!({"readings": limits(ACME, 99, 99)})),
    ]);
    for how in [UNTIL, THROUGH] {
        let took = if how == UNTIL { 405 } else { 6405 };
        let steps =
            json!([{"args": how, "expect": {"exit": if how == UNTIL {10} else {0}, "took": took}}]);
        is_as_told("from-a-full-one", with_room.clone(), changes.clone(), steps);
    }
}

#[test]
fn a_model_that_is_chosen_while_paused_ends_a_pause_that_is_not_its_own() {
    let waits = "pace: paused — waiting for room: a switch to a login with room, or the reset \
                 (Wed 12:53 PM)…";
    let to_opus = json!([becomes(100, asks(OPUS))]);
    let expect = json!({"exit": 0, "took": 105, "out": [waits, RUNS_ANOTHER]});
    one("to-one-with-room", asks(FABLE), to_opus, &["wait"], expect);
    // What stops every model holds on, and then the limit of the new one does.
    let world = json!({
        "session": asks(OPUS), "stores_requests": true, "readings": limits(ACME, 99, 99),
    });
    let changes = json!([becomes(100, asks(FABLE)), becomes(300, asked(FABLE, &[]))]);
    let steps = json!([{"args": ["wait"], "expect": {"exit": 0, "took": 14_001, "out": [
        "pace: paused — waiting for room: a switch to a login with room, or the reset (Wed 10:40 \
         AM)…", waits, RESET,
    ]}}]);
    is_as_told("to-a-full-one-while-paused", world, changes, steps);
}

/// The request that begins it is stored seconds later. Until then nobody knows the model.
#[test]
fn a_wait_that_begins_before_the_first_request_is_stored_looks_for_it() {
    let new = || session(json!({}));
    let stored = |model| {
        json!([
            becomes(3, asks(model)),
            change(60, json!({"readings": limits(ACME, 99, 99)}))
        ])
    };
    let expect = json!({"exit": 10, "took": 66});
    one("it-is-another", new(), stored(OPUS), &UNTIL, expect);
    let expect = json!({"exit": 10, "took": 6, "out": [paused(NOW_FABLE)]});
    one("it-is-the-full-one", new(), stored(FABLE), &UNTIL, expect);
    let expect = json!({"exit": 0, "took": 6, "out": []});
    one("plain", new(), stored(OPUS), &["wait"], expect);
    // It never comes: every limit counts, as before.
    let expect = json!({"exit": 10, "took": 6, "out": [paused(UNKNOWN)]});
    one("never", new(), json!([]), &UNTIL, expect);
    // Nor is it looked for where nobody would store it.
    let world = json!({"session": new()});
    let expect = json!({"exit": 10, "out": [paused(UNKNOWN)]});
    let steps = json!([{"args": UNTIL, "expect": expect}]);
    is_as_told("no-daemon", world, json!([]), steps);
    // Known since, it judges by that.
    let expect = json!({"exit": 0, "took": 111, "out": [over(RUNS_ANOTHER)]});
    let late = json!([becomes(100, asks(OPUS))]);
    one("late", new(), late, &THROUGH, expect);
}

/// Neither what they run nor their silence says which model the session's own thread has.
#[test]
fn subagents_say_nothing_of_the_model_of_a_wait() {
    // Its own has room, whatever they are stopped by.
    let expect = json!({"exit": 0, "took": 6, "out": []});
    one(
        "they-run-the-full-one",
        asked(OPUS, &[FABLE]),
        json!([]),
        &["wait"],
        expect,
    );
    let expect = json!({"exit": 10, "took": 6, "out": [paused(LAST_FABLE)]});
    one(
        "they-run-another",
        asked(FABLE, &[OPUS]),
        json!([]),
        &UNTIL,
        expect,
    );
    // Hours of them, while it is stopped and asks nothing.
    let hours = json!([
        becomes(500, asked(FABLE, &[OPUS])),
        becomes(5000, asked(FABLE, &[])),
        becomes(9000, asked(FABLE, &[HAIKU, OPUS])),
    ]);
    let expect = json!({"exit": 0, "took": 14_001, "out": [over(RESET)]});
    one("for-hours", asked(FABLE, &[]), hours, &THROUGH, expect);
}

/// A pause that stops every model is told at once, whoever asks.
#[test]
fn what_stops_every_model_waits_for_no_request() {
    for of in [asked(OPUS, &[]), asked(FABLE, &[OPUS]), session(json!({}))] {
        let world = json!({
            "session": of, "stores_requests": true, "readings": limits(ACME, 99, 99),
        });
        let steps = json!([{"args": UNTIL, "expect": {"exit": 10}}]);
        is_as_told("every", world, json!([]), steps);
    }
}

/// While no daemon stores what a session asks, the model is the one that was known.
#[test]
fn a_daemon_that_is_away_changes_no_model() {
    let away = |from: i64, back: Value| {
        json!([
            change(
                from,
                json!({"session": session(json!({})), "stores_requests": false})
            ),
            change(from + 40, json!({"session": back, "stores_requests": true})),
        ])
    };
    let expect = json!({"exit": 0, "took": 14_010, "out": [over(RESET)]});
    one(
        "paused",
        asks(FABLE),
        away(100, asked(FABLE, &[])),
        &THROUGH,
        expect,
    );
    let mut changes = away(100, asked(OPUS, &[]));
    let filled = change(300, json!({"readings": limits(ACME, 99, 99)}));
    changes.as_array_mut().unwrap().push(filled);
    let expect = json!({"exit": 10, "took": 300});
    one("armed", asks(OPUS), changes, &UNTIL, expect);
}

/// By what is known, as a gate does: a pause that was not told yet is not lost.
#[test]
fn a_wait_whose_look_ends_in_silence_holds_the_pause() {
    let silent = json!([change(2, json!({"pacer": "off"}))]);
    let expect = json!({"exit": 10, "took": 6, "out": [paused(LAST_FABLE)]});
    one("silent", asked(FABLE, &[]), silent, &UNTIL, expect);
}

/// The pause that a gate wrote for the model of before says nothing of the one of now, however far
/// off its reset is.
#[test]
fn a_pause_on_file_is_held_only_for_its_own_model() {
    let far = ["wait", "--max-wait", "600"];
    let gate = || json!({"args": ["gate"], "expect": {"exit": 10}});
    let expect = [
        (asks(OPUS), json!({"exit": 0})),
        (asked(OPUS, &[FABLE]), json!({"exit": 0, "took": 6})),
    ];
    for (then, expect) in expect {
        let world = json!({"session": asks(FABLE), "stores_requests": true});
        let steps = json!([gate(), {"at": 30, "args": far, "expect": expect}]);
        is_as_told("chosen-since", world, json!([becomes(20, then)]), steps);
    }
    let world = json!({"session": asks(FABLE), "stores_requests": true});
    let steps = json!([gate(), {"at": 30, "args": far, "expect": {"exit": 20}}]);
    is_as_told("the-same", world, json!([]), steps);
}

/// Both at once: the pause of the login and of the model that were left is over (A1).
#[test]
fn a_login_and_a_model_that_change_together_end_the_pause() {
    let there = |of: Value| {
        let mut of = of;
        of["account"] = json!(GLOBEX);
        of["account_since_ago"] = json!(0);
        of
    };
    let moves = json!({"default_login": {"account": GLOBEX, "changed_ago": 0}});
    let read = json!({"session": there(asks(OPUS)), "readings": limits(GLOBEX, 40, 99)});
    let mut both = moves.clone();
    both.as_object_mut()
        .unwrap()
        .extend(read.as_object().unwrap().clone());
    let switched = over("pace: room is back — switched to a login with room. Resume.");
    for (name, changes, took) in [
        ("one-look", json!([change(50, both)]), 60),
        (
            "limits-later",
            json!([change(50, moves), change(80, read)]),
            80,
        ),
    ] {
        let expect = json!({"exit": 0, "took": took, "out": [switched]});
        one(name, asks(FABLE), changes, &THROUGH, expect);
    }
}

/// Work that waits for spare capacity goes on once there is some, by the model of then: the pause
/// beneath was of the one before.
#[test]
fn a_pause_beneath_a_wait_for_spare_capacity_goes_with_its_model() {
    let beat = |spare: bool| json!({"active": &ACME[..8], "holding": true, "running": true, "targets": [], "spare": spare});
    for then in [asks(OPUS), asked(OPUS, &[FABLE])] {
        let world = json!({
            "session": asked(FABLE, &[]), "stores_requests": true,
            "default_login": {"account": ACME, "changed_ago": 90_000}, "switcher": beat(false), "spare": {"folders": ["/w/acme"]},
        });
        let changes = json!([
            becomes(4, then),
            change(3000, json!({"switcher": beat(true)}))
        ]);
        for how in [&["wait"], &THROUGH[..]] {
            let steps = json!([{"args": how, "expect": {"exit": 0, "took": 3006}}]);
            is_as_told("spare", world.clone(), changes.clone(), steps);
        }
    }
}

/// What somebody named stays, and so does what `gate --hold` and `status` go by.
#[test]
fn only_a_wait_that_names_nothing_goes_by_it() {
    let hold = ["gate", "--hold"];
    let steps = [
        json!([{"args": ["wait", "--model", "opus", "--max-wait", "600"]}]),
        json!([{"args": ["wait", "--model", "fable"]}]),
        json!([{"args": ["wait", "--model", "all"]}]),
        json!([{"args": ["wait", "--window", "Fable"]}]),
        json!([{"args": ["wait", "--until-pause", "--window", "Fable"]}]),
        json!([{"args": ["gate", "--model", "fable"]}, {"args": ["wait"]}]),
        json!([{"args": ["gate", "--window", "5h"]}, {"args": ["wait"]}]),
        json!([{"args": ["gate"]}, {"at": 90, "args": hold}, {"at": 200, "args": hold}]),
        json!([{"args": ["gate"]}, {"at": 200, "args": ["status"]}]),
    ];
    for steps in &steps {
        for (from, to) in [(OPUS, FABLE), (FABLE, OPUS)] {
            let all = |is_told: bool| {
                let told = |mut of: Value| {
                    if !is_told {
                        of.as_object_mut().unwrap().remove("own_model");
                    }
                    of
                };
                let first =
                    json!({"session": told(asked(from, &[to])), "stores_requests": is_told});
                let changes = json!([becomes(60, told(asks(from))), becomes(120, told(asks(to)))]);
                came_of(&case("named", first, changes, steps.clone()))
            };
            assert_eq!(all(true), all(false), "{from} to {to}: {steps}");
        }
    }
}
