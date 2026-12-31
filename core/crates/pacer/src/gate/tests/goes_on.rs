//! A wait that goes on as another build (`wait/goes_on.rs`): what it takes along, and that it ends
//! as it would have. Every other case with a wait in it holds that too: each is played once more
//! with an update before every look (`world.rs`).

use serde_json::{Value, json};

use super::super::wait::Along;
use super::super::{Env, process_id};
use super::plain::{long_limit, reading, short_limit};
use super::world::{came_of, exact_differences, left_by};

const VARIABLE: &str = "PACE_WAIT_GOES_ON";
const ACME: &str = "acme0001-main";

/// What the first version that could go on wrote, with everything in it that can be. Every later
/// version has to read this, and take each part for what it was. So it is never changed: a field
/// that is added since is in none of it.
const FIRST: &str = r#"{
  "v": 1, "pid": 0, "parent": 4711, "pacing": "informed",
  "settings": {
    "model": "claude-opus-5-5", "modelNote": "found from the session", "isLast": true,
    "auto": true, "window": "all", "account": "acme0001-main", "margin": 5, "eta": 600,
    "cap": "safe", "headroom": 7
  },
  "listed": true,
  "at": {"pause": {
    "wait": {
      "armed": true,
      "held": {"stop": {
        "id": "short", "label": "S", "account": "acme0001-main", "percent": 99.5, "limit": 98.0,
        "safe": 98, "resetsIn": 600, "othersUndated": true, "why": "limit", "fromSafe": true
      }, "resets": 1768381800000},
      "model": "claude-opus-5-5", "isOfOthers": true, "undatedSince": 1768381200000,
      "announced": true, "riseSaid": true, "lagSaid": true,
      "patience": {"answered": true, "missed": 3}, "silentSince": 1768381300000,
      "full": [{
        "id": "long", "label": "L", "account": "acme0001-main", "percent": 100.0, "limit": 93.0,
        "safe": 98, "resetsIn": null, "othersUndated": false, "why": {"room": 5}, "fromSafe": false
      }],
      "knowsFull": true, "burns": [["acme0001-main", "short", 33.5]],
      "lastLook": 1768381400000,
      "switching": {
        "answerSaid": true, "firstDue": 1768381500000, "forRoom": true, "forSwitch": true,
        "graceSince": 1768381500001, "lapseSince": 1768381500002, "lastFresh": {
          "updated": 1768381500008, "holding": true, "targets": ["glob0002"], "active": "acme0001",
          "nextRoom": 1768381500009, "spare": true, "nextSpare": 1768381500010
        },
        "roomDue": [1768381500003, 1768381500011], "roomHeld": 1768381500004, "roomSaid": 1768381500005,
        "staleSince": 1768381500006, "unansweredSince": 1768381500007
      },
      "sooner": {"stop": {
        "id": "short", "label": "S", "account": "glob0002-side", "percent": 98.0, "limit": 98.0,
        "safe": 98, "resetsIn": 60, "othersUndated": false, "why": "limit", "fromSafe": true
      }, "resets": 1768381700000},
      "soonerSince": 1768381600000
    },
    "isHeld": true, "wasHeld": true, "isChecked": true, "isFirst": true
  }}
}"#;

/// The same of one that waits for a pause.
const FIRST_IN_ROOM: &str = r#"{
  "v": 1, "pid": 0, "parent": null, "pacing": "gate",
  "settings": {
    "model": "", "modelNote": "", "isLast": false, "auto": false, "window": "all", "account": "",
    "margin": 0, "eta": 0, "cap": "90", "headroom": null
  },
  "listed": null,
  "at": {"room": {
    "started": 1768381200000, "patience": {"answered": true, "missed": 2}, "isChecked": true
  }}
}"#;

/// One that this process left.
fn own(text: &str) -> Value {
    let mut left: Value = serde_json::from_str(text).unwrap();
    left["pid"] = json!(process_id());
    left
}

fn read(left: &Value) -> Option<Along> {
    let left = (VARIABLE.to_owned(), left.to_string());
    Along::left_in(&[left].into_iter().collect::<Env>())
}

/// Whether all of `before` is in `now` by the same names, whatever else is.
fn has(now: &Value, before: &Value) -> bool {
    match before {
        Value::Object(all) => all.iter().all(|(name, it)| has(&now[name], it)),
        it => now == it,
    }
}

