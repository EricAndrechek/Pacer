//! What a session runs, asked while no request of now tells it (W4): it was quiet, or the daemon
//! has just begun, and the request that asks is stored seconds later.

use serde_json::{Value, json};

use super::plain::{long_limit, reading, short_limit};
use super::world::exact_differences;

const ACME: &str = "acme0001-main";
const OPUS: &str = "claude-opus-5-5";
const FABLE: &str = "claude-fable-5-1";
const HAIKU: &str = "claude-haiku-5-5";

/// The limits of the login, with Fable's own at `fable`.
fn limits(fable: i64) -> Value {
    json!([
        reading(ACME, &short_limit(), 40, 6000, json!({})),
        reading(ACME, &long_limit(), 32, 320_000, json!({})),
        reading(ACME, "weekly_scoped|Fable|", fable, 14_000, json!({})),
    ])
}

/// The session, with what is known of its models.
fn session(models: Value) -> Value {
    let mut it = json!({"account": ACME, "account_since_ago": 9000});
    let about = models.as_object().unwrap().clone();
    it.as_object_mut().unwrap().extend(about);
    it
}

/// It was quiet, and ran these when it was last seen.
fn quiet(models: &[&str]) -> Value {
    session(json!({"last_models": models}))
}

fn runs(models: &[&str]) -> Value {
    session(json!({"models": models}))
}

/// So many seconds from the start.
fn at(seconds: i64, session: Value) -> Value {
    json!([{"at": seconds, "world": {"session": session}}])
}

