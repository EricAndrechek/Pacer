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
    let steps = json!([{"args": ["gate"], "expect": {"exit": 10, "out": [line]}}]);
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
    // The other way round, the pause of the gate is over at the first look of the wait.
    let line = format!("{PAUSED} (model claude-fable-5-1, the last one this session was seen on)");
    let steps = json!([
        {"args": ["gate"], "expect": {"exit": 10, "out": [line]}},
        {"at": 5, "args": ["wait"], "expect": {
            "exit": 0, "verdict": {"status": "go", "go_until": "2026-01-14T09:15:05Z"}
        }},
    ]);
    let changed = at(4, runs(&[OPUS]));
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
        {"args": ["wait", "--max-wait", "18000"], "expect": {"exit": 0, "took": 14_010}},
    ]);
    let told = at(4, runs(&[FABLE]));
    is_as_told("found-to-be-it", 99, session(json!({})), told, steps);
}

/// One that was started with the session, before its first request was stored: it says nothing of
/// such a pause, and goes on to the next one.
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
        {"args": ["wait", "--through-next-pause"], "expect": {"exit": 0, "took": 900, "out": [
            "pace: room is back — the limit reset. Resume. Re-arm `pacer wait --through-next-pause` \
             in the background.",
        ]}},
    ]);
    is_as_told("armed", 99, session(json!({})), changes, steps);
}
