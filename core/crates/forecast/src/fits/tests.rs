//! 0.9's own cases, with its numbers (`TrendEstimatorTests`, `BurnTrajectoryTests`,
//! `RLDisplayedParityTests`), and some worked by hand on windows as the readings make them.
//! Not ported: the crossing times and the lookback of `TrendEstimator`, which no fit here uses.

use super::*;
use crate::tests::{HOUR, MINUTE, T0, reading, series};

const LENGTH: i64 = 5 * HOUR;

/// `TrendEstimatorTests`' readings: at these hours before now.
const DENSE: [f64; 7] = [-1.5, -1.25, -1.0, -0.75, -0.5, -0.25, 0.0];

fn knobs(half_life: f64, tau: f64, bend: f64) -> Knobs {
    Knobs {
        least: 3,
        span_s: 60.0,
        half_life_s: half_life * HOUR_S,
        tau_s: tau * HOUR_S,
        bend,
    }
}

fn dense(value: impl Fn(f64) -> f64) -> Vec<(f64, f64)> {
    DENSE.iter().map(|t| (*t, value(*t))).collect()
}

fn fitted(points: &[(f64, f64)], knobs: &Knobs) -> Trend {
    trend(points, 0.0, knobs).unwrap()
}

#[test]
fn a_trend_recovers_a_line_and_its_curvature() {
    let fit = fitted(&dense(|t| 10.0 + 5.0 * t), &knobs(1.0, 2.0, 1.0));
    assert!((fit.level - 10.0).abs() < 1e-3);
    assert!((fit.per_hour - 5.0).abs() < 1e-3);
    assert!(fit.accel.abs() < 1e-3);
    assert!((fit.after(2.0) - 20.0).abs() < 1e-3);
    // 10 + 5t ± 3t²: a curvature of ±6 an hour squared. The pace is the weighted one, not 5.
    let up = fitted(
        &dense(|t| 10.0 + 5.0 * t + 3.0 * t * t),
        &knobs(1.0, 2.0, 1.0),
    );
    assert!((up.accel - 6.0).abs() < 1e-3);
    assert!(up.per_hour > 0.0);
    let down = fitted(
        &dense(|t| 10.0 + 5.0 * t - 3.0 * t * t),
        &knobs(1.0, 2.0, 1.0),
    );
    assert!((down.accel + 6.0).abs() < 1e-3);
}

#[test]
fn a_bend_lifts_the_line_but_only_so_far() {
    let points = dense(|t| 10.0 + 5.0 * t + 3.0 * t * t);
    let fit = fitted(&points, &knobs(1.0, 2.0, 1.0));
    assert!(fit.after(2.0) > fit.level + fit.per_hour * 2.0);
    // Far out it grows by as much each hour: the pace has stopped rising, at twice what it was
    // at most.
    let first = fit.after(200.0) - fit.after(100.0);
    let second = fit.after(300.0) - fit.after(200.0);
    assert!((first - second).abs() < 1e-6);
    assert!(first / 100.0 <= 2.0 * fit.per_hour + 1e-6);
    // Held, the bend is less than as fitted; unheld, it is the fitted one; with none, the line.
    let unheld = fitted(&points, &knobs(1.0, 2.0, f64::INFINITY));
    assert!(fit.effective_accel().abs() < unheld.effective_accel().abs());
    assert!((unheld.effective_accel() - unheld.accel).abs() < 1e-9);
    let none = fitted(&points, &knobs(1.0, 2.0, 0.0));
    assert!((none.after(3.0) - (none.level + none.per_hour * 3.0)).abs() < 1e-9);
}

/// From nothing to 20 in the first half hour, then flat at 20 for the last 45 minutes.
fn ramp_then_flat(t: f64) -> f64 {
    if t <= -1.0 {
        (20.0 + 40.0 * (t + 1.0)).max(0.0)
    } else {
        20.0
    }
}