#[test]
fn what_the_first_version_left_is_read_for_good() {
    for first in [FIRST, FIRST_IN_ROOM] {
        let left = own(first);
        let along: Along = serde_json::from_value(left.clone()).unwrap();
        assert_eq!(read(&left).as_ref(), Some(&along));
        let again = serde_json::to_value(&along).unwrap();
        assert!(has(&again, &left), "{left}\nhas become\n{again}");
    }
}

/// Somebody can go back to an older build, which knows less.
#[test]
fn what_a_later_version_adds_is_passed_over() {
    fn add(to: &mut Value) {
        match to {
            Value::Object(all) => {
                // The one of the two loops that it is in, and the reason of a stop, are a choice.
                let is_choice = all.contains_key("pause") || all.contains_key("room");
                all.values_mut().for_each(add);
                if !is_choice {
                    all.insert("later".into(), json!({"more": [1, "two"]}));
                }
            }
            Value::Array(all) if all.first().is_some_and(Value::is_object) => {
                all.iter_mut().for_each(add);
            }
            _ => {}
        }
    }
    for first in [FIRST, FIRST_IN_ROOM] {
        let mut left = own(first);
        let along = read(&left);
        add(&mut left);
        assert!(left["at"].to_string().contains("later"));
        assert_eq!(read(&left), along);
        assert!(along.is_some());
    }
}

fn limits(short: i64, long: i64) -> Value {
    json!([
        reading(ACME, &short_limit(), short, 600, json!({})),
        reading(ACME, &long_limit(), long, 320_000, json!({})),
    ])
}

/// Then it is a wait that begins, by the verdict on file, as each was before.
#[test]
fn what_cannot_be_read_or_is_of_another_process_is_nothing() {
    let mut newer = own(FIRST_IN_ROOM);
    newer["v"] = json!(2);
    let mut others = own(FIRST_IN_ROOM);
    others["pid"] = json!(process_id() + 1);
    let mut half = own(FIRST_IN_ROOM);
    half.as_object_mut().unwrap().remove("at");
    let mut unknown = own(FIRST_IN_ROOM);
    unknown["at"] = json!({"later": {}});
    let case = |left: Option<&str>| {
        let env = left.map_or(json!({}), |left| json!({VARIABLE: left}));
        json!({"name": "a new wait", "env": env, "world": {"readings": limits(99, 30)},
            "steps": [{"args": ["gate"]}, {"at": 20, "args": ["wait"]}]})
    };
    let begun = came_of(&case(None));
    assert_eq!(begun[1]["exit"], 0);
    let texts = [newer, others, half, unknown].map(|left| {
        assert_eq!(read(&left), None, "{left}");
        left.to_string()
    });
    for left in texts
        .iter()
        .map(String::as_str)
        .chain(["", "{}", "{\"v\":1"])
    {
        assert_eq!(came_of(&case(Some(left))), begun, "{left}");
    }
}

