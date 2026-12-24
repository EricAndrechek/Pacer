use pacer_domain::Day;

use super::*;

/// A Wednesday: 2026-12-23.
const WEDNESDAY: Day = Day(20_810);

/// Of so many dollars in each quarter of an hour from the one at `from` up to the one at `to`.
fn spent(day: Day, parts: &[(usize, usize, f64)]) -> SpentDay {
    let mut quarters = [0.0; QUARTERS];
    for (from, to, dollars) in parts {
        for quarter in &mut quarters[*from..*to] {
            *quarter += dollars;
        }
    }
    SpentDay::of(day, &quarters, false)
}

/// What `day` had spent by `share` of it, and nothing after: to the bit, as at that moment.
fn so_far(day: &SpentDay, share: f64) -> SpentDay {
    let level = day.by(share);
    let mut by = day.by.clone();
    for (nth, at) in by.iter_mut().enumerate() {
        if grid_of(nth) > share {
            *at = level;
        }
    }
    SpentDay { by, ..day.clone() }
}

fn grid_of(quarter: usize) -> f64 {
    quarter as f64 / QUARTERS as f64
}

/// Each costs $96 by 8:00 and $64 after: $160.
fn mornings(days: i64) -> Vec<SpentDay> {
    (0..days)
        .map(|nth| {
            spent(
                Day(WEDNESDAY.0 - days + nth),
                &[(0, 32, 3.0), (32, 96, 1.0)],
            )
        })
        .collect()
}

/// The same throws for the same seed.
struct Dice(u64);

impl Dice {
    fn next(&mut self) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 11) as f64 / (1_u64 << 53) as f64
    }
}

/// Days of work and weekends, each of its own size and hours: some begin late, some stop early,
/// some are quiet.
fn eventful(seed: u64, days: i64) -> Vec<SpentDay> {
    let mut dice = Dice(seed);
    (0..days)
        .map(|nth| {
            let day = Day(WEDNESDAY.0 - days + nth);
            let weekend = (day.0 + 3).rem_euclid(7) >= 5;
            let size = if weekend { 20.0 } else { 100.0 } * (0.3 + 1.4 * dice.next());
            let from = 24 + (dice.next() * 16.0) as usize;
            let to = (from + 16 + (dice.next() * 56.0) as usize).min(QUARTERS);
            let mut quarters = [0.0; QUARTERS];
            for quarter in &mut quarters[from..to] {
                *quarter = size / (to - from) as f64 * (0.2 + 1.6 * dice.next());
            }
            SpentDay::of(day, &quarters, false)
        })
        .collect()
}

#[test]
fn a_day_adds_up_by_the_quarter_and_is_even_within_one() {
    let day = spent(WEDNESDAY, &[(0, 4, 1.0), (4, 5, 2.0), (10, 11, -5.0)]);
    assert_eq!(day.by(0.0), 0.0);
    assert_eq!(day.by(grid_of(1)), 1.0);
    assert_eq!(day.by(grid_of(1) / 2.0), 0.5);
    assert_eq!(day.by(grid_of(4)), 4.0);
    // Half of the quarter of $2.
    assert_eq!(day.by(grid_of(4) + grid_of(1) / 2.0), 5.0);
    // What is under nothing is nothing.
    assert_eq!(
        (day.by(grid_of(11)), day.total(), day.by(1.0)),
        (6.0, 6.0, 6.0)
    );
    assert!(!day.is_weekend());
    assert!(SpentDay::of(Day(WEDNESDAY.0 + 3), &[0.0; QUARTERS], false).is_weekend());
    assert!(SpentDay::of(Day(WEDNESDAY.0 + 4), &[0.0; QUARTERS], false).is_weekend());
    assert!(!SpentDay::of(Day(WEDNESDAY.0 + 5), &[0.0; QUARTERS], false).is_weekend());
}

#[test]
fn on_day_one_nothing_is_said_and_every_rule_is_the_pace() {
    let today = spent(WEDNESDAY, &[(0, 24, 1.0)]);
    let said = DayHistory::default().forecast(&today, 0.25);
    assert_eq!(said.said, Err(Silent::FirstDays));
    let answer = said.answer.unwrap();
    assert!(answer.day_one && !answer.has_record && !answer.shown);
    for rule in DayRule::ALL {
        let pace = if rule == DayRule::Stays { 24.0 } else { 96.0 };
        assert_eq!(answer.of(rule), pace, "{}", rule.name());
    }
}

