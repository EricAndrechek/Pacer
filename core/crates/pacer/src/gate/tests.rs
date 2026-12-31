//! Every recorded case of the Mac app's `pacer`, run through the commands.

mod beside;
mod goes_on;
mod model;
mod own;
mod plain;
#[path = "../../tests/recorded/said_otherwise.rs"]
mod said_otherwise;
mod spare;
mod truth;
mod waits;
mod world;

use std::path::PathBuf;

use serde_json::Value;

/// Where this program does otherwise than the Mac app on purpose, and the case of its own
/// that says what it does instead. The recorded ones stay as they were: the Mac app's
/// tests read them too.
const OURS_INSTEAD: [(&str, &str); 2] = [
    // A switcher that is still on the full login has not answered it yet (R4).
    (
        "a-switcher-that-is-not-holding-names-no-room",
        "plain::a_switcher_that_has_not_answered_yet_is_waited_for_a_while",
    ),
    (
        "a-target-that-is-this-login-is-no-switch",
        "plain::a_switcher_that_has_not_answered_yet_is_waited_for_a_while",
    ),
];

/// Where the cases are: in this repository, or in a folder named by someone who works
/// on them.
fn cases() -> PathBuf {
    let here = || concat!(env!("CARGO_MANIFEST_DIR"), "/../../testdata/gate").into();
    std::env::var_os("PACER_GATE_CASES").map_or_else(here, PathBuf::from)
}

#[test]
fn every_recorded_case_comes_out_the_same() {
    let (mut run, mut wrong) = (0, vec![]);
    for file in std::fs::read_dir(cases()).unwrap() {
        let path = file.unwrap().path();
        if path.extension().is_none_or(|kind| kind != "json") || path.ends_with("burn.json") {
            continue;
        }
        let file: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        for case in file["vectors"].as_array().unwrap() {
            // The forecast is the Mac app's alone for now; the live estimate is the daemon's too.
            let needs = case["needs"].as_array().into_iter().flatten();
            if needs.into_iter().any(|need| need != "live") {
                continue;
            }
            let name = case["name"].as_str().unwrap_or_default();
            if OURS_INSTEAD.iter().any(|(ours, _)| *ours == name) {
                continue;
            }
            run += 1;
            wrong.extend(world::differences(case));
        }
    }
    assert!(run > 200, "only {run} cases");
    let only = std::env::var("PACER_GATE_CASE").unwrap_or_default();
    wrong.retain(|difference| difference.contains(&only));
    assert!(
        wrong.is_empty(),
        "{} differences in {run} cases\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}