/// Each kind of wait, by what a person reads of it: one wait, that says everything once, and ends
/// when it would have, however often Pacer was updated meanwhile.
#[test]
fn each_kind_of_wait_ends_as_it_would_have() {
    let full = json!({"readings": limits(99, 30)});
    let room = json!({"readings": limits(40, 30)});
    let full_later = json!([{"at": 100, "world": full}]);
    let by_model = json!({"readings": [
        reading(ACME, &short_limit(), 99, 600, json!({})),
        reading(ACME, "weekly_scoped|Fable|", 99, 9000, json!({})),
    ]});
    let undated = json!({"readings": [
        {"account": ACME, "window": short_limit(), "used": 99, "resets_in": null, "read_ago": 60},
    ]});
    let waiting = "pace: 5h at 99% >= safe limit 98% — waiting ~10m for reset (Wed 9:10 AM)…";
    let over =
        "pace: reset — the 5h window rolled over; headroom restored (5h 99%, 7d 30%). Resume.";
    let no_pause = "pace: room through 1m of watching, no pause (--max-wait). Re-arm `pacer wait \
         --until-pause` in the background while the work goes on.";
    let kinds = [
        (
            "plain",
            &full,
            json!([]),
            json!([{"args": ["wait"], "expect": {"exit": 0, "took": 600, "out": [waiting, over]}}]),
            "pause",
        ),
        (
            "until a pause",
            &room,
            full_later.clone(),
            json!([{"args": ["wait", "--until-pause"], "expect": {"exit": 10, "took": 105, "out": [
                "pace: PAUSE — 5h at 99% >= safe limit 98%, resets in 9m (Wed 9:11 AM).",
            ]}}]),
            "room",
        ),
        // Its time counts from its start, not from the last update.
        (
            "until a pause that does not come",
            &room,
            json!([]),
            json!([{"args": ["wait", "--until-pause", "--max-wait", "100"], "expect":
            {"exit": 0, "took": 105, "out": [
                no_pause,
            ]}}]),
            "room",
        ),
        // In room, and then in the pause that it is for: that it had come goes along.
        (
            "through the next pause",
            &room,
            full_later,
            json!([{"args": ["wait", "--through-next-pause"], "expect":
            {"exit": 0, "took": 705, "out": [
                format!("{over} Re-arm `pacer wait --through-next-pause` in the background."),
            ]}}]),
            "pause",
        ),
        (
            "a pause with no end",
            &undated,
            json!([]),
            json!([{"args": ["wait", "--max-wait", "100"], "expect":
            {"exit": 20, "took": 105, "out": [
                "pace: 5h at 99% >= safe limit 98% — waiting ~? for reset (?)…",
                "pace: 5h at 99% >= safe limit 98%, and nothing says when it resets. No room in \
                 1m of waiting (--max-wait). Checkpoint and stop; tell the user.",
            ]}}]),
            "pause",
        ),
        // The window that was named was found: it can be missing for a while (T3, W5).
        (
            "of one window",
            &full,
            json!([{"at": 100, "world": {"readings": [
                reading(ACME, &long_limit(), 30, 320_000, json!({})),
            ]}}]),
            json!([{"args": ["wait", "--window", "5h"], "expect": {"exit": 0, "took": 600, "out": [
                waiting,
                "pace: reset — the 5h window rolled over; headroom restored (no level of a \
                 window that counts). Resume.",
            ]}}]),
            "pause",
        ),
        (
            "until a pause of one window",
            &room,
            json!([{"at": 50, "world": {"readings": [
                reading(ACME, &long_limit(), 30, 320_000, json!({})),
            ]}}]),
            json!([{"args": ["wait", "--until-pause", "--window", "5h", "--max-wait", "100"],
                "expect": {"exit": 0, "took": 105, "out": [no_pause]}}]),
            "room",
        ),
        // Of the gate before it: its model, whose limits alone count, and the points it asked for.
        (
            "taken over from a gate",
            &by_model,
            json!([]),
            json!([
                {"args": ["gate", "--model", "opus", "--margin", "20"], "expect": {"exit": 10}},
                {"at": 20, "args": ["wait"], "expect": {"exit": 0, "took": 585, "out": [
                    "pace: waiting by the gate's settings (--margin 20, --model opus).",
                    "pace: 5h at 99% >= safe limit 98% − 20 — waiting ~9m for reset (Wed 9:10 AM)…",
                    "pace: reset — the 5h window rolled over; headroom restored (5h 99%). Resume.",
                ]}},
            ]),
            "pause",
        ),
    ];
    for (name, world, changes, steps, loop_) in kinds {
        let case = json!({"name": name, "world": world, "changes": changes, "steps": steps});
        let wrong = exact_differences(&case);
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
        // It did go on as another build at each look, last in this loop.
        let left = left_by(&case);
        let last: Value = serde_json::from_str(left.last().unwrap()).unwrap();
        assert!(left.len() >= 7, "{name}: {}", left.len());
        assert!(last["at"].get(loop_).is_some(), "{name}: {last}");
        // Whoever looks at this user's processes reads it: there is no folder in it.
        assert!(
            left.iter().all(|left| !left.contains('/')),
            "{name}: {last}"
        );
    }
}

/// `pacer mode` counts for what a session asks after it, and not for a wait that is on its way.
#[test]
fn a_wait_shows_what_it_showed_whatever_the_session_says_since() {
    let world = json!({"readings": limits(99, 30), "mode_file": "{\"mode\": \"informed\"}"});
    let case = json!({
        "name": "informed", "env": {"CLAUDE_CODE_SESSION_ID": "s-acme"}, "world": world,
        "changes": [{"at": 100, "world": {"mode_file": "{\"mode\": \"gate\"}"}}],
        "steps": [{"args": ["wait"], "expect": {"exit": 0, "took": 600, "out": [
            "pace: 5h at 99% >= safe limit 98% — waiting ~10m for reset (Wed 9:10 AM)…",
            "pace: reset — the 5h window rolled over; headroom restored (5h 99%, 7d 30%). Resume.",
        ]}}],
    });
    let wrong = exact_differences(&case);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
