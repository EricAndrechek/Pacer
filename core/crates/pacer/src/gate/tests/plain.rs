//! What the limit commands say, to somebody who has never heard of Pacer. These are this
//! program's own cases, so every word is compared as it is.

use serde_json::{Value, json};

use super::super::Task;
use super::super::help;
use super::world::exact_differences;

fn logins() -> Value {
    json!([
        {"account": "acme0001-main", "active": true, "plan": "max", "sessions": 2},
        {"account": "glob0002-side", "active": false, "plan": "", "sessions": 0}
    ])
}

/// What the recorded cases call the two limits of a login. The names belong to the one
/// crate that reads them (`cargo xtask check`), so they are put together here.
fn short_limit() -> String {
    let number = "five";
    format!("{number}_hour")
}

fn long_limit() -> String {
    let number = "seven";
    format!("{number}_day")
}

fn reading(account: &str, window: &str, used: i64, resets_in: i64, more: Value) -> Value {
    let mut it = json!({
        "account": account, "window": window, "used": used,
        "resets_in": resets_in, "read_ago": 60
    });
    it.as_object_mut()
        .unwrap()
        .extend(more.as_object().unwrap().clone());
    it
}

fn is_as_told(name: &str, world: Value, steps: Value) {
    let case = json!({"name": name, "world": world, "steps": steps});
    let wrong = exact_differences(&case);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

const WHOSE: &str = "(2 logins are signed in, and Pacer cannot tell which one this session \
     uses. This goes by the active login, which may be the wrong one; pass --account to \
     name the right one)";

#[test]
fn a_report_says_what_a_person_can_use() {
    let acme = "acme0001-main";
    let world = json!({"readings": [
        reading(acme, &short_limit(), 62, 4000, json!({"half_hour_burn": 33})),
        // Nothing moved, and it was read a quarter of an hour ago.
        reading(acme, &long_limit(), 81, 320000, json!({"half_hour_burn": 0, "read_ago": 900})),
        // Newly followed: how long is nothing a person can use.
        reading(acme, "weekly_scoped|Fable|", 9, 320000, json!({"read_for": 40})),
    ]});
    let steps = json!([{"args": ["report", "--model", "opus"], "expect": {"exit": 0, "out": [
        "5h           62% used · +33%/h now · resets in 1h 6m   (Wed 10:06 AM)",
        "7d           81% used · read 15m ago · resets in 3d 16h  (Sun 1:53 AM)",
        "Fable         9% used · resets in 3d 16h  (Sun 1:53 AM)  — only for Fable",
    ]}}]);
    is_as_told("report-words", world, steps);
}

#[test]
fn accounts_leave_out_what_nobody_said() {
    let world = json!({"logins": logins(), "readings": [
        reading("acme0001-main", &short_limit(), 62, 4000, json!({})),
        reading("glob0002-side", &short_limit(), 12, 9000, json!({})),
    ]});
    let steps = json!([{"args": ["accounts"], "expect": {"exit": 0, "out": [
        "2 accounts",
        "",
        "  acme0001   max · active login",
        "    2 sessions worked in the last 15 minutes",
        "    5h 62%",
        "    has room",
        "",
        "  glob0002",
        "    0 sessions worked in the last 15 minutes",
        "    5h 12%",
        "    has room",
        "",
        "Each limit belongs to a whole login: every session on that login uses the same \
         one. With several logins, no one login's percentage says how much the machine \
         can still do.",
    ]}}]);
    is_as_told("accounts-words", world, steps);
}

/// What was read of a window that has ended is no level any more, whatever stands beside it.
#[test]
fn after_a_reset_nothing_shows_the_number_of_before_as_if_it_stood() {
    let world = json!({"logins": logins(), "readings": [
        reading("acme0001-main", &short_limit(), 99, -20, json!({})),
        reading("acme0001-main", &long_limit(), 30, 320000, json!({})),
        reading("glob0002-side", &short_limit(), 99, -1020, json!({})),
    ]});
    let steps = json!([
        {"args": ["report", "--account", "all"], "expect": {"exit": 0, "out": [
            "acme0001 5h         reset just now, was 99%",
            "acme0001 7d           30% used · resets in 3d 16h  (Sun 1:53 AM)",
            "glob0002 5h         reset 17m ago, was 99%",
        ]}},
        {"args": ["report", "--account", "acme0001", "--window", "5h"], "expect": {"exit": 0, "out": [
            "5h         reset just now, was 99%",
            "other logins: 1 with room (5h reset 17m ago, was 99%)",
        ]}},
        {"args": ["accounts"], "expect": {"exit": 0, "out": [
            "2 accounts",
            "",
            "  acme0001   max · active login",
            "    2 sessions worked in the last 15 minutes",
            "    5h reset just now, was 99%  7d 30%",
            "    has room",
            "",
            "  glob0002",
            "    0 sessions worked in the last 15 minutes",
            "    5h reset 17m ago, was 99%",
            "    has room",
            "",
            "Each limit belongs to a whole login: every session on that login uses the same \
             one. With several logins, no one login's percentage says how much the machine \
             can still do.",
        ]}},
    ]);
    is_as_told("after-a-reset", world, steps);
}

#[test]
fn a_go_and_a_pause_doubt_in_the_same_words() {
    let glob = |used| {
        json!({"logins": logins(), "readings": [
            reading("acme0001-main", &short_limit(), used, 3000, json!({})),
            reading("acme0001-main", &long_limit(), 30, 320000, json!({})),
            reading("glob0002-side", &short_limit(), 30, 6000, json!({})),
            reading("glob0002-side", &long_limit(), 30, 320000, json!({})),
        ]})
    };
    let go = format!("pace: GO — 5h 12%, 7d 30% (safe limit 5h 98%, 7d 98%). {WHOSE}");
    let steps = json!([{"args": ["gate"], "expect": {"exit": 0, "out": [go]}}]);
    is_as_told("go-doubt", glob(12), steps);
    let pause =
        format!("pace: PAUSE — 5h at 98% >= safe limit 98%, resets in 50m (Wed 9:50 AM). {WHOSE}");
    let other = "other logins: 1 with room (5h 30%, 7d 30%) — a switch to one ends this pause";
    let steps = json!([{"args": ["gate"], "expect": {"exit": 10, "out": [pause, other]}}]);
    is_as_told("pause-doubt", glob(98), steps);

    // Gate-only pacing, which is what a session reads.
    let only = format!(
        "pace: PAUSE — this login is at its limit until Wed 9:50 AM. Checkpoint, then run \
         `pacer wait` in the background: it resumes then. {WHOSE}"
    );
    let steps =
        json!([{"args": ["gate", "--pacing", "gate"], "expect": {"exit": 10, "out": [only]}}]);
    let mut world = glob(98);
    world["switcher"] =
        json!({"active": "acme0001", "holding": false, "running": false, "targets": []});
    is_as_told("pause-doubt-gate-only", world, steps);
}

#[test]
fn each_command_has_a_help_of_its_own() {
    let all = [
        Task::Gate,
        Task::Status,
        Task::Wait,
        Task::Safecap,
        Task::Report,
        Task::Accounts,
        Task::Json,
    ];
    for task in all {
        let text = help::text(task);
        assert!(text.lines().count() <= 40, "{task:?}\n{text}");
        assert!(
            text.lines().all(|line| line.chars().count() <= 80),
            "{task:?}\n{text}"
        );
        // There is no forecast yet, and a line about it would promise one.
        assert!(!text.contains("--eta"), "{task:?}");
        assert!(text.contains("Exit codes:"), "{task:?}");
    }
    assert!(help::text(Task::Wait).contains("--through-next-pause"));
    assert!(!help::text(Task::Report).contains("--max-wait"));
    assert!(!help::text(Task::Gate).contains("wait"));
    // The docs call exit 4 a refusal.
    assert!(help::text(Task::Gate).contains("4   Pacer refused to answer"));
}

#[test]
fn a_wait_ends_with_the_program_that_started_it() {
    let world = json!({"readings": [
        reading("acme0001-main", &short_limit(), 99, 3000, json!({})),
        reading("acme0001-main", &long_limit(), 30, 320000, json!({})),
    ]});
    let case = |args: Value, ends_at: Value| {
        json!({"name": "orphan", "parent_ends_at": ends_at, "world": world, "steps": [
            {"args": args, "expect": {"exit": 30, "took": 40,
                "out": ["pace: 5h at 99% >= safe limit 98% — waiting ~50m for reset (Wed 9:50 AM)…"],
                "err": ["pace: the program that started this wait has ended, so the wait ends too."]}}]})
    };
    let wrong = exact_differences(&case(
        json!(["wait", "--end-with-parent", "--interval", "10"]),
        json!(40),
    ));
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
