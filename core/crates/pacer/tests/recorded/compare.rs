//! What came of a step beside what the Mac app's program did.

use serde_json::{Map, Value, json};

use super::{object, texts};

/// How far apart two looks of a wait are, if it was not told, and at least.
const INTERVAL: f64 = 15.0;
const SHORTEST: f64 = 5.0;
/// A request says what its session runs for this long at least. A case says it all the time, and
/// here only a step that begins makes one: after that a go is by the last model seen, and for a
/// minute (W4). `src/gate/tests.rs` compares until when, in every case.
const TELLS_FOR: f64 = 90.0;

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
    let is_untold = get(recorded) >= TELLS_FOR;
    let verdict_of = |of: &Value| {
        let mut verdict = verdict(of, is_sooner);
        verdict.retain(|key, _| !is_untold || key != "go_until");
        verdict
    };

    let mut wrong = vec![];
    for (what, recorded) in recorded {
        let nothing = Value::Null;
        let came = came.get(what).unwrap_or(&nothing);
        let is_same = match what.as_str() {
            // How often the Mac app's API was asked.
            "reads" => true,
            "took" => is_sooner || came == recorded,
            "verdict" => verdict_of(came) == verdict_of(recorded),
            "out" => lines(came) == lines(recorded),
            _ => came == recorded,
        };
        if !is_same {
            wrong.push(format!("{what}:\n  recorded {recorded}\n  came     {came}"));
        }
    }
    wrong
}

/// The lines, in this program's words (`said_otherwise`).
fn lines(of: &Value) -> Vec<String> {
    texts(of)
        .iter()
        .map(|line| super::said_otherwise::line_in_our_words(line))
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