fn is_as_told(name: &str, fable: i64, of: Value, changes: Value, steps: Value) {
    let case = json!({
        "name": name,
        "env": {"CLAUDE_CODE_SESSION_ID": "0f3c9a12-0000-4000-8000-000000000001"},
        "world": {"readings": limits(fable), "session": of},
        "changes": changes,
        "steps": steps,
    });
    let wrong = exact_differences(&case);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

const PAUSED: &str = "pace: PAUSE — this login is at its limit until Wed 12:53 PM. Checkpoint, then \
                      run `pacer wait` in the background: it resumes then.";
/// What a wait says when a request told that its pause is none.
const NOT_ITS_OWN: &str = "pace: the limit that this wait was for does not count for this work \
                           (model claude-opus-5-5, found from the session). Resume.";

/// Its own limit has room, and Fable's is no business of its. A moment is waited for the request
/// that asks, as that can be of another model by now, and the go is good for a minute.
#[test]
fn a_quiet_session_goes_by_the_model_that_it_was_last_seen_on() {
    let go = "pace: GO. (model claude-opus-5-5, the last one this session was seen on)";
    let steps = json!([
        {"args": ["gate"], "expect": {
            "exit": 0, "out": [go], "took": 6,
            "verdict": {"status": "go", "go_until": "2026-01-14T09:01:06Z"}
        }},
        {"args": ["status"], "expect": {"exit": 0, "out": ["go (until 09:01Z)"]}},
    ]);
    is_as_told("last-seen-on-another", 99, quiet(&[OPUS]), json!([]), steps);
    // Where no answer hangs on the model, nobody waits to hear it.
    let steps = json!([{"args": ["gate"], "expect": {
        "exit": 0, "out": [go], "verdict": {"status": "go", "go_until": "2026-01-14T09:01:00Z"}
    }}]);
    is_as_told("last-seen-with-room", 50, quiet(&[OPUS]), json!([]), steps);
}

#[test]
fn a_quiet_session_is_paused_by_the_own_limit_of_the_model_that_it_was_last_seen_on() {
    let line = format!("{PAUSED} (model claude-fable-5-1, the last one this session was seen on)");
    let steps = json!([{"args": ["gate"], "expect": {"exit": 10, "out": [line], "took": 6}}]);
    is_as_told("last-seen-on-it", 99, quiet(&[FABLE]), json!([]), steps);
}

/// Somebody chose another model while it was quiet. The request that asks tells, three seconds
/// later, and nobody is let go into the limit of that one.
#[test]
fn a_model_that_was_changed_while_it_was_quiet_is_found_before_anyone_is_let_go() {
    let line = format!("{PAUSED} (model claude-fable-5-1, found from the session)");
    let steps = json!([{"args": ["gate"], "expect": {"exit": 10, "out": [line], "took": 3}}]);
    let changed = at(3, runs(&[FABLE]));
    is_as_told("changed-to-it", 99, quiet(&[OPUS]), changed.clone(), steps);
    // Nor by a wait, which would end at once where there is no pause.
    let steps =
        json!([{"args": ["wait", "--max-wait", "3600"], "expect": {"exit": 20, "took": 3}}]);
    is_as_told("changed-before-a-wait", 99, quiet(&[OPUS]), changed, steps);
    // The other way round, where it is told too late for the gate, the pause is over at the first
    // look of the wait.
    let line = format!("{PAUSED} (model claude-fable-5-1, the last one this session was seen on)");
    let steps = json!([
        {"args": ["gate"], "expect": {"exit": 10, "out": [line], "took": 6}},
        {"at": 9, "args": ["wait"], "expect": {
            "exit": 0, "verdict": {"status": "go", "go_until": "2026-01-14T09:15:09Z"},
            "out": ["pace: waiting by the gate's settings (--model auto).", NOT_ITS_OWN],
        }},
    ]);
    let changed = at(8, runs(&[OPUS]));
    is_as_told("changed-from-it", 99, quiet(&[FABLE]), changed, steps);
}

/// Several at once stay several (W4): only what covers all of them counts, and nobody knows which
/// one asks.
#[test]
fn a_quiet_session_that_ran_several_models_goes_by_what_covers_all_of_them() {
    let line = "pace: GO. (several models were running when this session was last seen \
                (claude-opus-5-5, claude-haiku-5-5), so only limits that cover every model count; \
                pass --model to name yours)";
    let steps = json!([{"args": ["gate"], "expect": {"exit": 0, "out": [line], "took": 6}}]);
    let several = quiet(&[OPUS, HAIKU]);
    is_as_told("last-seen-on-several", 99, several, json!([]), steps);
}

/// Who names a model is asked nothing of the session, as the agents' plugin does.
#[test]
fn a_model_that_is_named_is_not_looked_for() {
    let until = "2026-01-14T09:15:00Z";
    let steps = json!([
        {"args": ["gate", "--model", "opus"], "expect": {
            "exit": 0, "out": ["pace: GO."], "verdict": {"status": "go", "go_until": until}
        }},
        {"args": ["gate", "--model", "fable"], "expect": {"exit": 10, "out": [PAUSED]}},
    ]);
    is_as_told("named", 99, quiet(&[HAIKU]), json!([]), steps);
}

/// Nothing was ever seen of the session, so every limit counts. A wait for one of them finds out
/// at a later look what the session runs, and that this limit is no business of its.
#[test]
fn a_wait_for_the_limit_of_a_model_that_the_session_does_not_run_is_over() {
    let line = format!("{PAUSED} (model not known, so every limit counts)");
    let steps = json!([
        {"args": ["gate"], "expect": {"exit": 10, "out": [line]}},
        {"args": ["wait"], "expect": {
            "exit": 0, "took": 15,
            "verdict": {"status": "go", "go_until": "2026-01-14T09:15:15Z"},
            "out": [
                "pace: waiting by the gate's settings (--model auto).",
                "pace: paused — waiting for room: a switch to a login with room, or the reset \
                 (Wed 12:53 PM)…",
                NOT_ITS_OWN,
            ],
        }},
    ]);
    let told = at(4, runs(&[OPUS]));
    is_as_told("found-while-waiting", 99, session(json!({})), told, steps);
    // It waits on where that is what the session runs.
    let steps = json!([
        {"args": ["wait", "--max-wait", "18000"], "expect": {"exit": 0, "took": 14_014}},
    ]);
    let told = at(4, runs(&[FABLE]));
    is_as_told("found-to-be-it", 99, session(json!({})), told, steps);
}

/// One that was started with the session, before its first request was stored: it looks for that
/// before it begins such a pause, and waits for the next one.
#[test]
fn a_wait_that_is_armed_goes_on_when_the_limit_is_not_of_what_the_session_runs() {
    let full = json!([
        reading(ACME, &short_limit(), 99, 600, json!({})),
        reading(ACME, &long_limit(), 32, 320_000, json!({})),
        reading(ACME, "weekly_scoped|Fable|", 99, 14_000, json!({})),
    ]);
    let changes = json!([
        {"at": 4, "world": {"session": runs(&[OPUS])}},
        {"at": 300, "world": {"readings": full}},
    ]);
    let steps = json!([
        {"args": ["wait", "--through-next-pause"], "expect": {"exit": 0, "took": 904, "out": [
            "pace: room is back — the limit reset. Resume. Re-arm `pacer wait --through-next-pause` \
             in the background.",
        ]}},
    ]);
    is_as_told("armed", 99, session(json!({})), changes, steps);
}

// Every wait goes by what the session runs at each look, and one that saw a pause, or that finds
// one on file, ends once that is over for this work, whatever ended it.

const GLOBEX: &str = "glob0002-side";
const REARM: &str = " Re-arm `pacer wait --through-next-pause` in the background.";
const THROUGH: [&str; 2] = ["wait", "--through-next-pause"];

/// The limits of `account`: how full its short one and Fable's own are.
fn full(account: &str, short: i64, fable: i64) -> Value {
    json!([
        reading(account, &short_limit(), short, 9000, json!({})),
        reading(account, &long_limit(), 32, 320_000, json!({})),
        reading(account, "weekly_scoped|Fable|", fable, 14_000, json!({})),
    ])
}

fn change(at: i64, world: Value) -> Value {
    json!({"at": at, "world": world})
}

/// #906, 1: it was armed before the first request was stored, and an hour after that somebody
/// chose another model, whose own limit is full another hour later.
#[test]
fn a_wait_that_is_armed_goes_by_a_model_that_was_chosen_later() {
    let changes = json!([
        change(4, json!({"session": runs(&[OPUS])})),
        change(3600, json!({"session": runs(&[FABLE])})),
        change(7200, json!({"readings": full(ACME, 40, 99)})),
    ]);
    let none = || session(json!({}));
    let line = format!("{PAUSED} (model claude-fable-5-1, found from the session)");
    let line = line.replace("12:53 PM", "2:53 PM");
    let steps = json!([{"args": ["wait", "--until-pause"], "expect": {
        "exit": 10, "took": 7200, "out": [line],
    }}]);
    is_as_told("chosen-until-pause", 50, none(), changes.clone(), steps);
    let steps = json!([{"args": THROUGH, "expect": {"exit": 0, "took": 21_210, "out": [
        format!("pace: room is back — the limit reset. Resume.{REARM}")
    ]}}]);
    is_as_told("chosen-through", 50, none(), changes, steps);
}

/// #906, 2: the pause that it held is none of this work's by now. It ends and says so, where it
/// was armed too: whoever stopped for that pause has nothing else to wake it.
#[test]
fn a_wait_ends_when_its_pause_is_over_for_this_work_whatever_ended_it() {
    let none = || session(json!({}));
    // The request told late.
    let steps = json!([{"args": THROUGH, "expect": {
        "exit": 0, "took": 21, "out": [format!("{NOT_ITS_OWN}{REARM}")],
        "verdict": {"status": "go", "go_until": "2026-01-14T09:15:21Z"},
    }}]);
    is_as_told("over-by-model", 99, none(), at(20, runs(&[OPUS])), steps);
    // The login moved at that very look.
    let mut on_globex = runs(&[OPUS]);
    on_globex["account"] = json!(GLOBEX);
    let moved = json!({
        "session": on_globex, "readings": full(GLOBEX, 40, 99),
        "default_login": {"account": GLOBEX, "changed_ago": 0},
    });
    let steps = json!([{"args": THROUGH, "expect": {"exit": 0, "took": 111, "out": [
        format!("pace: room is back — switched to a login with room. Resume.{REARM}")
    ]}}]);
    is_as_told(
        "over-by-both",
        99,
        none(),
        json!([change(100, moved)]),
        steps,
    );
}

/// A session in a folder that waits for spare capacity, and whether there is some at first.
fn in_a_named_folder(name: &str, spare: bool, of: Value, changes: Value, step: Value) {
    let case = json!({
        "name": name,
        "env": {"CLAUDE_CODE_SESSION_ID": "s-acme", "PACE_FOLDER": "/w/acme/app"},
        "world": {
            "readings": limits(99), "session": of, "switcher": beat(spare),
            "default_login": {"account": ACME, "changed_ago": 90_000},
            "spare": {"folders": ["/w/acme"]},
        },
        "changes": changes,
        "steps": [step],
    });
    let wrong = exact_differences(&case);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

fn beat(spare: bool) -> Value {
    json!({
        "active": &ACME[..8], "holding": true, "running": true, "targets": [], "spare": spare
    })
}

/// The same with work that waits for spare capacity meanwhile (H4).
#[test]
fn a_wait_for_spare_capacity_ends_with_it_when_the_model_was_told_meanwhile() {
    let changes = json!([
        change(4, json!({"session": runs(&[OPUS])})),
        change(3000, json!({"switcher": beat(true)})),
    ]);
    let over = "pace: there is spare capacity on another login again. Resume.";
    let step = json!({"args": THROUGH, "expect": {
        "exit": 0, "took": 3000, "out": [format!("{over}{REARM}")],
    }});
    in_a_named_folder("over-by-spare", false, session(json!({})), changes, step);
}

/// #906, 3: what is spare is asked again after the look for the request, which it can end in.
#[test]
fn a_gate_that_looked_for_the_request_goes_by_the_spare_capacity_of_after() {
    let gone = json!([change(3, json!({"switcher": beat(false)}))]);
    let step = json!({"args": ["gate"], "expect": {
        "exit": 10, "took": 6, "out": [
            "pace: PAUSE — work in this folder waits until there is spare capacity on another \
             login. Checkpoint, then run `pacer wait` in the background: it resumes then."
        ],
    }});
    in_a_named_folder("spare-gone", true, quiet(&[OPUS]), gone, step);
}

/// A pause that the wait never saw, as a gate found it and wrote it down: whoever obeyed that gate
/// stopped, and a wait that is silent now is silent for good.
#[test]
fn a_wait_that_is_armed_ends_with_the_pause_on_file() {
    let steps = json!([
        {"args": ["gate"], "expect": {"exit": 10}},
        {"at": 5, "args": THROUGH, "expect": {
            "exit": 0, "out": [format!("{NOT_ITS_OWN}{REARM}")],
        }},
    ]);
    let told = at(4, runs(&[OPUS]));
    is_as_told("file-before", 99, session(json!({})), told, steps);
    // Between two of its looks.
    let changes = json!([
        change(31, json!({"session": runs(&[FABLE])})),
        {"at": 32, "world": {}, "run": ["gate"]},
        change(33, json!({"session": runs(&[OPUS])})),
    ]);
    let steps = json!([{"args": THROUGH, "expect": {
        "exit": 0, "took": 45, "out": [format!("{NOT_ITS_OWN}{REARM}")],
    }}]);
    is_as_told("file-between", 99, runs(&[OPUS]), changes, steps);
}

/// #906, 3: the login moved, and what is read is still of the one before. The look for the request
/// loses nothing of that, and the two together take no longer than one.
#[test]
fn a_gate_that_looks_for_the_request_knows_still_that_the_login_moved() {
    let moved = "(the login moved to glob0002 moments ago and Pacer's data still says acme0001; \
                 judged on that, re-gating within a minute)";
    let whose = |model: &str| format!("pace: GO. ({model}) {moved}");
    let last = "model claude-opus-5-5, the last one this session was seen on";
    let told = "model claude-opus-5-5, found from the session";
    for (name, stored, model) in [("moved", 7, last), ("moved-and-told", 6, told)] {
        let case = json!({
            "name": name,
            "env": {"CLAUDE_CODE_SESSION_ID": "0f3c9a12-0000-4000-8000-000000000001"},
            "world": {
                "readings": limits(99), "session": quiet(&[OPUS]),
                "default_login": {"account": GLOBEX, "changed_ago": 2},
            },
            "changes": at(stored, runs(&[OPUS])),
            "steps": [{"args": ["gate"], "expect": {
                "exit": 0, "out": [whose(model)], "took": 6,
                "verdict": {"status": "go", "go_until": "2026-01-14T09:01:06Z"},
            }}],
        });
        let wrong = exact_differences(&case);
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }
}

/// #906, 4: it is still Fable's too, and stays paused by that until the reset. So it does where the
/// wait begins after the other one was seen.
#[test]
fn a_pause_that_is_held_stands_while_one_of_several_models_is_stopped_by_it() {
    let both = || runs(&[HAIKU, FABLE]);
    let until_reset = |at: i64, took: i64| {
        json!([
            {"args": ["gate"], "expect": {"exit": 10, "took": 6}},
            {"at": at, "args": ["wait"], "expect": {"exit": 0, "took": took}},
        ])
    };
    let before = || quiet(&[FABLE]);
    is_as_told(
        "beside",
        99,
        before(),
        at(60, both()),
        until_reset(6, 13_995),
    );
    is_as_told(
        "beside-before",
        99,
        before(),
        at(60, both()),
        until_reset(70, 13_935),
    );
}

/// #906, 5: whoever reads the same verdict waits three seconds for the one who judges anew.
#[test]
fn a_status_that_judges_anew_looks_for_no_request() {
    let steps = json!([
        {"args": ["gate"], "expect": {"exit": 0, "took": 6}},
        {"at": 100, "args": ["status"], "expect": {
            "exit": 0, "out": ["go (until 09:02Z)"], "reads": 1,
            "err": ["pace: the go verdict ran out at 09:01Z — re-gated."],
        }},
    ]);
    is_as_told("status-anew", 99, quiet(&[OPUS]), json!([]), steps);
}

/// #906, 7: stopped by Fable's own limit, and back on another model after a quiet spell. Neither
/// the gate nor a wait that would give up goes by the old one before the request can have told.
#[test]
fn a_pause_by_the_model_seen_last_waits_for_the_request_that_can_tell_otherwise() {
    let changed = || at(3, runs(&[OPUS]));
    let go = "pace: GO. (model claude-opus-5-5, found from the session)";
    let steps = json!([{"args": ["gate"], "expect": {"exit": 0, "took": 3, "out": [go]}}]);
    is_as_told("back-on-another", 99, quiet(&[FABLE]), changed(), steps);
    let wait = ["wait", "--max-wait", "3600"];
    let steps = json!([{"args": wait, "expect": {"exit": 0, "took": 3}}]);
    is_as_told("back-and-waits", 99, quiet(&[FABLE]), changed(), steps);
    let steps = json!([{"args": wait, "expect": {"exit": 20, "took": 6}}]);
    is_as_told("back-on-the-same", 99, quiet(&[FABLE]), json!([]), steps);
}

/// Where no daemon stores its requests nobody can say what a session was last seen on. A wait goes
/// by what it saw itself then: its pause is over at the reset, whatever else is full.
#[test]
fn a_wait_goes_by_what_it_saw_itself_where_nobody_can_say_more() {
    let case = json!({
        "name": "saw-itself",
        "env": {"CLAUDE_CODE_SESSION_ID": "0f3c9a12-0000-4000-8000-000000000001"},
        "world": {"readings": full(ACME, 99, 99), "session": runs(&[OPUS])},
        "changes": [
            change(1800, json!({"session": session(json!({}))})),
            change(9000, json!({"readings": full(ACME, 5, 99)})),
        ],
        "steps": [
            {"args": ["gate"], "expect": {"exit": 10}},
            {"args": ["wait"], "expect": {"exit": 0, "took": 9006}},
        ],
    });
    let wrong = exact_differences(&case);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