/// Ten days that each cost $96 by 8:00 and $64 after; today cost $40 by 10:00 and $32 more by
/// noon.
#[test]
fn what_each_rule_says_worked_out_by_hand() {
    let history = DayHistory::of(&mornings(10));
    let today = spent(WEDNESDAY, &[(0, 40, 1.0), (40, 48, 4.0)]);
    let answer = history.forecast(&today, 0.5).answer.unwrap();
    // At noon the days before had spent $96 + 16 × $1 = $112 of their $160.
    let cases = [
        (DayRule::Stays, 72.0),
        // $72 in half a day.
        (DayRule::Pace, 144.0),
        (DayRule::Last, 160.0),
        // $32 in the last two hours, for twelve more.
        (DayRule::Recent, 72.0 + 32.0 * 6.0),
        // $72 is 112/160 of the day.
        (DayRule::Shape, 72.0 / 0.7),
        // What they added after noon, on top.
        (DayRule::Past, 72.0 + 48.0),
        (DayRule::PastKind, 72.0 + 48.0),
        (DayRule::PastRatio, 72.0 * 160.0 / 112.0),
        (DayRule::Blend, (120.0 + 144.0) / 2.0),
    ];
    for (rule, dollars) in cases {
        let said = answer.of(rule);
        assert!((said - dollars).abs() < 1e-9, "{}: {said}", rule.name());
    }
    assert!(!answer.day_one);
    assert_eq!(answer.days, 10);
}

/// On days that cost the same in every hour, the pace is never wrong, and nothing does better.
#[test]
fn where_the_pace_is_right_nothing_is_said() {
    let even: Vec<SpentDay> = (0..20)
        .map(|nth| spent(Day(WEDNESDAY.0 - 20 + nth), &[(0, 96, 1.0)]))
        .collect();
    let history = DayHistory::of(&even);
    for share in [0.25, 0.5, 0.75] {
        let today = so_far(&spent(WEDNESDAY, &[(0, 96, 1.0)]), share);
        let said = history.forecast(&today, share);
        assert_eq!(said.said, Err(Silent::NoBetterThanPace), "at {share}");
        let answer = said.answer.unwrap();
        assert!(answer.has_record);
        assert!((answer.of(DayRule::Chosen) - 96.0).abs() < 1e-9);
    }
}

/// On days that cost most in the morning, the pace at noon is 40% over, and what came after
/// noon on the days before is right.
#[test]
fn where_the_past_did_better_it_is_said_with_its_range() {
    let history = DayHistory::of(&mornings(20));
    let today = so_far(&mornings(1)[0], 0.5);
    let today = SpentDay {
        day: WEDNESDAY,
        ..today
    };
    assert_eq!(today.total(), 112.0);
    let said = history.forecast(&today, 0.5);
    let at = said.said.unwrap();
    assert!((at.usd - 160.0).abs() < 1e-9, "{at:?}");
    assert_eq!(at.by, DayRule::Past);
    // Every earlier forecast of it was right: the range is the point.
    let (low, high) = at.range.unwrap();
    assert!((low - 160.0).abs() < 1e-9 && (high - 160.0).abs() < 1e-9);
    let answer = said.answer.unwrap();
    assert!((answer.of(DayRule::Pace) - 224.0).abs() < 1e-9);
    assert!(answer.shown && answer.has_record);
    // By the record of the twenty days before. Of those only the first missed, as it knew no
    // day before it and said the pace, by about two fifths: weighed by its age, and among the
    // twenty, under 3%.
    assert_eq!(at.days, 20);
    let miss = at.typical_miss.unwrap();
    assert!((0.005..0.03).contains(&miss), "{miss}");
}