#[test]
fn a_ramp_that_went_flat_is_not_carried_down() {
    let fit = fitted(&dense(ramp_then_flat), &knobs(0.5, 1.0, 1.0));
    assert!(
        fit.per_hour > 0.0 && fit.per_hour < 13.0,
        "{}",
        fit.per_hour
    );
    let later = fit.after(2.0);
    assert!(later > 0.0);
    assert!(later >= fit.level - 1e-6);
    assert!(later <= fit.level + fit.per_hour * 2.0 + 1e-6);
    // The newest counting more, the pace is less than over all of it alike, and less than from
    // the first to the last, 13.3 an hour.
    let short = fitted(&dense(ramp_then_flat), &knobs(0.25, 2.0, 1.0));
    let long = fitted(&dense(ramp_then_flat), &knobs(4.0, 2.0, 1.0));
    assert!(short.per_hour < long.per_hour);
    assert!(short.per_hour < (ramp_then_flat(0.0) - ramp_then_flat(-1.5)) / 1.5);
}

#[test]
fn a_trend_needs_enough_readings_far_enough_apart_and_none_later() {
    let line = |t: f64| 10.0 + 5.0 * t;
    let two: Vec<_> = [-1.0, -0.5].iter().map(|t| (*t, line(*t))).collect();
    assert!(trend(&two, 0.0, &knobs(1.0, 2.0, 1.0)).is_none());
    // Five in two minutes, and five minutes asked for.
    let close: Vec<_> = (0..5)
        .rev()
        .map(|n| -f64::from(n) * 0.5 / 60.0)
        .map(|t| (t, line(t)))
        .collect();
    let five_minutes = Knobs {
        span_s: 300.0,
        ..knobs(1.0, 2.0, 1.0)
    };
    assert!(trend(&close, 0.0, &five_minutes).is_none());
    // A reading dated after now moves nothing.
    let mut later = dense(line);
    later.push((1.0, 9_999.0));
    let fit = fitted(&later, &knobs(1.0, 2.0, 1.0));
    assert!((fit.per_hour - 5.0).abs() < 1e-3);
}

/// `BurnTrajectoryTests.linearRecentRecoversTheSlope`: 10 + 15 an hour, read every quarter
/// hour, asked at half the window.
#[test]
fn the_recent_line_recovers_the_slope() {
    let start = T0;
    let readings: Vec<(i64, f64)> = (0..=20)
        .map(|n| (start + n * 15 * MINUTE, 10.0 + 15.0 * (n as f64 * 0.25)))
        .collect();
    let now = start + 150 * MINUTE;
    let seen = Seen::of_readings(start, &readings, now, start + LENGTH);
    let line = linear_recent(&seen).unwrap();
    let ahead = line.at(seen.now + 1.0) - line.at(seen.now);
    assert!((ahead - 15.0).abs() < 1.0, "{ahead}");
}

/// `BurnTrajectoryTests.saturatingFitsADeceleratingCurve`: 80 · (1 − e^(−0.6 d)) over a week,
/// read every two hours, asked at six tenths.
#[test]
fn the_saturating_curve_fits_a_rise_that_slows() {
    let start = T0;
    let week = 7 * 24 * HOUR;
    let readings: Vec<(i64, f64)> = (0..=84)
        .map(|n| {
            let hours = (n * 2) as f64;
            (
                start + n * 2 * HOUR,
                80.0 * (1.0 - (-0.6 * hours / 24.0).exp()),
            )
        })
        .collect();
    let now = start + week * 6 / 10;
    let seen = Seen::of_readings(start, &readings, now, start + week);
    let curve = saturating(&seen).unwrap();
    let at_reset = curve.at(seen.resets);
    assert!(at_reset < 100.0 && at_reset > 60.0, "{at_reset}");
}

/// `RLDisplayedParityTests`: what 0.9 showed of a line.
#[test]
fn what_is_shown_of_a_line_starts_at_the_level_and_stays_within_the_limit() {
    let seen = |used: f64| Seen {
        start_ms: 0,
        points: vec![(0.0, 0.0), (1.0, used)],
        now: 1.0,
        resets: 5.0,
        now_ms: HOUR,
        resets_ms: 5 * HOUR,
        used,
    };
    let line = |slope: f64, intercept: f64| Curve::Line { slope, intercept };
    // Under the level now: moved up to it. 40 now where the line says 30, and 50 at the reset.
    assert_eq!(displayed(&line(5.0, 25.0), &seen(40.0)), Some(60.0));
    // Over it: as it is.
    assert_eq!(displayed(&line(5.0, 25.0), &seen(20.0)), Some(50.0));
    // Past the whole limit, and under the level.
    assert_eq!(displayed(&line(60.0, 0.0), &seen(20.0)), Some(100.0));
    assert_eq!(displayed(&line(-5.0, 35.0), &seen(30.0)), Some(30.0));
}

