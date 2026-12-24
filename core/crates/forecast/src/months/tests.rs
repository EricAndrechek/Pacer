use pacer_domain::Day;

use super::*;
use crate::days::is_weekend;

/// 2026-03-02, a Monday.
const MONDAY: i64 = 20_514;

/// A day that cost `usd`, evenly over its quarters of an hour.
fn spent(day: i64, usd: f64) -> SpentDay {
    SpentDay::of(Day(day), &[usd / 96.0; 96], false)
}

/// Every day from `from` to before `until`, each as `cost` says.
fn days(from: i64, until: i64, cost: impl Fn(Day) -> f64) -> Vec<SpentDay> {
    (from..until)
        .map(|day| spent(day, cost(Day(day))))
        .collect()
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9 * b.abs().max(1.0)
}

#[test]
fn the_calendar_is_right() {
    let monday = Day(MONDAY);
    assert_eq!(monday.to_string(), "2026-03-02");
    assert!(!is_weekend(monday) && is_weekend(Day(MONDAY - 1)) && is_weekend(Day(MONDAY - 2)));
    assert_eq!(monday.month().days(), 31);
}

/// With no day before, nothing is said, and every rule is the pace of what was spent so far.
#[test]
fn in_the_first_days_nothing_is_said_and_every_rule_is_the_pace() {
    let history = MonthHistory::default();
    // Noon of 2026-03-02, the second day of a month of 31, with no day before it: $5 spent.
    let forecast = history.forecast(&spent(MONDAY, 10.0).until(0.5), 0.5);
    assert_eq!(forecast.said, Err(MonthSilent::FirstMonths));
    assert!(close(forecast.spent, 5.0));
    let mut history = MonthHistory::default();
    history.add(&spent(MONDAY - 1, 10.0));
    let forecast = history.forecast(&spent(MONDAY, 10.0).until(0.5), 0.5);
    assert_eq!(forecast.said, Err(MonthSilent::FirstMonths));
    // $10 on the 1st and $5 by noon of the 2nd: $15 in 1.5 days, $310 in 31.
    assert!(close(forecast.spent, 15.0));
    assert!(close(forecast.pace, 310.0));
    let answer = forecast.answer.unwrap();
    assert!(!answer.has_record);
}

/// What each rule says, worked out by hand. Before March 2026: four weeks of $10 on each day of
/// work and $2 on each weekend day, and in the last week of February, $20 a day of work instead.
/// At noon of Monday the 2nd: $12 on Sunday the 1st, and $8 by noon.
#[test]
fn what_each_rule_says_worked_out_by_hand() {
    let first = Day(MONDAY - 1);
    let mut all = days(first.0 - 28, first.0, |day| match is_weekend(day) {
        true => 2.0,
        false if day.0 >= first.0 - 7 => 20.0,
        false => 10.0,
    });
    all.push(spent(first.0, 12.0));
    let history = MonthHistory::of(&all, Day(MONDAY));
    let today = SpentDay::of(Day(MONDAY), &[8.0 / 48.0; 96], false).until(0.5);
    let forecast = history.forecast(&today, 0.5);
    let answer = forecast.answer.unwrap();
    // $20 so far, 1.5 days of 31 gone: 29.5 left.
    assert!(close(forecast.spent, 20.0));
    assert!(close(answer.of(MonthRule::Pace), 20.0 * 31.0 / 1.5));
    // The last two weeks: 5 days of $20 and 5 of $10, 3 weekend days of $2 and the 1st, $12.
    let two = (5.0 * 20.0 + 5.0 * 10.0 + 3.0 * 2.0 + 12.0) / 14.0;
    assert!(close(answer.of(MonthRule::Week), 20.0 + 29.5 * two));
    // The last four weeks: the 1st, 4 Saturdays, 3 more Sundays, 15 days of work at $10 and 5
    // at $20.
    let weeks = (12.0 + 7.0 * 2.0 + 15.0 * 10.0 + 5.0 * 20.0) / 28.0;
    assert!(close(answer.of(MonthRule::Weeks), 20.0 + 29.5 * weeks));
    // By kind of day, each day back counting half every 14: the days of work, aged 2 to 6
    // ($20), 9 to 13, 16 to 20 and 23 to 27 ($10); the weekends, aged 0 (the 1st, $12), 1, 7,
    // 8, 14, 15, 21, 22 and 28 ($2).
    let weight = |age: i64| (-(age as f64) / 14.0).exp2();
    let ages = |from: i64| from..from + 5;
    let work: Vec<(i64, f64)> = ages(2)
        .map(|age| (age, 20.0))
        .chain(
            [9, 16, 23]
                .into_iter()
                .flat_map(ages)
                .map(|age| (age, 10.0)),
        )
        .collect();
    let weekend: Vec<(i64, f64)> = [(0, 12.0)]
        .into_iter()
        .chain([1, 7, 8, 14, 15, 21, 22, 28].map(|age| (age, 2.0)))
        .collect();
    let mean = |days: &[(i64, f64)]| {
        let sum: f64 = days.iter().map(|(age, cost)| weight(*age) * cost).sum();
        sum / days.iter().map(|(age, _)| weight(*age)).sum::<f64>()
    };
    let (work, weekend) = (mean(&work), mean(&weekend));
    // Of March after the 2nd, 21 days of work and 8 of weekends; and half of a Monday.
    let kind = 20.0 + 0.5 * work + 21.0 * work + 8.0 * weekend;
    assert!(close(answer.of(MonthRule::Kind), kind), "{kind}");
}

