//! Every recorded case of the Mac app's `pacer`, run through the commands.

mod plain;
#[path = "../../tests/recorded/said_otherwise.rs"]
mod said_otherwise;
mod truth;
mod world;

use std::path::PathBuf;

use serde_json::Value;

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
            // The forecast and the live estimate are the Mac app's alone for now.
            if case.get("needs").is_some() {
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