/// The fixture 0.9's harness made of six synthetic windows (`research/harness/pacer_replay.py
/// --emit-parity-fixture`): what each fit showed at each cut, to 1e-9.
#[test]
fn the_fits_show_what_0_9_showed_of_the_same_readings() {
    let text = include_str!("../../../../testdata/forecast/0.9/rl_displayed_parity.json");
    let fixture = Fixture::read(text);
    assert_eq!(fixture.rows.len(), 282);
    let mut checked = 0;
    for row in &fixture.rows {
        let cycle = &fixture.cycles[row.cycle];
        let ms = |seconds: f64| (seconds * 1000.0).round() as i64;
        let (start, resets) = (ms(cycle.start), ms(cycle.resets));
        let now = start + ((resets - start) as f64 * row.cut).round() as i64;
        let readings: Vec<(i64, f64)> = cycle
            .samples
            .iter()
            .map(|(at, level)| (ms(*at), *level))
            .collect();
        let seen = Seen::of_readings(start, &readings, now, resets);
        let curve = match row.method.as_str() {
            "linear-recent" => linear_recent(&seen),
            "recent-rate" => recent_rate(&seen),
            "recency-weighted" => recency_weighted(&seen),
            "saturating" => saturating(&seen),
            "damped-acceleration" => damped_acceleration(&seen),
            "kalman-trend" => kalman_trend(&seen),
            other => panic!("{other}"),
        };
        let shown = curve.and_then(|curve| displayed(&curve, &seen)).unwrap();
        assert!(
            (shown - row.predicted).abs() < 1e-9,
            "{} at {} of cycle {}: {shown} against {}",
            row.method,
            row.cut,
            row.cycle,
            row.predicted
        );
        checked += 1;
    }
    assert_eq!(checked, 282);
}

/// The fixture, read by hand: this crate has no JSON reader, and needs none but here.
struct Fixture {
    cycles: Vec<Cycle>,
    rows: Vec<Row>,
}

struct Cycle {
    start: f64,
    resets: f64,
    samples: Vec<(f64, f64)>,
}

struct Row {
    cycle: usize,
    cut: f64,
    method: String,
    predicted: f64,
}

impl Fixture {
    fn read(text: &str) -> Self {
        let cycles_at = text.find("\"cycles\"").unwrap();
        let rows_at = text.find("\"rows\"").unwrap();
        let (cycles, rows) = if cycles_at < rows_at {
            (&text[cycles_at..rows_at], &text[rows_at..])
        } else {
            (&text[cycles_at..], &text[rows_at..cycles_at])
        };
        Self {
            cycles: objects(cycles).map(Cycle::read).collect(),
            rows: objects(rows).map(Row::read).collect(),
        }
    }
}

/// Each `{…}` at the first depth inside the array that follows.
fn objects(text: &str) -> impl Iterator<Item = &str> {
    let start = text.find('[').unwrap() + 1;
    let mut depth = 0;
    let mut from = 0;
    let mut found = vec![];
    for (at, letter) in text[start..].char_indices() {
        match letter {
            '{' => {
                if depth == 0 {
                    from = start + at;
                }
                depth += 1;
            }
            '}' => {
                depth -= 1;
                if depth == 0 {
                    found.push(&text[from..=start + at]);
                }
            }
            ']' if depth == 0 => break,
            _ => {}
        }
    }
    found.into_iter()
}

/// The value after `"key":`, up to the next comma or brace at its depth.
fn field<'a>(object: &'a str, key: &str) -> &'a str {
    let at = object.find(&format!("\"{key}\"")).unwrap() + key.len() + 2;
    let rest = object[at..]
        .trim_start()
        .strip_prefix(':')
        .unwrap()
        .trim_start();
    let mut depth = 0;
    for (at, letter) in rest.char_indices() {
        match letter {
            '[' | '{' => depth += 1,
            ']' | '}' if depth > 0 => depth -= 1,
            ',' | '}' if depth == 0 => return rest[..at].trim(),
            _ => {}
        }
    }
    rest.trim()
}

fn number(text: &str) -> f64 {
    text.trim().parse().unwrap()
}