/// Less than a twentieth of a usual day is too little to tell today from another.
#[test]
fn early_in_the_day_nothing_is_said() {
    let history = DayHistory::of(&mornings(20));
    // A usual day is $160: a twentieth of it is $8.
    let little = spent(WEDNESDAY, &[(0, 7, 1.0)]);
    assert_eq!(history.forecast(&little, 0.3).said, Err(Silent::Early));
    let enough = spent(WEDNESDAY, &[(0, 8, 1.0)]);
    assert_ne!(history.forecast(&enough, 0.3).said, Err(Silent::Early));
    // Nothing is said of the end of a day, nor of one that was already taken in.
    let late = spent(WEDNESDAY, &[(0, 96, 1.0)]);
    assert_eq!(history.forecast(&late, 1.0).said, Err(Silent::FirstDays));
    let taken = SpentDay {
        day: Day(WEDNESDAY.0 - 1),
        ..late
    };
    assert_eq!(history.forecast(&taken, 0.5).said, Err(Silent::FirstDays));
}

/// A request of no known price is not one of $0: of such a today nothing is said, and such an
/// earlier day is neither scored nor looked at.
#[test]
fn a_missing_price_is_not_a_free_request() {
    // Every other day.
    let days: Vec<SpentDay> = (mornings(20).into_iter().enumerate())
        .map(|(nth, day)| SpentDay {
            day: Day(WEDNESDAY.0 - 40 + 2 * nth as i64),
            ..day
        })
        .collect();
    let history = DayHistory::of(&days);
    let today = SpentDay {
        day: WEDNESDAY,
        ..so_far(&days[0], 0.5)
    };
    let unpriced = SpentDay {
        unpriced: true,
        ..today.clone()
    };
    let silent = DayForecast {
        said: Err(Silent::Unpriced),
        answer: None,
    };
    assert_eq!(history.forecast(&unpriced, 0.5), silent);
    // A day between them that cost far more, with a request that has no price: as if it were
    // not there.
    let mut with = days.clone();
    with.push(SpentDay {
        unpriced: true,
        ..spent(Day(WEDNESDAY.0 - 19), &[(0, 96, 50.0)])
    });
    assert_eq!(day_replay(&with), day_replay(&days));
    let taken = DayHistory::of(&with);
    assert_eq!(taken.forecast(&today, 0.5), history.forecast(&today, 0.5));
    assert!(taken.forecast(&today, 0.5).said.is_ok());
}

/// What the replay scores at a moment is what a forecast then would have said, from the days
/// before alone.
#[test]
fn the_replay_scores_what_a_forecast_would_have_said_then() {
    let days = eventful(7, 60);
    let moments = day_replay(&days);
    let of_day = |nth: usize| {
        let day = days[nth].day;
        moments.iter().filter(move |it| it.day == day)
    };
    for nth in [0, 12, 45, 59] {
        let history = DayHistory::of(&days[..nth]);
        for moment in of_day(nth) {
            let today = so_far(&days[nth], moment.share);
            assert!((today.total() - moment.level).abs() < 1e-9);
            let said = history.forecast(&today, moment.share);
            match said.said {
                Err(Silent::Early) => assert!(moment.answer.early),
                _ => assert_eq!(said.answer.as_ref(), Some(&moment.answer), "{nth}"),
            }
        }
        assert_eq!(of_day(nth).count(), GRID - 1);
    }
    // A day not after the last one taken in changes nothing.
    let mut history = DayHistory::of(&days);
    let before = history.clone();
    assert!(history.add(&days[30]).is_empty());
    assert_eq!(history, before);
}

#[test]
fn never_under_what_was_spent() {
    for moment in day_replay(&eventful(3, 90)) {
        for rule in DayRule::ALL {
            assert!(moment.answer.of(rule) >= moment.level, "{}", rule.name());
            if let Some((low, high)) = moment.answer.range(rule) {
                assert!(low >= moment.level && high >= low, "{}", rule.name());
            }
        }
    }
}

/// Of the moments at which a forecast was said with a range, about four in five ended within it.
#[test]
fn the_range_holds_about_four_in_five() {
    let moments = day_replay(&eventful(11, 300));
    let ranged: Vec<_> = moments
        .iter()
        .filter(|it| it.answer.shown)
        .filter_map(|it| Some((it.answer.range(DayRule::Picked)?, it.truth)))
        .collect();
    assert!(ranged.len() > 1_000, "{}", ranged.len());
    let held = ranged
        .iter()
        .filter(|((low, high), truth)| (low - 1e-9..=high + 1e-9).contains(truth))
        .count();
    let share = held as f64 / ranged.len() as f64;
    assert!((0.75..0.85).contains(&share), "{share}");
}

