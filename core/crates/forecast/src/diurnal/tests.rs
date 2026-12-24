//! 0.9's cases (`DiurnalBurnModelTests`), with its numbers. The days of 2026-05: the 4th was a
//! Monday.

use pacer_domain::Day;

use super::*;
use crate::fits::{self, Seen};

const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;
/// 2026-05-04, midnight UTC.
const MAY_4: i64 = 1_777_852_800_000;

fn at(day_of_may: i64, hour: i64) -> i64 {
    MAY_4 + (day_of_may - 4) * DAY + hour * HOUR
}

/// Mondays to Fridays from 9 to 17, and nothing else.
fn workdays() -> Grid {
    let mut shape = [[0.0; 24]; 7];
    for row in &mut shape[1..=5] {
        for cell in &mut row[9..=16] {
            *cell = 1.0;
        }
    }
    shape
}

#[test]
fn the_fourth_of_may_was_a_monday() {
    assert_eq!(weekday(Zone::utc().day_of(UtcMs(MAY_4))), 1);
    assert_eq!(Day(MAY_4 / DAY).to_string(), "2026-05-04");
}

#[test]
fn nights_and_weekends_add_nothing() {
    let (shape, zone) = (workdays(), Zone::utc());
    // A working day from 9 to 17, 40 used, and a week to go.
    let start = at(4, 9);
    let seen = Seen::of_readings(
        start,
        &[(start, 0.0), (at(4, 17), 40.0)],
        at(4, 17),
        at(11, 9),
    );
    let fitted = fit(&shape, &zone, &seen).unwrap();
    // Into the night, nothing.
    assert!((fitted.at(at(4, 23)) - 40.0).abs() < 1e-6);
    // Over the rest of the week only the working hours are added: far less than the line.
    let at_reset = fitted.at(at(11, 9));
    let line = fits::linear_recent(&seen).unwrap().at(seen.resets);
    assert!(at_reset > 40.0);
    assert!(at_reset < line * 0.5, "{at_reset} {line}");
}

#[test]
fn nothing_is_said_without_something_to_go_by() {
    let (shape, zone) = (workdays(), Zone::utc());
    // Nothing used yet.
    let start = at(4, 9);
    let zero = Seen::of_readings(start, &[(start, 0.0)], start, at(11, 9));
    assert!(fit(&shape, &zone, &zero).is_none());
    // Used only at night, when the shape says nothing is: no pace can be told.
    let start = at(4, 1);
    let night = Seen::of_readings(
        start,
        &[(start, 0.0), (at(4, 5), 10.0)],
        at(4, 5),
        at(11, 1),
    );
    assert!(fit(&shape, &zone, &night).is_none());
}

/// A week from `start`, read every hour, rising by `rise` in each hour of a working day that is
/// `from..=to` o'clock.
fn week(start: i64, from: i64, to: i64, rise: f64) -> Seen {
    let zone = Zone::utc();
    let mut readings = vec![];
    let mut used: f64 = 0.0;
    let mut now = start;
    while now <= start + 7 * DAY {
        readings.push((now, used.min(100.0)));
        let hour = zone.minute_of_day(UtcMs(now)) / 60;
        let day = weekday(zone.day_of(UtcMs(now)));
        if (from..=to).contains(&hour) && (1..=5).contains(&day) {
            used += rise;
        }
        now += HOUR;
    }
    Seen::of_readings(start, &readings, start + 7 * DAY, start + 7 * DAY)
}

#[test]
fn the_shape_is_learnt_from_windows_that_are_over() {
    let zone = Zone::utc();
    let mut cells = Cells::default();
    for start in [at(4, 0), at(11, 0)] {
        cells.learn(&week(start, 10, 15, 1.0), &zone);
    }
    let shape = cells.shape(None);
    // A Tuesday's noon against its three in the morning, and a Sunday's noon.
    assert!(shape[2][12] > shape[2][3]);
    assert!(shape[2][12] > shape[0][12]);
}

#[test]
fn where_nothing_was_learnt_the_shape_is_the_prior() {
    let mut prior = [[0.0; 24]; 7];
    for row in &mut prior {
        row[12] = 10.0;
    }
    let shape = Cells::default().shape(Some(&prior));
    assert!(shape[3][12] > shape[3][3]);
    // And with none, the same everywhere.
    let even = Cells::default().shape(None);
    assert!(even.iter().flatten().all(|cell| *cell == 1.0));
}

#[test]
fn learnt_from_three_weeks_it_says_where_a_fourth_ends() {
    let zone = Zone::utc();
    let mut cells = Cells::default();
    // From 2026-04-06, a Monday.
    let monday = at(4, 0) - 28 * DAY;
    for nth in 0..3 {
        cells.learn(&week(monday + nth * 7 * DAY, 9, 16, 0.7), &zone);
    }
    let shape = cells.shape(None);
    // The fourth, asked on its Wednesday at noon.
    let start = monday + 21 * DAY;
    let whole = week(start, 9, 16, 0.7);
    let now = start + 2 * DAY + 12 * HOUR;
    let readings: Vec<(i64, f64)> = whole
        .points
        .iter()
        .map(|(hours, level)| (start + (hours * HOUR as f64) as i64, *level))
        .collect();
    let seen = Seen::of_readings(start, &readings, now, start + 7 * DAY);
    let said = at_reset(&shape, &zone, &seen).unwrap();
    // Five working days of eight hours at 0.7 is 28. The pace so far, carried on through the
    // nights and the weekend, says much more; this says less, if still more than 28, as with
    // three weeks each cell still leans two thirds toward a shape that is the same everywhere.
    let pace = seen.used / seen.now * seen.resets;
    assert!(said > 28.0 && said < pace, "{said} {pace}");
}
