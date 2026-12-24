//! What is shown of a limit's forecast, by the record of what it said before: worked out by
//! hand from windows that all go the same way.

use pacer_domain::{LimitReading, UtcMs, Zone};

use super::{DAY, HOUR, MINUTE, T0, reading, series};
use crate::{KEPT, Rule, Score, Withheld, forecast};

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
fn the_pace_beaten_by_a_tenth_with_enough_moments_and_claims_right_two_in_three() {
    let score = |moments, missed, pace_missed, claims, right| Score {
        moments,
        missed: Rule::ALL.map(|rule| match rule {
            Rule::Pace => pace_missed,
            KEPT => missed,
            _ => 0.0,
        }),
        // Every rule answered at every moment.
        answered: [moments; Rule::ALL.len()],
        pace_where: [pace_missed; Rule::ALL.len()],
        claims,
        right,
        timed: 0.0,
    };
    // 8.9 is less than nine tenths of 10; 9 is not, nor is anything of a pace that missed
    // nothing, nor are 11.9 moments enough.
    assert!(score(12.0, 8.9, 10.0, 0.0, 0.0).beats_pace());
    assert!(!score(12.0, 9.0, 10.0, 0.0, 0.0).beats_pace());
    assert!(!score(12.0, 0.0, 0.0, 0.0, 0.0).beats_pace());
    assert!(!score(11.9, 0.0, 10.0, 0.0, 0.0).beats_pace());
    // 4 of 6 right; not 3.9, nor 5.9 of 5.9.
    assert!(score(12.0, 0.0, 0.0, 6.0, 4.0).backs_claims());
    assert!(!score(12.0, 0.0, 0.0, 6.0, 3.9).backs_claims());
    assert!(!score(12.0, 0.0, 0.0, 5.9, 5.9).backs_claims());
    // And the times: 4 of 6 that were right crossed near when said.
    let times = |right, timed| Score {
        right,
        timed,
        ..score(12.0, 0.0, 0.0, right, right)
    };
    assert!(times(6.0, 4.0).backs_times());
    assert!(!times(6.0, 3.9).backs_times());
    assert!(!times(5.9, 5.9).backs_times());
    // Of each rule: 72 points over 12 moments is 6 a moment; 64 is under nine tenths of 72,
    // 64.8, and the pace is never better than itself.
    let rules = Score {
        moments: 12.0,
        missed: Rule::ALL.map(|rule| match rule {
            Rule::Pace => 72.0,
            Rule::Last => 64.0,
            _ => 70.0,
        }),
        answered: [12.0; Rule::ALL.len()],
        pace_where: [72.0; Rule::ALL.len()],
        ..Score::default()
    };
    assert_eq!(rules.typical_miss(Rule::Pace), Some(6.0));
    assert!(rules.rule_beats_pace(Rule::Last));
    assert!(!rules.rule_beats_pace(Rule::Stays));
    assert!(!rules.rule_beats_pace(Rule::Pace));
    assert_eq!(Score::default().typical_miss(Rule::Pace), None);
    // A rule that had an answer at only half of them is weighed by those: 30 points over 6
    // moments is 5 a moment, against the 40 that the pace missed by at them, and too few.
    let mut half = rules;
    half.missed[Rule::Saturating.index()] = 30.0;
    half.answered[Rule::Saturating.index()] = 6.0;
    half.pace_where[Rule::Saturating.index()] = 40.0;
    assert_eq!(half.typical_miss(Rule::Saturating), Some(5.0));
    assert!(!half.rule_beats_pace(Rule::Saturating));
    half.answered[Rule::Saturating.index()] = 12.0;
    assert!(half.rule_beats_pace(Rule::Saturating));
}

#[test]
fn a_window_is_reached_once_a_reading_says_so_or_requests_are_refused() {
    let at = |minutes: i64| T0 + minutes * MINUTE;
    let resets = Some(T0 + LENGTH);
    let mut refused = reading("acme", at(30), 97.0, resets, LENGTH);
    refused.refusing = Some(true);
    let readings = vec![
        reading("acme", at(0), 90.0, resets, LENGTH),
        refused,
        reading("acme", at(60), 99.0, resets, LENGTH),
        // All of it, then given back, further under than an answer that came late can be.
        reading("acme", at(90), 100.0, resets, LENGTH),
        reading("acme", at(100), 5.0, resets, LENGTH),
        reading("acme", at(110), 6.0, resets, LENGTH),
        reading("acme", at(150), 100.0, resets, LENGTH),
    ];
    let one = series(&readings);
    let window = &one.windows()[0];
    assert_eq!(window.fell, Some(at(100)));
    // Refused at 30 minutes, then given back, and all of it used again at 150.
    assert_eq!(window.reached_after(at(0)), Some(at(30)));
    assert_eq!(window.reached_after(at(30)), Some(at(150)));
    assert_eq!(window.reached_after(at(120)), Some(at(150)));
    assert_eq!(window.reached_after(at(150)), None);
    // 99 is not all of it.
    let short = series(&[
        reading("acme", at(0), 50.0, resets, LENGTH),
        reading("acme", at(60), 99.0, resets, LENGTH),
    ]);
    assert_eq!(short.windows()[0].reached_after(at(0)), None);
}

