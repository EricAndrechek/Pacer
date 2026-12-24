//! 0.9's cases (`DiurnalBurnModelTests`), with its numbers. The days of 2026-05: the 4th was a
//! Monday.

use pacer_domain::{Day, LimitReading};

use super::*;
use crate::fits::{self, Seen};
use crate::tests::{reading, series};

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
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

/// A week from `start`, read every ten minutes, rising by `rise` in each hour of a working day
/// that is `from..=to` o'clock, a sixth of it at a time.
fn week(start: i64, from: i64, to: i64, rise: f64) -> Vec<LimitReading> {
    let zone = Zone::utc();
    let mut readings = vec![];
    let mut used: f64 = 0.0;
    let mut now = start;
    while now < start + 7 * DAY {
        readings.push(reading(
            "acme",
            now,
            used.min(100.0),
            Some(start + 7 * DAY),
            7 * DAY,
        ));
        let hour = zone.minute_of_day(UtcMs(now)) / 60;
        let day = weekday(zone.day_of(UtcMs(now)));
        if (from..=to).contains(&hour) && (1..=5).contains(&day) {
            used += rise / 6.0;
        }
        now += 10 * MINUTE;
    }
    readings
}

/// Its window, over.
fn over(readings: &[LimitReading]) -> Window {
    series(readings).windows()[0].clone()
}

#[test]
fn the_shape_is_learnt_from_windows_that_are_over() {
    let zone = Zone::utc();
    let mut cells = Cells::default();
    for start in [at(4, 0), at(11, 0)] {
        cells.learn(&over(&week(start, 10, 15, 1.0)), &zone);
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
        cells.learn(&over(&week(monday + nth * 7 * DAY, 9, 16, 0.7)), &zone);
    }
    let shape = cells.shape(None);
    // The fourth, asked on its Wednesday at noon.
    let start = monday + 21 * DAY;
    let fourth = series(&week(start, 9, 16, 0.7));
    let now = start + 2 * DAY + 12 * HOUR;
    let seen = Seen::of(fourth.open_at(now).unwrap(), now).unwrap();
    let said = at_reset(&shape, &zone, &seen).unwrap();
    // Five working days of eight hours at 0.7 is 28. The pace so far, carried on through the
    // nights and the weekend, says much more. Three weeks are three hours of 0.9's polls in
    // each working hour's cell, and they lean little toward a shape that is the same
    // everywhere: so not much more than 28.
    let pace = seen.used / seen.now * seen.resets;
    assert!(said > 28.0 && said < 29.0, "{said}");
    assert!(pace > 37.0, "{pace}");
}

/// What 0.9's `rateTable` took in of `readings`: each rise from one to the next, per second, at
/// the hour of their middle.
fn as_0_9(readings: &[(i64, f64)], zone: &Zone, cells: &mut Cells) {
    for pair in readings.windows(2) {
        let ((from, was), (to, is)) = (pair[0], pair[1]);
        if to <= from {
            continue;
        }
        let (day, hour) = cell(zone, from + (to - from) / 2);
        cells.sum[day][hour] += (is - was).max(0.0) / ((to - from) as f64 / 1000.0);
        cells.count[day][hour] += 1.0;
    }
}

/// Of each hour of a day, what `cells` learnt of it: the mean rise, in points an hour, and how
/// many polls' worth.
fn hours(cells: &Cells, day: usize) -> [(f64, f64); 24] {
    std::array::from_fn(|hour| {
        let (sum, count) = (cells.sum[day][hour], cells.count[day][hour]);
        (sum / count.max(1e-9) * 3_600.0, count)
    })
}