/// Where every day costs the same, the pace is right, and no rule does better: nothing is
/// said.
#[test]
fn where_the_pace_is_right_nothing_is_said() {
    let all = days(MONDAY - 200, MONDAY, |_| 10.0);
    let history = MonthHistory::of(&all, Day(MONDAY));
    let forecast = history.forecast(&spent(MONDAY, 10.0).until(0.5), 0.5);
    assert_eq!(forecast.said, Err(MonthSilent::NoBetterThanPace));
    assert!(close(forecast.pace, 310.0));
    // No range was said, so none moved how much the next is to hold.
    assert!(history.levels.iter().all(|it| *it == RANGE_HOLDS));
}

/// Each moment's misses, and whether the pick missed less than the pace, a tie counting half,
/// count half as much for every sixty thirty days after it, worked out by hand.
#[test]
fn a_record_counts_its_wins_and_forgets_by_halves() {
    let misses = |picked: f64, pace: f64| {
        MonthRule::ALL.map(|rule| match rule {
            MonthRule::Picked => picked,
            MonthRule::Pace => pace,
            _ => 0.0,
        })
    };
    let mut record = Decayed::default();
    record.add(0, &misses(0.2, 0.2));
    assert!(close(record.wins, 0.5) && close(record.moments, 1.0));
    record.add(60, &misses(0.1, 0.3));
    assert!(close(record.wins, 0.25 + 1.0) && close(record.moments, 1.5));
    assert!(close(record.misses[MonthRule::Picked.index()], 0.1 + 0.1));
    assert!(close(record.misses[MonthRule::Pace.index()], 0.1 + 0.3));
    // Read once 121 were scored, the newest of them sixty after the last one added.
    let read = record.after(121);
    assert!(close(read.wins, 0.625) && close(read.moments, 0.75));
    assert!(close(read.misses[MonthRule::Picked.index()], 0.1));
    // Read as it stands, nothing is forgotten.
    assert_eq!(record.after(61), record);
}

/// The pick is said only where its record missed a fifth less than the pace's and it missed less
/// at two in three of the moments: one month in which the pace was far off is not enough.
#[test]
fn one_month_the_pace_missed_by_far_is_not_enough() {
    let misses = |picked: f64, pace: f64| {
        MonthRule::ALL.map(|rule| match rule {
            MonthRule::Picked => picked,
            MonthRule::Pace => pace,
            _ => 0.0,
        })
    };
    let beats = |both: [(f64, f64); 3]| {
        let mut history = MonthHistory::default();
        for (nth, (picked, pace)) in both.into_iter().enumerate() {
            for record in &mut history.misses {
                record.add(nth as u32, &misses(picked, pace));
            }
        }
        history.count = 3;
        let now = rules::Now::of(Day(MONDAY - 1), 31, 1, 0.5, 20.0, None);
        rules::beats_pace(&history, &now)
    };
    // Once each 60 thirty days old count 0.5^(2/60) and 0.5^(1/60): the pick missed 0.3·0.977 =
    // 0.29 against the pace's 0.2·2.966 = 0.59, under four fifths of it, 0.47; and it missed less
    // at 0.989 + 1 = 1.989 of 2.966, two in three being 1.977.
    assert!(beats([(0.3, 0.2), (0.0, 0.2), (0.0, 0.2)]));
    // Its mean is a fifth better as well, 0.21 + 0.25 = 0.46 against 0.5·0.977 + 0.2 + 0.2 = 0.89,
    // and it missed less at only the oldest moment.
    assert!(!beats([(0.0, 0.5), (0.21, 0.2), (0.25, 0.2)]));
    // At two in three, but no fifth better.
    assert!(!beats([(0.3, 0.2), (0.15, 0.2), (0.15, 0.2)]));
}

