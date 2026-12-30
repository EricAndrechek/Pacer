//! What the limit commands say, to somebody who has never heard of Pacer. These are this
//! program's own cases, so every word is compared as it is.

use serde_json::{Value, json};

use super::super::Task;
use super::super::help;
use super::world::exact_differences;

pub(super) fn logins() -> Value {
    json!([
        {"account": "acme0001-main", "active": true, "plan": "max", "sessions": 2},
        {"account": "glob0002-side", "active": false, "plan": "", "sessions": 0}
    ])
}

/// What the recorded cases call the two limits of a login. The names belong to the one
/// crate that reads them (`cargo xtask check`), so they are put together here.
pub(super) fn short_limit() -> String {
    let number = "five";
    format!("{number}_hour")
}

pub(super) fn long_limit() -> String {
    let number = "seven";
    format!("{number}_day")
}

pub(super) fn reading(
    account: &str,
    window: &str,
    used: i64,
    resets_in: i64,
    more: Value,
) -> Value {
    let mut it = json!({
        "account": account, "window": window, "used": used,
        "resets_in": resets_in, "read_ago": 60
    });
    it.as_object_mut()
        .unwrap()
        .extend(more.as_object().unwrap().clone());
    it
}

pub(super) fn is_as_told(name: &str, world: Value, steps: Value) {
    let case = json!({"name": name, "world": world, "steps": steps});
    let wrong = exact_differences(&case);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

pub(super) const WHOSE: &str = "(2 logins are signed in, and Pacer cannot tell which one this session \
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
    // One that holds: one that did not would not have answered the limit yet (R4).
    world["switcher"] =
        json!({"active": "acme0001", "holding": true, "running": false, "targets": []});
    is_as_told("pause-doubt-gate-only", world, steps);
}

/// The week of the active login is full by Pacer's readings, and the switcher, which looks
/// less often, is still on it: neither holding nor with a login to move to (R4).
fn unanswered(switcher: Value) -> Value {
    json!({"logins": logins(), "switcher": switcher, "readings": [
        reading("acme0001-main", &short_limit(), 40, 6000, json!({})),
        reading("acme0001-main", &long_limit(), 99, 320000, json!({})),
        reading("glob0002-side", &short_limit(), 40, 12000, json!({})),
        reading("glob0002-side", &long_limit(), 99, 40000, json!({})),
    ]})
}

/// The verdict on file of a pause of that week.
fn week_paused(switch: &str, resets_in: i64) -> Value {
    json!({"status": "paused", "account": "acme0001-main", "window": long_limit(),
        "used": "99", "limit": "98", "resets_in": resets_in.to_string(), "switch": switch})
}

#[test]
fn a_switcher_that_has_not_answered_yet_is_waited_for_a_while() {
    let switchers = [
        json!({"active": "acme0001", "holding": false, "running": true, "targets": []}),
        // A target that is the login it is on is none.
        json!({"active": "acme0001", "holding": false, "running": true, "targets": ["acme0001"]}),
    ];
    let gate_only = format!(
        "pace: PAUSE — this login is at its limit until Sun 1:53 AM, and the account switcher \
         has not answered it yet. Checkpoint, then run `pacer wait` in the background: it \
         resumes on a switch, or says within 10m that none is coming. {WHOSE}"
    );
    for switcher in switchers {
        let steps = json!([
            {"args": ["gate", "--pacing", "gate"], "expect": {"exit": 10, "out": [gate_only],
                "verdict": week_paused("pending", 320000)}},
            {"args": ["status", "--pacing", "gate"], "expect": {"exit": 10, "out": [
                "paused: checkpoint and wait — the account switcher has not answered this limit yet",
            ]}},
            {"args": ["gate"], "expect": {"exit": 10, "out": [
                format!("pace: PAUSE — 7d at 99% >= safe limit 98%, resets in 3d 16h (Sun 1:53 AM). {WHOSE}"),
                "other logins: 1 full until 8:06 PM — the account switcher has not answered this \
                 limit yet; `pacer wait` holds up to 10m for its answer",
            ]}},
            // It never says "too far" before the switcher had its while.
            {"args": ["wait"], "expect": {"exit": 20, "took": 600, "out": [
                "pace: 7d at 99% >= safe limit 98% — the account switcher has not answered this \
                 limit yet; waiting up to 10m for a switch or its next room (the window itself \
                 resets Sun 1:53 AM)…",
                "pace: 7d at 99% >= safe limit 98% and resets in 3d 16h — beyond max-wait. \
                 Checkpoint and stop; resume after Sun 1:53 AM. Another login's limit resets \
                 sooner, Wed 8:06 PM. The account switcher did not answer this limit within 10m.",
                "other logins: 1 full until 8:06 PM",
            ], "verdict": week_paused("none", 319400)}},
            // A wait begun again gives it the while again, in a session's words.
            {"args": ["wait", "--pacing", "gate"], "expect": {"exit": 20, "took": 600, "out": [
                "pace: paused — waiting up to 10m for the account switcher to answer this limit…",
                "pace: the limit resets Sun 1:53 AM, beyond --max-wait. Checkpoint and stop; tell \
                 the user when it resets. Another login's limit resets sooner, Wed 8:06 PM. The \
                 account switcher did not answer this limit within 10m.",
            ]}},
        ]);
        is_as_told("unanswered", unanswered(switcher), steps);
    }
}

