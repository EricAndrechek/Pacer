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
    let file = std::fs::read_to_string(cases().join("burn.json")).unwrap();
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

fn cases() -> PathBuf {
    let here = || concat!(env!("CARGO_MANIFEST_DIR"), "/../../testdata/gate").into();
    std::env::var_os("PACER_GATE_CASES").map_or_else(here, PathBuf::from)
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

/// The owner's week on 2026-12-24: it rose about 36 points an hour to 98, half of it was given
/// back with its moment of reset where it was, and it rose on. A reading a minute.
#[test]
fn a_limit_given_back_burns_on_as_fast() {
    let week = 7 * 24 * HOUR_MS;
    let resets = Some(5 * 24 * 3600);
    // Minutes before the fall: 98 a minute before, 50 at it, whole points as the server says.
    let burn_at = |minutes: i64| {
        let rising = |at: i64, percent: f64| (at * 60, percent.floor(), resets);
        let before = (1..=13).map(|ago| rising(ago + minutes, 98.0 - 0.6 * (ago - 1) as f64));
        let after = (0..=minutes).map(|since| rising(minutes - since, 50.0 + 0.6 * since as f64));
        burn(
            &readings(&before.chain(after).collect::<Vec<_>>()),
            NOW,
            week,
        )
    };
    for minutes in [0, 1, 5, 15] {
        let burn = burn_at(minutes);
        let half_hour = burn.half_hour.expect("a burn across the step");
        assert!(
            (30.0..=42.0).contains(&half_hour),
            "{minutes} min after: {half_hour}"
        );
    }
    // A fall with no moment of reset on one side, or with another one, is a reset.
    let reset = readings(&[
        (1500, 80.0, None),
        (900, 5.0, Some(9000)),
        (0, 15.0, Some(9000)),
    ]);
    assert_eq!(burn(&reset, NOW, 5 * HOUR_MS).half_hour, Some(40.0));
    let other = readings(&[
        (1500, 80.0, Some(600)),
        (900, 5.0, Some(9000)),
        (0, 15.0, Some(9000)),
    ]);
    assert_eq!(burn(&other, NOW, 5 * HOUR_MS).half_hour, Some(40.0));
}
