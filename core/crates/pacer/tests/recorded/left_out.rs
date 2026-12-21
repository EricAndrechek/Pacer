//! Cases that tell of something only the Mac app has. They run with the arithmetic and
//! the words alone, in `src/gate/tests.rs`. And those that this program answers otherwise
//! on purpose, which its own cases there hold.

use std::cmp::Ordering;
use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::list;

const ITS_WORDS: &str = "words about the app, its API or its other commands";
const THIS_PROGRAMS_OWN: &str = "what this program does otherwise on purpose";
const BY_NAME: [(&str, &str); 9] = [
    (
        "accounts-lists-every-login",
        "plans, and sessions with no limits",
    ),
    // Here a switcher that is still on the full login has not answered it yet (R4): see
    // `OURS_INSTEAD` in `src/gate/tests.rs`.
    (
        "a-switcher-that-is-not-holding-names-no-room",
        THIS_PROGRAMS_OWN,
    ),
    (
        "a-target-that-is-this-login-is-no-switch",
        THIS_PROGRAMS_OWN,
    ),
    ("an-unknown-account-is-misconfigured", ITS_WORDS),
    ("bad-arguments", ITS_WORDS),
    ("a-session-whose-login-has-no-readings", ITS_WORDS),
    // That it stands still is known here after nine minutes, and stands for a higher limit.
    (
        "the-next-full-window-is-waited-for-in-turn",
        "a burn that it sees while it waits",
    ),
    // Here the shortest one is the first.
    (
        "the-week-has-its-own-burn",
        "windows in an order of their own",
    ),
    (
        "windows-pacer-has-never-heard-of",
        "windows in an order of their own",
    ),
];

/// What a case has that cannot be so here, if anything.
pub fn why(case: &Value) -> Option<&'static str> {
    if case.get("needs").is_some() {
        return Some("the forecast and the live estimate");
    }
    let changes = list(&case["changes"]);
    let mut worlds = vec![(0.0, &case["world"])];
    worlds.extend(changes.iter().map(|change| {
        let at = change["at"].as_f64().unwrap();
        (at, &change["world"])
    }));
    let has = |what: &str| worlds.iter().any(|(_, world)| !world[what].is_null());
    if has("profiles") {
        return Some("the login of a configuration folder");
    }
    if has("lock_held") {
        return Some("another program at the same file: see gate.rs");
    }
    let name = case["name"].as_str().unwrap();
    if let Some((_, why)) = BY_NAME.iter().find(|(left_out, _)| *left_out == name) {
        return Some(why);
    }
    let answers = |world: &Value| matches!(world["pacer"].as_str(), None | Some("up"));
    if worlds.iter().any(|(_, world)| !answers(world)) {
        return Some("the silence and the errors of an app that answers over HTTP");
    }
    let took = |step: &Value| step["expect"]["took"].as_f64().unwrap_or(0.0);
    if list(&case["steps"]).iter().any(|step| took(step) > 7_200.0) {
        return Some("hours of waiting, in which a window ends that the case leaves open");
    }
    None
}

/// Takes out the steps from where on the readings are none that a provider gives one
/// after the other, and says why. The app was told its burns in these cases; here they
/// come from the readings, so the two must agree.
pub fn cut(case: &mut Value) -> Option<&'static str> {
    let changes = list(&case["changes"]);
    let mut worlds = vec![(0.0, &case["world"])];
    worlds.extend(
        changes
            .iter()
            .map(|change| (change["at"].as_f64().unwrap(), &change["world"])),
    );
    let (until, why) = readings(&worlds)?;
    let mut ends = 0.0;
    let mut steps = list(&case["steps"]);
    steps.retain(|step| {
        let get = |of: &Value, what: &str| of[what].as_f64();
        ends = get(step, "at").unwrap_or(ends) + get(&step["expect"], "took").unwrap_or(0.0);
        ends < until
    });
    case["steps"] = steps.into();
    Some(why)
}

fn readings(worlds: &[(f64, &Value)]) -> Option<(f64, &'static str)> {
    let mut levels: BTreeMap<(String, String), Level> = BTreeMap::new();
    let mut active = None;
    for (at, world) in worlds {
        let logins = list(&world["logins"]);
        let is_active = logins.iter().find(|login| login["active"] == json!(true));
        active = is_active.map(|login| login["account"].clone()).or(active);
        let moved = &world["default_login"]["account"];
        if !moved.is_null() && active.as_ref().is_some_and(|active| active != moved) {
            return Some((*at, "limits that are behind the login of the machine"));
        }
        let mut now = BTreeMap::new();
        for reading in list(&world["readings"]) {
            let name = |key: &str| reading[key].as_str().unwrap().to_owned();
            let get = |key: &str| reading[key].as_f64();
            let half_hour = get("half_hour_burn");
            let level = Level {
                used: get("used").unwrap_or(0.0),
                resets: at + get("resets_in").unwrap_or(0.0),
            };
            let before_it = |burn: Option<f64>, hours: f64| burn.unwrap_or(0.0) * hours;
            let lowest = before_it(half_hour, 1_500.0 / 3_600.0)
                .max(before_it(get("ten_minute_burn"), 1.0 / 6.0));
            if level.used < lowest || get("read_ago").is_none() {
                return Some((*at, "a burn or an age that no readings show"));
            }
            let key = (name("account"), name("window"));
            if let Some(why) = levels.get(&key).and_then(|before| before.jumps_to(&level)) {
                return Some((*at, why));
            }
            now.insert(key, level);
        }
        let is_read = |account: &str| now.keys().any(|(other, _)| other == account);
        let is_gone = |key: &(String, String)| is_read(&key.0) && !now.contains_key(key);
        if levels.keys().any(is_gone) {
            return Some((*at, "a window that is gone"));
        }
        levels.extend(now);
    }
    None
}

struct Level {
    used: f64,
    /// In seconds from the start.
    resets: f64,
}

impl Level {
    fn jumps_to(&self, next: &Self) -> Option<&'static str> {
        /// The end of one window and the end of the next are this far apart at least.
        const HOUR: f64 = 3_600.0;
        let later = next.resets - self.resets;
        if later < -HOUR {
            return Some("a reset that moves back");
        }
        if later > HOUR {
            return None;
        }
        match next.used.total_cmp(&self.used) {
            Ordering::Less => Some("a level that falls at once"),
            Ordering::Greater => Some("a level that rises at once, as no burn says"),
            Ordering::Equal => None,
        }
    }
}
