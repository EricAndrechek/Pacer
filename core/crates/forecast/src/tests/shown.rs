//! What is shown of a limit's forecast, by the record of what it said before: worked out by
//! hand from windows that all go the same way.

use pacer_domain::{LimitReading, UtcMs, Zone};

use super::{DAY, HOUR, MINUTE, T0, reading, series};
use crate::{Score, Withheld, forecast};

const LENGTH: i64 = 5 * HOUR;
/// Each window is read every 10 minutes: 30 readings.
const EVERY: i64 = 10 * MINUTE;

/// `count` windows of 5 hours of one account, one a day at the same hour, read every 10
/// minutes: at each reading as `level` has it of the share of the window gone. At the same
/// hour, as the chooser goes by moments that were like now, the hour on the clock too.
fn windows(count: i64, level: impl Fn(f64) -> f64) -> Vec<LimitReading> {
    let mut readings = vec![];
    for nth in 0..count {
        let start = T0 + nth * DAY;
        for step in 0..30 {
            let at = start + step * EVERY;
            let share = (at - start) as f64 / LENGTH as f64;
            readings.push(reading(
                "acme",
                at,
                level(share),
                Some(start + LENGTH),
                LENGTH,
            ));
        }
    }
    readings
}

/// Up evenly to all of it at six tenths of the window, and there until the reset.
fn used_up(share: f64) -> f64 {
    (share / 0.6 * 100.0).min(100.0)
}

/// Slowly at first, faster later: to `top` at six tenths of the window, and there until the
/// reset. At 0.3 it is a quarter of the way.
fn speeding_up(top: f64) -> impl Fn(f64) -> f64 {
    move |share: f64| top * (share / 0.6).min(1.0).powi(2)
}

#[test]
fn the_pace_beaten_by_a_tenth_with_enough_moments() {
    let score = |moments, missed, pace_missed| Score {
        moments,
        missed,
        pace_missed,
    };
    // 8.9 is less than nine tenths of 10; 9 is not, nor is anything of a pace that missed
    // nothing, nor are 11.9 moments enough.
    assert!(score(12.0, 8.9, 10.0).beats_pace());
    assert!(!score(12.0, 9.0, 10.0).beats_pace());
    assert!(!score(12.0, 0.0, 0.0).beats_pace());
    assert!(!score(11.9, 0.0, 10.0).beats_pace());
}

/// Every window used up at six tenths: the pace says so as well as anything does, so no number.
#[test]
fn one_who_uses_up_every_window_evenly_is_told_nothing_the_pace_does_not() {
    let readings = windows(15, used_up);
    let now = T0 + 14 * DAY + 90 * MINUTE;
    let said = forecast(&series(&readings), &[], &Zone::utc(), UtcMs(now)).unwrap();
    assert!((said.at_reset - 100.0).abs() < 1e-9, "{}", said.at_reset);
    // The pace says 100 at every moment before six tenths, where every window ended: nothing
    // misses less than that.
    let score = said.answer.score;
    assert!(
        score.moments >= 12.0 && score.pace_missed < 1e-9,
        "{score:?}"
    );
    assert_eq!(said.withheld, Some(Withheld::NoBetterThanPace));
}

/// Every window left at 60: what is said there is shown.
#[test]
fn where_it_missed_less_than_the_pace_the_point_is_shown() {
    let readings = windows(31, speeding_up(60.0));
    let now = T0 + 30 * DAY + 90 * MINUTE;
    let said = forecast(&series(&readings), &[], &Zone::utc(), UtcMs(now)).unwrap();
    assert!((said.at_reset - 60.0).abs() < 1e-9, "{}", said.at_reset);
    // A quarter of 60 at three tenths: the pace says 50.
    assert!((said.answer.of(crate::Rule::Pace) - 50.0).abs() < 1e-9);
    assert!(said.answer.score.beats_pace());
    assert_eq!(said.withheld, None);
    // And with nothing over yet, nothing is backed: the pace is all there is.
    let first = forecast(
        &series(&windows(1, used_up)),
        &[],
        &Zone::utc(),
        UtcMs(T0 + HOUR),
    );
    let first = first.unwrap();
    assert!(first.answer.day_one);
    assert_eq!(first.withheld, Some(Withheld::NoBetterThanPace));
}