/// At a moment of the middle of the day, the moments of the grid that the chooser goes by.
fn noon() -> rules::Now {
    rules::Now {
        share: 0.5,
        level: 1.0,
        rise: 0.0,
        weekend: false,
        usual: Some(1.0),
    }
}

/// The pick is said where its record near this hour missed at least a fifth less than the
/// pace's: a tenth less is not enough.
#[test]
fn the_pick_is_said_only_where_it_beat_the_pace_by_a_fifth() {
    let beats = |picked: f64| {
        let mut table = Table {
            count: 1,
            ..Table::default()
        };
        for nth in Table::moments_near(0.5, CHOOSER_BAND) {
            table.misses[nth].misses[DayRule::Picked.index()] = picked;
            table.misses[nth].misses[DayRule::Pace.index()] = 1.0;
        }
        rules::beats_pace(&table, &noon())
    };
    assert!(!beats(1.0));
    assert!(!beats(0.9));
    assert!(!beats(0.81));
    assert!(beats(0.79));
    assert!(beats(0.7));
}

/// A moment of the grid that no day was scored at lately counts as little as its age says,
/// beside those that were scored at yesterday.
#[test]
fn a_moment_scored_long_ago_counts_as_little_as_its_age() {
    let mut table = Table {
        count: 91,
        ..Table::default()
    };
    let near: Vec<usize> = Table::moments_near(0.5, CHOOSER_BAND).collect();
    let others = (near.len() - 1) as f64;
    for (nth, at) in near.iter().enumerate() {
        let decayed = &mut table.misses[*at];
        if nth == 0 {
            // Three half-lives before the others: 8 then is 1 now.
            decayed.nth = 0;
            decayed.misses[DayRule::Picked.index()] = 8.0;
            decayed.misses[DayRule::Pace.index()] = 8.0;
        } else {
            decayed.nth = 90;
            decayed.misses[DayRule::Picked.index()] = 0.5 / others;
            decayed.misses[DayRule::Pace.index()] = 1.0 / others;
        }
    }
    // 1.5 against 2 is a quarter less; 8.5 against 9 would not be.
    assert!(rules::beats_pace(&table, &noon()));
}

/// The record is what the misses near this hour came to on average, each day's counting as its
/// age says: the same days that [`rules::beats_pace`] goes by.
#[test]
fn the_record_is_the_average_miss_near_this_hour() {
    // Of a moment scored at on day 0, with a miss of all of the day, and on day 30, a half-life
    // later, with none: (1 / 2 + 0) / (1 / 2 + 1).
    let mut decayed = Decayed::default();
    let miss = |picked: f64| {
        let mut misses = [0.0; DayRule::ALL.len()];
        misses[DayRule::Picked.index()] = picked;
        misses
    };
    decayed.add(0, &miss(1.0));
    decayed.add(30, &miss(0.0));
    let (missed, days) = (decayed.after(31), decayed.days_after(31));
    assert!((missed[DayRule::Picked.index()] / days - 1.0 / 3.0).abs() < 1e-12);
    // Read thirty days later, both are half: the average stays.
    let later = decayed.after(61)[DayRule::Picked.index()] / decayed.days_after(61);
    assert!((later - 1.0 / 3.0).abs() < 1e-12);

    let mut table = Table {
        count: 31,
        ..Table::default()
    };
    assert_eq!(rules::typical_miss(&table, &noon(), DayRule::Picked), None);
    let near: Vec<usize> = Table::moments_near(0.5, CHOOSER_BAND).collect();
    for (nth, at) in near.iter().enumerate() {
        let decayed = &mut table.misses[*at];
        decayed.nth = 30;
        // Two days at each, which missed by a tenth and three tenths; at the first, by nothing.
        decayed.misses[DayRule::Picked.index()] = if nth == 0 { 0.0 } else { 0.4 };
        decayed.days = 2.0;
    }
    let moments = near.len() as f64;
    let expected = 0.4 * (moments - 1.0) / (2.0 * moments);
    let found = rules::typical_miss(&table, &noon(), DayRule::Picked).unwrap();
    assert!(
        (found - expected).abs() < 1e-12,
        "{found} against {expected}"
    );
    // Nothing of what the others missed.
    assert_eq!(
        rules::typical_miss(&table, &noon(), DayRule::Pace),
        Some(0.0)
    );
}