impl Cycle {
    fn read(object: &str) -> Self {
        let numbers: Vec<f64> = field(object, "samples")
            .split(|letter: char| matches!(letter, '[' | ']' | ','))
            .filter(|it| !it.trim().is_empty())
            .map(number)
            .collect();
        let samples = numbers.chunks(2).map(|pair| (pair[0], pair[1])).collect();
        Self {
            start: number(field(object, "cycleStart")),
            resets: number(field(object, "resetsAt")),
            samples,
        }
    }
}

impl Row {
    fn read(object: &str) -> Self {
        let bucket = field(object, "bucket").trim_matches('"');
        let cut = bucket
            .strip_prefix("cut=")
            .unwrap()
            .split('|')
            .next()
            .unwrap();
        Self {
            cycle: number(field(object, "cycle")) as usize,
            cut: number(cut),
            method: field(object, "method").trim_matches('"').to_owned(),
            predicted: number(field(object, "predicted")),
        }
    }
}

// Worked by hand, on windows as the readings make them: what a fit sees is the readings that
// changed the level, and a poll every five minutes between them.

/// Of 5-hour windows that reset at `T0 + LENGTH`, read at `readings`: minutes after the
/// window began, and the level.
fn seen(readings: &[(i64, f64)], now_minutes: i64) -> Seen {
    let readings: Vec<_> = readings
        .iter()
        .map(|(minutes, level)| {
            reading(
                "acme",
                T0 + minutes * MINUTE,
                *level,
                Some(T0 + LENGTH),
                LENGTH,
            )
        })
        .collect();
    let series = series(&readings);
    let window = series.open_at(T0 + now_minutes * MINUTE).unwrap();
    Seen::of(window, T0 + now_minutes * MINUTE).unwrap()
}

fn shown(seen: &Seen) -> [Option<f64>; 6] {
    [
        linear_recent(seen),
        recent_rate(seen),
        recency_weighted(seen),
        saturating(seen),
        damped_acceleration(seen),
        kalman_trend(seen),
    ]
    .map(|curve| displayed(&curve?, seen))
}

#[test]
fn a_straight_line_goes_on_to_the_reset() {
    // A point every five minutes, from nothing at the start: 30 at half the window.
    let readings: Vec<_> = (1..=30).map(|n| (n * 5, n as f64)).collect();
    let seen = seen(&readings, 150);
    // It began at nothing, before the first reading.
    assert_eq!(seen.points.first(), Some(&(0.0, 0.0)));
    assert_eq!(seen.points.len(), 31);
    let [linear, recent, weighted, saturating, damped, kalman] = shown(&seen).map(Option::unwrap);
    for line in [linear, recent, weighted, damped] {
        assert!((line - 60.0).abs() < 1e-6, "{line}");
    }
    // The filter starts from no pace, and catches up most of the way.
    assert!((kalman - 60.0).abs() < 2.0, "{kalman}");
    // A line is no slowing curve: its ceiling is the highest it tries, and it says less.
    assert!(saturating > 30.0 && saturating < 60.0, "{saturating}");
}

#[test]
fn a_rise_that_stopped_is_not_carried_on() {
    // 40 points in the first hour, then nothing more for two hours: the polls between say so.
    let mut readings: Vec<_> = (1..=40).map(|n| (n * 3 / 2, n as f64)).collect();
    readings.extend((13..=36).map(|n| (n * 5, 40.0)));
    let seen = seen(&readings, 180);
    assert!(seen.points.len() > 60, "{}", seen.points.len());
    let [linear, recent, weighted, _, _, kalman] = shown(&seen).map(Option::unwrap);
    // The last 90 minutes and the last hour were flat.
    assert_eq!(linear, 40.0);
    assert_eq!(recent, 40.0);
    // A reading counts half as much 45 minutes older, and the rise had 40 of them to the flat
    // stretch's 24: it still counts, if less than in the pace so far, 40 in three hours.
    assert!(
        weighted > 40.0 && weighted < 40.0 + 40.0 / 3.0 * 2.0,
        "{weighted}"
    );
    assert!(kalman < 45.0, "{kalman}");
}

#[test]
fn a_step_is_met_and_never_gone_under() {
    // At 10 from the start for two hours, then 30.
    let mut readings: Vec<_> = (0..24).map(|n| (n * 5, 10.0)).collect();
    readings.push((120, 30.0));
    let seen = seen(&readings, 150);
    // Read at its start: nothing before it.
    assert_eq!(seen.points.first(), Some(&(0.0, 10.0)));
    let shown = shown(&seen).map(Option::unwrap);
    assert!(
        shown.iter().all(|it| (30.0..=100.0).contains(it)),
        "{shown:?}"
    );
    // From 10 an hour ago to 30 now, 20 an hour, for two and a half hours more.
    assert!((shown[1] - 80.0).abs() < 1e-9, "{}", shown[1]);
    // The line through the last 90 minutes rises too.
    assert!(shown[0] > 30.0);
}