/// 0.9's polls of 5-hour windows from `start`, one a week: a minute apart and a few hundred
/// milliseconds off, in whole percents, rising at `pace[h]` points an hour in each hour of the
/// window.
fn polled_a_minute_apart(start: i64, windows: i64, pace: [f64; 5]) -> Vec<Vec<(i64, f64)>> {
    let mut jitter = 1_u64;
    (0..windows)
        .map(|nth| {
            let from = start + nth * 7 * DAY;
            let mut level: f64 = 0.0;
            (0..300)
                .map(|minute| {
                    jitter = jitter
                        .wrapping_mul(6_364_136_223_846_793_005)
                        .wrapping_add(1_442_695_040_888_963_407);
                    let at = from + 20_000 + minute * MINUTE + (jitter >> 54) as i64;
                    let said = (at, level.floor());
                    level += pace[(minute / 60) as usize] / 60.0;
                    said
                })
                .collect()
        })
        .collect()
}

#[test]
fn learnt_from_a_window_as_0_9_learnt_from_its_polls() {
    // Twelve points an hour in the first hour of each window, none in the second, 8.6 in the
    // third: as polled by 0.9, and as the windows here keep it, with only the readings that
    // changed the level.
    let zone = Zone::utc();
    let start = at(4, 0);
    let polls = polled_a_minute_apart(start, 20, [12.0, 0.0, 8.6, 3.0, 20.0]);
    let (mut old, mut new) = (Cells::default(), Cells::default());
    for (nth, one) in polls.iter().enumerate() {
        as_0_9(one, &zone, &mut old);
        let resets = start + nth as i64 * 7 * DAY + 5 * HOUR;
        let readings: Vec<LimitReading> = one
            .iter()
            .map(|(at, level)| reading("acme", *at, *level, Some(resets), 5 * HOUR))
            .collect();
        let window = over(&readings);
        assert!(window.changes().len() < 60, "{}", window.changes().len());
        new.learn(&window, &zone);
    }
    let monday = weekday(zone.day_of(UtcMs(start)));
    let (old, new) = (hours(&old, monday), hours(&new, monday));
    for hour in [0, 2, 3, 4] {
        let ((was, polls), (is, counted)) = (old[hour], new[hour]);
        assert!((is / was - 1.0).abs() < 0.1, "{hour}: {is} {was}");
        // As many of 0.9's polls, so that the prior counts as much against them.
        assert!(
            (counted / polls - 1.0).abs() < 0.05,
            "{hour}: {counted} {polls}"
        );
    }
    assert!(new[1].0 < 0.1 * new[2].0, "{:?}", new[1]);
    // The first hour against the third, 1.4 by the pace.
    let ratio = |cells: &[(f64, f64); 24]| cells[0].0 / cells[2].0;
    assert!((ratio(&new) / ratio(&old) - 1.0).abs() < 0.05);
}

#[test]
fn a_window_given_back_early_is_learnt_whole() {
    // Twelve points an hour for two hours, given back, and then six an hour: every rise is
    // learnt, as 0.9 learnt them, and the fall as a rise of nothing.
    let zone = Zone::utc();
    let start = at(4, 0);
    let mut readings = vec![];
    for minute in (0..300).step_by(5) {
        let level = match minute {
            ..120 => (minute / 5) as f64,
            120..150 => 24.0,
            _ => 1.0 + ((minute - 150) / 10) as f64,
        };
        readings.push(reading(
            "acme",
            start + minute * MINUTE,
            level,
            Some(start + 5 * HOUR),
            5 * HOUR,
        ));
    }
    let window = over(&readings);
    assert!(window.fell.is_some());
    let mut cells = Cells::default();
    cells.learn(&window, &zone);
    let learnt = hours(&cells, weekday(zone.day_of(UtcMs(start))));
    for hour in [0, 1] {
        assert!(
            (learnt[hour].0 - 12.0).abs() < 0.5,
            "{hour}: {:?}",
            learnt[hour]
        );
    }
    assert!((learnt[3].0 - 6.0).abs() < 0.5, "{:?}", learnt[3]);
    // Read every five minutes, and counted as 0.9's polls a minute apart.
    assert!((learnt[0].1 - 60.0).abs() < 1.0, "{:?}", learnt[0]);
}