/// Its record, as it is said: of the moments near this share of a month, what the pick missed on
/// average, each counting as its age says, worked out by hand.
#[test]
fn the_typical_miss_is_the_mean_of_the_record() {
    let mut history = MonthHistory::default();
    let misses = |picked: f64| {
        MonthRule::ALL.map(|rule| f64::from(u8::from(rule == MonthRule::Picked)) * picked)
    };
    for record in &mut history.misses {
        record.add(0, &misses(0.4));
        record.add(60, &misses(0.1));
    }
    history.count = 61;
    let now = rules::Now::of(Day(MONDAY - 1), 31, 1, 0.5, 20.0, None);
    // The older one counts half: (0.2 + 0.1) / 1.5.
    let miss = rules::typical_miss(&history, &now, MonthRule::Picked).unwrap();
    assert!(close(miss, 0.2), "{miss}");
    assert_eq!(
        rules::typical_miss(&MonthHistory::default(), &now, MonthRule::Picked),
        None
    );
}

/// Where only days of work cost anything, how many of them are left says where the month ends,
/// and the pace misses by how many weekends there were so far: by kind of day is said, and its
/// range is the point, as it never missed.
#[test]
fn where_the_kind_of_day_did_better_it_is_said_with_its_range() {
    let cost = |day: Day| if is_weekend(day) { 0.0 } else { 10.0 };
    let all = days(MONDAY - 200, MONDAY, cost);
    let history = MonthHistory::of(&all, Day(MONDAY));
    let forecast = history.forecast(&spent(MONDAY, 10.0).until(0.5), 0.5);
    // March 2026 has 22 days of work.
    let said = forecast.said.unwrap();
    assert_eq!(said.by, MonthRule::Kind);
    assert!(close(said.usd, 220.0), "{}", said.usd);
    let (low, high) = said.range.unwrap();
    assert!(close(low, 220.0) && close(high, 220.0));
    // It missed only on the first days of all, which nothing went before.
    assert!(said.typical_miss.is_some_and(|it| it < 0.01));
    // Every range said held, so those near the first days of a month are to hold less.
    assert!(history.levels[0] < RANGE_HOLDS);
}

/// A request of no known price this month, today or before it, and nothing is said.
#[test]
fn a_missing_price_is_not_a_free_request() {
    let mut all = days(MONDAY - 200, MONDAY, |_| 10.0);
    let history = MonthHistory::of(&all, Day(MONDAY));
    let today = SpentDay::of(Day(MONDAY), &[0.1; 96], true);
    let forecast = history.forecast(&today, 0.5);
    assert_eq!(forecast.said, Err(MonthSilent::Unpriced));
    let last = all.len() - 1;
    all[last] = SpentDay::of(Day(MONDAY - 1), &[0.1; 96], true);
    let history = MonthHistory::of(&all, Day(MONDAY));
    let forecast = history.forecast(&spent(MONDAY, 10.0).until(0.5), 0.5);
    assert_eq!(forecast.said, Err(MonthSilent::Unpriced));
    // One of February is not of March.
    all[last] = spent(MONDAY - 1, 10.0);
    all[last - 1] = SpentDay::of(Day(MONDAY - 2), &[0.1; 96], true);
    let history = MonthHistory::of(&all, Day(MONDAY));
    let forecast = history.forecast(&spent(MONDAY, 10.0).until(0.5), 0.5);
    assert_ne!(forecast.said, Err(MonthSilent::Unpriced));
}

