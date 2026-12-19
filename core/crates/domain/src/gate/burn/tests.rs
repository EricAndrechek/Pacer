use std::path::PathBuf;

use serde_json::Value;

use super::*;

const HOUR_MS: i64 = 60 * MINUTE_MS;
const NOW: UtcMs = UtcMs(1_768_381_200_000);

/// `(seconds ago, percent, seconds until it resets)`
fn readings(of: &[(i64, f64, Option<i64>)]) -> Vec<Reading> {
    let at = |seconds: i64| UtcMs(NOW.0 + seconds * SECOND_MS);
    let mut all: Vec<_> = of
        .iter()
        .map(|(ago, percent, resets)| Reading {
            at: at(-ago),
            percent: *percent,
            resets: resets.map(at),
        })
        .collect();
    all.sort_by(|a, b| a.at.cmp(&b.at).then(a.percent.total_cmp(&b.percent)));
    all
}

/// The burns that the Mac app worked out, with the readings it had.
#[test]
fn every_recorded_burn_comes_out() {
    let Some(folder) = cases() else { return };
    let file = std::fs::read_to_string(folder.join("burn.json")).unwrap();
    let file: Value = serde_json::from_str(&file).unwrap();
    let cases = file["vectors"].as_array().unwrap();
    assert!(cases.len() >= 19);
    for case in cases {
        let rows: Vec<_> = case["readings"].as_array().unwrap().iter().collect();
        let rows: Vec<_> = rows
            .iter()
            .map(|row| {
                let ago = row[0].as_f64().unwrap() as i64;
                (ago, row[1].as_f64().unwrap(), row[2].as_i64())
            })
            .collect();
        let window = case["window"].as_str().unwrap();
        let length = if window.ends_with("hour") { 5 } else { 7 * 24 } * HOUR_MS;

        let burn = burn(&readings(&rows), NOW, length);
        let six = |number: Option<f64>| number.map(|n| (n * 1e6).round() / 1e6);
        let expected = |name: &str| case["expect"][name].as_f64();
        assert_eq!(
            (
                six(burn.half_hour),
                six(burn.ten_minutes),
                burn.read_for.map(|seconds| seconds as f64)
            ),
            (
                expected("half_hour_burn"),
                expected("ten_minute_burn"),
                expected("read_for")
            ),
            "{}: {}",
            case["name"],
            case["proves"]
        );
    }
}

fn cases() -> Option<PathBuf> {
    let here = || concat!(env!("CARGO_MANIFEST_DIR"), "/../../testdata/gate").into();
    let folder = std::env::var_os("PACER_GATE_CASES").map_or_else(here, PathBuf::from);
    folder.join("burn.json").exists().then_some(folder)
}

#[test]
fn an_answer_that_came_late_is_no_reset() {
    let of = [
        (1200, 40.0, Some(9000)),
        (600, 44.0, Some(9000)),
        (30, 48.0, Some(9000)),
        (10, 47.0, Some(9000)),
    ];
    let mut late = readings(&of);
    let cut = burn(&late, NOW, 5 * HOUR_MS);
    assert_eq!(cut.half_hour, None);

    raise_late_answers(&mut late, 5 * HOUR_MS, 2.0);
    assert_eq!(late.last().unwrap().percent, 48.0);
    let whole = burn(&late, NOW, 5 * HOUR_MS);
    assert!(whole.half_hour.unwrap() > 20.0);
}

#[test]
fn a_real_fall_and_another_cycle_are_left_alone() {
    for (before, after) in [
        ((600, 48.0, Some(9000)), (10, 45.0, Some(9000))),
        ((600, 2.0, Some(-60)), (10, 0.0, Some(17_000))),
        ((600, 2.0, None), (10, 0.0, None)),
    ] {
        let mut both = readings(&[before, after]);
        raise_late_answers(&mut both, 5 * HOUR_MS, 2.0);
        assert_eq!(both[1].percent, after.1);
    }
}

#[test]
fn the_next_reading_is_as_far_off_as_the_last_ones_were_apart() {
    let every = |step: usize| {
        let of: Vec<_> = (0..1800)
            .step_by(step)
            .map(|ago| (ago as i64, 40.0, Some(9000)))
            .collect();
        burn(&readings(&of), NOW, 5 * HOUR_MS).read_every
    };
    assert_eq!(every(90), 90);
    assert_eq!(every(5), 60);
    assert_eq!(every(600), 300);
    assert_eq!(burn(&[], NOW, 5 * HOUR_MS).read_every, 300);
}
