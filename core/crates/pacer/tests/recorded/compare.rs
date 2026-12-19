//! What came of a step beside what the Mac app's program did.

use serde_json::{Map, Value, json};

use super::{object, texts};

/// How far apart two looks of a wait are, if it was not told, and at least.
const INTERVAL: f64 = 15.0;
const SHORTEST: f64 = 5.0;

pub fn differences(
    step: &Value,
    recorded: &Map<String, Value>,
    came: &Map<String, Value>,
) -> Vec<String> {
    let args = texts(&step["args"]);
    let interval = args.iter().position(|arg| arg == "--interval");
    let interval = interval.and_then(|at| args[at + 1].parse().ok());
    let interval = f64::max(interval.unwrap_or(INTERVAL), SHORTEST);
    let get = |of: &Map<String, Value>| of.get("took").and_then(Value::as_f64).unwrap_or(0.0);
    // This one wakes at a reset and at a new reading, not at the next look.
    let sooner = get(recorded) - get(came);
    let is_sooner = args[0] == "wait" && sooner > 0.0 && sooner < interval;

    let mut wrong = vec![];
    for (what, recorded) in recorded {
        let nothing = Value::Null;
        let came = came.get(what).unwrap_or(&nothing);
        let is_same = match what.as_str() {
            // How often the Mac app's API was asked.
            "reads" => true,
            "took" => is_sooner || came == recorded,
            "verdict" => verdict(came, is_sooner) == verdict(recorded, is_sooner),
            "out" => lines(came) == lines(recorded),
            _ => came == recorded,
        };
        if !is_same {
            wrong.push(format!("{what}:\n  recorded {recorded}\n  came     {came}"));
        }
    }
    wrong
}

/// The app does not say that a reading is the first one, because it has read for days.
fn lines(of: &Value) -> Vec<String> {
    let lines = texts(of).into_iter();
    lines
        .map(|line| line.replace(" · read for under 1 min", ""))
        .collect()
}

fn verdict(of: &Value, is_sooner: bool) -> Map<String, Value> {
    let mut verdict = object(of);
    if let Some(kept) = verdict.get_mut("kept") {
        let mut sorted = texts(kept);
        sorted.sort();
        *kept = json!(sorted);
    }
    if is_sooner {
        verdict.remove("go_until");
        verdict.remove("resets_in");
    }
    verdict
}