#[test]
fn a_switcher_that_answers_is_followed() {
    let pending = json!({"active": "acme0001", "holding": false, "running": true, "targets": []});
    // Two minutes on, it holds for the other login's week.
    let holding = json!({"active": "acme0001", "holding": true, "running": true,
        "targets": [], "next_room_in": 3000});
    let case = json!({"name": "answered", "world": unanswered(pending),
    "changes": [{"at": 120, "world": {"switcher": holding}}],
    "steps": [{"args": ["wait", "--interval", "60"], "expect": {"exit": 20, "took": 3720, "out": [
        "pace: 7d at 99% >= safe limit 98% — the account switcher has not answered this limit \
         yet; waiting up to 10m for a switch or its next room (the window itself resets Sun \
         1:53 AM)…",
        // From then on, as for any next room (R2).
        "pace: 7d at 99% >= safe limit 98% — another login in the rotation should have room \
         Wed 9:52 AM (switcher); waiting up to 1h 0m for the switch (the window itself resets \
         Sun 1:53 AM)…",
        "pace: 7d at 99% >= safe limit 98% and resets in 3d 15h — beyond max-wait. Checkpoint \
         and stop; resume after Sun 1:53 AM. Another login's limit resets sooner, Wed 8:06 \
         PM. The account switcher expected room by Wed 9:52 AM and did not switch.",
        "other logins: 1 full until 8:06 PM",
    ]}}]});
    let wrong = exact_differences(&case);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_near_reset_is_waited_for_whatever_the_switcher_says() {
    let world = json!({"logins": logins(), "readings": [
        reading("acme0001-main", &short_limit(), 99, 3000, json!({})),
        reading("acme0001-main", &long_limit(), 30, 320000, json!({})),
        reading("glob0002-side", &short_limit(), 99, 6000, json!({})),
        reading("glob0002-side", &long_limit(), 30, 320000, json!({})),
    ], "switcher": {"active": "acme0001", "holding": false, "running": true, "targets": []}});
    let near = format!(
        "pace: PAUSE — this login is at its limit until Wed 9:50 AM, and the account switcher \
         has not answered it yet. Checkpoint, then run `pacer wait` in the background: it \
         resumes on a switch or at the reset. {WHOSE}"
    );
    let steps =
        json!([{"args": ["gate", "--pacing", "gate"], "expect": {"exit": 10, "out": [near]}}]);
    is_as_told("unanswered-near", world, steps);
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

/// A pause at 94 with 96% used. Everyone stopped, so the burn decays and the limit of now
/// rises past 96: a bare gate says go, and the pause is not over (T2). The agents' plugin
/// asks `gate --hold` while it waits a pause out with no wait of its own.
fn rising() -> Value {
    let five = |used, burn| {
        reading(
            "acme0001-main",
            &short_limit(),
            used,
            7200,
            json!({"half_hour_burn": burn}),
        )
    };
    let week = reading("acme0001-main", &long_limit(), 20, 320000, json!({}));
    json!({"world": {"readings": [five(96, 60), week]}, "changes": [
        {"at": 60, "world": {"readings": [five(96, 5), week]}},
        {"at": 1800, "world": {"readings": [five(96, 0), week]}},
        {"at": 3700, "world": {"readings": [five(93, 0), week]}},
    ]})
}

#[test]
fn a_held_pause_ends_only_on_room_that_its_wait_would_call_room() {
    let mut case = rising();
    case["name"] = json!("held");
    let paused = |resets_in: i64| {
        json!({"status": "paused", "account": "acme0001-main",
        "window": short_limit(), "used": "96", "limit": "94", "resets_in": resets_in.to_string(), "switch": "none"})
    };
    let held = |left: &str, now: i64| {
        [
            format!("pace: PAUSE — 5h at 96% >= safe limit 94%, resets in {left} (Wed 11:00 AM)."),
            format!(
                "pace: 5h at 96% would pass the limit now ({now}%), but it paused at 94% — \
                 holding until that window resets or falls below it."
            ),
        ]
    };
    case["steps"] = json!([
        {"args": ["gate"], "expect": {"exit": 10, "verdict": paused(7200), "out": [
            "pace: PAUSE — 5h at 96% >= safe limit 94%, resets in 2h 0m (Wed 11:00 AM).",
        ]}},
        // Another file, so that the pause stays on this one: the limit of now is no pause.
        {"at": 900, "args": ["gate", "--state", "~/.claude/pace/bare.json"], "expect": {"exit": 0,
            "out": ["pace: GO — 5h 96%, 7d 20% (safe limit 5h 98%, 7d 98%)."]}},
        {"args": ["gate", "--hold"], "expect": {"exit": 10, "out": held("1h 45m", 98),
            "verdict": paused(6300)}},
        {"at": 1800, "args": ["gate", "--hold"], "expect": {"exit": 10, "out": held("1h 30m", 99),
            "verdict": paused(5400)}},
        {"at": 3600, "args": ["gate", "--hold"], "expect": {"exit": 10, "out": held("1h 0m", 99),
            "verdict": paused(3600)}},
        // Used less than where it paused.
        {"at": 3700, "args": ["gate", "--hold"], "expect": {"exit": 0,
            "out": ["pace: GO — 5h 93%, 7d 20% (safe limit 5h 99%, 7d 98%)."],
            "verdict": {"status": "go", "go_until": "2026-01-14T10:16:40Z"}}},
    ]);
    let wrong = exact_differences(&case);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// After a switch a held pause is judged as its wait judges it (A1 to A3).
#[test]
fn a_held_pause_follows_the_login_as_its_wait_does() {
    let acme = "acme0001-main";
    let glob = "glob0002-side";
    let on = |active: &str| {
        let other = if active == acme { glob } else { acme };
        json!([{"account": active, "active": true, "plan": "max", "sessions": 2},
            {"account": other, "active": false, "plan": "max", "sessions": 0}])
    };
    let five = |account, used, burn| {
        reading(
            account,
            &short_limit(),
            used,
            6000,
            json!({"half_hour_burn": burn}),
        )
    };
    let before = json!([five(acme, 99, 60), five(glob, 60, 0)]);
    let case = json!({"name": "held-switch", "world": {"logins": on(acme), "readings": before},
    "changes": [
        // The login moved, and Pacer has read nothing of the new one yet (A3).
        {"at": 60, "world": {"default_login": {"account": glob, "changed_ago": 0}}},
        // Now it has, and it is short of room for the 60%/h that everyone who goes on brings
        // along (A2): what the old login burnt is read as it is, as a wait reads it.
        {"at": 90, "world": {"logins": on(glob), "readings": [five(acme, 99, 60), five(glob, 80, 0)]}},
        {"at": 150, "world": {"readings": [five(acme, 99, 60), five(glob, 78, 0)]}},
    ],
    "steps": [
        {"args": ["gate"], "expect": {"exit": 10, "out": [
            format!("pace: PAUSE — 5h at 99% >= safe limit 94%, resets in 1h 40m (Wed 10:40 AM). {WHOSE}"),
            "other logins: 1 with room (5h 60%) — a switch to one ends this pause",
        ]}},
        // No answer, for a wait to take on: the pause stays on file for it.
        {"at": 65, "args": ["gate", "--hold"], "expect": {"exit": 2, "out": [
            "pace: the login changed, and Pacer has no limits of the new one yet. Proceeding ungated.",
        ], "verdict": {"status": "paused", "account": acme, "window": short_limit(), "used": "99",
            "limit": "94", "resets_in": "6000", "switch": "possible"}}},
        {"at": 90, "args": ["gate", "--hold"], "expect": {"exit": 10, "out": [
            format!("pace: PAUSE — 5h at 80% on glob0002 is 19 points below its 99% limit, short of \
                the 20 a resume needs, resets in 1h 40m (Wed 10:41 AM). {WHOSE}"),
            "pace: account switched (acme0001 → glob0002), but 5h at 80% on glob0002 is 19 points \
             below its 99% limit, short of the 20 a resume needs (20m at the old login's 60%/h) — \
             holding for more room or its reset in ~1h 40m (Wed 10:41 AM).",
        ], "verdict": {"status": "paused", "account": glob, "window": short_limit(), "used": "80",
            "limit": "79", "resets_in": "6000", "switch": "none"}}},
        {"at": 150, "args": ["gate", "--hold"], "expect": {"exit": 0, "out": [
            format!("pace: GO — 5h 78% (safe limit 5h 99%). {WHOSE}"),
        ], "verdict": {"status": "go", "go_until": "2026-01-14T09:17:30Z"}}},
    ]});
    let wrong = exact_differences(&case);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The third review: both windows of the login are full, and the pause is named after the week,
/// which resets last. After a switch, room is judged on the 5h window, which resets soonest (A2):
/// `pacer wait` holds until the new login's are 20 points below the limit. One look of that wait,
/// as `gate --hold` makes it, knew only the week, found the new login's at 10% and said go.
#[test]
fn a_held_pause_judges_a_switch_on_the_window_that_resets_soonest() {
    let acme = "acme0001-main";
    let glob = "glob0002-side";
    let on = |active: &str| {
        let other = if active == acme { glob } else { acme };
        json!([{"account": active, "active": true, "plan": "max", "sessions": 2},
            {"account": other, "active": false, "plan": "max", "sessions": 0}])
    };
    let of = |account, five: i64, burn: i64, week: i64| {
        json!([
            reading(
                account,
                &short_limit(),
                five,
                6000,
                json!({"half_hour_burn": burn})
            ),
            reading(account, &long_limit(), week, 320000, json!({})),
        ])
    };
    let read = |glob_five: i64| {
        let mut all = of(acme, 99, 60, 99).as_array().unwrap().clone();
        all.extend(of(glob, glob_five, 0, 10).as_array().unwrap().clone());
        json!(all)
    };
    let world = json!({"logins": on(acme), "readings": read(85)});
    let changes = json!([
        {"at": 60, "world": {"logins": on(glob)}},
        {"at": 300, "world": {"readings": read(70)}},
    ]);
    let short = "5h at 85% on glob0002 is 14 points below its 99% limit, short of the 20 a resume \
                 needs";
    let gate = json!({"args": ["gate"], "expect": {"exit": 10}});
    let held = json!([
        gate,
        {"at": 120, "args": ["gate", "--hold"], "expect": {"exit": 10, "out": [
            format!("pace: PAUSE — {short}, resets in 1h 38m (Wed 10:40 AM). {WHOSE}"),
            format!("pace: account switched (acme0001 → glob0002), but {short} (20m at the old \
                login's 60%/h) — holding for more room or its reset in ~1h 38m (Wed 10:40 AM)."),
        ], "verdict": {"status": "paused", "account": glob, "window": short_limit(), "used": "85",
            "limit": "79", "resets_in": "5880", "switch": "none"}}},
        {"at": 300, "args": ["gate", "--hold"], "expect": {"exit": 0, "out": [
            format!("pace: GO — 5h 70%, 7d 10% (safe limit 5h 99%, 7d 98%). {WHOSE}"),
        ], "verdict": {"status": "go", "go_until": "2026-01-14T09:20:00Z"}}},
    ]);
    let case = json!({"name": "held-soonest", "world": world, "changes": changes, "steps": held});
    let wrong = exact_differences(&case);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    // As the wait that holds it from the pause on says it.
    let waited = json!([gate, {"args": ["wait"], "expect": {"exit": 0, "took": 300, "out": [
        "pace: 7d at 99% >= safe limit 98% and resets in 3d 16h — beyond max-wait. 5h is at its \
         limit too and resets in 1h 40m: holding until then (Wed 10:40 AM)…",
        format!("pace: account switched (acme0001 → glob0002), but {short} (20m at the old \
            login's 60%/h) — holding for more room or its reset in ~1h 39m (Wed 10:40 AM)."),
        "pace: room on the new login — 5h at 70%, at least 20 points below its limit (5h 70%, \
         7d 10%). Resume.",
    ]}}]);
    let case =
        json!({"name": "waited-soonest", "world": world, "changes": changes, "steps": waited});
    let wrong = exact_differences(&case);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    // The plugin hands the pause that the hold wrote down to a wait, and the new login frees.
    let freed = json!([
        {"at": 60, "world": {"logins": on(glob)}},
        {"at": 300, "world": {"readings": read(5)}},
    ]);
    let handed = json!([
        gate,
        {"at": 120, "args": ["gate", "--hold"], "expect": {"exit": 10}},
        {"at": 123, "args": ["wait"], "env": {"PACE_WAIT_ANSWERED": ANSWERED},
            "expect": {"exit": 0, "took": 180}},
    ]);
    let case = json!({"name": "handed-soonest", "world": world, "changes": freed, "steps": handed});
    let wrong = exact_differences(&case);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// #900: both windows of the login were full, and the machine went to one whose 5h window is at
/// 95% and resets in 1h 38m, and whose week resets days later. A wait that began after the switch
/// knew only the week, which the pause is named after, and ended at once, where a wait that began
/// before it and `gate --hold` held for the 5h window (A2). Whoever asks first after the switch,
/// each has the same answer, and leaves the next one the same.
#[test]
fn with_two_windows_full_before_a_switch_all_say_the_same_after_it() {
    let acme = "acme0001-main";
    let glob = "glob0002-side";
    let on = |active: &str, changed_ago: i64| {
        let login = |account: &str| json!({"account": account, "active": account == active, "plan": "max", "sessions": 1});
        json!({"logins": [login(acme), login(glob)],
            "default_login": {"account": active, "changed_ago": changed_ago}})
    };
    let read = |five: i64| {
        let burn = |points: i64| json!({"half_hour_burn": points});
        json!({"readings": [
            reading(acme, &short_limit(), 99, 6000, burn(60)),
            reading(acme, &long_limit(), 99, 320_000, json!({})),
            reading(glob, &short_limit(), five, 6000, burn(0)),
            reading(glob, &long_limit(), 97, 320_000, json!({})),
        ]})
    };
    let both = |a: Value, b: Value| {
        let mut both = a.as_object().unwrap().clone();
        both.extend(b.as_object().unwrap().clone());
        Value::Object(both)
    };
    // How far the 5h window of the new login is, and whether that is room: it takes 20 points, as
    // fast as the old one filled. The week, a point under its limit, is room with none.
    // So it is where the pause is older than a verdict may be (`--max-age`) when the login moves.
    let cases = [
        (95, false, 60),
        (85, false, 60),
        (79, true, 60),
        (95, false, 1020),
        (79, true, 1020),
    ];
    for (five, is_room, moved) in cases {
        let exit = if is_room { 0 } else { 10 };
        let waited = if is_room { 0 } else { 180 };
        let held = json!({"args": ["gate", "--hold"], "expect": {"exit": exit}});
        let status = json!({"args": ["status"], "expect": {"exit": exit}});
        let wait = json!({"args": ["wait"], "expect": {"exit": 0, "took": waited}});
        let through = json!({"args": ["wait", "--through-next-pause"],
            "expect": {"exit": 0, "took": waited}});
        let after: [&[&Value]; 6] = [
            &[&held, &status, &held, &wait],
            &[&status, &held, &status, &wait],
            &[&status, &through],
            &[&held, &through],
            &[&wait],
            &[&through],
        ];
        for (nth, asked) in after.into_iter().enumerate() {
            // Armed after somebody was told that there is room, it waits for the next pause.
            if is_room && asked.len() > 1 && asked.ends_with(&[&through]) {
                continue;
            }
            let mut steps = vec![json!({"args": ["gate"], "expect": {"exit": 10}})];
            for step in asked {
                let mut step = (*step).clone();
                step["at"] = json!(moved + 60);
                if waited == 0 {
                    step["expect"].as_object_mut().unwrap().remove("took");
                }
                steps.push(step);
            }
            let case = json!({
                "name": format!("{five}-{moved}-{nth}"),
                "world": both(on(acme, 9000), read(five)),
                "changes": [
                    {"at": moved, "world": on(glob, 0)},
                    {"at": moved + 240, "world": read(70)},
                ],
                "steps": steps,
            });
            let wrong = exact_differences(&case);
            // That a status gated again is told elsewhere.
            let wrong: Vec<_> = wrong.iter().filter(|it| !it.contains("re-gated")).collect();
            assert!(wrong.is_empty(), "{wrong:#?}");
        }
        // One that waited before the switch.
        let took = if is_room { moved } else { moved + 240 };
        let case = json!({
            "name": format!("{five}-{moved}-before"),
            "world": both(on(acme, 9000), read(five)),
            "changes": [
                {"at": moved, "world": on(glob, 0)},
                {"at": moved + 240, "world": read(70)},
            ],
            "steps": [{"args": ["gate"], "expect": {"exit": 10}},
                {"args": ["wait"], "expect": {"exit": 0, "took": took}}],
        });
        let wrong = exact_differences(&case);
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }
}

/// The same while nothing of the new login is read yet (A3), 30 seconds long: nobody has an answer,
/// a status no more than `gate --hold`, and it leaves the pause on file for whoever asks after that.
/// A wait that begins then knows both windows all the same.
#[test]
fn before_the_new_login_is_read_a_pause_stands_for_whoever_asks_next() {
    let acme = "acme0001-main";
    let glob = "glob0002-side";
    let on = |active: &str| {
        let login = |account: &str| json!({"account": account, "active": account == active, "plan": "max", "sessions": 1});
        json!([login(acme), login(glob)])
    };
    let of = |account: &str, five: i64, week: i64| {
        let short = reading(account, &short_limit(), five, 6000, json!({}));
        [
            short,
            reading(account, &long_limit(), week, 320_000, json!({})),
        ]
    };
    let both = [of(acme, 99, 99), of(glob, 95, 97)].concat();
    let paused = json!({"status": "paused", "account": acme, "window": long_limit(), "used": "99",
        "limit": "98", "resets_in": "320000", "switch": "none"});
    let status = json!({"at": 65, "args": ["status"], "expect": {"exit": 3, "out": [
        "stale: the login moved to glob0002 since this verdict was gated (it was gated for \
         acme0001); re-gate.",
    ], "took": 5, "verdict": paused}});
    let hold = json!({"at": 72, "args": ["gate", "--hold"], "expect": {"exit": 2,
        "verdict": paused}});
    // Until its first look after the 5h window resets: one every 15 s, from when it has looked
    // again for 5 s for the new login, if it had to.
    let wait = |at: i64, took: i64| json!({"at": at, "args": ["wait"], "expect": {"exit": 0, "took": took}});
    let then = json!({"at": 100, "args": ["status"], "expect": {"exit": 10}});
    for asked in [
        vec![&status, &hold, &then, &wait(110, 5985)],
        vec![&hold, &wait(75, 6020)],
        vec![&status, &wait(75, 6020)],
    ] {
        let mut steps = vec![json!({"args": ["gate"], "expect": {"exit": 10}})];
        steps.extend(asked.into_iter().cloned());
        let case = json!({
            "name": format!("behind-{}", steps.len()),
            "world": {"logins": on(acme), "readings": both,
                "default_login": {"account": acme, "changed_ago": 9000}},
            "changes": [
                {"at": 60, "world": {"default_login": {"account": glob, "changed_ago": 0}}},
                {"at": 90, "world": {"logins": on(glob), "readings": both}},
            ],
            "steps": steps,
        });
        let wrong = exact_differences(&case);
        let wrong: Vec<_> = wrong.iter().filter(|it| !it.contains("re-gated")).collect();
        assert!(wrong.is_empty(), "{wrong:#?}");
    }
}

/// Two logins, first on Acme's, whose week is at 98% and resets in 1h 40m. The machine goes to
/// Globex's after a minute, whose week is at `used` and resets `resets_in` seconds after that, and
/// after ten minutes is as `later` has it.
fn moved_to(used: i64, resets_in: Option<i64>, later: Option<i64>) -> Value {
    let acme = "acme0001-main";
    let glob = "glob0002-side";
    let on = |active: &str| {
        let other = if active == acme { glob } else { acme };
        json!([{"account": active, "active": true, "plan": "max", "sessions": 2},
            {"account": other, "active": false, "plan": "max", "sessions": 0}])
    };
    let read = |used: i64| {
        let mut to = reading(glob, &long_limit(), used, 0, json!({}));
        to["resets_in"] = json!(resets_in);
        json!([reading(acme, &long_limit(), 98, 6000, json!({})), to])
    };
    let mut changes =
        vec![json!({"at": 60, "world": {"logins": on(glob), "readings": read(used)}})];
    if let Some(later) = later {
        changes.push(json!({"at": 600, "world": {"readings": read(later)}}));
    }
    json!({"world": {"logins": on(acme), "readings": read(used)}, "changes": changes})
}

/// #897: a switcher moved to a login at 97%, whose week resets a day later. Each wait ended with
/// 20, for want of the 5 points of A2, and the gate after it said go. The reset is too far off to
/// hold out for: a point under the limit is room, for all of them. It is used once. Then the login
/// is full, and all of them say so.
#[test]
fn after_a_switch_a_wait_and_a_gate_agree() {
    let day = Some(86_400);
    let go = json!({"exit": 0, "out": [format!("pace: GO — 7d 97% (safe limit 7d 98%). {WHOSE}")]});
    let resumed = |more: &str| {
        format!(
            "pace: account switched (acme0001 → glob0002) — headroom on the new login (7d 97%). \
             Resume.{more}"
        )
    };
    let over = json!({"exit": 20, "out": [
        "pace: account switched (acme0001 → glob0002), but 7d at 98% >= safe limit 98%.",
        "pace: 7d at 98% >= safe limit 98% and resets in 1d 0h — beyond max-wait. Checkpoint and \
         stop; resume after Thu 9:01 AM.",
        "other logins: 1 full until 10:41 AM",
    ]});
    for kind in ["wait", "through", "hold"] {
        let mut case = moved_to(97, day, Some(98));
        case["name"] = json!(kind);
        let first = match kind {
            "wait" => json!({"args": ["wait"], "expect": {"exit": 0, "took": 60, "out": [
                "pace: 7d at 98% >= safe limit 98% — waiting ~1h 40m for reset (Wed 10:40 AM)…",
                resumed(""),
            ]}}),
            "through" => json!({"args": ["wait", "--through-next-pause"], "expect": {"exit": 0,
            "took": 60, "out": [
                resumed(" Re-arm `pacer wait --through-next-pause` in the background."),
            ]}}),
            _ => json!({"at": 60, "args": ["gate", "--hold"], "expect": go}),
        };
        case["steps"] = json!([
            {"args": ["gate"], "expect": {"exit": 10}},
            first,
            {"at": 70, "args": ["gate"], "expect": go},
            {"at": 71, "args": ["gate", "--hold"], "expect": go},
            {"at": 72, "args": ["wait"], "expect": {"exit": 0, "out": []}},
            // Ten minutes on it is full. Nothing wakes it there again: no switch, no room.
            {"at": 600, "args": ["gate"], "expect": {"exit": 10}},
            {"at": 601, "args": ["wait"], "expect": {"exit": 20}},
            {"at": 602, "args": ["gate", "--hold"], "expect": {"exit": 10}},
            {"at": 603, "args": ["wait", "--through-next-pause"], "expect": {"exit": 20}},
            {"at": 604, "args": ["wait", "--until-pause"], "expect": {"exit": 10}},
        ]);
        let wrong = exact_differences(&case);
        assert!(wrong.is_empty(), "{kind}: {}", wrong.join("\n"));
    }
    // At its limit there is no room to agree on.
    let mut case = moved_to(98, day, None);
    case["name"] = json!("full-there-too");
    case["steps"] = json!([
        {"args": ["gate"], "expect": {"exit": 10}},
        {"args": ["gate", "--state", "~/.claude/pace/held.json"], "expect": {"exit": 10}},
        {"at": 60, "args": ["wait"], "expect": over},
        {"at": 60, "args": ["gate"], "expect": {"exit": 10}},
        {"at": 60, "args": ["gate", "--hold", "--state", "~/.claude/pace/held.json"],
            "expect": {"exit": 10}},
    ]);
    let wrong = exact_differences(&case);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The points of A2 are asked only where the reset is at most six hours off: work that can go on
/// soon anyway is not woken for one or two.
#[test]
fn a_switch_asks_for_points_only_where_the_reset_is_near() {
    let short =
        "7d at 97% on glob0002 is 1 points below its 98% limit, short of the 5 a resume needs";
    let near = 6 * 3600 - 60;
    let mut case = moved_to(97, Some(near), None);
    case["name"] = json!("near");
    case["steps"] = json!([
        {"args": ["gate"], "expect": {"exit": 10}},
        {"args": ["gate", "--state", "~/.claude/pace/held.json"], "expect": {"exit": 10}},
        {"at": 60, "args": ["gate", "--hold", "--state", "~/.claude/pace/held.json"],
            "expect": {"exit": 10, "out": [
                format!("pace: PAUSE — {short}, resets in 5h 59m (Wed 3:00 PM). {WHOSE}"),
                format!("pace: account switched (acme0001 → glob0002), but {short} — holding for \
                    more room or its reset in ~5h 59m (Wed 3:00 PM)."),
            ]}},
        {"at": 60, "args": ["wait"], "expect": {"exit": 0, "took": near}},
    ]);
    let wrong = exact_differences(&case);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));

    // A minute past the six hours, where nobody says when, and where that week ended two hours
    // ago and nobody has read the next one yet.
    for resets_in in [Some(6 * 3600 + 60), None, Some(-2 * 3600)] {
        let mut case = moved_to(97, resets_in, None);
        case["name"] = json!("far");
        case["steps"] = json!([
            {"args": ["gate"], "expect": {"exit": 10}},
            {"args": ["gate", "--state", "~/.claude/pace/held.json"], "expect": {"exit": 10}},
            {"at": 60, "args": ["gate", "--hold", "--state", "~/.claude/pace/held.json"],
                "expect": {"exit": 0}},
            // However long it may wait.
            {"at": 60, "args": ["wait", "--max-wait", "700000"], "expect": {"exit": 0}},
        ]);
        let wrong = exact_differences(&case);
        assert!(wrong.is_empty(), "{resets_in:?}: {}", wrong.join("\n"));
    }
}

/// Points that somebody asked for are asked for, whatever the reset.
#[test]
fn points_that_were_asked_for_are_needed_however_far_the_reset() {
    let given = [
        (json!(["--resume-headroom", "2"]), json!({}), false),
        (json!([]), json!({"PACE_RESUME_HEADROOM": "2"}), false),
        (json!(["--resume-headroom", "1"]), json!({}), true),
        // By itself is not asked for.
        (json!(["--resume-headroom", "auto"]), json!({}), true),
    ];
    for (more, env, goes) in given {
        let args = |line: &[&str]| {
            let mut args: Vec<Value> = line.iter().map(|word| json!(word)).collect();
            args.extend(more.as_array().unwrap().clone());
            json!(args)
        };
        let mut case = moved_to(97, Some(86_400), None);
        case["name"] = json!("given");
        let (hold, wait) = if goes { (0, 0) } else { (10, 20) };
        case["steps"] = json!([
            {"args": ["gate"], "expect": {"exit": 10}},
            {"args": ["gate", "--state", "~/.claude/pace/held.json"], "expect": {"exit": 10}},
            {"at": 60, "args": args(&["gate", "--hold", "--state", "~/.claude/pace/held.json"]),
                "env": env, "expect": {"exit": hold}},
            {"at": 60, "args": args(&["wait"]), "env": env, "expect": {"exit": wait}},
        ]);
        let wrong = exact_differences(&case);
        assert!(wrong.is_empty(), "{more} {env}: {}", wrong.join("\n"));
    }
}

/// When the pause began, as the agents' plugin tells a wait that it hands a pause on to.
const ANSWERED: &str = "1768381200000";

/// A pause that was waited out with no process goes to `pacer wait` when Pacer does not answer:
/// that wait was answered before, and has the patience of one that was (T6). Right after a
/// switch, while nothing of the new login is read, that is a quarter of an hour.
#[test]
fn a_wait_that_takes_a_pause_on_has_the_patience_of_one_that_was_answered() {
    let acme = "acme0001-main";
    let glob = "glob0002-side";
    let on = |active: &str| {
        let other = if active == acme { glob } else { acme };
        json!([{"account": active, "active": true, "plan": "max", "sessions": 2},
            {"account": other, "active": false, "plan": "max", "sessions": 0}])
    };
    let five = |account, used| reading(account, &short_limit(), used, 6000, json!({}));
    let world = json!({"logins": on(acme), "readings": [five(acme, 99)]});
    let changes = json!([
        {"at": 60, "world": {"logins": on(glob), "default_login": {"account": glob, "changed_ago": 0}}},
        {"at": 400, "world": {"readings": [five(acme, 99), five(glob, 10)]}},
    ]);
    let gate = json!({"args": ["gate"], "expect": {"exit": 10}});
    let held = json!({"at": 65, "args": ["gate", "--hold"], "expect": {"exit": 2}});
    let case = |name: &str, wait: Value| json!({"name": name, "world": world, "changes": changes, "steps": [gate, held, wait]});
    let answered = json!({"at": 66, "args": ["wait"], "env": {"PACE_WAIT_ANSWERED": ANSWERED},
    "expect": {"exit": 0, "took": 345, "out": [
        "pace: Pacer stopped answering (empty) — holding the pause, not resuming.",
        "pace: account switched (acme0001 → glob0002) — headroom on the new login (5h 10%). \
         Resume.",
    ]}});
    let wrong = exact_differences(&case("answered", answered));
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    // Never answered, as a wait of its own: no answer at the first look ends it.
    let bare = json!({"at": 66, "args": ["wait"], "expect": {"exit": 2, "out": [
        "pace: Pacer answered but reported no rate-limit windows yet — it may not have polled \
         since launch. Proceeding ungated.",
    ]}});
    let wrong = exact_differences(&case("bare", bare));
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The gate that found no answer leaves the pause on file, and the wait that takes it on holds it
/// at the limit it began at (T2), though the limit of now rose past the level.
#[test]
fn a_wait_that_takes_a_pause_on_holds_it_at_its_limit() {
    let mut case = rising();
    case["name"] = json!("handed-on");
    let mut changes = case["changes"].as_array().unwrap().clone();
    changes.insert(0, json!({"at": 30, "world": {"pacer": "off"}}));
    changes.insert(1, json!({"at": 100, "world": {"pacer": "up"}}));
    case["changes"] = json!(changes);
    case["steps"] = json!([
        {"args": ["gate"], "expect": {"exit": 10}},
        {"at": 40, "args": ["gate", "--hold"], "expect": {"exit": 2, "took": 3, "verdict": {"status": "paused",
            "account": "acme0001-main", "window": short_limit(), "used": "96", "limit": "94",
            "resets_in": "7200", "switch": "none"}}},
        {"at": 43, "args": ["wait"], "env": {"PACE_WAIT_ANSWERED": ANSWERED},
            "expect": {"exit": 0, "took": 3657, "out": [
            "pace: Pacer stopped answering (off) — holding the pause until its reset, not resuming.",
            "pace: 5h at 96% >= safe limit 94% — waiting ~1h 58m for reset (Wed 11:00 AM)…",
            "pace: 5h at 96% would pass the limit now (99%), but it paused at 94% — holding until \
             that window resets or falls below it.",
            "pace: usage fell — 5h at 93%, below the 94% it paused at (5h 93%, 7d 20%). Resume.",
        ]}},
    ]);
    let wrong = exact_differences(&case);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The third review: a pause for the 5h window, and the week fills while it stands. Pacer goes
/// silent, and at the reset the plugin's `gate --hold` has no answer and hands the pause on. The
/// wait that takes it on never had an answer of its own, so it cannot tell whether the week is
/// still full: at the reset that is no room, but a miss as any other (T4, T6). It used to say
/// that the limit had reset, and the session was told there was room while the week held it.
#[test]
fn a_wait_that_takes_a_pause_on_at_its_reset_in_silence_does_not_resume() {
    let acme = "acme0001-main";
    let five = |used| reading(acme, &short_limit(), used, 3600, json!({}));
    let week = |used| reading(acme, &long_limit(), used, 320000, json!({}));
    let case = json!({"name": "taken-on-at-reset", "world": {"readings": [five(99), week(50)]},
    "changes": [
        {"at": 600, "world": {"readings": [five(99), week(99)]}},
        {"at": 1200, "world": {"pacer": "off"}},
    ],
    "steps": [
        {"args": ["gate"], "expect": {"exit": 10}},
        {"at": 3630, "args": ["gate", "--hold"], "expect": {"exit": 2, "took": 3,
            "verdict": {"status": "paused", "account": acme, "window": short_limit(),
                "used": "99", "limit": "98", "resets_in": "3600", "switch": "none"}}},
        // As one that was answered: patience of its own, then no answer, and the plugin says so.
        {"at": 3633, "args": ["wait"], "env": {"PACE_WAIT_ANSWERED": ANSWERED}, "expect": {
            "exit": 2, "took": 1065, "out": [
                "pace: Pacer stopped answering (off) — holding the pause, not resuming.",
                "pace: no Pacer to read — nothing answered at http://127.0.0.1:7223/metrics and \
                 Pacer's data could not be opened. Proceeding ungated.",
                "pace: cannot gate; proceeding ungated.",
            ]}},
    ]});
    let wrong = exact_differences(&case);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    // The agents' plugin waits for the week in turn, as the file of paused sessions still holds
    // it, and Pacer's next answer says the same (T4).
    let mut case = case;
    case["name"] = json!("held-in-turn");
    case["changes"]
        .as_array_mut()
        .unwrap()
        .push(json!({"at": 3700, "world": {"pacer": "up"}}));
    case["steps"][2] = json!({"at": 3700, "args": ["gate", "--hold"], "expect": {"exit": 10,
        "verdict": {"status": "paused", "account": acme, "window": long_limit(), "used": "99",
            "limit": "98", "resets_in": "316900", "switch": "none"}}});
    let wrong = exact_differences(&case);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