/// Every window used up at six tenths: the pace says so as well as anything does, so no number;
/// but each claim that it would be was right, and the time to it is said.
#[test]
fn one_who_uses_up_every_window_may_hit_it_in_so_long_and_the_pace_says_as_much() {
    let readings = windows(15, used_up);
    // At three tenths of the last, 90 minutes in: at 50, up 16.7 in the last half hour, and
    // so all of it in 90 minutes more, at six tenths, as every window before.
    let start = T0 + 14 * DAY;
    let now = start + 90 * MINUTE;
    let said = forecast(&series(&readings), &[], &Zone::utc(), UtcMs(now)).unwrap();
    assert!((said.at_reset - 100.0).abs() < 1e-9, "{}", said.at_reset);
    assert!(said.answer.said.claims);
    assert!(said.answer.score.claims >= 6.0);
    assert!((said.answer.score.right - said.answer.score.claims).abs() < 1e-9);
    assert!(said.may_hit);
    let hits = said.hits_at.unwrap().0;
    assert!(
        (hits - (start + 180 * MINUTE)).abs() < 1000,
        "{}",
        hits - start
    );
    // The pace says 100 at every moment before six tenths, where every window ended: nothing
    // misses less than that.
    let score = said.answer.score;
    assert!(
        score.moments >= 12.0 && score.missed(Rule::Pace) < 1e-9,
        "{score:?}"
    );
    assert_eq!(said.withheld, Some(Withheld::NoBetterThanPace));
}

/// Every window left at 99.96: what is said rounds to 100 at a tenth, and the limit was never
/// reached, so the claim is never made, and the point is not shown.
#[test]
fn one_who_stops_just_short_is_not_warned_and_the_point_that_would_is_held_back() {
    let readings = windows(31, speeding_up(99.96));
    let now = T0 + 30 * DAY + 90 * MINUTE;
    let said = forecast(&series(&readings), &[], &Zone::utc(), UtcMs(now)).unwrap();
    // Where every window ended.
    assert!((said.at_reset - 99.96).abs() < 1e-9, "{}", said.at_reset);
    assert!(said.answer.said.claims);
    let score = said.answer.score;
    assert!(score.claims >= 6.0 && score.right < 1e-9, "{score:?}");
    assert!(!said.may_hit && said.hits_at.is_none());
    // At a quarter of the way at three tenths, the pace says half of it: what was said
    // missed less.
    assert!(score.beats_pace(), "{score:?}");
    assert_eq!(said.withheld, Some(Withheld::Unsure));
}

/// Every window left at 60: what is said there is shown, and no warning is.
#[test]
fn where_it_missed_less_than_the_pace_and_warns_of_nothing_the_point_is_shown() {
    let readings = windows(31, speeding_up(60.0));
    let now = T0 + 30 * DAY + 90 * MINUTE;
    let said = forecast(&series(&readings), &[], &Zone::utc(), UtcMs(now)).unwrap();
    assert!((said.at_reset - 60.0).abs() < 1e-9, "{}", said.at_reset);
    // A quarter of 60 at three tenths: the pace says 50.
    assert!((said.answer.of(crate::Rule::Pace) - 50.0).abs() < 1e-9);
    assert!(!said.answer.said.claims && !said.may_hit);
    assert_eq!(said.withheld, None);
    // And with nothing over yet, nothing is backed: the pace is all there is.
    let first = forecast(
        &series(&windows(1, used_up)),
        &[],
        &Zone::utc(),
        UtcMs(T0 + HOUR),
    );
    let first = first.unwrap();
    assert!(first.answer.day_one && first.answer.said.claims && !first.may_hit);
    assert_eq!(first.withheld, Some(Withheld::NoBetterThanPace));
}

const WEEK: i64 = 7 * DAY;

/// `count` weeks back to back, read 40 times a week: a tenth of a week is four readings, so
/// what it rose in the last tenth is as even as the level.
fn weeks(count: i64, level: impl Fn(f64) -> f64) -> Vec<LimitReading> {
    let mut readings = vec![];
    for nth in 0..count {
        let start = T0 + nth * WEEK;
        for step in 0..40 {
            let at = start + step * WEEK / 40;
            let share = step as f64 / 40.0;
            readings.push(reading("acme", at, level(share), Some(start + WEEK), WEEK));
        }
    }
    readings
}

/// Every week used up evenly by six tenths of it: each claim that it would be was right, and
/// came when the pace of the last tenth said, within a quarter of the time said, so a weekly
/// limit is told in how long too.
#[test]
fn a_week_used_up_evenly_may_hit_it_in_so_long() {
    let readings = weeks(9, used_up);
    let start = T0 + 8 * WEEK;
    let now = start + 3 * WEEK / 10;
    let said = forecast(&series(&readings), &[], &Zone::utc(), UtcMs(now)).unwrap();
    let score = said.answer.score;
    assert!(said.may_hit, "{score:?}");
    assert!(score.backs_times(), "{score:?}");
    // At 50, up 16.7 in the last tenth of the week: the 50 left in three tenths more, at six
    // tenths, as every week before. Two days and a little over a half.
    let hits_at = said.hits_at.unwrap().0;
    assert!(
        (hits_at - (start + 6 * WEEK / 10)).abs() < 1000,
        "{}",
        hits_at - now
    );
}

/// Every week used up, faster and faster: each claim was right, but the pace of the last tenth
/// said it a third to twice as late again as it came, so "may hit" has no time.
#[test]
fn a_week_used_up_faster_and_faster_may_hit_it_with_no_time() {
    let readings = weeks(9, speeding_up(100.0));
    let now = T0 + 8 * WEEK + 3 * WEEK / 10;
    let said = forecast(&series(&readings), &[], &Zone::utc(), UtcMs(now)).unwrap();
    let score = said.answer.score;
    assert!(said.may_hit, "{score:?}");
    assert!(score.right >= 6.0 && score.timed < 1e-9, "{score:?}");
    assert!(!score.backs_times() && said.hits_at.is_none());
}