/// The days that are not there cost nothing, from the first one on which something was spent;
/// and before it there are none.
#[test]
fn a_day_that_is_not_there_cost_nothing() {
    let all = [spent(MONDAY - 10, 70.0)];
    let history = MonthHistory::of(&all, Day(MONDAY));
    let forecast = history.forecast(&SpentDay::nothing(Day(MONDAY)), 0.5);
    let answer = forecast.answer.unwrap();
    // $70 ten days ago, and nothing since: the last two weeks and four, of the ten days there
    // are, cost $7 a day; days of work $70 over the seven of them, as the 20th was a Friday.
    assert!(close(answer.of(MonthRule::Week), 29.5 * 7.0));
    assert!(close(answer.of(MonthRule::Weeks), 29.5 * 7.0));
    assert!(answer.of(MonthRule::Kind) > answer.of(MonthRule::Pace));
}

/// What the replay scores is what a forecast would have said at noon of each day of the month,
/// from the days before it, against where the month ended; every thirty days are scored as well.
#[test]
fn the_replay_scores_what_a_forecast_would_have_said_then() {
    let cost = |day: Day| {
        if is_weekend(day) {
            1.0
        } else {
            10.0 + f64::from(day.0 as i32 % 3)
        }
    };
    let all = days(MONDAY - 120, MONDAY + 40, cost);
    let (months, windows) = month_replay(&all);
    // December 2025 to March 2026: November began before the first day, and April is not over.
    let scored: std::collections::BTreeSet<_> = months.iter().filter_map(|it| it.month).collect();
    let names: Vec<String> = scored.iter().map(ToString::to_string).collect();
    assert_eq!(names, ["2025-12", "2026-01", "2026-02", "2026-03"]);
    assert_eq!(months.len(), 31 + 31 + 28 + 31);
    // From the 30th day on, every day ends thirty days.
    assert_eq!(windows.len(), (160 - 29) * 30);
    for moment in &months {
        let month = moment.month.unwrap();
        let (first, length) = (month.first_day().0, month.days());
        let truth: f64 = (first..first + length as i64)
            .map(|day| cost(Day(day)))
            .sum();
        assert!(close(moment.truth, truth));
        let nth = (moment.share * length as f64 - 0.5).round() as i64;
        let day = first + nth;
        let history = MonthHistory::of(&all, Day(day));
        let again = history.forecast(&spent(day, cost(Day(day))).until(0.5), 0.5);
        assert_eq!(again.answer.as_ref(), Some(&moment.answer), "{month} {nth}");
        assert!(close(moment.level, again.spent));
    }
}

/// Never under what was spent so far.
#[test]
fn never_under_what_was_spent() {
    let all = days(MONDAY - 200, MONDAY, |day| {
        if day.0 % 9 == 0 { 50.0 } else { 0.5 }
    });
    let history = MonthHistory::of(&all, Day(MONDAY));
    for share in [0.01, 0.3, 0.6, 0.99] {
        let today = spent(MONDAY, 400.0).until(share);
        let forecast = history.forecast(&today, share);
        let answer = forecast.answer.unwrap();
        for rule in MonthRule::ALL {
            assert!(answer.of(rule) >= forecast.spent, "{rule:?} at {share}");
        }
        if let Ok(said) = forecast.said
            && let Some((low, high)) = said.range
        {
            assert!(low >= forecast.spent && low <= said.usd && said.usd <= high);
        }
    }
}

/// Of months of days that cost what dice say, the ranges hold about four in five of where the
/// thirty days ended: at every moment, and of those said.
#[test]
fn the_range_holds_about_four_in_five() {
    let mut dice = 7_u64;
    let mut roll = || {
        dice ^= dice << 13;
        dice ^= dice >> 7;
        dice ^= dice << 17;
        (dice % 1000) as f64 / 1000.0
    };
    let all: Vec<SpentDay> = (0..900)
        .map(|day| {
            let busy = if roll() < 0.3 { 4.0 } else { 1.0 };
            spent(MONDAY - 900 + day, busy * (5.0 + 10.0 * roll()))
        })
        .collect();
    let (_, windows) = month_replay(&all);
    for (most, said) in [(10_000, false), (1_000, true)] {
        let ranged: Vec<_> = windows
            .iter()
            .filter(|it| it.answer.shown || !said)
            .filter_map(|it| it.answer.range.map(|range| (range, it.truth)))
            .collect();
        let held = ranged
            .iter()
            .filter(|((low, high), truth)| (low - 1e-9..=high + 1e-9).contains(truth))
            .count();
        let share = held as f64 / ranged.len() as f64;
        assert!(ranged.len() > most, "{}", ranged.len());
        assert!(
            (0.72..0.88).contains(&share),
            "held {share} of {}",
            ranged.len()
        );
    }
}