#[test]
fn too_few_readings_say_nothing() {
    // One reading, at the very start: one point.
    let one = seen(&[(0, 0.0)], 1);
    assert_eq!(one.points.len(), 1);
    assert_eq!(shown(&one), [None; 6]);
    // One reading half an hour in: it began at nothing, so two points. A line can be drawn
    // through two, and a pace taken; the others want three or four.
    let two = seen(&[(30, 5.0)], 31);
    assert_eq!(two.points.len(), 2);
    let [linear, recent, weighted, saturating, damped, kalman] = shown(&two);
    assert!(linear.is_some() && recent.is_some());
    assert_eq!([weighted, saturating, damped, kalman], [None; 4]);
}

#[test]
fn a_window_that_began_within_the_last_hour_is_taken_from_its_start_at_nothing() {
    // 40 minutes in, at 10: ten points from nothing in 40 minutes, for 260 minutes more.
    let seen = seen(&[(20, 4.0), (40, 10.0)], 40);
    let pace = recent_rate(&seen).unwrap();
    let said = displayed(&pace, &seen).unwrap();
    assert!((said - (10.0 + 10.0 / 40.0 * 260.0)).abs() < 1e-9, "{said}");
}

#[test]
fn after_the_limit_was_given_back_only_what_came_since_is_fitted() {
    // Up to 60 in two hours, given back at 150 minutes and lower for ten minutes and more, then
    // up from 4 to 14 in half an hour.
    let mut readings: Vec<(i64, f64)> = (1..=24).map(|n| (n * 5, n as f64 * 2.5)).collect();
    readings.extend([(150, 2.0), (155, 3.0), (161, 4.0), (176, 9.0), (191, 14.0)]);
    let seen = seen(&readings, 191);
    // From when it was believed to have fallen, at 4.
    assert_eq!(seen.points.first().map(|(_, level)| *level), Some(4.0));
    assert!(seen.points.iter().all(|(_, level)| *level < 60.0));
    assert!((seen.used - 14.0).abs() < 1e-9);
    let line = linear_recent(&seen).unwrap();
    let slope = line.at(1.0) - line.at(0.0);
    // Through 4, 4, 4, 9, 9, 9 and 14, five minutes apart: 225 over 700 points a minute.
    assert!((slope - 225.0 / 700.0 * 60.0).abs() < 1e-6, "{slope}");
}

#[test]
fn where_nobody_read_the_window_no_reading_is_made_up() {
    // Every five minutes up to 20 in the first hour and a half, then nobody reading for two
    // hours, then 30, and so on every five minutes.
    let mut readings: Vec<(i64, f64)> = (0..=18).map(|n| (n * 5, n as f64 * 20.0 / 18.0)).collect();
    readings.extend((0..=6).map(|n| (210 + n * 5, 30.0)));
    let hours = |minutes: f64| minutes / 60.0;
    let now = seen(&readings, 240);
    assert!(
        now.points
            .iter()
            .all(|(at, _)| *at <= hours(90.0) || *at >= hours(210.0))
    );
    // From the last reading before an hour ago, 20 at 90 minutes, to 30 now: 4 an hour.
    let pace = recent_rate(&now).unwrap();
    let said = displayed(&pace, &now).unwrap();
    assert!((said - 34.0).abs() < 1e-9, "{said}");
    // An hour into the stretch, it was read until it began, and no further.
    assert_eq!(
        seen(&readings, 150).points.last(),
        Some(&(hours(90.0), 20.0))
    );
    // Ten minutes into it, nobody could tell yet.
    assert_eq!(
        seen(&readings, 100).points.last(),
        Some(&(hours(100.0), 20.0))
    );
    // What came after a moment changes nothing of it.
    for minutes in (0..=240).step_by(5) {
        let before: Vec<_> = readings
            .iter()
            .copied()
            .filter(|(at, _)| *at <= minutes)
            .collect();
        assert_eq!(
            seen(&readings, minutes),
            seen(&before, minutes),
            "{minutes}"
        );
    }
}
